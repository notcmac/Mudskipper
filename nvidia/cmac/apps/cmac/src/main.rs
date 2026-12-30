//! `cmac`: the command-line front end.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

/// `println!` and `eprintln!` for this crate, over `cmac_core::out`: the
/// standard ones panic when the write fails (a closed pipe, a full disk),
/// which from a hook the title calls ends the game. Defined before the
/// modules, so every one of them says its lines through these. (Tests
/// keep the standard ones, whose lines the test harness captures.)
#[cfg(not(test))]
macro_rules! println {
    ($($line:tt)*) => {
        ::cmac_core::out::stdout(format_args!($($line)*))
    };
}
// (In some builds only the tests say a line to the standard error.)
#[cfg(not(test))]
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($line:tt)*) => {
        ::cmac_core::out::stderr(format_args!($($line)*))
    };
}

mod advisor;
mod agility;
mod batch_contexts;
mod census;
// The CMAC speed pack (2026-12-12).
mod speed_pack;
mod copyback;
// A few of the title's heavy functions, done sooner (CMAC_FAST_TITLE).
mod fast_title;
mod header;
mod heap_events;
mod hooks;
mod host_name;
mod hud_virtual;
mod inspect;
mod load_report;
mod mips;
mod mods;
// The title's own flush before a draw, counted (CMAC_NATIVE_COUNT).
mod native_count;
#[cfg(windows)]
mod nvprofile;
mod output_budget;
mod pieces;
mod recommend;
// The title's software occlusion test in Rust with AVX-512.
mod recomp;
// More room for the title's draw-record pool, and its end caught.
mod record_room;
mod run;
/// No warm or compile process beside a play run (the master plan's S1.3c,
/// 2026-12-06; it only logs a clash unless `CMAC_RUN_GUARD=1`).
#[cfg(windows)]
mod run_guard;
mod shader;
mod startup_report;
mod subrender;
// Small patches of the title's own processor work.
mod title_opt;
// The title's own lock, job queue and frame heap without their hot spots (the same source).
mod spinfix;
// The title's job workers sleep and wake by the layer (the same source; CMAC_JOB_FUTEX).
mod jobsleep;
// The structure pool of ray tracing structure quality ultra+ (the same source).
mod structure_pool;
// Tree quality high and ultra without missing trees (the same source).
mod tree_quality;
#[cfg(windows)]
mod tdr_cmd;
mod title_guards;
mod translate;
// Edits, asked for and written.
mod ultrawide;
// The vehicles' buffer pool: its list walks capped, and its three detours one at a time.
mod vehfree;
mod vehlock;
mod ziplogs;

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

/// The process's allocator: mimalloc v3 (3.3.2, as the `mimalloc` crate
/// bundles it with its default features), whose per-thread heaps keep the
/// translation workers and the recording threads from queueing on the
/// system heap's locks. It replaces no `malloc`: only what goes through
/// Rust's global allocator comes from mimalloc (ours, and the blocks
/// `XMemAllocDefault` takes with `std::alloc::alloc`), while the title's
/// CRT `malloc`, `XMemVirtualAlloc`, the graphics runtime and the driver
/// keep the system's heaps and `VirtualAlloc`, and no block is freed by an
/// allocator other than its own. Its memory comes from `VirtualAlloc` with
/// no fixed address, only a hint from 2 TiB up that falls back to an
/// address the OS picks when that range is taken, so its blocks normally
/// lie above 2^40 as the system heap's do: the same exposure, not a
/// guarantee. Freed pages are scheduled for decommit once
/// `MIMALLOC_PURGE_DELAY` (1000 ms by default) has passed, and that expiry
/// is checked while the allocator runs or collects, so idle time alone
/// does not promise the memory back.
#[cfg(not(feature = "diagnostics"))]
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// In diagnostics builds every block of ours is counted on its way to
/// mimalloc (`cmac_gpu` `copystat`'s memory lines). Only this binary's own
/// `diagnostics` feature selects it: other binaries and the tests, and a
/// build that turns on just `cmac-gpu/diagnostics` (feature unification
/// included), leave their allocator uncounted and those counters at zero.
#[cfg(feature = "diagnostics")]
#[global_allocator]
static HEAP: cmac_gpu::Counting<mimalloc::MiMalloc> = cmac_gpu::Counting(mimalloc::MiMalloc);

#[derive(Parser)]
#[command(
    name = "cmac",
    version,
    about = "Run an Xbox Series title natively on Windows"
)]
struct Cli {
    /// Display language (e.g. en, de, fr, es, pl, pt-BR, ru, tr, zh-CN, zh-TW, auto).
    #[arg(long, global = true, value_name = "TAG")]
    lang: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Summarise one PE image: headers, sections, imports, TLS, build id.
    Inspect {
        file: PathBuf,
        /// List every imported function.
        #[arg(long)]
        imports: bool,
        /// List every exported function.
        #[arg(long)]
        exports: bool,
    },
    /// Aggregate the imports of every PE image under the given paths and
    /// show which ones our runtime covers. Defaults to the game directory
    /// (`CMAC_GAME_DIR`).
    Census {
        paths: Vec<PathBuf>,
        /// Do not count host pass-through as covered.
        #[arg(long)]
        strict: bool,
        /// List every missing `dll!function`, most used first.
        #[arg(long)]
        missing: bool,
    },
    /// List the `dll!export` pairs an import library describes.
    LibExports {
        lib: PathBuf,
        /// List every export, not just per-DLL counts.
        #[arg(long)]
        list: bool,
    },
    /// Find shader containers in files or directories (also inside engine
    /// archives, if uncompressed) and report their layout.
    ShaderInfo {
        paths: Vec<PathBuf>,
        /// Print one line per container found.
        #[arg(long)]
        verbose: bool,
        /// Also list the decoded native instructions (implies --verbose).
        #[arg(long)]
        disasm: bool,
    },
    /// Run every shader found (containers, SGD5 files) through the
    /// translator and report what it cannot handle yet.
    Translate {
        paths: Vec<PathBuf>,
        /// Check emitted DXIL with dxil.dll's validator (`CMAC_DXIL`,
        /// else the newest Windows SDK's).
        #[arg(long)]
        validate: bool,
        /// Also create a host D3D12 pipeline for each emitted shader.
        #[arg(long)]
        pipelines: bool,
        /// Print one line per program and outcome.
        #[arg(long)]
        list: bool,
        /// Worker threads (default: every logical core).
        #[arg(long)]
        jobs: Option<std::num::NonZeroUsize>,
        /// Translate as on this host (2026-12-25, the cut plan's X4a): `amd-rdna3` (RX 7000),
        /// `amd-rdna2` (RX 6000) or `amd-rdna4` (RX 9000) tells the translator what an AMD
        /// card's host device tells it in play (64-lane waves, the AMD passes and workarounds,
        /// the portable view heap), with no device made. `nvidia` (2026-12-27, the next plan's
        /// scale-3) tells it what an NVIDIA card's does (32-lane waves, no AMD pass, workaround
        /// or `CMAC_AMD_*` switch), on any PC. Unset: as before.
        #[arg(long, value_enum)]
        host: Option<HostForm>,
        /// With `--host`: write each program as a run makes it, by the names a run's
        /// `CMAC_SHADER_SAVE` gives (`<hash>.<stage>.dxil`, `.replaced.dxil` where a
        /// replacement runs, `.tuned-<knobs>.dxil` for a `CMAC_TUNE_FORCE` entry), into DIR.
        #[arg(long, value_name = "DIR", requires = "host")]
        save: Option<PathBuf>,
        /// Write the start of a pass's load report to FILE (2026-12-27, the next plan's lows-4):
        /// the card's driver and this run's translate wall time; an RGA runner adds a `program`
        /// row per program, and `cmac load-compare` judges a pass's report against the base's.
        #[arg(long, value_name = "FILE")]
        load_report: Option<PathBuf>,
        /// With `--pipelines`: a row to FILE as each host pipeline starts and ends (2026-12-27, the
        /// next plan's scale-5, the driver compile sweep): `start`, then `made` or `refused` with
        /// the milliseconds and the error, flushed at once, so a hang leaves its program as a start
        /// with no end.
        #[arg(long, value_name = "FILE", requires = "pipelines")]
        pipeline_report: Option<PathBuf>,
    },
    /// Judge an overhaul pass's load report against the base's (2026-12-27, the next plan's
    /// lows-4): translate wall time at most 1.1x, the base's top-10 ISA programs' RGA compile
    /// seconds at most 1.1x, any one program over 3x a hard stop, and no judging across drivers.
    /// Exit 0 keep, 1 not kept, 2 hard stop, 3 re-run the base on this driver.
    LoadCompare { base: PathBuf, pass: PathBuf },
    /// Prepare, map and bind a title executable; with --execute, run it.
    Run {
        exe: PathBuf,
        /// What unimplemented imports do when called.
        #[arg(long, value_enum, default_value_t = Unimplemented::Trap)]
        unimplemented: Unimplemented,
        /// Disable host pass-through (everything must be implemented by us).
        #[arg(long)]
        strict: bool,
        /// Actually start the title. Without it, stop after binding.
        #[arg(long)]
        execute: bool,
        /// The console model the title sees (device type, memory). Without
        /// it, the one chosen in the settings menu, else Series X.
        #[arg(long, value_enum)]
        console: Option<Console>,
        /// The title's budget for streamed memory (texture levels and
        /// geometry) in MB, in place of the one it sets for the console it
        /// sees: for a card with less memory than that console. Lower
        /// only; the title drops levels to fit.
        #[arg(long, value_name = "MB", value_parser = parse_budget_mb)]
        stream_budget: Option<u64>,
        /// The budget of the card's memory the layer goes by, in MB, in
        /// place of the system's where it is lower: for a card other
        /// programs share, or to run as a smaller card.
        #[arg(long, value_name = "MB", value_parser = parse_budget_mb)]
        card_budget: Option<u64>,
        /// Arguments for the title, after `--` (it reads the whole command
        /// line; a title that relaunches itself passes some).
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    /// Show the paths the environment gives (`CMAC_GAME_DIR`,
    /// `CMAC_CACHE_DIR`, `CMAC_DATA_DIR`) and check them.
    Config,
    /// Show the settings that work best on this PC (card, memory, processor,
    /// display) beside what is set now, each with its reason. Changes nothing
    /// unless `--apply` is given.
    Recommend {
        /// The title's executable or folder (default: `CMAC_GAME_DIR`).
        exe: Option<PathBuf>,
        /// Write the recommended lines to `settings.ini` and the menu's file.
        #[arg(long)]
        apply: bool,
        /// Print the proposal as one line of JSON and nothing else, for a
        /// launcher to show (2026-12-11: Mudskipper's launcher offers the
        /// recommendation on its PC Checks page and reads it from here, so
        /// it is exactly this table and its guards).
        #[arg(long)]
        json: bool,
        /// What is set now for a key, in place of what the files say
        /// (repeatable, `KEY=VALUE`; 2026-12-11: a launcher that writes some
        /// keys itself at every start, the upscaler's mode, the output size,
        /// frame generation, the console, knows their value better than the
        /// files do).
        #[arg(long = "now", value_name = "KEY=VALUE")]
        now: Vec<String>,
    },
    /// Bundle the latest logs and settings into a ZIP. Review it for personal information before sharing.
    ZipLogs,
    /// The self-tuning shaders' saved choices (`<cache>\tuning`, 2026-12-23): their status (the
    /// launcher reads `--json`), a copy for a tester's report, a reset, and a starting pack.
    Tune {
        #[command(subcommand)]
        action: TuneAction,
    },
    /// Report startup timings from the latest play.log without starting the game.
    StartupReport {
        /// Use a specific log instead of looking in the usual logs folders.
        #[arg(long, value_name = "FILE")]
        log: Option<PathBuf>,
    },
    /// Show or set Windows' GPU timeout (`TdrDelay`, `TdrDdiDelay`) so slow
    /// frames are not reset as a hung GPU. Setting needs Administrator and a
    /// restart of Windows.
    #[cfg(windows)]
    Tdr {
        /// Seconds the GPU may take before Windows resets it (5 to 60). Only
        /// raises: a value already at or above it is kept.
        #[arg(long, value_name = "SECONDS")]
        delay: Option<u32>,
        /// Delete both values, back to Windows' defaults.
        #[arg(long, conflicts_with = "delay")]
        reset: bool,
    },
    /// Inspect or configure NVIDIA's driver profile for cmac: shader heap
    /// (`0x001ABC0F`), isolated DXCache directory (`0x00199FFF`), and shader
    /// disk-cache size cap (`0x00AC8497`).
    #[cfg(windows)]
    NvProfile {
        /// Set the shader heap to 1024 or 2048 MiB (requires Administrator).
        #[arg(long, value_name = "MB")]
        mb: Option<u32>,
        /// Isolate NVIDIA's DXCache (`0x00199FFF`) into `<cache_dir>/nv-dxcache` (requires Administrator).
        #[arg(long, conflicts_with = "dxcache_dir")]
        isolate_dxcache: bool,
        /// Isolate NVIDIA's DXCache (`0x00199FFF`) into a specific local directory (requires Administrator).
        #[arg(long, value_name = "DIR", conflicts_with = "isolate_dxcache")]
        dxcache_dir: Option<PathBuf>,
        /// Set per-profile NVIDIA shader disk-cache cap (`0x00AC8497`): 4096..=1048576 MiB or `unlimited` (requires Administrator).
        #[arg(long, value_name = "MB|unlimited", value_parser = nvprofile::parse_dxcache_mb)]
        dxcache_mb: Option<u32>,
        /// Also apply settings to an existing non-CMAC NVIDIA profile if an executable already belongs to one.
        #[arg(long)]
        allow_existing_profile: bool,
        /// Remove the "CMAC (shader heap)" profile (requires Administrator).
        #[arg(long, conflicts_with_all = ["mb", "isolate_dxcache", "dxcache_dir", "dxcache_mb", "allow_existing_profile", "exes"])]
        remove: bool,
        /// For measuring: Resizable BAR for the game in the driver (`0x000F00BA`), in the
        /// "CMAC (shader heap)" profile only; `default` takes it out again (requires Administrator).
        #[arg(long, value_name = "on|off|default", conflicts_with_all = ["mb", "isolate_dxcache", "dxcache_dir", "dxcache_mb", "allow_existing_profile", "remove"])]
        driver_bar: Option<nvprofile::DriverBar>,
        /// Extra executables to check by name or full path; write options install by basename.
        #[arg(long = "exe", value_name = "EXE")]
        exes: Vec<String>,
    },
}

/// `cmac tune`'s actions (`cmac_gpu::tune`).
#[derive(Subcommand)]
enum TuneAction {
    /// What the saved choices say.
    Status {
        /// One line of JSON (for the launcher).
        #[arg(long)]
        json: bool,
    },
    /// A copy of the saved choices for a tester's report (PCI ids, the driver's version,
    /// hashes and counts: no path, no name).
    Export { file: PathBuf },
    /// Delete the saved choices (run it with the game closed): the next sessions tune again.
    Reset,
    /// The Rust source of a starting pack from testers' files (dev side).
    Pack {
        /// rdna1, rdna2, rdna3 or rdna4.
        #[arg(long)]
        generation: String,
        files: Vec<PathBuf>,
    },
}

fn tune_command(action: TuneAction) -> Result<()> {
    let dir = cmac_core::Config::load()?.cache_dir.join("tuning");
    let text = match action {
        TuneAction::Status { json } => Ok(cmac_gpu::tune::status(&dir, json)),
        TuneAction::Export { file } => cmac_gpu::tune::export(&dir, &file),
        TuneAction::Reset => cmac_gpu::tune::reset(&dir),
        TuneAction::Pack { generation, files } => cmac_gpu::tune::pack_command(&generation, &files),
    }
    .map_err(anyhow::Error::msg)?;
    println!("{text}");
    Ok(())
}

#[derive(Clone, Copy, ValueEnum)]
enum Unimplemented {
    Trap,
    Zero,
}

/// `cmac translate --host` (2026-12-25, the cut plan's X4a).
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum HostForm {
    AmdRdna2,
    AmdRdna3,
    AmdRdna4,
    /// 2026-12-27 (the next plan's scale-3): NVIDIA's form, for a save to compare byte for byte.
    Nvidia,
}

impl HostForm {
    fn offline(self) -> cmac_gpu::offline::OfflineHost {
        use cmac_gpu::offline::{AmdForm, OfflineHost};
        match self {
            HostForm::AmdRdna2 => OfflineHost::Amd(AmdForm::Rdna2),
            HostForm::AmdRdna3 => OfflineHost::Amd(AmdForm::Rdna3),
            HostForm::AmdRdna4 => OfflineHost::Amd(AmdForm::Rdna4),
            HostForm::Nvidia => OfflineHost::Nvidia,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Console {
    SeriesX,
    SeriesS,
}

const MAX_BUDGET_MB: u64 = 1_048_576;
/// The least budget taken: 8 for 8 GB was taken as 8 MB, with which no texture stays on
/// the card. (A saved one below it counts as none: `run::menu_choices`.)
const MIN_BUDGET_MB: u64 = 512;

fn parse_budget_mb(value: &str) -> Result<u64, String> {
    let range = format!("{MIN_BUDGET_MB} to {MAX_BUDGET_MB}");
    let mb = value.parse::<u64>().map_err(|_| format!("a budget is a whole number of MB ({range})"))?;
    match mb {
        MIN_BUDGET_MB..=MAX_BUDGET_MB => Ok(mb),
        1..MIN_BUDGET_MB => {
            Err(format!("a budget is in MB, {MIN_BUDGET_MB} at the least: {mb} GB are {} MB", mb * 1024))
        }
        _ => Err(format!("a budget is a whole number of MB ({range})")),
    }
}

// Freed pages are given back after 200 ms (1000 by default), and a page's memory is
// committed as it is first used (`page_commit_on_demand`, off by default). The numbers
// are the options' places in mimalloc v3's `mi_option_e` (libmimalloc-sys 0.1.49, the
// version locked here; checked against its `mimalloc.h`). A `MIMALLOC_*` variable still
// wins: only the defaults are set. `CMAC_MIMALLOC_TUNE=0` (or `off`) leaves mimalloc's
// own defaults (2026-12-10).
#[cfg(windows)]
fn tune_allocator() {
    const MI_OPTION_PURGE_DELAY: i32 = 15;
    const MI_OPTION_PAGE_COMMIT_ON_DEMAND: i32 = 40;
    unsafe extern "C" {
        fn mi_option_set_default(option: i32, value: std::ffi::c_long);
    }
    if matches!(std::env::var("CMAC_MIMALLOC_TUNE").as_deref().map(str::trim), Ok("0" | "off")) {
        return;
    }
    // SAFETY: mimalloc's own call for setting an option's default, made
    // from the main thread before any other thread exists.
    unsafe {
        mi_option_set_default(MI_OPTION_PURGE_DELAY, 200);
        mi_option_set_default(MI_OPTION_PAGE_COMMIT_ON_DEMAND, 1);
    }
}

fn main() -> Result<()> {
    // CMAC Engine (2026-12-12): the speed pack's switches are set before anything
    // reads a switch (the allocator's tune just below reads one), while this is
    // still the only thread.
    speed_pack::apply();
    // Another port: before the first allocation that matters.
    #[cfg(windows)]
    tune_allocator();
    agility::choose();
    cmac_core::logging::init();
    // 2026-12-17. Identify this process before it creates any window.
    #[cfg(windows)]
    identity::apply();
    // CMAC Engine (2026-12-12): what the speed pack set, now that the log is there.
    speed_pack::report();
    cmac_tracy::thread_name("cmac-main");
    cmac_tracy::wait_for_profiler();
    let cli = Cli::parse();
    cmac_core::i18n::initialize(cli.lang.as_deref());
    match cli.command {
        Command::Inspect {
            file,
            imports,
            exports,
        } => inspect::run(&file, imports, exports),
        Command::Census {
            paths,
            strict,
            missing,
        } => census::run(paths, strict, missing),
        Command::LibExports { lib, list } => inspect::lib_exports(&lib, list),
        Command::ShaderInfo {
            paths,
            verbose,
            disasm,
        } => shader::run(paths, verbose || disasm, disasm),
        Command::Translate {
            paths,
            validate,
            pipelines,
            list,
            jobs,
            host,
            save,
            load_report,
            pipeline_report,
        } => {
            // (lows-4, 2026-12-27: the translate wall time from the command's start, host facts and
            // the replacement folder's reading included, as a load would have them)
            let started = std::time::Instant::now();
            // `CMAC_VIEW_LIMIT=<null slot>`: translate as on a host whose view heap is capped
            // there, with the end of the title's slots that follows from it.
            let view_limit = view_limit_from_env(std::env::var("CMAC_VIEW_LIMIT").ok().as_deref());
            // `--host amd-*` (2026-12-25), `--host nvidia` (2026-12-27): the host's facts first,
            // before anything translates or reads the passes; the view limit is then one of them.
            let amd = match host {
                Some(form) => {
                    // (The learning parts are resolved with the settings' lists, as in play.)
                    cmac_hle::settings::groups::publish();
                    // (2026-12-25: each program `CMAC_AMD_HALF_ALU` takes, one line, as lowered)
                    cmac_shader::emit::set_half_alu_note(translate::half_alu_line);
                    // (2026-12-27, the next plan's nvref-5 and uniform-3: the lowering
                    // diagnostics; a diagnostics build reads `CMAC_DIAG_NO_*` here alone, never
                    // in play, and prints each K6 program's strike tally.)
                    translate::lowering_diag_start();
                    Some(cmac_gpu::offline::translate_as(form.offline(), view_limit))
                }
                None => {
                    if let Some(n) = view_limit {
                        cmac_hle::translate_as_host(n);
                    }
                    None
                }
            };
            // It runs the driver's compiler: a crash there says where.
            if pipelines {
                cmac_loader::report_unhandled_crashes();
            }
            // (2026-12-27 review: the options that change the translate time, for load-compare)
            let flags = load_report::flags_words(host.map(|h| h.offline().words()), save.is_some(), pipelines, validate, list);
            let form = host.zip(amd).map(|(h, facts)| translate::Form { host: h.offline(), facts, save });
            if let Some(path) = &pipeline_report {
                translate::pipeline_report(path)?;
            }
            let made = translate::run(paths, validate, pipelines, list, jobs.map(std::num::NonZeroUsize::get), form)?;
            load_report::after_translate(started.elapsed(), made.containers, made.workers, &flags, load_report.as_deref())
        }
        Command::LoadCompare { base, pass } => {
            let code = load_report::compare_files(&base, &pass)?;
            std::process::exit(code);
        }
        Command::Run {
            exe,
            unimplemented,
            strict,
            execute,
            console,
            stream_budget,
            card_budget,
            title_args,
        } => {
            // The log's first lines: which cmac this is and what it runs on
            // (cmac's run header, merged 2026-12-09).
            header::print(&run_options(unimplemented, strict, execute, console, stream_budget, card_budget, title_args.len()));
            // The AMD speed plan's sc-gpu-01 (2026-12-26): per-monitor DPI awareness, before any
            // window is made; only with CMAC_AMD_DPI_AWARE on an AMD card, else nothing is called.
            if execute {
                cmac_gpu::amd_speed::mips::dpi::apply();
            }
            // The real executable path, for the NVIDIA heap query below (cmac
            // queries the profile by path since #4313, merged 2026-12-09).
            #[cfg(windows)]
            let own = nvprofile::own_path();
            #[cfg(windows)]
            let read = nvprofile::startup_heap(own);
            #[cfg(not(windows))]
            let read: Option<(Option<u32>, bool)> = None;
            cmac_hle::settings::shader_heap_is(read.map(|(mb, _)| mb));
            // The start options chosen in the settings menu, where the
            // environment and the command line leave them.
            let (stream_budget, card_budget) = run::menu_choices(&exe, stream_budget, card_budget);
            // A play run or a preload pass: S1.3c's guard (2026-12-06).
            #[cfg(windows)]
            if execute {
                run_guard::begin(run_guard::Role::of_this_run())?;
            }
            if execute {
                // Before anything that can pull a mod in (see `host_name::apply`).
                // Applied here, after the NVIDIA queries, as before: upstream's
                // earlier place for it (bf53ca5) is not ported (Round 5 R5-3,
                // 2026-12-07; still not on 2026-12-09, when cmac's main moved
                // it before the queries again). Upstream's heap check, now
                // only for the profile this cmac.exe reads (#4313), is.
                let host = host_name::apply();
                advisor::check(read.and_then(|(mb, same_profile)| same_profile.then_some(mb)));
                // 2026-12-17. Recipe discovery must not start native mods,
                // loaders or overlays when the user has only asked to prepare.
                if std::env::var("CMAC_PRELOAD").as_deref() != Ok("1") {
                    mods::load_all(host);
                }
            }
            run::run(
                &exe,
                unimplemented,
                strict,
                execute,
                console,
                stream_budget,
                card_budget,
                &title_args,
            )
        }
        Command::Recommend { exe, apply, json, now } => {
            #[cfg(windows)]
            // The effective profile of this cmac.exe by its full path, as at start (#4313).
            let heap = nvprofile::startup_heap(nvprofile::own_path()).map(|(mb, _)| mb);
            #[cfg(not(windows))]
            let heap = None;
            // `--json` and `--now` (2026-12-11, for Mudskipper's launcher).
            let now = recommend::parse_now(&now)?;
            recommend::run(exe.as_deref(), apply, heap, json, &now)
        }
        Command::Config => show_config(),
        Command::ZipLogs => ziplogs::run(),
        Command::Tune { action } => tune_command(action),
        Command::StartupReport { log } => startup_report::run(log),
        #[cfg(windows)]
        Command::Tdr { delay, reset } => tdr_cmd::command(delay, reset),
        #[cfg(windows)]
        Command::NvProfile {
            mb,
            isolate_dxcache,
            dxcache_dir,
            dxcache_mb,
            allow_existing_profile,
            remove,
            driver_bar,
            exes,
        } => {
            if remove {
                nvprofile::remove()
            } else if let Some(want) = driver_bar {
                nvprofile::driver_bar(want, &nvprofile::exe_names(Some(&nvprofile::own_name()), &exes))
            } else if mb.is_some()
                || isolate_dxcache
                || dxcache_dir.is_some()
                || dxcache_mb.is_some()
                || allow_existing_profile
            {
                let dxcache_dir = if isolate_dxcache {
                    Some(nvprofile::prepare_dxcache_dir(
                        &nvprofile::default_dxcache_dir()?,
                    )?)
                } else if let Some(dir) = dxcache_dir {
                    Some(nvprofile::prepare_dxcache_dir(&dir)?)
                } else {
                    None
                };
                let opts = nvprofile::InstallOptions {
                    heap_mb: mb,
                    dxcache_dir,
                    dxcache_mb,
                    allow_existing_profile,
                };
                let names = nvprofile::exe_names(Some(&nvprofile::own_name()), &exes);
                nvprofile::install(&opts, &names)
            } else {
                nvprofile::status(&exes)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{describe_game_dir, parse_budget_mb, title_profile_paths, Cli};
    use clap::Parser;

    #[test]
    fn budget_parser_accepts_positive_values_without_shift_overflow() {
        assert_eq!(parse_budget_mb("512").unwrap(), 512);
        // Gigabytes typed for megabytes are told as such (2026-12-22).
        assert!(parse_budget_mb("8").unwrap_err().contains("8192 MB"));
        assert!(parse_budget_mb("511").is_err());
        assert_eq!(parse_budget_mb("1048576").unwrap(), 1_048_576);
        assert!(parse_budget_mb("0").is_err());
        assert!(parse_budget_mb("1048577").is_err());
        assert!(parse_budget_mb("18446744073709551615").is_err());
    }

    #[test]
    fn run_budgets_reject_zero_and_values_above_one_tib() {
        for option in ["--stream-budget", "--card-budget"] {
            for value in ["0", "8", "1048577"] {
                let parsed = Cli::try_parse_from(["cmac", "run", "game.exe", option, value]);
                assert!(parsed.is_err(), "{option} {value} should be rejected");
            }
        }
        assert!(Cli::try_parse_from([
            "cmac",
            "run",
            "game.exe",
            "--stream-budget",
            "1048576",
            "--card-budget",
            "512"
        ])
        .is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn nv_profile_remove_rejects_install_and_executable_arguments() {
        for extra in [
            vec!["--mb", "1024"],
            vec!["--isolate-dxcache"],
            vec!["--dxcache-dir", r"C:\cache\nv"],
            vec!["--dxcache-mb", "unlimited"],
            vec!["--allow-existing-profile"],
            vec!["--exe", "other.exe"],
        ] {
            let mut argv = vec!["cmac", "nv-profile", "--remove"];
            argv.extend(extra);
            let parsed = Cli::try_parse_from(argv);
            assert_eq!(
                parsed.err().unwrap().kind(),
                clap::error::ErrorKind::ArgumentConflict
            );
        }
        assert!(Cli::try_parse_from(["cmac", "nv-profile", "--remove"]).is_ok());
        assert!(
            Cli::try_parse_from(["cmac", "nv-profile", "--mb", "1024", "--exe", "other.exe"])
                .is_ok()
        );
    }

    #[cfg(windows)]
    #[test]
    fn nv_profile_driver_bar_takes_three_words_and_stands_alone() {
        for word in ["on", "off", "default"] {
            assert!(Cli::try_parse_from(["cmac", "nv-profile", "--driver-bar", word]).is_ok(), "{word}");
        }
        assert!(Cli::try_parse_from(["cmac", "nv-profile", "--driver-bar", "auto"]).is_err());
        for extra in [vec!["--remove"], vec!["--mb", "2048"]] {
            let mut argv = vec!["cmac", "nv-profile", "--driver-bar", "on"];
            argv.extend(extra);
            assert!(Cli::try_parse_from(argv).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn nv_profile_dxcache_flags_validate_combinations_and_caps() {
        let conflict = Cli::try_parse_from([
            "cmac",
            "nv-profile",
            "--isolate-dxcache",
            "--dxcache-dir",
            r"C:\cache\nv",
        ]);
        assert_eq!(
            conflict.err().unwrap().kind(),
            clap::error::ErrorKind::ArgumentConflict
        );

        for bad_cap in ["0", "1024", "4095", "1048577"] {
            let parsed = Cli::try_parse_from(["cmac", "nv-profile", "--dxcache-mb", bad_cap]);
            assert_eq!(
                parsed.err().unwrap().kind(),
                clap::error::ErrorKind::ValueValidation,
                "cap {bad_cap} should be rejected"
            );
        }

        for ok_argv in [
            vec!["cmac", "nv-profile", "--isolate-dxcache"],
            vec!["cmac", "nv-profile", "--dxcache-dir", r"C:\cache\nv"],
            vec!["cmac", "nv-profile", "--dxcache-mb", "unlimited"],
            vec!["cmac", "nv-profile", "--dxcache-mb", "16384"],
            vec![
                "cmac",
                "nv-profile",
                "--mb",
                "2048",
                "--isolate-dxcache",
                "--dxcache-mb",
                "unlimited",
            ],
            vec![
                "cmac",
                "nv-profile",
                "--isolate-dxcache",
                "--allow-existing-profile",
            ],
            vec![
                "cmac",
                "nv-profile",
                "--mb",
                "2048",
                "--allow-existing-profile",
            ],
        ] {
            assert!(Cli::try_parse_from(ok_argv.clone()).is_ok(), "{ok_argv:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn nv_profile_allow_existing_profile_flag_defaults_false_and_parses_opt_in() {
        let default_cli = Cli::try_parse_from(["cmac", "nv-profile", "--isolate-dxcache"]).unwrap();
        match default_cli.command {
            super::Command::NvProfile {
                isolate_dxcache,
                allow_existing_profile,
                ..
            } => {
                assert!(isolate_dxcache);
                assert!(!allow_existing_profile);
            }
            _ => panic!("expected NvProfile command"),
        }

        let opted_in = Cli::try_parse_from([
            "cmac",
            "nv-profile",
            "--mb",
            "2048",
            "--isolate-dxcache",
            "--allow-existing-profile",
        ])
        .unwrap();
        match opted_in.command {
            super::Command::NvProfile {
                mb,
                isolate_dxcache,
                allow_existing_profile,
                ..
            } => {
                assert_eq!(mb, Some(2048));
                assert!(isolate_dxcache);
                assert!(allow_existing_profile);
            }
            _ => panic!("expected NvProfile command"),
        }

        let conflict = Cli::try_parse_from([
            "cmac",
            "nv-profile",
            "--remove",
            "--allow-existing-profile",
        ]);
        assert_eq!(
            conflict.err().unwrap().kind(),
            clap::error::ErrorKind::ArgumentConflict
        );
    }

    #[test]
    fn config_distinguishes_a_game_file_from_its_directory() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(describe_game_dir(Some(dir)), dir.display().to_string());
        assert!(describe_game_dir(Some(&dir.join("Cargo.toml"))).contains("expected a directory"));
    }

    #[test]
    fn config_resolves_title_specific_save_and_storage_paths() {
        let data_dir = std::path::PathBuf::from("data");
        let manifest = "<Game><TitleId>7952987A</TitleId></Game>";
        let (title_id, profile, saves, storage) =
            title_profile_paths(&data_dir, manifest).expect("manifest has a title id");
        assert_eq!(title_id, 0x7952_987A);
        assert_eq!(profile, data_dir.join("7952987A"));
        assert_eq!(saves, profile.join("saves"));
        assert_eq!(storage, profile.join("storage"));
    }

    #[test]
    fn config_does_not_guess_save_paths_without_a_title_id() {
        assert!(title_profile_paths(std::path::Path::new("data"), "<Game/>").is_none());
    }
}

/// `cmac run`'s options in words, for the log's `launch` line: the ones
/// given, without the title's path or its arguments' text.
fn run_options(
    unimplemented: Unimplemented,
    strict: bool,
    execute: bool,
    console: Option<Console>,
    stream_budget: Option<u64>,
    card_budget: Option<u64>,
    title_args: usize,
) -> String {
    let mut options = Vec::new();
    match console {
        Some(Console::SeriesX) => options.push("--console series-x".to_owned()),
        Some(Console::SeriesS) => options.push("--console series-s".to_owned()),
        None => options.push("no --console (the settings menu's choice, else Series X)".to_owned()),
    }
    if execute {
        options.push("--execute".to_owned());
    }
    if strict {
        options.push("--strict".to_owned());
    }
    if matches!(unimplemented, Unimplemented::Zero) {
        options.push("--unimplemented zero".to_owned());
    }
    if let Some(mb) = stream_budget {
        options.push(format!("--stream-budget {mb}"));
    }
    if let Some(mb) = card_budget {
        options.push(format!("--card-budget {mb}"));
    }
    if title_args > 0 {
        options.push(format!("{title_args} arguments for the title"));
    }
    options.join(" ")
}

#[cfg(test)]
#[test]
fn run_options_are_said_without_the_titles_path() {
    assert_eq!(
        run_options(Unimplemented::Trap, false, true, Some(Console::SeriesS), None, Some(6144), 0),
        "--console series-s --execute --card-budget 6144"
    );
    assert_eq!(
        run_options(Unimplemented::Zero, true, false, None, Some(2500), None, 2),
        "no --console (the settings menu's choice, else Series X) --strict --unimplemented zero --stream-budget 2500 2 arguments for the title"
    );
}

fn describe_game_dir(path: Option<&std::path::Path>) -> String {
    match path {
        Some(p) if p.is_dir() => p.display().to_string(),
        Some(p) if p.is_file() => format!("{}  (expected a directory, got a file)", p.display()),
        Some(p) => format!("{}  (does not exist)", p.display()),
        None => "(not set)".to_owned(),
    }
}

fn title_profile_paths(
    data_dir: &Path,
    manifest: &str,
) -> Option<(u32, PathBuf, PathBuf, PathBuf)> {
    let title_id = cmac_hle::runtime::Title::from_manifest(manifest).id;
    (title_id != 0).then(|| {
        let profile = data_dir.join(format!("{title_id:08X}"));
        (
            title_id,
            profile.clone(),
            profile.join("saves"),
            profile.join("storage"),
        )
    })
}

fn show_config() -> Result<()> {
    let cfg = cmac_core::Config::load()?;
    let game = describe_game_dir(cfg.game_dir.as_deref());
    let tag = cmac_core::i18n::language();
    let lang_name = cmac_core::i18n::language_name(tag).unwrap_or(tag);
    println!("language    : {tag} ({lang_name})");
    println!("game_dir    : {game}");
    println!("cache_dir   : {}", cfg.cache_dir.display());
    println!("data_dir    : {}", cfg.data_dir.display());
    let title_paths = cfg
        .game_dir
        .as_deref()
        .and_then(cmac_hle::runtime::manifest)
        .and_then(|manifest| title_profile_paths(&cfg.data_dir, &manifest));
    if let Some((title_id, profile, saves, storage)) = title_paths {
        println!("title_id    : {title_id:08X}");
        println!("profile_dir : {}", profile.display());
        println!("saves_dir   : {}", saves.display());
        println!("storage_dir : {}", storage.display());
    } else {
        println!(
            "save_paths  : (unresolved; CMAC_GAME_DIR must contain MicrosoftGame.config with Game/TitleId)"
        );
    }
    // The pipeline folder as `cmac run` picks it (`run::pipelines_dir`),
    // shown without making it. Its settings file is the title's, named by
    // the game folder's manifest.
    let settings = cfg.game_dir.as_deref().and_then(|game| {
        let manifest = cmac_hle::runtime::manifest(game)?;
        let title = cmac_hle::runtime::Title::from_manifest(&manifest);
        Some(cfg.data_dir.join(format!("{:08X}", title.id)).join("settings.ini"))
    });
    let setting = settings.as_deref().and_then(|s| cmac_hle::settings::layer_value(s, "pipeline_cache_dir"));
    let env = std::env::var_os("CMAC_PIPELINE_CACHE_DIR");
    let (pipelines, from) = pipelines_shown(&cfg.cache_dir, env.as_deref(), setting.as_deref(), settings.as_deref());
    println!("pipelines   : {}  ({from})", pipelines.display());
    for p in cfg.game_dir.iter().chain([&cfg.cache_dir, &cfg.data_dir, &pipelines]) {
        if let Err(e) = cmac_core::ensure_outside_repo(p) {
            println!("POLICY VIOLATION: {e}");
        }
    }
    Ok(())
}

/// The pipeline folder `cmac run` uses and what chose it
/// (`cmac_core::config::pipelines_override`: the environment's, then the
/// title's settings file `settings`, else the cache's `pipelines`). A
/// folder `cmac run` cannot make or finds inside the source tree is said
/// there, and the cache's is used.
fn pipelines_shown(
    cache_dir: &std::path::Path,
    env: Option<&std::ffi::OsStr>,
    setting: Option<&str>,
    settings: Option<&std::path::Path>,
) -> (std::path::PathBuf, String) {
    use cmac_core::config::{PipelinesFrom, pipelines_override};
    match pipelines_override(env, setting) {
        Some((dir, PipelinesFrom::Env)) => (dir, "from CMAC_PIPELINE_CACHE_DIR".to_owned()),
        Some((dir, PipelinesFrom::Settings)) => (
            dir,
            format!("from pipeline_cache_dir in {}", settings.map_or("settings.ini".into(), |s| s.display().to_string())),
        ),
        None => (cache_dir.join("pipelines"), "the cache's pipelines folder, the default".to_owned()),
    }
}

#[cfg(test)]
#[test]
fn config_shows_the_pipeline_folder_run_uses() {
    use std::ffi::OsStr;
    use std::path::Path;
    let cache = Path::new(r"D:\cache");
    let ini = Path::new(r"D:\data\7952987A\settings.ini");
    let (dir, from) = pipelines_shown(cache, Some(OsStr::new(r"E:\pc")), Some(r"F:\pc"), Some(ini));
    assert_eq!((dir.as_path(), from.as_str()), (Path::new(r"E:\pc"), "from CMAC_PIPELINE_CACHE_DIR"));
    let (dir, from) = pipelines_shown(cache, Some(OsStr::new("")), Some(r"F:\pc"), Some(ini));
    assert_eq!(dir, Path::new(r"F:\pc"));
    assert_eq!(from, r"from pipeline_cache_dir in D:\data\7952987A\settings.ini");
    let (dir, from) = pipelines_shown(cache, None, None, Some(ini));
    assert_eq!((dir, from.as_str()), (cache.join("pipelines"), "the cache's pipelines folder, the default"));
}

/// 2026-12-28 (to-do item 10): `cmac tune pack --generation rdna3 <tuning.bin>` is taken as
/// written in the learning plan (the pack itself: `cmac_gpu::tune::pack_command`'s test).
#[cfg(test)]
#[test]
fn tune_pack_takes_a_generation_and_files() {
    let parsed = Cli::try_parse_from(["cmac", "tune", "pack", "--generation", "rdna3", "a\\tuning.bin", "b\\tuning.bin"]).expect("parsed");
    match parsed.command {
        Command::Tune { action: TuneAction::Pack { generation, files } } => {
            assert_eq!((generation.as_str(), files.len()), ("rdna3", 2));
        }
        _ => panic!("not tune pack"),
    }
    assert!(Cli::try_parse_from(["cmac", "tune", "pack", "a\\tuning.bin"]).is_err(), "the generation is required");
}

#[cfg(test)]
#[test]
fn translate_requires_a_positive_worker_count() {
    let zero = Cli::try_parse_from(["cmac", "translate", "--jobs", "0"]);
    assert_eq!(zero.err().unwrap().kind(), clap::error::ErrorKind::ValueValidation);
    assert!(Cli::try_parse_from(["cmac", "translate", "--jobs", "1"]).is_ok());
    assert!(Cli::try_parse_from(["cmac", "translate"]).is_ok());
}

/// `--host` takes the three AMD forms (2026-12-25), and `--save` needs it.
#[cfg(test)]
#[test]
fn translate_takes_an_amd_host_form() {
    let form = |args: &[&str]| match Cli::try_parse_from(args).map(|c| c.command) {
        Ok(Command::Translate { host, save, .. }) => Ok((host, save)),
        Ok(_) => panic!("not translate"),
        Err(e) => Err(e.kind()),
    };
    assert_eq!(form(&["cmac", "translate"]), Ok((None, None)));
    assert_eq!(form(&["cmac", "translate", "--host", "amd-rdna3"]), Ok((Some(HostForm::AmdRdna3), None)));
    assert_eq!(form(&["cmac", "translate", "--host", "amd-rdna2"]).unwrap().0, Some(HostForm::AmdRdna2));
    assert_eq!(form(&["cmac", "translate", "--host", "amd-rdna4"]).unwrap().0, Some(HostForm::AmdRdna4));
    // (2026-12-27, the next plan's scale-3: NVIDIA's form too, with `--save`; it was refused)
    assert_eq!(form(&["cmac", "translate", "--host", "nvidia"]), Ok((Some(HostForm::Nvidia), None)));
    assert_eq!(
        form(&["cmac", "translate", "--host", "nvidia", "--save", "out"]),
        Ok((Some(HostForm::Nvidia), Some(PathBuf::from("out"))))
    );
    assert_eq!(form(&["cmac", "translate", "--host", "generic"]), Err(clap::error::ErrorKind::InvalidValue));
    assert_eq!(
        form(&["cmac", "translate", "--host", "amd-rdna3", "--save", "out"]),
        Ok((Some(HostForm::AmdRdna3), Some(PathBuf::from("out"))))
    );
    assert_eq!(form(&["cmac", "translate", "--save", "out"]), Err(clap::error::ErrorKind::MissingRequiredArgument));
    use cmac_gpu::offline::{AmdForm, OfflineHost};
    assert_eq!(HostForm::AmdRdna3.offline(), OfflineHost::Amd(AmdForm::Rdna3));
    assert_eq!(HostForm::AmdRdna2.offline(), OfflineHost::Amd(AmdForm::Rdna2));
    assert_eq!(HostForm::AmdRdna4.offline(), OfflineHost::Amd(AmdForm::Rdna4));
    assert_eq!(HostForm::Nvidia.offline(), OfflineHost::Nvidia);
}

/// `--load-report FILE` (2026-12-27, lows-4) and `cmac load-compare BASE PASS`.
#[cfg(test)]
#[test]
fn translate_takes_a_load_report_and_load_compare_takes_two() {
    match Cli::try_parse_from(["cmac", "translate", "--load-report", "r.tsv"]).map(|c| c.command) {
        Ok(Command::Translate { load_report, host, .. }) => assert_eq!((load_report, host), (Some(PathBuf::from("r.tsv")), None)),
        _ => panic!("not translate"),
    }
    match Cli::try_parse_from(["cmac", "load-compare", "a.tsv", "b.tsv"]).map(|c| c.command) {
        Ok(Command::LoadCompare { base, pass }) => assert_eq!((base, pass), (PathBuf::from("a.tsv"), PathBuf::from("b.tsv"))),
        _ => panic!("not load-compare"),
    }
    assert!(Cli::try_parse_from(["cmac", "load-compare", "a.tsv"]).is_err());
    // (2026-12-27, scale-5: `--pipeline-report` needs `--pipelines`.)
    match Cli::try_parse_from(["cmac", "translate", "--pipelines", "--pipeline-report", "p.tsv"]).map(|c| c.command) {
        Ok(Command::Translate { pipeline_report, pipelines, .. }) => assert_eq!((pipeline_report, pipelines), (Some(PathBuf::from("p.tsv")), true)),
        _ => panic!("not translate"),
    }
    assert_eq!(
        Cli::try_parse_from(["cmac", "translate", "--pipeline-report", "p.tsv"]).err().map(|e| e.kind()),
        Some(clap::error::ErrorKind::MissingRequiredArgument)
    );
}

/// Paths given on the command line, or the game directory (`CMAC_GAME_DIR`).
pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    use anyhow::Context;

    let paths = if paths.is_empty() {
        vec![cmac_core::Config::load()?.game_dir.context("no paths given and CMAC_GAME_DIR is not set")?]
    } else {
        paths
    };
    for root in &paths {
        std::fs::metadata(root).with_context(|| format!("opening scan root {}", root.display()))?;
    }
    Ok(paths)
}

#[cfg(test)]
#[test]
fn scans_report_a_missing_root_even_when_another_exists() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let missing = file.join("missing");
    assert!(default_paths(vec![file.clone()]).is_ok());
    let err = default_paths(vec![file, missing.clone()]).unwrap_err();
    assert!(err.to_string().contains(&*missing.to_string_lossy()));
}

/// Parses the diagnostic null-slot override. Trim shell-added whitespace, as other CMAC switches do.
fn view_limit_from_env(value: Option<&str>) -> Option<u32> {
    value.and_then(|value| value.trim().parse().ok())
}

#[cfg(test)]
mod view_limit_tests {
    use super::view_limit_from_env;

    #[test]
    fn view_limit_accepts_shell_whitespace() {
        assert_eq!(view_limit_from_env(Some(" 1024 ")), Some(1024));
        assert_eq!(view_limit_from_env(Some("1024 ")), Some(1024));
        assert_eq!(view_limit_from_env(Some("\t1024\n")), Some(1024));
    }

    #[test]
    fn view_limit_ignores_missing_or_invalid_values() {
        for value in [None, Some(""), Some("   "), Some("abc"), Some("4294967296")] {
            assert_eq!(view_limit_from_env(value), None, "{value:?}");
        }
    }
}

// 2026-12-17. Same application identity on either renderer.
#[cfg(windows)]
#[path = "../../../../../apps/mudskipper/src/identity.rs"]
mod identity;
