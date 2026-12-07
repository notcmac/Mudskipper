# Larp as the NVIDIA engine (2026-12-05)

On an NVIDIA RTX card the launcher now starts larp's engine in place of Mudskipper's. On an AMD card, Intel's or any
other, nothing changes: Mudskipper plays exactly as before.

This was the user's choice at about 21:10, after a friend's larp run showed 38 to 40 fps rendered against Mudskipper's
25 on NVIDIA. Larp is CNF-Larp, GPL-3.0-or-later like Mudskipper.

## Where things are

| What | Where |
|---|---|
| Larp's source, as built here (its own Cargo workspace) | `nvidia\larp`: the newest larp (below) with one change |
| The newest larp, as cloned | `%USERPROFILE%\Desktop\cnf\larp-github`, from `https://github.com/gamingwithhomie/larp.git`, commit `deb2a0d` (2026-12-05 21:39, "Merge pull request #185") |
| The same, zipped as given (no `.git`) | `%LOCALAPPDATA%\mudskipper\nvidia-port\larp-github-deb2a0d-as-given.zip` |
| The older CNF-Larp source first used, as given | `%LOCALAPPDATA%\mudskipper\nvidia-port\larp-source-as-given-2026-12-05.zip` (from `%USERPROFILE%\Desktop\cnf\CNF-Larp-v2026.12.05\cnf-larp`) |
| That older source with the three ports below | `%LOCALAPPDATA%\mudskipper\nvidia-port\larp-cnf-with-ports-2026-12-05.zip` |
| Larp's own package, prebuilt (not used by the launcher) | `%USERPROFILE%\Desktop\cnf\larp` (`series-x.cmd` starts it) |
| A build of the older source as given | `%LOCALAPPDATA%\mudskipper\nvidia-port\larp-builds\larp-as-given-2124.exe` |
| The launcher's part | `apps\mudskipper\src\launcher\larp.rs`, one gated call in `launcher.rs` `one()` |

**Version.** At about 22:00 the user gave the newest larp's repository. The project's copy was moved to it: the clone
was made outside the project folder, and the project folder still has no `.git`. The newest version has the friend's
features the older source lacked:
- the UI memory pool sized for a custom resolution;
- PlayStation prompts;
- mods;
- HDR, Streamline frame generation and NVAPI;
- mouse and keyboard play;
- a stall guard that fixes the three refused lighting programs on NVIDIA (its v1.1.1).

It needs no crate this PC lacks, and the same toolchain (1.98.1) and Agility SDK runtime (620).

## Building it

```
cd nvidia\larp
cargo build --locked --release -p larp
```

It takes about 2 minutes. It needs:
- Visual Studio Build Tools 2022 (C++);
- `dxc` from the Windows SDK, which the build finds on its own (10.0.26100 here).

Seventeen crates larp's `Cargo.lock` pins were not on this PC. They were fetched from crates.io with the user's yes on
2026-12-05: `iced-x86`, `tracy-client` and `tracy-client-sys`, `windows-targets` 0.53 with its stubs, `loom`,
`generator`, `scoped-tls`, `rustversion` and `valuable`.

The build makes:
- `target\release\larp.exe`;
- the 154 replacement shaders, in `target\shader-replace`.

Beside `larp.exe`, larp needs Microsoft's Agility SDK runtime 1.620: `D3D12\D3D12Core.dll` and
`D3D12\d3d12SDKLayers.dll`. These are redistributable. They were copied from larp's own package on this PC into
`target\release\D3D12`, the build output, not the source.

## What was changed in larp

**In the newest version (what `nvidia\larp` holds now) two changes are made:**
- **The static-sampler order** (the third row of the table below).
- **Adaptive triggers on by default where a PlayStation pad is connected** at the start. Larp left them off unless
  `LARP_DS_TRIGGERS=1`, and the launcher does not run larp's `launch.ps1`. The user asked for them on. `=0` turns them
  off. The in-game menu's row has Auto (the default), On and Off. The changes are in
  `larp-hle/src/modules/gameinput/playstation.rs` (`enabled`), `larp-hle/src/settings/extra.rs` (the row) and
  `apps/larp/src/run.rs` (`menu_choices`). The same PlayStation support is now in Mudskipper for every card:
  `docs\playstation-controllers.md`.

The other two changes made on the older source are not needed in the newest version:
- **Resolution.** The newest larp sizes the game's UI memory pool for a custom resolution (its issues #7 and #14), so
  the same assert no longer fires. Its README: "Fixed in v4+".
- **Audio.** Its own audio is now newer than Mudskipper's: `audio.rs` 68 KB against 52, `apu.rs` 44 against 23,
  `xma.rs` 87 against 68. Its DSP convolves mono streams. Mudskipper's would be a step back. If effects are still
  missing in larp's runs (stereo convolution streams stay silent in larp's DSP), Mudskipper's `dsp.rs` and
  `dsp/convolve.rs` are the place to look.

The table is what was done on the older CNF-Larp source; that version is kept in the zip above. Each change names its
source. All of them are in effect on NVIDIA only, because larp only plays on NVIDIA.

| Fault | Change | Files | Source |
|---|---|---|---|
| Bad audio | Mudskipper's audio in place of larp's. Larp's DSP leaves every convolution stream silent, and the title runs effects through them: per Mudskipper's notes, that silences everything that goes through them, not only reverb (the world's TVs and phones). Mudskipper convolves them. Its XMA decoder (68 KB against larp's 35 KB) and Opus decoder are the newer ones too. | `larp-hle/src/modules/audio.rs`, `apu.rs`, `dsp.rs`, `dsp/convolve.rs`; `larp-formats/src/xma.rs` | Mudskipper's same files, names renamed (`MUD_` → `LARP_`); its diagnostics-only capture module left out |
| Crash on changing the resolution | The title checks that its back buffers used up their pool (sized for 4K) and stops at an `int3` when they did not. Any smaller output stops there, so picking another resolution ended the next start at once. The check becomes a jump; at 4K nothing changes. `LARP_KEEP_POOL_CHECK=1` keeps it. | `apps/larp/src/backbuffer_pool.rs`, one call in `run.rs` | Mudskipper `crates/mudskipper-loader/src/resolution.rs` (`POOL_CHECK`); this game's bytes checked on 2026-12-05 |
| Colours wrong after some restarts (posterised steps, green and magenta fringes) | Static samplers made in one order every run, and a pipeline's cached blob used only where its samplers' places match. `LARP_SAMPLER_ORDER=0` turns it off. | `larp-gpu/src/pipeline/static_samplers.rs`; marked lines in `pipeline.rs`, `host.rs`, `pipeline/host.rs`, `pipeline/blobs.rs` | Mudskipper `crates/mudskipper-gpu/src/nv/static_samplers.rs`, itself from the Darner tree |

Checks:
- The audio port passes its own tests in larp's crates: 13 decoder tests (3 ignored by design) and 21 module tests.
- The pool-check patch has its own test.

The first larp start after the sampler change compiles the pipelines that have static samplers once more, because
their names now hold their samplers' places.

## How the launcher starts it

Larp is started the way its own `launch.ps1` starts it:

```
larp.exe run <game> --execute -- -skipToIIS
```

The environment is this PC's, minus every `MUD_` and `LARP_` name, plus the run's own switches:

| Larp switch | From the launcher |
|---|---|
| `LARP_CACHE_DIR`, `LARP_DATA_DIR` | `%LOCALAPPDATA%\mudskipper\larp\cache` and `\data` (larp's own) |
| `LARP_SHADER_REPLACE` | The replacement shaders found beside or above `larp.exe` |
| `LARP_FSR_PATH` | The launcher's FidelityFX 2.4.0 folder |
| `LARP_DLSS_PATH` | Mudskipper's DLSS folder (`MUD_DLSS_DIR`, else `dlss` beside the program), where it has `nvngx_dlss.dll` |
| `LARP_FRAME_RATE` | The frame cap: 30, 40 or 60 (uncapped becomes 60, larp's highest) |
| `LARP_RESOLUTION` | The output in effect, where one is chosen |
| `LARP_UPSCALER` | `dlss` on an RTX card with the DLSS files; `fsr` without them; `off` for the game's own |
| `LARP_UPSCALER_SCALE` | The profile's share: Quality 0.667, Balanced 0.588, Performance 0.5, Ultra Quality 0.75 |
| `LARP_FRAME_GENERATION` | `2x` or `3x` as chosen, `off` without frame generation |
| `LARP_FRAME_GENERATOR` | `dlss` where `nvngx_dlssg.dll` is there (the user's rule: DLSS-G on NVIDIA), else `fsr` |
| `LARP_REFLEX` | `on` |
| Any `LARP_*` typed in the launcher's own settings | As typed |

**Saves.** Larp's saves are its own. The first time larp starts, Mudskipper's saves and the game's local storage are
copied into larp's data folder, so it goes on from Mudskipper's progress. Mudskipper's files are only read.

They are kept apart because the test batches put the S0 test save into Mudskipper's folder before every run, which
would overwrite larp's progress if the folder were shared. Both write the same save format.

**Switches.**
- `MUD_NV_ENGINE=mudskipper` plays Mudskipper on NVIDIA.
- `MUD_LARP_EXE=<path>` names another `larp.exe`.

**Where larp's files are looked for:**
1. `MUD_LARP_EXE`;
2. `larp\larp.exe` beside `mudskipper.exe`;
3. the build tree (`..\..\nvidia\larp\target\release\larp.exe` from `target\release`).

Where none is complete (program, `D3D12\D3D12Core.dll`, replacement shaders), Mudskipper plays, and the launcher's log
says why.

**Mudskipper's prep jobs.** With larp, Mudskipper's own shader and pipeline jobs are passed over: larp does not read
them, and makes its own pipelines at its start.

**Why larp never left the loading screen on this PC (found 2026-12-05 23:28).** One pipeline: compute shader
`191ecaed66eea3b1`, CS_ShadowRenderTiledCascades, with larp's hand-written replacement
(`shaders\replace\191ecaed66eea3b1.compute.hlsl`, a per-lane rewrite of 6,548 lines). NVIDIA's compiler never
finishes it: its commit grew 0.5 to 1 GB a second (47 GB at 33 s, 87 GB at 123 s) until the system's 160 GB limit
(RTX 5070 Ti, 32 GB, page file 80-128 GB on C:, shader heap 2048 MiB). The title holds at its menu until its compute
pipelines are made, so every start sat at the loading screen until `memory allocation of 1114128 bytes failed`. The
CNF release did the same at 18:25 and 18:41.
- Found with a report added to larp's pipeline workers (`pipeline\make.rs`, `watch_slow`): a pipeline still being
  made after 30 s is named with its shaders and the process's commit, and again at 60, 120 s and so on.
- With larp's own translation of that program instead, the same start made all 60,621 listed pipelines in 28 s.
- The fix (`larp-gpu\src\shader_replace.rs`, `NVIDIA_UNFINISHED`): on an NVIDIA card that replacement is not used,
  and the translation is. The replacement is larp's speed-up for the GPU; its header says its results were never
  compared with the translation's, which is the reference, so the picture loses nothing. `LARP_NV_KEEP_REPLACEMENTS=1`
  uses it anyway. On other cards nothing changes.
- An earlier reading, that NVIDIA's compiler keeps 70-130 MB for every pipeline, was wrong: the growth was this
  one compile running alongside the others.

**Preload passes before play (added 2026-12-05 ~23:15).** Kept as a safety net and to make the pipelines before the
game's window opens. The original Darner (`%USERPROFILE%\Desktop\nvidia_support_and_lighting`, `apps\darner\src\play.rs`) makes its
pipelines in a separate preload process and measured about 30 GB of commit in its game process on an RTX 5070. The
Darner + larp merge (`%USERPROFILE%\Desktop\darner_larp_merge\darner`, 2026-12-05 23:02) left that process out; its
`apps\darner\src\preload.rs` header says so.

So the launcher now does the same with larp's own preload mode (`LARP_PRELOAD=1`: make the listed pipelines, write
their blobs, leave). This is `preload` in `apps\mudskipper\src\launcher\larp.rs`:
- It runs passes of that mode before play.
- Each pass is ended 14 GB before the system's commit limit: RAM plus the page files' largest sizes, from the
  registry's `PagingFiles`.
- Every pass passes over the graphics pipelines whose blob is on disk, so it starts where the last one stopped.
- When a pass finishes by itself, the mark `preloaded-by-launcher.txt` is written in larp's pipeline cache. It holds
  `larp.exe`'s and the driver's `nvapi64.dll` size and time, and the list's size. Passes run again for a new larp, a
  new driver (it refuses the old blobs) or about a hundred new pipelines in the list.
- The launcher's status line shows the pass, and its Cancel stops it. `MUD_LARP_PRELOAD=0` leaves the passes out.
- The same done by hand: `%LOCALAPPDATA%\mudskipper\nvidia-port\tools\larp-preload-loop.ps1`.

**Name and icon.** The game window's title says "Mudskipper × Larp" with the fps (`larp-gpu/src/host.rs`).
`larp.exe` carries Mudskipper's icon and a version block named "Mudskipper × Larp" (`apps/larp/build.rs`, the icon
copied to `apps/larp/assets/mudskipper.ico`). The game's window gets that icon when it opens
(`larp-hle/src/modules/lifecycle.rs`, `icon`). The launcher's heading says "Mudskipper × Larp" on an NVIDIA RTX card
(`launcher/window.rs`), and "Mudskipper" elsewhere.

## Not done yet

- **Running larp on this PC.** Done 2026-12-05 23:43 (run `%LOCALAPPDATA%\mudskipper\nvidia-port\runs\r3-larp-s0`):
  larp reached the world at the S0 save. In the world: mean 31.8 fps, median 32, 33.4 after the first minute
  (Mudskipper: 29), commit about 41 GB. GPU 6-14 ms and preparing 4-7 ms of a ~30 ms frame, on a 280 Hz display
  with tearing on, so the limit is neither the GPU nor a refresh cap. The first start loaded for ~10 minutes while
  ~10,000 new pipelines compiled; later starts find them on disk.
- **Deployed** 23:55 into `D:\<game folder>`: `mudskipper.exe` (launcher built 23:52; the old one is
  `mudskipper.exe.before-larp-20261205-2355`) and `larp\` (`larp.exe`, `D3D12\`, `SDL3.dll`, `shader-replace\`).
- **Speed.** Where the rest of the ~30 ms goes: a run with the pipelines all on disk, then frame generation off and
  Reflex off for comparison.
- **Measuring it** at the S0 save against Mudskipper's runs, for rendered fps and the picture.
- **Larp's occasional crashes.** The friend's first log ended in a device removal after about 5 minutes. The newest
  larp's setup guide gives the likely cause: NVIDIA's D3D12 driver caps the shader heap at 512 MiB by default, which
  ends in "Device Removed" (`0x887A0005`). Its fix is a driver profile setting, made once from an administrator
  PowerShell: `larp.exe nv-profile --mb 2048` for a card of 12 GB or more (1024 for 8 to 10 GB). It changes a
  system-wide NVIDIA driver setting, so the user runs it. `larp.exe nv-profile` without `--mb` only reads it.
- **Controllers.** `SDL3.dll` beside `larp.exe` (copied from larp's own package on this PC into
  `target\release`).
- **Bringing in more of what Mudskipper or the Darner tree does better**, once larp's own runs show what it lacks.

## 2026-12-06: hitches, F1 menu, launcher settings

- **Pipeline hitches gone in the world.** Two changes, NVIDIA only: every graphics pipeline is kept once made
  (`make.rs` `keep_all`), and the quad-mask variant is pre-built at the menu for every listed pipeline drawing to a
  target set some known variant uses (the darner_larp_merge tree's rule; `GraphicsState::target_set`). Run
  `r4-a-variants`: 11,215 variants, a one-time 8-minute menu hold, then no pipeline compiled on the title's threads.
  The run before had 18 such hitches (0.16-1.76 s) in 6 minutes. `make_here` logs any that remain.
- **Still open:** 2.3 s and 1.9 s frames in the first seconds of load-in, and a burst of 150-320 ms frames about a
  minute in, with no pipeline work in them (the hitch report's counters all 0). Cause not found yet.
- **F1 menu.** F1 (and F10) opens larp's new look, now the default, titled "MUDSKIPPER × LARP". It adds Mudskipper's
  Cheats tab (`larp-hle/src/title_cheats.rs`): god mode, heal, cash, wanted level, repair, weather, time of day, and
  spawn vehicle. These use the same game functions and the same byte checks as Mudskipper's, and run on the game's update
  thread from `settings::asking`. It also adds a Ray tracing row (`LARP_RT=off` at the next start, from the merge's
  `rt.rs`). The game's quality settings were already larp's (about 80, the same settings object Mudskipper writes).
  Mudskipper's Lighting tab is not brought over: its knobs belong to Mudskipper's own renderer.
- **Launcher.** The DLSS mode, upscaler, frame generation and generator, Reflex, frame cap and resolution are written to
  larp's `settings.ini`, and only when the launcher's own choice changes (`launcher-wrote-settings.txt`). They are no
  longer passed as `LARP_*` switches, which fixed (greyed out) the F1 rows. As a result, F1 changes stay between starts.
- **Speed.** The friend's merged build (log in `Desktop\merged_larp_darner`) is also NVIDIA, with RT on and a 30 fps
  cap at DLSS Quality (1712x960). Ours renders 1920x1088 (Ultra Quality), about 27% more pixels. DLSS Quality, or RT
  off, is the F1 choice for more fps.

## 2026-12-06 ~02:00: menu, panels, triggers, no cap (built and deployed 01:57)

- **F1 menu**: Mudskipper's look only (the style switch is gone), smaller text, tabs Performance, Display, Graphics,
  the untested ones, Controls, System, Tools, Cheats. Performance shows the live numbers; Tools holds F2 recording,
  F4 marks, the stats panel and F5 specs. No frame-cap option.
- **No frame cap**: larp's `settings.ini` cap is passed over unless `LARP_FRAME_RATE` is set; the launcher now hands
  larp `frame_rate = none` (was 60).
- **Keys**: F2 records (`%LOCALAPPDATA%\mudskipper\recordings\larp-*.txt`), F3/F9 stats panel, F4 marks, F5 specs.
- **Panels in Mudskipper's look** (`larp-gpu/src/overlay/glass.rs`): stats panel (top left), pipeline progress (top),
  F5 specs and the REC mark (top right) are painted with GDI as Mudskipper's egui HUD looks (violet glass, teal/amber/
  red fps, rose 10 s graph) and blended over the frame; larp's monospace panels and its memory-pool debug rows are gone.
  Render check: `LARP_HUD_SHOT=<file.ppm> cargo test -p larp-gpu --lib overlay::glass`.
- **DualSense adaptive triggers**: larp reads the pad through SDL, so the effects the trigger hook captured (they go
  out in the HID reader's report) never reached it. `gameinput/sdl.rs` now sends them with `SDL_SendGamepadEffect`
  (SDL's DualSense effects block: bits 0x04/0x08, right trigger at 10, left at 21). Log line:
  "adaptive triggers: the title's effects go to the DualSense through SDL".
- **Open**: water shading/reflections look wrong at times when looking straight at the water (user report); not yet
  seen here.

## 2026-12-06 ~02:15: larp built into the launcher; lone game exe refused

- Friends receive only `mudskipper.exe`. On an RTX 4060 (8 GB) no `larp` folder was beside it, so Mudskipper played:
  6.3 GB in use against a 5.1 GB budget, 4.9 GB spilled to the PC's memory, 3 fps. The launcher now carries larp's
  files (`apps/mudskipper/build.rs` packs `larp.exe`, `SDL3.dll`, `D3D12\D3D12Core.dll`, `shader-replace\*` from
  `nvidia/larp/target`, 157 files, 31 MB; `MUD_LARP_PACK=0` leaves them out). When none is found beside it, it
  unpacks them to `%LOCALAPPDATA%\mudskipper\larp-engine\<hash>` (`src/launcher/larp/pack.rs`). Build larp first.
- An RX 9070 XT's launcher ran from Downloads next to a lone the title's executable: title 00000000, then
  "the title's own DLLs are missing". The launcher now refuses a game folder without `MicrosoftGame.config` and the
  three title DLLs, with a message saying what to pick. A game exe beside the launcher no longer replaces a whole
  game chosen elsewhere when it is a lone copy itself.
- Copy to share: `Desktop\share-with-lads\mudskipper.exe` + `README.txt`.

## 2026-12-06 evening: Mudskipper(1) merged in (branch r4/integrate)

The friend's tree (`plan data\Mudskipper(1).zip`, newest files 18:04) changed larp's side too; where only it had
touched a file since the first commit its version was taken:

- **Panels**: `larp-gpu/src/overlay/glass.rs` (the GDI-painted panels above) is gone. Larp's own text panels are
  drawn in Mudskipper's menu palette instead (`overlay.rs`), with new `perfpage`, `pictures` and `script`
  modules.
- **F1 menu**: translated (`locales/*.json`) and the menu style is a choice again: New (default) or Classic,
  `M` switches (`settings/menu.rs` `classic`). The 02:00 change above had taken the switch out.
- **Launcher**: `MUD_ENGINE=larp|mudskipper` picks the engine on any card (off by default); larp on a card that is
  not NVIDIA RTX gets FSR and Reflex off; the launcher's cap now reaches larp as larp's own word `uncapped` (`none`
  above was not one larp takes); sharpening, the game-graphics preset, the window and HDR are handed to larp's menu
  files; `LARP_SMALL_CARD=1` on cards of 10 GB or less, only with `MUD_LARP_SMALL_CARD=1` since the 2026-12-06
  evening merge (Mudskipper(1) had it on unless `0`; plan rule 1, `docs/intake/mudskipper-zip.md`). Larp's own new
  `LARP_COMMIT_VALVE`, `LARP_COMPILER_GUARD`, `LARP_SKIP_EMPTY_LISTS` and `LARP_DSP_STEREO` are off unless `=1`,
  `LARP_CARD_BUFFERS` is fixed unless `scaled`, and `LARP_DSTORAGE_WAKE` wakes every worker unless `one`.
- Kept from this side: the routing (every card but AMD's plays larp), DLSS as a Series S, the ray tracing levels,
  the preload marks by larp's hash and the blobs, larp packed into `mudskipper.exe`.
