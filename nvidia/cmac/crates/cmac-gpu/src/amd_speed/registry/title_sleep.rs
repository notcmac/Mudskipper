//! sc-everything-06 (2026-12-26, the AMD speed plan's registry lane): the title's `Sleep` calls by
//! the role of the thread that made them, and a high-resolution sleep for them on AMD cards.
//!
//! The title's `Sleep(n)` (cmac-hle `modules::waits`, through [`crate::framewaits::title_sleep`])
//! sleeps whole periods of the system timer: at the 1 ms period a `Sleep(2)` takes about 2.7 ms
//! [measured by the finding's log]. Whether that costs a frame depends on which thread sleeps.
//!
//! - Step 1, the role tag: with `CMAC_CARD_TIMES` and `CMAC_AMD_W0_COUNTERS` on an AMD card, each
//!   title `Sleep` is counted by its place in the title and the role of the thread that made it
//!   (recording, render, jobs, other, as the thread roles of cmac-hle `placement::roles` saw it
//!   made; "unknown" for a thread made elsewhere). Each card-times report logs
//!   `amd.title_sleep_role: title sleep: site, ms asked, ms taken, role ...` and records event 712
//!   for the heaviest rows.
//! - Step 2, [`HIRES_SLEEP`] (`CMAC_AMD_HIRES_SLEEP`, AMD cards only, off by default): a title
//!   `Sleep(n)` with `n` in 1..=[`HIRES_MOST_MS`] on a thread of the roles in
//!   [`HIRES_SLEEP_ROLES`] (default: the frame path, recording and render) waits on a per-thread
//!   high-resolution waitable timer for `n` ms instead (the frame pacer's timer, `frame.rs`'s
//!   `timer` module, copied: that file is another lane's). Every 10 s while it serves it logs
//!   `amd.hires_sleep: hires sleep: calls N, avg over-sleep X us ...` and records event 713.
//!
//! Neither changes what the card draws. Off (the default, and always on another card) a title
//! `Sleep` costs one switch check more ([`sleep`]), the role map stays empty ([`thread_made`]),
//! and the call is today's.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use super::core_meter::Role;

/// Step 2's switch: the title's short sleeps on a high-resolution timer, AMD cards only.
pub const HIRES_SLEEP: &str = "CMAC_AMD_HIRES_SLEEP";

/// The roles [`HIRES_SLEEP`] serves: `all`, or a list of `recording`, `render`, `jobs`, `other`,
/// `unknown` (commas or spaces). Unset or unreadable: recording and render (the frame path).
pub const HIRES_SLEEP_ROLES: &str = "CMAC_AMD_HIRES_SLEEP_ROLES";

/// The switch, one atomic load a call once the host device is made.
pub static HIRES: super::super::Switch = super::super::Switch::new(HIRES_SLEEP);

/// The longest `Sleep` the timer serves; a longer one (and `INFINITE`) is the system's.
pub const HIRES_MOST_MS: u32 = 100;

/// Black-box code 712 `RegistryTitleSleepRole` (`amd.title_sleep_role`): one row of the role
/// tag's report (the heaviest [`EVENT_ROWS`]). aux: the role ([`role_code`]: 0 recording, 1
/// render, 2 jobs, 3 other, 4 unknown); p0 the place (offset in the title's image + 1; 0 further
/// places), p1 calls, p2 microseconds taken in all, p3 the most ms asked.
pub const EV_TITLE_SLEEP_ROLE: u16 = 712;

/// Black-box code 713 `RegistryHiresSleep` (`amd.hires_sleep`): [`HIRES_SLEEP`]'s last 10 s.
/// aux: the roles served ([`roles_mask`] bits); p0 calls served, p1 the mean over-sleep in
/// microseconds (taken less asked), p2 the most over-sleep in microseconds, p3 calls left to the
/// system's sleep (no timer on the thread).
pub const EV_HIRES_SLEEP: u16 = 713;

/// Rows of the role tag's report recorded as events.
pub const EVENT_ROWS: usize = 8;

/// Seconds between two of the hires sleep's lines.
const HIRES_EVERY: Duration = Duration::from_secs(10);

/// Roles counted, the last being "unknown" (a thread the thread roles did not see made).
const ROLES: usize = 5;

/// A role's index (0..=3), or 4 for unknown: the event's aux.
pub const fn role_code(role: Option<Role>) -> usize {
    match role {
        Some(Role::Recording) => 0,
        Some(Role::Render) => 1,
        Some(Role::Jobs) => 2,
        Some(Role::Other) => 3,
        None => 4,
    }
}

fn role_name(code: usize) -> &'static str {
    match code {
        0 => "recording",
        1 => "render",
        2 => "jobs",
        3 => "other",
        _ => "unknown",
    }
}

/// [`HIRES_SLEEP_ROLES`]'s roles as bits of [`role_code`] (pure). Unset or unreadable: recording
/// and render.
pub fn roles_mask(raw: Option<&str>) -> u16 {
    const FRAME_PATH: u16 = 0b11;
    let Some(raw) = raw.map(str::trim).filter(|r| !r.is_empty()) else {
        return FRAME_PATH;
    };
    if raw.eq_ignore_ascii_case("all") {
        return (1 << ROLES) - 1;
    }
    let mut mask = 0;
    for word in raw.split([',', ' ', ';']).filter(|w| !w.is_empty()) {
        let Some(code) = (0..ROLES).find(|&c| role_name(c).eq_ignore_ascii_case(word)) else {
            return FRAME_PATH;
        };
        mask |= 1 << code;
    }
    if mask == 0 { FRAME_PATH } else { mask }
}

fn served_roles() -> u16 {
    static MASK: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *MASK.get_or_init(|| {
        let raw = std::env::var(HIRES_SLEEP_ROLES).ok();
        let mask = roles_mask(raw.as_deref());
        let names: Vec<&str> = (0..ROLES).filter(|c| mask & (1 << c) != 0).map(role_name).collect();
        tracing::info!(
            roles = %names.join(", "),
            most_ms = HIRES_MOST_MS,
            "amd.hires_sleep: {HIRES_SLEEP} (AMD cards only): the title's Sleep(1..={HIRES_MOST_MS}) on these threads \
             waits on a high-resolution timer ({HIRES_SLEEP_ROLES})"
        );
        mudskipper_blackbox::set_meta("amd.hires_sleep", &names.join(","));
        mask
    })
}

/// Whether [`HIRES_SLEEP`] serves a `Sleep(ms)` on a thread of `role` (pure): the switch on, `ms`
/// in 1..=[`HIRES_MOST_MS`], and the role in `mask`.
pub const fn hires_plan(on: bool, ms: u32, role: Option<Role>, mask: u16) -> bool {
    on && ms >= 1 && ms <= HIRES_MOST_MS && mask & (1 << role_code(role)) != 0
}

/// Threads the thread roles saw made, by thread id; filled only while the tag or the switch is on.
static ROLE_OF: Mutex<Option<HashMap<u32, Role>>> = Mutex::new(None);

/// Whether the tag can be on (card times and the counters, both read once).
fn tag_on() -> bool {
    crate::cardzones::times() && super::super::w0::on()
}

/// A title thread was made with `role` (cmac-hle `placement::roles::made`; `None`: not one of the
/// title's start wrapper, so its id is forgotten). Off: one switch check and the counters' check.
pub fn thread_made(thread: *mut c_void, role: Option<Role>) {
    if thread.is_null() || !(HIRES.on() || tag_on()) {
        return;
    }
    let Some(id) = sys::thread_id(thread) else { return };
    let mut map = ROLE_OF.lock().unwrap_or_else(|e| e.into_inner());
    match role {
        Some(role) => {
            map.get_or_insert_with(HashMap::new).insert(id, role);
        }
        None => {
            if let Some(map) = map.as_mut() {
                map.remove(&id);
            }
        }
    }
}

thread_local! {
    /// This thread's role once found (`role_code + 1`; 0 not found yet), and the sleeps since the
    /// last look (a thread may sleep before its maker has given its role).
    static MINE: Cell<(u8, u8)> = const { Cell::new((0, 0)) };
}

/// Looks again for a thread not found after this many of its sleeps.
const LOOK_EVERY: u8 = 64;

/// The calling thread's role (`None`: unknown).
fn my_role() -> Option<Role> {
    let (found, since) = MINE.get();
    if found != 0 {
        return Some(Role::ALL[usize::from(found - 1)]);
    }
    if since != 0 {
        MINE.set((0, (since + 1) % LOOK_EVERY));
        return None;
    }
    let role = ROLE_OF
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|map| map.get(&sys::current_thread_id()).copied());
    match role {
        Some(role) => MINE.set((role_code(Some(role)) as u8 + 1, 0)),
        None => MINE.set((0, 1)),
    }
    role
}

/// The title's `Sleep(ms)`, `sleep` being the system's call: on a high-resolution timer when
/// [`HIRES_SLEEP`] serves it ([`hires_plan`]), else `sleep()`. Off: one switch check, then
/// `sleep()` as before.
#[inline]
pub fn sleep(ms: u32, sleep: impl FnOnce()) {
    if !HIRES.on() {
        return sleep();
    }
    hires(ms, sleep);
}

#[inline(never)]
fn hires(ms: u32, sleep: impl FnOnce()) {
    let mask = served_roles();
    if !hires_plan(true, ms, my_role(), mask) {
        return sleep();
    }
    let began = Instant::now();
    if !sys::hires_wait(Duration::from_millis(u64::from(ms))) {
        FALLBACK.fetch_add(1, Relaxed);
        return sleep();
    }
    let over = began.elapsed().as_micros().saturating_sub(u128::from(ms) * 1000) as u64;
    HIRES_SUMS[0].fetch_add(1, Relaxed);
    HIRES_SUMS[1].fetch_add(over, Relaxed);
    HIRES_SUMS[2].fetch_max(over, Relaxed);
    hires_line(mask, began);
}

/// Since the last line: calls served, their over-sleep in microseconds, the most.
static HIRES_SUMS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Since the last line: calls left to the system's sleep.
static FALLBACK: AtomicU64 = AtomicU64::new(0);
/// When the last line was due, in ms since [`epoch`].
static HIRES_LAST_MS: AtomicU64 = AtomicU64::new(0);

fn epoch() -> Instant {
    static FIRST: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *FIRST.get_or_init(Instant::now)
}

/// The hires sleep's line (pure): calls, mean and most over-sleep, fallbacks.
pub fn hires_text(calls: u64, over_us: u64, most_us: u64, fallback: u64) -> String {
    format!(
        "hires sleep: calls {calls}, avg over-sleep {} us, most {most_us} us, left to the system's sleep {fallback}",
        over_us.checked_div(calls).unwrap_or(0)
    )
}

fn hires_line(mask: u16, now: Instant) {
    let at = now.saturating_duration_since(epoch()).as_millis() as u64;
    let last = HIRES_LAST_MS.load(Relaxed);
    if at < last + HIRES_EVERY.as_millis() as u64
        || HIRES_LAST_MS.compare_exchange(last, at, Relaxed, Relaxed).is_err()
    {
        return;
    }
    let [calls, over, most] = HIRES_SUMS.each_ref().map(|c| c.swap(0, Relaxed));
    let fallback = FALLBACK.swap(0, Relaxed);
    tracing::info!("amd.hires_sleep: {}", hires_text(calls, over, most, fallback));
    super::super::event(EV_HIRES_SLEEP, mask, [calls, over.checked_div(calls).unwrap_or(0), most, fallback]);
}

/// The tag's places at most, and one more that sums the rest (its `at` stays 0).
const PLACES: usize = 64;

/// A place (offset + 1; 0 none yet) and per role: calls, nanoseconds taken, the most ms asked.
struct Place {
    at: AtomicUsize,
    sums: [[AtomicU64; 3]; ROLES],
}

static TAGS: [Place; PLACES + 1] =
    [const { Place { at: AtomicUsize::new(0), sums: [const { [const { AtomicU64::new(0) }; 3] }; ROLES] } }; PLACES + 1];

fn place(key: usize) -> &'static [[AtomicU64; 3]; ROLES] {
    for place in &TAGS[..PLACES] {
        let at = match place.at.load(Relaxed) {
            0 => place.at.compare_exchange(0, key, Relaxed, Relaxed).err().unwrap_or(key),
            at => at,
        };
        if at == key {
            return &place.sums;
        }
    }
    &TAGS[PLACES].sums
}

/// The role tag's start for one title `Sleep` (inside `framewaits::title_sleep`, which runs only
/// with `CMAC_CARD_TIMES`): `Some` with the thread's role code when the tag is on.
#[inline]
pub fn tag() -> Option<usize> {
    if !super::super::w0::on() {
        return None;
    }
    Some(role_code(my_role()))
}

/// The tagged `Sleep(ms)` from `key` (the place + 1) took `ns`.
pub fn tagged(role: usize, key: usize, ms: u32, ns: u64) {
    let sums = &place(key)[role.min(ROLES - 1)];
    sums[0].fetch_add(1, Relaxed);
    sums[1].fetch_add(ns, Relaxed);
    sums[2].fetch_max(u64::from(ms), Relaxed);
}

/// One row of the tag's report: place (offset + 1, 0 the rest), role code, calls, ns, most ms.
pub type Row = (usize, usize, u64, u64, u64);

/// The tag's line (pure): the heaviest rows first, `frames` the report's.
pub fn tag_text(rows: &[Row], frames: f64) -> String {
    let frames = frames.max(1.0);
    let named: Vec<String> = rows
        .iter()
        .take(16)
        .map(|&(at, role, calls, ns, most)| {
            let site = match at {
                0 => "further places".to_owned(),
                1 => "below the title's image".to_owned(),
                at => format!("+{:#x}", at - 1),
            };
            format!(
                "site {site}, ms asked {most}, ms taken {:.3}, role {}, calls {:.2}/frame",
                ns as f64 / 1e6 / calls.max(1) as f64,
                role_name(role),
                calls as f64 / frames
            )
        })
        .collect();
    format!("title sleep: over {frames:.0} frames (heaviest first): {}", named.join("; "))
}

/// Behind `framewaits::report`: the tag's rows since the last report, logged and recorded. Nothing
/// when the tag counted none.
pub fn report(frames: f64) {
    let mut rows: Vec<Row> = Vec::new();
    for place in &TAGS {
        for (role, sums) in place.sums.iter().enumerate() {
            let [calls, ns, most] = sums.each_ref().map(|c| c.swap(0, Relaxed));
            if calls > 0 {
                rows.push((place.at.load(Relaxed), role, calls, ns, most));
            }
        }
    }
    if rows.is_empty() {
        return;
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.3));
    let text = tag_text(&rows, frames);
    tracing::info!("amd.title_sleep_role: {text}");
    mudskipper_blackbox::set_meta("amd.title_sleep_role", &text);
    for &(at, role, calls, ns, most) in rows.iter().take(EVENT_ROWS) {
        super::super::event(EV_TITLE_SLEEP_ROLE, role as u16, [at as u64, calls, ns / 1000, most]);
    }
}

#[cfg(windows)]
mod sys {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThreadId, GetThreadId,
        INFINITE, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForSingleObject,
    };

    pub(super) fn thread_id(thread: *mut c_void) -> Option<u32> {
        // SAFETY: a thread handle the title was just given; 0 is returned for a bad one.
        let id = unsafe { GetThreadId(thread as HANDLE) };
        (id != 0).then_some(id)
    }

    pub(super) fn current_thread_id() -> u32 {
        // SAFETY: no arguments.
        unsafe { GetCurrentThreadId() }
    }

    /// A high-resolution waitable timer (as `frame.rs`'s `timer::WaitableTimer`).
    struct Timer(HANDLE);

    impl Drop for Timer {
        fn drop(&mut self) {
            // SAFETY: an owned valid timer handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    thread_local! {
        static TIMER: RefCell<Option<Option<Timer>>> = const { RefCell::new(None) };
    }

    /// Waits `wait` on this thread's timer (made once); false when there is none or it failed.
    pub(super) fn hires_wait(wait: Duration) -> bool {
        TIMER
            .try_with(|cell| {
                let mut slot = cell.borrow_mut();
                let timer = slot.get_or_insert_with(|| {
                    // SAFETY: an anonymous high-resolution timer; null is handled.
                    let handle = unsafe {
                        CreateWaitableTimerExW(
                            std::ptr::null(),
                            std::ptr::null(),
                            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                            TIMER_ALL_ACCESS,
                        )
                    };
                    (!handle.is_null()).then_some(Timer(handle))
                });
                let Some(timer) = timer.as_ref() else { return false };
                let due = -((wait.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64);
                // SAFETY: a valid timer handle and a valid `due`.
                if unsafe { SetWaitableTimer(timer.0, &due, 0, None, std::ptr::null(), 0) } == 0 {
                    return false;
                }
                // SAFETY: the timer armed above.
                unsafe { WaitForSingleObject(timer.0, INFINITE) == WAIT_OBJECT_0 }
            })
            .unwrap_or(false)
    }
}

#[cfg(not(windows))]
mod sys {
    use std::ffi::c_void;
    use std::time::Duration;

    pub(super) fn thread_id(_thread: *mut c_void) -> Option<u32> {
        None
    }

    pub(super) fn current_thread_id() -> u32 {
        0
    }

    pub(super) fn hires_wait(_wait: Duration) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_and_on_another_card_the_sleep_is_the_systems_and_nothing_is_kept() {
        use super::super::super::{PREFIX, on_for, plan_code, test_card, w0};
        // Unset in the tests: the switch and the counters are off on both cards.
        assert!(std::env::var_os(HIRES_SLEEP).is_none());
        for amd in [false, true] {
            test_card(amd, || {
                assert!(!HIRES.on());
                assert!(!w0::on());
                assert_eq!(tag(), None);
                let mut called = 0;
                sleep(2, || called += 1);
                sleep(0, || called += 1);
                sleep(u32::MAX, || called += 1);
                assert_eq!(called, 3, "every sleep is the system's, once");
                thread_made(std::ptr::dangling_mut(), Some(Role::Render));
            });
        }
        assert!(ROLE_OF.lock().unwrap().is_none(), "off: no thread's role kept");
        assert_eq!(HIRES_SUMS.each_ref().map(|c| c.load(Relaxed)), [0; 3]);
        assert_eq!(FALLBACK.load(Relaxed), 0);
        // Another card: never on, whatever is asked.
        assert!(!on_for(true, false));
        assert!(!hires_plan(false, 2, Some(Role::Render), u16::MAX));
        assert!(HIRES_SLEEP.starts_with(PREFIX) && HIRES_SLEEP_ROLES.starts_with(PREFIX));
        assert!(plan_code(EV_TITLE_SLEEP_ROLE) && plan_code(EV_HIRES_SLEEP));
        assert_ne!(EV_TITLE_SLEEP_ROLE, EV_HIRES_SLEEP);
        // No tagged rows: no line, no event.
        report(60.0);
    }

    #[test]
    fn the_timer_serves_short_sleeps_on_the_frame_path_only() {
        let frame = roles_mask(None);
        assert_eq!(frame, 0b11);
        assert!(hires_plan(true, 1, Some(Role::Recording), frame));
        assert!(hires_plan(true, 2, Some(Role::Render), frame));
        assert!(hires_plan(true, HIRES_MOST_MS, Some(Role::Render), frame));
        assert!(!hires_plan(true, 0, Some(Role::Render), frame), "Sleep(0) is a yield");
        assert!(!hires_plan(true, HIRES_MOST_MS + 1, Some(Role::Render), frame));
        assert!(!hires_plan(true, u32::MAX, Some(Role::Render), frame), "INFINITE stays");
        assert!(!hires_plan(true, 2, Some(Role::Jobs), frame), "the jobs and the mixer keep theirs");
        assert!(!hires_plan(true, 2, None, frame));
        assert_eq!(roles_mask(Some("all")), 0b1_1111);
        assert_eq!(roles_mask(Some("jobs, unknown")), 0b1_0100);
        assert_eq!(roles_mask(Some("Render")), 0b10);
        assert_eq!(roles_mask(Some("render,zz")), frame);
        assert_eq!(roles_mask(Some("  ")), frame);
        assert!(hires_plan(true, 2, None, roles_mask(Some("all"))));
    }

    #[test]
    fn the_lines_say_site_ms_and_role() {
        assert_eq!(
            tag_text(&[(0x1235, 1, 120, 324_000_000, 2), (0, 4, 10, 10_000_000, 1)], 60.0),
            "title sleep: over 60 frames (heaviest first): site +0x1234, ms asked 2, ms taken 2.700, role render, \
             calls 2.00/frame; site further places, ms asked 1, ms taken 1.000, role unknown, calls 0.17/frame"
        );
        assert_eq!(
            hires_text(400, 20_000, 180, 0),
            "hires sleep: calls 400, avg over-sleep 50 us, most 180 us, left to the system's sleep 0"
        );
        assert_eq!(hires_text(0, 0, 0, 3), "hires sleep: calls 0, avg over-sleep 0 us, most 0 us, left to the system's sleep 3");
        assert_eq!([role_code(Some(Role::Recording)), role_code(Some(Role::Other)), role_code(None)], [0, 3, 4]);
    }

    #[cfg(windows)]
    #[test]
    fn the_timer_waits_on_this_thread() {
        assert!(sys::hires_wait(Duration::from_millis(1)));
        assert_ne!(sys::current_thread_id(), 0);
    }
}
