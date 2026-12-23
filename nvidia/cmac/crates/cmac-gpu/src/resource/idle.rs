//! `CMAC_RESIDENCY_IDLE_LOW=1`: a texture of the title's that no command
//! named for a minute gets a lower priority in the card's memory, so that
//! where the memory runs short the system moves it out before one in use; the
//! next command that names it gives it its priority back. Only textures with
//! a memory of their own that shaders only read (those the tiers of
//! `crate::residency` leave alone). The frame thread alone tells the system.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 04ae51c,
//! `crates/larp-gpu/src/resource/idle.rs`, there from @Rohan03x's #4251;
//! 2026-12-22. Off unless asked for, as in vodka: a texture shaders only reach
//! through the descriptor heap is not seen in use here. Its counts are said
//! here (vodka says them with the memory line, `crate::cardmem`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::HostTexture;

/// How long a texture is not named until its priority is lowered.
const IDLE_MS: u64 = 60_000;
/// How often the textures are looked through.
const SWEEP_MS: u64 = 5_000;
/// The most textures one call to the system names.
const BATCH: usize = 512;

/// `CMAC_RESIDENCY_IDLE_LOW=1`, read once.
#[inline]
pub(crate) fn idle_low() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_RESIDENCY_IDLE_LOW").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("residency: textures not used for a minute at a lower priority (CMAC_RESIDENCY_IDLE_LOW)");
        }
        on
    })
}

/// What a host texture notes for it ([`HostTexture`]'s `idle`).
#[derive(Default)]
pub(super) struct Idle {
    /// It may have its priority lowered ([`eligible`]).
    ok: bool,
    /// When a command last named it ([`now_ms`]).
    drawn: AtomicU64,
    /// A command named it at all.
    noted: AtomicBool,
    /// Its priority is lowered, or about to be.
    low: AtomicBool,
}

impl Idle {
    /// For a title texture's copy with resource flags `flags`, `committed`:
    /// with a memory of its own.
    pub(super) fn of(committed: bool, flags: u32, rest: Option<u32>) -> Idle {
        Idle { ok: eligible(committed, flags, rest), ..Idle::default() }
    }

    /// A command names it at `now`; whether its priority is to be raised.
    fn note(&self, now: u64) -> bool {
        if self.drawn.load(Relaxed) < now {
            self.drawn.fetch_max(now, SeqCst);
        }
        if !self.noted.load(Relaxed) {
            self.noted.store(true, Release);
        }
        self.low.load(SeqCst) && self.low.swap(false, SeqCst)
    }

    /// Whether its priority is to be lowered at `now`, noted if so.
    fn mark(&self, now: u64) -> bool {
        if !self.ok || !self.noted.load(Acquire) || self.low.load(Relaxed) {
            return false;
        }
        let last = self.drawn.load(SeqCst);
        if now.saturating_sub(last) < IDLE_MS {
            return false;
        }
        // (A command that names it now either is seen by the second look, or
        // sees `low` and has the priority raised at the next frame.)
        self.low.store(true, SeqCst);
        if self.drawn.load(SeqCst) != last {
            self.low.store(false, SeqCst);
            return false;
        }
        true
    }
}

/// A texture with a memory of its own (one placed in a heap shares its
/// priority with the heap's others) that is no target, depth buffer or
/// writable by shaders (`flags`), of the title's (no `rest`).
fn eligible(committed: bool, flags: u32, rest: Option<u32>) -> bool {
    committed && flags & 7 == 0 && rest.is_none()
}

/// Textures named again while their priority was low.
static RAISE: Mutex<VecDeque<Weak<HostTexture>>> = Mutex::new(VecDeque::new());
static RAISE_PENDING: AtomicBool = AtomicBool::new(false);
static LOWERED: AtomicU64 = AtomicU64::new(0);
static RAISED: AtomicU64 = AtomicU64::new(0);
static MAX_US: AtomicU64 = AtomicU64::new(0);

/// The coarse clock of the recording threads (`crate::host::moment`), without
/// its frames.
fn now_ms() -> u64 {
    (crate::host::moment() & 0xffff_ffff) * 100
}

impl HostTexture {
    /// A command names it.
    #[inline]
    pub(crate) fn note_drawn(self: &Arc<Self>) {
        if self.idle.ok && idle_low() && self.idle.note(now_ms()) {
            // (Weak: one let go meanwhile is not kept for this.)
            let mut queue = RAISE.lock().unwrap_or_else(|e| e.into_inner());
            queue.push_back(Arc::downgrade(self));
            RAISE_PENDING.store(true, Release);
        }
    }
}

fn set_priority(batch: &[Arc<HostTexture>], priority: D3D12_RESIDENCY_PRIORITY) -> bool {
    let Some(host) = crate::host::host() else { return false };
    let Ok(device) = host.device.cast::<ID3D12Device1>() else { return false };
    let objects: Result<Vec<_>, _> = batch.iter().map(|copy| copy.texture.cast::<ID3D12Pageable>().map(Some)).collect();
    let Ok(objects) = objects else { return false };
    let priorities = vec![priority; objects.len()];
    let start = std::time::Instant::now();
    // SAFETY: two arrays of one length, each object with a memory of its own
    // and held for the call.
    let result = unsafe { device.SetResidencyPriority(objects.len() as u32, objects.as_ptr(), priorities.as_ptr()) };
    MAX_US.fetch_max(start.elapsed().as_micros() as u64, Relaxed);
    if let Err(error) = result {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(%error, "residency: an idle texture's priority was refused (said once)"));
        return false;
    }
    true
}

fn raise_pending() {
    let pending: Vec<_> = {
        let mut queue = RAISE.lock().unwrap_or_else(|e| e.into_inner());
        let count = queue.len().min(BATCH);
        let pending = queue.drain(..count).collect();
        RAISE_PENDING.store(!queue.is_empty(), Release);
        pending
    };
    let raised: Vec<_> = pending.iter().filter_map(Weak::upgrade).collect();
    if raised.is_empty() {
        return;
    }
    if set_priority(&raised, D3D12_RESIDENCY_PRIORITY_NORMAL) {
        RAISED.fetch_add(raised.len() as u64, Relaxed);
    } else {
        let mut queue = RAISE.lock().unwrap_or_else(|e| e.into_inner());
        queue.extend(pending);
        RAISE_PENDING.store(true, Release);
    }
}

fn lower_idle(now: u64) {
    let batch: Vec<_> = {
        // (An object leaves the table before it is freed. One whose copy is
        // being made is passed over: that takes long, under this lock.)
        let all = super::textures();
        all.iter()
            .filter_map(|&at| {
                let made = super::resource(at as crate::object::This).host.made.try_read().ok()?;
                let (copy, _) = made.as_ref()?;
                copy.idle.mark(now).then(|| copy.clone())
            })
            .take(BATCH)
            .collect()
    };
    if batch.is_empty() {
        return;
    }
    if set_priority(&batch, D3D12_RESIDENCY_PRIORITY_LOW) {
        let lowered = LOWERED.fetch_add(batch.len() as u64, Relaxed) + batch.len() as u64;
        tracing::info!(
            lowered,
            raised = RAISED.load(Relaxed),
            longest_call_us = MAX_US.load(Relaxed),
            "residency: textures not used for a minute (since the start)"
        );
    } else {
        for copy in batch {
            copy.idle.low.store(false, SeqCst);
        }
    }
}

/// Once a frame, with [`idle_low`] on: the priorities due. A second thread
/// that begins a frame meanwhile does not wait.
pub(crate) fn residency_tick() {
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = now_ms();
    if !RAISE_PENDING.load(Acquire) && now.saturating_sub(LAST.load(Relaxed)) < SWEEP_MS {
        return;
    }
    if ACTIVE.swap(true, Acquire) {
        return;
    }
    if RAISE_PENDING.load(Acquire) {
        raise_pending();
    } else if now.saturating_sub(LAST.load(Relaxed)) >= SWEEP_MS {
        LAST.store(now, Relaxed);
        lower_idle(now);
    }
    ACTIVE.store(false, Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_committed_read_only_title_copies_are_eligible() {
        assert!(eligible(true, 0, None));
        assert!(!eligible(false, 0, None));
        for flags in 1..=7 {
            assert!(!eligible(true, flags, None));
        }
        assert!(!eligible(true, 0, Some(0)));
    }

    /// vodka's `only_noted_idle_copies_lower_and_next_use_raises_once`, on
    /// what a texture notes alone.
    #[test]
    fn only_noted_idle_copies_lower_and_the_next_use_raises_once() {
        let idle = Idle::of(true, 0, None);
        assert!(!idle.mark(IDLE_MS), "never named: left alone");
        assert!(!idle.note(500));
        assert!(!idle.mark(500 + IDLE_MS - 1));
        assert!(idle.mark(500 + IDLE_MS));
        assert!(!idle.mark(500 + IDLE_MS), "lowered once");
        assert!(idle.note(70_000), "raised by the first use");
        assert!(!idle.note(70_001), "and by that one only");
        assert!(!idle.mark(70_001 + IDLE_MS - 1));
        assert!(!idle.note(60_000), "the clock is not moved back");
        assert_eq!(idle.drawn.load(Relaxed), 70_001);
    }

    #[test]
    fn a_texture_not_eligible_is_never_lowered() {
        let idle = Idle::of(false, 0, None);
        assert!(!idle.ok);
        assert!(!idle.mark(10 * IDLE_MS));
    }
}
