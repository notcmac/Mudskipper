//! The offline batch: every shader found goes through the translator, and
//! what it cannot handle yet is tallied (decision 0003).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use cmac_shader::emit::host::{self, Host};
use cmac_gpu::offline::SavedKind;
use cmac_shader::emit::{self, validator::Validator};
use cmac_shader::structure::{self, Atom, LaneExit};
use cmac_shader::{
    Container, FourCC, HwStage, NativeProgram, RootType, ShaderError, ir, native_programs,
};
use cmac_shader::{io, resource};

use crate::shader::{MAX_FILE, Source, sources};
use cmac_hle::modules::d3d12x::shader_replace;

#[derive(Default)]
struct Tally {
    containers: usize,
    duplicates: usize,
    programs: usize,
    translated: usize,
    instructions: usize,
    structured: usize,
    vector: usize,
    guarded: usize,
    /// Guards that read a mask the pass cannot see into.
    opaque: usize,
    lane_branches: usize,
    uniform_branches: usize,
    tracked: usize,
    loaded: usize,
    built: usize,
    constant: usize,
    /// Descriptors and scalar accesses with a computed address term.
    dynamic: usize,
    scalar: usize,
    used: usize,
    /// Used-resource entries whose root parameter no descriptor traces
    /// to, by resource and root type.
    untraced_used: BTreeMap<String, usize>,
    /// Root parameters descriptors trace to that no used entry names.
    unlisted: usize,
    /// Vertex and pixel programs, and those whose I/O was raised.
    io_programs: usize,
    io_raised: usize,
    interpolated: usize,
    vertex_values: usize,
    /// Exports by target kind.
    exports: BTreeMap<&'static str, usize>,
    /// Exports still packed as f16 pairs after the export patch.
    compressed: usize,
    /// Vertex and pixel programs every earlier stage handled, and how far
    /// emission got with them.
    emit_programs: usize,
    emitted: usize,
    validated: usize,
    pipelines: usize,
    /// The same for compute programs.
    cs_programs: usize,
    cs_emitted: usize,
    cs_validated: usize,
    cs_pipelines: usize,
    /// The same for mesh programs.
    ms_programs: usize,
    ms_emitted: usize,
    ms_validated: usize,
    ms_pipelines: usize,
    /// Programs whose code was replaced by our own (`shader_replace`).
    replaced: usize,
    /// Pixel programs emitted whose killed lanes go on with their quad, their kills (a quad
    /// without a live lane leaves there; every lane goes on), and those translated with
    /// killed lanes leaving at the kill, as before (`structure::without_live_quads`).
    live_quads: usize,
    live_quad_kills: [usize; 2],
    live_quads_before: usize,
    /// Compute programs emitted as console waves in two host waves that meet around their LDS
    /// accesses (`emit::HostShader::lds_meetings`), and their meetings made and left out.
    lds_split: usize,
    lds_meetings: [usize; 2],
    /// With `--save`: containers written as a run makes them, of those with a replacement, and
    /// forced tuned siblings (`CMAC_TUNE_FORCE`) written (2026-12-25).
    saved: [usize; 3],
    /// Reason → programs stopped by it, and the first one.
    failed: BTreeMap<String, (usize, String)>,
    /// With `--list`: one line per program and outcome.
    list: bool,
    lines: Vec<String>,
}

impl Tally {
    fn fail(&mut self, reason: String, example: impl FnOnce() -> String) {
        if self.list {
            let e = example();
            self.lines.push(format!("{e}  {reason}"));
            self.failed.entry(reason).or_insert((0, e)).0 += 1;
            return;
        }
        self.failed
            .entry(reason)
            .or_insert_with(|| (0, example()))
            .0 += 1;
    }

    fn merge(&mut self, other: Tally) {
        self.containers += other.containers;
        self.duplicates += other.duplicates;
        self.programs += other.programs;
        self.translated += other.translated;
        self.instructions += other.instructions;
        self.structured += other.structured;
        self.vector += other.vector;
        self.guarded += other.guarded;
        self.opaque += other.opaque;
        self.lane_branches += other.lane_branches;
        self.uniform_branches += other.uniform_branches;
        self.tracked += other.tracked;
        self.loaded += other.loaded;
        self.built += other.built;
        self.constant += other.constant;
        self.dynamic += other.dynamic;
        self.scalar += other.scalar;
        self.used += other.used;
        for (k, n) in other.untraced_used {
            *self.untraced_used.entry(k).or_default() += n;
        }
        self.unlisted += other.unlisted;
        self.io_programs += other.io_programs;
        self.io_raised += other.io_raised;
        self.interpolated += other.interpolated;
        self.vertex_values += other.vertex_values;
        self.compressed += other.compressed;
        self.emit_programs += other.emit_programs;
        self.emitted += other.emitted;
        self.validated += other.validated;
        self.pipelines += other.pipelines;
        self.cs_programs += other.cs_programs;
        self.cs_emitted += other.cs_emitted;
        self.cs_validated += other.cs_validated;
        self.cs_pipelines += other.cs_pipelines;
        self.ms_programs += other.ms_programs;
        self.ms_emitted += other.ms_emitted;
        self.ms_validated += other.ms_validated;
        self.ms_pipelines += other.ms_pipelines;
        self.replaced += other.replaced;
        self.live_quads += other.live_quads;
        self.live_quad_kills[0] += other.live_quad_kills[0];
        self.live_quad_kills[1] += other.live_quad_kills[1];
        self.live_quads_before += other.live_quads_before;
        self.lds_split += other.lds_split;
        self.lds_meetings[0] += other.lds_meetings[0];
        self.lds_meetings[1] += other.lds_meetings[1];
        for (s, o) in self.saved.iter_mut().zip(other.saved) {
            *s += o;
        }
        for (k, n) in other.exports {
            *self.exports.entry(k).or_default() += n;
        }
        self.lines.extend(other.lines);
        for (reason, (n, example)) in other.failed {
            self.failed.entry(reason).or_insert((0, example)).0 += n;
        }
    }
}

/// The optional checks after emission, one set per thread: a validator of
/// its own, and the host device, the one the threads share ([`open_host`])
/// or with `CMAC_TRANSLATE_ONE_HOST=0` the thread's own (vodka 9ce1d88,
/// PR #153; 2026-12-10).
struct Checks<'a> {
    validator: Option<Validator>,
    host: Option<&'a (Host, emit::HostShader)>,
    /// `--save`'s folder (with `--host`; 2026-12-25).
    save: Option<&'a Path>,
    /// The container being translated, by the hash a run's log names it (`--pipeline-report`'s rows).
    hash: String,
}

/// `cmac translate --host amd-*` (2026-12-25, the cut plan's X4a) or `--host nvidia`
/// (2026-12-27, the next plan's scale-3): the form the translator was told
/// (`cmac_gpu::offline::translate_as`, before anything translated), and `--save`.
pub struct Form {
    pub host: cmac_gpu::offline::OfflineHost,
    pub facts: cmac_gpu::offline::HostFacts,
    pub save: Option<PathBuf>,
}

/// What [`run`] made, for the load line (lows-4): the containers looked at and the workers.
pub struct Made {
    pub containers: usize,
    pub workers: usize,
}

/// `CMAC_TRANSLATE_ONE_HOST` (on unless `0` or `off`): with `--pipelines`
/// one host device is made for the whole batch and shared by the workers,
/// and the workers are three quarters of the processors (2 to 24), fewer
/// while Windows' commit headroom is low. Off: a device for each worker and
/// a worker for each processor, as before. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 9ce1d88, its PR #153 by NAJEMWEHBE (issue #129: a
/// device per worker, up to one per logical processor at once, used up the
/// commit charge), which has no switch; ported 2026-12-10.
fn one_host_switch(value: Option<&str>) -> bool {
    value.map(str::trim).is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// The host device pipelines are made on, with `pipelines`: one for the
/// whole batch, made by `make` (`Host::new`), whose error ends the batch.
/// One is enough: `Host` holds only an `ID3D12Device`, which the `windows`
/// crate declares `Send` and `Sync`, and D3D12 devices are free-threaded,
/// pipeline creation included (vodka 9ce1d88, PR #153; 2026-12-10).
fn open_host<H>(pipelines: bool, make: impl FnOnce() -> Result<H, String>) -> Result<Option<H>> {
    pipelines.then(make).transpose().map_err(anyhow::Error::msg)
}

/// Runs `work` on `threads` threads at once, each given the one `host`.
fn pool<H: Sync>(threads: usize, host: Option<&H>, work: impl Fn(Option<&H>) + Sync) {
    // With the stack a run's translating threads have (`cmac_gpu::pipeline::worker_stack_size`, 8 MiB
    // unless `CMAC_WORKER_STACK_MB`): from vodka (skuza-oss/vodka, GPL-3.0-or-later) open pull request
    // #905 (bc3e152, by rinsrevenge, its issue #481), 2026-12-12. A spawn the host refuses panics, as
    // `Scope::spawn` did.
    let stack = cmac_gpu::pipeline::worker_stack_size();
    std::thread::scope(|s| {
        for _ in 0..threads {
            let mut thread = std::thread::Builder::new();
            if let Some(stack) = stack {
                thread = thread.stack_size(stack);
            }
            thread.spawn_scoped(s, || work(host)).expect("a translating thread could not be started");
        }
    });
}

/// How many threads translate (`jobs`, else every one of `logical`
/// processors). With `pipelines` each also has the host driver compile,
/// which commits memory of its own: at most as many as a run's workers
/// (every processor, 2 to 24, since 2026-12-20, the owner: 16 workers on a 16-thread PC; an explicit `jobs` 1 to 24),
/// and of those what the commit headroom allows (`slots`,
/// `cmac_gpu::pipeline::compile_slots`). At least one. From vodka 9ce1d88,
/// PR #153 (2026-12-10).
fn worker_threads(jobs: Option<usize>, logical: usize, pipelines: bool, slots: impl Fn(usize) -> usize) -> usize {
    if !pipelines {
        return jobs.unwrap_or(logical).max(1);
    }
    let wanted = jobs.map_or_else(|| logical.clamp(2, 24), |j| j.clamp(1, 24));
    slots(wanted).clamp(1, wanted)
}

#[cfg(test)]
mod one_host_tests {
    //! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 9ce1d88, PR #153; 2026-12-10.
    use super::*;

    /// Stands in for the host device: counts how many are made.
    struct Device(u32);

    #[test]
    fn one_host_is_made_and_every_worker_shares_it() {
        let made = AtomicUsize::new(0);
        let host = open_host(true, || {
            made.fetch_add(1, Ordering::Relaxed);
            Ok(Device(7))
        })
        .unwrap();
        let seen = Mutex::new(Vec::new());
        // Two files of eight workers each.
        for _ in 0..2 {
            pool(8, host.as_ref(), |h| {
                lock(&seen).push(h.map(|d| (std::ptr::from_ref(d) as usize, d.0)));
            });
        }
        assert_eq!(made.load(Ordering::Relaxed), 1, "one device for the whole run");
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), 16);
        let first = seen[0].expect("workers are given the host");
        assert!(seen.iter().all(|s| *s == Some(first)), "every worker shares the one host");

        let none = open_host(false, || -> Result<Device, String> { panic!("no device without --pipelines") });
        assert!(none.unwrap().is_none());
        assert!(open_host(true, || -> Result<Device, String> { Err("no device".into()) }).is_err());
    }

    #[test]
    fn the_host_device_and_its_stub_are_shared_across_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Host>();
        shared::<emit::HostShader>();
    }

    #[test]
    fn workers_making_pipelines_are_bounded_by_commit_headroom() {
        // Translation alone: every logical processor, or as asked.
        assert_eq!(worker_threads(None, 32, false, |_| 1), 32);
        assert_eq!(worker_threads(Some(5), 32, false, |_| 1), 5);
        // With pipelines: the runtime's worker count at most, then the commit headroom's slots.
        assert_eq!(worker_threads(None, 32, true, |n| n), 24);
        assert_eq!(worker_threads(None, 8, true, |n| n), 8);
        assert_eq!(worker_threads(None, 16, true, |n| n), 16);
        assert_eq!(worker_threads(None, 32, true, |n| n.min(3)), 3);
        assert_eq!(worker_threads(Some(64), 32, true, |n| n.min(4)), 4);
        // An explicit --jobs is held to 24 workers at most too.
        assert_eq!(worker_threads(Some(64), 32, true, |n| n), 24);
        assert_eq!(worker_threads(Some(3), 32, true, |n| n), 3);
        assert_eq!(worker_threads(Some(0), 32, true, |_| 0), 1);
        assert_eq!(worker_threads(None, 1, false, |n| n), 1);
    }

    #[test]
    fn the_switch_is_on_unless_turned_off() {
        assert!(one_host_switch(None));
        assert!(one_host_switch(Some("1")));
        assert!(!one_host_switch(Some("0")));
        assert!(!one_host_switch(Some(" off ")));
    }
}

pub fn run(
    paths: Vec<PathBuf>,
    validate: bool,
    pipelines: bool,
    list: bool,
    jobs: Option<usize>,
    form: Option<Form>,
) -> Result<Made> {
    let paths = crate::default_paths(paths)?;
    if let Some(f) = &form {
        say_form(f)?;
    }
    // As the layer does, with our replacements (`shader_replace`).
    shader_replace::open().map_err(anyhow::Error::msg)?;
    // `CMAC_HOST_MAX_WAVE=32`: translate as for a host whose waves have
    // at most 32 lanes (as the runtime does on such a card).
    // (With `--host` the form said all of this already, as an AMD card's host device does.)
    if form.is_none() {
        if let Some(n) = host_max_wave_from_env(std::env::var("CMAC_HOST_MAX_WAVE").ok().as_deref()) {
            cmac_shader::emit::set_host_max_wave(n);
        }
        let nvidia = std::env::var("CMAC_HOST_NVIDIA").ok().is_some_and(|v| {
            let s = v.trim();
            s == "1" || s.eq_ignore_ascii_case("on") || s.eq_ignore_ascii_case("true")
        });
        cmac_shader::emit::set_host_nvidia(nvidia);
        // 2026-12-23. The learning parts (`cmac_gpu::new_work`) key translations: resolved as the game
        // resolves them, with the settings' lists and this PC's card (another maker's where the host is
        // said to be NVIDIA's). A device made below for the pipelines resolves them again, by its card.
        cmac_hle::settings::groups::publish();
        cmac_gpu::new_work::resolve_at_host(!nvidia && cmac_gpu::hwinfo::amd_card());
        cmac_shader::emit::set_new_work(cmac_gpu::new_work::bits());
    }
    let save = form.as_ref().and_then(|f| f.save.as_deref());
    if let Some(dir) = save {
        std::fs::create_dir_all(dir)?;
        // (A forced tuned sibling is made only once a key read the parts, as in play.)
        let _ = cmac_shader::emit::amd_code_key();
    }
    // (2026-12-22: `CMAC_SHADER_TRANSLATOR=lmb081` follows from more of the host than that.)
    cmac_gpu::lmb081::offline_host();
    let dll = validate.then(Validator::default_path).flatten();
    if validate {
        Validator::load(dll.as_deref()).map_err(anyhow::Error::msg)?;
        println!(
            "validator    {}",
            dll.as_ref()
                .map_or("dxil.dll".into(), |p| p.display().to_string())
        );
    }
    // One host device for the batch, shared by its workers, and no more
    // workers than the commit headroom allows (vodka 9ce1d88, PR #153;
    // 2026-12-10). `CMAC_TRANSLATE_ONE_HOST=0`: a device for each worker and
    // a worker for each processor, as before.
    let one_host = one_host_switch(std::env::var("CMAC_TRANSLATE_ONE_HOST").ok().as_deref());
    let device = open_host(pipelines && one_host, Host::new)?.map(|h| (h, host::stub_ps()));
    if pipelines && !one_host {
        Host::new().map_err(anyhow::Error::msg)?;
    }
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let threads = if one_host {
        worker_threads(jobs, logical, pipelines, cmac_gpu::pipeline::compile_slots)
    } else {
        jobs.unwrap_or(logical)
    };
    let seen = Mutex::new(HashSet::new());
    let total = Mutex::new(Tally::default());
    for root in &paths {
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_file() || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE {
                continue;
            }
            let Ok(data) = std::fs::read(entry.path()) else {
                continue;
            };
            let jobs = sources(&data);
            let next = AtomicUsize::new(0);
            let named = AtomicUsize::new(0);
            pool(threads.min(jobs.len()), device.as_ref(), |device| {
                if cmac_tracy::ON {
                    let n = named.fetch_add(1, Ordering::Relaxed);
                    cmac_tracy::thread_name(&format!("cmac-translate-{n}"));
                }
                let mut t = Tally {
                    list,
                    ..Tally::default()
                };
                // The shared device, or with `CMAC_TRANSLATE_ONE_HOST=0` one
                // of this thread's own, as before (2026-12-10).
                let own = (pipelines && device.is_none())
                    .then(|| Host::new().ok().map(|h| (h, host::stub_ps())))
                    .flatten();
                let mut checks = Checks {
                    validator: validate
                        .then(|| Validator::load(dll.as_deref()).ok())
                        .flatten(),
                    host: device.or(own.as_ref()),
                    save,
                    hash: String::new(),
                };
                while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    translate(job, entry.path(), &seen, &mut t, &mut checks);
                }
                lock(&total).merge(t);
            });
        }
    }
    let t = total.into_inner().unwrap_or_else(|e| e.into_inner());
    println!(
        "containers   {} ({} duplicates skipped)",
        t.containers, t.duplicates
    );
    println!(
        "programs     {} translated of {} ({} IR instructions)",
        t.translated, t.programs, t.instructions
    );
    println!(
        "structured   {} of {} ({} vector instructions, {} guarded, {} on opaque masks; \
         branches {} per lane, {} uniform)",
        t.structured,
        t.translated,
        t.vector,
        t.guarded,
        t.opaque,
        t.lane_branches,
        t.uniform_branches
    );
    println!(
        "resources    {} of {} tracked (descriptors {} loaded, {} built, {} constant; \
         {} scalar accesses; {} with a computed term)",
        t.tracked, t.translated, t.loaded, t.built, t.constant, t.scalar, t.dynamic
    );
    println!(
        "  used-resource entries {}: {} not traced {:?}; {} traced parameters not listed",
        t.used,
        t.untraced_used.values().sum::<usize>(),
        t.untraced_used,
        t.unlisted
    );
    println!(
        "I/O          {} of {} vertex and pixel programs raised ({} interpolations, \
         {} vertex values; exports {:?}, {} still f16 pairs)",
        t.io_raised, t.io_programs, t.interpolated, t.vertex_values, t.exports, t.compressed
    );
    println!(
        "DXIL         {} emitted of {} vertex and pixel programs; {} validated, {} pipelines",
        t.emitted, t.emit_programs, t.validated, t.pipelines
    );
    println!(
        "             {} emitted of {} compute programs; {} validated, {} pipelines",
        t.cs_emitted, t.cs_programs, t.cs_validated, t.cs_pipelines
    );
    println!(
        "             {} emitted of {} mesh programs; {} validated, {} pipelines",
        t.ms_emitted, t.ms_programs, t.ms_validated, t.ms_pipelines
    );
    println!(
        "live quads   {} pixel programs whose killed lanes go on with their quad ({} kills a quad \
         without a live lane leaves at, {} every lane goes on past; listed with --list); {} \
         translated with them leaving at the kill, as before",
        t.live_quads, t.live_quad_kills[0], t.live_quad_kills[1], t.live_quads_before
    );
    println!(
        "LDS meetings {} compute programs whose console waves are two host waves meeting around their \
         LDS accesses: {} meetings made, {} left out where no LDS write lies since they met (listed with --list)",
        t.lds_split, t.lds_meetings[0], t.lds_meetings[1]
    );
    let [_, refused, untranslated] = shader_replace::counts();
    println!(
        "replaced     {} programs by our own code; {refused} replacements refused, {untranslated} for programs that do not translate",
        t.replaced
    );
    if let Some(f) = &form {
        say_form_end(f, &t, list);
    }
    let mut lines = t.lines;
    lines.sort();
    for l in lines {
        println!("{l}");
    }
    let mut failed: Vec<_> = t.failed.into_iter().collect();
    failed.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    for (reason, (n, example)) in failed {
        println!("  {n:>7}  {reason}  (e.g. {example})");
    }
    Ok(Made { containers: t.containers, workers: threads })
}

/// `--host`'s first lines: the form and what the translator was told.
fn say_form(f: &Form) -> Result<()> {
    // (NVIDIA's form: passes read before it are the not-AMD default, which is NVIDIA's own.)
    if f.facts.passes_read_early && !f.facts.nvidia {
        anyhow::bail!("--host {}: the translator's passes were read before the host was said", f.host.words());
    }
    for name in ["CMAC_HOST_NVIDIA", "CMAC_HOST_MAX_WAVE"] {
        if std::env::var_os(name).is_some() {
            println!("host form    {name} is not read with --host (the form says the host)");
        }
    }
    let a = f.facts;
    if a.nvidia {
        // 2026-12-27 (the next plan's scale-3): what a byte compare with an AMD switch set rests on.
        let mut set: Vec<String> =
            std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned()).filter(|k| k.starts_with("CMAC_AMD_")).collect();
        set.sort();
        println!(
            "host form    nvidia (as an NVIDIA card's host device tells the translator in play): waves of {} lanes, \
             passes {:#x}, AMD card {}, view heap null slot {}, learning parts {:#x}; {} CMAC_AMD_* set (the ones offline::tests names are checked off on NVIDIA, \
             others unchecked; the one known to act on NVIDIA is named below){}",
            a.max_wave,
            cmac_shader::emit::shader_opt(),
            cmac_gpu::hwinfo::amd_card(),
            a.view_null_slot,
            cmac_gpu::new_work::bits(),
            set.len(),
            if set.is_empty() { String::new() } else { format!(" ({})", set.join(", ")) }
        );
        // (The one found acting on any host: `1` turns the split joins on whatever the card, by
        // larp-amd's rule; scale-3's first corpus run, 12 of 180 sampled compute programs.)
        if set.iter().any(|k| k == "CMAC_AMD_SPLIT_JOINS") {
            println!("host form    CMAC_AMD_SPLIT_JOINS acts on any host (its own rule): NOT off in NVIDIA's form");
        }
        return Ok(());
    }
    println!(
        "host form    {} (as its host device tells the translator in play): waves of {} lanes, AMD passes {:#x}, \
         before RDNA 4 {}, RDNA 3 {}, RX 6000 workarounds {}, view heap null slot {}, learning parts {:#x}",
        f.host.words(),
        a.max_wave,
        cmac_shader::emit::shader_opt(),
        a.pre_rdna4,
        a.rdna3,
        a.rdna2,
        a.view_null_slot,
        cmac_gpu::new_work::bits()
    );
    // 2026-12-27 (review of the next plan's scale-2): the overhaul's gate, setting and armed list,
    // as a run's start line says them, and a line per armed program keyed (its note).
    let start = cmac_gpu::amd_speed::translator_tune::OverhaulStart::now();
    println!("host form    {}", start.text());
    if !start.armed.is_empty() {
        emit::amd_speed::overhaul::set_note(say_overhaul_keyed);
        // (Review of the next plan's dk-1, finding 5: the hand transforms' per-program lines, as
        // a run logs them, so an offline gate shows dk-1's "bounds shared" counts too.)
        emit::amd_speed::overhaul::set_transform_note(say_overhaul_transform);
    }
    Ok(())
}

/// `--host`'s line per armed program keyed by the overhaul (the run's log line's words).
fn say_overhaul_keyed(n: &emit::amd_speed::overhaul::OverhaulNote) {
    println!("overhaul     {}", cmac_gpu::amd_speed::translator_tune::overhaul_text(n));
}

/// `--host`'s lines per hand transform run in an armed program (the run's log lines' words).
fn say_overhaul_transform(n: &emit::amd_speed::overhaul::TransformNote) {
    use cmac_gpu::amd_speed::translator_tune as tt;
    println!("transform    {}", tt::transform_text(n, emit::amd_speed::overhaul::transform_totals()));
    if let Some(line) = tt::shared_bounds_text(n) {
        println!("transform    {line}");
    }
}

/// `--host`'s closing lines: what was saved, the wave-vote fold's counts while armed, and the f16
/// narrowing's tally (`cmac_shader::emit::f16_native_summary`, its per-program lines with
/// `--list`).
fn say_form_end(f: &Form, t: &Tally, list: bool) {
    if let Some(dir) = &f.save {
        println!(
            "saved        {} translations as a run makes them ({} with the replacement a run uses, {} forced tuned \
             siblings) in {}",
            t.saved[0],
            t.saved[1],
            t.saved[2],
            dir.display()
        );
    }
    let armed = cmac_gpu::amd_speed::translator_tune::OverhaulStart::now().armed;
    if !armed.is_empty() {
        println!(
            "overhaul     {} armed programs, {} keys made with the overhaul (CMAC_AMD_OVERHAUL)",
            armed.len(),
            emit::amd_speed::overhaul::keyed()
        );
    }
    if emit::vote_fold_armed() {
        let c = emit::vote_fold_counts();
        println!("vote fold    {} programs looked at, {} wave votes, {} folded (CMAC_VOTE_FOLD)", c.programs, c.votes, c.folded);
    }
    if emit::mesh_one_site_armed() {
        let c = emit::mesh_one_site_counts();
        println!(
            "mesh sites   {} mesh programs looked at, {} rewritten, {} sites merged (CMAC_AMD_MESH_ONE_SITE)",
            c.programs, c.rewritten, c.sites_merged
        );
    }
    // 2026-12-25 (the cut plan's X3): the signed-zero fix-ups found and dropped, while armed, a
    // line per program too (`CMAC_AMD_ZERO_SIGN`).
    // (2026-12-28, translator plan round 1, lane szero: `CMAC_AMD_XR1_ZERO_FORM`'s tight test,
    // counted on the same lines while armed.)
    let form = emit::zero_form_armed();
    if emit::zero_sign_armed() || form {
        let t = emit::zero_sign_totals();
        let tight = |n: u64| if form { format!(", {n} made tight (CMAC_AMD_XR1_ZERO_FORM)") } else { String::new() };
        println!(
            "zero sign    {} programs looked at, {} fix-ups, {} dropped (sign reaches no output), {} dropped (no -0 \
             operand), {} kept (CMAC_AMD_ZERO_SIGN){}",
            t.programs,
            t.sites,
            t.dead,
            t.signs,
            t.kept,
            tight(t.tight)
        );
        for (h, c) in emit::zero_sign_programs() {
            let tight = if form { format!(", {} tight", c.tight) } else { String::new() };
            println!("zero sign    {h:016x}: {} fix-ups, {} dead, {} no -0, {} kept{tight}", c.sites, c.dead, c.signs, c.kept);
        }
    }
    // 2026-12-25 (the cut plan's X7): the programs `CMAC_AMD_GUARD_SELECTS` named, while armed,
    // and what its if-regions did in each.
    if emit::guard_sel_armed() {
        let t = emit::guard_sel_totals();
        println!(
            "guard sel    {} programs, {} if-regions, {} selects made phis, {} moved (CMAC_AMD_GUARD_SELECTS)",
            t.programs, t.regions, t.selects, t.sunk
        );
        for (h, c) in emit::guard_sel_programs() {
            println!("guard sel    {h:016x}: {} if-regions, {} selects, {} moved", c.regions, c.selects, c.sunk);
        }
    }
    // 2026-12-28 (translator round 1, lane guard): the programs `CMAC_AMD_XR1_MED3_TRIM` lowered,
    // while armed, and their non-IEEE med3 sites and NaN selects dropped.
    if emit::xr1_med3_trim_armed() {
        let t = emit::xr1_med3_totals();
        println!(
            "med3 trim    {} programs, {} non-IEEE med3 sites, {} NaN selects dropped (CMAC_AMD_XR1_MED3_TRIM)",
            t.programs, t.sites, t.trimmed
        );
        for (h, c) in emit::xr1_med3_programs() {
            println!("med3 trim    {h:016x}: {} sites, {} dropped", c.sites, c.trimmed);
        }
    }
    // 2026-12-25 (the cut plan's P11-K1): the programs `CMAC_AMD_GATHER_HOIST` named, while armed,
    // and the loop-invariant arithmetic moved and the reads or handles kept in each.
    if emit::gather_hoist_armed() {
        let t = emit::gather_hoist_totals();
        println!("gather hoist {} programs, {} moved, {} kept (CMAC_AMD_GATHER_HOIST)", t.programs, t.moved, t.kept);
        for (h, c) in emit::gather_hoist_programs() {
            println!("gather hoist {h:016x}: {} moved, {} kept", c.moved, c.kept);
        }
    }
    // 2026-12-25 (the cut plan's P11-K9): the programs `CMAC_AMD_ONE_EXIT` named, while armed.
    if emit::one_exit_armed() {
        let c = emit::one_exit_counts();
        println!("one exit     {} taken, {} kept, {} branches wave-wide (CMAC_AMD_ONE_EXIT)", c.taken, c.kept, c.wide);
        for (h, o) in emit::one_exit_programs() {
            match o {
                emit::OneExitOutcome::Taken { wide } => println!("one exit     {h:016x}: taken, {wide} branches wave-wide"),
                emit::OneExitOutcome::Kept { wide } => println!("one exit     {h:016x}: kept ({wide} branches found)"),
            }
        }
    }
    // 2026-12-28 (the translator plan's phase 3b): the programs `CMAC_AMD_XR3B_WAVE` took, while armed.
    if emit::console_wave_armed() {
        let c = emit::console_wave_counts();
        println!("xr3b wave    {} declared 32, {} kept (CMAC_AMD_XR3B_WAVE)", c.declared, c.kept);
        for (h, o) in emit::console_wave_programs() {
            match o {
                Ok(w) => println!("xr3b wave    {h:016x}: declared {w}"),
                Err(k) => println!("xr3b wave    {h:016x}: kept ({})", k.words()),
            }
        }
    }
    // 2026-12-28 (translator round 1, lane "fma"): the position programs
    // `CMAC_AMD_XR1_FMA_FUSE` fused (every FMad made Fma), while armed.
    {
        use emit::amd_speed::translator_tune::fma_fuse as ff;
        if ff::armed() {
            let c = ff::counts();
            println!("fma fuse     {} programs, {} FMad made Fma, {} runs (CMAC_AMD_XR1_FMA_FUSE)", c.programs, c.fused, c.runs);
        }
    }
    // 2026-12-28 (translator phase 3 follow-up): the empty forwarding blocks
    // `CMAC_AMD_XR3_FORWARDERS` removed (and left), while armed.
    {
        use emit::amd_speed::translator_tune::forwarders as fw;
        if fw::armed() {
            let c = fw::counts();
            println!("forwarders   {} programs, {} removed, {} left, {} runs (CMAC_AMD_XR3_FORWARDERS)", c.programs, c.removed, c.left, c.runs);
        }
    }
    // 2026-12-28 (translator phase 3 reopt): the programs `CMAC_AMD_XR3_COMBINE` folded, while armed.
    {
        use emit::amd_speed::translator_tune::xr3_combine as xc;
        if xc::armed() {
            let c = xc::counts();
            println!("xr3 combine  {} programs, {} i64 truncs narrowed, {} compare/select folds, {} runs (CMAC_AMD_XR3_COMBINE)", c.programs, c.narrowed, c.selects, c.runs);
        }
    }
    // 2026-12-28 (order 66 row 7): the programs `CMAC_AMD_HELPER_OWN` took, while armed, and their
    // pixel helper selects folded.
    if emit::helper_own_armed() {
        let t = emit::helper_own_totals();
        println!(
            "helper own   {} programs, {} helper selects, {} folded, {} not uniform, {} other shape (CMAC_AMD_HELPER_OWN)",
            t.programs, t.sites, t.folded, t.not_uniform, t.other
        );
        for (h, c) in emit::helper_own_programs() {
            println!("helper own   {h:016x}: {} sites, {} folded, {} not uniform, {} other", c.sites, c.folded, c.not_uniform, c.other);
        }
    }
    // 2026-12-25 (the cut plan's P11-K6): the programs `CMAC_AMD_SCALAR_READS` named, while
    // armed, and their scalar buffer loads read through the first lane.
    if emit::scalar_reads_armed() {
        let t = emit::scalar_reads_totals();
        println!(
            "scalar reads {} programs, {} computed-address scalar loads, {} first lane, {} left (CMAC_AMD_SCALAR_READS)",
            t.programs, t.sites, t.first_lane, t.left
        );
        for (h, c) in emit::scalar_reads_programs() {
            println!("scalar reads {h:016x}: {} sites, {} first lane, {} left, proof {}", c.sites, c.first_lane, c.left, if c.proved { "ran" } else { "none" });
        }
    }
    // 2026-12-25 (the cut plan's X15): the programs `CMAC_AMD_DEAD_LDS` named, while armed.
    if emit::dead_lds_armed() {
        let t = emit::dead_lds_totals();
        println!(
            "dead lds     {} programs, {} with their group memory dropped ({} dwords, {} stores) (CMAC_AMD_DEAD_LDS)",
            t.programs, t.stripped, t.dwords, t.stores
        );
    }
    match emit::half_alu_state() {
        Ok(true) => {
            let c = emit::half_alu_counts();
            println!("half alu     {} programs, {} native half sites, {} kept on the f32 form (CMAC_AMD_HALF_ALU)", c.programs, c.native, c.kept);
        }
        // (the AMD default, unset, is nothing to refuse off an AMD host's form)
        Err(emit::HalfAluRefusal::NotAmd) if emit::half_alu_from_default() => {}
        Err(why) => println!("half alu     refused: {} (CMAC_AMD_HALF_ALU)", why.text()),
        Ok(false) => {}
    }
    // 2026-12-25 (the cut plan's X2 value form): the narrowings with a value form and the widens
    // that read one, a line per program too (`CMAC_AMD_HALF_VALUE`).
    if emit::half_value_armed() {
        let t = emit::half_value_totals();
        println!("half value   {} programs, {} value forms made, {} widens read one (CMAC_AMD_HALF_VALUE)", t.programs, t.made, t.widens);
        for (h, c) in emit::half_value_programs() {
            println!("half value   {h:016x}: {} made, {} widens", c.made, c.widens);
        }
    }
    // 2026-12-28 (the translator plan's round 1, lane f16): the shorter narrowings, a line per
    // program too (`CMAC_AMD_XR1_F16_VALUE`, `CMAC_AMD_XR1_F16_RTZ`).
    if emit::f16_xr1_armed(emit::F16Xr1Form::Value) || emit::f16_xr1_armed(emit::F16Xr1Form::Rtz) {
        let t = emit::f16_xr1_totals();
        println!("xr1 f16      {} programs, {} to nearest even, {} toward zero (CMAC_AMD_XR1_F16_VALUE / _RTZ)", t.programs, t.value, t.rtz);
        for (h, c) in emit::f16_xr1_programs() {
            println!("xr1 f16      {h:016x}: {} to nearest even, {} toward zero", c.value, c.rtz);
        }
    }
    if let Some(summary) = emit::f16_native_summary() {
        println!("{summary}");
        if list {
            for line in emit::f16_native_programs() {
                println!("{line}");
            }
        }
    }
}

/// `--save` (2026-12-25, the cut plan's X4a): the container's program as a run's pipeline worker
/// makes it (`cmac_gpu::offline::translation`), by the names a run's `CMAC_SHADER_SAVE` gives:
/// `<hash>.<stage>.dxil`, and `<hash>.<stage>.replaced.dxil` where the run uses a replacement; a
/// `CMAC_TUNE_FORCE` entry for it also as `<hash>.<stage>.tuned-<knobs>.dxil`, made as a run
/// makes the forced sibling. With `--list` a mesh program's output sites (`cmac_gpu::meshsites`).
fn save_as_run(bytes: &[u8], hash: &str, dir: &Path, t: &mut Tally, example: &dyn Fn() -> String) {
    // (2026-12-27, the next plan's scale-3 review: what is written is `cmac_gpu::offline::program_save`'s,
    // shared with its corpus test; a forced tuned sibling only for an AMD card's form, as in play.)
    let made = match cmac_gpu::offline::program_save(bytes, hash) {
        Ok(made) => made,
        Err(e) => return t.fail(format!("as a run makes it: {e}"), example),
    };
    let stem = dir.join(format!("{hash}.{}", made.stage));
    for (suffix, kind, dxil) in &made.files {
        let written = std::fs::write(format!("{}.{suffix}", stem.display()), dxil);
        match (kind, written) {
            (SavedKind::Translation, Ok(())) => t.saved[0] += 1,
            (SavedKind::Translation, Err(e)) => return t.fail(format!("--save: {e}"), example),
            (SavedKind::Replaced, Ok(())) => t.saved[1] += 1,
            (SavedKind::Replaced, Err(_)) => {}
            (SavedKind::Quad, Ok(())) => {}
            (SavedKind::Quad, Err(_)) => t.fail("--save: a quad variant not written".into(), example),
            (SavedKind::Tuned, Ok(())) => t.saved[2] += 1,
            (SavedKind::Tuned, Err(_)) => t.fail("--save: a tuned sibling not written".into(), example),
        }
    }
    for failure in made.failures {
        t.fail(failure, example);
    }
    for note in &made.notes {
        println!("{note}");
    }
    if t.list && made.stage == "mesh"
        && let Some(s) = cmac_gpu::meshsites::of_container(&made.translation.dxil)
    {
        t.lines.push(format!(
            "{}  mesh output sites: emitIndices {}, vertex outputs {} ({} stored at more than one site), primitive \
             outputs {} ({}), indices not the lane's {}{}",
            example(),
            s.emit_sites,
            s.vertex_outputs,
            s.vertex_multi,
            s.primitive_outputs,
            s.primitive_multi,
            s.non_lane,
            if s.stages() { "; the staging shape" } else { "" }
        ));
    }
}

fn translate(
    source: &Source,
    path: &Path,
    seen: &Mutex<HashSet<blake3::Hash>>,
    t: &mut Tally,
    checks: &mut Checks,
) {
    let example = || format!("{}{}", path.display(), source.label());
    let Some(bytes) = source.bytes() else {
        return t.fail("corrupt record".into(), example);
    };
    // The hash a run's log names the shader by (`hash=` in "first bind",
    // "shader does not translate", "host pipeline refused").
    let hash = blake3::hash(&bytes).to_hex()[..16].to_owned();
    let _zone = cmac_tracy::zone!("translate (offline)", "{hash}");
    let example = || format!("{}{} #{hash}", path.display(), source.label());
    checks.hash.clone_from(&hash);
    t.containers += 1;
    let Ok(container) = Container::parse(&bytes) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    let Some(dxil) = container.part(FourCC::DXIL).map(|p| p.data) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    // `~`: the hash of the code alone; containers that differ only around
    // it are translated once, the others listed as duplicates of it.
    let code = blake3::hash(dxil);
    let code8 = code.to_hex()[..8].to_owned();
    let example = || format!("{} ~{code8}", example());
    if let Some(dir) = checks.save {
        save_as_run(&bytes, &hash, dir, t, &example);
    }
    if !lock(seen).insert(code) {
        t.duplicates += 1;
        if t.list {
            t.lines.push(format!("{}  duplicate", example()));
        }
        return;
    }
    let programs = match native_programs(dxil) {
        Ok(p) => p,
        Err(e) => return t.fail(e.to_string(), example),
    };
    // 2026-12-18. `CMAC_SHADER_TRANSLATOR=vodka077`: by vodka 0.7.7's translator, as at run time
    // every program but one with a replacement (`cmac_gpu::vodka077::translates`).
    if cmac_gpu::vodka077::translates(&bytes) {
        return translate_by_vodka(&bytes, &example, t, checks);
    }
    // 2026-12-22. `CMAC_SHADER_TRANSLATOR=lmb081`: by LMB v0.8.1's, likewise.
    if cmac_gpu::lmb081::translates(&bytes) {
        return translate_by_lmb(&bytes, &example, t, checks);
    }
    translate_programs(&container, &hash, programs, &example, t, checks);
}

/// 2026-12-18. [`translate_programs`] by vodka 0.7.7's translator
/// (`cmac_gpu::vodka077::offline`, which goes about each program as vodka's own offline
/// command does), so that what `CMAC_EMIT_DUMP` writes can be compared with vodka's dumps
/// byte for byte. A program whose translation at run time would be other bytes is a failure.
fn translate_by_vodka(bytes: &[u8], example: &dyn Fn() -> String, t: &mut Tally, checks: &mut Checks) {
    let programs = match cmac_gpu::vodka077::offline(bytes) {
        Ok(programs) => programs,
        Err(e) => return t.fail(e, example),
    };
    for p in programs {
        let label = || format!("{} {:?}", example(), p.stage);
        t.programs += 1;
        match p.shader {
            Ok(shader) => {
                t.translated += 1;
                *counter(t, p.stage, 0) += 1;
                *counter(t, p.stage, 1) += 1;
                t.live_quads_before += usize::from(p.without_live_quads);
                if p.as_at_run_time == Some(false) {
                    t.fail("vodka077: the translation at run time is other bytes".into(), label);
                }
                check(shader, t, checks, label);
            }
            Err(reason) => t.fail(reason, label),
        }
    }
}

/// 2026-12-22. [`translate_programs`] by LMB v0.8.1's translator (`cmac_gpu::lmb081::offline`):
/// each program in every form a run may ask for (as it is, without promoted bindings, and a
/// pixel program with the quad mask), each translated twice and compared. Counted as one
/// program a form. A program that took vodka 0.7.7's translation in its place is listed with
/// the reason, and so is what each form promotes (`promoted` counts: constant views, shader
/// resource views, unordered-access views, tables).
fn translate_by_lmb(bytes: &[u8], example: &dyn Fn() -> String, t: &mut Tally, checks: &mut Checks) {
    for p in cmac_gpu::lmb081::offline(bytes) {
        let label = || format!("{} {}", example(), p.form);
        t.programs += 1;
        match p.shader {
            Ok(shader) => {
                t.translated += 1;
                *counter(t, shader.stage, 0) += 1;
                *counter(t, shader.stage, 1) += 1;
                if let Some(reason) = &p.fell_back {
                    t.lines.push(format!("{}  lmb081: by vodka 0.7.7's translator: {reason}", label()));
                } else if t.list {
                    let [cbvs, srvs, uavs, tables] = p.promoted;
                    t.lines.push(format!("{}  lmb081: promoted cbv {cbvs} srv {srvs} uav {uavs} table {tables}", label()));
                }
                check(shader, t, checks, label);
            }
            Err(reason) => t.fail(reason, label),
        }
    }
}

fn translate_programs(
    container: &Container,
    hash: &str,
    programs: Vec<NativeProgram>,
    example: &dyn Fn() -> String,
    t: &mut Tally,
    checks: &mut Checks,
) {
    for p in programs {
        // A pixel program whose killed lanes go on with their quad and does not translate so:
        // once more with them leaving at the kill, as `emit::translate` does
        // (`structure::without_live_quads`).
        let mut first = Tally { list: t.list, ..Tally::default() };
        let emitted = translate_program(container, hash, &p, example, &mut first, checks);
        let quads = || {
            cmac_shader::spill::build(&p).is_ok_and(|q| !structure::live_quad_sources(&q).is_empty())
        };
        if emitted || !quads() {
            t.merge(first);
            continue;
        }
        let mut again = Tally { list: t.list, ..Tally::default() };
        if structure::without_live_quads(|| translate_program(container, hash, &p, example, &mut again, checks)) {
            again.live_quads_before += 1;
            if again.list {
                // (the reason, and where: the example's offset)
                let why = first.failed.iter().next().map_or(String::new(), |(why, (_, e))| {
                    format!("{why}{}", e.rfind(" at 0x").map_or("", |at| &e[at..]))
                });
                again.lines.push(format!(
                    "{} {:?}  killed lanes leave at the kill, as before (going on with their quad: {why})",
                    example(),
                    p.stage
                ));
            }
        }
        t.merge(again);
    }
}

/// [`translate_programs`] of one program: whether it was emitted.
fn translate_program(
    container: &Container,
    hash: &str,
    p: &NativeProgram,
    example: &dyn Fn() -> String,
    t: &mut Tally,
    checks: &mut Checks,
) -> bool {
    let _zone = cmac_tracy::zone!("translate program", "{:?}", p.stage);
    t.programs += 1;
    let mut emitted = false;
    match cmac_shader::spill::build(p) {
        Ok(program) => {
            // Listed structure walks as host ray queries, as the layer translates them.
            let program = emit::sites::substituted(container, p, &program).unwrap_or(program);
            t.translated += 1;
            t.instructions += program.blocks.iter().map(|b| b.insts.len()).sum::<usize>();
            // Per-lane descriptors are traced on the per-lane form; its
            // failure is listed after the resources' and I/O's.
            let structured = structure::structure(&program);
            let lanes = structured.as_ref().ok();
            let res = match resource::track(&program, &p.layout, p.stage, lanes) {
                Ok(r) => {
                    tally_resources(p, &r, t);
                    Some(r)
                }
                Err(ShaderError::Unsupported { offset, what }) => {
                    t.fail(format!("resources: {what}"), || {
                        format!("{} {:?} at {offset:#x}", example(), p.stage)
                    });
                    None
                }
                Err(e) => {
                    t.fail(e.to_string(), || format!("{} {:?}", example(), p.stage));
                    None
                }
            };
            let graphics = matches!(p.stage, HwStage::Vs | HwStage::Ps);
            let compute = p.stage == HwStage::Cs;
            let mut raised = None;
            if graphics || compute || p.stage == HwStage::Ms {
                t.io_programs += usize::from(graphics);
                match io::raise(&program, p) {
                    Ok(r) => {
                        if graphics {
                            tally_io(&r, t);
                        }
                        raised = Some(r);
                    }
                    Err(ShaderError::Unsupported { offset, what }) => t
                        .fail(format!("I/O: {what}"), || {
                            format!("{} {:?} at {offset:#x}", example(), p.stage)
                        }),
                    Err(e) => t.fail(e.to_string(), || format!("{} {:?}", example(), p.stage)),
                }
            }
            let structured = match structured {
                Ok(s) => {
                    tally_structured(&program, &s, t);
                    Some(s)
                }
                Err(e) => {
                    let reason = match e {
                        ShaderError::Unsupported { what, .. } => format!("structure: {what}"),
                        ShaderError::Isa { reason, .. } => format!("structure: {reason}"),
                        e => e.to_string(),
                    };
                    t.fail(reason, || format!("{} {:?}", example(), p.stage));
                    None
                }
            };
            if let (Some(r), Some(i), Some(s)) = (res, raised, structured) {
                let label = || format!("{} {:?}", example(), p.stage);
                *counter(t, p.stage, 0) += 1;
                match emit::emit(container, p, &program, &s, &i, &r) {
                    Ok(mut shader) => {
                        *counter(t, p.stage, 1) += 1;
                        emitted = true;
                        // Kills whose killed lanes go on with their quad.
                        let [by_quad, on] = emit::live_quads_lowered();
                        if by_quad + on > 0 {
                            t.live_quads += 1;
                            t.live_quad_kills[0] += by_quad as usize;
                            t.live_quad_kills[1] += on as usize;
                            if t.list {
                                t.lines.push(format!(
                                    "{}  killed lanes go on with their quad: {by_quad} kills a quad without a live lane leaves at, {on} every lane goes on past",
                                    label()
                                ));
                            }
                        }
                        let [made, left] = shader.lds_meetings;
                        if made + left > 0 {
                            t.lds_split += 1;
                            t.lds_meetings[0] += made as usize;
                            t.lds_meetings[1] += left as usize;
                            if t.list {
                                t.lines.push(format!("{}  LDS meetings: {made} made, {left} left out", label()));
                            }
                        }
                        // As the layer does, our own code in place of
                        // the translation's; the checks below are then of it.
                        let replaced = shader_replace::stage_name(shader.stage)
                            .and_then(|stage| shader_replace::apply(hash, stage, &mut shader));
                        if let Some(file) = replaced {
                            t.replaced += 1;
                            if t.list {
                                t.lines.push(format!("{}  replaced by {}", label(), file.display()));
                            }
                        }
                        check(shader, t, checks, label);
                    }
                    Err(ShaderError::Unsupported { offset, what }) => t
                        .fail(format!("emit: {what}"), || {
                            format!("{} at {offset:#x}", label())
                        }),
                    Err(e) => t.fail(format!("emit: {e}"), label),
                }
            }
        }
        Err(e) => {
            let reason = match e {
                ShaderError::Unsupported { what, .. } => format!("unsupported: {what}"),
                e => e.to_string(),
            };
            t.fail(reason, || format!("{} {:?}", example(), p.stage));
        }
    }
    if !emitted && let Some(stage) = shader_replace::stage_name(p.stage) {
        // As the layer does: a replacement with an interface of its own made from the layout.
        let replaced = shader_replace::without_translation(hash, stage, p).and_then(|mut shader| {
            shader_replace::apply(hash, stage, &mut shader).map(|file| (shader, file))
        });
        match replaced {
            Some((shader, file)) => {
                t.replaced += 1;
                let label = || format!("{} {:?}", example(), p.stage);
                if t.list {
                    t.lines.push(format!("{}  replaced without a translation by {}", label(), file.display()));
                }
                check(shader, t, checks, label);
            }
            None => shader_replace::untranslated(hash, stage),
        }
    }
    emitted
}

/// Validates an emitted shader if asked to.
fn check(
    mut shader: emit::HostShader,
    t: &mut Tally,
    checks: &mut Checks,
    label: impl Fn() -> String,
) {
    if t.list && !shader.half_views.is_empty() {
        t.lines.push(format!(
            "{}  moves halves as unsigned integers through table places {:?} ({} accesses)",
            label(),
            shader.half_views,
            shader.half_accesses
        ));
    }
    if t.list && !shader.slot_views.is_empty() {
        t.lines.push(format!(
            "{}  takes as a view's slot alone the table entries (table, entry) {:?}",
            label(),
            shader.slot_views
        ));
    }
    if t.list && shader.root_srvs.contains(&emit::SLOT_SHIFTS) {
        t.lines.push(format!("{}  adds raw view shifts (t253)", label()));
    }
    // `CMAC_EMIT_DUMP` with `--list`: every emitted shader as a file.
    if t.list
        && let Ok(dir) = std::env::var("CMAC_EMIT_DUMP")
    {
        let name: String = label()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let _ = std::fs::write(
            format!("{dir}/{}.dxil", &name[name.len().saturating_sub(100)..]),
            &shader.dxil,
        );
    }
    // (A borrowed device now: vodka 9ce1d88, PR #153; 2026-12-10.)
    if let Some((h, stub_ps)) = checks.host {
        // (2026-12-27, the next plan's scale-5: a row before the driver compiles, so a hang names
        // its program, and a row after, with the time and the outcome.)
        let stage = format!("{:?}", shader.stage);
        report_pipeline(&PipelineRow::Start { hash: &checks.hash, stage: &stage });
        let started = std::time::Instant::now();
        let made = match shader.stage {
            HwStage::Vs => h.pipeline(&shader, stub_ps).map(drop),
            HwStage::Cs => h.compute_pipeline(&shader).map(drop),
            HwStage::Ms => h.mesh_pipeline(&shader, stub_ps).map(drop),
            _ => host::stub_vs(&shader).and_then(|vs| h.pipeline(&vs, &shader).map(drop)),
        };
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let error = made.as_ref().err().map(ToString::to_string);
        report_pipeline(&PipelineRow::End { hash: &checks.hash, stage: &stage, ms, error: error.as_deref() });
        match made {
            Ok(()) => {
                *counter(t, shader.stage, 3) += 1;
                if t.list {
                    t.lines.push(format!("{}  pipeline created", label()));
                }
            }
            Err(e) => t.fail(format!("pipeline: {e}"), &label),
        }
    }
    let Some(v) = checks.validator.as_mut() else {
        return;
    };
    match v.validate(&mut shader.dxil) {
        Ok(()) => {
            *counter(t, shader.stage, 2) += 1;
            if t.list {
                t.lines.push(format!("{}  validated", label()));
            }
        }
        Err(text) => {
            let first = text
                .lines()
                .find(|l| l.contains("error"))
                .unwrap_or(text.lines().next().unwrap_or(""))
                .to_owned();
            if let Ok(dir) = std::env::var("CMAC_EMIT_DUMP") {
                let n = t
                    .failed
                    .get(&format!("validator: {first}"))
                    .map_or(0, |f| f.0);
                if n < 3 {
                    let name = format!(
                        "{dir}/{}_{n}",
                        first
                            .chars()
                            .filter(char::is_ascii_alphanumeric)
                            .take(40)
                            .collect::<String>()
                    );
                    let _ = std::fs::write(format!("{name}.dxil"), &shader.dxil);
                    let _ = std::fs::write(format!("{name}.txt"), format!("{}\n{text}", label()));
                }
            }
            t.fail(format!("validator: {first}"), label);
        }
    }
}

/// `--pipeline-report FILE` (2026-12-27, the next plan's scale-5, the driver compile sweep G6):
/// one tab-separated row as each host pipeline starts and one as it ends, flushed at once, so a
/// driver that hangs or ends the process leaves the program it was compiling as a start with no
/// end. The file starts with [`PIPELINE_REPORT_HEAD`]. Asked before [`run`].
static PIPELINE_REPORT: std::sync::OnceLock<Mutex<std::fs::File>> = std::sync::OnceLock::new();

/// The pipeline report's first line.
pub const PIPELINE_REPORT_HEAD: &str = "# cmac pipeline report 1: start|made|refused, hash, stage, ms, error";

/// Opens `--pipeline-report`'s file (written anew) for this run's rows.
pub fn pipeline_report(path: &Path) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    writeln!(file, "{PIPELINE_REPORT_HEAD}")?;
    let _ = PIPELINE_REPORT.set(Mutex::new(file));
    Ok(())
}

/// A row of the pipeline report.
#[derive(Debug, PartialEq)]
enum PipelineRow<'a> {
    Start { hash: &'a str, stage: &'a str },
    End { hash: &'a str, stage: &'a str, ms: f64, error: Option<&'a str> },
}

impl PipelineRow<'_> {
    /// The row's line (pure): tabs and line ends in an error become spaces.
    fn line(&self) -> String {
        match self {
            Self::Start { hash, stage } => format!("start\t{hash}\t{stage}"),
            Self::End { hash, stage, ms, error: None } => format!("made\t{hash}\t{stage}\t{ms:.1}"),
            Self::End { hash, stage, ms, error: Some(e) } => {
                let e: String = e.chars().map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c }).collect();
                format!("refused\t{hash}\t{stage}\t{ms:.1}\t{}", e.trim())
            }
        }
    }
}

/// Writes `row` to the pipeline report, if one was asked for, and flushes it.
fn report_pipeline(row: &PipelineRow) {
    use std::io::Write;
    if let Some(file) = PIPELINE_REPORT.get() {
        let mut file = lock(file);
        let _ = writeln!(file, "{}", row.line());
        let _ = file.flush();
    }
}

#[cfg(test)]
#[test]
fn a_pipeline_rows_line_names_the_program_and_its_outcome() {
    let start = PipelineRow::Start { hash: "39f0e9aeb156a61c", stage: "Cs" };
    assert_eq!(start.line(), "start\t39f0e9aeb156a61c\tCs");
    let made = PipelineRow::End { hash: "39f0e9aeb156a61c", stage: "Cs", ms: 70012.04, error: None };
    assert_eq!(made.line(), "made\t39f0e9aeb156a61c\tCs\t70012.0");
    let refused = PipelineRow::End { hash: "5ad3a82b1c3cc63a", stage: "Ps", ms: 3.0, error: Some("0x80070057\tbad\r\nargs ") };
    let line = refused.line();
    assert_eq!(line.split('\t').collect::<Vec<_>>(), ["refused", "5ad3a82b1c3cc63a", "Ps", "3.0", "0x80070057 bad  args"]);
}

/// Emission counts of `stage`'s kind: 0 programs, 1 emitted, 2 validated,
/// 3 pipelines.
fn counter(t: &mut Tally, stage: HwStage, k: usize) -> &mut usize {
    let [a, b, c, d] = match stage {
        HwStage::Cs => [
            &mut t.cs_programs,
            &mut t.cs_emitted,
            &mut t.cs_validated,
            &mut t.cs_pipelines,
        ],
        HwStage::Ms => [
            &mut t.ms_programs,
            &mut t.ms_emitted,
            &mut t.ms_validated,
            &mut t.ms_pipelines,
        ],
        _ => [
            &mut t.emit_programs,
            &mut t.emitted,
            &mut t.validated,
            &mut t.pipelines,
        ],
    };
    [a, b, c, d].into_iter().nth(k).expect("0 to 3")
}

fn tally_io(r: &io::Io, t: &mut Tally) {
    t.io_raised += 1;
    for (_, i) in &r.interps {
        match i {
            io::Interp::Interpolated { .. } => t.interpolated += 1,
            io::Interp::Vertex { .. } => t.vertex_values += 1,
            io::Interp::Weighted { .. } => t.interpolated += 1,
        }
    }
    for e in &r.exports {
        let kind = match e.target {
            io::Target::Color(_) => "color",
            io::Target::Depth => "depth",
            io::Target::Null => "null",
            io::Target::Position(_) => "position",
            io::Target::Param { .. } => "param",
            io::Target::Unread => "unread param",
            io::Target::Primitive => "primitive",
            io::Target::PrimitiveParam { .. } => "primitive param",
        };
        *t.exports.entry(kind).or_default() += 1;
        t.compressed += usize::from(e.compressed);
    }
}

fn tally_resources(p: &NativeProgram, r: &resource::Resources, t: &mut Tally) {
    t.tracked += 1;
    t.scalar += r.scalar.len();
    t.dynamic += r.scalar.iter().filter(|s| s.1.dynamic.is_some()).count();
    let address = |load| r.scalar.iter().find(|s| s.0 == load).map(|s| s.1);
    let mut traced = HashSet::new();
    for leaf in r.descriptors.iter().flat_map(|d| d.source.leaves()) {
        let a = match *leaf {
            resource::Source::Loaded { load, .. } | resource::Source::Fetched { load, .. } => {
                t.loaded += 1;
                address(load)
            }
            resource::Source::Built { address, .. } => {
                t.built += 1;
                t.dynamic += usize::from(address.dynamic.is_some());
                Some(address)
            }
            resource::Source::Constant(_) => {
                t.constant += 1;
                None
            }
            resource::Source::Phi { .. }
            | resource::Source::Select { .. }
            | resource::Source::Lanes { .. }
            | resource::Source::LanePhi { .. } => {
                unreachable!("leaves are no phis, selects or per-lane choices")
            }
        };
        // Heaps hold dynamic resources, which no used entry lists; code
        // tables are no root parameter.
        if let Some(a) = a
            && a.param != resource::CODE
            && !matches!(
                p.layout[a.param].root,
                RootType::ResourceHeap | RootType::SamplerHeap
            )
        {
            traced.insert(p.layout[a.param].user_data);
        }
    }
    // Root constants are listed as a CBV, read straight from the SGPRs.
    traced.extend(
        r.params
            .iter()
            .map(|&(_, param, _)| &p.layout[param])
            .filter(|l| l.root == RootType::Constants)
            .map(|l| l.user_data),
    );
    let listed: HashSet<u8> = p.used.iter().map(|u| u.user_data).collect();
    t.used += p.used.len();
    // Immediate samplers are literals in the code: the distinct sampler
    // values (decoded) are matched against the listed entries, which do not
    // say which value is whose.
    let mut values: Vec<emit::StaticSampler> = Vec::new();
    for d in r
        .descriptors
        .iter()
        .filter(|d| d.role == resource::Role::Sampler)
    {
        for leaf in d.source.leaves() {
            if let resource::Source::Constant(words) = leaf
                && let Ok(w) = <[u32; 4]>::try_from(&words[..words.len().min(4)])
            {
                let s = emit::StaticSampler::from_words(w);
                if !values.contains(&s) {
                    values.push(s);
                }
            }
        }
    }
    // Engines often declare equal samplers at several registers, so equal
    // values may stand for several entries, but never more values than
    // entries.
    let immediate = p
        .used
        .iter()
        .filter(|u| u.root == RootType::ImmediateSampler)
        .count();
    let samplers_match = !values.is_empty() && values.len() <= immediate;
    let matched = |u: &&cmac_shader::UsedResource| {
        if u.root == RootType::ImmediateSampler {
            samplers_match
        } else {
            traced.contains(&u.user_data)
        }
    };
    for u in p.used.iter().filter(|u| !matched(u)) {
        *t.untraced_used
            .entry(format!("{:?} via {:?}", u.kind, u.root))
            .or_default() += 1;
    }
    t.unlisted += traced.difference(&listed).count();
}

fn tally_structured(program: &ir::Program, s: &structure::Structured, t: &mut Tally) {
    t.structured += 1;
    for (block, guards) in program.blocks.iter().zip(&s.guards) {
        t.vector += block
            .insts
            .iter()
            .filter(|i| i.read(ir::Reg::S(ir::EXEC)).is_some())
            .count();
        for &g in guards.iter().flatten() {
            t.guarded += 1;
            let support = s.bools.support(g);
            t.opaque += usize::from(support.iter().any(|a| matches!(a, Atom::Opaque(..))));
        }
    }
    for exit in &s.exits {
        if let LaneExit::Branch { when, .. } = *exit {
            if s.bools
                .support(when)
                .iter()
                .all(|a| matches!(a, Atom::Uniform(_)))
            {
                t.uniform_branches += 1;
            } else {
                t.lane_branches += 1;
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Parses the `CMAC_HOST_MAX_WAVE` override. Trim shell-added whitespace,
/// as other CMAC switches do.
fn host_max_wave_from_env(value: Option<&str>) -> Option<u32> {
    value.and_then(|value| value.trim().parse().ok())
}

#[cfg(test)]
mod host_max_wave_tests {
    use super::host_max_wave_from_env;

    #[test]
    fn host_max_wave_accepts_shell_whitespace() {
        assert_eq!(host_max_wave_from_env(Some("32 ")), Some(32));
        assert_eq!(host_max_wave_from_env(Some(" 64\n")), Some(64));
        assert_eq!(host_max_wave_from_env(Some("\t32\r\n")), Some(32));
    }

    #[test]
    fn host_max_wave_ignores_missing_or_invalid_values() {
        for value in [None, Some(""), Some("   "), Some("abc"), Some("4294967296")] {
            assert_eq!(host_max_wave_from_env(value), None, "{value:?}");
        }
    }
}

/// 2026-12-25. One program `CMAC_AMD_HALF_ALU` took, as its latest lowering made it (the
/// translator's note, `cmac_shader::emit::set_half_alu_note`).
pub(crate) fn half_alu_line(n: &cmac_shader::emit::HalfAluNote) {
    println!(
        "half alu     {:016x}: {} native ({}), {} kept ({})",
        n.program,
        n.sites.native_total(),
        n.sites.native_text(),
        n.sites.kept_total(),
        n.sites.kept_text()
    );
}

/// 2026-12-27 (the next plan's nvref-5 and uniform-3). The offline translate's lowering
/// diagnostics: the ablation switches (`CMAC_DIAG_NO_*`, read in a diagnostics build only) are
/// read from here on and said once, and each K6 program's strike tally is printed as lowered.
pub(crate) fn lowering_diag_start() {
    use cmac_shader::emit::amd_speed::lower_diag;
    lower_diag::set_offline();
    lower_diag::set_note(lowering_diag_line);
    if let Some(line) = lower_diag::ablation_line(lower_diag::taken()) {
        println!("{line}");
    }
}

/// One K6 program's strike tally (the translator's note, `lower_diag::set_note`).
fn lowering_diag_line(_program: u64, _tally: &cmac_shader::emit::amd_speed::lower_diag::StrikeTally, line: &str) {
    println!("{line}");
}
