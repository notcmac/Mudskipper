//! The copy boundary (lane idle2-copy, 2026-12-23; the idle-2 plan's lane 1):
//! where host submissions are put behind the copy queue, how soon the copy
//! queue finishes what they wait for, the copies back behind submissions,
//! and the AMD-only switches that may shorten the boundary after them.
//!
//! Measurements (no behaviour change):
//! - **Where** ([`Site`]): the host submissions put behind the copy queue
//!   and of them those it had not reached, by the call site of
//!   [`Host::behind_copies`] (the black box's `copy_wait_sites`, 942).
//! - **M0, how soon** ([`latency_on`]: with `CMAC_CARD_TIMES` or
//!   `CMAC_COPY_LATENCY`): each copy fence value is waited for on a thread of
//!   its own (`SetEventOnCompletion`); the time from the wait placed on the
//!   graphics queue to the copy queue's finish, in bins, the time from the
//!   fence's signal to the wait, and the bytes each signal covers
//!   (`copy_latency`, 941). The thread's wake-up is in the times (tens of
//!   µs), so a bin is an upper bound.
//! - **K1**: the copies back behind submissions a frame, texture and object,
//!   counts and bytes (`crate::copyback::take_window`; `copyback_bytes`, 943).
//! - **B-M3's reach**: lists closed with a clamped indirect budget, and of
//!   them those whose copy back was left out (`budget_quiet`, 944).
//! - **sc-barriers-13** (AMD only, with `CMAC_AMD_W0_COUNTERS`): each signal's
//!   bytes by class, signal to finish and the host queue's wait
//!   (`crate::amd_speed::submission::copy_signal`, 802-804). It shares M0's
//!   thread; off, a value is tracked only when M0 tracks it ([`tracked`]).
//!
//! Switches (AMD cards only: vendor 0x1002, [`Host::is_amd`]; off unless set;
//! on any other card they do nothing whatever their value):
//! - `CMAC_AMD_COPY_POLL` (Design A): before a submission's queue is put
//!   behind the copy queue, the submitting thread polls the copy fence for at
//!   most 250 µs ([`POLL_MOST_US`]); if it passes, the existing exact skip in
//!   [`Host::behind_copies`] puts no wait on the queue; if not, the wait goes
//!   on as before. Never waits longer, never in place of the queue's wait.
//!   Only where the card is the limit (a settle for the lists in the air
//!   within [`CARD_BOUND_MS`]) and the copy queue is not itself waiting for
//!   the graphics queue's tile mappings.
//! - `CMAC_AMD_COPYBACK_ORDER` (C4): the readback objects' copies first in
//!   the list of copies back, the textures' after them (`crate::copyback`).
//! - `CMAC_AMD_BUDGET_QUIET` (B-M3): no copy back of a clamped indirect
//!   budget's notes at a list's close ([`HostList::card_budget_out`]); the
//!   notes feed only debug lines.
//!
//! Not built: C3, gathering the copies back of several submissions into
//! fewer lists. A copy held past its submission lands later: the title reads
//! the readback objects 2 to 3 frames after their write with no fence and
//! takes the newest landed copy, so a copy landing up to a frame later hands
//! it an older value than today. That is not exact (`crate::copyback`).

use super::*;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Instant;

use crate::amd_speed::submission::copy_signal;

/// Where a host queue is put behind the copy queue ([`Host::behind_copies`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Site {
    /// `Host::submit`'s submission sent ahead, before its lists.
    Submit = 0,
    /// The card copies' sends and compare (`Host::card_before`).
    CardBefore = 1,
    /// Tile mappings of reserved buffers (`crate::sparse`).
    Tiles = 2,
    /// Tile unmaps (`Host::tiles_send`).
    TilesSend = 3,
    /// The present's copy.
    Present = 4,
    /// `Host::submit`'s submission waited for at once.
    Sync = 5,
    /// Any other caller (the uploads first in a call, the heap scatter: both off on AMD; tests).
    /// Counted with `Sync` in the black box.
    Other = 6,
}
const SITES: usize = 7;
const SITE_NAMES: [&str; SITES] = [
    "the title's submissions",
    "the card copies' compare",
    "tile mappings",
    "tile unmaps",
    "the present's copy",
    "submissions waited for at once",
    "others",
];

/// Since the last window: per [`Site`], the host submissions put behind
/// copies they were not behind yet, and of them those the copy queue had
/// not reached (a wait on the queue).
static PLACED: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
static WAITED: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];

/// [`Host::behind_copies`] at `site` put a queue behind copies it was not
/// behind yet; `waited`: a wait went on the queue (the copy queue had not
/// reached them).
pub(super) fn placed(site: Site, waited: bool) {
    PLACED[site as usize].fetch_add(1, Ordering::Relaxed);
    if waited {
        WAITED[site as usize].fetch_add(1, Ordering::Relaxed);
    }
}

// ----- The switches -----

/// The longest a poll may take, µs.
pub(crate) const POLL_MOST_US: u64 = 250;

/// `CMAC_AMD_COPY_POLL`'s budget in µs from its value: unset, empty, `0`,
/// `off`: 0 (off); `1`, `on`: [`POLL_MOST_US`]; a number of µs: that, at most
/// [`POLL_MOST_US`]; anything else: off. Pure.
pub(crate) fn poll_us_of(value: Option<&str>) -> u64 {
    let Some(v) = value.map(|v| v.trim().trim_matches('"').trim()) else { return 0 };
    match v.to_ascii_lowercase().as_str() {
        "" | "0" | "off" | "false" | "no" => 0,
        "1" | "on" | "true" | "yes" => POLL_MOST_US,
        n => n.parse::<u64>().map_or(0, |us| us.min(POLL_MOST_US)),
    }
}

/// `CMAC_AMD_COPY_POLL` read once ([`poll_us_of`]).
fn poll_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    *US.get_or_init(|| poll_us_of(std::env::var("CMAC_AMD_COPY_POLL").ok().as_deref()))
}

/// `CMAC_AMD_COPYBACK_ORDER`, read once.
fn copyback_order_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on("CMAC_AMD_COPYBACK_ORDER"))
}

/// `CMAC_AMD_BUDGET_QUIET`, read once.
fn budget_quiet_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on("CMAC_AMD_BUDGET_QUIET"))
}

/// Whether a switch asked for is on: on an AMD card only. Pure.
pub(crate) fn amd_only(asked: bool, amd: bool) -> bool {
    asked && amd
}

/// Whether the copies back record the readback objects' copies first
/// (`CMAC_AMD_COPYBACK_ORDER`, an AMD card).
pub(crate) fn copyback_order(host: &Host) -> bool {
    amd_only(copyback_order_asked(), host.is_amd())
}

/// The poll's budget in µs on this card (0: off).
fn poll_budget(host: &Host) -> u64 {
    if host.is_amd() { poll_us() } else { 0 }
}

/// The log's line of the lane's switches once, at the first window.
fn say_switches(host: &Host) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if SAID.swap(true, Ordering::Relaxed) {
        return;
    }
    let amd = host.is_amd();
    let asked = [poll_us() > 0, copyback_order_asked(), budget_quiet_asked()];
    if asked.iter().any(|&a| a) {
        tracing::info!(
            amd,
            poll_us = if amd { poll_us() } else { 0 },
            copyback_order = amd_only(asked[1], amd),
            budget_quiet = amd_only(asked[2], amd),
            "copy boundary switches (CMAC_AMD_COPY_POLL, CMAC_AMD_COPYBACK_ORDER, CMAC_AMD_BUDGET_QUIET; AMD cards only)"
        );
    }
}

// ----- B-M3: the budget's copy back at a list's close -----

/// Since the last window: lists closed with a clamped indirect budget, and
/// of them those whose copy back was left out.
static BUDGET: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether the budget's copy back may be left out, by its conditions: the
/// switch on an AMD card, no diagnostics build (whose check reads the
/// words), and the host's debug lines (which print them) off. A recording
/// that goes on in the same native list (`CMAC_CARRIERS`) takes the buffer
/// from unordered access (`HostList::zero_card_budget`); the close of the
/// first one cannot know whether one will. Pure.
pub(crate) fn budget_quiet_for(asked: bool, amd: bool, diagnostics: bool, debug: bool) -> bool {
    asked && amd && !diagnostics && !debug
}

/// The state the card's copy of the budget is in when a recording zeroes it:
/// common at the start of a native list, unordered access where a recording
/// before it in the list left it there (`unordered`). Pure.
pub(crate) fn budget_before_zeroing(unordered: bool) -> D3D12_RESOURCE_STATES {
    if unordered { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_COMMON }
}

/// At the close of a list whose recording charged the card's copy of the
/// budget: whether its copy back is left out (`CMAC_AMD_BUDGET_QUIET`),
/// counted.
pub(super) fn budget_quiet() -> bool {
    let quiet = budget_quiet_for(
        budget_quiet_asked(),
        host_if_initialized().is_some_and(Host::is_amd),
        cfg!(feature = "diagnostics"),
        tracing::enabled!(target: "cmac_gpu::host", tracing::Level::DEBUG),
    );
    BUDGET[0].fetch_add(1, Ordering::Relaxed);
    if quiet {
        BUDGET[1].fetch_add(1, Ordering::Relaxed);
    }
    quiet
}

// ----- Design A: the bounded poll -----

/// A settle for the lists in the air (`WHY_MOST`) within this many ms says
/// the card is the limit: the submitting thread waits for the card anyway.
pub(crate) const CARD_BOUND_MS: u64 = 100;

/// When the last settle for the lists in the air ended ([`now_ms`]; 0: none).
static MOST_SETTLED_MS: AtomicU64 = AtomicU64::new(0);

/// A settle for the lists in the air ended (`relay_wait` with `WHY_MOST`).
pub(super) fn most_settled() {
    MOST_SETTLED_MS.store(now_ms().max(1), Ordering::Relaxed);
}

/// Whether the card is the limit at `now` (ms) by the last settle at `last`
/// (0: none). Pure.
pub(crate) fn card_bound(last: u64, now: u64) -> bool {
    last != 0 && now.saturating_sub(last) <= CARD_BOUND_MS
}

/// Since the last window: polls that saw the fence pass, those that ran out
/// of budget, those a guard left out (the card not the limit, or the copy
/// queue behind the graphics queue's tile mappings), and the µs spun.
static POLL: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const POLL_HIT: usize = 0;
const POLL_MISS: usize = 1;
const POLL_GUARDED: usize = 2;
const POLL_US: usize = 3;

impl Host {
    /// `CMAC_AMD_COPY_POLL` (Design A, AMD only): before host queue `queue`
    /// is put behind the copy queue ([`Host::behind_copies`], which the
    /// caller calls next), the copy fence is signalled behind what was sent
    /// and polled for at most the switch's budget. Nothing when the queue is
    /// behind those copies already, the fence has passed, the card is not the
    /// limit ([`card_bound`]), or the copy queue waits for the graphics
    /// queue's tile mappings that have not run (the fence then cannot pass
    /// before the graphics queue moves). Called under the submission lock and
    /// no other, as `behind_copies` is.
    pub(super) fn copies_settle_briefly(&self, queue: usize) {
        let budget = poll_budget(self);
        if budget == 0 {
            return;
        }
        self.signal_copies();
        let value = self.copy_sent.load(Ordering::Acquire);
        if value <= self.copy_waited.lock().unwrap_or_else(|e| e.into_inner())[queue] {
            return;
        }
        // SAFETY: plain queries of our fences.
        if unsafe { self.copy_fence.GetCompletedValue() } >= value {
            return;
        }
        // SAFETY: a plain query of our fence.
        let tiles_pending = self.tiles_waited.load(Ordering::Relaxed) > unsafe { self.tiles_fence.GetCompletedValue() };
        if tiles_pending || !card_bound(MOST_SETTLED_MS.load(Ordering::Relaxed), now_ms()) {
            POLL[POLL_GUARDED].fetch_add(1, Ordering::Relaxed);
            return;
        }
        let start = Instant::now();
        let hit = loop {
            // SAFETY: a plain query.
            if unsafe { self.copy_fence.GetCompletedValue() } >= value {
                break true;
            }
            if start.elapsed().as_micros() as u64 >= budget {
                break false;
            }
            std::hint::spin_loop();
        };
        POLL[if hit { POLL_HIT } else { POLL_MISS }].fetch_add(1, Ordering::Relaxed);
        POLL[POLL_US].fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

// ----- M0: how soon the copy queue finishes -----

/// Whether M0 runs: with `CMAC_CARD_TIMES` or `CMAC_COPY_LATENCY` (a
/// measurement, any card). Read once.
pub(crate) fn latency_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::cardzones::times() || cmac_core::switch::on("CMAC_COPY_LATENCY"))
}

/// A copy fence value signalled and not yet seen finished: when it was
/// signalled, and when a wait for it was put on a host queue (`None`: none
/// yet).
struct Pending {
    value: u64,
    signalled: Instant,
    waited: Option<Instant>,
    /// The bytes by `CopyClass` the signal covers (sc-barriers-13, [`copy_signal`]; zeros while
    /// it is off).
    classes: [u64; copy_signal::CLASSES],
}

/// Whether a copy fence value is tracked to its finish: for M0 (`latency`), or for sc-barriers-13's
/// counter (`counter`: [`copy_signal::on`], an AMD card with `CMAC_AMD_W0_COUNTERS` only). With
/// the counter off this is M0's own test, as before. Pure.
pub(crate) fn tracked(latency: bool, counter: bool) -> bool {
    latency || counter
}

static PENDING: Mutex<VecDeque<Pending>> = Mutex::new(VecDeque::new());
static PENDING_MOVED: Condvar = Condvar::new();
/// Bytes sent to the copy queue since its fence was last signalled.
static SEND_BYTES: AtomicU64 = AtomicU64::new(0);

/// The bins of the time from the wait to the copy queue's finish, µs.
pub(crate) const BINS_US: [u64; 4] = [100, 250, 500, 1000];

/// Since the last window: finishes by [`BINS_US`] (and 1 ms or more) after a
/// wait; values reached when the wait would have gone on (no wait); values
/// not seen finished within a second; the µs from signal to wait summed and
/// counted; the signals and their bytes, the largest.
struct Latency {
    after_wait: [u64; BINS_US.len() + 1],
    reached: u64,
    lost: u64,
    lead_us: u64,
    leads: u64,
    signals: u64,
    bytes: u64,
    largest: u64,
    /// µs from signal to finish, all values (for the p90).
    done_us: Vec<u32>,
}

static LATENCY: Mutex<Latency> = Mutex::new(Latency {
    after_wait: [0; BINS_US.len() + 1],
    reached: 0,
    lost: 0,
    lead_us: 0,
    leads: 0,
    signals: 0,
    bytes: 0,
    largest: 0,
    done_us: Vec::new(),
});

/// The bin of a finish `us` after the wait ([`BINS_US`], then 1 ms or more). Pure.
pub(crate) fn bin_of(us: u64) -> usize {
    BINS_US.iter().position(|&b| us < b).unwrap_or(BINS_US.len())
}

/// Copies of `counts` (per `CopyClass`, copies and bytes) went to the copy
/// queue: their bytes count toward the next signal.
pub(super) fn sent(counts: &[u64]) {
    let bytes: u64 = counts.iter().skip(1).step_by(2).sum();
    if bytes != 0 {
        SEND_BYTES.fetch_add(bytes, Ordering::Relaxed);
    }
    copy_signal::add_sent(counts);
}

/// The copy fence was signalled at `value` ([`Host::signal_copies`]).
pub(super) fn signalled(value: u64) {
    // (p14-a1 counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
    crate::amd_speed::submission::syncs::copy_signalled(value);
    let bytes = SEND_BYTES.swap(0, Ordering::Relaxed);
    let classes = copy_signal::take_classes();
    let latency = latency_on();
    if !tracked(latency, copy_signal::on()) {
        return;
    }
    waiter();
    if latency {
        let mut l = LATENCY.lock().unwrap_or_else(|e| e.into_inner());
        l.signals += 1;
        l.bytes += bytes;
        l.largest = l.largest.max(bytes);
    }
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    // (Bounded: a lost card finishes nothing.)
    if pending.len() < 4096 {
        pending.push_back(Pending { value, signalled: Instant::now(), waited: None, classes });
    }
    drop(pending);
    PENDING_MOVED.notify_one();
}

/// [`Host::behind_copies`] put a queue behind `value`: `waited`, a wait went
/// on the queue; else the fence had passed (no wait).
pub(super) fn behind(value: u64, waited: bool) {
    let latency = latency_on();
    if !tracked(latency, copy_signal::on()) {
        return;
    }
    if !waited {
        if latency {
            LATENCY.lock().unwrap_or_else(|e| e.into_inner()).reached += 1;
        }
        return;
    }
    let now = Instant::now();
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let lead = match pending.iter_mut().find(|p| p.value == value) {
        Some(p) => {
            p.waited.get_or_insert(now);
            Some(now.saturating_duration_since(p.signalled).as_micros() as u64)
        }
        None => None,
    };
    drop(pending);
    if !latency {
        return;
    }
    let mut l = LATENCY.lock().unwrap_or_else(|e| e.into_inner());
    match lead {
        Some(us) => {
            l.lead_us += us;
            l.leads += 1;
        }
        // Seen finished between the check and here: done at the wait.
        None => l.after_wait[0] += 1,
    }
}

/// The thread that waits for each signalled value, started at the first.
fn waiter() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("cmac copy latency".into()).spawn(|| {
            // SAFETY: an auto-reset event of our own, never closed (the thread lives as long as the process).
            let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else { return };
            loop {
                let value = {
                    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                    while pending.is_empty() {
                        pending = PENDING_MOVED.wait(pending).unwrap_or_else(|e| e.into_inner());
                    }
                    pending[0].value
                };
                let Some(host) = host_if_initialized() else {
                    PENDING.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                    continue;
                };
                // SAFETY: our fence and event.
                let done = unsafe { host.copy_fence.SetEventOnCompletion(value, event) }.is_ok()
                    && unsafe { WaitForSingleObject(event, 1000) } == windows::Win32::Foundation::WAIT_OBJECT_0;
                let now = Instant::now();
                let Some(p) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).pop_front() else { continue };
                // (p14-a1 counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
                crate::amd_speed::submission::syncs::copy_done(p.value, done);
                if copy_signal::on() {
                    let us = |from: Instant| now.saturating_duration_since(from).as_micros() as u64;
                    let signal = copy_signal::Signal {
                        classes: p.classes,
                        sent_to_ended_us: us(p.signalled),
                        wait_us: p.waited.map(us),
                        value: p.value,
                    };
                    copy_signal::ended(signal, done);
                }
                if !latency_on() {
                    continue;
                }
                let mut l = LATENCY.lock().unwrap_or_else(|e| e.into_inner());
                if !done {
                    l.lost += 1;
                    continue;
                }
                if l.done_us.len() < 8192 {
                    l.done_us.push(now.saturating_duration_since(p.signalled).as_micros().min(u128::from(u32::MAX)) as u32);
                }
                if let Some(w) = p.waited {
                    l.after_wait[bin_of(now.saturating_duration_since(w).as_micros() as u64)] += 1;
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("copy latency: no thread of its own ({e}); not measured");
        }
    });
}

/// Host submissions signalled on the graphics queue that its fence has not reached yet (0: the card
/// has nothing of ours left to run); `None` before the host is made. For p14-a1's pacer-hold counter
/// (`crate::amd_speed::submission::syncs::pacer_held`), read only while it counts.
pub(crate) fn graphics_backlog() -> Option<u64> {
    let host = host_if_initialized()?;
    let queue = crate::queues::GRAPHICS;
    let sent = host.signalled[queue].load(Ordering::Acquire);
    Some(sent.saturating_sub(host.completed_fence(queue)))
}

/// The `p`-th fraction (0..=1) of `us`, sorted in place; 0 when empty. Pure.
pub(crate) fn quantile(us: &mut [u32], p: f64) -> u64 {
    if us.is_empty() {
        return 0;
    }
    us.sort_unstable();
    let i = ((us.len() - 1) as f64 * p).round() as usize;
    u64::from(us[i.min(us.len() - 1)])
}

// ----- The hitch line's hook (lane 4) -----

/// The two places of a submission that took the most µs since the last
/// present (`crate::submitzones`, lane 4's sub-timers): called at every
/// present on an AMD card, said in the hitch line. Lane 4 sets it.
pub(crate) type HitchPlaces = fn() -> [(&'static str, u64); 2];
static HITCH_PLACES: OnceLock<HitchPlaces> = OnceLock::new();

/// Lane 4's sub-timers: `places` from here on (the first set wins).
#[allow(dead_code)]
pub(crate) fn set_hitch_places(places: HitchPlaces) {
    let _ = HITCH_PLACES.set(places);
}

/// At a present (the hitch line): the frame's two heaviest places of a
/// submission, on an AMD card with lane 4's hook set; `None` otherwise (the
/// line is as it was).
pub(super) fn hitch_places() -> Option<[(&'static str, u64); 2]> {
    let places = HITCH_PLACES.get()?;
    host_if_initialized().is_some_and(Host::is_amd).then(places)
}

/// [`hitch_places`] for the line: `"place 1.2 ms, place 0.4 ms"`. Pure.
pub(crate) fn hitch_places_said(places: [(&'static str, u64); 2]) -> String {
    places
        .iter()
        .filter(|(name, us)| !name.is_empty() && *us > 0)
        .map(|(name, us)| format!("{name} {:.1} ms", *us as f64 / 1e3))
        .collect::<Vec<_>>()
        .join(", ")
}

// ----- The window -----

/// The black box's `aux` for the lane's events: the window's frames (low 12
/// bits) and the switches on (bits 12-14) on an AMD card (bit 15). Pure.
pub(crate) fn aux_of(frames: f64, order: bool, poll: bool, quiet: bool, amd: bool) -> u16 {
    (frames.round().clamp(0.0, 4095.0) as u16)
        | u16::from(order) << 12
        | u16::from(poll) << 13
        | u16::from(quiet) << 14
        | u16::from(amd) << 15
}

/// ×10 a frame of `v`, saturated to a `pack_u16x4` lane. Pure.
fn x10(v: u64, frames: f64) -> u64 {
    mudskipper_blackbox::payload::sat16((v as f64 * 10.0 / frames.max(1.0)).round() as u64)
}

/// The `copy_wait_sites` payload (942) from the window's counts. Pure.
pub(crate) fn sites_payload(placed: [u64; SITES], waited: [u64; SITES], poll: [u64; 4], frames: f64) -> [u64; 4] {
    use mudskipper_blackbox::payload::{pack_u16x4, sat16};
    let x = |v: u64| x10(v, frames);
    [
        pack_u16x4(x(placed[0]), x(placed[1]), x(placed[2]), x(placed[3])),
        pack_u16x4(x(placed[4]), x(placed[5] + placed[6]), x(poll[POLL_HIT]), x(poll[POLL_MISS])),
        pack_u16x4(x(waited[0]), x(waited[1]), x(waited[2]), x(waited[3])),
        pack_u16x4(
            x(waited[4]),
            x(waited[5] + waited[6]),
            x(poll[POLL_GUARDED]),
            sat16((poll[POLL_US] as f64 / frames.max(1.0)).round() as u64),
        ),
    ]
}

/// The window's M0 numbers, taken: bins after a wait (and 1 ms or more),
/// reached, lost, mean lead µs, p90 µs signal to done, mean KB a signal,
/// largest KB.
struct LatencyWindow {
    after_wait: [u64; BINS_US.len() + 1],
    reached: u64,
    lost: u64,
    lead_mean_us: u64,
    done_p90_us: u64,
    send_kb: u64,
    largest_kb: u64,
}

fn take_latency() -> LatencyWindow {
    let mut l = LATENCY.lock().unwrap_or_else(|e| e.into_inner());
    let mut done = std::mem::take(&mut l.done_us);
    let w = LatencyWindow {
        after_wait: std::mem::take(&mut l.after_wait),
        reached: std::mem::take(&mut l.reached),
        lost: std::mem::take(&mut l.lost),
        lead_mean_us: l.lead_us / l.leads.max(1),
        done_p90_us: quantile(&mut done, 0.9),
        send_kb: l.bytes / l.signals.max(1) / 1024,
        largest_kb: l.largest / 1024,
    };
    (l.lead_us, l.leads, l.signals, l.bytes, l.largest) = (0, 0, 0, 0, 0);
    // (The buffer's room kept for the next window.)
    done.clear();
    l.done_us = done;
    w
}

/// The `copy_latency` payload (941). Pure.
fn latency_payload(w: &LatencyWindow, frames: f64) -> [u64; 4] {
    use mudskipper_blackbox::payload::{pack_u16x4, pack_u32x2};
    let x = |v: u64| x10(v, frames);
    let a = &w.after_wait;
    [
        pack_u16x4(x(a[0]), x(a[1]), x(a[2]), x(a[3])),
        pack_u16x4(x(a[4]), x(w.reached), x(w.lost), 0),
        pack_u32x2(w.lead_mean_us, w.done_p90_us),
        pack_u32x2(w.send_kb, w.largest_kb),
    ]
}

/// Every window, with the copy queue's line ([`copy_line`]): the lane's
/// counts to the black box (941-944) and to the log (info with
/// `CMAC_CARD_TIMES`, debug otherwise), taken.
pub(super) fn window(frames: f64) {
    // (sc-barriers-13's counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
    copy_signal::window(frames);
    // (p11-s1's counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
    crate::amd_speed::submission::submit_splits::window(frames);
    // (p07-s1's counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
    crate::amd_speed::submission::pipe_stats::window(frames);
    // (p14-a1's counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
    crate::amd_speed::submission::syncs::window(frames);
    // (sc-barriers-04: AMD with `CMAC_AMD_W0_COUNTERS` or `CMAC_AMD_UPLOAD_MARK_SCOPED` only, else nothing.)
    crate::amd_speed::submission::upload_mark::window(frames);
    let placed: [u64; SITES] = std::array::from_fn(|i| PLACED[i].swap(0, Ordering::Relaxed));
    let waited: [u64; SITES] = std::array::from_fn(|i| WAITED[i].swap(0, Ordering::Relaxed));
    let poll: [u64; 4] = std::array::from_fn(|i| POLL[i].swap(0, Ordering::Relaxed));
    let budget: [u64; 2] = std::array::from_fn(|i| BUDGET[i].swap(0, Ordering::Relaxed));
    let backs = crate::copyback::take_window();
    let latency = latency_on().then(take_latency);
    let Some(host) = host_if_initialized() else { return };
    if frames <= 0.0 {
        return;
    }
    say_switches(host);
    let amd = host.is_amd();
    let aux = aux_of(
        frames,
        copyback_order(host),
        poll_budget(host) > 0,
        amd_only(budget_quiet_asked(), amd),
        amd,
    );
    if mudskipper_blackbox::running() {
        use mudskipper_blackbox::payload::pack_u32x2;
        use mudskipper_blackbox::{EventKind, StrId, event_with};
        if placed.iter().any(|&v| v != 0) || poll.iter().any(|&v| v != 0) {
            event_with(EventKind::CopyWaitSites, aux, StrId::NONE, sites_payload(placed, waited, poll, frames));
        }
        if let Some(w) = &latency {
            event_with(EventKind::CopyLatency, aux, StrId::NONE, latency_payload(w, frames));
        }
        if backs.iter().any(|&v| v != 0) {
            let per = |v: u64| (v as f64 / frames).round() as u64;
            let p = [
                pack_u32x2(x10(backs[0], frames), x10(backs[1], frames)),
                per(backs[2]),
                pack_u32x2(x10(backs[3], frames), x10(backs[4], frames)),
                per(backs[5]),
            ];
            event_with(EventKind::CopybackBytes, aux, StrId::NONE, p);
        }
        if budget[0] != 0 {
            let p = [x10(budget[0], frames), x10(budget[1], frames), frames.round() as u64, 0];
            event_with(EventKind::BudgetQuiet, aux, StrId::NONE, p);
        }
    }
    let n = |v: u64| v as f64 / frames;
    let sites: Vec<String> = (0..SITES)
        .filter(|&i| placed[i] != 0)
        .map(|i| format!("{} {:.1} ({:.1} not reached)", SITE_NAMES[i], n(placed[i]), n(waited[i])))
        .collect();
    let latency_said = latency.as_ref().map_or_else(String::new, |w| {
        let a = &w.after_wait;
        format!(
            "; the copy queue done after the wait (M0, upper bounds): under 100 µs {:.1}, 250 {:.1}, 500 {:.1}, 1 ms {:.1}, \
             later {:.1}, reached with no wait {:.1}, not seen in 1 s {:.1}; signal to wait {} µs on average, signal to done \
             {} µs at the 90th; {} KB a signal, {} KB the largest",
            n(a[0]),
            n(a[1]),
            n(a[2]),
            n(a[3]),
            n(a[4]),
            n(w.reached),
            n(w.lost),
            w.lead_mean_us,
            w.done_p90_us,
            w.send_kb,
            w.largest_kb
        )
    });
    macro_rules! say {
        ($($t:tt)*) => {
            if crate::cardzones::times() { tracing::info!($($t)*) } else { tracing::debug!($($t)*) }
        };
    }
    say!(
        "the copy boundary per frame: put behind the copy queue by where: {}; CMAC_AMD_COPY_POLL hits {:.2}, misses {:.2}, \
         left out by a guard {:.2}, {:.0} µs spun; copies back: {:.1} lists, {:.1} texture copies ({:.1} KB), {:.1} object \
         copies in {:.1} ranges ({:.1} KB); lists closed with a clamped budget {:.2}, their copy back left out {:.2}{latency_said}",
        if sites.is_empty() { "none".to_owned() } else { sites.join(", ") },
        n(poll[POLL_HIT]),
        n(poll[POLL_MISS]),
        n(poll[POLL_GUARDED]),
        n(poll[POLL_US]),
        n(backs[0]),
        n(backs[1]),
        n(backs[2]) / 1024.0,
        n(backs[3]),
        n(backs[4]),
        n(backs[5]) / 1024.0,
        n(budget[0]),
        n(budget[1]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::payload::{unpack_u16x4, unpack_u32x2};

    #[test]
    fn the_poll_switch_reads_a_bounded_budget() {
        assert_eq!(poll_us_of(None), 0);
        for off in ["", "0", "off", " no ", "\"0\"", "junk"] {
            assert_eq!(poll_us_of(Some(off)), 0, "{off:?}");
        }
        for on in ["1", "on", "TRUE", " yes "] {
            assert_eq!(poll_us_of(Some(on)), POLL_MOST_US, "{on:?}");
        }
        assert_eq!(poll_us_of(Some("120")), 120);
        // Never more than the bound: the poll can never wait unbounded.
        assert_eq!(poll_us_of(Some("5000")), POLL_MOST_US);
    }

    #[test]
    fn switches_are_amd_only() {
        assert!(amd_only(true, true));
        assert!(!amd_only(true, false) && !amd_only(false, true));
        // B-M3: every condition must hold.
        assert!(budget_quiet_for(true, true, false, false));
        assert!(!budget_quiet_for(true, false, false, false), "not on NVIDIA");
        assert!(!budget_quiet_for(true, true, true, false), "diagnostics read the words");
        assert!(!budget_quiet_for(true, true, false, true), "debug lines print them");
        assert!(!budget_quiet_for(false, true, false, false));
        // A carried recording after a quiet close takes the budget from unordered access; the
        // first recording of a native list, and every one with the switch off, from common.
        assert_eq!(budget_before_zeroing(false), D3D12_RESOURCE_STATE_COMMON);
        assert_eq!(budget_before_zeroing(true), D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    }

    #[test]
    fn the_card_is_the_limit_only_after_a_recent_settle() {
        assert!(!card_bound(0, 5_000));
        assert!(card_bound(4_950, 5_000));
        assert!(card_bound(4_900, 5_000));
        assert!(!card_bound(4_899, 5_000));
    }

    #[test]
    fn finishes_fall_in_their_bins() {
        assert_eq!(bin_of(0), 0);
        assert_eq!(bin_of(99), 0);
        assert_eq!(bin_of(100), 1);
        assert_eq!(bin_of(249), 1);
        assert_eq!(bin_of(499), 2);
        assert_eq!(bin_of(999), 3);
        assert_eq!(bin_of(1000), 4);
        assert_eq!(bin_of(u64::MAX), 4);
    }

    #[test]
    fn the_quantile_of_a_window() {
        assert_eq!(quantile(&mut [], 0.9), 0);
        let mut v: Vec<u32> = (1..=10).rev().collect();
        assert_eq!(quantile(&mut v, 0.9), 9);
        assert_eq!(quantile(&mut v, 0.0), 1);
        assert_eq!(quantile(&mut v, 1.0), 10);
    }

    #[test]
    fn the_aux_carries_frames_and_switches() {
        assert_eq!(aux_of(300.4, false, false, false, false), 300);
        assert_eq!(aux_of(9_000.0, false, false, false, false), 4095);
        let a = aux_of(250.0, true, false, true, true);
        assert_eq!(a & 0x0fff, 250);
        assert_eq!(a >> 12, 0b1101);
    }

    #[test]
    fn the_sites_payload_is_tenths_a_frame() {
        // 100 frames: 790 title submissions (750 not reached), 30 card compares, 5 tile mappings;
        // 100 present copies; 600 hits, 150 misses, 20 guarded, 9000 µs spun.
        let placed = [790, 30, 5, 0, 100, 0, 0];
        let waited = [750, 30, 5, 0, 100, 0, 0];
        let p = sites_payload(placed, waited, [600, 150, 20, 9000], 100.0);
        assert_eq!(unpack_u16x4(p[0]), [79, 3, 1, 0]);
        assert_eq!(unpack_u16x4(p[1]), [10, 0, 60, 15]);
        assert_eq!(unpack_u16x4(p[2]), [75, 3, 1, 0]);
        assert_eq!(unpack_u16x4(p[3]), [10, 0, 2, 90]);
    }

    #[test]
    fn the_latency_payload_packs_bins_and_leads() {
        let w = LatencyWindow {
            after_wait: [400, 200, 100, 50, 30],
            reached: 10,
            lost: 0,
            lead_mean_us: 180,
            done_p90_us: 720,
            send_kb: 8800,
            largest_kb: 25_000,
        };
        let p = latency_payload(&w, 100.0);
        assert_eq!(unpack_u16x4(p[0]), [40, 20, 10, 5]);
        assert_eq!(unpack_u16x4(p[1]), [3, 1, 0, 0]);
        assert_eq!(unpack_u32x2(p[2]), [180, 720]);
        assert_eq!(unpack_u32x2(p[3]), [8800, 25_000]);
    }

    /// sc-barriers-13: with its counter off (any card but AMD, or the switch unset) a value is
    /// tracked exactly when M0 tracks it, as before; on, it is tracked for the counter too.
    #[test]
    fn the_counter_off_tracks_as_before() {
        for latency in [false, true] {
            assert_eq!(tracked(latency, false), latency);
            assert!(tracked(latency, true));
        }
        crate::amd_speed::test_card(false, || {
            assert!(!copy_signal::on());
            assert_eq!(tracked(latency_on(), copy_signal::on()), latency_on());
        });
    }

    #[test]
    fn the_hitch_places_are_said_by_name() {
        assert_eq!(hitch_places_said([("steps", 41_200), ("card_before", 3_400)]), "steps 41.2 ms, card_before 3.4 ms");
        assert_eq!(hitch_places_said([("steps", 1_000), ("", 0)]), "steps 1.0 ms");
    }
}
