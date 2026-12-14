//! The title's waits, timed by kind while F2 records, for the busiest
//! thread's part of each frame line (`mudskipper_gpu::titlewaits`,
//! `MUD_REC_TITLE_WAITS`; on unless `0` or `off`; added 2026-12-14).
//!
//! Each call goes to the system's own as the title made it; while F2
//! records it is timed on the calling thread ([`mudskipper_gpu::titlewaits`]
//! says what was waited for). With F2 off a call costs one load more. A
//! critical section or slim lock taken at once (`TryEnterCriticalSection`,
//! `TryAcquireSRWLock*` first) is no wait and is not timed. `SetEvent`,
//! `ReleaseSemaphore` and `ReleaseMutex` note which thread set the object
//! last; the calls that make events, semaphores and mutexes note what the
//! handle is. `Sleep` is said by its place in the title: in its GPU fence
//! wait (title+0x4fb0ad0 to +0x4fb0e90, the `Sleep(0)` of the frame's
//! "two frames in flight" throttle and the `Sleep(1)` of the other form) it
//! is a GPU fence wait; it also goes through `MUD_FRAME_WAITS`' count of the
//! sleeps by place (`mudskipper_gpu::framewaits::title_sleep`), which the
//! `waits` module's `Sleep` makes with this module off.
#![allow(non_snake_case)]

use mudskipper_gpu::titlewaits::{self as tw, Kind};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading as host;

use crate::{HleModule, hle_export, runtime};

type Attributes = *const windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

/// The title's GPU fence wait: its `Sleep` calls from here are fence waits.
const FENCE_WAIT: std::ops::Range<usize> = 0x4fb0ad0..0x4fb0e90;

/// The kind of a `Sleep` called from `place` in the title.
fn sleep_kind(place: usize) -> Kind {
    if FENCE_WAIT.contains(&place) { Kind::Fence } else { Kind::Sleep }
}

pub extern "system" fn WaitForSingleObject(handle: HANDLE, ms: u32) -> u32 {
    // (A look that does not wait is not timed.)
    let wait = if ms != 0 { tw::begin_handle(handle as usize) } else { None };
    // SAFETY: as the title asked.
    let out = unsafe { host::WaitForSingleObject(handle, ms) };
    if let Some(wait) = wait {
        tw::end(wait);
    }
    out
}

pub extern "system" fn WaitForSingleObjectEx(handle: HANDLE, ms: u32, alertable: i32) -> u32 {
    let wait = if ms != 0 { tw::begin_handle(handle as usize) } else { None };
    // SAFETY: as the title asked.
    let out = unsafe { host::WaitForSingleObjectEx(handle, ms, alertable) };
    if let Some(wait) = wait {
        tw::end(wait);
    }
    out
}

/// The first handle of a wait for several, which says its kind.
fn first(count: u32, handles: *const HANDLE) -> usize {
    if count == 0 || handles.is_null() {
        return 0;
    }
    // SAFETY: the title's array of `count` handles.
    unsafe { *handles as usize }
}

pub extern "system" fn WaitForMultipleObjects(count: u32, handles: *const HANDLE, all: i32, ms: u32) -> u32 {
    let wait = if ms != 0 { tw::begin_handle(first(count, handles)) } else { None };
    // SAFETY: as the title asked.
    let out = unsafe { host::WaitForMultipleObjects(count, handles, all, ms) };
    if let Some(wait) = wait {
        tw::end(wait);
    }
    out
}

pub extern "system" fn WaitForMultipleObjectsEx(count: u32, handles: *const HANDLE, all: i32, ms: u32, alertable: i32) -> u32 {
    let wait = if ms != 0 { tw::begin_handle(first(count, handles)) } else { None };
    // SAFETY: as the title asked.
    let out = unsafe { host::WaitForMultipleObjectsEx(count, handles, all, ms, alertable) };
    if let Some(wait) = wait {
        tw::end(wait);
    }
    out
}

/// `Sleep(ms)`: the return address is the place, and it is on the stack
/// only here, before any frame of ours.
#[unsafe(naked)]
extern "system" fn Sleep(_ms: u32) {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym sleep_from)
}

/// `Sleep(ms)` called from `caller`.
extern "system" fn sleep_from(ms: u32, caller: usize) {
    // An offset past the image's end is a caller above the title, and
    // reads as one.
    let place = runtime::main_image().and_then(|base| caller.checked_sub(base)).unwrap_or(0);
    tw::timed(sleep_kind(place), tw::place(place), || {
        // SAFETY: plain wait.
        mudskipper_gpu::framewaits::title_sleep(place, ms, || unsafe { host::Sleep(ms) })
    });
}

pub extern "system" fn SleepEx(ms: u32, alertable: i32) -> u32 {
    // SAFETY: as the title asked.
    tw::timed(Kind::Sleep, 0, || unsafe { host::SleepEx(ms, alertable) })
}

pub extern "system" fn SwitchToThread() -> i32 {
    // SAFETY: as the title asked.
    tw::timed(Kind::Sleep, 0, || unsafe { host::SwitchToThread() })
}

pub extern "system" fn EnterCriticalSection(section: *mut host::CRITICAL_SECTION) {
    // SAFETY (all three): the title's critical section, as it asked.
    if !tw::armed() {
        return unsafe { host::EnterCriticalSection(section) };
    }
    if unsafe { host::TryEnterCriticalSection(section) } != 0 {
        return;
    }
    tw::timed(Kind::Lock, section as usize, || unsafe { host::EnterCriticalSection(section) });
}

pub extern "system" fn AcquireSRWLockExclusive(lock: *mut host::SRWLOCK) {
    // SAFETY (all three): the title's lock, as it asked.
    if !tw::armed() {
        return unsafe { host::AcquireSRWLockExclusive(lock) };
    }
    if !unsafe { host::TryAcquireSRWLockExclusive(lock) } {
        tw::timed(Kind::Lock, lock as usize, || unsafe { host::AcquireSRWLockExclusive(lock) });
    }
}

pub extern "system" fn AcquireSRWLockShared(lock: *mut host::SRWLOCK) {
    // SAFETY (all three): the title's lock, as it asked.
    if !tw::armed() {
        return unsafe { host::AcquireSRWLockShared(lock) };
    }
    if !unsafe { host::TryAcquireSRWLockShared(lock) } {
        tw::timed(Kind::Lock, lock as usize, || unsafe { host::AcquireSRWLockShared(lock) });
    }
}

pub extern "system" fn SleepConditionVariableCS(variable: *mut host::CONDITION_VARIABLE, section: *mut host::CRITICAL_SECTION, ms: u32) -> i32 {
    // SAFETY: as the title asked.
    tw::timed(Kind::Lock, variable as usize, || unsafe { host::SleepConditionVariableCS(variable, section, ms) })
}

pub extern "system" fn SleepConditionVariableSRW(variable: *mut host::CONDITION_VARIABLE, lock: *mut host::SRWLOCK, ms: u32, flags: u32) -> i32 {
    // SAFETY: as the title asked.
    tw::timed(Kind::Lock, variable as usize, || unsafe { host::SleepConditionVariableSRW(variable, lock, ms, flags) })
}

pub extern "system" fn SetEvent(event: HANDLE) -> i32 {
    tw::signalled(event as usize, Kind::Event);
    // SAFETY: as the title asked.
    unsafe { host::SetEvent(event) }
}

pub extern "system" fn ReleaseSemaphore(semaphore: HANDLE, count: i32, previous: *mut i32) -> i32 {
    tw::signalled(semaphore as usize, Kind::Semaphore);
    // SAFETY: as the title asked.
    unsafe { host::ReleaseSemaphore(semaphore, count, previous) }
}

pub extern "system" fn ReleaseMutex(mutex: HANDLE) -> i32 {
    tw::signalled(mutex as usize, Kind::Lock);
    // SAFETY: as the title asked.
    unsafe { host::ReleaseMutex(mutex) }
}

/// `made`, a handle of `kind`, noted.
fn made(made: HANDLE, kind: Kind) -> HANDLE {
    tw::tag(made as usize, kind);
    made
}

// SAFETY (the makers below): each the system's own with the title's
// arguments; the handle is only noted.
pub extern "system" fn CreateEventA(attributes: Attributes, manual: i32, initial: i32, name: *const u8) -> HANDLE {
    made(unsafe { host::CreateEventA(attributes, manual, initial, name) }, Kind::Event)
}

pub extern "system" fn CreateEventW(attributes: Attributes, manual: i32, initial: i32, name: *const u16) -> HANDLE {
    made(unsafe { host::CreateEventW(attributes, manual, initial, name) }, Kind::Event)
}

pub extern "system" fn CreateEventExA(attributes: Attributes, name: *const u8, flags: u32, access: u32) -> HANDLE {
    made(unsafe { host::CreateEventExA(attributes, name, flags, access) }, Kind::Event)
}

pub extern "system" fn CreateEventExW(attributes: Attributes, name: *const u16, flags: u32, access: u32) -> HANDLE {
    made(unsafe { host::CreateEventExW(attributes, name, flags, access) }, Kind::Event)
}

pub extern "system" fn CreateSemaphoreA(attributes: Attributes, initial: i32, most: i32, name: *const u8) -> HANDLE {
    made(unsafe { host::CreateSemaphoreA(attributes, initial, most, name) }, Kind::Semaphore)
}

pub extern "system" fn CreateSemaphoreW(attributes: Attributes, initial: i32, most: i32, name: *const u16) -> HANDLE {
    made(unsafe { host::CreateSemaphoreW(attributes, initial, most, name) }, Kind::Semaphore)
}

pub extern "system" fn CreateSemaphoreExA(attributes: Attributes, initial: i32, most: i32, name: *const u8, flags: u32, access: u32) -> HANDLE {
    made(unsafe { host::CreateSemaphoreExA(attributes, initial, most, name, flags, access) }, Kind::Semaphore)
}

pub extern "system" fn CreateSemaphoreExW(attributes: Attributes, initial: i32, most: i32, name: *const u16, flags: u32, access: u32) -> HANDLE {
    made(unsafe { host::CreateSemaphoreExW(attributes, initial, most, name, flags, access) }, Kind::Semaphore)
}

pub extern "system" fn CreateMutexA(attributes: Attributes, owner: i32, name: *const u8) -> HANDLE {
    made(unsafe { host::CreateMutexA(attributes, owner, name) }, Kind::Lock)
}

pub extern "system" fn CreateMutexW(attributes: Attributes, owner: i32, name: *const u16) -> HANDLE {
    made(unsafe { host::CreateMutexW(attributes, owner, name) }, Kind::Lock)
}

pub extern "system" fn CreateMutexExA(attributes: Attributes, name: *const u8, flags: u32, access: u32) -> HANDLE {
    made(unsafe { host::CreateMutexExA(attributes, name, flags, access) }, Kind::Lock)
}

pub extern "system" fn CreateMutexExW(attributes: Attributes, name: *const u16, flags: u32, access: u32) -> HANDLE {
    made(unsafe { host::CreateMutexExW(attributes, name, flags, access) }, Kind::Lock)
}

pub(crate) fn module() -> HleModule {
    tracing::info!(
        "the title's waits are timed while F2 records, the busiest thread's said in each frame line \
         (MUD_REC_TITLE_WAITS, on by default; 0 or off: they go straight to the system)"
    );
    HleModule {
        name: "title_waits",
        dlls: &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-synch-*", "api-ms-win-core-processthreads-*"],
        exports: vec![
            hle_export!(WaitForSingleObject),
            hle_export!(WaitForSingleObjectEx),
            hle_export!(WaitForMultipleObjects),
            hle_export!(WaitForMultipleObjectsEx),
            hle_export!(Sleep),
            hle_export!(SleepEx),
            hle_export!(SwitchToThread),
            hle_export!(EnterCriticalSection),
            hle_export!(AcquireSRWLockExclusive),
            hle_export!(AcquireSRWLockShared),
            hle_export!(SleepConditionVariableCS),
            hle_export!(SleepConditionVariableSRW),
            hle_export!(SetEvent),
            hle_export!(ReleaseSemaphore),
            hle_export!(ReleaseMutex),
            hle_export!(CreateEventA),
            hle_export!(CreateEventW),
            hle_export!(CreateEventExA),
            hle_export!(CreateEventExW),
            hle_export!(CreateSemaphoreA),
            hle_export!(CreateSemaphoreW),
            hle_export!(CreateSemaphoreExA),
            hle_export!(CreateSemaphoreExW),
            hle_export!(CreateMutexA),
            hle_export!(CreateMutexW),
            hle_export!(CreateMutexExA),
            hle_export!(CreateMutexExW),
        ],
    }
}

/// The address of a wait a test calls through, as the title would.
#[cfg(test)]
fn export(name: &str) -> *const std::ffi::c_void {
    module().exports.iter().find(|e| e.name == name).map_or(std::ptr::null(), |e| e.address as *const std::ffi::c_void)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each stand-in does what the system's does: an event set and waited
    /// for, a semaphore released and taken, a critical section and a lock
    /// entered from two threads, sleeps, and the waits' results.
    #[test]
    fn the_stand_ins_do_what_the_system_s_do() {
        // (Counted as while F2 records: both paths are the same calls.)
        for armed in [false, true] {
            if armed {
                tw::arm_for_tests();
            }
            stand_ins_once();
        }
    }

    fn stand_ins_once() {
        let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        assert!(!event.is_null());
        assert_eq!(WaitForSingleObject(event, 0), windows_sys::Win32::Foundation::WAIT_TIMEOUT);
        assert_ne!(SetEvent(event), 0);
        assert_eq!(WaitForSingleObject(event, 1000), windows_sys::Win32::Foundation::WAIT_OBJECT_0);
        assert_eq!(WaitForSingleObjectEx(event, 1000, 0), windows_sys::Win32::Foundation::WAIT_OBJECT_0);
        let semaphore = CreateSemaphoreExW(std::ptr::null(), 0, 4, std::ptr::null(), 0, 0x1f0003);
        assert!(!semaphore.is_null());
        let mut previous = -1;
        assert_ne!(ReleaseSemaphore(semaphore, 2, &mut previous), 0);
        assert_eq!(previous, 0);
        let both = [semaphore, event];
        assert_eq!(WaitForMultipleObjects(2, both.as_ptr(), 1, 1000), windows_sys::Win32::Foundation::WAIT_OBJECT_0);
        assert_eq!(WaitForMultipleObjectsEx(1, both.as_ptr(), 0, 1000, 0), windows_sys::Win32::Foundation::WAIT_OBJECT_0);
        assert_eq!(WaitForSingleObject(semaphore, 0), windows_sys::Win32::Foundation::WAIT_TIMEOUT, "both taken");
        let mutex = CreateMutexW(std::ptr::null(), 1, std::ptr::null());
        assert_ne!(ReleaseMutex(mutex), 0);
        // A critical section and a slim lock, contended.
        struct Shared(std::cell::UnsafeCell<host::CRITICAL_SECTION>, std::cell::UnsafeCell<host::SRWLOCK>);
        // SAFETY: used only through the system's locks.
        unsafe impl Sync for Shared {}
        // SAFETY: zeroed memory is what they are made from.
        let shared: &'static Shared = Box::leak(Box::new(unsafe { std::mem::zeroed::<Shared>() }));
        // SAFETY: a new critical section.
        unsafe { host::InitializeCriticalSection(shared.0.get()) };
        EnterCriticalSection(shared.0.get());
        AcquireSRWLockExclusive(shared.1.get());
        let other = std::thread::spawn(move || {
            EnterCriticalSection(shared.0.get());
            // SAFETY: entered above on this thread.
            unsafe { host::LeaveCriticalSection(shared.0.get()) };
            AcquireSRWLockShared(shared.1.get());
            // SAFETY: acquired above on this thread.
            unsafe { host::ReleaseSRWLockShared(shared.1.get()) };
        });
        Sleep(5);
        assert_eq!(SleepEx(0, 0), 0);
        SwitchToThread();
        // SAFETY: entered and acquired above on this thread.
        unsafe {
            host::LeaveCriticalSection(shared.0.get());
            host::ReleaseSRWLockExclusive(shared.1.get());
        }
        other.join().unwrap();
        for h in [event, semaphore, mutex] {
            // SAFETY: our own handles.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
        }
        assert!(!export("Sleep").is_null() && !export("SetEvent").is_null());
    }

    #[test]
    fn sleeps_in_the_fence_wait_are_fence_waits() {
        assert_eq!(sleep_kind(0x4fb0c27), Kind::Fence);
        assert_eq!(sleep_kind(0x4fb0d93), Kind::Fence);
        assert_eq!(sleep_kind(0x4fb0e90), Kind::Sleep);
        assert_eq!(sleep_kind(0x22400), Kind::Sleep);
    }
}
