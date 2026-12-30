//! The queue start probe, M0 (interfaces §1.5, L04): how soon a HIGH-priority queue starts work that waits
//! for the end of the title's G-buffer (phase 82) while the title fills the card.
//!
//! `CMAC_AMD_MUDVISION_PROBE=present|compute` (off by default; AMD only, as every Mud-Vision switch).
//! `compute` runs with or without the master (its own queue: nothing of the title's or GDFG's waits on it).
//! `present` runs only under the master: its GPU wait for N+1's G-buffer end sits on the present queue, so
//! every present sent after it (GDFG's pictures of N, which have nothing to do with N+1) would wait too,
//! skewing the pacing it measures (review 2026-12-29). Under the master the slides wait on that same value
//! anyway. Without the master `present` is not run: said once (log and event 1004 with a note); measure-only
//! flights use `compute`. At each frame's G-buffer end the host hands [`at_gbuf_end`] the group's
//! sent fence value; the probe queue `Wait`s on it on the card and runs a tiny 4K-sized copy (compute: a
//! buffer copy on [`super::queue`]'s queue; present: `PresentQueue::probe`) bracketed by two timestamps.
//!
//! The start delay is the probe's first timestamp less the graphics queue's GbufEnd stamp of the same
//! frame, both on the processor's clock (`GetClockCalibration`); the stamps lane hands the latter to
//! [`gbuf_end_seen`]. Every 5 s event 1004 `mudvision_probe` (aux 1 present, 2 compute; start_p50_us,
//! start_p99_us, run_us (p50), frames).
//!
//! [`at_gbuf_end`] runs under the host's submission lock: it only hands the job to the probe's own thread,
//! which sends and reads everything, so no lock of the present queue is ever taken under that one.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::events;
use super::frame::Sent;
use super::switches::ProbeOn;

/// Probes that may be on the card at once.
const SLOTS: u32 = 8;
/// The copy: a 3840×2160 RGBA8 picture's bytes.
const COPY_BYTES: u64 = 3840 * 2160 * 4;
/// The event's window.
const WINDOW: Duration = Duration::from_secs(5);
/// How often the probe queue's clock is set beside the processor's again.
const CALIBRATE_EVERY: Duration = Duration::from_millis(500);
/// A probe not read back by then is let go (counted lost).
const STALE: Duration = Duration::from_secs(2);
/// A finished probe waits at most this long for its frame's GbufEnd stamp.
const REFERENCE_WAIT: Duration = Duration::from_millis(500);
/// A GbufEnd stamp further back than this is not the probe's frame.
const MOST_DELAY_US: i64 = 50_000;
/// Clock pairing error allowed: a stamp this far after the probe's start still counts (delay 0).
const PAIRING_US: i64 = 200;
/// GbufEnd stamps kept.
const REFERENCES: usize = 32;

/// A queue's clock beside the processor's (`GetClockCalibration`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Clocks {
    pub card: u64,
    pub counter: i64,
    pub card_hz: u64,
    pub counter_hz: i64,
}

/// `ticks` of the queue's clock on the processor's (QPC). Pure.
pub(crate) fn to_counter(ticks: u64, c: Clocks) -> i64 {
    let d = i128::from(ticks) - i128::from(c.card);
    let scaled = d * i128::from(c.counter_hz) / i128::from(c.card_hz.max(1));
    (i128::from(c.counter) + scaled).clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// Microseconds of `d` ticks at `hz`. Pure.
fn us(d: i64, hz: i64) -> i64 {
    (i128::from(d) * 1_000_000 / i128::from(hz.max(1))) as i64
}

/// The start delay (µs) of a probe that began at `begin` (QPC): from the latest GbufEnd stamp at or before
/// it (a stamp up to [`PAIRING_US`] after it counts as 0), if that is within [`MOST_DELAY_US`]. Pure.
pub(crate) fn start_delay_us(begin: i64, references: &[i64], hz: i64) -> Option<u32> {
    let pairing = i128::from(PAIRING_US) * i128::from(hz) / 1_000_000;
    let latest = references.iter().copied().filter(|&r| i128::from(r) <= i128::from(begin) + pairing).max()?;
    let delay = us(begin.saturating_sub(latest), hz).max(0);
    (delay <= MOST_DELAY_US).then(|| delay as u32)
}

/// Whether a finished probe's match is final: a later frame's GbufEnd stamp came (so the latest at or
/// before it will not change), or it waited long enough. Pure.
fn settled(begin: i64, references: &[i64], hz: i64, waited: Duration) -> bool {
    let pairing = i128::from(PAIRING_US) * i128::from(hz) / 1_000_000;
    waited >= REFERENCE_WAIT || references.iter().any(|&r| i128::from(r) > i128::from(begin) + pairing)
}

/// One window's figures (pure, tested).
#[derive(Default, Debug)]
pub(crate) struct Window {
    starts: Vec<u32>,
    runs: Vec<u32>,
    /// Probes read back (the event's `frames`).
    frames: u64,
    /// Read back with no GbufEnd stamp to pair.
    unpaired: u64,
    /// Let go unread.
    lost: u64,
    /// Not sent: every slot busy, or the send failed.
    skipped: u64,
}

impl Window {
    fn add(&mut self, start: Option<u32>, run_us: u32) {
        self.frames += 1;
        self.runs.push(run_us);
        match start {
            Some(s) => self.starts.push(s),
            None => self.unpaired += 1,
        }
    }

    /// The event's p: start_p50_us, start_p99_us, run_us (p50), frames.
    fn fields(&mut self) -> [u64; 4] {
        let s = events::percentiles(&mut self.starts);
        let r = events::percentiles(&mut self.runs);
        [u64::from(s[1]), u64::from(s[3]), u64::from(r[1]), self.frames]
    }
}

/// aux of event 1004.
pub(crate) fn aux_of(kind: ProbeOn) -> u16 {
    match kind {
        ProbeOn::Off => 0,
        ProbeOn::Present => 1,
        ProbeOn::Compute => 2,
    }
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The probe that runs for `cfg`: `present` only under the master, `compute` always, as asked. Pure.
pub(crate) fn effective(cfg: &super::Config) -> ProbeOn {
    match cfg.probe {
        ProbeOn::Present if !cfg.master => ProbeOn::Off,
        kind => kind,
    }
}

/// Whether a queue start probe runs (host.rs's G-buffer-end hook and the stamps' hand-over ask this, not the
/// switch alone).
pub(crate) fn runs() -> bool {
    kind() != ProbeOn::Off
}

fn kind() -> ProbeOn {
    let cfg = super::config();
    let kind = effective(cfg);
    if kind != cfg.probe {
        refused_present();
    }
    kind
}

/// `PROBE=present` without the master: said once (log, and event 1004 aux 1 with a note).
#[cold]
fn refused_present() {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(
            "Mud-Vision probe: PROBE=present runs only under the master (its wait would hold back the presents              of plain GDFG); not run. Use CMAC_AMD_MUDVISION_PROBE=compute to measure beside GDFG"
        );
        events::emit_note(events::PROBE, aux_of(ProbeOn::Present), [0; 4], "present probe not run: needs the master; use PROBE=compute");
    });
}

// ---- what other lanes call ----

/// At the frame's GbufEnd submit point (host.rs calls it with the group's sent value): queue a tiny
/// dispatch (compute) or a copy (present queue, through `present_queue::PresentQueue::probe`) behind a
/// GPU wait for `gbuf_end`, bracketed by timestamps. Logs the start delay against the graphics
/// GbufEnd stamp. Every 5 s emits 1004 (aux = queue kind, start_p50_us, start_p99_us, run_us, frames).
pub(crate) fn at_gbuf_end(host: &crate::host::Host, gbuf_end: Sent) {
    if kind() == ProbeOn::Off {
        return;
    }
    let Some(fence) = host_fence(host, gbuf_end.queue) else {
        return;
    };
    if let Some(jobs) = jobs(&host.device) {
        let _ = jobs.send(Job { fence, after: gbuf_end });
    }
}

/// The graphics queue's GbufEnd stamp of a frame, on the processor's clock (QPC), as the stamps lane
/// resolves it. Nothing while the probe is off.
pub(crate) fn gbuf_end_seen(counter: i64) {
    if kind() == ProbeOn::Off {
        return;
    }
    let mut r = held(&REFERENCE);
    if r.len() == REFERENCES {
        r.pop_front();
    }
    r.push_back(counter);
}

/// The present queue the `present` probe runs on, where the presenter made one. Nothing while the probe
/// is not `present`.
pub(crate) fn use_present_queue(queue: &Arc<crate::present_queue::PresentQueue>) {
    if kind() == ProbeOn::Present {
        *held(&PRESENT) = Some(Arc::downgrade(queue));
    }
}

static REFERENCE: Mutex<VecDeque<i64>> = Mutex::new(VecDeque::new());
static PRESENT: Mutex<Option<Weak<crate::present_queue::PresentQueue>>> = Mutex::new(None);

// ---- merge seams (see "L04 interface note" in interfaces.md) ----

/// Host queue `queue`'s fence (`Host::queue_fence`, §1.8).
fn host_fence(host: &crate::host::Host, queue: usize) -> Option<ID3D12Fence> {
    Some(host.queue_fence(queue).clone())
}

/// The present-queue probe list (`PresentQueue::probe`, §1.5), with the two timestamps at `at`, `at + 1`
/// resolved into `readback` at byte `at * 8` in the same list.
fn present_probe(
    queue: &crate::present_queue::PresentQueue,
    device: &ID3D12Device,
    after: (&ID3D12Fence, u64),
    stamps: &ID3D12QueryHeap,
    at: u32,
    readback: &ID3D12Resource,
) -> bool {
    queue.probe(device, after, stamps, at, Some(readback))
}

// ---- the probe's thread ----

struct Job {
    fence: ID3D12Fence,
    after: Sent,
}

// SAFETY: a free-threaded D3D12 fence.
unsafe impl Send for Job {}

struct Device(ID3D12Device);
// SAFETY: a free-threaded D3D12 device.
unsafe impl Send for Device {}

/// The probe thread's inbox, started at the first job.
fn jobs(device: &ID3D12Device) -> Option<Sender<Job>> {
    static INBOX: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    let inbox = INBOX.get_or_init(|| {
        let (send, receive) = std::sync::mpsc::channel();
        let device = Device(device.clone());
        let started = std::thread::Builder::new().name("mudvision-probe".into()).spawn(move || {
            let device = device;
            run(&device.0, &receive);
        });
        match started {
            Ok(_) => Some(Mutex::new(send)),
            Err(e) => {
                tracing::warn!(error = %e, "Mud-Vision probe: its thread could not be started; off");
                None
            }
        }
    });
    inbox.as_ref().map(|s| held(s).clone())
}

fn run(device: &ID3D12Device, jobs: &Receiver<Job>) {
    let kind = kind();
    let mut prober = match Prober::new(device, kind) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, ?kind, "Mud-Vision probe: its query heap or buffers could not be made; off");
            return;
        }
    };
    tracing::info!(?kind, "Mud-Vision probe: on (CMAC_AMD_MUDVISION_PROBE)");
    loop {
        match jobs.recv_timeout(Duration::from_millis(250)) {
            Ok(job) => prober.probe(&job),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        prober.harvest();
        prober.say();
    }
}

#[derive(Clone, Copy)]
struct Pending {
    since: Instant,
}

struct Finished {
    begin: i64,
    run_us: u32,
    at: Instant,
}

struct Prober {
    device: ID3D12Device,
    kind: ProbeOn,
    heap: ID3D12QueryHeap,
    readback: ID3D12Resource,
    mapped: *const u64,
    /// The compute copy's two buffers (compute only).
    copy: Option<(ID3D12Resource, ID3D12Resource)>,
    slots: [Option<Pending>; SLOTS as usize],
    finished: VecDeque<Finished>,
    clocks: Option<(Clocks, Instant)>,
    window: Window,
    since: Instant,
}

fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, bytes: u64, state: D3D12_RESOURCE_STATES) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made = None::<ID3D12Resource>;
    // SAFETY: a buffer of our device, described above.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)? };
    let made = made.ok_or_else(windows::core::Error::empty)?;
    super::memory::made(bytes);
    Ok(made)
}

impl Prober {
    fn new(device: &ID3D12Device, kind: ProbeOn) -> windows::core::Result<Self> {
        let mut heap = None::<ID3D12QueryHeap>;
        let queries = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * SLOTS, NodeMask: 0 };
        // SAFETY: a query heap of our device.
        unsafe { device.CreateQueryHeap(&queries, &mut heap)? };
        let heap = heap.ok_or_else(windows::core::Error::empty)?;
        let readback = buffer(device, D3D12_HEAP_TYPE_READBACK, u64::from(2 * SLOTS) * 8, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: our readback buffer, mapped as long as it lives (this structure keeps it).
        unsafe { readback.Map(0, None, Some(&mut mapped))? };
        let copy = if kind == ProbeOn::Compute {
            Some((
                buffer(device, D3D12_HEAP_TYPE_DEFAULT, COPY_BYTES, D3D12_RESOURCE_STATE_COMMON)?,
                buffer(device, D3D12_HEAP_TYPE_DEFAULT, COPY_BYTES, D3D12_RESOURCE_STATE_COMMON)?,
            ))
        } else {
            None
        };
        Ok(Self {
            device: device.clone(),
            kind,
            heap,
            readback,
            mapped: mapped as *const u64,
            copy,
            slots: [None; SLOTS as usize],
            finished: VecDeque::new(),
            clocks: None,
            window: Window::default(),
            since: Instant::now(),
        })
    }

    fn stamp(&self, i: u32) -> u64 {
        // SAFETY: `i` < 2 × SLOTS, inside the mapping; read whole (aligned u64) while the card may write.
        unsafe { std::ptr::read_volatile(self.mapped.add(i as usize)) }
    }

    fn clear(&self, slot: u32) {
        let at = self.mapped as *mut u64;
        // SAFETY: inside our mapping; the slot is free (nothing of the card's writes it).
        unsafe {
            std::ptr::write_volatile(at.add(2 * slot as usize), 0);
            std::ptr::write_volatile(at.add(2 * slot as usize + 1), 0);
        }
    }

    fn probe(&mut self, job: &Job) {
        self.harvest();
        let Some(slot) = self.slots.iter().position(Option::is_none).map(|s| s as u32) else {
            self.window.skipped += 1;
            return;
        };
        self.clear(slot);
        let first = 2 * slot;
        let sent = match self.kind {
            ProbeOn::Off => false,
            ProbeOn::Compute => self.on_compute(first, &job.fence, job.after),
            ProbeOn::Present => self.present_queue().is_some_and(|q| {
                present_probe(&q, &self.device, (&job.fence, job.after.value), &self.heap, first, &self.readback)
            }),
        };
        if sent {
            self.slots[slot as usize] = Some(Pending { since: Instant::now() });
        } else {
            self.window.skipped += 1;
        }
    }

    fn present_queue(&self) -> Option<Arc<crate::present_queue::PresentQueue>> {
        held(&PRESENT).as_ref().and_then(Weak::upgrade)
    }

    fn on_compute(&self, first: u32, fence: &ID3D12Fence, after: Sent) -> bool {
        let (Some(queue), Some((src, dst))) = (super::queue::compute_queue(&self.device), self.copy.as_ref()) else {
            return false;
        };
        queue
            .run(&[(fence, after)], |list| {
                // SAFETY: our heap, buffers and readback; the buffers decay to COMMON between runs.
                unsafe {
                    list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, first);
                    list.CopyBufferRegion(dst, 0, src, 0, COPY_BYTES);
                    list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, first + 1);
                    list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, first, 2, &self.readback, u64::from(first) * 8);
                }
            })
            .is_some()
    }

    /// The probe queue's clock beside the processor's, set again every [`CALIBRATE_EVERY`].
    fn clocks(&mut self) -> Option<Clocks> {
        if let Some((c, at)) = self.clocks
            && at.elapsed() < CALIBRATE_EVERY
        {
            return Some(c);
        }
        let queue = match self.kind {
            ProbeOn::Compute => super::queue::compute_queue(&self.device).map(|q| q.queue.clone()),
            ProbeOn::Present => self.present_queue().map(|q| q.queue().clone()),
            ProbeOn::Off => None,
        }?;
        let (mut card, mut counter, mut counter_hz) = (0u64, 0u64, 0i64);
        // SAFETY: plain queries of a live queue, into locals.
        let card_hz = unsafe {
            queue.GetClockCalibration(&mut card, &mut counter).ok()?;
            windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut counter_hz);
            queue.GetTimestampFrequency().ok()?
        };
        let c = Clocks { card, counter: counter as i64, card_hz, counter_hz };
        (card_hz > 0 && counter_hz > 0).then(|| {
            self.clocks = Some((c, Instant::now()));
            c
        })
    }

    /// Reads back what the card wrote; pairs finished probes with their GbufEnd stamps.
    fn harvest(&mut self) {
        let clocks = self.clocks();
        for slot in 0..SLOTS {
            let Some(p) = self.slots[slot as usize] else { continue };
            let (begin, end) = (self.stamp(2 * slot), self.stamp(2 * slot + 1));
            if begin != 0 && end != 0 {
                self.slots[slot as usize] = None;
                let Some(c) = clocks else { continue };
                let run = us(end.saturating_sub(begin).min(i64::MAX as u64) as i64, c.card_hz as i64).clamp(0, i64::from(u32::MAX));
                self.finished.push_back(Finished { begin: to_counter(begin, c), run_us: run as u32, at: Instant::now() });
            } else if p.since.elapsed() > STALE {
                self.slots[slot as usize] = None;
                self.window.lost += 1;
            }
        }
        let Some(c) = clocks else { return };
        let references: Vec<i64> = held(&REFERENCE).iter().copied().collect();
        while let Some(f) = self.finished.front() {
            if !settled(f.begin, &references, c.counter_hz, f.at.elapsed()) {
                break;
            }
            let start = start_delay_us(f.begin, &references, c.counter_hz);
            self.window.add(start, f.run_us);
            self.finished.pop_front();
        }
    }

    /// Every [`WINDOW`]: event 1004.
    fn say(&mut self) {
        if self.since.elapsed() < WINDOW {
            return;
        }
        self.since = Instant::now();
        let mut w = std::mem::take(&mut self.window);
        if w.frames == 0 && w.lost == 0 && w.skipped == 0 {
            return;
        }
        let p = w.fields();
        let aux = aux_of(self.kind);
        if w.unpaired > 0 || w.lost > 0 || w.skipped > 0 {
            let note = format!(
                "unpaired {} (no GbufEnd stamp: CMAC_AMD_MUDVISION_STAMPS off?), lost {}, skipped {}",
                w.unpaired, w.lost, w.skipped
            );
            events::emit_note(events::PROBE, aux, p, &note);
        } else {
            events::emit(events::PROBE, aux, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: i64 = 10_000_000; // a 10 MHz QPC

    #[test]
    fn to_counter_scales_and_offsets() {
        let c = Clocks { card: 1_000, counter: 50_000, card_hz: 100_000_000, counter_hz: HZ };
        assert_eq!(to_counter(1_000, c), 50_000);
        // 100 ticks at 100 MHz = 1 µs = 10 QPC ticks.
        assert_eq!(to_counter(1_100, c), 50_010);
        // Before the calibration point.
        assert_eq!(to_counter(900, c), 49_990);
    }

    #[test]
    fn start_delay_takes_the_latest_stamp_before() {
        // Stamps at 0, 1 ms, 2 ms (QPC ticks); probe began 2.5 ms.
        let r = [0, 10_000, 20_000];
        assert_eq!(start_delay_us(25_000, &r, HZ), Some(500));
        // Exactly on the stamp.
        assert_eq!(start_delay_us(20_000, &r, HZ), Some(0));
    }

    #[test]
    fn start_delay_pairing_error_counts_as_zero() {
        // A stamp 100 µs after the begin (clock pairing): delay 0; 300 µs after: not this frame.
        assert_eq!(start_delay_us(10_000, &[11_000], HZ), Some(0));
        assert_eq!(start_delay_us(10_000, &[13_000], HZ), None);
    }

    #[test]
    fn start_delay_none_without_or_too_old() {
        assert_eq!(start_delay_us(10_000, &[], HZ), None);
        // 60 ms back: not this frame.
        assert_eq!(start_delay_us(600_000, &[0], HZ), None);
        assert_eq!(start_delay_us(500_000, &[0], HZ), Some(50_000));
    }

    #[test]
    fn settled_waits_for_a_later_stamp_or_the_time() {
        assert!(!settled(10_000, &[5_000], HZ, Duration::ZERO));
        assert!(settled(10_000, &[5_000, 20_000], HZ, Duration::ZERO));
        assert!(settled(10_000, &[], HZ, REFERENCE_WAIT));
        // Inside the pairing error a stamp is not "later".
        assert!(!settled(10_000, &[11_000], HZ, Duration::ZERO));
    }

    #[test]
    fn window_fields() {
        let mut w = Window::default();
        for i in 1..=100u32 {
            w.add(Some(i * 10), 40);
        }
        w.add(None, 40);
        assert_eq!(w.fields(), [500, 990, 40, 101]);
        assert_eq!(w.unpaired, 1);
        let mut empty = Window::default();
        assert_eq!(empty.fields(), [0; 4]);
    }

    #[test]
    fn aux_kinds() {
        assert_eq!(aux_of(ProbeOn::Present), 1);
        assert_eq!(aux_of(ProbeOn::Compute), 2);
        assert_eq!(aux_of(ProbeOn::Off), 0);
    }

    #[test]
    fn present_probe_only_under_the_master() {
        let cfg = |master: bool, probe: ProbeOn| {
            let mut c = crate::gdfg::mudvision::switches::config_for(|_| None, true);
            c.master = master;
            c.probe = probe;
            c
        };
        assert_eq!(effective(&cfg(false, ProbeOn::Present)), ProbeOn::Off);
        assert_eq!(effective(&cfg(true, ProbeOn::Present)), ProbeOn::Present);
        assert_eq!(effective(&cfg(false, ProbeOn::Compute)), ProbeOn::Compute);
        assert_eq!(effective(&cfg(true, ProbeOn::Compute)), ProbeOn::Compute);
        assert_eq!(effective(&cfg(true, ProbeOn::Off)), ProbeOn::Off);
        assert_eq!(effective(&crate::gdfg::mudvision::switches::config_for(|_| None, true)), ProbeOn::Off);
    }

    #[test]
    fn off_by_default_takes_nothing() {
        // The skeleton/default config: the probe is off, so references are not kept.
        if kind() == ProbeOn::Off {
            gbuf_end_seen(123);
            assert!(held(&REFERENCE).is_empty());
        }
    }
}
