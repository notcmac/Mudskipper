//! sc-everything-14 (2026-12-26, the AMD speed plan's registry lane): the core meter.
//!
//! The log had no per-core or per-thread CPU line, so the job-pool wake (sc-everything-01), the
//! thread roles (sc-everything-02) and the title's sleeps (sc-everything-06) could not be tied to
//! the cores they run on. Under [`CORE_METER`] on an AMD card (vendor 0x1002; off by default,
//! always off on another card), a thread of its own (`cmac-core-meter`) samples once a second:
//! - how busy the fast (P) and the efficient (E) logical processors were (Windows'
//!   per-processor idle, kernel and user times, `NtQuerySystemInformation` class 8; the classes
//!   from `GetLogicalProcessorInformationEx`'s efficiency class, the highest class is P);
//! - the processor cycles a frame of the title's threads by role (recording, render, jobs, other),
//!   from `QueryThreadCycleTime` on a copy of each handle the thread roles (cmac-hle
//!   `placement::roles`) saw made, and of the whole process (`QueryProcessCycleTime`).
//!
//! Each second it logs `amd.core_meter: cores: P busy X %, E busy Y %, cycles/frame M per role:
//! ...` and records event 976. The detector "P > 90 % while E < 40 %" (the fast cores full while
//! the efficient ones idle) marks the second's line and event, and once a minute while it fired
//! logs a verdict and records event 978. Event 977 says the meter started and what it found.
//!
//! It only measures: no thread's priority, affinity or work changes. Off, [`thread_made`] is one
//! switch check and returns, no handle is copied and no thread is started.
//!
//! Limits [read in code]: only processor group 0 is read (up to 64 logical processors). The jobs
//! role is the title's job-worker routine, so it also holds the audio mixer that starts there.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use mudskipper_blackbox::payload::pack_u32x2;

/// sc-everything-14's switch: the core meter, AMD cards only, off by default.
pub const CORE_METER: &str = "CMAC_AMD_CORE_METER";

/// The switch, one atomic load a call once the host device is made.
pub static SWITCH: super::super::Switch = super::super::Switch::new(CORE_METER);

/// Black-box code 976 `RegistryCoreMeter` (`amd.core_meter`): one second of the meter. aux: bit 0
/// the detector fired (P > 90 % while E < 40 %), bits 1..=14 the frames in the second (capped at
/// 16383); p0 `pack_u32x2(P busy per mille, E busy per mille)` (E 0 without E cores), p1 the
/// process's cycles a frame, p2 `pack_u32x2(recording, render)` kilocycles a frame, p3
/// `pack_u32x2(jobs, other)` kilocycles a frame.
pub const EV_CORE_METER: u16 = 976;

/// Black-box code 977 `RegistryCoreMeterStart`: the meter started. aux: 1 the processor has two
/// classes (P and E), 0 one class (every core counted as P); p0 P logical processors, p1 E logical
/// processors, p2 logical processors read (group 0), p3 the P mask (group 0).
pub const EV_CORE_METER_START: u16 = 977;

/// Black-box code 978 `RegistryCoreMeterVerdict`: the detector's minute, recorded the first time
/// it fires and then once a minute while it fired. aux: 1; p0 seconds it fired in the window, p1
/// seconds in the window, p2 seconds it fired in the run, p3 seconds measured in the run.
pub const EV_CORE_METER_VERDICT: u16 = 978;

/// The detector's bounds: the fast cores above this busy share ...
pub const P_FULL_PCT: f64 = 90.0;
/// ... while the efficient ones are below this one.
pub const E_IDLE_PCT: f64 = 40.0;

/// Seconds between two verdict lines.
pub const VERDICT_EVERY: u64 = 60;

/// What a title thread does, by where it starts (cmac-hle `placement::roles`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The workers that record the frame.
    Recording,
    /// The render thread.
    Render,
    /// The job workers (and the audio mixer, which starts at the same routine).
    Jobs,
    /// Any other title thread started through the title's start wrapper.
    Other,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Recording, Role::Render, Role::Jobs, Role::Other];

    pub const fn name(self) -> &'static str {
        match self {
            Role::Recording => "recording",
            Role::Render => "render",
            Role::Jobs => "jobs",
            Role::Other => "other",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// A title thread followed: our own copy of its handle, its role, its cycles at the last sample.
struct Tracked {
    handle: usize,
    role: Role,
    last: u64,
}

static THREADS: Mutex<Vec<Tracked>> = Mutex::new(Vec::new());
static STARTED: AtomicBool = AtomicBool::new(false);

/// A title thread was made (cmac-hle `placement::roles::made`, with its role). Off (the default,
/// and every other card): returns at once. On: keeps a copy of the handle (so a handle the title
/// closes or uses again does not matter) and starts the meter's thread once.
pub fn thread_made(thread: *mut c_void, role: Role) {
    if thread.is_null() || !SWITCH.on() {
        return;
    }
    let Some(own) = sys::duplicate(thread) else { return };
    let last = sys::thread_cycles(own).unwrap_or(0);
    THREADS.lock().unwrap_or_else(|e| e.into_inner()).push(Tracked { handle: own as usize, role, last });
    start_once();
}

/// Starts the meter's thread once.
fn start_once() {
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let spawned = std::thread::Builder::new().name("cmac-core-meter".into()).spawn(run);
    if let Err(error) = spawned {
        tracing::warn!(%error, "amd.core_meter: the meter's thread was not started");
    }
}

/// The logical processors of group 0 by class: the P mask and the E mask (pure). The highest
/// efficiency class is P; with one class every processor is P and the E mask is 0. Cores of other
/// groups are left out.
pub fn class_masks(cores: &[(u8, u16, u64)]) -> (u64, u64) {
    let Some(fast) = cores.iter().filter(|c| c.1 == 0).map(|c| c.0).max() else {
        return (0, 0);
    };
    cores.iter().filter(|c| c.1 == 0).fold((0, 0), |(p, e), &(class, _, mask)| {
        if class == fast { (p | mask, e) } else { (p, e | mask) }
    })
}

/// `GetLogicalProcessorInformationEx(RelationProcessorCore)`'s records (pure): each core's
/// efficiency class, group and mask (the first group mask of each record). `None` when a record
/// is cut short.
pub fn parse_cores(mut b: &[u8]) -> Option<Vec<(u8, u16, u64)>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let size = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
        if size < 48 || size > b.len() {
            return None;
        }
        let groups = u16::from_le_bytes(b[30..32].try_into().ok()?);
        if groups >= 1 {
            let mask = u64::from_le_bytes(b[32..40].try_into().ok()?);
            let group = u16::from_le_bytes(b[40..42].try_into().ok()?);
            out.push((b[9], group, mask));
        }
        b = &b[size..];
    }
    Some(out)
}

/// One logical processor's times (100 ns units): idle, and kernel + user (kernel holds idle).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub idle: u64,
    pub total: u64,
}

/// The busy share in % of the processors in `mask` between two samples (pure), `None` when the
/// mask is empty or no time passed.
pub fn busy_pct(before: &[CpuTimes], now: &[CpuTimes], mask: u64) -> Option<f64> {
    let (mut idle, mut total) = (0u64, 0u64);
    for (i, (b, n)) in before.iter().zip(now).enumerate().take(64) {
        if mask & (1u64 << i) == 0 {
            continue;
        }
        idle += n.idle.saturating_sub(b.idle);
        total += n.total.saturating_sub(b.total);
    }
    (total > 0).then(|| (100.0 * total.saturating_sub(idle) as f64 / total as f64).clamp(0.0, 100.0))
}

/// The detector (pure): the fast cores full while the efficient ones idle. Needs E cores.
pub fn p_full_e_idle(p: Option<f64>, e: Option<f64>) -> bool {
    matches!((p, e), (Some(p), Some(e)) if p > P_FULL_PCT && e < E_IDLE_PCT)
}

/// One second of the meter.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Second {
    pub p_busy: Option<f64>,
    pub e_busy: Option<f64>,
    pub frames: u64,
    /// Cycles in the second by [`Role::index`].
    pub roles: [u64; 4],
    /// Threads followed by role.
    pub threads: [u32; 4],
    pub process: u64,
}

impl Second {
    pub fn fired(&self) -> bool {
        p_full_e_idle(self.p_busy, self.e_busy)
    }

    fn per_frame(&self, cycles: u64) -> f64 {
        cycles as f64 / self.frames.max(1) as f64
    }

    /// The event's aux (pure): bit 0 fired, bits 1..=14 the frames.
    pub fn aux(&self) -> u16 {
        ((self.frames.min(0x3fff) as u16) << 1) | u16::from(self.fired())
    }

    /// The event's words (pure).
    pub fn words(&self) -> [u64; 4] {
        let mille = |v: Option<f64>| v.map_or(0, |v| (v * 10.0).round() as u64);
        let kilo = |r: Role| (self.per_frame(self.roles[r.index()]) / 1_000.0).round() as u64;
        [
            pack_u32x2(mille(self.p_busy), mille(self.e_busy)),
            self.per_frame(self.process).round() as u64,
            pack_u32x2(kilo(Role::Recording), kilo(Role::Render)),
            pack_u32x2(kilo(Role::Jobs), kilo(Role::Other)),
        ]
    }

    /// The line (pure): `cores: P busy X %, E busy Y %, cycles/frame M per role: ...`.
    pub fn text(&self) -> String {
        let pct = |v: Option<f64>| v.map_or_else(|| "-".to_owned(), |v| format!("{v:.1}"));
        let roles = Role::ALL
            .iter()
            .map(|&r| {
                format!("{} {:.2} ({})", r.name(), self.per_frame(self.roles[r.index()]) / 1e6, self.threads[r.index()])
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "cores: P busy {} %, E busy {} %, frames {}, cycles/frame M per role (threads): {roles}, process {:.2}{}",
            pct(self.p_busy),
            pct(self.e_busy),
            self.frames,
            self.per_frame(self.process) / 1e6,
            if self.fired() { "; P > 90 % while E < 40 %" } else { "" },
        )
    }
}

/// The detector's tally.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Verdicts {
    pub window_fired: u64,
    pub window: u64,
    pub fired: u64,
    pub seconds: u64,
    pub said: bool,
}

impl Verdicts {
    /// Counts one second (pure); returns the verdict event's words when one is due: the first time
    /// it fires, then at the end of each [`VERDICT_EVERY`] window in which it fired.
    pub fn count(&mut self, fired: bool) -> Option<[u64; 4]> {
        self.window += 1;
        self.seconds += 1;
        if fired {
            self.window_fired += 1;
            self.fired += 1;
        }
        let first = fired && !self.said;
        let due = first || (self.window >= VERDICT_EVERY && self.window_fired > 0);
        let words = due.then_some([self.window_fired, self.window, self.fired, self.seconds]);
        if first {
            self.said = true;
        }
        if due || self.window >= VERDICT_EVERY {
            self.window = 0;
            self.window_fired = 0;
        }
        words
    }
}

/// The meter's thread: says what it found (event 977), then samples once a second.
fn run() {
    let cores = sys::cores().unwrap_or_default();
    let (p_mask, e_mask) = class_masks(&cores);
    let mut cpus = sys::cpu_times().unwrap_or_default();
    let logical = cpus.len() as u64;
    let (p_mask, e_mask) = if p_mask == 0 && e_mask == 0 {
        // No core records: every processor read counts as P.
        (if logical >= 64 { u64::MAX } else { (1u64 << logical) - 1 }, 0)
    } else {
        (p_mask, e_mask)
    };
    let (p_n, e_n) = (u64::from(p_mask.count_ones()), u64::from(e_mask.count_ones()));
    tracing::info!(
        p = p_n,
        e = e_n,
        logical,
        p_mask = format_args!("{p_mask:#x}"),
        "amd.core_meter: {CORE_METER} (AMD cards only): P and E busy % and the title threads' cycles a frame, once a second"
    );
    super::super::event(EV_CORE_METER_START, u16::from(e_n > 0), [p_n, e_n, logical, p_mask]);
    let mut frames = crate::frame::current();
    let mut process = sys::process_cycles().unwrap_or(0);
    let mut verdicts = Verdicts::default();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = sys::cpu_times().unwrap_or_default();
        let mut second = Second {
            p_busy: busy_pct(&cpus, &now, p_mask),
            e_busy: busy_pct(&cpus, &now, e_mask),
            ..Second::default()
        };
        cpus = now;
        let f = crate::frame::current();
        second.frames = f.saturating_sub(frames);
        frames = f;
        let p = sys::process_cycles().unwrap_or(process);
        second.process = p.saturating_sub(process);
        process = p;
        {
            let mut threads = THREADS.lock().unwrap_or_else(|e| e.into_inner());
            threads.retain_mut(|t| {
                let handle = t.handle as *mut c_void;
                if let Some(c) = sys::thread_cycles(handle) {
                    second.roles[t.role.index()] += c.saturating_sub(t.last);
                    t.last = c;
                }
                let alive = sys::alive(handle);
                if alive {
                    second.threads[t.role.index()] += 1;
                } else {
                    sys::close(handle);
                }
                alive
            });
        }
        tracing::info!("amd.core_meter: {}", second.text());
        super::super::event(EV_CORE_METER, second.aux(), second.words());
        if let Some(words) = verdicts.count(second.fired()) {
            tracing::info!(
                "amd.core_meter: verdict: P > 90 % while E < 40 % in {} of {} s (run {} of {} s): the fast cores \
                 are full while the efficient ones idle",
                words[0],
                words[1],
                words[2],
                words[3]
            );
            super::super::event(EV_CORE_METER_VERDICT, 1, words);
        }
    }
}

#[cfg(windows)]
mod sys {
    use super::CpuTimes;
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn DuplicateHandle(
            source_process: *mut c_void,
            source: *mut c_void,
            target_process: *mut c_void,
            target: *mut *mut c_void,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetExitCodeThread(thread: *mut c_void, code: *mut u32) -> i32;
        fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> i32;
        fn QueryProcessCycleTime(process: *mut c_void, cycles: *mut u64) -> i32;
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(class: u32, info: *mut c_void, length: u32, returned: *mut u32) -> i32;
    }

    const THREAD_QUERY_LIMITED_INFORMATION: u32 = 0x0800;
    const DUPLICATE_SAME_ACCESS: u32 = 2;
    const STILL_ACTIVE: u32 = 259;
    /// `SystemProcessorPerformanceInformation`.
    const PROCESSOR_PERFORMANCE: u32 = 8;

    /// `SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION` (48 bytes).
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Performance {
        idle: i64,
        kernel: i64,
        user: i64,
        dpc: i64,
        interrupt: i64,
        interrupts: u32,
        _pad: u32,
    }

    pub(super) fn duplicate(thread: *mut c_void) -> Option<*mut c_void> {
        let mut own = std::ptr::null_mut();
        for (access, options) in [(THREAD_QUERY_LIMITED_INFORMATION, 0), (0, DUPLICATE_SAME_ACCESS)] {
            // SAFETY: a thread handle the title was just given, copied within this process.
            let ok = unsafe { DuplicateHandle(GetCurrentProcess(), thread, GetCurrentProcess(), &mut own, access, 0, options) };
            if ok != 0 && !own.is_null() {
                return Some(own);
            }
        }
        None
    }

    pub(super) fn close(handle: *mut c_void) {
        // SAFETY: our own copy, closed once (it leaves the list with it).
        unsafe { CloseHandle(handle) };
    }

    pub(super) fn alive(handle: *mut c_void) -> bool {
        let mut code = 0u32;
        // SAFETY: our own copy of a thread handle and a place for the code.
        let ok = unsafe { GetExitCodeThread(handle, &mut code) };
        ok != 0 && code == STILL_ACTIVE
    }

    pub(super) fn thread_cycles(handle: *mut c_void) -> Option<u64> {
        let mut cycles = 0u64;
        // SAFETY: our own copy of a thread handle and a place for the count.
        (unsafe { QueryThreadCycleTime(handle, &mut cycles) } != 0).then_some(cycles)
    }

    pub(super) fn process_cycles() -> Option<u64> {
        let mut cycles = 0u64;
        // SAFETY: this process's pseudo handle and a place for the count.
        (unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut cycles) } != 0).then_some(cycles)
    }

    pub(super) fn cpu_times() -> Option<Vec<CpuTimes>> {
        let mut rows = [Performance::default(); 64];
        let mut returned = 0u32;
        // SAFETY: the buffer and its byte length describe writable memory.
        let status = unsafe {
            NtQuerySystemInformation(
                PROCESSOR_PERFORMANCE,
                rows.as_mut_ptr().cast(),
                size_of_val(&rows) as u32,
                &mut returned,
            )
        };
        if status < 0 {
            return None;
        }
        let n = (returned as usize / size_of::<Performance>()).min(rows.len());
        Some(
            rows[..n]
                .iter()
                .map(|r| CpuTimes { idle: r.idle.max(0) as u64, total: (r.kernel.max(0) + r.user.max(0)) as u64 })
                .collect(),
        )
    }

    pub(super) fn cores() -> Option<Vec<(u8, u16, u64)>> {
        use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};
        let mut len = 0u32;
        // SAFETY: a size query only.
        unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
        if len == 0 || len > 1024 * 1024 {
            return None;
        }
        let mut words = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: an aligned buffer of at least the length the first call gave.
        if unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, words.as_mut_ptr().cast(), &mut len) } == 0 {
            return None;
        }
        let bytes = words.into_iter().flat_map(u64::to_le_bytes).take(len as usize).collect::<Vec<_>>();
        super::parse_cores(&bytes)
    }
}

#[cfg(not(windows))]
mod sys {
    use super::CpuTimes;
    use std::ffi::c_void;
    pub(super) fn duplicate(_: *mut c_void) -> Option<*mut c_void> {
        None
    }
    pub(super) fn close(_: *mut c_void) {}
    pub(super) fn alive(_: *mut c_void) -> bool {
        false
    }
    pub(super) fn thread_cycles(_: *mut c_void) -> Option<u64> {
        None
    }
    pub(super) fn process_cycles() -> Option<u64> {
        None
    }
    pub(super) fn cpu_times() -> Option<Vec<CpuTimes>> {
        None
    }
    pub(super) fn cores() -> Option<Vec<(u8, u16, u64)>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_does_nothing_unless_asked_on_an_amd_card() {
        // Not an AMD card: the switch is off whatever is asked.
        assert!(!super::super::super::on_for(true, false));
        // Unset in the tests, on both cards: no handle copied, no thread started.
        assert!(std::env::var_os(CORE_METER).is_none());
        let fake = 0x7fff_0020_usize as *mut c_void;
        for amd in [false, true] {
            super::super::super::test_card(amd, || thread_made(fake, Role::Recording));
        }
        assert!(THREADS.lock().unwrap().is_empty());
        assert!(!STARTED.load(Relaxed));
        assert!(CORE_METER.starts_with(super::super::super::PREFIX));
        for code in [EV_CORE_METER, EV_CORE_METER_START, EV_CORE_METER_VERDICT] {
            assert!(super::super::super::plan_code(code));
            assert!(![970, 971, 972, 973, 974].contains(&code));
        }
    }

    #[test]
    fn p_and_e_masks_come_from_the_efficiency_class() {
        // A hybrid part: two P cores with two threads each, four E cores.
        let cores = [(1, 0, 0b11), (1, 0, 0b1100), (0, 0, 1 << 4), (0, 0, 1 << 5), (0, 0, 1 << 6), (0, 0, 1 << 7)];
        assert_eq!(class_masks(&cores), (0b1111, 0b1111_0000));
        // One class: every core is P.
        assert_eq!(class_masks(&[(0, 0, 0b11), (0, 0, 0b1100)]), (0b1111, 0));
        // Other groups are left out.
        assert_eq!(class_masks(&[(1, 1, 0b1), (0, 0, 0b10)]), (0b10, 0));
        assert_eq!(class_masks(&[]), (0, 0));
        let mut row = [0u8; 48];
        row[4] = 48;
        row[9] = 1;
        row[30] = 1;
        row[32] = 0b11;
        let mut two = row.to_vec();
        two.extend_from_slice(&row);
        two[48 + 9] = 0;
        two[48 + 32] = 0b1100;
        assert_eq!(parse_cores(&two), Some(vec![(1, 0, 0b11), (0, 0, 0b1100)]));
        assert_eq!(parse_cores(&row[..40]), None);
    }

    #[test]
    fn busy_share_and_the_detector() {
        let before = [CpuTimes { idle: 0, total: 0 }; 4];
        let now = [
            CpuTimes { idle: 5, total: 100 },
            CpuTimes { idle: 5, total: 100 },
            CpuTimes { idle: 80, total: 100 },
            CpuTimes { idle: 70, total: 100 },
        ];
        assert_eq!(busy_pct(&before, &now, 0b11), Some(95.0));
        assert_eq!(busy_pct(&before, &now, 0b1100), Some(25.0));
        assert_eq!(busy_pct(&before, &now, 0), None);
        assert_eq!(busy_pct(&before, &before, 0b1), None);
        assert!(p_full_e_idle(Some(95.0), Some(25.0)));
        assert!(!p_full_e_idle(Some(90.0), Some(25.0)));
        assert!(!p_full_e_idle(Some(95.0), Some(40.0)));
        assert!(!p_full_e_idle(Some(95.0), None), "no E cores: never fires");
    }

    #[test]
    fn the_seconds_line_and_words() {
        let s = Second {
            p_busy: Some(95.0),
            e_busy: Some(25.0),
            frames: 50,
            roles: [100_000_000, 50_000_000, 250_000_000, 5_000_000],
            threads: [8, 2, 26, 3],
            process: 1_000_000_000,
        };
        assert!(s.fired());
        assert_eq!(s.aux(), 50 << 1 | 1);
        assert_eq!(s.words(), [pack_u32x2(950, 250), 20_000_000, pack_u32x2(2_000, 1_000), pack_u32x2(5_000, 100)]);
        assert_eq!(
            s.text(),
            "cores: P busy 95.0 %, E busy 25.0 %, frames 50, cycles/frame M per role (threads): recording 2.00 (8), \
             render 1.00 (2), jobs 5.00 (26), other 0.10 (3), process 20.00; P > 90 % while E < 40 %"
        );
        let quiet = Second { p_busy: Some(50.0), ..Second::default() };
        assert_eq!(quiet.aux(), 0);
        assert!(quiet.text().starts_with("cores: P busy 50.0 %, E busy - %, frames 0,"));
    }

    #[test]
    fn verdicts_say_at_the_first_fire_and_then_once_a_minute() {
        let mut v = Verdicts::default();
        assert_eq!(v.count(false), None);
        assert_eq!(v.count(true), Some([1, 2, 1, 2]));
        // The rest of the window: no line until the minute ends.
        for _ in 0..(VERDICT_EVERY - 1) {
            assert_eq!(v.count(true), None);
        }
        assert_eq!(v.count(true), Some([VERDICT_EVERY, VERDICT_EVERY, VERDICT_EVERY + 1, VERDICT_EVERY + 2]));
        // A quiet minute says nothing.
        for _ in 0..VERDICT_EVERY {
            assert_eq!(v.count(false), None);
        }
    }
}
