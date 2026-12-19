use std::path::Path;

use anyhow::{Context, Result};

use crate::{Console, Unimplemented};

#[cfg(windows)]
#[path = "fsr_4k.rs"]
mod fsr_4k;

#[cfg(any(windows, test))]
const SKIP_CPU_CHECK_ENV: &str = "MUD_SKIP_CPU_CHECK";

#[cfg(any(windows, test))]
fn skip_cpu_check(value: Option<&str>) -> bool {
    value == Some("1")
}

#[cfg(any(windows, test))]
fn check_cpu_features_with(has_avx2: bool, skip_env: Option<&str>) -> Result<()> {
    if has_avx2 || skip_cpu_check(skip_env) {
        return Ok(());
    }
    anyhow::bail!(
        "this CPU does not support AVX2, which Xbox Series titles require; \
         set {SKIP_CPU_CHECK_ENV}=1 to bypass this check (for example under CPU emulation such as Intel SDE)"
    );
}

/// Pre-flight check before executing title code: Xbox Series binaries are
/// compiled for Zen 2 and require AVX2.
#[cfg(windows)]
fn check_cpu_features() -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    let has_avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let has_avx2 = true;
    let skip = std::env::var(SKIP_CPU_CHECK_ENV).ok();
    check_cpu_features_with(has_avx2, skip.as_deref())
}

/// Patches `prepared` for the PC FSR upscaler at 4K with `preset` and loads
/// AMD's DLL (and frame generation's, if asked for); the image cache folder
/// of the patched image. `from_menu`: the profile is the menu's choice, so
/// the version is too unless MUD_FSR_VERSION is set.
#[cfg(windows)]
fn use_fsr(
    prepared: &mut mudskipper_loader::PreparedImage,
    preset: fsr_4k::FsrPreset,
    console: Console,
    cfg: &mudskipper_core::Config,
    from_menu: bool,
) -> Result<std::path::PathBuf> {
    anyhow::ensure!(
        matches!(console, Console::SeriesX),
        "FSR 4K requires Series X mode"
    );
    let dir = cfg.fidelityfx_dir.as_deref().context(
        "FSR 4K requires amd_fidelityfx_upscaler_dx12.dll. Set MUD_FIDELITYFX_DIR or [paths].fidelityfx_dir to its folder.",
    )?;
    if from_menu
        && std::env::var_os("MUD_FSR_VERSION").is_none()
        && let Some(version) = mudskipper_hle::modules::fidelityfx::saved_setting("fsr_version")
    {
        // SAFETY: Windows supports setting the environment across threads.
        // No title code has run yet.
        unsafe { std::env::set_var("MUD_FSR_VERSION", version.trim()) };
    }
    fsr_4k::prepare_fsr_4k(prepared, preset)?;
    fsr_load(dir)?;
    fsr_loaded(preset, from_menu);
    cfg.cache_subdir(&format!("images/fsr-{}-4k-sdr", preset.name()))
}

/// [`use_fsr`]'s load of AMD's DLL, which makes the host device first (and
/// frame generation's DLL).
#[cfg(windows)]
fn fsr_load(dir: &Path) -> Result<()> {
    // Select the provider before the first lookup builds the import registry.
    mudskipper_hle::modules::fidelityfx::use_host_dir(dir)
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("loading the PC FSR upscaler from {}", dir.display()))
}

/// What [`use_fsr`] does once AMD's DLL is loaded.
#[cfg(windows)]
fn fsr_loaded(preset: fsr_4k::FsrPreset, from_menu: bool) {
    if from_menu {
        tracing::info!(
            profile = preset.name(),
            "FSR profile from the menu's choice for this start (no MUD_FSR_4K)"
        );
    }
    // SAFETY: Windows supports setting the environment across threads.
    // No title code has run or queried DXGI yet.
    unsafe { std::env::set_var("MUD_DISPLAY_MODE", "3840x2160") };
}

/// `MUD_FSR_LOAD_ASIDE` (on unset, `0`: off; the loading review,
/// 2026-12-12): [`use_fsr`]'s load of AMD's DLL (0.39 s for the host device
/// and 0.27 s for the SDK's and frame generation's DLLs in
/// play-1797035828) runs on a thread of its own while the patched image is
/// loaded (0.22 s), and is waited for before anything else: the same steps
/// with the same inputs, the image's load beside them instead of after.
/// Where the DLL does not load, the image is let go again and the run goes on
/// as [`use_fsr`]'s failure would have it.
#[cfg(windows)]
fn fsr_load_aside() -> bool {
    std::env::var_os("MUD_FSR_LOAD_ASIDE").is_none_or(|v| v != "0")
}

/// [`use_fsr`] with the DLL's load beside the image's
/// ([`fsr_load_aside`]): the image cache folder, and the image loaded from
/// it or why it did not load (an error of the image's own, as the load after
/// [`use_fsr`] would give: not one of [`use_fsr`]'s).
#[cfg(windows)]
#[allow(clippy::type_complexity)]
fn use_fsr_aside(
    prepared: &mut mudskipper_loader::PreparedImage,
    preset: fsr_4k::FsrPreset,
    console: Console,
    cfg: &mudskipper_core::Config,
    from_menu: bool,
) -> Result<(std::path::PathBuf, Result<mudskipper_loader::LoadedImage>)> {
    anyhow::ensure!(
        matches!(console, Console::SeriesX),
        "FSR 4K requires Series X mode"
    );
    let dir = cfg.fidelityfx_dir.clone().context(
        "FSR 4K requires amd_fidelityfx_upscaler_dx12.dll. Set MUD_FIDELITYFX_DIR or [paths].fidelityfx_dir to its folder.",
    )?;
    if from_menu
        && std::env::var_os("MUD_FSR_VERSION").is_none()
        && let Some(version) = mudskipper_hle::modules::fidelityfx::saved_setting("fsr_version")
    {
        // SAFETY: Windows supports setting the environment across threads.
        // No title code has run yet, and the DLL's thread is not started.
        unsafe { std::env::set_var("MUD_FSR_VERSION", version.trim()) };
    }
    fsr_4k::prepare_fsr_4k(prepared, preset)?;
    let cache = cfg.cache_subdir(&format!("images/fsr-{}-4k-sdr", preset.name()))?;
    let began = std::time::Instant::now();
    let sdk = std::thread::Builder::new()
        .name("mudskipper-fsr-load".into())
        .spawn(move || fsr_load(&dir))
        .context("starting the FidelityFX load's thread")?;
    let image = mudskipper_loader::load(prepared, &cache);
    let loaded = sdk.join().map_err(|_| anyhow::anyhow!("the FidelityFX load's thread panicked"))?;
    match loaded {
        Ok(()) => {
            fsr_loaded(preset, from_menu);
            tracing::info!(
                ms = began.elapsed().as_millis() as u64,
                "the PC FSR upscaler and the host device loaded beside the image (MUD_FSR_LOAD_ASIDE)"
            );
            Ok((cache, image))
        }
        Err(e) => {
            if let Ok(image) = image {
                // SAFETY: no title code has run, and nothing holds a pointer
                // into the image yet.
                unsafe { image.unload() };
            }
            Err(e)
        }
    }
}

#[cfg(windows)]
pub fn run(
    exe: &Path,
    unimplemented: Unimplemented,
    strict: bool,
    execute: bool,
    console: Console,
) -> Result<()> {
    use std::sync::Arc;
    use mudskipper_hle::{HleResolver, HostPolicy};
    use mudskipper_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};

    // Aware of each screen's scale before any window is made
    // (`MUD_DPI_AWARE`, off without it).
    #[cfg(windows)]
    if execute {
        mudskipper_hle::runtime::dpi_aware_if_asked();
    }
    if execute {
        check_cpu_features()?;
        // The start-up advisor (G3, 2026-12-06; larp's twin): memory below
        // its rated speed, said once (`MUD_NO_ADVISOR=1`: not).
        #[cfg(windows)]
        crate::advisor::check();
    }
    // A title that relaunched itself: the old process must be gone first.
    mudskipper_hle::modules::lifecycle::wait_for_previous();
    // Room below 4 GiB kept for the title's 32-bit reservations before the
    // host device is made (`MUD_LOW4G_CUSHION`; AMD cards by default).
    if execute {
        mudskipper_hle::modules::xmem::reserve_low4g_cushion();
    }
    let cfg = mudskipper_core::Config::load()?;
    let mut fsr = fsr_4k::FsrPreset::requested()?;
    // Without MUD_FSR_4K at launch: what the overlay's menu chose for the
    // next start, if anything (Game settings, "PC FSR upscaler").
    let from_menu = fsr.is_none() && std::env::var_os("MUD_FSR_4K").is_none() && {
        fsr = fsr_4k::FsrPreset::saved();
        fsr.is_some()
    };
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let mut prepared = mudskipper_loader::prepare(&original)?;
    let hash = prepared.original_hash.to_hex();
    match mudskipper_game::identify(&hash) {
        Some(build) => println!("build          {} ({hash})", build.label),
        None => println!("build          unknown ({hash})"),
    }

    let images = cfg.cache_subdir("images")?;
    mudskipper_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    // The known pipelines compiled in play (`MUD_PLAY_COMPILE=1`, off by
    // default; the master plan's S2.3, 2026-12-06): a thread that waits for
    // the title's first frames.
    crate::warm::in_play();
    // The pipelines' records opened on a thread of their own meanwhile
    // (`MUD_PIPELINE_PRELOAD`, on; the loading review, 2026-12-12).
    if execute {
        mudskipper_hle::preload_pipelines();
    }
    let mut fsr_cache = None;
    // The image, where it was loaded beside AMD's DLL (`MUD_FSR_LOAD_ASIDE`).
    let mut loaded = None;
    if let Some(preset) = fsr {
        let used = if fsr_load_aside() {
            use_fsr_aside(&mut prepared, preset, console, &cfg, from_menu).map(|(cache, image)| {
                loaded = Some(image);
                cache
            })
        } else {
            use_fsr(&mut prepared, preset, console, &cfg, from_menu)
        };
        match used {
            Ok(cache) => fsr_cache = Some(cache),
            // The menu's choice for this start cannot be had (another console
            // mode, no DLL folder): the game's own upscaling, from an
            // unpatched image.
            Err(e) if from_menu => {
                tracing::warn!(
                    error = format!("{e:#}"),
                    profile = preset.name(),
                    "the FSR profile the menu chose for this start is not used"
                );
                fsr = None;
                prepared = mudskipper_loader::prepare(&original)?;
            }
            Err(e) => return Err(e),
        }
    }
    match fsr {
        None => mudskipper_hle::modules::fidelityfx::without_upscaler(),
        // The profile a live change starts from (MUD_LIVE_UPSCALER).
        Some(preset) => mudskipper_hle::upscale_live::started_with(preset.render_scale()),
    }
    let image = match loaded {
        Some(image) => image?,
        None => mudskipper_loader::load(&prepared, fsr_cache.as_deref().unwrap_or(&images))?,
    };
    // The program is mapped from the copy `load` wrote: the file's bytes
    // and their patched copy are not read again, and were held for the
    // whole run (two blocks of 114.7 MB each for the title, in
    // physical memory: run 65's memory map).
    let image_name = prepared.file_name();
    drop(prepared);
    drop(original);
    mudskipper_hle::runtime::set_main_image(image.base());
    mudskipper_hle::runtime::set_image_path(image.base(), exe);
    // The title's watchdog, fed while pipelines are being made where asked
    // (`MUD_WATCHDOG_FEED`, `MUD_PIPELINE_NO_DROP`).
    if let Some(rva) = mudskipper_game::watchdog_heartbeat(&hash)
        && rva + 8 <= image.info().size_of_image as usize
    {
        mudskipper_hle::modules::d3d12x::feed_watchdog_at(image.base() + rva);
    }
    println!(
        "mapped at      {:#x} (preferred {:#x})",
        image.base(),
        image.info().image_base
    );
    let resolver = HleResolver::new(if strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });
    let wanted = |dll: &str| title_dll(&resolver.host, dll);
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    // A missing manifest leaves id 0 and no storage quota.
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = mudskipper_hle::runtime::Title::from_manifest(&manifest);
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    mudskipper_hle::modules::files::mount_at('G', title_dir);
    // The player's add-on data packs over `G:`, read-only, on a run that
    // starts the title (2026-12-19, `mudskipper_hle::modules::addon_data`;
    // `MUD_NO_ADDONS=1` mounts none; the CMAC Engine's twin).
    if execute {
        for line in mudskipper_hle::modules::addon_data::mount(title_dir) {
            println!("add-on data    {line}");
        }
    }
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    mudskipper_hle::modules::files::mount_at('T', &temp);
    mudskipper_hle::runtime::set_title(mudskipper_hle::runtime::Title { storage, ..title });
    mudskipper_hle::console::set(match console {
        Console::SeriesX => mudskipper_hle::console::Console::SeriesX,
        Console::SeriesS => mudskipper_hle::console::Console::SeriesS,
    });
    println!("console        {}", mudskipper_hle::console::current().name());
    let dlls = mudskipper_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        mudskipper_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }
    let imported: Vec<&str> = image
        .info()
        .imports
        .iter()
        .map(|m| m.dll.as_str())
        .collect();
    let mapped: Vec<&str> = dlls.iter().map(|(name, _)| name.as_str()).collect();
    let absent = absent_title_dlls(&imported, &mapped, &wanted);
    if !absent.is_empty() {
        let message = format!(
            "{} not in {}, and neither the host nor Mudskipper provides {}: the package is \
             incomplete; copy every file of the package next to the executable",
            absent.join(", "),
            title_dir.display(),
            if absent.len() == 1 { "it" } else { "them" },
        );
        println!("missing dlls   {message}");
        // None of their imports can be bound, so the title stops at its first
        // call into one (the title 1.0.2.1 at +0x2237178 during
        // System Init, #930) with nothing saying why. Stubs only if asked for.
        if execute && matches!(unimplemented, Unimplemented::Trap) {
            anyhow::bail!(
                "the title's own DLLs are missing: {message} (`--unimplemented zero` runs it anyway)"
            );
        }
    }

    let policy = match unimplemented {
        Unimplemented::Trap => UnimplementedPolicy::Trap,
        Unimplemented::Zero => UnimplementedPolicy::ReturnZero,
    };
    let with_dlls = WithTitleDlls {
        inner: &resolver,
        dlls: &dlls,
    };
    let with_dlls = mudskipper_hle::bink::SkipMovies { inner: &with_dlls };
    let with_dlls = mudskipper_hle::bvh_probe::BuilderProbe { inner: &with_dlls };
    let show = |name: &str, report: BindReport| {
        println!(
            "bound          {name}: {} hle, {} host, {} title, {} missing",
            report.hle,
            report.host,
            report.title,
            report.missing.len()
        );
        for m in &report.missing {
            println!("  missing      {}!{}", m.dll, m.symbol);
        }
    };
    for (name, dll) in &dlls {
        show(name, dll.bind_imports(&with_dlls, policy)?);
    }
    let exe_name = exe.file_name().unwrap_or_default().to_string_lossy();
    show(&exe_name, image.bind_imports(&with_dlls, policy)?);
    if execute {
        let size = image.info().size_of_image as usize;
        // More recording threads (`crate::subrender`, MUD_RECORD_THREADS):
        // before any other patch, as it moves data the code addresses.
        #[cfg(windows)]
        crate::subrender::recording_threads(&hash, image.base());
        // SAFETY: the image stays mapped, and nothing of it has run yet.
        unsafe { mudskipper_loader::write_sites::apply_asked(&image_name, image.base(), size) };
        // Detours of the title's functions from the per-build table, for the
        // switches that ask (`crate::hooks`: MUD_FINALS).
        #[cfg(windows)]
        // SAFETY: as above.
        unsafe {
            crate::hooks::install(&hash, image.base(), size)
        };
    }
    // Renderer port #2 (MUD_PORT_DESCRIPTORS=1): the title's stores of
    // descriptor records tell the layer their slots.
    #[cfg(windows)]
    if execute && mudskipper_hle::port_descriptors::on() {
        use mudskipper_loader::descriptor_sites::{Hooked, SITES, apply};
        let size = image.info().size_of_image as usize;
        // With MUD_TABLE_FILL the two fills that hold the stores mark whole
        // tables (`crate::tablefill`): the stores are left as they are.
        let patched = if crate::tablefill::fills_placed() {
            println!("renderer port 2: the title's table fills mark whole tables; its {} record stores left as they are", SITES.len());
            SITES.len()
        } else {
            // SAFETY: the image stays mapped, nothing of it has run yet, and
            // the marks are a static.
            let done = unsafe { apply(image.base(), size, mudskipper_hle::port_descriptors::marks_address(), &SITES) };
            let patched = done.iter().filter(|d| **d == Hooked::Done).count();
            println!("renderer port 2: {patched} of {} descriptor record stores of the title patched", SITES.len());
            tracing::info!(patched, of = SITES.len(), "renderer port 2: descriptor record stores of the title patched");
            patched
        };
        // All or nothing: a store left alone (another build) writes records
        // no mark tells of, and only the slow check would find them. With
        // fewer than all the port stays off (the patched stores mark nothing
        // while no heap is adopted) and the heaps are read as without it.
        let patched = if patched == SITES.len() {
            patched
        } else {
            if patched > 0 {
                println!("renderer port 2: off, as not every store was patched (another build of the title?)");
                tracing::warn!(patched, of = SITES.len(), "renderer port 2: off, as not every store was patched");
            }
            0
        };
        mudskipper_hle::port_descriptors::hooked(image.base(), size, patched);
    }
    // A ceiling on the working set (MUD_WORKING_SET_MB, off without it),
    // before the title touches its memory: past it Windows trims the game's
    // own pages, not the desktop's (16 GB PCs; the master plan's S3.4, from
    // SmokinDoinkV1, 2026-12-06; larp's twin LARP_WORKING_SET_MB).
    #[cfg(windows)]
    if execute {
        mudskipper_loader::working_set::apply_asked();
    }
    // The frame rate (MUD_FRAME_INTERVAL_MS, off without it): our frame
    // clock ticks at that interval (mudskipper-gpu), and the title is given
    // the matching rate in place of its setting's 30 (MUD_TITLE_FPS
    // overrides it; `off` leaves the title alone).
    #[cfg(windows)]
    if execute && let Some(ms) = mudskipper_loader::frame_rate::asked_interval_ms() {
        use mudskipper_loader::frame_rate::{Patched, SITES, apply, title_interval_us, title_rate};
        let asked = std::env::var("MUD_TITLE_FPS").ok();
        match title_rate(ms, asked.as_deref()) {
            Some(rate) => {
                let size = image.info().size_of_image as usize;
                // SAFETY: the image stays mapped and nothing of it has run yet.
                let done = unsafe { apply(image.base(), size, rate, &SITES) };
                let patched = done.iter().filter(|d| **d == Patched::Done).count();
                println!(
                    "frame rate: our clock {ms} ms; the title's rate {rate} ({patched} of {} reads of its setting patched; it asks for {} us at 60 Hz)",
                    SITES.len(),
                    title_interval_us(rate, false)
                );
                // The menu's cap while playing.
                if asked.is_none() {
                    let base = image.base();
                    mudskipper_hle::modules::fidelityfx::on_frame_interval(move |ms| {
                        let Some(rate) = title_rate(ms, None) else { return };
                        // SAFETY: the image stays mapped for the run.
                        let done = unsafe { mudskipper_loader::frame_rate::set_rate(base, size, rate, &SITES) };
                        tracing::info!(ms, rate, done, "the title's frame rate follows the menu's cap");
                    });
                }
            }
            None => println!("frame rate: our clock {ms} ms; the title's own rate (30) left as it is"),
        }
    }
    // The title's per-frame constant ring (MUD_TITLE_CBV_ALIGN,
    // MUD_TITLE_RING_PAGES; each off without it): constant buffers on
    // 256 bytes, a bigger ring.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::constant_ring::apply_asked(image.base(), size) };
    }
    // The title's texture level pump retires what is done before it issues
    // more (MUD_TITLE_PUMP_RETIRE; off without it), or calls code of ours
    // first (MUD_TITLE_PUMP_POLL, MUD_TITLE_PUMP_WAIT_US,
    // MUD_TITLE_POLL_MID; off without them).
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        let asked = mudskipper_hle::title_pump_asked();
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::stream_pump::apply_asked(image.base(), size, asked) };
    }
    // The title's submission thread puts its cache-flush list in the call of
    // the lists around it (MUD_TITLE_SUBMIT_MERGE; off without it).
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::submit_merge::apply_asked(image.base(), size) };
    }
    // The title's streaming limits sized for the console
    // (MUD_TITLE_STREAM_RING, MUD_TITLE_TEX_JOB_CAPS; each off
    // without it): more batches in its ring, bigger texture job lists.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::stream_limits::apply_asked(image.base(), size) };
    }
    // The title's quality levels the settings file cannot hold (MUD_TITLE_QUALITY;
    // off without it): enum members of its settings put in place when they are
    // read or applied.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::title_quality::apply_asked(image.base(), size) };
        // The menu's start rows as their switches, before anything reads
        // them (2026-12-07, plan UI-7).
        mudskipper_hle::modules::fidelityfx::export_start_rows();
    }
    // The overlay's menu may change those levels the title's own way
    // (MUD_TITLE_SETTINGS_EDIT, on unless 0): its settings update
    // calls ours first, on its thread.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        let hook: extern "system" fn(*mut u8) = mudskipper_hle::title_settings_update_hook;
        // SAFETY: the image stays mapped and nothing of it has run yet; the
        // hook is a function of ours of that signature.
        unsafe { mudskipper_loader::settings_hook::apply_asked(image.base(), size, hook as usize) };
    }
    // The Cheats tab needs a call-in on the threads with the game's task
    // queues (MUD_TITLE_QUEUE_HOOK, on unless 0): its task-queue
    // function calls ours first.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        let hook: extern "system" fn(i32, usize) = mudskipper_hle::title_queue_hook;
        // SAFETY: the image stays mapped and nothing of it has run yet; the
        // hook is a function of ours of that signature that does not unwind.
        unsafe { mudskipper_loader::queue_hook::apply_asked(image.base(), size, hook as usize) };
    }
    // The output size and render scale (MUD_OUTPUT, MUD_RENDER_SCALE,
    // MUD_UPSCALER; each off without it). With the PC FSR upscaler only
    // the output size (its places are none of FSR's).
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::resolution::apply_asked(image.base(), size, fsr.is_some()) };
    }
    // The title's level-of-detail distance (MUD_LOD_SCALE; off without it):
    // the scale its settings apply hands on, in place of the settings' own.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::lod_scale::apply_asked(image.base(), size) };
    }
    // Experimental glass screen-space reflections (MUD_GLASS_SSR=1):
    // widens the reflection pre-pass SSR mask from opaque+water (0x05) to
    // opaque+glass+water (0x07).
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::glass_ssr::apply_asked(image.base(), size) };
    }
    // The title's GPU fence wait sleeps (MUD_FENCE_WAIT; off without it,
    // MUD_AB can pick it): its two sleeps there call ours.
    #[cfg(windows)]
    if execute && mudskipper_hle::fence_wait::asked() {
        let size = image.info().size_of_image as usize;
        type Hook = extern "system" fn(*const u64, u64, usize, usize);
        let hooks: [Hook; 2] = [mudskipper_hle::fence_wait::title_wait_spin, mudskipper_hle::fence_wait::title_wait_poll];
        // SAFETY: the image stays mapped and nothing of it has run yet; the
        // hooks are functions of ours of that signature that do not unwind.
        unsafe {
            mudskipper_loader::fence_wait::apply(image.base(), size, hooks.map(|h| h as usize), &mudskipper_loader::fence_wait::SITES)
        };
    }
    // Console-only instructions dealt with at load (MUD_PATCH_AT_LOAD,
    // MUD_CLZERO_FAST, MUD_CLWB_SKIP; each off without it, MUD_AB can pick
    // the last two).
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        let ab = mudskipper_hle::ab_bit_word;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::at_load::apply_asked(image.base(), size, ab("MUD_CLZERO_FAST"), ab("MUD_CLWB_SKIP")) };
    }
    // The title's environment cubes (MUD_CUBE_GATE_PROBE, MUD_CUBE_GATE_KEEP,
    // MUD_CUBE_GATE_PHASE; each off without it): what stops them said, and
    // the two gates opened for tests.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::cube_gate::apply_asked(image.base(), size) };
    }
    // The title's texture level mover tells the GPU side of each move before
    // it writes the texture's slot again (MUD_LEVEL_MOVE_KEEP; off without
    // it): the slot keeps the old level until the new one is on the card.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        let entered: extern "system" fn(u64, u64) = mudskipper_hle::level_move_entered;
        // SAFETY: the image stays mapped and nothing of it has run yet; the
        // routine is a function of ours of that signature that does not
        // unwind.
        unsafe { mudskipper_loader::level_move::apply_asked(image.base(), size, entered as usize) };
    }
    // The constant ring's contexts tell the GPU side of each list close and
    // page take (MUD_RING_FROM_TITLE; off without it, MUD_AB can pick it):
    // which ring bytes their CPU wrote, checked against the kernel's.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        let closed: extern "system" fn(u64) = mudskipper_hle::ringwrites::closed;
        let taken: extern "system" fn(u64) = mudskipper_hle::ringwrites::page_taken;
        let asked = mudskipper_hle::ringwrites::asked();
        // SAFETY: the image stays mapped and nothing of it has run yet; the
        // routines are functions of ours of that signature that do not
        // unwind.
        unsafe { mudskipper_loader::ring_writes::apply_asked(image.base(), size, asked, closed as usize, taken as usize) };
    }
    // The title's own view gate of one ray-traced light pass (MUD_RT_GI_GATE;
    // off without it): the GI presets' view bits cleared, so that pass and
    // its barriers are not recorded.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::rt_gi_gate::apply_asked(image.base(), size) };
    }
    // The title's ray-traced shadows of moving things off while host ray
    // tracing does not trace the shadows (MUD_RT_UNTRACED_SHADOWS; on by
    // default since 2026-12-14, `0` off): its local lights' checkerboard trace, whose
    // rays all miss then, flickered their shadows' edges frame by frame.
    // After the menu's start rows (MUD_RT_PARTS may come from there).
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        let host = mudskipper_hle::rt_host_asked();
        let shadows = mudskipper_hle::rt_shadows_traced_asked();
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::untraced_shadows::apply_asked(image.base(), size, host, shadows) };
    }
    // The order of the title's RT instances told (MUD_RT_ORDER_PROBE) and
    // made stable (MUD_RT_STABLE_ORDER); each off without it.
    #[cfg(windows)]
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe { mudskipper_loader::rt_order::apply_asked(image.base(), size) };
    }
    // PlayStation button pictures and DualSense adaptive triggers, where a
    // PlayStation pad is connected or MUD_PROMPTS asks (`crate::playstation`).
    #[cfg(windows)]
    if execute {
        // SAFETY: imports are bound and nothing of the title has run yet.
        unsafe { crate::playstation::install(&image, &hash) };
    }
    if !execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }
    mudskipper_loader::report_crashes();
    mudskipper_loader::set_before_thread_shutdown(mudskipper_hle::known_pipelines::flush);
    mudskipper_loader::log_crashes_to(temp.with_file_name("crashes.log"));
    // Our own dumps beside it: on an unhandled exception, and when the
    // frames stop (MUD_DUMP, MUD_HANG_DUMP).
    mudskipper_loader::write_dumps_to(temp.with_file_name("dumps"));
    mudskipper_loader::watch_for_hangs(mudskipper_hle::frames_begun);
    // What ends the process when nothing can be allocated (the commit limit
    // reached), a stack overflow, or the console closed: to both logs.
    mudskipper_core::last_words::init(Some(&temp.with_file_name("crashes.log")));
    mudskipper_hle::runtime::use_console_timers();
    // `MUD_AUDIO_CAPTURE` (every build since 2026-12-11).
    mudskipper_hle::modules::audio::capture::start();
    #[cfg(feature = "diagnostics")]
    diagnostics(&image, &cfg);
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    mudskipper_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, show).map_err(|e| format!("{e:#}"))
    }));
    // (The launch's times, `mudskipper_gpu::launch`.)
    #[cfg(windows)]
    if execute {
        mudskipper_hle::launch::title_entry();
    }
    // SAFETY: imports are bound; from here on we run title code.
    let main = unsafe { Arc::new(image).spawn_main(dlls)? };
    // (The game's main thread, for the F2 recording's frame lines:
    // `mudskipper_gpu::threadcpu`, 2026-12-13.)
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle as _;
        mudskipper_hle::launch::title_main_thread(main.as_raw_handle() as usize);
    }
    let code = main
        .join()
        .map_err(|_| anyhow::anyhow!("title main thread panicked"))??;
    mudskipper_hle::known_pipelines::flush();
    println!("title exited with {code}");
    Ok(())
}

/// The debugging aids (README): scheduled stack dumps, watched values and
/// memory saved on a crash.
#[cfg(all(windows, feature = "diagnostics"))]
fn diagnostics(image: &mudskipper_loader::LoadedImage, cfg: &mudskipper_core::Config) {
    mudskipper_loader::dump_stacks_on_schedule();
    mudskipper_loader::profile_on_schedule(mudskipper_hle::frame_phase);
    watch(image.base(), image.info().size_of_image as usize);
    timers(image.base(), image.info().size_of_image as usize);
    poke(image.base(), image.info().size_of_image as usize);
    // Debugging aid: `MUD_CRASH_SAVE=<rva>:<len>,...` (hex) writes those
    // title ranges to `crash-<rva>.bin` in the cache dir on a crash.
    let size = image.info().size_of_image as usize;
    let ranges = std::env::var("MUD_CRASH_SAVE").unwrap_or_default();
    let hex = |s: &str| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    mudskipper_loader::save_on_crash(
        ranges
            .split(',')
            .filter_map(|r| r.split_once(':'))
            .filter_map(|(rva, len)| Some((hex(rva)?, hex(len)?)))
            .filter(|&(rva, len)| rva.checked_add(len).is_some_and(|end| end <= size))
            .map(|(rva, len)| {
                let file = cfg.cache_dir.join(format!("crash-{rva:x}.bin"));
                (image.base() + rva, len, file)
            })
            .collect(),
    );
}

/// Debugging aid: `MUD_WATCH=<rva>,...` (hex) logs the u32 at each
/// title+rva whenever it changes, polled every 5 ms (an engine's state, say).
#[cfg(all(windows, feature = "diagnostics"))]
fn watch(base: usize, size: usize) {
    let Ok(list) = std::env::var("MUD_WATCH") else {
        return;
    };
    let rvas: Vec<usize> = list
        .split(',')
        .filter_map(|r| usize::from_str_radix(r.trim().trim_start_matches("0x"), 16).ok())
        .filter(|&rva| rva + 4 <= size)
        .collect();
    std::thread::spawn(move || {
        let mut seen = vec![None; rvas.len()];
        loop {
            for (&rva, seen) in rvas.iter().zip(&mut seen) {
                // SAFETY: four bytes inside the mapped image, checked above.
                let value = unsafe { ((base + rva) as *const u32).read_volatile() };
                if *seen != Some(value) {
                    eprintln!("Mudskipper: title+{rva:#x} = {value:#x}");
                    *seen = Some(value);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
}

/// Debugging aid: `MUD_TIMER_LOG=1` logs the title's timers once a
/// second (`mudskipper_loader::frame_rate`): its frame time and limiter flag,
/// and each timer's two times, step in seconds and in milliseconds. Whether
/// game time keeps to the wall clock at any frame rate is read from these.
#[cfg(all(windows, feature = "diagnostics"))]
fn timers(base: usize, size: usize) {
    use mudskipper_loader::frame_rate::{FRAME_US, LIMITER_ON, TIMERS};
    if std::env::var("MUD_TIMER_LOG").ok().as_deref() != Some("1") {
        return;
    }
    if TIMERS.iter().chain([&FRAME_US, &LIMITER_ON]).any(|&rva| rva + 0x14 > size) {
        return;
    }
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let u32_at = |rva: usize| {
            // SAFETY: inside the mapped image (checked above), title data.
            unsafe { ((base + rva) as *const u32).read_volatile() }
        };
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let timers: Vec<String> = TIMERS
                .iter()
                .map(|&t| {
                    let step = f32::from_bits(u32_at(t + 0xc));
                    format!("{} {} {step:.4} {}", u32_at(t), u32_at(t + 4), u32_at(t + 0x10))
                })
                .collect();
            eprintln!(
                "Mudskipper: the title's timers at {} ms: frame_us {} limiter {} frames {}; timers (time ms, frames, step s, step ms): {}",
                start.elapsed().as_millis(),
                u32_at(FRAME_US),
                u32_at(LIMITER_ON) & 0xff,
                mudskipper_hle::frames_begun(),
                timers.join(" | ")
            );
        }
    });
}

/// Debugging aid: `MUD_POKE=<rva>:<byte>,...` (hex) writes the byte at
/// each title+rva twice a second. A title that ends itself when its main
/// loop has not ticked for a while (the title: 30 s) runs on
/// through slower frames with its tick flag poked. The address must be
/// writable title data.
#[cfg(all(windows, feature = "diagnostics"))]
fn poke(base: usize, size: usize) {
    let Ok(list) = std::env::var("MUD_POKE") else {
        return;
    };
    let hex = |s: &str| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    let pokes: Vec<(usize, u8)> = list
        .split(',')
        .filter_map(|p| p.split_once(':'))
        .filter_map(|(rva, byte)| Some((hex(rva)?, u8::try_from(hex(byte)?).ok()?)))
        .filter(|&(rva, _)| rva < size)
        .collect();
    std::thread::spawn(move || {
        loop {
            for &(rva, byte) in &pokes {
                // SAFETY: a byte inside the mapped image, checked above.
                unsafe { ((base + rva) as *mut u8).write_volatile(byte) };
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
}

/// DLLs the host or our runtime provide are never taken from the title.
#[cfg(windows)]
fn title_dll(host: &mudskipper_hle::HostPolicy, dll: &str) -> bool {
    !host.allows(dll) && !mudskipper_hle::registry().iter().any(|m| m.serves(dll))
}

/// The DLLs among `imported` (the main image's static imports) that must
/// come from the title's folder (`wanted`) but were not mapped from it:
/// none of their imports can be bound. Each named once, case ignored.
#[cfg(any(windows, test))]
fn absent_title_dlls(
    imported: &[&str],
    mapped: &[&str],
    wanted: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut absent: Vec<String> = Vec::new();
    for &dll in imported {
        let known = |list: &[&str]| list.iter().any(|m| m.eq_ignore_ascii_case(dll));
        if wanted(dll) && !known(mapped) && !absent.iter().any(|a| a.eq_ignore_ascii_case(dll)) {
            absent.push(dll.to_owned());
        }
    }
    absent
}

/// Title DLLs the title loads itself (`LoadLibrary`) that nothing imports,
/// e.g. The title's upscaler behind its FidelityFX loader.
#[cfg(windows)]
struct LateDlls {
    host: mudskipper_hle::HostPolicy,
    title_dir: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    policy: mudskipper_loader::UnimplementedPolicy,
    /// Every title DLL mapped so far, to bind new ones against.
    mapped: std::sync::Mutex<Vec<(String, mudskipper_loader::LoadedImage)>>,
    lock: LoaderLock,
}

#[cfg(windows)]
impl LateDlls {
    /// Every `LoadLibrary` of the title comes here first. Returns a title
    /// image called `file`, mapping it and the title DLLs it needs first,
    /// binding them and running their `DllMain` on the calling thread, as
    /// the Windows loader would; `None` if `file` is no title image.
    fn load(
        &self,
        file: &str,
        show: impl Fn(&str, mudskipper_loader::BindReport),
    ) -> Result<Option<usize>> {
        use mudskipper_hle::runtime::{forget_image, image_named, set_image_path};
        // Waits while another thread initialises a DLL; a `DllMain` that
        // loads another DLL re-enters.
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new = mudskipper_loader::load_title_dll(
                    file,
                    &self.title_dir,
                    &self.cache_dir,
                    &wanted,
                )?;
                let hle = mudskipper_hle::HleResolver::new(self.host.clone());
                let old = mudskipper_loader::WithTitleDlls {
                    inner: &hle,
                    dlls: &mapped,
                };
                let resolver = mudskipper_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                let resolver = mudskipper_hle::bink::SkipMovies { inner: &resolver };
                for (name, dll) in &new {
                    println!(
                        "title dll      {name} at {:#x} (loaded by the title)",
                        dll.base()
                    );
                    show(name, dll.bind_imports(&resolver, self.policy)?);
                    set_image_path(dll.base(), &self.title_dir.join(name));
                }
                // Visible before their `DllMain`s run, which may load more.
                mapped.extend(new.iter().cloned());
                new
            };
            let failed = new.iter().enumerate().find_map(|(i, (name, dll))| {
                // SAFETY: bound above, dependencies attached first.
                let attached = unsafe { dll.attach() };
                attached
                    .err()
                    .map(|e| (i, e.context(format!("attaching {name}"))))
            });
            let Some((i, error)) = failed else {
                return Ok(new.last().map(|(_, dll)| dll.base()));
            };
            // As `LoadLibrary` does when a `DllMain` fails: detach what this
            // load attached (the failed one too) and unmap all of it.
            let bases: Vec<_> = new.iter().map(|(_, d)| d.base()).collect();
            self.mapped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, d)| !bases.contains(&d.base()));
            for (_, done) in new[..=i].iter().rev() {
                // SAFETY: attached (or failing to) on this thread just now.
                unsafe { done.detach() };
            }
            for (_, dll) in new {
                forget_image(dll.base());
                // SAFETY: detached, and no title code holds it yet.
                unsafe { dll.unload() };
            }
            Err(error)
        })
    }
}

/// The Windows loader lock's shape: one thread at a time, re-entered by
/// the thread that holds it.
#[cfg(windows)]
#[derive(Default)]
struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

#[cfg(windows)]
impl LoaderLock {
    fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = std::thread::current().id();
        let lock = || self.owner.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut owner = lock();
            while owner.0.is_some_and(|o| o != me) {
                owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner());
            }
            *owner = (Some(me), owner.1 + 1);
        }
        let result = f();
        let mut owner = lock();
        owner.1 -= 1;
        if owner.1 == 0 {
            owner.0 = None;
            self.free.notify_one();
        }
        result
    }
}

#[cfg(test)]
mod absent_tests {
    use super::absent_title_dlls;

    #[test]
    fn title_dlls_missing_from_the_folder_are_named_once() {
        // The host provides kernel32, our runtime d3d12_xs; the rest are the
        // title's own (#930: the four DLLs beside the executable missing).
        let wanted = |dll: &str| {
            !["KERNEL32.dll", "d3d12_xs.dll"]
                .iter()
                .any(|h| h.eq_ignore_ascii_case(dll))
        };
        let imported = [
            "KERNEL32.dll",
            "d3d12_xs.dll",
            "XboxBvhBuilder.dll",
            "MSVCP140.dll",
            "Bink2Scarlett.dll",
            "xboxbvhbuilder.dll",
        ];
        let mapped = ["msvcp140.dll"];
        assert_eq!(
            absent_title_dlls(&imported, &mapped, &wanted),
            ["XboxBvhBuilder.dll", "Bink2Scarlett.dll"]
        );
    }

    #[test]
    fn a_complete_package_has_nothing_absent() {
        let wanted = |dll: &str| dll.starts_with("Title");
        assert!(absent_title_dlls(&["Title.dll", "Host.dll"], &["TITLE.DLL"], &wanted).is_empty());
        assert!(absent_title_dlls(&[], &[], &wanted).is_empty());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::{Arc, Mutex};

    #[test]
    fn loader_lock_is_reentrant_and_exclusive() {
        let lock = Arc::new(super::LoaderLock::default());
        assert_eq!(lock.hold(|| lock.hold(|| 7)), 7);
        let order = Arc::new(Mutex::new(Vec::new()));
        let other = lock.hold(|| {
            let (theirs, their_order) = (lock.clone(), order.clone());
            let other = std::thread::spawn(move || {
                theirs.hold(|| their_order.lock().unwrap().push(2));
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            order.lock().unwrap().push(1);
            other
        });
        other.join().unwrap();
        assert_eq!(*order.lock().unwrap(), [1, 2]);
    }

    #[test]
    fn cpu_feature_check_matches_host() {
        let skip = std::env::var(super::SKIP_CPU_CHECK_ENV).ok();
        #[cfg(target_arch = "x86_64")]
        let expected_ok =
            std::arch::is_x86_feature_detected!("avx2") || skip.as_deref() == Some("1");
        #[cfg(not(target_arch = "x86_64"))]
        let expected_ok = true;
        assert_eq!(super::check_cpu_features().is_ok(), expected_ok);
    }
}

#[cfg(test)]
mod cpu_check_tests {
    use super::{SKIP_CPU_CHECK_ENV, check_cpu_features_with};

    #[test]
    fn avx2_present_passes() {
        assert!(check_cpu_features_with(true, None).is_ok());
        assert!(check_cpu_features_with(true, Some("0")).is_ok());
        assert!(check_cpu_features_with(true, Some("1")).is_ok());
    }

    #[test]
    fn avx2_missing_fails_with_clear_error() {
        for skip in [None, Some(""), Some("0"), Some("true")] {
            let err = check_cpu_features_with(false, skip).unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("AVX2"), "unexpected error: {msg}");
            assert!(msg.contains("Xbox Series"), "unexpected error: {msg}");
            assert!(msg.contains(SKIP_CPU_CHECK_ENV), "unexpected error: {msg}");
        }
    }

    #[test]
    fn skip_env_var_bypasses_missing_avx2() {
        assert!(check_cpu_features_with(false, Some("1")).is_ok());
    }
}

#[cfg(not(windows))]
pub fn run(_: &Path, _: Unimplemented, _: bool, _: bool, _: Console) -> Result<()> {
    anyhow::bail!("running titles requires Windows")
}
