# Crash guide: exit codes and crash records

What an exit code or a `crashes.log` line means, and what to try. Every entry
here is a code or a line Mudskipper itself writes; each was checked against
Mudskipper's source (the file is named with it). The game's own crash offsets
(`<image>+0x...` inside the title) are left out: they belong to one build of the
title, so a table of them would be wrong on another build, and they are not
something Mudskipper can fix.

Where to look (see [the reference](reference.md#logs-profiles-captures-and-troubleshooting), "Logs, profiles, captures and troubleshooting"; moved there from the README on 2026-12-08):

| What | Where |
|---|---|
| Crash records | `%LOCALAPPDATA%\mudskipper\data\<title id>\crashes.log` (newest at the end) |
| Dumps (every thread's stack) | `%LOCALAPPDATA%\mudskipper\data\<title id>\dumps\` |
| Run log (`-Log`) | `%LOCALAPPDATA%\mudskipper\logs\play-*.log` |
| Everything for a bug report | `mudskipper zip-logs` (user and computer names taken out) |

`scripts/play.ps1` writes the exit code and what it means to the run log
after the run.

## 1. Exit codes

| Exit code | Hex | What ended the run | Section |
|---|---|---|---|
| `-2005270523` | `0x887A0005` | Mudskipper stopped itself: the graphics card failed or was lost | [2](#2-0x887a0005-host-gpu-failure) |
| `-1073741819` | `0xC0000005` | Access violation (a bad pointer), in the title or in Mudskipper | [3](#3-unhandled-exceptions-0xc0000005-0x80000003-and-others) |
| `-2147483645` | `0x80000003` | A breakpoint: usually the title's own check failing (an assertion, or its hang watchdog) | [3](#3-unhandled-exceptions-0xc0000005-0x80000003-and-others) |
| `-1073740791` | `0xC0000409` | A fast fail (`abort`): ends at once, without exception handlers | [4](#4-0xc0000409-fast-fail) |
| `-1073741571` | `0xC00000FD` | Stack overflow | [5](#5-out-of-memory-and-stack-overflow) |
| `-1073741801` | `0xC0000017` | `STATUS_NO_MEMORY`: Windows would not give more memory | [5](#5-out-of-memory-and-stack-overflow) |
| `-1073741510` | `0xC000013A` | Ctrl+C, or the console window was closed | [6](#6-the-run-was-stopped) |
| `1` | | Ended from outside (Task Manager and the like), or an error printed before the game started | |
| `3` (`mudskipper warm`) | | Warming finished, but the driver refused some pipelines | [7](#7-mudskipper-warm-exit-3) |

## 2. `0x887A0005`: host GPU failure

`crashes.log`:

```text
Mudskipper: host GPU failure: <what failed>
```

Mudskipper ends the process with this code itself when a call to the card
fails in a way it cannot go on from (the card was removed or reset, or a call
was refused). Before it ends, the pipelines made so far are saved, so the next
start does not make them again. (`crates/mudskipper-hle/src/modules/d3d12x.rs`,
`host_gpu_failed`; `crates/mudskipper-gpu/src/host.rs`.)

- `<what failed>` names the call. A diagnostics build started with
  `MUD_D3D12_DEBUG=1` adds the D3D12 debug layer's first message, which names
  the command list or resource.
- A driver reset (Windows showing the screen go black and come back) points at
  the driver or the card: update the driver, take any overclock or undervolt
  off the card, then try again.
- If it keeps happening at the same moment, try `-Safe` (the launcher's
  safest settings). If `-Safe` runs, switch settings back on one at a time;
  the log names the setting behind most lines.
- NVIDIA RTX cards run larp's engine, which writes its own logs and has its own
  shader-heap tool (`larp.exe nv-profile`); see `nvidia/larp/docs`.

## 3. Unhandled exceptions: `0xC0000005`, `0x80000003` and others

`crashes.log`:

```text
Mudskipper: unhandled exception 0xc0000005 at <module>+0x<offset> (read 0x<address>: <what is there>)
  rax ... rbx ... (the registers)
  r8 ... r15 ...
  #0  <module>+0x<offset>
  #1  ...
  dump: ...\dumps\crash-<time>.dmp
```

(`crates/mudskipper-loader/src/crash.rs`, `report`.)

- **`<module>`** says whose code it was. A Mudskipper module (`mudskipper.exe`,
  or a `mudskipper-*` image) is a Mudskipper bug: report it with
  `mudskipper zip-logs` and the dump. The title's image, or a system DLL
  called from it, is usually the title reacting to something it was given
  (memory, a file, a result); the stack (`#0`, `#1`, ...) and the lines before
  the crash in the log say what.
- **For `0xc0000005`**, the part in brackets tells the kinds apart:

  | Bracket says | Means |
  |---|---|
  | `nothing mapped there` | A wild or stale pointer, or one that was null plus an offset |
  | `reserved, never committed` | Memory whose commit failed: look for a `Windows commit limit reached` line just before ([5](#5-out-of-memory-and-stack-overflow)) |
  | `a guard page` | Past the end of a stack |
  | `outside the address space` | A pointer that was never valid (garbage) |
  | a protection (`read-only`, `no access`, ...) | A write to code or constants, or a read of memory taken away |

- **`(C++ <type> thrown)`** names a C++ exception nobody caught.
- **`(code <bytes>)`** with an illegal-instruction code shows the bytes the CPU
  refused: an instruction this CPU does not have, or a jump into data.
- **`0x80000003`** is a breakpoint. In the title's image it is almost always
  the title's own check failing. The title also crashes on purpose this way
  when its watchdog sees a thread hang: then `crashes.log` usually has a
  `no frame begun for 20 s` line before it, and the dump holds every thread's
  stack, which shows the one that hung.

## 4. `0xC0000409`: fast fail

A fast fail ends the process without running any exception handler, so often
nothing is written. Mudskipper uses it in these places:

| `crashes.log` | Cause | Source |
|---|---|---|
| `Mudskipper: unimplemented import <dll>!<symbol> called` | The title called a system function Mudskipper does not have yet. Report it with the line | `crates/mudskipper-loader/src/thunks.rs` |
| nothing in `crashes.log`; `host GPU failure` in the run log | The card failed before the title made its graphics device | `crates/mudskipper-gpu/src/host.rs` |
| `the system refused <n> bytes ...` | Out of memory; see [5](#5-out-of-memory-and-stack-overflow) | `crates/mudskipper-core/src/last_words.rs` |
| nothing | A panic while already panicking, or the C runtime's own fast fail | Rust; the C runtime |
| nothing | A hook of Mudskipper's (map mouse, camera look, vehicle auto-centre) lost track of its call; or the title called `abort` itself | `crates/mudskipper-hle/src/mapmouse.rs`, `mousehook.rs`, `vehicle.rs`; `modules/kernel.rs` |

When nothing was written, the run log's last lines (`-Log`) show what was
happening. A hang dump written before the end (`no frame begun for ...`) shows
every thread.

## 5. Out of memory and stack overflow

`crashes.log` (`crates/mudskipper-core/src/last_words.rs`,
`crates/mudskipper-hle/src/modules/xmem.rs`):

```text
the system refused <n> bytes (...): the PC's commit <used> MB of <limit> MB, ours <ours> MB private; ...
Mudskipper: Windows commit limit reached while committing <n> bytes of <what>: ...
STATUS_NO_MEMORY (0xc0000017) on thread <id> at <place>
a stack overflow (0xc00000fd) on thread <id> at <place>
```

- **Commit limit reached:** Windows promised all the memory it can (RAM plus
  page file). Close other programs, and let Windows manage the page file size
  (or make it larger). The numbers in the line show how close the PC was.
  The crash right after it, usually `0xc0000005 ... reserved, never committed`,
  is a result of this, not a separate fault.
- **Stack overflow:** a bug. Report it with the dump; `<place>` names the code.

## 6. The run was stopped

`crashes.log`:

```text
Ctrl+C (console event 0): the process ends now
the console window was closed (console event 2): the process ends now
```

Not a crash: the run was stopped from the console, or Windows was logging off
or shutting down (`console event 5` and `6`). (`last_words.rs`, `on_console`.)

## 7. `mudskipper warm`: exit 3

`warm` makes the shader pipelines ahead of play. Exit `3` means it finished but
the driver refused some of them in a busy process; it prints which. They are
made again in the game, when first needed. Running `warm` again, with nothing
else using the card, usually makes them. (`apps/mudskipper/src/warm.rs`,
`REFUSED_EXIT`.)

## 8. Hangs without an exit

When no frame starts for 20 seconds, Mudskipper writes a hang dump and a line:

```text
Mudskipper: no frame begun for 20 s (still frame <n>): every thread's stack in <path>
```

(`crates/mudskipper-loader/src/minidump.rs`; `MUD_HANG_DUMP` sets the
seconds, `0` turns it off, `MUD_DUMP=0` writes no dumps at all.) A long first
start after a driver or Mudskipper update is shader making, not a hang: the
startup card counts the pipelines left. If the game stays stuck, the dump is
what a bug report needs.

## Reporting

`mudskipper zip-logs` makes `%LOCALAPPDATA%\mudskipper\mudskipper-logs-<time>.zip`
(logs, recordings, settings, `crashes.log`; Windows user and computer names
taken out; dumps left out). Add the newest dump from `dumps\` when the crash is
in a Mudskipper module, and say the card, driver version, CPU and RAM.
