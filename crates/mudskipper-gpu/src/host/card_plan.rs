//! Before a submission's lists run: the list that brings copies in the
//! card's memory up to date, and the compare after the lists
//! ([`Host::card_before`]). Moved here from `host.rs` as it was.

use super::*;
use std::sync::atomic::AtomicU64;

/// Since the start, the line's time in [`Host::card_before`] by part (all
/// of it; taking what changed out of the CPU sides, `send::take`; recording
/// the list that sends it up and hashes it; recording the compare) in
/// nanoseconds, and its calls.
static PLAN_NS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Since the start: compares recorded in a drawing list, and in a compute
/// list (behind a submission whose last list is one, `cq` stage 2: on the
/// compute queue), and in a compute list for the compare's own queue
/// (`MUD_COMPARE_QUEUE`, [`compare_queue`]).
static COMPARES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Since the start, with [`skip_ring_on`]: ranges left out of the compare
/// for lying in the title's constant ring, their pieces of 64 KiB, the
/// compares not made for it (nothing else left to compare), and the plans
/// that had such ranges.
static RING_SKIPS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// `MUD_COMPARE_SKIP_RING=1` (off by default; `MUD_AB` can pick it): ranges
/// this submission's shaders may write that lie wholly in the title's
/// per-frame constant ring ([`constant_ring`]) are left out of the compare
/// after the lists, and a submission left with nothing to compare gets no
/// compare list. The title's CPU copies each draw's constants (and the
/// draws' descriptor tables) into the ring as it records, and a page is
/// taken again only once the queue's fence has passed its last user: from
/// a list's close until the page's reuse its bytes are final, and no
/// program of the title's writes them (the decompile plan, ch. 8 §3:
/// 0x1400378c0, 0x14005c280 -> 0x144dad000 -> 0x144dad040). So a compare of
/// them finds nothing, and the card stands idle 0.1-0.25 ms before each
/// compare (the change into our first list after the title's last,
/// `MUD_CARD_PROBES=3`, recording 092151; 4-5 compares a frame, 1.1-1.2 ms
/// in the traffic drive of 2026-12-11, recording 151055).
pub(super) fn skip_ring_on() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_COMPARE_SKIP_RING") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_COMPARE_SKIP_RING"))
}

/// The title's constant ring's globals (the title's executable 1.0.2.1,
/// image offsets; `mudskipper_loader::constant_ring`, the decompile's
/// 0x14247ac20 and 0x1400378c0): the base the views name (GPU), the base
/// the CPU writes at, and the ring's bytes (pages times page size).
const RING_GPU_BASE: usize = 0x75d_f138;
const RING_CPU_BASE: usize = 0x75d_f1b8;
const RING_BYTES: usize = 0x75d_f1d0;

/// The title's constant ring as `[gpu, cpu]` address ranges, once the title
/// made it (read from its globals; `None` before, or if they do not look
/// like a ring: another build of the title).
pub(super) fn constant_ring() -> Option<[(usize, usize); 2]> {
    static RING: std::sync::OnceLock<[(usize, usize); 2]> = std::sync::OnceLock::new();
    if let Some(ring) = RING.get() {
        return Some(*ring);
    }
    let base = crate::titlecalls::image_base()?;
    let read = |at: usize| {
        let mut bytes = [0u8; 8];
        (read_there((base + at) as *const u8, &mut bytes) == 8).then(|| u64::from_le_bytes(bytes) as usize)
    };
    let ring = ring_of(read(RING_GPU_BASE)?, read(RING_CPU_BASE)?, read(RING_BYTES)?)?;
    if RING.set(ring).is_ok() {
        tracing::info!(
            gpu = format_args!("{:#x}..{:#x}", ring[0].0, ring[0].1),
            cpu = format_args!("{:#x}..{:#x}", ring[1].0, ring[1].1),
            "the title's constant ring, for MUD_COMPARE_SKIP_RING"
        );
    }
    RING.get().copied()
}

/// The ring's ranges from its globals, if they look like one: bases on
/// 64 KiB, from 1 MiB to 1 GiB of bytes (32 pages of 256 KiB by default,
/// `MUD_TITLE_RING_PAGES` up to 256). Pure.
fn ring_of(gpu: usize, cpu: usize, bytes: usize) -> Option<[(usize, usize); 2]> {
    let aligned = |at: usize| at != 0 && at.is_multiple_of(0x1_0000);
    (aligned(gpu) && aligned(cpu) && (1 << 20..=1 << 30).contains(&bytes))
        .then(|| [(gpu, gpu.saturating_add(bytes)), (cpu, cpu.saturating_add(bytes))])
}

/// Whether `from..to` lies wholly in one of the ring's ranges. Pure.
fn in_ring(ring: &[(usize, usize); 2], from: usize, to: usize) -> bool {
    from < to && ring.iter().any(|&(start, end)| start <= from && to <= end)
}

/// Adds the time from its making to its drop to [`PLAN_NS`]`[.1]`.
struct Timed(std::time::Instant, usize);

impl Timed {
    fn new(part: usize) -> Timed {
        Timed(std::time::Instant::now(), part)
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        PLAN_NS[self.1].fetch_add(self.0.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

/// For the lists' steps line (every build): the line's copies in the card's
/// memory per frame since the last call: the plan by part, and
/// `crate::shadow::card_dirty`'s looks (`MUD_CARD_DIRTY_QUEUE`).
pub(super) fn plan_line(frames: f64) {
    static LAST: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];
    let now: [u64; 12] = std::array::from_fn(|i| match i {
        0..5 => PLAN_NS[i].load(Ordering::Relaxed),
        5..9 => crate::shadow::CARD_DIRTY_STATS[i - 5].load(Ordering::Relaxed),
        _ => COMPARES[i - 9].load(Ordering::Relaxed),
    });
    let d: [f64; 12] = std::array::from_fn(|i| now[i].saturating_sub(LAST[i].swap(now[i], Ordering::Relaxed)) as f64 / frames.max(1e-9));
    if d[4] == 0.0 {
        return;
    }
    // (`MUD_COMPARE_SKIP_RING`: what it left out, when it left any.)
    static RING_LAST: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let ring: [f64; 4] = std::array::from_fn(|i| {
        let now = RING_SKIPS[i].load(Ordering::Relaxed);
        now.saturating_sub(RING_LAST[i].swap(now, Ordering::Relaxed)) as f64 / frames.max(1e-9)
    });
    if ring.iter().any(|&n| n > 0.0) {
        tracing::info!(
            "the compare after the lists, per frame: {:.1} ranges in the title's constant ring left out ({:.0} pieces of 64 KiB), \
             {:.1} compares not made as nothing else was left to compare, of {:.1} plans that had such ranges \
             (MUD_COMPARE_SKIP_RING)",
            ring[0],
            ring[1],
            ring[2],
            ring[3],
        );
    }
    tracing::info!(
        "the line's copies in the card's memory per frame: {:.2} ms planning them in {:.1} plans; of it what changed {:.2} ms \
         ({:.0} copies looked at, {:.0} with ranges taken; MUD_CARD_DIRTY_QUEUE), taken out of the CPU sides {:.2}, the list that \
         sends and hashes them {:.2}, the compare {:.2}; the rest of the recording's part \"copies in the card's memory\" is the \
         views picked, the declared writes, the placed copies and the read-backs; compares recorded {:.1} in drawing lists, {:.1} in \
         compute lists (on the compute queue, cq stage 2), {:.1} on the compare's own queue (MUD_COMPARE_QUEUE)",
        d[0] / 1e6,
        d[4],
        d[8] / 1e6,
        d[6],
        d[7],
        d[1] / 1e6,
        d[2] / 1e6,
        d[3] / 1e6,
        d[9],
        d[10],
        d[11],
    );
}

impl Host {
    /// Before a submission's lists run, for copies in the card's memory
    /// ([`crate::shadow::cards`]): what changed on their CPU side since
    /// the last submission goes to their card side (a list of ours, run
    /// now; the submission's lists follow it on the queue), and the ranges
    /// this submission's shaders may write get a compare to run after its
    /// lists. `None` if there is nothing to do.
    ///
    /// `flown`: the submission is sent ahead with [`relay`]. Its compare
    /// then stores the hashes it makes (see [`flagged_pieces`] and
    /// `relay`).
    /// `picked`: ranges that may be written too, and ranges to look at
    /// (`crate::picked`).
    /// `compute`: the submission's last list is a compute list (`cq`
    /// stage 2): the compare after it is one too, on the compute queue
    /// behind it.
    pub(super) fn card_before(&self, declared: &[Declared], picked: &crate::picked::Ranges, flown: bool, compute: bool) -> Option<CardPlan> {
        use std::sync::Arc;
        let _whole = Timed::new(0);
        PLAN_NS[4].fetch_add(1, Ordering::Relaxed);
        // (With `MUD_COMPARE_QUEUE`: on the compare's own compute queue.)
        let queued = compare_queue::on(&self.device);
        let kind = if compute && cq::stage() >= 2 || queued { D3D12_COMMAND_LIST_TYPE_COMPUTE } else { cq::DRAWING };
        // A free list of the compare's of that type, or a new one.
        let check_list = |pool: &mut Vec<Prelude>| {
            // SAFETY: a plain query.
            match pool.iter().rposition(|(_, l)| unsafe { l.GetType() } == kind) {
                Some(i) => Some(pool.swap_remove(i)),
                None => cq::making_as(kind, || self.make_prelude()),
            }
        };
        if !crate::shadow::cards() {
            return None;
        }
        // The ranges this submission's shaders may write, per copy.
        let declared: Vec<Declared> = declared.iter().filter(|(shadow, _)| shadow.carded()).cloned().collect();
        let declared = if crate::picked::lands() { crate::picked::with(declared, &picked.written) } else { declared };
        // (Of a copy with a declared range here, that says it.)
        let looked: Vec<&crate::picked::Range> =
            picked.looked.iter().filter(|l| !declared.iter().any(|(s, _)| Arc::ptr_eq(s, &l.0))).collect();
        // With the relay: the order of the queue is held from here until
        // what is taken is on the queue, and the taking is numbered.
        let mut order = relay().then(|| QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner()));
        let sent_as = match order.as_mut() {
            Some(order) => {
                **order += 1;
                **order
            }
            None => 0,
        };
        let gathering = crate::timeline::span("copies in the card's memory: what changed");
        let (mut dirty, card_guards) = crate::shadow::card_dirty(sent_as);
        gathering.end();
        if declared.is_empty() && dirty.is_empty() && looked.is_empty() {
            return None;
        }
        let mut work = CARD_WORK.lock().unwrap_or_else(|e| e.into_inner());
        let work = work.as_mut()?;
        // A copy whose shader writes are declared for the first time gets
        // its bytes from before, whole.
        let mut whole: Vec<Arc<crate::shadow::Shadow>> = Vec::new();
        for shadow in declared.iter().map(|d| &d.0).chain(looked.iter().map(|l| &l.0)) {
            // (`MUD_HASH_POOL`: a slot of a shared buffer, `hash_pool`.)
            if shadow.card_make_before(|size| {
                hash_pool::take(crate::shadow::card_hash_bytes(size), |bytes| {
                    // (`MUD_RESIDENT_AHEAD`: placed in a block made ahead.)
                    let before = crate::pool::hash_buffer(&self.device, bytes).or_else(|| self.uav_buffer(bytes))?;
                    name(&before, || "title buffer on the card, hashes of its pieces".into());
                    Some(before)
                })
            }) {
                whole.push(shadow.clone());
                if !dirty.iter().any(|(s, _)| Arc::ptr_eq(s, shadow)) {
                    dirty.push((shadow.clone(), Vec::new()));
                }
            }
        }
        let mut used: Vec<(bool, Prelude)> = Vec::new();
        let mut looks = None;
        let mut up = None;
        // With `sync_in_job`: the list, for the submission's own lists.
        let mut in_job_list: Option<ID3D12CommandList> = None;
        let mut held = None;
        // (Timed as ours while the card's costs are measured; read at
        // `Host::card_done`.)
        let mut stamps: Vec<costs::RingStamp> = Vec::new();
        // The bytes as they are now, whatever later submissions put there.
        let taking = crate::timeline::span("copies in the card's memory: taken");
        let taken = Timed::new(1);
        let own = if send::own() { send::take(self, &dirty) } else { None };
        drop(taken);
        taking.end();
        if !dirty.is_empty() {
            // With `sync_in_job` the list goes in its submission's call,
            // behind every earlier submission's wherever those are sent,
            // as the order counted above says.
            let in_job = sync_job::on();
            // Without: with the send stage, the submissions handed to it go
            // to the queue first, so that this send (and a wait of the
            // drawing queue for the copy queue, with `upq`) is behind them.
            // (Neither that thread nor the heaps' round takes `QUEUE_ORDER`
            // or `CARD_WORK`.)
            if !in_job {
                send_stage::drain();
            }
            let Some(sync) = work.sync.pop().or_else(|| self.make_prelude()) else {
                fail(format_args!("no host list to bring host copies in the card's memory up to date"));
            };
            let _recording = crate::timeline::span("copies in the card's memory: the list");
            let _listed = Timed::new(2);
            let (allocator, list) = &sync;
            // SAFETY: the list's last run finished (it ran ahead of a
            // submission that was waited for, and came back after that);
            // live buffers, and the ranges lie in them.
            let recorded = unsafe {
                (|| -> windows::core::Result<()> {
                    allocator.Reset()?;
                    list.Reset(allocator, None)?;
                    let uploading = costs::ring_begin(list, costs::SENT_UP);
                    if upcheck::on() {
                        looks = upcheck::record(self, list, &dirty);
                    }
                    // The state each copy's buffer is left in (`in_job`).
                    let mut left: Vec<(ID3D12Resource, D3D12_RESOURCE_STATES)> = Vec::new();
                    // Every copy first, then one barrier call, then every
                    // pass: a wait between each copy and its pass had the
                    // card do them one after the other.
                    let mut sent = Vec::new();
                    let mut transitioned = Vec::new();
                    if let Some(own) = &own {
                        // With `upq`: the submission's own memory (the PC's)
                        // comes whole into a buffer of ours in the card's on
                        // the copy queue; the sends come from there.
                        if looks.is_none() && upq::on() {
                            let (memory, used) = own.source();
                            up = upq::send(self, &self.queue, &[(memory, 0, memory, used)], |_, _, _| {});
                        }
                        let from = up.as_ref().and_then(upq::Slot::bounce);
                        let states =
                            own.record(self, list, &dirty, |shadow| looks.as_ref().is_some_and(|l| l.hold(shadow)), from);
                        for (buffer, state) in &states {
                            sync_job::leave(&mut left, buffer, *state);
                        }
                    }
                    // With `upq`: the PC's bytes come into a buffer of ours
                    // on the copy queue, and this list copies them from
                    // there (the card's memory), after a wait for that.
                    if own.is_none() && looks.is_none() && upq::on() {
                        let sides: Vec<_> = dirty.iter().map(|(shadow, _)| shadow.card_sides()).collect();
                        let mut ranges: Vec<upq::Range<'_>> = Vec::new();
                        for ((shadow, rs), side) in dirty.iter().zip(&sides) {
                            // (None with no CPU side: below.)
                            if let Some((Some(staging), _, _)) = side {
                                ranges.extend(rs.iter().map(|&(a, b)| (&shadow.buffer, a as u64, *staging, (b - a) as u64)));
                            }
                        }
                        up = upq::send(self, &self.queue, &ranges, |i, bounce, at| {
                            let (card, offset, _, bytes) = ranges[i];
                            list.CopyBufferRegion(card, offset, bounce, at, bytes);
                        });
                    }
                    for (shadow, ranges) in &dirty {
                        let Some((staging, before, _)) = shadow.card_sides() else {
                            continue;
                        };
                        // No CPU side (`MUD_CARD_SIDES_BARE`), and no memory
                        // of the submission's own that title memory was
                        // read into: they go up with the next submission.
                        if own.is_none() && staging.is_none() {
                            shadow.unsent(ranges);
                            continue;
                        }
                        if own.is_none()
                            && up.is_none()
                            && let Some(staging) = staging
                        {
                            for &(a, b) in ranges {
                                list.CopyBufferRegion(&shadow.buffer, a as u64, staging, a as u64, (b - a) as u64);
                            }
                            if !ranges.is_empty() {
                                sync_job::leave(&mut left, &shadow.buffer, D3D12_RESOURCE_STATE_COPY_DEST);
                            }
                        }
                        let bytes: u64 = ranges.iter().map(|&(a, b)| (b - a) as u64).sum();
                        crate::shadow::CARD_STATS[0].fetch_add(bytes, Ordering::Relaxed);
                        crate::shadow::CARD_STATS[1].fetch_add(ranges.len() as u64, Ordering::Relaxed);
                        #[cfg(feature = "diagnostics")]
                        traffic::moved(traffic::UP, shadow.span(), ranges.iter().copied());
                        // (Once for each buffer, however many copies lie in
                        // it: codec-d/cool_fox 641835a4.)
                        if own.is_none() && before.is_some() && !ranges.is_empty() {
                            let raw = shadow.buffer.as_raw();
                            if !transitioned.contains(&raw) {
                                transitioned.push(raw);
                                sent.push(transition(
                                    &shadow.buffer,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                                ));
                            }
                        }
                    }
                    if !sent.is_empty() {
                        list.ResourceBarrier(&sent);
                    }
                    for (shadow, _) in dirty.iter().filter(|(s, _)| transitioned.contains(&s.buffer.as_raw())) {
                        sync_job::leave(&mut left, &shadow.buffer, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
                    }
                    if let Some(s) = uploading {
                        costs::ring_end(list, &s);
                        stamps.push(s);
                    }
                    let hashing = costs::ring_begin(list, costs::HASHED);
                    list.SetComputeRootSignature(&work.root);
                    list.SetPipelineState(&work.pso);
                    list.SetComputeRootUnorderedAccessView(3, work.differs.0.GetGPUVirtualAddress());
                    for (shadow, ranges) in &dirty {
                        let (Some((_, Some(before), _)), size) = (shadow.card_sides(), shadow.card_hash_size()) else {
                            continue;
                        };
                        // No twin (it cost the card the copy's size again,
                        // 399 MB in run 75): `before` holds a 128-bit hash
                        // of each 64 KiB piece. The pieces just sent up are
                        // hashed again, all of them the first time; the
                        // compare after the lists hashes the declared
                        // pieces and flags those whose hash is another.
                        list.SetComputeRootShaderResourceView(1, shadow.buffer.GetGPUVirtualAddress());
                        list.SetComputeRootUnorderedAccessView(2, before);
                        let joins = rehash_runs() || own.is_some();
                        let is_whole = whole.iter().any(|s| Arc::ptr_eq(s, shadow));
                        let runs: Vec<crate::shadow::CardSpan> = if is_whole {
                            vec![shadow.card_run(0, usize::MAX)]
                        } else {
                            // (In order: the next of the same piece, of the
                            // tens of thousands there are, says nothing.)
                            let mut runs: Vec<crate::shadow::CardSpan> = Vec::new();
                            for run in ranges.iter().map(|&(a, b)| shadow.card_run(a, b)) {
                                match runs.last_mut() {
                                    Some(last) if joins && (last.first, last.pieces) == (run.first, run.pieces) => last.to = last.to.max(run.to),
                                    _ => runs.push(run),
                                }
                            }
                            runs
                        };
                        // The same pieces in fewer passes (`rehash_runs`).
                        let runs = if joins { crate::shadow::joined_piece_runs(runs) } else { runs };
                        // NVIDIA only (`MUD_NV_LAZY_COMPARE_MB`): pieces left
                        // out of a compare are not hashed again when sent
                        // (`crate::nv::lazy_compare::hold_back`).
                        let runs = if !is_whole && crate::nv::lazy_compare::on(shadow) {
                            crate::nv::lazy_compare::hold_back(shadow, runs)
                        } else {
                            runs
                        };
                        // (A buffer the pass reads that nothing here wrote
                        // goes from common to readable on its own.)
                        if !runs.is_empty() && !left.iter().any(|(b, _)| b.as_raw() == shadow.buffer.as_raw()) {
                            sync_job::leave(&mut left, &shadow.buffer, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
                        }
                        CARD_PASSES[0].fetch_add(runs.len() as u64, Ordering::Relaxed);
                        CARD_PASSES[1].fetch_add(runs.iter().map(|r| u64::from(r.pieces)).sum::<u64>(), Ordering::Relaxed);
                        // (`MUD_HOME_CENSUS`: by the copy's memory and buffer.)
                        crate::home::hashed(shadow.census_name(), runs.iter().map(|r| u64::from(r.pieces)).sum());
                        for run in runs {
                            card_pass(list, &run, size as u32, 0, 0);
                        }
                    }
                    if in_job {
                        sync_job::back_to_common(list, &left);
                    }
                    if let Some(s) = hashing {
                        costs::ring_end(list, &s);
                        stamps.push(s);
                    }
                    list.Close()?;
                    if in_job {
                        let cast: ID3D12CommandList = list.cast()?;
                        // (While the card's costs are measured: when the
                        // call that takes it is made, `costs::called`.)
                        if let Some(s) = uploading {
                            costs::await_call(&cast, &s);
                        }
                        in_job_list = Some(cast);
                    } else {
                        // (With `cq` stage 2: behind the compute submissions
                        // on the card that use those copies.)
                        let synced: Vec<usize> = dirty.iter().map(|(s, _)| Arc::as_ptr(s) as usize).collect();
                        cq::fetch(self, &[Some(list.cast()?)], Some(&synced));
                    }
                    Ok(())
                })()
            };
            if let Err(e) = recorded {
                fail(format_args!("host copies in the card's memory could not be brought up to date ({e})"));
            }
            used.push((false, sync));
            // Numbered, it is held until on the queue (a fetch of pieces
            // meanwhile runs ahead of it).
            if in_job_list.is_some() && order.is_some() {
                sync_job::hold(sent_as);
                held = Some(sent_as);
            }
        }
        drop(order);
        let mut plan = CardPlan {
            ranges: Vec::new(),
            check: None,
            queued: false,
            probe: None,
            _synced: dirty.into_iter().map(|(shadow, _)| shadow).collect(),
            _flight_guards: card_guards,
            lists: used,
            sent_as,
            looks,
            sends: own.map(send::Own::memory),
            up,
            results_half: 0,
            stamps,
            sync: in_job_list,
            held,
        };
        // Each byte once, as the copy-back joins the declared ranges. The
        // results go behind those of plans still in the air (in the half
        // taken now, `ResultsArea`).
        let mut at = work.area.start();
        // (`MUD_COMPARE_SKIP_RING`: the ring's ranges, and what was left out.)
        let ring = if skip_ring_on() { constant_ring() } else { None };
        let mut ring_left = [0u64; 2];
        for (shadow, ranges) in &declared {
            let mut sorted = ranges.clone();
            sorted.sort_unstable();
            let mut spans: Vec<(usize, usize)> = Vec::new();
            for (from, to) in sorted {
                match spans.last_mut() {
                    Some(last) if from <= last.1 => last.1 = last.1.max(to),
                    _ => spans.push((from, to)),
                }
            }
            let twin = shadow.card_sides().is_some_and(|(_, before, _)| before.is_some());
            // NVIDIA only (`MUD_NV_LAZY_COMPARE_MB`, `crate::nv::lazy_compare`).
            let lazy = twin && crate::nv::lazy_compare::on(shadow);
            for (from, to) in spans {
                let Some(span) = shadow.card_span(from, to) else {
                    continue;
                };
                if ring.as_ref().is_some_and(|ring| in_ring(ring, from, to)) {
                    ring_left[0] += 1;
                    ring_left[1] += u64::from(span.pieces);
                    continue;
                }
                if lazy {
                    // Only what it picks; the rest is left pending.
                    let start = shadow.span().0 as usize;
                    for (i0, i1) in crate::nv::lazy_compare::select(shadow, &span) {
                        let (lo, hi) = (shadow.card_piece(&span, i0).0, shadow.card_piece(&span, i1 - 1).1);
                        if lo >= hi {
                            continue;
                        }
                        let span = shadow.card_run(lo, hi);
                        let compared = work.area.fits(at, span.pieces);
                        plan.ranges.push(CardRange {
                            shadow: shadow.clone(),
                            declared: (start + lo, start + hi),
                            span,
                            at,
                            compared,
                            picked: false,
                            lazy: true,
                        });
                        if compared {
                            at += span.pieces;
                        }
                    }
                    continue;
                }
                let compared = twin && work.area.fits(at, span.pieces);
                plan.ranges.push(CardRange {
                    shadow: shadow.clone(),
                    declared: (from, to),
                    span,
                    at,
                    compared,
                    picked: false,
                    lazy: false,
                });
                if compared {
                    at += span.pieces;
                }
            }
        }
        // NVIDIA only (`MUD_NV_LAZY_COMPARE_MB`): the pieces forced by a send
        // and the sweep's next ones, of the copies declared or sent up here.
        if crate::nv::lazy_compare::min().is_some() {
            let mut copies: Vec<Arc<crate::shadow::Shadow>> = Vec::new();
            for shadow in declared.iter().map(|d| &d.0).chain(plan._synced.iter()) {
                if crate::nv::lazy_compare::on(shadow)
                    && shadow.card_sides().is_some_and(|(_, before, _)| before.is_some())
                    && !copies.iter().any(|s| Arc::ptr_eq(s, shadow))
                {
                    copies.push(shadow.clone());
                }
            }
            for shadow in copies {
                let start = shadow.span().0 as usize;
                for span in crate::nv::lazy_compare::sweep(&shadow) {
                    let compared = work.area.fits(at, span.pieces);
                    plan.ranges.push(CardRange {
                        shadow: shadow.clone(),
                        declared: (start + span.from as usize, start + span.to as usize),
                        span,
                        at,
                        compared,
                        picked: false,
                        lazy: true,
                    });
                    if compared {
                        at += span.pieces;
                    }
                }
            }
        }
        for (shadow, from, len) in looked {
            if ring.as_ref().is_some_and(|ring| in_ring(ring, *from, from + len)) {
                ring_left[0] += 1;
                continue;
            }
            let twin = shadow.card_sides().is_some_and(|(_, before, _)| before.is_some());
            if let Some(span) = shadow.card_span(*from, from + len)
                && twin
                && work.area.fits(at, span.pieces)
            {
                plan.ranges.push(CardRange {
                    shadow: shadow.clone(),
                    declared: (*from, from + len),
                    span,
                    at,
                    compared: true,
                    picked: true,
                    lazy: false,
                });
                at += span.pieces;
            }
        }
        if ring_left[0] > 0 {
            RING_SKIPS[0].fetch_add(ring_left[0], Ordering::Relaxed);
            RING_SKIPS[1].fetch_add(ring_left[1], Ordering::Relaxed);
            RING_SKIPS[3].fetch_add(1, Ordering::Relaxed);
            if !plan.ranges.iter().any(|r| r.compared) {
                RING_SKIPS[2].fetch_add(1, Ordering::Relaxed);
            }
        }
        // (Counted out from here: `Host::card_done` gives it back.)
        plan.results_half = work.area.took(at);
        if plan.ranges.iter().any(|r| r.compared) {
            let _compared = Timed::new(3);
            if probes::empty_wanted()
                && let Some(e) = check_list(&mut work.check)
            {
                if let Some((l, s)) = probes::empty_list(&e) {
                    plan.probe = Some(l);
                    plan.stamps.push(s);
                }
                plan.lists.push((true, e));
            }
            let Some(check) = check_list(&mut work.check) else {
                fail(format_args!("no host list for the compare of host copies in the card's memory"));
            };
            let (allocator, list) = &check;
            COMPARES[if queued { 2 } else { usize::from(kind == D3D12_COMMAND_LIST_TYPE_COMPUTE) }].fetch_add(1, Ordering::Relaxed);
            plan.queued = queued;
            // SAFETY: the list's last run finished (its submission was
            // waited for, and it came back after that); live buffers; the
            // compare's own root signature.
            let (mut comparing, mut barrier) = (None, None);
            let recorded = unsafe {
                (|| -> windows::core::Result<ID3D12CommandList> {
                    allocator.Reset()?;
                    list.Reset(allocator, None)?;
                    // What the submission's shaders wrote, first (`probes`).
                    (barrier, comparing) = probes::compare_begin(list);
                    list.SetComputeRootSignature(&work.root);
                    list.SetPipelineState(&work.pso);
                    list.SetComputeRootUnorderedAccessView(3, work.differs.0.GetGPUVirtualAddress());
                    for r in plan.ranges.iter().filter(|r| r.compared) {
                        let (Some((_, Some(before), _)), size) = (r.shadow.card_sides(), r.shadow.card_hash_size()) else {
                            continue;
                        };
                        list.SetComputeRootShaderResourceView(1, r.shadow.buffer.GetGPUVirtualAddress());
                        list.SetComputeRootUnorderedAccessView(2, before);
                        // (What is only looked at keeps its hashes: what
                        // changed there is the next declared range's to land.)
                        // (`lazy`'s keep what they find: a piece left out
                        // keeps its old hashes, one compared takes new ones.)
                        card_pass(list, &r.span, size as u32, r.at, if r.lazy || flown && !r.picked { 2 } else { 1 });
                        CARD_PASSES[2].fetch_add(1, Ordering::Relaxed);
                    }
                    if let Some(s) = &comparing {
                        costs::ring_end(list, s);
                    }
                    list.Close()?;
                    list.cast()
                })()
            };
            match recorded {
                Ok(list) => {
                    // (While the card's costs are measured: when the call that
                    // takes it is made, to tell a late call from the list's
                    // own start, `costs::called`.)
                    if let Some(s) = &comparing {
                        costs::await_call(&list, s);
                    }
                    plan.check = Some(list);
                }
                Err(e) => fail(format_args!("the compare of host copies in the card's memory could not be recorded ({e})")),
            }
            plan.stamps.extend(comparing.into_iter().chain(barrier));
            plan.lists.push((true, check));
            // The census (`MUD_HOME_CENSUS`): each range compared, by the
            // memory and the title's buffer it lies in.
            if crate::home::census_on() {
                for r in plan.ranges.iter().filter(|r| r.compared) {
                    crate::home::compared(r.declared.0, r.shadow.census_name(), r.span.pieces);
                }
            }
        }
        Some(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ring's globals make its two ranges only when they look like a
    /// ring (`MUD_COMPARE_SKIP_RING`).
    #[test]
    fn the_constant_ring_is_taken_from_its_globals_only_when_they_look_like_one() {
        let (gpu, cpu) = (0x7_0000_0000, 0x7_0000_0000);
        assert_eq!(ring_of(gpu, cpu, 32 << 18), Some([(gpu, gpu + (8 << 20)), (cpu, cpu + (8 << 20))]));
        // Not made yet, not on 64 KiB, too small or too big.
        assert_eq!(ring_of(0, cpu, 8 << 20), None);
        assert_eq!(ring_of(gpu + 0x100, cpu, 8 << 20), None);
        assert_eq!(ring_of(gpu, cpu, 64 << 10), None);
        assert_eq!(ring_of(gpu, cpu, 2 << 30), None);
    }

    /// Only a range wholly in one of the ring's ranges is left out.
    #[test]
    fn only_ranges_wholly_in_the_ring_are_left_out_of_the_compare() {
        let ring = [(0x1000_0000, 0x1080_0000), (0x2000_0000, 0x2080_0000)];
        assert!(in_ring(&ring, 0x1000_0000, 0x1080_0000));
        assert!(in_ring(&ring, 0x2040_0000, 0x2040_0100));
        // Across its end, before it, empty.
        assert!(!in_ring(&ring, 0x107f_ff00, 0x1080_0100));
        assert!(!in_ring(&ring, 0x0fff_0000, 0x1000_0100));
        assert!(!in_ring(&ring, 0x1000_0000, 0x1000_0000));
    }
}
