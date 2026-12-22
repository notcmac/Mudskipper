//! `mudskipper`: the command-line front end.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

// A Windows program, not a console one, since 2026-12-12 (the user: "make it so
// when you click the launcher that stupid cmd prompt isnt visable even for a
// split second ... needs to be background task possibly"). A console program
// gets its console window from Windows before any of our code runs, so the
// launcher's `FreeConsole` could only close it after it had flashed up. As a
// Windows program nothing is opened. The commands (`play`, `warm`, `translate`
// ...) still print where they did: the launcher hands its children a file or a
// pipe for their output as before, and one started by hand in a terminal
// attaches to that terminal (`attach_terminal`). The tests' own builds stay
// console programs.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod agility;
mod census;
#[cfg(windows)]
mod firstperson;
#[cfg(windows)]
mod heap_events;
#[cfg(windows)]
mod hooks;
mod inspect;
#[cfg(windows)]
mod launcher;
// The PC FSR profile changed while the title runs (MUD_LIVE_UPSCALER).
#[cfg(windows)]
mod live_upscaler;
// Outside mods (`.dll`, `.asi`) from the mods folders as a play run starts,
// as the CMAC Engine loads them (2026-12-12; MUD_NO_MODS=1: none).
mod mods;
// NVIDIA Reflex's places in the title (MUD_REFLEX; U8, ported from cmac
// 2026-12-07).
#[cfg(windows)]
mod reflex_hooks;
// PlayStation button pictures and adaptive triggers (ported from cmac).
#[cfg(windows)]
mod pager;
#[cfg(windows)]
mod pager_mips;
#[cfg(windows)]
mod playstation;
// The rain fog's height range read with its view (MUD_RAIN_FOG_FIX).
#[cfg(windows)]
mod rainrange;
#[cfg(all(windows, feature = "diagnostics"))]
mod replay;
// The black box's run report (2026-12-18, `mudskipper report`; 2026-12-22 for the
// CMAC Engine's sessions too, same folder and format).
mod report;
mod package_scan;
mod run;
/// No warm or compile process beside a play run (the master plan's S1.3c,
/// 2026-12-06; it only logs a clash unless `MUD_RUN_GUARD=1`).
#[cfg(windows)]
mod run_guard;
mod shader;
/// The sanitised support report and the Observe markers (the master plan's
/// S3.7, 2026-12-06; `zip-logs` puts the report in its zip).
mod support;
/// The start-up advisor: memory below its rated speed (the master plan's G3,
/// cmac's advisor's twin, 2026-12-06; `MUD_NO_ADVISOR=1` silences it).
mod advisor;
#[cfg(windows)]
mod subrender;
// Root views' sizes from the engine's setters (MUD_ROOT_SIZES).
#[cfg(windows)]
mod rootsize;
// Texture detail by distance on cards of 12 GB or less (MUD_TEXTURE_DISTANCE).
#[cfg(windows)]
mod texdistance;
// Whole-table fills and the global tables' lock (MUD_TABLE_FILL).
#[cfg(windows)]
mod tablefill;
mod translate;
#[cfg(windows)]
mod warm;
// The write-combined heap committed as it is used (MUD_WC_DEMAND).
#[cfg(windows)]
mod wcdemand;
mod ziplogs;

use std::num::NonZeroUsize;
use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "mudskipper",
    version,
    about = "Run an Xbox Series title natively on Windows"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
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
    /// show which ones our runtime covers. Defaults to the configured
    /// game and test-title directories.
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
        /// Print one line per container found and show why paths were skipped.
        #[arg(short, long)]
        verbose: bool,
        /// Also list the decoded native instructions (implies --verbose).
        #[arg(long)]
        disasm: bool,
        /// Count every opcode use by signature (encoding form, operand
        /// kinds, modifiers: `mudskipper_shader::gfx10::signature`) into this
        /// file, tab-separated: uses, programs, an example program
        /// (hash and stage), signature; most used first.
        #[arg(long)]
        ops: Option<PathBuf>,
    },
    /// Run every shader found (containers, SGD5 files) through the
    /// translator and report what it cannot handle yet.
    ///
    /// MUD_HOST_WAVE overrides the host wave width, including with --warm.
    /// MUD_HOST_MAX_WAVE is a compatibility alias. When both values are
    /// valid, MUD_HOST_WAVE takes precedence. Zero means unknown width.
    /// For ordinary translation, MUD_HOST_RDNA=1 selects RDNA float settings.
    Translate {
        paths: Vec<PathBuf>,
        /// Check emitted DXIL with dxil.dll's validator (`MUD_DXIL`,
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
        #[arg(long, value_parser = parse_jobs)]
        jobs: Option<usize>,
        /// Warm the run's shader cache: a file of shader hashes (the 16
        /// hex digits a run's log names a shader by, anywhere in a line);
        /// the containers with those hashes are translated into the
        /// cache and nothing else is done. Set `MUD_HOST_WAVE` and
        /// `MUD_VIEW_LIMIT` to what the run's log says of the host.
        #[arg(long)]
        warm: Option<PathBuf>,
    },
    /// Translate every shader found (as `translate` finds them) into the
    /// shader cache, so that no run has to: a few minutes, once per version
    /// of the translator. Translations an earlier build of the same version
    /// cached are made again, and those that came out different counted.
    /// In diagnostics builds, MUD_LOG=debug shows skipped paths.
    Shaders {
        paths: Vec<PathBuf>,
        /// Worker threads (default: every logical core).
        #[arg(long, value_parser = parse_jobs)]
        jobs: Option<usize>,
        /// Also write every shader that does not translate to this file,
        /// one line each: hash, where it was found, why.
        #[arg(long)]
        list: Option<PathBuf>,
        /// Emit machine-readable `PROGRESS` lines for the launcher UI.
        #[arg(long, hide = true)]
        progress: bool,
        /// (Then `warm --used` in this process, as the launcher's next job
        /// would: `MUD_WARM_FOLD`.)
        #[arg(long, hide = true)]
        then_warm_used: bool,
    },
    /// Make the host pipelines of every pipeline the title ever created
    /// (runs with `MUD_PIPELINE_BOOK=1` write them down), so that the
    /// driver's cache on disk has them before a run needs one: once per change
    /// of the translator or the driver. Goes on where it was stopped.
    ///
    /// Pipelines that crash or hang the compiler are listed in `warm-bad.txt`
    /// with the current fingerprint and retried automatically after a driver
    /// or translator change. Set `MUD_WARM_BAD=0` to ignore `warm-bad.txt`
    /// for this invocation.
    #[cfg(windows)]
    Warm {
        /// Pipelines made at once (default: two thirds of the logical cores),
        /// on threads of at most 8 processes: AMD's driver keeps what only 10
        /// processes of one executable compile at a time where the runs read
        /// it (`MUD_WARM_PROCESSES` sets the processes).
        #[arg(long, value_parser = parse_jobs)]
        jobs: Option<usize>,
        /// At most this many pipelines.
        #[arg(long)]
        limit: Option<usize>,
        /// Retry pipelines already made or listed in `warm-bad.txt` too.
        #[arg(long)]
        again: bool,
        /// Only the pipelines earlier runs drew with.
        #[arg(long)]
        used: bool,
        /// (What the processes it starts are given.)
        #[arg(long, hide = true)]
        these: Option<String>,
        /// (Threads such a process makes them on.)
        #[arg(long, hide = true, default_value_t = 1)]
        threads: usize,
        /// Report shader & pipeline cache freshness and exit.
        #[arg(long, hide = true)]
        check: bool,
        /// Emit machine-readable `PROGRESS` lines for the launcher UI.
        #[arg(long, hide = true)]
        progress: bool,
    },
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
        /// The console model the title sees (device type, memory).
        #[arg(long, value_enum, default_value_t = Console::SeriesX)]
        console: Console,
        /// Arguments for the title, after `--` (it reads the whole command
        /// line; a title that relaunches itself passes some).
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    /// Run a captured frame's GPU work again (diagnostics builds; see
    /// docs/replay.md).
    #[cfg(all(windows, feature = "diagnostics"))]
    Replay(replay::Replay),
    /// Inflate every entry stream of one of the title's package archives (names
    /// are not known: streams are listed by offset) into a folder of yours.
    PackageScan {
        archive: PathBuf,
        /// Folder for index.txt, labels.tsv and the streams written.
        #[arg(long)]
        out: PathBuf,
        /// Write the streams holding this text, or this `0x`-prefixed
        /// little-endian u32 (a label or name hash); repeatable.
        #[arg(long)]
        find: Vec<String>,
        /// Write every stream.
        #[arg(long)]
        all: bool,
        /// List the labels of every text database found (hash, string).
        #[arg(long)]
        labels: bool,
    },
    /// Show the resolved configuration and check it.
    Config,
    /// What the launcher makes of this PC, in plain words: the graphics card
    /// and which engine plays on it, the game it would play, the NVIDIA
    /// engine's files, and anything in the saved choices that will not work
    /// here, with its fix. For a friend's PC: `mudskipper.exe doctor`.
    #[cfg(windows)]
    Doctor {
        /// Look for the game and cmac's files as if this program were in
        /// this folder (default: its own).
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// List the files packed in this program (cmac, dlss, fsr, rt: the
    /// NVIDIA engine, DLSS, FidelityFX, the AMD ray tracing shaders), one
    /// line each (2026-12-14).
    #[cfg(windows)]
    Packs {
        /// Fail where one of these packs holds nothing (comma-separated or
        /// repeated), as the release checks do with `rt`.
        #[arg(long)]
        require: Vec<String>,
    },
    /// Put the newest logs, recordings and settings in one zip for a bug
    /// report, with the Windows user and computer names taken out.
    ZipLogs,
    /// Mark what is on screen now, while the game runs, for the support
    /// report in the logs' zip (2026-12-06, the master plan's S3.7):
    /// scene_visible, scene_blank, face_corrupt, face_clear,
    /// geometry_stretched, texture_corrupt, reflection_cloudy,
    /// reflection_clear, dialogue_animation_visible, hitch, flicker,
    /// colour_banding or water_wrong.
    Observe {
        what: String,
    },
    /// The black box's run report (2026-12-18): one self-contained HTML page
    /// of a session (verdicts, frame time, hitches by cause, memory, texture
    /// problems, marks), `--md`/`--json` too, or `--compare A B`; an old run
    /// log with `--import <play.log>`.
    Report(report::Args),
}

impl Command {
    /// Whether the command translates shaders or makes the host device:
    /// those run with the settings of the card's maker.
    #[cfg(windows)]
    fn uses_the_card(&self) -> bool {
        match self {
            Command::Translate { .. } | Command::Shaders { .. } | Command::Warm { .. } | Command::Run { .. } => true,
            #[cfg(feature = "diagnostics")]
            Command::Replay(_) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Unimplemented {
    Trap,
    Zero,
}

#[derive(Clone, Copy, ValueEnum)]
enum Console {
    SeriesX,
    SeriesS,
}

fn parse_jobs(value: &str) -> Result<usize, &'static str> {
    value
        .parse::<NonZeroUsize>()
        .map(NonZeroUsize::get)
        .map_err(|_| "expected a worker count of 1 or more")
}

/// A command started by hand from a terminal prints to that terminal
/// (2026-12-12, with the Windows program above): where neither our output
/// nor our errors were given a place (a terminal starts a Windows program
/// with none; the launcher and a redirect give one), the terminal's console is
/// attached and its screen made our output and errors. (The terminal does not
/// wait for a Windows program: its prompt comes back as the command starts.)
/// Then Windows' busy cursor for a starting program is ended at once
/// ([`PeekMessageW`] on an empty queue counts as the program being ready): a
/// command has no window to show, so the launcher's children (the game run,
/// the shader jobs) would otherwise keep the busy cursor up for five seconds.
#[cfg(windows)]
fn attach_terminal() {
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_NOREMOVE, PeekMessageW};
    let unset = |h: HANDLE| h.is_null() || h == INVALID_HANDLE_VALUE;
    // SAFETY: plain calls on this process's own standard handles and message
    // queue; the screen's name is a terminated wide string; `msg` is ours.
    unsafe {
        if unset(GetStdHandle(STD_OUTPUT_HANDLE)) && unset(GetStdHandle(STD_ERROR_HANDLE)) && AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            let name: Vec<u16> = "CONOUT$".encode_utf16().chain(Some(0)).collect();
            for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                if unset(GetStdHandle(which)) {
                    let screen = CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
                    if !unset(screen) {
                        SetStdHandle(which, screen);
                    }
                }
            }
        }
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
}

// A processor without AVX2 told before any AVX2 code runs (2026-12-19). The
// release build is for x86-64-v3 (`.cargo/config.toml`), so the compiler may
// use AVX2 anywhere in this program, `main`'s first lines and `run`'s own
// check included: on such a processor it stopped at an illegal instruction
// with no word. This entry (`/ENTRY:mud_entry`, `build.rs`) is written by
// hand, uses none, and checks every feature x86-64-v3 asks for (AVX, AVX2,
// FMA, F16C, MOVBE, BMI1/2, LZCNT and the system's saving of the AVX state)
// before Windows' C runtime start and `main`. Missing one, it says so in a
// message box and ends with 1; `MUD_SKIP_CPU_CHECK=1` starts anyway, as
// `run`'s check has it. (vodka 0.8.0 tells it in its launcher, a program of
// its own; ours is the same program as the game.)
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
std::arch::global_asm!(
    ".text",
    ".globl mud_entry",
    ".p2align 4",
    "mud_entry:",
    "    push rbx",
    "    sub rsp, 48",
    "    xor eax, eax",
    "    xor ecx, ecx",
    "    cpuid",
    "    cmp eax, 7",
    "    jb .Lmud_missing",
    // Leaf 1: FMA, MOVBE, OSXSAVE, AVX and F16C.
    "    mov eax, 1",
    "    xor ecx, ecx",
    "    cpuid",
    "    and ecx, 0x38401000",
    "    cmp ecx, 0x38401000",
    "    jne .Lmud_missing",
    // The system saves the SSE and AVX state (XCR0 bits 1 and 2).
    "    xor ecx, ecx",
    "    xgetbv",
    "    and eax, 6",
    "    cmp eax, 6",
    "    jne .Lmud_missing",
    // Leaf 7: BMI1, AVX2 and BMI2.
    "    mov eax, 7",
    "    xor ecx, ecx",
    "    cpuid",
    "    and ebx, 0x128",
    "    cmp ebx, 0x128",
    "    jne .Lmud_missing",
    // Leaf 0x80000001: LZCNT.
    "    mov eax, 0x80000001",
    "    xor ecx, ecx",
    "    cpuid",
    "    test ecx, 0x20",
    "    jz .Lmud_missing",
    ".Lmud_start:",
    "    add rsp, 48",
    "    pop rbx",
    "    jmp mainCRTStartup",
    ".Lmud_missing:",
    "    lea rcx, [rip + .Lmud_skip_name]",
    "    lea rdx, [rsp + 32]",
    "    mov r8d, 16",
    "    call qword ptr [rip + __imp_GetEnvironmentVariableA]",
    "    cmp eax, 1",
    "    jne .Lmud_tell",
    "    cmp byte ptr [rsp + 32], 0x31",
    "    je .Lmud_start",
    ".Lmud_tell:",
    "    xor ecx, ecx",
    "    lea rdx, [rip + .Lmud_avx2_text]",
    "    lea r8, [rip + .Lmud_avx2_title]",
    "    mov r9d, 0x10",
    "    call qword ptr [rip + __imp_MessageBoxA]",
    "    mov ecx, 1",
    "    call qword ptr [rip + __imp_ExitProcess]",
    "    int3",
    ".section .rdata,\"dr\"",
    ".Lmud_skip_name:",
    "    .asciz \"MUD_SKIP_CPU_CHECK\"",
    ".Lmud_avx2_title:",
    "    .asciz \"Mudskipper\"",
    ".Lmud_avx2_text:",
    "    .asciz \"Mudskipper cannot start on this processor: it needs AVX2 (with FMA and BMI2), as the Xbox Series games it plays do.\\n\\nProcessors with AVX2: Intel Core 4th generation (Haswell, 2013) or newer, AMD Ryzen or newer.\"",
    ".text",
);
// (`MessageBoxA` for the entry above: user32's import library.)
#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[link(name = "user32")]
unsafe extern "system" {}

/// The launcher loads DLLs from System32 alone (2026-12-19, vodka 0.8.1's
/// fix, skuza-oss/vodka, GPL-3.0-or-later): a mod's proxy DLL beside this
/// program (`winmm.dll`, `dxgi.dll` of a language patch, an unlocker,
/// ReShade ...) no longer loads into the launcher and crashes it. Those the
/// program imports by name and mods replace are loaded at their first use
/// (`/DELAYLOAD`, `build.rs`), after this. For this process alone: a play
/// run is a process of its own and searches as before, so mods still load
/// there.
#[cfg(windows)]
fn launcher_dlls_from_system32() {
    use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
    // SAFETY: a flag for this process's own later loads.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

fn main() -> Result<()> {
    // Started without arguments, as from Explorer: the launcher, whose DLLs
    // come from System32 alone (before anything else loads one).
    #[cfg(windows)]
    if std::env::args_os().len() <= 1 {
        launcher_dlls_from_system32();
    }
    // 2026-12-17. Identify this process before it creates any window.
    #[cfg(windows)]
    identity::apply();
    // A command started by hand prints to its terminal, before anything
    // (the log included) looks for where to write (2026-12-12; the launcher,
    // started with no arguments, needs no console).
    #[cfg(windows)]
    if std::env::args_os().len() > 1 {
        attach_terminal();
    }
    // Settings under their names until 2026-12-03 (`VICTORY_*`, now `MUD_*`)
    // and the user folder under its old name (`%LOCALAPPDATA%\revictory`).
    mudskipper_core::names::adopt_old_settings();
    mudskipper_core::config::move_old_user_dir();
    mudskipper_core::logging::init("info");
    // Where host ray tracing finds the replacement shaders this program
    // carries (2026-12-14): unpacked only when a run reads them (`MUD_RT_HOST=1`
    // on an AMD card) and no folder beside the exe has them.
    #[cfg(windows)]
    mudskipper_gpu::rt::replace::carried_by(launcher::rt_replacements);
    // Before anything loads `d3d12.dll`: Windows' own Direct3D 12, or the
    // Agility SDK's where `MUD_AGILITY=1` and it is there (`agility`).
    #[cfg(windows)]
    agility::choose();
    // The audio recorder `run` starts for `MUD_AUDIO_CAPTURE` (every build).
    #[cfg(windows)]
    if mudskipper_hle::modules::audio::capture::child() {
        return Ok(());
    }
    // Started without arguments, as from Explorer: the launcher.
    #[cfg(windows)]
    if std::env::args_os().len() <= 1 {
        return launcher::run();
    }
    let cli = Cli::parse();
    // What the PC's card needs set, where it is not given by hand: an NVIDIA
    // card's settings, nothing on an AMD card or any other
    // (`mudskipper_gpu::maker`). For the commands that translate shaders or
    // make the host device, before any of them starts a thread.
    #[cfg(windows)]
    if cli.command.uses_the_card() {
        mudskipper_hle::maker::choose();
    }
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
            ops,
        } => shader::run(paths, verbose || disasm, disasm, ops),
        Command::Translate {
            paths,
            validate,
            pipelines,
            list,
            jobs,
            warm,
        } => {
            // `MUD_VIEW_LIMIT=<null slot>`: translate as on a host whose view heap is capped
            if let Some(n) = std::env::var("MUD_VIEW_LIMIT").ok().and_then(|v| v.parse().ok()) {
                mudskipper_shader::emit::set_view_heap_limit(n);
            }
            // `MUD_RAW_VIEWS_AT=<first twin>`: translate as on a host whose view
            // heaps hold raw twins from there (a run's log: "host view heaps hold
            // 2097152 views ... raw_twins=true" is 2097152), as a run translates.
            if let Some(n) = std::env::var("MUD_RAW_VIEWS_AT").ok().and_then(|v| v.parse::<u32>().ok()).filter(|n| n.is_power_of_two()) {
                mudskipper_shader::emit::set_raw_views(n);
            }
            let wave = translate::host_wave::select(
                std::env::var_os("MUD_HOST_WAVE").as_deref(),
                std::env::var_os("MUD_HOST_MAX_WAVE").as_deref(),
                |message| eprintln!("{message}"),
            );
            if let Some(file) = warm {
                // (A compile process: S1.3c's guard, 2026-12-06.)
                #[cfg(windows)]
                run_guard::begin(run_guard::Role::Compile)?;
                return translate::warm(paths, &file, jobs, wave);
            }
            translate::run(paths, validate, pipelines, list, jobs, wave)
        }
        Command::Shaders { paths, jobs, list, progress, then_warm_used } => {
            // (A compile process: S1.3c's guard, 2026-12-06.)
            #[cfg(windows)]
            run_guard::begin(run_guard::Role::Compile)?;
            translate::precompile(paths, jobs, list, progress)?;
            // `MUD_WARM_FOLD` (the loading review, 2026-12-12): the launcher's
            // Warm (used) job in this process, its host device and all, as
            // `warm --used --progress` would run it.
            #[cfg(windows)]
            if then_warm_used {
                println!("=== {} ===", warm::FOLDED_NAME);
                return warm::run(None, None, false, true, None, 1, progress);
            }
            #[cfg(not(windows))]
            let _ = then_warm_used;
            Ok(())
        }
        #[cfg(windows)]
        Command::Warm { jobs, limit, again, used, these, threads, check, progress } => {
            if check {
                warm::check_status()
            } else {
                // (A compile process, its workers too: S1.3c's guard, 2026-12-06.)
                run_guard::begin(run_guard::Role::Compile)?;
                warm::run(jobs, limit, again, used, these, threads, progress)
            }
        }
        Command::Run {
            exe,
            unimplemented,
            strict,
            execute,
            console,
            title_args,
        } => {
            // (A play run: S1.3c's guard, 2026-12-06.)
            #[cfg(windows)]
            run_guard::begin(run_guard::Role::Play)?;
            // The mods folders' DLLs, on a run that starts the title only,
            // before its image is loaded: where the CMAC Engine loads them
            // (2026-12-12, the user: "amd mod loading capabilities for outside
            // menus dll files like nvidia has"; `mods`).
            if execute {
                mods::load_all();
            }
            mudskipper_hle::runtime::set_title_args(title_args);
            run::run(&exe, unimplemented, strict, execute, console)
        }
        #[cfg(all(windows, feature = "diagnostics"))]
        Command::Replay(options) => replay::run(options),
        Command::PackageScan { archive, out, find, all, labels } => package_scan::run(&archive, &out, &find, all, labels),
        Command::Config => show_config(),
        #[cfg(windows)]
        Command::Doctor { from } => launcher::doctor(from),
        #[cfg(windows)]
        Command::Packs { require } => launcher::packs(&require),
        Command::ZipLogs => ziplogs::run(),
        Command::Observe { what } => support::observe(&what),
        Command::Report(args) => report::run(args),
    }
}

fn show_config() -> Result<()> {
    let cfg = mudskipper_core::Config::load()?;
    let status = |p: &Option<PathBuf>| match p {
        Some(p) if p.exists() => format!("{}", p.display()),
        Some(p) => format!("{}  (does not exist)", p.display()),
        None => "(not set)".to_owned(),
    };
    println!(
        "config file : {}",
        cfg.source
            .as_ref()
            .map_or("(none)".into(), |p| p.display().to_string())
    );
    println!("game_dir    : {}", status(&cfg.game_dir));
    println!("cache_dir   : {}", cfg.cache_dir.display());
    println!("data_dir    : {}", cfg.data_dir.display());
    for t in &cfg.test_titles {
        println!("test_title  : {}", status(&Some(t.clone())));
    }
    check_policy(
        cfg.game_dir
            .iter()
            .chain(&cfg.test_titles)
            .chain([&cfg.cache_dir, &cfg.data_dir]),
    )
}

/// Each path that breaks the repository rule, on stderr; an error (so a
/// non-zero exit) when there is one, as the commands that use them stop.
fn check_policy<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> Result<()> {
    let mut violations = 0;
    for p in paths {
        if let Err(e) = mudskipper_core::ensure_outside_repo(p) {
            eprintln!("POLICY VIOLATION: {e}");
            violations += 1;
        }
    }
    anyhow::ensure!(violations == 0, "{violations} policy violation(s)");
    Ok(())
}

/// Paths given on the command line, or the configured game + test titles.
pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !paths.is_empty() {
        return Ok(paths);
    }
    let cfg = mudskipper_core::Config::load()?;
    let all: Vec<PathBuf> = cfg.game_dir.into_iter().chain(cfg.test_titles).collect();
    anyhow::ensure!(
        !all.is_empty(),
        "no paths given and none configured (see mudskipper.example.toml)"
    );
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_check_fails_on_a_path_inside_the_repo() {
        let outside = tempfile::tempdir().unwrap();
        let outside = outside.path().to_path_buf();
        let inside = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("cache");
        assert!(check_policy([&outside]).is_ok());
        let err = check_policy([&outside, &inside, &inside]).unwrap_err();
        assert_eq!(err.to_string(), "2 policy violation(s)");
    }
}

// 2026-12-17. Same application identity on either renderer.
#[cfg(windows)]
#[path = "identity.rs"]
mod identity;
