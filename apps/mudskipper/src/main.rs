//! `mudskipper`: the launcher, and its few commands (config, doctor, packs,
//! zip-logs, observe, report). The game is played by the CMAC Engine (`nvidia/cmac`),
//! which the launcher starts; Mudskipper's own AMD engine was deleted on 2026-12-22.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

// A Windows program, not a console one, since 2026-12-12: no
// console window shows when it is opened, not even for a moment. A console program
// gets its console window from Windows before any of our code runs, so the
// launcher's `FreeConsole` could only close it after it had flashed up. As a
// Windows program nothing is opened. A command started by hand in a terminal
// attaches to that terminal (`attach_terminal`). The tests' own builds stay
// console programs.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

/// The start-up advisor: memory below its rated speed (the master plan's G3,
/// cmac's advisor's twin, 2026-12-06).
mod advisor;
#[cfg(windows)]
mod launcher;
// The VISE folder both the launcher and the CMAC Engine use (2026-12-18).
mod mods;
// The black box's run report (2026-12-18, `mudskipper report`; 2026-12-22 for the
// CMAC Engine's sessions too, same folder and format).
mod report;
/// The sanitised support report and the Observe markers (the master plan's
/// S3.7, 2026-12-06; `zip-logs` puts the report in its zip).
mod support;
mod ziplogs;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "mudskipper",
    version,
    about = "The Mudskipper launcher (the CMAC Engine plays the game)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Show the resolved configuration and check it.
    Config,
    /// What the launcher makes of this PC, in plain words: the graphics card
    /// and which engine plays on it, the game it would play, the NVIDIA
    /// engine's files, and anything in the saved choices that will not work
    /// here, with its fix. For another PC: `mudskipper.exe doctor`.
    #[cfg(windows)]
    Doctor {
        /// Look for the game and cmac's files as if this program were in
        /// this folder (default: its own).
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// List the files packed in this program (cmac, dlss, fsr, vise, xess, vcrt: the
    /// CMAC Engine, DLSS, FidelityFX, the VISE mod menu, Intel XeSS, Microsoft's Visual
    /// C++ runtime), one line each (2026-12-14; xess 2026-12-29).
    #[cfg(windows)]
    Packs {
        /// Fail where one of these packs holds nothing (comma-separated or
        /// repeated), as the release checks do.
        #[arg(long)]
        require: Vec<String>,
    },
    /// Measure the game by itself with a scene flight, as the Benchmark page
    /// does, with the settings as they are, and print the figures; the result
    /// is kept on that page too (2026-12-23). The scene tool is installed there.
    #[cfg(windows)]
    Benchmark {
        /// The track: virage-reference, atlantic, atlantic-day-night,
        /// abismo-key-road, vice-city-downtown-1, atlantic-coast,
        /// port-gellhorn-road, jason-house, fast-drive or emerald-spring.
        #[arg(long, default_value = "virage-reference")]
        track: String,
        /// How many runs count.
        #[arg(long, default_value_t = 1)]
        repeats: u32,
        /// One more run first, which does not count.
        #[arg(long)]
        warm: bool,
        /// Keep the frame cap and VSync as they are set.
        #[arg(long)]
        capped: bool,
        /// Engine switches for these runs alone, on top of the settings, as in
        /// Settings > Advanced: "NAME=value;NAME=value".
        #[arg(long, default_value = "")]
        extra: String,
        /// The engine to measure: cmac, or native (CMAC Native). As set without it.
        #[arg(long)]
        engine: Option<String>,
        /// Fly the track over and over in one game, for about this many minutes
        /// (1 to 240), to see what grows as the game goes on: one run, not to be
        /// compared with ordinary ones (2026-12-29).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=240), conflicts_with = "repeats")]
        minutes: Option<u32>,
        /// Fly with the mods that are switched on in the launcher, as Play loads
        /// them, to see what they cost. The result's name says how many there
        /// were, and it is never compared with a flight without them (2026-12-30).
        #[arg(long)]
        with_mods: bool,
    },
    /// Find which of the game's shaders this PC's own NVIDIA RTX card runs faster
    /// in another version, by flying the same scene again and again, and have
    /// Play use those (2026-12-24). It takes most of an hour with nobody at the
    /// PC. The scene tool is installed on the Benchmark page.
    #[cfg(windows)]
    Tune {
        /// The track, as for `benchmark`.
        #[arg(long, default_value = "vice-city-downtown-1")]
        track: String,
        /// Take the tuning of this card away again.
        #[arg(long)]
        forget: bool,
    },
    /// Put the newest logs, recordings and settings in one zip for a bug
    /// report, without names, private folders, mail and network addresses.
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

// A processor without AVX2 told before any AVX2 code runs (2026-12-19). The release build
// is for x86-64-v3 (`.cargo/config.toml`), so the compiler may use AVX2 anywhere in this
// program, `main`'s first lines and `run`'s own check included: on such a processor it
// stopped at an illegal instruction with no word. This entry (`/ENTRY:mud_entry`,
// `build.rs`) is written by hand, uses none, and checks every feature x86-64-v3 asks for
// (AVX, AVX2, FMA, F16C, MOVBE, BMI1/2, LZCNT and the system's saving of the AVX state)
// before Windows' C runtime start and `main`. Missing one, it says so in a message box
// and ends with 1; `MUD_SKIP_CPU_CHECK=1` starts anyway, as `run`'s check has it.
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

/// The launcher loads DLLs from System32 alone: a mod's proxy DLL beside this program
/// (`winmm.dll`, `dxgi.dll` of a language patch, an unlocker, ReShade...) no longer loads
/// into the launcher and crashes it. Those the program imports by name and mods replace
/// are loaded at their first use (`/DELAYLOAD`, `build.rs`), after this. For this process
/// alone: a play run is a process of its own and searches as before, so mods still load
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
    // Started without arguments, as from Explorer: the launcher.
    #[cfg(windows)]
    if std::env::args_os().len() <= 1 {
        return launcher::run();
    }
    let cli = Cli::parse();
    match cli.command {
        Command::Config => show_config(),
        #[cfg(windows)]
        Command::Doctor { from } => launcher::doctor(from),
        #[cfg(windows)]
        Command::Packs { require } => launcher::packs(&require),
        #[cfg(windows)]
        Command::Benchmark { track, repeats, warm, capped, extra, engine, minutes, with_mods } => launcher::benchmark_here(&track, repeats, warm, !capped, &extra, engine.as_deref(), minutes, with_mods),
        #[cfg(windows)]
        Command::Tune { track, forget } => launcher::tune_here(&track, forget),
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

    /// 2026-12-29: `benchmark --minutes`, within its limits and for one run; not given, one
    /// ordinary run as before.
    #[cfg(windows)]
    #[test]
    fn a_long_benchmark_is_asked_for_in_minutes() {
        let asked = |args: &[&str]| match Cli::try_parse_from(["mudskipper", "benchmark"].into_iter().chain(args.iter().copied())) {
            Ok(Cli { command: Command::Benchmark { minutes, repeats, warm, .. } }) => Some((minutes, repeats, warm)),
            _ => None,
        };
        assert_eq!(asked(&[]), Some((None, 1, false)));
        assert_eq!(asked(&["--repeats", "3"]), Some((None, 3, false)));
        assert_eq!(asked(&["--minutes", "1"]), Some((Some(1), 1, false)));
        assert_eq!(asked(&["--minutes", "240", "--warm"]), Some((Some(240), 1, true)));
        for bad in [&["--minutes", "0"][..], &["--minutes", "241"], &["--minutes", "long"], &["--minutes", "40", "--repeats", "2"]] {
            assert!(asked(bad).is_none(), "{bad:?}");
        }
    }

    /// 2026-12-30: `benchmark --with-mods`, off unless asked for, beside the other options.
    #[cfg(windows)]
    #[test]
    fn a_benchmark_flies_with_mods_only_when_asked() {
        let asked = |args: &[&str]| match Cli::try_parse_from(["mudskipper", "benchmark"].into_iter().chain(args.iter().copied())) {
            Ok(Cli { command: Command::Benchmark { with_mods, .. } }) => Some(with_mods),
            _ => None,
        };
        assert_eq!(asked(&[]), Some(false));
        assert_eq!(asked(&["--track", "jason-house", "--with-mods", "--repeats", "3"]), Some(true));
        assert_eq!(asked(&["--with-mods", "--minutes", "40"]), Some(true));
        assert_eq!(asked(&["--with-mods=5"]), None);
    }
}

// 2026-12-17. Same application identity on either renderer.
#[cfg(windows)]
#[path = "identity.rs"]
mod identity;
