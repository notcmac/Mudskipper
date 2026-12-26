//! p14-a1 counter (speed plan section 2b, W0; 2026-12-26): where the CPU and the card wait for each
//! other around a submission. Four parts, one switch:
//!
//! 1. **Copy queue timestamps** (gated on `OPTIONS3.CopyQueueTimestampQueriesSupported`): a
//!    timestamp at the start and at the end of every copy queue list (`EndQuery` on a
//!    `COPY_QUEUE_TIMESTAMP` heap, resolved in the list itself into a mapped read-back buffer), read
//!    when the copy fence passes the list's signal (`host::copylane`'s copy latency thread). With
//!    the copy queue's clock calibrated to the CPU's (`GetClockCalibration`) a list's time splits
//!    into **sent->started** (it stood behind earlier copies, or the queue had not reached it: a
//!    late start) and **started->ended** (the copy itself). That is the question p14-a3, p14-a4 and
//!    p14-a5 are gated on (PLAN.md: "p14-a1 shows late start, not copy duration").
//! 2. **ECL split**: the title's `ExecuteCommandLists` calls, on its own thread, split into the wait
//!    for our threads to translate its lists (`list::thin_submitted*`), the host's
//!    `ExecuteCommandLists` calls made on that thread (`Host::execute_scoped`, with the graphics
//!    queue's lock), and the rest (host preparation, settles, the layer's own work). The driver
//!    calls of every thread are summed too (a-submit-2's open question).
//! 3. **Title fence waits**: `SetEventOnCompletion` with no event (the title's thread blocked on
//!    the card), the events asked for a value not reached yet (from the ask to the value; the
//!    title may or may not sleep on it, so an upper bound), and the title's own `Sleep(0)` polls
//!    and `Sleep(1+)` loops (`framewaits::title_sleep`, by hook), each a frame.
//! 4. **Pacer holds** (`frame::framepace`, by hook): the flips the smooth pacer holds and for how
//!    long, and of them those held while the card had no submission of ours left to run (the
//!    graphics fence had reached the last value signalled: "dry"). F0148 asks whether the card's
//!    idle lines up with the holds.
//!
//! Counts only with [`w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card, vendor 0x1002). Off, and on
//! every other card, each hook returns at its first test: no heap, no query, no command recorded,
//! no lock, no clock read, no line ([`records`]; unit tests).
//!
//! Cost with the counters on [read in code]: two `EndQuery` and one `ResolveQueryData` a copy list
//! (a few a frame), one `Instant` pair per title ECL, driver call, null-event wait and title
//! `Sleep`; one `GetCompletedValue` per pacer hold. Not a player's path.
//!
//! Black box (codes of the `submission` lane):
//! - 852 `amd.w0.copy_times`: each window (aux = the window's frames, [`copy_payload`]) with the
//!   line "copy times: ..." ([`copy_text`]); once a run with aux 0, the `OPTIONS3` answer
//!   ([`caps_text`]).
//! - 853 `amd.w0.ecl_split`: each window ([`ecl_payload`]), line "ECL split: ..." ([`ecl_text`]).
//! - 854 `amd.w0.title_waits`: each window ([`waits_payload`]), line "title waits: ..."
//!   ([`waits_text`]), the pacer holds in the same event and line.

use std::cell::Cell;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mudskipper_blackbox::payload::{pack_u16x4, pack_u32x2};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12QueryHeap, ID3D12Resource,
};

use super::super::w0::{self, Counter};

/// The copy queue timestamps (`amd.w0.copy_times`; aux 0: the caps, once).
pub const CODE_COPY: u16 = 852;
/// The ECL split (`amd.w0.ecl_split`).
pub const CODE_ECL: u16 = 853;
/// The title's fence waits and the pacer's holds (`amd.w0.title_waits`).
pub const CODE_WAITS: u16 = 854;

/// Copy lists timed at once at most (two timestamps each); more are counted as unmeasured.
pub const LISTS: usize = 512;

/// A copy list's start later than this after its send counts as a late start (the plan's 1 ms
/// class for copy waits).
pub const LATE_US: u64 = 1000;

/// A timestamp slot the card has not written (put there before the list is sent).
const UNWRITTEN: u64 = u64::MAX;

/// Whether the counter runs: [`w0::on`].
#[inline]
pub fn on() -> bool {
    w0::on()
}

/// Whether a copy list gets its timestamps: the counter on and the heap made (`state` 1). Off this
/// is false before anything else is looked at, so no command is recorded. Pure.
pub const fn records(on: bool, state: u8) -> bool {
    on && state == STATE_MEASURING
}

fn qpc_now() -> u64 {
    let mut count = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut count) };
    count as u64
}

fn qpc_hz() -> u64 {
    let mut hz = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut hz) };
    (hz as u64).max(1)
}

fn x10(v: u64, frames: f64) -> u64 {
    (v as f64 * 10.0 / frames.max(1.0)).round() as u64
}

fn per(v: u64, frames: f64) -> u64 {
    (v as f64 / frames.max(1.0)).round() as u64
}

fn ms(us: u64) -> f64 {
    us as f64 / 1000.0
}

fn aux_of(frames: f64) -> u16 {
    frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16
}

// ----- 1. Copy queue timestamps -----

/// Not tried yet.
const STATE_UNTRIED: u8 = 0;
/// The heap is made: copy lists are timed.
const STATE_MEASURING: u8 = 1;
/// `OPTIONS3` says the copy queue takes no timestamps.
const STATE_UNSUPPORTED: u8 = 2;
/// Supported, but the heap, the read-back or the clock could not be had.
const STATE_FAILED: u8 = 3;

/// The copy queue's clock against the CPU's (`GetClockCalibration`): a card tick and a QPC count
/// read at one moment, and their rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calib {
    pub gpu: u64,
    pub cpu: u64,
    pub gpu_hz: u64,
    pub cpu_hz: u64,
}

impl Calib {
    /// The QPC count of card tick `ticks`. Pure.
    pub fn qpc_of(&self, ticks: u64) -> u64 {
        let d = i128::from(ticks) - i128::from(self.gpu);
        let q = i128::from(self.cpu) + d * i128::from(self.cpu_hz) / i128::from(self.gpu_hz.max(1));
        q.clamp(0, i128::from(u64::MAX)) as u64
    }

    /// µs of `counts` QPC counts. Pure.
    pub fn us_of_qpc(&self, counts: u64) -> u64 {
        (u128::from(counts) * 1_000_000 / u128::from(self.cpu_hz.max(1))) as u64
    }
}

/// One timed list: from the CPU's send to the card's start, and from start to end, µs. `None`: a
/// timestamp the card did not write, or one that runs backwards. Pure.
pub fn list_times(c: &Calib, sent_qpc: u64, begin: u64, end: u64) -> Option<(u64, u64)> {
    if begin == UNWRITTEN || end == UNWRITTEN || end < begin {
        return None;
    }
    let late = c.qpc_of(begin).saturating_sub(sent_qpc);
    let run = (u128::from(end - begin) * 1_000_000 / u128::from(c.gpu_hz.max(1))) as u64;
    Some((c.us_of_qpc(late), run))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Free,
    /// Begun on the list (its pointer), not yet closed.
    Open(usize),
    /// Closed and sent at the QPC count, no signal behind it yet.
    Sent(u64),
    /// Behind the copy fence's `value`.
    Tagged { value: u64, sent: u64 },
}

struct Copies {
    state: u8,
    heap: Option<ID3D12QueryHeap>,
    back: Option<ID3D12Resource>,
    data: *mut u64,
    queue: Option<ID3D12CommandQueue>,
    calib: Option<Calib>,
    calibrated: Option<Instant>,
    slots: Vec<Slot>,
    next: usize,
}

// SAFETY: the COM objects are free-threaded D3D12 objects; `data` is the read-back's mapping, kept
// for the process, and read and written only under the mutex.
unsafe impl Send for Copies {}

static COPIES: Mutex<Copies> = Mutex::new(Copies {
    state: STATE_UNTRIED,
    heap: None,
    back: None,
    data: std::ptr::null_mut(),
    queue: None,
    calib: None,
    calibrated: None,
    slots: Vec::new(),
    next: 0,
});

/// The window's copy lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopyWindow {
    pub lists: u64,
    pub late_us: u64,
    pub most_late_us: u64,
    /// Lists that started [`LATE_US`] or more after their send.
    pub late: u64,
    pub run_us: u64,
    pub most_run_us: u64,
    /// Lists with no free slot.
    pub unmeasured: u64,
    /// Lists whose signal was not seen finished in the thread's second, or whose timestamps were
    /// not written.
    pub lost: u64,
}

impl CopyWindow {
    /// Adds one list's times. Pure.
    pub fn add(&mut self, late_us: u64, run_us: u64) {
        self.lists += 1;
        self.late_us += late_us;
        self.most_late_us = self.most_late_us.max(late_us);
        self.late += u64::from(late_us >= LATE_US);
        self.run_us += run_us;
        self.most_run_us = self.most_run_us.max(run_us);
    }
}

static COPY_WINDOW: Mutex<CopyWindow> = Mutex::new(CopyWindow {
    lists: 0,
    late_us: 0,
    most_late_us: 0,
    late: 0,
    run_us: 0,
    most_run_us: 0,
    unmeasured: 0,
    lost: 0,
});

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn calibrate(queue: &ID3D12CommandQueue) -> Option<Calib> {
    let (mut gpu, mut cpu) = (0, 0);
    // SAFETY: plain queries of the host's copy queue.
    unsafe {
        queue.GetClockCalibration(&mut gpu, &mut cpu).ok()?;
        let gpu_hz = queue.GetTimestampFrequency().ok()?;
        (gpu_hz > 0).then_some(Calib { gpu, cpu, gpu_hz, cpu_hz: qpc_hz() })
    }
}

/// Once a run, at the first copy list: the `OPTIONS3` answer, the heap and read-back, the clock.
fn start(c: &mut Copies, device: &ID3D12Device, queue: &ID3D12CommandQueue) {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    // SAFETY: a plain query into a structure of the size given.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS3,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS3>() as u32,
        )
    };
    let supported = asked.is_ok() && options.CopyQueueTimestampQueriesSupported.as_bool();
    c.state = STATE_UNSUPPORTED;
    if supported {
        c.state = STATE_FAILED;
        let mut heap: Option<ID3D12QueryHeap> = None;
        let mut back: Option<ID3D12Resource> = None;
        let mut data = std::ptr::null_mut();
        let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: (LISTS * 2 * 8) as u64,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        // SAFETY: plain object creation; the read-back stays mapped for the process (read after
        // the copy fence passes the lists that resolve into it).
        let made = unsafe {
            let _making = crate::releases::making();
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP, Count: (LISTS * 2) as u32, NodeMask: 0 },
                    &mut heap,
                )
                .and_then(|()| device.CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back))
                .and_then(|()| back.as_ref().ok_or_else(windows::core::Error::empty)?.Map(0, None, Some(&mut data)))
        };
        let calib = calibrate(queue);
        match (made, heap, back, calib) {
            (Ok(()), Some(heap), Some(back), Some(calib)) if !data.is_null() => {
                crate::hostmem::committed(crate::hostmem::Pool::ReadBack, &readback, &back);
                crate::host::name(&back, || "copy times (p14-a1 counter) results".into());
                c.heap = Some(heap);
                c.back = Some(back);
                c.data = data.cast();
                c.queue = Some(queue.clone());
                c.calib = Some(calib);
                c.calibrated = Some(Instant::now());
                c.slots = vec![Slot::Free; LISTS];
                c.state = STATE_MEASURING;
            }
            (made, ..) => {
                if let Err(e) = made {
                    tracing::warn!(error = %e, "copy times (p14-a1 counter): no heap or read-back; copy lists are not timed");
                }
            }
        }
    }
    let hz = c.calib.map_or(0, |k| k.gpu_hz);
    tracing::info!("{}", caps_text(asked.is_ok(), supported, c.state, hz));
    if mudskipper_blackbox::running() {
        super::super::event(CODE_COPY, 0, caps_payload(asked.is_ok(), supported, c.state, hz));
    }
}

/// The caps line. Pure.
pub fn caps_text(read: bool, supported: bool, state: u8, hz: u64) -> String {
    let options = if read {
        format!("OPTIONS3 CopyQueueTimestampQueriesSupported {supported}")
    } else {
        "OPTIONS3 could not be read".to_owned()
    };
    let then = match state {
        STATE_MEASURING => format!("each copy list timed at its start and end, copy queue clock {hz} Hz"),
        STATE_FAILED => "no heap, read-back or clock: copy lists are not timed".to_owned(),
        _ => "copy lists are not timed".to_owned(),
    };
    format!("copy times: {options}; {then} (p14-a1 counter, CMAC_AMD_W0_COUNTERS)")
}

/// The caps event's words (aux 0): p0 = OPTIONS3 read | supported <<8 | state <<16; p1 = the copy
/// queue clock in Hz. Pure.
pub fn caps_payload(read: bool, supported: bool, state: u8, hz: u64) -> [u64; 4] {
    [u64::from(read) | u64::from(supported) << 8 | u64::from(state) << 16, hz, 0, 0]
}

/// `Host::copy_list` opened `list` for the copy queue: its start timestamp, first in the list.
/// Nothing unless [`on`].
pub fn copy_begin(device: &ID3D12Device, queue: &ID3D12CommandQueue, list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    let mut c = lock(&COPIES);
    if c.state == STATE_UNTRIED {
        start(&mut c, device, queue);
    }
    if !records(true, c.state) {
        return;
    }
    let key = windows::core::Interface::as_raw(list) as usize;
    // (A list opened again before its close was seen: its old slot is given up.)
    for s in c.slots.iter_mut().filter(|s| **s == Slot::Open(key)) {
        *s = Slot::Free;
    }
    let from = c.next;
    let Some(i) = (0..LISTS).map(|k| (from + k) % LISTS).find(|&i| c.slots[i] == Slot::Free) else {
        drop(c);
        lock(&COPY_WINDOW).unmeasured += 1;
        return;
    };
    c.slots[i] = Slot::Open(key);
    c.next = (i + 1) % LISTS;
    // SAFETY: the mapping holds 2 * LISTS words; the slot is free (its last list was read).
    unsafe {
        c.data.add(2 * i).write_volatile(UNWRITTEN);
        c.data.add(2 * i + 1).write_volatile(UNWRITTEN);
    }
    if let Some(heap) = &c.heap {
        // SAFETY: an open copy list and our heap (copy queue timestamps are supported).
        unsafe { list.EndQuery(heap, windows::Win32::Graphics::Direct3D12::D3D12_QUERY_TYPE_TIMESTAMP, (2 * i) as u32) };
    }
}

/// Just before a copy list's close: its end timestamp and the resolve of both, last in the list;
/// the send is stamped now. Nothing unless [`on`] and the list was begun.
pub fn copy_end(list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    let mut c = lock(&COPIES);
    if !records(true, c.state) {
        return;
    }
    let key = windows::core::Interface::as_raw(list) as usize;
    let Some(i) = c.slots.iter().position(|s| *s == Slot::Open(key)) else { return };
    if let (Some(heap), Some(back)) = (&c.heap, &c.back) {
        use windows::Win32::Graphics::Direct3D12::D3D12_QUERY_TYPE_TIMESTAMP;
        // SAFETY: an open copy list, our heap and read-back (in COPY_DEST, as made).
        unsafe {
            list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, (2 * i + 1) as u32);
            list.ResolveQueryData(heap, D3D12_QUERY_TYPE_TIMESTAMP, (2 * i) as u32, 2, back, (16 * i) as u64);
        }
    }
    c.slots[i] = Slot::Sent(qpc_now());
}

/// `host::copylane::signalled`: the lists sent since the last signal are behind `value`.
pub fn copy_signalled(value: u64) {
    if !on() {
        return;
    }
    let mut c = lock(&COPIES);
    for s in c.slots.iter_mut() {
        if let Slot::Sent(sent) = *s {
            *s = Slot::Tagged { value, sent };
        }
    }
}

/// The copy latency thread saw the copy fence reach `value` (`done`), or gave it up: the lists
/// behind it are read and their slots freed.
pub fn copy_done(value: u64, done: bool) {
    if !on() {
        return;
    }
    let mut c = lock(&COPIES);
    if c.state != STATE_MEASURING {
        return;
    }
    if c.calibrated.is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        && let Some(calib) = c.queue.as_ref().and_then(calibrate)
    {
        c.calib = Some(calib);
        c.calibrated = Some(Instant::now());
    }
    let Some(calib) = c.calib else { return };
    let mut w = CopyWindow::default();
    let data = c.data;
    for (i, s) in c.slots.iter_mut().enumerate() {
        let Slot::Tagged { value: v, sent } = *s else { continue };
        if v > value {
            continue;
        }
        *s = Slot::Free;
        // SAFETY: the mapping holds 2 * LISTS words; the fence passed the list that wrote them.
        let (begin, end) = unsafe { (data.add(2 * i).read_volatile(), data.add(2 * i + 1).read_volatile()) };
        match list_times(&calib, sent, begin, end).filter(|_| done) {
            Some((late, run)) => w.add(late, run),
            None => w.lost += 1,
        }
    }
    drop(c);
    let mut all = lock(&COPY_WINDOW);
    all.lists += w.lists;
    all.late_us += w.late_us;
    all.most_late_us = all.most_late_us.max(w.most_late_us);
    all.late += w.late;
    all.run_us += w.run_us;
    all.most_run_us = all.most_run_us.max(w.most_run_us);
    all.lost += w.lost;
}

/// The window's copy event: p0 = lists | unmeasured <<16 | lost <<32 | late (>= 1 ms) <<48, each x10
/// a frame; p1 = mean sent->started µs | most <<32; p2 = mean started->ended µs | most <<32; p3 =
/// copy queue µs a frame (started->ended summed) | late-start µs a frame <<32. Pure.
pub fn copy_payload(w: &CopyWindow, frames: f64) -> [u64; 4] {
    let mean = |sum: u64| sum / w.lists.max(1);
    [
        pack_u16x4(x10(w.lists, frames), x10(w.unmeasured, frames), x10(w.lost, frames), x10(w.late, frames)),
        pack_u32x2(mean(w.late_us), w.most_late_us),
        pack_u32x2(mean(w.run_us), w.most_run_us),
        pack_u32x2(per(w.run_us, frames), per(w.late_us, frames)),
    ]
}

/// The window's copy line. Pure.
pub fn copy_text(w: &CopyWindow, frames: f64) -> String {
    let frames = frames.max(1.0);
    let n = |v: u64| v as f64 / frames;
    let mean = |sum: u64| ms(sum / w.lists.max(1));
    format!(
        "copy times: {:.1} copy lists a frame timed ({:.2} unmeasured, {:.2} lost); sent->started {:.3} ms on average, \
         {:.3} ms the most, {:.2} a frame started {} ms or more late, {:.3} ms a frame in all; started->ended {:.3} ms on \
         average, {:.3} ms the most, {:.3} ms a frame in all (p14-a1 counter, CMAC_AMD_W0_COUNTERS)",
        n(w.lists),
        n(w.unmeasured),
        n(w.lost),
        mean(w.late_us),
        ms(w.most_late_us),
        n(w.late),
        LATE_US / 1000,
        ms(w.late_us) / frames,
        mean(w.run_us),
        ms(w.most_run_us),
        ms(w.run_us) / frames,
    )
}

// ----- 2. ECL split -----

thread_local! {
    /// Inside a timed title `ExecuteCommandLists` on this thread: the µs of host driver calls in it.
    static IN_ECL: Cell<Option<u64>> = const { Cell::new(None) };
}

/// The window's title ECL calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EclWindow {
    pub calls: u64,
    /// Calls handed to the submit-ahead thread (`CMAC_SUBMIT_AHEAD`): no translation wait here.
    pub ahead: u64,
    pub total_us: u64,
    pub most_us: u64,
    pub translate_us: u64,
    /// Host `ExecuteCommandLists` calls on the title's thread inside its calls.
    pub driver_us: u64,
    /// Host `ExecuteCommandLists` calls on every thread.
    pub all_driver_us: u64,
    pub all_driver_calls: u64,
}

impl EclWindow {
    /// The rest: host preparation, settles and the layer's own work. Pure.
    pub fn rest_us(&self) -> u64 {
        self.total_us.saturating_sub(self.translate_us + self.driver_us)
    }
}

static ECL_WINDOW: Mutex<EclWindow> = Mutex::new(EclWindow {
    calls: 0,
    ahead: 0,
    total_us: 0,
    most_us: 0,
    translate_us: 0,
    driver_us: 0,
    all_driver_us: 0,
    all_driver_calls: 0,
});

/// A title `ExecuteCommandLists` being timed ([`ecl_begin`]); added to the window when dropped.
pub struct Ecl {
    began: Instant,
    translate_us: u64,
    ahead: bool,
}

/// The title's `ExecuteCommandLists` begins on this thread (`queue::execute`). `None` unless
/// [`on`], and for a call inside one already timed.
#[inline]
pub fn ecl_begin() -> Option<Ecl> {
    if !on() || IN_ECL.get().is_some() {
        return None;
    }
    IN_ECL.set(Some(0));
    Some(Ecl { began: Instant::now(), translate_us: 0, ahead: false })
}

/// `f`, the wait for the call's lists to be translated: timed into `ecl` (less the driver calls
/// made inside it, the early group's sends). With `ecl` `None`, just `f`.
#[inline]
pub fn translating<R>(ecl: &mut Option<Ecl>, f: impl FnOnce() -> R) -> R {
    let Some(e) = ecl else { return f() };
    let began = Instant::now();
    let driver_before = IN_ECL.get().unwrap_or(0);
    let r = f();
    let driver = IN_ECL.get().unwrap_or(0).saturating_sub(driver_before);
    e.translate_us += (began.elapsed().as_micros() as u64).saturating_sub(driver);
    r
}

/// The call was handed to the submit-ahead thread.
#[inline]
pub fn ahead(ecl: &mut Option<Ecl>) {
    if let Some(e) = ecl {
        e.ahead = true;
    }
}

impl Drop for Ecl {
    fn drop(&mut self) {
        let total = self.began.elapsed().as_micros() as u64;
        let driver = IN_ECL.take().unwrap_or(0);
        let mut w = lock(&ECL_WINDOW);
        w.calls += 1;
        w.ahead += u64::from(self.ahead);
        w.total_us += total;
        w.most_us = w.most_us.max(total);
        w.translate_us += self.translate_us.min(total);
        w.driver_us += driver.min(total);
    }
}

/// A host `ExecuteCommandLists` call being timed ([`driver`]).
pub struct Driver(Instant);

/// A host `ExecuteCommandLists` call follows (`Host::execute_scoped`); timed until the guard goes.
/// `None` unless [`on`].
#[inline]
pub fn driver() -> Option<Driver> {
    on().then(|| Driver(Instant::now()))
}

impl Drop for Driver {
    fn drop(&mut self) {
        let us = self.0.elapsed().as_micros() as u64;
        if let Some(d) = IN_ECL.get() {
            IN_ECL.set(Some(d + us));
        }
        let mut w = lock(&ECL_WINDOW);
        w.all_driver_us += us;
        w.all_driver_calls += 1;
    }
}

/// The window's ECL event: p0 = title calls | handed ahead <<16 | host driver calls (all threads)
/// <<32, x10 a frame; p1 = title ECL µs a frame | the longest call µs <<32; p2 = translation wait µs
/// a frame | driver µs a frame on the title's thread <<32; p3 = the rest µs a frame | driver µs a
/// frame on all threads <<32. Pure.
pub fn ecl_payload(w: &EclWindow, frames: f64) -> [u64; 4] {
    [
        pack_u16x4(x10(w.calls, frames), x10(w.ahead, frames), x10(w.all_driver_calls, frames), 0),
        pack_u32x2(per(w.total_us, frames), w.most_us),
        pack_u32x2(per(w.translate_us, frames), per(w.driver_us, frames)),
        pack_u32x2(per(w.rest_us(), frames), per(w.all_driver_us, frames)),
    ]
}

/// The window's ECL line. Pure.
pub fn ecl_text(w: &EclWindow, frames: f64) -> String {
    let frames = frames.max(1.0);
    let f = |us: u64| ms(us) / frames;
    format!(
        "ECL split: {:.1} title ExecuteCommandLists a frame, {:.3} ms a frame on the title's thread (the longest call \
         {:.3} ms): translation wait {:.3} ms, host ExecuteCommandLists {:.3} ms, the rest (host preparation, settles, the \
         layer's own) {:.3} ms; {:.1} a frame handed to the submit-ahead thread; host ExecuteCommandLists on all threads \
         {:.3} ms a frame in {:.1} calls (p14-a1 counter, CMAC_AMD_W0_COUNTERS)",
        w.calls as f64 / frames,
        f(w.total_us),
        ms(w.most_us),
        f(w.translate_us),
        f(w.driver_us),
        f(w.rest_us()),
        w.ahead as f64 / frames,
        f(w.all_driver_us),
        w.all_driver_calls as f64 / frames,
    )
}

// ----- 3. Title fence waits, 4. pacer holds -----

/// Null-event `SetEventOnCompletion` waits that blocked, and their µs.
static NULL_WAITS: [Counter; 2] = [const { Counter::new() }; 2];
/// Events asked for a value not reached, set since; and the µs from ask to value.
static EVENT_WAITS: [Counter; 2] = [const { Counter::new() }; 2];
/// Events asked for and not set yet: fence, event, when (bounded; only while on).
static EVENTS: Mutex<Vec<(usize, usize, Instant)>> = Mutex::new(Vec::new());
const EVENTS_MOST: usize = 4096;
/// The title's `Sleep(0)` calls and µs; its `Sleep(1+)` calls and µs.
static SLEEPS: [Counter; 4] = [const { Counter::new() }; 4];
/// Pacer holds, µs asked; of them dry (no card backlog), their µs.
static HOLDS: [Counter; 4] = [const { Counter::new() }; 4];

/// A null-event wait is about to block (`fence::Fence::wait_null_event_with`): its start, `None`
/// unless [`on`].
#[inline]
pub fn fence_wait_began() -> Option<Instant> {
    on().then(Instant::now)
}

/// The null-event wait begun at `began` returned.
#[inline]
pub fn fence_wait_ended(began: Option<Instant>) {
    if let Some(began) = began {
        NULL_WAITS[0].add(1);
        NULL_WAITS[1].add(began.elapsed().as_micros() as u64);
    }
}

/// `SetEventOnCompletion` kept `event` for a value of `fence` not reached yet.
#[inline]
pub fn event_asked(fence: usize, event: usize) {
    if !on() {
        return;
    }
    let mut events = lock(&EVENTS);
    if events.len() >= EVENTS_MOST {
        events.clear();
    }
    events.push((fence, event, Instant::now()));
}

/// `fence::set` set `event`, kept for `fence`.
#[inline]
pub fn event_set(fence: usize, event: usize) {
    if !on() {
        return;
    }
    let mut events = lock(&EVENTS);
    if let Some(i) = events.iter().position(|&(f, e, _)| f == fence && e == event) {
        let (_, _, at) = events.swap_remove(i);
        drop(events);
        EVENT_WAITS[0].add(1);
        EVENT_WAITS[1].add(at.elapsed().as_micros() as u64);
    }
}

/// The title's `Sleep(ms)` (`framewaits::title_sleep`): `sleep` makes the call, timed while [`on`].
#[inline]
pub fn title_sleep(ms: u32, sleep: impl FnOnce()) {
    if !on() {
        return sleep();
    }
    let began = Instant::now();
    sleep();
    let us = began.elapsed().as_micros() as u64;
    let at = if ms == 0 { 0 } else { 2 };
    SLEEPS[at].add(1);
    SLEEPS[at + 1].add(us);
}

/// Whether a pacer hold is dry: the card has no submission of ours left (`backlog` 0). `None` (no
/// host yet) counts as not dry. Pure.
pub const fn dry(backlog: Option<u64>) -> bool {
    matches!(backlog, Some(0))
}

/// The smooth pacer holds a flip for `hold` (`frame::framepace::Pacer::arrived`).
#[inline]
pub fn pacer_held(hold: Duration) {
    if !on() {
        return;
    }
    let us = hold.as_micros() as u64;
    HOLDS[0].add(1);
    HOLDS[1].add(us);
    if dry(crate::host::copylane::graphics_backlog()) {
        HOLDS[2].add(1);
        HOLDS[3].add(us);
    }
}

/// The window's title waits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaitsWindow {
    pub null_waits: u64,
    pub null_us: u64,
    pub event_waits: u64,
    pub event_us: u64,
    pub sleep0: u64,
    pub sleep0_us: u64,
    pub sleep1: u64,
    pub sleep1_us: u64,
    pub holds: u64,
    pub held_us: u64,
    pub dry_holds: u64,
    pub dry_us: u64,
}

fn take_waits() -> WaitsWindow {
    WaitsWindow {
        null_waits: NULL_WAITS[0].take(),
        null_us: NULL_WAITS[1].take(),
        event_waits: EVENT_WAITS[0].take(),
        event_us: EVENT_WAITS[1].take(),
        sleep0: SLEEPS[0].take(),
        sleep0_us: SLEEPS[1].take(),
        sleep1: SLEEPS[2].take(),
        sleep1_us: SLEEPS[3].take(),
        holds: HOLDS[0].take(),
        held_us: HOLDS[1].take(),
        dry_holds: HOLDS[2].take(),
        dry_us: HOLDS[3].take(),
    }
}

/// The window's waits event: p0 = null-event waits | event waits <<16 | Sleep(0) <<32 | Sleep(1+)
/// <<48, x10 a frame; p1 = null-event µs a frame | event ask->value µs a frame <<32; p2 = Sleep(0)
/// µs a frame | Sleep(1+) µs a frame <<32; p3 = pacer holds x10 a frame | dry holds x10 <<16 | held
/// µs a frame <<32 | dry held µs a frame <<48. Pure.
pub fn waits_payload(w: &WaitsWindow, frames: f64) -> [u64; 4] {
    [
        pack_u16x4(x10(w.null_waits, frames), x10(w.event_waits, frames), x10(w.sleep0, frames), x10(w.sleep1, frames)),
        pack_u32x2(per(w.null_us, frames), per(w.event_us, frames)),
        pack_u32x2(per(w.sleep0_us, frames), per(w.sleep1_us, frames)),
        pack_u16x4(x10(w.holds, frames), x10(w.dry_holds, frames), per(w.held_us, frames), per(w.dry_us, frames)),
    ]
}

/// The window's waits line. Pure.
pub fn waits_text(w: &WaitsWindow, frames: f64) -> String {
    let frames = frames.max(1.0);
    let n = |v: u64| v as f64 / frames;
    let f = |us: u64| ms(us) / frames;
    format!(
        "title waits: fence waits with no event {:.2} a frame, {:.3} ms; events asked for a value not reached {:.1} a \
         frame, {:.3} ms from the ask to the value (an upper bound of the wait); Sleep(0) polls {:.1} a frame, {:.3} ms; \
         Sleep(1+) {:.2} a frame, {:.3} ms; pacer: {:.2} flips held a frame, {:.3} ms, of them {:.2} with no submission \
         of ours left on the card, {:.3} ms (p14-a1 counter, CMAC_AMD_W0_COUNTERS)",
        n(w.null_waits),
        f(w.null_us),
        n(w.event_waits),
        f(w.event_us),
        n(w.sleep0),
        f(w.sleep0_us),
        n(w.sleep1),
        f(w.sleep1_us),
        n(w.holds),
        f(w.held_us),
        n(w.dry_holds),
        f(w.dry_us),
    )
}

/// Each window (`host::copylane::window`): the three events and lines, then the window starts
/// again. Nothing at all unless [`on`].
pub fn window(frames: f64) {
    if !on() {
        return;
    }
    let copies = std::mem::take(&mut *lock(&COPY_WINDOW));
    let ecl = std::mem::take(&mut *lock(&ECL_WINDOW));
    let waits = take_waits();
    if frames <= 0.0 {
        return;
    }
    let aux = aux_of(frames);
    if copies != CopyWindow::default() {
        super::super::event(CODE_COPY, aux, copy_payload(&copies, frames));
        tracing::info!("{}", copy_text(&copies, frames));
    }
    if ecl != EclWindow::default() {
        super::super::event(CODE_ECL, aux, ecl_payload(&ecl, frames));
        tracing::info!("{}", ecl_text(&ecl, frames));
    }
    if waits != WaitsWindow::default() {
        super::super::event(CODE_WAITS, aux, waits_payload(&waits, frames));
        tracing::info!("{}", waits_text(&waits, frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::payload::{unpack_u16x4, unpack_u32x2};

    #[test]
    fn the_codes_are_the_lanes() {
        for code in [CODE_COPY, CODE_ECL, CODE_WAITS] {
            assert!(crate::amd_speed::plan_code(code), "{code}");
        }
    }

    #[test]
    fn a_copy_list_splits_into_its_late_start_and_its_run() {
        // Card clock 10 MHz, QPC 10 MHz, card tick 1_000 read at QPC 50_000.
        let c = Calib { gpu: 1_000, cpu: 50_000, gpu_hz: 10_000_000, cpu_hz: 10_000_000 };
        assert_eq!(c.qpc_of(1_000), 50_000);
        assert_eq!(c.qpc_of(0), 49_000);
        // Sent at QPC 50_000; started at tick 21_000 (2 ms later), ended 5_000 ticks (0.5 ms) on.
        assert_eq!(list_times(&c, 50_000, 21_000, 26_000), Some((2_000, 500)));
        // A start that reads before the send (the calibration's error): not late.
        assert_eq!(list_times(&c, 60_000, 1_000, 1_010), Some((0, 1)));
        // Unwritten, or backwards: none.
        assert_eq!(list_times(&c, 0, UNWRITTEN, 5), None);
        assert_eq!(list_times(&c, 0, 5, UNWRITTEN), None);
        assert_eq!(list_times(&c, 0, 9, 5), None);
        // Other rates: 100 MHz card clock against a 10 MHz QPC.
        let c = Calib { gpu: 0, cpu: 0, gpu_hz: 100_000_000, cpu_hz: 10_000_000 };
        assert_eq!(list_times(&c, 0, 100_000, 200_000), Some((1_000, 1_000)));
    }

    #[test]
    fn the_copy_window_packs_and_says() {
        let mut w = CopyWindow::default();
        w.add(200, 300);
        w.add(2_500, 100);
        w.unmeasured = 1;
        assert_eq!((w.lists, w.late, w.most_late_us, w.most_run_us), (2, 1, 2_500, 300));
        let p = copy_payload(&w, 10.0);
        assert_eq!(unpack_u16x4(p[0]), [2, 1, 0, 1]);
        assert_eq!(unpack_u32x2(p[1]), [1_350, 2_500]);
        assert_eq!(unpack_u32x2(p[2]), [200, 300]);
        assert_eq!(unpack_u32x2(p[3]), [40, 270]);
        let line = copy_text(&w, 10.0);
        assert!(line.starts_with("copy times: 0.2 copy lists a frame timed (0.10 unmeasured, 0.00 lost); sent->started 1.350 ms"), "{line}");
        assert!(line.ends_with("(p14-a1 counter, CMAC_AMD_W0_COUNTERS)"), "{line}");
        let caps = caps_payload(true, true, STATE_MEASURING, 24_000_000);
        assert_eq!(caps, [1 | 1 << 8 | 1 << 16, 24_000_000, 0, 0]);
        assert!(caps_text(true, false, STATE_UNSUPPORTED, 0).contains("CopyQueueTimestampQueriesSupported false; copy lists are not timed"));
    }

    #[test]
    fn the_ecl_window_splits_the_titles_time() {
        let w = EclWindow {
            calls: 80,
            ahead: 0,
            total_us: 75_000,
            most_us: 5_100,
            translate_us: 50_000,
            driver_us: 5_000,
            all_driver_us: 9_000,
            all_driver_calls: 100,
        };
        assert_eq!(w.rest_us(), 20_000);
        let p = ecl_payload(&w, 10.0);
        assert_eq!(unpack_u16x4(p[0]), [80, 0, 100, 0]);
        assert_eq!(unpack_u32x2(p[1]), [7_500, 5_100]);
        assert_eq!(unpack_u32x2(p[2]), [5_000, 500]);
        assert_eq!(unpack_u32x2(p[3]), [2_000, 900]);
        let line = ecl_text(&w, 10.0);
        assert!(line.contains("translation wait 5.000 ms, host ExecuteCommandLists 0.500 ms, the rest"), "{line}");
        // More translation and driver time than the call (a clock's rounding): the rest is 0.
        assert_eq!(EclWindow { total_us: 10, translate_us: 9, driver_us: 9, ..w }.rest_us(), 0);
    }

    #[test]
    fn the_waits_window_packs_the_holds() {
        let w = WaitsWindow {
            null_waits: 2,
            null_us: 3_000,
            event_waits: 40,
            event_us: 80_000,
            sleep0: 600,
            sleep0_us: 9_000,
            sleep1: 1,
            sleep1_us: 1_100,
            holds: 6,
            held_us: 4_000,
            dry_holds: 2,
            dry_us: 700,
        };
        let p = waits_payload(&w, 10.0);
        assert_eq!(unpack_u16x4(p[0]), [2, 40, 600, 1]);
        assert_eq!(unpack_u32x2(p[1]), [300, 8_000]);
        assert_eq!(unpack_u32x2(p[2]), [900, 110]);
        assert_eq!(unpack_u16x4(p[3]), [6, 2, 400, 70]);
        assert!(waits_text(&w, 10.0).contains("pacer: 0.60 flips held a frame, 0.400 ms, of them 0.20 with no submission"));
        assert!(dry(Some(0)) && !dry(Some(3)) && !dry(None));
    }

    /// NVIDIA (any card but 0x1002), and AMD with the counters unset: no copy list is given a
    /// command ([`records`] false, the heap never made), no call or wait is timed, every hook
    /// returns at its first test and the window says nothing.
    #[test]
    fn off_and_on_other_cards_nothing_is_counted_or_recorded() {
        assert!(!records(false, STATE_MEASURING));
        assert!(!records(false, STATE_UNTRIED));
        assert!(records(true, STATE_MEASURING));
        assert!(!records(true, STATE_UNSUPPORTED));
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                if amd && w0::on() {
                    return; // CMAC_AMD_W0_COUNTERS set in this test's environment: not the off path.
                }
                assert!(!on());
                let mut ecl = ecl_begin();
                assert!(ecl.is_none());
                assert_eq!(translating(&mut ecl, || 7), 7);
                ahead(&mut ecl);
                assert!(IN_ECL.get().is_none());
                assert!(driver().is_none());
                let began = fence_wait_began();
                assert!(began.is_none());
                fence_wait_ended(began);
                event_asked(1, 2);
                event_set(1, 2);
                let mut slept = false;
                title_sleep(0, || slept = true);
                assert!(slept);
                pacer_held(Duration::from_millis(3));
                copy_signalled(5);
                copy_done(5, true);
                assert_eq!(lock(&COPIES).state, STATE_UNTRIED);
                assert!(lock(&COPIES).slots.is_empty());
                assert!(lock(&EVENTS).is_empty());
                assert_eq!(*lock(&COPY_WINDOW), CopyWindow::default());
                assert_eq!(*lock(&ECL_WINDOW), EclWindow::default());
                assert_eq!(take_waits(), WaitsWindow::default());
                window(60.0);
            });
        }
    }
}
