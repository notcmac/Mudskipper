//! The title's live quality levels as its settings object holds them
//! (`MUD_TITLE_SETTINGS_PROBE`, on unless `0`): a line when they are
//! first there and whenever one changes, from a look every second, which
//! the overlay's menu also shows (`mudskipper_gpu::overlay::feed`).
//!
//! With `MUD_TITLE_SETTINGS_EDIT` (on unless `0`) the menu can change them: the
//! title's settings update calls [`update_hook`] first
//! (`mudskipper_loader::settings_hook`), which hands a copy of the current
//! settings with the levels chosen to the title's own request function, on
//! the title's thread; the update right after applies it as the title's
//! menu would. Otherwise this reads only.
//!
//! The enum members of the title's settings (`directionalShadowQuality`,
//! `volumetricsQuality`, ...) are not in the settings file, so the log is the
//! only place that says which levels the console build runs at, and so
//! which values of `MUD_TITLE_QUALITY` (`mudskipper_loader::title_quality`)
//! are lower. The object is found as the title's `GetCurrentSettings`
//! (+0x504c1c0) finds it: the manager at `[[+0xaad3ce0] + 8]`, whose virtual
//! function +0x48 (+0x5073a10) gives +0x848, and the collection at +0x450 of
//! that. The getter's bytes are compared first; another build of the title,
//! and the probe stays off and says so.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use mudskipper_gpu::overlay::feed::TitleKnob;
use mudskipper_loader::settings_hook;
use mudskipper_loader::title_quality::{KNOBS, TITLE};

/// The manager's global and the virtual function the getter expects.
const MANAGER: usize = 0xaad_3ce0;
const SETTINGS_OF: usize = 0x507_3a10;
/// `lea rax, [rcx + 848h]`: what that function does.
const SETTINGS_OF_BYTES: [u8; 7] = [0x48, 0x8d, 0x81, 0x48, 0x08, 0x00, 0x00];
const COLLECTION: usize = 0x848 + 0x450;

/// `n` bytes at `address` of our own process, if they can be read.
pub(crate) fn peek(address: usize, n: usize) -> Option<u64> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if n > 8 || address == 0 {
        return None;
    }
    let mut value = [0u8; 8];
    // SAFETY: the kernel copies at most eight bytes into `value`, and fails
    // where there is nothing to read.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, value.as_mut_ptr().cast(), n, std::ptr::null_mut())
    };
    (ok != 0).then(|| u64::from_le_bytes(value))
}

pub(crate) fn same_bytes(at: usize, bytes: &[u8]) -> bool {
    bytes.iter().enumerate().all(|(i, &b)| peek(at + i, 1) == Some(u64::from(b)))
}

/// The live collection, if the title has made its manager.
fn collection(base: usize) -> Option<usize> {
    let manager_holder = peek(base + MANAGER, 8)? as usize;
    let manager = peek(manager_holder + 8, 8)? as usize;
    let vtable = peek(manager, 8)? as usize;
    let settings_of = peek(vtable + 0x48, 8)? as usize;
    (settings_of == base + SETTINGS_OF).then_some(manager + COLLECTION)
}

/// The levels, in the order of [`KNOBS`]: each field's bits, one byte for
/// an on/off field (the shared field table since 2026-12-07, plan UI-6).
fn levels(collection: usize) -> Option<Vec<u32>> {
    KNOBS.iter().map(|k| peek(collection + k.offset, k.width()).map(|v| v as u32)).collect()
}

/// `name=value` for each level, each as `MUD_TITLE_QUALITY` takes it (a
/// float as its number, an on/off as off or on; 2026-12-07, plan UI-6).
fn describe(levels: &[u32]) -> String {
    KNOBS.iter().zip(levels).map(|(k, v)| format!("{}={}", k.name, k.text(*v))).collect::<Vec<_>>().join(", ")
}

/// Starts the probe for the image at `base`, unless switched off.
pub(crate) fn start(base: usize) {
    mudskipper_gpu::overlay::feed::set_title_thread_point(title_thread_point);
    if base == 0 || std::env::var_os("MUD_TITLE_SETTINGS_PROBE").is_some_and(|v| v == "0") {
        return;
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("mudskipper-title-settings".into()).spawn(move || run(base));
    });
}

fn run(base: usize) {
    if !same_bytes(base + TITLE.getter_at, TITLE.getter_head) || !same_bytes(base + SETTINGS_OF, &SETTINGS_OF_BYTES) {
        tracing::info!("title settings probe off: the title's getter is not the one expected (another build?)");
        return;
    }
    let mut last: Option<Vec<u32>> = None;
    let mut start: Option<Vec<u32>> = None;
    loop {
        // Once a second, for the overlay's menu.
        std::thread::sleep(Duration::from_secs(1));
        let Some(now) = collection(base).and_then(levels) else { continue };
        // Before the settings are loaded the object is all zeros but for
        // what the constructor set: the first values that are not all zero
        // and hold still over two looks are the run's start.
        if start.is_none() && last.as_ref() == Some(&now) && now.iter().any(|&v| v != 0) {
            start = Some(now.clone());
        }
        let at_start = start.as_deref().unwrap_or(&now);
        let knobs = KNOBS
            .iter()
            .zip(now.iter().zip(at_start))
            .map(|(k, (&value, &start))| TitleKnob { name: k.name, value, start, max: k.max, field: k })
            .collect();
        mudskipper_gpu::overlay::feed::publish_title_settings(knobs, editable(), update_seen());
        check_expected(&now);
        if last.as_ref() != Some(&now) {
            if last.is_some() || now.iter().any(|&v| v != 0) {
                tracing::info!(levels = %describe(&now), "title settings: the live quality levels (MUD_TITLE_QUALITY can set them)");
            }
            last = Some(now);
        }
    }
}

/// Whether the overlay's menu can change the levels, or why not.
fn editable() -> Result<(), String> {
    match settings_hook::hooked() {
        Some(Ok(())) => Ok(()),
        Some(Err(why)) => Err(format!("Read-only: {why}.")),
        None => Err("Read-only: MUD_TITLE_SETTINGS_EDIT=0 at launch. Start the game without it to change these here (the game applies them itself).".to_owned()),
    }
}

/// Milliseconds since the first look (a clock for the update's last call).
fn now_ms() -> u64 {
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_millis() as u64 + 1
}

pub(crate) fn thread_id() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// The game's settings update as our hook saw it: calls, when the last was
/// ([`now_ms`]; 0: never) and on which thread.
static UPDATE_CALLS: AtomicU64 = AtomicU64::new(0);
static UPDATE_LAST_MS: AtomicU64 = AtomicU64::new(0);
static UPDATE_THREAD: AtomicU32 = AtomicU32::new(0);

/// The calls so far and seconds since the last (`None`: none yet).
fn update_seen() -> (u64, Option<f32>) {
    let last = UPDATE_LAST_MS.load(Relaxed);
    (UPDATE_CALLS.load(Relaxed), (last != 0).then(|| now_ms().saturating_sub(last) as f32 / 1000.0))
}

/// The levels a request set, to be read back: when, and name and value.
static EXPECTED: Mutex<Option<(std::time::Instant, Vec<(&'static str, u32)>)>> = Mutex::new(None);

/// How a request was taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Path {
    /// By the game's settings update, which applies it right after.
    Update,
    /// By our fallback on the thread the update ran on, which applies it as
    /// the update would.
    Fallback,
}

/// The title's settings update calls this first, on the title's thread
/// (`mudskipper_loader::settings_hook`, with `MUD_TITLE_SETTINGS_EDIT`, on
/// unless `0`): it is counted (for the menu and the log), and when the
/// overlay's menu has asked for levels, a copy of the current settings with
/// them goes to the title's own request function, which the update right
/// after applies (and its listeners remake what depends on them).
pub extern "system" fn update_hook(manager: *mut u8) {
    let calls = UPDATE_CALLS.fetch_add(1, Relaxed) + 1;
    UPDATE_LAST_MS.store(now_ms(), Relaxed);
    if calls == 1 || UPDATE_THREAD.load(Relaxed) == 0 {
        let thread = thread_id();
        UPDATE_THREAD.store(thread, Relaxed);
        tracing::info!(thread, "title settings: the game's settings update runs (its first call seen)");
    }
    // The Cheats tab's waiting clicks: this is the game's update thread.
    crate::title_cheats::update_point();
    // `MUD_TITLE_PRESET=dump`: the console's own presets against the live
    // settings, once.
    preset_dump_point(manager);
    if !mudskipper_gpu::overlay::feed::title_settings_pending() {
        return;
    }
    let Some(changes) = mudskipper_gpu::overlay::feed::take_title_settings_request() else {
        return;
    };
    let Some(base) = crate::runtime::main_image() else { return };
    take(base, manager, &changes, Path::Update);
}

/// The title called into our layer (`overlay::feed::title_thread_point`,
/// only with a request waiting): if the game's settings update has not run
/// for a second while the request has waited 1.5 s, and this is the thread
/// it last ran on, the request is made here and applied as the update
/// would (`MUD_TITLE_SETTINGS_FALLBACK`, on unless `0`). Otherwise the
/// menu says what it waits for.
fn title_thread_point() {
    let thread = UPDATE_THREAD.load(Relaxed);
    let since_update = now_ms().saturating_sub(UPDATE_LAST_MS.load(Relaxed));
    let waited = mudskipper_gpu::overlay::feed::title_settings_request_age().unwrap_or_default();
    // The menu's "Force apply": on whichever of the title's threads calls
    // first (its frame wait or input reading), as long as the update is not
    // running right now (it ran at least a second ago).
    let forced = mudskipper_gpu::overlay::feed::title_settings_forced();
    if forced {
        if thread == 0 || since_update < 1000 {
            return;
        }
    } else if thread == 0 || thread != thread_id() || since_update < 1000 || waited < Duration::from_millis(1500) {
        return;
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    let fallback = std::env::var_os("MUD_TITLE_SETTINGS_FALLBACK").is_none_or(|v| v != "0");
    if !fallback || !settings_hook::apply_requested_known() {
        if !SAID.swap(true, Relaxed) {
            tracing::info!(since_update_s = since_update / 1000, fallback, "title settings: a change waits; the game's settings update has not run lately");
        }
        return;
    }
    let Some(base) = crate::runtime::main_image() else { return };
    let Some(manager) = peek(base + MANAGER, 8).and_then(|holder| peek(holder as usize + 8, 8)) else {
        return;
    };
    let Some(changes) = mudskipper_gpu::overlay::feed::take_title_settings_request() else {
        return;
    };
    tracing::info!(thread, on = thread_id(), forced, since_update_s = since_update / 1000, "title settings: the game's settings update has not run lately; the change is made at a call of the title's into ours");
    take(base, manager as usize as *mut u8, &changes, Path::Fallback);
}

/// Makes the request (and, on the fallback, the apply) and says what came
/// of it.
fn take(base: usize, manager: *mut u8, changes: &[(&'static str, u32)], path: Path) {
    use mudskipper_gpu::overlay::feed::{Outcome, title_settings_outcome};
    // (A panic must not unwind into the title's code.)
    let done = std::panic::catch_unwind(|| {
        let (what, changed) = request(base, manager, changes)?;
        // The levels `MUD_TITLE_QUALITY` holds (the launcher's medium
        // graphics): held at the menu's from now on, after the request (which
        // compares them with the settings as they are, the old ones) and
        // before the apply (whose patched start stores the held levels).
        if changed {
            for &(name, value) in changes {
                mudskipper_loader::title_quality::set_held(name, value);
            }
        }
        if changed && path == Path::Fallback {
            apply_requested(base, manager)?;
        }
        Ok::<_, String>((what, changed))
    })
    .unwrap_or_else(|_| Err("a panic in our code".to_owned()));
    let by = match path {
        Path::Update => "the game's settings update",
        Path::Fallback => "our fallback (the game's settings update had stopped running)",
    };
    match done {
        Ok((what, true)) => {
            let set: Vec<(&'static str, u32)> = changes.to_vec();
            *EXPECTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), set));
            tracing::info!(levels = %what, by, "menu: the title's quality levels asked of its settings request; reading them back");
            title_settings_outcome(Outcome::Waiting, format!("Taken by {by}: {what}; reading the levels back."));
        }
        Ok((what, false)) => {
            tracing::info!(levels = %what, by, "menu: the title's settings request saw no change");
            title_settings_outcome(Outcome::Refused, format!("The game saw no change ({what})."));
        }
        Err(why) => {
            tracing::warn!(why, by, "title settings: the menu's levels not asked of the title");
            title_settings_outcome(Outcome::Refused, format!("Not applied: {why}."));
        }
    }
}

/// What the update does with +0x2488 set: apply +0xf40 (unless a deferred
/// apply waits), then clear the flag.
fn apply_requested(base: usize, manager: *mut u8) -> Result<(), String> {
    // SAFETY: the manager's flags, on the thread its update runs on.
    let flagged = unsafe { manager.add(settings_hook::APPLY_FLAG).read() } != 0;
    if !flagged {
        // A change that waits for the deferred apply: the game's own.
        return Ok(());
    }
    type Apply = unsafe extern "system" fn(*mut u8);
    // SAFETY: the function the update calls (its bytes compared at load),
    // with the manager, on the thread the update last ran on.
    unsafe {
        let apply: Apply = std::mem::transmute::<usize, Apply>(base + settings_hook::APPLY_REQUESTED_AT);
        apply(manager);
        manager.add(settings_hook::APPLY_FLAG).write(0);
    }
    Ok(())
}

/// After a request: whether the levels read back hold what it set, at
/// least 1.5 s on (the probe's look, once a second).
fn check_expected(now: &[u32]) {
    use mudskipper_gpu::overlay::feed::{Outcome, title_settings_outcome};
    let mut expected = EXPECTED.lock().unwrap_or_else(|e| e.into_inner());
    let Some((at, set)) = expected.as_ref() else { return };
    if at.elapsed() < Duration::from_millis(1500) {
        return;
    }
    let mut held = Vec::new();
    let mut lost = Vec::new();
    for (name, value) in set {
        let Some(i) = KNOBS.iter().position(|k| k.name == *name) else { continue };
        let live = now.get(i).copied().unwrap_or(u32::MAX);
        if live == *value {
            held.push(format!("{name} {value}"));
        } else {
            lost.push(format!("{name} is {live}, not {value}"));
        }
    }
    if lost.is_empty() {
        tracing::info!(levels = %held.join(", "), "title settings: the levels asked for hold");
        title_settings_outcome(Outcome::Applied, format!("Applied: {}.", held.join(", ")));
    } else {
        tracing::warn!(lost = %lost.join(", "), "title settings: the levels asked for do not hold (the game put them back, or has not applied them)");
        title_settings_outcome(Outcome::Refused, format!("The game did not keep them: {}.", lost.join(", ")));
    }
    *expected = None;
}

/// The settings wrapper as the title's request takes it.
#[repr(C, align(16))]
struct Wrapper([u8; settings_hook::WRAPPER_LEN.next_multiple_of(16)]);

/// Asks the title of the image at `base` for `changes` through the request
/// of `manager`, on the thread of its settings update.
fn request(base: usize, manager: *mut u8, changes: &[(&'static str, u32)]) -> Result<(String, bool), String> {
    // The manager is the one the request belongs to: its vtable's slot holds
    // the request's thunk (compared at load with the request itself).
    let vtable = peek(manager as usize, 8).ok_or("the manager cannot be read")? as usize;
    if vtable != base + settings_hook::VTABLE_AT
        || peek(vtable + settings_hook::REQUEST_SLOT, 8) != Some((base + settings_hook::TITLE.thunk_at) as u64)
    {
        return Err("the settings manager is not the one expected".to_owned());
    }
    let mut wrapper = Box::new(Wrapper([0; settings_hook::WRAPPER_LEN.next_multiple_of(16)]));
    let mut said = Vec::new();
    // SAFETY: the title's current settings wrapper, on the title's thread
    // inside its own settings update (nothing changes it meanwhile); our
    // copy is as long; each level is a 4-byte member inside it, an on/off
    // field a byte (2026-12-07, plan UI-6).
    unsafe {
        std::ptr::copy_nonoverlapping(manager.add(settings_hook::CURRENT), wrapper.0.as_mut_ptr(), settings_hook::WRAPPER_LEN);
        for (name, value) in changes {
            let Some(knob) = KNOBS.iter().find(|k| k.name == *name) else { continue };
            if !knob.accepts(*value) {
                continue;
            }
            let at = settings_hook::COLLECTION + knob.offset;
            let was = if knob.width() == 1 {
                let was = u32::from(wrapper.0.as_ptr().add(at).read());
                wrapper.0.as_mut_ptr().add(at).write(*value as u8);
                was
            } else {
                let was = wrapper.0.as_ptr().add(at).cast::<u32>().read_unaligned();
                wrapper.0.as_mut_ptr().add(at).cast::<u32>().write_unaligned(*value);
                was
            };
            said.push(format!("{name} {} -> {}", knob.text(was), knob.text(*value)));
        }
    }
    if said.is_empty() {
        return Ok(("nothing to apply".to_owned(), false));
    }
    type Request = unsafe extern "system" fn(*mut u8, *const u8) -> u8;
    // SAFETY: the title's request function (its bytes compared at load), as
    // its vtable calls it: the manager and a settings wrapper, on the thread
    // that updates the settings. It copies what it needs (by value).
    let changed = unsafe {
        let request: Request = std::mem::transmute::<usize, Request>(base + settings_hook::TITLE.request_at);
        request(manager, wrapper.0.as_ptr()) & 1 != 0
    };
    Ok((said.join(", "), changed))
}

/// The console's own presets (`MUD_TITLE_PRESET=dump`, off unless set; the
/// decompile plan's R0.11, chapter 11 P2, 2026-12-12). Read-only.
///
/// What the title does (1.0.2.1, image offsets):
///
/// - The manager's init (vtable slot +0x08, +0x5b563a0) loads its presets
///   file into a map at +0x2470 (count) / +0x2478 (buckets of 0x110 bytes,
///   16 entries each: the 32-bit key at +0x10 + 16i, the parsed node at
///   +0x18 + 16i).
/// - At first start +0x5b56bc0 fills the default settings wrapper from
///   preset 0xbeefbabe on Series X (0xdeadbeef on Series S) through slot
///   +0xe8 ([`FILL_AT`]: `fill(manager, key, wrapper)`, the parser loading
///   the preset's node into the wrapper as its structure, the wrapper's
///   vtable +8, says), and keeps the key at +0x6f0 of the wrapper.
/// - The wrapper owns one thing, a string at +0x668 (16 bytes; inline when
///   byte +0xf has its top bit, with the length in the low bits; else a
///   pointer at +0): the copy (+0x1d70750) copies it by value.
///
/// The dump: on the title's settings update ([`update_hook`], its own
/// thread), once the presets are loaded, five seconds after the update's
/// first call and with no change of settings waiting, the current wrapper
/// is copied twice, each copy's string made an empty inline one (so a load
/// into it never frees the live one's), each filled from one preset, and
/// every field of the table (`title_quality::KNOBS`) that the preset sets
/// otherwise than the live settings is logged by name, with the other bytes
/// of the collection that differ. The copies are never handed to the title
/// again (and kept: whatever the load made in them stays as made).
const FILL_SLOT: usize = 0xe8;
const FILL_AT: usize = 0x1d7_04f0;
const PRESET_COUNT: usize = 0x2470;
const WRAPPER_STRING: usize = 0x668;
const WRAPPER_PRESET: usize = 0x6f0;
/// The presets: Series X, Series S.
const PRESETS: [(u32, &str); 2] = [(0xbeef_babe, "Series X"), (0xdead_beef, "Series S")];

/// What `MUD_TITLE_PRESET` asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresetAsk {
    Off,
    /// `dump`: read-only.
    Dump,
    /// `seriesx` (2026-12-12): the dump, then the Series X preset's values
    /// asked of the title's own settings request where the live ones
    /// differ, and held there (`MUD_TITLE_QUALITY`'s levels follow them).
    SeriesX,
}

/// [`PresetAsk`] of the switch's value. Pure.
fn preset_ask_of(value: Option<&str>) -> PresetAsk {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("dump") => PresetAsk::Dump,
        Some("seriesx" | "xbx" | "series x") => PresetAsk::SeriesX,
        _ => PresetAsk::Off,
    }
}

fn preset_ask() -> PresetAsk {
    static ASKED: std::sync::OnceLock<PresetAsk> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let value = std::env::var("MUD_TITLE_PRESET").ok();
        let ask = preset_ask_of(value.as_deref());
        if ask == PresetAsk::Off && let Some(v) = value {
            tracing::warn!(value = %v, "MUD_TITLE_PRESET: `dump` or `seriesx` taken; nothing done");
        }
        ask
    })
}

fn preset_dump_asked() -> bool {
    preset_ask() != PresetAsk::Off
}

/// The update's look for the dump ([`preset_dump_point`]): when the update
/// was first seen, and whether the dump is done.
static PRESET_FIRST_MS: AtomicU64 = AtomicU64::new(0);
static PRESET_DONE: AtomicBool = AtomicBool::new(false);

/// On the title's settings update: the dump once it is due.
fn preset_dump_point(manager: *mut u8) {
    if !preset_dump_asked() || PRESET_DONE.load(Relaxed) || manager.is_null() {
        return;
    }
    let now = now_ms();
    let first = match PRESET_FIRST_MS.load(Relaxed) {
        0 => {
            PRESET_FIRST_MS.store(now, Relaxed);
            now
        }
        f => f,
    };
    // SAFETY: the manager the title's update runs with, on its thread.
    let (count, waiting) = unsafe {
        (
            manager.add(PRESET_COUNT).cast::<u32>().read_unaligned(),
            manager.add(settings_hook::APPLY_FLAG).read() != 0 || manager.add(settings_hook::DEFERRED_FLAG).read() != 0,
        )
    };
    if now < first + 5000 || count == 0 || waiting {
        return;
    }
    PRESET_DONE.store(true, Relaxed);
    let Some(base) = crate::runtime::main_image() else { return };
    let done = std::panic::catch_unwind(|| dump_presets(base, manager)).unwrap_or_else(|_| Err("a panic in our code".to_owned()));
    match done {
        Ok(lines) => {
            // SAFETY: as above.
            let live_preset = unsafe { manager.add(settings_hook::CURRENT + WRAPPER_PRESET).cast::<u32>().read_unaligned() };
            let mut series_x = Vec::new();
            for (name, key, loaded, differs, changes) in lines {
                tracing::warn!(
                    preset = name,
                    key = format_args!("{key:#x}"),
                    loaded,
                    live_settings_preset = format_args!("{live_preset:#x}"),
                    presets_loaded = count,
                    differs = %if differs.is_empty() { "nothing".to_owned() } else { differs.join(", ") },
                    "title preset: the console's own preset against the live settings, field by field (live -> preset; MUD_TITLE_PRESET=dump)"
                );
                if key == PRESETS[0].0 {
                    series_x = changes;
                }
            }
            if preset_ask() == PresetAsk::SeriesX {
                apply_preset(base, manager, &series_x);
            }
        }
        Err(why) => tracing::warn!(why, "title preset: not dumped (MUD_TITLE_PRESET=dump)"),
    }
}

/// `MUD_TITLE_PRESET=seriesx`: the Series X preset's values where the live
/// settings differ (`changes`), asked of the title's own settings request
/// (as the menu asks: a copy of the current settings with them, on the
/// title's settings thread; its update applies it right after and its
/// listeners remake what depends on them), and held there where
/// `MUD_TITLE_QUALITY` holds levels (the launcher's Medium and Low graphics
/// hold ten of them lower), so its apply does not put them back.
fn apply_preset(base: usize, manager: *mut u8, changes: &[(&'static str, u32)]) {
    if changes.is_empty() {
        tracing::warn!("title preset: the live settings are the Series X preset's already (MUD_TITLE_PRESET=seriesx)");
        return;
    }
    let done = std::panic::catch_unwind(|| request(base, manager, changes)).unwrap_or_else(|_| Err("a panic in our code".to_owned()));
    match done {
        Ok((what, changed)) => {
            let held: Vec<&str> =
                changes.iter().filter(|&&(name, value)| mudskipper_loader::title_quality::set_held(name, value)).map(|c| c.0).collect();
            if changed {
                *EXPECTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), changes.to_vec()));
            }
            tracing::warn!(
                asked = %what,
                taken = changed,
                held_over_mud_title_quality = %if held.is_empty() { "none (not holding)".to_owned() } else { held.join(", ") },
                "title preset: the Series X preset's values asked of the title's settings request, applied by its update next; \
                 read back by the settings probe (MUD_TITLE_PRESET=seriesx)"
            );
        }
        Err(why) => tracing::warn!(why, "title preset: the Series X preset's values not asked (MUD_TITLE_PRESET=seriesx)"),
    }
}

/// What [`dump_presets`] gives of each preset: its name, key, what the fill
/// answered, the differences said, and the table's fields it sets
/// otherwise (name, the preset's value).
type PresetFound = (&'static str, u32, u32, Vec<String>, Vec<(&'static str, u32)>);

/// Each preset filled into a copy of the current wrapper of `manager` and
/// compared ([`PresetFound`]).
fn dump_presets(base: usize, manager: *mut u8) -> Result<Vec<PresetFound>, String> {
    let vtable = peek(manager as usize, 8).ok_or("the manager cannot be read")? as usize;
    if vtable != base + settings_hook::VTABLE_AT || peek(vtable + FILL_SLOT, 8) != Some((base + FILL_AT) as u64) {
        return Err("the settings manager is not the one expected (its vtable or slot +0xe8)".to_owned());
    }
    type Fill = unsafe extern "system" fn(*mut u8, u64, *mut u8) -> u32;
    // SAFETY: the title's function its vtable holds (compared just now).
    let fill: Fill = unsafe { std::mem::transmute::<usize, Fill>(base + FILL_AT) };
    let mut out = Vec::new();
    for (key, name) in PRESETS {
        let copy = Box::leak(Box::new(Wrapper([0; settings_hook::WRAPPER_LEN.next_multiple_of(16)])));
        // SAFETY: the current wrapper, on the title's thread inside its own
        // settings update; our copy is as long. Its one owned member, the
        // string, is made an empty inline one in the copy (16 bytes inside
        // it). The fill is the title's own, as it runs it at first start:
        // the manager, a preset's key and a wrapper.
        let loaded = unsafe {
            std::ptr::copy_nonoverlapping(manager.add(settings_hook::CURRENT), copy.0.as_mut_ptr(), settings_hook::WRAPPER_LEN);
            empty_string(&mut copy.0[WRAPPER_STRING..WRAPPER_STRING + 16]);
            fill(manager, u64::from(key), copy.0.as_mut_ptr())
        };
        // SAFETY: as above: the live wrapper read on the title's thread.
        let live = unsafe { std::slice::from_raw_parts(manager.add(settings_hook::CURRENT), settings_hook::WRAPPER_LEN) };
        let preset = &copy.0[..settings_hook::WRAPPER_LEN];
        out.push((name, key, loaded, differences(live, preset), changed_fields(live, preset)));
    }
    Ok(out)
}

/// A field of the table as a wrapper holds it (its bits).
fn field_bits(w: &[u8], k: &mudskipper_loader::title_quality::Knob) -> Option<u32> {
    let o = settings_hook::COLLECTION + k.offset;
    let b = w.get(o..o + k.width())?;
    Some(if k.width() == 1 { u32::from(b[0]) } else { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) })
}

/// The fields of the table `preset` sets otherwise than `live`: name and
/// the preset's bits. Pure.
fn changed_fields(live: &[u8], preset: &[u8]) -> Vec<(&'static str, u32)> {
    KNOBS
        .iter()
        .filter_map(|k| {
            let (l, p) = (field_bits(live, k)?, field_bits(preset, k)?);
            (l != p).then_some((k.name, p))
        })
        .collect()
}

/// An SSO string's 16 bytes made the empty inline one.
fn empty_string(bytes: &mut [u8]) {
    bytes.fill(0);
    bytes[15] = 0x80;
}

/// The fields of the table that differ between two wrappers (`live ->
/// preset`, by name), then the collection's other bytes that differ (by
/// offset in the collection, at most 32 said).
fn differences(live: &[u8], preset: &[u8]) -> Vec<String> {
    let at = settings_hook::COLLECTION;
    let bits = |w: &[u8], k: &mudskipper_loader::title_quality::Knob| -> u32 {
        let o = at + k.offset;
        if k.width() == 1 { u32::from(w[o]) } else { u32::from_le_bytes([w[o], w[o + 1], w[o + 2], w[o + 3]]) }
    };
    let mut said: Vec<String> = KNOBS
        .iter()
        .filter(|k| at + k.offset + k.width() <= live.len().min(preset.len()))
        .filter(|k| bits(live, k) != bits(preset, k))
        .map(|k| format!("{} {} -> {}", k.name, k.text(bits(live, k)), k.text(bits(preset, k))))
        .collect();
    let known = |o: usize| KNOBS.iter().any(|k| (k.offset..k.offset + k.width()).contains(&o));
    let others: Vec<usize> = (at..live.len().min(preset.len()).min(WRAPPER_STRING))
        .filter(|&o| live[o] != preset[o] && !known(o - at))
        .map(|o| o - at)
        .collect();
    if !others.is_empty() {
        let shown: Vec<String> = others.iter().take(32).map(|o| format!("+{o:#x}")).collect();
        said.push(format!("{} other bytes of the collection ({})", others.len(), shown.join(" ")));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_compared_field_by_field() {
        let lod = KNOBS.iter().find(|k| k.name == "lodScale").unwrap();
        let mut live = vec![0u8; settings_hook::WRAPPER_LEN];
        let at = settings_hook::COLLECTION + lod.offset;
        live[at..at + 4].copy_from_slice(&1.0f32.to_bits().to_le_bytes());
        let mut preset = live.clone();
        assert!(differences(&live, &preset).is_empty());
        preset[at..at + 4].copy_from_slice(&0.75f32.to_bits().to_le_bytes());
        assert_eq!(differences(&live, &preset), vec!["lodScale 1 -> 0.75".to_owned()]);
        // A byte no field of the table covers.
        let spare = (0..0x200).find(|&o| !KNOBS.iter().any(|k| (k.offset..k.offset + k.width()).contains(&o))).unwrap();
        preset[settings_hook::COLLECTION + spare] ^= 1;
        let said = differences(&live, &preset);
        assert_eq!(said.len(), 2);
        assert_eq!(said[1], format!("1 other bytes of the collection (+{spare:#x})"));
    }

    #[test]
    fn the_preset_switch_is_read() {
        assert_eq!(preset_ask_of(None), PresetAsk::Off);
        assert_eq!(preset_ask_of(Some("dump")), PresetAsk::Dump);
        assert_eq!(preset_ask_of(Some(" SeriesX ")), PresetAsk::SeriesX);
        assert_eq!(preset_ask_of(Some("xbx")), PresetAsk::SeriesX);
        assert_eq!(preset_ask_of(Some("seriess")), PresetAsk::Off, "never a lower preset by this switch");
    }

    #[test]
    fn the_fields_a_preset_sets_otherwise_are_named_with_its_values() {
        let vol = KNOBS.iter().find(|k| k.name == "volumetricsQuality").unwrap();
        let lod = KNOBS.iter().find(|k| k.name == "lodScale").unwrap();
        let mut live = vec![0u8; settings_hook::WRAPPER_LEN];
        let at = |k: &mudskipper_loader::title_quality::Knob| settings_hook::COLLECTION + k.offset;
        live[at(vol)..at(vol) + 4].copy_from_slice(&1u32.to_le_bytes());
        live[at(lod)..at(lod) + 4].copy_from_slice(&1.0f32.to_bits().to_le_bytes());
        let mut preset = live.clone();
        assert!(changed_fields(&live, &preset).is_empty());
        preset[at(vol)..at(vol) + 4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(changed_fields(&live, &preset), vec![("volumetricsQuality", 4)]);
    }

    #[test]
    fn the_copys_string_is_an_empty_inline_one() {
        let mut s = [0xaau8; 16];
        empty_string(&mut s);
        assert_eq!(s[..15], [0; 15]);
        assert_eq!(s[15], 0x80);
    }

    /// The dump fills copies through the manager's slot +0xe8 with each
    /// preset's key and leaves the live wrapper as it was. On a fake image:
    /// a "fill" at its place that sets lodScale 0.75 for the Series X key.
    #[test]
    fn the_dump_fills_copies_through_the_titles_slot() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let lod = KNOBS.iter().find(|k| k.name == "lodScale").unwrap();
        let at = (settings_hook::COLLECTION + lod.offset) as u32;
        // cmp edx, 0beefbabeh ; jne +11 ; mov dword [r8+at], 0.75 ; mov eax, 1 ; ret
        let mut code = vec![0x81, 0xfa];
        code.extend(0xbeef_babeu32.to_le_bytes());
        code.extend([0x75, 0x0b, 0x41, 0xc7, 0x80]);
        code.extend(at.to_le_bytes());
        code.extend(0.75f32.to_bits().to_le_bytes());
        code.extend([0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3]);
        // SAFETY: memory of our own: reserved, the pages used committed,
        // written and run inside it.
        unsafe {
            let size = settings_hook::VTABLE_AT + 0x1000;
            let base = VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_READWRITE) as usize;
            assert_ne!(base, 0);
            let fill_page = (base + FILL_AT) & !0xfff;
            assert_ne!(VirtualAlloc(fill_page as *const _, 0x2000, MEM_COMMIT, PAGE_EXECUTE_READWRITE), std::ptr::null_mut());
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + FILL_AT) as *mut u8, code.len());
            let vtable = base + settings_hook::VTABLE_AT;
            assert_ne!(VirtualAlloc(vtable as *const _, 0x1000, MEM_COMMIT, PAGE_READWRITE), std::ptr::null_mut());
            ((vtable + FILL_SLOT) as *mut usize).write(base + FILL_AT);
            let mut manager = vec![0u8; 0x3000];
            let m = manager.as_mut_ptr();
            (m as *mut usize).write(vtable);
            let live = m.add(settings_hook::CURRENT);
            live.add(at as usize).cast::<f32>().write_unaligned(1.0);
            let said = dump_presets(base, m).unwrap();
            assert_eq!(said.len(), 2);
            assert_eq!((said[0].0, said[0].1, said[0].2), ("Series X", 0xbeef_babe, 1));
            assert_eq!(said[0].3, vec!["lodScale 1 -> 0.75".to_owned()]);
            assert_eq!((said[1].0, said[1].3.len()), ("Series S", 0));
            // The live wrapper as it was.
            assert_eq!(live.add(at as usize).cast::<f32>().read_unaligned(), 1.0);
            // Another vtable slot: refused, nothing called.
            ((vtable + FILL_SLOT) as *mut usize).write(base + FILL_AT + 1);
            assert!(dump_presets(base, m).is_err());
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }

    #[test]
    fn levels_are_described_by_name() {
        let levels: Vec<u32> = (0..KNOBS.len() as u32).collect();
        let line = describe(&levels);
        // Since 2026-12-07 (plan UI-6) the knobs are the shared field table's
        // 89, in offset order, floats and on/off bytes among them: each named
        // once, whatever comes first (was "ambientLightingQuality=0" first).
        for k in KNOBS {
            assert!(line.contains(&format!("{}=", k.name)), "{}", k.name);
        }
        assert_eq!(line.matches('=').count(), KNOBS.len());
    }

    /// The request goes to the title's function with the manager and a copy
    /// of the current settings holding the levels asked for, the current
    /// ones untouched; a manager of another vtable is refused. On a fake
    /// image: a "request" at the request's place that keeps what it got.
    #[test]
    fn the_request_gets_a_changed_copy() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let shadow = KNOBS.iter().find(|k| k.name == "directionalShadowQuality").unwrap().offset;
        let tiles = KNOBS.iter().find(|k| k.name == "localShadowQuality").unwrap().offset;
        let at = |o: usize| (settings_hook::COLLECTION + o) as u32;
        // mov eax, [rdx+shadow] ; mov [rcx+10h], eax ; mov eax, [rdx+tiles] ;
        // mov [rcx+14h], eax ; mov [rcx+18h], rdx ; mov byte [rcx+2488h], 1 ;
        // mov al, 1 ; ret (the flag as the real one sets it)
        let mut code = vec![0x8b, 0x82];
        code.extend(at(shadow).to_le_bytes());
        code.extend([0x89, 0x41, 0x10, 0x8b, 0x82]);
        code.extend(at(tiles).to_le_bytes());
        code.extend([0x89, 0x41, 0x14, 0x48, 0x89, 0x51, 0x18, 0xc6, 0x81, 0x88, 0x24, 0x00, 0x00, 0x01, 0xb0, 0x01, 0xc3]);
        // The apply of a requested change: mov dword [rcx+20h], 5ah ; ret.
        let apply = [0xc7, 0x41, 0x20, 0x5a, 0x00, 0x00, 0x00, 0xc3];
        // SAFETY: memory of our own: reserved, the pages used committed,
        // written and run inside it.
        unsafe {
            let size = settings_hook::VTABLE_AT + 0x1000;
            let base = VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_READWRITE) as usize;
            assert_ne!(base, 0);
            let request_page = (base + settings_hook::TITLE.request_at) & !0xfff;
            assert_ne!(VirtualAlloc(request_page as *const _, 0x3000, MEM_COMMIT, PAGE_EXECUTE_READWRITE), std::ptr::null_mut());
            std::ptr::copy_nonoverlapping(apply.as_ptr(), (base + settings_hook::APPLY_REQUESTED_AT) as *mut u8, apply.len());
            let vtable = base + settings_hook::VTABLE_AT;
            assert_ne!(VirtualAlloc(vtable as *const _, 0x1000, MEM_COMMIT, PAGE_READWRITE), std::ptr::null_mut());
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + settings_hook::TITLE.request_at) as *mut u8, code.len());
            ((vtable + settings_hook::REQUEST_SLOT) as *mut usize).write(base + settings_hook::TITLE.thunk_at);
            let mut manager = vec![0u8; 0x3000];
            let m = manager.as_mut_ptr();
            (m as *mut usize).write(vtable);
            let current = m.add(settings_hook::CURRENT + settings_hook::COLLECTION);
            current.add(shadow).cast::<u32>().write(0);
            current.add(tiles).cast::<u32>().write(2);
            let said = request(base, m, &[("directionalShadowQuality", 3), ("noSuchLevel", 1), ("localShadowQuality", 9)]).unwrap();
            assert_eq!(said, ("directionalShadowQuality 0 -> 3".to_owned(), true));
            // The copy had the new level and the old one where the value was
            // refused; the current settings are as they were.
            assert_eq!(m.add(0x10).cast::<u32>().read(), 3);
            assert_eq!(m.add(0x14).cast::<u32>().read(), 2);
            assert_ne!(m.add(0x18).cast::<usize>().read(), m as usize + settings_hook::CURRENT);
            assert_eq!(m.add(0x18).cast::<usize>().read() % 16, 0);
            assert_eq!(current.add(shadow).cast::<u32>().read(), 0);
            // Another object: refused, nothing called.
            m.add(0x10).cast::<u32>().write(0);
            (m as *mut usize).write(vtable + 8);
            assert!(request(base, m, &[("directionalShadowQuality", 3)]).is_err());
            assert_eq!(m.add(0x10).cast::<u32>().read(), 0);
            (m as *mut usize).write(vtable);
            // Taken by the update: the request sets the flag, the update
            // applies it after (not we).
            let flag = m.add(settings_hook::APPLY_FLAG);
            flag.write(0);
            take(base, m, &[("directionalShadowQuality", 2)], Path::Update);
            assert_eq!((flag.read(), m.add(0x20).cast::<u32>().read()), (1, 0));
            // Taken by the fallback: applied as the update would, the flag
            // cleared.
            flag.write(0);
            take(base, m, &[("directionalShadowQuality", 1)], Path::Fallback);
            assert_eq!(m.add(0x10).cast::<u32>().read(), 1);
            assert_eq!((flag.read(), m.add(0x20).cast::<u32>().read()), (0, 0x5a));
            // A change the request leaves for the deferred apply (no flag):
            // not applied by us.
            m.add(0x20).cast::<u32>().write(0);
            assert!(apply_requested(base, m).is_ok());
            assert_eq!(m.add(0x20).cast::<u32>().read(), 0);
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }
}
