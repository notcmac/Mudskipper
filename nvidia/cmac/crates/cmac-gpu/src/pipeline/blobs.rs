//! Compiled host pipelines kept on disk, one cached blob each.
//!
//! Each host pipeline's own cache, `GetCachedBlob`, is kept in a file of
//! its own, named by a hash of all that its host description holds
//! ([`name`]: kind, root signature, the translated shaders' code, which
//! changes when a translation does, and the graphics state), and handed
//! back at creation as `D3D12_CACHED_PIPELINE_STATE`. A pipeline is
//! written once, when it is made, and nothing written is written again.
//!
//! The host's pipeline library, which this replaced, is written whole at
//! every save: 5.35 GB with the pipelines of earlier translations in it,
//! over 79 s under Proton, and a run that ended before a save did lost all
//! it had compiled (two runs compiled the same 2,500 one after
//! the other).
//!
//! - An entry's name is split into its first two hex digits and the rest.
//!   Native Windows uses a directory for the adapter, driver and PIX mode,
//!   or keeps blobs in process if that identity is unavailable.
//!   Each file has a header of ours (a tag, the blob's length and a hash
//!   of it), then the host's blob. A file that is short, of another tag or
//!   whose hash does not match is counted as damaged and taken as absent.
//! - Entries are written once, by one writer thread below normal priority fed by a
//!   channel, to a temporary name and renamed when complete: a file under an entry's name
//!   is always whole. The one lock shared with creation is the map of blobs still queued,
//!   held for a lookup, an insert or a removal and never over a disk call. What the queue
//!   holds when the process is killed is lost and compiled again by the next run. The
//!   queue's bytes are bounded: a pipeline worker waits for room before it takes the map,
//!   a title thread never waits and its blob is then not kept.
//! - The host refuses a blob of another adapter, driver or vkd3d-proton
//!   build (`D3D12_ERROR_ADAPTER_NOT_FOUND`, `D3D12_ERROR_DRIVER_VERSION_MISMATCH`,
//!   also for a blob it finds damaged) or of another description
//!   (`E_INVALIDARG`): vkd3d-proton's `d3d12_cached_pipeline_state_validate`.
//!   The pipeline is then created without it, the code counted, and the
//!   entry replaced.
//!   Under vkd3d-proton each such host has a folder of its own
//!   ([`vkd3d_host`]), so only a blob it finds damaged is refused there.
//! - Under vkd3d-proton a pipeline made without a library has a
//!   `VkPipelineCache` of its own, and its blob holds that cache's data and
//!   the pipeline's SPIR-V, while vkd3d-proton keeps no cache of its own
//!   ([`prepare_host`]); with its own cache a blob holds no driver data.
//! - The list of the title's creations (`created`) is appended to by the
//!   writer (at most every 20 s, from the sweep), and at the end.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

#[cfg(test)]
#[path = "blobs/hardware_test.rs"]
mod hardware_test;
#[cfg(test)]
#[path = "blobs/tests.rs"]
mod tests;

/// The cache's folder for pipelines: driver blob directories under it, the
/// lists of the title's creations (`super::created`) beside them.
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keeps compiled pipelines and the lists of the title's creations in
/// `dir` from now on.
pub fn use_pipeline_cache(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The folder they are kept in, if any.
pub(crate) fn dir() -> Option<&'static PathBuf> {
    DIR.get()
}

/// The persistent properties of the device used to create native blobs.
#[derive(Clone, Copy)]
pub(crate) struct WindowsIdentity {
    pub(crate) adapter: [u8; 32],
    pub(crate) driver: u64,
    pub(crate) pix: bool,
}

static WINDOWS_IDENTITY: OnceLock<Option<WindowsIdentity>> = OnceLock::new();

/// Called once the native device and its capture mode have been selected.
pub(crate) fn set_windows_identity(identity: Option<WindowsIdentity>) {
    // (2026-12-22, for a cache pack, `crate::cachepack`: the driver's version, the capture mode and how to
    // ask where the blobs are. Nothing is asked or read with its switches unset.)
    crate::cachepack::note_host(identity.as_ref().map(|identity| (identity.driver, identity.pix)), || {
        entries_dir().map(Path::to_path_buf)
    });
    let _ = WINDOWS_IDENTITY.set(identity);
}

enum Scope<'a> {
    NativeWindows(Option<WindowsIdentity>),
    Wine { pix: bool, vkd3d: Option<&'a str> },
}

type Pending = Mutex<HashMap<String, Arc<[u8]>>>;

struct Store {
    entries: Option<PathBuf>,
    /// Entries awaiting the writer, or retained for this process when the
    /// native device's identity could not be established.
    pending: Arc<Pending>,
    /// What `pending` retains for this process, with no `entries`
    /// ([`retain`]): untouched while there is a writer. Always locked after
    /// `pending`.
    retained: Mutex<Retained>,
    /// The most bytes `retained` holds ([`retain`]): [`retained_cap_now`]
    /// for the run's store, given outright by tests so that none of them
    /// depends on `CMAC_PIPELINE_BLOBS_MEMORY_MB` in the environment.
    retained_cap: u64,
}

/// The blobs retained in process with no folder for them ([`retain`]):
/// their names oldest first with their sizes, and the sum of those.
#[derive(Default)]
struct Retained {
    order: VecDeque<(String, usize)>,
    bytes: u64,
}

/// What [`retain`] holds at most when `CMAC_PIPELINE_BLOBS_MEMORY_MB` is not set.
const RETAINED_MB_DEFAULT: u64 = 1024;

/// What the blobs retained in process may take, in bytes
/// (`CMAC_PIPELINE_BLOBS_MEMORY_MB`, [`RETAINED_MB_DEFAULT`] if unset or
/// not a number; 0 retains none). Unbounded, a run of 94,000 pipelines
/// kept 4.9 GB of blobs it would mostly never read again.
fn retained_cap(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(RETAINED_MB_DEFAULT)
        .saturating_mul(1 << 20)
}

fn retained_cap_now() -> u64 {
    static CAP: OnceLock<u64> = OnceLock::new();
    *CAP.get_or_init(|| retained_cap(std::env::var("CMAC_PIPELINE_BLOBS_MEMORY_MB").ok().as_deref()))
}

/// Retains `blob` under `name` in `map` for this process, the oldest
/// evicted first to keep at most `cap` bytes of blobs; one already under
/// `name` (a refused blob replaced) leaves first, so each name is counted
/// once. A blob larger than `cap` is not retained (and with `cap` 0 none
/// is): it is made again when asked for.
fn retain(map: &mut HashMap<String, Arc<[u8]>>, retained: &mut Retained, name: &str, blob: Arc<[u8]>, cap: u64) {
    if map.remove(name).is_some()
        && let Some(at) = retained.order.iter().position(|(n, _)| n == name)
        && let Some((_, len)) = retained.order.remove(at)
    {
        retained.bytes -= len as u64;
    }
    let len = blob.len();
    if cap == 0 || len as u64 > cap {
        return;
    }
    map.insert(name.to_owned(), blob);
    retained.order.push_back((name.to_owned(), len));
    retained.bytes += len as u64;
    while retained.bytes > cap {
        let Some((oldest, len)) = retained.order.pop_front() else { break };
        map.remove(&oldest);
        retained.bytes -= len as u64;
    }
}

impl Store {
    fn new(root: &Path, scope: Scope<'_>, retained_cap: u64) -> Self {
        let entries = match scope {
            Scope::NativeWindows(Some(identity)) => {
                let adapter = blake3::Hash::from_bytes(identity.adapter);
                let mode = if identity.pix { "pix" } else { "plain" };
                Some(root.join(format!("blobs-windows-v1-{adapter}-{:016x}-{mode}", identity.driver)))
            }
            Scope::NativeWindows(None) => None,
            Scope::Wine { pix: true, .. } => Some(root.join("blobs-pix")),
            Scope::Wine { pix: false, vkd3d: Some(host) } => Some(root.join(format!("blobs-{host}"))),
            Scope::Wine { pix: false, vkd3d: None } => Some(root.join("blobs")),
        };
        Self { entries, pending: Arc::default(), retained: Mutex::default(), retained_cap }
    }

    fn on_disk(&self, name: &str) -> bool {
        if self.pending.lock().unwrap_or_else(|e| e.into_inner()).contains_key(name) {
            return true;
        }
        self.entries.as_ref().is_some_and(|dir| {
            std::fs::metadata(path_of(dir, name)).is_ok_and(|m| m.is_file() && m.len() > HEADER as u64)
        })
    }
}

fn store() -> Option<&'static Store> {
    static STORE: OnceLock<Store> = OnceLock::new();
    let dir = DIR.get()?;
    if !blobs_on() {
        return None;
    }
    let native = if crate::host::on_wine() { None } else { Some(WINDOWS_IDENTITY.get()?) };
    Some(STORE.get_or_init(|| {
        let scope = match native {
            Some(identity) => Scope::NativeWindows(*identity),
            None => {
                let pix = crate::pix::capturing();
                let vkd3d = if pix { None } else { vkd3d_host() };
                Scope::Wine { pix, vkd3d }
            }
        };
        let store = Store::new(dir, scope, retained_cap_now());
        if let Some(entries) = &store.entries {
            tracing::debug!(folder = %entries.display(), "pipeline blobs: scoped entries");
        } else {
            tracing::warn!("pipeline blobs: the native adapter or driver identity is unavailable, blobs are kept in this process");
        }
        store
    }))
}

/// Whether compiled pipelines are kept on disk and loaded from there
/// (`CMAC_PIPELINE_BLOBS=0` turns that off). Off, every pipeline is made
/// without a blob and none is kept, while the lists of the title's
/// creations are still read and written. Under Wine with Mesa RADV on
/// RDNA2, pipelines made from their blobs drew corrupted geometry and hung
/// the GPU where the same pipelines made anew did not (#732).
fn blobs_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = blobs_switch(std::env::var("CMAC_PIPELINE_BLOBS").ok().as_deref());
        if !on {
            tracing::info!("pipeline blobs: off (CMAC_PIPELINE_BLOBS=0), every pipeline is made anew");
        }
        on
    })
}

/// `CMAC_PIPELINE_BLOBS`: `0` or `off` turns the blobs off; unset or any
/// other value keeps them.
fn blobs_switch(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("off"))
}

/// Builds a byte slice from a raw blob pointer and length: empty when `ptr` is null, `len` is
/// 0, or `len` is over `isize::MAX` (more than a slice may hold).
///
/// # Safety
/// When `ptr` is non-null and `0 < len <= isize::MAX as usize`, `ptr` must point to `len`
/// readable, initialized bytes valid for `'a`.
unsafe fn raw_blob_bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 || len > isize::MAX as usize {
        &[]
    } else {
        // SAFETY: caller guarantees `ptr` is valid for `len` initialized bytes.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// `blob`'s bytes, for as long as `blob` is borrowed: empty when its pointer is null or its
/// size is 0 or over `isize::MAX`. Callers treat empty as no blob.
///
/// # Safety
/// The blob's pointer and size, where they pass those checks, describe bytes the blob keeps
/// readable and unmoved while it is alive (the `ID3DBlob` contract).
unsafe fn blob_bytes(blob: &windows::Win32::Graphics::Direct3D::ID3DBlob) -> &[u8] {
    // SAFETY: caller ensures `blob` is live; null/zero/oversize pointers yield an empty slice.
    unsafe { raw_blob_bytes(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }
}

/// Under vkd3d-proton, what it takes a cached blob by, as 16 hex digits:
/// a hash of the blob header's version, vendor and device, its build, its
/// shader interface key and the driver's cache UUID
/// (`struct vkd3d_pipeline_blob`, `d3d12_cached_pipeline_state_validate`:
/// a blob that differs in one of them is refused), read from the blob of
/// a pipeline of our own (`crate::indirect::own_pipeline`). `None` on
/// Windows, where a blob's layout is the driver's own, and if that
/// pipeline or its blob is not to be had.
///
/// The entries of each such host are in a folder of their own, so a run
/// of one neither is refused the other's nor writes its own over them:
/// the interface key differs by `VKD3D_CONFIG` (`fault`,
/// `descriptor_qa_checks`) and by the extensions left to vkd3d-proton
/// (`VKD3D_DISABLE_EXTENSIONS`), the UUID by driver version. In one folder,
/// 818 compute pipelines of one run were refused the blobs an earlier run
/// of another interface key had written under their names, and compiled
/// for 5 s each at the load.
fn vkd3d_host() -> Option<&'static str> {
    static HOST: OnceLock<Option<String>> = OnceLock::new();
    HOST.get_or_init(|| {
        if !crate::host::on_wine() {
            return None;
        }
        let Some(pso) = crate::indirect::own_pipeline() else {
            tracing::warn!("pipeline blobs: no pipeline of ours to read the host from, the entries are in `blobs`");
            return None;
        };
        // SAFETY: a live pipeline; the header is copied out before the blob is let go.
        let header = unsafe { pso.GetCachedBlob() }.ok().and_then(|blob| {
            // SAFETY: the blob's own bytes, alive until it is released.
            let bytes = unsafe { blob_bytes(&blob) };
            // Version, vendor, device (12 bytes), a checksum of the
            // contents (4), then build, interface key and UUID (32).
            (bytes.len() >= 48).then(|| [&bytes[..12], &bytes[16..48]].concat())
        });
        let Some(header) = header else {
            tracing::warn!("pipeline blobs: no cached blob of our own pipeline to read the host from, the entries are in `blobs`");
            return None;
        };
        // FNV-1a, 64 bits.
        let hash = header.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        let word = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap_or_default());
        let host = format!("{hash:016x}");
        tracing::info!(
            folder = %format!("blobs-{host}"),
            build = %format!("{:x}", word(12)),
            interface_key = %format!("{:x}", word(20)),
            cache_uuid = %header[28..44].iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "pipeline blobs: this host's entries (vkd3d-proton's build, its shader interface key and the driver's cache UUID)"
        );
        Some(host)
    })
    .as_deref()
}

/// Appends the title's creations the list on disk lacks
/// (`super::created::save`), and says so.
pub(crate) fn save_created() {
    let _ = persist_lists(false);
}

/// Also report I/O failure to preparation. Ordinary saves still retry at
/// their usual cadence. A partial manifest must not earn a mark (2026-12-15).
/// `playing`: one of those saves with the world on screen, when the
/// manifest's new entries are appended to its file and the whole file is not
/// written for them (`super::manifest::flush`, 2026-12-22); the
/// title's creations are appended as ever, a run that is ended has them listed.
fn persist_lists(playing: bool) -> bool {
    let mut ok = true;
    match super::created::save() {
        Some(Ok((new, listed))) if new > 0 => {
            tracing::debug!(new, listed, "pipeline creations: listed for the next start")
        }
        Some(Err(e)) => {
            ok = false;
            tracing::warn!(error = %e, "pipeline creations: the list for the next start is not saved");
        }
        _ => {}
    }
    match super::manifest::flush(playing) {
        Some(Ok(saved)) => match saved.appended {
            Some(appended) => tracing::info!(
                entries = saved.entries,
                appended,
                "pipeline warm manifest: new entries appended for the next start"
            ),
            None => tracing::info!(entries = saved.entries, "pipeline warm manifest: saved for the next start"),
        },
        Some(Err(e)) => {
            ok = false;
            tracing::warn!(error = %e, "pipeline warm manifest: not saved");
        }
        None => {}
    }
    ok
}

/// The option of vkd3d-proton's `VKD3D_CONFIG` that has it keep compiled
/// pipelines in the application's library.
const APP_CACHE: &str = "pipeline_library_app_cache";

/// Called before the host device is made: under Wine (vkd3d-proton), with
/// pipelines kept on disk, asks vkd3d-proton to keep no cache of its own,
/// so that a pipeline's cached blob holds what it is made from.
///
/// vkd3d-proton keeps a shader cache of its own (`vkd3d-proton.cache` in
/// the working folder) and then gives the application a library of names
/// only: it enforces `global_pipeline_cache` (`device_workarounds.c`,
/// "shader_cache is used, global_pipeline_cache is enforced"), with which
/// `CreatePipelineLibrary` stores neither the SPIR-V nor the driver's
/// compiled pipeline (`d3d12_device_CreatePipelineLibrary`). Its own cache
/// on an NVIDIA card holds shader module identifiers only (2,407 entries of
/// 200 bytes in one), which answer only while the driver's cache
/// still has the pipeline; else the DXIL is converted and compiled again.
/// Measured offline under Proton on the RTX 5090 with the driver's cache
/// off, 11 compute pipelines, made by one process and loaded by the next:
/// as before, a library of 1,816 bytes and every load as slow as a compile
/// (1.7-2.6 s for the 300 KB programs); with this option, 4.2 MB and each
/// load 1-23 ms. A pipeline made without a library then has a
/// `VkPipelineCache` of its own, and its cached blob holds that cache's
/// data and the pipeline's SPIR-V (`vkd3d_serialize_pipeline_state`).
/// vkd3d-proton reads `VKD3D_CONFIG` once, when the first
/// device is made, from this process's environment.
fn vkd3d_app_cache_config(has_dir: bool, on_wine: bool, blobs_enabled: bool, existing: &str) -> Option<String> {
    if !has_dir || !on_wine || !blobs_enabled {
        return None;
    }
    if existing.split([',', ';']).any(|o| o.trim() == APP_CACHE) {
        return None;
    }
    Some(if existing.trim().is_empty() { APP_CACHE.to_owned() } else { format!("{existing},{APP_CACHE}") })
}

pub(crate) fn prepare_host() {
    if DIR.get().is_none() || !crate::host::on_wine() {
        return;
    }
    let existing = std::env::var("VKD3D_CONFIG").unwrap_or_default();
    let Some(config) = vkd3d_app_cache_config(true, true, blobs_on(), &existing) else {
        return;
    };
    // SAFETY: on Windows the standard library sets the variable under its
    // own lock with SetEnvironmentVariableW, which is safe to call while
    // other threads run; nothing holds a pointer into the environment.
    unsafe { std::env::set_var("VKD3D_CONFIG", &config) };
    tracing::info!(
        config,
        "vkd3d-proton: keeps compiled pipelines in their cached blobs, not in a cache of its own"
    );
}

/// Host pipelines made, and created from their blobs, since the start.
pub(crate) static MADE: AtomicU64 = AtomicU64::new(0);
pub(crate) static LOADED: AtomicU64 = AtomicU64::new(0);

/// The pipeline creations running now: thread, what (load, make), the
/// pipeline, and since when (`crate::host::now_us`).
static CALLS: Mutex<Vec<(u32, &'static str, String, u64)>> = Mutex::new(Vec::new());

thread_local! {
    /// The pipeline this thread is making (its shaders), for [`CALLS`].
    static LABEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Names the pipeline this thread makes next: its shaders.
pub(crate) fn label(text: String) {
    LABEL.with(|l| *l.borrow_mut() = text);
}

/// The pipeline this thread is making ([`label`]).
fn label_now() -> String {
    LABEL.with(|l| l.borrow().clone())
}

/// A creation of this thread, listed in [`CALLS`] until dropped.
// (The profiler's zone ends as it is dropped: nothing reads it.)
struct Call(u32, u64, #[allow(dead_code)] cmac_tracy::Zone);

fn call(what: &'static str, name: &str) -> Call {
    let (thread, since) = (crate::host::thread_id(), crate::host::now_us());
    let label = LABEL.with(|l| l.borrow().clone());
    let zone = cmac_tracy::Zone::at(match what {
        "load" => cmac_tracy::location!("pipeline: load"),
        _ => cmac_tracy::location!("pipeline: create"),
    });
    zone.text(format_args!("{label}"));
    CALLS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((thread, what, format!("{name} {label}"), since));
    Call(thread, since, zone)
}

impl Drop for Call {
    fn drop(&mut self) {
        let mut calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
        // (risk-3, `CMAC_AMD_SOAK` (AMD): the last creation that ended, for a lost card's note; off,
        // one load.)
        if crate::amd_speed::soak::on()
            && let Some(c) = calls.iter().find(|c| (c.0, c.3) == (self.0, self.1))
        {
            crate::amd_speed::soak::made(c.1, &c.2);
        }
        calls.retain(|c| (c.0, c.3) != (self.0, self.1));
    }
}

/// For the report when the host device is removed: the pipeline creations
/// running at that moment.
pub(crate) fn removal_note() -> String {
    use std::fmt::Write;
    let now = crate::host::now_us();
    let mut text = String::from("pipelines: ");
    let calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    if calls.is_empty() {
        text.push_str("no creation running");
    }
    for (i, (thread, what, name, since)) in calls.iter().enumerate() {
        let _ = write!(
            text,
            "{}{what} of {name} running for {:.1} ms on thread {thread}",
            if i == 0 { "" } else { ", " },
            now.saturating_sub(*since) as f64 / 1000.0
        );
    }
    text
}

/// A pipeline's name on disk: the hash of what its host
/// description holds.
pub(crate) fn name(kind: &str, root: &[u8], code: &[&[u8]], state: &str) -> String {
    let mut h = blake3::Hasher::new();
    for part in [kind.as_bytes(), root].into_iter().chain(code.iter().copied()).chain([state.as_bytes()]) {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    // NVIDIA: the places of its static samplers (`super::static_samplers`).
    if let Some(places) = super::static_samplers::name_part() {
        h.update(&(places.len() as u64).to_le_bytes());
        h.update(places.as_bytes());
    }
    h.finalize().to_hex()[..32].to_owned()
}

/// The entry's file for the pipeline named `name` ([`name`], 32 hex
/// digits).
fn path_of(dir: &Path, name: &str) -> PathBuf {
    let split = name.len().min(2);
    dir.join(&name[..split]).join(&name[split..])
}

/// An entry's header: [`TAG`], the blob's length (u64, little-endian) and
/// the first 16 bytes of its blake3 hash; the blob follows.
const TAG: &[u8; 8] = b"VICBLOB1";
const HEADER: usize = 8 + 8 + 16;

fn header(blob: &[u8]) -> [u8; HEADER] {
    let mut header = [0u8; HEADER];
    header[..8].copy_from_slice(TAG);
    header[8..16].copy_from_slice(&(blob.len() as u64).to_le_bytes());
    header[16..].copy_from_slice(&blake3::hash(blob).as_bytes()[..16]);
    header
}

thread_local! {
    /// This thread makes a pipeline only for its blob ([`unless_on_disk`]),
    /// and whether [`pipeline`] passed one over because it had one.
    static WARMING: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
    /// This thread is making a pipeline a title thread waited for
    /// ([`in_play`]).
    static IN_PLAY_NOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The name of the pipeline [`pipeline`] was last asked for on this
    /// thread ([`take_last_name`]).
    static LAST_NAME: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The name on disk of the pipeline [`pipeline`] was last asked for on this
/// thread, made, loaded or passed over, taken (so `None` until it is asked
/// for another): what `super::manifest` keeps against a title pipeline's key.
pub(crate) fn take_last_name() -> Option<String> {
    LAST_NAME.with(|name| name.borrow_mut().take())
}

/// The folder this run's blobs are kept in: `None` with the blobs off
/// ([`blobs_on`]), without a cache folder, or with blobs kept in process.
pub(crate) fn entries_dir() -> Option<&'static Path> {
    store()?.entries.as_deref()
}

/// Whether the blob named `name` is queued for the writer or on disk
/// ([`Store::on_disk`]): what [`unless_on_disk`] passes a pipeline over for.
pub(crate) fn on_disk(name: &str) -> bool {
    store().is_some_and(|store| store.on_disk(name))
}

/// `make`'s result and whether it was passed over: with `warming`, a
/// graphics or mesh pipeline [`pipeline`] is asked for on this thread
/// meanwhile is not created if its entry is on disk or queued for the
/// writer ([`Store::on_disk`]); `make` then sees the creation fail, and says
/// nothing of it ([`passed_over`]). For a pipeline made at the menu for
/// its blob alone (`super::make`): at a start after the first, every one.
pub(crate) fn unless_on_disk<T>(warming: bool, make: impl FnOnce() -> T) -> (T, bool) {
    WARMING.set((warming, false));
    let made = make();
    let (_, passed) = WARMING.replace((false, false));
    (made, passed)
}

/// Whether [`pipeline`] passed over the creation it was last asked for on
/// this thread ([`unless_on_disk`]): not a failure, and not to be tried
/// another way.
pub(crate) fn passed_over() -> bool {
    WARMING.get().1
}

/// 2026-12-15: the tile variant owns a blob but shares a discovery key
/// with the GS. Only the primary pipeline can satisfy that manifest entry.
pub(super) fn secondary<T>(make: impl FnOnce() -> T) -> T {
    struct Restore(Option<String>, (bool, bool));
    impl Drop for Restore {
        fn drop(&mut self) {
            WARMING.set(self.1);
            LAST_NAME.with_borrow_mut(|n| *n = self.0.take());
        }
    }
    let _restore = Restore(take_last_name(), WARMING.get());
    make()
}

#[test]
fn warmed_secondary_never_overwrites_the_discovery_blob() {
    let (_, passed) = unless_on_disk(true, || {
        LAST_NAME.with_borrow_mut(|n| *n = Some("primary".into()));
        secondary(|| {
            LAST_NAME.with_borrow_mut(|n| *n = Some("alternate".into()));
            WARMING.set((true, true));
            assert!(passed_over());
        });
        assert_eq!(take_last_name().as_deref(), Some("primary"));
    });
    assert!(!passed);
}

/// Runs `f` counting the pipelines it creates as in play: made by a title
/// thread that waited for them ([`super::make::wait_for`]).
pub(crate) fn in_play<R>(f: impl FnOnce() -> R) -> R {
    /// Puts the thread's earlier state back, also if `f` unwinds.
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            IN_PLAY_NOW.with(|now| now.set(self.0));
        }
    }
    let _restore = Restore(IN_PLAY_NOW.with(|now| now.replace(true)));
    f()
}

/// Counts a creation towards the in-play split when this thread is in
/// [`in_play`]: with its blob or compiled without one, and the time in the
/// driver's creation call.
fn note_in_play(from_blob: bool, driver: Duration) {
    if !IN_PLAY_NOW.with(std::cell::Cell::get) {
        return;
    }
    let counts = if from_blob {
        &COUNTS.in_play_from_blob
    } else {
        &COUNTS.in_play_compiled
    };
    counts.add(driver);
}

/// What [`read`] found for a pipeline.
enum Found {
    /// The host's blob.
    Blob(Arc<[u8]>),
    /// No entry.
    Absent,
    /// An entry that is short, of another tag or whose hash does not match.
    Damaged,
}

/// The entry named `name`: still in the writer's queue, or on disk.
fn read(store: &Store, name: &str) -> Found {
    if let Some(blob) = store.pending.lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        return Found::Blob(blob.clone());
    }
    let Some(dir) = &store.entries else { return Found::Absent };
    let _zone = cmac_tracy::zone!("pipeline blob: read");
    let began = Instant::now();
    let bytes = std::fs::read(path_of(dir, name));
    let found = match bytes {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Absent,
        Err(_) => Found::Damaged,
        Ok(bytes) => {
            let whole = bytes.len() > HEADER
                && &bytes[..8] == TAG
                && u64::from_le_bytes(bytes[8..16].try_into().unwrap_or_default()) == (bytes.len() - HEADER) as u64
                && bytes[16..HEADER] == blake3::hash(&bytes[HEADER..]).as_bytes()[..16];
            if whole { Found::Blob(Arc::from(&bytes[HEADER..])) } else { Found::Damaged }
        }
    };
    COUNTS.read.add(began.elapsed());
    found
}

/// A time measured many times: how many, the total and the longest, in
/// microseconds.
struct Timed([AtomicU64; 3]);

impl Timed {
    const fn new() -> Timed {
        Timed([const { AtomicU64::new(0) }; 3])
    }

    fn add(&self, took: Duration) {
        let us = took.as_micros() as u64;
        self.0[0].fetch_add(1, Relaxed);
        self.0[1].fetch_add(us, Relaxed);
        self.0[2].fetch_max(us, Relaxed);
    }

    fn n(&self) -> u64 {
        self.0[0].load(Relaxed)
    }

    /// "<n> in <total> ms, longest <longest> ms".
    fn text(&self) -> String {
        let ms = |i: usize| self.0[i].load(Relaxed) as f64 / 1e3;
        format!("{} in {:.1} ms, longest {:.1} ms", self.n(), ms(1), ms(2))
    }
}

/// The kinds of pipeline [`pipeline`] is given.
const KINDS: [&str; 3] = ["compute", "graphics", "mesh"];

struct Counts {
    /// Pipelines whose entry was not on disk, was damaged, or was refused
    /// by the host (and created without it).
    absent: AtomicU64,
    damaged: AtomicU64,
    /// Entries written, and their bytes (header included); writes that
    /// failed; `GetCachedBlob` calls that failed.
    written: AtomicU64,
    written_bytes: AtomicU64,
    write_failed: AtomicU64,
    blob_failed: AtomicU64,
    /// Entries in the writer's queue now, and the most at once.
    queue: AtomicU64,
    queue_peak: AtomicU64,
    /// The most bytes queued at once ([`QUEUED_BYTES`]); blobs not kept for want of room;
    /// the workers' waits for room of a millisecond or more.
    queue_bytes_peak: AtomicU64,
    no_room: AtomicU64,
    room_wait: Timed,
    write: Timed,
    get_blob: Timed,
    read: Timed,
    /// Creation by kind ([`KINDS`]): with a blob (accepted), and without.
    with_blob: [Timed; 3],
    without: [Timed; 3],
    /// Creation by a title thread that waited for it ([`in_play`]): with its
    /// blob, and compiled without one.
    in_play_from_blob: Timed,
    in_play_compiled: Timed,
    /// The bytes of the blobs pipelines were created with, by kind: what a
    /// pipeline kept alive holds on the host's side is about its blob.
    blob_bytes: [AtomicU64; 3],
}

static COUNTS: Counts = Counts {
    absent: AtomicU64::new(0),
    damaged: AtomicU64::new(0),
    written: AtomicU64::new(0),
    written_bytes: AtomicU64::new(0),
    write_failed: AtomicU64::new(0),
    blob_failed: AtomicU64::new(0),
    queue: AtomicU64::new(0),
    queue_peak: AtomicU64::new(0),
    queue_bytes_peak: AtomicU64::new(0),
    no_room: AtomicU64::new(0),
    room_wait: Timed::new(),
    write: Timed::new(),
    get_blob: Timed::new(),
    read: Timed::new(),
    with_blob: [const { Timed::new() }; 3],
    without: [const { Timed::new() }; 3],
    in_play_from_blob: Timed::new(),
    in_play_compiled: Timed::new(),
    blob_bytes: [const { AtomicU64::new(0) }; 3],
};

/// In-play creations of one kind (with a blob or compiled without one), with
/// the time in the driver's creation call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InPlay {
    pub(crate) n: u64,
    pub(crate) total_ms: f64,
    pub(crate) longest_ms: f64,
}

/// In-play creations from their blob and compiled without one ([`in_play`]).
pub(crate) fn in_play_counts() -> (InPlay, InPlay) {
    let one = |timed: &Timed| InPlay {
        n: timed.n(),
        total_ms: timed.0[1].load(Relaxed) as f64 / 1e3,
        longest_ms: timed.0[2].load(Relaxed) as f64 / 1e3,
    };
    (one(&COUNTS.in_play_from_blob), one(&COUNTS.in_play_compiled))
}

/// Blobs the host refused at creation, by result code.
static REFUSED: Mutex<BTreeMap<i32, u64>> = Mutex::new(BTreeMap::new());

/// Pipelines not created because their entry was there ([`unless_on_disk`])
/// and nothing asked for them: counted by `super::make` once released, so one
/// a draw asked for meanwhile, and that is made after all, is not counted.
pub(crate) static PASSED_OVER: AtomicU64 = AtomicU64::new(0);

// ---- Made again after the driver ran out of memory (`CMAC_PIPELINE_OOM_RETRY`, off) ----
//
// A pipeline the driver refuses for want of memory (`E_OUTOFMEMORY`) is kept as not made, and what
// is drawn with it is missing until the next start (`super::make`). With the switch it is made again
// a few times, on any card. NVIDIA's driver gives the same answer for programs it never takes, hence
// the limits:
// - on a pipeline worker only ([`oom_worker`]): the title's own thread never waits here (one that
//   waits for the worker's pipeline waits that much longer, `super::make`);
// - one series of tries a pipeline, [`OOM_SERIES`] series a run, and none begun for
//   [`OOM_PAUSE_MS`] after one that failed;
// - within a series the waits of [`OOM_WAITS_MS`], and no try begun later than [`OOM_SERIES_MS`]
//   after the refusal, the driver's own time counted (a try under way cannot be cut short).
// No refusal is hidden: the last one is returned, as without the switch, and the log names the
// pipeline whether it was made in the end, was not, or was not tried again.

/// The waits before each new try of a series, in milliseconds.
const OOM_WAITS_MS: [u64; 3] = [50, 150, 300];
/// No try begins later than this after a series' refusal, in milliseconds.
const OOM_SERIES_MS: u64 = 1_000;
/// No series begins for this long after one that failed, in milliseconds.
const OOM_PAUSE_MS: u64 = 5_000;
/// The series of a run at most.
const OOM_SERIES: usize = 64;

/// `CMAC_PIPELINE_OOM_RETRY=1` (off), read once.
fn oom_retry() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on("CMAC_PIPELINE_OOM_RETRY");
        if on {
            tracing::info!(
                tries = OOM_WAITS_MS.len(),
                series_a_run = OOM_SERIES,
                "pipelines: one the driver runs out of memory for is made again on its worker (CMAC_PIPELINE_OOM_RETRY)"
            );
        }
        on
    })
}

/// Whether this thread may wait to make a pipeline again: a pipeline worker ([`waits_for_room`]),
/// and not a thread making one it waits for itself ([`in_play`]).
fn oom_worker() -> bool {
    WAITS_FOR_ROOM.get() && !IN_PLAY_NOW.get()
}

/// Why a pipeline refused for want of memory is not made again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OomLeft {
    /// Not on a pipeline worker ([`oom_worker`]).
    NotAWorker,
    /// It had its series.
    HadItsSeries,
    /// A series failed less than [`OOM_PAUSE_MS`] ago.
    Paused,
    /// The run had its [`OOM_SERIES`].
    RunSpent,
}

/// The series of a run.
struct OomRetries {
    /// The names ([`name`]) of the pipelines that had one.
    had: BTreeSet<String>,
    /// None begins before this moment (`crate::host::now_ms`).
    not_before: u64,
}

static OOM_RETRIES: Mutex<OomRetries> = Mutex::new(OomRetries::new());

impl OomRetries {
    const fn new() -> OomRetries {
        OomRetries { had: BTreeSet::new(), not_before: 0 }
    }

    /// Counts a series for the pipeline `name` begun at `now`, or says why it gets none.
    fn begin(&mut self, name: &str, now: u64) -> Result<(), OomLeft> {
        if self.had.contains(name) {
            return Err(OomLeft::HadItsSeries);
        }
        if self.had.len() >= OOM_SERIES {
            return Err(OomLeft::RunSpent);
        }
        if now < self.not_before {
            return Err(OomLeft::Paused);
        }
        self.had.insert(name.to_owned());
        Ok(())
    }

    /// A series ended at `now` with the driver still out of memory.
    fn failed(&mut self, now: u64) {
        self.not_before = self.not_before.max(now + OOM_PAUSE_MS);
    }
}

/// Says that the pipeline `name` was refused for want of memory and is not made again: the first 16
/// of each reason, then at each power of two. (One not made at all is also named by its maker.)
fn oom_left(name: &str, why: OomLeft) {
    static SAID: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let nth = SAID[why as usize].fetch_add(1, Relaxed) + 1;
    if nth <= 16 || nth.is_power_of_two() {
        tracing::warn!(
            pipeline = name,
            why = ?why,
            nth,
            shaders = %label_now(),
            "pipeline: the driver ran out of memory making it, not tried again here (CMAC_PIPELINE_OOM_RETRY)"
        );
    }
}

/// `make`, the creation of the pipeline `name`, tried again within the limits above where the driver
/// ran out of memory: its last answer. `worker` is [`oom_worker`]; the clock, the relief and the wait
/// are given for the tests.
fn again_after_oom<T>(
    retries: &Mutex<OomRetries>,
    name: &str,
    worker: bool,
    make: impl Fn() -> windows::core::Result<T>,
    now_ms: impl Fn() -> u64,
    relieve: impl FnOnce(),
    wait: impl Fn(u64),
) -> windows::core::Result<T> {
    let oom = |e: &windows::core::Error| e.code() == windows::Win32::Foundation::E_OUTOFMEMORY;
    let mut last = match make() {
        Err(e) if oom(&e) => e,
        made => return made,
    };
    let began = now_ms();
    let begun = if worker {
        retries.lock().unwrap_or_else(|e| e.into_inner()).begin(name, began)
    } else {
        Err(OomLeft::NotAWorker)
    };
    if let Err(why) = begun {
        oom_left(name, why);
        return Err(last);
    }
    // Once a series: what it lets go sooner stays so for three seconds.
    relieve();
    let (mut tries, mut waited) = (0_u32, 0_u64);
    for ms in OOM_WAITS_MS {
        if now_ms().saturating_sub(began) + ms > OOM_SERIES_MS {
            break;
        }
        wait(ms);
        waited += ms;
        tries += 1;
        match make() {
            Ok(made) => {
                tracing::warn!(
                    pipeline = name,
                    took_ms = now_ms().saturating_sub(began),
                    shaders = %label_now(),
                    "pipeline: made after the driver ran out of memory (try {tries}, {waited} ms waited, CMAC_PIPELINE_OOM_RETRY)"
                );
                return Ok(made);
            }
            Err(e) => {
                let again = oom(&e);
                last = e;
                if !again {
                    break;
                }
            }
        }
    }
    let ended = now_ms();
    if oom(&last) {
        retries.lock().unwrap_or_else(|e| e.into_inner()).failed(ended);
    }
    tracing::warn!(
        error = %last,
        pipeline = name,
        took_ms = ended.saturating_sub(began),
        shaders = %label_now(),
        "pipeline: given up after the driver ran out of memory (tries {tries}, {waited} ms waited, CMAC_PIPELINE_OOM_RETRY)"
    );
    Err(last)
}

/// [`again_after_oom`] on this thread, for this run.
fn oom_retried<T>(name: &str, make: impl Fn() -> windows::core::Result<T>) -> windows::core::Result<T> {
    again_after_oom(&OOM_RETRIES, name, oom_worker(), make, crate::host::now_ms, crate::host::relieve, |ms| {
        std::thread::sleep(Duration::from_millis(ms));
    })
}

/// The pipeline named `name`, of `kind`: by `create` with its cached blob
/// if there is one, else (or if the host refuses it) by `create(None)`,
/// its blob then queued for the writer. Returned at once in every case.
pub(crate) fn pipeline(
    name: &str,
    kind: &str,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {
    // NVIDIA: a static sampler not primed in this run; made without a blob
    // and none kept (`super::static_samplers`).
    // Made again after the driver ran out of memory, on any card with
    // `CMAC_PIPELINE_OOM_RETRY=1` ([`oom_retried`]), else on a small card with
    // `CMAC_SMALL_CARD=1` (`crate::smallcard::retried`): never both, their tries
    // would multiply. Else as made.
    // A crash of the driver's compiler in the creation is caught where `CMAC_COMPILER_SEH` is
    // on (an AMD card): the creation then fails as a refusal does (`super::seh`).
    let create = |cached: Option<&[u8]>| {
        let once = || {
            let mode = if cached.is_some() { "load" } else { "make" };
            super::seh::guarded(name, kind, mode, label_now, || create(cached))
        };
        if oom_retry() { oom_retried(name, once) } else { crate::smallcard::retried(once) }
    };
    if super::static_samplers::skip_blob() {
        // 2026-12-15: distinguish unprimed samplers from failed disk writes.
        SAMPLER_ONLY.fetch_add(1, Relaxed);
        audit(name, "sampler-only");
        MADE.fetch_add(1, Relaxed);
        // Rev 5, 2026-12-15. This successful uncached creation bypasses
        // the disk path but still costs the driver time.
        // 2026-12-17. A sampler-only creation is also a cold driver call.
        let started = Instant::now();
        let pso = create(None)?;
        crate::hostmem::pipeline(&pso);
        super::first_use::driver(false, started.elapsed());
        crate::drivercache::uncached_pipeline_created();
        return Ok(pso);
    }
    pipeline_in(store(), name, kind, create, cached_blob).inspect(crate::hostmem::pipeline)
}

fn pipeline_in<T>(
    store: Option<&Store>,
    name: &str,
    kind: &str,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<T>,
    cached_blob: impl FnOnce(&T) -> windows::core::Result<Arc<[u8]>>,
) -> windows::core::Result<T> {
    // 2026-12-15: join the private preparation trace to the next load by blob key.
    audit(name, "lookup");
    LAST_NAME.with(|last| *last.borrow_mut() = Some(name.to_owned()));
    if WARMING.get().0 && kind != "compute" && store.is_some_and(|store| store.on_disk(name)) {
        WARMING.set((true, true));
        return Err(windows::core::Error::from(windows::Win32::Foundation::E_ABORT));
    }
    let kind = KINDS.iter().position(|&k| k == kind).unwrap_or(KINDS.len() - 1);
    let began = Instant::now();
    let (found, replace) = match store.map_or(Found::Absent, |store| read(store, name)) {
        Found::Blob(blob) => {
            let created = Instant::now();
            let made = {
                let _call = call("load", name);
                create(Some(&blob))
            };
            match made {
                Ok(pso) => {
                    let driver = created.elapsed();
                    // Rev 5, 2026-12-15. Pair with the making thread's full key.
                    // 2026-12-17. Keep this thread-local sample on scored runs too.
                    super::first_use::driver(true, driver);
                    COUNTS.with_blob[kind].add(driver);
                    note_in_play(true, driver);
                    COUNTS.blob_bytes[kind].fetch_add(blob.len() as u64, Relaxed);
                    audit_cost(name, "loaded", driver);
                    LOADED.fetch_add(1, Relaxed);
                    crate::host::trail(|| {
                        format!(
                            "pipeline blobs: created {} from its blob in {:.1} ms",
                            label_now(),
                            began.elapsed().as_secs_f64() * 1e3
                        )
                    });
                    return Ok(pso);
                }
                Err(e) => {
                    let first = {
                        let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
                        let first = refused.is_empty();
                        *refused.entry(e.code().0).or_default() += 1;
                        first
                    };
                    if first {
                        tracing::debug!(
                            error = %e,
                            "pipeline blobs: the host refused a cached blob (another driver, adapter or vkd3d-proton \
                             build, or a damaged blob), the pipeline is made without it and its entry replaced; the \
                             counts line has them by code"
                        );
                    }
                    audit(name, "driver-refused");
                    (format!("its blob refused: {e}"), true)
                }
            }
        }
        Found::Absent => {
            COUNTS.absent.fetch_add(1, Relaxed);
            ("no blob".to_owned(), false)
        }
        Found::Damaged => {
            audit(name, "damaged");
            COUNTS.damaged.fetch_add(1, Relaxed);
            ("its blob damaged".to_owned(), true)
        }
    };
    let created = Instant::now();
    let pso = {
        let _call = call("make", name);
        create(None)?
    };
    let driver = created.elapsed();
    // Rev 5, 2026-12-15. Record only the successful cold attempt after a refusal.
    // 2026-12-17. Include rejected cache loads that needed a new PSO.
    super::first_use::driver(false, driver);
    audit_cost(name, "created", driver);
    COUNTS.without[kind].add(driver);
    note_in_play(false, driver);
    MADE.fetch_add(1, Relaxed);
    // 2026-12-19: the driver may have mapped its grown cache again.
    crate::drivercache::uncached_pipeline_created();
    crate::host::trail(|| {
        format!(
            "pipeline blobs: made {} in {:.1} ms ({found})",
            label_now(),
            began.elapsed().as_secs_f64() * 1e3
        )
    });
    let Some(store) = store else { return Ok(pso) };
    let asked = Instant::now();
    let getting = cmac_tracy::zone!("pipeline blob: get from the host");
    let blob = cached_blob(&pso);
    drop(getting);
    COUNTS.get_blob.add(asked.elapsed());
    match blob {
        Ok(blob) if !blob.is_empty() => keep(store, name, blob, replace),
        Ok(_) => {
            COUNTS.blob_failed.fetch_add(1, Relaxed);
        }
        Err(e) => {
            if COUNTS.blob_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, "pipeline blobs: the host gave none for a pipeline, it is compiled again by the next run");
            }
        }
    }
    Ok(pso)
}

fn cached_blob(pso: &ID3D12PipelineState) -> windows::core::Result<Arc<[u8]>> {
    // SAFETY: a live pipeline; the blob is copied out before it is released.
    let blob = unsafe { pso.GetCachedBlob()? };
    // SAFETY: the blob's own bytes, alive until it is released.
    Ok(Arc::from(unsafe { blob_bytes(&blob) }))
}

/// What the writer is given.
enum Job {
    /// An entry: written unless one is there already, or over it
    /// (`replace`: the one there was refused or damaged).
    Entry { dir: PathBuf, pending: Arc<Pending>, name: String, blob: Arc<[u8]>, replace: bool },
    /// The list of the title's creations, and the counts' line after it.
    Created,
    // 2026-12-15: FIFO fence behind all accepted writes, including the last
    // worker's. Only the preparation path waits for the acknowledgement.
    Finish(Sender<bool>),
}

// The writer's queue, bounded by its bytes. Unbounded, the queue outgrew the writer: many
// compiling workers against one writer, each blob held in memory until written, and the
// commit charge rose with them (32 GB used up while pipelines compiled).

/// The bytes of the blobs handed to the writer and not written yet, and the
/// creating threads waiting for room among them ([`keep`]).
struct ByteGate {
    bytes: Mutex<u64>,
    room: Condvar,
}

impl ByteGate {
    const fn new() -> ByteGate {
        ByteGate { bytes: Mutex::new(0), room: Condvar::new() }
    }

    /// Counts `len` bytes in once they fit under `cap`, waiting up to
    /// `patience` for the writer to make room: whether they were. A blob
    /// larger than `cap` goes when nothing else is queued, so no blob waits
    /// for room that can never be.
    fn acquire(&self, len: u64, cap: u64, patience: Duration) -> bool {
        let deadline = Instant::now() + patience;
        let mut bytes = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if *bytes == 0 || bytes.saturating_add(len) <= cap {
                *bytes += len;
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            bytes = self.room.wait_timeout(bytes, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// `len` bytes were written (or will never be): room for those waiting.
    fn release(&self, len: u64) {
        let mut bytes = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        *bytes = bytes.saturating_sub(len);
        self.room.notify_all();
    }

    fn queued(&self) -> u64 {
        *self.bytes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The blobs' bytes queued for the writer ([`ByteGate`]).
static QUEUED_BYTES: ByteGate = ByteGate::new();

/// The most the queue holds when `CMAC_PIPELINE_BLOB_QUEUE_MB` is not set, and the least
/// an eighth of the commit headroom is taken for ([`queue_cap`]).
const QUEUE_MB_DEFAULT: u64 = 256;
const QUEUE_FLOOR: u64 = 16 << 20;

/// How long a pipeline worker (`super::make`) waits for room before its
/// blob is not kept. Bounds the wait where the writer has stopped or the
/// disk does not answer. A blob not kept is compiled again by the next run.
const ROOM_PATIENCE: Duration = Duration::from_secs(5);

thread_local! {
    /// This thread is a pipeline worker, which waits for room ([`waits_for_room`]).
    static WAITS_FOR_ROOM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Called by each pipeline worker as it starts: its blobs wait up to
/// [`ROOM_PATIENCE`] for room in the writer's queue. Every other thread (the
/// title's, making a pipeline a draw waits for) waits for none: with the
/// queue full, its blob is not kept.
pub(crate) fn waits_for_room() {
    WAITS_FOR_ROOM.set(true);
}

/// How long this thread's blobs wait for room ([`waits_for_room`]).
fn room_patience() -> Duration {
    if WAITS_FOR_ROOM.get() { ROOM_PATIENCE } else { Duration::ZERO }
}

/// The most bytes the queue may hold as `CMAC_PIPELINE_BLOB_QUEUE_MB` says
/// (MiB; unset or not a number: [`QUEUE_MB_DEFAULT`]); 0: no bound, as
/// before the port.
fn queue_most(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(QUEUE_MB_DEFAULT).saturating_mul(1 << 20)
}

fn queue_most_now() -> u64 {
    static MOST: OnceLock<u64> = OnceLock::new();
    *MOST.get_or_init(|| queue_most(std::env::var("CMAC_PIPELINE_BLOB_QUEUE_MB").ok().as_deref()))
}

/// What the writer's queue may hold: an eighth of Windows' commit headroom,
/// between [`QUEUE_FLOOR`] and `most`; `most` if the headroom is not known.
fn queue_cap(most: u64, headroom: Option<u64>) -> u64 {
    headroom.map_or(most, |h| (h / 8).clamp(QUEUE_FLOOR.min(most), most))
}

fn commit_headroom() -> Option<u64> {
    crate::host::system_commit().map(|(used, limit)| limit.saturating_sub(used))
}

/// Room in the writer's queue for a blob of `len` bytes, waited for as this
/// thread may ([`room_patience`]); false: there is none, and the blob is not
/// kept. Always true with the bound off (`most` 0: nothing is counted).
fn room_for(len: u64, most: u64) -> bool {
    if most == 0 {
        return true;
    }
    let cap = queue_cap(most, commit_headroom());
    let patience = room_patience();
    let began = Instant::now();
    let room = QUEUED_BYTES.acquire(len, cap, patience);
    let waited = began.elapsed();
    if waited >= Duration::from_millis(1) {
        COUNTS.room_wait.add(waited);
    }
    if room {
        COUNTS.queue_bytes_peak.fetch_max(QUEUED_BYTES.queued(), Relaxed);
    } else if COUNTS.no_room.fetch_add(1, Relaxed) == 0 {
        tracing::warn!(
            queued_mb = QUEUED_BYTES.queued() / 1_000_000,
            cap_mb = cap / 1_000_000,
            waited_ms = patience.as_millis() as u64,
            "pipeline blobs: the writer's queue had no room for a blob, it is not kept and is compiled again by \
             the next run (the first; the counts line has them all; CMAC_PIPELINE_BLOB_QUEUE_MB sets the bound)"
        );
    }
    room
}

/// Publishes the blob for this process and, when scoped, for later runs;
/// with no folder for them, retained in process within a cap ([`retain`]).
fn keep(store: &Store, name: &str, blob: Arc<[u8]>, replace: bool) {
    // Room in the writer's queue first, waited for before `pending` is taken so that the
    // lookups of other creating threads go on meanwhile. Only where there is a writer.
    let most = if store.entries.is_some() { queue_most_now() } else { 0 };
    let len = blob.len() as u64;
    if !room_for(len, most) {
        audit(name, "queue-full");
        return;
    }
    let mut pending = store.pending.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dir) = &store.entries else {
        let mut retained = store.retained.lock().unwrap_or_else(|e| e.into_inner());
        retain(&mut pending, &mut retained, name, blob, store.retained_cap);
        return;
    };
    pending.insert(name.to_owned(), blob.clone());
    COUNTS.queue_peak.fetch_max(COUNTS.queue.fetch_add(1, Relaxed) + 1, Relaxed);
    if !send(Job::Entry {
        dir: dir.clone(),
        pending: store.pending.clone(),
        name: name.to_owned(),
        blob,
        replace,
    }) {
        // 2026-12-15: a disconnected writer used to look like a drained one.
        COUNTS.write_failed.fetch_add(1, Relaxed);
        audit(name, "disconnected");
        pending.remove(name);
        COUNTS.queue.fetch_sub(1, Relaxed);
        // Never written: its bytes leave the queue (2026-12-10).
        if most != 0 {
            QUEUED_BYTES.release(len);
        }
    } else {
        ACCEPTED.fetch_add(1, Relaxed);
        drop(pending);
        audit(name, "accepted");
    }
}

// Preparation evidence, 2026-12-15. Count repeated keys independently of
// the number of files. The trace is opt-in and never names a player or path.
static ACCEPTED: AtomicU64 = AtomicU64::new(0);
static DUPLICATES: AtomicU64 = AtomicU64::new(0);
static SAMPLER_ONLY: AtomicU64 = AtomicU64::new(0);

// 2026-12-15: distinguish a slow new pipeline from a slow driver reload.
// The frame is an observation only and never changes the next run's order.
fn audit_cost(name: &str, stage: &str, driver: Duration) {
    if super::super::rev3::trace() {
        tracing::info!(
            key = name, stage, driver_us = driver.as_micros() as u64,
            frame = crate::frame::current(), "pipeline cache event"
        );
    }
}

pub(super) fn audit(name: &str, stage: &str) {
    if super::super::rev3::trace() {
        tracing::info!(key = name, stage, "pipeline cache event");
    }
}

/// 2026-12-15: the old two-second exit could precede hundreds of renames.
/// Only a positive reply proves that both metadata files finished saving.
fn acknowledge(limit: Duration, enqueue: impl FnOnce(Job) -> bool) -> bool {
    let (tx, rx) = channel();
    enqueue(Job::Finish(tx)) && matches!(rx.recv_timeout(limit), Ok(true))
}

/// 2026-12-15: preparation only. A driver may decline a cacheable blob.
/// That is a diagnostic, not a reason to run the same pass indefinitely.
pub(super) fn finish_preload(limit: Duration) -> bool {
    let began = Instant::now();
    let saved = acknowledge(limit, send);
    let queued = queued_writes();
    let written = COUNTS.written.load(Relaxed);
    let duplicates = DUPLICATES.load(Relaxed);
    let accepted = ACCEPTED.load(Relaxed);
    let failed = COUNTS.write_failed.load(Relaxed);
    let dropped = COUNTS.no_room.load(Relaxed);
    let sampler_only = SAMPLER_ONLY.load(Relaxed);
    let (extended, sampler_error) = super::static_samplers::preload_status();
    let ready = settled(saved, queued, accepted, written + duplicates, failed + dropped, sampler_error,
        extended && sampler_only != 0);
    tracing::info!(
        saved, ready, queued, accepted, written, duplicates, failed, dropped, sampler_only,
        sampler_list_grew = extended, sampler_error, no_driver_blob = COUNTS.blob_failed.load(Relaxed),
        absent = COUNTS.absent.load(Relaxed), damaged = COUNTS.damaged.load(Relaxed),
        driver_refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner()).values().sum::<u64>(),
        drain_ms = began.elapsed().as_millis() as u64,
        "pipeline preparation: writer and sampler status"
    );
    note_queue(crate::amd_speed::cache_async::BlobAt::Preparation);
    ready
}

/// A new sampler order needs the launcher's next bounded pass (2026-12-15).
fn settled(saved: bool, queued: u64, accepted: u64, completed: u64, failures: u64, sampler_error: bool, reprime: bool) -> bool {
    saved && queued == 0 && accepted == completed && failures == 0 && !sampler_error && !reprime
}

/// The entries given to the writer and not written yet.
pub(crate) fn queued_writes() -> u64 {
    COUNTS.queue.load(Relaxed)
}

/// The most entries given to the writer and not written yet at once, since
/// the start.
pub(crate) fn queue_peak() -> u64 {
    COUNTS.queue_peak.load(Relaxed)
}

/// Removes a completed job's blob if a later job has not replaced it, and gives its bytes
/// back to the queue ([`QUEUED_BYTES`]): by its own blob, which a replacement under the
/// same name does not change.
fn forget(pending: &Pending, name: &str, blob: &Arc<[u8]>) {
    if queue_most_now() != 0 {
        QUEUED_BYTES.release(blob.len() as u64);
    }
    let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
    if pending.get(name).is_some_and(|entry| Arc::ptr_eq(entry, blob)) {
        pending.remove(name);
    }
    COUNTS.queue.fetch_sub(1, Relaxed);
}

/// Sends `job` to the writer, started on first use; whether it went.
fn send(job: Job) -> bool {
    static WRITER: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (sender, jobs) = channel::<Job>();
        let spawned = std::thread::Builder::new().name("cmac-pipeline-blobs".into()).spawn(move || {
            // On the spare cores with `CMAC_CORES_BG=1` (nothing otherwise): the writer only
            // writes files, nothing a frame waits on.
            crate::thread_hooks::background_thread();
            // Below the title's threads and ours that it waits for.
            // SAFETY: a plain call on our own thread.
            unsafe {
                use windows::Win32::System::Threading::*;
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            for job in jobs {
                match job {
                    Job::Entry { dir, pending, name, blob, replace } => {
                        write(&dir, &name, &blob, replace);
                        forget(&pending, &name, &blob);
                    }
                    // 2026-12-15: persist metadata only after the preceding
                    // blob renames. A timed-out process never reports success.
                    Job::Finish(reply) => {
                        let _ = reply.send(persist_lists(false));
                    }
                    Job::Created => {
                        let _ = persist_lists(super::make::entered_world());
                        say("a save of the list");
                        note_queue(crate::amd_speed::cache_async::BlobAt::Save);
                    }
                }
            }
        });
        match spawned {
            Ok(_) => Some(Mutex::new(sender)),
            Err(e) => {
                tracing::warn!(error = %e, "pipeline blobs: no thread to write them, pipelines are not kept");
                None
            }
        }
    });
    writer
        .as_ref()
        .is_some_and(|sender| sender.lock().unwrap_or_else(|e| e.into_inner()).send(job).is_ok())
}

/// Writes the entry named `name` (the writer's thread): to a temporary
/// name beside it, renamed over it when whole.
fn write(dir: &Path, name: &str, blob: &[u8], replace: bool) {
    let _zone = cmac_tracy::zone!("pipeline blob: write");
    let path = path_of(dir, name);
    if !replace && path.is_file() {
        // 2026-12-15: duplicate writes are complete but not new disk entries.
        DUPLICATES.fetch_add(1, Relaxed);
        audit(name, "already-present");
        return;
    }
    let began = Instant::now();
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            use std::io::Write;
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&header(blob))?;
            file.write_all(blob)
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    COUNTS.write.add(began.elapsed());
    match written {
        Ok(()) => {
            audit(name, "published");
            COUNTS.written.fetch_add(1, Relaxed);
            COUNTS.written_bytes.fetch_add((HEADER + blob.len()) as u64, Relaxed);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            audit(name, "write-failed");
            if COUNTS.write_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, path = %path.display(), "pipeline blobs: an entry was not written");
            }
        }
    }
}

/// Called once a second by the host's sweep: at most
/// every 20 s, when the title created pipelines the list lacks or
/// entries were written since the last time, the writer appends to the
/// list and says the counts. Also when only the warm manifest has
/// something to write (`super::manifest::unsaved`, 2026-12-22): a pipeline
/// loaded from its blob is neither, and its entry waited for whatever else
/// asked for a save, or for the end.
pub(crate) fn save_soon() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    if now < LAST.load(Relaxed) + 20_000 {
        return;
    }
    let written = COUNTS.written.load(Relaxed);
    if !super::created::waiting() && WRITTEN.load(Relaxed) == written && !super::manifest::unsaved() {
        return;
    }
    LAST.store(now, Relaxed);
    WRITTEN.store(written, Relaxed);
    send(Job::Created);
}

/// At the end (`end_title`): waits up to 2 s for the
/// writer's queue to be written, then says the counts.
pub(crate) fn end() {
    let began = Instant::now();
    while COUNTS.queue.load(Relaxed) > 0 && began.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
    }
    say("the end");
    note_queue(crate::amd_speed::cache_async::BlobAt::End);
}

/// sc-barriers-19 (the AMD speed plan): the writer's counts in the black box (`amd.blob_queue`),
/// on an AMD card with `CMAC_AMD_W0_COUNTERS`; nothing otherwise (the counts are not read).
fn note_queue(at: crate::amd_speed::cache_async::BlobAt) {
    crate::amd_speed::cache_async::note_blob_queue(at, || crate::amd_speed::cache_async::BlobQueue {
        queued: ACCEPTED.load(Relaxed),
        written: COUNTS.written.load(Relaxed),
        left: COUNTS.queue.load(Relaxed),
        peak: COUNTS.queue_peak.load(Relaxed),
    });
}

/// The counts' line, said `at` a save of the list, the end, or the
/// diagnostics report.
fn say(at: &str) {
    let refused = {
        let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
        let n: u64 = refused.values().sum();
        let codes: Vec<String> = refused.iter().map(|(code, n)| format!("{n} with {:#x}", *code as u32)).collect();
        if codes.is_empty() { "0".to_owned() } else { format!("{n} ({})", codes.join(", ")) }
    };
    let by_kind = |timed: &[Timed; 3]| {
        KINDS.iter().zip(timed).map(|(kind, t)| format!("{kind} {}", t.text())).collect::<Vec<_>>().join("; ")
    };
    let blob_mb = KINDS
        .iter()
        .zip(&COUNTS.blob_bytes)
        .map(|(kind, b)| format!("{kind} {:.0}", b.load(Relaxed) as f64 / 1e6))
        .collect::<Vec<_>>()
        .join("; ");
    let loaded: u64 = COUNTS.with_blob.iter().map(Timed::n).sum();
    let made: u64 = COUNTS.without.iter().map(Timed::n).sum();
    tracing::debug!(
        at,
        loaded_with_blob = loaded,
        made_without = made,
        no_entry = COUNTS.absent.load(Relaxed),
        damaged = COUNTS.damaged.load(Relaxed),
        refused = %refused,
        written = COUNTS.written.load(Relaxed),
        written_mb = format_args!("{:.1}", COUNTS.written_bytes.load(Relaxed) as f64 / 1e6),
        write_failed = COUNTS.write_failed.load(Relaxed),
        no_blob_from_host = COUNTS.blob_failed.load(Relaxed),
        queue_now = COUNTS.queue.load(Relaxed),
        queue_peak = COUNTS.queue_peak.load(Relaxed),
        queue_peak_mb = format_args!("{:.1}", COUNTS.queue_bytes_peak.load(Relaxed) as f64 / 1e6),
        not_kept_no_room = COUNTS.no_room.load(Relaxed),
        waits_for_room = %COUNTS.room_wait.text(),
        writes = %COUNTS.write.text(),
        get_cached_blob = %COUNTS.get_blob.text(),
        reads = %COUNTS.read.text(),
        create_with_blob = %by_kind(&COUNTS.with_blob),
        create_without = %by_kind(&COUNTS.without),
        blob_mb = %blob_mb,
        "pipeline blobs since the start: pipelines created with their blob and made without one (no entry \
         on disk, a damaged entry, or a blob the host refused, by result code), entries written by the writer \
         thread and their MB, its queue now and at most (entries and MB), blobs not kept for want of room in it, \
         and the times: waits for room, writes, GetCachedBlob, reads, creation with a blob and without by kind, \
         and the MB of the blobs created with by kind"
    );
}

/// The diagnostics report's line (`copystat`). (Above the tests since 2026-12-11: the
/// merge of two ports left it after them, which clippy's all-features run refuses.)
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    say("the diagnostics report");
    note_queue(crate::amd_speed::cache_async::BlobAt::Report);
}

#[cfg(test)]
mod oom_retry_tests {
    //! A pipeline made again after the driver ran out of memory: no driver, and a clock of its own.
    use std::cell::{Cell, RefCell};

    use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY, S_OK};
    use windows::core::HRESULT;

    use super::*;

    /// A run whose driver takes `takes` ms for each try.
    struct Run {
        retries: Mutex<OomRetries>,
        now: Cell<u64>,
        takes: u64,
    }

    /// What the making of one pipeline came to.
    #[derive(Debug, PartialEq, Eq)]
    struct Came {
        answer: HRESULT,
        tries: u32,
        waits: Vec<u64>,
        relieved: u32,
    }

    impl Run {
        fn new(takes: u64) -> Run {
            Run { retries: Mutex::new(OomRetries::new()), now: Cell::new(0), takes }
        }

        /// Makes the pipeline `name`: `driver` answers each try by its number, from 1 on.
        fn make(&self, name: &str, worker: bool, driver: impl Fn(u32) -> HRESULT) -> Came {
            let (tries, relieved) = (Cell::new(0_u32), Cell::new(0_u32));
            let waits = RefCell::new(Vec::new());
            let made = again_after_oom(
                &self.retries,
                name,
                worker,
                || {
                    self.now.set(self.now.get() + self.takes);
                    tries.set(tries.get() + 1);
                    driver(tries.get()).ok()
                },
                || self.now.get(),
                || relieved.set(relieved.get() + 1),
                |ms| {
                    waits.borrow_mut().push(ms);
                    self.now.set(self.now.get() + ms);
                },
            );
            Came {
                answer: made.map_or_else(|e| e.code(), |()| S_OK),
                tries: tries.get(),
                waits: waits.into_inner(),
                relieved: relieved.get(),
            }
        }
    }

    /// The driver's answer: out of memory until the try `at`, which makes it.
    fn made_at(at: u32) -> impl Fn(u32) -> HRESULT {
        move |nth| if nth < at { E_OUTOFMEMORY } else { S_OK }
    }

    fn never(_: u32) -> HRESULT {
        E_OUTOFMEMORY
    }

    /// One try, nothing waited or let go.
    fn once(answer: HRESULT) -> Came {
        Came { answer, tries: 1, waits: Vec::new(), relieved: 0 }
    }

    #[test]
    fn off_unless_asked() {
        if std::env::var_os("CMAC_PIPELINE_OOM_RETRY").is_none() {
            assert!(!oom_retry());
        }
    }

    #[test]
    fn a_pipeline_is_made_again_until_the_driver_has_memory() {
        let run = Run::new(1);
        assert_eq!(run.make("at once", true, made_at(1)), once(S_OK));
        let came = run.make("later", true, made_at(3));
        assert_eq!(came, Came { answer: S_OK, tries: 3, waits: vec![50, 150], relieved: 1 });
        // One that was made pauses nothing.
        assert_eq!(run.make("next", true, made_at(2)).answer, S_OK);
    }

    #[test]
    fn the_tries_end_and_the_refusal_comes_back() {
        let run = Run::new(1);
        let came = run.make("a", true, never);
        assert_eq!(came, Came { answer: E_OUTOFMEMORY, tries: 4, waits: OOM_WAITS_MS.to_vec(), relieved: 1 });
        assert!(OOM_WAITS_MS.iter().sum::<u64>() <= OOM_SERIES_MS);
    }

    /// The driver's own time counts: a slow compile is not begun again and again.
    #[test]
    fn no_try_begins_past_the_time_limit() {
        let run = Run::new(900);
        let came = run.make("slow", true, never);
        assert_eq!(came, Came { answer: E_OUTOFMEMORY, tries: 2, waits: vec![50], relieved: 1 });
    }

    #[test]
    fn only_out_of_memory_is_tried_again() {
        let run = Run::new(1);
        assert_eq!(run.make("a", true, |_| E_INVALIDARG), once(E_INVALIDARG));
        // Another refusal ends the series, and is the one that comes back.
        let came = run.make("a", true, |nth| if nth == 1 { E_OUTOFMEMORY } else { E_INVALIDARG });
        assert_eq!(came, Came { answer: E_INVALIDARG, tries: 2, waits: vec![50], relieved: 1 });
        // The driver was not out of memory at its end: the next series need not wait.
        assert_eq!(run.make("b", true, made_at(2)).answer, S_OK);
    }

    #[test]
    fn the_titles_thread_never_waits() {
        let run = Run::new(1);
        assert_eq!(run.make("a", false, never), once(E_OUTOFMEMORY));
        // And used nothing up: a worker still makes it again.
        assert_eq!(run.make("a", true, made_at(2)).answer, S_OK);

        assert!(!oom_worker(), "a thread nobody marked");
        std::thread::spawn(|| {
            waits_for_room();
            assert!(oom_worker());
            IN_PLAY_NOW.set(true);
            assert!(!oom_worker(), "making one it waits for itself");
        })
        .join()
        .unwrap();
    }

    #[test]
    fn one_series_a_pipeline_and_a_pause_after_a_failed_one() {
        let run = Run::new(1);
        assert_eq!(run.make("a", true, never).tries, 4);
        assert_eq!(run.make("b", true, never), once(E_OUTOFMEMORY), "paused");
        run.now.set(run.now.get() + OOM_PAUSE_MS);
        assert_eq!(run.make("a", true, never), once(E_OUTOFMEMORY), "had its series");
        assert_eq!(run.make("b", true, made_at(2)).answer, S_OK, "the pause used nothing up");
    }

    #[test]
    fn a_run_has_only_so_many_series() {
        let run = Run::new(1);
        for n in 0..OOM_SERIES {
            assert_eq!(run.make(&format!("p{n}"), true, made_at(2)).answer, S_OK);
        }
        run.now.set(run.now.get() + OOM_PAUSE_MS);
        assert_eq!(run.make("one more", true, made_at(2)), once(E_OUTOFMEMORY));
    }
}

#[cfg(test)]
mod gate_tests {
    //! The writer's queue of bounded bytes.
    use super::*;

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    // 2026-12-15: exercise late work and a blocked writer beyond the old
    // two-second window, without the GPU, a live cache or an arbitrary grace sleep.
    #[test]
    fn preload_waits_for_last_write_and_rejects_timeout_disconnect_and_failed_metadata() {
        let (tx, rx) = channel();
        let writer = std::thread::spawn(move || {
            assert!(matches!(rx.recv().unwrap(), Job::Created));
            std::thread::sleep(Duration::from_millis(2100));
            let Job::Finish(ack) = rx.recv().unwrap() else { panic!("expected fence") };
            ack.send(true).unwrap();
        });
        let start = Instant::now();
        tx.send(Job::Created).unwrap();
        assert!(acknowledge(Duration::from_secs(10), |job| tx.send(job).is_ok()));
        assert!(start.elapsed() >= Duration::from_secs(2));
        writer.join().unwrap();
        let (tx, _blocked) = channel();
        assert!(!acknowledge(Duration::from_millis(10), |job| tx.send(job).is_ok()));
        assert!(!acknowledge(Duration::from_secs(1), |_| false));
        assert!(!acknowledge(Duration::from_secs(1), |_| true));
        assert!(!acknowledge(Duration::from_secs(1), |job| {
            let Job::Finish(reply) = job else { unreachable!() };
            reply.send(false).is_ok()
        }));
    }

    // 2026-12-15: no premature mark after disk failure, late enqueue or a
    // sampler discovered while compiling. Stable follow-up passes terminate.
    #[test]
    fn preload_requires_the_complete_batch_and_stable_samplers() {
        assert!(settled(true, 0, 488, 488, 0, false, false));
        assert!(!settled(false, 0, 488, 488, 0, false, false));
        assert!(!settled(true, 1, 488, 487, 0, false, false));
        assert!(!settled(true, 0, 488, 487, 0, false, false));
        assert!(!settled(true, 0, 488, 488, 1, false, false));
        assert!(!settled(true, 0, 488, 488, 0, true, false));
        assert!(!settled(true, 0, 488, 488, 0, false, true));
    }

    /// Whether `f`, run on a thread of its own, returns within `within`.
    fn returns_within<T: Send + 'static>(
        f: impl FnOnce() -> T + Send + 'static,
        within: Duration,
    ) -> (std::sync::mpsc::Receiver<T>, bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(within) {
            Ok(v) => {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = tx.send(v);
                (rx, true)
            }
            Err(_) => (rx, false),
        }
    }

    #[test]
    fn producers_wait_for_room_and_go_on_when_the_writer_drains() {
        let gate = Arc::new(ByteGate::new());
        assert!(gate.acquire(60, 100, Duration::from_secs(5)));
        let waiting = Arc::clone(&gate);
        let (rx, returned) =
            returns_within(move || waiting.acquire(60, 100, Duration::from_secs(10)), Duration::from_millis(200));
        assert!(!returned, "a producer over the cap must wait for room");
        assert_eq!(gate.queued(), 60);
        gate.release(60);
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true), "room made, the producer goes on");
        assert_eq!(gate.queued(), 60);
        gate.release(60);
        assert_eq!(gate.queued(), 0);
    }

    #[test]
    fn a_blob_over_the_cap_goes_alone_and_a_wait_is_bounded() {
        let gate = ByteGate::new();
        // Larger than the cap, into an empty queue: never a deadlock.
        assert!(gate.acquire(500, 100, Duration::from_millis(50)));
        // Nothing else fits beside it; the wait ends and the blob is not kept.
        let began = Instant::now();
        assert!(!gate.acquire(1, 100, Duration::from_millis(50)));
        assert!(began.elapsed() < Duration::from_secs(5));
        assert_eq!(gate.queued(), 500, "a blob refused room is not counted");
        gate.release(500);
        assert!(gate.acquire(1, 100, Duration::from_millis(50)));
    }

    #[test]
    fn only_pipeline_workers_wait_for_room() {
        // A title thread (any thread not marked) never waits.
        assert_eq!(room_patience(), Duration::ZERO);
        let gate = ByteGate::new();
        assert!(gate.acquire(90, 100, room_patience()));
        let began = Instant::now();
        assert!(!gate.acquire(20, 100, room_patience()));
        assert!(began.elapsed() < Duration::from_secs(1));
        // A pipeline worker does, up to its patience.
        let worker = std::thread::spawn(|| {
            waits_for_room();
            room_patience()
        });
        assert_eq!(worker.join().unwrap(), ROOM_PATIENCE);
        assert_eq!(room_patience(), Duration::ZERO, "marked on the worker's thread only");
    }

    #[test]
    fn the_cap_tightens_as_commit_headroom_drops_and_follows_the_switch() {
        let most = QUEUE_MB_DEFAULT * MIB;
        assert_eq!(queue_cap(most, None), most);
        assert_eq!(queue_cap(most, Some(64 * GIB)), most);
        assert_eq!(queue_cap(most, Some(GIB)), GIB / 8);
        assert_eq!(queue_cap(most, Some(0)), QUEUE_FLOOR);
        let mut last = 0;
        for headroom in (0..=8 * GIB).step_by(64 * MIB as usize) {
            let cap = queue_cap(most, Some(headroom));
            assert!(cap >= last && (QUEUE_FLOOR..=most).contains(&cap));
            last = cap;
        }
        // A bound under the floor is the bound itself, whatever the headroom.
        assert_eq!(queue_cap(4 * MIB, Some(0)), 4 * MIB);
        assert_eq!(queue_cap(4 * MIB, Some(64 * GIB)), 4 * MIB);
        // CMAC_PIPELINE_BLOB_QUEUE_MB: unset or not a number is the 256 MiB, 0 is no bound.
        assert_eq!(queue_most(None), 256 * MIB);
        assert_eq!(queue_most(Some("junk")), 256 * MIB);
        assert_eq!(queue_most(Some(" 64 ")), 64 * MIB);
        assert_eq!(queue_most(Some("0")), 0);
    }

    #[test]
    fn with_the_bound_off_no_blob_is_refused() {
        // (`most` 0: the gate is not asked, whatever the size.)
        assert!(room_for(u64::MAX / 2, 0));
    }

    #[test]
    fn a_writer_drains_producers_under_the_cap() {
        let gate = Arc::new(ByteGate::new());
        let (tx, rx) = std::sync::mpsc::channel::<u64>();
        let peak = Arc::new(AtomicU64::new(0));
        let writer = {
            let (gate, peak) = (Arc::clone(&gate), Arc::clone(&peak));
            std::thread::spawn(move || {
                for len in rx {
                    peak.fetch_max(gate.queued(), Relaxed);
                    std::thread::sleep(Duration::from_micros(200));
                    gate.release(len);
                }
            })
        };
        let producers: Vec<_> = (0..8)
            .map(|_| {
                let (gate, tx) = (Arc::clone(&gate), tx.clone());
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        assert!(gate.acquire(1024, 8 * 1024, Duration::from_secs(30)));
                        tx.send(1024).unwrap();
                    }
                })
            })
            .collect();
        for p in producers {
            p.join().unwrap();
        }
        drop(tx);
        let (_, stopped) = returns_within(move || writer.join().is_ok(), Duration::from_secs(30));
        assert!(stopped, "the writer stops once its senders are gone");
        assert_eq!(gate.queued(), 0);
        assert!(peak.load(Relaxed) <= 8 * 1024, "never more queued than the cap");
    }
}
