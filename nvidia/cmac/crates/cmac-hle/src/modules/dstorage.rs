//! The console's DirectStorage (`XCRDAPI.dll`): a factory that opens files
//! and creates request queues and status arrays the title polls. Its
//! interfaces have grown since 2020 (new interface ids, new slots); the
//! slots here are the ones the title calls, read from its call
//! sites. Slots nobody has needed yet log their offset.
//!
//! Submitted requests of every queue run on one pool of workers, as the
//! console's hardware runs them: in parallel, started in queue order,
//! queues served by weighted round robin over their priorities (about 10x
//! per level, counted in bytes), with at most the staging buffer's worth of
//! compressed source in flight. Each request reads its source (a file or
//! memory), inflates zlib data and/or unpacks BCPack data, and writes the
//! destination, an address (a request whose destination is physical pages
//! fails, [`execute`]). Completion is what stays
//! in order: a status entry is written once every request enqueued before
//! it on its queue has finished, with the first failure (in queue order)
//! since the previous status entry, or success.
//!
//! A BCPack request from a file is served from the decoded-result store
//! when it holds the same request's bytes, and its decoded bytes are kept
//! there when not ([`store`]). Plain zlib reads may reuse decoded bytes in RAM
//! ([`inflate_cache`], vodka bc10254, 2026-12-12); every other request is decoded.
//! Diagnostics builds count the requests and their time ([`stats`]).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::os::windows::fs::FileExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use cmac_formats::bcpack::{self, Tables};
use cmac_gpu::mips::Destination;

// The learning library's black-box events (898-906; the learning plan, 2026-12-23).
mod bb;
mod destinations;
// Plain zlib requests served from recently decoded bytes (vodka bc10254, v0.6.2, 2026-12-12).
mod inflate_cache;
mod low_io;
mod minute;
mod scratch;
mod stats;
mod store;
// The learning library's area map and loading ahead (A3/A4, the learning plan, 2026-12-23).
mod area;
mod prefetch;
mod warm;

use minute::Minute;
use scratch::Scratch;
use stats::{Phase, Served, Stamp};

use super::xasync::{E_INVALIDARG, E_NOTIMPL, E_PENDING};
use super::xgameruntime::{Guid, HRESULT, Methods, Object, S_OK, add_ref, missing, put};
use crate::{HleModule, hle_export};

/// The factory interface the title asks for.
const FACTORY: Guid = Guid::new(
    0x6295_9d11,
    0xd45f,
    0x4884,
    [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae],
);
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: HRESULT = 0x8007_0026_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a bad compressed stream.
const INVALID_DATA: HRESULT = 0x8007_000D_u32 as i32;
/// What a request reports when running it panicked on a worker
/// (`execute_guarded`, `landed_guarded`): the worker fails it with this
/// rather than dying and leaving its lane's staging held, its status
/// unwritten and `close_lane` waiting on its `running` set forever.
/// `E_FAIL`: the panic is a fault on our side, not something wrong with
/// the title's request, so it is not reported as `E_INVALIDARG`.
const WORKER_PANICKED: HRESULT = E_FAIL;

type Out = *mut *mut c_void;

static FACTORY_OBJECT: Object = Object::new("dstorage factory", &FACTORY_VTABLE);

pub extern "system" fn DStorageGetFactory(iid: *const Guid, out: Out) -> HRESULT {
    // SAFETY: the title passes a GUID (null tolerated).
    match unsafe { iid.as_ref() } {
        Some(&iid) if iid == FACTORY => {
            put(out, std::ptr::from_ref(&FACTORY_OBJECT).cast_mut().cast())
        }
        iid => {
            tracing::warn!(iid = ?iid.map(Guid::to_string), "DStorageGetFactory: unknown interface");
            E_NOINTERFACE
        }
    }
}

/// One of our objects with state: the runtime's object header (method
/// table first), a reference count, then `T`.
#[repr(C)]
struct Instance<T> {
    base: Object,
    refs: AtomicU32,
    state: T,
}

impl<T> Instance<T> {
    fn create(base: Object, state: T) -> *mut c_void {
        Box::into_raw(Box::new(Instance {
            base,
            refs: AtomicU32::new(1),
            state,
        }))
        .cast()
    }
}

extern "system" fn add_ref_instance<T>(this: *const Instance<T>) -> u32 {
    // SAFETY: an instance we created and the title still holds.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release<T>(this: *mut Instance<T>) -> u32 {
    // SAFETY: as above.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference; created by `Instance::create`.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

fn iid_text(iid: *const Guid) -> String {
    // SAFETY: the title passes a GUID (null tolerated).
    unsafe { iid.as_ref() }.map_or_else(|| "null".into(), Guid::to_string)
}

/// `HRESULT_FROM_WIN32` of a host error.
fn from_win32(error: &std::io::Error) -> HRESULT {
    error
        .raw_os_error()
        .map_or(E_INVALIDARG, |e| (0x8007_0000 | (e as u32 & 0xffff)) as i32)
}

// The factory.

type Factory = *const Object;

/// Opens `path` for reading; the file object owns the handle.
extern "system" fn open_file(_: Factory, path: *const u16, iid: *const Guid, out: Out) -> HRESULT {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_EXISTING: u32 = 3;
    if path.is_null() {
        return E_INVALIDARG;
    }
    // Goes through `files`, so paths on our virtual drives work too.
    let handle = super::files::CreateFileW(
        path,
        GENERIC_READ,
        FILE_SHARE_READ,
        std::ptr::null(),
        OPEN_EXISTING,
        0,
        std::ptr::null_mut(),
    );
    // SAFETY: the title passes a NUL-terminated path.
    let wide = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        std::slice::from_raw_parts(path, len)
    };
    let name = String::from_utf16_lossy(wide);
    // The add-on data pack's file read instead, if one serves the path
    // (2026-12-19): the decoded-result store tells it apart from the game's.
    let addon = super::files::served_by_pack(wide);
    if super::filetrace::on() {
        super::filetrace::emit("ds_open", |r| {
            r.str("path", &name).opt("host", addon.as_deref()).hex("handle", handle as u64).flag("ok", handle as isize != -1);
        });
    }
    if handle as isize == -1 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(path = name, %error, "dstorage: opening a file failed");
        return from_win32(&error);
    }
    // SAFETY: a handle we just opened and nobody else owns.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let seeks = seek_penalty(&file);
    tracing::debug!(path = name, iid = iid_text(iid), seek_penalty = ?seeks, "dstorage: file opened");
    let id = store::FileId::of(&name, addon.as_deref(), &file);
    let mut state = File::new(file, seeks, id);
    if super::filetrace::on() {
        state.traced = Some(name.into());
    }
    let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
    put(out, file)
}

/// `(capacity, name, iid, out)`.
extern "system" fn create_status_array(
    _: Factory,
    capacity: u32,
    name: *const c_char,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    tracing::debug!(
        capacity,
        name = text(name),
        iid = iid_text(iid),
        "dstorage: status array"
    );
    let array = Instance::create(
        Object::new("dstorage status array", &STATUS_VTABLE),
        StatusArray::new(capacity as usize, policy().barrier_prio),
    );
    put(out, array)
}

/// The queue's description: as in 2020 (source type, capacity, priority,
/// name), plus a field the title sets to 1.
#[repr(C)]
struct QueueDesc {
    source_type: u64,
    capacity: u16,
    priority: i8,
    name: *const c_char,
    unknown: u64,
}

extern "system" fn create_queue(
    _: Factory,
    desc: *const QueueDesc,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    // SAFETY: the title passes its description (null tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let name = text(desc.name);
    tracing::debug!(
        source = desc.source_type,
        capacity = desc.capacity,
        priority = desc.priority,
        name,
        unknown = desc.unknown,
        iid = iid_text(iid),
        "dstorage: queue"
    );
    let Some(scheduler) = scheduler() else {
        return E_OUTOFMEMORY;
    };
    let mut lanes = scheduler.lock();
    let id = lanes.next_id;
    lanes.next_id += 1;
    let lane = Lane::new(desc.priority, desc.capacity);
    let unsubmitted = lane.unsubmitted.clone();
    lanes.lanes.insert(id, lane);
    drop(lanes);
    put(
        out,
        Instance::create(Object::new("dstorage queue", &QUEUE_VTABLE), Queue { id, unsubmitted }),
    )
}

/// The staging size override in MiB, clamped to the documented 16..512
/// (None leaves the title's requested size). The parse is widened to
/// `u128` so a value past `u64` clamps like a valid-huge one instead of
/// falling through to the default.
fn staging_mb(value: Option<&str>) -> Option<u64> {
    let mb = value?.trim().parse::<u128>().ok()?;
    Some(mb.clamp(16, 512) as u64)
}

fn staging_override() -> Option<u64> {
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        let value = std::env::var("CMAC_DSTORAGE_STAGING_MB")
            .or_else(|_| std::env::var("DARNER_DSTORAGE_STAGING_MB"))
            .ok();
        staging_mb(value.as_deref()).map(|mb| mb << 20)
    })
}

/// The least compressed source in flight, by the installed memory: 96 MiB
/// from 20 GiB up, 64 MiB from 14 GiB, else the console's 32 MiB. A PC has
/// more readers than the console's one unit, and at 32 MiB a few large reads
/// kept the others waiting for room. From vodka 0.7.7 and v0.9.0
/// (skuza-oss/vodka, GPL-3.0-or-later, `staging_floor`), ported 2026-12-22;
/// `CMAC_DSTORAGE_STAGING_MB=32` is the size before.
fn staging_floor(ram_gib: Option<u64>) -> u64 {
    match ram_gib {
        Some(20..) => 96 << 20,
        Some(14..) => 64 << 20,
        _ => STAGING,
    }
}

/// The title asks for 32 MiB and stops if this fails.
extern "system" fn set_staging_buffer_size(_: Factory, size: u32) -> HRESULT {
    let effective = staging_override().unwrap_or_else(|| u64::from(size).max(staging_floor(total_ram_gib())));
    tracing::debug!(requested = size, effective, "dstorage: staging buffer size");
    if let Some(scheduler) = scheduler() {
        scheduler.lock().staging = effective;
    }
    S_OK
}

fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated name from the title.
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

static FACTORY_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),            // 0x18 (2020: queue creation)
    open_file as *const (),               // 0x20
    create_status_array as *const (),     // 0x28
    missing::<6> as *const (),            // 0x30 (2020: CPU affinity)
    missing::<7> as *const (),            // 0x38 (2020: debug flags)
    set_staging_buffer_size as *const (), // 0x40
    missing::<9> as *const (),
    create_queue as *const (), // 0x50
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

// Files.

struct File {
    /// This open's number, new for every open: the decoded zlib working set's key for the file
    /// ([`inflate_cache`]), so a file opened again (perhaps changed) is never answered from an
    /// earlier open's bytes. From vodka (skuza-oss/vodka, GPL-3.0-or-later) bc10254, v0.6.2 (2026-12-12).
    generation: u64,
    file: std::fs::File,
    /// Handles the workers read through, reopened from `file` and given
    /// back after each read. A synchronous handle runs one read at a time,
    /// so workers sharing `file` would wait for each other's reads.
    readers: Mutex<Vec<std::fs::File>>,
    /// No more handles are opened: `file` is on a drive that seeks (or one
    /// the host can't tell), or the host refused to reopen it. Reads that
    /// find `readers` empty go through `file`, one at a time as before.
    no_readers: AtomicBool,
    /// What the decoded-result store knows it by (`None`: its size and
    /// time could not be read; nothing of it is stored).
    id: Option<store::FileId>,
    /// The file's length, asked of the host once ([`File::len`]).
    len: std::sync::OnceLock<u64>,
    /// The title's path, kept for the file trace's request lines
    /// (`CMAC_TRACE_FILES`, 2026-12-19); `None` with the trace off.
    traced: Option<Box<str>>,
}

impl File {
    /// `seeks`: whether the drive under `file` pays for seeks (`None`: the
    /// host can't tell). Reads go side by side only where it's known not to.
    fn new(file: std::fs::File, seeks: Option<bool>, id: Option<store::FileId>) -> Self {
        // (each open its own generation, vodka bc10254, 2026-12-12)
        static NEXT_OPEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        File {
            generation: NEXT_OPEN.fetch_add(1, Ordering::Relaxed),
            file,
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(seeks != Some(false)),
            id,
            len: std::sync::OnceLock::new(),
            traced: None,
        }
    }

    // From LarpCity (larpcity/larp, GPL-3.0) #6267 3771517c8 (Yahia Kemari, after Lloyd Nicholson on #5914):
    // the range check asked the host for the file's length before every read; it is asked once and kept
    // (2026-12-12, round 8).
    /// The file's length: asked of the host at the first read and kept. The
    /// title's files are read-only archives, the same length while open;
    /// under Wine each ask is a wineserver round trip that the workers'
    /// reads queue on (about 1.7 ms a read with ten workers).
    fn len(&self) -> std::io::Result<u64> {
        if let Some(&len) = self.len.get() {
            return Ok(len);
        }
        let len = self.file.metadata()?.len();
        Ok(*self.len.get_or_init(|| len))
    }

    /// A handle of its own for one read: a returned one, else `file`
    /// reopened (`None` if the host refuses; read through `file` then).
    fn reader(&self) -> Option<std::fs::File> {
        if let Some(reader) = self.readers.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Some(reader);
        }
        if self.no_readers.load(Ordering::Relaxed) {
            return None;
        }
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, ReOpenFile};
        const GENERIC_READ: u32 = 0x8000_0000;
        // SAFETY: `file` is an open handle; the new one is ours alone.
        let handle = unsafe { ReOpenFile(self.file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, 0) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            if !self.no_readers.swap(true, Ordering::Relaxed) {
                tracing::debug!(error = %std::io::Error::last_os_error(), "dstorage: reopening a file failed");
            }
            return None;
        }
        // SAFETY: a handle we just opened and nobody else owns.
        let reader = unsafe { std::fs::File::from_raw_handle(handle) };
        low_io::bulk_reader(&reader);
        Some(reader)
    }
}

/// Whether the drive under `file` pays for seeks (a spinning disk), where
/// reads side by side could cost more seeks than they save. `None` if the
/// host can't tell.
fn seek_penalty(file: &std::fs::File) -> Option<bool> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFinalPathNameByHandleW, OPEN_EXISTING, VOLUME_NAME_GUID,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
        StorageDeviceSeekPenaltyProperty,
    };
    // `\\?\Volume{...}\the\path`: the volume is the part before the 4th `\`.
    let mut path = vec![0u16; 512];
    loop {
        // SAFETY: `path` holds `path.len()` characters.
        let n = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), path.len() as u32, VOLUME_NAME_GUID)
        } as usize;
        match n {
            0 => return None,
            n if n >= path.len() => path.resize(n + 1, 0),
            n => break path.truncate(n),
        }
    }
    let end = path.iter().enumerate().filter(|&(_, &c)| c == u16::from(b'\\')).nth(3)?.0;
    path.truncate(end);
    path.push(0);
    // SAFETY: a NUL-terminated path; no access is asked, only queries.
    let handle = unsafe {
        CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: a handle we just opened and nobody else owns; closed on drop.
    let volume = unsafe { std::fs::File::from_raw_handle(handle) };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut size = 0u32;
    // SAFETY: both buffers are the sizes passed; the call is synchronous.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of_val(&query) as u32,
            (&raw mut answer).cast(),
            size_of_val(&answer) as u32,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    (ok != 0 && size as usize >= size_of_val(&answer)).then_some(answer.IncursSeekPenalty)
}

static FILE_VTABLE: Methods<8> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<File> as *const (),
    release::<File> as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
]);

// Status arrays.

struct StatusArray {
    entries: Box<[AtomicI32]>,
    /// When the title first asked for each entry and was told it is pending
    /// ([`Lanes::polled_realtime`]): a hint for the workers' order, nothing
    /// the title sees. Empty, with no clock read, when that is switched off.
    /// From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later) 8c99259 and
    /// ab92a48, its #3791; ported 2026-12-22.
    first_poll: Box<[AtomicU64]>,
}

impl StatusArray {
    fn new(capacity: usize, track_polls: bool) -> Self {
        let tracked = if track_polls { capacity } else { 0 };
        Self {
            entries: (0..capacity).map(|_| AtomicI32::new(S_OK)).collect(),
            first_poll: (0..tracked).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Entry `index` is pending from now on; false if there is none.
    fn begin(&self, index: usize) -> bool {
        let Some(entry) = self.entries.get(index) else { return false };
        if let Some(first) = self.first_poll.get(index) {
            // Unique odd tokens tell the uses of an entry apart while it is
            // not asked for. A poll held up across a completion and the next
            // use must lose its exchange.
            static NEXT: AtomicU64 = AtomicU64::new(1);
            first.store(NEXT.fetch_add(2, Ordering::Relaxed), Ordering::Release);
        }
        entry.store(E_PENDING, Ordering::Release);
        true
    }

    fn result(&self, index: usize, now: impl FnOnce() -> u64) -> HRESULT {
        let Some(entry) = self.entries.get(index) else { return E_INVALIDARG };
        let Some(first) = self.first_poll.get(index) else { return entry.load(Ordering::Acquire) };
        let token = first.load(Ordering::Acquire);
        let result = entry.load(Ordering::Acquire);
        if result == E_PENDING && token & 1 != 0 {
            let at = now();
            if first.compare_exchange(token, at << 1, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                // The black box's polled-pending gauge, at the poll (review of waves 0-2).
                // The gauge takes the stamp back if the batch finished meanwhile (its last
                // pressure may have run already).
                cmac_gpu::blackbox::storage::first_polled(poll_instant(at), || entry.load(Ordering::SeqCst) == E_PENDING);
            }
        }
        result
    }
}

/// Microseconds since the first call, from 1 (0 is an entry never used).
fn poll_clock_us() -> u64 {
    1 + poll_clock_start().elapsed().as_micros() as u64
}

/// The poll clock's zero: a stamp `t` of [`poll_clock_us`] is `start + (t - 1)` µs.
fn poll_clock_start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// The instant of a poll stamp, with no clock read (the black box's pending-poll age).
fn poll_instant(stamp: u64) -> Instant {
    poll_clock_start() + std::time::Duration::from_micros(stamp.saturating_sub(1))
}

type Array = *mut Instance<StatusArray>;

/// The result of the requests before entry `index`: pending, the first
/// failure, or success.
extern "system" fn status_result(this: Array, index: u32) -> HRESULT {
    // SAFETY: an array we created and the title still holds.
    unsafe { &*this }.state.result(index as usize, poll_clock_us)
}

/// The title polls this (entry 0, a `Sleep(1)` loop) and never
/// reads the result itself.
extern "system" fn is_complete(this: Array, index: u32) -> bool {
    status_result(this, index) != E_PENDING
}

static STATUS_VTABLE: Methods<5> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<StatusArray> as *const (),
    release::<StatusArray> as *const (),
    is_complete as *const (),   // 0x18
    status_result as *const (), // 0x20
]);

// Queues.

/// A queue object: its lane in the scheduler.
struct Queue {
    id: u64,
    /// The lane's [`Lane::unsubmitted`], reached without the scheduler's lock.
    unsubmitted: Arc<Mutex<Batch>>,
}

impl Drop for Queue {
    fn drop(&mut self) {
        close_lane(self.id);
    }
}

type QueueRef = *const Instance<Queue>;

/// What the title has enqueued on a queue and not submitted, under a lock of
/// its own: the title fills batches of up to 4,095 requests, one call each,
/// and took the workers' lock for every one of them, behind every worker
/// that started or finished a read. Now it takes it once a batch, at its
/// Submit. From vodka 0.7.7 (skuza-oss/vodka, GPL-3.0-or-later, `Batch` as
/// v0.9.0 has it), ported 2026-12-22; `CMAC_DSTORAGE_OWN_LOCK=0` is the way
/// back. Locks are taken in the order lanes, batch, destinations.
struct Batch {
    commands: Vec<Command>,
    /// The commands that surely fit: the queue's room at its last submit,
    /// which only its own submits take up. Past it the enqueue counts again
    /// under the scheduler's lock.
    limit: usize,
    closed: bool,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Batch {}

/// This file's switches of 2026-12-22, each on unless `0`, `off`, `false` or
/// `no`, read once and said in the log.
struct Policy {
    /// `CMAC_DSTORAGE_BARRIER_PRIO`: [`Lanes::polled_realtime`].
    barrier_prio: bool,
    /// `CMAC_DSTORAGE_LAND_PROTECT`: a raised worker goes back to its
    /// priority before it takes the scheduler's lock ([`run_job`]).
    land_protect: bool,
    /// `CMAC_DSTORAGE_OWN_LOCK`: [`Batch`], and workers woken once the
    /// scheduler's lock is free ([`Scheduler::submit`]).
    own_lock: bool,
    /// `CMAC_DSTORAGE_SPARES`: buffers used again ([`scratch`],
    /// `inflate_cache::Spares`).
    reuse: bool,
    /// `CMAC_DSTORAGE_STORE_YIELD`: the store's writer waits for a quiet
    /// moment (`store::yields`).
    store_yield: bool,
    /// `CMAC_LOG_STORAGE`: the minute's line ([`minute`]).
    minute: bool,
}

fn on_unless_off(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

impl Policy {
    fn from_env(get: impl Fn(&str) -> Option<String>) -> Self {
        let on = |name: &str| on_unless_off(get(name).as_deref());
        Self {
            barrier_prio: on("CMAC_DSTORAGE_BARRIER_PRIO"),
            land_protect: on("CMAC_DSTORAGE_LAND_PROTECT"),
            own_lock: on("CMAC_DSTORAGE_OWN_LOCK"),
            reuse: on("CMAC_DSTORAGE_SPARES"),
            store_yield: on("CMAC_DSTORAGE_STORE_YIELD"),
            minute: on("CMAC_LOG_STORAGE"),
        }
    }
}

fn policy() -> &'static Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    POLICY.get_or_init(|| {
        let policy = Policy::from_env(|name| std::env::var(name).ok());
        tracing::info!(
            barrier_prio = policy.barrier_prio,
            land_protect = policy.land_protect,
            own_lock = policy.own_lock,
            spares = policy.reuse,
            store_yield = policy.store_yield,
            minute = policy.minute,
            "DirectStorage: streaming (CMAC_DSTORAGE_BARRIER_PRIO, _LAND_PROTECT, _OWN_LOCK, _SPARES, _STORE_YIELD, \
             CMAC_LOG_STORAGE; 0 turns one off)"
        );
        policy
    })
}

/// Every queue's requests, run by a pool of workers.
struct Scheduler {
    lanes: Mutex<Lanes>,
    /// Where the reads under way write ([`destination_in_flight`]), shared
    /// with [`Lanes::destinations`]: the pager asks under its own lock, and
    /// is not to wait for the workers'.
    destinations: Arc<Mutex<destinations::Destinations>>,
    /// How many reads by address are enqueued and not landed (`destinations`),
    /// readable without the lock ([`Scheduler::destination_in_flight`]).
    /// (Merged 2026-12-22: both stand. This count answers "none at all" with no lock; where there
    /// is one, the index is asked under its own lock, above.)
    active_destinations: std::sync::Arc<AtomicUsize>,
    /// Requests to start, or staging space freed.
    work: Condvar,
    /// A request finished (for full queues and `close`).
    finished: Condvar,
    /// Workers that started; zero when every spawn failed, so
    /// [`scheduler`] reports none instead of queueing work no worker runs.
    workers_started: AtomicUsize,
}

/// Priority weights per class (low, normal, high and real-time), as the
/// console's: about 10x per level, counted against request sizes.
const PRIORITY_CLASSES: usize = 4;
const COST: [u64; PRIORITY_CLASSES] = [1000, 100, 10, 1];
/// The console's default staging buffer.
const STAGING: u64 = 32 << 20;
/// Maximum smaller requests that may bypass a blocked minimum-virtual-time
/// winner before `Lanes::start` pauses bypasses so in-flight staging drains.
const MAX_HOL_BYPASS: usize = 4;

/// The last reads of a batch the title already waits for go first
/// ([`Lanes::polled_realtime`]): once it has asked for this long, with at
/// most this many reads left, and at most this many times in a row before the
/// queue whose turn it was has one. From vodka v0.9.0 (skuza-oss/vodka,
/// GPL-3.0-or-later) 8c99259, ab92a48 and c4a8763, its #3791, on by default
/// there; ported 2026-12-22 (`CMAC_DSTORAGE_BARRIER_PRIO`).
const BARRIER_AGE_US: u64 = 50_000;
const BARRIER_TAIL: usize = 32;
const MAX_BARRIER_OVERRIDES: u8 = 3;

#[derive(Clone, Copy)]
struct BlockedWinner {
    lane: u64,
    seq: u64,
    bypasses: usize,
}

struct Lanes {
    lanes: HashMap<u64, Lane>,
    destinations: Arc<Mutex<destinations::Destinations>>,
    /// [`Policy::barrier_prio`], and how often in a row it chose the read.
    barrier_prio: bool,
    barrier_overrides: u8,
    /// What the minute's line says.
    minute: Minute,
    next_id: u64,
    /// Submission order over all queues.
    next_seq: u64,
    /// Bytes of staging held by running requests, and the limit.
    staged: u64,
    staging: u64,
    /// A start waited for staging space since the last finish.
    starved: bool,
    /// Workers waiting for work ([`wakes_for`]).
    idle: usize,
    /// Blocked minimum-virtual-time winner and its bypass count for HoL fairness.
    blocked: Option<BlockedWinner>,
    /// Weighted round robin: each class's virtual time (bytes × cost), and
    /// the time of the last start; within a class, the lane clock of the
    /// last start.
    clock: [u64; PRIORITY_CLASSES],
    now: u64,
    lane_now: [u64; PRIORITY_CLASSES],
}

/// A queue's requests in the scheduler.
struct Lane {
    class: usize,
    capacity: usize,
    /// Bytes started, for round robin among the lanes of a class.
    clock: u64,
    /// Enqueued, not yet submitted.
    unsubmitted: Arc<Mutex<Batch>>,
    /// Submitted, by sequence number: reads not started (with when they
    /// were submitted, and their destination: [`Command::Read`]), status
    /// entries not written, reads running, and failures not yet reported.
    reads: VecDeque<(u64, QueuedRequest, Submitted, Option<Destination>)>,
    statuses: VecDeque<(u64, Status)>,
    /// Reads running, each with its destination range if it names an
    /// address ([`Request::address_destination`]).
    running: BTreeMap<u64, Option<(usize, usize)>>,
    failures: BTreeMap<u64, HRESULT>,
}

// SAFETY: requests point into title memory and our own objects; file sources
// and status arrays count their references atomically, and title buffers stay
// valid until the title has seen them complete.
unsafe impl Send for Lane {}

/// A read a worker runs.
/// When a read was submitted: the diagnostics' stamp, and the instant the
/// starvation guard ages it by ([`starvation_guard`], 2026-12-20).
#[derive(Clone, Copy)]
struct Submitted {
    stamp: Stamp,
    at: Instant,
}

struct Job {
    lane: u64,
    /// The lane's priority class and when the read was submitted, for the
    /// starvation guard ([`urgent_read`]).
    class: usize,
    at: Instant,
    seq: u64,
    request: QueuedRequest,
    /// Its destination ([`Command::Read`]), taken when it has run.
    into: Option<Destination>,
    staging: u64,
    queued: Stamp,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Job {}

#[cfg(windows)]
fn total_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is initialized to the struct size and Windows fills the buffer.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some(mem.ullTotalPhys >> 30)
}

#[cfg(not(windows))]
fn total_ram_gib() -> Option<u64> {
    None
}

#[cfg(windows)]
fn available_physical_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is initialized to the struct size and Windows fills the buffer.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some(mem.ullAvailPhys >> 30)
}

#[cfg(not(windows))]
fn available_physical_ram_gib() -> Option<u64> {
    None
}

/// Installed-memory tier cap for the default DirectStorage worker policy.
fn memory_cap(ram_gib: Option<u64>) -> usize {
    match ram_gib {
        Some(gb) if gb <= 16 => 4,
        Some(gb) if gb <= 24 => 6,
        Some(gb) if gb <= 32 => 12,
        Some(gb) if gb <= 64 => 16,
        Some(_) => 24,
        None => 8,
    }
}

fn available_memory_cap(available_gib: Option<u64>) -> usize {
    match available_gib {
        Some(gb) if gb < 2 => 1,
        Some(gb) if gb < 4 => 2,
        Some(gb) if gb < 8 => 4,
        _ => usize::MAX,
    }
}

/// Default DirectStorage worker counts are bounded by installed and available RAM.
///
/// Unset `CMAC_DSTORAGE_WORKERS` shares system RAM with concurrent host
/// D3D12 pipeline compilation (~400–600 MiB working set per compile worker),
/// DirectStorage staging (`STAGING` = 32 MiB by default), per-worker decode
/// allocations and thread stacks. The installed-memory tiers are 4 workers
/// up to 16 GiB, 6 up to 24 GiB, 12 up to 32 GiB, 16 up to 64 GiB, 24 above,
/// or 8 when unknown. `GlobalMemoryStatusEx` rounds `ullTotalPhys >> 30` down,
/// so 16/24/32/64 GiB hosts typically report 15/23/31/63 GiB.
///
/// A second cap uses currently available physical RAM at first scheduler use:
/// 1 worker below 2 GiB, 2 below 4 GiB, and 4 below 8 GiB. If that query fails,
/// the installed-memory cap remains in effect. Workers run at
/// `THREAD_PRIORITY_NORMAL` (`CMAC_DSTORAGE_PRIORITY=below`: below normal; [`worker_priority`], 2026-12-11,
/// vodka 79a6612 #185). Explicit `CMAC_DSTORAGE_WORKERS` /
/// `DARNER_DSTORAGE_WORKERS` overrides stay uncapped by RAM (`clamp(1, 64)`).
fn dstorage_workers_for(
    ram_gib: Option<u64>,
    available_gib: Option<u64>,
    parallelism: usize,
) -> usize {
    parallelism
        .max(1)
        .min(memory_cap(ram_gib))
        .min(available_memory_cap(available_gib))
}

/// Two switches of vodka v0.9.0, both off there (2026-12-22): decoded blocks
/// given back while memory is short (on here), and a smaller pool on up to 16
/// threads (off here too unless asked).
mod reclaim;
mod topology;

/// The scheduler, with its workers started on first use; `None` if not
/// even one worker could start.
fn scheduler() -> Option<&'static Scheduler> {
    static SCHEDULER: OnceLock<Option<Scheduler>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let scheduler = SCHEDULER
        .get_or_init(|| {
            // (Merged 2026-12-22: `Scheduler::new` takes the count of reads by address from the lanes' index.)
            let staging = staging_override().unwrap_or_else(|| staging_floor(total_ram_gib()));
            Some(Scheduler::new(Lanes::new(staging, policy().barrier_prio), 0))
        })
        .as_ref()?;
    STARTED.call_once(|| {
        let parallelism = std::thread::available_parallelism().map_or(4, |n| n.get());
        let ram_gib = total_ram_gib();
        let available_gib = available_physical_ram_gib();
        let v2 = topology::asked();
        let default_workers = dstorage_workers_for(ram_gib, available_gib, parallelism)
            .min(topology::cap(v2, parallelism, crate::modules::placement::cores_bg()));
        let workers = std::env::var("CMAC_DSTORAGE_WORKERS")
            .or_else(|_| std::env::var("DARNER_DSTORAGE_WORKERS"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .map(|n| n.clamp(1, 64))
            .unwrap_or(default_workers);
        // 2026-12-20. The starvation guard (vodka 0.8.1, 16e2d10): the
        // automatic pool on 12 threads or fewer, with no dedicated
        // background cores and no worker count or priority asked for.
        let guard = starvation_guard(
            std::env::var("CMAC_DSTORAGE_STARVATION_GUARD").ok().as_deref(),
            topology::guard_threads(v2, parallelism),
            crate::modules::placement::cores_bg(),
            std::env::var_os("CMAC_DSTORAGE_WORKERS").is_some()
                || std::env::var_os("DARNER_DSTORAGE_WORKERS").is_some()
                || std::env::var_os("CMAC_DSTORAGE_PRIORITY").is_some(),
        );
        let started = (0..workers)
            .filter(|i| {
                std::thread::Builder::new()
                    .name(format!("dstorage {i}"))
                    .spawn(move || {
                        // On the spare cores with `CMAC_CORES_BG=1` (nothing otherwise). From
                        // MiniXS (Androtim/MiniXS, GPL-3.0-or-later) c057e8c (v2.1.3-rc.1, its
                        // issue #607), 2026-12-11.
                        crate::modules::placement::background_thread();
                        work(scheduler, guard);
                    })
                    .is_ok()
            })
            .count();
        // Upstream LarpCity #4373 (f13fbbd0, taken 2026-12-10): the count of workers
        // that started, so `scheduler()` gives none when no worker runs.
        scheduler.workers_started.store(started, Ordering::Release);
        // The learning plan's Phase 0 (2026-12-23): the streaming measured in this run (AMD only).
        let amd = cmac_gpu::hwinfo::amd_card();
        let measured = measure_on(policy().minute, amd, || cmac_gpu::new_work::on_before_host(cmac_gpu::new_work::Part::Library));
        cmac_gpu::blackbox::storage::set_active(measured, amd);
        cmac_gpu::blackbox::storage::set_polls_followed(policy().barrier_prio);
        if measured {
            minute::set_workers(started);
            cmac_gpu::blackbox::storage::on_ticks(minute::bb_minute, minute::bb_ten_seconds);
        }
        tracing::info!(
            measured,
            card = if amd { "amd" } else { "other" },
            "DirectStorage: streaming measured for the black box and the minute's work line (an AMD card, or the \
             library on by CMAC_NVIDIA_NEW_WORK; CMAC_LOG_STORAGE=0 turns it off)"
        );
        tracing::debug!(
            workers = started,
            default_workers,
            installed_ram_gib = ?ram_gib,
            available_physical_ram_gib = ?available_gib,
            "dstorage: workers"
        );
        #[cfg(feature = "diagnostics")]
        cmac_gpu::on_report(stats::report);
    });
    available(scheduler)
}

/// Whether the streaming is measured in this run (the learning plan's Phase 0, 2026-12-23):
/// the minute's line on (`CMAC_LOG_STORAGE` not `0`), and an AMD card, or the learning library
/// on (on another card only by `CMAC_NVIDIA_NEW_WORK`). On NVIDIA nothing new runs. Decided
/// once where the workers start; `cmac_gpu::blackbox::storage::active` is the answer after.
fn measure_on(minute: bool, amd: bool, library: impl FnOnce() -> bool) -> bool {
    minute && (amd || library())
}

/// The scheduler itself once a worker runs; none when none started, so
/// requests fail instead of waiting on `finished` for a worker that never ran.
fn available(scheduler: &'static Scheduler) -> Option<&'static Scheduler> {
    (scheduler.workers_started.load(Ordering::Acquire) > 0).then_some(scheduler)
}

/// `CMAC_DSTORAGE_FAST_EMPTY_PROBE` (on unless `0`, `off`, `false` or `no`).
fn fast_empty_probe(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

impl Scheduler {
    fn new(lanes: Lanes, workers_started: usize) -> Self {
        // (Merged 2026-12-22: the index's own count, which its `add` and `remove` keep. Taken in
        // a statement of its own: the index's lock is let go before `lanes` moves.)
        let active_destinations = lock_destinations(&lanes.destinations).active.clone();
        Self {
            destinations: lanes.destinations.clone(),
            active_destinations,
            lanes: Mutex::new(lanes),
            work: Condvar::new(),
            finished: Condvar::new(),
            workers_started: AtomicUsize::new(workers_started),
        }
    }

    /// Whether a read not landed writes in `[at, at + len)`. `fast`: with no such read at all it
    /// answers without any lock. From LARP More Better v0.8.1 (82a3657,
    /// GPL-3.0-or-later), `crates/larp-hle/src/modules/dstorage.rs`, with its default; 2026-12-22.
    /// Merged the same day with vodka v0.9.0's port: where there is such a read, the index is asked
    /// under its own lock and not the storage workers' (`CMAC_DSTORAGE_OWN_LOCK=0`: behind theirs).
    fn destination_in_flight(&self, at: usize, len: usize, fast: bool) -> bool {
        // Enqueue publishes under the index's lock before the address can be used.
        // A zero after the last removal also acquires the completed writes.
        if fast && self.active_destinations.load(Ordering::Acquire) == 0 {
            return false;
        }
        // (`CMAC_DSTORAGE_OWN_LOCK=0`: behind the workers' lock, as before.)
        let _workers = (!policy().own_lock).then(|| self.lock());
        lock_destinations(&self.destinations).meets(at, len)
    }

    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn lock_batch(batch: &Mutex<Batch>) -> MutexGuard<'_, Batch> {
    batch.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a read of the title's waits for a worker or runs: the store's
/// writer asks (`store::yields`).
fn reads_under_way() -> bool {
    scheduler().is_some_and(|s| s.lock().lanes.values().any(|l| !l.reads.is_empty() || !l.running.is_empty()))
}

/// Keeps BCPack requests' decoded bytes in `dir` (a folder of the cache)
/// across runs ([`store`]).
pub fn use_cache(dir: std::path::PathBuf) {
    // The learning library (the learning plan's A1): its one gate, read once here, before the
    // host device (on an NVIDIA card held off until tested; CMAC_LIBRARY, CMAC_NVIDIA_NEW_WORK).
    let library = cmac_gpu::new_work::on_before_host(cmac_gpu::new_work::Part::Library);
    // The area map (A3) keeps its file beside the store's; it only notes the folder here.
    area::open(dir.clone(), library);
    store::open(dir, library);
}

/// Whether the learning library's area map wants to know if the camera can be read (the
/// library is on in this run).
pub fn area_wanted() -> bool {
    area::wanted()
}

/// Before the title runs, with the library on: whether this build's camera can be read
/// (`build_hex`: the title's hash). With it, the area map (A3) and the loading ahead (A4)
/// start on one background thread, `cmac-library`; without it neither runs.
pub fn camera_known(known: bool, build_hex: &str) {
    area::camera_known(known, build_hex);
}

/// The learning library's last words at the end of a run, before the black box stops: the
/// area map's last fold and save and the loading ahead's last minute (event 899, 900, 902),
/// then its learning flushed and `<cache>\learning.txt` written (nothing with the library off);
/// the streaming's last windows (480, 898, 903) where it is measured.
pub fn library_at_exit() {
    area::end_of_run();
    store::at_exit();
    minute::bb_last();
}

/// Adds a part's `key=value` lines (counts only) to the learning status file
/// `<cache>\learning.txt` that the launcher reads: the area map's, the tuning's.
pub fn add_learning_status(hook: fn(&mut Vec<(&'static str, String)>)) {
    store::add_status_hook(hook);
}

/// Requests waiting for a worker and running, over every queue.
#[cfg(feature = "diagnostics")]
fn depth_now() -> (usize, usize) {
    let Some(scheduler) = scheduler() else {
        return (0, 0);
    };
    let lanes = scheduler.lock();
    lanes
        .lanes
        .values()
        .fold((0, 0), |(w, r), l| (w + l.reads.len(), r + l.running.len()))
}

/// `CMAC_DSTORAGE_PRIORITY`: the workers' thread priority. `below` (the
/// default until 2026-12-11) keeps decompression below the title's threads;
/// `normal` is MiniXS's value (Androtim/MiniXS, GPL-3.0-or-later, b33d725,
/// its #501, "DirectStorage priority fixes"), which says below-normal
/// workers are starved behind normal-priority threads on a 6-core
/// processor, so the world and its animations stream in late there. The
/// default stayed below normal then, since vodka took MiniXS's value and went
/// back to below-normal in its 0.5.1 (f57e5a4) with its pacing fixes; the
/// switch was for trying it where loading is slow on six cores (2026-12-10).
///
/// 2026-12-11: the default is normal now. Vodka went back to normal in its 0.5.3 (skuza-oss/vodka,
/// GPL-3.0-or-later, 79a6612, its issue #185: audio and world streaming slowed on busy processors, while its
/// audio threads stay at highest / time critical), and the in-world one-second hitches seen here had no
/// pipeline work behind them while the card sat underused: with the title's threads uncapped
/// (`CMAC_TITLE_PRIORITY_MAX`) on a 16-thread processor, below-normal decompression can starve. A fix, so on
/// every card. `below` is the way back to below normal; `normal`, unset or anything else is normal.
#[cfg(windows)]
fn worker_priority(value: Option<&str>) -> i32 {
    use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("below") => THREAD_PRIORITY_BELOW_NORMAL,
        _ => THREAD_PRIORITY_NORMAL,
    }
}

/// 2026-12-20. `CMAC_DSTORAGE_STARVATION_GUARD` (on unless 0/off/false/no):
/// on a shared processor of 12 threads or fewer, the first worker raises
/// itself above normal for a read that waited 25 ms (8 ms for a high or
/// real-time queue), so streaming is not starved behind the title's
/// threads, and goes back after it. Only the automatic pool: a worker
/// count or priority asked for, or dedicated background cores, keep theirs.
/// From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later) 16e2d10, its
/// 6C/12T DirectStorage starvation guard.
fn starvation_guard(value: Option<&str>, threads: usize, background: bool, explicit: bool) -> bool {
    !explicit && threads <= 12 && !background && on_unless_off(value)
}

/// Whether a read of priority `class` that waited `age` is urgent for the
/// guard ([`starvation_guard`]).
fn urgent_read(class: usize, age: Duration) -> bool {
    age >= Duration::from_millis(25) || class >= 2 && age >= Duration::from_millis(8)
}

/// The one worker that holds the guard: the first to start.
static GUARD_TAKEN: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn set_priority(priority: i32) -> bool {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
    // SAFETY: the pseudo-handle is this worker.
    unsafe { SetThreadPriority(GetCurrentThread(), priority) != 0 }
}

/// A worker: runs the next read of the most deserving queue.
fn work(scheduler: &'static Scheduler, guard: bool) {
    let guard = guard && !GUARD_TAKEN.swap(true, Ordering::Relaxed);
    #[cfg(windows)]
    let base: i32;
    #[cfg(windows)]
    {
        // (`CMAC_DSTORAGE_PRIORITY`: MiniXS b33d725, 2026-12-10. 2026-12-11: unset is normal, `below` the way
        // back, vodka 79a6612 (#185); said once in the log.)
        static PRIORITY: OnceLock<i32> = OnceLock::new();
        let priority = *PRIORITY.get_or_init(|| {
            let value = std::env::var("CMAC_DSTORAGE_PRIORITY").ok();
            let priority = worker_priority(value.as_deref());
            tracing::info!(priority, asked = value.as_deref().unwrap_or(""), "DirectStorage: worker thread priority (CMAC_DSTORAGE_PRIORITY)");
            priority
        });
        base = priority;
        // SAFETY: pseudo-handle is valid for the current thread; the priority picked above.
        unsafe {
            windows_sys::Win32::System::Threading::SetThreadPriority(
                windows_sys::Win32::System::Threading::GetCurrentThread(),
                priority,
            );
        }
    }
    let mut lanes = scheduler.lock();
    loop {
        // (`mut` dropped 2026-12-11, round 5 upstream sync: LarpCity #4371 (4c51d532) runs the job in
        // `run_job`, under `catch_unwind`, so a panicking request fails instead of losing this worker.)
        let Some(job) = lanes.start() else {
            lanes.idle += 1;
            lanes = scheduler.work.wait(lanes).unwrap_or_else(|e| e.into_inner());
            lanes.idle -= 1;
            continue;
        };
        drop(lanes);
        #[cfg(windows)]
        let boosted = guard
            && urgent_read(job.class, job.at.elapsed())
            && set_priority(windows_sys::Win32::System::Threading::THREAD_PRIORITY_ABOVE_NORMAL);
        #[cfg(windows)]
        let lower = || {
            if boosted {
                set_priority(base);
            }
        };
        #[cfg(not(windows))]
        let lower = || ();
        // The boost holds through the landing, which queues the texture's
        // copy, and ends before the lock every worker and the title take: a
        // change of priority is a call into the system. (vodka v0.9.0,
        // skuza-oss/vodka, GPL-3.0-or-later, 8c99259's `land_read`: there the
        // landing was at the ordinary priority before; here it never was.
        // Its two further changes of priority around the short lock that
        // returns the staging are left out. 2026-12-22.)
        let before_lock = policy().land_protect;
        lanes = run_job(scheduler, job, execute, cmac_gpu::mips::landed, || {
            if before_lock {
                lower();
            }
        });
        if !before_lock {
            lower();
        }
        if let Some(said) = lanes.minute.due() {
            drop(lanes);
            said.say();
            // (Where the streaming is measured: the minute's work line beside it, Phase 0.)
            if cmac_gpu::blackbox::storage::active() {
                minute::work_line(scheduler.workers_started.load(Ordering::Relaxed));
            }
            lanes = scheduler.lock();
        }
    }
}

/// Runs one started job to its finish: the request, the early staging
/// release for a buffer destination, the mip landing, then `finish`.
/// A panic in the request or the landing fails the request
/// ([`WORKER_PANICKED`]) instead of killing this worker, after whose
/// death no job of its running ones would finish: their staging would
/// never be freed, their status never written, and their lane never
/// closed. So `finish` runs on every path, and the job's staging is
/// released exactly once on each of them: either the early
/// [`Lanes::release_staging`] takes it (zeroing `job.staging`, so
/// `finish` subtracts nothing), or `finish` subtracts it; `finish`
/// also removes the job from its lane's `running` set, once.
///
/// `landed_all` is called once the landing is done, before the lock is taken
/// for `finish` (a raised worker lowers itself there, [`work`]).
///
/// Returns the lock `finish` left held, which `work` takes its next
/// job under.
fn run_job<'a>(
    scheduler: &'a Scheduler,
    mut job: Job,
    execute: fn(&Request, Option<&Destination>) -> Result<Served, HRESULT>,
    landed: fn(Destination, bool),
    landed_all: impl FnOnce(),
) -> MutexGuard<'a, Lanes> {
    stats::started(job.queued, job.at);
    let mut result = execute_guarded(&job, execute);
    // Release source staging budget before synchronous mip landing so another
    // queued read can enter staging without waiting on GPU upload scheduling.
    if matches!(job.into, Some(Destination::Buffer(_))) && job.staging > 0 {
        let mut lanes = scheduler.lock();
        lanes.release_staging(&mut job);
        if std::mem::take(&mut lanes.starved) {
            scheduler.work.notify_all();
        }
    }
    // A read into a mip handle's transient buffer: its bytes are in
    // (or failed), and the buffer it completes is detiled and its copy
    // queued here, before the status entry after it is written
    // (`Lanes::finish`): a view the title writes after the status never
    // names a level whose copy is not queued. Its hold on the buffer's
    // memory goes with it.
    let buffer = matches!(job.into, Some(Destination::Buffer(_)));
    let landed_panicked = match job.into.take() {
        Some(into) => {
            // (The landing and its CPU rearranging timed apart where the streaming is measured.)
            let panicked = stats::timed(Phase::Land, || landed_guarded(&job, into, result.is_ok(), landed));
            if buffer {
                stats::landed_detile(cmac_gpu::mips::take_detile_ns());
            }
            panicked
        }
        None => false,
    };
    if landed_panicked && result.is_ok() {
        result = Err(WORKER_PANICKED);
    }
    stats::finished(&job.request, *result.as_ref().unwrap_or(&Served::Failed), job.at, buffer);
    // Release the file handle before taking the scheduler lock and before
    // `Lanes::finish` publishes status completion.
    job.request.release_file();
    landed_all();
    let mut lanes = scheduler.lock();
    lanes.finish(&job, result.map(drop));
    if std::mem::take(&mut lanes.starved) {
        scheduler.work.notify_all();
    }
    scheduler.finished.notify_all();
    lanes
}

/// `execute` with its panic caught: the request fails
/// ([`WORKER_PANICKED`], said here) and this worker lives to its
/// `finish` in [`run_job`]. The request runs without the scheduler
/// lock held and the job is only read, so unwinding out of it leaves
/// nothing of the scheduler's locked or borrowed. It costs nothing
/// when the request returns: `catch_unwind` consults the unwind
/// table only on a panic.
fn execute_guarded(
    job: &Job,
    execute: fn(&Request, Option<&Destination>) -> Result<Served, HRESULT>,
) -> Result<Served, HRESULT> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(&job.request, job.into.as_ref()))) {
        Ok(result) => result,
        Err(payload) => {
            tracing::error!(
                lane = job.lane,
                seq = job.seq,
                options = format_args!("{:#x}", job.request.options),
                offset = job.request.offset,
                source_size = job.request.source_size,
                destination_size = job.request.destination_size,
                intermediate_size = job.request.intermediate_size,
                tag = job.request.tag,
                name = text(job.request.name),
                panic = panic_text(&*payload),
                hr = format_args!("{:#010x}", WORKER_PANICKED as u32),
                "dstorage: request panicked; failing it and keeping the worker"
            );
            Err(WORKER_PANICKED)
        }
    }
}

/// `cmac_gpu::mips::landed` with its panic caught (and said): whether
/// it panicked. As in [`execute_guarded`], no scheduler lock is held.
fn landed_guarded(job: &Job, into: Destination, ok: bool, landed: fn(Destination, bool)) -> bool {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| landed(into, ok))) {
        Ok(()) => false,
        Err(payload) => {
            tracing::error!(
                lane = job.lane,
                seq = job.seq,
                ok,
                destination_size = job.request.destination_size,
                name = text(job.request.name),
                panic = panic_text(&*payload),
                hr = format_args!("{:#010x}", WORKER_PANICKED as u32),
                "dstorage: landing a read panicked; failing the request and keeping the worker"
            );
            true
        }
    }
}

/// A caught panic's message, for the log.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown".to_owned()
    }
}

/// `CMAC_DSTORAGE_ORDER=oldest` (the default since 2026-12-10, as Mudskipper's
/// is, at the user's word: "turn on all reccomened switches ... less
/// hitches"; `fair` or `0`: the lane that started the fewest bytes first,
/// as before and upstream; from Mudskipper's
/// `MUD_DSTORAGE_ORDER`, engine exchange §4.3): the workers start the reads
/// of queues of one priority oldest submitted first, not the queue that has
/// started the fewest bytes first. The title's sixteen to thirty-two queues
/// are the slots of one batch ring, which it retires in order (it asks the
/// oldest batch whether it is done and stops at the first that is not): a
/// batch done before an older one is not seen until that one is, and sharing
/// the workers fairly between batches in flight made every one finish late
/// when the workers were all busy. (Mudskipper also starts each batch's
/// costliest reads first; not ported.)
fn order_oldest() -> bool {
    static OLDEST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OLDEST.get_or_init(|| {
        let on = order_oldest_by(std::env::var("CMAC_DSTORAGE_ORDER").ok().as_deref());
        if on {
            tracing::info!("DirectStorage: reads start oldest submitted first (CMAC_DSTORAGE_ORDER=oldest)");
        }
        on
    })
}

/// [`order_oldest`] from the switch's text: oldest first unless `fair` or
/// `0` (2026-12-10).
fn order_oldest_by(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("fair" | "0"))
}

fn lock_destinations(of: &Mutex<destinations::Destinations>) -> MutexGuard<'_, destinations::Destinations> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads submitted and not started, over every queue, as `publish_pressure` last counted them
/// (under the scheduler's lock): the loading ahead's "a game read waits" (A4, 2026-12-23).
static READS_WAITING: AtomicUsize = AtomicUsize::new(0);

impl Lanes {
    /// 2026-12-22, vodka v0.9.0 `publish_pressure` and `queued_pressure` (skuza-oss/vodka, GPL-3.0-or-later):
    /// what the list translators' limits go by while the streaming is behind. Called with the scheduler locked;
    /// two numbers, no call into the device and no second lock.
    ///
    /// The one source of the waiting and running counts (review A A4-2): where the streaming
    /// is measured (Phase 0, AMD only) the black box gets them too, with the oldest batch the
    /// title polled that is still pending (one load a lane).
    fn publish_pressure(&self) {
        let measured = cmac_gpu::blackbox::storage::active();
        let (mut waiting, mut oldest) = (0, None::<Instant>);
        let (mut running, mut polled) = (0, None::<u64>);
        for lane in self.lanes.values() {
            if let Some((_, _, submitted, _)) = lane.reads.front() {
                waiting += lane.reads.len();
                oldest = Some(oldest.map_or(submitted.at, |o| o.min(submitted.at)));
            }
            if measured {
                running += lane.running.len();
                if let Some(first) = lane.statuses.iter().filter_map(|(_, s)| s.first_poll()).min() {
                    polled = Some(polled.map_or(first, |p| p.min(first)));
                }
            }
        }
        cmac_gpu::list::update_dstorage_pressure(waiting, oldest);
        // The loading ahead (A4) yields while a game read waits for a worker.
        READS_WAITING.store(waiting, Ordering::Relaxed);
        if measured {
            cmac_gpu::blackbox::storage::pressure(waiting, running, oldest, polled.map(poll_instant));
        }
    }

    fn new(staging: u64, barrier_prio: bool) -> Self {
        Self {
            lanes: HashMap::new(),
            destinations: Default::default(),
            barrier_prio,
            barrier_overrides: 0,
            minute: Minute::new(policy().minute),
            next_id: 0,
            next_seq: 0,
            staged: 0,
            staging,
            starved: false,
            idle: 0,
            blocked: None,
            clock: [0; PRIORITY_CLASSES],
            now: 0,
            lane_now: [0; PRIORITY_CLASSES],
        }
    }

    /// The real-time queue with the last few reads of the batch the title has
    /// waited for longest, if it has waited [`BARRIER_AGE_US`]: those reads
    /// are all that holds the title up, and finishing them first shortens
    /// that wait and lengthens none it has begun. Only the reads at the front
    /// of a queue can start. Those behind its first status entry neither help
    /// that entry nor count as its tail. The clock is read once, and only
    /// when there is such a queue. (vodka v0.9.0: [`BARRIER_AGE_US`].)
    fn polled_realtime(&self, fits: impl Fn(u64) -> bool, now: impl FnOnce() -> u64) -> Option<u64> {
        let (first, _, id) = self
            .lanes
            .iter()
            .filter_map(|(&id, lane)| {
                if lane.class != PRIORITY_CLASSES - 1 {
                    return None;
                }
                let (seq, request, ..) = lane.reads.front()?;
                let (barrier, status) = lane.statuses.front()?;
                if seq >= barrier
                    || lane.reads.get(BARRIER_TAIL).is_some_and(|r| r.0 < *barrier)
                    || !fits(staging_bytes(request))
                {
                    return None;
                }
                Some((status.first_poll()?, *seq, id))
            })
            .min()?;
        (now().saturating_sub(first) >= BARRIER_AGE_US).then_some(id)
    }

    /// Starts the next read of the class with the least virtual time, from
    /// its lane that has started the fewest bytes (with [`order_oldest`]: its
    /// lane with the oldest submitted read), if the staging buffer has room
    /// for it (or nothing else holds any). If the winning lane's
    /// front request exceeds remaining staging, allows up to `MAX_HOL_BYPASS`
    /// smaller front requests from other lanes to bypass, then pauses bypasses
    /// until in-flight staging drains enough for the blocked winner (or
    /// `staged == 0` for oversized requests).
    ///
    /// A real-time queue's turn may go to the queue the title waits for
    /// ([`Lanes::polled_realtime`]); never one of another class, nor that of
    /// a request that waited for staging space and has it now.
    fn start(&mut self) -> Option<Job> {
        self.start_with_clock(poll_clock_us)
    }

    fn start_with_clock(&mut self, now: impl FnOnce() -> u64) -> Option<Job> {
        if let Some(blocked) = self.blocked {
            let still_front = self
                .lanes
                .get(&blocked.lane)
                .and_then(|l| l.reads.front())
                .is_some_and(|(seq, ..)| *seq == blocked.seq);
            if !still_front {
                self.blocked = None;
            }
        }

        let clock = self.clock;
        let staged = self.staged;
        let staging = self.staging;
        // With `CMAC_DSTORAGE_ORDER=oldest` ([`order_oldest`], ours, the
        // default since 2026-12-10): within the class, the oldest submitted read first, not
        // the lane that started the fewest bytes (kept in the R5-3 merge,
        // 2026-12-07).
        let oldest = order_oldest();
        let key = |l: &Lane, seq: u64| {
            (clock[l.class], l.class, if oldest { seq } else { l.clock }, if oldest { 0 } else { seq })
        };
        let fits = |bytes: u64| staged == 0 || staged.saturating_add(bytes) <= staging;

        let (_, winner_id, winner_seq, winner_staging) = self
            .lanes
            .iter()
            .filter_map(|(&id, l)| {
                let (seq, req, _, _) = l.reads.front()?;
                Some((key(l, *seq), id, *seq, staging_bytes(req)))
            })
            .min_by_key(|&(k, _, _, _)| k)?;

        // Bytes the winner's queue had started, when another goes in its
        // place: new arrivals still begin where it stands.
        let mut arrival_floor = None;
        let id = if fits(winner_staging) {
            let was_blocked = self.blocked.is_some_and(|b| b.seq == winner_seq);
            if was_blocked {
                self.blocked = None;
            }
            let mut id = winner_id;
            if self.barrier_prio && self.lanes[&winner_id].class == PRIORITY_CLASSES - 1 {
                let waited_for = if was_blocked || self.barrier_overrides >= MAX_BARRIER_OVERRIDES {
                    None
                } else {
                    self.polled_realtime(fits, now).filter(|&id| id != winner_id)
                };
                if let Some(waited_for) = waited_for {
                    arrival_floor = Some(self.lanes[&winner_id].clock);
                    id = waited_for;
                    self.barrier_overrides += 1;
                    self.minute.waited_for_first();
                } else {
                    self.barrier_overrides = 0;
                }
            }
            id
        } else {
            // Preserve accumulated bypasses if another blocked leader takes
            // over while `staged > 0` so alternating leaders cannot starve.
            let bypasses = self.blocked.map_or(0, |b| b.bypasses);
            if self.blocked.is_none_or(|b| b.seq != winner_seq) {
                self.blocked = Some(BlockedWinner {
                    lane: winner_id,
                    seq: winner_seq,
                    bypasses,
                });
            }
            if bypasses >= MAX_HOL_BYPASS {
                self.starved = true;
                self.publish_pressure();
                self.minute.refused();
                stats::refused();
                return None;
            }
            let Some(bypass_id) = self
                .lanes
                .iter()
                .filter_map(|(&id, l)| {
                    let (seq, req, _, _) = l.reads.front()?;
                    fits(staging_bytes(req)).then_some((key(l, *seq), id))
                })
                .min_by_key(|&(k, _)| k)
                .map(|(_, id)| id)
            else {
                self.starved = true;
                self.publish_pressure();
                self.minute.refused();
                stats::refused();
                return None;
            };
            if let Some(blocked) = &mut self.blocked {
                blocked.bypasses += 1;
            }
            bypass_id
        };
        let lane = self.lanes.get_mut(&id)?;
        let class = lane.class;
        let (seq, request, submitted, into) = lane.reads.pop_front()?;
        let staging = staging_bytes(&request);
        lane.running.insert(seq, request.address_destination());
        self.staged += staging;
        let size = u64::from(request.destination_size.max(request.source_size)).max(1);
        self.now = self.clock[class];
        self.clock[class] += size * COST[class];
        self.lane_now[class] = arrival_floor.unwrap_or(lane.clock);
        lane.clock += size;
        self.minute.read_started(submitted.at, size);
        self.publish_pressure();
        Some(Job {
            lane: id,
            class,
            at: submitted.at,
            seq,
            request,
            into,
            staging,
            queued: submitted.stamp,
        })
    }

    fn release_staging(&mut self, job: &mut Job) {
        self.staged -= std::mem::take(&mut job.staging);
    }

    fn finish(&mut self, job: &Job, result: Result<(), HRESULT>) {
        self.staged -= job.staging;
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            if let Some(dest) = lane.running.remove(&job.seq) { lock_destinations(&self.destinations).remove(dest); }
            if let Err(hr) = result {
                lane.failures.insert(job.seq, hr);
            }
            lane.flush(&mut self.minute);
        }
        self.publish_pressure();
    }

    /// Moves a queue's enqueued commands to the workers (on the title's
    /// Submit, or because the queue fills); returns how many reads it added.
    fn submit(&mut self, id: u64) -> usize {
        let Some(class) = self.lanes.get(&id).map(|l| l.class) else {
            return 0;
        };
        // A class that had nothing waiting starts from now, not from the
        // credit it left behind.
        if !self
            .lanes
            .values()
            .any(|l| l.class == class && !l.reads.is_empty())
        {
            self.clock[class] = self.clock[class].max(self.now);
        }
        let Some(lane) = self.lanes.get_mut(&id) else {
            return 0;
        };
        if lane.reads.is_empty() {
            lane.clock = lane.clock.max(self.lane_now[class]);
        }
        let now = Stamp::now();
        let mut reads = 0;
        let submitted = Submitted { stamp: now, at: Instant::now() };
        let mut batch = lock_batch(&lane.unsubmitted);
        for command in batch.commands.drain(..) {
            let seq = self.next_seq;
            self.next_seq += 1;
            match command {
                Command::Read(request, into) => {
                    lane.reads.push_back((seq, request, submitted, into));
                    reads += 1;
                }
                Command::Status(mut status) => {
                    status.submitted = now;
                    status.at = submitted.at;
                    lane.statuses.push_back((seq, status));
                }
            }
        }
        batch.limit = lane.room();
        drop(batch);
        lane.flush(&mut self.minute);
        self.publish_pressure();
        let waiting = self.lanes.values().map(|l| l.reads.len()).sum();
        self.minute.waiting(waiting);
        stats::depth(waiting);
        reads
    }
}

/// `CMAC_DSTORAGE_WAKE`: how many idle workers a submit wakes. `one`: one
/// per read it adds, at most as many as wait. `all` (the default, as before;
/// again since the 2026-12-06 evening merge, plan rule 1: Mudskipper(1) had
/// made `one` the default with no A/B on record): every worker. Mudskipper
/// measured the old way (its release profile
/// of 2026-11-28 02:30): its 32 workers spent 8.4 s of their 44.7 s of
/// processor time waking for a submit, finding its few reads taken and
/// going back to sleep, all through the one lock the title's own enqueues
/// take. Cmac starts one worker per logical processor, so as many wake.
fn wake_one() -> bool {
    static ONE: OnceLock<bool> = OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ONE.get_or_init(|| !matches!(std::env::var("CMAC_DSTORAGE_WAKE").as_deref().map(str::trim), Ok("all")))
}

/// How many workers to wake for `reads` reads just added ([`wake_one`]);
/// `usize::MAX`: every one. Only the workers wait on `work`; a woken worker
/// that finds its read taken by a busy one waits again, and every busy worker
/// looks for the next read before it waits, so no read is left without a
/// worker.
fn wakes_for(lanes: &Lanes, reads: usize) -> usize {
    if wake_one() { reads.min(lanes.idle) } else { usize::MAX }
}

impl Lane {
    fn new(priority: i8, capacity: u16) -> Lane {
        // One slot stays free, as the console's count of empty slots says.
        let capacity = usize::from(capacity.max(2)) - 1;
        Lane {
            class: priority.clamp(-1, 2).wrapping_add(1) as usize,
            capacity,
            clock: 0,
            unsubmitted: Arc::new(Mutex::new(Batch { commands: Vec::new(), limit: capacity, closed: false })),
            reads: VecDeque::new(),
            statuses: VecDeque::new(),
            running: BTreeMap::new(),
            failures: BTreeMap::new(),
        }
    }

    /// How many commands not submitted the queue has room for.
    fn room(&self) -> usize {
        self.capacity.saturating_sub(self.reads.len() + self.statuses.len() + self.running.len())
    }

    /// Writes the status entries whose earlier reads have all finished.
    fn flush(&mut self, minute: &mut Minute) {
        while let Some(&(seq, _)) = self.statuses.front() {
            let waiting = self.reads.front().map(|r| r.0);
            if waiting.into_iter().chain(self.running.first_key_value().map(|r| *r.0)).any(|s| s < seq) {
                return;
            }
            let Some((_, status)) = self.statuses.pop_front() else {
                return;
            };
            let later = self.failures.split_off(&seq);
            let first = std::mem::replace(&mut self.failures, later)
                .into_values()
                .next();
            status
                .entry()
                .store(first.unwrap_or(S_OK), Ordering::Release);
            stats::status_written(status.submitted);
            // (The title polled this batch while it was pending, and for this long: the black
            // box's strongest link between a streaming wait and the title, Phase 0.)
            if cmac_gpu::blackbox::storage::active() {
                cmac_gpu::blackbox::storage::status_written(
                    status.first_poll().map(|t| std::time::Duration::from_micros(poll_clock_us().saturating_sub(t))),
                );
            }
            minute.batch_done(status.at);
        }
    }
}

/// Staging bytes a request holds while it runs: what it buffers between
/// the file and the destination. Plain file reads have a bounce buffer too;
/// zlib before BCPack also holds the inflated source alongside the input.
fn staging_bytes(request: &Request) -> u64 {
    let file = request.options & MEMORY_SOURCE == 0;
    let two_stages = request.options & ZLIB != 0 && request.options & BCPACK != 0;
    u64::from(file) * u64::from(request.source_size)
        + u64::from(two_stages) * u64::from(request.intermediate_size)
}

/// Notifies `cmac_gpu::mips` that an unrun read's transient mip buffer failed
/// so its buffer and open mip-change counter are released. Must be called
/// without holding the scheduler lock.
fn drop_unrun(command: Command) {
    if let Command::Read(_, Some(into)) = command {
        cmac_gpu::mips::landed(into, false);
    }
}

/// Ends a queue: what was not started is dropped, and this waits for the
/// reads already running (they write title memory).
fn close_lane(id: u64) {
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut dropped = Vec::new();
    let mut dropped_requests = Vec::new();
    let mut lanes = scheduler.lock();
    let Lanes { lanes: queues, destinations, .. } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    let had_reads = !lane.reads.is_empty();
    {
        let mut batch = lock_batch(&lane.unsubmitted);
        batch.closed = true;
        let mut destinations = lock_destinations(destinations);
        for command in std::mem::take(&mut batch.commands) {
            if let Command::Read(r, into) = command {
                destinations.remove(r.address_destination());
                dropped_requests.push(r);
                if let Some(into) = into {
                    dropped.push(into);
                }
            }
        }
        for (_, r, _, into) in lane.reads.drain(..) {
            destinations.remove(r.address_destination());
            dropped_requests.push(r);
            if let Some(into) = into {
                dropped.push(into);
            }
        }
    }
    lane.statuses.clear(); // releases their arrays
    if had_reads {
        lanes.publish_pressure();
    }
    while lanes.lanes.get(&id).is_some_and(|l| !l.running.is_empty()) {
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    lanes.lanes.remove(&id);
    scheduler.finished.notify_all();
    drop(lanes);
    drop(dropped_requests);
    for into in dropped {
        cmac_gpu::mips::landed(into, false);
    }
}

/// A read request as the title builds it, 0x48 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    options: u64,
    /// An address, or with `PAGE_DESTINATION` an array of 64 KiB page
    /// numbers (such a request fails, [`execute`]).
    destination: *mut c_void,
    /// With `PAGE_DESTINATION`, the low 16 bits are where in the first page
    /// the destination starts.
    _page_offset: u64,
    destination_size: u32,
    /// Our file object, or with `MEMORY_SOURCE` an address.
    source: *const c_void,
    offset: u64,
    source_size: u32,
    /// Compressed size between two decompression stages; unused here.
    intermediate_size: u32,
    /// Matched by cancellation; the title leaves it 0.
    tag: u64,
    name: *const c_char,
}

impl Request {
    /// The range of title memory the read writes, if it names it by address
    /// (not with `PAGE_DESTINATION`).
    fn address_destination(&self) -> Option<(usize, usize)> {
        (self.options & PAGE_DESTINATION == 0).then_some((self.destination as usize, self.destination_size as usize))
    }

    /// Our file object for a file-backed request (`None` for memory sources,
    /// unsupported options that never dereference `source`, or null).
    fn file_source(&self) -> Option<*mut Instance<File>> {
        (self.options & !(ZLIB | BCPACK) == 0 && !self.source.is_null())
            .then(|| self.source.cast_mut().cast())
    }
}

/// A queued read request, holding a reference on its file source (if any) so
/// releasing an `IDStorageFile` after enqueueing cannot free it while the
/// request is still queued or running.
struct QueuedRequest {
    request: Request,
}

impl QueuedRequest {
    fn new(request: Request) -> Self {
        if let Some(file) = request.file_source() {
            add_ref_instance(file);
        }
        Self { request }
    }

    /// Releases the held file reference early (outside the scheduler lock and
    /// before status completion is published).
    fn release_file(&mut self) {
        if let Some(file) = self.request.file_source() {
            self.request.source = std::ptr::null();
            release(file);
        }
    }
}

impl Drop for QueuedRequest {
    fn drop(&mut self) {
        self.release_file();
    }
}

impl std::ops::Deref for QueuedRequest {
    type Target = Request;

    fn deref(&self) -> &Request {
        &self.request
    }
}

/// Whether a read the layer serves, enqueued and not finished or dropped,
/// writes title memory in `[at, at + len)` by address: the streaming
/// allocator's question before it hands a released block out again
/// (`cmac_gpu::pager` `install`).
pub fn destination_in_flight(at: usize, len: usize) -> bool {
    let Some(scheduler) = scheduler() else {
        return false;
    };
    // (Merged 2026-12-22: first More Better's answer without a lock when no read by address is under
    // way, then vodka's own lock for the index; both are in `Scheduler::destination_in_flight`.)
    static FAST: OnceLock<bool> = OnceLock::new();
    let fast = *FAST.get_or_init(|| fast_empty_probe(std::env::var("CMAC_DSTORAGE_FAST_EMPTY_PROBE").ok().as_deref()));
    scheduler.destination_in_flight(at, len, fast)
}

// Request options.
/// Inflate zlib (RFC 1950) data.
const ZLIB: u64 = 1;
/// Bits 1-4: decode BCPack data of this BC format number (0: none).
const BCPACK: u64 = 0xf << 1;
/// The destination is physical pages: the title's streaming pager's pool
/// named its pages so, and it does not run (`cmac_gpu::pager`), so every
/// read names its destination by address. A request with it fails, said
/// once ([`execute`]).
const PAGE_DESTINATION: u64 = 1 << 21;
const MEMORY_SOURCE: u64 = 1 << 22;
// Bits 5-20 select a further transform, bit 23 a source in physical pages;
// The title's packages need neither, so requests with them fail.

enum Command {
    /// A read, with where its address destination lies, asked at its
    /// enqueue (`cmac_gpu::mips::destination`; none for page
    /// destinations): from then on the request names that memory, and one
    /// in a mip handle's transient buffer holds the buffer's memory until
    /// the request has run (`cmac_gpu::mips::landed`) or is dropped
    /// unrun (a queue closed).
    Read(QueuedRequest, Option<Destination>),
    Status(Status),
}

/// A status entry to write, holding a reference on its array.
struct Status {
    array: Array,
    index: u32,
    /// When the title submitted it.
    submitted: Stamp,
    at: Instant,
}

impl Drop for Status {
    fn drop(&mut self) {
        release(self.array);
    }
}

impl Status {
    fn state(&self) -> &StatusArray {
        // SAFETY: we hold a reference.
        &unsafe { &*self.array }.state
    }

    fn entry(&self) -> &AtomicI32 {
        // (The index was checked when enqueued.)
        &self.state().entries[self.index as usize]
    }

    /// When the title first asked for this entry ([`poll_clock_us`]), if it
    /// has since it was enqueued and polls are followed.
    fn first_poll(&self) -> Option<u64> {
        let stamp = self.state().first_poll.get(self.index as usize)?.load(Ordering::Relaxed);
        (stamp != 0 && stamp & 1 == 0).then_some(stamp >> 1)
    }
}

extern "system" fn enqueue_request(this: QueueRef, request: *const Request) {
    // SAFETY: the title passes its request (null tolerated).
    let Some(&request) = (unsafe { request.as_ref() }) else {
        return;
    };
    if super::filetrace::on() {
        trace_request(&request);
    }
    // The area map (A3): this request against the camera's cell. One relaxed load while off.
    area::requested(&request);
    let into = request
        .address_destination()
        .map(|(at, len)| cmac_gpu::mips::destination(at, len));
    queue(this, Command::Read(QueuedRequest::new(request), into));
}

/// A request's line in the file trace (`CMAC_TRACE_FILES`), at enqueue: its
/// file (or a memory source), where and how much it reads, and what it
/// decodes to.
fn trace_request(request: &Request) {
    let path: Option<&str> = request.file_source().and_then(|file| {
        // SAFETY: a file object we created; the title holds it while its
        // request is enqueued.
        unsafe { &*file }.state.traced.as_deref()
    });
    let name = text(request.name);
    super::filetrace::emit("ds_read", |r| {
        if request.options & MEMORY_SOURCE != 0 {
            r.str("source", "memory");
        }
        r.opt("path", path).num("offset", request.offset).num("size", u64::from(request.source_size));
        r.num("out", u64::from(request.destination_size)).hex("options", request.options);
        if !name.is_empty() {
            r.str("name", &name);
        }
    });
}

extern "system" fn enqueue_status(this: QueueRef, array: Array, index: u32) {
    // SAFETY: the title passes an array we created (null tolerated).
    let Some(state) = (unsafe { array.as_ref() }).map(|a| &a.state) else {
        return;
    };
    if !state.begin(index as usize) {
        tracing::warn!(index, "dstorage: status entry out of range");
        return;
    }
    add_ref_instance(array);
    queue(
        this,
        Command::Status(Status {
            array,
            index,
            submitted: Stamp::now(),
            at: Instant::now(),
        }),
    );
}

/// Adds a command to the queue; blocks while the queue is full. A queue's
/// requests start at the title's Submit and not before.
///
/// The title fills a batch of up to 4,095 requests into a queue of 4,159
/// (`g_xmem_stream_batch_request_limit` 4095, set by sub_1428CB7D0; the
/// queue line in the log says its capacity) and only at its own Submit
/// (`xmem_pager_submit_vfn` 0x1400E88F0) makes their destinations: first
/// `xmem_pager_flush` 0x140F2C470 maps the batch's pages in its CPU window
/// (`XMemMapPhysicalPagesScatter`) and its GPU window (the page-mapping
/// copies) and writes each mapped page's physical frame into
/// `g_xmem_pager_page_frames` (`xmem_pager_set_page_frame` 0x1455AA6A0,
/// called only there), the array a page-destination request names; then
/// it enqueues the status entry and submits. A request started before
/// that reads the page array of the last mapping of those pages (no code
/// clears an entry when a page is unmapped: `xmem_pager_take_page_frame`
/// 0x14221BA60 leaves it) or zeros (`filled`), and an address destination
/// in the CPU window is written before its pages are mapped there: the
/// bytes go to the pages of the range's previous owner, and the pages the
/// title's resource gets keep what they held. The title sees the request
/// complete all the same and places the resource.
///
/// A queue submits on its own only when it is full and the title could
/// otherwise wait for room forever (never with the title's batches, which
/// fit).
fn queue(this: QueueRef, command: Command) {
    // SAFETY: a queue we created and the title still holds.
    let queue = &unsafe { &*this }.state;
    let Some(scheduler) = scheduler() else {
        drop_unrun(command);
        return;
    };
    scheduler.enqueue(queue.id, &queue.unsubmitted, command);
}

extern "system" fn submit(this: QueueRef) {
    let _zone = cmac_tracy::zone!("dstorage: the title submits");
    // SAFETY: as above.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    scheduler.submit(id);
}

impl Scheduler {
    /// Adds `command` to `pending`, the batch of queue `id` ([`queue`]).
    fn enqueue(&self, id: u64, pending: &Mutex<Batch>, command: Command) {
        {
            // (`CMAC_DSTORAGE_OWN_LOCK=0`: behind the workers' lock, as before.)
            let _workers = (!policy().own_lock).then(|| self.lock());
            let mut batch = lock_batch(pending);
            if !batch.closed && batch.commands.len() < batch.limit {
                self.add(&mut batch, command);
                return;
            }
        }
        let mut lanes = self.lock();
        loop {
            let Some(lane) = lanes.lanes.get(&id) else {
                break;
            };
            let mut batch = lock_batch(pending);
            if batch.closed {
                break;
            }
            // Reads that finished since the last submit made room: a batch
            // never goes early for a count that is out of date.
            batch.limit = lane.room();
            if batch.commands.len() < batch.limit {
                self.add(&mut batch, command);
                return;
            }
            // Full with commands the title has not submitted: nothing would
            // ever make room. They go now.
            let submit = !batch.commands.is_empty();
            drop(batch);
            if submit {
                let reads = lanes.submit(id);
                self.wake(wakes_for(&lanes, reads));
                continue;
            }
            let began = Instant::now();
            lanes = self.finished.wait(lanes).unwrap_or_else(|e| e.into_inner());
            lanes.minute.title_waited(began);
            if cmac_gpu::blackbox::storage::active() {
                cmac_gpu::blackbox::storage::title_waited(began.elapsed());
            }
        }
        drop(lanes);
        drop_unrun(command); // closed: dropped (a status releases its array; mip reads land failed)
    }

    /// The read's destination counts as under way before the read can be
    /// seen in the batch.
    fn add(&self, batch: &mut Batch, command: Command) {
        if let Command::Read(r, _) = &command {
            lock_destinations(&self.destinations).add(r.address_destination());
        }
        batch.commands.push(command);
    }

    /// The title's Submit: hands the queue's batch to the workers and wakes
    /// as many as it needs. They are woken once the lock is free, or they
    /// would stand behind the title's thread for it, and the title behind
    /// them at its next call. (After vodka v0.9.0's `submit_explicit`,
    /// skuza-oss/vodka, GPL-3.0-or-later; its wake left out for a batch with
    /// no read is [`wakes_for`]'s count of none here. 2026-12-22.)
    fn submit(&self, id: u64) {
        let asked = Instant::now();
        let mut lanes = self.lock();
        lanes.minute.title_waited(asked);
        if cmac_gpu::blackbox::storage::active() {
            cmac_gpu::blackbox::storage::title_waited(asked.elapsed());
        }
        let reads = lanes.submit(id);
        tracing::trace!(reads, "dstorage: submit");
        let wakes = wakes_for(&lanes, reads);
        if policy().own_lock {
            drop(lanes);
            self.wake(wakes);
        } else {
            self.wake(wakes);
        }
    }

    /// Wakes `workers` of the waiting ones ([`wakes_for`]). None is missed
    /// with the lock let go before: a worker counted as waiting is waiting,
    /// and one that goes to wait after it finds the reads first.
    fn wake(&self, workers: usize) {
        if workers == usize::MAX {
            self.work.notify_all();
            return;
        }
        for _ in 0..workers {
            self.work.notify_one();
        }
    }
}

/// Ends the queue whatever its reference count: what was not started never
/// completes, and this returns once the reads already running have
/// finished. The title calls this, not `Release`.
extern "system" fn close(this: QueueRef) {
    // SAFETY: as above.
    close_lane(unsafe { &*this }.state.id);
}

/// A short actionable hint for common source-data failures.
fn failure_hint(hr: HRESULT) -> Option<&'static str> {
    match hr {
        INVALID_DATA => Some(
            "the compressed source was rejected as invalid; if this repeats for one title, verify its game files",
        ),
        END_OF_FILE => Some(
            "the requested range extends past the source length; check the request offset and file size",
        ),
        _ => None,
    }
}

/// Says why a request failed; its result.
fn fail(request: &Request, hr: HRESULT, why: &str) -> HRESULT {
    tracing::warn!(
        options = format_args!("{:#x}", request.options),
        offset = request.offset,
        source_size = request.source_size,
        destination_size = request.destination_size,
        intermediate_size = request.intermediate_size,
        tag = request.tag,
        name = text(request.name),
        hr = format_args!("{:#010x}", hr as u32),
        hint = ?failure_hint(hr),
        "dstorage: request failed: {why}"
    );
    hr
}

/// Reads, inflates and/or unpacks, and writes one request; how it was
/// served.
fn execute(request: &Request, into: Option<&Destination>) -> Result<Served, HRESULT> {
    let _zone = cmac_tracy::zone!("dstorage: request", "{} B", request.destination_size);
    let options = request.options;
    let fail = |hr: HRESULT, why: &str| fail(request, hr, why);
    if options & PAGE_DESTINATION != 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                options = format_args!("{options:#x}"),
                destination_size = request.destination_size,
                name = text(request.name),
                "dstorage: requests that name their destination by physical pages are not supported: they fail \
                 with their destinations unwritten"
            );
        });
        return Err(E_NOTIMPL);
    }
    if options & !(ZLIB | BCPACK | MEMORY_SOURCE) != 0 {
        return Err(fail(E_NOTIMPL, "unsupported options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(fail(E_INVALIDARG, "no source or destination"));
    }
    let bc = ((options & BCPACK) >> 1) as u8;
    let size = request.destination_size as usize;
    if options & (ZLIB | BCPACK) == 0 {
        if request.source_size > request.destination_size {
            return Err(fail(E_INVALIDARG, "source larger than destination"));
        }
        let size = request.source_size as usize;
        if !matches!(into, Some(Destination::Title | Destination::Buffer(_))) {
            return Err(fail(E_INVALIDARG, "copying"));
        }
        // A mip hold is the layer's own unguarded memory until it lands: a
        // file is read straight into it, with no staging copy. A failed read
        // may leave a prefix, but a failed landing uploads nothing. From
        // vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later) 7971c01, after
        // EmanuelErnesto's larp-more-better#219 (GPL-3.0-or-later).
        if options & MEMORY_SOURCE == 0 && matches!(into, Some(Destination::Buffer(_))) {
            check_file_range(request).map_err(|hr| fail(hr, "reading the plain source"))?;
            return stats::timed(Phase::Write, || {
                into_destination(request, into, size, |out| {
                    if !out.is_empty() {
                        read_into(request, out)?;
                    }
                    Ok(size)
                })
            })
            .map(|()| Served::Plain)
            .map_err(|hr| fail(hr, "copying"));
        }
        // A file read into a title address is the kernel's write, and the
        // kernel does not fault into the GPU side's guard: a block guarded
        // again between `kernel_write_begins` and the read (the guard over all
        // the views of a page protects other views from other threads) made
        // the read fail with ERROR_INVALID_USER_BUFFER, and the title stops
        // at the failed request (runs amd-C and amd-C2, seconds after the
        // world's first frame). It is read beside and copied in: our copy
        // faults into the guard like the title's own writes.
        // Opening title pages before file I/O leaves them exposed throughout
        // the disk wait, and reports a write even if no bytes could be read.
        let bytes = if options & MEMORY_SOURCE == 0 {
            Some(read_file_bytes(request).map_err(|hr| fail(hr, "reading the plain source"))?)
        } else { None };
        return stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                if let Some(data) = &bytes { out.copy_from_slice(data); }
                else { read_into(request, out)?; }
                Ok(size)
            })
        })
        .map(|()| Served::Plain)
        .map_err(|hr| fail(hr, "copying"));
    }
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) bc10254, v0.6.2 ("smoother camera zoom", 2026-12-12):
    // a plain zlib request (no BCPack) is answered from the decoded bytes kept in RAM when the same read
    // was decoded lately, else decoded and kept ([`inflate_cache`]; `CMAC_INFLATE_CACHE_MB=0` turns it
    // off). The bytes written are the decode's, as before.
    if let Some(result) = inflate_cache::serve(request) {
        let data = match result {
            Ok(data) => data,
            // A failed decode still leaves what it decoded in the
            // destination, as decoding in place did before the working set:
            // the title reads some of these blocks whatever their status.
            // From vodka PR #856 (2b7b4d6, kstaff123, vodka issue #827):
            // with nothing written the title faulted on the unwritten
            // destination (2026-12-12, round 8).
            Err((hr, decoded)) => {
                let n = decoded.len().min(size);
                return Err(into_destination(request, into, size, |out| {
                    out[..n].copy_from_slice(&decoded[..n]);
                    Err(hr)
                })
                .err()
                .unwrap_or(hr));
            }
        };
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out[..data.len()].copy_from_slice(&data);
                Ok(data.len())
            })
        })?;
        // (How the cache answered: its RAM, the store, or a decode. Phase 0's one `Served`.)
        return Ok(match inflate_cache::take_answer() {
            inflate_cache::Answer::Ram => Served::Ram,
            inflate_cache::Answer::Stored => Served::Stored,
            inflate_cache::Answer::Decoded => Served::Decoded,
        });
    }
    let tables = if bc != 0 { Some(bcpack_tables()?) } else { None };
    // The store: a BCPack request from a file it holds is written from
    // there, through the same destination path as a decode. The loading
    // ahead's warm set (A4) is asked first: the same record's bytes, read
    // ahead into RAM (one relaxed load more while it is off).
    let wanted = store::wanted(request, file_id(request));
    let stored = wanted.as_ref().and_then(|w| stats::timed(Phase::Store, || warm::hit(w)));
    if let (Some(wanted), Some(stored)) = (&wanted, stored) {
        let bytes = stored.bytes();
        if store::check() {
            let mut decoded = vec![0; size];
            let n = unpacked_source(request, bc)
                .and_then(|source| unpack(request, bc, tables, &source, &mut decoded))
                .ok();
            wanted.checked(request, bytes, n.map(|n| &decoded[..n]));
        }
        let n = bytes.len().min(size);
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            })
        })?;
        return Ok(stored.served());
    }
    let source = unpacked_source(request, bc)?;
    let mut kept = None;
    stats::timed(Phase::Write, || {
        into_destination(request, into, size, |out| {
            let n = unpack(request, bc, tables, &source, out)?;
            if let Some(wanted) = &wanted {
                kept = stats::timed(Phase::Store, || wanted.keep(&out[..n]));
            }
            Ok(n)
        })
    })?;
    if let (Some(wanted), Some(kept)) = (wanted, kept) {
        wanted.put(kept);
    }
    tracing::trace!(
        options = format_args!("{options:#x}"),
        offset = request.offset,
        size,
        "dstorage: request done"
    );
    Ok(Served::Decoded)
}

/// The store's name for a request's file (none for a memory source).
fn file_id(request: &Request) -> Option<&store::FileId> {
    if request.options & MEMORY_SOURCE != 0 {
        return None;
    }
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    unsafe { &*request.source.cast::<Instance<File>>() }
        .state
        .id
        .as_ref()
}

/// A compressed request's source as the last stage takes it: read, and
/// with zlib before BCPack (the console's order) inflated.
fn unpacked_source(request: &Request, bc: u8) -> Result<SourceBytes<'_>, HRESULT> {
    let source = read_source(request).map_err(|hr| fail(request, hr, "reading the source"))?;
    if bc != 0 && request.options & ZLIB != 0 {
        let mut packed = Scratch::intermediate(request.intermediate_size as usize)
            .map_err(|_| fail(request, E_OUTOFMEMORY, "allocating the zlib stage's output"))?;
        let n = inflate(&source, &mut packed).map_err(|hr| fail(request, hr, "zlib"))?;
        packed.truncate(n);
        return Ok(SourceBytes::Buffered(packed));
    }
    Ok(source)
}

/// A request's compressed bytes: the title's own memory, or a buffer of this
/// worker's ([`scratch`]).
enum SourceBytes<'a> {
    Memory(&'a [u8]),
    Buffered(Scratch),
}

impl std::ops::Deref for SourceBytes<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Memory(bytes) => bytes,
            Self::Buffered(bytes) => bytes,
        }
    }
}

/// The last stage into `out` (the destination's size): BCPack with
/// `tables`, else zlib. Returns the bytes it produced.
fn unpack(request: &Request, bc: u8, tables: Option<&Tables>, source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    match tables {
        Some(tables) => stats::timed(Phase::Unpack, || bcpack::decode(bc, source, out, tables))
            .map(|()| out.len())
            .map_err(|e| fail(request, INVALID_DATA, &e.to_string())),
        // (2026-12-22, from vodka 8824de0: a file's record that does not decode is read again,
        // past the Windows file cache, and decoded again. A failed recovery must not replace the
        // original decoder HRESULT.)
        None => inflate(source, out).or_else(|hr| {
            inflate_cache::recover(request, source, out).map_err(|why| fail(request, hr, &format!("zlib ({why})")))
        }),
    }
}

/// Inflates a zlib stream into `out`, returning the bytes written. A stream
/// that ends short of `out` passes: the title's chunks fill it exactly, and
/// nothing says that is required.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    inflate_or_partial(source, out).map_err(|(hr, _)| hr)
}

/// [`inflate`], a failure with the bytes of `out` that were decoded before
/// it (vodka PR #856, 2b7b4d6 by kstaff123; 2026-12-12, round 8).
fn inflate_or_partial(source: &[u8], out: &mut [u8]) -> Result<usize, (HRESULT, usize)> {
    let _zone = cmac_tracy::zone!("dstorage: inflate");
    stats::timed(Phase::Inflate, || inflate_with(use_libdeflate(), source, out))
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 682324b, from the Bandaid
/// LarpCity fork's Tier 1 CPU pack (2026-12-10): whether zlib streams are
/// inflated with libdeflate 1.27 (`third-party/libdeflate-1.27`), about three
/// times faster than zlib-rs, which shortens loading and streaming stalls
/// (`CMAC_INFLATE`, on unless `zlib`, `zlib-rs` or `0`). Read once.
fn use_libdeflate() -> bool {
    static USE: OnceLock<bool> = OnceLock::new();
    *USE.get_or_init(|| {
        let on = !matches!(std::env::var("CMAC_INFLATE").as_deref().map(str::trim), Ok("zlib" | "zlib-rs" | "0"));
        tracing::info!(libdeflate = on, "dstorage: zlib streams inflated with libdeflate 1.27 (CMAC_INFLATE=zlib: zlib-rs)");
        on
    })
}

/// [`inflate`] with libdeflate or zlib-rs ([`use_libdeflate`], vodka
/// 682324b, 2026-12-10): a whole stream through one backend. One that the
/// backend refuses is decoded again by [`inflate_cut_short`], which decides
/// for both: they accept and refuse the same streams. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) PR #856, 2b7b4d6 by kstaff123, vodka
/// issue #827 (2026-12-12, round 8).
fn inflate_with(libdeflate: bool, source: &[u8], out: &mut [u8]) -> Result<usize, (HRESULT, usize)> {
    let whole = if libdeflate {
        inflate_libdeflate(source, out)
    } else {
        inflate_zlib(source, out)
    };
    whole.or_else(|_| inflate_cut_short(source, out))
}

/// Whether a zlib stream cut inside its checksum trailer is accepted
/// ([`inflate_cut_short`]; `CMAC_ZLIB_CUT_TRAILER`, on unless `0`, `off`,
/// `false` or `no`). Off, such a stream fails as before, its decoded bytes
/// still left in the destination as decoding in place left them. Read once.
/// From vodka PR #856 (2b7b4d6, kstaff123; vodka has it with no switch),
/// 2026-12-12, round 8.
fn cut_trailer_accepted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cut_trailer_switch(std::env::var("CMAC_ZLIB_CUT_TRAILER").ok().as_deref()))
}

/// `CMAC_ZLIB_CUT_TRAILER`'s value: on unless `0`, `off`, `false` or `no`
/// (2026-12-12, round 8).
fn cut_trailer_switch(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| {
        v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")
    })
}

/// Decodes a zlib stream the whole-stream backends refused, and accepts one
/// whose source ends inside its 4-byte Adler-32 trailer: the title asks for
/// blocks with a `source_size` 1 to 3 bytes short of the stream (three such
/// 64 KiB blocks in the game's package files on every start), and reads them
/// whatever the request's status. Such a stream passes when its deflate data
/// ran to the end of its final block, filled `out` exactly, and the trailer
/// bytes that are there match the checksum of what was decoded. Everything
/// else fails as before (a bad block, deflate data cut short, more or less
/// than `out` with no whole trailer, a trailer that does not match), with the
/// count of bytes decoded into `out`.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) PR #856, 2b7b4d6 by
/// kstaff123, vodka issue #827 (2026-12-12, round 8): before the decoded zlib
/// working set ([`inflate_cache`], taken in round 7) such a block was
/// inflated in place, so the destination held the decoded bytes although the
/// request failed; the working set decodes into its own buffer and returned
/// the error before anything was copied, so the destination stayed unwritten
/// and the title faulted on it (vodka's crash on entering play, #820/#827).
fn inflate_cut_short(source: &[u8], out: &mut [u8]) -> Result<usize, (HRESULT, usize)> {
    thread_local! {
        static RAW: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(false, 15));
    }
    // The 2-byte header is checked here and the deflate data decoded raw:
    // the end of the final block and the trailer are then told apart.
    let header = match source {
        [cmf, flg, ..] => u16::from_be_bytes([*cmf, *flg]),
        _ => return Err((INVALID_DATA, 0)),
    };
    if header & 0x0f00 != 0x0800 || header >> 12 > 7 || header % 31 != 0 || header & 0x20 != 0 {
        return Err((INVALID_DATA, 0));
    }
    let deflate = &source[2..];
    RAW.with_borrow_mut(|state| {
        state.reset(false);
        // Past the end of `out` a byte of scratch takes the output: the end
        // of the final block is read with `out` full, and a stream that
        // holds more than `out` shows.
        let mut scratch = [0u8; 1];
        let (mut in_pos, mut out_pos, mut over) = (0usize, 0usize, 0usize);
        let ended = loop {
            let dest = if out_pos < out.len() { &mut out[out_pos..] } else { &mut scratch[..] };
            let status = state.decompress(&deflate[in_pos..], dest, zlib_rs::InflateFlush::NoFlush);
            let next_in = state.total_in() as usize;
            let next_out = state.total_out() as usize;
            let stalled = next_in == in_pos && next_out == out_pos + over;
            in_pos = next_in;
            over = next_out.saturating_sub(out.len());
            out_pos = next_out - over;
            match status {
                Ok(zlib_rs::Status::StreamEnd) => break over == 0,
                Ok(zlib_rs::Status::Ok) if over == 0 && !stalled => {}
                _ => break false,
            }
        };
        let trailer = &deflate[in_pos.min(deflate.len())..];
        let checksum = zlib_rs::adler32::adler32(1, &out[..out_pos]).to_be_bytes();
        let passes = ended
            && match trailer.get(..4) {
                Some(whole) => whole == checksum,
                None => out_pos == out.len() && checksum.starts_with(trailer),
            };
        if !passes {
            tracing::debug!(
                ended,
                decoded = out_pos,
                wanted = out.len(),
                trailer = trailer.len(),
                "dstorage: zlib stream refused"
            );
            return Err((INVALID_DATA, out_pos));
        }
        if trailer.len() < 4 {
            // (`CMAC_ZLIB_CUT_TRAILER=0`: refused as before, its bytes left
            // in `out`; 2026-12-12, round 8.)
            if !cut_trailer_accepted() {
                return Err((INVALID_DATA, out_pos));
            }
            tracing::debug!(
                source_size = source.len(),
                missing = 4 - trailer.len(),
                decoded = out_pos,
                "dstorage: zlib stream accepted with its checksum trailer cut short"
            );
        }
        Ok(out_pos)
    })
}

thread_local! {
    /// This thread's libdeflate decompressor ([`inflate_libdeflate`],
    /// `inflate_cache::inflate_fresh`).
    static DECOMPRESSOR: std::cell::RefCell<Option<cmac_deflate::Decompressor>> =
        std::cell::RefCell::new(cmac_deflate::Decompressor::new());
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 682324b (2026-12-10): a
/// zlib stream inflated by libdeflate in one call (one decompressor per
/// thread; zlib-rs if one cannot be made). As with zlib-rs, a stream that
/// ends short of `out` passes and one longer than `out` fails. (What is
/// left in `out` past a short stream need not be the same: zlib-rs's fast
/// copies write scratch there. The title's chunks fill `out` exactly.)
fn inflate_libdeflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    DECOMPRESSOR.with_borrow_mut(|slot| {
        let Some(d) = slot.as_mut() else {
            return inflate_zlib(source, out);
        };
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        match d.zlib(source, dest) {
            Ok(written) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: libdeflate zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// A zlib stream inflated by zlib-rs (`CMAC_INFLATE=zlib`; what
/// `inflate_into` was before vodka 682324b, 2026-12-10).
fn inflate_zlib(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static INFLATE: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(true, 15));
    }
    INFLATE.with_borrow_mut(|state| {
        state.reset(true);
        // `Inflate::decompress` cannot distinguish a valid empty stream from
        // an insufficient buffer when `avail_out == 0`, so use a 1-byte scratch
        // destination and verify `written <= out_len` afterward.
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        let (mut in_pos, mut out_pos) = (0usize, 0usize);
        let status = loop {
            match state.decompress(
                &source[in_pos..],
                &mut dest[out_pos..],
                zlib_rs::InflateFlush::NoFlush,
            ) {
                Ok(zlib_rs::Status::StreamEnd) => break Ok(zlib_rs::Status::StreamEnd),
                Ok(zlib_rs::Status::Ok) => {
                    let next_in = state.total_in() as usize;
                    let next_out = state.total_out() as usize;
                    if next_in == in_pos && next_out == out_pos {
                        break Ok(zlib_rs::Status::BufError);
                    }
                    in_pos = next_in;
                    out_pos = next_out;
                }
                other => break other,
            }
        };
        let written = state.total_out() as usize;
        match status {
            Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// The BCPack format's constant tables, parsed once for the process. If
/// they do not parse every BCPack request fails: one warning, then debug.
fn bcpack_tables() -> Result<&'static Tables, HRESULT> {
    static TABLES: OnceLock<Result<Tables, String>> = OnceLock::new();
    static WARNED: AtomicBool = AtomicBool::new(false);
    match TABLES.get_or_init(load_bcpack_tables) {
        Ok(tables) => Ok(tables),
        Err(why) if !WARNED.swap(true, Ordering::Relaxed) => {
            tracing::warn!("dstorage: BCPack requests fail: {why}");
            Err(E_NOTIMPL)
        }
        Err(_) => {
            tracing::trace!("dstorage: BCPack request failed: no tables");
            Err(E_NOTIMPL)
        }
    }
}

/// The tables cmac ships with.
fn load_bcpack_tables() -> Result<Tables, String> {
    Tables::builtin().map_err(|e| format!("the built-in BCPack tables: {e}"))
}

/// Fails a file request whose range runs past the file's end (or overflows)
/// with [`END_OF_FILE`] before any memory is allocated or written (vodka
/// 0.8.1, 7971c01: shared by the staged reads and the direct mip reads).
fn check_file_range(request: &Request) -> Result<(), HRESULT> {
    if request.source_size == 0 {
        return Ok(());
    }
    // SAFETY: a file object we created; the title keeps it open.
    let state = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    let file_len = state.len().map_err(|error| from_win32(&error))?;
    if request
        .offset
        .checked_add(u64::from(request.source_size))
        .is_none_or(|end| end > file_len)
    {
        return Err(END_OF_FILE);
    }
    Ok(())
}

/// Reads `request.source`'s file for `source_size` bytes at `offset`.
///
/// The range is checked against the file's length first: a request past the
/// end fails with [`END_OF_FILE`] instead of allocating the size it asked for
/// (a title ask can be `u32::MAX`, 4 GiB) on the way to failing.
fn read_file_bytes(request: &Request) -> Result<Scratch, HRESULT> {
    check_file_range(request)?;
    let mut bytes = Scratch::read(request.source_size as usize).map_err(|_| E_OUTOFMEMORY)?;
    if !bytes.is_empty() {
        read_into(request, &mut bytes)?;
    }
    Ok(bytes)
}

/// A compressed request's source: borrowed from memory, or read from the
/// file.
fn read_source(request: &Request) -> Result<SourceBytes<'_>, HRESULT> {
    let _zone = cmac_tracy::zone!("dstorage: read the source");
    let size = request.source_size as usize;
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast(), size) };
        return Ok(SourceBytes::Memory(bytes));
    }
    Ok(SourceBytes::Buffered(read_file_bytes(request)?))
}

/// Fills `out` (the source size) from the request's file or memory.
fn read_into(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    let _zone = cmac_tracy::zone!("dstorage: read");
    stats::timed(Phase::Read, || read_from(request, out))
}

/// Limits the archive reads in flight at once, apart from the workers that decode them
/// (`CMAC_DSTORAGE_FILE_READS`). From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) 40a2ad9,
/// by PotatoOfDoom (its pull request 323), 2026-12-10: for a game on a slow SSD or a hard
/// disk, where many reads at once make each one slower (try `2`). Off unless set, as there.
struct FileReadLimit {
    available: Mutex<usize>,
    ready: Condvar,
}

impl FileReadLimit {
    fn new(reads: usize) -> Self {
        FileReadLimit { available: Mutex::new(reads), ready: Condvar::new() }
    }

    /// Waits for a free read and takes it until the permit is dropped.
    fn acquire(&self) -> FileReadPermit<'_> {
        let available = self.available.lock().unwrap_or_else(|e| e.into_inner());
        let mut available = self.ready.wait_while(available, |n| *n == 0).unwrap_or_else(|e| e.into_inner());
        *available -= 1;
        FileReadPermit(self)
    }
}

struct FileReadPermit<'a>(&'a FileReadLimit);

impl Drop for FileReadPermit<'_> {
    fn drop(&mut self) {
        *self.0.available.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.ready.notify_one();
    }
}

/// The reads `CMAC_DSTORAGE_FILE_READS` allows at once: 1 to 64; unset, `None` (no limit).
/// A value outside that is told in `Err`, and leaves no limit.
fn file_reads_asked(value: Option<&str>) -> Result<Option<usize>, ()> {
    let Some(value) = value else { return Ok(None) };
    match value.trim().parse::<usize>() {
        Ok(reads @ 1..=64) => Ok(Some(reads)),
        _ => Err(()),
    }
}

fn file_read_limit() -> Option<&'static FileReadLimit> {
    static LIMIT: OnceLock<Option<FileReadLimit>> = OnceLock::new();
    LIMIT
        .get_or_init(|| {
            let value = std::env::var("CMAC_DSTORAGE_FILE_READS").ok();
            match file_reads_asked(value.as_deref()) {
                Ok(Some(reads)) => {
                    tracing::info!(reads, "dstorage: concurrent archive reads limited (CMAC_DSTORAGE_FILE_READS)");
                    Some(FileReadLimit::new(reads))
                }
                Ok(None) => None,
                Err(()) => {
                    tracing::warn!(?value, "dstorage: CMAC_DSTORAGE_FILE_READS must be between 1 and 64; no limit");
                    None
                }
            }
        })
        .as_ref()
}

fn read_from(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `out.len()` bytes until completion.
        out.copy_from_slice(unsafe { std::slice::from_raw_parts(request.source.cast(), out.len()) });
        return Ok(());
    }
    // (`CMAC_DSTORAGE_FILE_READS`, larp-amd 40a2ad9, 2026-12-10: held for the read only.)
    let _permit = file_read_limit().map(FileReadLimit::acquire);
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    let state = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    let reader = state.reader();
    let file = reader.as_ref().unwrap_or(&state.file);
    // (2026-12-22, from vodka 43ba8a2: a read Windows refuses for lack of memory is tried again.)
    let read = read_exact_at(file, out, request.offset).map_err(|(_, hr)| hr);
    if let Some(reader) = reader {
        state.readers.lock().unwrap_or_else(|e| e.into_inner()).push(reader);
    }
    read
}

/// Waits between retries when Windows refuses a read for a transient resource
/// error, in milliseconds (~1.5 s total). From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 43ba8a2, @VGLALALA's PR #4657, after Elijah-J's PR #2619;
/// ported 2026-12-22. Before, the first such refusal failed the request, and the
/// title was left without the texture, model or sound it had asked for.
const RETRY_WAITS_MS: [u64; 8] = [2, 5, 10, 20, 50, 100, 300, 1000];

/// Transient Windows resource errors where a read may succeed after shedding
/// cached memory or waiting briefly:
/// `ERROR_NOT_ENOUGH_MEMORY` (8), `ERROR_OUTOFMEMORY` (14),
/// `ERROR_NO_SYSTEM_RESOURCES` (1450), `ERROR_NONPAGED_SYSTEM_RESOURCES` (1451),
/// `ERROR_PAGED_SYSTEM_RESOURCES` (1452), `ERROR_WORKING_SET_QUOTA` (1453),
/// `ERROR_COMMITMENT_LIMIT` (1455).
fn is_transient_resource_error(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(8 | 14 | 1450 | 1451 | 1452 | 1453 | 1455))
}

fn note_transient_retry(error: &std::io::Error) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            %error,
            "dstorage: Windows refused a read for a transient resource error; retrying after backoff (logged once)"
        );
    }
}

/// The range has already been checked against the file length. Report the
/// actual prefix read on error, never the size of the allocated buffer.
#[inline]
fn read_exact_at(file: &std::fs::File, out: &mut [u8], offset: u64) -> Result<(), (usize, HRESULT)> {
    read_exact_with(
        out,
        offset,
        |buf, at| file.seek_read(buf, at),
        inflate_cache::release_decoded,
        std::thread::sleep,
    )
}

// Recovery and regression cases adapted from Elijah-J, vodka PR #2619,
// extended with bounded backoff for transient Windows resource errors.
#[inline]
fn read_exact_with(
    out: &mut [u8],
    offset: u64,
    mut read: impl FnMut(&mut [u8], u64) -> std::io::Result<usize>,
    release: impl FnOnce(),
    mut wait: impl FnMut(std::time::Duration),
) -> Result<(), (usize, HRESULT)> {
    let mut done = 0;
    let mut reclaim = Some(release);
    let mut waited = 0;
    while done < out.len() {
        match read(&mut out[done..], offset + done as u64) {
            Ok(0) => return Err((done, END_OF_FILE)),
            Ok(n) => done += n,
            // Even sub-KiB archive reads can fail at the Windows commit or
            // kernel-resource limit. First shed the decoded cache once and
            // retry immediately; if transient resource pressure persists,
            // back off for ~1.5 s total before failing the request.
            Err(error) if is_transient_resource_error(&error) => {
                if let Some(release) = reclaim.take() {
                    release();
                } else if waited < RETRY_WAITS_MS.len() {
                    note_transient_retry(&error);
                    wait(std::time::Duration::from_millis(RETRY_WAITS_MS[waited]));
                    waited += 1;
                } else {
                    return Err((done, from_win32(&error)));
                }
            }
            Err(error) => return Err((done, from_win32(&error))),
        }
    }
    Ok(())
}

/// Runs `fill` on the destination's first `len` bytes; `fill` returns how
/// many it produced. GPU-visible destinations are host memory like the
/// rest (GPU address = CPU address), so the address is written in place.
/// `into` is where the destination lies, asked at the request's enqueue
/// ([`Command::Read`]). One inside a mip handle's transient buffer
/// (`cmac_gpu::mips::read_into`) is the layer's own memory: written
/// there, with nothing announced. One that is a handle, or that runs past
/// such a buffer, is no memory to write: the request fails.
fn into_destination(
    request: &Request,
    into: Option<&Destination>,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    let _zone = cmac_tracy::zone!("dstorage: into the destination");
    match into {
        Some(Destination::Title) => {}
        Some(Destination::Buffer(_)) => {
            // SAFETY: the buffer holds the request's `destination_size`
            // bytes, at least `len`, and the request's hold keeps them until
            // it has run.
            let whole = (request.destination_size as usize).max(len);
            let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), whole) };
            let written = fill(&mut out[..len])?;
            // 2026-12-22, from LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later): every byte
            // of the destination is written, those the request does not bring as zeros. A buffer
            // may be an earlier read's memory (`cmac_gpu::mips`, `CMAC_MIPS_READ_POOL`), and the
            // detiling reads every byte.
            zero_rest(out, written);
            return Ok(());
        }
        // (None: a page destination, which `execute` fails before.)
        Some(Destination::Refused) | None => return Err(E_INVALIDARG),
    }
    // Opens the guarded blocks. `fill` writes from user mode (a file read is
    // read beside first, see `execute`), so a block guarded again meanwhile
    // faults into the guard instead of failing the write.
    cmac_gpu::kernel_write_begins(request.destination as usize, len);
    // SAFETY: the title's destination holds `destination_size` bytes, at
    // least `len`, and nothing else writes it until completion.
    let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
    let done = fill(out);
    // The GPU side is told the bytes changed once they are in: `fill` reads
    // the file and decodes, and told before it a submission or a texture
    // drain that began meanwhile took the destination half written, with
    // nothing to tell it again. (After a failure too: part may be written.)
    cmac_gpu::kernel_wrote(request.destination as usize, len);
    done.map(drop)
}

/// Zeroes `out` from `written` on (nothing where the bytes written fill it).
fn zero_rest(out: &mut [u8], written: usize) {
    if let Some(rest) = out.get_mut(written..) {
        rest.fill(0);
    }
}

#[cfg(test)]
#[test]
fn the_rest_of_a_reads_destination_is_zeroed() {
    let mut out = [7u8; 8];
    zero_rest(&mut out, 5);
    assert_eq!(out, [7, 7, 7, 7, 7, 0, 0, 0]);
    zero_rest(&mut out, 9);
    assert_eq!(out, [7, 7, 7, 7, 7, 0, 0, 0]);
}

/// Slots by the 2020 order, which the argument shapes at
/// the title's call sites match (0x18, 0x20, 0x30 and 0x40 are called).
/// Spare slots follow, as on the factory: a method a newer interface adds
/// logs its offset instead of jumping into whatever lies past the table.
static QUEUE_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<Queue> as *const (),
    release::<Queue> as *const (),
    enqueue_request as *const (), // 0x18
    enqueue_status as *const (),  // 0x20
    missing::<5> as *const (),    // 0x28 (2020: fence signal)
    submit as *const (),          // 0x30
    missing::<7> as *const (),    // 0x38 (2020: cancel by tag)
    close as *const (),           // 0x40
    missing::<9> as *const (),    // 0x48 (2020: error event)
    missing::<10> as *const (),   // 0x50 (2020: error record)
    missing::<11> as *const (),   // 0x58 (2020: queue info)
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dstorage",
        dlls: &["xcrdapi.dll"],
        exports: vec![hle_export!(DStorageGetFactory)],
    }
}

/// vodka PR #856's tests (2b7b4d6, kstaff123, vodka issue #827), with the
/// switch's (2026-12-12, round 8).
#[cfg(test)]
pub(crate) mod inflate_tests {
    use super::*;

    /// On unless switched off (2026-12-12, round 8).
    #[test]
    fn a_cut_trailer_is_accepted_unless_switched_off() {
        assert!(cut_trailer_switch(None));
        assert!(cut_trailer_switch(Some("1")));
        assert!(!cut_trailer_switch(Some(" 0")));
        assert!(!cut_trailer_switch(Some("OFF")));
        assert!(!cut_trailer_switch(Some("no")));
    }

    /// 64 KiB that deflate packs into Huffman blocks with matches, as the
    /// title's blocks are.
    pub(crate) fn payload() -> Vec<u8> {
        let mut x = 0x2545_f491u32;
        (0..65536)
            .map(|i| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if i % 97 < 40 { b'a' + (i % 7) as u8 } else { (x >> 27) as u8 }
            })
            .collect()
    }

    /// `data` as one whole zlib stream: header, deflate data, Adler-32.
    pub(crate) fn zlib_stream(data: &[u8]) -> Vec<u8> {
        let mut buf = vec![0; zlib_rs::compress_bound(data.len())];
        let (stream, rc) = zlib_rs::compress_slice(&mut buf, data, zlib_rs::DeflateConfig::default());
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        let stream = stream.to_vec();
        let trailer = zlib_rs::adler32::adler32(1, data).to_be_bytes();
        assert_eq!(stream[stream.len() - 4..], trailer);
        stream
    }

    const BACKENDS: [bool; 2] = [true, false];

    #[test]
    fn a_stream_cut_inside_its_checksum_trailer_inflates_whole_with_both_backends() {
        let data = payload();
        let stream = zlib_stream(&data);
        for libdeflate in BACKENDS {
            for cut in 0..=4 {
                let mut out = vec![0xA5; data.len()];
                let n = inflate_with(libdeflate, &stream[..stream.len() - cut], &mut out);
                assert_eq!(n, Ok(data.len()), "libdeflate={libdeflate} cut={cut}");
                assert!(out == data, "libdeflate={libdeflate} cut={cut}");
            }
        }
    }

    #[test]
    fn deflate_data_cut_short_or_damaged_still_fails_with_both_backends() {
        let data = payload();
        let stream = zlib_stream(&data);
        // The end of the deflate data gone with the trailer, by a byte and
        // by many; bytes missing from the middle; a byte changed.
        let mut holed = stream.clone();
        holed.drain(stream.len() / 2..stream.len() / 2 + 3);
        let mut holed_and_cut = holed.clone();
        holed_and_cut.truncate(holed.len() - 2);
        let mut flipped = stream.clone();
        flipped[stream.len() / 2] ^= 0x10;
        let bad: [(&str, &[u8]); 8] = [
            ("cut 5", &stream[..stream.len() - 5]),
            ("cut 6", &stream[..stream.len() - 6]),
            ("cut 64", &stream[..stream.len() - 64]),
            ("half", &stream[..stream.len() / 2]),
            ("header only", &stream[..2]),
            ("holed", &holed),
            ("holed and cut", &holed_and_cut),
            ("flipped", &flipped),
        ];
        for libdeflate in BACKENDS {
            for (what, source) in bad {
                let mut out = vec![0xA5; data.len()];
                let (hr, n) = inflate_with(libdeflate, source, &mut out).unwrap_err();
                assert_eq!(hr, INVALID_DATA, "libdeflate={libdeflate} {what}");
                assert!(n <= data.len(), "libdeflate={libdeflate} {what}");
                if matches!(what, "cut 64" | "half") {
                    // What was decoded before the end of the source is there.
                    assert!(n > 0 && n < data.len(), "libdeflate={libdeflate} {what} n={n}");
                    assert!(out[..n] == data[..n], "libdeflate={libdeflate} {what}");
                }
            }
        }
    }

    #[test]
    fn a_checksum_that_does_not_match_fails_whole_or_cut_with_both_backends() {
        let data = payload();
        let stream = zlib_stream(&data);
        let at = stream.len() - 4;
        for libdeflate in BACKENDS {
            // All four bytes there, the last wrong.
            let mut wrong = stream.clone();
            wrong[at + 3] ^= 1;
            let mut out = vec![0; data.len()];
            assert_eq!(
                inflate_with(libdeflate, &wrong, &mut out),
                Err((INVALID_DATA, data.len())),
                "libdeflate={libdeflate}"
            );
            // The bytes of a cut trailer that are there are checked too.
            for cut in 1..=3 {
                let mut wrong = stream[..stream.len() - cut].to_vec();
                wrong[at] ^= 0x80;
                let mut out = vec![0; data.len()];
                assert_eq!(
                    inflate_with(libdeflate, &wrong, &mut out),
                    Err((INVALID_DATA, data.len())),
                    "libdeflate={libdeflate} cut={cut}"
                );
            }
        }
    }

    #[test]
    fn a_cut_trailer_passes_only_when_the_output_is_filled_exactly() {
        let data = payload();
        let stream = zlib_stream(&data);
        for libdeflate in BACKENDS {
            for cut in [0, 1, 4] {
                let source = &stream[..stream.len() - cut];
                // More than the destination holds: refused, cut or whole.
                let mut small = vec![0; data.len() - 1];
                assert_eq!(
                    inflate_with(libdeflate, source, &mut small).map_err(|(hr, _)| hr),
                    Err(INVALID_DATA),
                    "libdeflate={libdeflate} cut={cut}"
                );
                // Less than the destination: a whole stream passes as it
                // did, a cut one has nothing that says it is complete.
                let mut large = vec![0; data.len() + 1];
                let n = inflate_with(libdeflate, source, &mut large);
                if cut == 0 {
                    assert_eq!(n, Ok(data.len()), "libdeflate={libdeflate}");
                } else {
                    assert_eq!(n, Err((INVALID_DATA, data.len())), "libdeflate={libdeflate} cut={cut}");
                }
            }
            // An empty stream into an empty destination, and no stream.
            let empty = zlib_stream(&[]);
            assert_eq!(inflate_with(libdeflate, &empty, &mut []), Ok(0));
            assert_eq!(inflate_with(libdeflate, &[], &mut []), Err((INVALID_DATA, 0)));
            assert_eq!(inflate_with(libdeflate, &[0x78], &mut [0; 4]), Err((INVALID_DATA, 0)));
            assert_eq!(inflate_with(libdeflate, &[0x79, 0x9c, 3, 0], &mut []), Err((INVALID_DATA, 0)));
        }
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// `CMAC_DSTORAGE_FILE_READS` (larp-amd 40a2ad9, 2026-12-10): 1 to 64, else no limit.
    #[test]
    fn file_reads_limit_takes_one_to_sixty_four() {
        assert_eq!(file_reads_asked(None), Ok(None));
        assert_eq!(file_reads_asked(Some(" 2 ")), Ok(Some(2)));
        assert_eq!(file_reads_asked(Some("1")), Ok(Some(1)));
        assert_eq!(file_reads_asked(Some("64")), Ok(Some(64)));
        for bad in ["0", "65", "", "two", "-1"] {
            assert_eq!(file_reads_asked(Some(bad)), Err(()), "{bad:?}");
        }
    }

    /// No more reads hold a permit at once than the limit, and every waiter gets one.
    #[test]
    fn file_reads_limit_holds_at_most_its_count() {
        let limit = FileReadLimit::new(2);
        let (inside, most) = (AtomicU32::new(0), AtomicU32::new(0));
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..50 {
                        let _permit = limit.acquire();
                        let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        std::thread::yield_now();
                        inside.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert!(most.load(Ordering::SeqCst) <= 2);
        assert_eq!(*limit.available.lock().unwrap(), 2);
    }

    /// Oldest submitted first unless `fair` or `0` (ours, 2026-12-10).
    #[test]
    fn reads_start_oldest_first_unless_fair() {
        assert!(order_oldest_by(None));
        assert!(order_oldest_by(Some("oldest")));
        assert!(!order_oldest_by(Some(" fair ")));
        assert!(!order_oldest_by(Some("0")));
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 682324b (2026-12-10):
    /// libdeflate inflates as zlib-rs does: the same bytes, a stream short of
    /// the destination passing, one longer than it or with a bad checksum
    /// failing, and an empty stream into an empty destination passing.
    #[test]
    fn libdeflate_inflates_as_zlib_rs_does() {
        let deflate = |data: &[u8], level: i32| -> Vec<u8> {
            let mut buf = vec![0u8; zlib_rs::compress_bound(data.len())];
            let (packed, _) = zlib_rs::compress_slice(&mut buf, data, zlib_rs::DeflateConfig::new(level));
            packed.to_vec()
        };
        // Text-like repeats (dynamic blocks), noise (stored blocks), nothing.
        let text: Vec<u8> = (0..200_000u32).map(|i| b"the quick brown fox "[(i % 20) as usize] ^ ((i / 997) as u8 & 3)).collect();
        let noise: Vec<u8> = (0..70_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        for (data, level) in [(&text[..], 6), (&text[..], 1), (&noise[..], 9), (&[][..], 6)] {
            let packed = deflate(data, level);
            for room in [data.len(), data.len() + 64] {
                let (mut a, mut b) = (vec![0u8; room], vec![0u8; room]);
                assert_eq!(inflate_libdeflate(&packed, &mut a), Ok(data.len()));
                assert_eq!(inflate_zlib(&packed, &mut b), Ok(data.len()));
                assert_eq!(&a[..data.len()], data);
                assert_eq!(&b[..data.len()], data);
                // (Past a stream that ends short of the destination the two
                // need not agree: zlib-rs's fast copies write scratch there,
                // within the destination. Not compared.)
            }
            if !data.is_empty() {
                let short = data.len() - 1;
                assert_eq!(inflate_libdeflate(&packed, &mut vec![0u8; short]), Err(INVALID_DATA));
                assert_eq!(inflate_zlib(&packed, &mut vec![0u8; short]), Err(INVALID_DATA));
            }
            let mut bad = packed.clone();
            *bad.last_mut().unwrap() ^= 0x5a;
            let mut out = vec![0u8; data.len()];
            assert_eq!(inflate_libdeflate(&bad, &mut out), Err(INVALID_DATA));
            assert_eq!(inflate_zlib(&bad, &mut out), Err(INVALID_DATA));
        }
        // Not zlib at all.
        assert_eq!(inflate_libdeflate(&[1, 2, 3, 4], &mut [0u8; 16]), Err(INVALID_DATA));
    }

    #[test]
    fn invalid_source_errors_include_a_repair_hint() {
        assert!(failure_hint(INVALID_DATA).is_some_and(|hint| {
            hint.contains("compressed source") && hint.contains("verify its game files")
        }));
        assert!(failure_hint(END_OF_FILE).is_some_and(|hint| {
            hint.contains("requested range") && hint.contains("file size")
        }));
        assert_eq!(failure_hint(E_INVALIDARG), None);
    }

    /// The queue's table has spare slots past the 2020 ones, each its own
    /// logging stub, so a newer method never jumps past the table.
    #[test]
    fn the_queue_table_has_room_after_its_last_method() {
        let table = &QUEUE_VTABLE.0;
        assert!(table.len() >= 16, "{} slots", table.len());
        let spares = &table[12..];
        assert!(spares.iter().all(|f| !f.is_null()));
        for (i, f) in spares.iter().enumerate() {
            assert!(!spares[..i].contains(f), "spare slot {} repeats", 12 + i);
        }
    }

    #[test]
    fn the_staging_gate_charges_plain_files_and_the_overlapping_decode_buffers() {
        let base = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 64 << 20,
            source: std::ptr::null(), offset: 0, source_size: 8 << 20, intermediate_size: 24 << 20,
            tag: 0, name: std::ptr::null(),
        };
        let size = |options| staging_bytes(&Request { options, ..base });
        assert_eq!(size(0) * 4, STAGING);
        assert_eq!(size(MEMORY_SOURCE), 0);
        assert_eq!(size(ZLIB), 8 << 20);
        assert_eq!(size(ZLIB | 2), STAGING);
        assert_eq!(size(MEMORY_SOURCE | ZLIB | 2), 24 << 20);
    }

    #[test]
    fn staging_mb_is_clamped_to_the_documented_range() {
        assert_eq!(staging_mb(Some("16")), Some(16));
        assert_eq!(staging_mb(Some("512")), Some(512));
        assert_eq!(staging_mb(Some("15")), Some(16));
        assert_eq!(staging_mb(Some("513")), Some(512));
        assert_eq!(staging_mb(Some(" 100 ")), Some(100));
    }

    #[test]
    fn a_staging_size_past_u64_clamps_like_a_valid_huge_one() {
        // u64::MAX, 2^64, and u128::MAX: past the old parse width a value
        // used to fall through to the title's size instead of clamping.
        assert_eq!(staging_mb(Some("18446744073709551615")), Some(512));
        assert_eq!(staging_mb(Some("18446744073709551616")), Some(512));
        assert_eq!(staging_mb(Some("340282366920938463463374607431768211455")), Some(512));
        assert_eq!(staging_mb(Some("abc")), None);
        assert_eq!(staging_mb(Some("-5")), None);
        assert_eq!(staging_mb(Some("")), None);
        assert_eq!(staging_mb(None), None);
    }

    /// Workers reading one file at once each read through a handle of
    /// their own, which is kept for the next read.
    #[test]
    fn concurrent_reads_of_a_file_take_handles_of_their_own() {
        let path = std::env::temp_dir().join(format!("cmac-dstorage-readers-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let state = File {
            generation: 0,
            file: std::fs::File::open(&path).unwrap(),
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(false),
            id: None,
            len: std::sync::OnceLock::new(),
            traced: None,
        };
        let (mut a, mut b) = (state.reader().unwrap(), state.reader().unwrap());
        let handles = [state.file.as_raw_handle(), a.as_raw_handle(), b.as_raw_handle()];
        assert!(handles[0] != handles[1] && handles[0] != handles[2] && handles[1] != handles[2]);
        // Each its own file object (a duplicated handle would share one, and
        // its reads would still wait for each other): positions are apart.
        use std::io::Seek;
        a.seek(std::io::SeekFrom::Start(9)).unwrap();
        assert_eq!(b.stream_position().unwrap(), 0);
        state.readers.lock().unwrap().extend([a, b]);

        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
            source: file.cast_const(), offset: 40, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        let mut out = [0u8; 16];
        assert_eq!(read_from(&request, &mut out), Ok(()));
        assert_eq!(out[..], bytes[40..56]);
        let mut past = [0u8; 32];
        assert_eq!(read_from(&request, &mut past), Err(END_OF_FILE));
        // SAFETY: created above and not shared.
        assert_eq!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().len(), 2);
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// Only a drive known not to seek reads side by side: one that seeks,
    /// or one the host can't tell, keeps reading through its one handle.
    #[test]
    fn only_a_drive_known_not_to_seek_reads_side_by_side() {
        let path = std::env::temp_dir().join(format!("cmac-dstorage-seeks-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        for (seeks, side_by_side) in [(Some(false), true), (Some(true), false), (None, false)] {
            let state = File::new(std::fs::File::open(&path).unwrap(), seeks, None);
            assert_eq!(state.reader().is_some(), side_by_side, "{seeks:?}");
            let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
            let request = Request {
                options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
                source: file.cast_const(), offset: 8, source_size: 16, intermediate_size: 0, tag: 0,
                name: std::ptr::null(),
            };
            let mut out = [0u8; 16];
            assert_eq!(read_from(&request, &mut out), Ok(()));
            assert_eq!(out[..], bytes[8..24]);
            // A reopened handle is kept for the next read; none is opened otherwise.
            // SAFETY: created above and not shared.
            let kept = unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().len();
            assert_eq!(kept, usize::from(side_by_side), "{seeks:?}");
            release::<File>(file.cast());
        }

        // The real query, through `open_file`: the file starts the way
        // `File::new` says for whatever this drive answers.
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut raw = std::ptr::null_mut();
        assert_eq!(open_file(std::ptr::null(), wide.as_ptr(), std::ptr::null(), &mut raw), 0);
        // SAFETY: just created and not shared.
        let state = &unsafe { &*raw.cast::<Instance<File>>() }.state;
        assert_eq!(state.no_readers.load(Ordering::Relaxed), seek_penalty(&state.file) != Some(false));
        release::<File>(raw.cast());
        std::fs::remove_file(&path).unwrap();
    }

    /// A file the host refuses to reopen (here: held without sharing)
    /// stops trying and reads through its own handle, to the end and past.
    #[test]
    fn a_file_that_cannot_be_reopened_reads_through_its_own_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("cmac-dstorage-unshared-{}", std::process::id()));
        let bytes: Vec<u8> = (0..64u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let state = File {
            generation: 0,
            file: std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap(),
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(false),
            id: None,
            len: std::sync::OnceLock::new(),
            traced: None,
        };
        assert!(state.reader().is_none());
        assert!(state.no_readers.load(Ordering::Relaxed));

        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = |offset| Request {
            options: 0, destination: std::ptr::null_mut(), _page_offset: 0, destination_size: 16,
            source: file.cast_const(), offset, source_size: 16, intermediate_size: 0, tag: 0,
            name: std::ptr::null(),
        };
        for _ in 0..2 {
            let mut out = [0u8; 16];
            assert_eq!(read_from(&request(48), &mut out), Ok(()));
            assert_eq!(out[..], bytes[48..64]);
            assert_eq!(read_from(&request(56), &mut out), Err(END_OF_FILE));
        }
        // SAFETY: created above and not shared.
        assert!(unsafe { &*file.cast::<Instance<File>>() }.state.readers.lock().unwrap().is_empty());
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }

    // The next three: from vodka (skuza-oss/vodka, GPL-3.0-or-later) 43ba8a2 (#4657, after #2619); 2026-12-22.
    #[test]
    fn archive_pressure_reclaims_once_and_resumes_at_the_unread_suffix() {
        let released = std::cell::Cell::new(false);
        let mut out = [0; 4];
        let mut calls = 0;
        let mut waits = Vec::new();
        let result = read_exact_with(&mut out, 17, |buf, at| {
            calls += 1;
            match calls {
                1 => {
                    assert_eq!(at, 17);
                    buf[..2].copy_from_slice(b"ab");
                    Ok(2)
                }
                2 => Err(std::io::Error::from_raw_os_error(1450)),
                3 => {
                    assert!(released.get());
                    assert_eq!(at, 19);
                    buf.copy_from_slice(b"cd");
                    Ok(2)
                }
                _ => unreachable!(),
            }
        }, || released.set(true), |d| waits.push(d));
        assert_eq!(result, Ok(()));
        assert_eq!(&out, b"abcd");
        assert!(waits.is_empty());
    }

    #[test]
    fn archive_pressure_is_bounded_and_other_errors_pass_through() {
        use std::time::Duration;
        let pressure = 0x8007_05aau32 as i32;
        let denied = 0x8007_0005u32 as i32;
        for (first, last, expected, done, reclaims, expected_waits) in [
            (5, Ok(0), denied, 2, 0, 0),
            (1450, Err(1450), pressure, 3, 1, RETRY_WAITS_MS.len()),
            (1450, Err(5), denied, 3, 1, 0),
            (1450, Ok(0), END_OF_FILE, 3, 1, 0),
        ] {
            let mut out = [0; 4];
            let mut steps = [Ok(2), Err(first), Ok(1)].into_iter();
            let mut releases = 0;
            let mut waits = Vec::new();
            let result = read_exact_with(
                &mut out,
                17,
                |buf, at| {
                    assert_eq!(at + buf.len() as u64, 21);
                    match steps.next().unwrap_or(last) {
                        Ok(n) => {
                            buf[..n].fill(1);
                            Ok(n)
                        }
                        Err(code) => Err(std::io::Error::from_raw_os_error(code)),
                    }
                },
                || releases += 1,
                |d| waits.push(d),
            );
            assert_eq!(result, Err((done, expected)));
            assert_eq!(releases, reclaims);
            assert_eq!(waits.len(), expected_waits);
            if expected_waits > 0 {
                let expected_schedule: Vec<_> = RETRY_WAITS_MS.into_iter().map(Duration::from_millis).collect();
                assert_eq!(waits, expected_schedule);
            }
            assert_eq!(out, if done == 2 { [1, 1, 0, 0] } else { [1, 1, 1, 0] });
        }
    }

    #[test]
    fn transient_resource_errors_back_off_and_recover() {
        use std::time::Duration;
        for code in [8, 14, 1450, 1451, 1452, 1453, 1455] {
            assert!(is_transient_resource_error(&std::io::Error::from_raw_os_error(code)));
        }
        for code in [2, 5, 38, 1454] {
            assert!(!is_transient_resource_error(&std::io::Error::from_raw_os_error(code)));
        }
        assert!(RETRY_WAITS_MS.iter().sum::<u64>() < 2000);

        let mut out = [0; 4];
        let mut calls = 0;
        let mut releases = 0;
        let mut waits = Vec::new();
        let result = read_exact_with(
            &mut out,
            100,
            |buf, at| {
                calls += 1;
                match calls {
                    1 => Err(std::io::Error::from_raw_os_error(1455)),
                    2 => Err(std::io::Error::from_raw_os_error(8)),
                    3 => Err(std::io::Error::from_raw_os_error(14)),
                    4 => {
                        assert_eq!(at, 100);
                        buf.copy_from_slice(b"wxyz");
                        Ok(4)
                    }
                    _ => unreachable!(),
                }
            },
            || releases += 1,
            |d| waits.push(d),
        );
        assert_eq!(result, Ok(()));
        assert_eq!(&out, b"wxyz");
        assert_eq!(releases, 1);
        assert_eq!(waits, [Duration::from_millis(2), Duration::from_millis(5)]);
    }

    fn queue_for_test() -> *mut Instance<Queue> {
        let desc = QueueDesc { source_type: 0, capacity: 8, priority: 0, name: std::ptr::null(), unknown: 1 };
        let mut raw = std::ptr::null_mut();
        assert_eq!(create_queue(std::ptr::null(), &desc, std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    #[test]
    fn cancelling_a_queue_leaves_an_overlapping_running_read_protected() {
        let (a, b) = (queue_for_test(), queue_for_test());
        let mut bytes = [0u8; 96];
        let source = [1u8; 32];
        let at = bytes.as_ptr() as usize;
        let r = Request {
            options: MEMORY_SOURCE, destination: bytes.as_mut_ptr().cast(), _page_offset: 0, destination_size: 32,
            source: source.as_ptr().cast(), offset: 0, source_size: 32, intermediate_size: 0, tag: 0, name: std::ptr::null(),
        };
        enqueue_request(a, &r);
        enqueue_request(b, &r);
        enqueue_request(b, &Request { destination: bytes[64..].as_mut_ptr().cast(), ..r });
        assert!(destination_in_flight(at + 64, 32));

        let scheduler = scheduler().unwrap();
        // SAFETY: the test holds its newly created queues until `release`.
        let (id, other) = unsafe { ((*a).state.id, (*b).state.id) };
        // (2026-12-23, wave 1 integration.) `start` below takes the oldest submitted read of
        // any lane, and the scheduler is the process's: a read another test submitted that no
        // worker has taken yet would be handed to this test (and that test's read never runs).
        // Wait, with the lock held at the end, until no other lane has a submitted read.
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let mut lanes = loop {
            let lanes = scheduler.lock();
            let busy = lanes.lanes.iter().any(|(&l, lane)| l != id && l != other && !lane.reads.is_empty());
            if !busy || Instant::now() >= deadline {
                break lanes;
            }
            drop(lanes);
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        let job = {
            lanes.submit(id);
            assert!(lock_destinations(&lanes.destinations).meets(at, 32));
            let job = lanes.start().expect("the submitted read");
            assert_eq!(job.lane, id);
            drop(lanes);
            job
        };
        close(b);
        assert!(!destination_in_flight(at + 64, 32));
        assert!(destination_in_flight(at + 31, 1));
        scheduler.lock().finish(&job, Err(E_INVALIDARG));
        assert!(!destination_in_flight(at, 32));
        release(a);
        release(b);
    }

    #[test]
    fn every_submitted_read_runs_when_one_worker_is_woken_per_read() {
        let desc = QueueDesc { source_type: 0, capacity: 16, priority: 0, name: std::ptr::null(), unknown: 1 };
        let mut raw = std::ptr::null_mut();
        assert_eq!(create_queue(std::ptr::null(), &desc, std::ptr::null(), &mut raw), S_OK);
        let queue: *mut Instance<Queue> = raw.cast();
        let source = [7u8; 32];
        let mut bytes = vec![0u8; 32 * 12];
        // Three submits of four reads each, quickly after one another: the
        // workers woken for one find the next's reads too, or wait again.
        for batch in 0..3 {
            for read in 0..4 {
                let at = (batch * 4 + read) * 32;
                enqueue_request(queue, &Request {
                    options: MEMORY_SOURCE, destination: bytes[at..].as_mut_ptr().cast(), _page_offset: 0,
                    destination_size: 32, source: source.as_ptr().cast(), offset: 0, source_size: 32,
                    intermediate_size: 0, tag: 0, name: std::ptr::null(),
                });
            }
            submit(queue);
        }
        let start = std::time::Instant::now();
        let scheduler = scheduler().unwrap();
        loop {
            let left = {
                let lanes = scheduler.lock();
                // SAFETY: the test holds its newly created queue until `release`.
                let id = unsafe { (*queue).state.id };
                lanes.lanes.get(&id).map_or(0, |l| l.reads.len() + l.running.len())
            };
            if left == 0 {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "{left} reads never ran");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(bytes.iter().all(|&b| b == 7));
        release(queue);
    }

    #[test]
    fn dstorage_workers_are_capped_by_installed_and_available_memory() {
        assert_eq!(dstorage_workers_for(Some(15), Some(16), 16), 4);
        assert_eq!(dstorage_workers_for(Some(16), Some(16), 16), 4);
        assert_eq!(dstorage_workers_for(Some(17), Some(16), 16), 6);
        assert_eq!(dstorage_workers_for(Some(23), Some(16), 16), 6);
        assert_eq!(dstorage_workers_for(Some(24), Some(16), 16), 6);
        assert_eq!(dstorage_workers_for(Some(25), Some(16), 16), 12);
        assert_eq!(dstorage_workers_for(Some(31), Some(16), 24), 12);
        assert_eq!(dstorage_workers_for(Some(32), Some(16), 16), 12);
        assert_eq!(dstorage_workers_for(Some(33), Some(16), 32), 16);
        assert_eq!(dstorage_workers_for(Some(63), Some(16), 32), 16);
        assert_eq!(dstorage_workers_for(Some(64), Some(16), 32), 16);
        assert_eq!(dstorage_workers_for(Some(65), Some(16), 32), 24);
        assert_eq!(dstorage_workers_for(Some(128), Some(16), 32), 24);
        assert_eq!(dstorage_workers_for(None, Some(16), 12), 8);
        assert_eq!(dstorage_workers_for(Some(32), Some(16), 4), 4);
        assert_eq!(dstorage_workers_for(Some(16), Some(16), 0), 1);
        assert_eq!(dstorage_workers_for(Some(32), Some(8), 16), 12);
        assert_eq!(dstorage_workers_for(Some(32), Some(7), 16), 4);
        assert_eq!(dstorage_workers_for(Some(32), Some(4), 16), 4);
        assert_eq!(dstorage_workers_for(Some(32), Some(3), 16), 2);
        assert_eq!(dstorage_workers_for(Some(32), Some(2), 16), 2);
        assert_eq!(dstorage_workers_for(Some(32), Some(1), 16), 1);
        assert_eq!(dstorage_workers_for(Some(32), Some(0), 16), 1);
        assert_eq!(dstorage_workers_for(Some(32), None, 16), 12);
    }

    #[test]
    fn low_available_ram_reduces_default_worker_concurrency() {
        let installed_only = dstorage_workers_for(Some(32), None, 16);
        let pressure_aware = dstorage_workers_for(Some(32), Some(3), 16);
        assert_eq!(installed_only, 12);
        assert_eq!(pressure_aware, 2);
        assert_eq!(pressure_aware * 100 / installed_only, 16);
    }

    #[test]
    fn scheduler_is_none_when_no_worker_started() {
        // Pure construction: the started count is a field, so no spawn
        // failure needs staging; `available` is the decision `scheduler` makes.
        let with_workers = |started| {
            Box::leak(Box::new(Scheduler::new(test_lanes(32 << 20), started)))
        };
        let none: &'static Scheduler = with_workers(0);
        assert!(available(none).is_none());
        let some: &'static Scheduler = with_workers(1);
        assert!(std::ptr::eq(
            available(some).expect("a worker started"),
            some
        ));
    }

    /// The source's test (LARP More Better v0.8.1), here with our scheduler; 2026-12-22.
    #[test]
    fn empty_probe_bypasses_lanes_only_after_the_last_destination_leaves() {
        for (value, on) in [(None, true), (Some("1"), true), (Some("0"), false), (Some(" OFF "), false)] {
            assert_eq!(fast_empty_probe(value), on);
        }
        // (Merged 2026-12-22 with vodka v0.9.0's port: the index has a lock of its own here, shared by the
        // lanes and the scheduler; the test asks the same things through it. No guard of the index is
        // held across a probe: a probe that finds a read takes that lock itself.)
        let scheduler = Scheduler::new(test_lanes(32 << 20), 1);
        let dest = Some((0x1000, 32));
        let probe = || scheduler.destination_in_flight(0x101f, 1, true);
        {
            let lanes = scheduler.lock();
            lock_destinations(&lanes.destinations).add(None);
            assert!(!probe()); // would deadlock if the empty path locked lanes
            lock_destinations(&lanes.destinations).add(dest);
            lock_destinations(&lanes.destinations).add(dest);
        }
        std::thread::scope(|s| {
            s.spawn(|| {
                assert!(probe());
                assert!(!scheduler.destination_in_flight(0x1020, 1, true));
                lock_destinations(&scheduler.destinations).remove(dest);
            });
        });
        assert!(probe());
        assert!(scheduler.destination_in_flight(0x101f, 1, false));
        let lanes = scheduler.lock();
        lock_destinations(&lanes.destinations).remove(dest);
        assert!(!probe());
    }

    fn test_lanes(staging: u64) -> Lanes {
        Lanes::new(staging, false)
    }

    fn test_req(source_size: u32, options: u64) -> Request {
        Request {
            options,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: source_size,
            source: std::ptr::null(),
            offset: 0,
            source_size,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    #[test]
    fn submit_keeps_command_capacity_and_global_read_order_across_batches() {
        let mut lanes = test_lanes(32 << 20);
        lanes.lanes.insert(1, Lane::new(0, 8));
        lanes.lanes.insert(2, Lane::new(0, 8));
        let mut capacity = None;
        let mut address = None;
        for (batch, id) in [1, 2, 1].into_iter().enumerate() {
            let unsubmitted = lanes.lanes[&id].unsubmitted.clone();
            let mut pending = lock_batch(&unsubmitted);
            for item in 0..4 {
                let mut request = test_req(16, 0);
                request.tag = (batch * 4 + item) as u64;
                pending.commands.push(Command::Read(QueuedRequest::new(request), None));
            }
            if id == 1 {
                let held = *capacity.get_or_insert(pending.commands.capacity());
                let at = *address.get_or_insert(pending.commands.as_ptr());
                assert_eq!(pending.commands.capacity(), held);
                assert_eq!(pending.commands.as_ptr(), at);
            }
            drop(pending);
            lanes.submit(id);
            let pending = lock_batch(&unsubmitted);
            assert!(pending.commands.is_empty());
            assert_eq!(pending.limit, lanes.lanes[&id].room());
            if id == 1 {
                assert_eq!(pending.commands.capacity(), capacity.unwrap());
                assert_eq!(pending.commands.as_ptr(), address.unwrap());
            }
        }
        assert_eq!(lanes.next_seq, 12);
        let mut reads: Vec<_> = lanes.lanes.values().flat_map(|lane| {
            lane.reads.iter().map(|(seq, request, _, _)| (*seq, request.tag))
        }).collect();
        reads.sort_unstable();
        assert_eq!(reads, (0..12).map(|n| (n, n)).collect::<Vec<_>>());
        lanes.submit(1);
        assert_eq!(lanes.next_seq, 12);
        assert_eq!(lock_batch(&lanes.lanes[&1].unsubmitted).commands.capacity(), capacity.unwrap());
    }

    fn add_command(lanes: &Lanes, id: u64, command: Command) {
        lock_batch(&lanes.lanes[&id].unsubmitted).commands.push(command);
    }

    fn status_array_for_test(count: u32) -> Array {
        let mut raw = std::ptr::null_mut();
        assert_eq!(create_status_array(std::ptr::null(), count, std::ptr::null(), std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    fn test_status(array: Array, index: u32) -> Command {
        add_ref_instance(array);
        unsafe { &*array }.state.entries[index as usize].store(E_PENDING, Ordering::Release);
        Command::Status(Status { array, index, submitted: Stamp::now(), at: Instant::now() })
    }

    #[test]
    fn repeated_submit_preserves_status_boundaries_and_releases_status_ownership() {
        let array = status_array_for_test(2);
        let mut lanes = test_lanes(32 << 20);
        lanes.lanes.insert(1, Lane::new(0, 8));
        for _ in 0..3 {
            add_command(&lanes, 1, Command::Read(QueuedRequest::new(test_req(16, 0)), None));
            add_command(&lanes, 1, test_status(array, 0));
            add_command(&lanes, 1, Command::Read(QueuedRequest::new(test_req(16, 0)), None));
            add_command(&lanes, 1, test_status(array, 1));
            lanes.submit(1);
            assert_eq!(unsafe { &*array }.refs.load(Ordering::Acquire), 3);
            let first = lanes.start().unwrap();
            let second = lanes.start().unwrap();
            lanes.finish(&second, Err(E_INVALIDARG));
            assert_eq!(status_result(array, 0), E_PENDING);
            assert_eq!(status_result(array, 1), E_PENDING);
            lanes.finish(&first, Ok(()));
            assert_eq!(status_result(array, 0), S_OK);
            assert_eq!(status_result(array, 1), E_INVALIDARG);
            assert_eq!(unsafe { &*array }.refs.load(Ordering::Acquire), 1);
            assert!(lanes.lanes[&1].statuses.is_empty());
            assert!(lanes.lanes[&1].running.is_empty());
        }
        release(array);
    }

    #[test]
    fn closing_unsubmitted_status_releases_ownership_without_completing_it() {
        let queue = queue_for_test();
        let array = status_array_for_test(1);
        enqueue_status(queue, array, 0);
        assert_eq!(unsafe { &*array }.refs.load(Ordering::Acquire), 2);
        close(queue);
        assert_eq!(status_result(array, 0), E_PENDING);
        assert_eq!(unsafe { &*array }.refs.load(Ordering::Acquire), 1);
        release(queue);
        release(array);
    }

    fn panicking_execute(_request: &Request, _into: Option<&Destination>) -> Result<Served, HRESULT> {
        panic!("injected execute panic");
    }

    fn succeeding_execute(_request: &Request, _into: Option<&Destination>) -> Result<Served, HRESULT> {
        Ok(Served::Plain)
    }

    fn panicking_landed(_into: Destination, _ok: bool) {
        panic!("injected landed panic");
    }

    fn quiet_landed(_into: Destination, _ok: bool) {}

    /// A scheduler of one lane, its one plain read started (16 staging
    /// bytes held, the job in `running`), for `run_job`.
    fn scheduler_with_started_read(into: Option<Destination>) -> (Scheduler, Job, Array) {
        let array = status_array_for_test(1);
        let mut lanes = test_lanes(32 << 20);
        lanes.lanes.insert(1, Lane::new(0, 8));
        add_command(&lanes, 1, Command::Read(QueuedRequest::new(test_req(16, 0)), into));
        add_command(&lanes, 1, test_status(array, 0));
        lanes.submit(1);
        let scheduler = Scheduler::new(lanes, 1);
        let mut lanes = scheduler.lock();
        let job = lanes.start().expect("the submitted read");
        assert_eq!(lanes.staged, 16);
        assert_eq!(lanes.lanes[&1].running.len(), 1);
        drop(lanes);
        (scheduler, job, array)
    }

    /// What `run_job` must leave behind on every path: no staging held,
    /// nothing running (the set `close_lane` waits on), the status
    /// written.
    fn assert_lane_freed(scheduler: &Scheduler, array: Array, hr: HRESULT) {
        let lanes = scheduler.lock();
        assert_eq!(lanes.staged, 0, "the job's staging is released exactly once");
        assert!(lanes.lanes[&1].running.is_empty(), "close_lane would not wait");
        assert!(lanes.lanes[&1].statuses.is_empty(), "the status entry was written");
        assert_eq!(status_result(array, 0), hr);
    }

    #[test]
    fn a_panicking_execute_fails_the_request_and_frees_its_lane() {
        let (scheduler, job, array) = scheduler_with_started_read(None);
        drop(run_job(&scheduler, job, panicking_execute, quiet_landed, || ()));
        assert_lane_freed(&scheduler, array, WORKER_PANICKED);
        release(array);
    }

    #[test]
    fn a_panicking_landing_fails_the_request_and_frees_its_lane() {
        let (scheduler, job, array) = scheduler_with_started_read(Some(Destination::Title));
        drop(run_job(&scheduler, job, succeeding_execute, panicking_landed, || ()));
        assert_lane_freed(&scheduler, array, WORKER_PANICKED);
        release(array);
    }

    #[test]
    fn a_job_that_runs_and_lands_reports_success() {
        let (scheduler, job, array) = scheduler_with_started_read(Some(Destination::Title));
        drop(run_job(&scheduler, job, succeeding_execute, quiet_landed, || ()));
        assert_lane_freed(&scheduler, array, S_OK);
        release(array);
    }

    include!("dstorage/submit_bench.rs");

    fn push_read(lanes: &mut Lanes, id: u64, source_size: u32) {
        add_command(lanes, id, Command::Read(QueuedRequest::new(test_req(source_size, 0)), None));
        lanes.submit(id);
    }

    /// vodka 0.8.1 16e2d10: the guard is for the automatic shared pool only,
    /// and a read is urgent after 25 ms, or 8 ms for a high queue.
    #[test]
    fn priority_guard_is_limited_to_the_automatic_shared_pool() {
        use std::time::Duration;
        assert!(starvation_guard(None, 12, false, false));
        assert!(starvation_guard(Some("1"), 8, false, false));
        for off in ["0", " off ", "FALSE", "no"] {
            assert!(!starvation_guard(Some(off), 12, false, false));
        }
        assert!(!starvation_guard(None, 13, false, false));
        assert!(!starvation_guard(None, 12, true, false));
        assert!(!starvation_guard(None, 12, false, true));
        for (class, ms, urgent) in [(1, 24, false), (1, 25, true), (2, 7, false), (2, 8, true), (3, 8, true), (0, 30, true)] {
            assert_eq!(urgent_read(class, Duration::from_millis(ms)), urgent, "class {class} {ms} ms");
        }
    }

    // Streaming's order, from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later) 8c99259, ab92a48 and
    // c4a8763, with the tests of what is this tree's own (2026-12-22).

    #[test]
    fn each_streaming_switch_is_on_until_it_is_switched_off() {
        let all = |p: &Policy| [p.barrier_prio, p.land_protect, p.own_lock, p.reuse, p.store_yield, p.minute];
        assert_eq!(all(&Policy::from_env(|_| None)), [true; 6]);
        assert_eq!(all(&Policy::from_env(|_| Some(" off ".to_owned()))), [false; 6]);
        let names = [
            "CMAC_DSTORAGE_BARRIER_PRIO",
            "CMAC_DSTORAGE_LAND_PROTECT",
            "CMAC_DSTORAGE_OWN_LOCK",
            "CMAC_DSTORAGE_SPARES",
            "CMAC_DSTORAGE_STORE_YIELD",
            "CMAC_LOG_STORAGE",
        ];
        for (i, off) in names.into_iter().enumerate() {
            let mut expected = [true; 6];
            expected[i] = false;
            assert_eq!(all(&Policy::from_env(|name| (name == off).then(|| "0".to_owned()))), expected, "{off}");
        }
    }

    /// The learning plan's Phase 0 (2026-12-23): the streaming is measured on an AMD card, on
    /// another only with the library on there (`CMAC_NVIDIA_NEW_WORK`), never with
    /// `CMAC_LOG_STORAGE=0`; on an AMD card the library is not even asked.
    #[test]
    fn the_streaming_is_measured_on_amd_only_unless_the_library_runs() {
        assert!(measure_on(true, true, || unreachable!()));
        assert!(!measure_on(true, false, || false), "an NVIDIA card counts nothing new");
        assert!(measure_on(true, false, || true));
        assert!(!measure_on(false, true, || true));
        assert!(!measure_on(false, false, || true));
    }

    /// A poll stamp becomes its instant with no clock read: the black box's pending-poll age.
    #[test]
    fn a_poll_stamp_maps_back_to_its_instant() {
        let stamp = poll_clock_us();
        let at = poll_instant(stamp);
        let now = Instant::now();
        assert!(at <= now);
        assert!(now.duration_since(at) < std::time::Duration::from_secs(5));
        assert_eq!(poll_instant(1), poll_clock_start());
    }

    #[test]
    fn the_staging_floor_follows_the_installed_memory() {
        assert_eq!(staging_floor(None), STAGING);
        assert_eq!(staging_floor(Some(13)), STAGING);
        assert_eq!(staging_floor(Some(14)), 64 << 20);
        assert_eq!(staging_floor(Some(19)), 64 << 20);
        assert_eq!(staging_floor(Some(20)), 96 << 20);
    }

    #[test]
    fn the_first_pending_poll_counts_once_a_use_even_when_held_up_into_the_next() {
        let state = StatusArray::new(1, true);
        assert_eq!(state.result(0, || unreachable!()), S_OK);
        assert_eq!(state.result(1, || unreachable!()), E_INVALIDARG);
        assert!(!state.begin(1));
        assert!(state.begin(0));
        // Held up exactly between seeing it pending and writing when.
        assert_eq!(
            state.result(0, || {
                state.entries[0].store(S_OK, Ordering::Release);
                assert!(state.begin(0));
                10
            }),
            E_PENDING
        );
        assert_eq!(state.first_poll[0].load(Ordering::Relaxed) & 1, 1);
        assert_eq!(state.result(0, || 20), E_PENDING);
        assert_eq!(state.result(0, || unreachable!()), E_PENDING);
        assert_eq!(state.first_poll[0].load(Ordering::Relaxed), 20 << 1);
        state.entries[0].store(END_OF_FILE, Ordering::Release);
        assert_eq!(state.result(0, || unreachable!()), END_OF_FILE);
        let off = StatusArray::new(1, false);
        assert!(off.first_poll.is_empty());
        assert!(off.begin(0));
        assert_eq!(off.result(0, || unreachable!()), E_PENDING);
    }

    /// Submits a status entry on queue `id`; the array stays alive with the
    /// entry handed back.
    fn push_status(lanes: &mut Lanes, id: u64) -> Status {
        let state = StatusArray::new(1, true);
        assert!(state.begin(0));
        let array: Array = Instance::create(Object::new("dstorage status array", &STATUS_VTABLE), state).cast();
        let status = || Status { array, index: 0, submitted: Stamp::now(), at: Instant::now() };
        let observer = status();
        add_ref_instance(array);
        add_command(lanes, id, Command::Status(status()));
        lanes.submit(id);
        observer
    }

    /// A read of queue 1, whose turn it is, and after it `reads` reads of
    /// queue 2 with the entry the title will ask for; both real-time.
    fn realtime_barrier(reads: usize, enabled: bool) -> (Lanes, Status) {
        let mut lanes = Lanes::new(STAGING, enabled);
        for id in [1, 2] {
            lanes.lanes.insert(id, Lane::new(2, 128));
        }
        push_read(&mut lanes, 1, 32);
        for _ in 0..reads {
            push_read(&mut lanes, 2, 32);
        }
        let status = push_status(&mut lanes, 2);
        (lanes, status)
    }

    #[test]
    fn only_the_last_reads_of_a_batch_waited_for_long_go_ahead_of_their_turn() {
        for (enabled, polled, reads, age, expected) in [
            (false, true, 1, 50_000, 1),
            (true, false, 1, 50_000, 1),
            (true, true, 32, 49_999, 1),
            (true, true, 32, 50_000, 2),
            (true, true, 33, 50_000, 1),
        ] {
            let (mut lanes, status) = realtime_barrier(reads, enabled);
            // This read is on the other side of the entry.
            push_read(&mut lanes, 2, 32);
            assert_eq!(status.first_poll(), None);
            if polled {
                assert!(!is_complete(status.array, 0));
            }
            let now = status.first_poll().unwrap_or(0) + age;
            let job = lanes.start_with_clock(|| now).unwrap();
            assert_eq!(job.lane, expected);
            assert_eq!(lanes.barrier_overrides, u8::from(expected == 2));
            lanes.finish(&job, Ok(()));
        }
        // Never ahead of a queue of another priority.
        for class in 0..3 {
            let (mut lanes, status) = realtime_barrier(1, true);
            lanes.lanes.get_mut(&1).unwrap().class = class;
            assert!(!is_complete(status.array, 0));
            assert_eq!(lanes.start_with_clock(|| unreachable!()).unwrap().lane, 1);
        }
    }

    #[test]
    fn the_queue_whose_turn_it_was_has_it_after_three_others() {
        let (mut lanes, status) = realtime_barrier(8, true);
        assert_eq!(status.state().result(0, || 20), E_PENDING);
        for expected in [2, 2, 2, 1] {
            let job = lanes.start_with_clock(|| 50_020).unwrap();
            assert_eq!(job.lane, expected);
            assert_eq!(lanes.lane_now[3], 0);
            lanes.finish(&job, Ok(()));
        }
        assert_eq!(lanes.lanes[&2].clock, 96);
        assert_eq!(lanes.clock[3], 128);
        assert_eq!(lanes.barrier_overrides, 0);
        // A request that waited for staging space and has it now goes first.
        push_read(&mut lanes, 1, 32);
        let seq = lanes.lanes[&1].reads[0].0;
        // (Older than what is left of queue 2, so that its turn has come.)
        lanes.lanes.get_mut(&2).unwrap().reads.iter_mut().for_each(|r| r.0 += 100);
        lanes.lanes.get_mut(&2).unwrap().statuses[0].0 += 100;
        lanes.blocked = Some(BlockedWinner { lane: 1, seq, bypasses: MAX_HOL_BYPASS });
        assert_eq!(lanes.start_with_clock(|| unreachable!()).unwrap().lane, 1);
    }

    #[test]
    fn reads_of_other_priorities_between_them_do_not_reset_the_count() {
        let (mut lanes, status) = realtime_barrier(8, true);
        assert_eq!(status.state().result(0, || 20), E_PENDING);
        lanes.lanes.insert(3, Lane::new(1, 8));
        // High reads cost 30 ticks each, just under the 32 of the real-time ones.
        for _ in 0..4 {
            push_read(&mut lanes, 3, 3);
        }
        for expected in [3, 2, 3, 2, 3, 2, 3, 1] {
            let job = lanes.start_with_clock(|| 50_020).unwrap();
            assert_eq!(job.lane, expected);
            lanes.finish(&job, Ok(()));
        }
        assert_eq!(lanes.barrier_overrides, 0);
    }

    #[test]
    fn a_batch_waited_for_takes_no_staging_bypass_and_no_space_that_is_not_there() {
        for (sizes, expected) in [([64, 16, 16], 2), ([16, 16, 64], 1)] {
            let mut lanes = Lanes::new(64, true);
            lanes.barrier_overrides = 2;
            lanes.staged = 32;
            for (id, size) in [1, 2, 3].into_iter().zip(sizes) {
                lanes.lanes.insert(id, Lane::new(2, 8));
                push_read(&mut lanes, id, size);
            }
            let status = push_status(&mut lanes, 3);
            assert!(!is_complete(status.array, 0));
            let job = lanes.start_with_clock(|| u64::MAX).unwrap();
            assert_eq!(job.lane, expected);
            assert_eq!(lanes.staged, 48);
            assert_eq!(lanes.blocked.map(|b| b.bypasses), (expected == 2).then_some(1));
            assert_eq!(lanes.barrier_overrides, if expected == 2 { 2 } else { 0 });
        }
    }

    #[test]
    fn the_batch_waited_for_longest_goes_first_up_to_its_entry() {
        let (mut lanes, status) = realtime_barrier(2, true);
        push_read(&mut lanes, 2, 32);
        lanes.lanes.insert(3, Lane::new(2, 8));
        push_read(&mut lanes, 3, 32);
        let older = push_status(&mut lanes, 3);
        assert_eq!(older.state().result(0, || 10), E_PENDING);
        assert_eq!(status.state().result(0, || 20), E_PENDING);
        let next = |lanes: &mut Lanes| lanes.start_with_clock(|| 50_020).unwrap();
        let other = next(&mut lanes);
        assert_eq!(other.lane, 3);
        lanes.finish(&other, Ok(()));
        assert_eq!(status_result(older.array, 0), S_OK);
        let a = next(&mut lanes);
        let b = next(&mut lanes);
        assert_eq!((a.lane, b.lane), (2, 2));
        assert!(a.seq < b.seq);
        assert!(lanes.polled_realtime(|_| true, || u64::MAX).is_none());
        assert_eq!(next(&mut lanes).lane, 1);
        lanes.finish(&b, Err(E_INVALIDARG));
        assert!(!is_complete(status.array, 0));
        lanes.finish(&a, Err(END_OF_FILE));
        assert_eq!(status_result(status.array, 0), END_OF_FILE);
        assert_eq!(lanes.lanes[&2].reads.len(), 1);
    }

    /// A raised worker lowers itself once the landing is done and before it
    /// takes the scheduler's lock and tells the title.
    #[test]
    fn a_worker_lowers_itself_between_the_landing_and_the_lock() {
        static LANDED: AtomicBool = AtomicBool::new(false);
        fn note_landed(_into: Destination, _ok: bool) {
            LANDED.store(true, Ordering::Release);
        }
        let (scheduler, job, array) = scheduler_with_started_read(Some(Destination::Title));
        let mut lowered = false;
        drop(run_job(&scheduler, job, succeeding_execute, note_landed, || {
            assert!(LANDED.load(Ordering::Acquire));
            assert!(scheduler.lanes.try_lock().is_ok(), "no change of priority under the lock");
            assert_eq!(status_result(array, 0), E_PENDING);
            lowered = true;
        }));
        assert!(lowered);
        assert_lane_freed(&scheduler, array, S_OK);
        release(array);
    }

    /// The title's enqueues and the pager's question wait for no worker.
    #[test]
    fn a_batch_is_filled_and_asked_about_while_the_scheduler_is_locked() {
        let mut lanes = test_lanes(STAGING);
        lanes.lanes.insert(1, Lane::new(0, 8));
        let batch = lanes.lanes[&1].unsubmitted.clone();
        let scheduler = Scheduler::new(lanes, 1);
        let held = scheduler.lock();
        let (done, waits) = std::sync::mpsc::channel();
        let filled = std::thread::scope(|scope| {
            let (scheduler, batch) = (&scheduler, &batch);
            scope.spawn(move || {
                for at in [0x1_0000usize, 0x3_0000] {
                    let request = Request { destination: at as *mut c_void, ..test_req(0x1_0000, 0) };
                    scheduler.enqueue(1, batch, Command::Read(QueuedRequest::new(request), None));
                }
                let asked = lock_destinations(&scheduler.destinations);
                done.send([0x1_0000, 0x2_0000, 0x3_ffff].map(|at| asked.meets(at, 1))).unwrap();
            });
            let filled = waits.recv_timeout(Duration::from_secs(10));
            drop(held); // (before a failure here: the thread would wait for it)
            filled
        });
        assert_eq!(filled.expect("the enqueues waited for the scheduler's lock"), [true, false, true]);
        assert_eq!(lock_batch(&batch).commands.len(), 2);
        scheduler.submit(1);
        let mut lanes = scheduler.lock();
        for _ in 0..2 {
            let job = lanes.start().unwrap();
            lanes.finish(&job, Ok(()));
        }
        assert!(!lock_destinations(&scheduler.destinations).meets(0, usize::MAX));
    }

    /// A queue keeps one slot free, counts what has finished since its last
    /// submit before it submits by itself, and only then does so.
    #[test]
    fn a_full_batch_goes_early_only_when_the_queue_has_no_room() {
        let mut lanes = test_lanes(STAGING);
        lanes.lanes.insert(1, Lane::new(0, 4));
        let batch = lanes.lanes[&1].unsubmitted.clone();
        let scheduler = Scheduler::new(lanes, 1);
        let read = || Command::Read(QueuedRequest::new(test_req(16, 0)), None);
        for _ in 0..3 {
            scheduler.enqueue(1, &batch, read());
        }
        scheduler.submit(1);
        assert_eq!(lock_batch(&batch).limit, 0);
        for _ in 0..2 {
            let mut lanes = scheduler.lock();
            let job = lanes.start().unwrap();
            lanes.finish(&job, Ok(()));
        }
        // Two slots are free again: both are used, nothing goes early.
        for _ in 0..2 {
            scheduler.enqueue(1, &batch, read());
        }
        assert_eq!((lock_batch(&batch).commands.len(), scheduler.lock().lanes[&1].reads.len()), (2, 1));
        // Full, and the title has not submitted: the batch goes now, and the
        // command waits for a slot a finished read gives back.
        std::thread::scope(|scope| {
            let (scheduler, batch) = (&scheduler, &batch);
            let title = scope.spawn(move || {
                scheduler.enqueue(1, batch, Command::Read(QueuedRequest::new(test_req(16, 0)), None));
            });
            let began = Instant::now();
            loop {
                let mut lanes = scheduler.lock();
                if lanes.lanes[&1].reads.len() == 3 {
                    let job = lanes.start().unwrap();
                    lanes.finish(&job, Ok(()));
                    scheduler.finished.notify_all();
                    break;
                }
                drop(lanes);
                assert!(began.elapsed() < Duration::from_secs(10), "the full batch never went");
                std::thread::yield_now();
            }
            title.join().unwrap();
        });
        assert_eq!((lock_batch(&batch).commands.len(), scheduler.lock().lanes[&1].reads.len()), (1, 2));
    }

    /// Woken once the lock is free, a waiting worker still finds its read.
    #[test]
    fn a_waiting_worker_wakes_for_a_submit_with_a_read() {
        let mut lanes = test_lanes(STAGING);
        lanes.lanes.insert(1, Lane::new(0, 8));
        let batch = lanes.lanes[&1].unsubmitted.clone();
        let scheduler = Scheduler::new(lanes, 1);
        std::thread::scope(|scope| {
            let (ready, waiting) = std::sync::mpsc::channel();
            let s = &scheduler;
            let worker = scope.spawn(move || {
                let mut lanes = s.lock();
                assert!(lanes.start().is_none());
                ready.send(()).unwrap();
                let began = Instant::now();
                loop {
                    lanes.idle += 1;
                    let (guard, _) = s.work.wait_timeout(lanes, Duration::from_secs(5)).unwrap();
                    lanes = guard;
                    lanes.idle -= 1;
                    if let Some(job) = lanes.start() {
                        lanes.finish(&job, Ok(()));
                        return (job.seq, began.elapsed());
                    }
                    assert!(began.elapsed() < Duration::from_secs(5), "the worker stayed asleep");
                }
            });
            waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            // (The worker holds the lock until it waits.) A submit with
            // nothing in it wakes nobody.
            s.submit(1);
            s.enqueue(1, &batch, Command::Read(QueuedRequest::new(test_req(64, 0)), None));
            s.submit(1);
            let (seq, took) = worker.join().unwrap();
            assert_eq!(seq, 0);
            assert!(took < Duration::from_secs(5));
        });
    }

    #[test]
    fn queue_priority_preserves_all_four_console_classes() {
        let classes = [-1, 0, 1, 2].map(|priority| Lane::new(priority, 8).class);
        assert_eq!(classes, [0, 1, 2, 3]);
        assert_eq!(Lane::new(i8::MIN, 8).class, 0);
        assert_eq!(Lane::new(i8::MAX, 8).class, 3);
    }

    #[test]
    fn realtime_lane_has_its_own_virtual_clock_after_high_starts() {
        let mut lanes = test_lanes(32 << 20);
        lanes.lanes.insert(1, Lane::new(1, 8));
        lanes.lanes.insert(2, Lane::new(1, 8));
        lanes.lanes.insert(3, Lane::new(2, 8));
        push_read(&mut lanes, 1, 1 << 20);
        push_read(&mut lanes, 2, 1 << 20);
        push_read(&mut lanes, 3, 1 << 20);

        // The first high-priority request ties at virtual time zero and starts
        // before real-time. Once high advances its class clock, real-time must
        // win before another high lane; the old three-class clamp merged them.
        let high = lanes.start().expect("high-priority request starts");
        assert_eq!(high.lane, 1);
        lanes.finish(&high, Ok(()));

        let realtime = lanes.start().expect("real-time request starts next");
        assert_eq!(realtime.lane, 3);
        lanes.finish(&realtime, Ok(()));
    }

    #[test]
    fn start_bypasses_head_of_line_blocking_across_lanes_and_allows_first_large_request() {
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 8));
        lanes.lanes.insert(2, Lane::new(0, 8));

        // First large request (> staging) is still allowed when staged == 0.
        push_read(&mut lanes, 1, 20 << 20);
        let mut large = lanes.start().expect("first large request allowed");
        assert_eq!(large.lane, 1);
        assert_eq!(lanes.staged, 20 << 20);
        lanes.release_staging(&mut large);
        assert_eq!(lanes.staged, 0);
        assert_eq!(large.staging, 0);
        lanes.finish(&large, Ok(()));
        assert_eq!(lanes.staged, 0);

        // Hold 10 MiB in flight; high-priority lane 1 wants 12 MiB (doesn't fit),
        // normal-priority lane 2 wants 4 MiB (fits) -> lane 2 starts instead of HoL blocking.
        push_read(&mut lanes, 2, 10 << 20);
        let hold = lanes.start().expect("10 MiB request fits");
        assert_eq!(lanes.staged, 10 << 20);

        push_read(&mut lanes, 1, 12 << 20);
        push_read(&mut lanes, 2, 4 << 20);

        let small = lanes.start().expect("smaller lane 2 request bypasses HoL");
        assert_eq!(small.lane, 2);
        assert_eq!(lanes.staged, 14 << 20);
        assert!(!lanes.starved);

        // Now only lane 1's 12 MiB remains and doesn't fit -> starved.
        assert!(lanes.start().is_none());
        assert!(lanes.starved);

        lanes.finish(&hold, Ok(()));
        lanes.finish(&small, Ok(()));
        assert_eq!(lanes.staged, 0);
        let now_fits = lanes.start().expect("lane 1 fits once staging freed");
        assert_eq!(now_fits.lane, 1);
        lanes.finish(&now_fits, Ok(()));
    }

    #[test]
    fn start_prevents_hol_starvation_under_sustained_small_requests() {
        // 1. Sustained stream of small requests while a holding job keeps staging > 0.
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 32));
        lanes.lanes.insert(2, Lane::new(0, 64));

        push_read(&mut lanes, 2, 10 << 20);
        let hold = lanes.start().expect("10 MiB hold starts");
        assert_eq!(lanes.staged, 10 << 20);

        push_read(&mut lanes, 1, 12 << 20);
        for _ in 0..8 {
            push_read(&mut lanes, 2, 2 << 20);
        }

        let mut bypasses = 0usize;
        for _ in 0..(MAX_HOL_BYPASS + 4) {
            if let Some(job) = lanes.start() {
                assert_eq!(job.lane, 2, "only small fitting requests may bypass hold");
                bypasses += 1;
                lanes.finish(&job, Ok(()));
                push_read(&mut lanes, 2, 2 << 20);
            } else {
                assert!(lanes.starved);
                break;
            }
        }
        assert_eq!(bypasses, MAX_HOL_BYPASS);

        lanes.finish(&hold, Ok(()));
        assert_eq!(lanes.staged, 0);
        let large = lanes
            .start()
            .expect("blocked large winner starts immediately after drain");
        assert_eq!(large.lane, 1);
        assert_eq!(large.staging, 12 << 20);
        lanes.finish(&large, Ok(()));

        // 2. Partial drain where hold finishes while a 6 MiB bypass stays in flight:
        //    subsequent 6 MiB requests cannot keep staged >= 6 MiB forever.
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 32));
        lanes.lanes.insert(2, Lane::new(0, 64));

        push_read(&mut lanes, 2, 8 << 20);
        let hold = lanes.start().expect("8 MiB hold starts");
        push_read(&mut lanes, 1, 12 << 20);
        push_read(&mut lanes, 2, 6 << 20);
        push_read(&mut lanes, 2, 6 << 20);

        let mut in_flight = lanes.start().expect("first 6 MiB bypasses hold");
        assert_eq!(in_flight.lane, 2);
        lanes.finish(&hold, Ok(()));
        assert_eq!(lanes.staged, 6 << 20);

        let mut total_bypasses = 1usize;
        for _ in 0..MAX_HOL_BYPASS {
            push_read(&mut lanes, 2, 6 << 20);
            if let Some(next) = lanes.start() {
                assert_eq!(next.lane, 2);
                total_bypasses += 1;
                lanes.finish(&in_flight, Ok(()));
                in_flight = next;
            } else {
                assert!(lanes.starved);
                break;
            }
        }
        assert_eq!(total_bypasses, MAX_HOL_BYPASS);
        assert!(lanes.start().is_none());
        assert!(lanes.starved);

        lanes.finish(&in_flight, Ok(()));
        assert_eq!(lanes.staged, 0);
        let large = lanes
            .start()
            .expect("12 MiB winner starts once remaining bypass drains");
        assert_eq!(large.lane, 1);
        lanes.finish(&large, Ok(()));

        // 3. Oversized winner (> staging) still starts at staged == 0 even with small stream.
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 32));
        lanes.lanes.insert(2, Lane::new(0, 64));

        push_read(&mut lanes, 2, 10 << 20);
        let hold = lanes.start().expect("10 MiB hold starts");
        push_read(&mut lanes, 1, 20 << 20);
        for _ in 0..8 {
            push_read(&mut lanes, 2, 2 << 20);
        }

        for _ in 0..MAX_HOL_BYPASS {
            let job = lanes.start().expect("bypass within budget");
            assert_eq!(job.lane, 2);
            lanes.finish(&job, Ok(()));
            push_read(&mut lanes, 2, 2 << 20);
        }
        assert!(lanes.start().is_none());
        assert!(lanes.starved);

        lanes.finish(&hold, Ok(()));
        assert_eq!(lanes.staged, 0);
        let oversized = lanes
            .start()
            .expect("oversized request starts when staged == 0");
        assert_eq!(oversized.lane, 1);
        assert_eq!(lanes.staged, 20 << 20);
        lanes.finish(&oversized, Ok(()));

        let resumed = lanes
            .start()
            .expect("small stream resumes once oversized finishes");
        assert_eq!(resumed.lane, 2);
        lanes.finish(&resumed, Ok(()));
    }

    /// One at a time for the tests that hand out a mip buffer. They ask
    /// `cmac_gpu::mips` what lies at their buffer's address after it is
    /// freed, and that table is the process's: run together, one test's new
    /// buffer can be given the address another's has just left, which then
    /// reads as a buffer where the test expects the title's own memory.
    fn mip_buffers() -> std::sync::MutexGuard<'static, ()> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn mip_handle_with_buffer(len: u64) -> (u64, *mut u8) {
        let handle = cmac_gpu::mips::hand_out(&cmac_gpu::mips::Range {
            kind: cmac_gpu::mips::Kind::Whole,
            texinfo: 0x1000,
            class: 0,
            desc: [0; 14],
            first: 0,
            size: len,
            cpu_read: true,
            shifted: false,
            content: None,
        });
        let ptr = cmac_gpu::mips::read_into(handle, 0, len);
        cmac_gpu::mips::issued(handle);
        assert!(cmac_gpu::mips::reads_pending(handle));
        assert!(matches!(
            cmac_gpu::mips::destination(ptr as usize, len as usize),
            Destination::Buffer(_)
        ));
        (handle, ptr)
    }

    #[test]
    fn close_lane_releases_unsubmitted_mip_destinations() {
        let _one = mip_buffers();
        let q = queue_for_test();
        let (handle, ptr) = mip_handle_with_buffer(64);
        let req = Request {
            options: MEMORY_SOURCE,
            destination: ptr.cast(),
            _page_offset: 0,
            destination_size: 64,
            source: std::ptr::null(),
            offset: 0,
            source_size: 64,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);
        close(q);

        assert!(
            !cmac_gpu::mips::reads_pending(handle),
            "closing a queue with an unsubmitted mip read must land it failed"
        );
        assert!(
            matches!(cmac_gpu::mips::destination(ptr as usize, 64), Destination::Title),
            "transient mip buffer must be removed after unsubmitted read is dropped"
        );
        cmac_gpu::mips::release(handle);
        release(q);
    }

    #[test]
    fn close_lane_releases_submitted_unstarted_mip_destinations() {
        let _one = mip_buffers();
        let q = queue_for_test();
        let (handle, ptr) = mip_handle_with_buffer(64);
        let scheduler = scheduler().unwrap();

        // Reserve 1 byte of staging while submitting a read whose staging size
        // equals `lanes.staging`, so workers cannot start it before `close(q)`
        // drains `lane.reads` (without blocking other tests' 0-staging reads).
        let source_size = {
            let mut lanes = scheduler.lock();
            lanes.staged += 1;
            u32::try_from(lanes.staging.max(1)).unwrap_or(u32::MAX)
        };

        let req = Request {
            options: 0,
            destination: ptr.cast(),
            _page_offset: 0,
            destination_size: 64,
            source: std::ptr::null(),
            offset: 0,
            source_size,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);
        {
            let mut lanes = scheduler.lock();
            // SAFETY: test holds `q` until `release(q)`.
            let q_id = unsafe { (*q).state.id };
            lanes.submit(q_id);
            assert_eq!(lanes.lanes[&q_id].reads.len(), 1);
        }

        close(q);
        {
            let mut lanes = scheduler.lock();
            lanes.staged -= 1;
            scheduler.work.notify_all();
        }

        assert!(
            !cmac_gpu::mips::reads_pending(handle),
            "closing a queue with a submitted unstarted mip read must land it failed"
        );
        assert!(
            matches!(cmac_gpu::mips::destination(ptr as usize, 64), Destination::Title),
            "transient mip buffer must be removed after queued read is dropped"
        );
        cmac_gpu::mips::release(handle);
        release(q);
    }

    #[test]
    fn enqueue_on_closed_queue_releases_mip_destination() {
        let _one = mip_buffers();
        let q = queue_for_test();
        close(q);

        let (handle, ptr) = mip_handle_with_buffer(64);
        let req = Request {
            options: MEMORY_SOURCE,
            destination: ptr.cast(),
            _page_offset: 0,
            destination_size: 64,
            source: std::ptr::null(),
            offset: 0,
            source_size: 64,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);

        assert!(
            !cmac_gpu::mips::reads_pending(handle),
            "enqueueing onto an already-closed queue must land the mip destination failed"
        );
        assert!(
            matches!(cmac_gpu::mips::destination(ptr as usize, 64), Destination::Title),
            "transient mip buffer must be removed when enqueue drops a read on a closed queue"
        );
        cmac_gpu::mips::release(handle);
        release(q);
    }

    fn open_file_for_test(path: &std::path::Path) -> *mut Instance<File> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut raw = std::ptr::null_mut();
        assert_eq!(open_file(std::ptr::null(), wide.as_ptr(), std::ptr::null(), &mut raw), S_OK);
        raw.cast()
    }

    #[test]
    fn file_read_completes_after_title_releases_file_handle() {
        let path = std::env::temp_dir().join(format!("cmac-dstorage-file-addref-{}", std::process::id()));
        let expected: Vec<u8> = (0..64u8).map(|b| b.wrapping_mul(3).wrapping_add(7)).collect();
        std::fs::write(&path, &expected).unwrap();

        let file = open_file_for_test(&path);
        // SAFETY: newly created file with refcount 1.
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);

        let q = queue_for_test();
        let array = status_array_for_test(1);
        let mut out = [0u8; 32];
        let req = Request {
            options: 0,
            destination: out.as_mut_ptr().cast(),
            _page_offset: 0,
            destination_size: out.len() as u32,
            source: file.cast(),
            offset: 16,
            source_size: out.len() as u32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(q, &req);
        // SAFETY: queue now holds a second reference on `file`.
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 2);

        // Title drops its own reference immediately after enqueueing, before Submit.
        assert_eq!(release::<File>(file), 1);

        enqueue_status(q, array, 0);
        submit(q);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !is_complete(array, 0) {
            assert!(std::time::Instant::now() < deadline, "file read did not complete in time");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        assert_eq!(status_result(array, 0), S_OK);
        assert_eq!(&out[..], &expected[16..48]);
        // `open_file` opens without `FILE_SHARE_DELETE`; immediate removal proves
        // the worker released the last `IDStorageFile` reference and closed its
        // OS handles before publishing status completion.
        std::fs::remove_file(&path).unwrap();

        release(array);
        release(q);
    }

    #[test]
    fn closing_queue_and_closed_enqueue_release_file_reference() {
        let path = std::env::temp_dir().join(format!("cmac-dstorage-file-close-{}", std::process::id()));
        std::fs::write(&path, [0x5Au8; 64]).unwrap();
        let file = open_file_for_test(&path);

        let make_req = |options: u64, source_size: u32| Request {
            options,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: source_size,
            source: file.cast(),
            offset: 0,
            source_size,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };

        // 1. Unsubmitted file read dropped by `close(q)` releases its reference.
        let q1 = queue_for_test();
        enqueue_request(q1, &make_req(0, 16));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 2);
        close(q1);
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);
        release(q1);

        // 2. Submitted-but-unstarted file read dropped by `close(q)` releases its reference.
        let q2 = queue_for_test();
        let scheduler = scheduler().unwrap();
        let source_size = {
            let mut lanes = scheduler.lock();
            lanes.staged += 1;
            u32::try_from(lanes.staging.max(1)).unwrap_or(u32::MAX)
        };
        enqueue_request(q2, &make_req(0, source_size));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 2);
        {
            let mut lanes = scheduler.lock();
            // SAFETY: test holds `q2` until `release(q2)`.
            let q_id = unsafe { (*q2).state.id };
            lanes.submit(q_id);
            assert_eq!(lanes.lanes[&q_id].reads.len(), 1);
        }
        close(q2);
        {
            let mut lanes = scheduler.lock();
            lanes.staged -= 1;
            scheduler.work.notify_all();
        }
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);
        release(q2);

        // 3. Enqueueing onto an already-closed queue releases its reference immediately.
        let q3 = queue_for_test();
        close(q3);
        enqueue_request(q3, &make_req(0, 16));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);

        // 4. Memory-source and unsupported-option requests do not touch `file`'s refcount.
        let q4 = queue_for_test();
        enqueue_request(q4, &make_req(MEMORY_SOURCE, 16));
        enqueue_request(q4, &make_req(PAGE_DESTINATION, 16));
        enqueue_request(q4, &make_req(1 << 23, 16));
        assert_eq!(unsafe { &*file }.refs.load(Ordering::Acquire), 1);
        close(q4);
        release(q3);
        release(q4);

        assert_eq!(release::<File>(file), 0);
        std::fs::remove_file(&path).unwrap();
    }

    /// A file read whose range runs past the file's end fails with
    /// `END_OF_FILE` before the request's size is allocated.
    #[test]
    fn a_past_eof_file_read_fails_without_allocating_source_size() {
        let path = std::env::temp_dir().join(format!("cmac-dstorage-eof-{}.bin", std::process::id()));
        std::fs::write(&path, b"hello").unwrap();
        let state = File::new(std::fs::File::open(&path).unwrap(), None, None);
        let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), state);
        let request = Request {
            options: 0,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: u32::MAX,
            source: file.cast_const(),
            offset: 2,
            source_size: u32::MAX,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        assert_eq!(read_file_bytes(&request).err(), Some(END_OF_FILE));
        assert_eq!(read_source(&request).err(), Some(END_OF_FILE));
        // A range that fits is still read, and its bytes still come back.
        let in_range = Request { offset: 1, source_size: 4, ..request };
        assert_eq!(&*read_file_bytes(&in_range).unwrap(), b"ello");
        // The length was asked once and kept for the reads after.
        // SAFETY: the file object made above, still alive.
        assert_eq!(unsafe { &*file.cast_const().cast::<Instance<File>>() }.state.len.get(), Some(&5));
        release::<File>(file.cast());
        std::fs::remove_file(&path).unwrap();
    }
}

// `CMAC_DSTORAGE_PRIORITY` (MiniXS b33d725's value as a choice, 2026-12-10).
#[cfg(all(test, windows))]
mod worker_priority_tests {
    use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};

    use super::worker_priority;

    // 2026-12-11: normal unless `below` is asked for (vodka 79a6612, #185).
    #[test]
    fn workers_are_normal_unless_below_is_asked_for() {
        assert_eq!(worker_priority(None), THREAD_PRIORITY_NORMAL);
        assert_eq!(worker_priority(Some("")), THREAD_PRIORITY_NORMAL);
        assert_eq!(worker_priority(Some("high")), THREAD_PRIORITY_NORMAL);
        assert_eq!(worker_priority(Some("normal")), THREAD_PRIORITY_NORMAL);
        assert_eq!(worker_priority(Some(" Normal ")), THREAD_PRIORITY_NORMAL);
        assert_eq!(worker_priority(Some("below")), THREAD_PRIORITY_BELOW_NORMAL);
        assert_eq!(worker_priority(Some(" Below ")), THREAD_PRIORITY_BELOW_NORMAL);
    }
}