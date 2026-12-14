//! The cleaner's thread (2026-12-13): owns the registry of the textures
//! picked by index (`super::registry`), takes what the pass and the writers
//! send it (`super::Msg`) and the guards' opens, marks the textures their
//! writes meet, and hashes those textures' memory as the texture pass's
//! looks do (`crate::texture::fingerprint`, up to 48 KiB of each), within
//! `MUD_TEX_CLEANER_MB_S`, in the plan's order ([`super::pace::Plan`]); one
//! found changed is marked. The marks go to the passes (`super::PENDING`),
//! which look at those textures and upload them again by their usual way.
//!
//! Below normal priority, on the slow cores where the processor has two
//! kinds (`crate::cores::slow_mask`: off the cores the line and the
//! title's threads are kept on). It does no work on the card, and holds no
//! lock a pass waits for (since the tuning round of 2026-12-13: the passes
//! only try the marks' lock).

use std::sync::atomic::Ordering::Relaxed;

use super::pace::{Budget, Plan};
use super::registry::{Registry, Tier};

/// Textures hashed between two looks at the messages.
const BATCH: usize = 32;
/// Messages taken at most between two batches.
const MESSAGES: usize = 1 << 16;

/// The bytes a look at `len` bytes reads (`crate::texture::fingerprint`:
/// all of them up to 48 KiB, else three windows of 16 KiB).
pub(super) fn looked_bytes(len: u64) -> u64 {
    len.min(48 << 10)
}

/// Whether a page of the pager's arena under `[at, at + len)` has its RAM
/// copy let go (`MUD_TEX_RAM_RELEASE`): not hashed (reading it would fill it
/// again, or read nothing).
fn released(at: u64, len: u64) -> bool {
    const PAGE: u64 = 64 << 10;
    let first = at / PAGE * PAGE;
    (0..)
        .map(|k| first + k * PAGE)
        .take_while(|&p| p < at.saturating_add(len))
        .take(4096)
        .any(|p| crate::arena::release::released(p as usize))
}

/// Starts the thread and its channel (`super::TX`), once.
pub(super) fn start() {
    if super::TX.get().is_some() {
        return;
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("mudskipper-tex-cleaner".into()).spawn(move || run(&rx));
        match spawned {
            Ok(_) => {
                let _ = super::TX.set(tx);
                tracing::info!(
                    mb_s = super::mb_s(),
                    frame_mb = super::frame_mb(),
                    frame_most = super::frame_most(),
                    "texture cleaner (MUD_TEX_CLEANER=1): a thread hashes the memory of the textures picked by index in the \
                     background, below normal priority on the slow cores; the pass makes at most frame_most looks of \
                     frame_mb MB due a frame from its marks"
                );
            }
            Err(e) => tracing::warn!(error = %e, "texture cleaner (MUD_TEX_CLEANER=1): no thread; nothing is marked"),
        }
    });
}

/// This thread's processor time so far, in microseconds.
fn cpu_us() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [a, b, c, d] = &mut t;
    // SAFETY: the calling thread's pseudo handle and four out structures.
    if unsafe { GetThreadTimes(GetCurrentThread(), a, b, c, d) } == 0 {
        return 0;
    }
    let of = |f: &FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
    (of(&t[2]) + of(&t[3])) / 10
}

/// The messages waiting (at most [`MESSAGES`]), taken into the registry;
/// with `wait`, waits up to that long for the first.
fn take_messages(reg: &mut Registry, rx: &std::sync::mpsc::Receiver<super::Msg>, wait: Option<std::time::Duration>) {
    let mut first = match wait {
        Some(wait) => rx.recv_timeout(wait).ok(),
        None => None,
    };
    for _ in 0..MESSAGES {
        let Some(msg) = first.take().or_else(|| rx.try_recv().ok()) else { break };
        super::BACKLOG.fetch_sub(1, Relaxed);
        super::take(reg, msg);
    }
}

fn run(rx: &std::sync::mpsc::Receiver<super::Msg>) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadAffinityMask, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    let slow = crate::cores::slow_mask();
    // SAFETY: the calling thread's own pseudo handle.
    unsafe {
        if slow != 0 {
            SetThreadAffinityMask(GetCurrentThread(), slow);
        }
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let began = std::time::Instant::now();
    let now_us = || began.elapsed().as_micros() as u64;
    let mut reg = Registry::default();
    let mut budget = Budget::new(super::mb_s() * 1_000_000, now_us());
    let mut plan = Plan::default();
    // Where each order's round is: the offenders' and the recent ones' an
    // order number (`u64::MAX`: from the latest), the rest's a place.
    let mut cursors = [u64::MAX, u64::MAX, 0];
    let mut cpu_was = cpu_us();
    let mut changed = Vec::new();
    // (Nothing to hash last time: wait for a message rather than spin.)
    let mut idle = false;
    loop {
        take_messages(&mut reg, rx, idle.then(|| std::time::Duration::from_millis(20)));
        let frame = crate::frame::current();
        super::drain_guards(&mut reg, frame);
        // (2026-12-14: a phase of `MUD_AB` with the cleaner off: it keeps its
        // registry from the messages, hashes nothing and drops its marks.)
        let serving = super::serving();
        super::publish(&mut reg, serving);
        if !serving {
            idle = true;
            let cpu = cpu_us();
            super::CLEANER[2].fetch_add(cpu.saturating_sub(cpu_was), Relaxed);
            cpu_was = cpu;
            continue;
        }
        let now_ms = crate::host::now_ms();
        let have = [reg.offenders() > 0, reg.recent() > 0, reg.len() > 0];
        let Some(tier) = plan.pick(now_ms, have) else {
            idle = true;
            continue;
        };
        let (snaps, cursor, done) = reg.batch(tier, cursors[tier as usize], BATCH, frame, now_ms);
        cursors[tier as usize] = cursor;
        if done {
            plan.round_done(tier, now_ms);
            if tier == Tier::Rest {
                super::CLEANER[3].fetch_add(1, Relaxed);
            }
        }
        // (A round of nothing but textures marked lately.)
        idle = snaps.is_empty();
        changed.clear();
        for snap in &snaps {
            let bytes = looked_bytes(snap.len);
            while let Some(wait) = budget.take(bytes, now_us()) {
                std::thread::sleep(std::time::Duration::from_micros(wait.clamp(1_000, 2_000)));
            }
            if released(snap.at, snap.len) {
                continue;
            }
            let print = crate::texture::fingerprint(snap.at, snap.len);
            plan.spent(tier, bytes);
            super::CLEANER[0].fetch_add(bytes, Relaxed);
            super::CLEANER[1].fetch_add(1, Relaxed);
            if print != snap.print {
                changed.push(*snap);
            }
        }
        if !changed.is_empty() {
            let (frame, now_ms) = (crate::frame::current(), crate::host::now_ms());
            let marked = changed.iter().filter(|s| reg.mark_snap(s, 1, frame, now_ms)).count() as u64;
            super::MARKS[super::Source::Cleaner as usize].fetch_add(marked, Relaxed);
        }
        let cpu = cpu_us();
        super::CLEANER[2].fetch_add(cpu.saturating_sub(cpu_was), Relaxed);
        cpu_was = cpu;
    }
}
