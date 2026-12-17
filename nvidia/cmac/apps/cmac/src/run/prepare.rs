//! 2026-12-17. Offline preparation based on vodka v0.7.7 (GPL-3.0-or-later),
//! apps/larp/src/translate/prepare.rs. Reuse CMAC's real Play translator
//! and pipeline recipes. Only a missing recipe list needs title discovery.

mod discovery;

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
    let manifest = std::fs::read_to_string(root.join("MicrosoftGame.config"))?;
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
    cmac_hle::settings::prepare_shaders(&settings);
    ensure!(
        pipeline::prepare_shader_device(),
        "No compatible device for offline translation"
    );
    if stage == "shaders" {
        return shaders(root, &cfg.cache_dir);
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
fn shaders(root: &Path, cache: &Path) -> Result<()> {
    let files = inputs(root, cache)?;
    let total = files.iter().map(|(_, len)| len).sum::<u64>();
    let (workers, limit) = pipeline::preparation_workers();
    let active = AtomicUsize::new(workers);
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
        for (file, len) in files {
            let mut closed = false;
            discovery::visit(&file, |source| {
                seen += 1;
                if unique.insert(blake3::hash(&source)) && send.send(source.into_owned()).is_err() {
                    closed = true;
                    return false;
                }
                if last.elapsed() >= Duration::from_millis(500) {
                    progress(bytes);
                    last = Instant::now();
                }
                true
            })
            .context("scanning a shader source")?;
            ensure!(!closed, "Shader workers stopped early");
            bytes += len;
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
    // Some containers have no supported native stage or use an explicit
    // replacement in Play. Report them separately from successful entries.
    println!(
        "shaders: preparation done, sources={seen} unique={} hits={hits} misses={fresh} unavailable={errors}",
        unique.len()
    );
    Ok(())
}
