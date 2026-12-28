use std::path::Path;

use anyhow::{Context, Result};

use crate::{Console, Unimplemented};

// 2026-12-17. Ready Check and recipe replay both run before title loading.
mod prepare;
// 2026-12-22. Saves kept under title 00000000 (vodka v0.9.0).
mod zero_saves;

// Eight parts, each its own thing (2026-12-07, for the code checker).
#[allow(clippy::too_many_arguments)]
pub fn run(
    exe: &Path,
    unimplemented: Unimplemented,
    strict: bool,
    execute: bool,
    console: Option<Console>,
    stream_budget: Option<u64>,
    card_budget: Option<u64>,
    title_args: &[String],
) -> Result<()> {
    use std::sync::Arc;
    use cmac_hle::{HleResolver, HostPolicy};
    use cmac_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};

    // A title that relaunched itself: the old process must be gone first.
    cmac_hle::modules::lifecycle::wait_for_previous();
    let cfg = cmac_core::Config::load()?;
    // 2026-12-17. The launcher omits --execute for these passes. Do not
    // map the image, start mods, install input hooks or open save storage.
    // (2026-12-22: nor for its question before a pass, `inputs`, which ends
    // before a device is made, `prepare::run`.)
    if !execute
        && let Ok(stage) = std::env::var("CMAC_PRELOAD_STAGE")
        // (2026-12-22: `pack` reads or writes a cache pack and ends, `cmac_gpu::cachepack`.)
        && matches!(stage.as_str(), "shaders" | "full" | "balanced" | "inputs" | "pack")
    {
        #[cfg(windows)]
        crate::run_guard::begin(crate::run_guard::Role::Compile)?;
        return prepare::run(exe, console, &cfg, &stage);
    }
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let prepared = cmac_loader::prepare(&original)?;
    // A copy, not `.clone()` (the hash is `Copy`) (clippy's own fix, the same behaviour; 2026-12-08).
    let original_hash = prepared.original_hash;
    // (2026-12-22: the game's build for a cache pack written when the game ends,
    // `cmac_gpu::cachepack`; kept only, nothing is read or written for it here.)
    cmac_gpu::cachepack::set_game(*original_hash.as_bytes());
    // (2026-12-23: and for the self-tuning shaders' saved choices, `cmac_gpu::tune`: a new game
    // build sends their proofs back to checking.)
    cmac_gpu::tune::set_game(*original_hash.as_bytes());
    let hash = prepared.original_hash.to_hex();
    let build = cmac_game::identify(&hash);
    match build {
        Some(build) => println!("build          {} ({hash})", build.label),
        None => println!("build          unknown ({hash})"),
    }
    // 2026-12-27 (the cold-cache flights): the cache folder this run uses, and what named it,
    // on runs that play the title only. In this log, never in the startup report (its privacy).
    // (Its kind from the folder: the launcher always sets `CMAC_CACHE_DIR`.)
    let cache_from = cmac_core::config::cache_from(
        std::env::var_os("CMAC_CACHE_DIR").as_deref(),
        &cfg.cache_dir,
        cmac_core::config::launcher_base().as_deref(),
    );
    if execute {
        println!("{}", cache_line(&cfg.cache_dir, cache_from));
    }
    // The black box (Mudskipper's recorder, one session file a run in
    // `%LOCALAPPDATA%\mudskipper\blackbox`; `MUD_BB=0` turns it off;
    // 2026-12-22): from here on, on runs that play the title only.
    if execute {
        let profile = if cfg!(feature = "diagnostics") { "diag" } else if cfg!(debug_assertions) { "debug" } else { "release" };
        let ours = format!("cmac {} ({}) {profile}", crate::header::build_name(), crate::header::commit());
        cmac_gpu::blackbox::start(&cmac_gpu::blackbox::RunInfo {
            build: &ours,
            game_hash: &hash,
            game_build: build.map_or("unknown", |b| b.label),
            cache_from: cache_from.word(),
        });
        // 2026-12-22. The speed pack's set, a memory path of its own (`CMAC_TIGHT_ALIGNMENT`,
        // `CMAC_PLACE_MOVE` among them), for a lost card's report.
        cmac_gpu::blackbox::note_memory_path("speed_pack", &crate::speed_pack::summary());
        #[cfg(cmac_counting)]
        cmac_gpu::counting::start();
    }

    let title_dir = title_dir(exe);
    // A missing manifest leaves id 0 and no storage quota.
    let manifest = cmac_hle::runtime::manifest(title_dir).unwrap_or_default();
    let title = cmac_hle::runtime::Title::from_manifest(&manifest);
    // The saves of a run that found no manifest, before the title's own are
    // read. (`menu_choices` ran before: a recovered `menu_style.ini` counts
    // from the next start on.)
    if execute {
        zero_saves::recover(&cfg.data_dir, title.id);
    }
    let settings = cfg.data_dir.join(format!("{:08X}", title.id)).join("settings.ini");
    let keep = cmac_hle::settings::layer_value(&settings, "keep_graphics_pipelines");
    let keep_env = std::env::var_os("CMAC_KEEP_GRAPHICS_PIPELINES");
    cmac_hle::modules::d3d12x::configure_graphics_pipeline_residency(keep_graphics_pipelines(
        keep_env.as_deref(),
        keep.as_deref(),
    ));
    let threads = cmac_hle::settings::layer_value(&settings, "preload_threads");
    cmac_hle::modules::d3d12x::configure_preload_threads(preload_threads_setting(threads.as_deref()));
    let images = cfg.cache_subdir("images")?;
    cmac_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?, pipelines_dir(&cfg, &settings)?);
    // Our replacement shaders, before the title starts.
    cmac_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
    // DirectStorage's decoded results, beside the translations.
    cmac_hle::modules::dstorage::use_cache(cfg.cache_subdir("dstorage")?);
    // The self-tuning shaders' saved choices (2026-12-23, `cmac_gpu::tune`): only the folder's
    // name here; nothing is made in it unless the tuning is on (never while it is held).
    cmac_gpu::tune::use_dir(cfg.cache_dir.join("tuning"));
    // Its counts in the launcher's `learning.txt` (written by the library, if on): nothing while
    // the tuning is off.
    cmac_hle::modules::dstorage::add_learning_status(cmac_gpu::tune::learning_status);
    // The speed plan's sc-everything-13 (CMAC_AMD_TLS_PLAN_PARALLEL, AMD only, off by default):
    // the direct reads' commit timed phase by phase, and planned on a worker; nothing unless asked.
    let tls_plan = cmac_gpu::amd_speed::loader_title::tls_plan();
    if tls_plan != (false, false) {
        cmac_loader::set_tls_plan(tls_plan.0, tls_plan.1, cmac_gpu::amd_speed::loader_title::tls_planned);
    }
    // Keep an owner in this scope until the watchdog guard has joined its worker.
    let image = Arc::new(cmac_loader::load(&prepared, &images)?);
    // The title's watchdog is fed while a draw or dispatch waits for its
    // pipeline (`cmac_gpu::pipeline`, "wait for every pipeline").
    if let Some(heartbeat) = cmac_loader::watchdog_heartbeat(image.base(), &original_hash) {
        cmac_hle::modules::d3d12x::feed_watchdog_at(heartbeat);
    }

    // The program is mapped from the copy `load` wrote: the file's bytes
    // and their patched copy are not read again, and were held for the
    // whole run (two blocks of 114.7 MB each for the title, in
    // physical memory: one run's memory map).
    drop(prepared);
    cmac_hle::runtime::set_main_image(image.base());
    cmac_hle::runtime::set_image_path(image.base(), exe);
    cmac_hle::modules::kernel::set_title_args(exe, title_args);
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
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    cmac_hle::modules::files::mount_at('G', title_dir);
    // The player's add-on data packs over `G:`, read-only, before the title
    // runs (2026-12-19, `cmac_hle::modules::addon_data`; `CMAC_NO_ADDONS=1`
    // mounts none). A preload pass runs with the game's own files, as it
    // runs without mods.
    if std::env::var("CMAC_PRELOAD").as_deref() != Ok("1") {
        for line in cmac_hle::modules::addon_data::mount(title_dir) {
            println!("add-on data    {line}");
        }
    }
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    cmac_hle::modules::files::mount_at('T', &temp);
    cmac_hle::runtime::set_title(cmac_hle::runtime::Title { storage, ..title });
    // The command line's console, else the one chosen in the settings menu
    // (kept beside the settings file), else Series X.
    let chosen = cmac_hle::settings::chosen_console(&cmac_hle::runtime::title().settings_file());
    cmac_hle::settings::console_from_command_line(console.is_some());
    let console = console.unwrap_or(if chosen == Some(true) { Console::SeriesS } else { Console::SeriesX });
    cmac_hle::console::set(match console {
        Console::SeriesX => cmac_hle::console::Console::SeriesX,
        Console::SeriesS => cmac_hle::console::Console::SeriesS,
    });
    println!("console        {}", cmac_hle::console::current().name());
    cmac_hle::cardmem::ask(card_budget.map(|mb| mb << 20));
    let dlls = cmac_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        cmac_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }

    let policy = match unimplemented {
        Unimplemented::Trap => UnimplementedPolicy::Trap,
        Unimplemented::Zero => UnimplementedPolicy::ReturnZero,
    };
    let with_dlls = WithTitleDlls {
        inner: &resolver,
        dlls: &dlls,
    };
    // The title's Bink exports go through the movie skipper when
    // CMAC_SKIP_BINK / CMAC_SKIP_INTRO ask for it (bound as before otherwise).
    let with_dlls = cmac_hle::modules::bink::SkipMovies { inner: &with_dlls };
    // From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) ce56e2f, by Arthur (its
    // #552): a DLL of the title's that the imports ask for and whose file is
    // not in the title's folder is named, with how many imports it leaves
    // unbound. Before, a copy of the title without one of its DLLs showed
    // only as a list of `missing` symbols and then stopped at the first one
    // called (2026-12-10). The closure owns what it reads: the title's later
    // `LoadLibrary` calls use it too.
    let (show_host, show_dir) = (resolver.host.clone(), title_dir.to_path_buf());
    let show = move |name: &str, report: BindReport| {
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
        let wanted = |dll: &str| title_dll(&show_host, dll);
        // A Windows DLL outside the host policy is no file of the title's.
        let system = std::env::var_os("SystemRoot").map(|root| Path::new(&root).join("System32"));
        let elsewhere =
            |dll: &str| show_dir.join(dll).is_file() || system.as_ref().is_some_and(|s| s.join(dll).is_file());
        for (dll, imports) in absent_title_dlls(report.missing.iter().map(|m| m.dll.as_str()), &wanted, &elsewhere) {
            println!(
                "title files    incomplete: {dll} is not in {} ({imports} of {name}'s imports are left unbound, \
                 and the title stops at the first it calls); restore the file from the title's own package",
                show_dir.display()
            );
        }
    };
    for (name, dll) in &dlls {
        show(name, dll.bind_imports(&with_dlls, policy)?);
    }
    let exe_name = exe.file_name().unwrap_or_default().to_string_lossy();
    show(&exe_name, image.bind_imports(&with_dlls, policy)?);
    if !execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }
    // DLSS 5 neural rendering's session marker: a run it took down is not
    // run with it again until asked (vodka 0.7.7, 2026-12-19).
    cmac_gpu::dlss::nr::begin_run(temp.with_file_name("nr-session.lock"), crate::header::build_name());
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) f12cd37, issue #96 (2026-12-10): the
    // display and the system kept awake while the title runs, as a pad or a cutscene sends
    // Windows no input; put back when `run` returns or unwinds. `CMAC_KEEP_AWAKE=0` leaves
    // Windows' own sleep and screen saver as they are.
    let _keep_awake = keep_awake(std::env::var("CMAC_KEEP_AWAKE").ok().as_deref());

    // Native PlayStation button prompts (Cross / Circle / Square / Triangle / L1-R2 / Touchpad)
    // and PC Keyboard key-cap prompts:
    //   CMAC_PROMPTS=auto (default):
    //     CMAC_CONTROLS=auto: follow the last device used, prompts already on
    //       screen included (key caps after a key or the mouse; PlayStation
    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #5444 (abf69ac8, HolyRoses): Nintendo prompt labels and paired Joy-Con detection (2026-12-11, round 5 upstream sync).
    //       symbols after a DualSense/DS4; Nintendo labels after a Switch Pro
    //       or paired Joy-Con; stock Xbox prompts after another pad). Until
    //       anything is used, as below.
    //     otherwise, chosen once at start:
    //       CMAC_CONTROLS=mnk                      -> keyboard key caps
    //       a DualSense/DS4 pad is connected       -> PlayStation prompts
    //       CMAC_CONTROLS=pad, or an XInput pad    -> stock Xbox prompts
    //       no controller at all                   -> keyboard key caps
    //   CMAC_PROMPTS=playstation|ps|dualsense: force PlayStation prompts
    //   CMAC_PROMPTS=keys|keycaps|keyboard|kb: force PC keyboard key-cap prompts
    //   CMAC_PROMPTS=nintendo|switch|switch-pro: force Nintendo labels
    //   CMAC_PROMPTS=xbox: keep stock Xbox prompts
    {
        use cmac_game::prompts::Style;
        let asked = prompts_asked(std::env::var_os("CMAC_PROMPTS").as_deref());
        let at_start = match asked {
            PromptsAsked::Auto => auto_prompt_style(),
            PromptsAsked::Xbox => None,
            PromptsAsked::Forced(style) => Some(style),
        };
        let live = asked == PromptsAsked::Auto
            && cmac_hle::modules::gameinput::mouse::controls_mode()
                == cmac_hle::modules::gameinput::mouse::ControlsMode::Auto;
        let plan: Option<(Vec<Style>, cmac_game::prompts::hook::Pick, &str)> = if live {
            Some((
                vec![Style::KeyCaps, Style::PlayStation, Style::Nintendo],
                Box::new(move || {
                    follow_last_input(cmac_hle::modules::gameinput::last_input(), at_start)
                }),
                "Following the last device used",
            ))
        } else {
            at_start.map(|style| {
                let label = match style {
                    Style::PlayStation => "PlayStation symbols",
                    Style::Nintendo => "Nintendo labels",
                    Style::KeyCaps => "Keyboard key caps",
                };
                let pick: cmac_game::prompts::hook::Pick = Box::new(move || Some(style));
                (vec![style], pick, label)
            })
        };
        if let Some((styles, pick, label)) = plan {
            if styles.contains(&Style::KeyCaps)
                && cmac_hle::modules::gameinput::mouse::mnk_enabled()
            {
                cmac_game::prompts::use_bound_keys(
                    cmac_hle::modules::gameinput::mouse::bound_keys(),
                );
            }

            if let Some(b) = build {
                match unsafe { cmac_game::prompts::hook::install(&image, b.key_prompts, styles, pick) } {
                    Ok(()) => println!("prompts        {label}: hook placed"),
                    Err(refused) => println!("prompts        {label}: {refused}"),
                }
            }
        }
        cmac_hle::modules::gameinput::install_dualsense_triggers();
    }
    // Reserve a virtual-only cushion below 4 GiB before the host D3D12 device
    // (e.g. AMD `amdxc64.dll`) is created, so the title's 32-bit descriptor
    // heap reservation always fits.
    cmac_hle::modules::xmem::reserve_low4g_cushion();
    // Release DualSense adaptive triggers and stop pad rumble if `run` returns
    // normally or unwinds after startup.
    struct PadReleaseGuard;
    impl Drop for PadReleaseGuard {
        fn drop(&mut self) {
            cmac_hle::modules::gameinput::shutdown();
        }
    }
    let _pad_release = PadReleaseGuard;
    // Which processors title threads run on, before anything starts one.
    cmac_hle::modules::placement::start();
    // The settings file before the hooks that read it.
    cmac_hle::settings::load(cmac_hle::runtime::title().settings_file());
    // (cmac's first-start question, its recommended settings for this PC, is
    // not asked here, 2026-12-09: Mudskipper's launcher chooses the settings
    // before the start, and a second set of suggestions over them would only
    // confuse. The review stays a row of the F1 menu, opened by choice.)
    // Ultrawide output by VI-Ultrawide's edits (`CMAC_ULTRAWIDE=1`, off by
    // default; from vodka 0e0b3ca and e414efc, 2026-12-10): for the size asked
    // for, else the monitor's. The edits size the output, its pools and the
    // HUD themselves, and go in after every hook of ours (below), so the
    // layer's own output paths here stay out for the run.
    let ultrawide = crate::ultrawide::size(cmac_hle::settings::requested_resolution());
    if let Some((width, height)) = ultrawide {
        // The window's picture is that size whatever planes the title shows
        // (its UI plane is larger with the HUD at 4K proportions).
        cmac_gpu::set_present_size(width, height);
    } else if let Some(res) = cmac_hle::settings::requested_resolution() {
        let series_s = matches!(console, Console::SeriesS);
        if uses_native_ultrawide(res) {
            let legacy = if cmac_hle::modules::d3d12x::virtual_hud() {
                anyhow::ensure!(!series_s, "experimental virtual HUD requires Series X");
                let size = cmac_hle::modules::d3d12x::selected_virtual_size(res)
                    .context("HUD dimensions exceed supported texture limits")?;
                crate::hud_virtual::install(image.base(), &hash, &original, res)?;
                size
            } else {
                (3840, 2160)
            };
            // SAFETY: the mapped image is live and no title thread has started.
            unsafe { crate::hooks::ultrawide_output(&hash, image.base(), series_s, res, legacy)? };
            let _ = cmac_core::NATIVE_OUTPUT.set(res);
            println!("resolution     native SDR display mode {}x{}", res.0, res.1);
        } else {
            crate::hooks::ui_pool_for_resolution(&hash, image.base(), series_s, res);
        }
    } else {
        crate::output_budget::titles_own(&hash, image.base(), matches!(console, Console::SeriesS));
        if matches!(console, Console::SeriesS) {
            cmac_hle::modules::d3d12x::set_default_present_cap(1920, 1080);
        }
    }
    drop(original);
    // A crash report may tell the game's folder and our own apart, with the
    // player's name out of them; of any other path it says the file's name only
    // (2026-12-22). Outside `%LOCALAPPDATA%` each is written by its label alone
    // (review, the same day: a game in `D:\<the player's name>\Games` was
    // written as it is).
    let own = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
    let mut folders: Vec<(&str, &std::path::Path)> =
        vec![("<game>", title_dir), ("<data>", cfg.data_dir.as_path()), ("<cache>", cfg.cache_dir.as_path())];
    folders.extend(own.as_deref().map(|own| ("<cmac>", own)));
    cmac_loader::crash_report_folders(&folders);
    cmac_loader::crash_report_build(&format!("{} {}", crate::header::build_name(), crate::header::commit()));
    // The speed plan's sc-streaming-23 (CMAC_AMD_EXTRQ_THUNK, AMD only, off by default): the
    // console traps counted apart and the immediate extrq made a call; nothing unless asked.
    let console_plan = cmac_gpu::amd_speed::loader_title::console_plan();
    if console_plan != (false, false) {
        cmac_loader::set_console_speed(console_plan.0, console_plan.1);
        cmac_gpu::amd_speed::loader_title::console_ready(console_plan, || {
            let s = cmac_loader::console_trap_stats();
            [s.extrq_imm, s.extrq_reg, s.insertq_imm, s.insertq_reg, s.other, s.extrq_thunks, s.extrq_refused]
        });
    }
    cmac_loader::report_crashes();
    cmac_loader::log_crashes_to(temp.with_file_name("crashes.log"));
    // A dump of every thread beside it when the frames stop, before the
    // title's own watchdog (CMAC_HANG_DUMP, CMAC_DUMP; from Mudskipper).
    cmac_loader::write_dumps_to(temp.with_file_name("dumps"));
    cmac_loader::watch_for_hangs(cmac_hle::frames_begun);
    cmac_hle::modules::kernel::report_host_aborts();
    cmac_hle::runtime::use_console_timers();
    // Every thread's stack when the title stops for good (the stall observer).
    cmac_hle::modules::d3d12x::stacks_at_stall(cmac_loader::dump_stacks);
    #[cfg(feature = "diagnostics")]
    diagnostics();
    // A ceiling on the working set (CMAC_WORKING_SET_MB, off without it),
    // before the title touches its memory: past it Windows trims the game's
    // own pages, not the desktop's (16 GB PCs; the master plan's S3.4, from
    // SmokinDoinkV1, 2026-12-06; the twin of MUD_WORKING_SET_MB).
    #[cfg(windows)]
    if execute {
        cmac_loader::working_set::apply_asked();
    }
    // Before any hook: it aims the title's instructions at moved arrays, and a detour's copy of some would not follow.
    crate::subrender::recording_threads(&hash, image.base());
    bvh_builder(&image, &hash)?;
    crate::hooks::constant_uploads(&hash, image.base());
    crate::hooks::fence_wait(&hash, image.base());
    // The render-context clear without clzero traps on a processor that lacks it
    // (CMAC_CLEAR_NATIVE / CMAC_CLEAR_NATIVE, off unless set; CMAC Engine, 2026-12-12).
    crate::hooks::clear_state(&hash, image.base());
    crate::hooks::audio_mix_unlock(&hash, image.base());
    // Game time follows real time when uncapped (CMAC_SIM_STEP, 2026-12-08:
    // the game ran fast at high frame rates).
    crate::hooks::sim_step_follows_rate(&hash, image.base());
    crate::hooks::spatial_audio_init(&hash, image.base());
    crate::hooks::capacities(&hash, image.base());
    crate::hooks::range_allocator(&hash, image.base());
    crate::pieces::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::stream_pager(&hash, image.base(), stream_budget.map(|mb| mb << 20)).map_err(anyhow::Error::msg)?;
    crate::mips::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::streamed_final(&hash, image.base());
    crate::hooks::render_phases(&hash, image.base());
    crate::hooks::render_phases_create(&hash, image.base());
    crate::hooks::reflex(&hash, image.base());
    // The learning library's area map and loading ahead (A3/A4, 2026-12-23): the camera is
    // known with this build's viewport records and the render thread's frame hook. Nothing is
    // asked or started with the library off.
    if cmac_hle::modules::dstorage::area_wanted() {
        let camera = crate::hooks::viewports(&hash, image.base()) && crate::hooks::frame_hooked();
        cmac_hle::modules::dstorage::camera_known(camera, &hash);
    }
    crate::hooks::global_tables(&hash, image.base());
    crate::hooks::descriptor_tables(&hash, image.base());
    crate::hooks::wcheap_final(&hash, image.base());
    // The mod menu's seat belt hook (`title_cheats::install_seat_belt`, since
    // 2026-12-12 evening) is no longer put in on the game's way out of a seat:
    // the seat belt is off the menu while it is bugged (2026-12-13, the user:
    // (words left out)), so that function runs
    // as it is. The same on the Mudskipper engine.
    dlss(&hash, &image)?;
    if cmac_hle::modules::d3d12x::virtual_hud()
        && let Some(mode) = cmac_game::hooks::hooks(&hash).and_then(|hooks| hooks.upscaler_mode)
        && let Some(&output) = cmac_core::NATIVE_OUTPUT.get()
        && crate::hooks::frame_reset_for_hud(image.base(), &mode)
    {
        crate::hud_virtual::configure_live(image.base(), image.base() + mode.reset_request, output);
    }
    crate::hooks::view_pool_free(&hash, image.base());
    crate::hooks::stream_band_choice(&hash, image.base());
    crate::hooks::textures_at_speed(&hash, image.base());
    crate::hooks::textures_for_screen(&hash, image.base());
    crate::hooks::settings(&hash, image.base());
    crate::hooks::lod_scale(&hash, image.base());
    crate::hooks::first_person(&hash, image.base());
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612, after larpcity/larp #3362 (2026-12-11): the
    // camera's turn-rate limit, removed before the title runs (`CMAC_TURN_LIMIT`).
    crate::hooks::turn_limit(&hash, image.base());
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 225e47f and 16cf2f1 (2026-12-10): the
    // crowd and traffic density rows' getters, and the aim and speed vignette's patch (only
    // with `aim_vignette` off), before the title runs.
    crate::hooks::population(&hash, image.base());
    crate::hooks::aim_vignette(&hash, image.base());
    // The black bars of cutscenes and the idle camera, left out only with
    // `CMAC_NO_LETTERBOX=1` (vodka a5c12d3, 2026-12-22), before the title runs.
    crate::hooks::letterbox(&hash, image.base(), image.info().size_of_image as usize);
    // Room for more frame batches than the title's own pool, which it can run out of (from
    // vodka d0f2baa, GPL-3.0-or-later; 2026-12-21), before the title runs.
    // SAFETY: this image is mapped for the original hash, before any title thread starts.
    unsafe { crate::batch_contexts::install(&hash, image.base()) };
    // The vignette switch (F10), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { cmac_hle::screenfx::install(&hash, image.base()) };
    // The gameplay camera's field of view (F10), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { cmac_hle::fov::install(&hash, image.base()) };
    crate::hooks::rain_height_range(&hash, image.base());
    // Room for twice the title's 20,000 draw records, and no crash when even those are all in use
    // (`CMAC_RECORD_POOL=0` leaves the pool as it is). From vodka (skuza-oss/vodka, GPL-3.0-or-later)
    // 15449c1, @sanleesam's PR #3802; 2026-12-22. Before the title runs.
    crate::record_room::install(&hash, image.base());
    // The stuck weather (the `weather_fix` option, build 1.0.2.1 only), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { cmac_hle::weather::install(&hash, image.base(), image.info().size_of_image as usize) };
    // Three guards of the title's ray tracing (on unless `CMAC_RT_GUARDS=0`) and what tunes it
    // (only when asked: `CMAC_RT_QUALITY`, `CMAC_RT_GI_ULTRA`, `CMAC_RT_EXPERIMENTAL`,
    // `CMAC_RR_DENOISER`), build 1.0.2.1 only, before the title runs
    // and after the settings hook above. From LARP More Better v0.8.1 (82a3657,
    // GPL-3.0-or-later), `crates/larp-hle/src/rtultra.rs`; 2026-12-22.
    // SAFETY: the mapped title image; no title thread runs yet.
    let reset_hooked = unsafe { cmac_hle::rtultra::install(&hash, image.base(), image.info().size_of_image as usize) };
    // Beer RR's changes of the title's code (`CMAC_RR_RAW`, set by its row, on by default; unset nothing here
    // touches the title), after the upscaler's and the settings' hooks it asks about and before
    // the ultrawide edits. An error is a change that could not be taken back: no title then.
    crate::hooks::raw_reflections(&hash, image.base(), reset_hooked).map_err(anyhow::Error::msg)?;
    // (Merged 2026-12-22: Beer RR's places are compared with the stock bytes before the parts of More Better below change any.)
    // The water disturbers kept in the frame they were made for (`CMAC_WATER_DISTURBER_ORDER`, build
    // 1.0.2.1 only) and hair in the sun's tiled shadows (`CMAC_HAIR_TILE_SHADOWS`), both on unless
    // `0`, before the title runs. From LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later),
    // `water_order.rs` and `hair.rs`; 2026-12-22.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { cmac_hle::water_order::install(&hash, image.base(), image.info().size_of_image as usize) };
    cmac_hle::hairshadow::install(image.base(), image.info().size_of_image as usize);
    // Two guards against crashes of the title's own (`CMAC_CHILD_GUARD`, `CMAC_RECSET_GUARD`, both on
    // unless `0`; build 1.0.2.1 only), before the title runs. From LARP More Better v0.8.1; 2026-12-22.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe {
        cmac_hle::crashguard::install(&hash, image.base());
        let known = hash.as_str() == crate::title_opt::TITLE_IMAGE_BLAKE3;
        cmac_hle::recguard::install(image.base(), image.info().size_of_image as usize, known);
    }
    // Sleeping job workers woken for the work already queued when the title's main thread starts to
    // wait for a task graph, and that thread raised a step (`CMAC_JOIN_WAKE`, `CMAC_MAIN_PRIO`, both
    // on unless `0`; build 1.0.2.1 only). Before the two below: it compares the job queue's own bytes.
    // From LARP More Better v0.8.1; 2026-12-22.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { cmac_hle::joinwake::install(&hash, image.base(), image.info().size_of_image as usize) };
    // Those workers' sleep and wake by the layer (on unless `CMAC_JOB_FUTEX=0`; build 1.0.2.1
    // only). Behind the line above, which compares the wake's own bytes. From LARP More Better v0.8.1; 2026-12-22.
    crate::jobsleep::install(&hash, image.base());
    // Small patches of the title's own processor work, each with its switch (`title_opt`, build
    // 1.0.2.1 only), before the title runs. From LARP More Better v0.8.1; 2026-12-22.
    crate::title_opt::install(&hash, image.base(), image.info());
    // Tree quality high and ultra (what Detail distance High and Ultra choose) stretch each tree's own
    // detail and leave its handover to the flat stand-in alone (`CMAC_TREE_QUALITY_HOOK`, on unless `0`).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { crate::tree_quality::install(&hash, image.base())? };
    // Ray tracing structure quality `ultra+` gets the pool `ultra` has (nothing changes below it).
    crate::structure_pool::install(&hash, image.base());
    // Its lock, job queue and frame heap without their hot spots (`CMAC_TTAS_SPINFIX`, on unless `0`):
    // after the parts above, which compare the lock's first bytes.
    crate::spinfix::install(&hash, image.base(), image.info().size_of_image as usize);
    // 2026-12-26 (AMD only, with the frame heap start-up guard's switch): the crash report tags the
    // title's two known start-up and teleport faults, so a crash there is not blamed on a switch
    // (`cmac_loader::tag_known_title_faults`). The card is asked at the report, never here, and only
    // as already known (`spinfix::card_known_amd`): another card, or `CMAC_AMD_FRAMEHEAP_WAIT=0`,
    // reports as before.
    if crate::spinfix::frameheap_wait_switched_on() {
        cmac_loader::tag_known_title_faults(crate::spinfix::card_known_amd);
    }
    // The mouse on the world map (build 1.0.2.1 only), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { cmac_hle::mapmouse::install(image.base()) };
    crate::copyback::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    #[cfg(feature = "diagnostics")]
    crate::hooks::mip_counts(&hash, image.base());
    #[cfg(feature = "diagnostics")]
    crate::hooks::speech(&hash, image.base());
    crate::hooks::video_planes(&hash, image.base());
    crate::heap_events::heap_events(&hash, image.base());
    // The title's software occlusion test in Rust with AVX-512, build 1.0.2.1 only, on unless
    // `CMAC_OCCLUSION_AVX512=0`; a processor without AVX-512 keeps the title's own routines. From LARP
    // More Better v0.8.1 (82a3657, GPL-3.0-or-later), `crates/larp-recomp/src/occlusion.rs`; 2026-12-22.
    // SAFETY: the mapped title image and the hash of its file; no title thread runs yet.
    unsafe { crate::recomp::install(&hash, image.base(), image.info().size_of_image as usize) };
    // Direct 1:1 mouse camera (`CMAC_MOUSE_CAMERA=direct`), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    // 2026-12-18: identify the supported gameplay screens even for pad-only runs.
    unsafe { cmac_hle::mousehook::install(&hash, image.base()) };
    // Keyboard driving and the vehicle camera auto-center switch (both opt-in).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { cmac_hle::vehicle::install(&hash, image.base()) };
    // The vehicles' buffer pool: a walk of its lists that would never end is not run, so a broken
    // list costs one vehicle its buffer and not the game (`CMAC_VEH_FREELIST_GUARD`,
    // `CMAC_VEH_REALLOC_FREE`, `CMAC_VEH_LOCK`, all on unless `0`; build 1.0.2.1 only). The backstop
    // behind `hooks::range_allocator` above. Its three places (title+0xAD5100, +0x2626830,
    // +0x2626930) are no other hook's, so its order among them is free; it is last of them and
    // before the patches below, which leave code a hook changed alone. From LARP More Better v0.8.1
    // (82a3657, GPL-3.0-or-later), `apps/larp/src/vehfree.rs` and `vehlock.rs`; 2026-12-22.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { crate::vehfree::install(&hash, image.base(), image.info().size_of_image as usize) };
    // Mudskipper's patches of the title's code (engine exchange §4.1-4.3), each off
    // without its switch: a bigger constant ring (CMAC_TITLE_RING_PAGES), the cache-flush
    // list in the call around it (CMAC_TITLE_SUBMIT_MERGE), the streaming batch ring and
    // job caps (CMAC_TITLE_STREAM_RING, CMAC_TITLE_TEX_JOB_CAPS). After every hook of
    // cmac's: each compares the bytes first and leaves code a hook changed alone.
    {
        let size = image.info().size_of_image as usize;
        // A 2 GB texture level pool on a card of 10 GB or less with
        // CMAC_SMALL_CARD=1, where CMAC_TITLE_TEX_POOL_MB is unset.
        cmac_loader::title_patches::stream_limits::pool_when_unset(cmac_hle::smallcard::texture_pool_mb());
        // SAFETY: the image stays mapped and nothing of it has run yet.
        unsafe {
            cmac_loader::title_patches::constant_ring::apply_asked(image.base(), size);
            cmac_loader::title_patches::submit_merge::apply_asked(image.base(), size);
            cmac_loader::title_patches::stream_limits::apply_asked(image.base(), size);
        }
    }
    // The guards of the title's own code, each for one fault and with a switch (`title_guards`;
    // the first of them from vodka v0.9.0, GPL-3.0-or-later, 2026-12-22), after every other hook of ours.
    crate::title_guards::install(&hash, image.base(), image.info().size_of_image as usize);
    // VI-Ultrawide's edits (`CMAC_ULTRAWIDE=1`; from vodka 0e0b3ca and e414efc,
    // 2026-12-10), last: they compare every byte they change, so code a hook
    // above already changed is adapted to or the whole list is left out. Left
    // out with a custom output size asked for, the UI pool is sized for it as
    // without ultrawide, so the title still starts.
    if let Some(res) = ultrawide {
        let size = image.info().size_of_image as usize;
        // SAFETY: the mapped image, after every hook of ours; no title thread runs yet.
        let series_s = matches!(console, Console::SeriesS);
        let written = unsafe { crate::ultrawide::apply(image.base(), size, res, &hash, series_s)? };
        if !written && cmac_hle::settings::requested_resolution() == Some(res) {
            let runs_at = crate::output_budget::refused(res);
            crate::hooks::ui_pool_for_resolution(&hash, image.base(), series_s, runs_at);
        }
    }
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    cmac_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, &show).map_err(|e| format!("{e:#}"))
    }));
    // The launcher's preload pass (`CMAC_PRELOAD=1`) with a list of earlier
    // runs: the pipelines are made here, with the run's own settings, and
    // the title never starts: no game window, no boot of the title for each
    // pass (2026-12-06, the friends' complaints of the time pipelines take;
    // from the darner_cmac_merge tree's preload before the title). A first
    // start has no list: the title runs to create its set, as before.
    if std::env::var_os("CMAC_PRELOAD").is_some_and(|v| v != "0") && cmac_hle::modules::d3d12x::preload_before_title() {
        preload_before_title();
    }
    // Start only after setup succeeds, immediately before title code can run.
    // The guard joins its worker before the mapped image is released.
    // (Upstream #2248, taken with main to f9fca02, 2026-12-08.)
    // The speed plan's sc-everything-11 (CMAC_AMD_AFTER_FROZEN, AMD only, off by default): the
    // call_after sites read without their lock from here on; nothing unless asked for.
    let after_plan = cmac_gpu::amd_speed::loader_title::after_plan();
    if after_plan != (false, false) {
        let frozen = cmac_loader::freeze_sites(after_plan.0, after_plan.1);
        cmac_gpu::amd_speed::loader_title::after_frozen(after_plan, frozen, |take| {
            let s = cmac_loader::after_stats(take);
            [s.sites, s.frozen, s.calls, s.lock_waits, s.frozen_reads]
        });
    }
    let _title_watchdog = quiet_title_watchdog(image.base(), &original_hash);
    // SAFETY: imports are bound; from here on we run title code.
    let main =
        unsafe { image.clone().spawn_main(dlls, cmac_hle::modules::placement::title_main_thread)? };
    // (Before `track`, which comes back only when the title has ended.)
    cmac_hle::achievements::start_for_preview();
    cmac_hle::playtime::track(&main, settings.with_file_name("playtime.txt"));
    let code = main
        .join()
        .map_err(|_| anyhow::anyhow!("title main thread panicked"))??;
    drop(_title_watchdog);
    println!("title exited with {code}");
    // A clean end for the self-tuning shaders (their end marker, the saved choices, event 866),
    // before the black box closes (2026-12-23).
    cmac_gpu::tune::end_clean();
    // The learning library's last learning flushed and its status file written, before the
    // black box closes; nothing with the library off (2026-12-23).
    cmac_hle::modules::dstorage::library_at_exit();
    // The frame heap start-up guard's count (AMD only, armed): its line and meta (2026-12-27).
    crate::spinfix::frameheap_wait_at_end();
    // The black box's last second and the run's report (2026-12-22).
    cmac_gpu::blackbox::stop();
    Ok(())
}

/// The listed pipelines made before the title (`preload_before_title`
/// queued them): `PROGRESS preload <made> <of>` each time the count moves,
/// read by the launcher for its bar, then the blobs written and the
/// process ended with "pipelines: preload done", the line the launcher
/// takes for a finished pass. The title is never started. (2026-12-06.)
fn preload_before_title() -> ! {
    use cmac_hle::modules::d3d12x::{preload_counts, preload_shaders};
    let began = std::time::Instant::now();
    println!("pipelines      made before the title (the launcher's preload pass; the title does not start)");
    let mut said = (u64::MAX, u64::MAX);
    let mut said_programs = (u64::MAX, u64::MAX);
    loop {
        let (queued, made, of) = preload_counts();
        // Since 2026-12-12 also the programs translated and those the list needs
        // (`PROGRESS preload <made> <of> <translated> <programs>`), for the launcher's
        // time left (the user: (words left out)); a launcher
        // that reads two numbers reads the first two as before.
        let programs = preload_shaders();
        if (made, of) != said || programs != said_programs {
            // 2026-12-17. Both preparation paths report cache hits separately.
            cmac_gpu::pipeline::preparation_progress(made, of);
            said = (made, of);
            said_programs = programs;
        }
        if queued && made >= of {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    // 2026-12-15: before declaring the pass ready, wait for the writer
    // acknowledgement and retry newly discovered sampler places on a fresh device.
    // 2026-12-17. The last stage waits for real cache writes and driver
    // recipes, and never pretends that the driver's private cache is readable.
    println!("PROGRESS flush");
    cmac_gpu::pipeline::finish_preload();
    println!(
        "pipelines: preload done, leaving ({} made before the title in {:.0} s)",
        said.0,
        began.elapsed().as_secs_f64()
    );
    std::process::exit(0)
}

/// The output sizes the title draws natively wide (upstream #1117, release/v1.3.1
/// rc.4, taken 2026-12-10: 3840x1200 beside 3440x1440 and 5120x1440).
fn uses_native_ultrawide(size: (u32, u32)) -> bool {
    matches!(size, (3440, 1440) | (3840, 1200) | (5120, 1440))
}

#[cfg(test)]
#[test]
fn native_ultrawide_modes_are_explicit_startup_choices() {
    use cmac_game::settings::{SETTINGS, When, size_of};

    let setting = SETTINGS.iter().find(|s| s.env == Some("CMAC_RESOLUTION")).unwrap();
    assert!(matches!(setting.when, When::Start(_)));
    for (label, size) in [
        ("3840x1200", (3840, 1200)),
        ("3440x1440", (3440, 1440)),
        ("5120x1440", (5120, 1440)),
    ] {
        let choice = setting.choices.iter().find(|c| c.text == label);
        assert_eq!(choice.map(|c| size_of(c.value)), Some(size), "{label}");
        assert!(uses_native_ultrawide(size), "{label}");
    }
    assert!(!uses_native_ultrawide((3840, 2160)));
    assert!(!uses_native_ultrawide((2560, 800)));
    assert!(setting.choices.iter().all(|c| c.text != "2560x800"));
}

/// The start line naming the cache folder `dir` and its kind (`from`): `cache`, the folder,
/// then the kind's word (`cmac_core::config::cache_from`, unit-tested there). Pure.
fn cache_line(dir: &Path, from: cmac_core::config::CacheFrom) -> String {
    format!("cache          {} ({})", dir.display(), from.word())
}

/// The folder compiled pipelines are kept in: `CMAC_PIPELINE_CACHE_DIR`,
/// else `pipeline_cache_dir` of the title's settings file (read here, before
/// the title starts), else the cache's `pipelines`. A folder asked for that
/// is inside the source tree or cannot be made is said once, and the
/// cache's is used.
fn pipelines_dir(cfg: &cmac_core::Config, settings: &Path) -> Result<std::path::PathBuf> {
    use cmac_core::config::{PipelinesFrom, cache_dir_at, pipelines_override};
    let setting = cmac_hle::settings::layer_value(settings, "pipeline_cache_dir");
    let env = std::env::var_os("CMAC_PIPELINE_CACHE_DIR");
    if let Some((dir, from)) = pipelines_override(env.as_deref(), setting.as_deref()) {
        let by = match from {
            PipelinesFrom::Env => "CMAC_PIPELINE_CACHE_DIR".to_owned(),
            PipelinesFrom::Settings => format!("pipeline_cache_dir in {}", settings.display()),
        };
        match cache_dir_at(&dir) {
            Ok(dir) => {
                let fixed = from == PipelinesFrom::Env && pipelines_override(None, setting.as_deref()).is_some();
                println!(
                    "pipelines      kept in {} (from {by}){}",
                    dir.display(),
                    if fixed { "; fixed by the environment: pipeline_cache_dir (CMAC_PIPELINE_CACHE_DIR)" } else { "" }
                );
                return Ok(dir);
            }
            Err(e) => tracing::warn!(
                "pipeline cache: {} (from {by}) cannot be used ({e:#}); the cache's pipelines folder is used",
                dir.display()
            ),
        }
    }
    cfg.cache_subdir("pipelines")
}

/// Whether warmed graphics pipelines stay resident: `CMAC_KEEP_GRAPHICS_PIPELINES`
/// when set, else `keep_graphics_pipelines` in settings.ini. The variable is read
/// trimmed, as `CMAC_PRELOAD` is: cmd's `set CMAC_KEEP_GRAPHICS_PIPELINES=1 && ...`
/// leaves `1 `, which was read as off with no word. Any value but `0` or `1` is
/// still off, and is now said.
fn keep_graphics_pipelines(env: Option<&std::ffi::OsStr>, setting: Option<&str>) -> bool {
    let Some(value) = env else {
        return setting == Some("on");
    };
    match value.to_str().map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => {
            tracing::warn!(
                value = ?value,
                "CMAC_KEEP_GRAPHICS_PIPELINES: not 0 or 1, graphics pipelines are not kept resident"
            );
            false
        }
    }
}

/// The pipeline worker count `preload_threads` in settings.ini asks for:
/// its trimmed value, or none where it is empty or `default` (the count by
/// processors and memory). Read here, before the title starts, as
/// `keep_graphics_pipelines` is; `CMAC_PRELOAD_THREADS` (else
/// `CMAC_PRELOAD_CPU`) still wins over it in `cmac_gpu`.
fn preload_threads_setting(setting: Option<&str>) -> Option<String> {
    let value = setting?.trim();
    (!value.is_empty() && !value.eq_ignore_ascii_case("default")).then(|| value.to_owned())
}

#[cfg(test)]
mod pipeline_residency_tests {
    use super::keep_graphics_pipelines;
    use std::ffi::OsStr;

    #[test]
    fn residency_is_opt_in_and_environment_overrides_the_settings_file() {
        assert!(!keep_graphics_pipelines(None, None));
        assert!(!keep_graphics_pipelines(None, Some("default")));
        assert!(!keep_graphics_pipelines(None, Some("off")));
        assert!(keep_graphics_pipelines(None, Some("on")));
        assert!(keep_graphics_pipelines(Some(OsStr::new("1")), Some("off")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("0")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("invalid")), Some("on")));
    }

    #[test]
    fn the_environment_value_is_read_trimmed() {
        // cmd's `set NAME=1 && cmac ...` keeps the space before `&&`.
        assert!(keep_graphics_pipelines(Some(OsStr::new("1 ")), None));
        assert!(keep_graphics_pipelines(Some(OsStr::new(" 1\t")), Some("off")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("0 ")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("11")), None));
    }
}

#[cfg(test)]
mod preload_threads_tests {
    use super::preload_threads_setting;

    #[test]
    fn the_settings_value_is_asked_for_unless_it_is_default() {
        assert_eq!(preload_threads_setting(None), None);
        assert_eq!(preload_threads_setting(Some("default")), None);
        assert_eq!(preload_threads_setting(Some(" DEFAULT ")), None);
        assert_eq!(preload_threads_setting(Some("")), None);
        assert_eq!(preload_threads_setting(Some("low")), Some("low".to_owned()));
        assert_eq!(preload_threads_setting(Some(" 3 ")), Some("3".to_owned()));
    }
}

/// The title's calls into the console's ray-tracing structure builder
/// (the console's ray-tracing structure builder DLL) go to `cmac_gpu::bvh`, which answers the prebuild with the host's
/// sizes and the build, rehydrate and copy calls with host structures alone (the prebuild with
/// the DLL's own when the host has no ray tracing), and the title's structure memory is the
/// layer's buffers (`crate::hooks::bvh_memory`). Only if all four imports are there and both
/// memory functions are detoured; else no import is touched (a detour placed runs the function
/// as it was), and nothing builds the title's structures.
fn bvh_builder(image: &cmac_loader::LoadedImage, hash: &str) -> Result<()> {
    use cmac_hle::bvh;
    const DLL: &str = "xboxbvhbuilder";
    const PREBUILD: &str = "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@";
    let imports = [
        (PREBUILD, bvh::prebuild as *const () as usize),
        ("?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::build as *const () as usize),
        ("?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::rehydrate as *const () as usize),
        ("?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@", bvh::copy as *const () as usize),
    ];
    // All four first: one missing, or bound to nothing (the prebuild's is called without host
    // ray tracing), leaves every slot as it was.
    let bound = |symbol: &str| image.bound_import(DLL, symbol).is_some_and(|(_, at)| at != 0);
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| !bound(symbol)) {
        tracing::warn!("hook: none for the ray-tracing structure builder: no bound import {missing}");
        return Ok(());
    }
    if !crate::hooks::bvh_memory(hash, image.base()) {
        tracing::warn!("hook: none for the ray-tracing structure builder: its structure memory's functions are not detoured");
        return Ok(());
    }
    let mut console_prebuild = 0;
    for (symbol, entry) in imports {
        let original = image.hook_import(DLL, symbol, entry)?;
        if symbol == PREBUILD {
            console_prebuild = original.unwrap_or(0);
        }
        tracing::debug!("hook: {symbol} (host ray tracing)");
    }
    bvh::now_hooked(console_prebuild);
    Ok(())
}

/// Unless `CMAC_UPSCALER=off` (or `0`): the title's FidelityFX upscaler is answered
/// by DLSS, FSR or DittoSR (`cmac_gpu::dlss`, `cmac_gpu::fsr`): the four
/// FidelityFX imports go to the layer and the title's upscaler pick is
/// detoured to the FidelityFX path. Everything is checked first (the build's
/// hooks, the imports, NGX, AMD's runtime and DittoSR's on the host device);
/// each one missing is said, and with none the title is left as it is.
fn dlss(hash: &str, image: &cmac_loader::LoadedImage) -> Result<()> {
    use cmac_hle::dlss;
    const DLL: &str = "amd_fidelityfx_loader_xbox";
    let mode = cmac_game::hooks::hooks(hash).and_then(|h| h.upscaler_mode);
    if !dlss::wanted() {
        if let Some(mode) = mode {
            crate::hooks::upscaler_mode_pick_only(image.base(), &mode);
        }
        return Ok(());
    }
    let not_used = |why: &str| {
        println!("dlss           not used: {why}");
        dlss::not_used(why);
        if let Some(mode) = mode {
            crate::hooks::upscaler_mode_pick_only(image.base(), &mode);
        }
    };
    let Some(mode) = mode else {
        println!("dlss           not used: no hooks for this build (the upscaler's pick)");
        dlss::not_used("no hooks for this build (the upscaler's pick)");
        return Ok(());
    };
    let imports = [
        ("ffxCreateContext", dlss::create_context as *const () as usize),
        ("ffxDestroyContext", dlss::destroy_context as *const () as usize),
        ("ffxDispatch", dlss::dispatch as *const () as usize),
        ("ffxQuery", dlss::query as *const () as usize),
    ];
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| image.bound_import(DLL, symbol).is_none()) {
        not_used(&format!("no import {missing}"));
        return Ok(());
    }
    // Each upscaler readied by itself: one missing leaves the other.
    let mut ready = false;
    let (amd, ditto) = (cmac_hle::ffx::Library::Amd, cmac_hle::ffx::Library::Ditto);
    for (upscaler, name, prepared) in [
        (dlss::DLSS, "DLSS", dlss::prepare()),
        (dlss::FSR, "FSR", cmac_hle::fsr::prepare(amd)),
        (dlss::DITTO, "DittoSR", cmac_hle::fsr::prepare(ditto)),
        // Intel XeSS (`libxess.dll` from the XeSS add-on; vodka 0.8.1 `run.rs`, 2026-12-19).
        (dlss::XESS, "XeSS", cmac_hle::xess::prepare()),
    ] {
        match prepared {
            Ok(line) => {
                println!("dlss           {name}: {line}");
                ready = true;
            }
            Err(why) => {
                println!("dlss           {name} not there: {why}");
                dlss::missing(upscaler, &why);
            }
        }
    }
    if !ready {
        not_used("none of DLSS, FSR, DittoSR and XeSS is there");
        // #4191: frame generation goes by the layer's upscaler, and the menu
        // still takes it; said here, with what an UPDATE package alone lacks.
        println!("dlss           no frame generation in this run either: it goes by the layer's upscaler");
        if let Some(hint) = std::env::current_exe().ok().as_deref().and_then(Path::parent).and_then(runtimes_hint) {
            println!("dlss           {hint}");
        }
        return Ok(());
    }
    // The imports first: only the FidelityFX path calls them, and it is not
    // taken until the pick is detoured. The console's FidelityFX code is
    // never called.
    for (symbol, entry) in imports {
        image.hook_import(DLL, symbol, entry)?;
        tracing::debug!("hook: {symbol} (CMAC_UPSCALER)");
    }
    if crate::hooks::upscaler_mode(image.base(), &mode) {
        // Frame generation goes by the upscaler dispatch's inputs.
        crate::hooks::camera_source(hash, image.base());
        // Each generator's answer: NGX's where DLSS's prepare made it
        // ready, AMD's where its runtime loads (`cmac_hle::ffx::prepare`).
        for line in cmac_hle::dlssfg::prepare() {
            println!("dlss           {line}");
        }
    }
    Ok(())
}

/// What to say where neither the `fsr` nor the `dlss` folder is in
/// `exe_dir` (cmac.exe's): an UPDATE package extracted into a new folder
/// has neither, and then no upscaler or frame generation of the layer's.
fn runtimes_hint(exe_dir: &Path) -> Option<&'static str> {
    (!exe_dir.join("fsr").is_dir() && !exe_dir.join("dlss").is_dir()).then_some(
        "neither an fsr nor a dlss folder is beside cmac.exe: the FULL package carries both, the UPDATE package neither (it goes over a FULL install)",
    )
}

#[cfg(test)]
mod runtimes_hint_tests {
    /// #4191: the UPDATE package alone has no `fsr` folder.
    #[test]
    fn the_hint_is_given_only_where_both_folders_are_missing() {
        let dir = std::env::temp_dir().join(format!("cmac-runtimes-hint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(super::runtimes_hint(&dir).is_some());
        std::fs::create_dir_all(dir.join("fsr")).unwrap();
        assert!(super::runtimes_hint(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) f12cd37, issue #96 (2026-12-10): Windows
// asked to keep the display and the system awake while the title runs.

unsafe extern "system" {
    fn SetThreadExecutionState(es_flags: u32) -> u32;
}
const ES_CONTINUOUS: u32 = 0x8000_0000;
const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;

/// Puts this thread's request to keep the display awake back when dropped.
struct KeepAwake;

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: a documented flag; it resets this thread's execution-state request.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// Whether `CMAC_KEEP_AWAKE` (`value`) keeps the display awake: unless it is
/// `0`, `off`, `false` or `no`.
fn keep_awake_on(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| {
        v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")
    })
}

/// Asks Windows to keep the display and the system awake while the title
/// runs, as a pad or a cutscene sends it no input (`CMAC_KEEP_AWAKE`, on by
/// default): the request lasts until the guard is dropped.
fn keep_awake(value: Option<&str>) -> Option<KeepAwake> {
    if !keep_awake_on(value) {
        println!("keep awake     CMAC_KEEP_AWAKE=0: Windows' own display sleep and screen saver apply");
        return None;
    }
    // SAFETY: documented flags; the request is this thread's and is put back by the guard.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
    Some(KeepAwake)
}

#[cfg(test)]
mod keep_awake_tests {
    /// On unless switched off (vodka f12cd37, issue #96; 2026-12-10).
    #[test]
    fn the_display_is_kept_awake_unless_switched_off() {
        assert!(super::keep_awake_on(None));
        assert!(super::keep_awake_on(Some("1")));
        assert!(!super::keep_awake_on(Some(" 0 ")));
        assert!(!super::keep_awake_on(Some("Off")));
        assert!(!super::keep_awake_on(Some("no")));
    }
}

/// The debugging aids (README): scheduled stack dumps.
#[cfg(feature = "diagnostics")]
fn diagnostics() {
    cmac_loader::dump_stacks_on_schedule();
    cmac_hle::modules::audio::timing_probe();
}

/// From MiniXS ce56e2f, by Arthur (its #552, 2026-12-10): the title's own
/// DLLs among an image's unbound imports whose file `found` does not see (in
/// the title's folder, or Windows' own), each with the count of imports it
/// leaves unbound, in the order first met.
fn absent_title_dlls<'a>(
    missing: impl Iterator<Item = &'a str>,
    wanted: &dyn Fn(&str) -> bool,
    found: &dyn Fn(&str) -> bool,
) -> Vec<(String, usize)> {
    let mut absent: Vec<(String, usize)> = Vec::new();
    for dll in missing {
        let dll = dll.to_ascii_lowercase();
        if let Some((_, imports)) = absent.iter_mut().find(|(name, _)| *name == dll) {
            *imports += 1;
        } else if wanted(&dll) && !found(&dll) {
            absent.push((dll, 1));
        }
    }
    absent
}

/// DLLs the host or our runtime provide are never taken from the title.
fn title_dll(host: &cmac_hle::HostPolicy, dll: &str) -> bool {
    !host.allows(dll) && !cmac_hle::registry().iter().any(|m| m.serves(dll))
}

/// Title DLLs the title loads itself (`LoadLibrary`) that nothing imports,
/// e.g. The title's upscaler behind its FidelityFX loader.
struct LateDlls {
    host: cmac_hle::HostPolicy,
    title_dir: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    policy: cmac_loader::UnimplementedPolicy,
    /// Every title DLL mapped so far, to bind new ones against.
    mapped: std::sync::Mutex<Vec<(String, cmac_loader::LoadedImage)>>,
    lock: LoaderLock,
}

impl LateDlls {
    /// Every `LoadLibrary` of the title comes here first. Returns a title
    /// image called `file`, mapping it and the title DLLs it needs first,
    /// binding them and running their `DllMain` on the calling thread, as
    /// the Windows loader would; `None` if `file` is no title image.
    fn load(
        &self,
        file: &str,
        show: impl Fn(&str, cmac_loader::BindReport),
    ) -> Result<Option<usize>> {
        use cmac_hle::runtime::{forget_image, image_named, set_image_path};
        // Waits while another thread initialises a DLL; a `DllMain` that
        // loads another DLL re-enters.
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new = cmac_loader::load_title_dll(
                    file,
                    &self.title_dir,
                    &self.cache_dir,
                    &wanted,
                )?;
                let hle = cmac_hle::HleResolver::new(self.host.clone());
                let old = cmac_loader::WithTitleDlls {
                    inner: &hle,
                    dlls: &mapped,
                };
                let resolver = cmac_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                // As at startup: Bink imports of DLLs loaded later too.
                let resolver = cmac_hle::modules::bink::SkipMovies { inner: &resolver };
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
#[derive(Default)]
struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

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
        // Released on every path out of `hold`, including a panicking `f`:
        // otherwise a panic inside a DLL load leaves the count at 1 and the
        // owner at a dead thread, and every later `hold` waits forever.
        struct Release<'a>(&'a LoaderLock);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                let mut owner = self.0.owner.lock().unwrap_or_else(|e| e.into_inner());
                owner.1 -= 1;
                if owner.1 == 0 {
                    owner.0 = None;
                    self.0.free.notify_one();
                }
            }
        }
        let _release = Release(self);
        f()
    }
}

#[cfg(test)]
mod loader_lock_tests {
    use super::LoaderLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    /// A panicking closure inside `hold` must not leak the lock: later
    /// `hold`s from other threads must still get in (pre-fix they hang,
    /// because the owner stays `Some(dead thread)` and the count at 1).
    #[test]
    fn hold_releases_the_lock_when_the_closure_panics() {
        let lock = Arc::new(LoaderLock::default());
        let panicked = {
            let lock = lock.clone();
            // Keep the panic message out of the test log.
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let result = std::thread::spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lock.hold(|| panic!("dll load failed"))))
            })
            .join()
            .expect("the worker thread itself must not panic");
            std::panic::set_hook(hook);
            result
        };
        assert!(panicked.is_err(), "the panic must propagate out of hold");

        let counter = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        let worker = {
            let lock = lock.clone();
            let counter = counter.clone();
            std::thread::spawn(move || {
                lock.hold(|| {
                    counter.fetch_add(1, Ordering::SeqCst);
                });
                let _ = tx.send(());
            })
        };
        // Fail rather than hang if the lock leaked.
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "hold() deadlocked after a panicking load"
        );
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        let _ = worker.join();
    }
}

/// What `CMAC_PROMPTS` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptsAsked {
    /// `auto`, and unset, empty or unknown: chosen at start.
    Auto,
    /// `xbox`: the title's own prompts.
    Xbox,
    /// `playstation` (`ps`, `dualsense`) or `keys` (`keycaps`, `keyboard`, `kb`).
    Forced(cmac_game::prompts::Style),
}

/// `CMAC_PROMPTS`, as [`cmac_core::switch::word`] reads it.
fn prompts_asked(value: Option<&std::ffi::OsStr>) -> PromptsAsked {
    use cmac_game::prompts::Style;
    let words = [
        "auto",
        "playstation",
        "ps",
        "dualsense",
        "nintendo",
        "switch",
        "switch-pro",
        "keys",
        "keycaps",
        "keyboard",
        "kb",
        "xbox",
    ];
    match cmac_core::switch::word_in("CMAC_PROMPTS", value, &words) {
        Some("xbox") => PromptsAsked::Xbox,
        Some("playstation" | "ps" | "dualsense") => PromptsAsked::Forced(Style::PlayStation),
        Some("nintendo" | "switch" | "switch-pro") => PromptsAsked::Forced(Style::Nintendo),
        Some("keys" | "keycaps" | "keyboard" | "kb") => PromptsAsked::Forced(Style::KeyCaps),
        _ => PromptsAsked::Auto,
    }
}

/// The prompt style `CMAC_PROMPTS=auto` picks, once at start: key caps when
/// mouse & keyboard is asked for (`CMAC_CONTROLS=mnk`) or no controller is
/// connected, PlayStation symbols for a DualSense/DS4, else the stock Xbox
/// prompts (`None`).
fn auto_prompt_style() -> Option<cmac_game::prompts::Style> {
    use cmac_hle::modules::gameinput::{self, mouse::ControlsMode};
    let mode = gameinput::mouse::controls_mode();
    let style = pick_prompt_style(
        mode,
        gameinput::playstation_pad_present,
        gameinput::xinput_pad_present,
    );
    tracing::info!(
        controls = match mode {
            ControlsMode::Mnk => "mnk",
            ControlsMode::Pad => "pad",
            ControlsMode::Auto => "auto",
        },
        style = match style {
            Some(cmac_game::prompts::Style::KeyCaps) => "key caps",
            Some(cmac_game::prompts::Style::PlayStation) => "PlayStation",
            Some(cmac_game::prompts::Style::Nintendo) => "Nintendo",
            None => "Xbox",
        },
        "prompts: CMAC_PROMPTS=auto picked the button style"
    );
    style
}

/// What `CMAC_PROMPTS=auto` shows for the last device used. SDL Switch
/// Pro and paired Joy-Con input selects Nintendo labels. Generic pads
/// retain the existing PlayStation startup fallback; until any input,
/// `at_start` is used.
fn follow_last_input(
    last: Option<cmac_hle::modules::gameinput::LastInput>,
    at_start: Option<cmac_game::prompts::Style>,
) -> Option<cmac_game::prompts::Style> {
    use cmac_game::prompts::Style;
    use cmac_hle::modules::gameinput::LastInput;
    match last {
        None => at_start,
        Some(LastInput::KeyboardMouse) => Some(Style::KeyCaps),
        Some(LastInput::PlayStationPad) => Some(Style::PlayStation),
        Some(LastInput::NintendoPad) => Some(Style::Nintendo),
        Some(LastInput::Pad) => (at_start == Some(Style::PlayStation)).then_some(Style::PlayStation),
    }
}

/// [`auto_prompt_style`]'s choice; the pad checks are asked only when needed
/// (an empty XInput slot is slow to answer).
fn pick_prompt_style(
    mode: cmac_hle::modules::gameinput::mouse::ControlsMode,
    playstation_pad: impl FnOnce() -> bool,
    xinput_pad: impl FnOnce() -> bool,
) -> Option<cmac_game::prompts::Style> {
    use cmac_game::prompts::Style;
    use cmac_hle::modules::gameinput::mouse::ControlsMode;
    if mode == ControlsMode::Mnk {
        Some(Style::KeyCaps)
    } else if playstation_pad() {
        Some(Style::PlayStation)
    } else if mode == ControlsMode::Pad || xinput_pad() {
        None
    } else {
        Some(Style::KeyCaps)
    }
}

#[cfg(test)]
mod prompt_style_tests {
    use super::{PromptsAsked, follow_last_input, pick_prompt_style, prompts_asked};
    use cmac_hle::modules::gameinput::LastInput;
    use cmac_game::prompts::Style;
    use cmac_hle::modules::gameinput::mouse::ControlsMode;
    use std::ffi::OsStr;

    #[test]
    fn prompts_variable_maps_each_word_to_its_style() {
        let asked = |v: &str| prompts_asked(Some(OsStr::new(v)));
        assert_eq!(prompts_asked(None), PromptsAsked::Auto, "unset");
        assert_eq!(asked("auto"), PromptsAsked::Auto);
        assert_eq!(asked("xbox"), PromptsAsked::Xbox);
        for v in ["playstation", "ps", "dualsense", " PS "] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::PlayStation), "{v:?}");
        }
        for v in ["nintendo", "switch", "switch-pro", " Nintendo "] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::Nintendo), "{v:?}");
        }
        for v in ["keys", "keycaps", "keyboard", "kb", "Keys\r"] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::KeyCaps), "{v:?}");
        }
    }

    #[test]
    fn prompts_variable_reads_empty_and_unknown_as_auto() {
        for v in ["", "key", "playstation5", "1"] {
            let asked = prompts_asked(Some(OsStr::new(v)));
            assert_eq!(asked, PromptsAsked::Auto, "{v:?}");
        }
    }

    #[test]
    fn mouse_and_keyboard_asked_for_shows_key_caps_even_with_pads() {
        assert_eq!(pick_prompt_style(ControlsMode::Mnk, || true, || true), Some(Style::KeyCaps));
    }

    #[test]
    fn playstation_pad_shows_playstation_symbols() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || true, || false), Some(Style::PlayStation));
        assert_eq!(pick_prompt_style(ControlsMode::Pad, || true, || false), Some(Style::PlayStation));
    }

    #[test]
    fn xbox_pad_or_pad_mode_keeps_xbox_prompts() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || false, || true), None);
        assert_eq!(pick_prompt_style(ControlsMode::Pad, || false, || false), None);
    }

    #[test]
    fn auto_prompts_follow_the_last_device_used() {
        for at_start in [None, Some(Style::KeyCaps), Some(Style::PlayStation), Some(Style::Nintendo)] {
            assert_eq!(follow_last_input(None, at_start), at_start, "nothing used yet");
            assert_eq!(
                follow_last_input(Some(LastInput::KeyboardMouse), at_start),
                Some(Style::KeyCaps),
                "{at_start:?}"
            );
            assert_eq!(
                follow_last_input(Some(LastInput::PlayStationPad), at_start),
                Some(Style::PlayStation),
                "{at_start:?}"
            );
        }
        for previous in [None, Some(Style::KeyCaps), Some(Style::PlayStation), Some(Style::Nintendo)] {
            assert_eq!(follow_last_input(Some(LastInput::NintendoPad), previous), Some(Style::Nintendo));
            assert_eq!(
                follow_last_input(Some(LastInput::Pad), previous),
                (previous == Some(Style::PlayStation)).then_some(Style::PlayStation),
            );
        }
        assert_eq!(follow_last_input(Some(LastInput::Pad), Some(Style::Nintendo)), None);
    }

    #[test]
    fn no_controller_shows_key_caps() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || false, || false), Some(Style::KeyCaps));
    }

    #[test]
    fn mnk_never_asks_about_pads() {
        let style = pick_prompt_style(
            ControlsMode::Mnk,
            || panic!("PlayStation check asked"),
            || panic!("XInput check asked"),
        );
        assert_eq!(style, Some(Style::KeyCaps));
    }
}

/// The start options chosen in the settings menu (its own file beside the
/// title's settings file, `cmac_hle::settings`): each variable the
/// environment does not set (or sets blank) is set from it, each budget the command line
/// does not give is taken from it. Run before the advisor, mods and title.
pub fn menu_choices(exe: &Path, stream: Option<u64>, card: Option<u64>) -> (Option<u64>, Option<u64>) {
    let Ok(cfg) = cmac_core::Config::load() else { return (stream, card) };
    let title_dir = title_dir(exe);
    let manifest = cmac_hle::runtime::manifest(title_dir).unwrap_or_default();
    let title = cmac_hle::runtime::Title::from_manifest(&manifest);
    let Ok(storage) = cfg.data_subdir(&format!("{:08X}/storage", title.id)) else { return (stream, card) };
    let settings = storage.with_file_name("settings.ini");
    let value = |key: &str| cmac_hle::settings::menu_value(&settings, key);
    // (HDR paper white's line removed, Round 5 R5-5; upstream's rows taken
    // in with the R5-3 merge, 2026-12-07.)
    let vars: [(&str, &'static str, fn(&str) -> Option<&'static str>); 75] = [
        // 2026-12-19: F1's DLSS INT8 row (`cmac_gpu::streamline`, vodka
        // 0.7.7's `LARP_DLSS_INT8`), read before NGX starts. Off sets nothing.
        ("dlss_int8", "CMAC_DLSS_INT8", |v| {
            ["auto-precision", "auto-performance", "m-int8", "m-perf", "l-int8", "l-perf"].into_iter().find(|m| *m == v)
        }),
        // 2026-12-18: pass an explicit F1 XeSS multiplier to the existing
        // swap-chain path only at startup. Off leaves normal FG untouched.
        ("xess_fg", "CMAC_XESS_FG", |v| ["2", "3", "4"].into_iter().find(|k| *k == v)),
        // The F1 menu's Ultrawide rows (`ultrawide.rs`; VI-Ultrawide by way of
        // vodka 0e0b3ca, 2026-12-10).
        ("ultrawide", "CMAC_ULTRAWIDE", |v| (v == "1").then_some("1")),
        ("ultrawide_hud", "CMAC_ULTRAWIDE_HUD", |v| match v {
            "0.8" => Some("0.8"),
            "0.9" => Some("0.9"),
            "1.1" => Some("1.1"),
            "1.2" => Some("1.2"),
            "1.5" => Some("1.5"),
            "2" => Some("2"),
            _ => None,
        }),
        // The F1 menu's black bars row (`hooks::letterbox`; vodka a5c12d3,
        // 2026-12-22). Off sets nothing: the title's picture as it was.
        ("no_letterbox", "CMAC_NO_LETTERBOX", |v| (v == "1").then_some("1")),
        // LARP More Better v0.8.1's four rows (2026-12-22): the frame rate behind another window
        // (`cmac_gpu::frame`), 16x filtering (`cmac_gpu::sampler`), the hair's sun shadows
        // (`cmac_hle::hairshadow`) and the camera frame generation is given (`cmac_gpu::dlssfg`).
        // Each row's first value sets nothing (but for 16x filtering and the hair, which a group
        // row can turn off: see "New engine features" below).
        ("background_fps", "CMAC_UNFOCUSED_FPS", |v| ["15", "30", "60", "120"].into_iter().find(|k| *k == v)),
        ("aniso16", "CMAC_ANISO", |v| ["16", "0"].into_iter().find(|k| *k == v)),
        ("hair_tile_shadows", "CMAC_HAIR_TILE_SHADOWS", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("fg_camera", "CMAC_FG_CAMERA", |v| (v == "projection").then_some("projection")),
        // How many threads translate the title's recorded drawing (`cmac_gpu` `list::thin`; 2026-12-22).
        ("thin_threads", "CMAC_THIN_THREADS", |v| ["3", "4", "5", "6"].into_iter().find(|k| *k == v)),
        // The title's recording and render threads before its job workers (`cmac_hle`
        // `placement::roles`, read at the title's first priority call; review, 2026-12-22). On
        // unless turned off.
        ("thread_roles", "CMAC_THREAD_ROLES", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        // The F1 menu's VSync row (`cmac_gpu::host` `CMAC_VSYNC`; from vodka
        // 9ce1d88, 2026-12-10).
        ("vsync", "CMAC_VSYNC", |v| (v == "1").then_some("1")),
        // The F1 menu's ray tracing row (`cmac_gpu::rt`, `CMAC_RT=off`).
        ("ray_tracing", "CMAC_RT", |v| (v == "0").then_some("off")),
        // The F1 menu's ray tracing quality row and the rows beside it
        // (`cmac_hle::rtguards`; LARP More Better v0.8.1's, 2026-12-22). Off, and
        // the source's defaults, set nothing: nothing is written.
        ("rt_quality", "CMAC_RT_QUALITY", |v| ["auto", "crisp", "max", "raw", "rr"].into_iter().find(|k| *k == v)),
        ("rt_gi_ultra", "CMAC_RT_GI_ULTRA", |v| (v == "1").then_some("1")),
        ("rt_experimental", "CMAC_RT_EXPERIMENTAL", |v| (v == "1").then_some("1")),
        ("rt_q3_probes", "CMAC_RT_Q3_PROBES", |v| ["16", "8"].into_iter().find(|k| *k == v)),
        ("rt_probe_atlas_32", "CMAC_RT_PROBE_ATLAS_32", |v| (v == "1").then_some("1")),
        ("rr_denoiser", "CMAC_RR_DENOISER", |v| ["light", "raw"].into_iter().find(|k| *k == v)),
        ("rt_gi_ultra_hold", "CMAC_RT_GI_ULTRA_HOLD", |v| (v == "1").then_some("1")),
        // The F1 menu's shader translator row (`cmac_gpu::lmb081`; LARP More Better v0.8.1's
        // translator, 2026-12-22). Standard sets nothing.
        ("shader_translator", "CMAC_SHADER_TRANSLATOR", |v| (v == "lmb081").then_some("lmb081")),
        ("controls", "CMAC_CONTROLS", |v| match v {
            "mnk" => Some("mnk"),
            "pad" => Some("pad"),
            _ => None,
        }),
        ("prompts", "CMAC_PROMPTS", |v| match v {
            "xbox" => Some("xbox"),
            "playstation" => Some("playstation"),
            "nintendo" => Some("nintendo"),
            "keys" => Some("keys"),
            _ => None,
        }),
        ("ds_triggers", "CMAC_DS_TRIGGERS", |v| match v {
            "0" => Some("0"),
            "1" => Some("1"),
            _ => None,
        }),
        ("ds_trigger_strength", "CMAC_DS_TRIGGER_STRENGTH", |v| match v {
            "medium" => Some("medium"),
            "weak" => Some("weak"),
            "off" => Some("off"),
            _ => None,
        }),
        // 2026-12-22: F1's rows for the engine's own pull curve and for trigger
        // rumble (`cmac_hle` `gameinput/playstation.rs`). Auto and On, the rows'
        // first values, set nothing: what the engine did before the rows.
        ("ds_trigger_pull", "CMAC_DS_TRIGGER_PULL", |v| match v {
            "0" => Some("0"),
            "1" => Some("1"),
            _ => None,
        }),
        ("ds_trigger_rumble", "CMAC_DS_TRIGGER_RUMBLE", |v| (v == "0").then_some("0")),
        ("ds_lightbar", "CMAC_DS_LIGHTBAR", |v| match v {
            "off" => Some("off"),
            "blue" => Some("blue"),
            "red" => Some("red"),
            "amber" => Some("amber"),
            "magenta" => Some("magenta"),
            "white" => Some("white"),
            _ => None,
        }),
        ("ds_haptics", "CMAC_DS_HAPTICS", |v| match v {
            "0" => Some("0"),
            "1" => Some("1"),
            _ => None,
        }),
        ("haptics_gain", "CMAC_HAPTICS_GAIN_DB", |v| match v {
            "0" => Some("0"),
            "4" => Some("4"),
            "6" => Some("6"),
            "8" => Some("8"),
            "10" => Some("10"),
            "12" => Some("12"),
            "14" => Some("14"),
            _ => None,
        }),
        ("mfg_unlocker", "CMAC_MFG_UNLOCKER", |v| (v == "1").then_some("1")),
        ("fg_backend", "CMAC_FG_BACKEND", |v| (v == "streamline").then_some("streamline")),
        ("perf_overlay", "CMAC_PERF_OVERLAY", |v| match v {
            "mini" => Some("mini"),
            "1" | "medium" => Some("medium"),
            "large" => Some("large"),
            _ => None,
        }),
        // What is new in the engine (2026-12-22), rows of single switches. A row kept in the
        // file was set by hand, its default too: it is a variable then, so that a group that is
        // off (`settings::groups::apply` below) leaves it alone. (The groups themselves are no
        // rows since 2026-12-23: a line an older version left for one is not read.)
        ("texture_sharpness", "CMAC_SECONDARY_MIP_BIAS", |v| ["sharp", "soft", "off"].into_iter().find(|k| *k == v)),
        ("full_reflections", "CMAC_FULL_REFLECTIONS", |v| (v == "1").then_some("1")),
        ("driver_background", "CMAC_D3D12_BG_MODE", |v| ["no-work", "no-profiling"].into_iter().find(|k| *k == v)),
        ("cache_cleanup", "CMAC_CACHE_GC", |v| ["list", "0"].into_iter().find(|k| *k == v)),
        // The rows the ports of vodka v0.9.0 and LARP More Better v0.8.1 asked for (2026-12-22),
        // each a switch of its name. Those a group can turn off hand on their "on" too.
        ("sl_hudless", "CMAC_SL_HUDLESS", |v| (v == "title").then_some("title")),
        ("frame_pacing", "CMAC_FRAME_PACING", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("yellow_cast", "CMAC_COLOR_FILTER", |v| {
            ["10", "20", "30", "40", "50", "60", "70", "80", "90", "100"].into_iter().find(|k| *k == v)
        }),
        ("thin_scheduler", "CMAC_THIN_SCHEDULER", |v| ["vodka", "cmac"].into_iter().find(|k| *k == v)),
        ("occlusion_avx512", "CMAC_OCCLUSION_AVX512", |v| ["1", "avx2", "0"].into_iter().find(|k| *k == v)),
        ("next_heap_ahead", "CMAC_NEXT_HEAP_AHEAD", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("tls_direct", "CMAC_TLS_DIRECT", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("job_futex", "CMAC_JOB_FUTEX", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("sysdep_queue_wake", "CMAC_SYSDEP_QUEUE_WAKE", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("lock_shard", "CMAC_LOCK_SHARD", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("rt_nvapi_native", "CMAC_RT_NVAPI_NATIVE", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("inline_compute_v2", "CMAC_INLINE_COMPUTE_V2", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        // The learning parts (2026-12-23, `cmac_gpu::new_work`): a row kept in the file is its
        // switch. (`CMAC_TUNE=session` is the launcher's "Tune my PC" alone, never a row.)
        ("library", "CMAC_LIBRARY", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("library_prefetch", "CMAC_LIBRARY_PREFETCH", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("shader_tuning", "CMAC_TUNE", |v| ["1", "saved", "0"].into_iter().find(|k| *k == v)),
        ("const_learn", "CMAC_CONST_LEARN", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("lds_auto_trim", "CMAC_LDS_AUTO_TRIM", |v| ["1", "0"].into_iter().find(|k| *k == v)),
        ("ds_ps5_feel", "CMAC_DS_PS5_FEEL", |v| ["on", "off"].into_iter().find(|k| *k == v)),
        ("ds_speaker", "CMAC_DS_SPEAKER", |v| (v == "1").then_some("1")),
        ("ds_speaker_gain", "CMAC_DS_SPEAKER_GAIN_DB", |v| {
            ["-12", "-9", "-6", "-3", "3", "6", "9", "12"].into_iter().find(|k| *k == v)
        }),
        ("ds_police_radio", "CMAC_DS_POLICE_RADIO", |v| (v == "0").then_some("0")),
        ("ds_rumble_hum", "CMAC_DS_RUMBLE_HUM", |v| (v == "0").then_some("0")),
        ("ds_bt_haptics", "CMAC_DS_BT_HAPTICS", |v| (v == "0").then_some("0")),
        ("advisor", "CMAC_NO_ADVISOR", |v| (v == "0").then_some("1")),
        ("stretch", "CMAC_STRETCH", |v| (v == "1").then_some("1")),
        ("display_mode", "CMAC_DISPLAY_MODE", |v| (v == "borderless").then_some("borderless")),
        // Mudskipper's rows (2026-12-07, plan UI-7). (HDR paper white's line
        // is no longer read: Round 5 R5-5, 2026-12-07.)
        ("pipeline_wait", "CMAC_PIPELINE_WAIT_MS", |v| match v {
            "0" => Some("0"),
            "100" => Some("100"),
            "250" => Some("250"),
            "500" => Some("500"),
            "1000" => Some("1000"),
            _ => None,
        }),
        ("rec_pictures", "CMAC_REC_PICTURES", |v| (v == "1").then_some("1")),
        ("fps_counter", "CMAC_FPS_COUNTER", |v| (v == "1").then_some("1")),
        // The F1 menu's FSR version row (shown on any card but NVIDIA's,
        // `settings/look.rs`): kept in the menu's file since 2026-12-07 but
        // not taken at the start until 2026-12-10 (cmac on an AMD card, where
        // the Mudskipper launcher writes it too). Auto sets nothing.
        ("fsr_version", "CMAC_FSR_VERSION", |v| match v {
            "3.1" => Some("3.1"),
            "4" => Some("4"),
            _ => None,
        }),
        // 2026-12-18: F1's DLSS filter and NGX model are startup settings.
        // The loop below preserves explicit launcher or trial overrides.
        ("upscaler_sharpener", "CMAC_SHARPENER", |v| {
            ["rcas", "cas", "nis"].into_iter().find(|f| f.eq_ignore_ascii_case(v))
        }),
        ("dlss_preset", "CMAC_DLSS_PRESET", |v| {
            ["0", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O"]
                .into_iter().find(|p| p.eq_ignore_ascii_case(v))
        }),
        ("panel_corner", "CMAC_PANEL_CORNER", |v| match v {
            "top-right" => Some("top-right"),
            "bottom-left" => Some("bottom-left"),
            "bottom-right" => Some("bottom-right"),
            "top" => Some("top"),
            _ => None,
        }),
        ("panel_beside", "CMAC_PANEL_BESIDE", |v| (v == "1").then_some("1")),

        ("panel_opacity", "CMAC_PANEL_OPACITY", |v| match v {
            "0" => Some("0"),
            "25" => Some("25"),
            "75" => Some("75"),
            "100" => Some("100"),
            _ => None,
        }),
        ("panel_small_detail", "CMAC_PANEL_SMALL_DETAIL", |v| (v == "0").then_some("0")),
        ("panel_scale", "CMAC_PANEL_SCALE", |v| match v {
            // 2026-12-18: preserve the extra F10-compatible F1 values across restarts.
            "75" => Some("75"),
            "125" => Some("125"),
            "200" => Some("200"),
            "50" => Some("50"),
            "60" => Some("60"),
            "70" => Some("70"),
            "80" => Some("80"),
            "90" => Some("90"),
            "110" => Some("110"),
            "120" => Some("120"),
            "130" => Some("130"),
            "140" => Some("140"),
            "150" => Some("150"),
            _ => None,
        }),
        ("panel_color", "CMAC_PANEL_COLOR", |v| match v {
            "plum" => Some("plum"),
            "graphite" => Some("graphite"),
            "navy" => Some("navy"),
            "petrol" => Some("petrol"),
            "forest" => Some("forest"),
            "wine" => Some("wine"),
            "violet" => Some("violet"),
            "brown" => Some("brown"),
            "midnight" => Some("midnight"),
            _ => None,
        }),
    ];
    for (key, var, to) in vars {
        // `auto` is what the DLSS preset is with no switch at all (the launcher's profile types it,
        // 2026-12-22): taken out, so that F1's row stays the player's.
        if key == "dlss_preset" && std::env::var(var).is_ok_and(|v| v.trim().eq_ignore_ascii_case("auto")) {
            // SAFETY: at the start, before any thread of ours reads the environment.
            unsafe { std::env::remove_var(var) };
        }
        if cmac_hle::settings::env_chooses(std::env::var_os(var).as_deref()) {
            // 2026-12-22. The launcher names the translator for every RTX card: where that is what
            // the row says, the row stays the player's.
            if key == "shader_translator" {
                cmac_hle::settings::free_translators_row(value(key).as_deref());
            }
            continue;
        }
        if let Some(to) = value(key).as_deref().and_then(to) {
            // SAFETY: at the start, before any thread of ours reads the environment.
            unsafe { std::env::set_var(var, to) };
            cmac_hle::settings::set_by_menu(var);
            println!("settings       menu: {var}={to}");
        }
    }
    // "New engine features" (2026-12-22): the switches of each group row that is off, after the rows set by
    // hand, which win, and before everything that reads one.
    cmac_hle::settings::groups::apply(&settings);
    // Beer RR (Raw Reflections): both its variables or neither, once the rows above are in
    // the environment (2026-12-22, LARP More Better v0.8.1's boot gate).
    cmac_hle::settings::beer_rr::boot(&settings);
    let budget = |key: &str| value(key).and_then(|v| crate::parse_budget_mb(&v).ok());
    (stream.or_else(|| budget("stream_budget")), card.or_else(|| budget("card_budget")))
}
/// `CMAC_TITLE_WATCHDOG=0`: the title's watchdog is told to quit. It ends
/// the process when its heartbeat has not changed for 30 one-second ticks,
/// by writing to address 0 (`+0x23cf683`, which reads as a crash); cmac
/// feeds the heartbeat while a draw waits for its pipeline, but a stall
/// elsewhere (stream-in, a long driver call) still trips it. In
/// VIctory-NVIDIA every run on an RTX 5060 Laptop that ended at
/// `+0x23cf683` had stood 30 s with its frames stopped first. The flag is
/// set again every half second, as the title may clear it while it starts.
/// Off by default: with it a real hang stays a hang instead of ending.
struct QuietTitleWatchdog {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for QuietTitleWatchdog {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(worker) = self.worker.take() {
            // Wake the worker immediately; joining guarantees it can no longer
            // touch the mapped image when run returns and drops it.
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn quiet_title_watchdog(base: usize, hash: &blake3::Hash) -> Option<QuietTitleWatchdog> {
    if !std::env::var("CMAC_TITLE_WATCHDOG").is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    let Some(flag) = cmac_loader::watchdog_quit_flag(base, hash) else {
        eprintln!(
            "CMAC_TITLE_WATCHDOG=0: the title's watchdog is not where it is in 1.0.2.1; left alone"
        );
        return None;
    };
    eprintln!("CMAC_TITLE_WATCHDOG=0: the title's 30 s watchdog is told to quit");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_stop = std::sync::Arc::clone(&stop);
    let worker = std::thread::Builder::new()
        .name("cmac-watchdog-off".to_owned())
        .spawn(move || {
            // SAFETY: the guard joins this worker before the mapped image is
            // dropped, so this writable byte remains valid for the worker's life.
            let byte = unsafe { &*(flag as *const std::sync::atomic::AtomicU8) };
            while !worker_stop.load(std::sync::atomic::Ordering::Acquire) {
                byte.fetch_or(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::park_timeout(std::time::Duration::from_millis(500));
            }
        });
    match worker {
        Ok(worker) => Some(QuietTitleWatchdog {
            stop,
            worker: Some(worker),
        }),
        Err(error) => {
            eprintln!(
                "CMAC_TITLE_WATCHDOG=0: the title's watchdog could not be told to quit: {error}"
            );
            None
        }
    }
}

/// Directory containing `exe`. `Path::parent` returns `Some("")` for a bare
/// filename like `game.exe`; map that to `"."` so `std::path::absolute` and
/// `G:` virtual-drive mounting resolve against the current working directory
/// instead of an empty root path.
fn title_dir(exe: &Path) -> &Path {
    exe.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(test)]
mod title_dir_tests {
    use super::title_dir;
    use std::path::Path;

    #[test]
    fn bare_filename_resolves_to_current_directory() {
        let dir = title_dir(Path::new("game.exe"));
        assert_eq!(dir, Path::new("."));
        assert!(
            std::path::absolute(dir).is_ok(),
            "title_dir must be accepted by std::path::absolute for G: mounting"
        );
    }

    #[test]
    fn explicit_directories_are_preserved() {
        assert_eq!(title_dir(Path::new(r".\game.exe")), Path::new("."));
        assert_eq!(title_dir(Path::new(r"sub\game.exe")), Path::new("sub"));
        assert_eq!(title_dir(Path::new(r"D:\titles\game.exe")), Path::new(r"D:\titles"));
        assert_eq!(title_dir(Path::new(r"D:\game.exe")), Path::new(r"D:\"));
    }
}

#[cfg(test)]
mod quiet_title_watchdog_tests {
    use super::QuietTitleWatchdog;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn dropping_the_guard_stops_and_joins_its_worker() {
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker_finished = Arc::clone(&finished);
        let worker = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                std::thread::park();
            }
            worker_finished.store(true, Ordering::Release);
        });

        drop(QuietTitleWatchdog {
            stop,
            worker: Some(worker),
        });
        assert!(finished.load(Ordering::Acquire));
    }
}

// From MiniXS ce56e2f, by Arthur (its #552, 2026-12-10), with made-up file
// names in place of its test's.
#[cfg(test)]
mod absent_dll_tests {
    use super::*;

    #[test]
    fn absent_title_dlls_are_named_once_with_their_unbound_imports() {
        let host = cmac_hle::HostPolicy::default();
        let wanted = |dll: &str| title_dll(&host, dll);
        let missing = ["TitleBuilder.dll", "OLEAUT32.dll", "titlebuilder.dll", "kernel32.dll", "titlevideo.dll"];
        // The builder's file is gone; the video DLL's is there (an export it
        // lacks, not a file), and `oleaut32.dll` is Windows' own.
        let there = |dll: &str| dll == "titlevideo.dll" || dll == "oleaut32.dll";
        assert_eq!(
            absent_title_dlls(missing.into_iter(), &wanted, &there),
            [("titlebuilder.dll".to_owned(), 2)],
        );
        // A DLL the host serves is never looked for in the title's folder.
        assert!(absent_title_dlls(["KERNEL32.dll"].into_iter(), &wanted, &|_| false).is_empty());
        assert!(absent_title_dlls([].into_iter(), &wanted, &|_| false).is_empty());
    }
}
