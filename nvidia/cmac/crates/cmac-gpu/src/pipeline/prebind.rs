//! `CMAC_PSO_PREBIND=1` (off unless `1`, read once; 2026-12-18), a trial: a
//! host pipeline that is kept is set once on a list of ours, which is
//! closed and never sent to the card, on the thread that made it, before a
//! draw or dispatch can find it. The question it answers: whether the
//! driver's work at a pipeline's first use (a run measured 5 to 51 ms in the
//! setting of heaps, root signature and pipeline of single draws and
//! dispatches, `CMAC_THIN_HITCH_MS`) is done at `SetPipelineState` on any
//! list, and so can be had here, off the threads that translate the title's
//! lists. Nothing is submitted, so the picture is the same.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.7.7,
//! `crates/larp-gpu/src/pipeline/make/prebind.rs` (its `LARP_PSO_PREBIND`,
//! off by default there too), fitted to this tree: the device is the
//! host's, every kept pipeline is set (vodka: only those kept at the start
//! that nothing has asked for), the tile variant too, and the real bind's
//! slow calls are said here with whether the pipeline was set ahead
//! ([`bound`]; vodka keeps that mark in its pipeline).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, ID3D12CommandAllocator, ID3D12GraphicsCommandList, ID3D12PipelineState,
};
use windows::core::Interface;

use super::host::HostPipeline;

/// A call this long is said.
const SLOW: Duration = Duration::from_millis(1);
/// The slow calls said singly, of each kind.
const SAID_MOST: u64 = 200;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_PSO_PREBIND").is_some_and(|v| v == "1");
        if on {
            tracing::info!(
                "pipelines: each kept one is set once on a list that is never sent, on the thread that made it \
                 (CMAC_PSO_PREBIND)"
            );
        }
        on
    })
}

/// A list of ours and its allocator. The list is dropped before its
/// allocator (the order of the fields).
struct Scratch {
    list: ID3D12GraphicsCommandList,
    allocator: ID3D12CommandAllocator,
}

/// The pairs no thread is using: at most one per thread that makes
/// pipelines at once.
static IDLE: Mutex<Vec<Scratch>> = Mutex::new(Vec::new());
/// Set at the first failure: nothing is set ahead from then on.
static FAILED: AtomicBool = AtomicBool::new(false);
/// The pipelines set ahead, by their host object's address (an address used
/// again by a later pipeline keeps its mark: the mark is for the log only).
static AHEAD: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
/// Since the last line: calls here, their nanoseconds, the longest, those
/// of [`SLOW`] or more; then the real binds of [`SLOW`] or more and their
/// nanoseconds, of pipelines set ahead and of the others.
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// The slow calls said so far: here, and at real binds.
static SAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A pair open for recording: one taken from [`IDLE`] and reset, or made.
fn open() -> windows::core::Result<Scratch> {
    let idle = IDLE.lock().unwrap_or_else(|e| e.into_inner()).pop();
    if let Some(scratch) = idle {
        // SAFETY: ours alone, its last recording closed and never sent.
        unsafe {
            scratch.allocator.Reset()?;
            scratch.list.Reset(&scratch.allocator, None)?;
        }
        return Ok(scratch);
    }
    let host = crate::host::host().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    // SAFETY: plain object creation; a list is created open.
    unsafe {
        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList =
            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
        Ok(Scratch { list, allocator })
    }
}

/// Sets each of `pipelines` on a list of ours and closes it; how long each
/// call took.
fn exercise(pipelines: &[&ID3D12PipelineState]) -> windows::core::Result<Vec<Duration>> {
    let scratch = open()?;
    let mut took = Vec::with_capacity(pipelines.len());
    for pipeline in pipelines {
        let start = Instant::now();
        // SAFETY: an open direct list and a live pipeline of its device.
        unsafe { scratch.list.SetPipelineState(*pipeline) };
        took.push(start.elapsed());
    }
    // SAFETY: one close per open.
    unsafe { scratch.list.Close()? };
    IDLE.lock().unwrap_or_else(|e| e.into_inner()).push(scratch);
    Ok(took)
}

/// A pipeline just made and about to be kept, not yet seen by any draw:
/// set ahead, with the switch on.
pub(super) fn record(p: &HostPipeline) {
    if enabled() {
        ahead(p);
    }
}

/// [`record`] whatever the switch says: Beer RR's sibling pipelines (`super::raw`, 2026-12-22), of which nothing may
/// be left for play.
pub(super) fn ahead(p: &HostPipeline) {
    if FAILED.load(Relaxed) {
        return;
    }
    let mut pipelines = vec![&p.pso];
    pipelines.extend(p.tile_pso.as_ref());
    // (As vodka: a failed trial must not turn a made pipeline into a failed make.)
    let took = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&pipelines))) {
        Ok(Ok(took)) => took,
        Ok(Err(error)) => {
            FAILED.store(true, Relaxed);
            tracing::warn!(%error, "pipelines set ahead (CMAC_PSO_PREBIND): failed, none is set ahead from here on");
            return;
        }
        Err(_) => {
            FAILED.store(true, Relaxed);
            tracing::warn!("pipelines set ahead (CMAC_PSO_PREBIND): panicked, none is set ahead from here on");
            return;
        }
    };
    {
        let mut ahead = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
        let ahead = ahead.get_or_insert_with(HashSet::new);
        for pipeline in &pipelines {
            ahead.insert(pipeline.as_raw() as usize);
        }
    }
    for time in took {
        let ns = time.as_nanos() as u64;
        COUNTS[0].fetch_add(1, Relaxed);
        COUNTS[1].fetch_add(ns, Relaxed);
        COUNTS[2].fetch_max(ns, Relaxed);
        if time >= SLOW {
            COUNTS[3].fetch_add(1, Relaxed);
            if SAID[0].fetch_add(1, Relaxed) < SAID_MOST {
                tracing::info!(
                    ms = format_args!("{:.2}", time.as_secs_f64() * 1e3),
                    kind = if p.compute { "compute" } else { "graphics" },
                    in_play = !super::make::startup_active(),
                    shaders = %p.name,
                    "pipelines set ahead (CMAC_PSO_PREBIND): a slow SetPipelineState on our list (the first {SAID_MOST} are said)"
                );
            }
        }
    }
}

/// A real bind's `SetPipelineState` of the pipeline at `pso` took `time`
/// (`crate::draw`, timed only with `CMAC_THIN_HITCH_MS`): counted, and said,
/// if it was slow, with whether the pipeline was set ahead.
pub(super) fn bound(pso: usize, time: Duration, compute: bool, name: &str) {
    if time < SLOW {
        return;
    }
    let ahead = AHEAD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|set| set.contains(&pso));
    let at = if ahead { 4 } else { 6 };
    COUNTS[at].fetch_add(1, Relaxed);
    COUNTS[at + 1].fetch_add(time.as_nanos() as u64, Relaxed);
    if SAID[1].fetch_add(1, Relaxed) < SAID_MOST {
        tracing::warn!(
            ms = format_args!("{:.2}", time.as_secs_f64() * 1e3),
            set_ahead = ahead,
            kind = if compute { "compute" } else { "graphics" },
            shaders = %name,
            "pipeline bind: a slow SetPipelineState on a title's list (the first {SAID_MOST} are said)"
        );
    }
}

/// The periodic line: said when anything was counted since the last.
pub(super) fn line() {
    let c: [u64; 8] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    if c[0] == 0 && c[4] == 0 && c[6] == 0 {
        return;
    }
    let ms = |ns: u64| ns as f64 / 1e6;
    tracing::info!(
        "pipeline binds since the last line: set ahead on our list (CMAC_PSO_PREBIND {}) {} calls taking {:.2} ms, the \
         longest {:.2} ms, {} of 1 ms or more; on the title's lists, SetPipelineState calls of 1 ms or more: {} of \
         pipelines set ahead taking {:.2} ms, {} of others taking {:.2} ms",
        if enabled() { "on" } else { "off" },
        c[0],
        ms(c[1]),
        ms(c[2]),
        c[3],
        c[4],
        ms(c[5]),
        c[6],
        ms(c[7]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real bind under a millisecond is not counted; a slow one of a
    /// pipeline nothing set ahead is counted with the others.
    #[test]
    fn a_slow_real_bind_is_counted_by_whether_it_was_set_ahead() {
        let before = COUNTS[6].load(Relaxed);
        bound(0x1234_5678, SLOW / 2, true, "a");
        assert_eq!(COUNTS[6].load(Relaxed), before);
        bound(0x1234_5678, SLOW * 3, true, "a");
        assert!(COUNTS[6].load(Relaxed) > before);
    }
}
