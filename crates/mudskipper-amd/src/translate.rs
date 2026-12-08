//! Translation workers: they turn a submitted tape's pieces into host
//! command lists, off the title's threads. A submission's pieces are made in
//! order by one worker (draw state carries from piece to piece); different
//! submissions are made in parallel. The timeline's submit thread waits for
//! each piece before sending it, so the card sees the title's order.
//!
//! Host lists and their allocators come from a pool and go back to it once
//! the card ran them (they travel in the submission's keep-alive, dropped by
//! the landing thread).

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use crate::list::{Piece, Tape};
use crate::timeline::{Built, Made};

type Job = Box<dyn FnOnce() + Send>;

struct Pool {
    jobs: Mutex<VecDeque<Job>>,
    ready: Condvar,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let workers = (cores / 2).clamp(2, 6);
        for i in 0..workers {
            let _ = std::thread::Builder::new().name(format!("mudskipper-amd translate {i}")).spawn(work);
        }
        tracing::info!(workers, "translation workers");
        Pool { jobs: Mutex::default(), ready: Condvar::new() }
    })
}

/// Says so if a worker ever leaves its loop (2026-12-08: one of six was
/// gone from a frozen run's threads, with nothing logged).
struct Leaving;

impl Drop for Leaving {
    fn drop(&mut self) {
        tracing::error!(thread = ?std::thread::current().name(), panicking = std::thread::panicking(), "a translation worker ended");
    }
}

fn work() {
    let pool = pool();
    let _leaving = Leaving;
    loop {
        let job = {
            let mut jobs = pool.jobs.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(job) = jobs.pop_front() {
                    break job;
                }
                jobs = pool.ready.wait(jobs).unwrap_or_else(PoisonError::into_inner);
            }
        };
        // A job that panics fails its own results (below), not the worker.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
            tracing::error!("a translation job panicked; its submissions' work did not run");
        }
    }
}

/// The results of a job not given yet: failed when the job ends without
/// giving them (a panic), so the submit thread never waits for them.
struct Owed(Vec<Arc<Made>>);

impl Drop for Owed {
    fn drop(&mut self) {
        for made in self.0.drain(..) {
            made.give(Err("its translation job ended before making it".into()));
        }
    }
}

/// Starts making `tape`'s work pieces for a queue of `queue_kind`: one result
/// per [`Piece::Work`], in order.
pub(crate) fn start(tape: Arc<Tape>, pieces: &[Piece], queue_kind: u32, _list_kind: u32) -> Vec<Arc<Made>> {
    let work: Vec<_> = pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Work(r) => Some(r.clone()),
            _ => None,
        })
        .collect();
    let made: Vec<Arc<Made>> = work.iter().map(|_| Arc::new(Made::default())).collect();
    let give = made.clone();
    let job: Job = Box::new(move || {
        let mut state = crate::record::State::default();
        let mut owed = Owed(give);
        owed.0.reverse();
        for range in work {
            let built = make(&tape, range, queue_kind, &mut state);
            if let Some(made) = owed.0.pop() {
                made.give(built);
            }
        }
    });
    let pool = pool();
    pool.jobs.lock().unwrap_or_else(PoisonError::into_inner).push_back(job);
    pool.ready.notify_one();
    made
}

fn make(tape: &Arc<Tape>, range: std::ops::Range<usize>, queue_kind: u32, state: &mut crate::record::State) -> Result<Built, String> {
    let keep_tape: Box<dyn std::any::Any + Send> = Box::new(tape.clone());
    if !crate::record::needs_card(&tape.cmds[range.clone()]) {
        crate::record::follow(tape, range, state);
        return Ok(Built { lists: Vec::new(), keep: keep_tape, before: Vec::new(), after: Vec::new(), post: Vec::new() });
    }
    let began = std::time::Instant::now();
    let recorder = Recorder::take(queue_kind).map_err(|e| format!("no host list: {e}"))?;
    let mut out = crate::record::Out::default();
    crate::record::record(tape, range, &recorder.list, queue_kind, state, &mut out);
    // SAFETY: our own open list.
    unsafe { recorder.list.Close() }.map_err(|e| format!("a host list did not close: {e}"))?;
    let list: ID3D12CommandList = recorder.list.cast().map_err(|e| e.to_string())?;
    crate::watch::parts::add(crate::watch::parts::RECORD, began.elapsed());
    Ok(Built { lists: vec![list], keep: Box::new((Kept(Some(recorder)), keep_tape, out.keep)), before: out.before, after: out.after, post: out.post })
}

/// A host allocator and list, open for recording.
pub(crate) struct Recorder {
    kind: u32,
    allocator: ID3D12CommandAllocator,
    pub(crate) list: ID3D12GraphicsCommandList,
}
// SAFETY: a recorder is used by one thread at a time.
unsafe impl Send for Recorder {}

static IDLE: Mutex<[Vec<Recorder>; 4]> = Mutex::new([Vec::new(), Vec::new(), Vec::new(), Vec::new()]);
/// Idle recorders kept per kind; more are dropped.
const IDLE_MOST: usize = 256;

impl Recorder {
    /// An idle recorder of `kind` (reset and open), or a new one.
    pub(crate) fn take(kind: u32) -> windows::core::Result<Recorder> {
        let kind = if matches!(kind, 2 | 3) { kind } else { 0 };
        let idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner)[kind as usize].pop();
        if let Some(r) = idle {
            // SAFETY: the card finished with them (they came back from the landing thread).
            unsafe {
                r.allocator.Reset()?;
                r.list.Reset(&r.allocator, None)?;
            }
            return Ok(r);
        }
        let device = &crate::host::host().ok_or_else(|| windows::core::Error::new(windows::core::HRESULT(-1), "no host"))?.device;
        let t = D3D12_COMMAND_LIST_TYPE(kind as i32);
        // SAFETY: plain creation on a live device.
        let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(t)? };
        // SAFETY: as above.
        let list: ID3D12GraphicsCommandList = unsafe { device.CreateCommandList(0, t, &allocator, None)? };
        Ok(Recorder { kind, allocator, list })
    }
}

/// A recorder in flight: back to the pool when the card ran it.
pub(crate) struct Kept(pub(crate) Option<Recorder>);

impl Drop for Kept {
    fn drop(&mut self) {
        if let Some(r) = self.0.take() {
            let mut idle = IDLE.lock().unwrap_or_else(PoisonError::into_inner);
            let pool = &mut idle[r.kind as usize];
            if pool.len() < IDLE_MOST {
                pool.push(r);
            }
        }
    }
}
