//! Host pipelines are made by workers, from the start on: every pipeline
//! the list of an earlier run names ([`listed`], `super::created`) and
//! every one the title creates is queued at once, and the title is kept at
//! its menu until the queue is empty ([`holding_input`]), with the count
//! across the top of the picture ([`progress`]). Translating a shader and
//! the host driver's compile take from milliseconds to seconds each, and
//! the title draws with any of its 84,000 pipelines with no word before:
//! made at the first draw, each held the title's thread for its making
//! (one run: 1,050 first uses in 19 minutes of driving, 809 made by
//! title threads).
//!
//! A draw or dispatch whose pipeline is still not made (a first run has no
//! list, and the title creates its second batch 23 s before its world)
//! asks for it ahead of the queue and waits ([`ready`]).
//!
//! By default, a graphics pipeline made before any draw asked for it is released as
//! soon as it is made ([`Pending::make`]): what its making leaves is its
//! cached blob on disk (`super::blobs`), compiled if the host had none or
//! refused the one it had, and the first draw with it makes it again from
//! that blob, in milliseconds, on the thread that asks ([`claim`]). Kept
//! alive, each of the 95,000 held its own cache of the driver's code and
//! its SPIR-V in the host's memory for the whole run (11.7 GB resident in
//! one run, the size of the blobs on disk), for the few thousand a
//! session draws with. Set `keep_graphics_pipelines = on` or
//! `CMAC_KEEP_GRAPHICS_PIPELINES=1` to retain those pipelines through first use.
//!
//! A compute pipeline is kept from its making on, as the title holds its
//! own: it creates each of its few thousand before its world. They are the
//! slowest to make again from a blob, a thread that dispatches with one not
//! made makes it itself, and a dispatch dropped meanwhile loses what later
//! passes and frames read ([`Pending::lasting`]).

// (`BTreeSet` for cmac's shaders-being-compiled note, #4434, merged 2026-12-09.)
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{PipelineKey, Shader};
use super::host::{GraphicsState, HostPipeline};

// The pipelines the memory guard kept back at the start, made later
// (2026-12-22).
mod resume;

/// Sentinel for [`Pending::dropped_frame`] when no budgeted wait has missed yet.
const NO_DROPPED_FRAME: u64 = u64::MAX;

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    shaders: Vec<Arc<Shader>>,
    pub(crate) graphics: Option<Arc<GraphicsState>>,
    queue_state: AtomicU8,
    /// The worker making it now, as its index plus one; 0 while no worker
    /// is ([`Queue::pop`] sets it, the worker clears it when done): whose
    /// priority a thread that waits for it raises ([`boost_maker`]).
    maker: AtomicU32,
    made: OnceLock<Option<HostPipeline>>,
    /// `made` once a first use is counted, for a lone pointer read; a
    /// shared one's only, which `SHARED` keeps for good (`super::hot_flags_cache`;
    /// vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 8af762a, 2026-12-20).
    drawn: super::Published<HostPipeline>,
    /// What identifies it across runs (shader containers and state).
    key: PipelineKey,
    /// The frame a draw or dispatch first asked for it in ([`first_ask`]).
    asked: AtomicU64,
    /// It was made with nothing asking for it and released
    /// ([`Pending::make`]): the title's creation of it queues it no more
    /// ([`queue`]), the first draw or dispatch with it does.
    warmed: AtomicBool,
    /// Created by the title during its world's load (after the menu's hold,
    /// before the render phases): made and kept, since the world draws it
    /// within seconds ([`created`]).
    world: AtomicBool,
    /// Rev 5, 2026-12-15. An early bind consumes one spare slot until the first draw.
    hint: AtomicU8,
    /// Draws and dispatches dropped while it was being made: how many, the
    /// first and the last frame ([`note_dropped`]).
    #[cfg(feature = "diagnostics")]
    dropped: Mutex<Option<(u64, u64, u64)>>,
    /// Latest title frame in which a budgeted wait (`CMAC_PIPELINE_WAIT_MS`)
    /// dropped a draw with this pipeline (`NO_DROPPED_FRAME` while never
    /// dropped). Tracking the latest missed frame instead of a boolean
    /// prevents same-frame repeats (including zero-budget returns and
    /// out-of-order concurrent misses) from escalating into an unbounded
    /// `wait_for` / inline `claim()` while a worker is building the PSO, while
    /// preserving strictly-later-frame full-wait protection (#335).
    dropped_frame: AtomicU64,
    /// The quad mask variant of this one's pipeline ([`Pending::quad_of`]),
    /// made with its graphics state.
    base: Option<Arc<Pending>>,
    /// Queued by the list of earlier runs with `CMAC_PLAY_COMPILE=1` and not
    /// created by the title or taken yet: made at the pace of
    /// `super::play_compile` ([`Queue::listed`]). Added 2026-12-07, S2.3.
    listed: AtomicBool,
    /// Taken by a worker as one of those ([`listed_made`]; 2026-12-07).
    in_play: AtomicBool,
    /// A wait for a worker reached `CMAC_PIPELINE_WAIT_MOST_S` ([`wait_for`]):
    /// later draws wait as without the watchdog's feed (2026-12-07, Round 5
    /// R5-1.5, the twin of Mudskipper's `MUD_PIPELINE_WAIT_MOST_S`).
    gave_up: AtomicBool,
    /// Left out by the compiler guard (`warm-bad.txt`, [`guard_left`]): its draws and
    /// dispatches dropped are counted for the black box ([`guard_dropped`]; 2026-12-27, c11).
    guard_left: AtomicBool,
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Arc<GraphicsState>>) -> Pending {
        let described = graphics.as_deref().map(GraphicsState::describe);
        Self::new_described(shaders, graphics, described.as_deref().unwrap_or(""))
    }

    pub(crate) fn new_described(
        shaders: Vec<Arc<Shader>>,
        graphics: Option<Arc<GraphicsState>>,
        described: &str,
    ) -> Pending {
        let key = key_of_described(shaders.iter().map(|s| (s.stage, s.hash.as_str())), described);
        Pending {
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            maker: AtomicU32::new(0),
            made: OnceLock::new(),
            drawn: Default::default(),
            key,
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            world: AtomicBool::new(false),
            hint: AtomicU8::new(UNSEEN),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            dropped_frame: AtomicU64::new(NO_DROPPED_FRAME),
            base: None,
            listed: AtomicBool::new(false),
            in_play: AtomicBool::new(false),
            gave_up: AtomicBool::new(false),
            guard_left: AtomicBool::new(false),
        }
    }

    /// What the quad mask variant of `base`'s host pipeline is made from
    /// (`super::quad_pipeline`): the same shaders and graphics state, and a key
    /// of its own.
    pub(crate) fn quad_of(base: &Arc<Pending>) -> Pending {
        Pending {
            shaders: base.shaders.clone(),
            graphics: None,
            queue_state: AtomicU8::new(NOT_QUEUED),
            maker: AtomicU32::new(0),
            made: OnceLock::new(),
            drawn: Default::default(),
            key: base.key.quad_key(),
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            world: AtomicBool::new(false),
            hint: AtomicU8::new(UNSEEN),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            dropped_frame: AtomicU64::new(NO_DROPPED_FRAME),
            base: Some(base.clone()),
            listed: AtomicBool::new(false),
            in_play: AtomicBool::new(false),
            gave_up: AtomicBool::new(false),
            guard_left: AtomicBool::new(false),
        }
    }

    /// What identifies it across runs ([`key_of`]).
    pub(crate) fn key(&self) -> PipelineKey {
        self.key
    }

    /// Makes the host pipeline, and keeps it if it is a compute pipeline,
    /// if a draw has asked for it or if it cannot be made (which is kept
    /// as the answer); a graphics pipeline nothing has asked for is
    /// released, its blob on disk, and stands as not queued again. That
    /// choice is made under the queue's lock, where a first ask queues it
    /// ([`start`]): an ask before the choice is seen by it, and one after
    /// finds the pipeline not queued.
    fn make(&self) {
        self.catch_make(|| self.make_inner());
    }

    // From LarpCity (larpcity/larp, GPL-3.0) #1586 cf0996a2b (mihalij, ExzoTikStyle, vanya890): a making that panics
    // marks its pipeline unavailable and wakes its waiters; the worker goes on (2026-12-12, round 8).
    /// A translator panic must not kill a worker or leave WAITING permanently elevated.
    /// The caller still accounts for this pipeline after this returns.
    fn catch_make(&self, make: impl FnOnce()) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).is_ok() {
            return;
        }
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let unavailable = if self.made.get().is_some() {
            matches!(self.made.get(), Some(None))
        } else {
            self.made.set(None).is_ok()
        };
        done.notify_all();
        // 2026-12-15: retain progress but never certify a panicked pass.
        LISTED_FAILED.store(true, Ordering::Release);
        tracing::error!(pipeline = %self.key, unavailable, "pipeline: making panicked");
    }

    fn make_inner(&self) {
        if self.made.get().is_some() {
            return;
        }
        let why = left_out(&self.shaders).or_else(|| {
            // (The guard's file keeps keys as text; cmac's keys are 16 bytes
            // since its leak fixes, so they are written out here, 2026-12-08.)
            // Rev 6, 2026-12-15. Avoid allocating 84,000 temporary key
            // strings on a warm launch. The compiler guard still checks each.
            // (2026-12-27, c11: and only the form that crashed or hung, made only for a key the
            // file names, `super::guard::form_of`.)
            let form = || form_of(&self.shaders);
            let bad = if crate::rev5::warmup() {
                let hex = self.key.hex_bytes();
                super::guard::is_bad(std::str::from_utf8(&hex).expect("ASCII pipeline key"), form)
            } else {
                super::guard::is_bad(&self.key.to_string(), form)
            };
            let skip = bad?;
            self.guard_left.store(true, Ordering::Relaxed);
            guard_left(self, skip);
            Some("the driver's compiler crashed or hung on it before (CMAC_COMPILER_GUARD, warm-bad.txt)")
        });
        if let Some(why) = why {
            // Counted for the stats line (R2-V1, 2026-12-06: [`left_out_count`]).
            LEFT_OUT.fetch_add(1, Ordering::Relaxed);
            tracing::info!(pipeline = %self.key, reason = why, "pipeline: left out");
            let _ = self.made.set(None);
            // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad (#4037): no
            // lock taken when no thread waits (2026-12-10).
            notify_done();
            return;
        }
        // `CMAC_WARM_SKIP_RT=1` with `CMAC_RT=off` (S2.5, 2026-12-07; the
        // twin of Mudskipper's `MUD_WARM_SKIP_RT`, off unless set): a listed
        // pipeline whose programs trace rays is not made while nothing has
        // asked for it. It stands as not queued again, as a released one
        // does: a draw or dispatch with it later queues and makes it, so
        // nothing is dropped for good. The check translates its shaders here
        // (the make would have), and only with the switch on.
        if rt_left_out()
            && self.asked.load(Ordering::Relaxed) == u64::MAX
            // (The host code through its slot, read back if it was let go:
            // `CMAC_SHED_DXIL`, MiniXS 179d80e, 2026-12-10.)
            && self.shaders.iter().any(|s| s.dxil_bytes(false).is_some_and(|dxil| traces_rays(&dxil)))
        {
            let left = {
                let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                let asked = self.asked.load(Ordering::Relaxed) != u64::MAX;
                if !asked {
                    self.warmed.store(true, Ordering::Relaxed);
                    self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
                }
                !asked
            };
            if left {
                RT_LEFT_OUT.fetch_add(1, Ordering::Relaxed);
                // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad (#4037): no
            // lock taken when no thread waits (2026-12-10).
                notify_done();
                return;
            }
        }
        let host = || match &self.base {
            None => {
                let _compile = super::guard::Compile::begin();
                HostPipeline::new(&self.shaders, self.graphics.as_deref(), false)
            }
            Some(base) => {
                let made = {
                    let _compile = super::guard::Compile::begin();
                    HostPipeline::new(&self.shaders, base.graphics.as_deref(), true)
                };
                if let Some(p) = &made {
                    tracing::debug!(shaders = ?self.shaders, pixel_stage_added = p.quad_stage, "quad mask variant: made");
                    #[cfg(feature = "diagnostics")]
                    crate::draw::quad_variant_made(p.quad_stage);
                }
                made
            }
        };
        // A graphics pipeline nothing has asked for is made only for its
        // blob (released below), so not at all when its blob is there
        // already (`super::blobs::unless_on_disk`): at a start after the
        // first, the listed ones were all read and created from their blobs
        // and released again, 102,687 in 43 to 47 s of the menu's hold
        // (two runs: 17 GB of blobs read). A draw asking for it
        // since makes it now; one asking later finds it released.
        // In resident mode an existing blob must still become a live D3D12
        // object during warmup, including for a quad-mask variant. Graphics
        // pipelines that draws asked for in earlier runs (`drawn-pipelines.txt`)
        // are also kept resident unless opted out or Windows commit headroom is low.
        let compute = self.computes();
        // 2026-12-22, vodka v0.8.1's re-check at each admission near the floor
        // ([`admissions_until_sample`]): before the world shows, one the guard
        // stands over has it sampled again when its count is spent, so a pause
        // ends at the memory's return and not 64 kept builds or 30 s later.
        if !compute && before_world() && resume::wanted(self) {
            guard_admission(&GUARD_ADMISSIONS_LEFT, refresh_drawn_commit_guard);
        }
        let keep_drawn = !compute && keep_drawn_pipeline(self.key);
        // Loading draw history for the first time can publish a commit pause.
        let commit_low = DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
        // A quad mask variant is kept once made, under the same commit
        // guard as the drawn ones: the runs list a few hundred
        // (`super::created::note_quad`) and make them while the title is
        // held; released there, each was made again at its first draw, and
        // drawn whole with its base pipeline until then ([`ready`]), which
        // shows (dithered clouds flickering).
        let keep_quad = !compute && keeps_quad_variant(self.base.is_some(), commit_low);
        // One the title created during its world's load (`CMAC_KEEP_WORLD_LOAD`)
        // is made and kept too, as if a draw had asked for it, under the same
        // commit guard as the drawn ones and the quad mask variants.
        let world = !compute && kept_under_commit_guard(self.world.load(Ordering::Relaxed), commit_low);
        // (Ours: every one kept on an NVIDIA card, [`keep_all`],
        // `CMAC_KEEP_PIPELINES`; kept in the R5-3 merge, 2026-12-07.)
        // The guarded keeps are checked again against the headroom sampled
        // here (upstream #4499, ported 2026-12-10); `keep_all` is not guarded.
        let always_keep = compute || keep_graphics_pipelines() || keep_all();
        // 2026-12-15. Sample headroom on the worker, never the recorder.
        // If a draw races this check it can still claim the normal make.
        let early = self.hint.load(Ordering::Acquire) == EARLY;
        let hinted = early && !commit_low && hint_headroom(avail_phys_bytes(), commit_headroom_now());
        if early && !hinted && self.release_if_unasked(false) {
            // This entry was already warmed. With no memory for an early
            // make leave it alone, including if its disk entry disappeared.
            notify_done();
            return;
        }
        // vodka's shadow tier (`LARP_PRELOAD_NO_DEPTH=auto`, its default):
        // every depth-only pipeline is kept from the start, not only the
        // drawn ones, while 4 GiB of memory stay free ([`keeps_shadow_caster`]).
        let shadow = !compute && !commit_low && keeps_shadow_caster(self.graphics.as_deref());
        let guarded = keep_drawn || keep_quad || world || hinted || shadow;
        let keep_resident = always_keep || kept_under_commit_guard(guarded, commit_low);
        let warming = self.needs_blob_only(keep_resident);
        // A pipeline made only for its blob, whose blob the warm manifest
        // names and is on disk, is passed over without being described
        // (`super::manifest`): no translation, no root signature.
        let expected = if warming { super::manifest::expected(self.key) } else { None };
        let decision = super::manifest::warm_decision(
            super::manifest::mode(),
            warming,
            expected.is_some(),
            expected.as_deref().is_some_and(super::blobs::on_disk),
        );
        let skip = decision == super::manifest::Warm::Skip;
        // 2026-12-15: join the discovery key to the blob key, including hits
        // skipped without translating (optional private trace only).
        if crate::rev3::trace() {
            tracing::info!(pipeline = %self.key, blob = expected.as_deref().unwrap_or("-"), skip,
                "pipeline cache event: starting");
        }
        // 2026-12-15. Clear stale driver samples, including one left by a panic.
        // 2026-12-17. Separate a real first compile from a cached driver
        // load even on a scored run. No per-draw instrumentation is needed.
        let after_load = PHASES_DONE.load(Ordering::Relaxed);
        if after_load {
            super::first_use::clear_driver();
        }
        let warmed = warm_or_make(
            skip,
            || {
                forget_described();
                let (made, passed) = super::blobs::unless_on_disk(warming, host);
                let name = super::blobs::take_last_name();
                let checked = match (decision, expected.as_deref()) {
                    (super::manifest::Warm::Verify, Some(expected)) => {
                        super::manifest::verified(self.key, expected, name.as_deref())
                    }
                    _ => true,
                };
                if made.is_some() || passed {
                    super::manifest::note(self.key, name, super::samplers::take_run_own());
                } else if !checked {
                    super::manifest::forget(self.key);
                }
                (made, passed)
            },
            || self.release_if_unasked(keep_resident),
            || {
                forget_described();
                let made = host();
                if made.is_some() {
                    let name = super::blobs::take_last_name();
                    super::manifest::note(self.key, name, super::samplers::take_run_own());
                }
                made
            },
        );
        // Passed over and released: only now is it not made.
        let (passed_over, skipped) = passed_over_counted(skip, warmed.is_none());
        if passed_over {
            super::blobs::PASSED_OVER.fetch_add(1, Ordering::Relaxed);
        }
        if skipped {
            super::manifest::SKIPPED.fetch_add(1, Ordering::Relaxed);
        }
        let Some(made) = warmed else {
            // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad (#4037): no
            // lock taken when no thread waits (2026-12-10).
            notify_done();
            return;
        };
        // A worker or the progress thread can pause retention while the driver builds.
        // A draw that asked meanwhile still wins under the queue lock in release_if_unasked.
        let keep_finished = always_keep
            || (made.is_some()
                && retain_built_graphics(guarded, &GUARDED_BUILDS, &DRAWN_COMMIT_LOW, refresh_drawn_commit_guard));
        // 2026-12-15. The final decision includes racing asks and memory pressure.
        // A failed hint alone cannot make a later real draw permanently
        // unavailable. Check for a racing draw under the usual queue lock.
        let published = if made.is_none() && hinted {
            !self.release_if_unasked(false)
        } else {
            made.is_none() || !self.release_if_unasked(keep_finished)
        };
        if after_load {
            super::first_use::made(self.key, self.maker.load(Ordering::Relaxed), published && made.is_some());
        }
        if published {
            if world && keep_finished && made.is_some() {
                WORLD_LOAD_KEPT.fetch_add(1, Ordering::Relaxed);
            }
            let kept = if compute { &KEPT_COMPUTE } else { &KEPT_FOR_DRAWS };
            kept.fetch_add(u64::from(made.is_some()), Ordering::Relaxed);
            // (`CMAC_PSO_PREBIND=1`: set once on a list of ours while no draw can see it yet, at the
            // start and at a later make alike; `super::prebind`, from vodka v0.7.7, 2026-12-18.)
            if let Some(p) = made.as_ref() {
                super::prebind::record(p);
                index_pipeline_name(&p.name);
                // (`CMAC_INLINE_GRAPHICS_BIND=1`: its inline sibling, before the world or never; 2026-12-22.)
                super::inline_v2::graphics_made(p, self.key, &self.shaders, self.graphics.as_ref());
                // (`CMAC_TUNE`: a planned program's self-tuning siblings, before the world or never; one load
                // without a plan. 2026-12-23. Its graphics arm, `CMAC_TUNE_DRAWS`, takes the pipeline's
                // shaders and state, as inline_v2's above: the learning plan's §5b B2g.)
                crate::tune::siblings::made(p, self.key, &self.shaders, self.graphics.as_ref(), &DRAW_MAKER);
                // (p05-s3, 2026-12-26, `CMAC_AMD_P05S3_TWIN` on an AMD card: 39f0's hand build made beside its
                // translation for the twin check, never bound for play; one load without it, on every card.)
                crate::amd_speed::shader_replace::p05s3_twin::made(p);
                // (Translator plan phase 3, 2026-12-28, `CMAC_AMD_HAND_TWIN` on an AMD card: the named compute
                // hand program made beside its translation, likewise; one load without it.)
                crate::amd_speed::shader_replace::hand_twin::made(p);
            }
            let _ = self.made.set(made);
        } else if made.is_some() {
            RELEASED.fetch_add(1, Ordering::Relaxed);
            drop(made);
        }
        {
            // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad (#4037): no
            // lock taken when no thread waits (2026-12-10).
            notify_done();
        }
        #[cfg(feature = "diagnostics")]
        if let Some((count, first, last)) = self.dropped.lock().unwrap_or_else(|e| e.into_inner()).take() {
            tracing::debug!(
                count,
                first,
                last,
                shaders = %self.named(),
                "pipeline: made after draws or dispatches with it were dropped while it was being made"
            );
        }
    }

    /// [`Self::make`], with a panic in it taken as the pipeline not being
    /// made. The threads that make pipelines count each one as they finish
    /// it ([`finished`]); a panic that unwound past them (the shader
    /// translator's, in one report on every worker) ended the worker with
    /// its pipeline still counted as waiting, and what waits for the count
    /// to reach zero ([`wait_until_all_made`], the startup hold and its
    /// progress line) then waited for good. From vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) PR #857, 22c4902 by kstaff123 (2026-12-12, round 8).
    /// `CMAC_PIPELINE_CATCH_PANIC=0` lets the panic end the thread as before.
    fn make_caught(&self) {
        if catch_make_panics() {
            self.make_with(Self::make);
        } else {
            self.make();
        }
    }

    /// [`Self::make_caught`] with the making given (for the tests). (vodka
    /// PR #857, 22c4902, kstaff123; 2026-12-12, round 8.)
    fn make_with(&self, make: impl FnOnce(&Self)) {
        // `AssertUnwindSafe`: what a panic in `make` can leave behind is put
        // right in `failed_by_panic` (this thread's notes for the blobs and
        // the manifest, and `made`, which is then never read half-written:
        // a `OnceLock` is set or not). The locks taken while a pipeline is
        // made (the queue's, the blobs', the manifest's, the samplers') are
        // each held for one whole update of what they guard and not across
        // the translation or the driver's compile, and every one of them is
        // taken with `into_inner` on poison; a shader's translation is a
        // `OnceLock` too, left unset by a panic in its initialiser.
        if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(self))) {
            self.failed_by_panic(panic.as_ref());
        }
    }

    /// Leaves the pipeline as [`Self::make`] leaves one that cannot be made
    /// (`None` kept as the answer, so it is not queued or made again: a draw
    /// with it is dropped as for any refused pipeline), after a panic in its
    /// making. Said once per pipeline: it is made once. (vodka PR #857,
    /// 22c4902, kstaff123; 2026-12-12, round 8.)
    fn failed_by_panic(&self, panic: &(dyn std::any::Any + Send)) {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&'static str>().copied())
            .unwrap_or("not a string");
        tracing::error!(
            key = %self.key,
            shaders = ?self.shaders,
            panic = message,
            "host pipeline: making it panicked, it is kept as not made"
        );
        // What the unwound making left on this thread: whether it makes only
        // for a blob (`super::blobs::unless_on_disk` resets that as it
        // returns, which it did not), and the last description's notes.
        let _ = super::blobs::unless_on_disk(false, || ());
        forget_described();
        let _ = self.made.set(None);
        notify_done();
    }

    /// Leaves a disk-warmed pipeline available to be queued by its first
    /// draw. An ask racing the warmup observes this change under QUEUE.
    pub(super) fn release_if_unasked(&self, keep_resident: bool) -> bool {
        if keep_resident {
            return false;
        }
        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if self.asked.load(Ordering::Relaxed) != u64::MAX {
            return false;
        }
        self.warmed.store(true, Ordering::Relaxed);
        // 2026-12-15: cancelled hints (memory guard, driver rejection or
        // retention pressure) must not consume a world slot indefinitely.
        if self.hint.load(Ordering::Acquire) == EARLY {
            used_hint(&self.hint, &HINT_SLOTS);
        }
        self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
        true
    }

    pub(super) fn needs_blob_only(&self, keep_resident: bool) -> bool {
        !keep_resident && self.asked.load(Ordering::Relaxed) == u64::MAX
    }

    /// Whether it is a compute pipeline.
    fn computes(&self) -> bool {
        matches!(self.shaders.as_slice(), [only] if only.stage == "compute")
    }

    /// Whether one of its programs is in the title's culling chain: waited
    /// for in full ([`ready`]; `CMAC_CULL_FIRST`, from vodka 64253c8, ported
    /// 2026-12-10).
    fn culls(&self) -> bool {
        self.shaders.iter().any(|s| s.cull)
    }

    /// What the host driver compiles for it, one key per shader ([`Queue::pop`]):
    /// the shared container (never freed), and the low bit for a quad mask
    /// variant's pixel stage, which is a program of its own.
    fn stage_keys(&self) -> impl Iterator<Item = usize> + '_ {
        let quad = self.base.is_some();
        self.shaders
            .iter()
            .map(move |s| Arc::as_ptr(s) as usize | usize::from(quad && s.stage == "pixel"))
    }


    /// Whether what a draw or dispatch with it would have written can be
    /// lost for good when it is dropped ([`wait_lasting`]): a dispatch's
    /// results are read by later passes and frames, and the title's
    /// decoration bake draws its characters' skin once, while it loads.
    fn lasting(&self) -> bool {
        self.computes()
            || self.shaders.iter().any(|s| crate::draw::BAKE_PIXEL_SHADERS.contains(&s.hash.as_str()))
    }

    /// Its graphics state, its base pipeline's for a quad mask variant.
    fn graphics_state(&self) -> Option<&GraphicsState> {
        self.graphics.as_deref().or_else(|| self.base.as_deref().and_then(|b| b.graphics.as_deref()))
    }

    /// Whether a draw with it may go without it while a worker makes it
    /// ([`goes_without`]): depth-tested colour geometry that is not lasting
    /// and not in the culling chain. vodka v0.8.1's `is_async_geometry`
    /// (skuza-oss/vodka, GPL-3.0-or-later), ported 2026-12-19.
    fn is_async_geometry(&self) -> bool {
        !self.lasting() && !self.culls() && self.graphics_state().is_some_and(GraphicsState::is_depth_tested_geometry)
    }

    /// Its shaders with the title's names for them, from their containers
    /// (diagnostics).
    #[cfg(feature = "diagnostics")]
    fn named(&self) -> String {
        let named: Vec<String> = self
            .shaders
            .iter()
            .map(|s| format!("{} {} {}", s.stage, s.hash, s.entry_name().unwrap_or("?")))
            .collect();
        named.join(", ")
    }
}

/// What identifies a title pipeline across runs: its shaders, by stage and
/// container hash, and a preformatted `GraphicsState::describe()` string.
pub(crate) fn key_of_described<'a>(
    shaders: impl Iterator<Item = (&'a str, &'a str)>,
    described: &str,
) -> PipelineKey {
    let mut key = blake3::Hasher::new();
    for (stage, hash) in shaders {
        key.update(stage.as_bytes());
        key.update(hash.as_bytes());
    }
    key.update(described.as_bytes());
    let mut out = [0u8; 16];
    out.copy_from_slice(&key.finalize().as_bytes()[..16]);
    PipelineKey(out)
}

/// What identifies a title pipeline across runs: its shaders, by stage and
/// container hash, and all its graphics state holds.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn key_of<'a>(
    shaders: impl Iterator<Item = (&'a str, &'a str)>,
    graphics: Option<&GraphicsState>,
) -> PipelineKey {
    let described = graphics.map(GraphicsState::describe);
    key_of_described(shaders, described.as_deref().unwrap_or(""))
}

/// A draw or dispatch with `p` was dropped while it was being made
/// (diagnostics): its first such drop is said at once, with the shaders'
/// names; how many there were, and in which frames, when it is made. (The
/// frame lines' counts of drops by reason cover one second in five.)
#[cfg(feature = "diagnostics")]
pub(crate) fn note_dropped(p: &Pending) {
    let frame = crate::frame::current();
    let mut dropped = p.dropped.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((count, _, last)) = dropped.as_mut() {
        *count += 1;
        *last = frame;
        return;
    }
    *dropped = Some((1, frame, frame));
    drop(dropped);
    tracing::debug!(
        frame,
        lasting = p.lasting(),
        shaders = %p.named(),
        "pipeline: a draw or dispatch dropped while it is being made (the first with this pipeline)"
    );
}

/// Why a pipeline has no host pipeline (diagnostics): its shaders that do
/// not translate, else "refused" or "being made"; `None` if it has one.
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

static KEEP_GRAPHICS_PIPELINES: OnceLock<bool> = OnceLock::new();

// The resident gameplay run reached about 65 GiB of process private commit.
// Warn about comparable workloads at startup without imposing a hard limit.
const STARTUP_COMMIT_HEADROOM_BYTES: u64 = 64 << 30;
const LOW_COMMIT_HEADROOM_BYTES: u64 = 8 << 30;
/// Stop retaining additional previously-drawn graphics pipelines once Windows
/// commit headroom drops below 4 GiB so 16-32 GiB PCs cannot OOM.
const DRAWN_LOW_COMMIT_HEADROOM_BYTES: u64 = 4 << 30;
/// Resume that retention once the headroom is back to 6 GiB or more: 2 GiB
/// above the floor, so a reading near it does not switch the pause on and
/// off every sample (#2446).
const DRAWN_RESUME_COMMIT_HEADROOM_BYTES: u64 = 6 << 30;
const DRAWN_COMMIT_CHECK_STRIDE: u64 = 64;
const COMMIT_SAMPLE_INTERVAL: Duration = Duration::from_secs(30);
/// The progress thread's pace before the world shows (2026-12-22): a pause of
/// the guard ends within a second of the memory's return, not up to 30 s after
/// (in the owner's last run the guard resumed 8.7 s before the render phases
/// were built, with some 3,266 pipelines still to make).
const COMMIT_SAMPLE_INTERVAL_START: Duration = Duration::from_secs(1);

/// How often the progress thread samples for the guard: every second before
/// the world shows (the start pass, the menu, the fence), every 30 s in play,
/// as before.
fn commit_sample_interval(before_world: bool) -> Duration {
    if before_world { COMMIT_SAMPLE_INTERVAL_START } else { COMMIT_SAMPLE_INTERVAL }
}

#[cfg(test)]
#[test]
fn the_guard_is_sampled_each_second_before_the_world_and_every_30_s_in_play() {
    assert_eq!(commit_sample_interval(true), Duration::from_secs(1));
    assert_eq!(commit_sample_interval(false), COMMIT_SAMPLE_INTERVAL);
    assert_eq!(COMMIT_SAMPLE_INTERVAL, Duration::from_secs(30));
    // The phases ([`before_world_for`]): the start pass, the menu after it, the
    // fence; not once the render phases are built.
    assert!(before_world_for(false, false, true, true), "the start pass");
    assert!(before_world_for(false, false, true, false), "the menu and the world's load");
    assert!(before_world_for(true, false, true, false), "the fence");
    assert!(!before_world_for(false, true, true, false), "play");
    assert!(before_world_for(true, true, true, false), "a later build of the render phases");
    assert!(before_world_for(false, false, false, true), "no fence placed: the start pass");
    assert!(!before_world_for(false, false, false, false), "no fence placed: play from the hold's end");
}

static GUARDED_BUILDS: AtomicU64 = AtomicU64::new(0);
static DRAWN_COMMIT_LOW: AtomicBool = AtomicBool::new(false);
static DRAWN_COMMIT_WARNED: AtomicBool = AtomicBool::new(false);
/// The guard is paused for want of free memory alone, the commit headroom at
/// its resume line or above: what a trim of the driver's cache views can cure
/// ([`Queue::hold`]). Set with [`DRAWN_COMMIT_LOW`].
static DRAWN_LOW_FOR_RAM: AtomicBool = AtomicBool::new(false);
/// Admissions the guard stands over that pass before it is sampled again
/// ([`guard_admission`]).
static GUARD_ADMISSIONS_LEFT: AtomicU64 = AtomicU64::new(0);

/// How many admissions pass before the next sample, after a reading that left
/// the guard `paused` or not: 63 while it is paused (it only polls for the
/// memory's return), 31 with both readings at their resume lines or above, and
/// none near the floor: every admission is checked there. From vodka v0.8.1
/// (skuza-oss/vodka, GPL-3.0-or-later, `crates/larp-gpu/src/pipeline/make.rs`
/// `RetentionChecks::allows`, lines 180-208), ported 2026-12-22 with this
/// tree's two floors (commit 4 and 6 GiB, free memory 2 and 2.5 GiB) in place
/// of its one over the tighter of the two.
fn admissions_until_sample(paused: bool, headroom_bytes: u64, physical: Option<u64>) -> u64 {
    if paused {
        63
    } else if headroom_bytes >= DRAWN_RESUME_COMMIT_HEADROOM_BYTES
        && physical.is_none_or(|n| n >= DRAWN_PHYS_RESUME_BYTES)
    {
        31
    } else {
        0
    }
}

/// One admission the guard stands over: `refresh` (a sample) when the count
/// [`admissions_until_sample`] left is spent. Before the world shows only
/// ([`Pending::make`]): in play the guard keeps the pace it had.
fn guard_admission(left: &AtomicU64, refresh: impl FnOnce()) {
    if left.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_err() {
        refresh();
    }
}

#[cfg(test)]
#[test]
fn near_the_floor_every_admission_is_checked() {
    const GIB: u64 = 1 << 30;
    // vodka v0.8.1's `RetentionChecks::allows`.
    assert_eq!(admissions_until_sample(true, 41 * GIB, Some(257 << 20)), 63, "paused: polls for recovery");
    assert_eq!(admissions_until_sample(false, 41 * GIB, Some(8 * GIB)), 31);
    assert_eq!(admissions_until_sample(false, 41 * GIB, None), 31, "a reading not given is not low");
    assert_eq!(admissions_until_sample(false, 41 * GIB, Some(2 * GIB + GIB / 4)), 0, "between floor and resume line");
    assert_eq!(admissions_until_sample(false, 5 * GIB, Some(8 * GIB)), 0, "the commit near its floor");
    let left = AtomicU64::new(2);
    let mut samples = 0;
    for _ in 0..3 {
        guard_admission(&left, || samples += 1);
    }
    assert_eq!(samples, 1, "two pass, the third samples");
    // Near the floor (none left) each one samples.
    for _ in 0..3 {
        guard_admission(&left, || samples += 1);
    }
    assert_eq!(samples, 4);
}

fn parse_keep_drawn_pipelines(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
    })
}

fn keep_drawn_pipelines_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        // The same reading as the preload run's own check (`preload_asked`),
        // so `CMAC_PRELOAD=0 ` (cmd keeps the space) is a normal run here too.
        let preload = preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref());
        !preload && parse_keep_drawn_pipelines(std::env::var("CMAC_KEEP_DRAWN_PIPELINES").ok().as_deref())
    })
}

fn drawn_commit_headroom_low(headroom_bytes: u64) -> bool {
    headroom_bytes < DRAWN_LOW_COMMIT_HEADROOM_BYTES
}

/// Count only candidates subject to the commit guard. An ordinary draw on every
/// stride boundary of the overall graphics counter used to suppress every sample.
fn retain_built_graphics(
    guarded: bool,
    builds: &AtomicU64,
    low: &AtomicBool,
    refresh: impl FnOnce(),
) -> bool {
    if !guarded || low.load(Ordering::Relaxed) {
        return false;
    }
    let previous = builds.fetch_add(1, Ordering::Relaxed);
    if previous % DRAWN_COMMIT_CHECK_STRIDE == DRAWN_COMMIT_CHECK_STRIDE - 1 {
        refresh();
    }
    !low.load(Ordering::Relaxed)
}

/// Whether the progress thread samples the system commit: for the
/// warnings of full graphics retention, for drawn-pipeline retention's
/// guard, and while the guard is paused whatever the settings (a quad mask
/// variant's worker pauses it with both off, and only a sample resumes it).
fn commit_sample_wanted(keep_graphics: bool, keep_drawn: bool, paused: bool) -> bool {
    keep_graphics || keep_drawn || paused
}

/// Whether the drawn-pipeline retention is paused after a reading of
/// `headroom_bytes`, given whether it was (`paused`): it pauses below the
/// floor, and resumes only from [`DRAWN_RESUME_COMMIT_HEADROOM_BYTES`] up.
/// A pause used to last the rest of the run, so one low reading (a browser
/// opening, or a page file Windows had not grown yet) stopped retention for
/// the whole session (#2446).
fn drawn_commit_paused(paused: bool, headroom_bytes: u64) -> bool {
    match paused {
        true => headroom_bytes < DRAWN_RESUME_COMMIT_HEADROOM_BYTES,
        false => drawn_commit_headroom_low(headroom_bytes),
    }
}

/// Reads the system commit and pauses or resumes the drawn-pipeline and
/// quad mask variant retention ([`drawn_commit_paused`]).
fn refresh_drawn_commit_guard() {
    // One refresh at a time, the sample taken under the lock: two callers
    // (workers, the progress thread) could otherwise store readings of
    // different moments out of order, and an older one clear a newer pause.
    let _one = GUARD_REFRESH.lock().unwrap_or_else(|e| e.into_inner());
    let Some(commit) = SystemCommit::sample() else {
        return;
    };
    apply_drawn_commit_guard(&commit, avail_phys_bytes());
}

/// vodka v0.8.1's floor of free physical memory for keeping the pipelines
/// earlier runs drew (`PRELOAD_DRAWN_FLOOR_BYTES`, 2 GiB), and its margin
/// above it before they are kept again (`PRELOAD_RECOVERY_MARGIN`, 512 MiB).
const DRAWN_PHYS_FLOOR_BYTES: u64 = 2 << 30;
const DRAWN_PHYS_RESUME_BYTES: u64 = DRAWN_PHYS_FLOOR_BYTES + (512 << 20);

/// [`drawn_commit_paused`], and paused too while the PC's free physical
/// memory is under vodka's floor (resumed from its margin above it): the
/// commit alone let a 31 GB PC keep pipelines with 1 GB free, the page file
/// still growing, until Windows paged the game out (2026-12-19, a 4.9 s
/// freeze). From vodka v0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, `larp-gpu`
/// `pipeline/make.rs`, `PreloadChecks`, which takes the tighter of commit
/// and physical), ported 2026-12-19. A reading Windows did not give is not low.
fn drawn_paused(paused: bool, headroom_bytes: u64, physical: Option<u64>) -> bool {
    let floor = if paused { DRAWN_PHYS_RESUME_BYTES } else { DRAWN_PHYS_FLOOR_BYTES };
    drawn_commit_paused(paused, headroom_bytes) || physical.is_some_and(|n| n < floor)
}

#[cfg(test)]
#[test]
fn drawn_retention_pauses_under_vodkas_physical_floor_too() {
    const GIB: u64 = 1 << 30;
    assert!(!drawn_paused(false, 36 * GIB, Some(8 * GIB)));
    assert!(drawn_paused(false, 36 * GIB, Some(GIB)), "1 GB free with the commit fine");
    assert!(drawn_paused(true, 36 * GIB, Some(2 * GIB + GIB / 4)), "not back before the margin");
    assert!(!drawn_paused(true, 36 * GIB, Some(3 * GIB)));
    assert!(drawn_paused(false, 3 * GIB, Some(8 * GIB)), "the commit guard stands");
    assert!(!drawn_paused(false, 36 * GIB, None));
}

/// Whether the guard, `paused` after a reading (`was` before it), is paused
/// for want of free memory alone: the commit headroom would not pause it
/// ([`drawn_commit_paused`]). Then the driver's cache views taken out of the
/// working set end the pause; under a commit pause no trim helps (vodka
/// v0.8.1's `preload_delay` never waits "for commit pressure to be relieved by
/// a trim"). 2026-12-22.
fn paused_for_ram(was: bool, paused: bool, headroom_bytes: u64) -> bool {
    paused && !drawn_commit_paused(was, headroom_bytes)
}

/// Serializes [`refresh_drawn_commit_guard`].
static GUARD_REFRESH: Mutex<()> = Mutex::new(());

/// The pause or resume [`drawn_commit_paused`] gives for `commit`, said in
/// the log when it changes. Called with [`GUARD_REFRESH`] held.
fn apply_drawn_commit_guard(commit: &SystemCommit, physical: Option<u64>) {
    let was = DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
    let paused = drawn_paused(was, commit.headroom(), physical);
    // (2026-12-22: when the next admission samples, and whether a trim can end the pause.)
    GUARD_ADMISSIONS_LEFT.store(admissions_until_sample(paused, commit.headroom(), physical), Ordering::Relaxed);
    DRAWN_LOW_FOR_RAM.store(paused_for_ram(was, paused, commit.headroom()), Ordering::Relaxed);
    if paused == was {
        return;
    }
    DRAWN_COMMIT_LOW.store(paused, Ordering::Relaxed);
    if paused && !DRAWN_COMMIT_WARNED.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            used_mib = commit.used >> 20,
            limit_mib = commit.limit >> 20,
            page_file_can_grow_mib = commit.growable() >> 20,
            headroom_mib = commit.headroom() >> 20,
            floor_mib = DRAWN_LOW_COMMIT_HEADROOM_BYTES >> 20,
            resume_mib = DRAWN_RESUME_COMMIT_HEADROOM_BYTES >> 20,
            free_physical_mib = ?physical.map(|n| n >> 20),
            "pipelines: Windows commit headroom fell below 4 GiB or free memory below 2 GiB; pausing drawn-pipeline and quad mask variant retention to avoid OOM until it is back to 6 GiB"
        );
    } else {
        tracing::info!(
            used_mib = commit.used >> 20,
            limit_mib = commit.limit >> 20,
            headroom_mib = commit.headroom() >> 20,
            free_physical_mib = ?physical.map(|n| n >> 20),
            "pipelines: drawn-pipeline and quad mask variant retention {}",
            if paused {
                "paused again (Windows commit headroom below 4 GiB or free memory below 2 GiB)"
            } else {
                "resumed (Windows commit headroom and free memory back)"
            }
        );
    }
}

fn drawn_before(key: PipelineKey) -> bool {
    prior_draws().contains(&key)
}

// 2026-12-17. Share a frozen history between residency and the Balanced
// replay filter. The writer merges this run's observed draws independently.
fn prior_draws() -> &'static HashSet<PipelineKey> {
    static DRAWN: OnceLock<std::collections::HashSet<PipelineKey>> = OnceLock::new();
    DRAWN
        .get_or_init(|| {
            refresh_drawn_commit_guard();
            let drawn = super::created::drawn();
            tracing::info!(
                count = drawn.len(),
                "pipelines: graphics pipelines draws asked for in earlier runs are kept resident (CMAC_KEEP_DRAWN_PIPELINES=0 to disable)"
            );
            drawn
        })
}

/// The host pipeline [`Pending::make`] ends with for a pipeline, or `None`
/// if it was passed over for its blob and released ([`Pending::release_if_unasked`]).
///
/// `skip`: the warm manifest passes it over (`super::manifest::Warm::Skip`)
/// without describing it; otherwise `describe` makes it, loads it or passes
/// it over for its blob on disk (`super::blobs::unless_on_disk`), returning
/// what it made and whether it passed it over. Passed over either way, it is
/// released only if nothing asked for it meanwhile: the warming decision was
/// taken before (`Pending::needs_blob_only`), and a draw that asked since
/// then, under the queue's lock, makes `release` refuse, so the pipeline is
/// made here (`host`) rather than left unmade for a draw waiting for it.
fn warm_or_make<T>(
    skip: bool,
    describe: impl FnOnce() -> (Option<T>, bool),
    release: impl FnOnce() -> bool,
    host: impl FnOnce() -> Option<T>,
) -> Option<Option<T>> {
    let (made, passed) = if skip { (None, true) } else { describe() };
    if !passed {
        return Some(made);
    }
    if release() {
        return None;
    }
    Some(host())
}

/// Which counters a pipeline [`warm_or_make`] passed over adds to:
/// `super::blobs::PASSED_OVER`, and `super::manifest::SKIPPED` when the warm
/// manifest passed it over (`skip`). Neither unless it was `released`: one a
/// draw asked for meanwhile is made after all, and is counted as made.
fn passed_over_counted(skip: bool, released: bool) -> (bool, bool) {
    (released, released && skip)
}

/// Forgets what this thread's last description left for the warm manifest
/// (`super::blobs::take_last_name`, `super::samplers::take_run_own`), before
/// [`Pending::make`] describes a pipeline: what it notes is that pipeline's.
fn forget_described() {
    let _ = super::blobs::take_last_name();
    let _ = super::samplers::take_run_own();
}

/// Whether a panic while a pipeline is made is caught and the pipeline kept
/// as not made ([`Pending::make_caught`]; `CMAC_PIPELINE_CATCH_PANIC`, on
/// unless `0`, `off`, `false` or `no`; vodka has it with no switch). Read
/// once. From vodka (skuza-oss/vodka, GPL-3.0-or-later) PR #857, 22c4902 by
/// kstaff123 (2026-12-12, round 8).
fn catch_make_panics() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on_unless_off(std::env::var("CMAC_PIPELINE_CATCH_PANIC").ok().as_deref()))
}

/// A switch's value read as on unless `0`, `off`, `false` or `no` (2026-12-12, round 8).
fn on_unless_off(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| {
        v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")
    })
}

/// Whether a quad mask variant is kept resident once made: yes, unless the
/// Windows commit headroom fell below the drawn-pipeline floor
/// ([`refresh_drawn_commit_guard`]), which pauses this retention as it does
/// the drawn pipelines'.
fn keeps_quad_variant(is_quad_variant: bool, commit_low: bool) -> bool {
    kept_under_commit_guard(is_quad_variant, commit_low)
}

/// Whether a pipeline `wanted` resident is kept: not while the Windows
/// commit headroom is below the drawn-pipeline floor
/// ([`refresh_drawn_commit_guard`]). The one guard of the quad mask variants
/// ([`keeps_quad_variant`]) and of the world's load (`CMAC_KEEP_WORLD_LOAD`,
/// [`world_load_may_mark`]).
fn kept_under_commit_guard(wanted: bool, commit_low: bool) -> bool {
    wanted && !commit_low
}

/// vodka's free-memory floor for keeping pipelines no draw has asked for
/// yet (`PRELOAD_UNSEEN_FLOOR_BYTES`): both the free physical memory and
/// Windows' commit headroom.
const SHADOW_FLOOR_BYTES: u64 = 4 << 30;

/// Whether a graphics pipeline that draws only depth (no colour targets: the
/// shadow maps and the static shadow cache's cascades) is kept resident once
/// made, as vodka keeps them (vodka 0.7.7, skuza-oss/vodka, GPL-3.0-or-later,
/// `larp-gpu` `pipeline/make.rs`, `PreloadNoDepthMode::Auto` and its
/// `TIER_NO_DEPTH_SHADOW`: ~18,000 pipelines, ~600 MB, ~15 s at the start).
/// Ported 2026-12-18 for the user ((words left out)): on a 32 GB PC cmac
/// kept only the pipelines earlier runs drew, and the rest were made at their
/// first draw in play, one taking 10 s. Kept while 4 GiB of memory and of
/// commit headroom stay free, sampled every 32 pipelines; `CMAC_PRELOAD_NO_DEPTH=0`
/// turns it off.
fn keeps_shadow_caster(graphics: Option<&super::host::GraphicsState>) -> bool {
    if !graphics.is_some_and(|g| g.targets.NumRenderTargets == 0) || !shadow_tier_enabled() {
        return false;
    }
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static ROOM: AtomicBool = AtomicBool::new(true);
    if SEEN.fetch_add(1, Ordering::Relaxed).is_multiple_of(32) {
        let room = shadow_room(avail_phys_bytes(), commit_headroom_now());
        if ROOM.swap(room, Ordering::Relaxed) != room {
            tracing::info!(room, floor_mib = SHADOW_FLOOR_BYTES >> 20, "pipelines: depth-only pipelines kept resident (vodka's shadow tier) {}", if room { "again" } else { "no more: under 4 GiB free" });
        }
    }
    ROOM.load(Ordering::Relaxed)
}

/// Room for vodka's shadow tier: 4 GiB free of memory and of commit (a
/// reading Windows did not give counts as room, as vodka's does).
fn shadow_room(physical: Option<u64>, commit: Option<u64>) -> bool {
    physical.is_none_or(|n| n >= SHADOW_FLOOR_BYTES) && commit.is_none_or(|n| n >= SHADOW_FLOOR_BYTES)
}

/// `CMAC_PRELOAD_NO_DEPTH`: on unless `0`, `off`, `false` or `no` (vodka's
/// `LARP_PRELOAD_NO_DEPTH` twin; its other modes are not ported). Read once.
fn shadow_tier_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let preload = preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref());
        let on = !preload && on_unless_off(std::env::var("CMAC_PRELOAD_NO_DEPTH").ok().as_deref());
        tracing::info!(on, "pipelines: depth-only (shadow) pipelines kept resident from the start, as vodka (CMAC_PRELOAD_NO_DEPTH)");
        on
    })
}

#[cfg(test)]
#[test]
fn the_shadow_tier_keeps_to_vodkas_floor() {
    const GIB: u64 = 1 << 30;
    assert!(shadow_room(Some(8 * GIB), Some(8 * GIB)));
    assert!(shadow_room(None, None));
    assert!(!shadow_room(Some(3 * GIB), Some(8 * GIB)));
    assert!(!shadow_room(Some(8 * GIB), Some(4 * GIB - 1)));
    assert!(!keeps_shadow_caster(None));
}

fn keep_drawn_pipeline(key: PipelineKey) -> bool {
    keep_drawn_pipelines_enabled() && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed) && drawn_before(key)
}

/// Sets the startup policy before any host pipelines are created.
pub fn configure_graphics_pipeline_residency(keep: bool) {
    if KEEP_GRAPHICS_PIPELINES.set(keep).is_ok() {
        tracing::info!(keep_graphics_pipelines = keep, "pipelines: graphics pipeline residency");
        if keep {
            if let Some(commit) = SystemCommit::sample() {
                commit.report(STARTUP_COMMIT_HEADROOM_BYTES, "startup");
            } else {
                tracing::warn!("resident graphics pipelines: could not read Windows system commit");
            }
        }
    }
}

fn keep_graphics_pipelines() -> bool {
    KEEP_GRAPHICS_PIPELINES.get().copied().unwrap_or(false)
}

/// The pipeline worker count asked for in the settings file's `[layer]`
/// `preload_threads`, set once at startup (`cmac run` reads it there, as it
/// reads `keep_graphics_pipelines`). `CMAC_PRELOAD_THREADS` (or
/// `CMAC_PRELOAD_CPU`) still wins over it in [`worker_count`].
static PRELOAD_THREADS: OnceLock<Option<String>> = OnceLock::new();

/// Sets the settings file's pipeline worker count before any host pipelines
/// are created, as [`configure_graphics_pipeline_residency`] sets residency.
pub fn configure_preload_threads(value: Option<String>) {
    let _ = PRELOAD_THREADS.set(value);
}

fn configured_preload_threads() -> Option<&'static str> {
    PRELOAD_THREADS.get().and_then(|v| v.as_deref())
}

struct SystemCommit {
    used: u64,
    limit: u64,
    /// The commit limit the page files can grow to: the limit and what
    /// they can still grow ([`page_file_growth`]), read at one moment.
    /// Windows extends a page file below its maximum on demand, so part of
    /// it is commit the limit does not show yet (#2446); and as a file
    /// grows, the limit takes what the growth gives up, so the sum stays
    /// what it was and an older reading of it holds against a fresh limit.
    ceiling: u64,
}

/// One page file: its size now, the most Windows may grow it to, and the
/// free space on its volume (all bytes).
#[derive(Clone, Copy, Debug)]
struct PageFile {
    size: u64,
    most: u64,
    volume_free: u64,
}

/// How much `files` can still grow: per file, its maximum less its size
/// now, never more than its volume's free space (a volume shared by two
/// files is counted once).
fn growth_of(files: &[(PageFile, char)]) -> u64 {
    let mut per_volume: Vec<(char, u64, u64)> = Vec::new();
    for &(f, volume) in files {
        let grows = f.most.saturating_sub(f.size);
        match per_volume.iter_mut().find(|v| v.0 == volume) {
            Some(v) => v.1 = v.1.saturating_add(grows),
            None => per_volume.push((volume, grows, f.volume_free)),
        }
    }
    per_volume.iter().fold(0u64, |sum, &(_, grows, free)| {
        sum.saturating_add(grows.min(free))
    })
}

/// The drive letter of a page file named as the system names it
/// (`\??\C:\pagefile.sys`).
fn page_file_volume(name: &str) -> Option<char> {
    let path = name.strip_prefix("\\??\\").unwrap_or(name);
    let mut chars = path.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase())
        }
        _ => None,
    }
}

/// [`SystemCommit::ceiling`], `limit` (read now) and [`page_file_growth`]
/// added, read at most once every [`COMMIT_SAMPLE_INTERVAL`]: the guard is
/// refreshed from pipeline workers every [`DRAWN_COMMIT_CHECK_STRIDE`]
/// pipelines kept, and the page files' query with a free-space query per
/// volume is not for every one of those. The sum, not the growth, is kept:
/// a page file that grows after the reading moves commit from the growth
/// to the limit, and a kept growth added to the fresh limit would count it
/// twice.
fn commit_ceiling_cached(limit: u64) -> u64 {
    static LAST: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    cached(&LAST, Instant::now(), COMMIT_SAMPLE_INTERVAL, || {
        limit.saturating_add(page_file_growth())
    })
}

/// The value in `cell` if it was read less than `every` before `now`, else
/// `read()`, kept with `now`. Readers that find it due at once wait on the
/// lock and take the one fresh reading.
fn cached<T: Copy>(
    cell: &Mutex<Option<(Instant, T)>>,
    now: Instant,
    every: Duration,
    read: impl FnOnce() -> T,
) -> T {
    let mut last = cell.lock().unwrap_or_else(|e| e.into_inner());
    match *last {
        Some((at, value)) if now.saturating_duration_since(at) < every => value,
        _ => {
            let value = read();
            *last = Some((now, value));
            value
        }
    }
}

/// How much the system's page files can still grow (`SystemPageFileInformationEx`:
/// each file's size now and maximum, a system-managed one's included),
/// capped by its volume's free space. 0 if it cannot be read: the reading
/// without it, the safe side.
fn page_file_growth() -> u64 {
    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *const u16,
    }
    #[repr(C)]
    struct PageFileInformationEx {
        next_entry_offset: u32,
        total_size: u32,
        total_in_use: u32,
        peak_usage: u32,
        page_file_name: UnicodeString,
        minimum_size: u32,
        maximum_size: u32,
    }
    const SYSTEM_PAGE_FILE_INFORMATION_EX: u32 = 144;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(
            class: u32,
            info: *mut std::ffi::c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            root: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    // SAFETY: a plain query into a local.
    let page = unsafe {
        let mut info: SYSTEM_INFO = std::mem::zeroed();
        GetSystemInfo(&mut info);
        u64::from(info.dwPageSize)
    };
    /// `STATUS_INFO_LENGTH_MISMATCH`: the buffer is too small for the list.
    const LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
    // u64s keep the entries (pointers inside) aligned. 4 KiB holds about a
    // hundred files; a longer list is asked for again in a buffer its size.
    let mut buffer = vec![0u64; 512];
    let mut returned = 0u32;
    let mut status = 0;
    for _ in 0..3 {
        // SAFETY: the buffer and its byte length describe writable memory.
        status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PAGE_FILE_INFORMATION_EX,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut returned,
            )
        };
        if status != LENGTH_MISMATCH {
            break;
        }
        let wanted = (returned as usize).div_ceil(8).max(buffer.len() * 2);
        buffer = vec![0u64; wanted];
    }
    if status < 0 || returned == 0 || page == 0 {
        tracing::debug!(
            status = format_args!("{status:#x}"),
            returned,
            "pipelines: the page files' sizes are not read; the commit guard counts no growth"
        );
        return 0;
    }
    let bytes = (returned as usize).min(buffer.len() * 8);
    let base = buffer.as_ptr().cast::<u8>();
    let mut files = Vec::new();
    let entries = entry_offsets(bytes, size_of::<PageFileInformationEx>(), |at| {
        // SAFETY: inside the buffer: `entry_offsets` asks only where a whole
        // entry fits; its first field, 8-aligned.
        unsafe { base.add(at).cast::<u32>().read() }
    });
    for at in entries {
        // SAFETY: an entry the system wrote inside the buffer, 8-aligned.
        let entry = unsafe { &*base.add(at).cast::<PageFileInformationEx>() };
        // SAFETY: the name the system points the entry at, `length` bytes.
        let name = unsafe {
            String::from_utf16_lossy(std::slice::from_raw_parts(
                entry.page_file_name.buffer,
                usize::from(entry.page_file_name.length) / 2,
            ))
        };
        if let Some(volume) = page_file_volume(&name) {
            let root: Vec<u16> = format!("{volume}:\\").encode_utf16().chain([0]).collect();
            let mut free = 0u64;
            // SAFETY: a NUL-terminated root and a local to write.
            let known = unsafe {
                GetDiskFreeSpaceExW(
                    root.as_ptr(),
                    &mut free,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            } != 0;
            let file = PageFile {
                size: u64::from(entry.total_size) * page,
                most: u64::from(entry.maximum_size) * page,
                volume_free: if known { free } else { 0 },
            };
            files.push((file, volume));
        } else if !UNNAMED_SAID.swap(true, Ordering::Relaxed) {
            // The system names page files `\??\X:\...`; one named another
            // way (a volume device path) has its growth not counted.
            tracing::debug!(name = %name, "pipelines: a page file named without a drive letter; its growth is not counted");
        }
    }
    growth_of(&files)
}

static UNNAMED_SAID: AtomicBool = AtomicBool::new(false);

/// Where the entries of a list the system wrote lie: `bytes` long, entries
/// of `entry` bytes, each giving (`next`, from its place) how far on the
/// next one begins (0: the last). Only entries that fit whole are given;
/// an offset that would not move past the entry (a loop or an overlap)
/// ends the walk.
fn entry_offsets(bytes: usize, entry: usize, next: impl Fn(usize) -> u32) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at.checked_add(entry).is_some_and(|end| end <= bytes) {
        out.push(at);
        let step = next(at) as usize;
        if step < entry {
            break;
        }
        at += step;
    }
    out
}

/// The process's peak committed private memory and peak working set, for
/// the startup phase line: two counters, no walk of the working set. `None`
/// where the system does not report them.
fn peak_memory() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    let filled = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0;
    filled.then_some((c.PeakPagefileUsage as u64, c.PeakWorkingSetSize as u64))
}

impl SystemCommit {
    fn sample() -> Option<Self> {
        // This tree's shared query, with upstream #2469's ceiling (the room the
        // page files can grow) beside it (release/v1.3.1 rc.4, taken 2026-12-10).
        let (used, limit) = crate::host::system_commit()?;
        Some(Self { used, limit, ceiling: commit_ceiling_cached(limit) })
    }

    /// What the page files can still grow by, as of [`Self::ceiling`].
    fn growable(&self) -> u64 {
        self.ceiling.saturating_sub(self.limit)
    }

    /// The commit still to be had: up to the limit the page files can grow
    /// to (Windows grows them as commit nears the limit); never less than
    /// up to the limit now.
    fn headroom(&self) -> u64 {
        self.ceiling.max(self.limit).saturating_sub(self.used)
    }

    fn report(&self, threshold: u64, phase: &str) {
        let used_mib = self.used >> 20;
        let limit_mib = self.limit >> 20;
        let page_file_can_grow_mib = self.growable() >> 20;
        let headroom_mib = self.headroom() >> 20;
        if self.headroom() < threshold {
            tracing::warn!(
                phase,
                used_mib,
                limit_mib,
                page_file_can_grow_mib,
                headroom_mib,
                warning_below_mib = threshold >> 20,
                "resident graphics pipelines: Windows commit headroom is low. Close other apps, check the Windows page file, or disable pipeline retention and restart."
            );
        } else {
            tracing::info!(
                phase,
                used_mib,
                limit_mib,
                page_file_can_grow_mib,
                headroom_mib,
                "resident graphics pipelines: Windows system commit"
            );
        }
    }
}

/// `CMAC_PIPELINE_COMMIT_WAIT` (default on): [`wait_for_commit_headroom`];
/// `0` or `off` lets every worker go on whatever the headroom. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) 5120b1b (#129), ported 2026-12-10.
fn commit_wait_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_PIPELINE_COMMIT_WAIT", "pipeline workers wait for Windows commit headroom")
}

/// Windows' commit headroom under which the workers past the first two wait
/// while the bulk of the pipelines is made, and over which they go on.
const BULK_COMMIT_LOW: u64 = 4 << 30;
const BULK_COMMIT_RESUME: u64 = 6 << 30;
/// One look at the headroom in this many worker turns while it is not low.
const BULK_COMMIT_STRIDE: u64 = 16;

/// How many of `max_threads` offline compile threads (`cmac translate
/// --pipelines`) may compile at once with `commit_headroom` bytes left: all
/// of them when it is not known or at [`BULK_COMMIT_LOW`] and over, two
/// under it, as the workers of a run that go on ([`waits_for_commit`]).
/// Never none. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 9ce1d88, its
/// PR #153; ported 2026-12-10.
pub(super) fn effective_compile_slots(max_threads: usize, commit_headroom: Option<u64>) -> usize {
    let max = max_threads.max(1);
    match commit_headroom {
        Some(headroom) if headroom < BULK_COMMIT_LOW => max.min(2),
        _ => max,
    }
}

/// Windows' commit headroom now, as the workers' wait reads it
/// (`SystemCommit::sample`); none where it cannot be read (2026-12-10).
pub(crate) fn commit_headroom_now() -> Option<u64> {
    SystemCommit::sample().map(|commit| commit.headroom())
}

#[cfg(test)]
#[test]
fn offline_compile_slots_follow_the_bulk_throttle() {
    // From vodka 9ce1d88 (PR #153), 2026-12-10.
    const GIB: u64 = 1 << 30;
    // Not known, or at the throttle's line and over: every thread.
    assert_eq!(effective_compile_slots(24, None), 24);
    assert_eq!(effective_compile_slots(24, Some(64 * GIB)), 24);
    assert_eq!(effective_compile_slots(24, Some(BULK_COMMIT_LOW)), 24);
    // Under it: as many as a throttled run keeps compiling.
    assert_eq!(effective_compile_slots(24, Some(BULK_COMMIT_LOW - 1)), 2);
    assert_eq!(effective_compile_slots(24, Some(0)), 2);
    // Never more than asked, never none.
    assert_eq!(effective_compile_slots(1, Some(0)), 1);
    assert_eq!(effective_compile_slots(0, None), 1);
    assert_eq!(effective_compile_slots(0, Some(0)), 1);
}

/// Whether `worker` waits for the headroom ([`wait_for_commit_headroom`]):
/// not the first two, and only once it has fallen under [`BULK_COMMIT_LOW`]
/// (a worker that waits keeps waiting until [`BULK_COMMIT_RESUME`]).
fn waits_for_commit(worker: usize, headroom: u64, waiting: bool) -> bool {
    worker >= 2 && headroom < if waiting { BULK_COMMIT_RESUME } else { BULK_COMMIT_LOW }
}

/// The free physical memory under which the workers past the first two wait with the compile RAM guard on
/// ([`compile_ram_guard`]), and over which they go on: vodka 901ec6c's 2 and 3 GiB (#239), 2026-12-11.
const BULK_PHYS_LOW: u64 = 2 << 30;
const BULK_PHYS_RESUME: u64 = 3 << 30;

/// Whether `worker` waits for physical memory: as [`waits_for_commit`], with the free physical memory `free`
/// (none: not read, or the guard off) against [`BULK_PHYS_LOW`] / [`BULK_PHYS_RESUME`] (2026-12-11).
fn waits_for_phys(worker: usize, free: Option<u64>, waiting: bool) -> bool {
    worker >= 2 && free.is_some_and(|free| free < if waiting { BULK_PHYS_RESUME } else { BULK_PHYS_LOW })
}

/// The free physical memory now (`GlobalMemoryStatusEx`'s `ullAvailPhys`), for the compile RAM guard; none
/// when it cannot be read. From vodka 901ec6c (#239), 2026-12-11.
fn avail_phys_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: `dwLength` is initialized to the struct's exact size.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some(mem.ullAvailPhys)
}

#[cfg(test)]
#[test]
fn workers_past_two_wait_for_free_physical_memory_with_the_guard() {
    // 2026-12-11, vodka 901ec6c (#239).
    const GIB: u64 = 1 << 30;
    assert!(!waits_for_phys(1, Some(0), false), "the first two never wait");
    assert!(waits_for_phys(2, Some(2 * GIB - 1), false));
    assert!(!waits_for_phys(2, Some(2 * GIB), false));
    assert!(waits_for_phys(2, Some(3 * GIB - 1), true), "a waiting worker waits until 3 GiB");
    assert!(!waits_for_phys(2, Some(3 * GIB), true));
    assert!(!waits_for_phys(5, None, true), "not read, or the guard off");
}

/// The free physical memory (or commit headroom) under which the second pipeline worker waits too during
/// the bulk compile, and over which it goes on ([`waits_critical`]). From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) PR #402, f918bed by rinsrevenge, its issue #244 (2026-12-12, round 8).
const BULK_PHYS_CRITICAL: u64 = 1 << 30;
const BULK_PHYS_CRITICAL_RESUME: u64 = 2 << 30;

/// Whether `worker` waits in the critical band: only the second (the first never waits, so the queue always
/// drains; those past it wait under [`BULK_PHYS_LOW`] already), with `free` bytes of physical memory free
/// (or `headroom` bytes of Windows' commit left, as this tree reads it) under [`BULK_PHYS_CRITICAL`], or
/// while `waiting` under [`BULK_PHYS_CRITICAL_RESUME`]: vodka stops it under 1 GiB of either until both are
/// back over 2 GiB (PR #402, 2026-12-12, round 8). Either not read: that one is not minded.
fn waits_critical(worker: usize, free: Option<u64>, headroom: Option<u64>, waiting: bool) -> bool {
    let line = if waiting { BULK_PHYS_CRITICAL_RESUME } else { BULK_PHYS_CRITICAL };
    worker == 1 && (free.is_some_and(|free| free < line) || headroom.is_some_and(|left| left < line))
}

/// `CMAC_COMPILE_RAM_CRITICAL` (on unless `0`, `off`, `false` or `no`; vodka has it with no switch): with
/// the compile RAM guard on, the critical band ([`waits_critical`]) and the free memory read before every
/// pipeline during the bulk compile. Read once. From vodka PR #402 (f918bed, rinsrevenge; issue #244),
/// 2026-12-12, round 8.
fn compile_ram_critical() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on_unless_off(std::env::var("CMAC_COMPILE_RAM_CRITICAL").ok().as_deref()))
}

/// The second worker's wait in the critical band ([`waits_critical`]), a tenth of a second at a time, while
/// the bulk is made; said once. The free memory is read before every pipeline it takes; the commit, which
/// costs more to read (`K32GetPerformanceInfo`), every [`BULK_COMMIT_STRIDE`]th, and at every look while it
/// waits. From vodka PR #402 (f918bed, rinsrevenge; issue #244), 2026-12-12, round 8.
fn wait_for_critical_memory() {
    static TURNS: AtomicU64 = AtomicU64::new(0);
    static SAID: AtomicBool = AtomicBool::new(false);
    let headroom = || SystemCommit::sample().map(|commit| commit.headroom());
    let mut free = avail_phys_bytes();
    let mut left = if TURNS.fetch_add(1, Ordering::Relaxed).is_multiple_of(BULK_COMMIT_STRIDE) {
        headroom()
    } else {
        None
    };
    if !waits_critical(1, free, left, false) {
        return;
    }
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            free_phys_mib = ?free.map(|f| f >> 20),
            headroom_mib = ?left.map(|h| h >> 20),
            "host pipeline workers: free memory or commit headroom is critically low; only the first worker \
             takes pipelines until {} MB of each are back (CMAC_COMPILE_RAM_CRITICAL; said once)",
            BULK_PHYS_CRITICAL_RESUME >> 20
        );
    }
    loop {
        // (Both read at every look while it waits, so it goes on only once both are back.)
        left = headroom();
        if !(waits_critical(1, free, left, true) && memory_waits_hold()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        free = avail_phys_bytes();
    }
}

#[cfg(test)]
#[test]
fn the_second_worker_waits_only_when_free_memory_is_critical() {
    // vodka PR #402's throttle bands (f918bed, issue #244), with this tree's lines; 2026-12-12, round 8.
    const GIB: u64 = 1 << 30;
    assert!(!waits_critical(0, Some(0), Some(0), true), "the first never waits");
    assert!(!waits_critical(2, Some(0), Some(0), true), "those past it wait under the guard's own lines");
    assert!(waits_critical(1, Some(GIB - 1), None, false));
    assert!(!waits_critical(1, Some(GIB), None, false));
    assert!(waits_critical(1, Some(2 * GIB - 1), None, true), "a waiting worker waits until 2 GiB");
    assert!(!waits_critical(1, Some(2 * GIB), None, true));
    assert!(!waits_critical(1, None, None, true), "not read");
    // The commit headroom alike, and either one low is enough (vodka: until both are back over 2 GiB).
    assert!(waits_critical(1, Some(8 * GIB), Some(GIB - 1), false));
    assert!(!waits_critical(1, Some(8 * GIB), Some(GIB), false));
    assert!(waits_critical(1, Some(8 * GIB), Some(2 * GIB - 1), true));
    assert!(!waits_critical(1, Some(2 * GIB), Some(2 * GIB), true));
    // Under 1 GiB one worker takes pipelines, under 2 GiB two, as vodka's bands.
    let taking = |free: u64| {
        (0..8)
            .filter(|&w| !waits_critical(w, Some(free), None, false) && !waits_for_phys(w, Some(free), false))
            .count()
    };
    assert_eq!(taking(8 * GIB), 8);
    assert_eq!(taking(2 * GIB - 1), 2);
    assert_eq!(taking(GIB - 1), 1);
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 5120b1b, its issue #129
/// (2026-12-10): while the bulk of the pipelines is made, each driver compile
/// takes hundreds of MB of commit, and on a PC of many cores the workers took
/// Windows' commit to its limit. A worker past the first two waits, a tenth
/// of a second at a time, while the headroom is under 4 GiB, until it is back
/// over 6 GiB; the first two go on, so the making never stops. The headroom
/// is this tree's figure (`crate::host::system_commit`, as the drawn-pipeline
/// guard of upstream #4499 reads it); vodka reads the same through
/// `GlobalMemoryStatusEx`. Vodka waits with the next pipeline taken; here the
/// worker waits before it takes one, so no draw waits on a worker that waits.
fn wait_for_commit_headroom(worker: usize) {
    static TURNS: AtomicU64 = AtomicU64::new(0);
    static LOW: AtomicBool = AtomicBool::new(false);
    static SAID: AtomicBool = AtomicBool::new(false);
    if worker == 0 || !commit_wait_on() {
        return;
    }
    // 2026-12-11: with the compile RAM guard on, the free physical memory is minded as well as the commit
    // (vodka 901ec6c, its issue #239).
    let guard = compile_ram_guard();
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) PR #402, f918bed by rinsrevenge, its issue #244
    // (2026-12-12, round 8): on a 32 GiB PC the guard throttled to two workers with 842 MB free
    // and the driver's compiler still ran the PC out of memory and froze it. With the guard and
    // `CMAC_COMPILE_RAM_CRITICAL` (on), the second worker waits too while the free physical memory
    // or the commit headroom is under 1 GiB, until 2 GiB ([`waits_critical`]; the first never
    // waits), and every worker past it reads the free memory before each pipeline it takes
    // (`GlobalMemoryStatusEx`, under a microsecond), not every sixteenth. The commit is still read
    // every sixteenth turn (`K32GetPerformanceInfo` costs more). Only during the bulk compile.
    let critical = guard && compile_ram_critical();
    if worker == 1 {
        if critical {
            wait_for_critical_memory();
        }
        return;
    }
    let low = LOW.load(Ordering::Relaxed);
    if !low && !TURNS.fetch_add(1, Ordering::Relaxed).is_multiple_of(BULK_COMMIT_STRIDE) {
        // (vodka PR #402: the free memory at every turn, 2026-12-12, round 8.)
        if !(critical && waits_for_phys(worker, avail_phys_bytes(), false)) {
            return;
        }
    }
    let Some(mut commit) = SystemCommit::sample() else { return };
    let phys = || if guard { avail_phys_bytes() } else { None };
    let mut free = phys();
    if !waits_for_commit(worker, commit.headroom(), low) && !waits_for_phys(worker, free, low) {
        return;
    }
    LOW.store(true, Ordering::Relaxed);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            headroom_mib = commit.headroom() >> 20,
            limit_mib = commit.limit >> 20,
            free_phys_mib = ?free.map(|f| f >> 20),
            "host pipeline workers: Windows commit headroom (or, with CMAC_COMPILE_RAM_GUARD, free memory) is low; \
             the workers past the first two wait while it stays under {} MB of commit (or {} MB free) \
             (CMAC_PIPELINE_COMMIT_WAIT; said once)",
            BULK_COMMIT_RESUME >> 20,
            BULK_PHYS_RESUME >> 20
        );
    }
    // 2026-12-11: and only while the bulk is made: once the hold and the render phases are over, a waiting
    // worker goes on at once instead of sleeping on a low figure for the rest of the run (vodka 79a6612, its
    // PR #209 by Ioneelll: "exiting cleanly once bulk startup finishes").
    // (2026-12-22: and for the whole of the launcher's preparation, [`memory_waits_hold`].)
    while (waits_for_commit(worker, commit.headroom(), true) || waits_for_phys(worker, free, true)) && memory_waits_hold() {
        std::thread::sleep(Duration::from_millis(100));
        match SystemCommit::sample() {
            Some(next) => commit = next,
            None => break,
        }
        free = phys();
    }
    LOW.store(false, Ordering::Relaxed);
}

/// Graphics pipelines kept for draws, including those retained at warmup, compute
/// pipelines (all kept), and the graphics pipelines released as soon as
/// made because nothing had asked ([`Pending::make`]).
static KEPT_FOR_DRAWS: AtomicU64 = AtomicU64::new(0);
static KEPT_COMPUTE: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad, larpcity/larp
/// #4037: how many threads wait on [`DONE`] (or are about to), so a
/// worker that made, left out or released a pipeline takes `DONE`'s lock to
/// wake them only when one does. Many workers finish pipelines at a load
/// with no thread waiting; each used to take the lock (2026-12-10).
static DONE_WAITERS: AtomicUsize = AtomicUsize::new(0);

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad: a thread that
/// waits on [`DONE`] counts itself in [`DONE_WAITERS`] for as long as it
/// may wait. The count goes up, then a full fence, before the thread looks
/// at what it waits for; [`notify_done`] puts a full fence between what it
/// changed and its look at the count. So either the waiter sees the change
/// or the notifier sees the waiter (2026-12-10; the waiter's fence is ours,
/// vodka relies on the locked add being one on x86).
struct DoneWaiter;

impl DoneWaiter {
    fn enter() -> Self {
        DONE_WAITERS.fetch_add(1, Ordering::SeqCst);
        std::sync::atomic::fence(Ordering::SeqCst);
        Self
    }
}

impl Drop for DoneWaiter {
    fn drop(&mut self) {
        DONE_WAITERS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad: whether a
/// notification on [`DONE`] is skipped when no thread waits
/// (`CMAC_DONE_WAITERS`, on unless `0`/`off`/`false`/`no`, as vodka;
/// off takes the lock at every notification as before) (2026-12-10).
fn done_waiters_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("CMAC_DONE_WAITERS")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
            .unwrap_or(true)
    })
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad: wakes the
/// threads waiting on [`DONE`], after what they wait for was changed;
/// without taking the lock when none waits (2026-12-10).
fn notify_done() {
    if done_waiters_on() {
        std::sync::atomic::fence(Ordering::SeqCst);
        if DONE_WAITERS.load(Ordering::SeqCst) == 0 {
            return;
        }
    }
    let (lock, done) = &DONE;
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    done.notify_all();
}

/// Waiting allowed per title frame, over all threads.
const WAIT_BUDGET: Duration = Duration::from_millis(500);

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// Pipelines left out on purpose since the start (`left_out`, or on
/// `warm-bad.txt`). Added 2026-12-06 for the master plan's R2-V1
/// (safety-net census), the twin of Mudskipper's `pipeline::left_out`: each
/// was logged one by one but never counted.
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// [`LEFT_OUT`] so far, for the frame line.
pub(crate) fn left_out_count() -> u64 {
    LEFT_OUT.load(Ordering::Relaxed)
}

/// Listed pipelines whose programs trace rays, not made ahead while
/// nothing asked for them ([`rt_left_out`]; S2.5, 2026-12-07).
static RT_LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// `CMAC_WARM_SKIP_RT=1` with `CMAC_RT=off` (`crate::rt::off`): programs
/// that trace rays are not made ahead of their first use. Added 2026-12-07
/// for the master plan's S2.5, the twin of Mudskipper's `MUD_WARM_SKIP_RT`
/// (there with `MUD_BVH_BUILDER` off). Off unless set, until the A/B: with
/// ray tracing off the title's ray-tracing passes may still run (every ray
/// misses), and a pipeline left out is then made at its first draw.
fn rt_left_out() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_WARM_SKIP_RT").is_some_and(|v| v == "1") && crate::rt::off();
        if on {
            tracing::info!("pipelines: those whose programs trace rays are not made ahead (CMAC_WARM_SKIP_RT, CMAC_RT=off)");
        }
        on
    })
}

/// Whether the host program `dxil` traces rays: its container's feature
/// flags (`SFI0`) ask for ray tracing tier 1.1, which the translator sets
/// whenever it lowers a ray query (`cmac_shader::emit` `shader.rs`). As
/// Mudskipper's `pipeline::known::traces_rays` (2026-12-07).
fn traces_rays(dxil: &[u8]) -> bool {
    use cmac_shader::dxbc::{Container, FourCC};
    /// `D3D_SHADER_REQUIRES_RAYTRACING_TIER_1_1`.
    const TIER_1_1: u64 = 0x10_0000;
    Container::parse(dxil)
        .ok()
        .and_then(|c| c.part(FourCC::SFI0).and_then(|p| p.data.first_chunk::<8>().copied()))
        .is_some_and(|flags| u64::from_le_bytes(flags) & TIER_1_1 != 0)
}

/// Where the quad mask variant of a title pipeline stands (`super::quad_pipeline`).
/// (2026-12-21, vodka da0e088, skuza-oss/vodka, GPL-3.0-or-later.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuadVariant {
    /// A draw asked for it and it is still being made.
    Pending,
    Ready,
    /// It cannot be made, or no draw has asked for it: nothing to wait for.
    Unavailable,
}

/// Where the quad mask variant of a title pipeline stands, without asking for it: a caller
/// that waits for it must have asked (`super::quad_pipeline`). Every variant asked for ends
/// ready or unavailable ([`Pending::make_with`]).
pub(crate) fn quad_variant(this: crate::object::This) -> QuadVariant {
    if this.is_null() {
        return QuadVariant::Unavailable;
    }
    super::pipeline(this).quad.get().map_or(QuadVariant::Unavailable, |p| p.quad_variant())
}

impl Pending {
    fn quad_variant(&self) -> QuadVariant {
        match self.made.get() {
            Some(Some(_)) => QuadVariant::Ready,
            Some(None) => QuadVariant::Unavailable,
            None if self.asked.load(Ordering::Relaxed) == u64::MAX => QuadVariant::Unavailable,
            None => QuadVariant::Pending,
        }
    }
}

/// Non-blocking peek of `p`'s host pipeline: returns `Some` only if already
/// made, without queuing, waiting, or updating drop state.
pub(crate) fn peek(p: &Pending) -> Option<&HostPipeline> {
    p.drawn.get().or_else(|| p.made.get())?.as_ref()
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use. Once made and its first use counted, a shared
/// one's is read through one pointer (vodka 0.8.1 8af762a, 2026-12-20).
#[inline(always)]
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    if let Some(made) = p.drawn.get() {
        if made.is_none() {
            guard_dropped(p);
        }
        return made.as_ref();
    }
    let out = first_ready(p);
    if p.asked.load(Ordering::Relaxed) != u64::MAX
        && let Some(made) = p.made.get()
    {
        // SAFETY: only `shared` enables it; `SHARED` keeps that `Arc` for
        // good, and a made cell is never emptied.
        unsafe { p.drawn.publish(made) };
    }
    out
}

fn first_ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    // Rev 5, 2026-12-15. From vodka v0.7.5 (926b76c, GPL-3.0-or-later,
    // pipeline/make.rs::ready). Already-used objects can return directly.
    // First use still records history, including for a warmed pipeline.
    if crate::rev5::pso()
        && p.asked.load(Ordering::Relaxed) != u64::MAX
        && let Some(made) = p.made.get()
    {
        return counted(p, made.as_ref());
    }
    let frame = crate::frame::current();
    if p.asked.load(Ordering::Relaxed) == u64::MAX
        && p.asked.compare_exchange(u64::MAX, frame, Ordering::Relaxed, Ordering::Relaxed).is_ok()
    {
        // 2026-12-15. Only a genuine first draw retires a bind hint and
        // updates the on-disk draw history. No extra work on repeated draws.
        let hinted = crate::rev5::pso() && used_hint(&p.hint, &HINT_SLOTS);
        if crate::rev5::trace() && PHASES_DONE.load(Ordering::Relaxed) {
            super::first_use::asked(p.key, hinted, matches!(p.made.get(), Some(Some(_))));
        }
        if let Some(base) = &p.base {
            // The next start makes the variant with its pipeline ([`listed`]).
            super::created::note_quad(base.key);
        }
        if !p.computes() {
            // The next start keeps it resident once made ([`drawn_before`]).
            super::created::note_drawn(p.key);
        }
    }
    if p.made.get().is_none() {
        start(p, REQUESTED, false);
        // 2026-12-11 (round 4 upstream sync, upstream #1642, ebd92b72): when
        // worker spawning failed (`!workers()`), `start` already built `p`
        // synchronously; re-check before applying any budget/wait path. Our
        // culling-chain wait and our give-up rule are kept inside it; the
        // drop guard is upstream's frame number now (`dropped_frame`, through
        // `run_budgeted_wait`) in place of the old `dropped_once` flag, so a
        // pipeline already dropped this frame returns at once (`SkipInFlight`)
        // instead of escalating into a same-frame full wait.
        if p.made.get().is_none() {
            // The culling chain (depth pyramid, count resets, culls): waited for
            // in full, past the opt-in frame budget, so its indirect draws never
            // read another frame's counts; a compile given up on
            // (`CMAC_PIPELINE_WAIT_MOST_S`) goes the usual way below.
            // `CMAC_CULL_FIRST`, from vodka 64253c8 (DropItLikeItsHot's
            // `cullwatch`), ported 2026-12-10.
            if p.culls() && !p.gave_up.load(Ordering::Relaxed) {
                wait_for(p, frame);
                return p.made.get()?.as_ref();
            }
            match run_budgeted_wait(
                p.lasting(),
                p.base.is_some(),
                &p.dropped_frame,
                frame,
                pipeline_wait_budget(),
                quad_variant_waits(),
                |budget| wait_budgeted(p, frame, budget),
                || p.made.get().is_some(),
            ) {
                BudgetedWait::SkipQuadVariant => {
                    // `quad_mask` variant: `draw::State::quad_pipeline` seamlessly falls
                    // back to the already-compiled `base` pipeline while workers compile
                    // this variant in the background. Spend 0 ms of the frame's wait
                    // budget so normal pipelines keep the full budget.
                }
                BudgetedWait::SkipInFlight => {
                    // Already queued and dropped earlier in this frame: return `None`
                    // immediately (0 us) without spending more frame budget or
                    // escalating into a same-frame `wait_for` / inline `claim()`.
                }
                BudgetedWait::Wait(_) => {
                    // `run_budgeted_wait` already ran `wait_budgeted` and recorded
                    // `dropped_frame` if `p.made` is still empty.
                }
                BudgetedWait::DefaultPath => {
                    // (One whose wait reached `CMAC_PIPELINE_WAIT_MOST_S` waits as
                    // without the feed from then on: R5-1.5, 2026-12-07, kept in
                    // the R5-3 merge.)
                    if waits_for_all() && !p.gave_up.load(Ordering::Relaxed) {
                        // vodka v0.8.1: depth-tested colour geometry is not
                        // waited for; the draw goes without it for a frame or
                        // two while a worker makes it ([`goes_without`]).
                        if !goes_without(p.is_async_geometry(), wait_all_graphics()) {
                            wait_for(p, frame);
                        } else if let Some(budget) = geometry_wait_budget()
                            && wait_geometry(p, frame, budget)
                        {
                            // Made within the frame's short wait: drawn now, no pop-in.
                        } else if !ASYNC_TOLD.swap(true, Ordering::Relaxed) {
                            tracing::info!(
                                frame,
                                "pipelines: a depth-tested geometry draw goes without its pipeline while a worker \
                                 makes it, as vodka v0.8.1 (CMAC_WAIT_PIPELINES=1 waits instead)"
                            );
                        }
                    } else {
                        wait(p, frame);
                        if p.made.get().is_none() && p.lasting() && p.asked.load(Ordering::Relaxed) == frame {
                            wait_lasting(p, frame);
                        }
                    }
                }
            }
        }
    }
    counted(p, p.made.get().and_then(Option::as_ref))
}

/// Draws and dispatches that went without their pipeline so far (2026-12-21): the F2
/// recording says them each second, so a mark can be matched to objects left out. A quad
/// variant is not counted: its draw falls back to its base pipeline.
static DRAWS_WITHOUT: AtomicU64 = AtomicU64::new(0);

/// [`DRAWS_WITHOUT`] so far.
pub(crate) fn draws_without_pipeline() -> u64 {
    DRAWS_WITHOUT.load(Ordering::Relaxed)
}

/// `made`, counted in [`DRAWS_WITHOUT`] where there is none.
fn counted<'a>(p: &Pending, made: Option<&'a HostPipeline>) -> Option<&'a HostPipeline> {
    if made.is_none() && p.base.is_none() {
        DRAWS_WITHOUT.fetch_add(1, Ordering::Relaxed);
        guard_dropped(p);
    }
    made
}

// ---- Pipelines the compiler guard left out, and their draws dropped (2026-12-27, c11) ----
//
// c11's session report named neither the compiler's hang on dk-2's 5a51 nor the stock 5a51's
// dispatches dropped at every later start. Each guard skip, hang and crash is said loudly and put in
// the black box (`pipeline_guard`, event 991), with the draws and dispatches dropped for want of a
// pipeline left out, by pipeline, at each report line where they grew ([`guard_report`]).

/// The pipelines left out by the guard this run: key, programs, draws and dispatches dropped, and
/// the count last put in the black box.
static GUARD_LEFT: Mutex<Vec<(PipelineKey, String, u64, u64)>> = Mutex::new(Vec::new());

/// The programs of `shaders` as the log names them (`[compute 5a51983c7d66607b]`).
fn programs_of(shaders: &[Arc<Shader>]) -> String {
    format!("{shaders:?}")
}

/// The form tag of `shaders` as this run translates them (`super::guard::form_of`): read only
/// for a pipeline the guard's file names, or one it is about to name.
fn form_of(shaders: &[Arc<Shader>]) -> String {
    let codes: Vec<Option<Arc<[u8]>>> = shaders.iter().map(|s| s.dxil_bytes(false)).collect();
    super::guard::form_of(shaders.iter().zip(&codes).map(|(s, c)| (s.stage, c.as_deref())))
}

/// `p` left out by the guard's file: said loudly, remembered for its drops, and in the black box.
fn guard_left(p: &Pending, skip: super::guard::Skip) {
    let programs = programs_of(&p.shaders);
    let any = skip == super::guard::Skip::AnyForm;
    tracing::warn!(
        pipeline = %p.key,
        shaders = %programs,
        every_form = any,
        "pipeline: LEFT OUT, the driver's compiler crashed or hung on {} before; its draws and dispatches are dropped \
         (CMAC_COMPILER_GUARD; delete its line in warm-bad.txt to have it made again)",
        if any { "it (a line naming no form: every form of it is left out)" } else { "this very form of it" }
    );
    crate::blackbox::pipeline_guard(
        if any { crate::blackbox::GuardWhat::SkippedAnyForm } else { crate::blackbox::GuardWhat::Skipped },
        &p.key.0,
        &programs,
        1,
    );
    GUARD_LEFT.lock().unwrap_or_else(|e| e.into_inner()).push((p.key, programs, 0, 0));
}

/// A draw or dispatch dropped for want of `p`'s pipeline: counted if the guard left it out (a
/// quad variant falls back to its base pipeline and is not).
#[inline]
fn guard_dropped(p: &Pending) {
    if p.base.is_none() && p.guard_left.load(Ordering::Relaxed) {
        guard_dropped_cold(p.key);
    }
}

#[cold]
#[inline(never)]
fn guard_dropped_cold(key: PipelineKey) {
    let mut left = GUARD_LEFT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(row) = left.iter_mut().find(|r| r.0 == key) {
        row.2 += 1;
        if row.2 == 1 {
            tracing::warn!(
                pipeline = %key,
                shaders = %row.1,
                "pipeline: a draw or dispatch DROPPED, its pipeline left out by the compiler guard (CMAC_COMPILER_GUARD, \
                 warm-bad.txt); the black box counts the rest"
            );
        }
    }
}

/// At each report line: the guard's left-out pipelines whose drops grew, into the black box.
pub(crate) fn guard_report() {
    let mut left = GUARD_LEFT.lock().unwrap_or_else(|e| e.into_inner());
    for row in left.iter_mut().filter(|r| r.2 != r.3) {
        row.3 = row.2;
        crate::blackbox::pipeline_guard(crate::blackbox::GuardWhat::Dropped, &row.0.0, &row.1, row.2);
    }
}

/// Said once: the first draw that went without its pipeline ([`goes_without`]).
static ASYNC_TOLD: AtomicBool = AtomicBool::new(false);

/// Whether a draw whose pipeline is not made yet goes without it this frame
/// instead of waiting, where every other one waits ([`waits_for_all`]):
/// depth-tested colour geometry (`async_geometry`, [`Pending::is_async_geometry`])
/// unless `CMAC_WAIT_PIPELINES=1` (`wait_all`). A worker makes it meanwhile
/// (it was queued as asked for), from its blob in milliseconds mostly, so the
/// object shows a frame or two late instead of the title's thread making it:
/// up to ~240 ms a pipeline in play on PCs that release the ones nothing drew
/// before (under 64 GB). Depth-only passes (the shadow maps and the static
/// shadow cache, which must not commit with casters missing), fullscreen
/// lighting, post, UI, the culling chain, compute and the bake still wait.
/// From vodka v0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, `larp-gpu`
/// `pipeline/make.rs`, `wait_until_ready`, `is_async_geometry`,
/// `LARP_WAIT_PIPELINES`), ported 2026-12-19 for the user's (words left out)
///.
fn goes_without(async_geometry: bool, wait_all: bool) -> bool {
    async_geometry && !wait_all
}

/// `CMAC_WAIT_PIPELINES` (vodka's `LARP_WAIT_PIPELINES` twin): draws of
/// depth-tested geometry wait for their pipeline as every other one does
/// ([`goes_without`]). Off unless `1`, spaces around it ignored; read once. (On by
/// default for one build on 2026-12-21: the owner, (words left out), had it
/// put back.)
fn wait_all_graphics() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = wait_all_of(std::env::var("CMAC_WAIT_PIPELINES").ok().as_deref());
        tracing::info!(on, "pipelines: depth-tested geometry draws wait for their pipeline (CMAC_WAIT_PIPELINES)");
        on
    })
}

/// [`wait_all_graphics`] of the switch's text: on only with `1`.
fn wait_all_of(raw: Option<&str>) -> bool {
    raw.is_some_and(|v| v.trim() == "1")
}

/// The default of [`geometry_wait_budget`]: 8 ms of a frame, in total.
const GEOMETRY_WAIT_DEFAULT: Duration = Duration::from_millis(8);
/// The most [`geometry_wait_budget`] takes, so a typo cannot hold frames.
const GEOMETRY_WAIT_MOST: Duration = Duration::from_millis(100);

/// How long, in total across a frame's draws, depth-tested geometry waits for
/// pipelines being made before it goes without them ([`goes_without`]):
/// `CMAC_PIPELINE_WAIT_MS`, 8 ms unset, `0` none (vodka 0.8.1's skip at once).
/// A pipeline made again from its blob takes a few milliseconds and is drawn
/// in its first frame; only a slow new compile is skipped for a frame or two.
/// The owner saw distant trees pop in at night with no wait at all
/// (2026-12-19). Runtime only: no pipeline or shader changes.
fn geometry_wait_budget() -> Option<Duration> {
    static BUDGET: OnceLock<Option<Duration>> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let budget = parse_geometry_wait(std::env::var("CMAC_PIPELINE_WAIT_MS").ok().as_deref());
        tracing::info!(
            budget_ms = budget.map_or(0, |d| d.as_millis() as u64),
            "pipelines: depth-tested geometry waits this long per frame for pipelines being made, then goes \
             without them (CMAC_PIPELINE_WAIT_MS)"
        );
        budget
    })
}

/// `CMAC_PIPELINE_WAIT_MS` as [`geometry_wait_budget`] reads it: unset or not
/// a number, the default; `0`, none; else that many ms, at most 100.
fn parse_geometry_wait(raw: Option<&str>) -> Option<Duration> {
    match raw.map(str::trim).map(str::parse::<u64>) {
        Some(Ok(0)) => None,
        Some(Ok(ms)) => Some(Duration::from_millis(ms).min(GEOMETRY_WAIT_MOST)),
        None | Some(Err(_)) => Some(GEOMETRY_WAIT_DEFAULT),
    }
}

/// What depth-tested geometry has waited of the newest frame's budget.
static GEOMETRY_SPENT: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));

/// Waits for a worker to make `p` while the frame's geometry budget lasts
/// (shared by every thread and draw of the frame, [`run_with_frame_budget`]);
/// never makes it here. Whether it is made.
fn wait_geometry(p: &Pending, frame: u64, budget: Duration) -> bool {
    let _zone = cmac_tracy::zone!("pipeline: geometry wait");
    run_with_frame_budget(&GEOMETRY_SPENT, budget, frame, |left| until_made(p, left));
    p.made.get().is_some()
}

#[cfg(test)]
#[test]
fn the_geometry_wait_is_8_ms_unless_set_and_none_at_0() {
    assert_eq!(parse_geometry_wait(None), Some(Duration::from_millis(8)));
    assert_eq!(parse_geometry_wait(Some("x")), Some(Duration::from_millis(8)));
    assert_eq!(parse_geometry_wait(Some(" 0 ")), None);
    assert_eq!(parse_geometry_wait(Some("3")), Some(Duration::from_millis(3)));
    assert_eq!(parse_geometry_wait(Some("5000")), Some(Duration::from_millis(100)));
}

/// The geometry budget is one for the whole frame: draws after it is spent
/// get nothing, a new frame starts it afresh, and time not used is given back.
#[cfg(test)]
#[test]
fn the_geometry_wait_is_shared_by_the_frames_draws() {
    let spent: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
    let budget = Duration::from_millis(8);
    let mut given = Vec::new();
    // A draw whose pipeline is made at once gives the budget back.
    run_with_frame_budget(&spent, budget, 1, |left| given.push(left));
    // One that waits the whole budget spends it.
    run_with_frame_budget(&spent, budget, 1, |left| {
        given.push(left);
        std::thread::sleep(left);
    });
    // The frame's next draw gets nothing: `f` is not called.
    run_with_frame_budget(&spent, budget, 1, |left| given.push(left));
    // An older frame's draw gets nothing either; a new frame has it whole.
    run_with_frame_budget(&spent, budget, 0, |left| given.push(left));
    run_with_frame_budget(&spent, budget, 2, |left| given.push(left));
    assert_eq!(given.len(), 3, "{given:?}");
    assert_eq!(given[0], budget);
    assert!(given[1] > Duration::from_millis(7), "{given:?}");
    assert_eq!(given[2], budget);
}

#[cfg(test)]
#[test]
fn only_depth_tested_geometry_goes_without_its_pipeline() {
    assert!(goes_without(true, false));
    assert!(!goes_without(true, true), "CMAC_WAIT_PIPELINES=1 waits");
    // Going without is the default; only 1 waits.
    assert!(wait_all_of(Some("1")) && wait_all_of(Some(" 1 ")));
    assert!(!wait_all_of(None) && !wait_all_of(Some("0")) && !wait_all_of(Some(" ")));
    assert!(!goes_without(false, false), "shadows, lighting, post, UI, compute and the bake wait");
    assert!(!goes_without(false, true));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BudgetedWait {
    SkipQuadVariant,
    SkipInFlight,
    Wait(Duration),
    DefaultPath,
}

/// Wait policy for pipelines not yet ready in [`ready`]:
///
/// - `lasting` pipelines (compute + `BAKE_PIXEL_SHADERS`, including lasting
///   quad mask variants) always use `DefaultPath`.
/// - Non-lasting quad mask variants are never waited for unless
///   `CMAC_QUAD_VARIANT_WAIT=1` ([`quad_variant_waits`], #1640) — and even then
///   skip the budget under `CMAC_PIPELINE_WAIT_MS` (#1277) because
///   `draw::State::quad_pipeline` falls back to the base pipeline.
/// - Without `CMAC_PIPELINE_WAIT_MS` (unset or `0`), all other pipelines use
///   `DefaultPath`.
/// - Under `CMAC_PIPELINE_WAIT_MS > 0`:
///   - First miss (`dropped_frame == NO_DROPPED_FRAME`) spends up to `budget`
///     so fast PSOs still complete in-frame.
///   - Same-frame repeats (`frame <= dropped_frame`, also covering any earlier
///     concurrent frame when a newer frame already missed) take `SkipInFlight`
///     instead of escalating to same-frame `wait_for` / inline `claim()`.
///   - Strictly later frames (`frame > dropped_frame`) fall back to
///     `DefaultPath` to preserve Issue #335 cross-frame protection for unknown
///     one-time passes.
fn budgeted_wait(
    lasting: bool,
    is_quad_variant: bool,
    dropped_frame: u64,
    frame: u64,
    budget: Option<Duration>,
    quad_variant_waits: bool,
) -> BudgetedWait {
    if lasting {
        return BudgetedWait::DefaultPath;
    }
    if is_quad_variant && !quad_variant_waits {
        return BudgetedWait::SkipQuadVariant;
    }
    match budget {
        Some(_) if is_quad_variant => BudgetedWait::SkipQuadVariant,
        Some(d) if dropped_frame == NO_DROPPED_FRAME => BudgetedWait::Wait(d),
        Some(_) if frame <= dropped_frame => BudgetedWait::SkipInFlight,
        _ => BudgetedWait::DefaultPath,
    }
}

/// Whether a draw waits for its quad mask variant (`Pending::quad_of`)
/// being made, `CMAC_QUAD_VARIANT_WAIT=1` (the earlier behaviour). By
/// default it does not: a variant not made yet is made on the thread that
/// waits for it, the title's, a graphics compile of up to 2.7 s in one run
/// at sea with the whole frame held. Drawn with its base pipeline meanwhile,
/// the draw covers the pixels the mask would leave out, for the frames until
/// the workers have made the variant.
fn quad_variant_waits() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_quad_variant_wait(std::env::var("CMAC_QUAD_VARIANT_WAIT").ok().as_deref());
        if on {
            tracing::info!("pipelines: draws wait for their quad mask variant being made (CMAC_QUAD_VARIANT_WAIT)");
        }
        on
    })
}

/// Records the latest frame in which a pipeline missed its budgeted wait.
/// Uses a monotonic CAS (`fetch_update`) from `NO_DROPPED_FRAME` to the
/// highest missed frame so out-of-order concurrent misses cannot regress the
/// marker to an earlier frame and re-expose a later already-dropped frame to
/// same-frame `DefaultPath` escalation. Because [`budgeted_wait`] only returns
/// `Wait` while `dropped_frame == NO_DROPPED_FRAME`, only threads already
/// inside a budgeted wait before the first miss publishes can call this; once
/// those in-flight misses settle at `F_max`, every strictly later frame
/// (`frame > F_max`) escalates to `DefaultPath` (#335).
fn record_budget_miss(dropped_frame: &AtomicU64, frame: u64) {
    // Clamp below the sentinel so a pathological `u64::MAX` frame can never
    // re-open `BudgetedWait::Wait`.
    let recorded = frame.min(NO_DROPPED_FRAME - 1);
    let _ = dropped_frame.fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
        if cur == NO_DROPPED_FRAME || recorded > cur {
            Some(recorded)
        } else {
            None
        }
    });
}

/// Evaluates [`budgeted_wait`] against a pipeline's `dropped_frame` atomic,
/// invokes `wait_fn` on `BudgetedWait::Wait`, and records the miss via
/// [`record_budget_miss`] if `is_ready()` is still false afterward.
// (2026-12-11, round 4 upstream sync: upstream #1642's eight arguments, as
// upstream has them; clippy's limit is seven.)
#[allow(clippy::too_many_arguments)]
fn run_budgeted_wait(
    lasting: bool,
    is_quad_variant: bool,
    dropped_frame: &AtomicU64,
    frame: u64,
    budget: Option<Duration>,
    quad_variant_waits: bool,
    wait_fn: impl FnOnce(Duration),
    is_ready: impl FnOnce() -> bool,
) -> BudgetedWait {
    let action = budgeted_wait(
        lasting,
        is_quad_variant,
        dropped_frame.load(Ordering::Acquire),
        frame,
        budget,
        quad_variant_waits,
    );
    if let BudgetedWait::Wait(d) = action {
        wait_fn(d);
        if !is_ready() {
            record_budget_miss(dropped_frame, frame);
        }
    }
    action
}

// LarpCity #5850 (RedactedMule, b44b6c9ed): the value is read with the spaces around it gone
// (cmd keeps one after `set X=1 && ...`) (2026-12-12).
/// The value of `CMAC_QUAD_VARIANT_WAIT`: on only for `1`, the spaces around
/// it gone (cmd keeps the space after `set CMAC_QUAD_VARIANT_WAIT=1 && ...`,
/// which kept it off). Unset, or not text, is off, as before.
fn parse_quad_variant_wait(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

fn parse_wait_budget(raw: Option<&str>) -> Option<Duration> {
    let ms = raw?.trim().parse::<u64>().ok()?;
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// Opt-in per-frame wait budget (`CMAC_PIPELINE_WAIT_MS=<ms>`) for
/// non-lasting graphics pipelines. Unset or 0 keeps the default wait path.
fn pipeline_wait_budget() -> Option<Duration> {
    static BUDGET: OnceLock<Option<Duration>> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let budget = parse_wait_budget(std::env::var("CMAC_PIPELINE_WAIT_MS").ok().as_deref());
        if let Some(d) = budget {
            tracing::info!(
                budget_ms = d.as_millis() as u64,
                "pipelines: graphics pipelines use opt-in per-frame wait budget (CMAC_PIPELINE_WAIT_MS)"
            );
        }
        budget
    })
}

/// Whether a draw or dispatch whose pipeline is being made waits for it,
/// however long that takes: nothing is dropped for a pipeline that is
/// being made. On where the title's watchdog can be fed
/// ([`feed_watchdog_at`]: this build of the title); otherwise the frame's
/// budget ([`wait`]) and the waits past it ([`wait_lasting`]).
///
/// Two cold runs dropped the first frames of work the title
/// sets up once and then carries from frame to frame (hair strands, the
/// sky's and the lights' caches), and stayed wrong minutes after every
/// pipeline was made (hair broken, the scene darker); a warm run,
/// same build, dropped almost nothing and was right. A warm run's late
/// pipeline is rare (18 first drops in all of it) and costs one load or
/// compile (a tenth of a second mostly; graphics ones are made on the
/// waiting thread), so it is waited for too.
fn waits_for_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = HEARTBEAT.load(Ordering::Relaxed) != 0;
        tracing::info!(
            on,
            "pipelines: draws and dispatches wait for every pipeline being made, however long (where the title's \
             watchdog is fed)"
        );
        on
    })
}

/// The title's watchdog heartbeat (0: not known for this build).
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);

/// The title's watchdog heartbeat is at `at` (`cmac_loader::watchdog_heartbeat`).
pub(crate) fn feed_watchdog_at(at: usize) {
    HEARTBEAT.store(at, Ordering::Relaxed);
    feeder();
}

/// Whether the watchdog is fed for the whole run and not only while a title
/// thread waits for a pipeline: with GPU-based validation on
/// (`CMAC_D3D12_GBV` with the debug layer; [`crate::host::d3d12_gbv_on`]). Validation
/// patches every shader, a pipeline's first use then takes a third of a
/// second to a second with no title thread in [`wait_for`], and the
/// world's first frame outlasts the watchdog's 30 seconds (one run
/// was ended by the watchdog). A frame's time under validation
/// says nothing the watchdog should judge.
fn feeds_always() -> bool {
    crate::host::d3d12_gbv_on()
}

/// Title threads waiting in [`wait_for`] now.
static IN_WAIT: AtomicU64 = AtomicU64::new(0);

/// Title threads' time in [`wait_for`] since the start, in ns.
static WAIT_NS: AtomicU64 = AtomicU64::new(0);

/// `CMAC_PIPELINE_WAIT_MOST_S=<s>` (Round 5 R5-1.5, 2026-12-07, the twin of
/// Mudskipper's `MUD_PIPELINE_WAIT_MOST_S`; unset is [`WAIT_MOST_DEFAULT_S`]
/// since 2026-12-10, no bound before):
/// a wait for a worker in [`wait_for`] ends after `s` seconds; that draw or
/// dispatch goes without the pipeline, and later ones wait as without the
/// watchdog's feed until it is made. A compile the driver hangs in never
/// ends: on an AMD card, 7 Dec, a dispatch waited 60 s for one in Mudskipper
/// and the hang watch wrote two dumps. Below 20 for no hang dump; 0 or not a
/// number: unbounded. (A pipeline made on the waiting thread itself is not
/// bounded: that compile is the thread's own.)
fn wait_most() -> Option<Duration> {
    static MOST: OnceLock<Option<Duration>> = OnceLock::new();
    *MOST.get_or_init(|| parse_wait_most(std::env::var("CMAC_PIPELINE_WAIT_MOST_S").ok().as_deref()))
}

/// The bound of [`wait_most`] when the switch is not set (ours, 2026-12-10,
/// the user's (words left out); upstream has no bound unless set): a compile
/// the driver hangs in costs one draw after 15 s instead of a freeze, below
/// the 20 s of the hang dump.
const WAIT_MOST_DEFAULT_S: u64 = 15;

/// The bound of [`wait_most`] from the switch's text.
fn parse_wait_most(said: Option<&str>) -> Option<Duration> {
    let s: u64 = match said {
        None => WAIT_MOST_DEFAULT_S,
        Some(text) => text.trim().parse().ok()?,
    };
    (s > 0).then(|| Duration::from_secs(s))
}

/// Waits for a worker that reached [`wait_most`].
static GAVE_UP: AtomicU64 = AtomicU64::new(0);

/// Graphics pipelines kept once made, though no draw has asked for them,
/// so that no first draw makes one from its blob on the title's thread:
/// every listed one is made (from its blob where it has one) while the
/// title is held at its menu, and kept. `CMAC_KEEP_PIPELINES=1` or `=0`;
/// by default on a discrete NVIDIA card, and never in the preload-only mode
/// (`CMAC_PRELOAD`, which leaves at once). Why: on an RTX 5070 Ti
/// (2026-12-05, run r3-cmac-s0, 74,000 blobs on disk, 2.45 GB) the first
/// 6 minutes in the world had 29 hitches of 0.25 to 4.7 s with no pipeline
/// being compiled, the first draws of released pipelines making them again
/// from their blobs. Kept, they cost about their blobs' size in memory
/// (cmac's own measure: 11.7 GB resident for 95,000). Since 2026-12-08 by
/// default only with 64 GB of memory or more ([`keeps_all_by_default`]).
fn keep_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if std::env::var_os("CMAC_PRELOAD").is_some_and(|v| v != "0") {
            return false;
        }
        let on = match std::env::var("CMAC_KEEP_PIPELINES").ok().as_deref().map(str::trim) {
            Some("1") => true,
            Some("0") => false,
            _ => keeps_all_by_default(
                crate::host::host().is_some_and(|h| h.is_discrete_nvidia() || h.is_discrete_amd()),
                total_ram_gib(),
            ),
        };
        tracing::info!(
            on,
            ram_gib = ?total_ram_gib(),
            "pipelines: every one kept once made (CMAC_KEEP_PIPELINES; by default on a discrete NVIDIA or AMD card \
             with 64 GB of memory or more, else the ones earlier runs drew)"
        );
        on
    })
}

/// Whether every pipeline is kept by default: on a discrete NVIDIA card in
/// a PC with 64 GB of memory or more (Windows counts 64 GB as a little
/// under 64 GiB, so 60 is the line). Added 2026-12-08 for the user's (words left out)
/// 
///: kept on a
/// 32 GB PC, the ~95,000 pipelines held up to ~12 GB beside the game. An
/// RTX 5070 Ti run that day (31 GB of memory) had 37 GB committed and the
/// game's memory paged out (15.4 GB resident at the start, 7.5 GB in play),
/// with textures glitching. Below 64 GB cmac's own way stands: the
/// pipelines earlier runs drew (`CMAC_KEEP_DRAWN_PIPELINES`), the quad mask
/// variants and the world's load are kept, under its commit guard; cmac's
/// own note asks 64 GB for keeping them all (`CMAC_KEEP_GRAPHICS_PIPELINES`).
/// `CMAC_KEEP_PIPELINES=1` still keeps them all on any PC.
/// 2026-12-22 (one engine for both makers): a discrete AMD card too (`discrete`), by the same
/// memory line: its driver's remakes from blobs are the same first-draw hitch, and the user's
/// AMD PC has 64 GB. `CMAC_KEEP_PIPELINES=0` undoes it.
fn keeps_all_by_default(discrete: bool, ram_gib: Option<u64>) -> bool {
    discrete && ram_gib.is_some_and(|gib| gib >= 60)
}

#[cfg(test)]
mod keeps_all_tests {
    use super::keeps_all_by_default;

    /// 64 GB PCs (63 GiB as Windows counts) keep them all on NVIDIA; 32 GB
    /// (31 GiB) and unknown do not, nor any other card (2026-12-08).
    #[test]
    fn every_pipeline_is_kept_only_with_64_gb_on_nvidia() {
        assert!(keeps_all_by_default(true, Some(63)));
        assert!(keeps_all_by_default(true, Some(127)));
        assert!(!keeps_all_by_default(true, Some(31)));
        assert!(!keeps_all_by_default(true, Some(47)));
        assert!(!keeps_all_by_default(true, None));
        assert!(!keeps_all_by_default(false, Some(127)));
    }
}

/// Called at each presented frame with the time since the one before: a
/// frame of 150 ms or more is said with what the pipelines and shaders did
/// meanwhile (at most 300 lines a run), so that a hitch can be put down to
/// its cause or ruled out from them.
pub(crate) fn frame_presented(interval: Duration) {
    // The pace of the listed pipelines made in play (`CMAC_PLAY_COMPILE`,
    // S2.3, 2026-12-07; nothing unless on).
    super::play_compile::frame(interval);
    // A slow frame holds back the pipelines made later (`resume`, 2026-12-22;
    // one load unless the memory guard kept some back).
    resume::frame(interval);
    static LAST: Mutex<[u64; 6]> = Mutex::new([0; 6]);
    static SAID: AtomicU64 = AtomicU64::new(0);
    let now = [
        super::blobs::MADE.load(Ordering::Relaxed),
        super::blobs::LOADED.load(Ordering::Relaxed),
        MADE_HERE.load(Ordering::Relaxed),
        WAIT_NS.load(Ordering::Relaxed),
        super::TRANSLATION_NS[0].load(Ordering::Relaxed),
        super::TRANSLATION_NS[1].load(Ordering::Relaxed),
    ];
    let before = std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), now);
    if interval < Duration::from_millis(150) || SAID.load(Ordering::Relaxed) >= 300 {
        return;
    }
    SAID.fetch_add(1, Ordering::Relaxed);
    let d = |i: usize| now[i].saturating_sub(before[i]);
    let ms = |i: usize| d(i) / 1_000_000;
    tracing::info!(
        ms = interval.as_millis() as u64,
        compiled = d(0),
        from_blobs = d(1),
        made_on_title_threads = d(2),
        title_waited_for_pipelines_ms = ms(3),
        translating_ms = ms(4),
        waiting_for_translations_ms = ms(5),
        being_made = waiting(),
        "hitch: a frame of 150 ms or more, and what the pipelines did meanwhile"
    );
}

/// A stretch of time in which title threads waited for pipelines
/// ([`wait_for`]), from the first wait to the last one's end with less
/// than a second between waits.
struct Episode {
    began: Instant,
    frame: u64,
    /// Library loads and compiles so far when it began, and those made by
    /// title threads ([`MADE_HERE`]).
    made: u64,
    here: u64,
    waits: u64,
    longest: Duration,
    /// When the last wait ended (`None` while one is under way).
    ended: Option<Instant>,
    /// When it was last said while under way ([`tell_episode`]).
    told: Option<Instant>,
}

static EPISODE: Mutex<Option<Episode>> = Mutex::new(None);

/// Library loads and compiles so far.
fn made_so_far() -> u64 {
    super::blobs::MADE.load(Ordering::Relaxed) + super::blobs::LOADED.load(Ordering::Relaxed)
}

/// Episodes under a second, and their milliseconds (said in the
/// "host pipelines: all made" line).
static SHORT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Every microsecond a title thread spent in a pipeline wait scope, sampled
/// or not, including time in a compile past the frame's budget. Sequential
/// waits for one draw add up; the scopes do not nest.
static BLOCKED_US: AtomicU64 = AtomicU64::new(0);

/// [`BLOCKED_US`] in ms, for the log.
fn blocked_ms() -> f64 {
    BLOCKED_US.load(Ordering::Relaxed) as f64 / 1e3
}

/// Waits for `p` until it is made: on this thread if no worker has taken
/// it, else until the worker is done. The watchdog is fed meanwhile
/// ([`feeder`]).
///
/// A compute pipeline is made here too, not put at the front of the queue
/// for a worker: in one cold run a thread that waited hid the title's next
/// dispatch, so one pipeline was made at a time (240 compute
/// pipelines, one or two in flight, 7 of the 8 workers idle). With every
/// pipeline queued at creation ([`created`]) the workers are all busy, and
/// a pipeline put at the front waited for one of them to come free; made
/// here, the title's next need is a compiler of its own beside the
/// workers. (The budgeted waits leave compute to the workers: a compile
/// can take many seconds, and those waits can end.)
fn wait_for(p: &Arc<Pending>, frame: u64) {
    let _zone = cmac_tracy::zone!("pipeline: wait until made");
    feeder();
    if IN_WAIT.fetch_add(1, Ordering::Relaxed) == 0 {
        let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
        match episode.as_mut() {
            Some(e) => e.ended = None,
            None => {
                *episode = Some(Episode {
                    began: Instant::now(),
                    frame,
                    made: made_so_far(),
                    here: MADE_HERE.load(Ordering::Relaxed),
                    waits: 0,
                    longest: Duration::ZERO,
                    ended: None,
                    told: None,
                })
            }
        }
    }
    let started = Instant::now();
    let here = makes_here_now() && claim(p);
    if here {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineMake, frame);
        make_here(p);
    } else {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineWait, frame);
        // A worker took it ([`claim`] saw it taken, and [`Queue::pop`] set
        // its maker under the same lock): it runs below normal, this thread
        // does not, so it is raised for as long as it makes it.
        boost_maker(p);
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad: counted as
        // waiting before `made` is looked at ([`DoneWaiter`]) (2026-12-10).
        let _waiter = DoneWaiter::enter();
        let (lock, done) = &DONE;
        let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut said = Duration::from_secs(60);
        // The bound (`CMAC_PIPELINE_WAIT_MOST_S`, R5-1.5, 2026-12-07).
        let most = wait_most();
        while p.made.get().is_none() {
            let tick = most.map_or(Duration::from_secs(1), |m| m.saturating_sub(started.elapsed()).min(Duration::from_secs(1)));
            held = done.wait_timeout(held, tick).unwrap_or_else(|e| e.into_inner()).0;
            if p.made.get().is_none() && most.is_some_and(|m| started.elapsed() >= m) {
                p.gave_up.store(true, Ordering::Relaxed);
                GAVE_UP.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(
                    s = started.elapsed().as_secs(),
                    being_made = waiting(),
                    shaders = ?p.shaders,
                    "pipeline: a draw or dispatch stopped waiting for it (CMAC_PIPELINE_WAIT_MOST_S): it goes without \
                     it, and later ones wait as without the watchdog's feed until it is made"
                );
                break;
            }
            if started.elapsed() >= said {
                said *= 2;
                tracing::warn!(
                    s = started.elapsed().as_secs(),
                    being_made = waiting(),
                    shaders = ?p.shaders,
                    "pipeline: a draw or dispatch is still waiting for it"
                );
            }
        }
    }
    let waited = started.elapsed();
    // Rev 5, 2026-12-15. Distinguish the caller building a cached object
    // from time blocked behind a different creator, with one shared key.
    if crate::rev5::trace() {
        super::first_use::blocked(p.key, here, waited);
    }
    // The hitch line (`CMAC_HITCH_MS`; vodka 360e65a, 2026-12-11).
    crate::host::note_hitch_us(crate::host::HITCH_PSO_WAIT, waited.as_micros() as u64);
    WAIT_NS.fetch_add(u64::try_from(waited.as_nanos()).unwrap_or(u64::MAX), Ordering::Relaxed);
    BLOCKED_US.fetch_add(waited.as_micros() as u64, Ordering::Relaxed);
    // (the startup compile, not the input gate: vodka b419376, 2026-12-12)
    if long_in_play(waited, startup_active()) {
        // Said for the first 16 and then at each power of two: which pipeline
        // a frame of the world stood for, and whether this thread made it.
        static SAID: AtomicU64 = AtomicU64::new(0);
        let nth = SAID.fetch_add(1, Ordering::Relaxed) + 1;
        if nth <= 16 || nth.is_power_of_two() {
            let (from_blob, compiled) = super::blobs::in_play_counts();
            tracing::info!(
                ms = waited.as_millis() as u64,
                made_by_this_thread = here,
                compute = p.computes(),
                lasting = p.lasting(),
                shaders = ?p.shaders,
                nth,
                frame,
                pso = %p.key(),
                quad = p.base.is_some(),
                base_pso = ?p.base.as_ref().map(|base| base.key()),
                created_in_play = from_blob.n + compiled.n,
                created_in_play_from_blob = from_blob.n,
                from_blob_driver_ms = format_args!("{:.1}", from_blob.total_ms),
                from_blob_longest_ms = format_args!("{:.1}", from_blob.longest_ms),
                created_in_play_compiled = compiled.n,
                compiled_driver_ms = format_args!("{:.1}", compiled.total_ms),
                compiled_longest_ms = format_args!("{:.1}", compiled.longest_ms),
                blocked_ms_total = format_args!("{:.3}", blocked_ms()),
                "pipeline: a draw or dispatch waited for its pipeline in play"
            );
        }
    }
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = episode.as_mut() {
        e.waits += 1;
        e.longest = e.longest.max(waited);
        if IN_WAIT.fetch_sub(1, Ordering::Relaxed) == 1 {
            e.ended = Some(Instant::now());
        }
    } else {
        IN_WAIT.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A wait for a pipeline long enough to be seen as a hitch.
const LONG_WAIT: Duration = Duration::from_millis(250);

/// Whether a wait of `waited` is said in the log ([`wait_for`]): a long one
/// once the title has its input (while it is held at its menu every draw
/// waits for the pipelines being made, and the count across the top says so).
fn long_in_play(waited: Duration, holding: bool) -> bool {
    !holding && waited >= LONG_WAIT
}

/// Ends the episode if no wait is under way and the last ended a second
/// ago or more: said in a line if it took a second or more.
fn end_episode() {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_ref() else { return };
    let Some(ended) = e.ended else { return };
    if IN_WAIT.load(Ordering::Relaxed) != 0 || ended.elapsed() < Duration::from_secs(1) {
        return;
    }
    let took = ended.duration_since(e.began);
    if took >= Duration::from_secs(1) {
        let (from_blob, compiled) = super::blobs::in_play_counts();
        tracing::debug!(
            frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
            first_frame = e.frame,
            s = format_args!("{:.1}", took.as_secs_f64()),
            pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
            created_in_play = from_blob.n + compiled.n,
            created_in_play_from_blob = from_blob.n,
            from_blob_driver_ms = format_args!("{:.1}", from_blob.total_ms),
            from_blob_longest_ms = format_args!("{:.1}", from_blob.longest_ms),
            created_in_play_compiled = compiled.n,
            compiled_driver_ms = format_args!("{:.1}", compiled.total_ms),
            compiled_longest_ms = format_args!("{:.1}", compiled.longest_ms),
            blocked_ms_total = format_args!("{:.3}", blocked_ms()),
            waits = e.waits,
            longest_s = format_args!("{:.1}", e.longest.as_secs_f64()),
            still_being_made = waiting(),
            "pipelines: title threads waited for pipelines being made"
        );
    } else {
        SHORT[0].fetch_add(1, Ordering::Relaxed);
        SHORT[1].fetch_add(took.as_millis() as u64, Ordering::Relaxed);
    }
    *episode = None;
}

/// Says an episode under way every 30 s (its end is said by
/// [`end_episode`]; in one run it never ended, and no single wait reached
/// the minute that [`wait_for`] warns at): how long so far, the pipelines
/// made meanwhile (by anyone: loaded or compiled), and who is making what.
fn tell_episode() {
    const EVERY: Duration = Duration::from_secs(30);
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_mut() else { return };
    if e.told.unwrap_or(e.began).elapsed() < EVERY {
        return;
    }
    e.told = Some(Instant::now());
    let workers = WORKERS.load(Ordering::Relaxed);
    let busy = BUSY.load(Ordering::Relaxed);
    tracing::debug!(
        s = e.began.elapsed().as_secs(),
        first_frame = e.frame,
        frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
        pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
        made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
        waits_ended = e.waits,
        title_threads_waiting = IN_WAIT.load(Ordering::Relaxed),
        title_threads_making = HERE_NOW.load(Ordering::Relaxed),
        workers_making = busy,
        workers_idle = workers.saturating_sub(busy),
        being_made = waiting(),
        "pipelines: title threads are waiting for pipelines being made (every 30 s while it lasts)"
    );
}

/// Starts, once, the thread that feeds the title's watchdog twice a second
/// while pipelines are queued or being made ([`WAITING`]) or a title thread
/// waits for one, or all the time ([`feeds_always`]) (its heartbeat changes,
/// as when the title advances: the watchdog ends the title after 30 seconds
/// without a change), and ends the wait episodes ([`end_episode`]).
///
/// While the queue is not empty, and not only while a title thread waits
/// in here: at its start the title maps its memory pool for some hundred
/// frames' worth of time without ending a frame, in no call of ours, and
/// that stretch grows with what the workers compile beside it (2.3 s with
/// every pipeline loaded from its blob in one run; with the blobs refused
/// and compiled anew, 88 s in another, and three more were ended by
/// the watchdog 30 s into it with no wait of ours under way).
fn feeder() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("cmac-watchdog-feed".into()).spawn(|| {
            let mut fed = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let at = HEARTBEAT.load(Ordering::Relaxed);
                if at != 0
                    && (WAITING.load(Ordering::Relaxed) != 0
                        || IN_WAIT.load(Ordering::Relaxed) != 0
                        || AT_PHASES.load(Ordering::Relaxed)
                        || feeds_always())
                {
                    // SAFETY: the heartbeat of this build of the title
                    // (`cmac_loader::watchdog_heartbeat`), an aligned
                    // 8-byte value in its mapped data; the title only
                    // stores times there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                    FEEDS.fetch_add(1, Ordering::Relaxed);
                    if !fed {
                        fed = true;
                        if feeds_always() {
                            tracing::info!("title's watchdog: fed for the whole run (GPU-based validation is on)");
                        } else {
                            tracing::info!("title's watchdog: fed while pipelines are being made");
                        }
                    }
                }
                end_episode();
                tell_episode();
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "title's watchdog: no thread to feed it");
        }
    });
}

/// Times the watchdog was fed ([`feeder`]).
static FEEDS: AtomicU64 = AtomicU64::new(0);

/// The waits past the frame's budget ([`wait_lasting`]) go only to work
/// the title asks for once (as first made they did not):
///
/// - Only in the frame a pipeline is first asked for. A program the title
///   runs every frame asks again in the next one and loses one frame's
///   output; one it runs once has no next frame. At world entry in one cold run
///   753 pipelines' lasting work and 562 others
///   were dropped in one frame; "made after drops" showed most of them
///   running every frame (CS_ComputeImposterTransform: 16,294 dispatches
///   dropped over 54 frames), and 15 of the 17 waits were lost, at
///   4 s a frame, until the 60 s the run had were gone.
/// - The pipeline waited for goes to the front of the queue: it waited
///   behind the 1,145 asked for before it, which a 4 s wait cannot outlast.
/// - In place of 60 s per run: waits bank a quarter of the time that
///   passes, up to this, so later once-work (a character baked as it
///   streams in) still finds some, and frames are held for no more than a
///   quarter of any long stretch.
const LASTING_BANK: Duration = Duration::from_secs(8);

/// Puts `p`, asked for and not taken by a worker yet, at the front of the queue.
fn bump(p: &Arc<Pending>) {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if p.queue_state.load(Ordering::Relaxed) == REQUESTED {
        // The entry further back is passed over once a worker has taken it.
        queue.requested.push_front(p.clone());
    }
}

/// A draw or dispatch keeps what it would write when its pipeline is still
/// being made:
///
/// - A graphics pipeline no worker has taken yet is made by the title's
///   thread that waits for it, within the frame's wait ([`wait`]), not
///   behind the queued ones. In one run the workers were
///   at the compute programs a change had made new (1,757 queued), and the
///   decoration bake's first draw (`PS_BakeDecorations`) waited
///   its 500 ms for one of them to come free and was dropped: its pipeline
///   was made 0.8 s after its first bind, the driver's part in 11 ms.
///   Graphics pipelines took a driver at most 2.1 s in those runs
///   (90% under 0.45 s); compute pipelines up to 14 s (90% under 2.6 s),
///   and are left to the workers.
/// - A draw or dispatch whose loss lasts ([`Pending::lasting`]) waits on
///   past the frame's wait ([`wait_lasting`]).
///
/// Takes `p` from the queue for the calling thread to make, if it is queued
/// and no worker has taken it ([`Queue::pop`] passes it over then); whether
/// it did.
/// Whether the title's own thread may make a pipeline itself ([`claim`],
/// [`make_here`]), with a warm-map of the driver's cache begun and not ended
/// or not (`warm_pending`, `crate::drivercache::warm_pending`).
///
/// From vodka v0.8.1 (skuza-oss/vodka, GPL-3.0-or-later,
/// `crates/larp-gpu/src/pipeline/make.rs:1197-1198`): `(startup ||
/// !drivercache::adaptive() || drivercache::warm_mapped()) && claim(p)`, the
/// game's own thread makes a pipeline itself only at startup or once the
/// driver's cache is warm-mapped. Ported 2026-12-22 as far as it fits here:
/// the one state it is needed for is a warm-map that ran into its time limit,
/// the driver still walking a cache file when the world shows. A pipeline made
/// on the title's thread then would stand in the driver for the rest of that
/// walk; left to a worker, the draw waits for it as for any pipeline a worker
/// makes, with `CMAC_PIPELINE_WAIT_MOST_S` as its bound. In every other state
/// (no warm-map, one that ended, one that failed) the title's thread makes it
/// as before: vodka also keeps its thread off while no view of 1 GiB is
/// mapped, which here would send every first use on a PC with a small cache
/// through a worker for nothing measured.
fn makes_here(warm_pending: bool, before_world: impl FnOnce() -> bool) -> bool {
    !warm_pending || before_world()
}

/// [`makes_here`] now.
fn makes_here_now() -> bool {
    makes_here(crate::drivercache::warm_pending(), before_world)
}

#[cfg(test)]
#[test]
fn the_titles_thread_leaves_pipelines_to_a_worker_while_the_drivers_cache_is_being_mapped() {
    // No warm-map, one that ended or one that failed: as before, whatever the phase.
    assert!(makes_here(false, || panic!("not asked")));
    // The probe ran into its limit: at the start the title's thread still makes them
    // (vodka's `startup`), in play it does not until the probe's thread ends.
    assert!(makes_here(true, || true));
    assert!(!makes_here(true, || false));
}

fn claim(p: &Pending) -> bool {
    let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let state = p.queue_state.load(Ordering::Relaxed);
    if state != QUEUED && state != REQUESTED {
        return false;
    }
    p.queue_state.store(MAKING, Ordering::Relaxed);
    // A listed one a draw makes itself is no longer the pace's (S2.3,
    // 2026-12-07).
    unlist(p);
    true
}

/// Makes `p` on this thread ([`claim`]ed): counted as a worker counts it,
/// and the last one made says the queue ran out as a worker would (in one run
/// title threads made the last ones of world entry, and the "all
/// made" line after it never came).
///
/// Its creation is counted towards the in-play split
/// ([`super::blobs::in_play`]).
fn make_here(p: &Pending) {
    // 2026-12-22: not at a translator's highest step (vodka v0.9.0).
    let _compile = crate::list::inline_compile();
    HERE_NOW.fetch_add(1, Ordering::Relaxed);
    let began = Instant::now();
    // (A panic in it kept as not made, not unwound into the title's call:
    // vodka PR #857, 22c4902, kstaff123; 2026-12-12, round 8.)
    super::blobs::in_play(|| p.make_caught());
    let took = began.elapsed();
    if took >= Duration::from_millis(100) {
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 200 {
            tracing::info!(
                ms = took.as_millis() as u64,
                quad_mask_variant = p.base.is_some(),
                graphics = p.graphics.is_some() || p.base.is_some(),
                shaders = ?p.shaders,
                "pipeline: made on the title's thread at its first use (a hitch)"
            );
        }
    }
    HERE_NOW.fetch_sub(1, Ordering::Relaxed);
    MADE_HERE.fetch_add(1, Ordering::Relaxed);
    finished();
}

/// Pipelines made by the title's threads that waited for them ([`claim`]).
static MADE_HERE: AtomicU64 = AtomicU64::new(0);
/// Title threads making a pipeline now ([`make_here`]), workers making one
/// now, and workers started ([`workers`]).
static HERE_NOW: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static WORKERS: AtomicU64 = AtomicU64::new(0);

/// Pipelines being made now, by workers and by title threads.
pub(crate) fn making_now() -> u64 {
    BUSY.load(Ordering::Relaxed) + HERE_NOW.load(Ordering::Relaxed)
}

/// What all of a frame's waits past its budget may take ([`wait_lasting`]).
const LASTING_FRAME: Duration = Duration::from_secs(4);

/// Waits on for `p` after the frame's budget ([`wait`]) when what its draw
/// or dispatch writes would be lost for good: up to [`LASTING_FRAME`] for
/// all of a frame's such waits together, and what is banked
/// ([`LASTING_BANK`]), so no frame is held anywhere near the title's watchdog (about 30 s
/// without its main thread advancing, `cmac-loader` `hooks`). A compute
/// pipeline is waited for, not made here: one can take a driver many
/// seconds, and a wait can end.
fn wait_lasting(p: &Arc<Pending>, frame: u64) {
    let _zone = cmac_tracy::zone!("pipeline: wait past the frame's budget");
    /// The frame `frame_spent` is of; what was taken of it; what is
    /// banked ([`LASTING_BANK`]) and when that was last counted.
    struct Spent {
        frame: u64,
        frame_spent: Duration,
        bank: Option<(Duration, Instant)>,
    }
    static SPENT: Mutex<Spent> = Mutex::new(Spent {
        frame: u64::MAX,
        frame_spent: Duration::ZERO,
        bank: None,
    });
    let left = {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame != frame {
            (spent.frame, spent.frame_spent) = (frame, Duration::ZERO);
        }
        let now = Instant::now();
        let (banked, at) = spent.bank.unwrap_or((LASTING_BANK, now));
        let room = (banked + now.duration_since(at) / 4).min(LASTING_BANK);
        spent.bank = Some((room, now));
        let left = LASTING_FRAME.saturating_sub(spent.frame_spent).min(room);
        spent.frame_spent += left;
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = banked.saturating_sub(left);
        }
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    // Rev 5, 2026-12-15. Count only the extra lasting wait here.
    let here = !p.computes() && makes_here_now() && claim(p);
    if here {
        make_here(p);
    } else {
        bump(p);
        until_made(p, left);
    }
    let whole = started.elapsed();
    if crate::rev5::trace() {
        super::first_use::blocked(p.key, here, whole);
    }
    BLOCKED_US.fetch_add(whole.as_micros() as u64, Ordering::Relaxed);
    let waited = whole.min(left);
    {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame == frame {
            spent.frame_spent = spent.frame_spent.saturating_sub(left - waited);
        }
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = (*banked + (left - waited)).min(LASTING_BANK);
        }
    }
    let kept = p.made.get().is_some();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::debug!(
            frame,
            ms = waited.as_millis() as u64,
            kept,
            "pipeline: a draw or dispatch whose loss would last waited for it past the frame's budget (the first)"
        );
    });
    KEPT[usize::from(!kept)].fetch_add(1, Ordering::Relaxed);
    KEPT_MS.fetch_add(waited.as_millis() as u64, Ordering::Relaxed);
}

/// Waits past the frames' budgets ([`wait_lasting`]) that ended with the
/// pipeline made, and those that did not; and their milliseconds.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static KEPT_MS: AtomicU64 = AtomicU64::new(0);

/// Waits until `p` is made or `left` has passed. At each wake the worker
/// making it, once one has taken it, is raised to normal priority
/// ([`boost_maker`]), outside `DONE`'s lock; `made` is looked at under the
/// lock before each wait, and set before the lock is taken to notify, so no
/// notification is missed. A pipeline still queued when the wait begins has
/// no maker to raise, and the next wake may be its own completion: the
/// worker that takes it raises itself then, the ask being made before
/// ([`boost_on_pop`]).
fn until_made(p: &Pending, left: Duration) {
    let started = Instant::now();
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad: counted as
    // waiting before `made` is looked at ([`DoneWaiter`]) (2026-12-10).
    let _waiter = DoneWaiter::enter();
    let (lock, done) = &DONE;
    loop {
        boost_maker(p);
        let held = lock.lock().unwrap_or_else(|e| e.into_inner());
        if p.made.get().is_some() {
            break;
        }
        let rest = left.saturating_sub(started.elapsed());
        if rest.is_zero() {
            break;
        }
        let _ = done.wait_timeout(held, rest).unwrap_or_else(|e| e.into_inner());
    }
}

/// Title pipelines by key: the title's creation of one the list named
/// gets the one queued or made already, and so does a second creation of
/// the same.
static SHARED: Mutex<Option<HashMap<PipelineKey, Arc<Pending>>>> = Mutex::new(None);

/// 2026-12-20. The names of made pipelines by [`super::pipeline_id`], for a
/// list's reports: a weak entry keeps the address's identity and no
/// pipeline. Indexed before the pipeline is published. From vodka 0.8.1
/// (skuza-oss/vodka, GPL-3.0-or-later) 8af762a.
static PIPELINE_NAMES: Mutex<Option<HashMap<u64, std::sync::Weak<str>>>> = Mutex::new(None);

fn index_pipeline_name(name: &Arc<str>) {
    let mut names = PIPELINE_NAMES.lock().unwrap_or_else(|e| e.into_inner());
    names.get_or_insert_with(HashMap::new).insert(super::pipeline_id(name), Arc::downgrade(name));
}

/// A report's lookup: never waits behind a make.
pub(super) fn pipeline_name(id: u64) -> Option<Arc<str>> {
    PIPELINE_NAMES.try_lock().ok()?.as_ref()?.get(&id)?.upgrade()
}

/// The one pipeline with `p`'s key.
pub(crate) fn shared(mut p: Pending) -> Arc<Pending> {
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    shared
        .get_or_insert_with(HashMap::new)
        .entry(p.key)
        .or_insert_with(|| {
            p.drawn = super::Published::new(super::hot_flags_cache());
            Arc::new(p)
        })
        .clone()
}

/// Hands `p` to the workers unless it is queued or made, or one of its
/// shaders is skipped (`CMAC_SKIP_PIPELINES`).
fn queue(p: &Arc<Pending>) {
    // One made and released already has its blob: its first draw makes it,
    // unless the title created it during its world's load: a blob on disk
    // is not a live pipeline, so that one is made and kept now.
    if queue_skips_warmed(p.warmed.load(Ordering::Relaxed), p.world.load(Ordering::Relaxed)) {
        return;
    }
    if super::skipped_shader(&p.shaders).is_none() && !p.shaders.is_empty() {
        start(p, QUEUED, false);
    }
}

/// [`queue`] for one the list of earlier runs names ([`listed`]): with
/// `CMAC_PLAY_COMPILE=1` and a title running, on the paced list
/// ([`Queue::listed`]). Added 2026-12-07, the master plan's S2.3.
fn queue_listed(p: &Arc<Pending>) {
    // 2026-12-15: separate duplicate discoveries from actual creations.
    if crate::rev3::trace() {
        tracing::info!(pipeline = %p.key, "pipeline cache event: discovered");
    }
    if p.warmed.load(Ordering::Relaxed) {
        return;
    }
    if super::skipped_shader(&p.shaders).is_none() && !p.shaders.is_empty() {
        let paced = super::play_compile::on() && !BEFORE_TITLE.load(Ordering::Relaxed);
        start(p, QUEUED, paced);
    }
}

// 2026-12-17. Balanced follows vodka v0.7.7 (GPL-3.0-or-later). A cold
// profile with no draw evidence falls back to full coverage. Lazy applies
// during Play alone. Direct draw requests bypass both of these filters.
fn lazy_pipelines() -> bool {
    static LAZY: OnceLock<bool> = OnceLock::new();
    *LAZY.get_or_init(|| {
        preload_asked(std::env::var("CMAC_LAZY_PIPELINES").ok().as_deref())
            && !preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref())
    })
}

fn defer_graphics(lazy: bool, balanced: bool, has_history: bool, compute: bool, used: bool, world: bool) -> bool {
    (lazy || (balanced && has_history)) && !compute && !used && !world
}

#[cfg(test)]
#[test]
fn history_filters_leave_compute_world_load_and_known_draws_ready() {
    assert!(!defer_graphics(false, true, false, false, false, false));
    assert!(defer_graphics(false, true, true, false, false, false));
    assert!(defer_graphics(true, false, false, false, false, false));
    assert!(!defer_graphics(false, false, true, false, false, false));
    for (compute, used, world) in [(true, false, false), (false, true, false), (false, false, true)] {
        assert!(!defer_graphics(true, true, true, compute, used, world));
    }
}

/// Listed pipelines queued or being made in play, not yet made: the title's
/// own wait for its pipelines ([`wait_until_all_made`]) passes over them
/// (S2.3, 2026-12-07).
static LISTED_LEFT: AtomicU64 = AtomicU64::new(0);

/// `p` is no longer on the paced list: taken by a worker as the title's or
/// a draw's, made by a title thread, or created by the title (S2.3).
fn unlist(p: &Pending) {
    if p.listed.swap(false, Ordering::Relaxed) {
        LISTED_LEFT.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A worker is done with `p` (made, or lost with the compiler): if it took
/// it from the paced list, the pace is told (S2.3, 2026-12-07).
fn listed_made(p: &Pending) {
    if p.in_play.swap(false, Ordering::Relaxed) {
        LISTED_LEFT.fetch_sub(1, Ordering::Relaxed);
        super::play_compile::given_back();
    }
}

/// Whether [`queue`] leaves a pipeline to its first draw: one warmed from
/// its blob and released, unless it is kept for the world's load.
fn queue_skips_warmed(warmed: bool, world: bool) -> bool {
    warmed && !world
}

/// At the title's creation of a pipeline: the one with its key, queued for
/// the workers. The first creation starts the listed ones ([`listed`]).
pub(crate) fn created(p: Pending) -> Arc<Pending> {
    LISTED.call_once(listed);
    CREATED[usize::from(p.computes())].fetch_add(1, Ordering::Relaxed);
    let p = shared(p);
    // One the paced list holds is the title's now: queued with its own, not
    // at the pace (`CMAC_PLAY_COMPILE`, S2.3, 2026-12-07).
    if p.listed.load(Ordering::Relaxed) {
        let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if p.listed.load(Ordering::Relaxed) {
            unlist(&p);
            if p.queue_state.load(Ordering::Relaxed) == QUEUED {
                queue.queued.push_back(p.clone());
                // (All workers in play under the in-world cap, [`wake_workers`]; 2026-12-11.)
                wake_workers();
            }
        }
    }
    // The world's load (after the menu's hold, before the render phases):
    // kept once made (`CMAC_KEEP_WORLD_LOAD`, on by default here since
    // 2026-12-10, opt-in upstream). Otherwise these
    // are made and let go with nothing asking, and the world's first frames
    // make them again at their draws (139 in the first second of one run, a
    // 1.6 s frame).
    if keep_world_load()
        && !p.computes()
        && in_world_load(
            PHASES_HOOKED.load(Ordering::Relaxed),
            // (or the world's load began during the startup compile, 2026-12-12: [`WORLD_LOAD_BEGAN`])
            world_load_hold(HOLD.load(Ordering::Relaxed), WORLD_LOAD_BEGAN.load(Ordering::Relaxed)),
            PHASES_DONE.load(Ordering::Relaxed),
            HOLD_ENDED_MS.load(Ordering::Relaxed),
            crate::host::now_ms(),
        )
        && world_load_admits(&p)
    {
        // 2026-12-15. Reuse only slots given to a pipeline that was already
        // live before its world mark. Repeated title creations count once.
        // The original 256-slot limit and low-commit guard still apply.
        if crate::rev5::pso() {
            let live = matches!(p.made.get(), Some(Some(_)));
            if !p.world.swap(true, Ordering::Relaxed) && live {
                HINT_SLOTS.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            p.world.store(true, Ordering::Relaxed);
        }
    }
    // 2026-12-17. The title still registers every recipe in created::note.
    // Only unsolicited work is deferred. Never skip a load-phase admission.
    if lazy_pipelines() && defer_graphics(true, false, false, p.computes(), drawn_before(p.key), p.world.load(Ordering::Relaxed)) {
        return p;
    }
    queue(&p);
    // `CMAC_QUAD_PREWARM`: a creation before the render phases (the menu's
    // set, the world's load) has its quad mask variant queued with it, so
    // that the hold and the load make both, and keep it (`keeps_quad_variant`,
    // under the commit guard). Without it, on a start with no list of
    // variants (a new install) each variant's first draw finds none: drawn
    // whole with its base pipeline until the workers have made it
    // (`BudgetedWait::SkipQuadVariant`, the dithered fade-in flickering), or
    // made on the draw thread with `CMAC_QUAD_VARIANT_WAIT=1`. `shared` and
    // the queue hand back the one already queued or made, so a variant is
    // never queued twice.
    if quad_prewarm()
        && !PHASES_DONE.load(Ordering::Relaxed)
        && let Some(g) = p.graphics.as_deref()
        && g.takes_quad_mask()
    {
        let q = shared(Pending::quad_of(&p));
        if q.made.get().is_none() {
            queue(&q);
            QUAD_AT_CREATION.fetch_add(1, Ordering::Relaxed);
        }
    }
    p
}

/// Pipelines made and kept because the title created them during its
/// world's load ([`Pending::world`]).
static WORLD_LOAD_KEPT: AtomicU64 = AtomicU64::new(0);

/// The most creations the world's load marks to keep: the world's first
/// second made 139 at their draws in one run, so this covers the entry burst
/// while bounding what an 8-12 GB card or a 16-32 GB PC holds extra.
const WORLD_LOAD_MAX: u64 = 256;

/// Creations the world's load has marked ([`world_load_admits`]).
static WORLD_LOAD_MARKED: AtomicU64 = AtomicU64::new(0);

/// 2026-12-15. The stress run created 64 live objects in one long frame.
/// A real bind in a deferred list gives us some of its translation time
/// to make the object on a spare worker. Never mark an early bind drawn.
const UNSEEN: u8 = 0;
const EARLY: u8 = 1;
const USED: u8 = 2;
static HINT_SLOTS: AtomicU64 = AtomicU64::new(0);

/// 2026-12-15. If first use races a hint, exactly one side returns the slot.
/// A pipeline never becomes eligible for a second hint.
fn reserve_hint(hint: &AtomicU8, slots: &AtomicU64) -> bool {
    if slots.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_err() {
        return false;
    }
    if hint.compare_exchange(UNSEEN, EARLY, Ordering::Release, Ordering::Relaxed).is_ok() {
        return true;
    }
    slots.fetch_add(1, Ordering::Relaxed);
    false
}

/// 2026-12-15. Once requested, normal draw retention takes over the object.
fn used_hint(hint: &AtomicU8, slots: &AtomicU64) -> bool {
    if hint.swap(USED, Ordering::AcqRel) == EARLY {
        slots.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    false
}

// 2026-12-15: an abandoned recording may never draw the hint. Its last
// reference releases the same single credit a first draw would have returned.
impl Drop for Pending {
    fn drop(&mut self) {
        if *self.hint.get_mut() == EARLY {
            HINT_SLOTS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// 2026-12-15. Treat unknown memory headroom as unavailable for speculation.
fn hint_headroom(physical: Option<u64>, commit: Option<u64>) -> bool {
    physical.is_some_and(|n| n >= BULK_PHYS_RESUME)
        && commit.is_some_and(|n| n >= DRAWN_RESUME_COMMIT_HEADROOM_BYTES)
}

/// 2026-12-15. Offer only warmed graphics pipelines to the existing workers.
/// Never block the recording thread on the queue lock, start a worker or
/// build on this thread. Actual requests can still overtake or claim the job.
pub(super) fn hint(p: &Arc<Pending>) {
    if p.made.get().is_some()
        || !p.warmed.load(Ordering::Relaxed)
        || p.graphics.is_none()
        || p.computes()
        || p.hint.load(Ordering::Relaxed) != UNSEEN
        || !PHASES_DONE.load(Ordering::Relaxed)
        || WORKERS.load(Ordering::Relaxed) == 0
        || DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        || HINT_SLOTS.load(Ordering::Relaxed) == 0
        // 2026-12-15: keep culling pipelines on their existing priority path.
        || p.culls()
    {
        return;
    }
    // 2026-12-15: contention skips speculation. Recover poison as the draw path does.
    let mut queue = match QUEUE.try_lock() {
        Ok(q) => q,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    // At most four pipelines in flight when adding a hint, including
    // background compiles. A demand burst immediately stops predictions.
    if waiting() < 4
        && p.queue_state.load(Ordering::Relaxed) == NOT_QUEUED
        && p.asked.load(Ordering::Relaxed) == u64::MAX
        && reserve_hint(&p.hint, &HINT_SLOTS)
    {
        enqueue(&mut queue, p, QUEUED, false);
    }
}

/// Whether one more creation in the world's load may be marked to keep: not
/// past [`WORLD_LOAD_MAX`], and not once Windows commit headroom is low (the
/// same 4 GiB floor that pauses drawn-pipeline retention).
fn world_load_admits(p: &Pending) -> bool {
    if p.world.load(Ordering::Relaxed) {
        return true;
    }
    let marked = WORLD_LOAD_MARKED.load(Ordering::Relaxed);
    // Past the cap nothing more is marked. Return before the commit sample:
    // the count stays at 256, a multiple of the stride, so every later
    // creation of the world's load would otherwise call
    // `GetPerformanceInfo` (upstream's code too, where the switch is off by
    // default; ours is on since 2026-12-10).
    if marked >= WORLD_LOAD_MAX {
        return false;
    }
    if marked.is_multiple_of(DRAWN_COMMIT_CHECK_STRIDE) {
        refresh_drawn_commit_guard();
    }
    if !world_load_may_mark(marked, DRAWN_COMMIT_LOW.load(Ordering::Relaxed)) {
        return false;
    }
    WORLD_LOAD_MARKED.fetch_add(1, Ordering::Relaxed) < WORLD_LOAD_MAX
}

/// [`world_load_admits`] for `marked` creations so far and the commit guard.
fn world_load_may_mark(marked: u64, commit_low: bool) -> bool {
    kept_under_commit_guard(marked < WORLD_LOAD_MAX, commit_low)
}

/// Whether `CMAC_KEEP_WORLD_LOAD` keeps the pipelines made for the world's
/// load: opt-in upstream (#967, only when `1`); ours keeps them unless `0`
/// since 2026-12-10, at the user's word ((words left out)
///): upstream's run made 139 of them again in the world's
/// first second, a 1.6 s frame. Still under the commit guard
/// ([`kept_under_commit_guard`]).
fn parse_keep_world_load(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

fn keep_world_load() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| parse_keep_world_load(std::env::var("CMAC_KEEP_WORLD_LOAD").ok().as_deref()))
}

/// The detour of the title's render-phase build is placed
/// ([`render_phases_hooked`]): only then does [`wait_until_all_made`] run,
/// so only then can [`PHASES_DONE`] close the world-load window.
static PHASES_HOOKED: AtomicBool = AtomicBool::new(false);

/// When (host ms) the menu's hold ended; 0 while it has not.
static HOLD_ENDED_MS: AtomicU64 = AtomicU64::new(0);

/// The longest the world-load window stays open after the hold, in case the
/// render phases are never built (a title left at its menu).
const WORLD_LOAD_WINDOW_MS: u64 = 600_000;

/// The menu's hold ended: opens the world-load window ([`in_world_load`]).
/// The clock is read only with `CMAC_KEEP_WORLD_LOAD=1`.
fn note_hold_ended() {
    if keep_world_load() {
        HOLD_ENDED_MS.store(crate::host::now_ms().max(1), Ordering::Relaxed);
    }
}

/// Called when the detour of the title's render-phase build is placed.
pub(crate) fn render_phases_hooked() {
    PHASES_HOOKED.store(true, Ordering::Relaxed);
}

/// Whether [`wait_until_all_made`] is called in this run.
pub(crate) fn render_phases_are_hooked() -> bool {
    PHASES_HOOKED.load(Ordering::Relaxed)
}

/// The title began building its render phases (the world's load) while the startup compile was still
/// under way: possible since the menu gets its input then ([`holding_input`], vodka b419376). Ours, on
/// top of vodka's change (2026-12-12): the world-load window ([`in_world_load`]) then opens here, not
/// only at the hold's end, so the second batch the phases' constructors create is kept as before
/// (`CMAC_KEEP_WORLD_LOAD`) rather than let go and made again at the world's first draws.
static WORLD_LOAD_BEGAN: AtomicBool = AtomicBool::new(false);

/// At the start of the title's render-phase build (the detour, before the title's own routine runs):
/// with the startup compile still under way, opens the world-load window ([`WORLD_LOAD_BEGAN`]). Once
/// the hold is over, the window opened at its end, as before (2026-12-12).
pub(crate) fn render_phases_building() {
    // (Only where the input was let through: with `CMAC_STARTUP_INPUT=0` nothing changes.)
    if startup_active() && !holding_input() && !PHASES_DONE.load(Ordering::Relaxed) {
        WORLD_LOAD_BEGAN.store(true, Ordering::Relaxed);
        if keep_world_load() {
            let _ = HOLD_ENDED_MS.compare_exchange(0, crate::host::now_ms().max(1), Ordering::Relaxed, Ordering::Relaxed);
        }
        tracing::info!("pipelines: the title builds its render phases while the startup compile goes on (input was let through)");
    }
}

/// The hold [`in_world_load`] goes by: the startup compile, unless the world's load began during it
/// ([`WORLD_LOAD_BEGAN`]; 2026-12-12).
fn world_load_hold(startup: bool, began: bool) -> bool {
    startup && !began
}

/// Whether a creation now falls in the world's load: the render-phase
/// detour is placed, the hold is over, the phases are not built yet, and
/// the hold ended less than [`WORLD_LOAD_WINDOW_MS`] ago. Without the
/// detour nothing would close the window, so it never opens.
fn in_world_load(hooked: bool, hold: bool, phases_done: bool, hold_ended_ms: u64, now_ms: u64) -> bool {
    hooked && !hold && !phases_done && hold_ended_ms != 0 && now_ms.saturating_sub(hold_ended_ms) < WORLD_LOAD_WINDOW_MS
}

/// Queues every pipeline the list of earlier runs names
/// (`super::created`), on a thread of its own, and starts the progress
/// ([`progress`]). The title creates its first pipelines in its first
/// seconds, before its menu; from then the workers have the whole set, the
/// second batch included, which the title itself creates only when its
/// world loads.
///
/// Prewarm quad mask variants ([`Pending::quad_of`]) only for pipeline
/// keys a previous draw requested. Many pipelines share render targets
/// with fading draws but never use the mask. A first request for a new
/// variant is handled by [`ready`], including its usual cache lookup.
///
/// Where every pipeline is kept ([`keep_all`], an NVIDIA card), the
/// variant is made too for every listed pipeline that draws to a target
/// set some known variant draws to, as the darner_cmac_merge tree does
/// (its `listed`): on an RTX 5070 Ti (run r3-cmac-keep, 2026-12-06) 18 of
/// the 22 hitches in the world (0.16 to 1.76 s) were one or two pipelines
/// compiled on the title's thread at their first draw, while 36 new quad
/// mask variants were met, and a fading draw's variant is made only there.
/// Made at the menu, once (then from their blobs), they leave nothing for
/// the first draw.
/// `CMAC_QUAD_PREWARM=1` ([`quad_prewarm`]) adds the variant of every
/// pipeline that can take the mask.
fn listed() {
    // Before the title (`preload_before_title`): no title to hold at its
    // menu and no picture for the bar; the launcher shows the count.
    let before_title = BEFORE_TITLE.load(Ordering::Relaxed);
    // With `CMAC_PLAY_COMPILE=1` the title is not held: the listed ones are
    // made beside it, at the pace of `super::play_compile` (S2.3, 2026-12-07).
    if !before_title && !super::play_compile::on() {
        HOLD.store(true, Ordering::Relaxed);
    }
    let spawned = std::thread::Builder::new().name("cmac-pipelines-listed".into()).spawn(|| {
        let began = Instant::now();
        // Before any listed pipeline is queued: those it names are then
        // passed over undescribed (`Pending::make`).
        super::manifest::load();
        let with_variant = super::created::quads();
        // 2026-12-17. Keep the whole recipe index for the writer even
        // when this pass selects a subset. Warm known quad variants too.
        let balanced = BEFORE_TITLE.load(Ordering::Relaxed)
            && std::env::var("CMAC_PRELOAD_STAGE").as_deref() == Ok("balanced");
        let lazy = lazy_pipelines();
        let mut deferred = 0u64;
        let [mut queued, mut variants] = [0u64; 2];
        // With every pipeline kept ([`keep_all`], ours): the variant of each
        // listed one drawing to a target set some known variant draws to,
        // queued once the whole list is read (below; R5-3 merge, 2026-12-07).
        let mut variant_sets: HashSet<String> = HashSet::new();
        let mut wider: Vec<Arc<Pending>> = Vec::new();
        // The translations the queued pipelines need, one a distinct program (their stage keys): the
        // launcher's time left (2026-12-12, [`preload_shaders`]).
        let mut programs: HashSet<usize> = HashSet::new();
        // What is read here is also what the first save of the list needs
        // of the files (`super::created::seed`), so that the blobs' writer
        // does not read and key them again; only when both read whole.
        let read = super::blobs::dir().map(|dir| super::created::read_listed(dir, |pending| {
            let p = shared(pending);
            if (balanced || lazy)
                && defer_graphics(lazy, balanced, !prior_draws().is_empty(), p.computes(),
                    drawn_before(p.key) || with_variant.contains(&p.key), false)
            {
                deferred += 1;
                return p;
            }
            // (Paced in play with `CMAC_PLAY_COMPILE=1`, S2.3, 2026-12-07.)
            queue_listed(&p);
            queued += 1;
            programs.extend(p.stage_keys());
            // `CMAC_QUAD_PREWARM=1`: also every pipeline that can take the
            // quad sample mask (the title's dithered fade-in), not only those
            // an earlier run's draw asked a variant of. An unseen variant is
            // not ready at its first fade-in draw: since v1.2.1 that draw is
            // drawn whole with the base pipeline until the workers have made
            // it (by default), or waits for it to be compiled on the draw
            // thread, 0.3-1.8 s each (83 of one run's 93 in-play compiles),
            // with `CMAC_QUAD_VARIANT_WAIT=1`. Prewarmed, it is made here and
            // kept (`keeps_quad_variant`), so it is ready. Guessing is why it
            // is opt-in: #109 narrowed the startup prewarm to the variants
            // used before, as guessed ones caused real creations on warm
            // starts. `takes_quad_mask` keeps the guess to pipelines that can
            // take the mask at all.
            let variant = p
                .graphics
                .as_deref()
                .is_some_and(|g| with_variant.contains(&p.key()) || (quad_prewarm() && g.takes_quad_mask()));
            if keep_all() && !variant && p.graphics.is_some() {
                wider.push(p.clone());
            }
            if let Some(g) = p.graphics.as_deref()
                && variant
            {
                if keep_all() && with_variant.contains(&p.key()) {
                    variant_sets.insert(g.target_set());
                }
                let quad = shared(Pending::quad_of(&p));
                programs.extend(quad.stage_keys());
                queue_listed(&quad);
                variants += 1;
            }
            p
        }));
        let (without_shader, catalog_bytes, catalog_mapped) = match read {
            Some(Ok(read)) => {
                let n = read.without_shader;
                let bytes = read.catalog_bytes;
                let mapped = read.catalog_mapped;
                super::created::seed(read);
                (n, bytes, mapped)
            }
            Some(Err(e)) => {
                // 2026-12-15: do not certify an unreadable catalog.
                LISTED_FAILED.store(true, Ordering::Release);
                tracing::warn!(error = %e, "pipelines: the listed creations could not be read");
                (0, 0, false)
            }
            None => (0, 0, false),
        };
        // (Ours, [`keep_all`]: the variants of those drawing to a target set
        // some known variant draws to, now the whole list is read; R5-3
        // merge, 2026-12-07.)
        for p in wider {
            if p.graphics.as_ref().is_some_and(|g| variant_sets.contains(&g.target_set())) {
                let quad = shared(Pending::quad_of(&p));
                programs.extend(quad.stage_keys());
                queue_listed(&quad);
                variants += 1;
            }
        }
        LISTED_PROGRAMS.store(programs.len() as u64, Ordering::Relaxed);
        let (peak_private, peak_working) = peak_memory().unwrap_or((0, 0));
        tracing::info!(
            catalog_bytes,
            catalog_mmap = catalog_mapped,
            listed = queued + without_shader + deferred,
            deferred,
            queued,
            quad_mask_variants = variants,
            their_target_sets = variant_sets.len(),
            without_a_stored_shader = without_shader,
            ms = began.elapsed().as_millis() as u64,
            peak_private_mib = peak_private >> 20,
            peak_working_mib = peak_working >> 20,
            "pipelines: those of the title's creations in earlier runs are queued"
        );
        LISTED_NOT_QUEUED.store(deferred + without_shader, Ordering::Release);
        // 2026-12-15: publish the final enqueue before permitting the writer fence.
        LISTED_QUEUED.store(true, Ordering::Release);
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread to queue the listed ones");
        LISTED_FAILED.store(true, Ordering::Release);
        LISTED_QUEUED.store(true, Ordering::Release);
    }
    if !before_title {
        progress();
    }
}

/// `CMAC_QUAD_PREWARM=1`: [`listed`] and [`created`] also prewarm the quad
/// mask variant of every pipeline that can take the mask
/// (`GraphicsState::takes_quad_mask`), not only those a draw asked for in an
/// earlier run. Opt-in: upstream's #109 narrowed the startup prewarm to
/// previously used variants because guessing caused real creations on warm
/// starts. Since v1.2.1 every quad mask variant made is kept resident while
/// the commit headroom holds (`keeps_quad_variant`), so the guessed ones cost
/// memory too; the drawn-pipeline commit guard pauses that.
fn quad_prewarm() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_quad_prewarm(std::env::var("CMAC_QUAD_PREWARM").ok().as_deref());
        if on {
            tracing::info!("pipelines (CMAC_QUAD_PREWARM): quad mask variants of every depth-tested triangle pipeline are prewarmed");
        }
        on
    })
}

/// The value of `CMAC_QUAD_PREWARM`: on only for `1`.
fn parse_quad_prewarm(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Quad mask variants queued with their pipeline's creation before the
/// render phases (`CMAC_QUAD_PREWARM`).
static QUAD_AT_CREATION: AtomicU64 = AtomicU64::new(0);

/// The listed pipelines [`listed`] did not queue in this run: those a
/// `balanced` preparation leaves for later and those without a stored shader.
/// A clean-up asked for (`crate::cache_gc`) stands back while there are any:
/// this run's manifest does not name them (the review of 2026-12-22).
static LISTED_NOT_QUEUED: AtomicU64 = AtomicU64::new(0);

/// Whether [`listed`] has queued all it had.
static LISTED_QUEUED: AtomicBool = AtomicBool::new(false);
// 2026-12-15: an exhausted queue alone cannot prove successful preparation.
static LISTED_FAILED: AtomicBool = AtomicBool::new(false);

/// The listed pipelines are queued once: by the title's first creation
/// ([`created`]), or before the title ([`preload_before_title`]).
static LISTED: std::sync::Once = std::sync::Once::new();

/// The listed pipelines are made before the title starts, which it then
/// does not (`preload_before_title`).
static BEFORE_TITLE: AtomicBool = AtomicBool::new(false);

/// Pipelines made when [`preload_before_title`] began.
static PRELOAD_FROM: AtomicU64 = AtomicU64::new(0);

/// The launcher's preload pass (`CMAC_PRELOAD=1`) with a list of earlier
/// runs: every listed pipeline is queued now, before the title's main
/// thread starts, and the run leaves when they are made without starting
/// the title (`apps/cmac` `run.rs`). False, nothing queued, without a list
/// (a first start: the title has to run to create its set).
///
/// Ported 2026-12-06 from the darner_cmac_merge tree (`make::preload_listed`,
/// its `darner play` preload window), for the friends' "huge amount of
/// complaints about the length of time it takes to compile all
/// pipelines": a pass used to boot the title to its menu (its window shown)
/// to make the list there, and a PC with a small commit limit needs many
/// passes. Made here by the same workers, translations and cache as the
/// title's first creation would have them made ("exactly as", Darner's
/// note); without a title the workers have the processor to themselves.
pub(crate) fn preload_before_title() -> bool {
    if super::created::list_bytes() == 0 {
        return false;
    }
    BEFORE_TITLE.store(true, Ordering::Relaxed);
    PRELOAD_FROM.store(FINISHED.load(Ordering::Relaxed), Ordering::Relaxed);
    // (2026-12-12, [`preload_shaders`].)
    PRELOAD_TRANSLATED_FROM.store(super::FIRST_TRANSLATIONS.load(Ordering::Relaxed), Ordering::Relaxed);
    LISTED.call_once(listed);
    true
}

/// How far [`preload_before_title`] is: whether the list is read and queued
/// whole, the pipelines made since it began (compiled, or found on disk)
/// and those made plus those still queued.
pub(crate) fn preload_counts() -> (bool, u64, u64) {
    // 2026-12-15: observe the producer and final worker before its counts.
    let queued = LISTED_QUEUED.load(Ordering::Acquire);
    let waiting = WAITING.load(Ordering::Acquire);
    let made = FINISHED.load(Ordering::Relaxed).saturating_sub(PRELOAD_FROM.load(Ordering::Relaxed));
    (queued, made, made + waiting)
}

/// The programs the listed pipelines need translated, one each ([`Pending::stage_keys`]; counted while the
/// list is read, 0 until then).
static LISTED_PROGRAMS: AtomicU64 = AtomicU64::new(0);

/// `super::FIRST_TRANSLATIONS` when [`preload_before_title`] began.
static PRELOAD_TRANSLATED_FROM: AtomicU64 = AtomicU64::new(0);

/// How far [`preload_before_title`]'s translations are: the programs translated since it began (from the
/// cache on disk or anew) and those the listed pipelines need (0 until the list is read).
///
/// 2026-12-12, for the launcher's time left (the user: (words left out), (words left out)
///): after a new translator, the first pipelines bring most of the
/// programs to translate and are slow, the rest reuse them and are fast. With the programs still to
/// translate beside the pipelines still to make, the launcher times each part on its own (`apps/mudskipper`
/// `launcher/compile.rs`, `Eta::update_programs`), so the slow start no longer stands for the whole list.
/// Some listed programs are never translated in a pass (a pipeline its blob on disk passes over
/// undescribed), so the second count is the most there can be.
pub(crate) fn preload_shaders() -> (u64, u64) {
    let translated = super::FIRST_TRANSLATIONS.load(Ordering::Relaxed).saturating_sub(PRELOAD_TRANSLATED_FROM.load(Ordering::Relaxed));
    (translated, LISTED_PROGRAMS.load(Ordering::Relaxed))
}

/// Whether the title is kept at its menu ([`holding_input`]).
static HOLD: AtomicBool = AtomicBool::new(false);

/// Whether the title gets no input yet: from its first creation of a
/// pipeline until the workers' queue has been empty for [`HOLD_EMPTY`]
/// with the listed pipelines queued. The title's menu shows and its world
/// does not start; the menu's own first batch is created within 4 s of
/// the first creation (58,003 graphics pipelines), far
/// faster than the workers make it, so a queue that long empty has no
/// more coming before a button is pressed. Held once: the pipelines the title creates
/// later (the second batch of a first run, with no list; tens in play)
/// are made beside the title.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b419376, v0.6.3 ("responsive startup input", its
/// issues #756 and #781), 2026-12-12: where the render phases' wait is placed ([`PHASES_HOOKED`],
/// placed before the title runs), the title's menu gets its input while the startup compile goes on
/// (`CMAC_STARTUP_INPUT`, on unless `0`/`off`): pressing start loads the world, and the title stands at
/// its render phases ([`wait_until_all_made`]) until the queued pipelines are made, as a first run's
/// second batch always did. A build without that wait keeps the hold, as before. This is the input gate
/// only; the startup compile's workers, priorities and the hitch line follow [`startup_active`].
pub fn holding_input() -> bool {
    gate_menu_input(startup_active(), PHASES_HOOKED.load(Ordering::Relaxed) && startup_input())
}

/// Whether the startup compile is under way (the hold of old, `HOLD`): its burst of workers, their
/// priority and the driver compiler's, the commit wait and the hitch line go by this, whatever
/// [`holding_input`] lets through (vodka b419376's `startup_active`, 2026-12-12).
pub(crate) fn startup_active() -> bool {
    HOLD.load(Ordering::Relaxed)
}

/// [`holding_input`] for a startup compile under way or not (`startup`) and the render phases' wait
/// placed and asked to let input through or not (`phase_wait`). vodka b419376's `gate_menu_input`
/// (2026-12-12).
fn gate_menu_input(startup: bool, phase_wait: bool) -> bool {
    startup && !phase_wait
}

/// `CMAC_STARTUP_INPUT`: on unless `0` or `off` (vodka has no switch for it; ours, so `0` keeps the
/// menu's hold as before), read once (2026-12-12).
fn startup_input() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_startup_input(std::env::var("CMAC_STARTUP_INPUT").ok().as_deref());
        tracing::info!(
            on,
            "pipelines: the menu's input during the startup compile where the render phases wait \
             (CMAC_STARTUP_INPUT; vodka 0.6.3)"
        );
        on
    })
}

/// [`startup_input`]'s value: on unless `0` or `off` (any case, spaces left out) (2026-12-12).
fn parse_startup_input(value: Option<&str>) -> bool {
    value.map(str::trim).is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

const HOLD_EMPTY: Duration = Duration::from_secs(3);

/// When the menu's hold ended ([`holding_input`]); unset until then. Set
/// once and never cleared: the title is held once a process.
static INPUT_GIVEN: OnceLock<Instant> = OnceLock::new();

/// Ends the menu's hold: opens the world-load window ([`note_hold_ended`]),
/// gives the title its input, and only then publishes the moment
/// ([`input_given_at`]), so whoever sees the moment also sees the hold over.
fn end_hold() {
    note_hold_ended();
    HOLD.store(false, Ordering::Relaxed);
    let _ = INPUT_GIVEN.set(Instant::now());
}

/// When the title got its input: the end of the menu's hold
/// ([`holding_input`]), however long the pipelines took. `None` while the
/// hold has not ended, or not begun; it begins at the title's first
/// creation of a pipeline. Once `Some`, [`holding_input`] reads `false`.
pub fn input_given_at() -> Option<Instant> {
    INPUT_GIVEN.get().copied()
}

// The "compile all" notice (2026-12-13, the user: (words left out)
// 
// 
//). With Always compile pipelines on, the launcher keeps the menu's input held
// for the whole startup compile (`CMAC_STARTUP_INPUT=0`, so [`holding_input`] holds while `HOLD` does).
// A press of start then (A or Menu on a pad, Cross or Options on a PlayStation one, Enter or Space) is
// told by `cmac-hle`'s input ([`start_pressed_while_held`]), and the top panel becomes the notice
// ([`notice_panel`]) for [`NOTICE_FOR`] after the last such press. The twin of the Mudskipper engine's
// (`mudskipper-gpu` `pipeline::make`): the same words, in the same order.

/// How long the notice stays after a press (2026-12-13).
const NOTICE_FOR: Duration = Duration::from_secs(8);
/// When start was last pressed while the input was held, milliseconds after [`NOTICE_EPOCH`] (0: never).
static NOTICE_PRESSED_MS: AtomicU64 = AtomicU64::new(0);
static NOTICE_EPOCH: OnceLock<Instant> = OnceLock::new();
/// The notice was said in the log (once a run).
static NOTICE_SAID: AtomicBool = AtomicBool::new(false);

/// Milliseconds after [`NOTICE_EPOCH`], from 1.
fn notice_now_ms() -> u64 {
    u64::try_from(NOTICE_EPOCH.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1
}

/// A press of start while the menu's input is held ([`holding_input`]): the notice shows (2026-12-13).
pub fn start_pressed_while_held() {
    if !holding_input() {
        return;
    }
    NOTICE_PRESSED_MS.store(notice_now_ms(), Ordering::Relaxed);
    if !NOTICE_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!("pipelines: start pressed while the menu waits for them (Always compile pipelines): the notice shows");
    }
}

/// Whether the notice shows now: the menu's input still held and start pressed in the last [`NOTICE_FOR`].
fn notice_shown() -> bool {
    notice_due(holding_input(), NOTICE_PRESSED_MS.load(Ordering::Relaxed), notice_now_ms())
}

/// [`notice_shown`] for the input held or not, the last press (0: none) and now, in milliseconds.
fn notice_due(held: bool, pressed_ms: u64, now_ms: u64) -> bool {
    held && pressed_ms != 0 && now_ms.saturating_sub(pressed_ms) < NOTICE_FOR.as_millis() as u64
}

/// The title's render phases are built ([`wait_until_all_made`] returned):
/// its creations from then are in play.
static PHASES_DONE: AtomicBool = AtomicBool::new(false);

// 2026-12-17. A run stopped at the menu cannot supply a zero-miss drive.
pub(crate) fn entered_world() -> bool {
    PHASES_DONE.load(Ordering::Acquire)
}

/// Whether the title stands in [`wait_until_all_made`] (its watchdog is
/// fed meanwhile, [`feeder`]).
static AT_PHASES: AtomicBool = AtomicBool::new(false);

/// Returns when no pipeline is queued or being made: called on the
/// title's thread where the title itself waits for all its pipeline jobs,
/// at the end of the routine that builds its render phases
/// (`frame_render_phases_create`).
/// That routine's constructors create the
/// title's second batch, some 23,500 pipelines, after the start is
/// pressed, and then wait with no limit for the console's compiles; here
/// a creation returns at once, so that wait is over at once and the world
/// started 23 s later with the batch still being made. In a run whose
/// list named the batch ([`listed`]) the queue is empty by then, and this
/// returns at once; in a first run the title stands on its loading screen
/// until the batch is made, the count at the top ([`progress`]).
pub fn wait_until_all_made() {
    let began = Instant::now();
    let waiting = WAITING.load(Ordering::Relaxed);
    feeder();
    AT_PHASES.store(true, Ordering::Relaxed);
    // The driver's compiler at normal while the phases are built, below
    // after (`CMAC_THROTTLE_NV_COMPILER=1`; vodka abd2817/9ac7af7, 2026-12-10).
    sync_driver_compiler_priority(true);
    // Not for the listed ones made in play (`CMAC_PLAY_COMPILE`, S2.3,
    // 2026-12-07): the title waits only for its own and those asked for.
    while WAITING.load(Ordering::Relaxed).saturating_sub(LISTED_LEFT.load(Ordering::Relaxed)) > 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    // 2026-12-22, the stutter at the start of play: the pipelines the memory
    // guard kept back are made here too, before the world shows ([`resume::fence`]):
    // at the first build only (a later one comes with the title in play), the
    // title's watchdog fed as above, and for `CMAC_KEPT_BACK_WAIT_S` at most
    // ([`kept_back_wait`]).
    if !PHASES_DONE.load(Ordering::Relaxed) {
        // The driver maps what it has not mapped of its shader cache now, not
        // in play (`crate::drivercache::warm_at_startup`; vodka v0.8.1 calls
        // its own at this place, `pipeline/make.rs:2182-2203`). Before the wait
        // below: the driver's walk of a cache file takes the free memory that
        // wait needs, and the trimmer gives it back after. Once a run, before
        // the world shows, never in play.
        crate::drivercache::warm_at_startup();
        // p16-s1: on an AMD card with CMAC_AMD_CLAMP_EARLY, the argument clamp is made on a
        // worker now, not on the first clamped list in play; off, nothing (one switch read).
        crate::amd_speed::draw_indirect::clamp_early::at_fence();
        // Ray Reconstruction's own pass, asked for when the title made its
        // upscaler's context, is waited for here: the first frame of the world
        // found it still being made (2026-12-22, `crate::rr`).
        crate::rr::prepare_before_world(GUIDES_WAIT);
        // More Better's own camera warp (`crate::framewarp::native`, 2026-12-22).
        crate::framewarp::native::prepare_before_world();
        let limit = kept_back_wait();
        let guard_paused_before = DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
        let fence = resume::fence(limit);
        tracing::info!(
            kept_back = fence.kept_back,
            made_before_the_fence = fence.made_before,
            waited_for = fence.waited_for,
            made_at_the_fence = fence.made,
            refused = fence.refused,
            left = fence.left,
            why = fence.why,
            waited_ms = fence.waited.as_millis() as u64,
            limit_s = limit.as_secs(),
            guard_paused_before,
            guard_paused = DRAWN_COMMIT_LOW.load(Ordering::Relaxed),
            free_physical_mib = ?avail_phys_bytes().map(|n| n >> 20),
            "pipelines kept back: the render phases' fence waited for the ones the memory guard kept back \
             (what is left is made at its first draw; CMAC_KEPT_BACK_WAIT_S)"
        );
        // Beer RR's passes and sibling pipelines, all of them or a stock run (`crate::rrraw::state`, 2026-12-22): one
        // load of a flag without it.
        crate::rrraw::state::close_preparation();
        // The inline siblings (`CMAC_INLINE_COMPUTE_V2`): none is begun from here on, and nothing is waited for.
        super::inline_v2::close_preparation();
        // The self-tuning's siblings (`CMAC_TUNE`): none is made from here on; the adopted become their slots.
        crate::tune::siblings::close_preparation();
        // The translations' census so far (AMD: the f16 narrowing, the mesh output sites; 2026-12-25).
        crate::blackbox::shader_census("the fence before the world");
    }
    AT_PHASES.store(false, Ordering::Relaxed);
    sync_driver_compiler_priority(false);
    // The driver's background work (`CMAC_D3D12_BG_MODE`), with every pipeline
    // of the start made and the world not shown yet: once a run (vodka v0.9.0
    // 15449c1 calls it at this place; 2026-12-22).
    // (At the merge of 2026-12-22 two ports of the same switch met here, two lines apart: the small safety
    // changes' `driverwork` and the engine fixes' `bgmode`, each setting the mode once. `driverwork` is the
    // one kept: it takes every word the other took and `off` besides, in either case.)
    crate::driverwork::before_the_world();
    PHASES_DONE.store(true, Ordering::Release);
    // Rev 6, 2026-12-15. Check real reuse by the end of the load, before play.
    super::host::states::report();
    // 2026-12-15. Check that the trial has real capacity before evaluating it.
    if crate::rev5::pso() {
        tracing::info!(slots = HINT_SLOTS.load(Ordering::Relaxed), "rev5: spare pipeline slots");
    }
    tracing::info!(
        listed_left_for_play = LISTED_LEFT.load(Ordering::Relaxed),
        queued_at_its_start = waiting,
        ms = began.elapsed().as_millis() as u64,
        "pipelines: the title's render phases are built, it was held until every queued pipeline was made"
    );
    if keep_world_load() {
        tracing::info!(
            world_load_kept = WORLD_LOAD_KEPT.load(Ordering::Relaxed),
            world_load_marked = WORLD_LOAD_MARKED.load(Ordering::Relaxed),
            "pipelines (CMAC_KEEP_WORLD_LOAD): the world's load is over"
        );
    }
}

/// The most the render phases' fence waits for the pass that makes Ray
/// Reconstruction's guides (`crate::rr::prepare_before_world`). It took a
/// tenth of a second in the owner's run; past this the title goes on.
const GUIDES_WAIT: Duration = Duration::from_secs(20);

/// The most the render phases' fence waits for the pipelines the memory guard
/// kept back, in seconds (2026-12-22). The basis: some 3,300 of them in the
/// owner's runs, each loaded from its blob. Loaded so by the eight workers the
/// launcher's pass took 4,118 in 4.6 s (1.1 ms each) and the world's first frame
/// 336 in about a second (3 ms each, one thread), so the making is 4 to 10 s
/// with the memory there. The rest of the minute is for the memory itself: the
/// fence may come while the guard is still paused, and in those runs the pause
/// lasted 16 to 30 s from its start with the trimmer at the pace it had. Past
/// it the title goes on as before this change, so a start cannot hang on it.
const KEPT_BACK_WAIT_S: u64 = 60;

/// `CMAC_KEPT_BACK_WAIT_S`: seconds the fence waits at most
/// ([`KEPT_BACK_WAIT_S`] unset or unreadable; `0`: no wait, as before
/// 2026-12-22; ten minutes at most). Read once.
fn kept_back_wait() -> Duration {
    static WAIT: OnceLock<Duration> = OnceLock::new();
    *WAIT.get_or_init(|| kept_back_wait_for(std::env::var("CMAC_KEPT_BACK_WAIT_S").ok().as_deref()))
}

/// [`kept_back_wait`] for a value.
fn kept_back_wait_for(value: Option<&str>) -> Duration {
    Duration::from_secs(value.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(KEPT_BACK_WAIT_S).min(600))
}

#[cfg(test)]
#[test]
fn the_fences_wait_for_the_kept_back_ones_is_a_minute_unless_set() {
    assert_eq!(kept_back_wait_for(None), Duration::from_secs(60));
    assert_eq!(kept_back_wait_for(Some(" 20 ")), Duration::from_secs(20));
    assert_eq!(kept_back_wait_for(Some("0")), Duration::ZERO, "off: the title goes on at once, as before");
    assert_eq!(kept_back_wait_for(Some("soon")), Duration::from_secs(60));
    assert_eq!(kept_back_wait_for(Some("86400")), Duration::from_secs(600), "never a start that hangs");
}

/// Pipelines made of those ever queued (by workers and by title threads).
static FINISHED: AtomicU64 = AtomicU64::new(0);

/// One left the queue made.
fn finished() {
    FINISHED.fetch_add(1, Ordering::Relaxed);
    // 2026-12-15: all completed workers have submitted their cache writes.
    if WAITING.fetch_sub(1, Ordering::AcqRel) == 1 {
        say_drained();
    }
}

/// Whether a startup is warming from the blobs on disk or rebuilding them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WarmKind {
    /// At least a quarter of all completed pipelines were created from their
    /// blobs (or none had to be made: everything asked for was loaded).
    WarmReuse,
    /// Nothing was made and nothing was loaded: every listed pipeline's entry
    /// was already on disk and the manifest passed it over undescribed. A
    /// fully warm start, though `loaded` is 0.
    ManifestSkip,
    /// Almost nothing was loaded from a blob for this build, driver or shader
    /// set: the pipelines are being made again, as after a one-time
    /// invalidation.
    ColdRebuild,
}

impl WarmKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::WarmReuse => "warm reuse",
            Self::ManifestSkip => "manifest skip",
            Self::ColdRebuild => "cold rebuild",
        }
    }
}

/// Classifies a start by `loaded` successful creations from blobs, `skipped`
/// entries the manifest passed over because their file was already on disk,
/// and `compiled` made without one. A cold rebuild makes nearly everything
/// without a blob, as after a one-time blob-identity change; a warm start
/// loads at least a quarter of all completed pipelines (`loaded + compiled`)
/// from blobs, so `3 * loaded >= compiled`. Making nothing is warm too: a
/// listed start whose entries were all on disk compiles nothing, and no load
/// is needed when nothing is drawn or prefetched.
fn warm_kind(loaded: u64, skipped: u64, compiled: u64) -> WarmKind {
    if compiled == 0 {
        return if loaded > 0 {
            WarmKind::WarmReuse
        } else if skipped > 0 {
            WarmKind::ManifestSkip
        } else {
            WarmKind::ColdRebuild
        };
    }
    if loaded > 0 && loaded.saturating_mul(3) >= compiled {
        WarmKind::WarmReuse
    } else {
        WarmKind::ColdRebuild
    }
}

/// The fields and message of the warm-start INFO line. `loaded` is successful
/// `create(Some(&blob))` calls; `skipped` is entries found on disk and passed
/// over without being created, which is not a reuse of the blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WarmReport {
    loaded: u64,
    skipped: u64,
    compiled: u64,
    kind: WarmKind,
}

impl WarmReport {
    fn new(loaded: u64, skipped: u64, compiled: u64) -> Self {
        Self {
            loaded,
            skipped,
            compiled,
            kind: warm_kind(loaded, skipped, compiled),
        }
    }

    /// `pipelines: warm start reusing N blobs, K made without (...); S
    /// already on disk and skipped`.
    fn message(self) -> String {
        format!(
            "pipelines: warm start reusing {} blobs, {} made without ({}); {} already on disk and skipped",
            self.loaded,
            self.compiled,
            self.kind.as_str(),
            self.skipped
        )
    }
}

/// Whether the progress thread may publish the warm-start line. The listed
/// scan runs in the background while the first created pipelines can already
/// be made, so wait for it before classifying the whole start; after that,
/// say it at the first drain or at most every 30 s while a long rebuild runs.
fn should_say_warm_start(
    hold: bool,
    made: u64,
    listed: bool,
    due: bool,
    drained: bool,
    said: bool,
) -> bool {
    hold && made > 0 && listed && (due || (drained && !said))
}

/// Starts the thread that shows the queue's progress across the top of
/// the picture while pipelines are being made, a bar and "made / of" for
/// the batch since the queue was last empty (while the title is held, and
/// later for a batch of [`SHOWN_FROM`] or more), and that ends the hold.
fn progress() {
    /// A batch smaller than this after the hold is not shown: a handful
    /// made in play would flash the bar.
    const SHOWN_FROM: u64 = 10;
    /// How often the warm-start line may repeat while a long rebuild runs.
    const WARM_EVERY: Duration = Duration::from_secs(30);
    let spawned = std::thread::Builder::new().name("cmac-pipelines-progress".into()).spawn(|| {
        // The listing worker can already have finished work when this thread starts.
        let mut batch_from = 0;
        let mut previous = CacheCounts::default();
        let mut empty_since: Option<Instant> = None;
        // The count, and the line of the compile in play where there is one
        // (`CMAC_PLAY_COMPILE`, S2.3, 2026-12-07). (2026-12-11, round 5 upstream
        // sync: with LarpCity #6016's cache counts in place of the loading flag.)
        // (With whether the "compile all" notice shows, 2026-12-13.)
        let mut shown: Option<(u64, u64, CacheCounts, Option<String>, bool)> = None;
        // (2026-12-11, round 3 upstream sync: upstream #2993, KelboLive,
        // 77482fb1, the warm-start line's clock.)
        let started = Instant::now();
        let mut warm_at: Option<Instant> = None;
        let mut last_commit_sample = Instant::now();
        let mut commit_warning_active = false;
        // 2026-12-17. A hidden first start needs the same launcher progress
        // stream as headless recipe replay. Silence duplicate counts.
        let discovery = std::env::var("CMAC_PRELOAD_STAGE").as_deref() == Ok("discovery");
        let mut last_progress = (0, 0);
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let paused = DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
            if commit_sample_wanted(keep_graphics_pipelines(), keep_drawn_pipelines_enabled(), paused)
                && last_commit_sample.elapsed() >= commit_sample_interval(before_world())
            {
                last_commit_sample = Instant::now();
                let _one = GUARD_REFRESH.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(commit) = SystemCommit::sample() {
                    if keep_graphics_pipelines() {
                        let low = commit.headroom() < LOW_COMMIT_HEADROOM_BYTES;
                        if low && !commit_warning_active {
                            commit.report(LOW_COMMIT_HEADROOM_BYTES, "running");
                        }
                        commit_warning_active = low;
                    }
                    // Every sample, not only a low one: a pause ends once
                    // the headroom is back (#2446). A paused guard is
                    // looked at whatever the settings: a quad mask variant's
                    // worker pauses it with drawn-pipeline retention off.
                    if keep_drawn_pipelines_enabled() || DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
                        apply_drawn_commit_guard(&commit, avail_phys_bytes());
                    }
                }
            }
            let waiting = WAITING.load(Ordering::Relaxed);
            let finished = FINISHED.load(Ordering::Relaxed);
            let made = finished.saturating_sub(batch_from);
            let of = made + waiting;
            let totals = CacheCounts::read();
            if discovery && last_progress != (made, of) {
                last_progress = (made, of);
                preparation_progress(made, of);
            }
            let counts = totals.since(previous);
            let hold = HOLD.load(Ordering::Relaxed);
            // Say once whether this start is reusing the blobs on disk, so a
            // long queue from a one-time rebuild is not mistaken for a hang:
            // at the first drain, or every 30 s while a long rebuild runs,
            // but only once the whole listed queue has been published.
            let drained = waiting == 0 && made > 0;
            let due = warm_at.map_or(
                started.elapsed() >= WARM_EVERY,
                |at| at.elapsed() >= WARM_EVERY,
            );
            let listed = LISTED_QUEUED.load(Ordering::Relaxed);
            if should_say_warm_start(hold, made, listed, due, drained, warm_at.is_some()) {
                warm_at = Some(Instant::now());
                let report = WarmReport::new(
                    super::blobs::LOADED.load(Ordering::Relaxed),
                    super::blobs::PASSED_OVER.load(Ordering::Relaxed),
                    super::blobs::MADE.load(Ordering::Relaxed),
                );
                tracing::info!(
                    loaded_from_blob = report.loaded,
                    already_on_disk_skipped = report.skipped,
                    made_without_blob = report.compiled,
                    warm = report.kind.as_str(),
                    "{}",
                    report.message()
                );
            }
            if waiting == 0 {
                let since = *empty_since.get_or_insert_with(Instant::now);
                if hold && LISTED_QUEUED.load(Ordering::Acquire) && since.elapsed() >= HOLD_EMPTY {
                    // (2026-12-11, round 3 upstream sync: upstream #2702,
                    // arthurbcanfild, 6f1211db, ends the hold in `end_hold`,
                    // which also stamps the moment the title got its input.)
                    end_hold();
                    // The driver's compiler below normal from now on
                    // (`CMAC_THROTTLE_NV_COMPILER=1`; vodka abd2817, 2026-12-10).
                    sync_driver_compiler_priority(false);
                    let (shader_cache_hits, shader_cache_misses) = crate::lmb081::counts();
                    // The `_s` times are thread-seconds summed over every
                    // thread since the start, as in the "host pipelines: all
                    // made" line: they run past the wall time with workers
                    // side by side.
                    let secs = |ns: &AtomicU64| ns.load(Ordering::Relaxed) as f64 / 1e9;
                    tracing::info!(
                        made,
                        resident_graphics = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
                        loaded_with_blob = super::blobs::LOADED.load(Ordering::Relaxed),
                        skipped_with_blob = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
                        created_without_blob = super::blobs::MADE.load(Ordering::Relaxed),
                        // (CMAC_WARM_SKIP_RT, S2.5, 2026-12-07.)
                        tracing_rays_left_out = RT_LEFT_OUT.load(Ordering::Relaxed),
                        manifest_skipped = super::manifest::SKIPPED.load(Ordering::Relaxed),
                        translating_s = format_args!("{:.1}", secs(&super::TRANSLATION_NS[0])),
                        waiting_for_translations_s = format_args!("{:.1}", secs(&super::TRANSLATION_NS[1])),
                        workers_making_s = format_args!("{:.1}", secs(&WORKER_NS[1])),
                        pipeline_queue_peak = HOLD_PEAK.load(Ordering::Relaxed),
                        blob_writer_queue_peak = super::blobs::queue_peak(),
                        shader_cache_hits,
                        shader_cache_misses,
                        worker_priority_boosts = BOOSTS.load(Ordering::Relaxed),
                        "pipelines: every queued one is made, the title gets its input"
                    );
                    if quad_prewarm() {
                        tracing::info!(
                            quad_variants_at_creation = QUAD_AT_CREATION.load(Ordering::Relaxed),
                            "pipelines (CMAC_QUAD_PREWARM): quad mask variants queued with their pipeline's creation"
                        );
                    }
                    if preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref()) {
                        preload_done(made);
                    }
                    // From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) 179d80e,
                    // from Praisser 03ad2d8 (2026-12-10): the
                    // start's pipelines are made, so the translations' host
                    // code is let go; a pipeline made later reads its stages'
                    // back from the shader cache (`CMAC_SHED_DXIL=1`; off unless
                    // set, see `super::shed_dxil`).
                    super::shed_dxil();
                }
                if !HOLD.load(Ordering::Relaxed) {
                    batch_from = finished;
                    previous = totals;
                    if shown.take().is_some() {
                        crate::overlay::hide_top();
                    }
                    continue;
                }
            } else {
                empty_since = None;
            }
            let line = (!hold && super::play_compile::on()).then(|| super::play_compile::text(made, of));
            // The "compile all" notice after a press of start while held (2026-12-13, [`notice_shown`]):
            // shown whatever `CMAC_HIDE_PIPELINE_BANNER` says, as it answers the player's press.
            let notice = notice_shown();
            let now = (made, of, counts, line, notice);
            // 2026-12-11: `CMAC_HIDE_PIPELINE_BANNER=1` keeps the banner off the screen; the hold at the menu
            // and the making go on as before (vodka 8c65543, its issue #223). Off by default.
            let banner = notice || (!hide_pipeline_banner() && (hold || of >= SHOWN_FROM));
            if banner && shown.as_ref() != Some(&now) {
                crate::overlay::show_at_top(match &now.3 {
                    _ if notice => notice_panel(made, of),
                    Some(line) => play_panel(line, made, of),
                    None => progress_panel(made, of, counts),
                });
                shown = Some(now);
            } else if !banner && shown.as_ref().is_some_and(|s| s.4) {
                // The notice's time is up with the banner hidden: nothing else takes its place (2026-12-13).
                crate::overlay::hide_top();
                shown = None;
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread for their progress, the title is not held at its menu");
        end_hold();
    }
}

/// `CMAC_HIDE_PIPELINE_BANNER` (`1`, `on`, `true` or `yes`; off by default): the pipelines' progress banner at
/// the top of the screen is not shown, while the hold at the menu and the making in the background go on. From
/// vodka (skuza-oss/vodka, GPL-3.0-or-later) 8c65543, its issue #223; ported 2026-12-11. A look only, so the
/// same on every card.
fn hide_pipeline_banner() -> bool {
    static HIDE: OnceLock<bool> = OnceLock::new();
    *HIDE.get_or_init(|| {
        let hide = std::env::var("CMAC_HIDE_PIPELINE_BANNER")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"));
        if hide {
            tracing::info!("pipelines: the progress banner is hidden (CMAC_HIDE_PIPELINE_BANNER)");
        }
        hide
    })
}

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #6016 (c2f2cc12, by vanya890, with christopear
// and RedactedMule), taken 2026-12-11 (round 5 upstream sync): the banner says how many of the
// batch's pipelines were loaded from a cached blob, skipped (a graphics entry already on disk) and
// made new, in place of one "compiling" or "loading" title, so a warm start's long count is not
// taken for a rebuild. Only the in-game banner: the launcher's `PROGRESS preload` lines
// (`apps/cmac` `run.rs`) are unchanged.
// These are cache operations, sampled independently of queue completion.
// A warm graphics entry can be skipped without loading or creating a PSO.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CacheCounts {
    loaded: u64,
    skipped: u64,
    new: u64,
}

impl CacheCounts {
    fn read() -> Self {
        Self {
            loaded: super::blobs::LOADED.load(Ordering::Relaxed),
            skipped: super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            new: super::blobs::MADE.load(Ordering::Relaxed),
        }
    }

    fn since(self, previous: Self) -> Self {
        Self {
            loaded: self.loaded.saturating_sub(previous.loaded),
            skipped: self.skipped.saturating_sub(previous.skipped),
            new: self.new.saturating_sub(previous.new),
        }
    }
}

/// The progress panel: the count, and a bar under it, the panel widened
/// for a title longer than the English one ([`crate::overlay::Panel::fit`]).
/// (2026-12-11: with LarpCity #6016's line of cache counts under the title,
/// in this tree's Mudskipper look.)
fn progress_panel(made: u64, of: u64, counts: CacheCounts) -> crate::overlay::Panel {
    use crate::overlay::{Band, Panel, Row, Span, Tone};
    use cmac_core::i18n::{display_width, text};
    let title = text("overlay.preparing_pipelines");
    let count = format!("{made} / {of}");
    let detail = format!(
        "{} {}  {} {}  {} {}",
        text("overlay.pipelines_loaded"), counts.loaded,
        text("overlay.pipelines_skipped"), counts.skipped,
        text("overlay.pipelines_new"), counts.new,
    );
    let count_w = display_width(&count) as u16;
    // As wide as the longest row: the name and the count on the title band
    // (10 columns, two between), the title, the counts (LarpCity #6016).
    let columns = 40
        .max(display_width(&detail) as u16)
        .max(display_width(title) as u16)
        .max(10 + 2 + count_w);
    // (Tidied for the code checker, 2026-12-07: same behaviour.)
    let filled = (made * u64::from(u16::MAX)).checked_div(of).map_or(u16::MAX, |f| f as u16);
    // Mudskipper's look (2026-12-08, the user: (words left out)
    // 
    //): the name in rose on a title band, the count
    // beside it, then what is done, the cache counts and a rose bar ([`MUD_BAR`]).
    Panel {
        columns,
        rows: vec![
            Row {
                band: Band::Title,
                spans: vec![
                    Span { column: 0, text: "MUDSKIPPER".into(), tone: Tone::Value },
                    Span { column: columns.saturating_sub(count_w), text: count, tone: Tone::Heading },
                ],
            },
            Row { band: Band::Plain, spans: vec![Span { column: 0, text: title.into(), tone: Tone::Text }] },
            Row { band: Band::Plain, spans: vec![Span { column: 0, text: detail, tone: Tone::Text }] },
            Row { band: Band::Meter { parts: vec![(filled, MUD_BAR)], mark: None, thick: 4 }, spans: Vec::new() },
        ],
    }
    .fit(columns)
}

/// The compile bars' colour: Mudskipper's rose (its launcher's and HUD's),
/// in place of cmac's blue. 2026-12-08.
const MUD_BAR: [u8; 3] = [255, 112, 166];

/// The panel of the compile in play (`CMAC_PLAY_COMPILE`): `line`
/// ([`super::play_compile::text`]) as wide as it needs, and the bar under
/// it. Added 2026-12-07, the master plan's S2.3, as Mudskipper's top line.
fn play_panel(line: &str, made: u64, of: u64) -> crate::overlay::Panel {
    use crate::overlay::{Band, Panel, Row, Span, Tone};
    // (Room for the name before it, 2026-12-08.)
    let columns = (cmac_core::i18n::display_width(line) as u16 + 12).max(40);
    let filled = made.saturating_mul(u64::from(u16::MAX)).checked_div(of).map_or(u16::MAX, |f| f.min(u64::from(u16::MAX)) as u16);
    Panel {
        columns,
        // (Mudskipper's look, 2026-12-08: its name in rose before the line,
        // and the rose bar, [`MUD_BAR`].)
        rows: vec![
            Row {
                band: Band::Plain,
                spans: vec![
                    Span { column: 0, text: "MUDSKIPPER".into(), tone: Tone::Value },
                    Span { column: 12, text: line.to_owned(), tone: Tone::Text },
                ],
            },
            Row { band: Band::Meter { parts: vec![(filled, MUD_BAR)], mark: None, thick: 4 }, spans: Vec::new() },
        ],
    }
}

/// The "compile all" notice's columns of text (2026-12-13).
const NOTICE_COLUMNS: u16 = 56;

/// The "compile all" notice (2026-12-13, [`notice_shown`]): in the progress panel's Mudskipper look, the
/// name in rose and the count on the title band, what is on ("Compile all is on"), why the game waits,
/// what to do once it is done, and the rose bar. The Mudskipper engine's says the same in the same order
/// (`mudskipper-gpu` `overlay::ui::compile_all_notice`).
fn notice_panel(made: u64, of: u64) -> crate::overlay::Panel {
    use crate::overlay::{Band, Panel, Row, Span, Tone};
    use cmac_core::i18n::{display_width, text};
    let count = format!("{} / {}", super::play_compile::thousands(made), super::play_compile::thousands(of));
    let count_w = display_width(&count) as u16;
    let columns = NOTICE_COLUMNS.max(10 + 2 + count_w);
    let plain = |line: String, tone: Tone| Row { band: Band::Plain, spans: vec![Span { column: 0, text: line, tone }] };
    let mut rows = vec![
        Row {
            band: Band::Title,
            spans: vec![
                Span { column: 0, text: "MUDSKIPPER".into(), tone: Tone::Value },
                Span { column: columns.saturating_sub(count_w), text: count, tone: Tone::Heading },
            ],
        },
        plain(text("overlay.compile_all_title").to_owned(), Tone::Heading),
    ];
    rows.extend(wrap_columns(text("overlay.compile_all_text"), columns).into_iter().map(|l| plain(l, Tone::Text)));
    rows.extend(wrap_columns(text("overlay.compile_all_then"), columns).into_iter().map(|l| plain(l, Tone::Dim)));
    let filled = made.saturating_mul(u64::from(u16::MAX)).checked_div(of).map_or(u16::MAX, |f| f.min(u64::from(u16::MAX)) as u16);
    rows.push(Row { band: Band::Meter { parts: vec![(filled, MUD_BAR)], mark: None, thick: 4 }, spans: Vec::new() });
    Panel { columns, rows }.fit(columns)
}

/// `text` in lines of at most `columns` columns, broken at spaces; a word wider than a line (text
/// written without spaces) is broken between its characters (2026-12-13, [`notice_panel`]).
fn wrap_columns(text: &str, columns: u16) -> Vec<String> {
    use cmac_core::i18n::display_width;
    let width = usize::from(columns.max(8));
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let joined = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if display_width(&joined) <= width {
            line = joined;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        for c in word.chars() {
            let mut next = line.clone();
            next.push(c);
            if display_width(&next) > width && !line.is_empty() {
                lines.push(std::mem::replace(&mut line, c.to_string()));
            } else {
                line = next;
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// Title pipelines created (with shaders): graphics and mesh, compute.
static CREATED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The frame a wait budget belongs to (none before the first wait) and what
/// was waited of it, or is taken by a thread waiting now.
type FrameSpent = (Option<u64>, Duration);

/// Waits for `p` while frame `frame` has budget left ([`WAIT_BUDGET`]).
///
/// The frame's budget is one for all threads together: a thread that
/// waits takes what is left of it and gives back what it did not use.
/// Counted only when a wait had ended, the budget was one per thread: each
/// of the title's five recording threads began its first wait of a frame
/// with nothing counted yet and waited the whole half second, 2.5 s of
/// waiting in every frame in which pipelines were being made (several runs:
/// "2504 ms waiting for pipelines" in each such frame).
///
/// The budget is the newest frame's: a thread still recording an older
/// frame when a newer one has begun gets nothing. Reset for it, the count
/// went back to that older frame, the next thread on the newer frame reset
/// it again, and each of them waited a whole budget (#4270).
fn run_with_frame_budget(
    spent_lock: &Mutex<FrameSpent>,
    budget: Duration,
    frame: u64,
    f: impl FnOnce(Duration),
) {
    let left = {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        match spent.0 {
            Some(newest) if frame < newest => Duration::ZERO,
            Some(newest) if frame == newest => {
                let left = budget.saturating_sub(spent.1);
                spent.1 += left;
                left
            }
            // No frame yet, or a newer one: its budget begins, taken whole.
            _ => {
                *spent = (Some(frame), budget);
                budget
            }
        }
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    f(left);
    let whole = started.elapsed();
    BLOCKED_US.fetch_add(whole.as_micros() as u64, Ordering::Relaxed);
    let waited = whole.min(left);
    {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == Some(frame) {
            spent.1 = spent.1.saturating_sub(left - waited);
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(crate::copystat::C::PipelineWaitUs, whole.as_micros() as u64);
}

fn wait(p: &Pending, frame: u64) {
    let _zone = cmac_tracy::zone!("pipeline: wait in the frame's budget");
    // The frame the budget belongs to, and what was waited of it (or is
    // taken by a thread waiting now).
    static SPENT: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
    run_with_frame_budget(&SPENT, WAIT_BUDGET, frame, |left| {
        // (A graphics pipeline takes a driver well under the budget mostly;
        // one made here can take longer, and the frame's budget is spent then.)
        // Rev 5, 2026-12-15. No timed event when the wait budget ran out.
        let started = crate::rev5::trace().then(Instant::now);
        let here = !p.computes() && makes_here_now() && claim(p);
        if here {
            make_here(p);
        } else {
            until_made(p, left);
        }
        if let Some(started) = started {
            super::first_use::blocked(p.key, here, started.elapsed());
        }
    });
}

/// Waits up to `budget` per title frame (shared across all threads) for a
/// worker to finish `p`, never calling `make_here()` on the title thread.
fn wait_budgeted(p: &Pending, frame: u64, budget: Duration) {
    let _zone = cmac_tracy::zone!("pipeline: budgeted worker wait");
    static SPENT: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
    run_with_frame_budget(&SPENT, budget, frame, |left| {
        // Rev 5, 2026-12-15. A budgeted wait never creates inline.
        let started = crate::rev5::trace().then(Instant::now);
        until_made(p, left);
        if let Some(started) = started {
            super::first_use::blocked(p.key, false, started.elapsed());
        }
    });
}

/// Where a pipeline stands with the makers.
const NOT_QUEUED: u8 = 0;
/// Listed, or created by the title, and asked for by nothing yet.
const QUEUED: u8 = 1;
/// A draw or dispatch asks for it now ([`ready`]): ahead of the queued.
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;

/// How far into the graphics lane [`Queue::pop`] looks for a pipeline
/// whose new shaders no other worker is compiling: a material's variants
/// run to more than 64 in the world's load (a model of the queue over its
/// 22,882 pipelines left 441 such starts at 64, 4 at 256).
const GRAPHICS_SCAN: usize = 256;

struct Queue {
    /// Compute pipelines, made ahead of the graphics variants: the slowest
    /// to make start with every worker free, not as the last few. (Each
    /// lane in the order queued: largest shaders first took a quarter
    /// longer, 2,164 s against 1,731 s for the whole set made anew.)
    compute_queued: VecDeque<Arc<Pending>>,
    queued: VecDeque<Arc<Pending>>,
    requested: VecDeque<Arc<Pending>>,
    /// Those of earlier runs, made in play at the pace of
    /// `super::play_compile` (`CMAC_PLAY_COMPILE=1`; empty otherwise), after
    /// the others. Added 2026-12-07, the master plan's S2.3.
    listed: VecDeque<Arc<Pending>>,
    /// Every shader a popped pipeline had ([`Pending::stage_keys`]): the
    /// first pipeline with one has the driver compile it.
    started: BTreeSet<usize>,
    /// Of those, the ones the first pipeline is still being made with, and
    /// by which worker: until that worker pops again ([`Queue::done`]).
    compiling: Vec<(usize, usize)>,
    /// Queued graphics pipelines the memory guard stands over, set aside while
    /// it is paused for want of free memory ([`Queue::hold`], 2026-12-22):
    /// still `QUEUED`, so a draw that asks moves one among those asked for as
    /// it would any other.
    held: VecDeque<Arc<Pending>>,
    /// When the wait for the held ones ends, once it has begun
    /// ([`Queue::hold`]; vodka v0.8.1's `preload_deadline`): never begun twice.
    hold_until: Option<Instant>,
}

/// How long the workers wait for the memory's return once only the pipelines
/// set aside are left ([`Queue::hold`]): vodka v0.8.1's 2.5 s ("two 1 s samples
/// on the cache worker plus a short allowance for the first mapped pages").
const DRAWN_HOLD: Duration = Duration::from_millis(2500);

/// What the workers do about the queued pipelines the guard stands over
/// ([`Queue::hold`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    /// Nothing: they are taken like the rest, those set aside first.
    Off,
    /// They are set aside and stay queued; the others are made meanwhile.
    Aside,
    /// Only they are left: the workers wait this long and look again.
    Wait(Duration),
}

impl Queue {
    const fn new() -> Self {
        Self {
            compute_queued: VecDeque::new(),
            queued: VecDeque::new(),
            requested: VecDeque::new(),
            listed: VecDeque::new(),
            started: BTreeSet::new(),
            compiling: Vec::new(),
            held: VecDeque::new(),
            hold_until: None,
        }
    }

    /// What to do about the queued pipelines the guard stands over, at `now`,
    /// the guard paused for want of free memory alone or not (`paused_for_ram`,
    /// [`DRAWN_LOW_FOR_RAM`], asked only in the start pass and at the fence
    /// with the driver cache's trimmer running).
    ///
    /// From vodka v0.8.1 (skuza-oss/vodka, GPL-3.0-or-later,
    /// `crates/larp-gpu/src/pipeline/make.rs` `preload_delay`, lines 2804-2847,
    /// used in its `next`, 3177-3188), ported 2026-12-22: "A transient DXCache
    /// mapping can consume the entire preload lane in skipped blob hits before a
    /// trim frees RAM. Leave unrequested work in QUEUED so it can still be
    /// promoted. Never delay a draw or a compute job, or wait for commit
    /// pressure to be relieved by a trim." Its drawn preloads have a lane of
    /// their own, so it stops every worker for its 2.5 s the moment the memory
    /// is short. Here they stand in one queue with some 80,000 others, and the
    /// driver's view takes longer to take out than that (53 to 68 s in the
    /// owner's runs, at the pace it had): so while the guard is paused they are
    /// set aside and the others made ([`Hold::Aside`]), and only once nothing
    /// else is left do the workers wait, its 2.5 s, once a run ("an expired
    /// deadline stays expired"). The guard resumed, or the wait over, they are
    /// taken like the rest: kept, or passed over as before this change and made
    /// later ([`resume`]).
    fn hold(&mut self, now: Instant, paused_for_ram: bool) -> Hold {
        if !paused_for_ram || self.hold_until.is_some_and(|end| now >= end) {
            return Hold::Off;
        }
        // Match pop's treatment of asked-for and title-claimed entries (vodka's
        // words): a stale entry neither starts the wait nor puts it off.
        while self.requested.front().is_some_and(|p| p.queue_state.load(Ordering::Relaxed) != REQUESTED) {
            self.requested.pop_front();
        }
        for lane in [&mut self.compute_queued, &mut self.queued] {
            while lane.front().is_some_and(|p| p.queue_state.load(Ordering::Relaxed) != QUEUED) {
                lane.pop_front();
            }
        }
        if !self.requested.is_empty() || !self.compute_queued.is_empty() || !self.queued.is_empty() {
            return Hold::Aside;
        }
        self.held.retain(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED);
        if self.held.is_empty() {
            return Hold::Off;
        }
        let held = self.held.len();
        let end = *self.hold_until.get_or_insert_with(|| {
            tracing::info!(
                held,
                wait_ms = DRAWN_HOLD.as_millis() as u64,
                "pipelines: the ones the memory guard stands over stay queued while the driver's cache is taken out \
                 of the working set (vodka's `preload_delay`; once a run)"
            );
            now + DRAWN_HOLD
        });
        Hold::Wait(end.saturating_duration_since(now).min(Duration::from_millis(100)))
    }

    /// [`Queue::pop`] under [`Hold::Aside`]: a queued graphics pipeline `aside`
    /// names is set aside ([`Queue::held`]) and the next one taken; none of
    /// those set aside is taken. One asked for, a compute pipeline and the
    /// paced list go as in [`Queue::pop`].
    fn pop_aside(&mut self, worker: usize, listed_now: bool, aside: impl Fn(&Pending) -> bool) -> Option<Arc<Pending>> {
        self.pop_with(worker, listed_now, Some(&aside))
    }

    /// Worker `worker` made what it popped last (or leaves).
    fn done(&mut self, worker: usize) {
        self.compiling.retain(|&(w, _)| w != worker);
    }

    /// Queues a pipeline (on the paced list when `listed`), or puts a
    /// queued one among those asked for. Returns whether it is new to the
    /// queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8, listed: bool) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        if prev >= priority {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if listed {
            // (S2.3, 2026-12-07.)
            p.listed.store(true, Ordering::Relaxed);
            LISTED_LEFT.fetch_add(1, Ordering::Relaxed);
            self.listed.push_back(p.clone());
        } else if p.computes() {
            self.compute_queued.push_back(p.clone());
        } else {
            self.queued.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    /// The next pipeline for worker `worker` to make, marked as being made
    /// by it ([`Pending::maker`]) under the queue's lock; one of the paced
    /// list only where `listed_now` (`super::play_compile::may_take`,
    /// 2026-12-07, kept in the R5-3 merge and in the one of 2026-12-09).
    fn pop(&mut self, worker: usize, listed_now: bool) -> Option<Arc<Pending>> {
        self.pop_with(worker, listed_now, None)
    }

    /// [`Queue::pop`], or [`Queue::pop_aside`] with `aside`.
    fn pop_with(&mut self, worker: usize, listed_now: bool, aside: Option<&dyn Fn(&Pending) -> bool>) -> Option<Arc<Pending>> {
        self.done(worker);
        // A requested entry can have been claimed by a title thread ([`claim`]).
        let requested = std::iter::from_fn(|| self.requested.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == REQUESTED);
        // A queued entry can have been asked for since, and claimed.
        let (p, from_list) = match requested
            .or_else(|| {
                std::iter::from_fn(|| self.compute_queued.pop_front())
                    .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED)
            })
            // Those a hold set aside, first again once it is over (2026-12-22).
            .or_else(|| match aside {
                Some(_) => None,
                None => std::iter::from_fn(|| self.held.pop_front())
                    .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED),
            })
            // The graphics pipeline whose shaders no other worker is
            // compiling first (cmac's `pop_graphics`, #4434, merged
            // 2026-12-09); the paced list after all of them, as before.
            .or_else(|| loop {
                let p = self.pop_graphics()?;
                if aside.is_some_and(|aside| aside(&p)) {
                    self.held.push_back(p);
                } else {
                    break Some(p);
                }
            }) {
            Some(p) => (p, false),
            None if listed_now => {
                let p = std::iter::from_fn(|| self.listed.pop_front())
                    .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED)?;
                (p, true)
            }
            None => return None,
        };
        Some(self.mark_taken(worker, p, from_list))
    }

    /// The next pipeline a draw or dispatch asks for, for worker `worker`,
    /// marked as [`Queue::pop`] marks it; none of the queued or listed ones.
    /// For the workers past the in-world cap ([`in_world_take`]). From vodka
    /// (skuza-oss/vodka, GPL-3.0-or-later) `pop_requested`, after MiniXS
    /// #501 (2026-12-11, round 5, the vodka speed gap).
    fn pop_requested(&mut self, worker: usize) -> Option<Arc<Pending>> {
        self.done(worker);
        let p = std::iter::from_fn(|| self.requested.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == REQUESTED)?;
        Some(self.mark_taken(worker, p, false))
    }

    /// `p`, popped by worker `worker`, marked as being made by it (its new
    /// shaders as being compiled, its paced-list count). [`Queue::pop`]'s
    /// own tail, shared with [`Queue::pop_requested`] since 2026-12-11.
    fn mark_taken(&mut self, worker: usize, p: Arc<Pending>, from_list: bool) -> Arc<Pending> {
        for key in p.stage_keys() {
            if self.started.insert(key) {
                self.compiling.push((worker, key));
            }
        }
        p.queue_state.store(MAKING, Ordering::Relaxed);
        // Taken from the paced list, it counts against the pace until made
        // ([`listed_made`]); one asked for or the title's is no longer the
        // pace's ([`unlist`]).
        if from_list && p.listed.swap(false, Ordering::Relaxed) {
            p.in_play.store(true, Ordering::Relaxed);
            super::play_compile::taken();
        } else {
            unlist(&p);
        }
        p.maker.store(worker_id(worker), Ordering::Release);
        p
    }

    /// The first queued graphics pipeline none of whose shaders another
    /// worker is compiling for the first time, within [`GRAPHICS_SCAN`] of
    /// the front; else the front one. The host driver compiles each new
    /// shader at the pipeline it first comes with and reuses it whatever
    /// the partner or state (NVIDIA, cold cache: 5.0 s for a pipeline with
    /// a new mesh and pixel shader, 37 ms with both compiled), and the title
    /// creates a material's variants one after another. Taken in order, 12
    /// workers started 5,943 of the world load's 22,882 pipelines while one
    /// of their shaders was being compiled elsewhere, and the driver compiled
    /// it again: 8,354 s of process time; 7 such starts and 7,164 s (-14 %)
    /// with this (2,000 of them: 1,151-1,177 s against 856-907 s).
    /// Only the order changes, never what is made.
    fn pop_graphics(&mut self) -> Option<Arc<Pending>> {
        // A queued entry can have been asked for since, and claimed.
        while self.queued.front().is_some_and(|p| p.queue_state.load(Ordering::Relaxed) != QUEUED) {
            self.queued.pop_front();
        }
        let compiling = &self.compiling;
        let at = if compiling.is_empty() {
            0
        } else {
            self.queued
                .iter()
                .take(GRAPHICS_SCAN)
                .position(|p| {
                    p.queue_state.load(Ordering::Relaxed) == QUEUED
                        && !p.stage_keys().any(|k| compiling.iter().any(|&(_, c)| c == k))
                })
                .unwrap_or(0)
        };
        self.queued.remove(at)
    }
}
static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
static AVAILABLE: Condvar = Condvar::new();

/// Queues `p` (on the paced list when `listed`, S2.3, 2026-12-07), or puts
/// it ahead of the queued for a draw that asks. Queue changes and worker
/// claims happen under the same lock.
fn start(p: &Arc<Pending>, priority: u8, listed: bool) {
    // An ask looks under the lock ([`Queue::push`]): a worker may be about
    // to release the pipeline it is making ([`Pending::make`]).
    if priority != REQUESTED && p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            // Rev 5, 2026-12-15. Failed worker startup makes the caller build.
            let started = (priority == REQUESTED && crate::rev5::trace()).then(Instant::now);
            // (vodka PR #857, 22c4902, kstaff123; 2026-12-12, round 8.)
            p.make_caught();
            if let Some(started) = started {
                super::first_use::blocked(p.key, true, started.elapsed());
            }
        }
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    enqueue(&mut queue, p, priority, listed);
}

/// 2026-12-15. For ordinary and hinted work, count each pipeline only once.
fn enqueue(queue: &mut Queue, p: &Arc<Pending>, priority: u8, listed: bool) {
    if let Some(new) = queue.push(p, priority, listed) {
        if new {
            let waiting = WAITING.fetch_add(1, Ordering::Relaxed) + 1;
            PEAK.fetch_max(waiting, Ordering::Relaxed);
            HOLD_PEAK.fetch_max(waiting, Ordering::Relaxed);
        }
        // (All workers in play under the in-world cap, [`wake_workers`]; 2026-12-11.)
        wake_workers();
    }
}

fn next(worker: usize) -> Arc<Pending> {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        // In play, only the first workers take what is queued; the next few
        // only what a draw or dispatch asks for (`CMAC_IN_WORLD_PIPELINE_WORKERS`,
        // [`in_world_take`]; from vodka, 2026-12-11, round 5).
        let unbounded = unbounded_now();
        let take = in_world_take(worker, unbounded, if unbounded { None } else { in_world_caps() });
        let popped = match take {
            // 2026-12-22, vodka v0.8.1's `preload_delay` ([`Queue::hold`]): in the
            // start pass and at the fence, with the guard paused for want of the
            // memory the driver cache's trimmer is taking back, the pipelines the
            // guard stands over stay queued. Never one asked for or a compute one.
            Take::Any => match queue.hold(Instant::now(), holds_now()) {
                Hold::Off => queue.pop(worker, super::play_compile::may_take()),
                Hold::Aside => match queue.pop_aside(worker, super::play_compile::may_take(), resume::wanted) {
                    Some(p) => Some(p),
                    // All that was left was set aside: the wait, or the hold is over.
                    None => continue,
                },
                Hold::Wait(wait) => {
                    queue.done(worker);
                    // The guard's own reading may be a second old: read again, so
                    // the wait ends with the memory's return.
                    refresh_drawn_commit_guard();
                    queue = AVAILABLE.wait_timeout(queue, wait).unwrap_or_else(|e| e.into_inner()).0;
                    continue;
                }
            },
            Take::Requested => queue.pop_requested(worker),
            Take::Nothing => {
                queue.done(worker);
                None
            }
        };
        if let Some(p) = popped {
            return p;
        }
        // (A worker held back by the cap looks again in a tenth of a second,
        // so it follows the bulk's start and end; 2026-12-11.)
        queue = if queue.listed.is_empty() && take == Take::Any {
            AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner())
        } else {
            // The paced list waits for its pace (`CMAC_PLAY_COMPILE`, S2.3,
            // 2026-12-07): looked at again in a tenth of a second.
            AVAILABLE.wait_timeout(queue, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0
        };
    }
}

/// Whether [`Queue::hold`] may keep pipelines queued now: the guard paused for
/// want of free memory alone, pipelines made in bulk (the start pass, the
/// fence) and the driver cache's trimmer looking under pressure (vodka's
/// `pressure_check_pending`): without it nothing would bring the memory back.
fn holds_now() -> bool {
    DRAWN_LOW_FOR_RAM.load(Ordering::Relaxed) && bulk_building() && crate::drivercache::pressure_trims()
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    fn of(name: &str) -> Arc<Pending> {
        Arc::new(Pending::new(vec![Arc::new(Shader::for_test("vertex", name))], None))
    }

    fn compute(name: &str) -> Arc<Pending> {
        Arc::new(Pending::new(vec![Arc::new(Shader::for_test("compute", name))], None))
    }

    /// 2026-12-22, vodka v0.8.1's `drawn_preloads_wait_once_and_promote_on_request`
    /// in this queue: while the guard is paused for memory a drawn pipeline is
    /// set aside and stays queued, the others are made, and a draw that asks for
    /// it gets it at once.
    #[test]
    fn a_paused_guard_keeps_a_drawn_pipeline_queued_and_a_draw_still_gets_it() {
        let now = Instant::now();
        let mut queue = Queue::new();
        let (drawn, other, asked) = (of("hold-drawn"), of("hold-other"), of("hold-asked"));
        let guarded = |p: &Pending| std::ptr::eq(p, &*drawn) || std::ptr::eq(p, &*asked);
        for p in [&drawn, &asked, &other] {
            assert_eq!(queue.push(p, QUEUED, false), Some(true));
        }
        assert_eq!(queue.hold(now, false), Hold::Off, "the guard is not paused");
        assert_eq!(queue.hold(now, true), Hold::Aside, "other work first");
        let taken = queue.pop_aside(0, false, guarded).expect("the one the guard does not stand over");
        assert!(Arc::ptr_eq(&taken, &other));
        assert_eq!(drawn.queue_state.load(Ordering::Relaxed), QUEUED, "queued, not made and released");
        assert_eq!(queue.held.len(), 2);
        assert!(queue.pop_aside(1, false, guarded).is_none(), "none of those set aside is taken");
        assert!(queue.hold_until.is_none(), "no wait yet");
        // A draw asks for one: it is taken at once, wait or no wait.
        assert_eq!(queue.push(&asked, REQUESTED, false), Some(false));
        assert_eq!(queue.hold(now, true), Hold::Aside);
        assert!(Arc::ptr_eq(&queue.pop_aside(1, false, guarded).expect("the one asked for"), &asked));
        // Only the drawn one is left: the workers wait, a tenth of a second at a time.
        assert_eq!(queue.hold(now, true), Hold::Wait(Duration::from_millis(100)));
        assert_eq!(queue.held.len(), 1, "the entry of the one asked for is gone");
        assert_eq!(queue.hold(now + DRAWN_HOLD - Duration::from_millis(40), true), Hold::Wait(Duration::from_millis(40)));
        // The guard resumes: it is taken, and its maker keeps it (`Pending::make`).
        assert_eq!(queue.hold(now + Duration::from_secs(1), false), Hold::Off);
        let kept = queue.pop(2, false).expect("the drawn one, first");
        assert!(Arc::ptr_eq(&kept, &drawn));
        assert_eq!(kept.queue_state.load(Ordering::Relaxed), MAKING);
        assert!(queue.pop(2, false).is_none());
    }

    /// The bounded wait ends at its limit and is never begun again (vodka's
    /// `preload_grace_does_not_hold_compute_or_renew_on_another_dip`).
    #[test]
    fn the_wait_ends_at_its_limit_holds_no_compute_pipeline_and_is_not_renewed() {
        let now = Instant::now();
        let mut queue = Queue::new();
        let (drawn, job) = (of("limit-drawn"), compute("limit-compute"));
        let guarded = |p: &Pending| std::ptr::eq(p, &*drawn);
        assert_eq!(queue.push(&drawn, QUEUED, false), Some(true));
        assert_eq!(queue.push(&job, QUEUED, false), Some(true));
        // A compute pipeline is never set aside or waited on.
        assert_eq!(queue.hold(now, true), Hold::Aside);
        assert!(Arc::ptr_eq(&queue.pop_aside(0, false, |_| true).expect("the compute one"), &job));
        assert_eq!(queue.hold(now, true), Hold::Aside, "the drawn one is still in its lane");
        assert!(queue.pop_aside(0, false, guarded).is_none());
        assert_eq!(queue.hold(now, true), Hold::Wait(Duration::from_millis(100)));
        let end = now + DRAWN_HOLD;
        assert_eq!(queue.hold_until, Some(end));
        assert_eq!(queue.hold(end - Duration::from_millis(1), true), Hold::Wait(Duration::from_millis(1)));
        // At the limit the guard is still paused: it goes on as before this change.
        assert_eq!(queue.hold(end, true), Hold::Off);
        assert!(Arc::ptr_eq(&queue.pop(0, false).expect("taken, to be passed over and made later"), &drawn));
        // Another dip later in the run: no second wait, nothing set aside.
        let later = of("limit-later");
        assert_eq!(queue.push(&later, QUEUED, false), Some(true));
        assert_eq!(queue.hold(end + Duration::from_secs(30), true), Hold::Off);
        assert_eq!(queue.hold_until, Some(end), "an expired deadline stays expired");
    }

    /// vodka's `stale_priority_entries_do_not_force_a_drawn_preload_through_the_floor`:
    /// entries a title thread claimed neither start the wait nor put it off.
    #[test]
    fn stale_entries_neither_start_the_wait_nor_put_it_off() {
        let now = Instant::now();
        let mut queue = Queue::new();
        let (drawn, claimed) = (of("stale-drawn"), of("stale-claimed"));
        assert_eq!(queue.push(&claimed, REQUESTED, false), Some(true));
        // Claimed by the title's thread ([`claim`]): its entry is stale.
        claimed.queue_state.store(MAKING, Ordering::Relaxed);
        assert_eq!(queue.hold(now, true), Hold::Off, "nothing is queued");
        assert!(queue.hold_until.is_none());
        assert_eq!(queue.push(&drawn, QUEUED, false), Some(true));
        assert!(queue.pop_aside(0, false, |_| true).is_none());
        assert_eq!(queue.hold(now, true), Hold::Wait(Duration::from_millis(100)));
        // The one set aside is claimed meanwhile: no wait for an entry that is stale.
        drawn.queue_state.store(MAKING, Ordering::Relaxed);
        assert_eq!(queue.hold(now, true), Hold::Off);
    }

    /// What a trim cannot cure is not waited for: only a pause for free memory
    /// with the commit headroom fine holds anything.
    #[test]
    fn only_a_pause_for_free_memory_holds_pipelines() {
        const GIB: u64 = 1 << 30;
        assert!(paused_for_ram(false, true, 41 * GIB), "257 MB free, 41 GiB of headroom: the owner's runs");
        assert!(paused_for_ram(true, true, 6 * GIB));
        assert!(!paused_for_ram(true, true, 5 * GIB), "the commit keeps it paused too");
        assert!(!paused_for_ram(false, true, 3 * GIB), "a commit pause");
        assert!(!paused_for_ram(true, false, 41 * GIB), "resumed");
    }
}

// The in-world cap on the pipeline workers. From vodka (skuza-oss/vodka,
// GPL-3.0-or-later, by skuza-oss) a89d025, after MiniXS (Androtim/MiniXS,
// GPL-3.0-or-later) #501, as at v0.5.5 (`in_world_worker_cap`,
// `in_world_requested_cap`, `pop_requested` in its `pipeline/make.rs`);
// ported 2026-12-11 (round 5, the vodka speed gap). Once the title plays,
// background compiles of what it creates no longer run on every steady worker
// (8 on a 16-thread, 32 GB PC here) beside its own threads: the first
// `(logical / 6).clamp(1, 3)` workers take anything, up to
// `(logical / 3).clamp(2, 3)` take only what a draw or dispatch asks for,
// the rest wait. The menu's hold, the render phases, a preload run and the
// make before the title keep every worker, as before. Ours on top: a
// worker held back waits a tenth of a second at a time, and a queued
// pipeline in play wakes every worker ([`wake_workers`]), so one held back
// never takes the wake-up another needed.

/// What worker `worker` may take now ([`in_world_take`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Take {
    /// Anything, as before the cap.
    Any,
    /// Only what a draw or dispatch asks for.
    Requested,
    /// Nothing: past both caps in play.
    Nothing,
}

/// [`Take`] for worker `worker`: `unbounded` (the bulk, a preload run, the
/// make before the title) or no `caps` take anything; else under the first
/// cap anything, under the second only what is asked for, past it nothing
/// (vodka's `next`, 2026-12-11).
fn in_world_take(worker: usize, unbounded: bool, caps: Option<(usize, usize)>) -> Take {
    match caps {
        _ if unbounded => Take::Any,
        None => Take::Any,
        Some((cap, _)) if worker < cap => Take::Any,
        Some((_, asked)) if worker < asked => Take::Requested,
        Some(_) => Take::Nothing,
    }
}

/// Whether every worker takes anything now: the bulk ([`bulk_building`]),
/// a preload run (`CMAC_PRELOAD`) or the make before the title (as
/// [`offload_worker`] reads them; 2026-12-11).
fn unbounded_now() -> bool {
    static PRELOAD: OnceLock<bool> = OnceLock::new();
    bulk_building()
        || BEFORE_TITLE.load(Ordering::Relaxed)
        || *PRELOAD.get_or_init(|| preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref()))
}

/// The in-world caps (anything, asked for only), or `None` for none:
/// `CMAC_IN_WORLD_PIPELINE_WORKERS` (vodka's name), read once and said
/// once. Unset, vodka's counts on an NVIDIA card and no cap on an AMD one
/// (`crate::hwinfo::amd_card`, as `crate::hwinfo::on_unless_amd`'s
/// switches); a number is the first cap (at least 1); `0`, `off`, `false`
/// or `no` is no cap (vodka reads `0` as 1); other text, vodka's counts
/// (2026-12-11).
fn in_world_caps() -> Option<(usize, usize)> {
    static CAPS: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    *CAPS.get_or_init(|| {
        let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
        let value = std::env::var("CMAC_IN_WORLD_PIPELINE_WORKERS").ok();
        let caps = in_world_caps_for(value.as_deref(), logical, crate::hwinfo::amd_card);
        tracing::info!(
            ?caps,
            logical,
            set = value.is_some(),
            "CMAC_IN_WORLD_PIPELINE_WORKERS: pipeline workers in play (anything, asked for only); \
             vodka's counts by default except on an AMD card"
        );
        caps
    })
}

/// [`in_world_caps`] for `value` on `logical` processors; `amd` asked only
/// when the value is unset or blank (2026-12-11).
fn in_world_caps_for(value: Option<&str>, logical: usize, amd: impl FnOnce() -> bool) -> Option<(usize, usize)> {
    let default = (logical / 6).clamp(1, 3);
    let cap = match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) if ["0", "off", "false", "no"].iter().any(|off| v.eq_ignore_ascii_case(off)) => return None,
        Some(v) => v.parse::<usize>().map_or(default, |n| n.max(1)),
        None if amd() => return None,
        None => default,
    };
    Some((cap, (logical / 3).clamp(2, 3).max(cap)))
}

/// Wakes the workers for a pipeline queued: all of them in play under the
/// in-world cap (one held back by it may be the one woken, and would let
/// the wake-up go), else one, as before (2026-12-11).
fn wake_workers() {
    if !unbounded_now() && in_world_caps().is_some() {
        AVAILABLE.notify_all();
    } else {
        AVAILABLE.notify_one();
    }
}

#[test]
fn the_in_world_cap_follows_vodkas_counts_and_its_switch() {
    // 2026-12-11, vodka a89d025 / MiniXS #501: 16 logical processors take 2 and 3, 12 take 2 and 3,
    // 6 take 1 and 2; 64 stay at 3 and 3.
    assert_eq!(in_world_caps_for(None, 16, || false), Some((2, 3)));
    assert_eq!(in_world_caps_for(None, 12, || false), Some((2, 3)));
    assert_eq!(in_world_caps_for(None, 6, || false), Some((1, 2)));
    assert_eq!(in_world_caps_for(None, 64, || false), Some((3, 3)));
    // An AMD card has none unless a count is set.
    assert_eq!(in_world_caps_for(None, 16, || true), None);
    assert_eq!(in_world_caps_for(Some(" "), 16, || true), None);
    assert_eq!(in_world_caps_for(Some("4"), 16, || panic!("not asked")), Some((4, 4)));
    assert_eq!(in_world_caps_for(Some("1"), 16, || true), Some((1, 3)));
    for off in ["0", "off", " OFF ", "false", "no"] {
        assert_eq!(in_world_caps_for(Some(off), 16, || panic!("not asked")), None, "{off:?}");
    }
    assert_eq!(in_world_caps_for(Some("on"), 16, || panic!("not asked")), Some((2, 3)));
}

#[test]
fn workers_past_the_in_world_cap_take_only_what_is_asked_for_then_nothing() {
    // 2026-12-11, vodka's `next`: the bulk and no cap take anything.
    for worker in 0..8 {
        assert_eq!(in_world_take(worker, true, Some((2, 3))), Take::Any);
        assert_eq!(in_world_take(worker, false, None), Take::Any);
    }
    assert_eq!(in_world_take(0, false, Some((2, 3))), Take::Any);
    assert_eq!(in_world_take(1, false, Some((2, 3))), Take::Any);
    assert_eq!(in_world_take(2, false, Some((2, 3))), Take::Requested);
    assert_eq!(in_world_take(3, false, Some((2, 3))), Take::Nothing);
    assert_eq!(in_world_take(7, false, Some((2, 3))), Take::Nothing);
}

#[test]
fn pop_requested_takes_only_what_a_draw_asked_for() {
    // 2026-12-11: a worker past the first cap leaves the queued and listed ones.
    let mut queue = Queue::new();
    let of = |name: &str| Arc::new(Pending::new(vec![Arc::new(Shader::for_test("vertex", name))], None));
    let (queued, asked) = (of("queued-only"), of("asked-for"));
    assert_eq!(queue.push(&queued, QUEUED, false), Some(true));
    assert_eq!(queue.push(&asked, REQUESTED, false), Some(true));
    let taken = queue.pop_requested(5).expect("the one asked for");
    assert!(Arc::ptr_eq(&taken, &asked));
    assert_eq!(taken.queue_state.load(Ordering::Relaxed), MAKING);
    assert!(queue.pop_requested(5).is_none());
    assert_eq!(queued.queue_state.load(Ordering::Relaxed), QUEUED);
    assert!(Arc::ptr_eq(&queue.pop(0, true).expect("the queued one"), &queued));
}

/// The asked-for worker counts (both, [`worker_count`]): the environment's
/// value when it names one, else the settings file's (`preload_threads`, set
/// by `cmac run` before the title starts; see [`configure_preload_threads`]).
/// Each is read by [`requested_workers`]: the modes capped by the PC's
/// memory, a number clamped to 1 to 32, anything else (`default` too) no
/// count.
///
/// 2026-12-11 (round 3 upstream sync): upstream #4925 (Saurabh Bhoir,
/// f331b99e) reads both through its `asked_workers`, which has no memory cap;
/// this tree's named modes are capped (2026-12-08, the RAM reports), so its
/// `requested_workers` reads both here and `asked_workers` is not taken.
fn resolve_asked_workers(
    env: Option<&str>,
    setting: Option<&str>,
    logical: usize,
    ram_gib: Option<u64>,
) -> Option<(usize, usize)> {
    env.and_then(|value| requested_workers(value, logical, ram_gib))
        .or_else(|| setting.and_then(|value| requested_workers(value, logical, ram_gib)))
}

// 2026-12-17. Keep one core share free for the launcher and IO, following
// vodka v0.7.7 (GPL-3.0-or-later). Both stages and their progress display
// read the same physical and commit guard. Always let one worker drain.
fn preparation_limit(logical: usize, ram: Option<u64>, free: Option<u64>, headroom: Option<u64>) -> (usize, usize) {
    let (max, target) = preparation_most(logical, ram);
    let workers = if waits_critical(1, free, headroom, false) {
        1
    } else if waits_for_phys(2, free, false) {
        max.min(2)
    } else {
        effective_compile_slots(max, headroom)
    };
    (workers, target)
}

/// The most workers a preparation stage has on a PC of `logical` processors
/// and `ram` GiB, and the count the launcher shows them against: what the PC
/// is, never what is free at the moment ([`preparation_limit`] is that).
fn preparation_most(logical: usize, ram: Option<u64>) -> (usize, usize) {
    // Every processor before play since 2026-12-20 (the owner: 16 workers on a
    // 16-thread PC, where three quarters gave 12), and 16 on a 32 GB PC, where
    // the memory cap gave 12; nothing else runs then, and the waits
    // still hold workers back while memory is short.
    let target = logical.clamp(1, 24);
    let cap = match ram {
        Some(gb) if (25..=32).contains(&gb) => 16,
        _ => memory_cap(ram),
    };
    (target.min(cap), target)
}

pub fn preparation_workers() -> (usize, usize) {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    preparation_limit(logical, total_ram_gib(), avail_phys_bytes(), commit_headroom_now())
}

/// How many threads a preparation stage starts ([`preparation_most`]).
///
/// 2026-12-22, the owner's first start of a new build: both stages started
/// as many threads as [`preparation_workers`] allowed at that instant. The
/// device had just been made, so the driver's cache files (32 and 16 GB,
/// `crate::drivercache`) stood in the working set and the PC had 0.2 GB
/// available: one thread each. The memory was back two minutes later (17 GB
/// available), and a stage cannot add threads: the translation took 1,239 s
/// where sixteen threads had taken 129 s the day before, and the pipelines
/// came at 1 to 7 a second with 84,000 to make. So the threads are what the
/// PC allows, and how many of them work follows the memory as it is
/// (`apps/cmac` `run/prepare.rs` for the translation; [`memory_waits_hold`]
/// for the pipelines).
pub fn preparation_pool() -> usize {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    preparation_most(logical, total_ram_gib()).0
}

/// The translation stage of the launcher's preparation begins with `pool`
/// threads (2026-12-22): a preparation runs ([`preparing`]), and on an NVIDIA
/// card the driver's cache is taken out of the working set as in the pipeline
/// stage (`crate::drivercache`, at its preparation pace). The translation
/// makes no pipeline, so nothing reads those pages back, and they stood
/// between this stage and its threads for the whole of it (14 GB of a 14.5 GB
/// working set, the layer's own memory 0.3 GB).
pub fn preparation_translating(pool: usize) {
    PREPARATION_POOL.store(pool.max(1), Ordering::Relaxed);
    if crate::card_is_nvidia() {
        crate::drivercache::start();
    }
}

/// Whether a worker's wait for memory goes on: while the title's bulk is
/// made ([`bulk_building`]), and for the whole of the launcher's preparation
/// ([`preparing`], 2026-12-22), where no title is held and so nothing ever
/// set the first: the waits let every worker go on at once there, which left
/// the count of threads read once at the start as the stage's only guard
/// ([`preparation_pool`]).
fn memory_waits_hold() -> bool {
    bulk_building() || preparing()
}

// 2026-12-17. Append measured work classes and active worker allowance
// after the four original fields, keeping older progress readers compatible.
static PREPARATION_POOL: AtomicUsize = AtomicUsize::new(0);

pub fn preparation_progress(made: u64, of: u64) {
    let (translated, programs) = preload_shaders();
    let counts = CacheCounts::read();
    let cached = counts.loaded + counts.skipped;
    let pool = PREPARATION_POOL.load(Ordering::Relaxed);
    // 2026-12-17. Explicit thread counts can exceed the automatic limit.
    // Report their actual pool size, and still reflect the live guard.
    let (active, target) = preparation_workers();
    let (slots, target) = if pool == 0 {
        (active, target)
    } else {
        let free = compile_ram_guard().then(avail_phys_bytes).flatten();
        let headroom = commit_headroom_now();
        let slots = if waits_critical(1, free, headroom, false) {
            1
        } else if waits_for_phys(2, free, false) {
            pool.min(2)
        } else {
            effective_compile_slots(pool, headroom)
        };
        (slots, pool.max(target))
    };
    println!("PROGRESS preload {made} {of} {translated} {programs} {cached} {} {slots} {target}", counts.new);
}

#[cfg(test)]
#[test]
fn preparation_scales_then_yields_under_pressure() {
    for (logical, expected) in [(1, 1), (6, 6), (8, 8), (16, 16), (64, 24)] {
        assert_eq!(preparation_limit(logical, Some(96), None, None), (expected, expected));
    }
    // The owner's PC: 16 threads, 31 GiB.
    assert_eq!(preparation_limit(16, Some(31), None, None), (16, 16));
    assert_eq!(preparation_limit(16, Some(16), None, None), (4, 16));
    assert_eq!(preparation_limit(16, Some(64), Some(1 << 30), None), (2, 16));
    assert_eq!(preparation_limit(16, Some(64), None, Some(0)), (1, 16));
}

#[cfg(test)]
#[test]
fn a_preparation_stage_starts_the_threads_the_pc_allows_whatever_is_free() {
    // 2026-12-22, the owner's PC (16 threads, 31 GiB) with 0.2 GB available as the stage began:
    // one may work then, and sixteen threads are there for when the memory is back.
    const MIB: u64 = 1 << 20;
    assert_eq!(preparation_limit(16, Some(31), Some(200 * MIB), Some(37 << 30)), (1, 16));
    assert_eq!(preparation_most(16, Some(31)), (16, 16));
    // What is free a little later: two, then all.
    assert_eq!(preparation_limit(16, Some(31), Some(1500 * MIB), Some(37 << 30)), (2, 16));
    assert_eq!(preparation_limit(16, Some(31), Some(17 << 30), Some(37 << 30)), (16, 16));
    // What the PC is still caps the threads, as before.
    assert_eq!(preparation_most(16, Some(16)), (4, 16));
    assert_eq!(preparation_most(8, Some(15)), (4, 8));
    assert_eq!(preparation_most(64, Some(96)), (24, 24));
    assert_eq!(preparation_most(1, None), (1, 1));
    // The limit is never more than the threads, so a stage never counts on a thread it has not.
    for (logical, ram) in [(1, Some(8)), (8, Some(15)), (16, Some(31)), (32, Some(63)), (64, None)] {
        for free in [None, Some(0), Some(1500 * MIB), Some(64 << 30)] {
            for headroom in [None, Some(0), Some(3 << 30), Some(64 << 30)] {
                let (n, target) = preparation_limit(logical, ram, free, headroom);
                let (most, shown) = preparation_most(logical, ram);
                assert!((1..=most).contains(&n), "{logical} {ram:?} {free:?} {headroom:?}");
                assert_eq!(target, shown);
            }
        }
    }
}

/// How many workers make pipelines: three quarters of the logical
/// processors, 2 to 24. A worker is busy for the whole of a compile (the
/// driver's compiler runs on the calling thread), and the whole set is
/// made while the title stands at its menu ([`holding_input`]), where it
/// has little to do itself. On a 32-thread PC (16 cores) the
/// driver's compiles run side by side, at a cost each: the 176 compute
/// pipelines over 0.2 s that one run made one or two at a time took 344 s
/// there, 427 s with eight in flight (1.24 times as long each)
/// and 710 s with 24 (an offline warm of that time on an empty cache, our
/// translation on the same threads, 2.06 times): 8 / 1.24 = 6.5 and
/// 24 / 2.06 = 11.7 compiles' worth at once. Offline, 32 threads made the
/// 83,579 listed pipelines anew in 253 s.
///
/// Fewer on a PC with less memory ([`default_workers_for`]), and more
/// while the title is held at its menu ([`hold_workers_for`]): the second
/// count, of which those past the first leave when the hold ends.
/// `CMAC_PRELOAD_THREADS` (or `CMAC_PRELOAD_CPU`, or vodka's
/// `CMAC_PIPELINE_WORKERS`) sets one count for both: `low`, `medium`,
/// `high`, `max` or a number; where no variable names a count, the
/// settings file's `preload_threads` ([`resolve_asked_workers`]) does, and
/// where that asks for none the counts above stand (upstream #4925,
/// 2026-12-11).
fn worker_count() -> (usize, usize) {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let ram_gib = total_ram_gib();
    let default = default_workers_for(logical, ram_gib);
    // (`CMAC_PIPELINE_WORKERS`, a number, as vodka (skuza-oss/vodka,
    // GPL-3.0-or-later) 5120b1b names it: read last, after this tree's two
    // names, 2026-12-10.)
    let env_val = std::env::var("CMAC_PRELOAD_THREADS")
        .or_else(|_| std::env::var("CMAC_PRELOAD_CPU"))
        .or_else(|_| std::env::var("CMAC_PIPELINE_WORKERS"))
        .ok();
    // Named modes capped by the PC's memory, a number as asked (cmac's
    // test branch memory-capped-preload-presets, taken 2026-12-08 for the
    // RAM reports); our small-card and small-CPU limits kept as they were.
    // 2026-12-11 (round 3 upstream sync): upstream #4925 (Saurabh Bhoir,
    // f331b99e) asks the settings file's `preload_threads` where no variable
    // names a count; it is read by the same memory-capped rule.
    // (Read here since 2026-12-12, for `max` in a preload pass just below; the static RAM cap reads it too.)
    let preload_pass = preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref());
    // 2026-12-12, the user: (words left out): `max` in the
    // launcher's preload pass makes up to 16 at once on a PC of more than 24 and up to 32 GiB
    // ([`preload_max_workers`]); everything else is read as before.
    let max_asked = env_val.as_deref().is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "max" | "full"));
    // 2026-12-17. Only the launcher's adaptive preset changes this policy.
    // Existing numeric user overrides and Play retain their precedence.
    let asked = if preload_pass && env_val.as_deref() == Some("adaptive") {
        // 2026-12-22: the threads the PC allows; what is free now holds them back one by one as
        // it changes ([`preparation_pool`], [`memory_waits_hold`]), where the count read here once
        // (one, with the driver's cache just read in) stood for the whole pass.
        let n = preparation_pool();
        Some((n, n))
    } else if preload_pass && max_asked {
        let n = preload_max_workers(logical, ram_gib, preload_ram_cap_asked());
        Some((n, n))
    } else {
        resolve_asked_workers(env_val.as_deref(), configured_preload_threads(), logical, ram_gib)
    };
    let (workers, while_held) = match asked {
        Some(both) => both,
        // Four on a card of 10 GB or less with `CMAC_SMALL_CARD=1`
        // (`crate::smallcard`): fewer pipelines made in the driver at once.
        // At most one a core under eight cores with `CMAC_SMALL_CPU=1`
        // (`crate::smallcpu`, 2026-12-06, the master plan's S3.4). Either
        // sets both counts: no more while held (R5-3 merge, 2026-12-07).
        None => {
            let limited = crate::smallcpu::fewer(crate::smallcard::workers().unwrap_or(default));
            if limited != default { (limited, limited) } else { (default, hold_workers_for(logical, ram_gib)) }
        }
    };
    // Which counts the two caps below leave alone (2026-12-11, the merge of round 3's MiniXS
    // and vodka passes): a number asked for, the escape hatch vodka keeps for its guard. A named
    // count (`max`, which the launcher asks for while it prepares the pipelines) and none get
    // both caps. MiniXS lets any asked count pass its RDNA 4 cap, but here the launcher always
    // asks for `max`, so that cap would never have applied during the preload.
    let numeric = env_val.as_deref().is_some_and(|v| v.trim().parse::<usize>().is_ok());
    // At most 4 of each on an RX 9000 card under native Windows unless a number is asked
    // (`CMAC_PRELOAD_RDNA4_CAP`; 2026-12-11). From MiniXS (Androtim/MiniXS,
    // GPL-3.0-or-later) e7a8ae4 (#482) and c7ae275 (#490, its RDNA 4 worker cap), both
    // Androtim: AMD's compiler (`amdxc64.dll`) hung and crashed with many pipelines made side
    // by side on RDNA 4. RDNA 2 and 3, Wine/Proton,
    // NVIDIA and Intel keep the counts above. Slower to make a whole set of pipelines there.
    let rdna4 = !crate::host::on_wine()
        && crate::host::host().and_then(|h| h.amd_generation()) == Some(crate::amdgen::AmdGen::Rdna4);
    // 2026-12-22 (one engine for both makers): at most [`AMD_WORKERS`] on any other native AMD
    // card, as upstream LarpCity's AMD release capped them (its #208, `amdxc64` crashes with many
    // pipelines made at once); a number asked for (`CMAC_PRELOAD_THREADS=12`) still passes.
    let amd_below_rdna4 = !rdna4
        && !crate::host::on_wine()
        && crate::host::host().is_some_and(|h| h.is_amd());
    let cap = if numeric {
        None
    } else if amd_below_rdna4 {
        Some(AMD_WORKERS)
    } else {
        rdna4_worker_cap(std::env::var("CMAC_PRELOAD_RDNA4_CAP").ok().as_deref(), rdna4)
    };
    let (workers, while_held) = match cap {
        Some(cap) => (workers.min(cap), while_held.min(cap)),
        None => (workers, while_held),
    };
    // 2026-12-11: the compile RAM guard's cap of 8 on a 32 GB PC (vodka 901ec6c, its issue #239), for every
    // count but a number asked for, which stays the escape hatch it was.
    // 2026-12-12: not in the launcher's preload passes ([`static_ram_cap`]), where no title runs beside the
    // workers; the free-memory wait ([`waits_for_phys`]) stays.
    let capped = static_ram_cap(compile_ram_guard(), preload_pass, preload_ram_cap_asked());
    let (workers, while_held) = if numeric { (workers, while_held) } else { ram_guarded(workers, while_held, ram_gib, capped) };
    tracing::info!(workers, while_held, logical, ram_gib = ?ram_gib, rdna4_cap = ?cap, "host pipeline workers: started");
    if preload_pass {
        PREPARATION_POOL.store(workers, Ordering::Relaxed);
        println!("PROGRESS workers {workers} {}", (logical * 3 / 4).clamp(1, 24));
    }
    (workers, while_held)
}

/// The default pipeline workers on a native Windows RDNA 4 card (MiniXS's `WIN_AMD_BUSY_CAP`,
/// e7a8ae4, c7ae275; 2026-12-11).
const RDNA4_WORKERS: usize = 4;

/// The most pipeline workers on a native Windows AMD card older than RDNA 4, unless a number
/// is asked: upstream LarpCity's AMD release's cap (2026-12-22, one engine for both makers).
const AMD_WORKERS: usize = 8;

/// The most workers of each count on a native Windows RDNA 4 card (`rdna4`), from
/// `CMAC_PRELOAD_RDNA4_CAP` (`asked`): unset or empty, [`RDNA4_WORKERS`]; `0`/`off`/`false`/`no`,
/// no cap; a number from 1, that cap (at most 32). Another word is taken as unset. `None` on
/// every other card. 2026-12-11, from MiniXS c7ae275 (Androtim/MiniXS, GPL-3.0-or-later).
fn rdna4_worker_cap(asked: Option<&str>, rdna4: bool) -> Option<usize> {
    if !rdna4 {
        return None;
    }
    let asked = asked.map(str::trim).unwrap_or_default().to_ascii_lowercase();
    match asked.as_str() {
        "0" | "off" | "false" | "no" => None,
        n => Some(n.parse::<usize>().ok().filter(|&n| n > 0).map_or(RDNA4_WORKERS, |n| n.min(32))),
    }
}

/// Parses an explicit preload setting. Named presets respect the installed-RAM
/// cap; a numeric value is the deliberate escape hatch for advanced overrides.
fn requested_workers(
    value: &str,
    logical: usize,
    ram_gib: Option<u64>,
) -> Option<(usize, usize)> {
    let normalized = value.trim().to_ascii_lowercase();
    let preset = match normalized.as_str() {
        "low" => Some((logical / 4).max(1)),
        "medium" | "med" => Some((logical / 2).max(2)),
        "high" => Some((logical * 3 / 4).clamp(2, 24)),
        "max" | "full" => Some(logical.clamp(2, 32)),
        _ => None,
    };
    let workers = match preset {
        Some(n) => n.min(memory_cap(ram_gib)),
        None => normalized.parse::<usize>().ok()?.clamp(1, 32),
    };
    Some((workers, workers))
}

/// The most workers `max` makes in the launcher's preload pass on a PC of more than 24 and up to 32 GiB
/// (2026-12-12), where [`memory_cap`] gives 12.
const PRELOAD_32_GIB_WORKERS: usize = 16;

/// What `max` makes at once in the launcher's preload pass (2026-12-12, the user: (words left out)
///): one a thread, as `max` asks, at most [`memory_cap`], but up to
/// [`PRELOAD_32_GIB_WORKERS`] on a PC of more than 24 and up to 32 GiB unless `CMAC_PRELOAD_RAM_CAP=1`
/// (`asked_back`) asks for the counts as before. A pass starts no title (`apps/cmac` `preload_before_title`),
/// so the memory 12 workers left free (13 GB of 32 at most, measured for [`default_workers_for`]) is the
/// workers'; and the live guards stay: the workers past the first two wait while the free memory is under
/// 2 GiB ([`waits_for_phys`]) or the commit is low ([`waits_for_commit`]). Smaller and larger PCs, and the
/// start with the title, keep their counts.
fn preload_max_workers(logical: usize, ram_gib: Option<u64>, asked_back: bool) -> usize {
    let cap = match ram_gib {
        Some(gb) if (25..=32).contains(&gb) && !asked_back => PRELOAD_32_GIB_WORKERS,
        _ => memory_cap(ram_gib),
    };
    logical.clamp(2, 32).min(cap)
}

#[cfg(test)]
#[test]
fn a_preload_pass_asking_max_makes_up_to_sixteen_on_a_32_gib_pc() {
    // 2026-12-12: the user's PC (16 threads, 31 GiB) made 12 at once; now one a thread.
    assert_eq!(preload_max_workers(16, Some(31), false), 16);
    assert_eq!(preload_max_workers(32, Some(32), false), 16, "never more than 16 on 32 GiB");
    assert_eq!(preload_max_workers(12, Some(31), false), 12, "one a thread at most");
    assert_eq!(preload_max_workers(16, Some(31), true), 12, "CMAC_PRELOAD_RAM_CAP=1: as before");
    // Every other PC as `max` was before.
    for (logical, ram) in [(16, Some(15)), (16, Some(23)), (32, Some(63)), (64, Some(255)), (16, None)] {
        assert_eq!(preload_max_workers(logical, ram, false), requested_workers("max", logical, ram).unwrap().0, "{logical} {ram:?}");
    }
}

/// Installed physical RAM in GiB (rounded down), or `None` if unavailable.
fn total_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: `dwLength` is initialized to the struct's exact size.
    if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 && mem.ullTotalPhys > 0 {
        Some(mem.ullTotalPhys >> 30)
    } else {
        None
    }
}

/// Default pipeline compiler worker count: scaled to CPU threads AND capped by
/// physical RAM so concurrent D3D12 driver compiles (~400–600 MB working set each)
/// do not exhaust system memory or thrash the pagefile on 16–32 GiB PCs.
///
/// Measured on 12 threads with 32 GiB, the whole set made anew (83,961
/// pipelines, the driver's own cache empty): 8 workers 2,104 s and 9.9 GB
/// private at most, 9 workers 1,854 s and 9.5 GB, 12 workers 1,723 s and
/// 11.5 GB with 13 GB of the PC's memory still free.
fn default_workers_for(logical: usize, ram_gib: Option<u64>) -> usize {
    let cpu_target = (logical * 3 / 4).clamp(2, 24);
    cpu_target.min(memory_cap(ram_gib)).max(2)
}

/// The most workers a PC's memory lets compile at once.
fn memory_cap(ram_gib: Option<u64>) -> usize {
    // (A PC sold with n GiB reports a little under it: 31 for 32.)
    match ram_gib {
        Some(gb) if gb <= 16 => 4,
        Some(gb) if gb <= 24 => 6,
        Some(gb) if gb <= 32 => 12,
        Some(gb) if gb <= 64 => 16,
        Some(_) => 24,
        None => 8,
    }
}

/// `CMAC_COMPILE_RAM_GUARD` (on by default, except on an AMD card: `crate::hwinfo::on_unless_amd`): the
/// pipeline workers mind the PC's physical memory as well as Windows' commit. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 901ec6c, its issue #239, ported 2026-12-11: on 32 GB PCs with other apps open the startup
/// compiles ran the free memory out and the page file thrashed while the commit still looked well. With it on,
/// a PC of more than 24 and up to 32 GiB makes at most 8 at once ([`ram_guarded`]), and the workers past the
/// first two also wait while the free physical memory is under 2 GiB, until it is back over 3 GiB
/// ([`waits_for_phys`]). Off, the counts and the wait are as before. vodka has it always on; a switch here, as
/// upstream's AMD release does not have it.
fn compile_ram_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::hwinfo::on_unless_amd("CMAC_COMPILE_RAM_GUARD"))
}

/// `(workers, while_held)` under the compile RAM guard ([`compile_ram_guard`]): at most 8 each on a PC of more
/// than 24 and up to 32 GiB (vodka 901ec6c's `memory_cap`, 2026-12-11); unchanged otherwise or with it off.
fn ram_guarded(workers: usize, while_held: usize, ram_gib: Option<u64>, guard: bool) -> (usize, usize) {
    const CAP_32_GIB: usize = 8;
    if guard && ram_gib.is_some_and(|gb| (25..=32).contains(&gb)) {
        (workers.min(CAP_32_GIB), while_held.min(CAP_32_GIB))
    } else {
        (workers, while_held)
    }
}

/// Whether the compile RAM guard's static cap ([`ram_guarded`]) applies: with the guard on (`guard`), but not
/// in a launcher preload pass (`preload_pass`, `CMAC_PRELOAD`) unless `CMAC_PRELOAD_RAM_CAP=1` asks for it
/// (`asked_back`).
///
/// 2026-12-12, the user: (words left out)
///. The user's preload pass (Ryzen 7 9800X3D, 16 threads, 31 GiB) asked for
/// `max` (16), the memory cap gave 12 and this cap 8, so half the processor made pipelines. The cap is vodka's
/// for a title running beside the compile on a 32 GB PC with other apps open (its issue #239); a preload pass
/// starts no title (`apps/cmac` `preload_before_title`), and the workers past the first two still wait while
/// the free memory is under 2 GiB ([`waits_for_phys`]) and the commit is low ([`waits_for_commit`]). Measured
/// for [`default_workers_for`] (12 threads, 32 GiB, the whole set anew): 8 workers 2,104 s, 12 workers 1,723 s,
/// about 18% less. The start with the title (its hold and its startup compile) keeps the cap as before.
fn static_ram_cap(guard: bool, preload_pass: bool, asked_back: bool) -> bool {
    guard && (!preload_pass || asked_back)
}

/// `CMAC_PRELOAD_RAM_CAP=1` (off by default, 2026-12-12): the compile RAM guard's cap of 8 in the launcher's
/// preload passes too, as before that day ([`static_ram_cap`]). Under the `CMAC_PRELOAD_` prefix, so it is no
/// part of the warm manifest's identity (`super::manifest`).
fn preload_ram_cap_asked() -> bool {
    std::env::var("CMAC_PRELOAD_RAM_CAP").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true" | "yes"))
}

#[cfg(test)]
#[test]
fn a_preload_pass_has_no_static_ram_cap_unless_asked() {
    // 2026-12-12: the launcher's preload pass on a 16-thread, 31 GiB PC makes 12 at once, not 8.
    assert!(static_ram_cap(true, false, false), "a start with the title keeps the cap");
    assert!(!static_ram_cap(true, true, false), "a preload pass has none");
    assert!(static_ram_cap(true, true, true), "CMAC_PRELOAD_RAM_CAP=1 brings it back");
    assert!(!static_ram_cap(false, false, true), "the guard off: no cap at all");
    let max = requested_workers("max", 16, Some(31)).unwrap();
    assert_eq!(ram_guarded(max.0, max.1, Some(31), static_ram_cap(true, true, false)), (12, 12));
    assert_eq!(ram_guarded(max.0, max.1, Some(31), static_ram_cap(true, false, false)), (8, 8));
}

#[cfg(test)]
#[test]
fn the_compile_ram_guard_caps_a_32_gib_pc_at_eight() {
    // 2026-12-11, vodka 901ec6c (#239): 12 steady and 12 held on 12 threads and 32 GiB become 8 and 8.
    let (steady, held) = (default_workers_for(12, Some(31)), hold_workers_for(12, Some(31)));
    assert_eq!(ram_guarded(steady, held, Some(31), true), (8, 8));
    assert_eq!(ram_guarded(steady, held, Some(31), false), (steady, held));
    // Other sizes are left to `memory_cap`.
    assert_eq!(ram_guarded(4, 4, Some(15), true), (4, 4));
    assert_eq!(ram_guarded(6, 6, Some(23), true), (6, 6));
    assert_eq!(ram_guarded(16, 16, Some(63), true), (16, 16));
    assert_eq!(ram_guarded(8, 8, None, true), (8, 8));
}

/// How many workers make pipelines while the title is held at its menu
/// ([`holding_input`]): one for each logical processor, up to 24 and to what
/// the memory lets ([`memory_cap`]). The title draws its menu and nothing
/// else then, and the workers stay below its threads' priority.
fn hold_workers_for(logical: usize, ram_gib: Option<u64>) -> usize {
    logical.clamp(2, 24).min(memory_cap(ram_gib)).max(default_workers_for(logical, ram_gib))
}

/// Whether worker `index` leaves: one of those only the hold has
/// ([`hold_workers_for`]), once the hold is over.
fn leaves(index: usize, steady: usize, holding: bool) -> bool {
    index >= steady && !holding
}

/// Whether worker `index` moves to the spare cores now (`CMAC_CORES_BG=1`): one of those kept
/// for play (below `steady`), in a run that plays (not a preload, `preload`), once the bulk is
/// made (the menu's hold and the render phases, `bulk`). From MiniXS (Androtim/MiniXS,
/// GPL-3.0-or-later) c057e8c's `offload_worker` (v2.1.3-rc.1, its issue #607), 2026-12-11.
/// MiniXS binds its in-world workers as they start; here they move when the bulk is over, so
/// the menu's hold keeps every core for the bulk, as MiniXS keeps its preload bursts.
fn offload_worker(index: usize, steady: usize, preload: bool, bulk: bool) -> bool {
    !preload && !bulk && index < steady
}

/// The pipeline workers' stack size, if not the default (2 MiB).
///
/// The host driver compiles on these threads: under Wine, vkd3d-proton's
/// DXIL to SPIR-V translation recurses deep enough to pass 2 MiB on some of
/// the title's programs (taken from the Darner fork, `0a7cc751e`).
/// `CMAC_WORKER_STACK_MB=<n>` sets it (`0`: the default); unset, 64 MiB
/// under Wine, the default elsewhere. Reserved, not committed: it costs
/// address space, not memory.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) open pull request #905 (bc3e152, by rinsrevenge, its
/// issue #481: "thread 'cmac-list-5' has overflowed its stack" while pipelines were being made),
/// 2026-12-12: unset, 8 MiB elsewhere (was the 2 MiB default), as vodka's `worker_stack_size`; the same
/// size now also for the deferred lists' translators (`crate::list::thin`, which make a pipeline a draw
/// waits for themselves) and `cmac translate`'s threads (`crate::pipeline::worker_stack_size`).
pub(super) fn worker_stack() -> Option<usize> {
    let mb = std::env::var("CMAC_WORKER_STACK_MB").ok().and_then(|v| v.trim().parse::<usize>().ok());
    worker_stack_for(mb, crate::host::on_wine())
}

/// [`worker_stack`] for `CMAC_WORKER_STACK_MB` read as `mb` and the host under Wine or not (2026-12-12).
fn worker_stack_for(mb: Option<usize>, wine: bool) -> Option<usize> {
    match mb {
        Some(0) => None,
        Some(mb) => Some(mb.min(1024) << 20),
        None => Some(if wine { 64 << 20 } else { 8 << 20 }),
    }
}

/// `CMAC_PIPELINE_LOWEST=1` (off by default until an A/B on an AMD and an
/// NVIDIA card, the parity rule; added 2026-12-06 evening): the workers run
/// at the lowest priority, not below normal, so a busy processor gives the
/// title's threads and the streaming ones the time first. Mudskipper's twin
/// is `MUD_PIPELINE_LOWEST` (on there since before the merge, `=0` turns it
/// off); keylime made the same move (GPL-3.0, commit f9211c0, "background
/// thread priority below normal to lowest").
fn lowest() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_PIPELINE_LOWEST").is_some_and(|v| v == "1");
        if on {
            tracing::info!("host pipeline workers: at the lowest priority (CMAC_PIPELINE_LOWEST)");
        }
        on
    })
}

// The driver's own shader compiler threads below normal once the title plays
// (`CMAC_THROTTLE_NV_COMPILER=1`, off by default). From vodka (skuza-oss/vodka,
// GPL-3.0-or-later): abd2817 found D3D12's "D3D Background Thread"s and
// NVIDIA's compiler pool (threads started in `nvgpucomp64.dll`, or three or
// more from one start address in `nvwgf2umx.dll`) taking processor time from
// the title's threads for minutes after the pipelines were made, and set
// them below normal in play; 2d1dc51 kept that; 9ac7af7 made it opt-in after
// a 3.9 s stall: a thread of the title waiting in pipeline creation stood
// behind a compiler thread held below normal. Off by default here as there;
// on an NVIDIA card only (the modules are NVIDIA's). Ported 2026-12-10.

/// Whether a `CMAC_THROTTLE_NV_COMPILER` value turns it on: `1` or `on`
/// (vodka 9ac7af7, 2026-12-10).
fn throttle_nv_compiler_for(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("on"))
}

/// `CMAC_NV_COMPILER_PRIO`: the priority in play, -15 to 0 (unset or not a
/// number: below normal, -1; vodka 2d1dc51, 2026-12-10).
fn nv_compiler_priority_for(value: Option<&str>) -> i32 {
    value.and_then(|v| v.trim().parse::<i32>().ok()).map_or(-1, |p| p.clamp(-15, 0))
}

/// Whether the launcher's preparation runs: pipelines are made and no title (2026-12-21).
pub(crate) fn preparing() -> bool {
    PREPARATION_POOL.load(Ordering::Relaxed) != 0
}

/// Whether the title builds pipelines in bulk now (held at its menu, or
/// building its render phases): the driver's compiler at normal then.
pub(crate) fn bulk_building() -> bool {
    // (the startup compile, not the input gate: vodka b419376, 2026-12-12)
    startup_active() || AT_PHASES.load(Ordering::Relaxed)
}

/// Whether the world has not shown yet: the start pass, the menu after it, the
/// world's load and the render phases' fence ([`wait_until_all_made`]); not
/// once the render phases are built (2026-12-22). The driver cache's trimmer
/// and the memory guard's samples keep a fast pace then, and their quiet one
/// in play (`crate::drivercache::Pace`, [`commit_sample_interval`]).
pub(crate) fn before_world() -> bool {
    before_world_for(
        AT_PHASES.load(Ordering::Relaxed),
        PHASES_DONE.load(Ordering::Relaxed),
        PHASES_HOOKED.load(Ordering::Relaxed),
        startup_active(),
    )
}

/// [`before_world`] for the title standing at the fence or not, its render
/// phases built or not, their wait placed or not, and the startup compile
/// under way or not: the fence, or not in play as [`resume::in_play`] has it.
fn before_world_for(at_phases: bool, phases_done: bool, phases_hooked: bool, holding: bool) -> bool {
    at_phases || !resume::in_play(phases_done, phases_hooked, holding)
}

/// Whether pipelines the memory guard kept back wait for free memory before
/// the world shows ([`resume`]): the driver cache's trimmer then looks under
/// pressure as it does while pipelines are queued (2026-12-22).
pub(crate) fn memory_wanted() -> bool {
    resume::waiting() != 0 && before_world()
}

/// The driver cache's trimmer took views out of the working set: the guard
/// reads the memory again at once (vodka v0.8.1, skuza-oss/vodka,
/// GPL-3.0-or-later, `resample_drawn_preloads` after a trim; ported
/// 2026-12-22), and the workers a hold keeps waiting look again
/// ([`Queue::hold`]).
pub(crate) fn memory_freed() {
    if keep_drawn_pipelines_enabled() || DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        refresh_drawn_commit_guard();
        AVAILABLE.notify_all();
    }
}

/// Sets the driver's compiler threads to normal (`bulk`) or to the priority
/// in play (`CMAC_NV_COMPILER_PRIO`), with `CMAC_THROTTLE_NV_COMPILER=1` on
/// an NVIDIA card; looks again at most every 5 s while nothing changes.
/// From vodka abd2817/2d1dc51/9ac7af7, ported 2026-12-10.
fn sync_driver_compiler_priority(bulk: bool) {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
    use windows_sys::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetThreadDescription, OpenThread, SetThreadPriority,
        THREAD_PRIORITY_NORMAL, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_LIMITED_INFORMATION,
    };

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtQueryInformationThread(
            thread: *mut std::ffi::c_void,
            class: u32,
            info: *mut std::ffi::c_void,
            len: u32,
            returned: *mut u32,
        ) -> i32;
    }

    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = throttle_nv_compiler_for(std::env::var("CMAC_THROTTLE_NV_COMPILER").ok().as_deref());
        if on {
            tracing::info!("pipelines: the driver's compiler threads below normal in play (CMAC_THROTTLE_NV_COMPILER)");
        }
        on
    });
    if !on {
        return;
    }
    // At most once every 5 s while the state is the same (vodka's).
    static LAST_STATE: AtomicU8 = AtomicU8::new(u8::MAX);
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    static LAST_CHANGED: AtomicUsize = AtomicUsize::new(0);
    static START: OnceLock<Instant> = OnceLock::new();
    let now_ms = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let state = u8::from(bulk);
    let before = LAST_STATE.load(Ordering::Relaxed);
    if before == state && now_ms.saturating_sub(LAST_MS.load(Ordering::Relaxed)) < 5_000 {
        return;
    }
    LAST_MS.store(now_ms, Ordering::Relaxed);
    LAST_STATE.store(state, Ordering::Relaxed);
    // NVIDIA's modules only (the parity rule: nothing changes on another card).
    if !crate::host::host().is_some_and(|h| h.is_discrete_nvidia()) {
        return;
    }
    let module_range = |name: &std::ffi::CStr| -> Option<(usize, usize)> {
        // SAFETY: a module of this process, looked up by name; a sized record.
        unsafe {
            let module = GetModuleHandleA(name.as_ptr().cast());
            if module.is_null() {
                return None;
            }
            let mut info: MODULEINFO = std::mem::zeroed();
            if K32GetModuleInformation(GetCurrentProcess(), module, &mut info, size_of::<MODULEINFO>() as u32) == 0 {
                return None;
            }
            let base = info.lpBaseOfDll as usize;
            Some((base, base.saturating_add(info.SizeOfImage as usize)))
        }
    };
    let compiler = module_range(c"nvgpucomp64.dll");
    let driver = module_range(c"nvwgf2umx.dll");
    // This process's threads.
    // SAFETY: a snapshot of threads, closed below; a sized record.
    let ids: Vec<u32> = unsafe {
        let me = GetCurrentProcessId();
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return;
        }
        let mut ids = Vec::with_capacity(128);
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == me && entry.th32ThreadID != 0 {
                ids.push(entry.th32ThreadID);
            }
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        ids
    };
    // D3D12's background compiler threads, by the name D3D12 gives them.
    const BACKGROUND: &str = "D3D Background Thread";
    /// `ThreadQuerySetWin32StartAddress`.
    const START_ADDRESS: u32 = 9;
    let mut targets: Vec<u32> = Vec::new();
    let mut background = 0usize;
    let mut by_start: HashMap<usize, Vec<u32>> = HashMap::new();
    for id in ids {
        // SAFETY: a handle opened and closed here; the description is the
        // system's string, freed with `LocalFree`; a sized out value.
        unsafe {
            let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id);
            if handle.is_null() {
                continue;
            }
            let mut text: *mut u16 = std::ptr::null_mut();
            let mut named = false;
            if GetThreadDescription(handle, &mut text) >= 0 && !text.is_null() {
                let mut n = 0;
                while n < BACKGROUND.len() && *text.add(n) != 0 {
                    n += 1;
                }
                named = n == BACKGROUND.len()
                    && std::slice::from_raw_parts(text, n).iter().copied().eq(BACKGROUND.encode_utf16());
                LocalFree(text.cast());
            }
            if named {
                CloseHandle(handle);
                targets.push(id);
                background += 1;
                continue;
            }
            let mut start = 0usize;
            let status = NtQueryInformationThread(
                handle,
                START_ADDRESS,
                (&raw mut start).cast(),
                size_of::<usize>() as u32,
                std::ptr::null_mut(),
            );
            CloseHandle(handle);
            if status < 0 || start == 0 {
                continue;
            }
            if compiler.is_some_and(|(lo, hi)| (lo..hi).contains(&start)) {
                targets.push(id);
            } else if driver.is_some_and(|(lo, hi)| (lo..hi).contains(&start)) {
                by_start.entry(start).or_default().push(id);
            }
        }
    }
    // A pool: three or more threads from one start address in the driver.
    targets.extend(by_start.into_values().filter(|group| group.len() >= 3).flatten());
    if targets.is_empty() {
        return;
    }
    static IN_PLAY: OnceLock<i32> = OnceLock::new();
    let in_play = *IN_PLAY.get_or_init(|| nv_compiler_priority_for(std::env::var("CMAC_NV_COMPILER_PRIO").ok().as_deref()));
    let priority = if bulk { THREAD_PRIORITY_NORMAL } else { in_play };
    let mut changed = 0usize;
    for id in targets {
        // SAFETY: a handle opened and closed here, with the right to set the priority.
        unsafe {
            let handle = OpenThread(THREAD_SET_LIMITED_INFORMATION, 0, id);
            if !handle.is_null() {
                if SetThreadPriority(handle, priority) != 0 {
                    changed += 1;
                }
                CloseHandle(handle);
            }
        }
    }
    if changed > 0 && (before != state || LAST_CHANGED.swap(changed, Ordering::Relaxed) != changed) {
        tracing::info!(
            threads = changed,
            d3d_background = background,
            bulk,
            priority,
            "pipelines: the driver's compiler threads' priority set (CMAC_THROTTLE_NV_COMPILER)"
        );
    }
}

/// `CMAC_THROTTLE_NV_COMPILER` and `CMAC_NV_COMPILER_PRIO` (vodka's values;
/// 2026-12-10).
#[cfg(test)]
mod nv_compiler_tests {
    use super::{nv_compiler_priority_for, throttle_nv_compiler_for};

    #[test]
    fn off_unless_1_or_on() {
        assert!(!throttle_nv_compiler_for(None));
        assert!(!throttle_nv_compiler_for(Some("0")));
        assert!(!throttle_nv_compiler_for(Some("")));
        assert!(throttle_nv_compiler_for(Some(" 1 ")));
        assert!(throttle_nv_compiler_for(Some("ON")));
    }

    #[test]
    fn below_normal_in_play_unless_set() {
        assert_eq!(nv_compiler_priority_for(None), -1);
        assert_eq!(nv_compiler_priority_for(Some("x")), -1);
        assert_eq!(nv_compiler_priority_for(Some("-2")), -2);
        assert_eq!(nv_compiler_priority_for(Some("3")), 0);
        assert_eq!(nv_compiler_priority_for(Some("-99")), -15);
    }
}

/// Starts the workers ([`worker_count`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        // 2026-12-19: the driver cache trim before the preload has the driver
        // read its cache in (vodka 0.8.1, GPL-3.0-or-later, starts its own here:
        // `drivercache::start` in `workers`). NVIDIA cards only, as at the frame
        // line's second.
        if crate::card_is_nvidia() {
            crate::drivercache::start();
        }
        let (steady, while_held) = worker_count();
        STEADY.store(steady, Ordering::Relaxed);
        IN_HAND.lock().unwrap_or_else(|e| e.into_inner()).resize(while_held, None);
        watch_slow();
        super::guard::start(lost);
        for i in 0..while_held {
            if let Err(e) = spawn_worker(i, steady) {
                tracing::warn!(error = %e, "host pipeline workers: one not started");
            } else {
                WORKERS.fetch_add(1, Ordering::Relaxed);
                running = true;
            }
        }
        running
    })
}

/// The workers kept once the title's hold is over ([`worker_count`]'s
/// first count), for a worker started in place of one lost ([`lost`]).
static STEADY: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Starts the worker `i` (also in place of one lost, [`lost`]); those from
/// `steady` on leave when the title's hold is over ([`leaves`]).
///
/// The R5-3 merge (2026-12-07) joined upstream's worker loop (priority
/// raised by a waiter, [`boost_maker`]; extra workers while held) with ours:
/// the compiler guard (`super::guard`), what each one makes ([`making`],
/// [`watch_slow`]) and the pace of `CMAC_PLAY_COMPILE` ([`listed_made`]).
fn spawn_worker(i: usize, steady: usize) -> std::io::Result<()> {
    let mut builder = std::thread::Builder::new().name(format!("cmac-pipelines-{i}"));
    if let Some(stack) = worker_stack() {
        builder = builder.stack_size(stack);
    }
    // A preload run (`CMAC_PRELOAD`) keeps every worker on every core (MiniXS c057e8c, 2026-12-11).
    let preload_run = preload_asked(std::env::var("CMAC_PRELOAD").ok().as_deref());
    builder
        .spawn(move || {
            register_worker(i);
            super::guard::worker(i);
            // Its blobs wait for room in the writer's queue; a title
            // thread's do not (`super::blobs::keep`; from vodka 9ce1d88,
            // PR #153, 2026-12-10).
            super::blobs::waits_for_room();
            // Its lock and mark ([`PRIORITY_LOCKS`], [`BOOSTED`]); a
            // worker past them has its own, which no waiter raises by.
            let spare = (Mutex::new(()), AtomicU8::new(BOOST_NONE));
            let (lock, mark) = match (PRIORITY_LOCKS.get(i), BOOSTED.get(i)) {
                (Some(lock), Some(mark)) => (lock, mark),
                _ => (&spare.0, &spare.1),
            };
            let mut raised: Option<bool> = None;
            // Whether this worker has been moved to the spare cores ([`offload_worker`];
            // MiniXS c057e8c, 2026-12-11).
            let mut offloaded = false;
            loop {
                // (the startup compile, not the input gate: vodka b419376, 2026-12-12)
                if leaves(i, steady, startup_active()) {
                    // Its shaders being compiled are not any more (cmac's #4434,
                    // merged 2026-12-09).
                    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).done(i);
                    WORKERS.fetch_sub(1, Ordering::Relaxed);
                    return;
                }
                // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 5120b1b (#129): while
                // the bulk of the pipelines is made (the menu's hold, the render phases'
                // wait), workers past the first two wait here, with no pipeline in hand,
                // while Windows' commit headroom is low (`CMAC_PIPELINE_COMMIT_WAIT`,
                // [`wait_for_commit_headroom`]) (2026-12-10).
                // (the startup compile, not the input gate: vodka b419376, 2026-12-12)
                // (2026-12-22: and in the launcher's preparation, where it is the only guard
                // of memory the pass has: [`memory_waits_hold`].)
                if memory_waits_hold() {
                    wait_for_commit_headroom(i);
                }
                let asked = Instant::now();
                let p = next(i);
                // From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) c057e8c (v2.1.3-rc.1, its
                // issue #607), 2026-12-11: a worker kept for play moves to the spare cores
                // (Intel's E-cores, a Ryzen's second complex) once the bulk is made, so play's
                // compiles leave the title's cores to the title. Looked at once it has a pipeline
                // in hand (`next` waits for one), so it makes the first of play there too. Only
                // with `CMAC_CORES_BG=1` (off here; `cmac-hle` `placement`): otherwise the hook
                // does nothing.
                if !offloaded
                    && offload_worker(i, steady, preload_run || BEFORE_TITLE.load(Ordering::Relaxed), bulk_building())
                {
                    crate::thread_hooks::background_thread();
                    offloaded = true;
                }
                // A draw asked for it before this worker took it: raised
                // from the start, and set back after it ([`after_made`]).
                if boost_on_pop(lock, mark, &p, || set_own_thread_priority(true)) {
                    BOOSTS.fetch_add(1, Ordering::Relaxed);
                }
                // Below the title's own threads (loading, recording; the
                // lowest with `CMAC_PIPELINE_LOWEST=1`, [`lowest`]), but not
                // while it is held at its menu if asked ([`raise_in_hold`]).
                // (the startup compile, not the input gate: vodka b419376, 2026-12-12)
                let want = raised_now(startup_active(), raise_in_hold());
                raised = set_own_priority(lock, mark, raised, want, |normal| {
                    set_own_thread_priority(normal);
                });
                // In play, the driver's compiler threads it made below normal
                // too (`CMAC_THROTTLE_NV_COMPILER=1`, looked at every 5 s at
                // most; vodka abd2817, 2026-12-10).
                if !bulk_building() {
                    sync_driver_compiler_priority(false);
                }
                let began = Instant::now();
                BUSY.fetch_add(1, Ordering::Relaxed);
                making(i, Some((began, p.clone())));
                {
                    // Cleared however `make` ends: no stale maker for a
                    // waiter to raise.
                    let _making = Making::new(&p.maker, worker_id(i));
                    // A panic in it is the pipeline not made, not the end of
                    // this worker with its pipeline still counted as waiting
                    // (vodka PR #857, 22c4902, kstaff123; 2026-12-12, round 8).
                    p.make_caught();
                }
                making(i, None);
                // One the memory guard kept back is made later (`resume`,
                // 2026-12-22; two loads unless the guard ever paused).
                resume::note(&p);
                // (The pace of `CMAC_PLAY_COMPILE`, S2.3, 2026-12-07.)
                listed_made(&p);
                BUSY.fetch_sub(1, Ordering::Relaxed);
                raised = after_made(lock, mark, raised);
                let ns = |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
                WORKER_NS[0].fetch_add(ns(began - asked), Ordering::Relaxed);
                WORKER_NS[1].fetch_add(ns(began.elapsed()), Ordering::Relaxed);
                finished();
            }
        })
        .map(drop)
}

// ---- The self-tuning's siblings: a low-priority job kind under the compiler guard (2026-12-23) ----
//
// The learning plan's §5 B2 and review B §3.1: a tuned sibling is compiled where the compiler guard
// looks, so a driver compiler crash on one is caught, the variant is left out at the next start
// (`warm-bad.txt`, through `super::guard::note` under the job's key) and pinned on it (the job's
// `crashed`, which `crate::tune` turns into `BadCrashed`). One worker of its own at the lowest
// priority this pool uses (below normal), in guard slot [`SIDE_SLOT`], made at the first job and
// ended at the fence before the world ([`side_close`]): it never takes a title pipeline's worker,
// and the title's pipelines are never queued behind it. Nothing here runs unless the self-tuning
// queued a job (`crate::tune::siblings`, off on every card until its gate).

/// The compiler guard's slot of the siblings' worker (the title's workers are at most 32).
const SIDE_SLOT: usize = super::guard::SLOTS - 1;

/// One sibling to make: its key in `warm-bad.txt`, the making, and what a crash in it says.
pub(crate) struct SideJob {
    pub(crate) key: String,
    pub(crate) make: Box<dyn FnOnce() + Send>,
    pub(crate) crashed: Box<dyn FnOnce() + Send>,
}

struct Side {
    jobs: VecDeque<SideJob>,
    closed: bool,
    running: bool,
}

static SIDE: Mutex<Side> = Mutex::new(Side { jobs: VecDeque::new(), closed: false, running: false });
static SIDE_MORE: Condvar = Condvar::new();
/// The job the siblings' worker is making: its key and what a crash in it says.
static SIDE_IN_HAND: Mutex<Option<(String, Box<dyn FnOnce() + Send>)>> = Mutex::new(None);

/// Queues a sibling's making; false (and nothing queued) once the fence before the world closed it.
pub(crate) fn side_job(job: SideJob) -> bool {
    let mut side = SIDE.lock().unwrap_or_else(|e| e.into_inner());
    if side.closed {
        return false;
    }
    side.jobs.push_back(job);
    if !side.running {
        side.running = spawn_side();
    }
    SIDE_MORE.notify_one();
    true
}

/// The fence before the world: nothing more is made; the jobs still queued are dropped, and their
/// count given back (the one in hand finishes, and is refused as late by its maker).
pub(crate) fn side_close() -> usize {
    let mut side = SIDE.lock().unwrap_or_else(|e| e.into_inner());
    side.closed = true;
    let dropped = side.jobs.len();
    side.jobs.clear();
    SIDE_MORE.notify_all();
    dropped
}

fn spawn_side() -> bool {
    super::guard::start(lost);
    let mut builder = std::thread::Builder::new().name("cmac-pipelines-tune".into());
    if let Some(stack) = worker_stack() {
        builder = builder.stack_size(stack);
    }
    let spawned = builder.spawn(|| {
        super::guard::worker(SIDE_SLOT);
        super::blobs::waits_for_room();
        set_own_thread_priority(false);
        loop {
            let job = {
                let mut side = SIDE.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(job) = side.jobs.pop_front() {
                        break Some(job);
                    }
                    if side.closed {
                        side.running = false;
                        break None;
                    }
                    side = SIDE_MORE.wait(side).unwrap_or_else(|e| e.into_inner());
                }
            };
            let Some(SideJob { key, make, crashed }) = job else { return };
            if super::guard::is_bad(&key, String::new).is_some() {
                tracing::warn!(key, "self-tuning: a sibling the driver's compiler crashed on before is left out (CMAC_COMPILER_GUARD)");
                crashed();
                continue;
            }
            *SIDE_IN_HAND.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, crashed));
            // (A panic is the sibling not made, never the worker's end.)
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(make)).is_err() {
                tracing::error!("self-tuning: making a sibling panicked; it is not made");
            }
            SIDE_IN_HAND.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    });
    match spawned {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(error = %e, "self-tuning: no thread for the siblings; none is made");
            false
        }
    }
}

// ---- B2g: the graphics arm of the siblings' job kind (the learning plan's §5b, design-px §3; 2026-12-23) ----
//
// A pixel program's tuned sibling is a graphics pipeline with the stock vertex stage (the same `Arc<Shader>`), the
// stock graphics state (the same `Arc<GraphicsState>`) and only its pixel stage translated with B1's knobs. Its
// identity rows (`crate::tune::siblings::signature_row` here, `draw_row` after the build) refuse anything that a
// draw decides by besides the pixel code. Made on the siblings' worker only ([`side_job`]), under the compiler
// guard, before the fence before the world. Nothing here runs unless `CMAC_TUNE_DRAWS` (held on every card until
// Gate B-px) queued a job. Cache: NONE (a tuned translation is B1's own key, made again each run).

/// What the siblings' graphics arm makes with ([`tuned_pixel`], [`tuned_draw`]): handed at the publish hook, as
/// they need this module's own (the stage's translation and its raw sibling).
const DRAW_MAKER: crate::tune::siblings::DrawMaker = crate::tune::siblings::DrawMaker { pixel: tuned_pixel, draw: tuned_draw };

/// The pixel stage of a tuned graphics sibling: `stock`'s program translated by
/// `cmac_shader::emit::translate_amd_tuned` with `knobs`, its bindings checked against the stock translation's
/// (`super::abi`), its input and output signatures and shader flags byte-equal to the stock code's, and not the
/// stock code under another name. With the first 16 bytes of the BLAKE3 of the stock and of its code (B5's DXIL
/// rule).
fn tuned_pixel(
    stock: &Arc<Shader>,
    knobs: cmac_shader::emit::AmdKnobs,
    chain: Option<cmac_shader::emit::RewriteChain>,
) -> Result<(Arc<Shader>, [u8; 16], [u8; 16]), super::abi::Refused> {
    use super::abi::Refused;
    if stock.stage != "pixel" {
        return Err(Refused::NotStock("not a pixel stage"));
    }
    let own = stock.translated().ok_or(Refused::NotStock("no translation"))?;
    // (A replacement, a hand program among them, or another translator's code: no sibling.)
    if let Some(why) = super::abi::tuned_refusal(own.replaced, own.vodka.is_some() || own.lmb.is_some()) {
        return Err(why);
    }
    if stock.container_len() == 0 {
        return Err(Refused::NotStock("a sibling"));
    }
    let container = stock.load_container_vec().ok_or(Refused::NotStock("no container"))?;
    let mut rewrite = None;
    let variant = super::catch_translation(stock.stage, &stock.hash, false, || {
        super::translation_of(&container, |c| {
            match chain {
                // (2026-12-25, the cut plan's PO-K7: a forced rewrite chain over the knobs.)
                Some(chain) => cmac_shader::emit::translate_amd_searched(c, knobs, chain)
                    .map(|t| {
                        rewrite = Some((chain, t.outcome));
                        t.shader
                    })
                    .map_err(|e| e.refusal.words().to_owned()),
                None => cmac_shader::emit::translate_amd_tuned(c, knobs).map(|t| t.shader).map_err(|e| e.refusal.words().to_owned()),
            }
        })
    })
    .map_err(Refused::NotTranslated)?;
    if let Some(field) = super::abi::abi_difference(own, &variant) {
        return Err(Refused::Abi(field));
    }
    let stock_code = stock.dxil_bytes_for(false, false).ok_or(Refused::NotStock("no code"))?;
    if variant.host.dxil.is_empty() {
        return Err(Refused::NotTranslated("no code".to_owned()));
    }
    if *stock_code == *variant.host.dxil {
        return Err(Refused::SameAsStock);
    }
    if let Some(row) = crate::tune::siblings::signature_row(&stock_code, &variant.host.dxil) {
        return Err(Refused::Abi(row.words()));
    }
    let hash = |bytes: &[u8]| {
        let mut out = [0; 16];
        out.copy_from_slice(&blake3::hash(bytes).as_bytes()[..16]);
        out
    };
    let (orig, var) = (hash(&stock_code), hash(&variant.host.dxil));
    if let (Some((chain, outcome)), Ok(program)) = (rewrite, u64::from_str_radix(&stock.hash, 16)) {
        crate::tune::siblings::forced_chain_made(program, chain, &outcome);
    }
    Ok((Shader::raw_sibling(stock, variant), orig, var))
}

/// A tuned graphics sibling: `vertex` (the stock pipeline's own stage) and `pixel` ([`tuned_pixel`]) with the stock
/// pipeline's `state`, made as `HostPipeline::new` makes the stock one (the rectangle geometry stage inside the
/// build, as for inline_v2's pairs), under the compiler guard. `label` names it for tools and its card time.
fn tuned_draw(vertex: &Arc<Shader>, pixel: &Arc<Shader>, state: &GraphicsState, label: &str) -> Option<HostPipeline> {
    let made = {
        let _compile = super::guard::Compile::begin();
        HostPipeline::new(&[vertex.clone(), pixel.clone()], Some(state), false)
    }?;
    crate::host::name(&made.pso, || format!("{} tune {label}", pixel.hash));
    let _ = made.card_name.set(Box::leak(format!("{} ~t{label}", pixel.hash).into_boxed_str()));
    super::prebind::ahead(&made);
    Some(made)
}

/// The driver's compiler crashed under the siblings' worker, which sleeps for good: the sibling is
/// remembered in `warm-bad.txt`, pinned on its variant, and another worker takes the queue.
fn side_lost(rip: u64, address: u64) {
    let job = SIDE_IN_HAND.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((key, crashed)) = job {
        tracing::error!(
            key,
            rip = format_args!("{rip:#x}"),
            address = format_args!("{address:#x}"),
            "self-tuning: the driver's compiler crashed making a sibling; it is left out from now on (CMAC_COMPILER_GUARD)"
        );
        let _ = super::guard::note(&key, None, "crashed the compiler (a self-tuning sibling)");
        crashed();
    }
    let mut side = SIDE.lock().unwrap_or_else(|e| e.into_inner());
    side.running = !side.closed && spawn_side();
}

/// The driver's compiler crashed under the worker at `slot` (at `rip`,
/// reading or writing `address`), which sleeps for good now
/// (`CMAC_COMPILER_GUARD`, `super::guard`): its pipeline is left out and
/// remembered, whoever waits for it is told, the counts it held are given
/// back, and another worker takes its place.
fn lost(slot: usize, rip: u64, address: u64) {
    // (The self-tuning's siblings' worker, 2026-12-23: its own job and its own replacement.)
    if slot == SIDE_SLOT {
        side_lost(rip, address);
        return;
    }
    let job = IN_HAND.lock().unwrap_or_else(|e| e.into_inner()).get_mut(slot).and_then(Option::take);
    let Some((_, p)) = job else {
        return;
    };
    tracing::error!(
        pipeline = %p.key,
        shaders = ?p.shaders,
        rip = format_args!("{rip:#x}"),
        address = format_args!("{address:#x}"),
        "pipeline: the driver's compiler crashed making it; it is left out from now on, the worker is replaced (CMAC_COMPILER_GUARD)"
    );
    // (2026-12-27, c11: with the form it crashed in, so only that form is left out.)
    let programs = programs_of(&p.shaders);
    let _ = super::guard::note(&p.key.to_string(), Some(&form_of(&p.shaders)), &format!("crashed the compiler: {programs}"));
    crate::blackbox::pipeline_guard(crate::blackbox::GuardWhat::Crashed, &p.key.0, &programs, 1);
    // (Its draws and dispatches dropped from now on are counted as a skipped one's.)
    p.guard_left.store(true, Ordering::Relaxed);
    GUARD_LEFT.lock().unwrap_or_else(|e| e.into_inner()).push((p.key, programs, 0, 0));
    let _ = p.made.set(None);
    {
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b199bad (#4037): no
        // lock taken when no thread waits (2026-12-10).
        notify_done();
    }
    // (The pace of `CMAC_PLAY_COMPILE` is given its place back, S2.3,
    // 2026-12-07.)
    listed_made(&p);
    BUSY.fetch_sub(1, Ordering::Relaxed);
    finished();
    if let Err(e) = spawn_worker(slot, STEADY.load(Ordering::Relaxed)) {
        WORKERS.fetch_sub(1, Ordering::Relaxed);
        tracing::warn!(error = %e, "host pipeline workers: the lost one not replaced");
    }
}

/// What each worker is making and since when ([`watch_slow`]).
static IN_HAND: Mutex<Vec<Option<(Instant, Arc<Pending>)>>> = Mutex::new(Vec::new());

fn making(worker: usize, now: Option<(Instant, Arc<Pending>)>) {
    if let Some(slot) = IN_HAND.lock().unwrap_or_else(|e| e.into_inner()).get_mut(worker) {
        *slot = now;
    }
}

/// Says a pipeline a worker has been making for 30 s, with its shaders and
/// this process's commit, and again at 60, 120 s and so on. On an RTX 5070
/// Ti (2026-12-05) a few of the title's pipelines held NVIDIA's compiler
/// while the process's commit rose to the system's limit (~130 GB in four
/// minutes, with one pipeline left to make), and nothing named them; a
/// pipeline named here can be left out (`CMAC_LEAVE_OUT=<shader hash>`).
fn watch_slow() {
    let spawned = std::thread::Builder::new().name("cmac-pipelines-slow".into()).spawn(|| {
        // Per worker: the making last seen, and the age that is said next.
        let mut said: Vec<Option<(Instant, Duration)>> = Vec::new();
        // The pipelines already taken as hung (their form is read once).
        let mut hung: std::collections::HashSet<PipelineKey> = std::collections::HashSet::new();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let now: Vec<Option<(Instant, Arc<Pending>)>> = IN_HAND.lock().unwrap_or_else(|e| e.into_inner()).clone();
            said.resize(now.len(), None);
            for (worker, entry) in now.iter().enumerate() {
                let Some((began, p)) = entry else {
                    said[worker] = None;
                    continue;
                };
                let next = said[worker].get_or_insert((*began, Duration::from_secs(30)));
                if next.0 != *began {
                    *next = (*began, Duration::from_secs(30));
                }
                let age = began.elapsed();
                // (2026-12-27, c11: noted with the form it hung in, so only that form is left out.)
                if super::guard::on() && age >= super::guard::hang_limit() && hung.insert(p.key) {
                    let form = form_of(&p.shaders);
                    let programs = programs_of(&p.shaders);
                    if super::guard::note(&p.key.to_string(), Some(&form), &format!("hung the compiler for {} s: {programs}", age.as_secs())) {
                        tracing::error!(
                            s = age.as_secs(),
                            pipeline = %p.key,
                            shaders = %programs,
                            form,
                            "pipeline: the driver's compiler is taken as HUNG on it; this form of it is left out from the next \
                             start (CMAC_COMPILER_GUARD)"
                        );
                        crate::blackbox::pipeline_guard(crate::blackbox::GuardWhat::Hung, &p.key.0, &programs, age.as_secs());
                    }
                }
                if age >= next.1 {
                    next.1 *= 2;
                    tracing::warn!(
                        s = age.as_secs(),
                        worker,
                        commit_gb = process_commit_gb(),
                        shaders = ?p.shaders,
                        graphics = p.graphics.is_some(),
                        "pipeline: still being made"
                    );
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread to watch for slow ones");
    }
}

/// This process's commit (private bytes), in whole GB.
fn process_commit_gb() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PagefileUsage as u64 >> 30
}

/// Whether the workers run at normal priority while the title is held at
/// its menu ([`holding_input`]), and below normal only from then on.
/// `CMAC_PIPELINE_HOLD_PRIORITY=normal|below`.
fn raise_in_hold() -> bool {
    static RAISE: OnceLock<bool> = OnceLock::new();
    *RAISE.get_or_init(|| parse_raise_in_hold(std::env::var("CMAC_PIPELINE_HOLD_PRIORITY").ok().as_deref()))
}

fn parse_raise_in_hold(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("normal" | "1") => true,
        Some("below" | "below_normal" | "0") => false,
        _ => RAISE_IN_HOLD_DEFAULT,
    }
}

const RAISE_IN_HOLD_DEFAULT: bool = false;

/// Whether a worker runs at normal priority for the pipeline it makes next.
fn raised_now(holding: bool, raise_in_hold: bool) -> bool {
    holding && raise_in_hold
}

/// Workers a waiting thread can raise ([`boost_maker`]); any past these
/// keep their own priority throughout.
const BOOSTABLE: usize = 64;

/// Each worker's thread, duplicated with only the rights to set and read
/// its priority ([`register_worker`]); 0 before it starts or if that
/// failed. Never closed: a waiter may hold one it just read, and a closed
/// handle's value can be reused for another object; a thread that left
/// keeps a valid handle its priority calls fail on.
static WORKER_HANDLES: [AtomicUsize; BOOSTABLE] = [const { AtomicUsize::new(0) }; BOOSTABLE];

/// Boost state per worker in [`BOOSTED`]: unboosted, provisionally
/// checking ownership under [`PRIORITY_LOCKS`], or raised to normal priority.
/// Separating `BOOST_CHECKING` from `BOOST_RAISED` keeps `after_made`
/// lock-free when unboosted without letting a stale waiter's provisional
/// check make a live waiter (or `boost_on_pop`) skip raising on its
/// lock-free fast path.
const BOOST_NONE: u8 = 0;
const BOOST_CHECKING: u8 = 1;
const BOOST_RAISED: u8 = 2;

/// Workers raised to normal priority by a thread waiting for the pipeline
/// they make ([`boost_maker`]), until they set themselves back
/// ([`after_made`]). Set and cleared only under the worker's lock
/// ([`PRIORITY_LOCKS`]); read without it only to skip taking it.
static BOOSTED: [AtomicU8; BOOSTABLE] = [const { AtomicU8::new(BOOST_NONE) }; BOOSTABLE];

/// Taken around each change of worker `i`'s priority and of its mark in
/// [`BOOSTED`], by the worker and by the threads that raise it: every
/// priority call on one worker is ordered by it, so a worker never sets
/// itself back over a raise it has not seen, and a raise never lands after
/// the worker is done with the pipeline it was for. Not taken by a worker
/// whose priority stays as it knows it, nor by a waiter that finds it marked.
static PRIORITY_LOCKS: [Mutex<()>; BOOSTABLE] = [const { Mutex::new(()) }; BOOSTABLE];

/// Worker `i`'s id in [`Pending::maker`]: its index plus one.
fn worker_id(i: usize) -> u32 {
    u32::try_from(i + 1).unwrap_or(u32::MAX)
}

/// Sets the calling worker's own priority: normal, or below normal.
/// Whether it was set.
fn set_own_thread_priority(normal: bool) -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };
    // (Below normal is the lowest with `CMAC_PIPELINE_LOWEST=1`, ours,
    // [`lowest`]; kept in the R5-3 merge, 2026-12-07.)
    let priority = if normal {
        THREAD_PRIORITY_NORMAL
    } else if lowest() {
        windows_sys::Win32::System::Threading::THREAD_PRIORITY_LOWEST
    } else {
        THREAD_PRIORITY_BELOW_NORMAL
    };
    // SAFETY: a plain call on our own thread's pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), priority) != 0 }
}

/// Keeps worker `i`'s thread handle for [`boost_maker`] (on the worker's own thread).
fn register_worker(i: usize) {
    use windows_sys::Win32::Foundation::{DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_LIMITED_INFORMATION,
    };
    let Some(slot) = WORKER_HANDLES.get(i) else { return };
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: duplicates this thread's pseudo handle into a real one, for
    // this process, with no options.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentThread(),
            GetCurrentProcess(),
            &mut handle,
            THREAD_SET_LIMITED_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION,
            0,
            0,
        )
    } != 0;
    if duplicated {
        slot.store(handle as usize, Ordering::Release);
    } else {
        tracing::debug!(worker = i, "host pipeline workers: no handle to raise one by, waits on it are not boosted");
    }
}

/// The worker a thread waiting for a pipeline raises: the one making it
/// (`maker`, its index plus one, [`Pending::maker`]), unless it is made or
/// past [`BOOSTABLE`].
fn boost_target(maker: u32, made: bool) -> Option<usize> {
    let i = usize::try_from(maker).ok()?.checked_sub(1)?;
    (!made && i < BOOSTABLE).then_some(i)
}

/// Raises a worker (`raise`) and marks it raised (`mark`), under its lock
/// (`lock`), if it is not marked yet and still makes the pipeline the raise
/// is for (`still_making`): whether it raised it. A `raise` that fails
/// (false) leaves it unmarked. Once at most, never retried: the worker
/// clears the mark and sets itself back only under the same lock
/// ([`after_made`], [`set_own_priority`]), so no raise lands unmarked after
/// it set itself back, and none outlasts the pipeline it was for.
///
/// `BOOST_CHECKING` is stored before `still_making` looks, as the worker
/// gives the pipeline up ([`Making`]) before it looks at the mark
/// ([`after_made`]), all sequentially consistent: either the worker sees
/// `!= BOOST_NONE` and waits for the lock to clear it, or `still_making`
/// sees the pipeline given up and the mark returns to `BOOST_NONE` with no
/// raise. Because the lock-free fast path only skips on `BOOST_RAISED`, a
/// stale waiter checking an already-finished pipeline never causes a
/// concurrent live waiter or `boost_on_pop` to skip raising.
fn raise_marked(
    lock: &Mutex<()>,
    mark: &AtomicU8,
    still_making: impl FnOnce() -> bool,
    raise: impl FnOnce() -> bool,
) -> bool {
    if mark.load(Ordering::Acquire) == BOOST_RAISED {
        return false;
    }
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    if mark.load(Ordering::Relaxed) == BOOST_RAISED {
        return false;
    }
    mark.store(BOOST_CHECKING, Ordering::SeqCst);
    if still_making() && raise() {
        mark.store(BOOST_RAISED, Ordering::SeqCst);
        return true;
    }
    mark.store(BOOST_NONE, Ordering::SeqCst);
    false
}

/// A worker's priority as it knows it (`raised`, [`raised_now`]) after a
/// pipeline: forgotten if a waiter raised it meanwhile (`mark`), so the
/// worker sets it again before its next pipeline. Waiters only raise; only
/// the worker lowers itself. Its lock (`lock`) is taken only when
/// `mark != BOOST_NONE`.
fn after_made(lock: &Mutex<()>, mark: &AtomicU8, raised: Option<bool>) -> Option<bool> {
    if mark.load(Ordering::SeqCst) == BOOST_NONE {
        return raised;
    }
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    if mark.swap(BOOST_NONE, Ordering::SeqCst) == BOOST_RAISED { None } else { raised }
}

/// Sets a worker's own priority (`set`, normal if true) to `want` for its
/// next pipeline, unless it has it already as it knows it (`raised`), or a
/// waiter raised it (`mark`): raised, it stays so until [`after_made`].
/// The priority it knows then. Under its lock (`lock`) only to change it,
/// so no waiter's raise falls between the look at the mark and the change.
fn set_own_priority(
    lock: &Mutex<()>,
    mark: &AtomicU8,
    raised: Option<bool>,
    want: bool,
    set: impl FnOnce(bool),
) -> Option<bool> {
    if raised == Some(want) {
        return raised;
    }
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    if mark.load(Ordering::Relaxed) == BOOST_RAISED {
        return raised;
    }
    set(want);
    Some(want)
}

/// Raises a worker that just took `p` ([`Queue::pop`]) itself (`raise`), if
/// a draw asked for `p` before ([`ready`] marks the ask before it queues it,
/// under the queue's lock): whether it did ([`raise_marked`]). A thread that
/// waits for `p` and looks at its maker later ([`boost_maker`]) finds it
/// marked and leaves it.
fn boost_on_pop(lock: &Mutex<()>, mark: &AtomicU8, p: &Pending, raise: impl FnOnce() -> bool) -> bool {
    p.asked.load(Ordering::Relaxed) != u64::MAX && raise_marked(lock, mark, || true, raise)
}

/// Raises the worker making `p` (`raise`, given its index), through its
/// lock and mark in `locks` and `marks` ([`raise_marked`]): whether it did.
/// Its maker is looked at again under the lock, so a worker that finished
/// `p` or gave it up to another meanwhile is left as it is.
fn boost_maker_in(p: &Pending, locks: &[Mutex<()>], marks: &[AtomicU8], raise: impl FnOnce(usize) -> bool) -> bool {
    let target = || boost_target(p.maker.load(Ordering::SeqCst), p.made.get().is_some());
    let Some(i) = target() else { return false };
    let (Some(lock), Some(mark)) = (locks.get(i), marks.get(i)) else { return false };
    raise_marked(lock, mark, || target() == Some(i), || raise(i))
}

/// Raises the worker making `p` to normal priority, for a thread that waits
/// for it: a below-normal worker is otherwise preempted by the title's own
/// threads while the title's render thread waits on it (priority
/// inversion). Once per worker until it sets itself back ([`after_made`]);
/// never one that is done with `p` ([`boost_maker_in`]).
fn boost_maker(p: &Pending) {
    let raised = boost_maker_in(p, &PRIORITY_LOCKS, &BOOSTED, |i| {
        let handle = WORKER_HANDLES[i].load(Ordering::Acquire);
        // SAFETY: a handle of ours with the right to set the priority, never closed.
        handle != 0
            && unsafe {
                use windows_sys::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY_NORMAL};
                SetThreadPriority(handle as windows_sys::Win32::Foundation::HANDLE, THREAD_PRIORITY_NORMAL) != 0
            }
    });
    if raised {
        BOOSTS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Workers raised by a waiting thread ([`boost_maker`]), since the start.
static BOOSTS: AtomicU64 = AtomicU64::new(0);

/// Gives up a pipeline's maker (`slot`, [`Pending::maker`]) when the worker
/// whose id it holds (`id`, [`worker_id`]) is done with it, however
/// [`Pending::make`] ends. Left to another worker that took it since: one
/// released unasked ([`Pending::release_if_unasked`]) can be asked for,
/// queued and taken again before the worker that released it gets here.
struct Making<'a> {
    slot: &'a AtomicU32,
    id: u32,
}

impl<'a> Making<'a> {
    fn new(slot: &'a AtomicU32, id: u32) -> Self {
        Self { slot, id }
    }
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        // Sequentially consistent, before the worker looks at its mark
        // ([`raise_marked`]).
        let _ = self.slot.compare_exchange(self.id, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// The workers' time since the start, in ns: waiting for a pipeline to
/// make, and making them (of which the translations' and the host's are
/// `TRANSLATION_NS` and the blobs' counts). Read by [`say_drained`].
static WORKER_NS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The most pipelines waiting at once since the start: never reset, unlike
/// [`PEAK`] ([`say_drained`]); said when the hold ends ([`progress`]).
static HOLD_PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: the "host pipelines: all made" line, after
/// a batch of 10 or more.
fn say_drained() {
    use super::blobs::{LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        let (from_blob, compiled) = super::blobs::in_play_counts();
        tracing::debug!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed),
            created_in_play = from_blob.n + compiled.n,
            created_in_play_from_blob = from_blob.n,
            from_blob_driver_ms = format_args!("{:.1}", from_blob.total_ms),
            from_blob_longest_ms = format_args!("{:.1}", from_blob.longest_ms),
            created_in_play_compiled = compiled.n,
            compiled_driver_ms = format_args!("{:.1}", compiled.total_ms),
            compiled_longest_ms = format_args!("{:.1}", compiled.longest_ms),
            blocked_ms_total = format_args!("{:.3}", blocked_ms()),
            kept_for_draws = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
            kept_compute = KEPT_COMPUTE.load(Ordering::Relaxed),
            released_unasked = RELEASED.load(Ordering::Relaxed),
            not_made_blob_on_disk = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            lasting_waits_kept = KEPT[0].load(Ordering::Relaxed),
            lasting_waits_lost = KEPT[1].load(Ordering::Relaxed),
            lasting_wait_ms = KEPT_MS.load(Ordering::Relaxed),
            created_graphics = CREATED[0].load(Ordering::Relaxed),
            created_compute = CREATED[1].load(Ordering::Relaxed),
            short_wait_episodes = SHORT[0].load(Ordering::Relaxed),
            short_wait_episode_ms = SHORT[1].load(Ordering::Relaxed),
            watchdog_feeds = FEEDS.load(Ordering::Relaxed),
            left_out_as_crashed_before = super::guard::skipped(),
            resident_gb = format_args!("{:.1}", crate::host::private_resident() as f64 / 1e9),
            workers_waiting_s = WORKER_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            workers_making_s = WORKER_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            translating_s = super::TRANSLATION_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            waiting_for_translations_s =
                super::TRANSLATION_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            // (`CMAC_PLAY_COMPILE`, S2.3, 2026-12-07: listed ones made in play, and over how long.)
            made_in_play = ?super::play_compile::made_so_far(),
            "host pipelines: all made"
        );
    }
}

/// Breakable-glass alpha prepass pixel shader that crashes AMD's `amdxc64`
/// shader compiler on RX 9060 XT / 9070 XT (RDNA 3/4). Skipped automatically
/// on AMD GPUs unless `CMAC_AMD_GLASS_PREPASS=1`.
const AMD_GLASS_PREPASS: &str = "cad3ecfdcdcf2a7d";

/// Parses `CMAC_LEAVE_OUT` hashes (with an optional `0x` prefix) and invalid entries.
fn parse_leave_out(value: Option<&str>) -> (Vec<String>, Vec<String>) {
    let mut hashes = Vec::new();
    let mut invalid = Vec::new();
    for raw in value.unwrap_or_default().split(',') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let hash = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .unwrap_or(token)
            .to_ascii_lowercase();
        if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            if !hashes.contains(&hash) {
                hashes.push(hash);
            }
        } else {
            invalid.push(token.to_owned());
        }
    }
    (hashes, invalid)
}

/// Shader hashes whose pipelines are skipped via `CMAC_LEAVE_OUT=<hash>[,...]`.
fn leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        let value = std::env::var("CMAC_LEAVE_OUT").ok();
        let (hashes, invalid) = parse_leave_out(value.as_deref());
        if !invalid.is_empty() {
            tracing::warn!(
                invalid = ?invalid,
                valid = hashes.len(),
                "CMAC_LEAVE_OUT ignored invalid shader hash entries"
            );
        }
        hashes
    })
}

fn amd_glass_left_out(shaders: &[Arc<Shader>]) -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    if *KEEP.get_or_init(|| std::env::var_os("CMAC_AMD_GLASS_PREPASS").is_some_and(|v| v == "1")) {
        return false;
    }
    static IS_AMD: OnceLock<bool> = OnceLock::new();
    let is_amd = *IS_AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()));
    is_amd && shaders.iter().any(|s| s.hash.eq_ignore_ascii_case(AMD_GLASS_PREPASS))
}

/// Mesh program at whose `DispatchMesh` AMD's RX 9000 driver lost the device (a page fault,
/// 0x887A0006): every GPU crash record with breadcrumbs from an RX 9000 card that stopped at
/// one of two programs stopped at this one or at [`AMD_MESH_ASKED`] (larp-amd issue 65 on an
/// RX 9060 XT, at the gun shop; also the boat mission and mission cutscenes). From larp-amd
/// (iceboerg00/larp-amd, GPL-3.0-or-later) a8ec6b5, by larp-amd-fix (2026-12-10); see
/// [`amd_leave_out`] for when it is left out here.
const AMD_MESH_RX9000: &str = "06a8af4c912176a2";

/// The other mesh program such records stopped at (larp-amd issue 68 on an RX 9070 XT). Fewer
/// reports: left out only when `CMAC_AMD_LEAVE_OUT` names it.
const AMD_MESH_ASKED: &str = "4cc64e0e379e2541";

/// The programs `CMAC_AMD_LEAVE_OUT` leaves out on an AMD card: unset or `default`,
/// [`AMD_MESH_RX9000`] on an RX 9000 card and none on others; `off` (or `0`, `none`), none; else
/// a list of `default`, `on` (or `1`: that program on any AMD card, an RX 7000 too) and
/// 16-digit hashes, as `default,4cc64e0e379e2541`. A list without `default` replaces it.
///
/// From larp-amd a8ec6b5, with its default (2026-12-10), which Mudskipper's AMD engine has
/// too (`MUD_AMD_LEAVE_OUT`), so the two engines treat an RX 9000 card alike. What it costs is
/// what that mesh program draws; `off` draws it. The same program's device loss on RX 7000
/// went away with the first-lane heap index read (larp-amd b5dd532, its issue 247), which is
/// on for every AMD card here (`CMAC_HEAP_FIRST_LANE`), so `off` is worth a try on an RX 9000.
fn amd_leave_out_list(value: Option<&str>, rx9000: bool) -> Vec<String> {
    let value = value.map(str::trim).filter(|v| !v.is_empty()).unwrap_or("default");
    if matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "none") {
        return Vec::new();
    }
    let mut list = Vec::new();
    for token in value.split(',').map(|t| t.trim().to_ascii_lowercase()) {
        let add = match token.as_str() {
            "default" if rx9000 => AMD_MESH_RX9000.to_owned(),
            "default" => continue,
            "on" | "1" => AMD_MESH_RX9000.to_owned(),
            h if h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()) => token,
            _ => continue,
        };
        if !list.contains(&add) {
            list.push(add);
        }
    }
    list
}

/// [`amd_leave_out_list`] for this host: none on a card that is not AMD's. Said once in the
/// log where it leaves anything out.
fn amd_leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        let Some(host) = crate::host::host().filter(|h| h.is_amd()) else {
            return Vec::new();
        };
        // 2026-12-22 (one engine for both makers): an RX 7000 too, as larp-more-better leaves it
        // out on RDNA 3 and 4 (the audit of 2026-12-22); `CMAC_AMD_LEAVE_OUT=off` draws it.
        let rdna3_or_4 = matches!(host.amd_generation(), Some(crate::amdgen::AmdGen::Rdna3 | crate::amdgen::AmdGen::Rdna4));
        let list = amd_leave_out_list(std::env::var("CMAC_AMD_LEAVE_OUT").ok().as_deref(), rdna3_or_4);
        if !list.is_empty() {
            tracing::info!(
                rdna3_or_4,
                "pipelines left out on this AMD card (their draws and dispatches are skipped; CMAC_AMD_LEAVE_OUT): {}",
                list.iter().map(|h| format!("{h} ({})", amd_leave_out_why(h))).collect::<Vec<_>>().join("; ")
            );
        }
        list
    })
}

/// Why [`amd_leave_out`] leaves `hash` out, for the log.
fn amd_leave_out_why(hash: &str) -> &'static str {
    match hash {
        AMD_MESH_RX9000 => {
            "AMD: the RX 9000 driver lost the device at this mesh program's dispatch; left out on RX 7000 too since 2026-12-22 (CMAC_AMD_LEAVE_OUT=off draws it)"
        }
        AMD_MESH_ASKED => "AMD: named in CMAC_AMD_LEAVE_OUT (mesh program of a second crash record)",
        _ => "AMD: named in CMAC_AMD_LEAVE_OUT",
    }
}

fn left_out(shaders: &[Arc<Shader>]) -> Option<&'static str> {
    if !leave_out().is_empty() && shaders.iter().any(|s| leave_out().contains(&s.hash)) {
        return Some("named in CMAC_LEAVE_OUT");
    }
    // (`CMAC_AMD_LEAVE_OUT`, larp-amd a8ec6b5, 2026-12-10: nothing unless asked.)
    if let Some(s) = shaders.iter().find(|s| amd_leave_out().iter().any(|h| s.hash.eq_ignore_ascii_case(h))) {
        return Some(amd_leave_out_why(&s.hash.to_ascii_lowercase()));
    }
    if amd_glass_left_out(shaders) {
        return Some("AMD amdxc64 breakable-glass prepass crash workaround (CMAC_AMD_GLASS_PREPASS=1 keeps it)");
    }
    None
}

/// `CMAC_PRELOAD=1` (off unless set): the run only makes the pipelines the
/// list of earlier runs names, then leaves before any input, once the
/// list and the blobs are on disk; the next start finds them all and its
/// hold at the menu is short. `CMAC_PRELOAD_FLUSH_S` (default 120): how long
/// it waits at most for the blob writer before leaving.
fn preload_done(made: u64) {
    // 2026-12-15: discovery and the headless pass use one completion rule.
    println!("PROGRESS flush");
    finish_preload();
    tracing::info!(made, "pipelines: preload done, leaving");
    crate::tune::end_clean();
    std::process::exit(0);
}

/// 2026-12-15: distinguish a complete pass from a retry. The launcher
/// already limits passes and checks both exit code and the current log.
pub fn finish_preload() {
    let limit = Duration::from_secs(flush_limit_s(std::env::var("CMAC_PRELOAD_FLUSH_S").ok().as_deref()));
    let (listed, made, total) = preload_counts();
    let saved = super::blobs::finish_preload(limit);
    if !saved || !listed || made < total || LISTED_FAILED.load(Ordering::Acquire) {
        tracing::warn!(made, total, saved, listed, "pipeline preparation incomplete, keeping progress for the next pass");
        std::process::exit(2);
    }
    // 2026-12-22. The clean-up of old files, unless it is off (`CMAC_CACHE_GC`,
    // `0`): only here, with everything of this run on disk, no world and none
    // to come (the run leaves). `listed` is true here, so the count of those
    // not queued is the final one.
    if !entered_world() {
        crate::cache_gc::after_preparation(
            LISTED_NOT_QUEUED.load(Ordering::Acquire),
            super::manifest::known,
            super::manifest::cleaned,
        );
    }
}

const PRELOAD_FLUSH_S: u64 = 120;

/// Whether `CMAC_PRELOAD`'s value asks for a preload run, which leaves
/// before any input: only `1` (or `on`, `true`, `yes`), case and
/// surrounding whitespace ignored. Anything else, empty and `0 ` (cmd
/// keeps the space in `set CMAC_PRELOAD=0 && ...`) among them, is a
/// normal run.
fn preload_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// `CMAC_PRELOAD_FLUSH_S`'s value in seconds, [`PRELOAD_FLUSH_S`] when unset or not a number.
fn flush_limit_s(value: Option<&str>) -> u64 {
    value.and_then(|s| s.trim().parse().ok()).unwrap_or(PRELOAD_FLUSH_S)
}

// 2026-12-15: completion now follows a FIFO acknowledgement in blobs.rs,
// replacing the grace sleep. Timeout and disconnection are tested there.
#[cfg(test)]
mod tests {
    use super::*;

    /// `CMAC_PRELOAD_RDNA4_CAP` (2026-12-11, after MiniXS c7ae275's test; Androtim/MiniXS,
    /// GPL-3.0-or-later): 4 on a native Windows RDNA 4 card unless set; nothing elsewhere.
    #[test]
    fn rdna4_caps_the_workers_at_four_unless_set() {
        assert_eq!(rdna4_worker_cap(None, true), Some(RDNA4_WORKERS));
        assert_eq!(rdna4_worker_cap(Some(""), true), Some(4));
        assert_eq!(rdna4_worker_cap(Some("6"), true), Some(6));
        assert_eq!(rdna4_worker_cap(Some("99"), true), Some(32));
        assert_eq!(rdna4_worker_cap(Some("lots"), true), Some(4));
        assert_eq!(rdna4_worker_cap(Some("0"), true), None);
        assert_eq!(rdna4_worker_cap(Some("off"), true), None);
        // Another card (RDNA 2 and 3, NVIDIA, Intel, or Wine): never capped.
        assert_eq!(rdna4_worker_cap(None, false), None);
        assert_eq!(rdna4_worker_cap(Some("2"), false), None);
    }

    /// `CMAC_PIPELINE_COMMIT_WAIT` (from vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) 5120b1b, #129; 2026-12-10): the first two workers
    /// never wait; the others start under 4 GiB of headroom and go on over 6.
    #[test]
    fn workers_past_two_wait_for_commit_headroom_with_a_gap() {
        const GIB: u64 = 1 << 30;
        for worker in [0, 1] {
            assert!(!waits_for_commit(worker, 0, false));
            assert!(!waits_for_commit(worker, 0, true));
        }
        assert!(waits_for_commit(2, 3 * GIB, false));
        assert!(!waits_for_commit(2, 4 * GIB, false));
        assert!(!waits_for_commit(5, 5 * GIB, false));
        // Once waiting, until the headroom is back over 6 GiB.
        assert!(waits_for_commit(5, 5 * GIB, true));
        assert!(!waits_for_commit(5, 6 * GIB, true));
    }

    /// `CMAC_WARM_SKIP_RT` (S2.5, 2026-12-07): a program is told as tracing
    /// rays by its container's SFI0 ray tracing tier 1.1 bit alone.
    #[test]
    fn programs_that_trace_rays_are_told() {
        // A container of one part, SFI0, with `flags`.
        let container = |flags: u64| {
            let mut c = b"DXBC".to_vec();
            c.extend([0u8; 16]);
            c.extend(1u16.to_le_bytes());
            c.extend(0u16.to_le_bytes());
            c.extend(52u32.to_le_bytes());
            c.extend(1u32.to_le_bytes());
            c.extend(36u32.to_le_bytes());
            c.extend(b"SFI0");
            c.extend(8u32.to_le_bytes());
            c.extend(flags.to_le_bytes());
            c
        };
        assert!(traces_rays(&container(0x10_0000)));
        assert!(traces_rays(&container(0x10_0000 | 0x400_0000)));
        assert!(!traces_rays(&container(0x400_0000)));
        assert!(!traces_rays(b"not a container"));
    }

    #[test]
    fn a_paused_guard_is_sampled_with_every_retention_setting_off() {
        assert!(commit_sample_wanted(false, false, true));
        assert!(!commit_sample_wanted(false, false, false));
        assert!(commit_sample_wanted(true, false, false));
        assert!(commit_sample_wanted(false, true, false));
    }

    #[test]
    fn the_page_file_query_runs_once_per_interval_however_often_it_is_asked() {
        let cell = Mutex::new(None);
        let reads = std::cell::Cell::new(0u32);
        let read = || {
            reads.set(reads.get() + 1);
            u64::from(reads.get()) << 30
        };
        let start = Instant::now();
        let every = Duration::from_secs(30);
        // 1,000 stride checks inside one interval: one query.
        for k in 0..1000u64 {
            assert_eq!(
                cached(&cell, start + Duration::from_millis(k * 20), every, read),
                1 << 30
            );
        }
        assert_eq!(reads.get(), 1);
        // Due again at the interval: read once more, then kept.
        assert_eq!(cached(&cell, start + every, every, read), 2 << 30);
        assert_eq!(
            cached(&cell, start + every + Duration::from_secs(1), every, read),
            2 << 30
        );
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn the_world_load_marks_at_most_its_cap_and_none_when_commit_is_low() {
        assert!(world_load_may_mark(0, false));
        assert!(world_load_may_mark(WORLD_LOAD_MAX - 1, false));
        assert!(!world_load_may_mark(WORLD_LOAD_MAX, false));
        assert!(!world_load_may_mark(0, true));
    }

    #[test]
    fn warm_kind_separates_reuse_from_a_cold_rebuild() {
        // Nothing compiled and nothing loaded: either a cold rebuild with
        // nothing done yet, or a fully manifest-warm start.
        assert_eq!(warm_kind(0, 0, 0), WarmKind::ColdRebuild);
        assert_eq!(warm_kind(0, 88_000, 0), WarmKind::ManifestSkip);
        assert_eq!(warm_kind(0, 1, 0), WarmKind::ManifestSkip);
        assert_eq!(warm_kind(5, 88_000, 0), WarmKind::WarmReuse);
        assert_eq!(warm_kind(0, 0, 88_000), WarmKind::ColdRebuild);
        assert_eq!(warm_kind(0, 2, 88_000), WarmKind::ColdRebuild);
        // A quarter of all completed pipelines (loaded + compiled) is warm;
        // one in five is not, even though it is one load per four compiles.
        assert_eq!(warm_kind(1, 0, 3), WarmKind::WarmReuse);
        assert_eq!(warm_kind(1, 0, 4), WarmKind::ColdRebuild);
        assert_eq!(warm_kind(1, 0, 5), WarmKind::ColdRebuild);
        assert_eq!(warm_kind(88_000, 0, 0), WarmKind::WarmReuse);
        assert_eq!(warm_kind(88_000, 0, 4_000), WarmKind::WarmReuse);
        assert_eq!(warm_kind(u64::MAX, 0, 0), WarmKind::WarmReuse);
        assert_eq!(warm_kind(u64::MAX, u64::MAX, u64::MAX), WarmKind::WarmReuse);
    }

    #[test]
    fn warm_report_keeps_loads_separate_from_skipped_entries() {
        // Successful blob loads with few compiles are warm reuse.
        let warm = WarmReport::new(880, 1, 20);
        assert_eq!((warm.loaded, warm.skipped, warm.compiled), (880, 1, 20));
        assert_eq!(warm.kind, WarmKind::WarmReuse);
        assert_eq!(
            warm.message(),
            "pipelines: warm start reusing 880 blobs, 20 made without (warm reuse); 1 already on disk and skipped"
        );

        // Many entries on disk, nothing made and nothing loaded: the best
        // possible warm start, not the cold rebuild this line exists to flag.
        let skipped_only = WarmReport::new(0, 88_000, 0);
        assert_eq!(skipped_only.kind, WarmKind::ManifestSkip);
        assert_eq!(
            skipped_only.message(),
            "pipelines: warm start reusing 0 blobs, 0 made without (manifest skip); 88000 already on disk and skipped"
        );

        // No loads and many compiles is a cold rebuild.
        let cold = WarmReport::new(0, 2, 88_000);
        assert_eq!((cold.loaded, cold.skipped, cold.compiled), (0, 2, 88_000));
        assert_eq!(cold.kind, WarmKind::ColdRebuild);
        assert_eq!(
            cold.message(),
            "pipelines: warm start reusing 0 blobs, 88000 made without (cold rebuild); 2 already on disk and skipped"
        );
    }

    #[test]
    fn warm_start_waits_for_the_listed_scan_before_any_verdict() {
        // `made` can be nonzero before `listed()` publishes its queue, and
        // the 30 s due branch must not classify those partial counters.
        assert!(!should_say_warm_start(true, 10, false, true, false, false));
        assert!(!should_say_warm_start(true, 10, false, false, true, false));
        // Once the list is published, the first drain or the 30 s tick says it.
        assert!(should_say_warm_start(true, 10, true, true, false, false));
        assert!(should_say_warm_start(true, 10, true, false, true, false));
        // Only once at the first drain, and never without work or the hold.
        assert!(!should_say_warm_start(true, 10, true, false, true, true));
        assert!(!should_say_warm_start(true, 10, true, false, false, false));
        assert!(!should_say_warm_start(false, 10, true, true, false, false));
        assert!(!should_say_warm_start(true, 0, true, true, true, false));
    }

    #[test]
    fn a_warmed_pipeline_is_queued_again_only_for_the_world_load() {
        assert!(!queue_skips_warmed(false, false));
        assert!(!queue_skips_warmed(false, true));
        assert!(queue_skips_warmed(true, false));
        assert!(!queue_skips_warmed(true, true));
    }

    #[test]
    fn world_load_window_needs_the_detour_and_closes() {
        let ended = 10_000;
        // Open: detour placed, hold over, phases not built, within the window.
        assert!(in_world_load(true, false, false, ended, ended + 5_000));
        // No detour (no hook for this build, or not placed): never opens.
        assert!(!in_world_load(false, false, false, ended, ended + 5_000));
        // Still at the menu's hold, or the hold never ended.
        assert!(!in_world_load(true, true, false, ended, ended + 5_000));
        assert!(!in_world_load(true, false, false, 0, 5_000));
        // The render phases are built: closed.
        assert!(!in_world_load(true, false, true, ended, ended + 5_000));
        // Past the time limit: closed.
        assert!(in_world_load(true, false, false, ended, ended + WORLD_LOAD_WINDOW_MS - 1));
        assert!(!in_world_load(true, false, false, ended, ended + WORLD_LOAD_WINDOW_MS));
    }

    #[test]
    fn asked_workers_names_the_modes_and_clamps_a_number() {
        // 2026-12-11 (round 3 upstream sync): upstream #4925's test of its
        // `asked_workers`, on this tree's `requested_workers` with memory enough
        // that no mode is capped (the cap has its own test below).
        let asked = |value: Option<&str>| value.and_then(|v| requested_workers(v, 16, Some(255))).map(|(n, _)| n);
        assert_eq!(asked(Some("low")), Some(4));
        assert_eq!(asked(Some(" LOW ")), Some(4));
        assert_eq!(asked(Some("medium")), Some(8));
        assert_eq!(asked(Some("med")), Some(8));
        assert_eq!(asked(Some("high")), Some(12));
        assert_eq!(asked(Some("max")), Some(16));
        assert_eq!(asked(Some("full")), Some(16));
        assert_eq!(asked(Some("3")), Some(3));
        assert_eq!(asked(Some("0")), Some(1));
        assert_eq!(asked(Some("99")), Some(32));
        assert_eq!(asked(Some("default")), None);
        assert_eq!(asked(Some("garbage")), None);
        assert_eq!(asked(None), None);
    }

    #[test]
    fn the_environment_wins_over_the_settings_file_asked_workers() {
        // (Upstream #4925's test, with this tree's memory argument and both counts.)
        let ram = Some(255);
        assert_eq!(resolve_asked_workers(Some("low"), Some("max"), 16, ram), Some((4, 4)));
        assert_eq!(resolve_asked_workers(Some("garbage"), Some("low"), 16, ram), Some((4, 4)));
        assert_eq!(resolve_asked_workers(None, Some("3"), 16, ram), Some((3, 3)));
        assert_eq!(resolve_asked_workers(None, None, 16, ram), None);
        // The settings file's mode is capped by the memory as the variable's is.
        assert_eq!(resolve_asked_workers(None, Some("max"), 32, Some(15)), Some((4, 4)));
    }

    #[test]
    fn keep_world_load_is_on_unless_zero() {
        // Ours since 2026-12-10: on unless `0` (upstream: off unless `1`).
        assert!(parse_keep_world_load(None));
        assert!(parse_keep_world_load(Some("1")));
        assert!(parse_keep_world_load(Some(" 1 ")));
        assert!(parse_keep_world_load(Some("")));
        assert!(parse_keep_world_load(Some("junk")));
        assert!(!parse_keep_world_load(Some("0")));
        assert!(!parse_keep_world_load(Some(" 0 ")));
    }

    /// vodka b419376, v0.6.3 (2026-12-12): only a placed render-phase wait lets the menu's input
    /// through during the startup compile (vodka's
    /// `only_a_working_render_phase_barrier_allows_input_during_startup`), `CMAC_STARTUP_INPUT` on
    /// unless `0`/`off`, and the world-load window's hold is the startup compile's unless the world's
    /// load began during it.
    #[test]
    fn only_a_placed_render_phase_wait_lets_the_menus_input_through() {
        assert!(gate_menu_input(true, false));
        assert!(!gate_menu_input(true, true));
        for installed in [false, true] {
            assert!(!gate_menu_input(false, installed));
        }
        for on in [None, Some("1"), Some(""), Some(" on ")] {
            assert!(parse_startup_input(on), "{on:?}");
        }
        for off in [Some("0"), Some(" 0 "), Some("off"), Some("OFF")] {
            assert!(!parse_startup_input(off), "{off:?}");
        }
        assert!(world_load_hold(true, false));
        assert!(!world_load_hold(true, true));
        assert!(!world_load_hold(false, false));
        assert!(!world_load_hold(false, true));
    }

    /// The "compile all" notice (2026-12-13): shown for 8 s after a press of start while the input is
    /// held, gone at once when the hold ends, never without a press; its text broken into lines that fit
    /// the panel, spaces or none (Chinese).
    #[test]
    fn the_compile_all_notice_follows_the_press_and_the_hold() {
        assert!(!notice_due(true, 0, 5_000), "no press, no notice");
        assert!(notice_due(true, 1_000, 1_000));
        assert!(notice_due(true, 1_000, 8_999));
        assert!(!notice_due(true, 1_000, 9_000), "8 s after the press it goes");
        assert!(!notice_due(false, 1_000, 1_500), "the hold over, it goes");
        // Not held, a press does nothing. Only looked at where nothing holds:
        // other tests of the same run can leave the startup hold on, and the
        // statics are the process's (as the Mudskipper engine's test).
        if !holding_input() {
            start_pressed_while_held();
            assert_eq!(NOTICE_PRESSED_MS.load(Ordering::Relaxed), 0);
        }
        let lines = wrap_columns("You turned on Always compile pipelines before playing, so the game waits here.", 20);
        assert!(lines.iter().all(|l| cmac_core::i18n::display_width(l) <= 20), "{lines:?}");
        assert_eq!(lines.join(" "), "You turned on Always compile pipelines before playing, so the game waits here.");
        let chinese = wrap_columns("你开启了“开始游戏前始终编译管线”，所以游戏会在这里等待，直到所有管线都生成完毕。", 20);
        assert!(chinese.len() > 1 && chinese.iter().all(|l| cmac_core::i18n::display_width(l) <= 20), "{chinese:?}");
        let panel = notice_panel(1_234, 60_000);
        assert!(panel.rows.len() >= 5, "title, heading, text, then, bar");
        assert_eq!(panel.rows[0].spans[0].text, "MUDSKIPPER");
        assert_eq!(panel.rows[0].spans[1].text, "1,234 / 60,000");
        assert!(matches!(panel.rows.last().map(|r| &r.band), Some(crate::overlay::Band::Meter { .. })));
    }

    /// vodka pull request #905 (2026-12-12): the threads that make pipelines have an 8 MiB stack unless
    /// `CMAC_WORKER_STACK_MB` says otherwise (64 MiB under Wine, as before; `0` the 2 MiB default).
    #[test]
    fn pipeline_threads_have_an_8_mib_stack_by_default() {
        const MIB: usize = 1 << 20;
        assert_eq!(worker_stack_for(None, false), Some(8 * MIB));
        assert_eq!(worker_stack_for(None, true), Some(64 * MIB));
        assert_eq!(worker_stack_for(Some(0), false), None);
        assert_eq!(worker_stack_for(Some(16), false), Some(16 * MIB));
        assert_eq!(worker_stack_for(Some(4096), true), Some(1024 * MIB));
    }

    #[test]
    fn commit_headroom_saturates_at_zero() {
        let commit = SystemCommit {
            used: 60 << 30,
            limit: 64 << 30,
            ceiling: 64 << 30,
        };
        assert_eq!(commit.headroom(), 4 << 30);
        let over_limit = SystemCommit { used: 65 << 30, ..commit };
        assert_eq!(over_limit.headroom(), 0);
    }

    #[test]
    fn headroom_counts_what_the_page_file_can_still_grow() {
        const GIB: u64 = 1 << 30;
        // #2446: 32 GB RAM, page file 8 GB now of 24 GB at most, 37.4 of 40.1 GB committed.
        let pf = PageFile {
            size: 8 * GIB,
            most: 24 * GIB,
            volume_free: 500 * GIB,
        };
        let growable = growth_of(&[(pf, 'C')]);
        assert_eq!(growable, 16 * GIB);
        let commit = SystemCommit {
            used: 37_387 << 20,
            limit: 40_084 << 20,
            ceiling: (40_084 << 20) + growable,
        };
        assert!(commit.headroom() > 18 * GIB);
        assert!(!drawn_commit_headroom_low(commit.headroom()));
        assert_eq!(commit.growable(), 16 * GIB);

        // A fixed page file (maximum = size) adds nothing; a full volume caps the growth.
        assert_eq!(
            growth_of(&[(
                PageFile {
                    most: 8 * GIB,
                    ..pf
                },
                'C'
            )]),
            0
        );
        assert_eq!(
            growth_of(&[(
                PageFile {
                    volume_free: 3 * GIB,
                    ..pf
                },
                'C'
            )]),
            3 * GIB
        );
        // Two files on one volume share its free space; another volume adds its own.
        let d = PageFile {
            size: GIB,
            most: 5 * GIB,
            volume_free: 2 * GIB,
        };
        assert_eq!(
            growth_of(&[
                (
                    PageFile {
                        volume_free: 10 * GIB,
                        ..pf
                    },
                    'C'
                ),
                (d, 'C')
            ]),
            10 * GIB
        );
        assert_eq!(growth_of(&[(pf, 'C'), (d, 'D')]), 18 * GIB);
        // Nothing read: nothing added.
        assert_eq!(growth_of(&[]), 0);
    }

    #[test]
    fn page_file_names_give_their_drive() {
        assert_eq!(page_file_volume("\\??\\C:\\pagefile.sys"), Some('C'));
        assert_eq!(page_file_volume("d:\\pagefile.sys"), Some('D'));
        assert_eq!(
            page_file_volume("\\Device\\HarddiskVolume3\\pagefile.sys"),
            None
        );
        assert_eq!(page_file_volume(""), None);
    }

    #[test]
    fn a_page_file_grown_after_the_reading_is_not_counted_twice() {
        const GIB: u64 = 1 << 30;
        // Read: limit 40 GiB, the page file can grow 16 GiB more.
        let ceiling = 40 * GIB + 16 * GIB;
        // Windows then grows the file by 4 GiB: a fresh limit of 44 GiB,
        // 50 GiB in use. The kept ceiling still holds: 6 GiB left, not 10.
        let grown = SystemCommit {
            used: 50 * GIB,
            limit: 44 * GIB,
            ceiling,
        };
        assert_eq!(grown.headroom(), 6 * GIB);
        assert_eq!(grown.growable(), 12 * GIB);
        // A limit past the kept ceiling (a page file made larger since)
        // counts as it is.
        let raised = SystemCommit {
            used: 50 * GIB,
            limit: 60 * GIB,
            ceiling,
        };
        assert_eq!(raised.headroom(), 10 * GIB);
        assert_eq!(raised.growable(), 0);
    }

    #[test]
    fn the_page_file_list_is_walked_only_over_whole_entries() {
        // Entries of 48 bytes; `next` gives each entry's offset to the next.
        let chain = |nexts: &'static [(usize, u32)]| {
            move |at: usize| nexts.iter().find(|n| n.0 == at).map_or(0, |n| n.1)
        };
        // Nothing written.
        assert_eq!(entry_offsets(0, 48, chain(&[])), Vec::<usize>::new());
        // Less than one entry.
        assert_eq!(entry_offsets(40, 48, chain(&[])), Vec::<usize>::new());
        // One entry, the last.
        assert_eq!(entry_offsets(48, 48, chain(&[(0, 0)])), vec![0]);
        // Three chained.
        assert_eq!(entry_offsets(160, 48, chain(&[(0, 56), (56, 56), (112, 0)])), vec![0, 56, 112]);
        // The second entry is cut off by the end of what was written.
        assert_eq!(entry_offsets(80, 48, chain(&[(0, 56)])), vec![0]);
        // An offset that does not move past its entry (a loop, an overlap).
        assert_eq!(entry_offsets(200, 48, chain(&[(0, 8)])), vec![0]);
        // An offset far past the end.
        assert_eq!(entry_offsets(100, 48, chain(&[(0, u32::MAX)])), vec![0]);
    }

    #[test]
    fn the_page_file_query_reads_on_this_machine() {
        // Whatever the setup, the query answers without fault; a system with
        // a page file below its maximum reports some growth.
        let _ = page_file_growth();
    }

    #[test]
    fn only_disk_warmed_unasked_pipelines_become_eligible_for_recreation() {
        let base = Arc::new(Pending::new(Vec::new(), None));
        let quad = Pending::quad_of(&base);
        for pipeline in [&*base, &quad] {
            pipeline.queue_state.store(MAKING, Ordering::Relaxed);
            assert!(!pipeline.release_if_unasked(true));
            assert!(!pipeline.warmed.load(Ordering::Relaxed));
            assert_eq!(pipeline.queue_state.load(Ordering::Relaxed), MAKING);

            pipeline.asked.store(0, Ordering::Relaxed);
            assert!(!pipeline.release_if_unasked(false));
            assert_eq!(pipeline.queue_state.load(Ordering::Relaxed), MAKING);

            pipeline.asked.store(u64::MAX, Ordering::Relaxed);
            assert!(pipeline.release_if_unasked(false));
            assert!(pipeline.warmed.load(Ordering::Relaxed));
            assert_eq!(pipeline.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        }
    }

    // From LarpCity (larpcity/larp, GPL-3.0) #1586 cf0996a2b (mihalij, ExzoTikStyle, vanya890): its test (2026-12-12, round 8).
    #[test]
    fn a_panicked_make_wakes_a_waiter_and_the_worker_processes_the_next_job() {
        let p = pending("compute", "panicked");
        let next = pending("compute", "next");
        let next_made = Arc::new(AtomicBool::new(false));
        let (waiting_tx, waiting_rx) = std::sync::mpsc::channel();
        let waiter = {
            let p = p.clone();
            std::thread::spawn(move || {
                let (lock, done) = &DONE;
                let held = lock.lock().unwrap_or_else(|e| e.into_inner());
                waiting_tx.send(()).unwrap();
                let held = done
                    .wait_while(held, |_| p.made.get().is_none())
                    .unwrap_or_else(|e| e.into_inner());
                drop(held);
                p.made.get().is_some()
            })
        };
        waiting_rx.recv().unwrap();
        let worker = {
            let p = p.clone();
            let next = next.clone();
            let next_made = next_made.clone();
            std::thread::spawn(move || {
                p.catch_make(|| std::panic::resume_unwind(Box::new("simulated pipeline panic")));
                next.catch_make(|| next_made.store(true, Ordering::Relaxed));
            })
        };
        assert!(waiter.join().unwrap(), "panic result was not published to the waiter");
        worker.join().unwrap();
        assert!(matches!(p.made.get(), Some(None)));
        assert!(next_made.load(Ordering::Relaxed), "worker did not process its next job");
    }

    #[test]
    fn preload_runs_only_when_asked_for() {
        assert!(!preload_asked(None));
        // `set CMAC_PRELOAD=0 && cmac ...` in cmd keeps the space before `&&`.
        for off in ["0", "0 ", " 0", "", " ", "off", "OFF", "false", "no"] {
            assert!(!preload_asked(Some(off)), "{off:?}");
        }
        for on in ["1", " 1 ", "on", "True", "yes"] {
            assert!(preload_asked(Some(on)), "{on:?}");
        }
    }

    #[test]
    fn flush_limit_reads_a_padded_number() {
        assert_eq!(flush_limit_s(None), PRELOAD_FLUSH_S);
        assert_eq!(flush_limit_s(Some("30")), 30);
        assert_eq!(flush_limit_s(Some("30 ")), 30);
        assert_eq!(flush_limit_s(Some("soon")), PRELOAD_FLUSH_S);
    }

    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #6016 (c2f2cc12), 2026-12-11 (round 5 upstream sync).
    #[test]
    fn progress_distinguishes_cache_skips_from_new_creations() {
        use cmac_core::i18n::{display_width, text};
        let warm = CacheCounts { loaded: 2000, skipped: 80000, new: 0 };
        for counts in [
            CacheCounts::default(),
            CacheCounts { skipped: 100, ..Default::default() },
            warm,
            CacheCounts { loaded: 100, skipped: 1900, new: 58000 },
        ] {
            let panel = progress_panel(51000, 82000, counts);
            // (This tree's Mudskipper look, 2026-12-11: the name and the count on the
            // title band, the title on the row under it, the counts under that.)
            assert_eq!(panel.rows[0].spans[0].text, "MUDSKIPPER");
            assert_eq!(panel.rows[1].spans[0].text, text("overlay.preparing_pipelines"));
            assert_eq!(panel.rows[0].spans[1].text, "51000 / 82000");
            let detail = &panel.rows[2].spans[0].text;
            assert!(detail.contains(&format!("{} {}", text("overlay.pipelines_loaded"), counts.loaded)));
            assert!(detail.contains(&format!("{} {}", text("overlay.pipelines_skipped"), counts.skipped)));
            assert!(detail.ends_with(&format!("{} {}", text("overlay.pipelines_new"), counts.new)));
            assert!(display_width(detail) <= usize::from(panel.columns));
        }
        assert_eq!(warm.since(warm), CacheCounts::default());
        let next = CacheCounts { new: 3, ..warm };
        assert_eq!(next.since(warm), CacheCounts { new: 3, ..Default::default() });
    }

    #[test]
    fn parse_wait_budget_handles_opt_in_values() {
        assert_eq!(parse_wait_budget(None), None);
        assert_eq!(parse_wait_budget(Some("")), None);
        assert_eq!(parse_wait_budget(Some("0")), None);
        assert_eq!(parse_wait_budget(Some(" 0 ")), None);
        assert_eq!(parse_wait_budget(Some("-5")), None);
        assert_eq!(parse_wait_budget(Some("invalid")), None);
        assert_eq!(parse_wait_budget(Some("8")), Some(Duration::from_millis(8)));
        assert_eq!(parse_wait_budget(Some(" 12 ")), Some(Duration::from_millis(12)));
    }

    // 2026-12-07 (Round 5, R5-1.5): the twin of Mudskipper's
    // `a_wait_without_a_budget_is_bounded_unless_asked_not_to_be`.
    #[test]
    fn a_wait_for_a_worker_is_bounded_unless_asked_not_to_be() {
        // Unset: 15 s since 2026-12-10.
        assert_eq!(parse_wait_most(None), Some(Duration::from_secs(WAIT_MOST_DEFAULT_S)), "15 s without the switch");
        assert_eq!(parse_wait_most(Some("15")), Some(Duration::from_secs(15)));
        assert_eq!(parse_wait_most(Some(" 8 ")), Some(Duration::from_secs(8)));
        assert_eq!(parse_wait_most(Some("0")), None);
        assert_eq!(parse_wait_most(Some("soon")), None);
        assert_eq!(parse_wait_most(Some("-3")), None);
    }

    #[test]
    fn parse_quad_prewarm_is_on_only_for_one() {
        assert!(!parse_quad_prewarm(None));
        assert!(!parse_quad_prewarm(Some("")));
        assert!(!parse_quad_prewarm(Some("0")));
        assert!(!parse_quad_prewarm(Some("true")));
        assert!(!parse_quad_prewarm(Some("11")));
        assert!(parse_quad_prewarm(Some("1")));
        assert!(parse_quad_prewarm(Some(" 1 ")));
    }

    #[test]
    fn parse_quad_variant_wait_is_on_only_for_trimmed_one() {
        assert!(!parse_quad_variant_wait(None));
        assert!(!parse_quad_variant_wait(Some("")));
        assert!(!parse_quad_variant_wait(Some("0")));
        assert!(!parse_quad_variant_wait(Some("0 ")));
        assert!(!parse_quad_variant_wait(Some("true")));
        assert!(!parse_quad_variant_wait(Some("11")));
        assert!(parse_quad_variant_wait(Some("1")));
        // The trailing space cmd keeps after `set CMAC_QUAD_VARIANT_WAIT=1 && ...`.
        assert!(parse_quad_variant_wait(Some("1 ")));
        assert!(parse_quad_variant_wait(Some(" 1 ")));
    }

    #[test]
    fn default_workers_are_capped_by_memory_and_never_exceed_the_processors_share() {
        // 12 threads: 9 by the processors, 8 with 32 GiB (reported as 31).
        assert_eq!(default_workers_for(12, Some(31)), 9);
        assert_eq!(default_workers_for(12, Some(32)), 9);
        assert_eq!(default_workers_for(24, Some(31)), 12);
        assert_eq!(default_workers_for(12, Some(15)), 4);
        assert_eq!(default_workers_for(12, Some(23)), 6);
        assert_eq!(default_workers_for(12, Some(63)), 9);
        assert_eq!(default_workers_for(12, None), 8);
        // A large PC keeps what it had without the cap.
        assert_eq!(default_workers_for(32, Some(63)), 16);
        assert_eq!(default_workers_for(32, Some(127)), 24);
        assert_eq!(default_workers_for(64, Some(255)), 24);
        // Never fewer than 2, and memory never raises the count.
        assert_eq!(default_workers_for(1, Some(7)), 2);
        assert_eq!(default_workers_for(4, Some(127)), 3);
    }

    #[test]
    fn named_preload_modes_are_memory_capped_but_numeric_overrides_are_not() {
        assert_eq!(requested_workers("low", 32, Some(15)), Some((4, 4)));
        assert_eq!(requested_workers("medium", 32, Some(31)), Some((12, 12)));
        assert_eq!(requested_workers("med", 32, Some(31)), Some((12, 12)));
        assert_eq!(requested_workers("high", 32, Some(15)), Some((4, 4)));
        assert_eq!(requested_workers("max", 32, Some(15)), Some((4, 4)));
        assert_eq!(requested_workers("full", 32, Some(15)), Some((4, 4)));
        assert_eq!(requested_workers("high", 32, Some(31)), Some((12, 12)));
        assert_eq!(requested_workers("high", 32, None), Some((8, 8)));
        assert_eq!(requested_workers("24", 32, Some(15)), Some((24, 24)));
        assert_eq!(requested_workers("invalid", 32, Some(15)), None);

        // Synthetic A/B: at 32 logical CPUs and 16 GiB RAM, the old high
        // preset selected 24 workers; the capped preset selects 4. At the
        // documented ~512 MiB per worker, that is ~12 GiB vs ~2 GiB.
        let old_high = (32usize * 3 / 4).clamp(2, 24);
        let new_high = requested_workers("high", 32, Some(15)).unwrap().0;
        assert_eq!(old_high, 24);
        assert_eq!(new_high, 4);
        assert_eq!((old_high - new_high) * 512, 10 * 1024);
    }

    fn pending(stage: &'static str, name: &str) -> Arc<Pending> {
        let shader = Arc::new(Shader::for_test(stage, name));
        Arc::new(Pending::new(vec![shader], None))
    }

    /// 2026-12-15. Repeated binds and early draws never mint spare slots.
    #[test]
    fn a_hint_spends_one_slot_until_the_first_use() {
        let slots = AtomicU64::new(1);
        let a = pending("vertex", "first");
        let b = pending("vertex", "second");
        assert!(reserve_hint(&a.hint, &slots));
        assert!(!reserve_hint(&b.hint, &slots));
        assert!(used_hint(&a.hint, &slots));
        assert!(!reserve_hint(&a.hint, &slots));
        assert!(!used_hint(&a.hint, &slots));
        assert_eq!(slots.load(Ordering::Relaxed), 1);
        assert!(!used_hint(&b.hint, &slots));
        assert!(!reserve_hint(&b.hint, &slots));
        assert_eq!(slots.load(Ordering::Relaxed), 1);
    }

    /// 2026-12-15. A bind racing two other recorders and a first draw
    /// can borrow the slot only once and must repay it in either order.
    #[test]
    fn concurrent_hints_and_first_draw_leave_the_same_capacity() {
        let slots = AtomicU64::new(3);
        let hint = AtomicU8::new(UNSEEN);
        std::thread::scope(|s| {
            let a = s.spawn(|| reserve_hint(&hint, &slots));
            let b = s.spawn(|| reserve_hint(&hint, &slots));
            let c = s.spawn(|| reserve_hint(&hint, &slots));
            let first = used_hint(&hint, &slots);
            let won = [a, b, c].into_iter().map(|h| usize::from(h.join().unwrap())).sum::<usize>();
            assert_eq!(won, usize::from(first));
        });
        assert_eq!(slots.load(Ordering::Relaxed), 3);
        assert_eq!(hint.load(Ordering::Relaxed), USED);
    }

    /// 2026-12-15. A normal draw always outranks a hint and can claim it.
    #[test]
    fn a_demand_can_promote_a_hint_without_a_second_make() {
        let mut queue = Queue::new();
        let hinted = pending("vertex", "hinted");
        let draw = pending("vertex", "urgent");
        assert_eq!(queue.push(&hinted, QUEUED, false), Some(true));
        assert_eq!(queue.push(&draw, REQUESTED, false), Some(true));
        assert_eq!(queue.push(&hinted, REQUESTED, false), Some(false));
        assert!(Arc::ptr_eq(&queue.pop(0, true).unwrap(), &draw));
        assert!(Arc::ptr_eq(&queue.pop(0, true).unwrap(), &hinted));
        assert!(queue.pop(0, true).is_none());
    }

    /// 2026-12-15. Speculation requires both headroom readings, even on a large PC.
    #[test]
    fn low_or_unknown_memory_blocks_early_retention() {
        let ram = BULK_PHYS_RESUME;
        let commit = DRAWN_RESUME_COMMIT_HEADROOM_BYTES;
        assert!(hint_headroom(Some(ram), Some(commit)));
        assert!(!hint_headroom(None, Some(commit)));
        assert!(!hint_headroom(Some(ram), None));
        assert!(!hint_headroom(Some(ram - 1), Some(commit)));
        assert!(!hint_headroom(Some(ram), Some(commit - 1)));
    }

    fn drained(queue: &mut Queue) -> Vec<String> {
        std::iter::from_fn(|| queue.pop(0, true)).map(|p| p.shaders[0].hash.clone()).collect()
    }

    /// vodka PR #857's case (22c4902, kstaff123), on `make_with` alone (the
    /// worker loop here is not factored as vodka's; its counts are lowered by
    /// the code after `make_caught`, which now always runs): a panic in the
    /// making is caught, the pipeline kept as not made (as a refused one), and
    /// a panic after the answer is kept leaves it (2026-12-12, round 8).
    #[test]
    fn a_make_that_panics_is_kept_as_a_pipeline_not_made() {
        assert!(on_unless_off(None));
        assert!(!on_unless_off(Some(" off")));
        assert!(!on_unless_off(Some("0")));
        let panicking = pending("compute", "panics");
        panicking.make_with(|_| panic!("index out of bounds in a translation"));
        assert!(matches!(panicking.made.get(), Some(None)));
        let kept = pending("compute", "kept");
        kept.make_with(|p| {
            let _ = p.made.set(None);
            panic!("after the answer");
        });
        assert!(matches!(kept.made.get(), Some(None)));
        // Nothing of the unwound making is left on this thread for the next.
        assert!(!super::super::blobs::passed_over());
    }

    #[test]
    fn queue_makes_asked_first_then_compute_then_graphics() {
        let mut queue = Queue::new();
        let [v1, c1, v2, c2] =
            [pending("vertex", "v1"), pending("compute", "c1"), pending("vertex", "v2"), pending("compute", "c2")];
        for p in [&v1, &c1, &v2, &c2] {
            assert_eq!(queue.push(p, QUEUED, false), Some(true));
        }
        // Queued again changes nothing; asked for, it goes ahead of all.
        assert_eq!(queue.push(&v1, QUEUED, false), None);
        assert_eq!(queue.push(&v2, REQUESTED, false), Some(false));
        assert_eq!(drained(&mut queue), ["v2", "c1", "c2", "v1"]);
        assert_eq!(v1.queue_state.load(Ordering::Relaxed), MAKING);
    }

    // (Made by our test constructor, which also sets the fields this
    // version's shader has beyond cmac's: merged 2026-12-09.)
    fn shader(stage: &'static str, name: &str) -> Arc<Shader> {
        Arc::new(Shader::for_test(stage, name))
    }

    /// What worker `worker` pops, by its shaders' names.
    fn took(queue: &mut Queue, worker: usize) -> String {
        let p = queue.pop(worker, true).expect("a pipeline queued");
        p.shaders.iter().map(|s| s.hash.as_str()).collect::<Vec<_>>().join("+")
    }

    #[test]
    fn graphics_lane_passes_over_a_shader_another_worker_compiles_first() {
        let [m1, m2, m3, m4] = ["m1", "m2", "m3", "m4"].map(|n| shader("mesh", n));
        let [pa, pb, pc, pd, pe, pf, pg] = ["pa", "pb", "pc", "pd", "pe", "pf", "pg"].map(|n| shader("pixel", n));
        let of = |m: &Arc<Shader>, p: &Arc<Shader>| Arc::new(Pending::new(vec![m.clone(), p.clone()], None));
        let mut queue = Queue::new();
        let [a1, a2, b1, c1] = [of(&m1, &pa), of(&m1, &pb), of(&m2, &pc), of(&m3, &pd)];
        for p in [&a1, &a2, &b1, &c1] {
            queue.push(p, QUEUED, false);
        }
        assert_eq!(took(&mut queue, 0), "m1+pa");
        // m1 is being compiled by worker 0: a2 waits, not compiled twice.
        assert_eq!(took(&mut queue, 1), "m2+pc");
        // One asked for by a draw goes first all the same.
        let asked = of(&m1, &pe);
        queue.push(&asked, REQUESTED, false);
        assert_eq!(took(&mut queue, 2), "m1+pe");
        // Worker 0 made a1: m1 is compiled, a2 is next again, in order.
        assert_eq!(took(&mut queue, 0), "m1+pb");
        assert_eq!(took(&mut queue, 1), "m3+pd");
        // With none to pass to, the front one is made anyway.
        let [e1, e2] = [of(&m4, &pf), of(&m4, &pg)];
        queue.push(&e1, QUEUED, false);
        queue.push(&e2, QUEUED, false);
        assert_eq!(took(&mut queue, 0), "m4+pf");
        assert_eq!(took(&mut queue, 1), "m4+pg");
        assert!(queue.pop(2, true).is_none());
        // A quad mask variant shares its base's mesh program, not its pixel one.
        let quad = Pending::quad_of(&a1);
        let [base, variant] = [a1.stage_keys().collect::<Vec<_>>(), quad.stage_keys().collect::<Vec<_>>()];
        assert_eq!(base[0], variant[0]);
        assert_ne!(base[1], variant[1]);
    }

    #[test]
    fn queue_passes_over_one_a_title_thread_claimed() {
        let mut queue = Queue::new();
        let [a, b] = [pending("compute", "a"), pending("compute", "b")];
        queue.push(&a, QUEUED, false);
        queue.push(&b, QUEUED, false);
        a.queue_state.store(MAKING, Ordering::Relaxed);
        assert_eq!(drained(&mut queue), ["b"]);
    }

    #[test]
    fn hold_priority_switch_parses() {
        assert!(parse_raise_in_hold(Some("normal")));
        assert!(parse_raise_in_hold(Some(" 1 ")));
        assert!(!parse_raise_in_hold(Some("Below")));
        assert!(!parse_raise_in_hold(Some(" 0 ")));
        // The default is below normal on every host: `normal` is opt-in only.
        // Literals, not `RAISE_IN_HOLD_DEFAULT`, so flipping the default fails.
        assert!(!parse_raise_in_hold(None));
        assert!(!parse_raise_in_hold(Some("")));
        assert!(!parse_raise_in_hold(Some("other")));
        assert!(!raised_now(true, parse_raise_in_hold(None)));
    }

    #[test]
    fn the_hold_has_a_worker_for_each_processor_within_the_memory_and_the_extra_leave_after() {
        assert_eq!(hold_workers_for(12, Some(31)), 12);
        assert_eq!(hold_workers_for(12, Some(15)), 4);
        assert_eq!(hold_workers_for(12, Some(23)), 6);
        assert_eq!(hold_workers_for(16, Some(31)), 12);
        assert_eq!(hold_workers_for(32, Some(63)), 16);
        assert_eq!(hold_workers_for(64, Some(255)), 24);
        assert_eq!(hold_workers_for(1, None), 2);
        for (logical, ram) in [(1, None), (4, Some(7)), (12, Some(31)), (32, Some(127)), (128, Some(15))] {
            assert!(hold_workers_for(logical, ram) >= default_workers_for(logical, ram), "{logical} {ram:?}");
        }
        // Workers 0..9 stay; 9..12 leave once the hold is over, not before.
        assert!(!leaves(8, 9, false));
        assert!(!leaves(9, 9, true));
        assert!(leaves(9, 9, false));
        assert!(leaves(11, 9, false));
    }

    /// MiniXS c057e8c's `in_world_workers_only_offload_outside_preload`, fitted to the move
    /// after the bulk (2026-12-11): only the workers kept for play, outside a preload, once the
    /// bulk is made.
    #[test]
    fn only_workers_kept_for_play_move_to_the_spare_cores_after_the_bulk() {
        assert!(offload_worker(0, 3, false, false));
        assert!(offload_worker(2, 3, false, false));
        // The hold's extra workers leave; they never move.
        assert!(!offload_worker(3, 3, false, false));
        assert!(!offload_worker(15, 3, false, false));
        // A preload keeps every worker on every core.
        assert!(!offload_worker(0, 3, true, false));
        assert!(!offload_worker(2, 3, true, false));
        // While the bulk is made (the menu's hold, the render phases): not yet.
        assert!(!offload_worker(0, 3, false, true));
    }

    #[test]
    fn a_wait_is_said_only_when_long_and_in_play() {
        assert!(long_in_play(LONG_WAIT, false));
        assert!(long_in_play(Duration::from_secs(5), false));
        assert!(!long_in_play(LONG_WAIT - Duration::from_millis(1), false));
        assert!(!long_in_play(Duration::from_secs(5), true));
    }

    #[test]
    fn workers_are_raised_only_while_the_title_is_held_and_only_if_asked() {
        assert!(raised_now(true, true));
        assert!(!raised_now(false, true));
        assert!(!raised_now(true, false));
        assert!(!raised_now(false, false));
    }

    #[test]
    fn guarded_pipeline_completions_sample_even_with_interleaved_demand_and_honor_a_pause() {
        let builds = AtomicU64::new(0);
        let low = AtomicBool::new(false);
        // Guarded builds take the odd slots, ordinary draws all even slots.
        // The last guarded completion samples low headroom before retaining its PSO.
        for i in 1..=DRAWN_COMMIT_CHECK_STRIDE {
            let keep = retain_built_graphics(true, &builds, &low, || low.store(true, Ordering::Relaxed));
            assert_eq!(keep, i < DRAWN_COMMIT_CHECK_STRIDE);
            assert!(!retain_built_graphics(false, &builds, &low, || panic!("ordinary draw sampled")));
        }
        assert_eq!(builds.load(Ordering::Relaxed), DRAWN_COMMIT_CHECK_STRIDE);

        // A second speculative build already in flight sees the pause at completion.
        let keep = retain_built_graphics(true, &builds, &low, || panic!("already paused"));
        let unasked = pending("pixel", "background");
        assert!(unasked.release_if_unasked(keep));
        let demanded = pending("pixel", "a draw asked during the build");
        demanded.asked.store(1, Ordering::Relaxed);
        assert!(!demanded.release_if_unasked(keep));
    }

    #[test]
    fn drawn_pipeline_residency_defaults_on_with_opt_out_and_commit_guard() {
        assert!(parse_keep_drawn_pipelines(None));
        assert!(parse_keep_drawn_pipelines(Some("")));
        assert!(parse_keep_drawn_pipelines(Some("1")));
        assert!(parse_keep_drawn_pipelines(Some("on")));
        assert!(!parse_keep_drawn_pipelines(Some("0")));
        assert!(!parse_keep_drawn_pipelines(Some("off")));
        assert!(!parse_keep_drawn_pipelines(Some("FALSE")));
        assert!(!parse_keep_drawn_pipelines(Some(" no ")));

        assert!(drawn_commit_headroom_low(DRAWN_LOW_COMMIT_HEADROOM_BYTES - 1));
        assert!(!drawn_commit_headroom_low(DRAWN_LOW_COMMIT_HEADROOM_BYTES));
        assert!(!drawn_commit_headroom_low(16 << 30));
    }

    #[test]
    fn the_commit_pause_ends_once_headroom_is_back_above_the_band() {
        const GIB: u64 = 1 << 30;
        // Running: pauses below 4 GiB only.
        assert!(!drawn_commit_paused(false, 5 * GIB));
        assert!(!drawn_commit_paused(false, 4 * GIB));
        assert!(drawn_commit_paused(false, 4 * GIB - 1));
        // Paused: stays paused inside the band, resumes from 6 GiB.
        assert!(drawn_commit_paused(true, 2 * GIB));
        assert!(drawn_commit_paused(true, 5 * GIB));
        assert!(drawn_commit_paused(true, 6 * GIB - 1));
        assert!(!drawn_commit_paused(true, 6 * GIB));
        assert!(!drawn_commit_paused(true, 16 * GIB));

        // #2446's run: one sample at 2.6 GiB, then the page file grows.
        let mut paused = false;
        let mut seen = Vec::new();
        for headroom_mib in [9000u64, 2696, 3500, 5000, 7000, 7500, 4500, 3000] {
            paused = drawn_commit_paused(paused, headroom_mib << 20);
            seen.push(paused);
        }
        assert_eq!(seen, [false, true, true, true, false, false, false, true]);
    }

    #[test]
    fn quad_mask_variants_skip_wait_budget_and_same_frame_retries_skip_in_flight() {
        let b = Some(Duration::from_millis(8));
        // With CMAC_QUAD_VARIANT_WAIT=1, an unset budget keeps the default path.
        for lasting in [false, true] {
            for is_quad in [false, true] {
                for dropped_frame in [u64::MAX, 10, 11] {
                    assert_eq!(
                        budgeted_wait(lasting, is_quad, dropped_frame, 11, None, true),
                        BudgetedWait::DefaultPath
                    );
                }
            }
        }
        // Lasting pipelines always keep the default wait path.
        for is_quad in [false, true] {
            for dropped_frame in [u64::MAX, 10, 11] {
                assert_eq!(
                    budgeted_wait(true, is_quad, dropped_frame, 11, b, true),
                    BudgetedWait::DefaultPath
                );
            }
        }
        // Non-lasting quad_mask variants skip spending wait budget immediately (#1277).
        assert_eq!(budgeted_wait(false, true, u64::MAX, 10, b, true), BudgetedWait::SkipQuadVariant);
        assert_eq!(budgeted_wait(false, true, 10, 10, b, true), BudgetedWait::SkipQuadVariant);
        assert_eq!(budgeted_wait(false, true, 10, 11, b, true), BudgetedWait::SkipQuadVariant);
        // Normal non-lasting pipelines spend budget on first miss, skip repeats in the
        // same frame (and 1-frame stale reads across ORIGIN), and fall back to DefaultPath
        // on strictly later frames to preserve Issue #335 cross-frame protection.
        assert_eq!(
            budgeted_wait(false, false, u64::MAX, 10, b, true),
            BudgetedWait::Wait(Duration::from_millis(8))
        );
        assert_eq!(budgeted_wait(false, false, 10, 10, b, true), BudgetedWait::SkipInFlight);
        assert_eq!(budgeted_wait(false, false, 11, 10, b, true), BudgetedWait::SkipInFlight);
        assert_eq!(budgeted_wait(false, false, 10, 11, b, true), BudgetedWait::DefaultPath);
    }

    #[test]
    fn quad_mask_variants_stay_resident_only_while_commit_headroom_holds() {
        assert!(keeps_quad_variant(true, false));
        // Low Windows commit headroom pauses their retention, as the drawn pipelines'.
        assert!(!keeps_quad_variant(true, true));
        assert!(!keeps_quad_variant(false, false));
        assert!(!keeps_quad_variant(false, true));
    }

    #[test]
    fn quad_mask_variants_are_not_waited_for_by_default() {
        let b = Some(Duration::from_millis(8));
        for budget in [None, b] {
            for dropped_frame in [u64::MAX, 10, 11] {
                assert_eq!(
                    budgeted_wait(false, true, dropped_frame, 11, budget, false),
                    BudgetedWait::SkipQuadVariant
                );
                // A lasting variant (a bake target) keeps the default wait.
                assert_eq!(
                    budgeted_wait(true, true, dropped_frame, 11, budget, false),
                    BudgetedWait::DefaultPath
                );
            }
        }
        // Other pipelines are unchanged by it.
        assert_eq!(budgeted_wait(false, false, u64::MAX, 10, None, false), BudgetedWait::DefaultPath);
        assert_eq!(budgeted_wait(true, false, u64::MAX, 10, None, false), BudgetedWait::DefaultPath);
        assert_eq!(
            budgeted_wait(false, false, u64::MAX, 10, b, false),
            BudgetedWait::Wait(Duration::from_millis(8))
        );
    }

    #[test]
    fn blocked_time_counts_the_whole_wait_past_the_frame_budget() {
        // A title thread making a pipeline itself does not stop at `left`:
        // the counter keeps the compile past the budget, which the clamped
        // value used for the give-back would drop.
        static SPENT: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
        let before = BLOCKED_US.load(Ordering::Relaxed);
        run_with_frame_budget(&SPENT, Duration::from_millis(2), 42, |left| {
            assert!(left <= Duration::from_millis(2));
            std::thread::sleep(Duration::from_millis(20));
        });
        let added = BLOCKED_US.load(Ordering::Relaxed).saturating_sub(before);
        assert!(added >= 10_000, "only {added} us of a >=20 ms wait counted");
    }

    #[test]
    fn a_thread_still_on_an_older_frame_takes_none_of_a_newer_frames_budget() {
        let budget = Duration::from_millis(500);
        let spent: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
        // Frame 11 waits and uses nearly nothing: all but that is given back.
        let mut ran = 0;
        run_with_frame_budget(&spent, budget, 11, |left| {
            assert_eq!(left, budget);
            ran += 1;
        });
        let after_11 = *spent.lock().unwrap();
        assert_eq!(after_11.0, Some(11));
        assert!(after_11.1 < budget);
        // A late thread of frame 10 gets no wait and leaves frame 11's
        // count as it is (it used to reset it and wait a whole budget).
        run_with_frame_budget(&spent, budget, 10, |_| ran += 1);
        assert_eq!(ran, 1, "the older frame waited");
        assert_eq!(*spent.lock().unwrap(), after_11);
        // Frame 11 goes on with what it has left, not a fresh budget.
        run_with_frame_budget(&spent, budget, 11, |left| {
            assert_eq!(left, budget - after_11.1);
            ran += 1;
        });
        assert_eq!(ran, 2);
        // A newer frame begins with a whole budget.
        run_with_frame_budget(&spent, budget, 12, |left| {
            assert_eq!(left, budget);
            ran += 1;
        });
        assert_eq!(ran, 3);
        assert_eq!(spent.lock().unwrap().0, Some(12));
    }

    #[test]
    fn a_frame_whose_budget_is_taken_gives_a_second_thread_nothing() {
        let budget = Duration::from_millis(500);
        let spent: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
        // While one thread waits with the whole budget, another of the same
        // frame finds none left and does not wait.
        run_with_frame_budget(&spent, budget, 7, |left| {
            assert_eq!(left, budget);
            run_with_frame_budget(&spent, budget, 7, |_| panic!("a second budget in one frame"));
        });
    }

    #[test]
    fn boost_targets_only_a_worker_making_a_pipeline_not_yet_made() {
        // No worker (queued, or a title thread makes it).
        assert_eq!(boost_target(0, false), None);
        assert_eq!(boost_target(1, false), Some(0));
        assert_eq!(boost_target(BOOSTABLE as u32, false), Some(BOOSTABLE - 1));
        // Made already: nothing to wait for.
        assert_eq!(boost_target(3, true), None);
        // Past the handles kept: left at its own priority.
        assert_eq!(boost_target(BOOSTABLE as u32 + 1, false), None);
        assert_eq!(boost_target(u32::MAX, false), None);
    }

    /// One worker's lock and mark ([`PRIORITY_LOCKS`], [`BOOSTED`]).
    fn priority_slot() -> (Mutex<()>, AtomicU8) {
        (Mutex::new(()), AtomicU8::new(BOOST_NONE))
    }

    /// Runs `f` on another thread while `lock` is held here: what it
    /// returned, or `None` if it waited for the lock (5 s).
    fn without_lock<T: Send>(lock: &Mutex<()>, f: impl FnOnce() -> T + Send) -> Option<T> {
        let held = lock.lock().unwrap();
        std::thread::scope(|s| {
            let (sent, got) = std::sync::mpsc::channel();
            s.spawn(move || {
                let _ = sent.send(f());
            });
            let got = got.recv_timeout(Duration::from_secs(5)).ok();
            drop(held);
            got
        })
    }

    #[test]
    fn boost_is_raised_once_and_only_the_worker_sets_itself_back() {
        let (lock, mark) = priority_slot();
        // Not raised, and at the priority it knows: the worker keeps it,
        // without taking its lock.
        assert_eq!(without_lock(&lock, || after_made(&lock, &mark, Some(false))), Some(Some(false)));
        let kept = without_lock(&lock, || set_own_priority(&lock, &mark, Some(false), false, |_| panic!("kept")));
        assert_eq!(kept, Some(Some(false)));
        // The first waiter raises it; later ones find it marked, and leave
        // it without taking the lock.
        let mut raises = 0;
        assert!(raise_marked(&lock, &mark, || true, || {
            raises += 1;
            true
        }));
        assert_eq!(raises, 1);
        let later = without_lock(&lock, || raise_marked(&lock, &mark, || true, || panic!("raised already")));
        assert_eq!(later, Some(false));
        // Raised: the worker does not set itself back over it...
        assert_eq!(set_own_priority(&lock, &mark, None, false, |_| panic!("raised by a waiter")), None);
        // ...until done with the pipeline: forgotten, so set again before
        // the next, and only once.
        assert_eq!(after_made(&lock, &mark, Some(false)), None);
        assert_eq!(mark.load(Ordering::SeqCst), BOOST_NONE);
        assert_eq!(after_made(&lock, &mark, Some(false)), Some(false));
        let mut set = Vec::new();
        assert_eq!(set_own_priority(&lock, &mark, None, false, |normal| set.push(normal)), Some(false));
        assert_eq!(set, [false]);
        // A raise that fails (the thread is gone) leaves it unmarked.
        assert!(!raise_marked(&lock, &mark, || true, || false));
        assert_eq!(mark.load(Ordering::SeqCst), BOOST_NONE);
    }

    /// Each place the worker's finishing can fall around a waiter's raise:
    /// the raise is made at most once (`raise` is `FnOnce`), never retried,
    /// and never left on a worker that no longer knows it is raised.
    #[test]
    fn a_raise_never_retries_or_outlasts_the_pipeline_it_was_for() {
        let id = worker_id(0);
        let still = |maker: &AtomicU32| boost_target(maker.load(Ordering::SeqCst), false) == Some(0);

        // Finished before the waiter took the lock: no raise, no mark.
        let (lock, mark) = priority_slot();
        let maker = AtomicU32::new(id);
        drop(Making::new(&maker, id));
        assert!(!raise_marked(&lock, &mark, || still(&maker), || panic!("no raise for a pipeline given up")));
        assert_eq!(mark.load(Ordering::SeqCst), BOOST_NONE);

        // Finished between the waiter's mark and its look: the worker sees
        // the mark and waits for the lock; the look sees the pipeline given
        // up, so no raise, and the mark is taken back before the worker
        // gets the lock. The worker keeps the priority it knows.
        let (lock, mark) = priority_slot();
        let maker = AtomicU32::new(id);
        let (did, after) = std::thread::scope(|s| {
            let mut worker = None;
            let did = raise_marked(
                &lock,
                &mark,
                || {
                    assert_eq!(mark.load(Ordering::SeqCst), BOOST_CHECKING, "checking before the look");
                    assert!(lock.try_lock().is_err(), "looked at under the lock");
                    drop(Making::new(&maker, id));
                    worker = Some(s.spawn(|| after_made(&lock, &mark, Some(false))));
                    still(&maker)
                },
                || panic!("no raise for a pipeline given up"),
            );
            (did, worker.unwrap().join().unwrap())
        });
        assert_eq!((did, after), (false, Some(false)));
        assert_eq!(mark.load(Ordering::SeqCst), BOOST_NONE);

        // Finished during the raise: the worker waits for the lock, then
        // clears the mark and forgets its priority, so it sets itself back
        // before its next pipeline. Raised once.
        let (lock, mark) = priority_slot();
        let maker = AtomicU32::new(id);
        let mut raises = 0;
        let (did, after) = std::thread::scope(|s| {
            let mut worker = None;
            let did = raise_marked(&lock, &mark, || still(&maker), || {
                raises += 1;
                drop(Making::new(&maker, id));
                worker = Some(s.spawn(|| after_made(&lock, &mark, Some(false))));
                true
            });
            (did, worker.unwrap().join().unwrap())
        });
        assert_eq!((did, after, raises), (true, None, 1));
        assert_eq!(mark.load(Ordering::SeqCst), BOOST_NONE);

        // The worker setting itself below normal for a pipeline while a
        // waiter raises it for that pipeline: whichever takes the lock
        // first, it ends raised and marked.
        for worker_first in [true, false] {
            let (lock, mark) = priority_slot();
            let normal = AtomicBool::new(true);
            let set = |n: bool| normal.store(n, Ordering::SeqCst);
            let raise = || {
                normal.store(true, Ordering::SeqCst);
                true
            };
            let raised = if worker_first {
                let raised = set_own_priority(&lock, &mark, None, false, set);
                assert!(raise_marked(&lock, &mark, || true, raise));
                raised
            } else {
                assert!(raise_marked(&lock, &mark, || true, raise));
                set_own_priority(&lock, &mark, None, false, set)
            };
            assert!(
                normal.load(Ordering::SeqCst) && mark.load(Ordering::SeqCst) == BOOST_RAISED,
                "worker_first={worker_first}"
            );
            // Set back after that pipeline.
            assert_eq!(after_made(&lock, &mark, raised), None);
            assert_eq!(set_own_priority(&lock, &mark, None, false, set), Some(false));
            assert!(!normal.load(Ordering::SeqCst));
        }
    }

    /// A stale waiter provisionally checking a finished pipeline must not make
    /// a concurrent live waiter (or `boost_on_pop`) skip raising the worker for
    /// its new pipeline on the lock-free fast path.
    #[test]
    fn a_stale_waiter_checking_does_not_skip_a_live_waiter() {
        let (lock, mark) = priority_slot();
        let raises = AtomicU64::new(0);
        let (in_check_tx, in_check_rx) = std::sync::mpsc::channel();
        let (live_entered_tx, live_entered_rx) = std::sync::mpsc::channel();
        let (live_done_tx, live_done_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (stale_did, live_did) = std::thread::scope(|s| {
            let (lock, mark, raises) = (&lock, &mark, &raises);
            let stale = s.spawn(move || {
                raise_marked(
                    lock,
                    mark,
                    || {
                        in_check_tx.send(()).unwrap();
                        let _ = release_rx.recv_timeout(Duration::from_secs(5));
                        false
                    },
                    || panic!("stale waiter must not raise"),
                )
            });
            in_check_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(mark.load(Ordering::SeqCst), BOOST_CHECKING);
            let live = s.spawn(move || {
                live_entered_tx.send(()).unwrap();
                let did = raise_marked(
                    lock,
                    mark,
                    || true,
                    || {
                        raises.fetch_add(1, Ordering::SeqCst);
                        true
                    },
                );
                let _ = live_done_tx.send(did);
                did
            });
            live_entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            // While `stale` holds `lock` with `mark == BOOST_CHECKING`, `live` must wait on
            // `lock` rather than returning `false` on the lock-free fast path.
            assert_eq!(
                live_done_rx.recv_timeout(Duration::from_millis(30)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout),
                "live waiter returned early while stale waiter held BOOST_CHECKING"
            );
            release_tx.send(()).unwrap();
            let live_did = live_done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(live.join().unwrap(), live_did);
            (stale.join().unwrap(), live_did)
        });
        assert!(!stale_did);
        assert!(live_did, "live waiter must raise once stale waiter rolls back");
        assert_eq!(raises.load(Ordering::SeqCst), 1);
    }

    /// A worker making pipelines one after another against a waiter that
    /// raises it all the time: while it makes one, it is marked or at the
    /// priority it knows (a raise it does not know of would be kept for
    /// good); and once nothing raises it, it is back below normal.
    #[test]
    fn raises_and_set_backs_on_one_worker_never_leave_it_raised() {
        let (lock, mark) = priority_slot();
        let maker = AtomicU32::new(0);
        let normal = AtomicBool::new(false);
        let stop = AtomicBool::new(false);
        let raises = AtomicU64::new(0);
        let started = std::sync::Barrier::new(2);
        let id = worker_id(0);
        let raised = std::thread::scope(|s| {
            let waiter = s.spawn(|| {
                started.wait();
                while !stop.load(Ordering::SeqCst) {
                    let target = || boost_target(maker.load(Ordering::SeqCst), false);
                    if target() == Some(0)
                        && raise_marked(&lock, &mark, || target() == Some(0), || {
                            normal.store(true, Ordering::SeqCst);
                            true
                        })
                    {
                        raises.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
            started.wait();
            let mut raised = None;
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut iter = 0u32;
            while iter < 20_000 || (raises.load(Ordering::Relaxed) == 0 && Instant::now() < deadline) {
                maker.store(id, Ordering::Release);
                raised = set_own_priority(&lock, &mark, raised, false, |n| normal.store(n, Ordering::SeqCst));
                {
                    let _making = Making::new(&maker, id);
                    if iter >= 20_000 && raises.load(Ordering::Relaxed) == 0 {
                        std::thread::yield_now();
                    }
                    let _held = lock.lock().unwrap();
                    assert!(
                        mark.load(Ordering::SeqCst) == BOOST_RAISED || raised == Some(normal.load(Ordering::SeqCst)),
                        "raised without the worker knowing it"
                    );
                }
                raised = after_made(&lock, &mark, raised);
                iter += 1;
            }
            stop.store(true, Ordering::SeqCst);
            waiter.join().unwrap();
            assert!(raises.load(Ordering::Relaxed) > 0, "the waiter raised it at least once");
            raised
        });
        assert_eq!(mark.load(Ordering::SeqCst), BOOST_NONE, "no mark outlasts the last pipeline");
        set_own_priority(&lock, &mark, raised, false, |n| normal.store(n, Ordering::SeqCst));
        assert!(!normal.load(Ordering::SeqCst), "back below normal");
    }

    /// A waiter that looked at the maker of the pipeline it waits for, but
    /// takes the worker's lock only after that worker finished it or gave
    /// it up to another: it leaves the worker as it is.
    #[test]
    fn a_waiter_leaves_a_worker_that_finished_or_gave_up_its_pipeline() {
        let locks = [const { Mutex::new(()) }; 4];
        let marks = [const { AtomicU8::new(BOOST_NONE) }; 4];
        for switched in [false, true] {
            let p = pending("pixel", "awaited");
            p.maker.store(worker_id(2), Ordering::Release);
            let raised = Mutex::new(Vec::new());
            let did = std::thread::scope(|s| {
                let held = locks[2].lock().unwrap();
                let waiter = s.spawn(|| {
                    boost_maker_in(&p, &locks, &marks, |i| {
                        raised.lock().unwrap().push(i);
                        true
                    })
                });
                // Time for the waiter to look and wait for the lock; one that
                // looks later finds the same and leaves worker 2 as well.
                std::thread::sleep(Duration::from_millis(20));
                if switched {
                    // Released unasked, asked for and taken by worker 3
                    // before worker 2's guard drops.
                    let _making = Making::new(&p.maker, worker_id(2));
                    p.maker.store(worker_id(3), Ordering::Release);
                } else {
                    let _ = p.made.set(None);
                    drop(Making::new(&p.maker, worker_id(2)));
                }
                drop(held);
                waiter.join().unwrap()
            });
            let raised = raised.into_inner().unwrap();
            assert_eq!(marks[2].load(Ordering::SeqCst), BOOST_NONE, "switched={switched}: worker 2 not raised");
            // A waiter that looked after the switch raises worker 3, which makes `p` now.
            assert!(raised.iter().all(|&i| switched && i == 3), "switched={switched}: {raised:?}");
            assert_eq!(did, !raised.is_empty());
            assert_eq!(p.maker.load(Ordering::Acquire), if switched { worker_id(3) } else { 0 });
            marks.iter().for_each(|m| m.store(BOOST_NONE, Ordering::SeqCst));
        }
        // Made before the first look: nothing to raise.
        let p = pending("pixel", "made");
        p.maker.store(worker_id(1), Ordering::Release);
        let _ = p.made.set(None);
        assert!(!boost_maker_in(&p, &locks, &marks, |_| panic!("made already")));
        // Past the slots: never raised.
        let past = pending("pixel", "past the slots");
        past.maker.store(worker_id(9), Ordering::Release);
        assert!(!boost_maker_in(&past, &locks, &marks, |_| panic!("no slot, no raise")));
    }

    /// A pipeline a draw asked for while it was still queued: a thread that
    /// waited for it from then (`wait_budgeted`, [`until_made`]) found no
    /// maker to raise, and might not wake again before it is made. The
    /// worker that takes it raises itself, once; the waiter then leaves it.
    #[test]
    fn a_worker_raises_itself_for_a_pipeline_asked_for_before_it_took_it() {
        let locks = [const { Mutex::new(()) }; 4];
        let boosted = [const { AtomicU8::new(BOOST_NONE) }; 4];
        let mut queue = Queue::new();
        let [asked, unasked] = [pending("pixel", "asked"), pending("vertex", "unasked")];
        // As `ready` does: the ask is marked, then the pipeline queued.
        asked.asked.store(7, Ordering::Relaxed);
        assert_eq!(queue.push(&unasked, QUEUED, false), Some(true));
        assert_eq!(queue.push(&asked, REQUESTED, false), Some(true));
        // A waiter now finds no maker.
        assert_eq!(boost_target(asked.maker.load(Ordering::Acquire), false), None);

        let first = queue.pop(2, true).unwrap();
        assert!(Arc::ptr_eq(&first, &asked));
        let mut raises = 0;
        assert!(
            boost_on_pop(&locks[2], &boosted[2], &first, || {
                raises += 1;
                true
            }),
            "raised at the pop"
        );
        assert_eq!(raises, 1);
        assert_eq!(boosted[2].load(Ordering::SeqCst), BOOST_RAISED);
        // The waiter's next look finds it raised already, and leaves it.
        assert_eq!(boost_target(first.maker.load(Ordering::Acquire), false), Some(2));
        assert!(!boost_maker_in(&first, &locks, &boosted, |_| panic!("raised already")));
        // Set back after it, as after a waiter's raise.
        assert_eq!(after_made(&locks[2], &boosted[2], Some(false)), None);
        assert_eq!(boosted[2].load(Ordering::SeqCst), BOOST_NONE);

        // One nothing asked for keeps the worker where it is.
        let second = queue.pop(1, true).unwrap();
        assert!(Arc::ptr_eq(&second, &unasked));
        assert!(!boost_on_pop(&locks[1], &boosted[1], &second, || panic!("not asked for")));
        assert_eq!(boosted[1].load(Ordering::SeqCst), BOOST_NONE);
    }

    /// The warm manifest passes a pipeline over for its blob (`warming`
    /// decided while nothing had asked for it); a draw that asks before it is
    /// released makes the release refuse, and the pipeline is made, not left
    /// unmade for the draw waiting for it.
    #[test]
    fn a_pipeline_the_manifest_passes_over_is_made_if_a_draw_asks_meanwhile() {
        let p = pending("pixel", "warm");
        let warming = p.needs_blob_only(false);
        assert!(warming);
        let skip = super::super::manifest::warm_decision(super::super::manifest::Mode::On, warming, true, true)
            == super::super::manifest::Warm::Skip;
        assert!(skip);
        // A draw asks after the decision ([`ready`]).
        p.asked.store(3, Ordering::Relaxed);
        let made = warm_or_make(
            skip,
            || panic!("passed over undescribed"),
            || p.release_if_unasked(false),
            || Some("host pipeline"),
        );
        assert_eq!(made, Some(Some("host pipeline")));
        assert!(!p.warmed.load(Ordering::Relaxed), "not released");

        // Nothing asked: released, nothing made.
        let q = pending("pixel", "warm unasked");
        let made = warm_or_make(true, || panic!("undescribed"), || q.release_if_unasked(false), || -> Option<&str> {
            panic!("not made")
        });
        assert_eq!(made, None);
        assert!(q.warmed.load(Ordering::Relaxed));
        assert_eq!(q.queue_state.load(Ordering::Relaxed), NOT_QUEUED);

        // Passed over for its blob on disk without the manifest: the same.
        let r = pending("pixel", "on disk");
        let made = warm_or_make(
            false,
            || {
                r.asked.store(4, Ordering::Relaxed);
                (None, true)
            },
            || r.release_if_unasked(false),
            || Some("host pipeline"),
        );
        assert_eq!(made, Some(Some("host pipeline")));
        // Made or refused without being passed over: as described.
        assert_eq!(warm_or_make(false, || (Some(1), false), || panic!("no release"), || panic!("no remake")), Some(Some(1)));
        assert_eq!(warm_or_make(false, || (None::<u8>, false), || panic!("no release"), || panic!("no remake")), Some(None));
    }

    /// A pipeline passed over counts as passed over (and as skipped by the
    /// manifest, if it was) only once released: refused because a draw asked
    /// meanwhile, it is made after all and counted by neither.
    #[test]
    fn a_pipeline_passed_over_is_counted_only_once_released() {
        for (skip, released, expected) in [
            (true, true, (true, true)),
            (false, true, (true, false)),
            (true, false, (false, false)),
            (false, false, (false, false)),
        ] {
            assert_eq!(passed_over_counted(skip, released), expected, "skip={skip} released={released}");
        }
        // Refused, then made: `warm_or_make` returns what it made, so
        // `Pending::make` never reaches the count.
        let p = pending("pixel", "refused then made");
        p.asked.store(1, Ordering::Relaxed);
        assert_eq!(warm_or_make(true, || panic!("undescribed"), || p.release_if_unasked(false), || Some(1)), Some(Some(1)));
    }

    /// One kept resident (the world's load, `CMAC_KEEP_WORLD_LOAD`, or any
    /// other reason) is not made only for its blob, so the manifest never
    /// passes it over unless the commit guard clears retention.
    #[test]
    fn a_kept_pipeline_is_never_passed_over_by_the_manifest() {
        use super::super::manifest::{Mode, Warm, warm_decision};
        let p = pending("pixel", "world load");
        p.world.store(true, Ordering::Relaxed);
        let kept = kept_under_commit_guard(p.world.load(Ordering::Relaxed), false);
        assert!(!p.needs_blob_only(kept));
        for mode in [Mode::Off, Mode::On, Mode::Verify] {
            assert_eq!(warm_decision(mode, p.needs_blob_only(kept), true, true), Warm::Normal, "{mode:?}");
        }
        let under_pressure = kept_under_commit_guard(p.world.load(Ordering::Relaxed), true);
        assert!(p.needs_blob_only(under_pressure));
        assert_eq!(warm_decision(Mode::On, p.needs_blob_only(under_pressure), true, true), Warm::Skip);
    }

    #[test]
    fn a_popped_pipeline_names_its_worker_until_it_is_done() {
        let mut queue = Queue::new();
        let [v, c] = [pending("vertex", "v"), pending("compute", "c")];
        for p in [&v, &c] {
            assert_eq!(queue.push(p, QUEUED, false), Some(true));
        }
        assert_eq!(v.maker.load(Ordering::Acquire), 0);
        let first = queue.pop(3, true).unwrap();
        assert!(Arc::ptr_eq(&first, &c));
        assert_eq!(c.maker.load(Ordering::Acquire), 4);
        assert_eq!(boost_target(c.maker.load(Ordering::Acquire), false), Some(3));
        {
            let _making = Making::new(&c.maker, worker_id(3));
        }
        assert_eq!(c.maker.load(Ordering::Acquire), 0);
        // Cleared on a panic out of `make` too.
        let second = queue.pop(0, true).unwrap();
        assert_eq!(second.maker.load(Ordering::Acquire), worker_id(0));
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _making = Making::new(&second.maker, worker_id(0));
            panic!("make failed");
        }));
        assert!(unwound.is_err());
        assert_eq!(v.maker.load(Ordering::Acquire), 0);
    }

    /// A worker that released its pipeline unasked ([`Pending::release_if_unasked`])
    /// can see it asked for, queued and taken by another worker before its
    /// own guard drops: the guard leaves the new worker's id, so a thread
    /// waiting for the pipeline raises the worker that makes it.
    #[test]
    fn a_departing_worker_clears_only_its_own_maker() {
        let mut queue = Queue::new();
        let p = pending("pixel", "released and taken again");
        assert_eq!(queue.push(&p, QUEUED, false), Some(true));
        let taken = queue.pop(2, true).unwrap();
        {
            let _making = Making::new(&taken.maker, worker_id(2));
            assert!(taken.release_if_unasked(false));
            taken.asked.store(5, Ordering::Relaxed);
            assert_eq!(queue.push(&taken, REQUESTED, false), Some(true));
            let again = queue.pop(5, true).unwrap();
            assert!(Arc::ptr_eq(&again, &taken));
        }
        assert_eq!(taken.maker.load(Ordering::Acquire), worker_id(5), "the successor's id is kept");
        assert_eq!(boost_target(taken.maker.load(Ordering::Acquire), false), Some(5));
        // The successor's own guard clears it.
        drop(Making::new(&taken.maker, worker_id(5)));
        assert_eq!(taken.maker.load(Ordering::Acquire), 0);
    }

    #[test]
    fn dropped_frame_state_transitions_across_same_and_next_frame() {
        let b = Some(Duration::from_millis(8));

        // 1. A pipeline that finishes within its budgeted wait keeps `NO_DROPPED_FRAME`.
        let fast = pending("vertex", "v_fast");
        let mut waited = 0usize;
        assert_eq!(
            run_budgeted_wait(
                fast.lasting(),
                fast.base.is_some(),
                &fast.dropped_frame,
                10,
                b,
                false,
                |_| waited += 1,
                || true,
            ),
            BudgetedWait::Wait(Duration::from_millis(8))
        );
        assert_eq!(waited, 1);
        assert_eq!(fast.dropped_frame.load(Ordering::Acquire), NO_DROPPED_FRAME);

        // 2. First miss on frame 10 records `10`; same-frame repeat returns
        //    `SkipInFlight` without re-waiting; next frame escalates to
        //    `DefaultPath` (#335).
        let slow = pending("vertex", "v_slow");
        let mut wait_calls = 0usize;
        assert_eq!(
            run_budgeted_wait(
                slow.lasting(),
                slow.base.is_some(),
                &slow.dropped_frame,
                10,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::Wait(Duration::from_millis(8))
        );
        assert_eq!(wait_calls, 1);
        assert_eq!(slow.dropped_frame.load(Ordering::Acquire), 10);

        // Same-frame repeat skips immediately (0 us, wait_fn not called).
        assert_eq!(
            run_budgeted_wait(
                slow.lasting(),
                slow.base.is_some(),
                &slow.dropped_frame,
                10,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::SkipInFlight
        );
        assert_eq!(wait_calls, 1);

        // Strictly later frame escalates to DefaultPath (#335).
        assert_eq!(
            run_budgeted_wait(
                slow.lasting(),
                slow.base.is_some(),
                &slow.dropped_frame,
                11,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::DefaultPath
        );
        assert_eq!(wait_calls, 1);

        // 3. Frame 0 transitions cleanly out of `NO_DROPPED_FRAME` without
        //    sentinel collision: repeat on 0 skips, frame 1 escalates.
        let zero = pending("vertex", "v_zero");
        let mut zero_waits = 0usize;
        assert_eq!(
            run_budgeted_wait(
                zero.lasting(),
                zero.base.is_some(),
                &zero.dropped_frame,
                0,
                b,
                false,
                |_| zero_waits += 1,
                || false,
            ),
            BudgetedWait::Wait(Duration::from_millis(8))
        );
        assert_eq!(zero_waits, 1);
        assert_eq!(zero.dropped_frame.load(Ordering::Acquire), 0);
        assert_eq!(
            run_budgeted_wait(
                zero.lasting(),
                zero.base.is_some(),
                &zero.dropped_frame,
                0,
                b,
                false,
                |_| zero_waits += 1,
                || false,
            ),
            BudgetedWait::SkipInFlight
        );
        assert_eq!(
            run_budgeted_wait(
                zero.lasting(),
                zero.base.is_some(),
                &zero.dropped_frame,
                1,
                b,
                false,
                |_| zero_waits += 1,
                || false,
            ),
            BudgetedWait::DefaultPath
        );
        assert_eq!(zero_waits, 1);
    }

    #[test]
    fn out_of_order_budget_misses_preserve_latest_frame() {
        let b = Some(Duration::from_millis(8));

        // Scenario 1: later frame (12) drops first, then a delayed concurrent
        // miss from earlier frame (11) arrives second. The marker must keep 12
        // so repeats in frame 12 (and 11) still skip instead of escalating to
        // same-frame `DefaultPath`, while strictly later frame 13 retries.
        let p = pending("vertex", "v_race_12_11");
        record_budget_miss(&p.dropped_frame, 12);
        assert_eq!(p.dropped_frame.load(Ordering::Acquire), 12);
        record_budget_miss(&p.dropped_frame, 11);
        assert_eq!(p.dropped_frame.load(Ordering::Acquire), 12);

        let mut wait_calls = 0usize;
        assert_eq!(
            run_budgeted_wait(
                p.lasting(),
                p.base.is_some(),
                &p.dropped_frame,
                12,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::SkipInFlight
        );
        assert_eq!(
            run_budgeted_wait(
                p.lasting(),
                p.base.is_some(),
                &p.dropped_frame,
                11,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::SkipInFlight
        );
        assert_eq!(
            run_budgeted_wait(
                p.lasting(),
                p.base.is_some(),
                &p.dropped_frame,
                13,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::DefaultPath
        );
        assert_eq!(wait_calls, 0);

        // Scenario 2: frame 12 drops first, concurrent frame 13 drops next,
        // then a delayed frame 12 report arrives. The marker must advance to
        // and stay at 13 so frame 13 repeats still skip, while frame 14 retries.
        let q = pending("vertex", "v_race_12_13_12");
        record_budget_miss(&q.dropped_frame, 12);
        assert_eq!(q.dropped_frame.load(Ordering::Acquire), 12);
        record_budget_miss(&q.dropped_frame, 13);
        assert_eq!(q.dropped_frame.load(Ordering::Acquire), 13);
        record_budget_miss(&q.dropped_frame, 12);
        assert_eq!(q.dropped_frame.load(Ordering::Acquire), 13);

        assert_eq!(
            run_budgeted_wait(
                q.lasting(),
                q.base.is_some(),
                &q.dropped_frame,
                13,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::SkipInFlight
        );
        assert_eq!(
            run_budgeted_wait(
                q.lasting(),
                q.base.is_some(),
                &q.dropped_frame,
                12,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::SkipInFlight
        );
        assert_eq!(
            run_budgeted_wait(
                q.lasting(),
                q.base.is_some(),
                &q.dropped_frame,
                14,
                b,
                false,
                |_| wait_calls += 1,
                || false,
            ),
            BudgetedWait::DefaultPath
        );
        assert_eq!(wait_calls, 0);
    }

    #[test]
    fn peek_returns_none_without_side_effects_on_cold_pipeline() {
        let p = pending("vertex", "v_cold");
        assert!(peek(&p).is_none());
        assert_eq!(p.asked.load(Ordering::Relaxed), u64::MAX);
        assert_eq!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        assert_eq!(p.dropped_frame.load(Ordering::Relaxed), u64::MAX);
    }

    #[test]
    fn frame_budget_exhausts_within_frame_and_resets_next_frame() {
        let spent: Mutex<FrameSpent> = Mutex::new((None, Duration::ZERO));
        let budget = Duration::from_millis(8);
        let mut ran = 0usize;

        // First caller sleeps past the budget, exhausting frame 100.
        run_with_frame_budget(&spent, budget, 100, |left| {
            assert_eq!(left, budget);
            ran += 1;
            std::thread::sleep(Duration::from_millis(12));
        });
        assert_eq!(ran, 1);

        // Second caller in the same frame sees zero remaining budget and skips closure.
        run_with_frame_budget(&spent, budget, 100, |_| {
            ran += 1;
        });
        assert_eq!(ran, 1);

        // Concurrent caller while budget is held by another thread also skips immediately.
        {
            let mut guard = spent.lock().unwrap();
            *guard = (Some(101), budget);
        }
        run_with_frame_budget(&spent, budget, 101, |_| {
            ran += 1;
        });
        assert_eq!(ran, 1);

        // Next frame resets the shared budget cleanly.
        run_with_frame_budget(&spent, budget, 102, |left| {
            assert_eq!(left, budget);
            ran += 1;
        });
        assert_eq!(ran, 2);
    }
}

#[cfg(test)]
mod leave_out_tests {
    use super::parse_leave_out;

    #[test]
    fn parses_prefixed_and_unprefixed_hashes_case_insensitively() {
        let (hashes, invalid) = parse_leave_out(Some(
            " 0xC10E7D95D8266D2A, 0X43FC2AF1F70920F1, c10e7d95d8266d2a, ",
        ));
        assert_eq!(hashes, [
            "c10e7d95d8266d2a",
            "43fc2af1f70920f1",
        ]);
        assert!(invalid.is_empty());
    }

    #[test]
    fn reports_non_hash_tokens_and_ignores_empty_entries() {
        let (hashes, invalid) = parse_leave_out(Some(" , all,not-a-hash,0x,1234, "));
        assert!(hashes.is_empty());
        assert_eq!(invalid, ["all", "not-a-hash", "0x", "1234"]);
        assert_eq!(parse_leave_out(None), (Vec::new(), Vec::new()));
        assert_eq!(parse_leave_out(Some(" , ")), (Vec::new(), Vec::new()));
    }

    // `CMAC_AMD_LEAVE_OUT` (larp-amd a8ec6b5's test; 2026-12-10).
    #[test]
    fn amd_leave_out_defaults_and_switch() {
        use super::{AMD_MESH_ASKED, AMD_MESH_RX9000, amd_leave_out_list, amd_leave_out_why};
        let rx9000 = |v: Option<&str>| amd_leave_out_list(v, true);
        let other = |v: Option<&str>| amd_leave_out_list(v, false);
        // Unset or default: the RX 9000 program on an RX 9000 card, none elsewhere.
        assert_eq!(rx9000(None), vec![AMD_MESH_RX9000]);
        assert_eq!(rx9000(Some("")), vec![AMD_MESH_RX9000]);
        assert_eq!(rx9000(Some("default")), vec![AMD_MESH_RX9000]);
        assert!(other(None).is_empty());
        assert!(other(Some("default")).is_empty());
        // off draws it.
        for off in ["off", " 0 ", "None"] {
            assert!(rx9000(Some(off)).is_empty(), "{off:?}");
            assert!(other(Some(off)).is_empty(), "{off:?}");
        }
        // on: the program on any AMD card (an RX 7000 tester).
        assert_eq!(other(Some("on")), vec![AMD_MESH_RX9000]);
        assert_eq!(other(Some("1")), vec![AMD_MESH_RX9000]);
        // The second program only when named, added to the default or alone.
        assert_eq!(rx9000(Some("default,4cc64e0e379e2541")), vec![AMD_MESH_RX9000, AMD_MESH_ASKED]);
        assert_eq!(other(Some("default,4CC64E0E379E2541")), vec![AMD_MESH_ASKED]);
        assert_eq!(rx9000(Some("4cc64e0e379e2541")), vec![AMD_MESH_ASKED]);
        assert_eq!(other(Some("on,4cc64e0e379e2541")), vec![AMD_MESH_RX9000, AMD_MESH_ASKED]);
        // Duplicates once; words and short hashes not understood are passed over.
        assert_eq!(rx9000(Some("default,on,06a8af4c912176a2,xyz,1234")), vec![AMD_MESH_RX9000]);
        // Each says why in the log.
        assert!(amd_leave_out_why(AMD_MESH_RX9000).contains("RX 9000"));
        assert!(amd_leave_out_why(AMD_MESH_ASKED).contains("second crash record"));
        assert!(amd_leave_out_why("0123456789abcdef").contains("CMAC_AMD_LEAVE_OUT"));
    }
}
