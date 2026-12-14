//! The offline batch: every shader found goes through the translator, and
//! what it cannot handle yet is tallied (decision 0003).

pub(crate) mod host_wave;
pub(crate) mod scan_skip;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use mudskipper_shader::emit::host::{self, Host};
use mudskipper_shader::emit::{self, validator::Validator};
use mudskipper_shader::structure::{self, Atom, LaneExit};
use mudskipper_shader::{
    Container, FourCC, HwStage, NativeProgram, RootType, ShaderError, ir, native_programs,
};
use mudskipper_shader::{io, resource};

use crate::shader::{MAX_FILE, Source, scan::FileScan, sources};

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
    /// The same for geometry programs.
    gs_programs: usize,
    gs_emitted: usize,
    gs_validated: usize,
    gs_pipelines: usize,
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
        self.gs_programs += other.gs_programs;
        self.gs_emitted += other.gs_emitted;
        self.gs_validated += other.gs_validated;
        self.gs_pipelines += other.gs_pipelines;
        for (k, n) in other.exports {
            *self.exports.entry(k).or_default() += n;
        }
        self.lines.extend(other.lines);
        for (reason, (n, example)) in other.failed {
            self.failed.entry(reason).or_insert((0, example)).0 += n;
        }
    }
}

/// Emitted shaders by label, shared between threads.
type Kept = std::sync::Arc<Mutex<Vec<(String, emit::HostShader)>>>;

/// The optional checks after emission, one set per thread.
struct Checks {
    /// Shaders named in `MUD_PAIRS` (`vs+ps,...`, label substrings),
    /// kept to build those pipelines after the walk.
    keep: Option<Kept>,
    validator: Option<Validator>,
    host: Option<(Host, emit::HostShader)>,
}

/// Worker threads for `--jobs`: every logical core when it is not given, as
/// its help says, `--warm` included, and never fewer than one.
fn worker_threads(jobs: Option<usize>) -> usize {
    jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
        .max(1)
}

/// `translate --warm <file>`: the containers whose hash the file names are
/// translated into the run's shader cache, on `jobs` threads; nothing is
/// made on the GPU. A run of the title then finds them there instead of
/// translating each at its first use.
pub fn warm(paths: Vec<PathBuf>, file: &Path, jobs: Option<usize>, wave: Option<u32>) -> Result<()> {
    // `--warm all`: every container found, whatever its hash.
    let all = file.as_os_str() == "all";
    let mut wanted: HashSet<String> = HashSet::new();
    if !all {
        let text = std::fs::read_to_string(file)?;
        for line in text.lines() {
            for word in line.split(|c: char| !c.is_ascii_hexdigit()) {
                if word.len() == 16 {
                    wanted.insert(word.to_ascii_lowercase());
                }
            }
        }
        anyhow::ensure!(!wanted.is_empty(), "no 16-digit shader hash in {}", file.display());
    }
    // `MUD_WARM_SECONDS=<n>`: stop taking new shaders after n seconds
    // (what is done stays in the cache; the next warm-up goes on from there).
    let limit = std::env::var("MUD_WARM_SECONDS").ok().and_then(|v| v.trim().parse::<u64>().ok());
    let cfg = mudskipper_core::Config::load()?;
    mudskipper_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    let paths = crate::default_paths(paths)?;
    let threads = worker_threads(jobs);
    let began = std::time::Instant::now();
    let done = Mutex::new(HashSet::new());
    let counts = [const { AtomicUsize::new(0) }; 5];
    for root in &paths {
        for entry in walkdir::WalkDir::new(root).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE {
                continue;
            }
            let Ok(data) = std::fs::read(entry.path()) else {
                continue;
            };
            let jobs = sources(&data);
            let next = AtomicUsize::new(0);
            std::thread::scope(|s| {
                for _ in 0..threads.min(jobs.len()) {
                    host_wave::spawn(s, wave, || {
                        while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let Some(bytes) = job.bytes() else {
                                continue;
                            };
                            let hash = blake3::hash(&bytes).to_hex()[..16].to_owned();
                            if limit.is_some_and(|n| began.elapsed().as_secs() >= n) {
                                counts[3].fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                            if (!all && !wanted.contains(&hash)) || !lock(&done).insert(hash) {
                                continue;
                            }
                            let n = counts[4].fetch_add(1, Ordering::Relaxed) + 1;
                            if n.is_multiple_of(1000) {
                                println!("warm-up      {n} shaders so far, {:.0} s", began.elapsed().as_secs_f64());
                            }
                            let which = match mudskipper_hle::modules::d3d12x::warm_shader(&bytes) {
                                Ok(true) => 0,
                                Ok(false) => 1,
                                Err(_) => 2,
                            };
                            counts[which].fetch_add(1, Ordering::Relaxed);
                        }
                    });
                }
            });
        }
    }
    let [translated, there, failed] = [0, 1, 2].map(|i| counts[i].load(Ordering::Relaxed));
    let asked = if all { "all".to_owned() } else { wanted.len().to_string() };
    let stopped = if counts[3].load(Ordering::Relaxed) > 0 { " (stopped at the time limit)" } else { "" };
    println!(
        "warm-up      {asked} hashes asked, {} found: {translated} translated now, {there} in the cache already, {failed} do not translate; {:.1} s on {threads} threads{stopped}",
        translated + there + failed,
        began.elapsed().as_secs_f64()
    );
    Ok(())
}

pub fn run(
    paths: Vec<PathBuf>,
    validate: bool,
    pipelines: bool,
    list: bool,
    jobs: Option<usize>,
    wave: Option<u32>,
) -> Result<()> {
    // Dumped shaders and validator reports are game-derived (rule #1).
    if let Some(dir) = std::env::var_os("MUD_EMIT_DUMP") {
        mudskipper_core::ensure_outside_repo(Path::new(&dir))?;
    }
    let paths = crate::default_paths(paths)?;
    let host_caps = if pipelines {
        let host = Host::new(false).map_err(anyhow::Error::msg)?;
        if let Some(name) = host.adapter_name() {
            println!("pipeline adapter: {name}");
        }
        host.translation_caps()
    } else {
        None
    };
    // Without MUD_HOST_WAVE / MUD_HOST_MAX_WAVE (`wave`, set per
    // worker), translate as for the adapter the pipelines are made on.
    if wave.is_none()
        && let Some((lanes, _)) = host_caps
    {
        mudskipper_shader::emit::set_host_max_wave(lanes);
    }
    // `MUD_HOST_RDNA=1`: as for an AMD RDNA card (`MUD_RDNA_FLOAT`).
    let rdna = std::env::var_os("MUD_HOST_RDNA").map_or_else(|| host_caps.is_some_and(|(_, rdna)| rdna), |v| v == "1");
    mudskipper_shader::emit::set_host_rdna(rdna);
    // Over-cap mesh programs unsplit as on an AMD card (`MUD_MESH_SPLIT`).
    mudskipper_shader::emit::set_host_mesh_unsplit(rdna);
    let dll = validate.then(Validator::default_path).flatten();
    if validate {
        Validator::load(dll.as_deref()).map_err(anyhow::Error::msg)?;
        println!(
            "validator    {}",
            dll.as_ref()
                .map_or("dxil.dll".into(), |p| p.display().to_string())
        );
    }
    let pairs: Vec<(String, String)> = std::env::var("MUD_PAIRS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|p| p.split_once('+'))
        .map(|(v, p)| (v.trim().to_owned(), p.trim().to_owned()))
        .collect();
    let kept = std::sync::Arc::new(Mutex::new(Vec::new()));
    let threads = worker_threads(jobs);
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
            std::thread::scope(|s| {
                for _ in 0..threads.min(jobs.len()) {
                    host_wave::spawn(s, wave, || {
                        let mut t = Tally {
                            list,
                            ..Tally::default()
                        };
                        let mut checks = Checks {
                            keep: (!pairs.is_empty()).then(|| kept.clone()),
                            validator: validate
                                .then(|| Validator::load(dll.as_deref()).ok())
                                .flatten(),
                            host: pipelines
                                .then(|| Host::new(false).ok().map(|h| (h, host::stub_ps())))
                                .flatten(),
                        };
                        while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                            translate(job, entry.path(), &seen, &mut t, &mut checks);
                        }
                        lock(&total).merge(t);
                    });
                }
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
        "             {} emitted of {} geometry programs; {} validated, {} pipelines",
        t.gs_emitted, t.gs_programs, t.gs_validated, t.gs_pipelines
    );
    if !pairs.is_empty() {
        let host = Host::new(false).map_err(anyhow::Error::msg)?;
        let kept = lock(&kept);
        let find = |name: &str| kept.iter().find(|(l, _)| l.contains(name));
        for (v, p) in &pairs {
            let made = match (find(v), find(p)) {
                (Some((_, vs)), Some((_, ps))) => if vs.stage == HwStage::Ms {
                    host.mesh_pipeline(vs, ps)
                } else {
                    host.pipeline(vs, ps)
                }
                .map(|_| "pipeline created".to_owned())
                .unwrap_or_else(|e| e),
                _ => "not emitted".to_owned(),
            };
            println!("pair {v} + {p}: {made}");
        }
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
    Ok(())
}

/// Every shader found into the cache runs translate from.
pub fn precompile(paths: Vec<PathBuf>, jobs: Option<usize>, list: Option<PathBuf>, progress: bool) -> Result<()> {
    use std::io::Write as _;
    let cfg = mudskipper_core::Config::load()?;
    let shaders_dir = cfg.cache_subdir("shaders")?;
    mudskipper_hle::modules::d3d12x::use_shader_cache(shaders_dir.clone());
    let paths = crate::default_paths(paths)?;
    let threads = worker_threads(jobs);
    let started = std::time::Instant::now();
    // B1 (the loading review, 2026-12-12; `MUD_SCAN_SKIP`, on unset): the
    // scan is passed over where the last full one's record has this key and
    // all its translations are still in the cache (`scan_skip`).
    let translator = mudskipper_hle::modules::d3d12x::scan_key();
    let scan_key = (!translator.is_empty()).then(|| scan_skip::key(&paths, &translator, MAX_FILE)).flatten();
    let why_scan = match &scan_key {
        None => "a game file or folder could not be looked at".to_owned(),
        Some(_) if !scan_skip::on() => "MUD_SCAN_SKIP=0".to_owned(),
        Some(_) if list.is_some() => "--list asks for each shader's outcome".to_owned(),
        // (`MUD_WARM_ALL_COMPUTE`: the book in the pipelines' folder beside the cache's.)
        #[cfg(windows)]
        Some(_) if mudskipper_hle::known_pipelines::compute::due(&shaders_dir.with_file_name("pipelines")) => {
            "MUD_WARM_ALL_COMPUTE: the game's compute programs are not in the pipeline book yet".to_owned()
        }
        Some(key) => match scan_skip::fresh(&shaders_dir, key) {
            Ok(stamp) => return passed_over(&shaders_dir, &stamp, progress, started),
            Err(why) => why,
        },
    };
    println!("shader scan: every game file is read ({why_scan})");
    let files_total = if progress {
        let mut total = 0usize;
        for root in &paths {
            for entry in walkdir::WalkDir::new(root).into_iter().filter_map(Result::ok) {
                if entry.file_type().is_file() && entry.metadata().is_ok_and(|m| m.len() <= MAX_FILE) {
                    total += 1;
                }
            }
        }
        println!("PROGRESS shaders 0 {total} 0 0");
        let _ = std::io::stdout().flush();
        total
    } else {
        0
    };
    let seen = Mutex::new(HashSet::new());
    let done = AtomicUsize::new(0);
    let last_emit_ms = AtomicUsize::new(0);
    let failed = Mutex::new(BTreeMap::<String, (usize, String)>::new());
    let lines = Mutex::new(Vec::<String>::new());
    // The cache entry of each translation, for the scan's record (B1); set
    // where one was kept outside the cache.
    let entries = Mutex::new(Vec::<PathBuf>::new());
    let unkept = std::sync::atomic::AtomicBool::new(false);
    let mut scan = FileScan::new(MAX_FILE, false);
    let mut files_done = 0usize;
    for root in &paths {
        for (path, data) in scan.files(root) {
            let jobs = sources(&data);
            let next = AtomicUsize::new(0);
            std::thread::scope(|s| {
                for _ in 0..threads.min(jobs.len()) {
                    s.spawn(|| {
                        while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let Some(bytes) = job.bytes() else { continue };
                            let hash = blake3::hash(&bytes);
                            if !lock(&seen).insert(hash) {
                                continue;
                            }
                            // (`MUD_WARM_ALL_COMPUTE`: a compute program, for the pipeline book.)
                            #[cfg(windows)]
                            mudskipper_hle::known_pipelines::compute::offer(&bytes);
                            // A translator panic is that program's failure, not the
                            // whole step's (2026-12-12: `MUD_LOOP_PROBE` panicked in
                            // one program, the step ended and no game started).
                            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                mudskipper_hle::modules::d3d12x::precompile_at(&bytes)
                            }))
                            .unwrap_or_else(|panic| Err(format!("the translator panicked: {}", panic_text(panic.as_ref()))));
                            match made {
                                Ok((_, entry)) => {
                                    match entry {
                                        Some(entry) => lock(&entries).push(entry),
                                        None => unkept.store(true, Ordering::Relaxed),
                                    }
                                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                                    if n.is_multiple_of(1000) {
                                        println!("{n} shaders in the cache, {:.0} s", started.elapsed().as_secs_f64());
                                    }
                                    if progress {
                                        let ms = started.elapsed().as_millis() as usize;
                                        let prev = last_emit_ms.load(Ordering::Relaxed);
                                        if ms.saturating_sub(prev) >= 150
                                            && last_emit_ms
                                                .compare_exchange(prev, ms, Ordering::Relaxed, Ordering::Relaxed)
                                                .is_ok()
                                        {
                                            println!(
                                                "PROGRESS shaders {files_done} {files_total} {n} {}",
                                                ms / 1000
                                            );
                                            let _ = std::io::stdout().flush();
                                        }
                                    }
                                }
                                Err(why) => {
                                    let hex = hash.to_hex()[..16].to_owned();
                                    if list.is_some() {
                                        let line = format!("{hex}\t{}{}\t{why}", path.display(), job.label());
                                        lock(&lines).push(line);
                                    }
                                    let mut failed = lock(&failed);
                                    failed.entry(why).or_insert((0, hex)).0 += 1;
                                }
                            }
                        }
                    });
                }
            });
            files_done += 1;
            if progress {
                let ms = started.elapsed().as_millis() as usize;
                let prev = last_emit_ms.load(Ordering::Relaxed);
                if ms.saturating_sub(prev) >= 120 || files_done == files_total {
                    last_emit_ms.store(ms, Ordering::Relaxed);
                    println!(
                        "PROGRESS shaders {files_done} {files_total} {} {}",
                        done.load(Ordering::Relaxed),
                        ms / 1000
                    );
                    let _ = std::io::stdout().flush();
                }
            }
        }
    }
    let total_done = done.load(Ordering::Relaxed);
    if total_done > 0 {
        let key = mudskipper_hle::modules::d3d12x::translation_key();
        if !key.is_empty() {
            let _ = std::fs::write(shaders_dir.join("last-build.txt"), format!("{key} {total_done}\n"));
        }
    }
    if progress {
        let elapsed = started.elapsed().as_secs();
        println!("PROGRESS shaders {files_total} {files_total} {total_done} {elapsed}");
        let _ = std::io::stdout().flush();
    }
    let failed = failed.into_inner().unwrap_or_else(|e| e.into_inner());
    if let Some(list) = &list {
        let mut lines = lines.into_inner().unwrap_or_else(|e| e.into_inner());
        lines.sort();
        std::fs::write(list, lines.join("\n") + "\n")?;
    }
    println!(
        "{} shaders in the cache, {} do not translate, {:.0} s",
        total_done,
        failed.values().map(|f| f.0).sum::<usize>(),
        started.elapsed().as_secs_f64()
    );
    let (stale, refreshed, changed) = mudskipper_hle::modules::d3d12x::stale_shaders();
    if stale > 0 {
        println!(
            "{refreshed} of {stale} translations an earlier build of the translator had cached translated again, {changed} came out different{}",
            if changed > 0 {
                " (a change of the translator's output: mudskipper_shader::TRANSLATOR_VERSION should have been bumped)"
            } else {
                ""
            }
        );
    }
    // `MUD_WARM_ALL_COMPUTE`: the game's compute programs the pipeline book
    // does not have yet go into it, for `mudskipper warm` to make.
    #[cfg(windows)]
    if mudskipper_hle::known_pipelines::compute::on() {
        let book = shaders_dir.with_file_name("pipelines");
        match mudskipper_hle::known_pipelines::compute::add_offered(&book) {
            Ok((added, offered)) => println!(
                "pipeline book: {added} of the game's {offered} compute programs added for warm to make (MUD_WARM_ALL_COMPUTE)"
            ),
            Err(e) => println!("pipeline book: the game's compute programs could not be added ({e}) (MUD_WARM_ALL_COMPUTE)"),
        }
    }
    // The scan's record (B1): kept only where the next scan could find
    // nothing else, else taken away.
    let entries = entries.into_inner().unwrap_or_else(|e| e.into_inner());
    let why_not = if scan_key.is_none() {
        Some("a game file or folder could not be looked at")
    } else if !scan.clean() {
        Some("a game file could not be read")
    } else if unkept.load(Ordering::Relaxed) || entries.len() != total_done {
        Some("a translation was kept outside the cache")
    } else if total_done == 0 {
        Some("no shader is in the cache")
    } else if !failed.keys().all(|why| scan_skip::translator_failure(why)) {
        Some("a translation failed for another reason than the translator's")
    } else {
        None
    };
    match (why_not, scan_key) {
        (None, Some(key)) => {
            let stamp = scan_skip::Stamp {
                key,
                files: scan.files_read(),
                shaders: total_done,
                failed: failed.iter().map(|(why, (n, hash))| (why.clone(), *n, hash.clone())).collect(),
                entries,
            };
            match scan_skip::write(&shaders_dir, &stamp) {
                Ok(()) => println!(
                    "shader scan: record kept; the next Translate passes over the scan while the game's files, the translator and its settings stay as they are (MUD_SCAN_SKIP)"
                ),
                Err(e) => println!("shader scan: its record could not be kept ({e}); the next Translate scans again"),
            }
        }
        (why, _) => {
            scan_skip::remove(&shaders_dir);
            println!("shader scan: no record kept ({}); the next Translate scans again", why.unwrap_or("no key"));
        }
    }
    for (why, (n, hash)) in failed {
        println!("  {n:>5}  {why}  (e.g. {hash})");
    }
    println!("{scan}");
    Ok(())
}

/// The Translate step with its scan passed over (B1, `scan_skip`): what the
/// last full scan found is said as it said it, and the launcher shown it
/// done.
fn passed_over(shaders_dir: &Path, stamp: &scan_skip::Stamp, progress: bool, started: std::time::Instant) -> Result<()> {
    use std::io::Write as _;
    let key = mudskipper_hle::modules::d3d12x::translation_key();
    if !key.is_empty() {
        let _ = std::fs::write(shaders_dir.join("last-build.txt"), format!("{key} {}\n", stamp.shaders));
    }
    let failed: usize = stamp.failed.iter().map(|f| f.1).sum();
    println!(
        "shader scan passed over (MUD_SCAN_SKIP; =0 scans anyway): the game's files, the translator and its settings are as the \
         last full scan found them, and all {} of its translations are in the cache; {:.2} s",
        stamp.shaders,
        started.elapsed().as_secs_f64()
    );
    if progress {
        println!("PROGRESS shaders {0} {0} {1} {2}", stamp.files, stamp.shaders, started.elapsed().as_secs());
        let _ = std::io::stdout().flush();
    }
    println!("{} shaders in the cache, {failed} do not translate, {:.0} s", stamp.shaders, started.elapsed().as_secs_f64());
    for (why, n, hash) in &stamp.failed {
        println!("  {n:>5}  {why}  (e.g. {hash})");
    }
    println!("file scan: passed over ({} files read by the last full scan)", stamp.files);
    Ok(())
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
    // Diagnostics: `MUD_TRANSLATE_ONLY=<hash prefix>,...` translates
    // those containers alone.
    static ONLY: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let only = ONLY.get_or_init(|| {
        std::env::var("MUD_TRANSLATE_ONLY")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_lowercase())
            .filter(|h| !h.is_empty())
            .collect()
    });
    if !only.is_empty() && !only.iter().any(|o| hash.starts_with(o.as_str())) {
        return;
    }
    let example = || format!("{}{} #{hash}", path.display(), source.label());
    t.containers += 1;
    let Ok(container) = Container::parse(&bytes) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    let Some(dxil) = container.part(FourCC::DXIL).or(container.part(FourCC::ACCC)).map(|p| p.data) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    // `~`: the hash of the code alone; containers that differ only around
    // it are translated once, the others listed as duplicates of it.
    let code = blake3::hash(dxil);
    let code8 = code.to_hex()[..8].to_owned();
    let example = || format!("{} ~{code8}", example());
    // `MUD_DUMP_MATCH=<dir>;<text>|<text>...`: the containers whose
    // line holds one of the texts (a name, `#hash`), as the title has them.
    if let Ok(spec) = std::env::var("MUD_DUMP_MATCH")
        && let Some((dir, texts)) = spec.split_once(';')
    {
        let line = example();
        if texts.split('|').any(|text| !text.is_empty() && line.contains(text)) {
            let name: String = source
                .label()
                .chars()
                .skip_while(|c| *c != ' ')
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .take(70)
                .collect();
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(std::path::Path::new(dir).join(format!("{name}.{hash}.cdxil")), &bytes[..]);
        }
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
    // `MUD_FAIL_DUMP=<dir>`: the first 3 containers of each failure reason, as the title
    // has them (`.cdxil`), to work on a translator gap offline
    let dump = std::env::var_os("MUD_FAIL_DUMP");
    let before: Option<BTreeMap<String, usize>> = dump.as_ref().map(|_| t.failed.iter().map(|(k, v)| (k.clone(), v.0)).collect());
    translate_programs(&container, programs, &example, t, checks);
    if let (Some(dir), Some(before)) = (dump, before) {
        for (reason, (n, _)) in &t.failed {
            let was = before.get(reason).copied().unwrap_or(0);
            if *n > was && was < 3 {
                let stem: String = reason.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(60).collect();
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{stem}_{was}.cdxil")), &bytes[..]);
            }
        }
    }
}

fn translate_programs(container: &Container, programs: Vec<NativeProgram>, example: &dyn Fn() -> String, t: &mut Tally, checks: &mut Checks) {
    for p in programs {
        t.programs += 1;
        match mudskipper_shader::spill::build(&p) {
            Ok(program) => {
                t.translated += 1;
                t.instructions += program.blocks.iter().map(|b| b.insts.len()).sum::<usize>();
                // Per-lane descriptors are traced on the per-lane form; its
                // failure is listed after the resources' and I/O's.
                let structured = structure::structure(&program);
                let lanes = structured.as_ref().ok();
                let res = match resource::track(&program, &p.layout, p.stage, lanes) {
                    Ok(r) => {
                        tally_resources(&p, &r, t);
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
                if graphics || compute || matches!(p.stage, HwStage::Ms | HwStage::Gs) {
                    t.io_programs += usize::from(graphics);
                    match io::raise(&program, &p) {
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
                    // (`MUD_INDEX_PROBE`: every program probed here, to check the form.)
                    let emitted = if emit::index_probe_slots().is_empty() {
                        emit::emit_with_retries(container, &p, &program, &s, &i, &r)
                    } else {
                        emit::with_index_probe(&[], || emit::emit_with_retries(container, &p, &program, &s, &i, &r))
                    };
                    // A mesh program's plan of real counts (2026-12-14), in its `--list` lines.
                    // (With the maxima, why, where real counts were tried.)
                    let plan = emit::take_mesh_counts_plan();
                    let why = emit::take_mesh_counts_why();
                    let label = || match (plan, &why) {
                        (Some(plan), Some(why)) if p.stage == HwStage::Ms => format!("{} counts={plan} ({why})", label()),
                        (Some(plan), None) if p.stage == HwStage::Ms => format!("{} counts={plan}", label()),
                        _ => label(),
                    };
                    match emitted {
                        Ok(shader) => {
                            census_line(&label(), &p, &program, &shader);
                            console_dump(t, &label(), &p, &program);
                            *counter(t, p.stage, 1) += 1;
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
    }
}

/// `MUD_SHADER_CENSUS=<file>`: one line per emitted program, appended:
/// its label, the console program's instructions by encoding class (a
/// static count of the whole program as its machine code has it, waits and
/// all, not of one thread's path; of the control class its waits `c_wait`
/// and branches `c_branch`), and the
/// host module's instructions by kind (`emit::census::KINDS`).
fn census_line(label: &str, native: &NativeProgram, p: &ir::Program, shader: &emit::HostShader) {
    use std::io::Write;
    use mudskipper_shader::gfx10::Fields;
    static OUT: std::sync::OnceLock<Option<Mutex<std::fs::File>>> = std::sync::OnceLock::new();
    let Some(out) = OUT.get_or_init(|| {
        let path = std::env::var_os("MUD_SHADER_CENSUS")?;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        Some(Mutex::new(file))
    }) else {
        return;
    };
    let Some(census) = emit::census::take(&shader.dxil) else {
        return;
    };
    // total, vector, scalar, descriptor loads, buffer and memory, image, LDS,
    // control, other; then of control the waits and the branches.
    // Counted over the console's machine code as decoded (2026-12-12): the IR
    // (`p`) leaves out what only schedules (`s_waitcnt*`, `s_nop`, ...), so a
    // census against the host's code (RGA's, which has its waits) gave "branches
    // and waits 5x" where the console's own waits were simply not counted
    // (RaytracingResolve 1,351 console waits and branches against 1,962 on the
    // host, not 441). The IR's count, where the code does not decode.
    let class = |fields: &Fields| match fields {
        Fields::Valu(_) => 1,
        Fields::Sop { .. } => 2,
        Fields::Smem { .. } => 3,
        Fields::Buffer { .. } | Fields::Flat { .. } => 4,
        Fields::Image { .. } => 5,
        Fields::Ds { .. } => 6,
        Fields::Sopp { .. } => 7,
        _ => 8,
    };
    let mut console = [0u32; 11];
    let mut count = |name: &str, k: usize| {
        console[0] += 1;
        console[k] += 1;
        if name.starts_with("s_waitcnt") {
            console[9] += 1;
        } else if name.starts_with("s_cbranch") || name == "s_branch" {
            console[10] += 1;
        }
    };
    match mudskipper_shader::gfx10::decode(&native.code) {
        Ok(insts) => {
            for inst in &insts {
                count(inst.name().unwrap_or(""), class(&inst.fields(native.wave64)));
            }
        }
        Err(_) => {
            for inst in p.blocks.iter().flat_map(|b| &b.insts) {
                count(inst.name(), class(&inst.fields));
            }
        }
    }
    let mut line = format!("{label}\twave64={}\tvgprs={}", u8::from(native.wave64), native.vgprs);
    for (name, n) in ["c_total", "c_valu", "c_sop", "c_smem", "c_buffer", "c_image", "c_ds", "c_sopp", "c_other", "c_wait", "c_branch"]
        .iter()
        .zip(console)
    {
        line.push_str(&format!("\t{name}={n}"));
    }
    for (name, n) in emit::census::KINDS.iter().zip(census.counts) {
        line.push_str(&format!("\t{name}={n}"));
    }
    line.push('\n');
    let _ = lock(out).write_all(line.as_bytes());
}

/// A dumped shader's path without its extension: `dir`, then the label's
/// last 100 characters with all but letters and digits as `_`.
fn dump_stem(dir: &str, label: &str) -> String {
    let name: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("{dir}/{}", &name[name.len().saturating_sub(100)..])
}

/// `MUD_EMIT_DUMP` with `--list`: the console program in SP3 text beside
/// its translation (`<stem>.sp3`; each block headed by its byte offset), to
/// read the two side by side and count what the translation adds. A block's
/// copies (which share its offset) are written once.
fn console_dump(t: &Tally, label: &str, native: &NativeProgram, p: &ir::Program) {
    use std::fmt::Write as _;
    if !t.list {
        return;
    }
    let Ok(dir) = std::env::var("MUD_EMIT_DUMP") else {
        return;
    };
    let mut text = String::new();
    let mut seen = std::collections::HashSet::new();
    for b in &p.blocks {
        if !seen.insert(b.offset) {
            continue;
        }
        let _ = writeln!(text, "label_{:x}:", b.offset);
        for inst in &b.insts {
            let _ = writeln!(text, "  {}", inst.machine.text(native.wave64));
        }
    }
    let _ = std::fs::write(format!("{}.sp3", dump_stem(&dir, label)), text);
}

/// Validates an emitted shader if asked to.
fn check(
    mut shader: emit::HostShader,
    t: &mut Tally,
    checks: &mut Checks,
    label: impl Fn() -> String,
) {
    if let Some(keep) = &checks.keep {
        lock(keep).push((label(), shader.clone()));
    }
    // With `--list`: a hash of the module and of what the host binds for it,
    // to show which shaders a change to the translator touches.
    if t.list {
        let hash = blake3::hash(format!("{shader:?}").as_bytes()).to_hex();
        t.lines.push(format!("{}  emitted {}", label(), &hash[..16]));
    }
    // `MUD_EMIT_DUMP` with `--list`: every emitted shader as a file.
    if t.list
        && let Ok(dir) = std::env::var("MUD_EMIT_DUMP")
    {
        let stem = dump_stem(&dir, &label());
        let _ = std::fs::write(format!("{stem}.dxil"), &shader.dxil);
        // With `--pipelines`: the pipeline's root signature, serialized, and
        // the stub program beside it, for offline tools (Radeon GPU Analyzer).
        if let Some((h, stub_ps)) = &checks.host
            && let Ok((root, partner)) = h.pipeline_root_signature_bytes(&shader, stub_ps)
        {
            let _ = std::fs::write(format!("{stem}.rs.bin"), root);
            if let Some(partner) = partner {
                let _ = std::fs::write(format!("{stem}.partner.dxil"), &partner.dxil);
            }
        }
    }
    if let Some((h, stub_ps)) = &checks.host {
        let made = match shader.stage {
            HwStage::Vs => h.pipeline(&shader, stub_ps).map(drop),
            HwStage::Cs => h.compute_pipeline(&shader).map(drop),
            HwStage::Ms => h.mesh_pipeline(&shader, stub_ps).map(drop),
            HwStage::Gs => h.geometry_pipeline(&shader, stub_ps).map(drop),
            _ => host::stub_vs(&shader).and_then(|vs| h.pipeline(&vs, &shader).map(drop)),
        };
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
        if t.list && checks.host.is_none() {
            t.lines.push(format!("{}  emitted", label()));
        }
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
            if let Ok(dir) = std::env::var("MUD_EMIT_DUMP") {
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
        HwStage::Gs => [
            &mut t.gs_programs,
            &mut t.gs_emitted,
            &mut t.gs_validated,
            &mut t.gs_pipelines,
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
    let matched = |u: &&mudskipper_shader::UsedResource| {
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
            t.opaque += usize::from(support.iter().any(|a| matches!(a, Atom::Opaque(_))));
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

/// A caught panic's message ([`precompile`]'s workers).
fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_owned())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    /// Debugging aid (ignored; no game file in the repository): every container of the file
    /// `MUD_TEST_FILE` names translated as the shader cache translates it
    /// (`mudskipper_shader::emit::translate`, so with `MUD_LOOP_PROBE`'s ids, which the
    /// `translate` subcommand's path does not set), those whose hash starts with
    /// `MUD_TEST_ONLY` alone if set; a panic shows where with `RUST_BACKTRACE=1`.
    #[test]
    #[ignore = "reads a game file named by MUD_TEST_FILE"]
    fn translate_a_file_as_the_cache_does() {
        let Some(path) = std::env::var_os("MUD_TEST_FILE") else { return };
        let data = std::fs::read(path).expect("MUD_TEST_FILE is readable");
        let only = std::env::var("MUD_TEST_ONLY").ok();
        for job in crate::shader::sources(&data) {
            let Some(bytes) = job.bytes() else { continue };
            let hash = blake3::hash(&bytes).to_hex();
            if only.as_deref().is_some_and(|o| !hash.starts_with(o)) {
                continue;
            }
            eprintln!("translating {}", &hash[..16]);
            if let Err(why) = mudskipper_shader::emit::translate(&bytes) {
                eprintln!("  not translated: {why}");
            }
        }
    }

    /// A caught panic's message, from `panic!` with or without arguments.
    #[test]
    fn a_caught_panic_says_its_message() {
        let caught = |f: fn()| super::panic_text(std::panic::catch_unwind(f).unwrap_err().as_ref());
        let plain = caught(|| panic!("forward reference outside a phi"));
        let formatted = caught(|| panic!("{} {}", "a", 1));
        assert_eq!(plain, "forward reference outside a phi");
        assert_eq!(formatted, "a 1");
    }

    /// No `--jobs` is every logical core on the three paths, `--warm`
    /// included, and never fewer than one worker.
    #[test]
    fn jobs_is_at_least_one_worker_and_every_core_by_default() {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        assert_eq!(super::worker_threads(None), cores);
        assert_eq!(super::worker_threads(Some(0)), 1);
        assert_eq!(super::worker_threads(Some(3)), 3);
    }

    /// Shader dumps are game-derived, so a dump directory in the repo is refused.
    #[test]
    fn emit_dump_inside_repo_is_refused() {
        // SAFETY: no other test in this binary touches the environment.
        unsafe { std::env::set_var("MUD_EMIT_DUMP", env!("CARGO_MANIFEST_DIR")) };
        let missing = std::env::temp_dir().join("mudskipper-translate-no-such-dir");
        let err = super::run(vec![missing], false, false, false, Some(1), None).unwrap_err();
        // SAFETY: as above; unset so a later test's `run` is not refused.
        unsafe { std::env::remove_var("MUD_EMIT_DUMP") };
        assert!(
            matches!(
                err.downcast_ref(),
                Some(mudskipper_core::PolicyError::InsideRepo { .. })
            ),
            "{err}"
        );
    }
}
