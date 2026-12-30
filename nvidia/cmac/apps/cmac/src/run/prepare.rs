//! 2026-12-17. Reuse CMAC's real Play translator and pipeline recipes. Only a missing
//! recipe list needs title discovery.

mod discovery;
mod kept;
mod sources;

use super::{Console, keep_graphics_pipelines, pipelines_dir, preload_threads_setting, title_dir};
use crate::shader::MAX_FILE;
use anyhow::{Context, Result, ensure};
use cmac_gpu::pipeline;
use cmac_hle::modules::d3d12x;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub(super) fn run(exe: &Path, console: Option<Console>, cfg: &cmac_core::Config, stage: &str) -> Result<()> {
    let root = title_dir(exe);
    let manifest = cmac_hle::runtime::manifest(root).context("the game's folder has no MicrosoftGame.config")?;
    let title = cmac_hle::runtime::Title::from_manifest(&manifest);
    let data = cfg.data_dir.join(format!("{:08X}", title.id));
    let settings = data.join("settings.ini");
    // Only the path is needed for menu lookup. No save directory is opened.
    cmac_hle::runtime::set_title(cmac_hle::runtime::Title {
        storage: data.join("storage"),
        ..title
    });
    let chosen = cmac_hle::settings::chosen_console(&settings);
    cmac_hle::console::set(
        match console.unwrap_or(if chosen == Some(true) {
            Console::SeriesS
        } else {
            Console::SeriesX
        }) {
            Console::SeriesX => cmac_hle::console::Console::SeriesX,
            Console::SeriesS => cmac_hle::console::Console::SeriesS,
        },
    );
    let keep = cmac_hle::settings::layer_value(&settings, "keep_graphics_pipelines");
    let keep_env = std::env::var_os("CMAC_KEEP_GRAPHICS_PIPELINES");
    d3d12x::configure_graphics_pipeline_residency(keep_graphics_pipelines(keep_env.as_deref(), keep.as_deref()));
    let threads = cmac_hle::settings::layer_value(&settings, "preload_threads");
    d3d12x::configure_preload_threads(preload_threads_setting(threads.as_deref()));
    d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?, pipelines_dir(cfg, &settings)?);
    d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
    // The self-tuning shaders' saved choices (2026-12-23, `cmac_gpu::tune`), read only: the pass
    // makes the chosen siblings and writes nothing there (no file, no end marker).
    cmac_gpu::tune::use_dir_read_only(cfg.cache_dir.join("tuning"));
    let effects = cmac_hle::settings::prepare_shaders(&settings);
    // 2026-12-22. The launcher's question before a pass: what the warm
    // manifest's identity follows from, answered before the device is made
    // (`pipeline::preload_inputs`; the device is 6 to 33 s of a pass that
    // then makes nothing). No answer is no line: the launcher runs its pass.
    if stage == "inputs" {
        if let Some((a, b)) = pipeline::preload_inputs() {
            println!("PROGRESS inputs {a} {b}");
        }
        return Ok(());
    }
    ensure!(
        pipeline::prepare_shader_device(),
        "No compatible device for offline translation"
    );
    // 2026-12-22. Cache packs. The stage `pack` reads a pack the player put there into the
    // cache and writes the cache to a pack, each if its switch names a file, and ends. The
    // stage `shaders` reads one first, before it reads the cache: the launcher runs it before
    // every other stage. With `CMAC_CACHE_PACK_READ` and `CMAC_CACHE_PACK_WRITE` unset nothing
    // is read or written.
    cmac_gpu::cachepack::set_game_file(exe);
    if stage == "pack" {
        return cmac_gpu::cachepack::stage().map_err(anyhow::Error::msg);
    }
    if stage == "shaders" {
        cmac_gpu::cachepack::read_at_start();
        return shaders(root, &cfg.cache_dir, &cfg.cache_subdir("shaders")?, &effects);
    }
    if d3d12x::preload_before_title() {
        super::preload_before_title();
    }
    // 2026-12-17. An empty recipe list is normal on a fresh install.
    // No completion line is emitted, so it cannot earn a coverage mark.
    println!("PROGRESS discover");
    Ok(())
}

// 2026-12-17. Exclude our own output even for a portable install. Never
// traverse directory links into a different title or the player's data.
fn inputs(root: &Path, cache: &Path) -> Result<Vec<(std::path::PathBuf, u64)>> {
    let cache = cache.canonicalize().ok();
    let mut files = Vec::new();
    let entries = walkdir::WalkDir::new(root).into_iter().filter_entry(|e| {
        !e.file_type().is_dir()
            || cache
                .as_ref()
                .is_none_or(|cache| e.path().canonicalize().as_ref().ok() != Some(cache))
    });
    for entry in entries {
        let entry = entry?;
        if entry.file_type().is_file() {
            let len = entry.metadata()?.len();
            if (32..=MAX_FILE).contains(&len) {
                files.push((entry.into_path(), len));
            }
        }
    }
    Ok(files)
}

// 2026-12-17. Backpressure caps queued containers. Throttle an existing
// pool as commit and RAM change. Always drain the channel on worker zero.
//
// 2026-12-22. The pool is the threads the PC allows (`preparation_pool`), not
// as many as could work at the instant the stage began: with the device just
// made, the driver's cache files stood in memory, the PC had under 1 GB
// available, and the pool was one thread for the whole stage (1,239 s for
// what sixteen did in 129 s), though 3 GB were available a minute later and
// the limit read every half second said sixteen. The limit still says how
// many of the pool work now.
//
// 2026-12-23. In two steps, each with a count of its own that moves: where the shaders are
// (`sources`: `PROGRESS find <bytes> <of>`, only for files not searched before; all 44 GB were
// read at every pass until now, with nothing to show for it before the last hundredths), and
// then those places alone, translated.
//
// 2026-12-30. The second step is left out where the last pass's translations are all still right
// (`kept`, only with its switch).
fn shaders(root: &Path, cache: &Path, keep: &Path, effects: &str) -> Result<()> {
    let workers = pipeline::preparation_pool();
    // (And the driver's cache out of the working set, as in the next stage.)
    pipeline::preparation_translating(workers);
    let began = Instant::now();
    let holders = sources::holders(root, &inputs(root, cache)?, keep, |bytes, total| println!("PROGRESS find {bytes} {total}"))?;
    let total = holders.iter().map(sources::Holder::bytes).sum::<u64>();
    println!(
        "shaders: {} files of the game hold shaders, {} MB of them, known after {:.1} s",
        holders.len(),
        total >> 20,
        began.elapsed().as_secs_f64()
    );
    let kept = kept::key(|| Some([effects.as_bytes(), &sources::said(root, &holders)?].concat()));
    if let Some(key) = &kept {
        match kept::whole(keep, key) {
            Ok(n) => {
                println!("shaders: preparation done, left out: {n} translations are kept and nothing they follow from is another");
                return Ok(());
            }
            Err(why) => println!("shaders: the pass runs, {why}"),
        }
    }
    let (allowed, limit) = pipeline::preparation_workers();
    let active = AtomicUsize::new(allowed.min(workers));
    let failed = AtomicU64::new(0);
    let (send, receive) = std::sync::mpsc::sync_channel::<Vec<u8>>(workers * 2);
    let receive = Mutex::new(receive);
    let mut unique = HashSet::new();
    let mut bytes = 0u64;
    let mut seen = 0u64;
    let mut last = Instant::now();
    let progress = |bytes| {
        let (hits, fresh) = pipeline::preparation_translations();
        let n = pipeline::preparation_workers().0.min(workers);
        active.store(n, Relaxed);
        println!("PROGRESS shaders {bytes} {total} {hits} {fresh} {n} {limit}");
    };
    progress(0);
    std::thread::scope(|scope| -> Result<()> {
        // The channel closes on any return, including IO errors. Workers
        // recheck the limit between items and wake when scanning is over.
        let send = send;
        // 2026-12-17. Never strand a throttled worker at scope exit, even
        // when a source disappeared or the producer unwound during a read.
        struct Drain<'a>(&'a AtomicUsize);
        impl Drop for Drain<'_> {
            fn drop(&mut self) {
                self.0.store(usize::MAX, Relaxed);
            }
        }
        let _drain = Drain(&active);
        for i in 0..workers {
            let (receive, failed, active) = (&receive, &failed, &active);
            std::thread::Builder::new()
                .name(format!("cmac-translate-{i}"))
                .stack_size(8 << 20)
                .spawn_scoped(scope, move || {
                    loop {
                        let Ok(bytes) = receive.lock().unwrap_or_else(|e| e.into_inner()).recv() else {
                            break;
                        };
                        while i >= active.load(Relaxed) {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        if !pipeline::prepare_shader(&bytes) {
                            failed.fetch_add(1, Relaxed);
                        }
                    }
                })?;
        }
        for holder in &holders {
            let mut closed = false;
            let mut read = 0u64;
            discovery::visit(&holder.path, &holder.spans, |source| {
                seen += 1;
                read += source.len() as u64;
                if unique.insert(blake3::hash(&source)) && send.send(source.into_owned()).is_err() {
                    closed = true;
                    return false;
                }
                if last.elapsed() >= Duration::from_millis(500) {
                    // (Packed records are larger once unpacked: never past the file's own share.)
                    progress(bytes + read.min(holder.bytes()));
                    last = Instant::now();
                }
                true
            })
            .context("scanning a shader source")?;
            ensure!(!closed, "Shader workers stopped early");
            bytes += holder.bytes();
            if last.elapsed() >= Duration::from_millis(500) {
                progress(bytes);
                last = Instant::now();
            }
        }
        Ok(())
    })?;
    let (hits, fresh) = pipeline::preparation_translations();
    let errors = failed.load(Relaxed);
    progress(total);
    ensure!(
        hits + fresh > 0 && (unique.len() as u64) > errors,
        "No usable cached translations"
    );
    if let Some(key) = &kept {
        kept::finished(keep, key);
    }
    // Some containers have no supported native stage or use an explicit
    // replacement in Play. Report them separately from successful entries.
    println!(
        "shaders: preparation done, sources={seen} unique={} hits={hits} misses={fresh} unavailable={errors}",
        unique.len()
    );
    Ok(())
}
