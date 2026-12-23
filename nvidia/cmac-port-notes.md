# Cmac as the NVIDIA engine (2026-12-05)

On an NVIDIA RTX card the launcher now starts cmac's engine in place of Mudskipper's. On an AMD card, Intel's or any
other, nothing changes: Mudskipper plays exactly as before.

This was the user's choice at about 21:10, after a friend's cmac run showed 38 to 40 fps rendered against Mudskipper's
25 on NVIDIA. The engine it started from is CNF-Larp (LarpCity's), GPL-3.0-or-later like Mudskipper.

## Where things are

| What | Where |
|---|---|
| Cmac's source, as built here (its own Cargo workspace) | `nvidia\cmac`: the newest cmac (below) with one change |
| The newest cmac, as cloned | `%USERPROFILE%\Desktop\cnf\larp-github`, from `https://github.com/gamingwithhomie/larp.git`, commit `deb2a0d` (2026-12-05 21:39, "Merge pull request #185") |
| The same, zipped as given (no `.git`) | `%LOCALAPPDATA%\mudskipper\nvidia-port\larp-github-deb2a0d-as-given.zip` |
| The older CNF-Larp source first used, as given | `%LOCALAPPDATA%\mudskipper\nvidia-port\cmac-source-as-given-2026-12-05.zip` (from `%USERPROFILE%\Desktop\cnf\CNF-Larp-v2026.12.05\cnf-larp`) |
| That older source with the three ports below | `%LOCALAPPDATA%\mudskipper\nvidia-port\cmac-cnf-with-ports-2026-12-05.zip` |
| Cmac's own package, prebuilt (not used by the launcher) | `%USERPROFILE%\Desktop\cnf\cmac` (`series-x.cmd` starts it) |
| A build of the older source as given | `%LOCALAPPDATA%\mudskipper\nvidia-port\cmac-builds\cmac-as-given-2124.exe` |
| The launcher's part | `apps\mudskipper\src\launcher\cmac.rs`, one gated call in `launcher.rs` `one()` |

**Version.** At about 22:00 the user gave the newest LarpCity repository. The project's copy was moved to it: the clone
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
cd nvidia\cmac
cargo build --locked --release -p cmac
```

It takes about 2 minutes. It needs:
- Visual Studio Build Tools 2022 (C++);
- `dxc` from the Windows SDK, which the build finds on its own (10.0.26100 here).

Seventeen crates cmac's `Cargo.lock` pins were not on this PC. They were fetched from crates.io with the user's yes on
2026-12-05: `iced-x86`, `tracy-client` and `tracy-client-sys`, `windows-targets` 0.53 with its stubs, `loom`,
`generator`, `scoped-tls`, `rustversion` and `valuable`.

The build makes:
- `target\release\cmac.exe`;
- the 154 replacement shaders, in `target\shader-replace`.

Beside `cmac.exe`, cmac needs Microsoft's Agility SDK runtime 1.620: `D3D12\D3D12Core.dll` and
`D3D12\d3d12SDKLayers.dll`. These are redistributable. They were copied from cmac's own package on this PC into
`target\release\D3D12`, the build output, not the source.

## What was changed in cmac

**In the newest version (what `nvidia\cmac` holds now) two changes are made:**
- **The static-sampler order** (the third row of the table below).
- **Adaptive triggers on by default where a PlayStation pad is connected** at the start. Cmac left them off unless
  `CMAC_DS_TRIGGERS=1`, and the launcher does not run cmac's `launch.ps1`. The user asked for them on. `=0` turns them
  off. The in-game menu's row has Auto (the default), On and Off. The changes are in
  `cmac-hle/src/modules/gameinput/playstation.rs` (`enabled`), `cmac-hle/src/settings/extra.rs` (the row) and
  `apps/cmac/src/run.rs` (`menu_choices`). The same PlayStation support is now in Mudskipper for every card:
  `docs\playstation-controllers.md`.

The other two changes made on the older source are not needed in the newest version:
- **Resolution.** The newest cmac sizes the game's UI memory pool for a custom resolution (its issues #7 and #14), so
  the same assert no longer fires. Its README: "Fixed in v4+".
- **Audio.** Its own audio is now newer than Mudskipper's: `audio.rs` 68 KB against 52, `apu.rs` 44 against 23,
  `xma.rs` 87 against 68. Its DSP convolves mono streams. Mudskipper's would be a step back. If effects are still
  missing in cmac's runs (stereo convolution streams stay silent in cmac's DSP), Mudskipper's `dsp.rs` and
  `dsp/convolve.rs` are the place to look.

The table is what was done on the older CNF-Larp source; that version is kept in the zip above. Each change names its
source. All of them are in effect on NVIDIA only, because cmac only plays on NVIDIA.

| Fault | Change | Files | Source |
|---|---|---|---|
| Bad audio | Mudskipper's audio in place of cmac's. Cmac's DSP leaves every convolution stream silent, and the title runs effects through them: per Mudskipper's notes, that silences everything that goes through them, not only reverb (the world's TVs and phones). Mudskipper convolves them. Its XMA decoder (68 KB against cmac's 35 KB) and Opus decoder are the newer ones too. | `cmac-hle/src/modules/audio.rs`, `apu.rs`, `dsp.rs`, `dsp/convolve.rs`; `cmac-formats/src/xma.rs` | Mudskipper's same files, names renamed (`MUD_` → `CMAC_`); its diagnostics-only capture module left out |
| Crash on changing the resolution | The title checks that its back buffers used up their pool (sized for 4K) and stops at an `int3` when they did not. Any smaller output stops there, so picking another resolution ended the next start at once. The check becomes a jump; at 4K nothing changes. `CMAC_KEEP_POOL_CHECK=1` keeps it. | `apps/cmac/src/backbuffer_pool.rs`, one call in `run.rs` | Mudskipper `crates/mudskipper-loader/src/resolution.rs` (`POOL_CHECK`); this game's bytes checked on 2026-12-05 |
| Colours wrong after some restarts (posterised steps, green and magenta fringes) | Static samplers made in one order every run, and a pipeline's cached blob used only where its samplers' places match. `CMAC_SAMPLER_ORDER=0` turns it off. | `cmac-gpu/src/pipeline/static_samplers.rs`; marked lines in `pipeline.rs`, `host.rs`, `pipeline/host.rs`, `pipeline/blobs.rs` | Mudskipper `crates/mudskipper-gpu/src/nv/static_samplers.rs`, itself from the Darner tree |

Checks:
- The audio port passes its own tests in cmac's crates: 13 decoder tests (3 ignored by design) and 21 module tests.
- The pool-check patch has its own test.

The first cmac start after the sampler change compiles the pipelines that have static samplers once more, because
their names now hold their samplers' places.

## How the launcher starts it

Cmac is started the way its own `launch.ps1` starts it:

```
cmac.exe run <game> --execute -- -skipToIIS
```

The environment is this PC's, minus every `MUD_` and `CMAC_` name, plus the run's own switches:

| Cmac switch | From the launcher |
|---|---|
| `CMAC_CACHE_DIR`, `CMAC_DATA_DIR` | `%LOCALAPPDATA%\mudskipper\cmac\cache` and `\data` (cmac's own) |
| `CMAC_SHADER_REPLACE` | The replacement shaders found beside or above `cmac.exe` |
| `CMAC_FSR_PATH` | The launcher's FidelityFX 2.4.0 folder |
| `CMAC_DLSS_PATH` | Mudskipper's DLSS folder (`MUD_DLSS_DIR`, else `dlss` beside the program), where it has `nvngx_dlss.dll` |
| `CMAC_FRAME_RATE` | The frame cap: 30, 40 or 60 (uncapped becomes 60, cmac's highest) |
| `CMAC_RESOLUTION` | The output in effect, where one is chosen |
| `CMAC_UPSCALER` | `dlss` on an RTX card with the DLSS files; `fsr` without them; `off` for the game's own |
| `CMAC_UPSCALER_SCALE` | The profile's share: Quality 0.667, Balanced 0.588, Performance 0.5, Ultra Quality 0.75 |
| `CMAC_FRAME_GENERATION` | `2x` or `3x` as chosen, `off` without frame generation |
| `CMAC_FRAME_GENERATOR` | `dlss` where `nvngx_dlssg.dll` is there (the user's rule: DLSS-G on NVIDIA), else `fsr` |
| `CMAC_REFLEX` | `on` |
| Any `CMAC_*` typed in the launcher's own settings | As typed |

**Saves.** Cmac's saves are its own. The first time cmac starts, Mudskipper's saves and the game's local storage are
copied into cmac's data folder, so it goes on from Mudskipper's progress. Mudskipper's files are only read.

They are kept apart because the test batches put the S0 test save into Mudskipper's folder before every run, which
would overwrite cmac's progress if the folder were shared. Both write the same save format.

**Switches.**
- `MUD_NV_ENGINE=mudskipper` plays Mudskipper on NVIDIA.
- `MUD_CMAC_EXE=<path>` names another `cmac.exe`.

**Where cmac's files are looked for:**
1. `MUD_CMAC_EXE`;
2. `cmac\cmac.exe` beside `mudskipper.exe`;
3. the build tree (`..\..\nvidia\cmac\target\release\cmac.exe` from `target\release`).

Where none is complete (program, `D3D12\D3D12Core.dll`, replacement shaders), Mudskipper plays, and the launcher's log
says why.

**Mudskipper's prep jobs.** With cmac, Mudskipper's own shader and pipeline jobs are passed over: cmac does not read
them, and makes its own pipelines at its start.

**Why cmac never left the loading screen on this PC (found 2026-12-05 23:28).** One pipeline: compute shader
`191ecaed66eea3b1`, CS_ShadowRenderTiledCascades, with cmac's hand-written replacement
(`shaders\replace\191ecaed66eea3b1.compute.hlsl`, a per-lane rewrite of 6,548 lines). NVIDIA's compiler never
finishes it: its commit grew 0.5 to 1 GB a second (47 GB at 33 s, 87 GB at 123 s) until the system's 160 GB limit
(RTX 5070 Ti, 32 GB, page file 80-128 GB on C:, shader heap 2048 MiB). The title holds at its menu until its compute
pipelines are made, so every start sat at the loading screen until `memory allocation of 1114128 bytes failed`. The
CNF release did the same at 18:25 and 18:41.
- Found with a report added to cmac's pipeline workers (`pipeline\make.rs`, `watch_slow`): a pipeline still being
  made after 30 s is named with its shaders and the process's commit, and again at 60, 120 s and so on.
- With cmac's own translation of that program instead, the same start made all 60,621 listed pipelines in 28 s.
- The fix (`cmac-gpu\src\shader_replace.rs`, `NVIDIA_UNFINISHED`): on an NVIDIA card that replacement is not used,
  and the translation is. The replacement is cmac's speed-up for the GPU; its header says its results were never
  compared with the translation's, which is the reference, so the picture loses nothing. `CMAC_NV_KEEP_REPLACEMENTS=1`
  uses it anyway. On other cards nothing changes.
- An earlier reading, that NVIDIA's compiler keeps 70-130 MB for every pipeline, was wrong: the growth was this
  one compile running alongside the others.

**Preload passes before play (added 2026-12-05 ~23:15).** Kept as a safety net and to make the pipelines before the
game's window opens. The original Darner (`%USERPROFILE%\Desktop\nvidia_support_and_lighting`, `apps\darner\src\play.rs`) makes its
pipelines in a separate preload process and measured about 30 GB of commit in its game process on an RTX 5070. The
Darner + cmac merge (`%USERPROFILE%\Desktop\darner_cmac_merge\darner`, 2026-12-05 23:02) left that process out; its
`apps\darner\src\preload.rs` header says so.

So the launcher now does the same with cmac's own preload mode (`CMAC_PRELOAD=1`: make the listed pipelines, write
their blobs, leave). This is `preload` in `apps\mudskipper\src\launcher\cmac.rs`:
- It runs passes of that mode before play.
- Each pass is ended 14 GB before the system's commit limit: RAM plus the page files' largest sizes, from the
  registry's `PagingFiles`.
- Every pass passes over the graphics pipelines whose blob is on disk, so it starts where the last one stopped.
- When a pass finishes by itself, the mark `preloaded-by-launcher.txt` is written in cmac's pipeline cache. It holds
  `cmac.exe`'s and the driver's `nvapi64.dll` size and time, and the list's size. Passes run again for a new cmac, a
  new driver (it refuses the old blobs) or about a hundred new pipelines in the list.
- The launcher's status line shows the pass, and its Cancel stops it. `MUD_CMAC_PRELOAD=0` leaves the passes out.
- The same done by hand: `%LOCALAPPDATA%\mudskipper\nvidia-port\tools\cmac-preload-loop.ps1`.

**Name and icon.** The game window's title says "Mudskipper × Cmac" with the fps (`cmac-gpu/src/host.rs`).
`cmac.exe` carries Mudskipper's icon and a version block named "Mudskipper × Cmac" (`apps/cmac/build.rs`, the icon
copied to `apps/cmac/assets/mudskipper.ico`). The game's window gets that icon when it opens
(`cmac-hle/src/modules/lifecycle.rs`, `icon`). The launcher's heading says "Mudskipper × Cmac" on an NVIDIA RTX card
(`launcher/window.rs`), and "Mudskipper" elsewhere.

## Not done yet

- **Running cmac on this PC.** Done 2026-12-05 23:43 (run `%LOCALAPPDATA%\mudskipper\nvidia-port\runs\r3-cmac-s0`):
  cmac reached the world at the S0 save. In the world: mean 31.8 fps, median 32, 33.4 after the first minute
  (Mudskipper: 29), commit about 41 GB. GPU 6-14 ms and preparing 4-7 ms of a ~30 ms frame, on a 280 Hz display
  with tearing on, so the limit is neither the GPU nor a refresh cap. The first start loaded for ~10 minutes while
  ~10,000 new pipelines compiled; later starts find them on disk.
- **Deployed** 23:55 into `<game folder>`: `mudskipper.exe` (launcher built 23:52; the old one is
  `mudskipper.exe.before-cmac-20261205-2355`) and `cmac\` (`cmac.exe`, `D3D12\`, `SDL3.dll`, `shader-replace\`).
- **Speed.** Where the rest of the ~30 ms goes: a run with the pipelines all on disk, then frame generation off and
  Reflex off for comparison.
- **Measuring it** at the S0 save against Mudskipper's runs, for rendered fps and the picture.
- **Cmac's occasional crashes.** The friend's first log ended in a device removal after about 5 minutes. The newest
  cmac's setup guide gives the likely cause: NVIDIA's D3D12 driver caps the shader heap at 512 MiB by default, which
  ends in "Device Removed" (`0x887A0005`). Its fix is a driver profile setting, made once from an administrator
  PowerShell: `cmac.exe nv-profile --mb 2048` for a card of 12 GB or more (1024 for 8 to 10 GB). It changes a
  system-wide NVIDIA driver setting, so the user runs it. `cmac.exe nv-profile` without `--mb` only reads it.
- **Controllers.** `SDL3.dll` beside `cmac.exe` (copied from cmac's own package on this PC into
  `target\release`).
- **Bringing in more of what Mudskipper or the Darner tree does better**, once cmac's own runs show what it lacks.

## 2026-12-06: hitches, F1 menu, launcher settings

- **Pipeline hitches gone in the world.** Two changes, NVIDIA only: every graphics pipeline is kept once made
  (`make.rs` `keep_all`), and the quad-mask variant is pre-built at the menu for every listed pipeline drawing to a
  target set some known variant uses (the darner_cmac_merge tree's rule; `GraphicsState::target_set`). Run
  `r4-a-variants`: 11,215 variants, a one-time 8-minute menu hold, then no pipeline compiled on the title's threads.
  The run before had 18 such hitches (0.16-1.76 s) in 6 minutes. `make_here` logs any that remain.
- **Still open:** 2.3 s and 1.9 s frames in the first seconds of load-in, and a burst of 150-320 ms frames about a
  minute in, with no pipeline work in them (the hitch report's counters all 0). Cause not found yet.
- **F1 menu.** F1 (and F10) opens cmac's new look, now the default, titled "MUDSKIPPER × CMAC". It adds Mudskipper's
  Cheats tab (`cmac-hle/src/title_cheats.rs`): god mode, heal, cash, wanted level, repair, weather, time of day, and
  spawn vehicle. These use the same game functions and the same byte checks as Mudskipper's, and run on the game's update
  thread from `settings::asking`. It also adds a Ray tracing row (`CMAC_RT=off` at the next start, from the merge's
  `rt.rs`). The game's quality settings were already cmac's (about 80, the same settings object Mudskipper writes).
  Mudskipper's Lighting tab is not brought over: its knobs belong to Mudskipper's own renderer.
- **Launcher.** The DLSS mode, upscaler, frame generation and generator, Reflex, frame cap and resolution are written to
  cmac's `settings.ini`, and only when the launcher's own choice changes (`launcher-wrote-settings.txt`). They are no
  longer passed as `CMAC_*` switches, which fixed (greyed out) the F1 rows. As a result, F1 changes stay between starts.
- **Speed.** The friend's merged build (log in `Desktop\merged_cmac_darner`) is also NVIDIA, with RT on and a 30 fps
  cap at DLSS Quality (1712x960). Ours renders 1920x1088 (Ultra Quality), about 27% more pixels. DLSS Quality, or RT
  off, is the F1 choice for more fps.

## 2026-12-06 ~02:00: menu, panels, triggers, no cap (built and deployed 01:57)

- **F1 menu**: Mudskipper's look only (the style switch is gone), smaller text, tabs Performance, Display, Graphics,
  the untested ones, Controls, System, Tools, Cheats. Performance shows the live numbers; Tools holds F2 recording,
  F4 marks, the stats panel and F5 specs. No frame-cap option.
- **No frame cap**: cmac's `settings.ini` cap is passed over unless `CMAC_FRAME_RATE` is set; the launcher now hands
  cmac `frame_rate = none` (was 60).
- **Keys**: F2 records (`%LOCALAPPDATA%\mudskipper\recordings\cmac-*.txt`), F3/F9 stats panel, F4 marks, F5 specs.
- **Panels in Mudskipper's look** (`cmac-gpu/src/overlay/glass.rs`): stats panel (top left), pipeline progress (top),
  F5 specs and the REC mark (top right) are painted with GDI as Mudskipper's egui HUD looks (violet glass, teal/amber/
  red fps, rose 10 s graph) and blended over the frame; cmac's monospace panels and its memory-pool debug rows are gone.
  Render check: `CMAC_HUD_SHOT=<file.ppm> cargo test -p cmac-gpu --lib overlay::glass`.
- **DualSense adaptive triggers**: cmac reads the pad through SDL, so the effects the trigger hook captured (they go
  out in the HID reader's report) never reached it. `gameinput/sdl.rs` now sends them with `SDL_SendGamepadEffect`
  (SDL's DualSense effects block: bits 0x04/0x08, right trigger at 10, left at 21). Log line:
  "adaptive triggers: the title's effects go to the DualSense through SDL".
- **Open**: water shading/reflections look wrong at times when looking straight at the water (user report); not yet
  seen here.

## 2026-12-06 ~02:15: cmac built into the launcher; lone game exe refused

- Friends receive only `mudskipper.exe`. On an RTX 4060 (8 GB) no `cmac` folder was beside it, so Mudskipper played:
  6.3 GB in use against a 5.1 GB budget, 4.9 GB spilled to the PC's memory, 3 fps. The launcher now carries cmac's
  files (`apps/mudskipper/build.rs` packs `cmac.exe`, `SDL3.dll`, `D3D12\D3D12Core.dll`, `shader-replace\*` from
  `nvidia/cmac/target`, 157 files, 31 MB; `MUD_CMAC_PACK=0` leaves them out). When none is found beside it, it
  unpacks them to `%LOCALAPPDATA%\mudskipper\cmac-engine\<hash>` (`src/launcher/cmac/pack.rs`). Build cmac first.
- An RX 9070 XT's launcher ran from Downloads next to a lone the title's executable: title 00000000, then
  "the title's own DLLs are missing". The launcher now refuses a game folder without `MicrosoftGame.config` and the
  three title DLLs, with a message saying what to pick. A game exe beside the launcher no longer replaces a whole
  game chosen elsewhere when it is a lone copy itself.
- Copy to share: `Desktop\share-with-lads\mudskipper.exe` + `README.txt`.

## 2026-12-06 evening: Mudskipper(1) merged in (branch r4/integrate)

The friend's tree (`plan data\Mudskipper(1).zip`, newest files 18:04) changed cmac's side too; where only it had
touched a file since the first commit its version was taken:

- **Panels**: `cmac-gpu/src/overlay/glass.rs` (the GDI-painted panels above) is gone. Cmac's own text panels are
  drawn in Mudskipper's menu palette instead (`overlay.rs`), with new `perfpage`, `pictures` and `script`
  modules.
- **F1 menu**: translated (`locales/*.json`) and the menu style is a choice again: New (default) or Classic,
  `M` switches (`settings/menu.rs` `classic`). The 02:00 change above had taken the switch out.
- **Launcher**: `MUD_ENGINE=cmac|mudskipper` picks the engine on any card (off by default); cmac on a card that is
  not NVIDIA RTX gets FSR and Reflex off; the launcher's cap now reaches cmac as cmac's own word `uncapped` (`none`
  above was not one cmac takes); sharpening, the game-graphics preset, the window and HDR are handed to cmac's menu
  files; `CMAC_SMALL_CARD=1` on cards of 10 GB or less, only with `MUD_CMAC_SMALL_CARD=1` since the 2026-12-06
  evening merge (Mudskipper(1) had it on unless `0`; plan rule 1, `docs/intake/mudskipper-zip.md`). Cmac's own new
  `CMAC_COMMIT_VALVE`, `CMAC_COMPILER_GUARD`, `CMAC_SKIP_EMPTY_LISTS` and `CMAC_DSP_STEREO` are off unless `=1`,
  `CMAC_CARD_BUFFERS` is fixed unless `scaled`, and `CMAC_DSTORAGE_WAKE` wakes every worker unless `one`.
- Kept from this side: the routing (every card but AMD's plays cmac), DLSS as a Series S, the ray tracing levels,
  the preload marks by cmac's hash and the blobs, cmac packed into `mudskipper.exe`.

## 2026-12-10: cmac on AMD cards (branch feature/amd-cmac-engine, not tested on an AMD card yet)

Cmac can now be the engine on an AMD card, as a choice next to Mudskipper. The F1 and F11 menus, fonts and
translations are the same cmac as on an NVIDIA card; the AMD parts come from upstream LarpCity's AMD releases
(`release/amd-v1.3.1`), read on 2026-12-10.

- **Launcher**: Home has an **Engine** choice on an AMD card only: Mudskipper (the default, as before) or Cmac
  (`amd_engine` in the launcher's choices file). `MUD_ENGINE` still decides over it. Cmac on an AMD card gets
  FSR 4 or FSR 3.1 (the FSR version reaches cmac's F1 start row), FSR frame generation at 2x at most, and an
  **AMD Anti-Lag 2** row in Graphics (`amd_antilag`; on by default, and it drives Mudskipper's `MUD_ANTILAG` too where Mudskipper plays). Reflex and the DLSS rows stay hidden there.
- **Anti-Lag 2** (`CMAC_ANTILAG2`, F1 Upscaling, Latency): upstream's `cmac-gpu/src/antilag.rs` as it is, started
  each game tick before Reflex's mark. It stands aside while frame generation runs. The row is hidden on NVIDIA
  cards, so their menu is unchanged.
- **F1 FSR version start row**: `fsr_version` in `menu_style.ini` was saved but never applied at start
  (`apps/cmac/src/run.rs` `menu_choices` had no entry). Fixed for every card.
- **Shader translator** (`cmac-shader`, on with an AMD card only; each switch's `0`/`1` says otherwise):
  `CMAC_NO_LIVE_QUADS` (device removals 0x887A0006, upstream issues 353 and 430), `CMAC_HEAP_FIRST_LANE`
  (issues 151 and 636), `CMAC_BVH_FENCES` and `CMAC_COHERENT_VIEWS` (issue 1119), with `set_host_amd` told by
  `cmac-gpu/src/host.rs` (VendorId 0x1002). `CMAC_HEAP_FIRST_LANE` and `CMAC_BVH_FENCES` are twins of Mudskipper's
  `MUD_HEAP_FIRST_LANE` and `MUD_BVH_FENCES`. An NVIDIA card's translations come out as before, but the translator's sources
  changed, so every PC translates its shader cache once again on the first run.
- **Not taken in**: `CMAC_LOOP_EXIT` and `CMAC_JOIN_EDGES` (fewer registers in AMD's compiler, measured on an
  RX 7900 XT: speed, not crashes; they reshape every program's control flow) and `CMAC_EVEN_PACING` (off by
  default upstream, not AMD's). Candidates after a first test on an AMD card.
  Also not taken in (found in the review before the first commit): the AMD line's second try with 32-lane forms
  for a program that does not translate on a card whose widest waves are 64 lanes (`translate_for_host`,
  `lower::with_forced_wave32`, `host_runs_wave64`, and `CMAC_HOST_MAX_WAVE` / `CMAC_HOST_WAVE` read by `host.rs`;
  ours reads `CMAC_HOST_MAX_WAVE` only in the offline `apps/cmac/src/translate.rs`), the compute-program retry
  without early-outs, and the opt-in `CMAC_DEFER_DISCARDS` (off by default upstream). On an RDNA card such a
  program stays untranslated where upstream's AMD release translates it: expect a missing effect or draw, not a
  crash. A candidate for the next AMD pass.
- **Checks run** (2026-12-10): `cargo clippy --tests` of cmac's workspace and of `mudskipper` and
  `mudskipper-menu` (GNU toolchain; cmac's C/C++ and dxc steps stood in by empty outputs, `bcpack-tables.bin`
  copied in for the check and removed after), no warnings. The locales parse and are complete in all 9 languages,
  and the parity matrix was rewritten. No unit tests ran and nothing was built or run on a card.

## 2026-12-10: LarpCity's release/v1.3.1 line

Source: larpcity/larp, branch `release/v1.3.1` (fetched 2026-12-10), the commits that are not on its `main`
(`git cherry origin/main origin/release/v1.3.1`). Each was checked against this tree file by file, with the
release branch's own copy of every file it touches.

Almost all of it was already here: the sync of 2026-12-09 (commit `e6be08d`, "nvidia 1.2") took the release
candidate in. `fov.rs`, `screenfx.rs`, `sessionwatch.rs` and `residency.rs` are byte for byte the release's.
`larp-hle/src/weather.rs` differs only in its credits (names trimmed, so no title's name is in this repository).
The settings files differ only where this tree already chose otherwise. What was missing was documentation, and
that is ported now. No code changed, and there are no new switches or locale keys.

| Upstream commit | Here |
|---|---|
| `b9dc437` alias pool at the most pages its count holds (#4585; crash at `+0x2473e88` at high render sizes) | The code (`ALIAS_PAGES = 0xFFFF` in `apps/cmac/src/hooks.rs`, with its test) was already here. Ported now: the `+0x2473e88` entry in `docs/troubleshooting-and-crashes.md` ("fixed in this build" in place of upstream's "after v1.3.1-rc.2"). |
| `3c47b30` alias pool heap at the render targets' priority by default (#4650) | Already here: `CMAC_RESIDENCY_ALIAS_POOL` on unless `0`, with its test and its row in `environment-variables.md`. |
| `5d4fcd9` FOV rows: third and first person, on foot and in a vehicle | Already here: `cmac-hle/src/fov.rs`, the four rows, the `fov` section of the shared row table, and all locale keys in the nine `locales/*.json`. |
| `2a22a4c`, `0ce1a25`, `ac0a31f` film grain, lens flares, motion blur and vignette rows, and the HDR rows | The end state of the three is already here: the rows (`settings.ini` and F1 only, no variable, as `0ce1a25` left them), the vignette restored, and the FAQ answer. Left out, as on 2026-12-09: the three HDR rows and `0ce1a25`'s HDR precedence rule. HDR stays removed on both engines (Round 5 R5-5), and `cmac_gpu::hdr::ask_*` do nothing. |
| `58a568f`, `92add2a`, `7a487cf` weather fix (F1 row, `CMAC_WEATHER_FIX`, the season following the story's chapters) | Already here as `58a568f` left it: one hook in `cmac-hle/src/weather.rs` (the other two's `apps/cmac` files folded into it), off by default, `docs/weather.md`, the row, and its parity line. |
| `c97c2fe` stop recommending a low `stream_budget` for 6 GB cards | The FAQ part was already here. Ported now: the 6 GB row and its warning in `setup-and-quickstart.md`; in `troubleshooting-and-crashes.md`, the exit-code table's Low VRAM fix and the `+0x2279daa` entry. Section C's older "set `stream_budget = 2000`" line now gives the same advice (default, or 2500 on 8-12 GB, never below the automatic value). |
| `5633e8b` cmac's commit is RAM in use plus VRAM in use | Ported: FAQ 6's page-file step, and section 2F in `troubleshooting-and-crashes.md`. The "after v1.3.1-rc.2" wording is dropped, since `e1f99ec`'s commit fields are in this build. |

Checked and already here: `5ec740d`, `203218d` (with this tree's earlier place of `host_name::apply`), `e1f99ec`,
`314dc6d`, `091ee39`, `4683f8d`, `4ab3303` and `cb7c026`. Two release commits that were not asked for are here as
well: `3e29efd` (the session watch line) and `a228b4f` (recommended settings, without its texture lines, its
third-party tool advice and its first-start question).

Skipped:
- `2b07e5f` and `5ae2263` (OptiScaler, MFG Unlocker): Mudskipper does not use or recommend those tools.
- `e142346` (the release line's radicle mirror workflow): CI only.

Cmac's `README.md` still advises `stream_budget = 2000` for the WaterTarget abort, as upstream's README does on
the release line: it is left as upstream has it.

## 2026-12-10: upstream main's fixes since this tree's base, and speed switches on by default

Source: larpcity/larp `main` at `d540178` (fetched 2026-12-10), the 730 commits since `deb2a0d`. Each was measured
by the share of the lines it adds that this tree already has: 460 were 85 % or more here (the 2026-12-09 sync), 202
were missing, most from 9-10 Dec. Of the missing ones, the runtime fixes and speed work below were taken, applied
with `git apply --directory=nvidia/cmac` in upstream's order.

Taken whole (43): `c9aa30a`, `bf9ae05`, `a50d6a4`, `fcf0591`, `a57e501`, `e9ff69c`, `b0d219e` (streamed geometry
committed whole in VRAM on cards of 14 GiB or more, #5499), `f22954e`, `d4592b3`, `e40a9eb`, `0435ab0`, `e221ce2`,
`db1f46b`, `a16867f`, `323edde`, `45a1509`, `86ae459`, `14f5212`, `cdaa2a7`, `6b741ae`, `5ef4c22`, `d6fd79f`,
`0f50bf7`, `54ffb81`, `63fe8f6`, `1795a0d`, `d7af456`, `40f252a`, `2fb9fe5`, `8c8b71e`, `35b8afa`, `b7a5de9`,
`c7f224e`, `9c4b900`, `a7a68eb`, `d63d3e0`, `875b100`, `3fe1d51`, `7158a12`, `f2f86d2`, `7d8c67e`, `1af474e`,
`06f513b`. Mostly crash and correctness fixes: descriptor slots, ray-tracing barriers, shadow and streamed-buffer
races, DirectStorage references, audio heap bounds, the loader's thread ending, storage free space.

Taken with this tree's differences resolved by hand (11):

| Upstream commit | Here |
|---|---|
| `aa24b01` a torn save manifest no longer displaces the last complete save (#5264) | `xgamesave.rs` `commit()` writes the blob count before the manifest, as upstream. |
| `8f49177` commit headroom sampled on guarded pipeline completions (#4499) | `pipeline/make.rs`: the guarded keeps (drawn, quad variants, world load) are checked again against the headroom sampled at completion; this tree's `keep_all()` (`CMAC_KEEP_PIPELINES`, NVIDIA with 60 GiB of RAM) stays unguarded. |
| `a0820f3` crash report reads validated (#5548) | `crash.rs`: the breakpoint TLS block read through this tree's `read_tls_block_words`. |
| `f6ce6b9` ray-traced local shadows take effect at the next start (#5260) | `cmac-game` `settings.rs`: `rt_local_shadows` is `When::Start`, with its test. |
| `caa414f` a blank start variable leaves the choice to the F10 menu (#5152) | `cmac-hle` `settings.rs` re-exports `env_chooses`; the `CMAC_PERF_OVERLAY` row of `environment-variables.md` says so. |
| `4daa5d7` known cause and fix under documented crash addresses (#5348) | The crash table's entries merged with this tree's. |
| `d540178` `insertq` run natively where it first faults (#5559) | `CMAC_PATCH_INSERTQ`, on unless `0`: on an Intel processor (no SSE4a) each `insertq` was an illegal-instruction exception, about 7,500 a second in play on an i9-13900K. Ours beside it: its thunk page stays executable while a new thunk is written (`PAGE_EXECUTE_READWRITE`; upstream makes it read-write, which faults a thread running an earlier thunk in that page), and Mudskipper's twin `MUD_PATCH_INSERTQ` (`mudskipper-loader` `console_insn_insertq_thunk.rs`), on unless `0`. |
| `60cf468` small fed-heap writes coalesced before upload staging (#936) | `CMAC_HEAP_COALESCE`, on unless `0`; its tests' arrays made plain arrays (clippy). |
| `0605797` upload buffer retirement deduplicated, `slots_showing` batched (#5399) | `texevents.rs`: the tests appended at the file's end. |
| `6ba21c8` read-only layer root SRVs `DATA_STATIC_WHILE_SET_AT_EXECUTE` (#5497) | `pipeline/host.rs`: `root_descriptor_flags`, with its test. |
| `4f8d396` AMD root signatures: constants first, unused stages denied (#5401) | `pipeline/host.rs`: on AMD cards only (`is_amd`), so NVIDIA is unchanged; for cmac on an AMD card (the AMD branch). Its two hunks beside `6ba21c8`'s `root_descriptor_flags` placed by hand. `CMAC_ROOT_CONSTANTS_FIRST` and `CMAC_ROOT_DENY_UNUSED` (`0`: off) are upstream's A/B switches. |

Left out: upstream's `tools/*` (measure, queue-report, pr-groups, frame-report) and CI; `ee741fe` and `0890fd3` (MFG
unlocker paths).

Taken by hand: `ed3fa31` and `a8ad2c1`, which take third-party repack and download-client wording out of the FAQ
(its question 8, the later ones renumbered), the troubleshooting page and the README.

On by default since 2026-12-10, at the user's word ("turn on all reccomened switches, ones weve added too, in
order to speed up game and make faster quicker, more fps, less hitches"), the low-risk ones of the day's switch
inventory; each is off again with `0` (in the launcher's launch overrides):

| Switch | Engine | Was | Now |
|---|---|---|---|
| `CMAC_PIPELINE_WAIT_MOST_S` | cmac | no bound | 15 s: a compile the driver hangs in costs one draw, not a freeze |
| `CMAC_KEEP_WORLD_LOAD` | cmac | off (upstream too) | on: the world's load pipelines kept (upstream measured a 1.6 s frame at world entry without), under the commit guard, at most 256 |
| `CMAC_DSTORAGE_ORDER` | cmac | fair | `oldest`, as Mudskipper's (`fair` for the old order) |
| `MUD_PIPELINE_CRASHED_NO_WAIT` | Mudskipper | off | on, as cmac's `make` does |
| `MUD_PIPELINE_WAIT_MOST_S` | Mudskipper | no bound | 15 s |
| `MUD_PIPELINE_MAKE_HERE` | Mudskipper | off | on, as cmac does by design |
| `MUD_QUIET_COUNTERS` | Mudskipper | off | on outside diagnostics builds, as cmac counts |
| `MUD_XMA_PRIORITY` | Mudskipper | normal | above normal, as cmac's `CMAC_XMA_PRIORITY` |

## 2026-12-10: upstream's prompt and right-stick features

Five larpcity/larp commits (GPL-3.0-or-later), taken with `git apply --directory=nvidia/cmac`, in the order upstream
landed them: 478d13d before b1e5ab9 and 06fed83, whose context holds its `prompts.rs` line. The prompt files
(`cmac-game/src/prompts.rs`, `prompts/*.rs`, `cmac-formats/src/abc.rs`) are now upstream's at 06fed83, apart from
three clippy fixes (below); `gfx.rs` is upstream's at 06fed83, 9c4b900 included (it came with upstream main's
fixes, the section before, "Taken whole").

- **69cb4e3, prompts follow the last device used** (`CMAC_PROMPTS=auto` with `CMAC_CONTROLS=auto`, live, prompts on
  screen included): key caps after a key, a click, the wheel or a mouse movement of 4 counts or more in a packet;
  PlayStation symbols after a DualSense/DS4 over HID; Xbox after another pad. The served icon movie carries all three
  looks, and a detour on the title's `getDefinition` (`class_lookup`, checked against its entry bytes) picks one.
  `CMAC_CONTROLS=mnk`/`pad` choose once at start as before. By hand: the click/wheel note in `handle_window_message`
  (placed before our cursor hiding) and the `CMAC_PROMPTS` row of `docs/environment-variables.md`.
- **30f036e, cached hint icon classes switch too.** By hand: one test hunk, for a test from e4ee60a (below).
- **478d13d, right-stick keys in F10 / F1 > Controls** (`right_stick_up/down/left/right`, I/K/J/L by default, mouse
  buttons too, `none` to unbind; mouse & keyboard mode only, while the mouse is idle). By hand: three `mouse.rs` hunks,
  because ours reads keys with the `key_for` closure where upstream has `key_list`, and our `is_move_vk` sits in both
  mouse-button claim lists.
- **b1e5ab9, multi-key layouts** (D-pad and stick groups as separate caps): clean.
- **06fed83, vector mouse-button icons and directional mouse-move icons** (the latter for right-stick prompts whose
  keys are set to `none`): clean.
- **Prerequisites taken**: e4ee60a (copied sprites get ids no character of the movie has) and b020a17 (a sprite copy
  reads a placement's character from its own body), both fixes to `with_sprite_copies`, which 69cb4e3 added. 9c4b900 (the movie
  parser's end-tag check: a movie or sprite with no End tag, or an End tag with a body, is refused) was left out
  here but is in, taken whole with upstream main's fixes.
- **Clippy (1.98.1)**: `#[allow(clippy::should_implement_trait)]` on `abc::Code::not` (the AVM2 opcode), `assert!` in an
  `abc.rs` test, `and_then` for `map_or(None, ..)` in `prompts.rs`.
- No new `CMAC_*` switch; `CMAC_PROMPTS` keeps its values. The launcher writes no `prompts` value, and the F1 start row
  already offers Auto, the default.
- **Mudskipper (AMD) twin: not made.** Its prompt-drawing code (`mudskipper-game/src/prompts*`, `gfx.rs`) mirrors cmac's
  before this port, but its keys diverged: `MUD_PROMPTS=auto` never picks key caps, and its `keys` style names the plain
  stand-in pad (`pad::fallback_key`). The default PC keys (`MUD_KBM_PC`) come from per-situation tables (on foot, land,
  aircraft, bicycle) that switch while playing. Cmac's key caps take one list, set once (`use_bound_keys`), so
  following the keyboard live would show the wrong keys until the prompts learn per-situation keys, which is a
  redesign. Mudskipper's `controls.ini` already binds `RightStickUp/Down/Left/Right` in any section (I/J/K/L in
  `[common]`) and has no in-game rebinding to extend.

## 2026-12-10: fork performance ports

Branch `feature/cmac-fork-perf`. Four candidates from cmac community forks were read; three were ported, each
behind its own switch with the source's default; one was not taken. Nothing comes from the VIctory line (VIctory,
victory-fork, Darner, ReVIctory, VIda, VIctory-xmem, Boxon, JustCity) or code they wrote. Checked with
clippy only (`--workspace --tests`, no warnings); not built or run in game yet.

- **Frame wait timer** (`CMAC_FRAME_TIMER`, on; `0` off). `cmac-gpu` `frame.rs`: the frame-event wait and the cap's
  wait sleep on a high-resolution waitable timer (one per thread, kept) to 450 us before the tick, then spin to it,
  instead of `thread::sleep`. From larpcity/larp PR #3906 (ZerefDragnee1l, branch
  `zeref/perf-streaming-dstorage-texevents-overlay-frame`, 6f93247b, open), its `frame.rs` part only (no
  `bcpack`, `dstorage`, `texevents`, overlay, `pager` or `mips` parts). The PR has it always on and no switch; the
  switch is ours. Its claim is the ~15.6 ms timer quantum, but Rust's own sleep has used a high-resolution timer on
  Windows 10 1803 and later since Rust 1.75, so the gain to look for is the spin's sub-millisecond end (at up to
  0.45 ms of one core per wait).
- **NVIDIA DXCache trimmer** (`CMAC_DRIVER_CACHE_TRIM`, 60 s, on; `0` off; `CMAC_DRIVER_CACHE_PRESSURE_MB`, 0 =
  never). New `cmac-gpu` `drivercache.rs`, started from the meter's once-a-second line: five looks a minute apart
  find the driver's mapped `%LOCALAPPDATA%\NVIDIA\DXCache\*.nvph` views and take each new one out of the working set
  once (`VirtualUnlock`, 64 MB pieces): clean file pages to the standby list. RAM and paging only. From
  DropItLikeItsHot (RicerBoy, larp-dilih, GPL-3.0-or-later) d5e78d19, fbd2a3a4, 84779706, 46fd9740, written there by
  its author from its own memory runs (commit messages LD2/LD3, LM1, N12-long; its CREDITS name no other source for
  it, and no VIctory-line fork in the collection has such a file). Left out: its memory line (`CMAC_MEMORY_LINE`,
  `memline.rs`, off there) and the later quiet-time trims (`CMAC_DRIVER_CACHE_QUIET`, 1.3 RC4), which it wrote from
  the Atlas package's note C07 (a package that lists VIctory and Darner among its references). That package's runs
  found 344 pipelines first used late when the trim ran 9 s into the world entry, none when it ran at the menu: worth
  watching in the A/B.
- **Fold sends** (`CMAC_FOLD_SENDS`, on; `0` off). New `cmac-gpu` `foldsends.rs` and hooks in `host.rs` and
  `cardzones.rs`: the seven lists of the layer's own sent ahead of a graphics submission (readback objects' bytes
  twice, texture uploads, mip handles' copies, uploads into texture objects, card copies brought up to date, copies
  between card copies) are held while the submission is prepared and go first in its `ExecuteCommandLists`; the
  own read-back run, both fetches, `run_own` and the tile mappings send what is held first; the signal behind the
  sends (`sends_signal`) becomes the first group's; the card clock and the profiler's layers follow. From wizardslop
  (wizard369op, CMACSLOP 0.5.0, ca05808, GPL-3.0-or-later), its own code (its other ports in that commit, `hitch.rs`
  and `hoststall.rs`, say where they came from; this file names no source and carries its own measures). Our
  `host.rs` matched it site for site (the same seven sends ahead, the same four flush points, the same `submit`
  with `late`, `ends` and `marks`); only `tiles_send`'s closure form differs. Ours on top: wizardslop marks a loaded
  mip handle sent (`crate::mips::sent`) while its upload list is still held, so a title thread reading that level
  (`mips::level_image`, `Host::read_now`, its own thread) could read the card ahead of the upload; here the handle is
  marked once the list is on the queue (`foldsends::mips_sent`, `held_sent`). Claimed there: 16 to 10.9 calls a
  frame, the median frame 0.42 and 0.62 ms shorter (two interleaved rounds, FSR on).
- **Not taken: DILIH's thread set** (`CMAC_RECORD_SIDE` priority, `CMAC_PRIORITY_BOOST=keep`,
  `CMAC_DENORMALS=flush`; DropItLikeItsHot 816a9f34, 55b60caf, b0270d04). Its source is "GIMZZY's LarpCity fork v3.0.0"
  (GPL-3.0-or-later): a larp fork, but DILIH's CREDITS say it has "parts from Darner" and that GIMZZY ported
  `CMAC_HEAPL_KEEP` from VIctory's `VICTORY_HEAPL_KEEP`; there is no repository link, and which of v3.0.0's parts
  are GIMZZY's own cannot be told. Not clearly cmac-lineage or own work, so not ported. The denormal flush alone has
  a second, documented line (b0270d04: CNF's cmac of 2026-12-07, from DelusionFix 1.5.2, GPL-3.0-or-later), and
  wizardslop ca05808 also flushes denormals on title threads (`placement.rs`); either could be read on its own later.

## 2026-12-10: launcher fixes from comparing LarpCity with ours

Players said LarpCity ran and looked better than ours on NVIDIA. The launcher's start of cmac was compared with
LarpCity's own start, setting by setting (in the session's notes, not in the repo). Fixed:

- **Game graphics**: the launcher started cmac at Medium, which LarpCity never sets (smaller sun shadows, lower
  levels). It now starts at **Console (Series X)**, the game's own levels, wherever cmac plays (`choices.rs`
  `for_maker`). A launcher file saved before then at Medium is moved to Console once (`graphics_moved_once`; the
  file then says `defaults=2026-12-10`); a level chosen after stands. Mudskipper's engine keeps Medium. On an AMD
  card, switching Home's Engine moves a level left at one engine's default to the other's.
- **Warm manifest**: `CMAC_PLAY_COMPILE`, `CMAC_PIPELINE_WAIT_MOST_S` and `CMAC_DSTORAGE_ORDER` were not among the
  manifest's run-time-only switches (`cmac-gpu` `pipeline/manifest.rs` `RUNTIME_ONLY`), so the preload passes and the
  game had different identities and cmac discarded its warm manifest each time.
- **Compiled pipeline count**: the launcher counted `cache\pipelines\blobs`, but cmac writes its blobs to
  `blobs-windows-v1-<adapter>-<driver>-plain`, so every start looked like nothing was compiled. It now counts the
  newest `blobs*` folder (`cmac.rs` `blob_count`).
- **Frame generation on RTX 20 and 30**: the launcher named DLSS frame generation whenever `nvngx_dlssg.dll` was
  among the DLSS files, but those cards cannot run it and cmac does not fall back from a generator it is told to
  use, so they generated nothing. They get FSR's now (`cmac.rs` `runs_dlss_g`, by the card's name).
- **Shipped with each release**: `docs/BEST-SETTINGS.txt`, settings by graphics card (the CI release step attaches
  it), with its sources in `docs/best-settings-sources.md`.

## 2026-12-10: the launcher names it CMAC, an Info tab, the same Home on every card

- **CMAC**: where the launcher names this engine on an AMD card it says "CMAC" (the Engine choice, the engine
  line "CMAC engine (AMD)", the heading "CMAC+ ENGINE (AMD)"), so players can tell it is our build of cmac and
  not a copy (the user's word). The word saved in the launcher's file stays `cmac`. A NEW tag stands under it.
- **Info tab**, the fifth: the keys (cmac's `gameinput` and `mouse.rs`, the F11 mod menu with its pad pair, RB and
  the d-pad's left by default, `gameinput.rs` `CHORDS`), what the launcher is and how CMAC differs from standard
  larp, credits, Discord and GitHub buttons (`DISCORD_URL`, `GITHUB_URL`: empty, so "Coming soon") and the notice.
- **Home**: the Detected hardware and Current settings panels have cmac's rows on every card and engine, with
  AMD's own in NVIDIA's place (FSR 4 or FSR 3.1 for DLSS, Anti-Lag 2 for Reflex).
- **Refresh**: rounded tabs with a rose-to-orange line under the open one, a rose mark beside section headings,
  an orange edge under the top bar. The workspace version is 1.3.0.

## 2026-12-10 evening: review before the first commit

Clippy (`--tests`, GNU toolchain, `--locked`) of both workspaces, the locale, asset-policy and documented-switch
mirrors, and a read-only review of the whole diff in seven parts. Fixed:

- **cmac's `Cargo.lock`** still had `mudskipper-menu` at 1.1.1 after the bump to 1.3.0, so a `--locked` build of
  cmac stopped at once.
- **Anti-Lag 2 in F1 on NVIDIA**: hidden from its section, it fell into Display > Other (`look.rs` `other_parts`
  placed only `HIDDEN` rows). Every row `shown_key` hides is placed now.
- **DXCache trimmer on AMD**: the thread started on every card and walked the address space five times for files
  only NVIDIA's driver maps. It starts on NVIDIA cards only (`host.rs`, the meter's second).
- **World-load keeping**: past its 256 pipelines every later creation of the world's load sampled
  `GetPerformanceInfo` (the count stays at a multiple of the stride; upstream's code, off by default there). It
  returns before the sample now (`pipeline/make.rs` `world_load_admits`).
- **Launcher**: `only_an_nvidia_card_gets_its_makers_settings` did not expect `MUD_ANTILAG` on AMD; a TITAN RTX
  (Turing) was taken for a card that runs DLSS frame generation (`runs_dlss_g`).
- **Mudskipper**: `MUD_QUIET_COUNTERS` trims its value as the other switches do (cmd's `set X=0 && ...`); a broken
  `///` in `audio.rs`; comments and `docs/amd-engine/abi-list.md` brought to the new defaults.
- **Docs**: `docs/best-settings-sources.md` (Anti-Lag 2 on, RTX 20/30 frame generation settled, CMAC),
  `docs/reference.md` (graphics default by engine), the `Cargo.toml` version note, and this file (9c4b900, the AMD
  line's wave-32 retry not taken).

Found and left for a decision or a test on a card:

- `MUD_ENGINE=mudskipper` typed in Extra, or cmac not found, plays Mudskipper with the launcher's CMAC choices
  (an upscaler profile Mudskipper's engine lacks, no `MUD_ANTILAG`, the top bar still saying CMAC).
- Switching Home's Engine twice can move a Game graphics level the player chose, as it cannot tell a chosen level
  from one left at the default.
- Anti-Lag 2's row is hidden where Mudskipper plays, but its value reaches Mudskipper's `MUD_ANTILAG`: turned off
  under CMAC, it stays off there with no row to turn it on.
- The save backup goes by folder name (local time) to find the newest and to prune, ignores `CMAC_DATA_DIR` typed
  in Extra and `mudskipper.toml`'s `data_dir`, and on cmac's path its result reaches only the log.
- A torn read while another thread patches an `insertq` site could, very rarely, emulate it with a wrong index
  (Mudskipper's and cmac's thunks alike); and cmac's thunk leaks a slot per fault once its 64 `TRIED` entries are
  full (not reachable with this title's 19 sites).
- The Info tab and README mark F6 and F8 as CMAC's, but Mudskipper's engine binds them to its light and
  crease shading. Older, from before this branch: `docs/reference.md`'s Lighting row says F6/F7 for the light; `CMAC_DISPLAY_REFRESH` is documented
  but not read; `rt.rs` `count()` lost a `return` before e6be08d (diagnostics builds count table programs twice).

## 2026-12-10: vodka ports, GPU submission, threading and frame pacing

Branch `port/vodka-submit`. From vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza): what its CHANGELOG lists for
0.3.0 to 0.5.1 under submission, threading, scheduling and frame pacing, and the README's Sprints 1-8 table. Each
item was compared by content with ours (both trees start from upstream cnf src_3, ce75e9b). Checked with clippy
(`-D warnings`) and tests for `cmac-gpu` and the `cmac` app; not built for release or run in game.

Ported, each behind its own switch with vodka's default:

- **Fence wait timeout** (`CMAC_FENCE_WAIT_MS`, 25; `1` is the old value). `apps/cmac` `hooks.rs`
  `fence_wait_detour`: the `WaitOnAddress` safety net wakes after 25 ms, not 1 ms. `fence::set`, the only writer of
  the value waited on, wakes waiters at once. From vodka f57e5a4 (0.5.1), its port of larpcity/larp #5602.
- **Frame spin 1.5 ms** (`CMAC_FRAME_SPIN_US`, 1500; `450` is the old value). `cmac-gpu` `frame.rs`, the spin at the
  end of `CMAC_FRAME_TIMER`'s paced wait. The lesson: vodka uses the same sleep-then-spin (its `thread::sleep` is a
  high-resolution timer since Rust 1.75, like ours). a6ec222 cut its margin to 250 us; f57e5a4 (0.5.1) went back to
  1.5 ms after micro-stutter at 30/40/60 FPS caps and on 8-core and larger processors, with the timer waking 0.5 to
  1.5 ms late. Our 450 us is in that range, so it takes the 1.5 ms. This changes what `CMAC_FRAME_TIMER` (on) does
  in the same way vodka changed it. Cost: up to 1.5 ms of one core per paced wait.
- **Relay and lander priority** (`CMAC_MMCSS_RELAY`, unset: by processor count). `cmac-gpu` `host.rs` (`lander`,
  `relay_worker`). Above 12 logical processors they register for MMCSS "Games" (`avrt.dll`, loaded on first use);
  at 12 or fewer they run at `THREAD_PRIORITY_ABOVE_NORMAL`. `1`/`on` and `0`/`off` force one or the other; `none`
  leaves them as before (ours). Under Wine, above normal is used. The same on every card. History in vodka:
  7bb2154 (0.3.2, its Boxon/MiniXS #482 pack) added the boost; a89d025 made it opt-in after MiniXS #501's livelocks
  on 6-core processors; f57e5a4 (0.5.1) settled the split by processor count after both threads at normal stuttered.
  The calls are our own `SetThreadPriority` on our own threads, not through the title's `placement` hook.
- **Cull first** (`CMAC_CULL_FIRST`, on; `0`/`off` off). New `cmac-gpu` `cullfirst.rs`, a `cull` mark on
  `pipeline::Shader`, and `pipeline/make.rs` `ready`. A pipeline with a program of the title's culling chain (depth
  pyramid, count resets, culls, read by name from the shader container) is waited for in full, past the opt-in
  frame budget, until `CMAC_PIPELINE_WAIT_MOST_S` gives up. `CMAC_SKIP_PIPELINES` never skips it. Without this, a
  dropped one left indirect draws with another frame's counts (flicker). From vodka 64253c8, its port of
  DropItLikeItsHot's (RicerBoy) `DILIH_CULL_FIRST`. Where the watchdog is fed, our default path already waited in
  full for these pipelines. The port adds the pyramid's pixel stage under a frame budget, the bypass of
  `CMAC_SKIP_PIPELINES`, and builds whose watchdog is not known.
- **Driver compiler throttle** (`CMAC_THROTTLE_NV_COMPILER`, off; `CMAC_NV_COMPILER_PRIO`, -1). `cmac-gpu`
  `pipeline/make.rs` `sync_driver_compiler_priority`, plus `Win32_System_Diagnostics_ToolHelp` for `windows-sys`.
  Once the title plays, D3D12's "D3D Background Thread"s and NVIDIA's compiler pool go below normal. The pool is
  found by thread start address: in `nvgpucomp64.dll`, or three or more threads from one address in
  `nvwgf2umx.dll`. They go back to normal while the title builds pipelines in bulk. Checked at most every 5 s, and
  only on an NVIDIA card. This is the 6-core pack's "ToolHelp32 throttling". From vodka abd2817 and 2d1dc51.
  9ac7af7 made it opt-in after a 3.9 s stall: a title thread in pipeline creation waited behind a throttled
  compiler thread. Off here too.
- **Send as prepared** (`CMAC_SEND_AS_PREPARED`, on; `0`/`off` off; `report` times the cuts without making them.
  `CMAC_SEND_AS_PREPARED_PARTS`: 2 at 12 logical processors or fewer, else 3. `CMAC_SEND_AS_PREPARED_MIN_WEIGHT`:
  512, else 256). New `cmac-gpu` `host/sendprep.rs` (vodka's file), hooks in `Host::submit`, `execute_late_group`,
  `list::has_setup_sync`, and `queue.rs` `submit_cut`.
  - What it does: a heavy title `ExecuteCommandLists` (steps and bytes to prepare) is cut at title-list boundaries
    into groups. Each group is prepared and sent as a flight of its own, so the card runs one group while the CPU
    prepares the next.
  - Where it cuts: only where later preparation neither writes what an earlier list reads nor reads what an earlier
    list writes. Setup syncs and steps that may write title memory anywhere keep everything before them in the
    first group.
  - Ordering: the title queue's held line and the submission lock are held across the groups. A line every 5 s
    gives its counts, including two that must stay zero.
  - Source: vodka 64253c8, its port of GIMZZY's send-as-prepared, plus 0208882 (defaults by processor count) and
    9ac7af7 (`quick_weight`, the early way out for small calls).
  - Ours on top: `Host::submit` sweeps ahead of its lock, so the call sweeps once before taking the lock, and a
    group given the lock skips its sweep. A submit guard is held across the call, so no idle retirement can start
    between two groups and hold up the next group's guard while the lock is held.
  - With `CMAC_FOLD_SENDS`: each group is a submission, so the sends held while it is prepared go as its first
    lists. That is the same as vodka's `coalesce_sends` with send-as-prepared.

Already here, or covered by what we have:

- **DirectStorage worker priority and its four priority classes** (vodka 0208882; f57e5a4 restored
  `BELOW_NORMAL` after a6ec222 had set them to normal). Ours already has both in `cmac-hle` `dstorage.rs`.
- **Coalesced sends** (vodka `CMAC_COALESCE_SENDS`, on since 0208882): `CMAC_FOLD_SENDS` does the same thing here.
  vodka f9be808 kept `execute_own` out of it; ours never opens a fold there.
- **Bounded watch backoff** (vodka a89d025, MiniXS #501): it bounds the spin waits of vodka's 64-way striped
  `watch.rs` (`OFF_LOCK_OPEN`, pending journal notes). Our `watch.rs` has no such waits.
- **Command-list count reductions**: the sends ahead of a submission are folded (`CMAC_FOLD_SENDS`), and empty or
  untouched title lists are skipped (`CMAC_SKIP_EMPTY_LISTS`, `opt_skip_untouched_lists`).

Not ported:

- **Multi-threaded deferred command lists** (vodka `list/thin.rs` and `thin/adapt.rs`, 1,677 and 361 lines;
  `CMAC_DEFER_LISTS`, `CMAC_THIN_THREADS`).
  - Sources: a6ec222 (its port of larpcity/larp #3863), 6d08b4d (on by default), 9ac7af7 (batch-stealing and
    priority-promoted `thin::submitted`), 225e47f (the 6-translator default on 6-core processors).
  - Why not: the title's list calls are recorded as a stream, and worker threads replay them into host lists. Every
    list method in our `list.rs` and `draw.rs`, which have diverged from vodka's, would have to replay exactly. A
    miss is a wrong picture or a crash only the title shows, and none of it can be checked without it. The
    batch-stealing and the translator count are part of it.
- **True async compute queue** (vodka `CMAC_ASYNC_COMPUTE`; fb9c548, on by default in 6d08b4d).
  - What it does: the title's compute queue becomes a D3D12 compute queue. Barriers on it are rewritten to what a
    compute queue allows: graphics states dropped, and graphics or direct-queue layouts mapped to `COMMON` or
    compute-queue layouts.
  - Why not: D3D12 requires an enhanced barrier's `LayoutBefore` to be the layout the subresource is in, so a
    remapped layout is a barrier the runtime may reject or a driver may mishandle. Our compute host queue runs the
    title's compute lists on a direct queue, so graphics-state barriers and work on them are legal today.
- **Sprint 4-8 list coalescing** (vodka 7a943dd, a7bcea2, 94e8ede, 3898acf, 4880fc4).
  - Why not: each rewrites 180 to 420 lines of `Host::submit`, `copyback` and `rt` against vodka's `host.rs`, and
    ours differs by thousands of lines there. What we already have for the same aim is listed above. The rest
    would be a new design of our submission path, not a port, and no gain could be measured without the title.
- **64-way striped `watch.rs`, 4 KiB dirty tracking, 2 MiB `cold_skip`** (vodka 7bb2154, Boxon and MiniXS #482;
  `CMAC_DIRTY_4K`, `CMAC_COLD_SKIP`).
  - Why not: a 3,039-line rewrite of the write-watch core, which keeps title memory and the card's copies
    coherent. Ours has diverged from it, and a mistake there shows anywhere as wrong pictures or stale data. It
    needs its own port with tests on a card.

Left to the other agents: the `placement::SetThreadPriority` clamp and its 0.5.1 `TIME_CRITICAL` fix (vodka a89d025,
f57e5a4; vodka-audio), `placeline` (`CMAC_PLACE_MOVE`, in 64253c8 beside send-as-prepared; vodka-vram), and the
`NtQuery` overlay figures of a89d025 (not in this area).

## 2026-12-10: vodka ports, host, descriptor, heap-feed and upload paths

Source: vodka (skuza-oss/vodka, GPL-3.0-or-later). Every commit there is by
its one named author, `skuza-oss`. These were compared with ours by content,
not by name. Every switch below defaults to vodka's behaviour and turns off
with `0`/`off`/`false`/`no`.

Ported:
- **AVX2 read in place** (a6ec222). `cmac-gpu/src/safecopy.rs`: reads of 64
  bytes or more use a 128-byte unrolled AVX2 routine. Faults anywhere in its
  copy range go to its own failure return. Our `rep movsb` routine is kept
  for short reads and for when the switch is off; vodka's `rep movsq` change
  to that routine was not taken. Vodka's `why != 4` change was not taken
  either, since our `read_only_why` has no 4. `CMAC_SAFECOPY_AVX2`, on.
  Tests (ours): every length and alignment against `rep movsb`, and a fault
  on a missing page.
- **Row-band detile** (bcda79b, 9b6eecb; larpcity/larp #3635).
  `cmac-formats/src/texture.rs`: a detile of 16 MiB or more is split into
  bands of whole tile rows, on up to 4 threads, with at most 3 helpers over
  the process. Our thick/slab slice base is kept. `CMAC_DETILE_THREADS`, on.
  Vodka's four tests came with it.
- **DONE_WAITERS** (b199bad; #4037). `cmac-gpu/src/pipeline/make.rs`: the
  pipeline done condvar is locked to notify only when a thread waits. There
  are full fences on both sides; vodka has one on the notifier only.
  `CMAC_DONE_WAITERS`, on.
- **Direct alias copies** (fb9c548). `cmac-gpu/src/texture.rs`: one
  `CopyResource` for alias textures of the same shape and format family, in
  place of two copies through a buffer. Ours keeps depth textures on the
  buffer path. `CMAC_ALIAS_DIRECT`, on.
- **Arena page keep** (682324b). `cmac-gpu/src/pager.rs`: up to 256 MB of
  arena pages that are given back stay committed. `CMAC_ARENA_KEEP` (MB):
  256 by default, 0 for the old decommit. A kept page holds its last owner's
  bytes, and a read after its release no longer fails. Test (ours) of the
  keep bits.
- **Lock-free `make_from` look** (43d60e8). `cmac-gpu/src/descriptor/host.rs`:
  a `made_ready` key per slot is cleared before any change and published
  after the making. A draw's look at an unchanged, ready slot takes no stripe
  lock. Ours also publishes under the lock when it finds the slot unchanged.
  Not in diagnostics builds. `CMAC_MAKE_FROM_FAST`, on.
- **Standing-table fast path** (6ccc959, simple form). `cmac-gpu/src/draw.rs`:
  a standing list under the same counts, owing nothing, with no twin or
  byte view, is placed without lending or copying it. This is the same as
  `stand()`'s no-op path, whose `found` is empty after every bind. The
  expanded form needs vodka's Lasts refactor and was not taken.
  `CMAC_STANDING_FAST`, on.
- **byte_views cache** (2d1dc51), narrower than vodka's. `draw.rs`: a byte
  view's single slot is taken again only for the same record, heap and
  class, under the same part, host list, live serial and counts, and only
  when `readable` called its memory steady. That is when a standing list
  would not look at its entry again either. Vodka keys by record for the
  whole list and skips `readable`, which can miss a barrier after a write.
  The cache is cleared with the single slots. `CMAC_BYTE_VIEW_CACHE`, on.
- **`HostList::uses` MRU cache** (6ccc959). `cmac-gpu/src/host.rs`: eight
  places (copy, states). The copy is zeroed before the states change, under
  the `named` lock, and read before and after the states, so torn pairs are
  never taken. It is cleared with `named`. It is not used for own copies,
  copy-back writes or diagnostics builds. `CMAC_USES_MRU`, on.
- **Wave-batched `mips_send`** (0208882; #4404 map lookup). `host.rs`:
  textures are found by map, and the barriers of ops in a row go in one
  call. A copy within one texture is its own wave and its texture moves as
  before; vodka skipped its barriers. `CMAC_MIPS_WAVES`, on (off: every op
  is its own wave, as before).
- **Heap gap** (2d1dc51, 43d60e8). `cmac-gpu/src/heapfeed.rs`: the bridged gap
  goes from 512 to 2048 bytes and the bridged budget to 1 MiB, as vodka. This
  changes a default, as vodka did. `CMAC_HEAP_GAP` (bytes; 512 is the old
  value). Large writes use the same gap to keep their order.

Already in our tree:
- The pager refusal backoff (#3746). Ours is more refined.
- The minimal-span `SetRoot32BitConstants`, from upstream.
- The lock-free region lookups (a89d025). Ours has `RangeSet` and
  `RangeSnapshot`.

Not ported (next RC):
- **The 8-shard fed heap and barrier-aware coalescing** (#3859, bcda79b,
  45c0aaf). This is about 50 KB of new heap-feed code against our different
  send path (`take_for_send`, foldsends). It is too risky for this release.
- **Lock-free `resource::hosted`** (abd2817). It is tangled with our
  placed-texture eviction (`sweep_placed_at` takes the host copy out under
  `try_lock`), which a `OnceLock` cannot do.
- **Dynamic-slot bitset allocator** (468eb24). It is self-contained, but
  `give_back` and its tests need adapting. `kept_dynamic` does not fit our
  `KeptSlots`.
- **HostList dirty mask** (45c0aaf). Upload dedup (931cd1d) was not compared
  in time.
- Out of scope, left to the submit agent: coalesced sends on by default,
  early texture ahead, and adaptive sendprep (0208882).

## 2026-12-10: vodka ports, VRAM, texture and memory

Ported from vodka (skuza-oss/vodka, GPL-3.0-or-later) into `crates/cmac-gpu`, for a tester's 8 GB NVIDIA card whose
textures stayed low or missing where vodka's did not (vodka is measured on an 8 GB card). Nothing lowers a texture or
a budget by card size; each behaviour has its own switch at vodka's default. Switches below are new unless said.

- **Native stream pool** (vodka's pager rework, its required-load and small-page fixes): `pager.rs`. The pager had
  lowered the title's whole streamed pool to the layer's share of the card (about a third of an 8 GB card); now
  only the ten category budgets are scaled and the title's native total stays, so required loads are not refused
  and retried. Small pages and blocks are counted against the budget before they are handed out, rolled back on a
  failure, and refused on an overflow. `CMAC_STREAM_NATIVE_POOL`, default on (`0`: the old lowered total).
  Commit c8c753c, with vodka's tests adapted.
- **Views from the first filled level** (vodka's #764): `texevents.rs`, `texlevels.rs`, `texture.rs`,
  `descriptor.rs`, `host.rs`. A placed texture's views start at the first level whose bytes are mapped, watched
  for eight frames and remade when more arrive (no black up close while the finer levels stream).
  `CMAC_FILLED_LEVELS`, default on. The drain remakes its views instead of mirroring them past an unchanged
  record (black squares after a drain): `CMAC_DRAIN_REMAKE`, default on. Commit cecdeb3.
- **Size-segregated texture heaps** (vodka ed07de8, its 8 GB heaps): `d3d12ma/shim.cpp`, `texheap.rs`,
  `cardmem.rs`. Textures that are no targets go to pools by size (1 MiB or less, to 4 MiB, over 4 MiB), best fit;
  multisampled textures get their own heap; the largest heap is 32 MiB on a card under 10 GiB, 64 MiB otherwise.
  `CMAC_TEX_POOLS`, default on (`0`: the pools as before); `CMAC_TEX_BLOCK_MB` (8 to 256, unset) sets the heap
  size. Commit 16f412f.
- **Pipeline commit throttle** (vodka 5120b1b, its #129): `pipeline/make.rs`. During the menu's hold and the render
  phases' wait, workers past the first two wait before taking a pipeline while Windows' commit headroom is under
  4 GiB, until it is over 6 GiB. Read through this tree's `system_commit`, beside upstream #4499's drawn-pipeline
  guard (which stays). `CMAC_PIPELINE_COMMIT_WAIT`, default on. Vodka's `CMAC_PIPELINE_WORKERS` is read as a third
  name for the worker count, after `CMAC_PRELOAD_THREADS` and `CMAC_PRELOAD_CPU`. Commit 3d339d5.
- **Driver cache walk** (vodka's `drivercache.rs`): merged into ours from DropItLikeItsHot. Allocations skipped
  whole in a few queries, views under 4 MiB not asked their name, idle priority, a pause every 128 steps, each
  piece taken out only while its range is still the cache's view. Our switches and defaults stay. Commit ff509af.
- **Idle spare heap of card buffers** (vodka 4880fc4): `heaps.rs`, `host.rs` (one line in the sweep). On a card
  under 10 GiB at the layer's target, the 128 MiB spare card heap empty for five seconds is released.
  `CMAC_SPARE_TRIM`, default on (vodka has no switch).

Already here, nothing to port: USER_ZERO (#2811, `emit/lower.rs`); the two shader replacements we ship (vodka keeps
both, none of its retired 13 is ours); the 4K UI pool (`hooks.rs` `ui_pool_for_resolution` covers 4K and the Series S,
a different design from vodka 7405f43); dstorage's unrun reads (#2231); descriptor normalization, the ownerless cap, placed raw
views and ownedslab; no `SetResidencyPriority` on placed resources here (vodka's 0x887A0001 fix has nothing to fix).

Not taken, and why:

- The live slab (vodka c446437): bound to its rewrite of the ray tracing replacement shaders (the shader agent's).
- Placeline: overlaps the submission work (vodka-submit) and is risky alone.
- `cold_skip`: the CPU upload path (vodka-host's).
- Sweep-free: the upstream sweep already runs without settling.
- Cardwait: submission waiting (vodka-submit's); a release wait that can end a run after 30 s.
- Vodka's alias pool residency (no high priority on cards under 10 GiB, citing #4650): ours keeps
  `CMAC_RESIDENCY_ALIAS_POOL` on, as our #4650 run on an 8 GB card measured the opposite. For a decision.

Needs a run on an 8 GB card: streaming in a dense area (native pool, required loads), close-ups for black or low
levels, VRAM use with the new heap pools, the pipeline preload on a PC with little commit headroom.

## 2026-12-10: vodka ports, features

Branch `port/vodka-features`. vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza) is a LarpCity fork; its user-facing
features and stability fixes were compared with this tree by content. Each item below names the vodka commit and,
where vodka names one, the original author. Every new behaviour has its own switch at vodka's default.

- **Depth of field, dark screen edges, heat haze** (`depth_of_field` / `CMAC_DEPTH_OF_FIELD`, `dark_edges` /
  `CMAC_DARK_EDGES`, `heat_haze` / `CMAC_HEAT_HAZE`; all on = the title's look; read once at the start). vodka
  16cf2f1 and c8f4ca2, which ported the strips from Darner (TrustNo1, v2026.12.04.01), which had them from VIda and
  ZiZc3's VI-Patch ("No Dark Edges"); gamingwithhomie/larp PR #591. New `cmac-shader` `emit/postfx.rs` (whole, the
  header scrubbed) patches the console code before translation, only in programs of exactly the shape looked for and
  never in one with a code rule by hash; it is part of `sources()`, so the first start after this change translates
  every shader once again. `cmac-gpu` `shader_cache.rs` reads the rows once at the first translation, sets the strips
  around each translation and keys only the changed programs apart (`postfx_key`); `pipeline.rs` keeps a stripped
  program's translation over its replacement (`shader_replace::has`). vodka's composite vignette strip is not wired:
  our `vignette` row stays the live `screenfx` one, and the dark edges row overlaps it (ours already neutralises the
  screen gradient with `vignette` off).
- **Aim and speed vignette** (`aim_vignette` / `CMAC_AIM_VIGNETTE`, on; build 1.0.2.1 only). vodka 16cf2f1, after
  Darner's vi_patch (ZiZc3's VI-Patch by way of VIda). `cmac-game` `hooks.rs` `AimVignette`, `apps/cmac` `hooks.rs`
  `aim_vignette`: with the row off, the two `jne rel8` guards of the exposure spot meter's aiming and fast blocks
  become `jmp rel8` (both compared first, the first put back if the second fails). Nothing is patched at the default.
- **Draw distance, crowd and traffic** (`draw_scale` / `CMAC_DRAW_SCALE`, `crowd_density` / `CMAC_CROWD_DENSITY`,
  `traffic_density` / `CMAC_TRAFFIC_DENSITY`; 100% = the title's own; live). vodka 225e47f, after larpcity/larp
  #2563. The draw scale writes `object_detail_distance` (vodka's `lod_scale`, renamed here), `grass_lod` and, below
  100%, the inverse of `small_cull_threshold` into the title's block, only where those fields are at the title's own
  (`cmac-hle` `settings.rs`). Crowd and traffic: new `cmac-hle` `population.rs` (whole) and five detours of the
  title's density getters (`cmac-game` `Population`, `apps/cmac` `hooks.rs` `population`) that multiply the returned
  `xmm0`; they are placed at every start (at 1.0 nothing changes) and a group not placed whole stays at 1.0. The
  getters' class names in vodka's comments were replaced by plain words.
- **20 FPS cap** (a `frame_rate` choice). vodka 968eb93, issue #144. No switch: one more value of an existing row.
- **Native / DLAA on Series S** answered as Quality, with one warning. vodka 5fc8088 by Dal Cerro Enzo (endcerro),
  vodka PR #46: the title asserts at a native render size on a Series S (`cmac-gpu` `dlss.rs` `asked_scale`). No
  switch: it only keeps the title from its assert. Ultra Quality (0.77) and Native were already rows here, and 0.77
  was already told to NGX as MaxQuality (vodka c040410 / 0a58b07). vodka's menu hiding of Native on Series S is not
  ported: the row shows it, the layer answers Quality.
- **Stall stacks at the first report** (`CMAC_STALL_STACKS_FIRST`, on; `0` = at the second, as before). vodka
  968eb93, issue #122: every thread's stack at 20 s without a frame, before the title's own 30 s watchdog ends the
  process (`cmac-gpu` `stall.rs`).
- **RT-HOST notes on stdout** (`cmac-shader` `emit/sites/plan.rs` `note`). vodka f12cd37, issue #42. No switch: a
  log line's stream. `plan.rs` is a scoped source, so only programs with ray-query sites translate again.
- **Display kept awake** (`CMAC_KEEP_AWAKE`, on). vodka f12cd37, issue #96: `SetThreadExecutionState` (continuous,
  system and display required) from the start of the title to the end of `run` (`apps/cmac` `run.rs`).
- **A destroyed window with no window of the title's ends the process** (`CMAC_EXIT_ON_LOST_WINDOW`, on). vodka
  f12cd37, issue #121, adapted: vodka exits at once when the swap chain's window is gone; here the #1325 path (a
  new window of the title's takes the swap chain again) is kept, and only after 5 s with no visible window of the
  title's does the process end, with exit code 0 (`cmac-gpu` `host.rs` `lost_window_ends`).

F1 rows: `depth_of_field`, `aim_vignette`, `dark_edges`, `heat_haze` in Display > Screen effects (after lens flares);
`draw_scale`, `crowd_density`, `traffic_density` in Graphics > Quality, new section `look.section.world_detail`
("Draw distance and population"). Strings in all nine locales.

Not ported:

- **Motion blur**: ours is already the title's own field (0x56C), as vodka's.
- **Simple F9 overlay** (vodka b957aa7, `CMAC_PERF_OVERLAY=mini`): ours already cycles Off, Small, Medium with F9, and
  `mini`/`small` pick the small panel.
- **Borderless letterboxing** (vodka 2a14e27, SixEyedVixen, PR #22): already here (`planes.rs` `aspect_viewport`,
  `CMAC_STRETCH`, the `+stretch` row).
- **Controller prompts at start** (vodka b957aa7, XInput): already here (`run.rs` `pick_prompt_style` with
  `xinput_pad_present`).
- **VI-Ultrawide** (vodka 0e0b3ca, e414efc): needs `miniz_oxide` 0.8, which is not in the offline cache (only 0.9.1);
  it also renames the game's executable in the game folder, scans memory from a patcher thread, is started from
  vodka's mods loader, and would clash with this tree's own ultrawide output (`hooks::ultrawide_output`,
  `hud_virtual`).
- **Crash classification and the 1455 banner** (vodka f12cd37 #119, 570d8d6): vodka's launcher code; the launcher is
  another agent's.
- vodka f12cd37's other parts (XeSS download, DLSS-G re-arm, BLAS fast trace, retired replacements, recording
  threads) belong to other areas or are never-port items (runtime downloads).

## 2026-12-10: vodka ports, audio

From vodka (skuza-oss/vodka, GPL-3.0-or-later), its audio work against crackle and hitches. Every switch defaults to
vodka's default. Tests run the earlier behaviour unless they ask for the new one (`audio.rs` `tuning()` under
`cfg(test)`, `apu::asynchronous()`), and the new behaviour's tests pass it explicitly.

- **libopus 1.5.2 and libdeflate 1.27, vendored** (682324b, from the Bandaid LarpCity fork's Tier 1 CPU pack):
  `third-party/opus-1.5.2`, `third-party/libdeflate-1.27`, built offline with `cc` (already locked) by the new crates
  `cmac-opus` and `cmac-deflate`. The Opus decoder (`apu.rs` `Decoder`) uses libopus unless `CMAC_OPUS=pure`
  (or `opus-pure`, `0`), with opus-pure kept as the fallback. The storage emulation's zlib (`dstorage.rs`
  `inflate_into`) uses libdeflate unless `CMAC_INFLATE=zlib` (or `zlib-rs`, `0`). Tests compare each with the old
  path. What lies in the destination past a stream that ends short of it need not match: zlib-rs's fast copies write
  scratch there (the test found it). The decompressed bytes are the same, and the title's chunks fill the
  destination exactly.
- **Async Opus decoding and DSP convolution** (6afd6b4, LarpCity #3858; priorities from 43d60e8 and f57e5a4 v0.5.1):
  `CMAC_AUDIO_ASYNC` (on unless `0`). The Opus commands run on 1 to 4 `cmac-apu` threads, and a stream's commands
  all go to one thread, in order. Results are dequeued once done, and the event is re-signalled while signalled
  results are owed. The DSP's convolution blocks run on 1 or 2 `cmac-dsp` threads, with the input copied when
  submitted, at most two blocks per stream in flight, and the ticket completed after the output is written. Both
  pools run at `HIGHEST` on every CPU (v0.5.1) with denormals flushed. Disconnect and deactivate wait for work in
  flight. A DSP connection disconnected before its streams is kept for them. A panic in a command fails it (E_FAIL)
  and turns its stream off. A thread that will not start falls back to running the work where it was queued.
  Decoders of deactivated streams are pooled per connection (GIMZZY v3.0.0, b766927).
- **O(1) sequential XMA frame reads** (6afd6b4, LarpCity #3828): `xma::PacketCursor` and
  `read_frame_into_with_cursor`, used by `audio.rs` `decode_tuned`. The cursor resets on an input switch, a read
  from the start, a missing input, a used-up input, the end and a loop jump. Ours differs from vodka in one way:
  a frame's number is kept only when its start lies on the packet's chain of frames. On a damaged stream vodka's
  cursor could give another next frame than a full scan; the new test caught it, and ours always agrees.
- **GIMZZY v3.0.0 suite** (b766927), all in `audio.rs`:
  - `CMAC_AUDIO_PRIORITY` (on): the XMA decoder thread runs at `TIME_CRITICAL` in MMCSS "Pro Audio" (avrt
    resolved at run time). An explicit `CMAC_XMA_PRIORITY` still wins. With the switch off, the old default of
    above normal applies. **The effective default changes from above normal to time-critical.**
  - `CMAC_AUDIO_BUFFER_MS` (60, max 500, `off`): the decoder decodes up to that much ahead, two frames per step,
    and the pass is bounded at 64 rounds. The title's read command refills the freed blocks from it at once, under
    the ring lock, with `try_lock` on the voice (it never waits).
  - `CMAC_XMA_HOLD_MS` (50, max 1000, `off`): when the input runs dry, the voice is held warm. The title is told
    at once, and the partial block and decoder are kept until a refill or the timeout. A context with an overlap
    buffer still saves its carry and ends at once (ours; vodka has no carry).
  - `CMAC_XMA_REFILL` (on): an ended voice goes on when refilled, which was already our behaviour. `0` keeps it
    ended.
  - Per-context voice buffers are pooled: made at context allocation, taken on enable, returned on disable.
- **Denormals and title priorities** (`placement.rs`):
  - `CMAC_DENORMALS` (flush unless `keep`; b766927): FTZ+DAZ on `title_thread()`, on every title thread through
    a `CreateThread` start wrapper, and on the XMA decoder, `cmac-apu` and `cmac-dsp` threads.
  - New hook `SetThreadPriority` (a89d025 MiniXS #501, and f57e5a4 v0.5.1): title threads are capped by
    `CMAC_TITLE_PRIORITY_MAX`, which defaults to `ABOVE_NORMAL` on 12 logical CPUs or fewer and to no cap above
    that; `off` disables it. `TIME_CRITICAL` (the title's mixer) is always kept. The cap has to come with the hook,
    since the TIME_CRITICAL fix lives in the hook.
  - New hook `SetProcessPriorityBoost` (b766927): Windows' wake boosts are kept unless `CMAC_PRIORITY_BOOST=0` or
    `allow`.
- Not ported:
  - vodka's two XMA decoder workers. Out of this task's scope, and risky against our SLOT/DIRTY scheduler.
  - `CMAC_ARENA_KEEP` (682324b), which is upload and heap work for another port.
  - XMA's two-level VLC and `quant_table()`, already in this tree.
  - vodka's reset of the read bit on a used-up input, which is not audio-crackle work.
- No NVIDIA gate: these are CPU-side audio fixes, not NVIDIA workarounds, so AMD and NVIDIA stay alike.

## 2026-12-10: upstream LarpCity sync (main to 712074ef, the release lines' rc.4)

Checked against larpcity/larp (GPL-3.0-or-later) on 2026-12-10: `main` 712074ef ("test(core): keep crash report
facts reads nonblocking (#5714)"), `release/v1.3.1` 68ab8ca4 (tag `v1.3.1-rc.4`), `release/amd-v1.3.1` 2554c234
(tag `v1.3.1-amd-rc.4`). `release/arc-v1.3.1` (d9456f1c, Intel) and `release/linux-v1.3.1` (8e011c68) were not
taken: out of scope. rc.4 of both release lines is rc.3 plus a merge of dd35cab6, the forge's own `main` (its PRs
merged as "Merge pull request ..." from e221ce2a, not on GitHub's `main`); the NVIDIA line adds 68ab8ca4 on top.
Upstream's order was kept: GitHub `main` after d540178 first, then the forge PRs. Each was cherry-picked in a
scratch clone onto this tree's `nvidia/cmac` and copied back file by file.

Taken from `main` (d540178..712074ef): 3ca3bab3 #5567, 1a0ed804 #5573, f4980f31 #5577, d6fd6e06 #5575,
17ee07f4 #5576, eb95c2e6 #5581, d2341a22 #5584, fc8f8a8a #5586, bbebd794 #5591, 25008a4a #5594, c81c6710 #5598,
7f3ff913 #5609, dc607460 #5602, 644cb33b #5620, fa410e3f #5614, db509d57 #5616, e674cb49 #5617, ef2e77cc #5629,
09519351 #5627, 547da3b0 #5635, f72bad6b #5632, 1847d32a #5631, b99238c7 #5646, dced5865 #5648, 5493b08c #5645,
e27c3b61 #5660, e0697ebf #5653, e5c495ea #5668, 13887255 #5666, 7605b88d #5664, 7b6c3f9f #5663, 721e0822 #5672,
278c8452 #5673, 86a3ea8b #5678, 01aa86c1 #5677, b5f7d571 #5676, bd3ab0cc #5679, 5b7bb08e #5681, a2d29812 #5682,
dd542c0c #5684, 1414bcaf #5700, 5cd3b85d #5699, afb2f9bf #5688, a3a981f8 #5687, f5fb9e26 #5690, 313c3ae8 #5710,
30938fca #5712, 712074ef #5714 (and the Turkish locale value fixes 2e896788, 2344b09d, by key).

Taken from the forge (the rc.4 merge, in its order): #973 follow-up b173def0, #3321 9856407c, #3364 5dd352bb,
#4189 98bdf099, #4568 6e88ba30, #1893 4c21c0d5, #3102 04fb26d6, #4570 25f0f250, #3563 140df598, #3655 6bd4a382,
#3669 7a9368d0, #4079 dda1e352, #3436 2b0f1c53, #3260 70510846, #3261 14817cd6, #2998 622825dd, #3531 b01de859,
#716 48b2e3d1, #3541 ffb86cd9, #4219 44bb96fb, #3298 ebb228fe, #2469 46829ac0, #3899 198904f5, #3169 6d4aaab8,
#4042 c4c24f6d, #1117 13f3bf83, #2577 717046b8, #4257 19d72ecf, #3606 4e8b01cc, #2335 4bb32aac, #2668 d04b4b03,
#3284 4400d6c3, #3279 18bd146e, #3198 a5583c05, #2815 26c09bd3, #3590 3d394c5c, #3619 dd35cab6. The forge's
ziplogs and #973 commits this tree already had came in empty.

Taken by hand (conflicts, what was kept):
- #5573 allocators: upstream's thread-affine `home` beside this tree's `born` (`CMAC_ALLOCATOR_TRIM`).
- #5616 insertq thunk: upstream's file whole; it replaces this tree's own fix of the same fault and no longer leaks
  a slot per fault once `TRIED` is full (the leak noted in the review above).
- #5646 shadow/watch: this tree's `sync_written_bounds`/`trim_found` kept before upstream's zero-alloc scan; both
  test sets kept; this tree's windows' copies (`Card` in the window path) get the new `has_dirty`/`has_sent` hints.
- #5660 wheel radial panels: beside this tree's wheel-phone switch; #3364's delivery uses the panels flag.
- #5653 `CMAC_ALIAS_SHARE`: upstream's switch words, and this tree's `10` (by the budget) still means automatic.
- #5673 graphics queue lock: this tree's `send_ahead`/`send_held` kept, each submission under `with_queue`.
- #5690 streaming pressure: upstream runs it always; here it is behind `CMAC_STREAM_PRESSURE` (off), as nothing may
  lower textures by itself for the card's size. Its 2400 MB floor, 1/32 margin and 32 MB heap blocks under 10 GiB
  were taken as upstream has them.
- #1893 keyboard driving live: this tree's look.rs structure kept; the row applies at once.
- #4570 Controls rows through the live store: this tree's env/CLI-fixed display checked first, then upstream's
  store routing; the mouse rows (sensitivity, Y and wheel inversion) and auto-center with its hook no longer wait
  for a restart; the mouse test lock is the module's.
- #3563 frame cap at once: upstream's `CAP`/`paced` put into this tree's clock (`effective` paces by the title's cap
  first, then this tree's cap above 60 and the frame-generation share); `set_cap` rebases the clock.
- #4079 LOD hold: this tree's `applying` still matched the old `lod_scale` key, so the hold never followed
  `object_detail_distance`; fixed with upstream's `LOD_KEY`. The F1 cheats' update point stays first in `asking`.
- #2469 commit guard: this tree's shared `host::system_commit` with upstream's page-file ceiling.
- #3169 small copies packed: AMD only, upstream's default (`CMAC_PACK_COPIES`).
- #1117 3840x1200: this tree's preload pass kept beside upstream's `uses_native_ultrawide`.
- #2577 4x deadline: in this tree's non-midframe branch; the midframe branch is as it was.
- #3606 quoted folder variables: `mods.rs` (MFG Unlocker) left out; `CMAC_MFG_UNLOCKER_DLL` dropped from the doc's list.
- #2335 RT counts: this tree's off/on log line kept before upstream's allocation.
- #2668 cinematic bars: upstream's helpers before this tree's `record` attribute.
- #3279 two start reasons: both keys added in all nine locales with upstream's translations.
- Docs (#3655, #3899, #1117, #3169, #3198, #2815, #3590, #3619): this tree's text kept, upstream's rows and lines
  added where this tree has the feature; the title id written as `<title id>`.
- Locales: this tree's layout kept, values taken by key only where the English matches; `it` and `ru` not added.

Left out:
- bde23eb2, 24a9978e, 7b23e547 (`docs/architecture.md`, not in this tree); a6673da4 (`tools/`); ec73f635
  (OptiScaler/Arc advice); bcec2b08 (a test of a crash table entry this tree lacks); 14bd1def (Linux RADV doc).
- #3907 cc19f6bd (`tools/frame-report`).
- #3574 7c9ff1ee and #4408 5cfdc250 (F10 menu tab and highlight): their code lives in `crates/mudskipper-menu`
  (`paint.rs`, `c.shape(..., !active, ...)`, upstream uses `true`), which this agent may not edit. Next RC, for
  whoever owns that crate.
- 68ab8ca4 (HDR nits presets in the variable warning): HDR is removed here.
- The rc.4 merges' own resolutions: MFG Unlocker lines in `mods.rs`; the variable-warning value list (not in this
  tree); AMD `defer_compute` (not taken in the earlier AMD sync).

New switches: `CMAC_FSR_FG_VERSION` (unset: the newest provider, falling back), `CMAC_WHEEL_RADIAL_PANELS` (off),
`CMAC_PACK_COPIES` (on for an AMD card under a 10 GB budget on Windows, as upstream), `CMAC_STREAM_PRESSURE` (off;
upstream has no switch and runs it always).

## 2026-12-10: vodka ports, shader translator, ray tracing and replacement shaders

Source: vodka (skuza-oss/vodka, GPL-3.0-or-later), compared with its base (upstream 67a25de, vodka ce75e9b) by
three-way merge onto this tree's files. `precise` and the `view_heap_layout.hlsli` constants of this tree are kept
in every merged shader (vodka strips `precise` and writes the 1M-slot heap's numbers). Commits named by vodka's
short hash; "Antigravity" is the author vodka's history gives for its sprint commits, skuza-oss for the rest.

Taken (in `shaders/replace`, each file with a dated note naming its commits):

- **`RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES`** (d582f18 Antigravity, c446437 skuza-oss): added to every `RayQuery`
  of the compute replacements that have one (48 files). The host builds triangle bottom levels only, and the
  translator's own ray queries already set it (`emit/rayquery.rs`), so no hit changes. No switch (HLSL text), every
  host.
- **RaytraceVBuffer release counters** (d582f18, c446437): the six RaytraceVBuffer replacements (08e50a38,
  0fa0a1fc, 381ef164, 41d94341, 6d7fe774, 8e5d070d) compile `rt_count`'s u252 atomics only with `CMAC_RT_COUNTS`
  defined; vodka measured 6d7fe774 at 0.43 ms a frame on average with them and under 0.1 ms without. Switch:
  **`CMAC_RT_COUNTS=1` at build time** (`apps/cmac/build.rs` `build_defines`, default off as vodka has no way to
  turn them on); the define set is recorded in `target/shader-replace/defines.txt` and a change rebuilds every
  replacement. Without it the diagnostics report's "read by replacements" counts are 0. With them in the same
  files: c446437's per-slot `view_shift` read once (`shifted_by`), and def3cc7 (Antigravity)'s table-list loads
  without the shift-and-back, `resolution_row`, and the per-bin lane counts by ballot (the files are
  `[WaveSize(32)]`, which that loop needs).
- **#1418 purple outlines** (larpcity/larp #1418, by vodka ed07de8): NaN and empty-pixel guards in b96880482a17f632
  and c4183d3cbee28e8e (`safe_rsqrt`, `safe_sqrt`, guarded divides, no object read for a pixel with none), and the
  colour LUT coordinate guard in 7c649c422f6208e4 (`lut_finite`, `lut_log2`). Every host, no switch.
- **Our two pixel replacements**: 7c649c422f6208e4 takes def3cc7's later list-word loads and the tone curve's
  dwords read as 4+4+2 instead of 10 loads, plus #1418 above; vodka's rewrite of it (ff9ebc0) is not taken: it
  drops the legacy multiplies, medians and NaN forms the file keeps, so its results leave the translation's.
  c3f65a5eb6b8cbb3: vodka only stripped and restored `precise` there; nothing to take.
- **Compute replacements vodka has and this tree lacked** (8): 0908c3a85098c08c, 2dc364df5d3278b8,
  34fb51b8a0312e82, 940c2635dc1312f4, a25ed0e3d4d521ba, eae3498e6553afa8, f0c91b4d2578f5bf (Antigravity: 5ffa8f6,
  7cc0980, ff9ebc0, 491d131) and b1317a69b11072be (skuza-oss, efcd2ae). Moved onto `view_heap_layout.hlsli`, so the
  build makes their 2M-heap variants too; the title's own program names in their headers are replaced by plain
  descriptions. Seven are `[WaveSize(32)]` with groups of one NVIDIA wave and all were measured on NVIDIA only, so
  `crates/cmac-gpu/src/shader_replace.rs` (`NATIVE`, `native_allowed`) uses them on an NVIDIA host only; cmac on
  AMD keeps the translation for those programs. Switch: **`CMAC_NATIVE_REPLACE`**, default on (vodka ships them);
  `0`/`off`/`none` leaves them out on NVIDIA too. Test: `vodka_native_replacements_are_nvidia_only_and_switchable`.

Already in this tree (nothing to port): #3758 CFG simplification (upstream 3cc15173, `opt.rs` `simplify_cfg`);
#4434 cold-compile dedup (upstream 1243a7b0, `pipeline/make.rs`); vodka's `trace_shadow_rays.hlsli` change
(`shows_structure`).

Not taken:

- Graphics-stage replacements vodka has and this tree lacks (13: 64ea0f34, 6539386a, 43e24028, 43fc2af1, 456f02b5,
  2d0cace6 pixel; e732a8b4, 1d7b3021, 23f70fe3, 25ebc920, 72c739b6 vertex; f841ad74, 5bd95fde mesh): vodka retires
  each of them itself (`shader_replace.rs` `RETIRED`) for lacking the #2811 USER_ZERO fix. The four foliage and
  ground-cover meshes vodka dropped in 0.4.9 (adc5c689, 89a62261, a6a6702e, b7a81f5b) are not in it either. The
  includes only those use (`tiled_light_rect.hlsli`, `ped_mesh_common.hlsli`, `prop_foliage_gbuffer.hlsli`) stay
  out. (2026-12-20: c11eb66 and d2a7576 brought eight of the 13 back all the same, in 2.1.0 to 2.1.3. 2026-12-22:
  retired again, see `CMAC_STALE_ROW_FIXES` below.)
- vodka's `precise` stripping (d582f18; `#define P` emptied in 6871d6e4, 926c46ba, a10179ab, whose only change it
  was).

Next RC (not finished in time, nothing of them in this branch):

- **#2806 shadow-mask atlas layout** (vodka 6640001 "from community cmac", refined in efcd2ae): the atlas byte as
  `round(63 sqrt(v)) << 2 | min(class, 3)` in seven replacements (96ccb14e, 0e64f14f, 002e93a6, 07c93bfb,
  dbdbf362, b1eb5db3, c0782359) and two `by_hash/code.rs` patches of the translated writers e6ac855a4cddb16d and
  eb9a057a81d18c42, with vodka's `tests/shadow_atlas.rs`. The shader half alone would mix two layouts, so none of
  it is in. It may be the cause of the RT local-shadow blocks on NVIDIA; needs an in-game check.
- **191ecaed66eea3b1** (efcd2ae): the tile list as `RWBuffer<uint>` with an atomic OR for the tile mark. Rests on
  the UAV view being R32_UINT, and vodka changed cmac-gpu's typed-buffer atomics at the same time; not checked.
- **cmac-shader passes**: `meshexact`, `interphigh`, `f16native`, OceanDrive's `fold_simple_diamonds`, 4-lane
  descriptor loads, the Sprint 1-8 / #3145 DXIL passes (vodka's `opt.rs` is 13,130 lines against this tree's
  3,878; a three-way merge leaves 40 conflicts), and `narrow_raw_loads` with PR #142's RTX 50 fix (968eb93).
- **Ray tracing**: `PREFER_FAST_TRACE` / `CMAC_RT_FAST_TRACE` with vodka's fix #66 (f12cd37, top-level queries
  only).
- **#4038 parallel shader indexing**: vodka parallelised the old `parse_shaders`; this tree has upstream's
  streaming `shader_index` (`pipeline/created.rs`), so it needs its own bounded-memory version.

## 2026-12-10: vodka launcher ideas

From vodka (skuza-oss/vodka, GPL-3.0-or-later), its Tauri launcher, by skuza: ideas ported into our own Win32
launcher (`apps/mudskipper`), not its code base. The launcher window was not rewritten.

- **Updates from GitHub Releases** (dd127ce, `launcher/update.rs`): about a second after the window shows, and from
  Info's new CHECK FOR UPDATES, the launcher asks `api.github.com` for the releases of `update::RELEASES`
  (this repository, one constant). A finished release newer than this build is offered with a Yes/No
  question; release candidates (GitHub prereleases) only with `MUD_UPDATE_TEST_BUILDS=1` in Extra settings or the
  environment. On Yes the release's `mudskipper.exe` (else a `mudskipper*.exe`) is downloaded beside the launcher
  as `.new`, its SHA-256 checked against the release's `SHA256SUMS.txt` while it downloads (Windows' own BCrypt),
  then the running exe is renamed to `.old` and the new one takes its name, rolled back where that fails; the new
  launcher is started and the old one closes. An earlier `.old` goes to the Recycle Bin, or is renamed aside where
  the drive has none: nothing is deleted. WinHTTP through `windows-sys` (no HTTP, JSON or hash crate is in the
  lock file; a small JSON reader of our own), GitHub's hosts only, a 1 GB limit, no token ever. A check that fails
  for any reason (the repository is private for now: GitHub answers 404) says only "Couldn't check for updates."
  in the status line, in place of "Ready." at the start and always from the button, with no box. Play and the
  button wait while an update is put in place; the window does not close during the renames.
- **Plain-words crash causes** (3de473b, 570d8d6, `launcher/crash.rs`): after a failed run the launcher also reads
  the engine's crash log of the last two minutes (cmac's `cmac\data\*\crashes.log`, Mudskipper's
  `data\*\crashes.log`) and tells the likely cause and its fix in the display language for 0xC0000005,
  0x887A0005/6, 0xC0000409, 0x80000003, os error 1455 and exit 78 (with NVIDIA-driver and AMD-compiler crashes
  told apart from the log). The doctor's findings that name a place or a file stay first; its general ones give way
  to the table. The messages name no game files.
- **Release practice**: the updater installs only a release with a `SHA256SUMS.txt` asset listing its exe
  (`sha256sum` format). The CI release and the RCs uploaded from this PC have none yet; until one is added, the
  launcher offers to open the release's page instead and installs nothing.

New switch: `MUD_UPDATE_TEST_BUILDS` (default off): offer release candidates too. Not added to the parity files
(the brief).

Not ported: vodka's download mirror (72771cb; its host name), its game-files check (names the game's files), its
settings-for-VRAM preset (no card-size tiers here), its AMD warning (both engines run on AMD here), its save import.

Next RC (written, not wired, kept out of this branch): the PC SETUP tab of vodka's `pcsetup.rs` (63c69fa,
570d8d6): page file, hardware-accelerated GPU scheduling, NVIDIA driver version, the GPU used on two-GPU PCs,
controller remappers and overlays, memory and disk, NVIDIA shader heap and cache, with fix buttons asking first
for administrator rights or a restart; and a first-start setup page.

## 2026-12-10: round 2, how work is sent to the graphics card

Branch `port2/vodka-submit`. What is ported comes first; the plan after it covers what is not done yet, in the
order to do it. Checked: clippy (`-D warnings`) and tests for `cmac-gpu`, `cmac` and `cmac-hle`. Not built for
release, not run in game.

Ported:

- **Deferred command lists** (`CMAC_DEFER_LISTS`, **off**; `1`/`on`/`true`/`yes` on; `auto` tries threads of ours
  and the title's in turn and keeps the faster. `CMAC_THIN_THREADS`: translating threads, default half the logical
  processors, 2 to 8).
  - What it does: a title list call only writes its arguments down; threads of ours (`cmac-list-N`) replay the
    stream through the list methods there were, on a list of ours. `ExecuteCommandLists` takes the lists of ours,
    each translated to its end.
  - Sources: larpcity/larp #3863 by Jonas G. Morsch, the lock per persistent table by happyrain01 (forge branch
    `JonasGMorsch/split/defer`, 679812f4 on 9b3d8db9). vodka (skuza): a6ec222 the port, 8d16ed3 per-thread stream
    pool, 2d1dc51 one lock a chunk, 225e47f the thread count, 9ac7af7 batch-stealing `thin::submitted` with
    promotion, 9ce1d88 (0.5.2) COM objects pinned until a recording is translated.
  - How: a real three-way merge of the upstream branch from 9b3d8db9 into ours (10 files, one conflict, in
    `list.rs` `with_state` against our `with_state_raw`), then vodka's `thin.rs` taken whole with upstream's PIX
    methods kept in its table test. `thin/adapt.rs` is the same in both.
  - Where: new `cmac-gpu` `list/thin.rs`, `list/thin/adapt.rs`; hooks in `list.rs`, `queue.rs` `execute`,
    `draw.rs` (`set_table_noted`, `table_reading`), `descriptor.rs` and `tablefill.rs` (`will_write`), `host.rs`
    (`thin_frame`), `dlssfg.rs`, `cmac-hle` `lib.rs`, `apps/cmac` `hooks.rs` (the global table hook).
  - Ours on top: the F2 pictures (`overlay/pictures.rs`) key a copy by the list the submission will name
    (`submitted_as`), as frame generation's inputs are.
  - Why off: vodka turned it on in 6d08b4d, but all of its commits for this are dated 2026-12-10 and 0.5.2
    already fixed a crash in it. Upstream keeps it off and experimental until the title's writes to persistent
    tables 32 and 33 outside a rewrite are locked or shown harmless. That needs the title.
  - Why it should be right with the switch on: every method of our list table is written down or kept on purpose
    (upstream's test passes on our table). What follows `execute` (`submit_cut`, `CMAC_SEND_AS_PREPARED`,
    `CMAC_FOLD_SENDS`, the frame generation hook) sees only lists of ours. No hook added to `hooks.rs` since
    9b3d8db9 touches a list. The thread-locals new in our tree are set and read inside one call.
  - Left for vodka-host's area: vodka 2d1dc51 takes `table_reading` after the standing-table fast path
    (`CMAC_STANDING_FAST`) instead of before it. Only speed, and only with the switch on.

- **Card wait** (`CMAC_CARD_WAIT`, **off**; `report`; `1`/`on`/`watchdog`. `CMAC_CARD_WAIT_BOUND_S`, 30; `0` no
  bound). New `cmac-gpu` `host/cardwait.rs`; `host.rs` `wait_card` and the wait of a synchronous submission.
  - `report`: a wait for the card that took a second or more is said when it ends.
  - `watchdog`: the wait is made a second at a time. A removed device ends the run with that reason. After five
    seconds a diagnostics build lists what the card holds. After the bound the run ends with what was waited for.
  - From vodka b766927, its port of GIMZZY's card wait. With it: the listing of unfinished flights no longer
    waits for the line's lock (a diagnostics build only).
  - Ours on top: the bound counts the one-second waits that ran out, not the clock, so a PC that slept in the
    middle of a wait is not taken for a stuck card.
  - Why off where vodka has the watchdog on: the bound ends a run that today goes on once the card answers, and
    our tree feeds the title's watchdog during long pipeline builds. That needs the title to judge.
  - `host/sweepfree.rs` of the same commit (`CMAC_SWEEP`, `CMAC_BURY_LAG`) is not ported: upstream's sweep
    already runs without settling the flights (the VRAM section above says the same).
- **Empty groups take the mark before them** (`CMAC_REUSE_MARKS`, **on**; `0`/`off` off). `cmac-gpu` `host.rs`
  `Host::send_groups`, `plan_group_actions`. A group of a submission that no list is left in (a title list of
  state and a value write alone, left out of the call) was sent as an `ExecuteCommandLists` of no lists with a
  fence signal of its own. It now takes the signal behind the group before it; a leading one is signalled with
  no call. The moment the mark is reached is the same: nothing runs in between. From vodka 7a943dd with its
  test; on because vodka has it with no switch and the plan is tested. The rest of that commit's list skipping
  is already here (`CMAC_SKIP_EMPTY_LISTS`, `CMAC_OPT_SKIP_UNTOUCHED_LISTS`), on `rec::Rec`, which counts every
  use of a host list as work and needs no flag set at each command.
- **Async compute check** (`CMAC_ASYNC_COMPUTE=report`, off; counts only). New `cmac-gpu` `computecheck.rs`,
  hooks in `list.rs` (`barrier`, `barrier_groups`), `barriers.rs` `title_groups` and the periodic lines in
  `host.rs`. On title lists of the compute kind it counts the barriers the host is about to be given by what a
  true compute queue could not take: graphics-only layouts, the direct queue's layouts, graphics-only accesses,
  graphics stages to wait for, copies to depth twins, and the layout pairs seen. Nothing is changed.
  `CMAC_ASYNC_COMPUTE=1` is said once and left off.

Not ported, and why: **the true async compute queue** (vodka fb9c548, on by default since 6d08b4d).

- vodka does not make the layouts legal. `barriers::record` rewrites every barrier on a compute list by value,
  whatever layout the texture is in; D3D12 wants `LayoutBefore` to be the texture's layout. Graphics-only
  layouts become `COMMON`.
- Its tables are wrong against D3D12's own numbers (read from the `windows` 0.62.2 crate; `computecheck`'s
  tests pin them). It takes layouts 16 to 21 for the direct queue's and adds 8: they are 18 to 23, and the
  compute queue's are 24 to 29. So `DIRECT_QUEUE_GENERIC_READ` becomes `COMPUTE_QUEUE_SHADER_RESOURCE`, and
  `DIRECT_QUEUE_COPY_SOURCE` and `_DEST` become `COMMON`. Its valid access bits name 0x10_0000 and 0x20_0000
  as the acceleration structure's read and write: those are 0x4000 and 0x8000, so both are stripped. Its valid
  sync bits miss ray tracing (0x100), all shading (0x1000), non-pixel shading (0x2000) and two more.
- It runs on NVIDIA cards because their driver does little at a layout change. cmac also runs on AMD cards,
  which do real work there (target to read, depth to read).
- The layer itself records on the title's compute lists at submission (fills, copies back, the compare), and a
  depth twin's refresh is a draw. Each has to be checked against what a compute list may hold.

Plan for a later run, in this order (best gain for risk first):

1. **Play with `CMAC_ASYNC_COMPUTE=report`** for a few minutes in the world and read the line "async compute
   check" in the log. All zero: step 4a. Anything else: step 4b.
2. **Play `CMAC_DEFER_LISTS=1`**, then decide its default. Watch for: one-frame black or missing textures,
   flicker on surfaces lit by global tables, a hang at a loading screen or when minimised, DLSS frame generation
   losing its inputs, F2 pictures that never arrive.
3. **Sprint 5 to 8 list counts** (vodka a7bcea2, 94e8ede, 3898acf, 4880fc4; `host.rs` 421, 366, 317 and 177
   lines, plus `barriers.rs`, `rt.rs`, `copyback.rs`). They build on each other: one commit and one switch each.
   Our `Host::submit` around `sync_list`, `HostList::prelude` and `record_behind` still reads like vodka's
   before sprint 5, so the hunks map by hand, with our extra branches (`opt_skip_untouched_lists`, `rec::goes`,
   `hudless`, send-as-prepared, the fold of sends).
   - First count what there is to gain, no behaviour change: title lists sent, left out, barrier-only, and
     preludes, sync lists, copies back and compares a frame.
   - Sprint 5 (a7bcea2): (a) a title list that recorded nothing but title barriers is not sent; its barrier
     calls are replayed, in order, on one shared small list with the fills of the lists around it
     (`PreludeWork`, `queue_prelude`, `queue_barriers`, `flush_prelude`; vodka's three tests come with it).
     Detect "nothing but title barriers" on `rec::Rec`: no use through `Deref`, and as many uses of `list7()`
     as barrier calls noted. Do not port vodka's `note_gpu_work()` at every command: one missed call drops a
     list that had work. (b) The compare is recorded on the open copy-back list, not on a list of its own.
   - Sprints 6 to 8: "pending close". The title's close leaves the host list open (at most 64 parked); the
     submitter appends the next list's prelude, then the copies back and the compare, to its tail
     (`SubmissionTail`, `prelude_target`, `close_title`, `finish_pending_close`). Hard here: an open list holds
     its allocator alone (`allocators.rs`: a second open list on a thread takes a second allocator), the parked
     list is appended to from another thread, and with `CMAC_DEFER_LISTS` the closing thread is a translator.
4. **True async compute queue**.
   - Plumbing, a straight port of fb9c548: a third allocator kind, `HostList::compute`, `new_list_for`, a second
     pool of small lists, `copy_back_list` and `open_side` by kind, `queues::compute_type`.
   - 4a, the check found nothing: on a compute list narrow only sync and access to what a compute list may name
     (graphics stages to `SYNC_ALL`; `computecheck` has the bit sets) and never touch a layout. If a
     graphics-only layout shows up after all, end the run with that reason; do not rewrite it.
   - 4b, the check found some: such a barrier must run on the graphics queue. Cut the title list there
     (`list::cut` makes parts already), put the barrier in a direct list on the graphics queue between the two
     compute parts, and order the three with fence waits (`Host::order`). A pair that leaves a graphics-only
     layout and comes back within one flight can be joined into one compute barrier. New design, not a port.
   - Before either: an ignored hardware test that records these barriers on a compute list with the D3D12
     debug layer on (this PC has `d3d12SDKLayers.dll`; `pipeline/blobs/hardware_test.rs` shows how a device is
     made) and fails on any debug message.
   - Default off until played on both an NVIDIA and an AMD card.

## 2026-12-10: round 2, ray tracing and replacement shaders

Branch `port2/vodka-rt`. Source: vodka (skuza-oss/vodka, GPL-3.0-or-later, to `origin/main` 9ce1d88, v0.5.2), each
piece traced to where vodka took it from in larpcity/larp's pull-request branches. Checked with clippy
(`-D warnings`) and tests for `cmac-shader` (full suite), `cmac-gpu` and the `cmac` app, whose build compiles every
replacement shader with dxc. Not run in the game.

Ported, each behind its own switch at vodka's default:

- **Shadow-mask atlas layout, #2806** (vodka efcd2ae, which is larpcity/larp #3096 by eipastel, branch
  `eipastel/fix/2806-shadow-atlas-layout`; vodka's lines were checked equal to that patch). With
  `rt_local_shadows` at medium or above the title's constant-cost local shadow passes store each atlas byte as
  `class << 6 | round(63 sqrt(v))`, and the tiled lighting reads the byte as a plain visibility: a fully shadowed
  pixel (0xC0) is lit at 75% and shadows stay only in square blocks around local lights. Every writer and reader
  now uses `round(63 sqrt(v)) << 2 | class`:
  - the seven replacements 96ccb14ef981fd85, 0e64f14fae060d04, 002e93a6cc2aa355, 07c93bfb77fecebb,
    dbdbf36298727135, b1eb5db361c10621, c07823591d4c66c0: `#ifdef CMAC_SHADOW_ATLAS_PACKED` blocks, built a second
    time into `shader-replace/shadow-atlas-packed/` (both heap sizes; `apps/cmac/build.rs` `SHADOW_ATLAS`). The
    builds beside the others keep the console's layout and are byte-identical to the ones before (checked with dxc);
  - the two translated writers e6ac855a4cddb16d and eb9a057a81d18c42: four rules in
    `cmac-shader` `emit/by_hash/code.rs`, which `code_rules` leaves out when the console's layout is kept, so the
    rules digest and the kept translations follow the switch;
  - `cmac-gpu` `shader_replace.rs` (`ATLAS`, `settle_atlas`) settles one layout for the run before any program is
    translated: the layer's only where the folder has that build of all seven, else the console's for all (an
    older replacement set, or `CMAC_SHADER_REPLACE=0`). Never some of each.
  - Switch **`CMAC_SHADOW_ATLAS`**: `packed` by default (vodka has no other), `console`/`0`/`off` for the old
    layout. Tests: vodka's `tests/shadow_atlas.rs`, adapted to read each build's lines;
    `the_shadow_atlas_switch_is_on_unless_told_off_and_names_rules_that_exist` (`by_hash.rs`);
    `the_shadow_atlas_layout_needs_its_build_of_all_seven` (`shader_replace.rs`).
  - Known about it upstream: #3096 was never merged. A community build (tags `v1.3.0-hdr.*`, a112db84) backed it
    out for #3854 (Pyiner, branch `Pyiner/fix/linear-local-shadow-visibility`), which keeps the console's layout
    in the raw atlas and stores linear visibility, `round(63 v) << 2 | class`, in the final atlas only, saying
    #3096 "lets shadows brighten and turn noisy with a still camera". #3854 changes the lowering of image stores
    (`emit/lower.rs`, `by_hash.rs` `Lowering`), the translator's files, and is not in vodka: not taken here. The
    same branch runs the local shadow tile classifier 2620618869072a85 as lane pairs (fa3870da, `whole.rs`),
    "clearing the 16-pixel wall grid" on an RTX 4090: also the translator's.
- **Fast trace** (vodka b766927 `CMAC_RT_FAST_TRACE`, with its fix #66, f12cd37): `cmac-gpu` `rt.rs`
  `fast_trace_flags` in `host_inputs`, so a structure's size, build and updates get the same flags. Top-level
  structures are built with `PREFER_FAST_TRACE` in place of `PREFER_FAST_BUILD`; bottom levels keep the title's
  flags (a static one built for fast tracing is about 1.47 times the size on NVIDIA, its copy into the title's
  range is refused, and sunlight leaks indoors). Switch **`CMAC_RT_FAST_TRACE`**: unset, top levels only;
  `all`/`blas`, static bottom levels too; `0`/`off`, the title's flags. Both card makers.
- **Live table slab** (vodka c446437 "LiveSlab", which is larpcity/larp PR #1444 by eyyun, 48743bf4, with
  af7b7b75's 8 MiB cap): `rt.rs`. The table of live bottom levels goes once per change into a slice of a 2 MiB
  slab the card reads (CPU-visible VRAM where the host has it), not into each list's scratch for each top-level
  build; `live()` takes an unchanged snapshot under a shared lock; the instance pass reads an entry in one
  `Load4`. Switch **`CMAC_RT_LIVE_SLAB`**, on. It is not tied to the replacement shaders, as the last round
  thought.
- **Cascade tile list as an unsigned view** (vodka efcd2ae; larpcity/larp's "bind the cascade tile list as
  R32_UINT", owsware 89c7a4bd): 191ecaed66eea3b1 reads and marks the tile list (table 0 +0x780) through
  `RWBuffer<uint>` with one `InterlockedOr`, in a second build under `tile-list-uint/` (both heap sizes, `-O3`
  and the `-Od` sidecar). The view there is the R32_UINT one the classifiers' translations already take as
  unsigned (`uint_buffer: (4, 480)`), so the float handle was of another class than the view's format. The
  typed-buffer atomics change it was said to need (`view_kind`, `VIEW_INTEGER`) was already here from upstream.
  Switch **`CMAC_TILE_LIST_UINT`**, on; the build without it is byte-identical to before.
- **Placeline** (vodka 64253c8, its port of GIMZZY's `placeline`, GIMZZY's LarpCity fork v3.0.0): new
  `cmac-gpu` `cardmem/placeline.rs`, with `cardmem.rs` (`placement_room`), `shadow.rs` (`Shadow::place`,
  `card_for`'s `spilled`, `mirrored`'s `card_only`, `place_move`), `askwhy.rs` (`Ask` keeps who asked in every
  build) and one line in `host.rs` `Host::submit` (the submission agent's function: `placeline::mover()` right
  after the submission lock). A mirrored title buffer whose copy fell back to the PC's memory when the card was
  full is made again with a side on the card once the budget has room, if it was bound read-only in the last two
  frames; at most 64 MiB a frame, never a copy shaders write. Switch **`CMAC_PLACE_MOVE`**: off here, on in
  vodka (`1`/`on` turns it on). Off because it is adapted (windows outside buffers are left out: ours have a
  third placement and their own use notes) and the swap could not be tried in the title. What makes the swap
  sound here: `buffers_mut()` ends every answer the bind path kept, so new bindings find the new copy.

Left out, and why:

- **The placed-view shape ring** (vodka b766927 `descriptor/setnames.rs`, `CMAC_VIEW_SHAPES`, GIMZZY's):
  temporary names (ring slot and epoch, reused after 300 idle frames) for placed buffer views of per-frame
  memory, so that shapes seen in few frames are not numbered for good. Not ported: a ring name is a new kind of
  record, and this tree decodes placed records in six places (`descriptor.rs` `placed_of`, `placed_address`;
  `descriptor/stage.rs` `quick`, `take`, `find`, `carry`), four of them in a staging path vodka did not have in
  that form; a stale name reads as no view, which shows as a missing buffer only in the title. What it cures is
  slow here: descriptions are normalized, the shapes' table holds 4,194,304, and `views' table: placed views'
  shapes N of 4194304` is logged every five minutes, so a long session's log says whether it is needed. To port
  it: teach those six places the ring's shape number (`SHAPES - 1`), lower the shapes' limit by one, and run
  vodka's `recent_reads_extend_slot_life...` test with ours.
- **#3854** (linear visibility in the final shadow atlas) and the **lane-pairs rule for the local shadow tile
  classifier**: see the shadow-mask atlas item above. Both are upstream pull requests, not vodka's, and live in
  the translator's files. (2026-12-11: the lane-pairs row is in now; see the last section.)
- vodka's `bvh::arena_entry` cache and `copy_known` first in `rt::read`/`bvh::read` (abd2817, 2d1dc51): this
  tree's `host::read_to` already reads title memory in place where it is known readable; the rest is two
  pointer reads a structure call.

Already here, nothing to port:

- v0.5.2's "RT compaction" (9ce1d88 `compactable_after_build`, PR #154 by NAJEMWEHBE): it repairs vodka's own strip
  of `ALLOW_COMPACTION` on in-place updates (6640001). This tree never strips it (upstream keeps the update's own
  compacted size, `Structure::updated`), so a structure stays compactable across its updates. v0.5.2 has no other
  ray-tracing change.
- From upstream, in other forms: the sorted instance-table cursor (#2167), the zero-clone live table
  (`live_parts`), build barrier batching (`batch_needs_barrier`), targeted UAV barriers, reads of title memory in
  place (`host::read_to`).
- GIMZZY's leak cures (vodka b766927): placed-description normalization, the ownerless cap, the placed-twins
  tables behind diagnostics, striped made locks (`MadeStripe`): all here from upstream. Its `renderopt.rs` (view
  mirror, release-held) is opt-in in vodka, which measured it slower; upstream's own forms are here
  (`CMAC_OPT_VIEW_MIRROR`, `CMAC_OPT_RELEASE_HELD`). Sweep-free and cardwait: as the last round found (the
  upstream sweep does not settle; cardwait is the submission agent's).
- Replacement shaders: this tree has every file vodka has but the 13 retired graphics-stage ones and the four
  dropped meshes (and their three includes), which stay out. A line-by-line check of all 166 files against
  vodka's `origin/main` (ignoring `precise` and the heap constants) found no code line of vodka's own that is
  missing here: what differs is old base code that upstream has changed since, and vodka's rewrite of
  7c649c422f6208e4, declined last round.

Overlaps with other agents' files: `cmac-shader` `emit/by_hash.rs` (the switch and one filter line in
`code_rules`), `emit/mod.rs` (one re-export) and `by_hash/code.rs` (four rules at the end): the translator
agent's; `cmac-gpu` `host.rs` `Host::submit` (one line): the submission agent's.

To try in the title: with *Ray-traced local shadows* at Medium or High (the launcher keeps it at Low on NVIDIA
RTX cards: `apps/mudskipper/src/launcher/cmac.rs` `NVIDIA_RT_SHADOWS`), shadows of lamps and other local lights
indoors and at night should be whole, with no square blocks; `CMAC_SHADOW_ATLAS=console` brings the blocks back
for comparison. The sun's shadows (cascade tiles) with `CMAC_TILE_LIST_UINT` on and off. Indoor rooms by day for
sunlight leaking in (fast trace). `CMAC_PLACE_MOVE=1` in a dense area after a long load, watching for geometry
that flickers or goes stale.

## 2026-12-10: round 2, vodka v0.5.2 and the user-facing leftovers

Branch `port2/vodka-052`. Source: vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza-oss) `v0.5.1..v0.5.2`: 490597c
(the shader-replacement safeguard) and 9ce1d88 (the v0.5.2 release), and the leftovers of the first round's
features list. Every item was compared with this tree by content. Checked with clippy (`-D warnings`) and the
tests of every crate touched and of the `cmac` app; nothing was run in the game.

Ported from v0.5.2:

- **Shader-replacement safeguard** (490597c). `cmac-gpu` `pipeline.rs` (`Shader::unreplaced_translated`, a second
  `OnceLock` beside the translation) and `pipeline/host.rs` (`HostPipeline::build`, `stage_translation`,
  `can_fall_back`, `Stage::fallback`). When D3D12 refuses a root signature or a compute, mesh or graphics pipeline
  state that has a replacement shader in it (a replacement of another build or a foreign pack: 0x80070057, and every
  draw of that pipeline was dropped, a black 3D world), the pipeline is made once more from the programs' own
  translations. A stage that fell back no longer counts as picking structures from the view heap. Ours differs in
  one way: the container is read back from the created-shaders file when it was let go after the first translation.
  Switch `CMAC_REPLACE_FALLBACK`, default on (vodka has it always on); `0`/`off` keeps a refused pipeline refused.
  The launcher half of 490597c (a list of shipped replacements, a "remove foreign shaders" button) is vodka's
  launcher code and is not ported.
- **Explicit VSync** (9ce1d88, vodka issue #145). `cmac-gpu` `host.rs` (`vsync_requested`, `present_params`,
  `set_vsync`, `Host::present_swap_chain`, the one place every present goes through, frame generation's pacer
  included) and `slfg.rs` (`dlssg_vsync_supported`, read from `slDLSSGGetState`). With VSync on, presents go at
  interval 1 with no tearing flag; with Streamline's DLSS-G saying it has no VSync support the present stays at
  interval 0 without tearing, as vodka does. Switch `CMAC_VSYNC`, default off (vodka's). F1 row `+vsync`
  (Display > Display, after the frame-rate cap); here it applies at once and is kept (vodka reads the variable
  once). Risk: the present is made under the graphics queue's lock (upstream #5673), so with VSync on a present
  that waits for the refresh holds back submissions for that time; off, nothing changes.
- **DLSS pre-exposure** (9ce1d88, PR #151 by NAJEMWEHBE, vodka issue #88). `cmac-gpu` `dlss.rs`
  `sanitize_pre_exposure`: a NaN, infinite or negative pre-exposure is given to DLSS as 1, as a 0 already was. No
  switch: only values DLSS cannot use change.
- **Blob writer's queue bound** (9ce1d88, PR #153 by NAJEMWEHBE, vodka issues #149 and #129). `cmac-gpu`
  `pipeline/blobs.rs` (`ByteGate`, `room_for`, `keep`, `forget`) and `pipeline/make.rs` (each worker calls
  `blobs::waits_for_room`). The blobs handed to the writer and not written yet are held to 256 MiB or an eighth
  of Windows' commit headroom (at least 16 MiB): a pipeline worker waits up to 5 s for room before it takes the
  map, a title thread never waits and its blob is then not kept (compiled again by the next run). Ours has one
  writer below normal priority where vodka has several, so the backlog was likelier here. Switch
  `CMAC_PIPELINE_BLOB_QUEUE_MB`, default 256 (vodka's, which has no switch); `0` is no bound, as before. Vodka's
  writers at the workers' priority while the title is held, and its save of the list ahead of queued entries, are
  not taken (ours has one writer and its own priorities).
- **One host device for `cmac translate --pipelines`** (9ce1d88, the other half of PR #153): `apps/cmac`
  `translate.rs` (`open_host`, `pool`, `worker_threads`) and `cmac-gpu` `pipeline.rs` `compile_slots`,
  `pipeline/make.rs` `effective_compile_slots`. The offline check made a device for each worker, up to one per
  logical processor at once; now one is made for the batch and shared, and with `--pipelines` the workers are
  three quarters of the processors (2 to 24, an explicit `--jobs` 1 to 24), two while Windows' commit headroom is
  under 4 GiB. A developer tool here (no launcher step runs it). Switch `CMAC_TRANSLATE_ONE_HOST`, default on;
  `0` is a device for each worker and a worker for each processor, as before. Vodka's batches of its
  `prepare-shaders` command have no counterpart (no such command here).
- **Stepped-down DLSS-G count** (9ce1d88, `streamline.rs` `dlssg`), for our opt-in Streamline backend only:
  `cmac-gpu` `slfg.rs` `switch`. A count `slDLSSGSetOptions` refuses is asked again one lower, down to one, what
  it takes is kept for the run, and a refusal is logged once (it was asked and logged at every present). Switch
  `CMAC_SL_STEP_DOWN`, default on.
- **Placement room** (9ce1d88, PR #150 by NAJEMWEHBE, vodka issues #114 and #99): `cmac-gpu` `cardmem.rs`
  `placement_cap`. On a card with a budget under 10 GiB, with frames being generated, 512 MiB fewer copies of
  title memory are placed on the card. Switch `CMAC_UPSCALER_ROOM`, **default off** against vodka's always on: it
  is a budget that follows the card's size, which the user's rule leaves to the user. Ray Reconstruction's part
  of PR #150 (its descriptor ring) has nothing here.

Ported from the leftovers:

- **Native not offered on a Series S** (vodka 5fc8088 by Dal Cerro Enzo, endcerro, vodka PR #46): `cmac-hle`
  `settings/menu.rs` (`hidden_choice`, `offered`, `step_offered`) and `settings/look.rs`. Both looks of the F1
  menu leave the Native upscaler mode out while the run's console is a Series S (the layer answers it as Quality
  there since the first round); a Native set by the file stays shown until another mode is chosen. No switch.
- **Ultrawide and any-resolution output** (vodka 0e0b3ca and e414efc: VI-Ultrawide v0.1.9 by outcome,
  github.com/outcome/VI-Ultrawide, built in). New crate `crates/cmac-ultrawide` (the edits of the title's code:
  output size and shape, camera aspect, HUD and menus at 4K proportions, pause map, loading art, the stretched
  full-screen canvases, the pools they need; `plan` compares every byte first and returns the list or why not),
  `apps/cmac/src/ultrawide.rs` (asks for the list and writes it) and `run.rs`. Without what the first round
  named: no miniz_oxide (the one module that needed it is left out), nothing renamed or written in the game's
  folder (the source's restore of a patched executable, its options file and its config reads are gone), no mod
  loader and no patcher thread (the list is written once, after our hooks, before the title starts). With it on,
  the layer's own output paths stay out for the run (`hooks::ultrawide_output`, the UI pool of a custom size, the
  virtual HUD), and `cmac_core::NATIVE_OUTPUT` is not set. The output is the size asked for (the Resolution row
  or `CMAC_RESOLUTION`), else the monitor's own. Switches: `CMAC_ULTRAWIDE` (**off**; vodka's is off too),
  `CMAC_ULTRAWIDE_HUD` (0.8 to 2, HUD and menu size), `CMAC_ULTRAWIDE_LOADING` (`fit` or `fill`). F1 rows
  `+ultrawide` and `+ultrawide_hud` (Display > Display, after Stretch to the window), read at the start.
  Left out against vodka's crate: the lighting past 4096 render pixels (its `tiles` module rewrote the title's
  shaders as they reached the device; here that belongs in `pipeline.rs`, and only outputs rendered wider than
  4096 pixels need it), the borderless watcher (ours has borderless and stretch), `fov_scale` (the F1 menu has
  field of view rows) and `disable_upscaling` (the upscaler rows). Not checked against the title: this tree has
  more hooks than vodka's base (the settings hook the edits read as "the UI size is forced on Series S", the page
  pool and capacities, the map mouse), so the first run may say "the title's code differs at ..." and write
  nothing; the offsets it names say which hook to reconcile.

Compared, nothing to port:

- **COM use-after-free** (9ce1d88, `list/thin.rs`): the fix pins the COM objects named in vodka's deferred command
  lists until their translator threads have replayed them. This tree has no deferred lists (`CMAC_DEFER_LISTS` was
  not ported), so there is nothing to fix. If the deferred lists are ported (the submission work), they must come
  from v0.5.2 or later, which has the pins.
- **DLSS frame generation pacing** (9ce1d88, `dlssfg.rs`, `streamline.rs`): vodka shows DLSS frames only through
  Streamline, and v0.5.2 goes back from its v0.5.0 design (queue made through Streamline's device proxy, 4 back
  buffers, tags valid until present) to its earlier one (the host's own queue, the factory upgraded, 2 back
  buffers, tags copied on a list, a HUD-less picture). Here DLSS frame generation is NGX evaluated by the layer and
  paced by its own thread (`dlssfg.rs`: the map at the frame cap, the 2x pacing hook, the pillarbox handling), and
  none of the fix touches that path; nothing changed in `dlssfg.rs`. Our opt-in Streamline backend
  (`CMAC_FG_BACKEND=streamline`, `slfg.rs`, its menu row hidden) is upstream's design, the one vodka left. Of the
  parts: Reflex Off to On with frame generation is here (`reflex.rs`); the debug text flag is passed;
  `resizing()` is here; the shown count is what DLSS-G reports, never made up; the input copies are one set
  rewritten in queue order, so vodka's 12 slots have nothing to widen; the step-down is ported (above).
  `CMAC_SL_BUFFERS` stays at 4 (vodka's 2 goes with its own queue): to be tried in game before it is changed.
- **Weather fix** (9ce1d88, `apps/cmac/src/weather.rs`, 1,359 lines): vodka's is its port of sov87/larp-weather-fix
  (LarpCity PR #3715, maxdoorman): one byte patch and ten detours, all placed or none. Ours (`cmac-hle`
  `weather.rs`, upstream 58a568f2) is upstream's later answer to the same PRs: one hook at the weather update with
  23 instructions and 4 entries checked first, tables read through copies, expired holds cleared with the title's
  own test, a forced weather left behind let go, the season of the chapter asked through the title's own call;
  upstream chose it over #3715 after review. Both are off by default behind `CMAC_WEATHER_FIX`, and both hook the
  same update function, so they cannot run together. What only vodka's has: the overtime persist patch, the
  seasonal lookup of a weather type, the day-0 wrap of the previous day's pattern, the time-offset fixes of the
  overtime release and the forecast, the empty reset-overrides call filled in. Kept ours.
- **PR #152** (the particle light atlas, 2561af9577c47289): vodka restores the 1,721 `precise` qualifiers it had
  stripped. This tree never stripped them (1,723 in the file).
- **PR #151, the rest**: depth bounds are already set on the list's `ID3D12GraphicsCommandList7`; the tag arrays of
  our `slfg.rs` are already on the stack; DLSS-G's most is asked once and never lowered.
- **PR #154**: the ray tracing part (`compactable` kept across in-place updates) is the ray tracing agent's; the
  rest is vodka's launcher and build script.
- **Alias pool residency** (vodka 43d60e8: no HIGH priority under 10 GiB, citing larpcity #4650). Recommendation:
  keep ours, change nothing. Upstream's own fix for #4650 (1c20dc23, a day earlier) is the opposite and measured:
  an RTX 3070 Ti 8 GB fell from 25.9 to 7.7 fps with the card's wait at 98 ms with the heap at the default
  priority, and to 18-20 fps with waits of 3-15 ms with it high; #3789's kernel trace shows that heap moved off
  the card. Vodka's commit gives no figure. Here the other hot heaps are high, so a default-priority alias pool
  would rank under them and go first.

Not ported, for a later run:

- **Other user-facing parts of vodka this tree lacks**: DLSS Ray Reconstruction (`rr.rs` and `rr/`, 1,667 lines,
  a `ray_reconstruction` row; needs `nvngx_dlssd.dll`), XeSS upscaling and frame generation (`xess.rs`,
  `xefg.rs`; the user must supply Intel's files, vodka's download is never ported), the sharpener choice
  (`upscaler_sharpener`, RCAS or CAS). Already covered here: borderless stretch (`CMAC_STRETCH`), the overlay's
  look (our panels), mouse and keyboard (upstream's controls), the DualSense rows. Never ported: `CMAC_MODS_DIR`,
  `CMAC_DLSS_INT8`.
- **The Streamline backend's other design** (vodka's list-tagged path): only if that backend is wanted.
- **Ultrawide's lighting past 4096 render pixels**, and a look at its "differs at" offsets after the first run.

New switches: `CMAC_REPLACE_FALLBACK` (on), `CMAC_VSYNC` (off), `CMAC_PIPELINE_BLOB_QUEUE_MB` (256),
`CMAC_TRANSLATE_ONE_HOST` (on), `CMAC_SL_STEP_DOWN` (on), `CMAC_UPSCALER_ROOM` (off), `CMAC_ULTRAWIDE` (off),
`CMAC_ULTRAWIDE_HUD` (unset), `CMAC_ULTRAWIDE_LOADING` (unset). None is in the parity files yet.

## 2026-12-10: round 2, host, descriptor, heap-feed and upload paths

Branch `port2/vodka-host`. From vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza-oss) and, where vodka carries
an upstream pull request, from that request itself. Checked with clippy (`-D warnings`) and the tests of `cmac-gpu`
and `cmac`; not run in the game. What is not done yet stands at the end as a plan.

### The fed heap through 8 shards, with coalescing (`cmac-gpu` `heapfeed.rs`)

Sources:

- larpcity/larp #3859 by Jonas G. Morsch (branch `forge/JonasGMorsch/split/heapfeed`, head 022b33e5) with its
  review's two fixes, a4e63ad3 by moistman7. vodka bcda79b carries the request **without** the two fixes, so the
  request itself was merged: three ways with `git merge-file` against its base (upstream 9b3d8db9), 4 conflicts.
- vodka 45c0aaf (the shards' small writes) and 82fd387 (its "barrier-aware" coalescer), merged three ways on top
  (base vodka bcda79b, 12 conflicts), then reworked as said below.

What it does:

- Each title thread announces heap writes through one of 8 shards (a lock, upload memory and a queue of its own),
  not through the feed's one lock. Every copy takes a number from one counter; a submission takes all the shards'
  queues with every shard held and sends the copies in number order, so a later copy of the same bytes lands
  later. A large write's bytes are taken with the shard's lock let go, and the submission waits for those writers.
- A small write (4 KiB or less) is snapshotted into the shard's cached memory. The submission coalesces all the
  shards' small writes into few copies with no lock of the feed's or a shard's held, bridging gaps of up to
  `CMAC_HEAP_GAP` bytes as the feed's own coalescer does.
- Both go through our `drain_for_send`, so `take_for_send`, `send`, `CMAC_FOLD_SENDS` and send-as-prepared are
  untouched; `CMAC_HEAP_COALESCE` and `CMAC_HEAP_GAP` work as before.

Switches:

- `CMAC_OPT_FEED_UNLOCKED` (upstream's and vodka's name): on unless set off. Off is the path as it was: every
  announcement under the feed's one lock.
- `CMAC_HEAP_SHARD_COALESCE` (new): on unless `0`/`off`. Off, a shard's small write is a copy of its own, as #3859
  alone has it (more copies a frame).

Where ours differs from vodka on purpose (each is a way vodka can leave older bytes on the card):

- A shard's small write takes its number before its bytes are read. vodka reads first: another thread can write,
  announce and be numbered in between, and the small write then lands later with the older bytes.
- With the shards on, the feed keeps no small writes of its own: one kept is numbered only when flushed, behind
  shard copies numbered since. (The feed's way still runs for an announcement that meets the heap's fill.)
- vodka's `staged_offset` (a7bcea2: a later write grows the last queued copy in place, with no new number) is
  left out; with the shards it hardly runs.
- vodka holds every small write against every large copy, again until nothing moves. Here the writes are sorted
  once and cut into runs that overlap, and each large copy finds the runs it meets by bisection: the same
  outcome (a test holds it against vodka's loop over 2,000 random cases).
- A shard keeps at most 8,192 small writes (vodka bounds only their bytes, 1 MiB).

Why it is correct here: a small write that shares bytes with no large copy, and with no small write that does,
shares bytes with nothing else sent, so its place among the copies does not matter; a gap is bridged only where
the card owns nothing and no other copy of the submission lies. The other small writes are cut at the numbers of
the large copies they meet, coalesced with no gap bridged, numbered by their latest write, and the queue is
sorted by number again. The coalescing is written over two closures (make a copy, read title memory), so the
tests run the code a submission runs over plain memory: 600 random submissions of small and large writes over 1
to 8 shards against every write applied in number order, plus fixed cases; breaking the final sort, the gap
barriers or the partition each fails them. Upstream's five tests and vodka's two came with it.

Cost: each shard and the coalescer keep upload arenas of their own (16 MiB each, let go after five idle seconds):
PC memory, not card memory. To watch in the game: constants or instances wrong for a frame on moving things,
flicker, missing objects; the log line "a submission waited for title threads still copying" (then
`CMAC_OPT_FEED_UNLOCKED=0`).

### Dynamic descriptor slots by bitset (`cmac-gpu` `descriptor/host.rs`)

From vodka 468eb24 (`DynamicSlots`, `kept_dynamic`). `CMAC_DYNAMIC_BITSET`, on unless `0`/`off`.

- Which dynamic slots are taken is a bit a slot, not a `bool` each. The search for free slots passes 64 taken
  slots with one compare and hands out the same slots as before: a test holds the search by words against the
  search slot by slot (which `CMAC_DYNAMIC_BITSET=0` runs) over random takes and releases. vodka's two tests came
  with it.
- A release takes a slot's lock only where the slot keeps something. vodka keeps a second bitset beside the heap
  (`kept_dynamic`) and sets its bits after the slot's lock is let go; that did not fit our striped `KeptSlots`.
  Here `KeptSlots` has the bit itself, for every slot, changed under the slot's stripe lock right after the slot,
  and `KeptSlots::take` reads it with no lock. `give_back` keeps its order: what the slots kept is taken while
  they still read taken, under `next`.
- Correct because a list's dynamic slots are given back only after the list is reset, so whatever its owner kept
  there is in place, and its bit with it, before the release looks. A slot another thread fills at that very
  moment reads empty, as it would have with the lock taken a moment sooner.
- To watch in the game: nothing new should show. A leak would show as card memory that grows over minutes (a
  kept resource not retired), a wrong take as textures missing on objects drawn with single slots.

### Table layouts decoded in one pass (`cmac-gpu` `tablefill.rs`)

- From vodka 2df037d: `entries()` writes a layout's entries in one pass into room reserved for all of them, with
  no push and no check an entry, and publishes them only if none names a slot past the table's size; a layout
  that does goes through the old loop, which leaves those out. The same entries either way. `CMAC_TABLE_BULK`,
  on unless `0`/`off`. vodka's test came with it.
- From vodka 2d1dc51: `add` is an inlined check and a cold body (`add_slow`). Nothing is counted differently, so
  it has no switch.
- vodka's `will_write` there belongs to the tables' rewrite guard in `list.rs` (the submit agent's) and was left.

### Host copies looked at without waiting for one another (`cmac-gpu` `resource.rs`)

From vodka abd2817 (its lock-free `resource::hosted`), with another means. `CMAC_HOSTED_SHARED`, on unless
`0`/`off` (off: every look takes the copy's lock alone, as the mutex did).

- vodka makes a texture's host copy a write-once cell that `hosted` reads with no lock. That cannot be had here:
  `sweep_placed_at` takes the copy out again when a placed texture is evicted, and it may do so only while nobody
  else holds a reference, which it counts under the copy's lock.
- So the copy's mutex became a lock many may read under at once. `hosted` takes a copy already made under the
  shared lock (what nearly every call finds), and the lock alone only to make one; the eviction asks for it alone
  with `try_write` where it used `try_lock`. Threads recording with the same texture no longer wait for one
  another, which was the aim; an uncontended look costs what it did.
- A design with no lock at all was worked out and not taken: a write-once pair of `Weak`s that a look upgrades,
  then reads `evicted`, while the eviction sets `evicted` and then counts the references. It saves one locked
  instruction a look and needs that handshake to be exactly right for no texture to be used after its eviction.
- Correct because nothing can take a reference to the copy while the eviction holds the lock alone, so its count
  of who holds the copy is exact, as before. The eviction test now also asks that a look makes nothing and that
  an evicted texture is given no copy.

### Placed views' shapes found by tag (`cmac-gpu` `descriptor.rs`)

From vodka 8d16ed3 (tagged `SHAPE_INDEX`) and 43d60e8 (its two-way `shape_number` list). `CMAC_SHAPE_TAGS`, on
unless `0`/`off` (off: no tags and one shape a place, as before).

- An entry of the shapes' index keeps 9 bits of the shape's hash above its number, so a search passes a place
  another shape took without a look at that shape (its page, then a compare of 116 bytes).
- A thread's own list of the shapes it named last keeps two shapes a place, the one found last first, and holds
  the hash against a shape's before its bytes. Ours keeps as many places as before (512); vodka's 4,096 are a
  megabyte a thread.
- A shape's number never changes and is found the same way by all three paths; a test names shapes that share a
  place and asks for the same number from the thread's list, from the index and at the first naming.
- Not taken from 8d16ed3: the `compiler_fence` in `read_record` (an acquire fence already costs nothing on
  x86-64) and the two 16-byte loads for a whole record.

### A change passes over frame sets it cannot meet (`cmac-gpu` `descriptor/stage.rs`)

From vodka c446437 (`RangeFilter`). `CMAC_FRAME_FILTER`, on unless `0`/`off` (off: a change looks through every
open set's views, as before).

- `stage::changed` runs with the copies' table locked and walked every view of every open frame set, each view
  through its own pointer. Each set now keeps, beside its lock, the lowest start and highest end of its views and
  a 256-bit bloom filter of the 64 KiB blocks they lie in; a change passes over a set the filter says it cannot
  meet, with no lock taken. The others' views are walked as ranges kept side by side, and the open sets are held
  on the stack (a list on the heap only past 16).
- Correct because the filter only ever grows and is written, sequentially consistent, before the view is among
  the set's, at the point where the sets' common bounds already are: a change either sees the view's bits, or
  the view's making sees the change in the log, as before. It may say a change meets a set that it does not,
  never the other way. vodka's three tests came with it (edges and wide views, a plain search over random
  views, a view added while a change looks); its benchmark was left.
### A list's reset passes over what its recording never locked (`cmac-gpu` `host.rs`)

From vodka 45c0aaf (its `HostList` dirty mask), by another means. `CMAC_LIST_TOUCHED`, on unless `0`/`off` (off:
a reset takes and empties every lock of the list, as before).

- vodka sets a bit at each writer of a list's field, and `clear` skips the fields whose bit is not set. Our
  `HostList` has other fields and other writers, and one writer missed would leave a reset list holding what its
  last recording put there (textures named, layouts, notes).
- Here nine of the list's locks (`named`, `entries`, `away`, `twins`, `pipelines`, `card_reads`,
  `card_constants`, `notes`, `scratch`) are a wrapper, `Touched`, whose `lock()` notes that it was taken, with
  the lock held. No call site changed, so no writer can be missed. `clear` takes and empties a lock only if it
  was taken since the last reset. A reader's lock is noted too: one emptying more, never one less.
- Correct because what is behind a lock nobody took is what the last reset left, and every emptying leaves that
  same state. Two tests: a lock never taken is passed over; a lock taken while a reset holds it is seen by the
  next reset.
### Already here

- **Upload deduplication** (vodka 931cd1d): `Host::submit` already sends each object once a submission
  (`sent_objects`), from the upstream sync.
- vodka never changed `bufobj.rs`, `wcheap.rs` or `byteviews.rs`; its `safecopy.rs`, `slotfree.rs` and
  `copystat.rs` hold nothing ours lacks (but the `rep movsq` round 1 left out).

### Not done yet, in this order

1. **`cold_skip`** (7bb2154; vodka's `shadow/cold_skip.rs`, `CMAC_COLD_SKIP`): left to the port of the striped
   `watch.rs`. The module and its tests stand alone, but its two ends do not: vodka's `shadow.rs` asks `watch.rs`
   for the journal's chunk marks through calls that only the striped file has (`writes_marked`,
   `writes_guarded_marked`), and plans a refresh in one function with the 4 KiB dirty bits (`plan_stale_spans`
   with `subs`, `CMAC_DIRTY_4K`). vodka's `watch.rs` names `crate::shadow::cold_skip::Written` itself, so that
   port cannot come without it. Ported here too, both would rewrite `update_free` and `copy_stale`. For that
   port: in our `shadow.rs` a page of `Shadow::copied` is only ever set to a later asking, never back, so a
   chunk found fresh stays fresh until the journal notes a write in it, which is what `cold_skip` needs.
2. **The expanded standing-table form** (vodka's `stage_lists` since abd2817 and 9ac7af7; `draw.rs`). Three
   parts, each a way to bind a stale table if wrong: (a) vodka's `Lasts` has `Buffers` and `Textures` where ours
   has one `Counts`, each list keeps a mask of the kinds its entries have (`lasts_mask`), and a list stands
   through a change of counts none of its entries depends on (`Counts::dirty_mask`); (b) a list that owes work
   stands for a stage that reads none of the owing entries; (c) `own_table_cache`, a stage's own copy of a table
   with byte views kept for the list. It needs `stand()` and `read_entry` read line by line in both trees and
   the split of `Counts` proved for every way an entry is made here. Keep `CMAC_STANDING_FAST` and
   `CMAC_BYTE_VIEW_CACHE` working.
3. **`descriptor/stage.rs`, two more**: vodka's table of entries in pages with a bitmap and a sweep that takes
   no lock (468eb24), and its shared map of kept views under read-write locks (efcd2ae; ours has 64 shards under
   mutexes). **`descriptor/host.rs`**: 41 places differ from vodka after the three-way merge; beyond the
   allocator they were not read one by one.
4. **Seen and left**: `staging.rs` keeps at most four idle arenas (vodka c446437, its #1403; upstream main does
   not have it, ours lets idle arenas go after five seconds); `allocators.rs` has the recording flag as an atomic
   (command allocators, the submit agent's); `hostmem.rs` has a ray reconstruction pool and `CMAC_MEM_LOG`.
   v0.5.2 changed one thing in this area, `depth_bounds` on the list's own `ID3D12GraphicsCommandList7`, which
   is already here; its `host.rs` changes are the swap chain, VSync and Streamline. Not read: `host.rs` between
   9ac7af7 and v0.5.1 (125 lines) and vodka's `descriptor/setnames.rs`.

## 2026-12-10: round 2, larp-amd

Branch `port2/larp-amd`. Source: iceboerg00/larp-amd (GPL-3.0-or-later), `origin/main` 6b5c936 (amd-4.6.1,
2026-12-08), by larp-amd-fix and the authors of its pull requests, named per row. Read: README, CHANGELOG (to
4.3-test1), the release notes of 4.5, 4.5.1, 4.6 and 4.6.1, all 292 commits by subject, the newest 120 measured
line by line against this tree's files, and the diff of each one that touches AMD cards, frame generation,
memory, saves or input. larp-amd is built on the gamingwithhomie fork (v1.0.10 to v1.1.12) with upstream pull requests
picked in; this tree is upstream main (712074ef) with upstream's own AMD line (`release/amd-v1.3.1` rc.4), so
most of what larp-amd has for AMD cards is here already through upstream. The work below is what only larp-amd
has. Nothing here was run in the game.

Each port has its own switch. AMD-only ones act on an AMD card only (`VendorId` 0x1002), so an NVIDIA card runs
as before.

### Ported

- **Tile mappings behind the copy queue's writes** (`CMAC_TILES_AFTER_COPIES`, on; `0` off; every card). From
  be97eb5, larp-amd-fix. `cmac-gpu` `sparse.rs` `send` and `host.rs` `tiles_behind_copies`: before the graphics
  queue maps or unmaps tiles of the streamed-geometry (pieces') buffers, it goes behind every copy the copy queue
  was sent so far, which writes other chunks of the same buffers. Upstream's #2378, already here, did this for
  unmaps of every class; this adds the new mappings of the geometry class. The copy queue only waits for
  mappings signalled earlier (`copies_behind_tiles`), so neither queue waits for the other. Measured in larp-amd
  with D3D12's debug layer over 8 minutes: 37 race warnings before, 0 after, the same frame rate; its issue 698
  saw 41 before a page fault on an RX 9070 XT. Default as the source's: the change is its own lines, and the
  wait is the one the unmaps already make. Held sends (`CMAC_FOLD_SENDS`) still go out ahead of the mappings.
- **The budget for small placed copies reserved in one step** (`CMAC_PLACE_RESERVE`, on; `0` off; every card).
  From b53f699, TibixDev (larp-amd pull request 727). `cmac-gpu` `cardmem.rs` `may_place`: the check against
  four fifths of the card's budget and the count of what was placed are one atomic step (`reserve_placement`),
  so two threads placing at once cannot both take the last bytes, and no sum wraps. With its test, and one of
  ours that a thread at a time is allowed exactly what the sum allowed. The source has no switch; the switch
  is ours. This changes no budget, only which of two racing copies is refused.
- **Joined descriptors stay per lane on an AMD card** (`CMAC_AMD_SPLIT_JOINS`; unset: on with an AMD card, off
  with another; `0` off, `1` on for any card). From 9c7e942, DanOSG (larp-amd pull request 419). `cmac-shader`
  `emit/lower.rs` `split_join`: where a scalar descriptor is joined after a per-lane skip, a compute program's
  skip is taken wave-wide (upstream's 4f38159, here). AMD's shader compiler crashed on that widened form while
  pipelines were made (an access violation in the driver, RX 9060 XT, 9070 and 9070 XT; compute program
  c1eee35dbc50a9ef; larp-amd issue 348 and about 20 more: the crash while the shaders are built that 4.6 fixed).
  On an AMD host the handle is each lane's own instead (`NonUniformResourceIndex`), which is what every host
  already does where it cannot widen (a wave64 program on an NVIDIA card, a group of several waves). Confirmed
  in larp-amd in the game on two RX 9070 XT. With its test, which here also checks that another host still
  widens. Part of the shader cache's key (`cmac_shader::SWITCHES`, and as the host takes it in
  `cmac-gpu` `shader_cache.rs`). The source has no switch; the switch is ours. As `cmac-shader`'s sources
  changed, every PC translates its shaders once more at the first start.
- **The compare of card copies in a call of its own on an AMD card** (`CMAC_COMPARE_OWN_CALL`; unset: on with
  an AMD card, off with another; `0` off, `1` on for any card). From 2d92bfd, larp-amd-fix, there from
  MrEikka/jaxe v2026.12.06.14 (GPL-3.0). `cmac-gpu` `host.rs` (the submission, `compare_own_call`,
  `end_group_before`, `call_groups`): the list that compares card copies after a submission's lists reads each
  copy's buffer as a root SRV with no barrier, counting on the buffer being in the common state. A buffer keeps
  the state an earlier list gave it until the `ExecuteCommandLists` call ends, so after a list of the same call
  wrote it, that read is in an invalid state (D3D12 debug layer id 538). An RX 6750 XT lost the device at it
  right after the loading screen. The compare list now begins a group of its own: sent ahead, a group ends
  before it (the fence is signalled there, as it already is behind a list that ends at a write); sent
  synchronously, two calls. The source does it on every card; here it is AMD-only so NVIDIA's call count stays
  (one more call and signal a submission that compares). With three tests of the switch and the grouping.
  Not covered by it: with `CMAC_FOLD_SENDS` (on) the layer's own lists sent ahead share the title lists' call,
  which larp-amd does not do; if an RX 6000 still loses the device right after loading, try `CMAC_FOLD_SENDS=0`.
- **RX 6000: one compute program's heap indices marked non-uniform** (`CMAC_HEAP_NONUNIFORM`; unset or
  `default`: compute program 3e28ebd6128bd351 on an AMD RX 6000 card, none on another card; `off`/`0`/`none`;
  `on`/`1`: that program on any card; or a list of 16-digit program hashes, `default` among them adding the
  default). From 39da78c and 9e3068f, larp-amd-fix. `cmac-shader` `emit/lower.rs` (`heap_nonuniform_programs`,
  `set_host_rdna2`) and `emit/shader.rs` `heap_handle`: every non-constant descriptor heap index of a listed
  program is made with `NonUniformResourceIndex`. In that program lanes of one wave hold different indices
  without the mark; on RDNA 2 the wave then read a slot holding another kind of view and the device was lost in
  the first cutscene and at damage effects (larp-amd issue 13; an RX 6650 XT ran it marked without the fault).
  The mark only tells the driver the truth about an index, so it cannot change a picture; the list stays one
  program because marking every compute program crashed AMD's compiler on an RX 7800 XT. New `cmac-gpu`
  `amdgen.rs`: the card's generation from its PCI device id (Navi ranges), because an RX 9070 XT with an old
  driver looked like an RX 6000 by its driver alone (larp-amd issue 80); `host.rs` tells the translator and
  the AMD start line in the log now names the card id, generation, driver version and every AMD workaround as
  taken. An RX 7000 or RX 9000 with a driver too old to offer byte offset views gets a line asking to update
  it. With larp-amd's tests and one of ours for the handle. Keyed in the shader cache only where the list is
  not empty, so only an RX 6000 PC's key moves for it.
- **A leave-out list for an AMD card** (`CMAC_AMD_LEAVE_OUT`; unset or `default`: mesh program
  06a8af4c912176a2 on an RX 9000 card and nothing on another, as in larp-amd; `off`/`0`/`none`: nothing;
  `on`/`1`: that program on any AMD card; 16-digit hashes add programs, as `default,4cc64e0e379e2541`). From
  a8ec6b5, larp-amd-fix. `cmac-gpu` `pipeline/make.rs` (`amd_leave_out`, beside the glass prepass and
  `CMAC_LEAVE_OUT`) and `host.rs` `amd_generation`: the pipelines of a listed program are not made and their
  draws are skipped, said once in the log. larp-amd's RX 9000 crash records stopped at that mesh program's
  dispatch (the gun shop, the boat mission, mission cutscenes). The default is the source's, which Mudskipper's
  AMD engine has too (`MUD_AMD_LEAVE_OUT`), so both engines treat an RX 9000 alike. (The port's first commit
  had it off unless set; a later commit of the same day put the source's default back.) What it costs is
  whatever that mesh program draws on an RX 9000. Worth a test with `CMAC_AMD_LEAVE_OUT=off`: the same
  program's device loss on RX 7000 ended with the first-lane heap index read (larp-amd b5dd532, issue 247),
  which is on for every AMD card here, and upstream's AMD releases draw this program. With larp-amd's test.
- **A limit for archive reads at once** (`CMAC_DSTORAGE_FILE_READS=<1..64>`, off unless set, as in the source;
  every card). From 40a2ad9, PotatoOfDoom (larp-amd pull request 323). `cmac-hle` `modules/dstorage.rs`
  `read_from`: a permit is held for each file read, apart from the workers that decode. For a game on a slow
  SSD or a hard disk (larp-amd's advice: try `2`). With two tests (the values; never more permits out than
  the limit).
- **Faults of the driver's shader compiler caught** (`CMAC_COMPILER_SEH`; unset: on with an AMD card, off with
  another; `0` off, `1` on for any card). From fdfe2bd, Gabriel (larp-amd pull request 584), where the switch
  is `CMAC_COMPILER_GUARD`, on by default on AMD; that name is this tree's other guard, so this one has its own.
  New `cmac-gpu` `d3d12ma/seh_guard.c` (MSVC `__try`/`__except`, built by `build.rs`), `pipeline/seh.rs`, and
  one wrap in `pipeline/blobs.rs` `pipeline()`: an access violation, in-page error, illegal instruction, divide
  fault or escaping C++ exception inside a host `Create*PipelineState` is caught, the pipeline is named in the
  log with the faulting module and offset, the creation answers `E_FAIL` and the run goes on with that
  pipeline's draws skipped. Caught live in larp-amd on an RX 9070 XT, where 9,677 pipelines were made after it.
  It works beside `pipeline/guard.rs` (`CMAC_COMPILER_GUARD`, Mudskipper's, on for every card): that vectored
  handler is asked first and takes a null access on a worker; this takes what it passes on (another address,
  another kind of fault, a title thread's own compile). The callback is `extern "C-unwind"`, as the fault is
  unwound through it. Tests here raise a real null read and a real divide fault through the same closure path
  and check they are caught and that the guard works again afterwards. Left out: `CMAC_LOG_PIPELINE_COMPILE`.
  A driver that faulted may hold a lock of its own, so a later compile could hang; larp-amd did not see it.
- **Intel XeSS frame generation** (`CMAC_XESS_FG=2..4`, **off unless set**, as in larp-amd since 4.6.1; with
  `CMAC_XESS_PATH`, the folder holding Intel's `libxess_fg.dll` and `libxell.dll`; every card). From e1a7de8
  and d4dbf22, larp-amd-fix (there ported from MrEikka/jaxe), 53134c9, Not4Eric, and 4dad2cf, nomfpv (larp-amd
  pull request 639). **Nothing is fetched**: larp-amd's engine never downloaded the DLLs, its launcher did, and
  that part is not ported; the player takes the two files from Intel's XeSS SDK (3.0 or later). New `cmac-gpu`
  `xefg.rs`, as larp-amd has it; hooks in `host.rs` (`presenter`: Intel's proxy swap chain in place of a plain
  one; `present`: the frame tagged on the list that copies it to the back buffer, the picture taken to the
  exact COPY_SOURCE layout for the tag, the tagged depth and motion vectors held until the list has run, the
  present id around `Present`), `dlssfg.rs` (`take_for_xefg`: the upscaler dispatch's copies of depth and motion
  vectors, jitter, scale and camera; cmac's own generators stand aside; the F1 status), `antilag.rs` (Anti-Lag 2
  yields, XeSS brings Intel's own latency library), `overlay/perf.rs` (F9 counts its frames). Two status texts
  in all nine locales (`status.fg_xess_active`, `status.fg_xess_waiting`). This tree's present path matched
  larp-amd's line for line at the places hooked, which is why the port is the source's code. Ours: it is not
  started where Streamline's frame generation owns the swap chain; the inputs are gathered only while Intel's
  swap chain presents; a run without it takes no lock at its presents. It needs the layer's upscaler on (FSR,
  DLSS), since that dispatch gives the inputs. Known from larp-amd: it costs about 400 MB of VRAM and on 8 GB
  cards lost more frames than it made (an RX 7600 fell from 22 to 8 fps); it recommends it on cards of 12 GB or
  more. Intel's swap chain presents from a thread of its own, outside this tree's graphics-queue lock (upstream
  #5673), as Streamline's does. Not run here: no card, no DLLs.
- **Three swap-chain buffers while frame generation is asked for** (`CMAC_SWAP_BUFFERS=2..4`; unset: 3 while
  cmac's own frame generation or XeSS's is asked for when the swap chain is made or resized, 2 as before
  without; every card). From b4cab91, missionaryj (larp-amd pull request 384). `cmac-gpu` `host.rs`
  `buffers()`. With frame generation two or more pictures are presented to each of the title's; with two
  buffers a present can wait for a buffer to come free, and here that wait is under the presenting side's lock
  (`dlssfg.rs` `PRESENTING`, which the title's present waits for) and under the graphics queue's lock
  (`present_swap_chain`, which every submission takes). A third buffer takes that wait away. larp-amd makes
  three for every run; here a run without frame generation keeps two, so nothing changes for it. A swap chain
  Streamline owns keeps its own count (`CMAC_SL_BUFFERS`). Measured in larp-amd with both halves of the pull
  request, FSR 2x at about 21 fps on an RX 7800 XT: the title's presents came every 45-48 ms instead of
  67-73 ms, varying by 7-8 ms instead of 70-75 ms. **Its other half is not ported**: there only the pacer
  presents and the presenting lock is never held across a present; this tree's pacer is upstream's later one
  (midframe pacing, anchors), where that would be a rewrite. With two tests.
- **Slots that show released render targets are let go** (`CMAC_RELEASED_SLOTS`, on; `0` off; every card).
  From 88c323f and 5c926aa, larp-amd-fix. `cmac-gpu` `descriptor.rs` (`released`, a thread of its own),
  `descriptor/host.rs` (`unmake_released`) and `resource.rs` (the title's release of a texture). A host
  descriptor slot holds the resource it shows until the title writes the slot again. At a frame reset (a
  respawn, a change of upscaler mode in the menu) the title makes its render targets anew in other slots and
  never writes the old ones, so about 100 targets of the old size, 0.4 to 0.9 GB, stayed on the card for the
  rest of the run; near the card's budget the driver then moved hot resources to the PC's memory: 2 to 8 fps
  until a restart (larp-amd issues 369, 389, 351, 341; on an RX 7800 XT at 4K, Quality to Native gave 12.1 fps
  instead of 2.5, and a 40-minute run kept VRAM flat). Two seconds after a release the slots that still show
  the texture are made null under the lock every making holds, with the primitive the texture registry's
  linger already uses (`unmake`); a slot the title uses again is made again. **Ours, narrower than the source**:
  larp-amd notes every texture the title releases; here only those whose contents exist on the host alone
  (targets, depth, unordered access, and their twins), and none at a loaded handle. A texture filled from
  title memory belongs to the registry (`texevents`), whose slots have their own linger and can be shown
  again; nulling those behind it could leave a live texture black. Upstream has no such fix. Not run in the
  game here. Nothing is lowered by it: memory the title gave up is freed.
- **The small streamed categories keep their budget** (`CMAC_STREAM_SMALL_KEEP`, on; `0` off; every card; it
  only acts where a stream budget is lowered). From 730235c, larp-amd-fix after oloStar1337's analysis.
  `cmac-gpu` `pager.rs` `scale_categories`: the title's categories of 32 MiB or less (16, 8, 16 and 1 MB) are
  not lowered in the pool's ratio. Lowering them gained about 15 MB and starved what the map and the interface
  stream: with a lowered budget the map and the pause menu stayed on a blue screen on cards of 8 GB (larp-amd
  issue 376). It raises four small budgets back to the title's own and lowers nothing. With a test beside
  vodka's. **Its other half is not taken**: a loan of up to 384 MiB past a lowered pool while the title is
  paused. Here the pool is not lowered at all (vodka's `CMAC_STREAM_NATIVE_POOL`, on), which answers the same
  refusals at the pool.
- **The warm manifest keeps across these switches**: `pipeline/manifest.rs` lists the run-time ones of this
  section as run-time only (and `CMAC_XESS_PATH` as a place), so setting one for play and not for a preload
  pass does not throw the manifest away. `CMAC_AMD_SPLIT_JOINS`, `CMAC_HEAP_NONUNIFORM` and
  `CMAC_AMD_LEAVE_OUT` change what is made and stay in its identity.

### What larp-amd has, and where it is here

| larp-amd | Commit, author | Here |
|---|---|---|
| A descriptor joined after a per-lane skip is non-uniform on AMD, not widened (RX 9000 crash while shaders are built, exit -1073741819 in the driver's compiler; larp-amd issue 348 and about 20 more) | 9c7e942, DanOSG (pull request 419) | Taken: `CMAC_AMD_SPLIT_JOINS`, on with an AMD card (above) |
| The graphics queue goes behind the copy queue's writes before it maps tiles of the streamed-geometry buffers (page-fault device loss on an RX 9070 XT, issue 698) | be97eb5, larp-amd-fix | Taken: `CMAC_TILES_AFTER_COPIES`, on (above). Upstream's #2378, already here, ordered unmaps only |
| The budget for small placed copies reserved atomically | b53f699, TibixDev (pull request 727) | Taken: `CMAC_PLACE_RESERVE`, on (above) |
| RX 6000: the card's compare list in an ExecuteCommandLists call of its own | 2d92bfd, larp-amd-fix, from MrEikka/jaxe v2026.12.06.14 | Taken: `CMAC_COMPARE_OWN_CALL`, on with an AMD card (above) |
| RX 6000: compute program 3e28ebd6128bd351 has its heap indices marked non-uniform (`CMAC_HEAP_NONUNIFORM`), and the card's generation by its PCI device id | 39da78c, 9e3068f, larp-amd-fix | Taken: `CMAC_HEAP_NONUNIFORM`, with larp-amd's default, and `amdgen.rs` (above) |
| RX 9000: mesh program 06a8af4c912176a2 left out (`CMAC_AMD_LEAVE_OUT`) | a8ec6b5, larp-amd-fix | Taken: `CMAC_AMD_LEAVE_OUT`, with larp-amd's default (above) |
| A limit for DirectStorage archive reads at once, for slow disks (`CMAC_DSTORAGE_FILE_READS`) | 40a2ad9, PotatoOfDoom (pull request 323) | Taken: `CMAC_DSTORAGE_FILE_READS`, off unless set (above) |
| FSR frame generation black flicker (issues 569, 574 and others) | a4d98c2, fernandosutter (pull request 622) | Left out: every part of it is for AMD's own frame generation swap chain (`CMAC_FSR_FG_PROXY`, below), which is not here. FSR frame generation paced by cmac, the only way here, is what 4.5.1 and 4.6.1 made the default again because of this flicker |
| FSR frame generation through AMD's swap chain (`CMAC_FSR_FG_PROXY`, `CMAC_FSR_SWAPCHAIN_VERSION`), from cmac-linux | 72e34e0, 2d8dbef, 7c64f48, 7fdb03c, larp-amd-fix | Left out: off by default in 4.6.1 (stutter, flicker, black frames; an RX 9070 XT lost at its start with the 4.0 chain), and it replaces this tree's swap chain, pacing and present path, which differ from larp-amd's |
| Intel XeSS frame generation (`CMAC_XESS_FG`, `CMAC_XESS_PATH`) | e1a7de8, d4dbf22 (from MrEikka/jaxe), 53134c9 Not4Eric, 4dad2cf nomfpv (pull request 639) | Taken, off unless set, for DLLs the player supplies (above). The launcher's download of them is never ported |
| Series S with an ultrawide output grows its UI memory pool | 7a24699, larp-amd-fix | Already here another way: `apps/cmac/src/hooks.rs` `ultrawide_output` sizes the pool for both consoles (`ui_pool_bytes_for_layout`, with its test) |
| Native Hor+ ultrawide output | f3db608, benni2250 (pull request 172) | Already here another way (upstream's `ultrawide_output` and `hud_virtual.rs`) |
| Saves: old files kept when a blob cannot be read | 126c170, TibixDev (pull request 725; upstream 71db814) | Already here (`xgamesave.rs`) |
| A descriptor reference retired before its slot is reused | c7d9aa1, TibixDev (pull request 726; upstream b3d429e) | Already here (`descriptor/host.rs` `give_back`) |
| AZERTY: a `bindings.ini` key at a letter place is matched by its place only | 42f2cf5, larp-amd-fix (issue 741, fix by wardpauwels) | Does not apply: the fault is in larp-amd's second keyboard path (`gameinput/mnk.rs`, Darner's, `CMAC_MNK`), which matched a key by its place or by its letter. This tree has one path (`gameinput/mouse.rs`, `controls.ini`), which matches by the letter the layout prints only, so no key can act twice. On AZERTY the default keys are where the letters W, A, S, D are printed; F1 > Controls rebinds them |
| 'pictures shown' counts no longer wrap | 5c1c78a, larp-amd-fix | Does not apply: that log line is not in this tree's `dlssfg.rs` |
| Anti-Lag 2 in the menu, and its F9 row saying on, paused (frame generation), not available or waiting | 493d193 gabrielcorreabsb, 719755d, ee36990, cf78829, bc065f6 | Already here from upstream (`antilag.rs`): the F1 row shows why it is not running (`status()`: driver, frame generation, next tick). The F9 row is not here |
| Heap indices read as one value for the wave, in pixel programs, on every AMD card (`CMAC_HEAP_FIRST_LANE`) | f6954fc, 5d7f95f, b5dd532 | Already here from upstream's AMD line |
| Killed pixels leave at the kill on AMD (`CMAC_NO_LIVE_QUADS`) | 5d0aa7e, 1b44bb3, a36fdaf | Here from upstream's AMD line, with upstream's default: every such program on an AMD card. larp-amd takes five programs only (35dff73759428365, 43fc2af1f70920f1, 59b1ba494f18c894, b37565055f2f7d3b, c10e7d95d8266d2a), because `all` made AMD's driver compile for hours on a first start in its 4.4. Left as upstream has it (forge-larp's area); if the first shader build on an AMD card takes hours, set `CMAC_NO_LIVE_QUADS` to those five |
| A device removal notes the stopped pixel program, and the next start takes it too | 4157f79, 0873478 mishap | Does not apply while every program is taken (row above) |
| BVH builder fences, coherent views, AMD root signatures, the glass prepass left out, the low-4-GiB cushion before the device is made | 19bb0d2, 29f5236 and others | Already here from upstream |
| The view heap at 1,000,000 views on AMD (`CMAC_VIEW_HEAP`) | 45cc4f6 | Already here another way: the replacement shaders are built for both heap sizes (`shader_replace::missing_wide_variants`) |
| A sampler's record kept out of a heap of views | 2d92bfd (second part) | Already here (`descriptor/host.rs` `sampler_in_views`) |
| Pipelines: at most 8 workers on AMD | 76d0bb8 | Not here. Upstream's AMD line has the same cap: left to forge-larp |
| A guard around the driver's compiler (`CMAC_COMPILER_GUARD`, `seh_guard.c`), `CMAC_LOG_PIPELINE_COMPILE` | fdfe2bd, Gabriel (pull request 584) | Taken as `CMAC_COMPILER_SEH`, on with an AMD card (above), beside this tree's own `CMAC_COMPILER_GUARD`. The compile log line is left out |
| The copy into a readback block takes the subresource's own layout (phone photos) | 8116a80, 3db0348, laranjeirajulianoo (upstream pull request 2259) | Upstream's: left to forge-larp |
| Small streamed categories keep their budget; a paused title may pass a lowered budget by 384 MiB (blue map on 8 GB cards) | 730235c, larp-amd-fix with oloStar1337 | The first taken: `CMAC_STREAM_SMALL_KEEP`, on (above). The loan left out: the pool is not lowered here (`CMAC_STREAM_NATIVE_POOL`, from vodka) |
| Host slots that showed textures the title released are made null (the slowdown for the rest of the session after a respawn or a change of upscaler mode) | 88c323f, 5c926aa, larp-amd-fix | Taken for render targets: `CMAC_RELEASED_SLOTS`, on (above) |
| The stream budget lowered on cards under 10 GiB | c2ccc10, skid (upstream #1122) | Not ported. It is in this tree already through upstream (`pager.rs` `auto_stream_budget`): on a card under 10 GiB the category budgets are lowered to a third of the card, the pool staying the title's (`CMAC_STREAM_NATIVE_POOL`). Flagged in the report against the user's rule that nothing lowers budgets by card size; not changed here |
| Frame generation: only the pacer presents, 3 swap-chain buffers | b4cab91, missionaryj (pull request 384) | The buffers taken: `CMAC_SWAP_BUFFERS`, three while frame generation is asked for (above). The pacer's rewrite left out: this tree's pacer (`dlssfg.rs`) is upstream's later one |
| `CMAC_KEEP_DRAWN`, `CMAC_PIPELINE_HOLD=drawn`, `CMAC_PIPELINE_BACKGROUND_THREADS` | 4ea01a7, 3408d50, 60657da | The first is here as upstream's `CMAC_KEEP_DRAWN_PIPELINES`. The hold for drawn pipelines only is not ported: this tree's start differs (warm manifest, `CMAC_PLAY_COMPILE`) |
| Shader cache keyed on the translator's code without comments | 3be4257, 3682a94 | Not ported: build machinery (`src_hash.rs`, a manifest) that this tree's key (`cmac_shader::sources`) does not have. A candidate: it would spare a re-translation after comment-only changes |
| Game TAA off under an upscaler, upscaler mode "native", borderless fixes, DPI-true monitor compare, PlayStation rumble slots, prompts for mouse and keyboard, first-person view, HUD-less frame generation, kept mips cap, memory lines, audio fixes | 798bcfd, f381bee and others | Upstream's or the gamingwithhomie fork's, most here through upstream; the rest left to forge-larp |
| HDR luminance of every display | 877c2b3, Sahil A Singh (pull request 235) | Does not apply: HDR is removed here |
| Under Wine an AMD card's `CMAC_NO_LIVE_QUADS` lists are off; the Linux part of 4.6.1 | 434ceb0 | Left out: Linux only (and upstream's `live_quads_host` here already leaves Wine out) |
| The launcher (`launcher.cmd`), `options.ini`, the recommended-settings button, export and import, the XeSS download | the release packages | Not in the repository's Rust code; the launcher here is Mudskipper's. The XeSS download is never ported (nothing is fetched at run time) |
| Test dumps for an AMD host (`CMAC_DUMP_PROGRAMS`, `CMAC_DUMP_WAVE`), `CMAC_MESH_COUNTS`, `CMAC_DEFER_DISCARDS`, `CMAC_DSP_GAIN`, `CMAC_DSP_CONVOLVE` | 60d4cf6, bbf3ef4, 91a0ffe, e49298a | Left out: test switches off by default there (`CMAC_MESH_COUNTS` "did not fix the crash it was tried for"; `CMAC_DEFER_DISCARDS` still made the driver compile for over an hour) |

### The switches of this section

| Switch | Default | Cards | What it does |
|---|---|---|---|
| `CMAC_AMD_SPLIT_JOINS` | on with an AMD card | AMD | A descriptor joined after a per-lane skip stays per lane (shader cache key) |
| `CMAC_HEAP_NONUNIFORM` | one compute program on an RX 6000 | AMD RX 6000 | Its heap indices marked non-uniform (shader cache key); twin of `MUD_HEAP_NONUNIFORM` |
| `CMAC_AMD_LEAVE_OUT` | `default`: one mesh program on an RX 9000 | AMD RX 9000 | That program's pipelines left out; `off` draws it; twin of `MUD_AMD_LEAVE_OUT` |
| `CMAC_COMPARE_OWN_CALL` | on with an AMD card | AMD | The compare of card copies in a call of its own |
| `CMAC_COMPILER_SEH` | on with an AMD card | AMD | A fault of the driver's compiler in a pipeline's creation is caught |
| `CMAC_TILES_AFTER_COPIES` | on | all | Streamed-geometry tile mappings behind the copy queue's writes |
| `CMAC_PLACE_RESERVE` | on | all | The small placed copies' budget reserved in one step |
| `CMAC_RELEASED_SLOTS` | on | all | Slots that show released render targets are let go |
| `CMAC_STREAM_SMALL_KEEP` | on | all | Small streamed categories keep their budget where a stream budget is lowered |
| `CMAC_SWAP_BUFFERS` | 3 with frame generation asked for, else 2 | all | The swap chain's buffers (2 to 4) |
| `CMAC_XESS_FG` | off | all | Intel XeSS frame generation, 2 to 4 |
| `CMAC_XESS_PATH` | unset | all | The folder with Intel's two DLLs, supplied by the player |
| `CMAC_DSTORAGE_FILE_READS` | off | all | A limit for archive reads at once, 1 to 64 |

Each has a row in `nvidia/cmac/docs/environment-variables.md`. The parity files are the integrator's: the
root `cargo test -p xtask` names nine of these as unpaired without a class (`CMAC_AMD_SPLIT_JOINS`,
`CMAC_COMPARE_OWN_CALL`, `CMAC_COMPILER_SEH`, `CMAC_DSTORAGE_FILE_READS`, `CMAC_PLACE_RESERVE`,
`CMAC_SWAP_BUFFERS`, `CMAC_TILES_AFTER_COPIES`, `CMAC_XESS_FG`, `CMAC_XESS_PATH`; `CMAC_RELEASED_SLOTS` and
`CMAC_STREAM_SMALL_KEEP` came after that run and will join them). `CMAC_HEAP_NONUNIFORM` and
`CMAC_AMD_LEAVE_OUT` pair with the AMD engine's switches, whose class lines still say cmac runs on NVIDIA only.

### Left for a later run

- **FSR frame generation through AMD's own swap chain** (`CMAC_FSR_FG_PROXY`, 72e34e0 and five more, with
  pull request 622's flicker fix, a4d98c2). Only as one piece: wrap the swap chain with FidelityFX's
  (`ffxCreateContextDescFrameGenerationSwapChainWrapDX12`) in `host.rs` `presenter` where XeSS's proxy is made
  now, give it a present callback that draws the interface planes and the panels over every picture
  (`fsrfg.rs`), size its context from the composed back buffer and generate in the scene's viewport, pin its
  version to 3.1. Off by default in larp-amd since 4.6.1, so it would come in off.
- **Only the pacer presents** (the other half of pull request 384): `dlssfg.rs` holds its presenting lock
  across `Present`, and the title's present shows a late picture itself (`catch_up`). The rewrite needs a
  second lock held from recording to `Present` and the presenting lock let go before it, in a pacer that has
  upstream's midframe pacing. To be done with a card to measure on. `CMAC_SWAP_BUFFERS` is its smaller half.
- **`CMAC_PIPELINE_HOLD=drawn`** (60657da): hold the title at its menu only for the pipelines earlier runs
  drew, make the rest in the background. Needs the drawn and dispatched lists (`pipeline/created.rs`) and a
  second worker phase in `pipeline/make.rs`; this tree has `CMAC_PLAY_COMPILE` for the same wish.
- **The shader cache keyed on the translator's code without comments** (3be4257, 3682a94): a build script
  that hashes `cmac-shader`'s sources stripped of comments and tests, so a comment-only change translates
  nothing again. Every port that touches `cmac-shader` costs players one re-translation today.
- **An F9 row for Anti-Lag 2** (cf78829, bc065f6): the F1 row already says why it is not running.
- **`CMAC_LOG_PIPELINE_COMPILE`** (part of fdfe2bd): a line flushed before every creation.
- **Keys by place on other keyboard layouts**: larp-amd's second keyboard path reads the letter keys by their
  place, so W, A, S, D are under the same fingers on AZERTY. This tree reads the letter a layout prints, and a
  player on AZERTY rebinds in F1 > Controls. A default that follows the layout (`cmac_core::pad`
  `letter_in_layout` is there for it) would be a small feature of its own.
- **For the launcher** (another agent's): a row for XeSS frame generation that asks for the DLLs' folder and
  sets `CMAC_XESS_FG` and `CMAC_XESS_PATH`, never a download; and `CMAC_SWAP_BUFFERS` needs nothing.

### What to try on an AMD card

- RX 9000: a first start with an empty shader cache. The crash while pipelines are made (exit -1073741819
  in the driver's compiler) should not come; if a compile still faults, the log has a line "a fault of the
  driver's shader compiler was caught" and the game goes on. Then the gun shop, the boat mission and mission
  cutscenes with the default, and once with `CMAC_AMD_LEAVE_OUT=off` to see what that mesh program draws.
- RX 6000: entering the world right after the loading screen, the first cutscene, and damage effects
  (explosions). If the device is still lost right after loading, `CMAC_FOLD_SENDS=0`.
- Any card of 8 to 12 GB: change the upscaler mode in F1 or respawn a few times, then watch VRAM and fps in
  F9: they should come back to where they were (`CMAC_RELEASED_SLOTS=0` for the old way).
- Frame generation (FSR 2x): evenness against `CMAC_SWAP_BUFFERS=2`.
- XeSS frame generation on a card of 12 GB or more: Intel's two DLLs in a folder, `CMAC_XESS_PATH` to it,
  `CMAC_XESS_FG=2`, FSR as the upscaler. The log says "its swap chain presents" and then "generating"; F9
  shows XeSS 2x.
- The start line in the log on an AMD card names the card id, generation, driver and each workaround taken.

### Checks run (2026-12-10, MSVC, offline, locked)

At the branch's last code commit, in cmac's workspace: `cargo clippy -p cmac-shader -p cmac-core -p cmac-gpu
-p cmac-hle -p cmac --all-targets -- -D warnings`: no warnings. `cargo test --no-fail-fast` of each:
cmac-shader 166 passed, 5 ignored (and its seven integration test files, all passed); cmac-core 40 passed;
cmac-gpu 762 passed, 39 ignored; cmac-hle 490 passed, 8 ignored; cmac 121 passed, 1 ignored, then 8 and 3.
Each port also had its own run before its commit. `cargo xtask policy --staged` passed for every commit. The
root `cargo test -p xtask`: 10 passed, 2 failed, both expected on this branch (the asset policy over the
untracked build folders, and the parity classes of the new switches, which are the integrator's file).
Nothing was built for release and nothing was run in the game or on an AMD card.

## 2026-12-10: round 2, upstream LarpCity (main, the forge's main, the release line)

Checked against larpcity/larp (GPL-3.0-or-later) on 2026-12-10, late: GitHub `main` 3575cd33, the forge's own
`main` (git.larpcity.xyz) 0e2680dc, `release/v1.3.1` 072601bb. Since the sync above the two mains were made one:
79882ff8 ("Bring over the 80 PRs merged on GitHub after the move", #5536) merges GitHub's `main` at 712074ef
into the forge's, and GitHub's `main` now follows the forge's; 0e2680dc is three more merges past 3575cd33. No
new release tag: `v1.3.1-rc.4` and `v1.3.1-amd-rc.4` are still the newest. `release/amd-v1.3.1` (2554c234) has
not moved; `release/arc-v1.3.1` and `release/linux-v1.3.1` are out of scope as before.

What was new for this tree is the forge's merges after dd35cab6, in its first-parent order (through the sync
merges d985b1fd, c9a42a01, bb22ce43, 6ed194f6), and one commit of the release line. Each was applied with
`git apply --3way --directory=nvidia/cmac` from the diff of its merge against its first parent, the three-way
base read from the upstream clone's objects; a conflict was resolved by hand against upstream's own merged
file. Where this tree's file had no change of its own, upstream's merged file was taken whole.

Taken, in upstream's order (PR, merge, commits, author):

| PR | Merge | Commits | What |
|---|---|---|---|
| #4426 | 659cc5b1 | 332aebdd, a905289e, 8adb43f3, ac74f011, 63c9f683 (aptenstudio) | The sun shadow's min/max mips were built one texel off on NVIDIA (dark 16x16 squares with soft shadows on): point samples through a rounding sampler move by half a 1/256 texel step, in the one program listed (`by_hash/rounded_point_samples.rs`, 52a86f2c41d1882b). Only that program's DXIL and cache key change. |
| #4581 | 491a9eb2 | 11b82f72, 3d84911a, a02c3003 (aptenstudio) | `monitorx`/`mwaitx` patched in place the first time they fault, on a processor without them (Intel), instead of an exception per turn of the title's wait loops. `CMAC_PATCH_WAITS` (on; `0` emulates each time). |
| #5457 | 5616ce07 | 91bd9f75 (xinsys), 905c8040, 321ac4f3, 5ea84561 (aptenstudio) | The ray-tracing replacement shaders: `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` at every `TraceRayInline`, `-enable-16bit-types` with `float16_t`, `Load4` candidate loops; a replacement that needs native 16-bit shader ops is refused on a device without them (the translation runs); the lane counters compiled as their own `rt-counts/` variant that only a diagnostics build loads. |
| #5460 | 36a6c686 | eba0bf25 (xinsys), c41a3b27, e5e38979, 236f4d10, 9c6f2613 (aptenstudio) | The translator: mesh lowering, the raw-view shift packed into bits 28..29 of a table list's word (translated programs no longer read the shift table; replacements get the words without it), more DXIL clean-up passes (eight rounds, `factor_select_i1`, `coalesce_raw_loads`), and the legacy multiply keeping +0 for a zero factor on NVIDIA. Every translated program's DXIL changes: the shader and pipeline caches are made again once. |
| #2574 | 7c4f39f2 | db2c7a8f (Altroo) | FAQ: NVIDIA's driver shader cache size and repeat starts (question 13 here). |
| #2633 | 7b50a114 | 68e98355, 6929f307 (Roget Benjamin) | Tests of the transient pool's page marks. |
| #2670 | 2bae08ac | ce0419e3 (Altroo) | The map's drag check no longer overflows on large coordinate differences. |
| #2911 | fcd49b93 | 9e856bac (Jordan) | A global barrier from a non-common texture access to `ACCESS_COMMON` is rewritten (debug layer message 1331). |
| #3110 | 9f54bd04 | e72ed1fc (Josh Davey) | Test order only (d16 read-back after its store). |
| #3695 | 6a4fae5a | 2223b832, 4bd35803, 3066b597 (Assaf112) | `media::local` refuses mixed-slash UNC paths and accepts mixed-slash extended drive paths. |
| #3263 | acd1bb88 | 8420fecf (Assaf112) | Loader TLS: tests of the register slots. |
| #3271 | f81a1697 | 8006882e, 06c4828d (Assaf112) | Loader detours: a call stub checks its inputs and the target's protection before it takes a slot. |
| #3162 | d32de20d | a54f688b (Assaf112) | Loader relocation search: tests. |
| #4169 | 94468dce | 2e99de0e (LuCz) | Tightly packed linear texture slices up to 64 KiB copied in one pass. |
| #4238 | 43c6d159 | ee63ec59 (amazedturnip) | DIR64 relocation targets with checked arithmetic. |
| #4283 | c119cc1b | a17f1384 (jfm1894) | A thread still on an older frame takes none of a newer frame's pipeline wait budget (two budgets were waited in one frame). |
| #3575 | d9371287 | a390a7a4 (mihalij) | The log names the value an unmet present wait stood at. |
| #4003 | b9f9d8cd | d05cbb74 (Assaf112) | A suspended thread's stack bounds are read safely. |
| #4065 | ce351af9 | 08717e13 (cloph-dsp) | The trigger hardware test runs in a process of its own. |
| #4353 | 33e9831b | 5fe3f14a, dd1abcda, ecb4426c (s3lverd, T3 Code server) | The outside-the-source-tree check follows a dangling link in a path's tail. |
| #4124 | 9363614b | d368012f (Claude, bangforyourbuck-sudo) | Troubleshooting: native ultrawide and VI-Ultrawide are not combined. |
| #4275 | b2711e1e | 41387cbd (amazedturnip) | An in-memory prompt movie whose address span wraps is refused. |
| #4303 | 49f9c9e1 | e5fe8367 (Altroo) | An empty DRED report is said as such, without a guessed cause. |
| #4356 | 6b80e545 | 0df30d47, e755cc2f (s3lverd, T3 Code server) | The bcpack table reader returns an error where it panicked. |
| #4428 | fc110ca7 | 441c81e7, 2e553bd5 (Altroo) | Diagnostic command notes skip constants the card owns. |
| #4461 | ffd25591 | 803b5264 (Altroo) | Diagnostics: bytes left in loose windows for unsized root views. |
| #2802 | cf7b0760 | e5881452, 47d22951, 55d28164 (Altroo) | Troubleshooting: the title-image read at `+0x56edab` (section 2G here). |
| #4054 | ae064f2e | c9c7801a, 9be57c6b (cloph-dsp) | The sampler debug-layer test runs in a process of its own. |
| #3130 | 836b292c | 03ef5596 (liandraraiane) | `CMAC_CARD_TIMES` logs the card clock's breakdown at info. |
| #3235 | a273b2bc | fea92809 (amazedturnip) | bcpack: a reference past the dictionary is refused. |
| #4373 | 3575cd33 | f13fbbd0 (s3lverd) | DirectStorage: no scheduler where no worker started. |
| #4380 | e0ebbc41 | 7bd9f525 (s3lverd) | XMem's byte counters saturate instead of wrapping. |
| #4011 | 9b517e6d | f93a07e9 (mynzjerko) | A list keeps the depth twins and owned textures its legacy barriers name alive. |
| #5193 | 0e2680dc | 8f2fc939, e3bf5308 (RiceDee) | Streamline DLSS frame generation is told where the picture is when it has bars. |
| #4870 | 072601bb (release/v1.3.1) | dd88d30d (Altroo) | `cmac recommend` shows the processor's model. |

Done by hand, and what was kept:

- **#4581** `cmac-loader` `console_insn.rs`: upstream's own merge of it with #5616's `insertq` thunk (d985b1fd),
  whole; this tree's file was upstream's.
- **#5457** `apps/cmac/build.rs`: this tree's `resources()` (the icon and version block) kept. Vodka's build-time
  `CMAC_RT_COUNTS=1` (`build_defines`, the `defines.txt` stamp; the vodka section above) is **replaced** by
  upstream's variant: a plain build still ships the six RaytraceVBuffer replacements without their lane counters,
  and a diagnostics build loads the counted ones from `rt-counts/`, with no build variable. In those six shaders
  the counter block is upstream's (`#ifdef CMAC_RT_COUNTS` around the buffer, its offset and `rt_count`; `#define
  rt_count(i, lanes)` otherwise); vodka's other changes there (the shift read once, the table-list loads, the
  per-bin lane counts) stay. 48 `TraceRayInline` lines conflicted because vodka had put the flag on the
  `RayQuery` template only: upstream's line (the flag in both places) was taken. The eight replacements this tree
  has from vodka use no 16-bit type; all 94 sources and the six counted variants compile with dxc.
- **#5460** `cmac-gpu` `draw.rs`: the byte-view cache (vodka 2d1dc51) keeps the packed word, not the bare slot;
  the standing-list fast path (vodka 6ccc959, `CMAC_STANDING_FAST`) is not taken by a replacement program whose
  list has a packed shift, so it still gets the stripped copy. `descriptor/host.rs`: `shift_of` reads the pair's
  second field, as upstream's merge c9a42a01. `shader_replace.rs`: upstream's `SLOT_SHIFTS` rule before this
  tree's tidied `find`. `cmac-shader` `opt.rs`: this tree's dominator tree kept across rounds stays (the two new
  passes only read terminators; its test follows the eight rounds), as does `legacy.rs` (`CMAC_LEGACY_MUL=data`).
  `lower.rs`: `CMAC_LEGACY_MUL=data` first, then upstream's rules; `written_too` (coherent views) kept with the
  cached result type. Seven clippy findings in upstream's new code fixed without a change of behaviour
  (`bitcode.rs`, `shader.rs`, `opt.rs`, `buffer_tests.rs`).
- **#2574** FAQ: the recording-thread question becomes 12 (it stood as a second 13), the new one 13.
- **#2633** `heap_events.rs`: upstream's tests under `pool_mark_tests`; this file had a `tests` module already.
- **#3162**, **#4238** `relocate.rs`, `prepare.rs`: upstream's merged files whole (this tree's only change was
  the same tidy-up; `prepare.rs` had none).
- **#4353** `policy.rs`: this tree's rule stays (the tree is found by its marker, no source path compiled in).
- **#4373** `dstorage.rs`: upstream's `workers_started` with this tree's fuller log line.
- **#3130**, **#4011** `host.rs`, `list.rs`: upstream's tests beside this tree's.
- **#4124**, **#2802** docs: upstream's lines put into this tree's text by hand; upstream's section F is G here.

Left out:

- **#4023** 36707622 (d2f9f347, `host_name.rs`: overflowing `UNICODE_STRING` lengths): `CMAC_HOST_NAME` is on
  the list of things not to port; its file is in this tree from an earlier sync and was left as it is.
- **#4284** c19780ea (`tools/frame-report`) and **#3614** 3e59f26d (the packaged `.cmd` launcher's
  `options.ini` errors: this tree's players start cmac from Mudskipper's launcher).
- The sync merges' own resolutions (d985b1fd: `cardmem.rs`, `dlssfg.rs`, `rt.rs`, `mouse.rs`, `extra.rs`;
  c9a42a01: `descriptor/host.rs`; 6ed194f6: `prepare.rs`) were compared with this tree: the section above had
  joined the same pairs by hand (#5690/#3169/#5653, #2577, #4570). One difference was found in `mouse.rs`: GitHub
  main's a844865c (#5524) was not here; see "Upstream commits the earlier syncs had passed over" below.

New switch: `CMAC_PATCH_WAITS` (upstream's default: on where the processor lacks `monitorx`/`mwaitx`; `0`
emulates them each time). Two names only tests read: `CMAC_TEST_DS_TRIGGERS_CHILD`,
`CMAC_TEST_SAMPLER_LAYER_CHILD`. Gone: the build-time `CMAC_RT_COUNTS` variable (above).

### The two menu fixes left from the section above (#3574, #4408)

Their code is the shared menu's (`crates/mudskipper-menu`).

- **#3574** 7c9ff1ee (Magn-coder): the tab shown is solid on a see-through menu. `paint.rs`: the tab's shape
  raises the picture's alpha (`true` for `!active`), with upstream's test. The side-panel look (`side.rs`) has
  no tab strip, and its picked page was solid already.
- **#4408** 5cfdc250 (Altroo, b485fb52, 7096fbfc): moving back up from the bottom moves the highlight inside the
  list instead of dragging the list with it. `side.rs` (cmac's look): `SideView::scroll` is where the list stood,
  `side_scroll` the rule; cmac keeps it per page (`cmac-hle` `settings/look.rs` `Place::scroll`; `view`, `show`
  and `menu.rs` `show` take the state mutably, as upstream). `paint.rs` (the older painter): `list_scroll` and
  `paint_hits_from`; `View` and `paint_hits` are unchanged, because the AMD engine builds `View` by a struct
  literal (`mudskipper-gpu` `overlay/shared_menu.rs`, another developer's), so its menu keeps the old behaviour
  until it keeps the offset and calls `paint_hits_from`. Upstream's two tests are ported to both painters, with
  a painted test each.

### Upstream commits the earlier syncs had passed over

Every non-merge commit of upstream since this tree's base (`deb2a0d..0e2680dc`, 753 that add lines under
`crates/`, `apps/` or `shaders/`) was measured again: which of the lines it adds upstream's newest tree still
has and this tree lacks. 145 commits have such lines. Most are this tree's own forms of the same code (the
shared menu, the audio from Mudskipper, the vodka ports, tidied lines, removed HDR). The ones that were real
gaps are taken now, in upstream's order:

| Commit | PR | What | Here |
|---|---|---|---|
| cf400d3d | #5197 | Test: every settings field fits the title's block. | Clean; one arm added for this tree's `Target::DrawScale` (it has no field of its own). |
| 2afe538a | #4516 | Test: the XMA stereo fixture's two-bit trailer. | Clean. |
| 15e1720e | #4355 | The shader cache syncs a written entry to disk and refuses an empty one (a cut-off write no longer leaves an empty translation). | Clean (`cmac-pipeline` `cache.rs`). |
| f69f15d4 | #4406 | The first apply logs the title's own value of every option (one line in `play.log`). | By hand in `cmac-hle` `settings.rs`: beside this tree's frame cap and draw scale. |
| df136262 | #5173 | `cmac-pe`: an export address at or past `SizeOfImage` is refused. | Clean. |
| 9213ef43 | #5133 | Test: a kill at any step of a save leaves the old container or the new one. | Three-way, no conflict. |
| 2533ecb4 | #5386 | `cmac-pe`: the TLS directory is found in a section with `VirtualSize` 0. | Clean after #5173. |
| 5253e0d9 | #5393 (ruoye) | The title's quality values 4 and 5 are named where the menu shows the title's own value ("Game (Custom)" in place of "Game (4)"). | By hand in both `settings.rs`; `menu.choice.custom` and `menu.choice.special` in all nine `locales/*.json` with upstream's translations, written with a capital as this catalog writes choices; the tests expect this catalog's words. |
| a844865c | #5524 (Vezlin1) | With the radial wheel open while driving, W and S no longer latch the triggers and LMB no longer fires RB, so the mouse buttons cycle items in a slot. | By hand in `mouse.rs` `apply_driving_overrides`: the lean stays with the gameplay camera only, as this tree has it. With its test. |
| bcec2b08 | #5572 | Test: the link-limit test is skipped where the temp folder allows more links. | Clean. |

Looked at and left as they are:

- a115547a (#5303, a variable's unusable value names the values it takes): a log line's wording; its list must
  mirror the variable parsing, which differs here (no HDR rows, the draw and density scales).
- 06a065e5 (#4824, F7 in diagnostics builds): diagnostics builds only.
- dc607460 (#5602, the fence wait's time-out 25 ms): here as vodka's `CMAC_FENCE_WAIT_MS`, default 25.
- 65f63e3b, 524087cb (`CMAC_KEPT_MIPS_MB`) and e15cd818 (#1162, new card copies gated on a RAM floor): limits
  by the card's or the PC's size, taken out of this tree on purpose.
- ee741fe2, 0890fd30, 10a1313d, 7b14e1d9, d92ec636, dde8d86d (MFG Unlocker), 95974ea7 (the mods folder),
  d2f9f347, a7c84442, bf53ca5d (`CMAC_HOST_NAME`), 047666f8, e9eb3b7f (`ru`, `it`): not ported, as before.
- 40578334 (#5374, comments in `audio.rs`): the audio module is Mudskipper's here.

The audit's scripts are not in the repository; its measure is "the trimmed line is in the same file", so a
commit whose lines this tree wrote another way shows as a gap until read.

### The forge's open pull requests

The forge (git.larpcity.xyz) had 990 branches not merged into its `main` on 2026-12-10; its labels were read
through its API (`reviewed-ready`, `pr:maintainer`, `pr:review`, `goal:frame-pacing-perf`,
`goal:stability-crashes`). Very few open pull requests carry an approval: two are `reviewed-ready` and one is
`pr:maintainer`, and none of the three could be taken as it stands (below). Taken are the ones that are one
change in one place, come with tests that run here, and could be read to the end; each behind its own switch.

Taken (commits b9673e3, 36d4702 and 518ef67 of this branch):

| PR | Branch, commits, author | What | Switch |
|---|---|---|---|
| #3431 | `prikhi/title-two-samplers`, 4847d3c1, c8405084, 0d7d47f4, 253a2dd6, cd435d16, 7c7c932f (Pavan Rikhi); CI passed upstream, approval pending | The title has 27 distinct static samplers and upstream's fixed order (`pipeline/samplers.rs`) listed 25. On NVIDIA a pipeline with one of the other two got a name of its run's own and was compiled again at every start. Both are appended (the 25 places and every blob name made with them stay). And when the driver refuses one sampler, the ones placed before it keep their places, where the whole order was dropped. | `CMAC_STATIC_SAMPLERS_ALL`, on (the source has no switch; the port is the source's code and its tests pass here). `0`: only the first 25 are placed, with the names and the manifest identity as before. NVIDIA on Windows only, as the order itself. |
| #3732 | `ZerefDragnee1l/fix/texevents-read-late-byte-accounting`, d23c56e4, f090aee3 (ZerefDragnee1l); 17 review comments, not approved yet | The texture thread counts a late read's bytes against the upload bound before it reads them. A release of that memory meanwhile left them counted until the next drain, so the thread took the queue for fuller than it was and left reads to the drain (the submitting thread). Such a read now gives its bytes back, within the drain it reserved in, and a read already released cuts no upload memory. | `CMAC_LATE_READ_UNDO`, on (as the source, which has no switch; by hand into this tree's `texevents.rs`, its four tests and one of ours pass). `0`: counted as before. Listed in the warm manifest's `RUNTIME_ONLY`. Every card. |
| issue #3919 | `s3lverd/perf/heap-pass-burst`, 5086b3d0 (s3lverd); the sizes are the ones the issue's reporter played with | The pass over the buffer views shaders pick by index reads two logs (changed host copies, ended views) and looks at every buffer slot of the heap, 83,000 to 95,000 of them, when a log has lost entries: about 0.1 s, 1.3 s in the report. A frame that streams a lot (loading, aiming) tells more than the 4,096 and 16,384 they kept. Both keep 262,144 now (up to 10 MiB together); what recording threads ask of the log reads no more of it than before. | `CMAC_CHANGE_LOG_LONG`, on (as the source). `0`: the sizes before. Runtime only. Every card. |
| issue #2935 | `TallTeezSteez/fix/ssr-prepass-wave-wide`, 4579c98b, e9603856 (TallTeezSteez); A/B captures on an RTX 4080 | The screen-space reflections' two ray pre-passes (7168dd781ca7efb9, d2b169b82f67ec5b) ran in their stripped forms on cards with 32-lane waves, and their masks came out in 4x4 steps: small square blocks in reflections on paint and glass. `by_hash/whole.rs` runs both wave-wide, as the console does. | `CMAC_SSR_PREPASS_WAVE_WIDE`, on (as the source; its test and one of ours pass). `0`: no rule for the two, as before. The rule is in each program's own cache key, so only those two are translated again. What it costs a frame is not measured. |
| (none) | `moistman7/fix/dlssg-jitter-pixels`, f7829817, f586e590, f2034abf (moistman7) | DLSS frame generation through cmac's own backend (the default here) was given the upscaler's jitter in clip space, about a thousandth of its value in pixels; the pull request gives it in render pixels, as Streamline's constants are documented, against shimmer on thin bright edges in generated frames. With it, a log line of the exact values at each change of size. | `CMAC_DLSSG_JITTER_PIXELS`, **off** (the source has it always): which units NVIDIA's library reads could not be checked here without a run of the game. `1` to try it. Runtime only. NVIDIA only. |
| issue #3322 | `BeegSchmooze/fix/bink-skipped-loop-paced`, 6668ffde (BeegSchmooze) | With `CMAC_SKIP_BINK=all`, a skipped looping movie answered every `BinkWait` with "now": the title's movie thread spun through its frame loop holding one of the title's locks, and the watchdog ended the run. The wait is answered at the movie's own frame rate. | `CMAC_BINK_SKIP_PACED`, on (as the source). `0`: as before. Runtime only. Every card. |

Looked at and not taken:

- **#4294** `brunofgmag/fix/heap-buffer-null-slot` (`reviewed-ready`; null buffer views for a heap slot that holds
  no buffer view): written from a Linux fault report its author could not tie to this path, run only under
  Proton, its cost per frame not measured (5,303 programs grow), and it sits on the lowering before #5460.
- **#2340** `Vancete/feat/dittosr-fg-multiframe` (`reviewed-ready`; DittoSR frame generation up to 5x): only with
  DittoSR's runtime, which Mudskipper's launcher neither ships nor selects.
- **#2289** `KleiinMoretti/feat/intel-console-insn` (`pr:maintainer`; `clzero` loops and waits patched in place
  on processors without them, 1,652 lines): it rewrites `console_insn.rs`, which #4581 (merged, taken above) has
  just changed for the waits; upstream has to join the two first. The gain is for Intel processors.
- **github-pr/5476** (xinsys, taken over by aptenstudio; barriers, uploads, RT builds, 1,774 lines): the
  maintainer is still taking parts of it back (six fixes on 2026-12-10), and it is in `barriers.rs`, `host.rs`,
  `list.rs` and `rt.rs`, where this tree has its own changes. **github-pr/5477** (`CMAC_UNIFIED_ROOTS`): opt-in
  upstream, and it moves the static samplers' registers, which this tree orders itself.
- **#3367** `zeref/fix-recset-16bit-overflow-guard` (a guard on the title's 16-bit record-set size, from
  GIMZZY's V4): changes requested twice, never run in the game, and it calls two of the title's functions.
- **#3638** `byburak3525/fix/xasync-terminate-from-own-task`: no case of the hang in play is known.
- **#5549** `switchboy/fix-2989-empty-take` (the crash at `+0x8f67e7`): under Wine/Proton only.
- **#3756** `Altroo/perf/3741-fsr-dispatch-slots`: three small allocations a frame.
- **#3557** `amazedturnip/cmac-ap/fix-xgamesave-blob-size-truncation`: save blobs over 4 GiB.
- **#2022** `RussianSanta12/supersede/654` (`CMAC_SOUND_THREADS`, the sound threads in Windows' Pro Audio
  class): it is written into upstream's `audio.rs`; this tree's audio module is Mudskipper's.
- **#3753** `Skid-ster/pr/heapfeed-coalesce` (pad and gap fill on top of #936, 764 lines),
  `Arutemu2099/feat/avx2-bcpack` (an AVX2 BCPack decoder, 3,262 lines, beside the competing #1881),
  **github-pr/5400** (small shadow copies in owned slabs, no description), `Kisanae/perf/host-overlap-copy-before-texture`
  (#2253), `sagita88123/perf/gpu-keep-batch`, `molodayamama/perf/gpu-draw-submit-hotpath`,
  `RodriMora/perf/small-list-reap-offload`, `AidenCB/perf/translator-byte-identical`: each is in a file this
  tree changed with the vodka ports (`heapfeed.rs`, `host.rs`, `draw.rs`, `allocators.rs`, the translator), so
  each is a port by hand that needs a run in the game to judge. Candidates for a next round, the BCPack decoder
  and #3753 first (texture streaming and upload cost).
- ZerefDragnee1l's large pull requests (#3945, #3908, #3906, #3896, #3728, #3667, #3462, #2886, #2883, #2604,
  #2563): several topics each; vodka carries much of that line and its agent covers it (#3906's frame timer,
  #3896's leaks and #2563's sliders are already here).

All 854 unmerged branches with a change under `crates/`, `apps/` or `shaders/` were also tried against this tree:
151 apply as they are (the four above among them). Of those, read and left for a next round: github-pr/5449
(mesh shaders whose lanes never meet as one wave of 32, 0.3 ms a frame on an RTX 4080, in the mesh lowering
#5460 has just changed), `muffincobra/perf/table-list-carry` (three bind-path savings from a profile, no
before and after), `RomanFama592/fix/cube-grad-min-lod`, `larping-clanker/fix/release-card-wait-timeout`,
`Yoshi-233/fix/playstation-slot-ownership`; the maintainers' own open branches (ExzoTikStyle's shader
clean-up passes, composite slot words, #1688, the scoped warm manifest) sit on the lowering before #5460 or
are still changing; and the ones without a word of description (`rison1337/fix/texture-overlap-refresh`,
`BrandonCasa/fix/sparse-geometry-queue-ordering`, `vsf16/mcp/sdl-hotplug-scan-v2`,
`xmorvay/fix/native-render-dimensions`, `XG2020/fix/tiled-shadow-sync-602`) were not judged. #5585
(`agent/gpt6-dlss-ultra-quality-classification-20261211`, DLSS Ultra Quality as NGX value 4) was opened the
same evening with no run behind it.

`release/amd-v1.3.1` has not moved since the section above (2554c234). What that section left for a next AMD
pass is still open and still only on that line: `CMAC_LOOP_EXIT` / `CMAC_JOIN_EDGES`, the second translation
with 32-lane forms (`translate_for_host`), the compute retry without early-outs, `CMAC_DEFER_DISCARDS`,
`CMAC_EVEN_PACING`, and the replacement 0aa7934094794dbf.

## 2026-12-10: round 2, MiniXS

Branch `port2/minixs`. Source: MiniXS (Androtim/MiniXS, GPL-3.0-or-later, by Androtim and its contributors), a cmac
fork: `origin/main` 8a58d63 (its v2.1.0 plus #531) and the newer branch `v2.1` c3edca5 (tag `v2.1.2-rc.7`, 29 commits
past `main`). Read: its README, NOTICE (its list of every source it ported), `docs/releases.md`, the 82 commits of its
v2 line (5e66af0 to c3edca5), and its eight branches. Its history has two engines. Up to 2026-12-04 it is "MiniVI v1",
built on VIctory (`crates/victory-*`). On 2026-12-06 (5e66af0) it started again from cmac f782a04, and nearly all of
v2 is ports of cmac pull requests and of other forks; MiniXS's own code is its CLI, its memory presets and governor,
and its RT-off stand-in lighting. Compared by content with this tree (upstream `main` 712074ef and round 1's vodka
ports).

Ported, each behind its own switch. The first three are at MiniXS's behaviour (on; MiniXS has no switch for them):

- **A freed address that is no block of ours is left alone** (`CMAC_XMEM_FREE_GUARD`, on; `0`/`off`: as before).
  MiniXS 60a9e38, by Arthur (its #557). `cmac-hle` `modules/xmem.rs` `XMemFreeDefault`, `header_block`. The title's
  own upscaler frees a marker value through `XMemFree` when its stored compute pipelines are refused; the block header
  read below it was an access violation at an address outside the address space. Now an address above the user range
  or not 16-byte aligned is logged once and not touched. Its test came with it.
- **Save steps tried again on a sharing error** (`CMAC_SAVE_RETRY`, on; `0`/`off`: each step once, as before).
  MiniXS b33d725, by Androtim (its #501, "save retries"). `cmac-hle` `modules/xgamesave.rs`: listing a container,
  reading its manifest, count and blobs, the staging folder, the commit's rename and the delete's rename are retried
  for about 290 ms (10 to 50 ms steps) on `ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION` or `ERROR_LOCK_VIOLATION`,
  which an antivirus or the indexer gives for a moment on a file just written. Any other error is returned at once.
  Its three tests came with it; upstream #5264's blob count stays as it is.
- **mimalloc gives memory back sooner** (`CMAC_MIMALLOC_TUNE`, on; `0`/`off`: mimalloc's defaults). MiniXS 179d80e
  (its #553), from Praisser 03ad2d8. `apps/cmac` `main.rs` `tune_allocator`: before anything else,
  mimalloc's default purge delay goes from 1000 ms to 200 ms and `page_commit_on_demand` from 0 to 1. The option
  numbers (15 and 40) were checked against the `mimalloc.h` of libmimalloc-sys 0.1.49, the version this tree locks
  (the same as MiniXS's); with no `MIMALLOC_*` variable an option is "defaulted" after load, so the call takes effect,
  and a `MIMALLOC_*` variable still wins. MiniXS measured 635 to 950 MB less private commit in play on an 8 GB card.

- **Translations' host code let go after the start** (`CMAC_SHED_DXIL`, **off**; `1`/`on` turns it on; on in MiniXS).
  MiniXS 179d80e (its #553), from Praisser 03ad2d8. `cmac-gpu` `pipeline.rs`, `pipeline/host.rs`,
  `pipeline/make.rs`, `pipeline/created.rs`. A translation's DXIL now lives in a slot beside its bindings
  (`Translated::dxil`) and every reader goes through `Shader::dxil_bytes`. With the switch on, once the start's
  pipelines are made (`make`'s "every queued one is made") the code of every translation that is not a replacement's
  is let go, and a pipeline made later reads its stages' code back from the shader cache and lets it go again. MiniXS
  counted 19,170 programs and 820 MB.
  - Ours beside it: reading code back needs the container, and upstream's `load_shader_bytes_in` reads and hashes the
    whole of `created-shaders.bin` for each one. The file gets an index of where each container lies (made when the
    code is let go, each answer checked against the container's hash, the old scan behind it), as MiniXS's
    `SHADER_AT` does; used only with the switch on.
  - `shader_cache.rs` is not touched, because its text is part of the cache's key: "is there a cache on disk" is
    asked through its hit and miss counts.
  - Why off here: MiniXS keeps its drawn pipelines resident. This tree lets most pipelines go again after the start on
    a PC without 60 GiB of RAM and makes them again at their first draw, so a read back (a container read and a cache
    read, on the thread that makes the pipeline) is the common case in play. Whether that shows as hitches needs a
    run; with the switch off nothing is let go and nothing is read back.

- **A title DLL whose file is missing is named** (no switch: a log line). MiniXS ce56e2f, by Arthur (its #552).
  `apps/cmac` `run.rs` (`absent_title_dlls`, the `show` closure): where an image's unbound imports name a DLL of the
  title's whose file is neither in the title's folder nor Windows' own, the `bound` lines say which file, how many
  imports it leaves unbound, and to restore it from the title's own package. Before, such a copy showed a list of
  missing symbols and stopped at the first one called. Its test came with it, with made-up file names.
- **Tight alignment for placed textures** (`CMAC_TIGHT_ALIGNMENT`, **off**; `1`/`on` turns it on; on in MiniXS).
  MiniXS f3e870a (its #577), from VictoryX-dev/Revive 2b176f0 and 4087b70 (Szabolcs05). `cmac-gpu` `d3d12ma/shim.cpp`
  (`on_tight`, `tight_alignment_supported`, `cmac_d3d12ma_tight`) and `texheap.rs`. Where the runtime and the driver
  have D3D12's tight alignment, a texture that is no target is asked for with the tight-alignment flag and placed in
  the size the device answers, not a multiple of 64 KiB (on this PC's card: 393,216 bytes for a 512x512 BC7 texture
  with its levels, which is about 349,500 bytes of data). Nothing is cut but padding. The flag and the feature are
  named by value in the shim, as MiniXS does: the SDK headers cmac is built with here are older than the Agility
  runtime it runs on, so the allocator's own tight alignment is compiled out. Ours beside it: a texture made smaller
  goes to the pool its size has under `CMAC_TEX_POOLS` (the small-texture pool only at 128 KiB or less; MiniXS puts
  all of them up to 1 MiB there), and the switch is read in Rust. Why off: it changes how every streamed texture is
  placed, on a driver feature MiniXS turned on only on 2026-12-10. A hardware test, ignored by default
  (`tight_alignment_places_textures_in_no_more_than_the_default`), places the same textures with and without it; the
  tests run on the system's D3D12 runtime, which has not got the feature, so there both place alike.
- **Storage workers' priority as a choice** (`CMAC_DSTORAGE_PRIORITY`, `below`; `normal` is MiniXS's). MiniXS b33d725
  (its #501). `cmac-hle` `modules/dstorage.rs` `worker_priority`. The default is unchanged (below normal): vodka took
  MiniXS's normal priority and went back in 0.5.1. For a PC with six cores where the world streams in late.
- **A removal report names the lists in the line** (no switch: a report, read with `CMAC_D3D12_DRED`). MiniXS
  398c650, by Arthur (its #566). `cmac-gpu` `host.rs` (`removal_data_in_line`, `in_flight`). A thread that found the
  device removed outside a submission asked for the device-removed data with no lists, so every list read `None` and
  every command `no marker`; it now passes the lists of the flights still in the line, if the line is free (it is
  never waited for). The commands in flight are bounded by a barrier of either kind, as the host lists record the
  newer one. Its test came with it and fails without the second change.
- **The write journal's pruning keeps what it had no grounds to drop** (no switch: a fix of ours, in the watch that
  runs by default). `cmac-gpu` `watch.rs` (`note_remapped`, `prune_written`'s `horizon`, `prune_journal`). Found while
  the pruning (LarpCity PR #3896) was written again for the striped watch. A full list of remapped ranges (4,096) was
  folded into one range from its lowest page to its highest, which covers pages that were never remapped, so their
  entries went whether or not every copy over them had taken the page; and an entry noted after the list of copies
  was gathered could sit under a copy made since, and went as a page under no copy. A copy that misses an entry
  never sees that write: a buffer or texture left stale. A full list now takes no more (what is left out keeps its
  entries until the copies over them have taken their pages), and entries newer than the asking that stood when the
  copies were gathered stay for that round. Both only ever keep more entries, so no refresh can miss more than
  before; the cost is a journal that is a little larger while the world streams in. Three tests with it.
- **The alias pool placed in the order that takes least heap** (`CMAC_ALIAS_PACK`, on; `0` is largest first alone).
  MiniXS 429399a (its #545). `cmac-gpu` `poolheap.rs` (`pack_one_order`, `pack_alias_heaps`, `alias_pack`). The pool's
  members (render targets and depth buffers the title has share pages, on a card that shares the pool) were placed
  largest first, each at the lowest offset where all it overlaps shares a page with it. Six more orders of the same
  rule are tried (by what a member cannot share with, by how few it shares with, and placing each where the heap's top
  stays lowest and it lies over most bytes it shares) and the one whose heaps take least is kept; largest first stays
  at a tie. MiniXS measured 23 MB less at 1080p and 55 MB less at 4K. Every order places by the same rule, so members
  still overlap only where the title has them share a page; MiniXS's test and two of ours (400 random pools: the
  rule, the alignment, never more than largest first) check it. On because MiniXS has it on, it is the same rule, and
  it changes only where in its heaps a member goes. The debug line of each layout says what it saved.
- **The mouse wheel zooms a rifle's scope** (`CMAC_SCOPE_WHEEL_ZOOM` where set, else `scroll_scope_zoom` in
  `controls.ini`; on, as in MiniXS). MiniXS c3edca5 (its #587), from larpcity/larp PR #3931. `cmac-hle`
  `modules/gameinput/scopezoom.rs` (new, MiniXS's whole with its six tests), `mouse.rs` (`wheel_buttons`, `mnk_pad`),
  `vehicle.rs` (`SCOPED_RIFLES`, `is_scoped_rifle`). Aiming (left trigger held) a sniper or marksman rifle on foot
  (one of six weapon hashes, read through the weapon read that is already here), the wheel presses D-pad Up and Down,
  a pad's zoom for a scope, instead of D-pad Left and Right: one press a notch, held 80 ms with a 50 ms gap, after the
  scope has been up 150 ms, at most three waiting, dropped when the scope goes down or the wheel turns back. Outside a
  scope the wheel is as before (notch a press, the radial panels). No F10 row: the menu's rows are in
  `crates/mudskipper-menu`, which this branch may not touch; a row there would need `look.start.scroll_scope_zoom.*`
  in the nine locales.
- **An Xbox pad's trigger motors** (`CMAC_IMPULSE_TRIGGERS`, on, as in MiniXS; `0` drops them as before). MiniXS
  c3edca5 (its #587), after CaullenOmdahl/Boxon #222. `cmac-hle` `modules/gameinput.rs` (the four levels go to the
  rumble thread together) and `gameinput/sdl.rs` (`SDL_RumbleGamepadTriggers`, looked up as optional so an older
  `SDL3.dll` still loads). The title asks four motor levels and the two trigger levels were dropped; SDL's pads now
  get them. XInput has no trigger motors, PlayStation pads take the levels as before.

What MiniXS has, against this tree:
| MiniXS item | Source it names | Here |
|---|---|---|
| Freed marker address guard (#557) | its own (Arthur) | **Taken** (`CMAC_XMEM_FREE_GUARD`) |
| Save retries (#501) | its own | **Taken** (`CMAC_SAVE_RETRY`) |
| mimalloc purge delay and commit on demand (#553) | Praisser 03ad2d8 | **Taken** (`CMAC_MIMALLOC_TUNE`) |
| 64-way striped write watch, 4 KiB dirty tracking, 2 MiB `cold_skip`, bounded backoff (#482, #501) | Boxon 19db553 | **Taken, off by default** (`CMAC_WATCH_STRIPED=1`), from vodka's version; see below |
| High-performance adapter for the start-up VRAM estimate (#531) | its own (Shashank Mahajan) | Already here. The fix is in MiniXS's own `play.rs` CLI, which this tree does not have; ours reads the card through `cmac-gpu` `hwinfo.rs` `card()` and `adapter.rs`, which ask DXGI for the high-performance adapter first and skip software and remote adapters |
| Sync pipeline wait by default (#502) | its own | Already here. MiniXS turned its own async in-world compile (`CMAC_COMPILE_ASYNC`, from DropItLikeItsHot) off again after objects went missing; this tree never took it and has always waited (`CMAC_PIPELINE_WAIT_MOST_S`, `CMAC_CULL_FIRST`) |
| "General Smart Memory Engine" (#500, #502, #527, #539): stream budget by a formula from the card's memory, category scaling, 4-stage governor that caps textures at 2048, 1024, 512 px and drops mip bands, tighter card-copy share under 9 GiB | its own | Left out: every part lowers textures or budgets by card size, which the user's rule forbids. Its one neutral part, 32 MiB texture heaps on small cards, is here from vodka (`CMAC_TEX_POOLS`) |
| 6-core scheduler (#501): relay and lander threads at normal priority, 250 us frame spin, title priority cap 1, DirectStorage workers at normal priority | its own | Already here in the later form: vodka 0.5.1 (f57e5a4) took these values back as regressions (stutter, crackle), and round 1 ported vodka's result (`CMAC_MMCSS_RELAY`, `CMAC_FRAME_SPIN_US` 1500, `CMAC_TITLE_PRIORITY_MAX`, below-normal DirectStorage workers). MiniXS's normal priority for those workers is now a choice: `CMAC_DSTORAGE_PRIORITY=normal` |
| Async pipeline scaling, `in_world_worker_cap` (#501), `CMAC_PIPELINE_SKIP_MS` (#527, off again in #539), `used-pipelines.txt`, `try_ready` | DropItLikeItsHot, wizardslop 48bbe9f | Left out: they rest on the async in-world compile above, which MiniXS itself turned off for flicker and missing geometry |
| Fence references kept across held waits (#501) | LarpCity #3033 | Already here (`fence.rs` `FenceRef`) |
| Post-warmup DXIL shedding (`CMAC_SHED_DXIL`, #553), about 820 MB of RAM in its run | Praisser 03ad2d8 | **Taken, off by default** (`CMAC_SHED_DXIL=1`); see above |
| Mip texture creation on its own thread (`cmac-mips-textures`, #527) | wizardslop ca05808, from vodka (`Early`, `EarlyTrack`, `Undrained`, vodka efcd2ae) | Left to vodka-submit: it is vodka's early texture creation, which round 1 left to the submit agent (`texevents.rs`, `mips.rs`). MiniXS's `main` branch no longer has it; its v2.1 releases do |
| Fold sends, denormals, DXCache trim, cull first, filled levels, XMA lead and hold, AVX2 safecopy, fence wait, DirectStorage priorities, O(1) XMA cursor, #4434, #5264, #5399, #5414, #5629, #5690, weather fix, FOV rows, the 2026-12-10 hardening ports | wizardslop, DropItLikeItsHot, cmac | Already here, from upstream or from round 1 (the sections above) |
| Staged descriptor slots nulled before retirement (#479) | CNF-KittyGasm 8482ade | Already here (`descriptor/stage.rs` `Kept::drop`, `null_for_retired`) |
| Best-fit texture heap packing (`CMAC_TEXHEAP_FIT`, #545) | CmacCeption 009337a | Already here (`d3d12ma/shim.cpp`, `ALLOCATION_FLAG_STRATEGY_MIN_MEMORY`, with `CMAC_TEX_POOLS`) |
| D3D12 tight alignment for placed textures (`CMAC_TIGHT_ALIGNMENT`, #577) | VictoryX-dev/Revive 2b176f0, 4087b70 | **Taken, off by default** (`CMAC_TIGHT_ALIGNMENT=1`); see above |
| Multi-order alias-pool packer (#545) | its own | **Taken** (`CMAC_ALIAS_PACK`, on); see above |
| Lazy depth twins (#545): a depth texture's UAV twin made at its first UAV view or barrier, not at its making | its own | Left out: 240 lines across `resource.rs` and `barriers.rs`, on paths that run on many threads at once, in files other agents change this round; it saves memory only for depth textures that are made able to be written by shaders and never are. Needs a run to trust |
| A set of the same render targets skipped (#545, with gamingwithhomie/larp #4477) | ExzoTikStyle | Left out: it skips setting the targets on the host list when the views are those set last. Here a title list's targets are set again on each host list it is split into and after a target's host copy is made again, and the skip would have to know of both; a missing target shows only in the title |
| Card heaps of 64 then 32 MiB, RT-aware placement share, kept-mip cap, tight 4K slabs under 9 GiB (#527, #545) | its own | Left out: budgets and shares cut by card size |
| Device-local RT counters (#545) | CmacCeption dc1fbbe | Left to vodka-rt (ray tracing) |
| Empty-mesh guard in the RT `vertex()` shader, DXR `TMin` guards (#485) | tester Sott | The `TMin` guards are in our two replacement shaders already; the one-line `vertices == 0u` guard in `rt.rs` is not, and is left to vodka-rt, whose file it is |
| RT-off stand-in lighting (`ambient.rs`, `CMAC_AMBIENT*`, `CMAC_HW_RT`, empty TLAS fallback) | VIctory line (Belobug, VIctory-xmem #186, ReVIctory 40b5f9c) | Left out: a 16-switch compute lighting path for play with ray tracing off; this tree's `CMAC_RT=off` only makes every ray miss. Too large to check without the title |
| Intel XeSS frame generation (`CMAC_XESS_FG`) | jaxe, larp-amd | Left out: also in vodka, whose port needed a run-time download (never ported) |
| AMD fixes: `CMAC_TILES_AFTER_COPIES`, `CMAC_COPY_ENHANCED_BARRIER`, `CMAC_EMPTY_TLAS_FALLBACK`, RDNA 2 detection, RDNA 4 worker cap and FSR 3.1 default, coherent views | larp-amd, CNF-KittyGasm, arthurvanl | Left to larp-amd; `CMAC_COHERENT_VIEWS` is already here |
| Stale cache pruner (`CMAC_CACHE_PRUNE`, #529) | its own | Left out: it deletes shader and pipeline cache files by age and size, and a pipeline deleted too soon is compiled again in play |
| DirectStorage unpacked disk cache (`CMAC_DSTORAGE_HIT_DIRECT`) | DropItLikeItsHot | Left out: it keeps a ring file of unpacked data of up to 8 GiB on disk, a lot of disk for a gain not measured here |
| F12 full-size screenshots (#499), mini HUD and its corner (#553), doctor tags (#529), launcher and F10 sync (#580), `--res native`, `CMAC_SET_<KEY>` | its own, VIda-LARP | Left out: MiniXS's own CLI and launcher features; this tree has its own launcher, F1 menu and panels |
| Scope zoom on the wheel (#587) | LarpCity PR #3931 | **Taken** (`CMAC_SCOPE_WHEEL_ZOOM` / `scroll_scope_zoom`, on); see above |
| Xbox impulse triggers (#587) | CaullenOmdahl/Boxon #222 | **Taken** (`CMAC_IMPULSE_TRIGGERS`, on); see above |
| AZERTY and QWERTZ by physical key (#587) | iceboerg00/larp-amd 42f2cf5 | Left to larp-amd, whose source it is |
| Rebind a key in the menu by pressing it (#587) | its own | Already here in this tree's F10 Controls (`mouse.rs` rebind capture); MiniXS's version is for its "Modern" profile |
| Six upstream fixes in #587: #5664, #5663, #5681, #5676, #5712, #5710 | cmac | Already here (the upstream sync above) |
| 6 GB streaming fix (#587): stream pool floor 2400 MiB, card target margin 1/32, far textures thinned first under pressure | its own, after LarpCity #5690 | Left out: it thins textures by distance under memory pressure, which the user's rule forbids; upstream #5690 itself is here |
| A title DLL missing from the title's folder is named (#552) | its own (Arthur) | **Taken** (a log line, no switch) |
| The C runtime linked into the executable (#549): without it a PC with no Visual C++ redistributable ends every command with 0xC0000135 | its own (Arthur) | Left for whoever owns the builds: it is a `rustflags` line (`+crt-static`) in a workspace's `.cargo/config.toml`, the launcher's workspace needs the same line or the launcher fails first, and it wants a release build to check. Worth doing, since friends get only the one exe |
| The lists of the flights in the line named in a device-removed report (#566) | its own (Arthur) | **Taken** (a report, no switch) |
| Pad input keeps the display awake (#563) | its own (Arthur) | Covered: `CMAC_KEEP_AWAKE` (vodka f12cd37) keeps the display on for the whole run |
| MFG unlocker wiring (#555), `CMAC_LOAD_DLLS`, `CMAC_HOST_NAME` | | Never ported (user rules) |
| `exp/minixs-x-vodka` (83be6c9): vodka 0.4.15's replacement shaders and DXIL passes | vodka | Left to vodka-translator and vodka-rt |

Its four feature branches are all against the old VIctory-based engine (`crates/victory-gpu`, `apps/victory`), were
never merged, and MiniXS dropped that engine two to four days after they were written:

| Branch | State | Here |
|---|---|---|
| `feat/auto-cold-cache-warmup` (ba6a9d3, 2026-12-02) | One commit in the old CLI. v2 later made `shaders` and `preload` no-ops | Already here in another place: the launcher runs cmac's preload passes before play and runs them again for a new build, driver or pipeline list (`preload` in `apps/mudskipper/src/launcher/cmac.rs`) |
| `feat/pool-sparse-compaction` (e3065e2, 2026-12-02) | One commit against VIctory's `pool.rs`; checked there with two 90 s runs | Not portable: cmac has no such pool (textures come from D3D12 Memory Allocator heaps). Its v2 successor is the best-fit packing above |
| `fix/gpu-card-bump-pool-recycling` (b86ec6b, d31fa43, 2026-12-02) | Two commits against VIctory's `ahead.rs` bump-only card pool | Nothing to fix: cmac has no bump-only card pool (`heaps.rs` recycles card heaps) |
| `perf/xmem-hot-chunk-pinning` (8ca08ab and two fixes, 2026-12-03) | Three commits plus a merge against VIctory's `memory.rs` fault queues, `Quiet` compare skip and `card.check` | Not portable: none of those structures exist in cmac. Its `FastMap` part is in cmac already |

### The striped write watch (`CMAC_WATCH_STRIPED`, off)

Last round left this out as a 3,000-line rewrite of the code that keeps title memory and the card's copies alike.
It is in now, as a second watch beside the first, chosen once at the start.

- **Sources.** Vodka 7bb2154 and a89d025 (skuza), its port of MiniXS e7a8ae4 (#482, with its fix commit) and b33d725
  (#501, the bounded backoff), by Androtim, from CaullenOmdahl/Boxon 19db553. MiniXS's later changes to the file are
  03446a0 (#512, a diagnostics lookup) and 179d80e (#553, upstream #5414).
- **Which version, and why.** Vodka's `watch.rs` is the base. It stands on upstream #1587 (56e8ad00), as this tree's
  does, where MiniXS's stands on the older file. It also fixes an ordering fault MiniXS still has: MiniXS numbers a
  whole asking ahead before its kernel calls (`step_now`), so a page that another thread asked about and copied in
  between can be noted with the older number and its write missed; vodka numbers each kernel call under its stripe
  lock and takes the stripe locks in `wrote`. `cold_skip.rs` is the same file in both. MiniXS's `wait_until` and
  vodka's `bounded_spin` do the same thing.
- **Where it went.**
  - `cmac-gpu` `watch/striped.rs` (new): vodka's file, less what `watch.rs` already has and both can share (the
    spans, the counters, the diagnostics' call table, the helpers that ask Windows about memory), used through
    `super::`.
  - `cmac-gpu` `shadow/cold_skip.rs` (new): vodka's file whole with its tests, at vodka's path.
  - `watch.rs`: `mod striped`, `striped_on()`, and a three-line hand-over at the top of the 18 entry points that
    differ. Nothing else in it changed with this port, so other branches' edits to it still merge. (The pruning fix
    above came after, and is three small places in it.)
  - `shadow.rs`: `Shadow::verified` and `clean_spans`, `plan_stale_spans`, `plan_stale_piece_spans`,
    `update_free_striped`, `copy_stale_planned`, `copy_stale_pieces_planned`, and the hand-over in `update_free` and
    `update_pieces`. The refresh as it was is untouched.
- **What it changes with the switch on.** One journal lock becomes 64, by 64 MiB address stripe; the asking counter
  is an atomic and the asked-ahead ranges have their own lock. The guards' mutex becomes a read-write lock with 64
  stripes of 1 MiB of blocks; view blocks clean under the guards are published in a lock-free bitmap, so a refresh of
  clean view memory takes no lock; a write fault on a block with no alias is opened with the guards' lock released,
  and dirty blocks are made read-only again the same way. A span a refresh left clean is passed over while its
  blocks' epochs have not moved.
- **Its own switches** (read only with the watch on, each at the source's default): `CMAC_DIRTY_4K` (on; `0` off):
  a refresh copies only the 4 KiB pages the kernel reported, where nothing else of the 64 KiB page can have changed
  since the copy took it. `CMAC_COLD_SKIP` (on; `0` off, `alt` alternates every 20 s for an A/B): a refresh passes
  over 2 MiB chunks no write was noted in since it last walked them. `CMAC_LIGHT_REFRESH` (on; `0` off): the
  lock-free bitmap. `CMAC_EPOCH_SHIFT` (16; 16 to 30): the size of an epoch block.
- **Carried over from this tree** (vodka has none of these):
  - The journal's pruning (LarpCity PR #3896), written again for 64 journals and the 4 KiB entries. Two things are
    stricter than in `watch.rs`: an entry noted after the copies were gathered is never dropped (a copy made in
    between is not in the list, and an entry noted after its first refresh would have gone as "under no copy"); and a
    full list of remapped ranges takes no more, where `watch.rs` folds it into one range from its lowest page to its
    highest, which covers pages that were never remapped. Both were then fixed in `watch.rs` too (the pruning item
    above).
  - Upstream #5414's check of what a run to guard holds under Wine (`protect_views`).
  - Upstream #5646's `writes_into` and `asked_any`, so `shadow.rs`'s other callers need no change.
  - The remap hooks (`placed_memory_remapped`, `texevents::remapped`) and the call count (`record_stats::watch`).
  - `read_only_why` answers 0 to 3 as here; vodka's fourth answer is for its own `safecopy`.
  - The table of region epochs starts at zero and is read as one more: the same answers, without 8 MiB of ones in
    the executable.
- **Why it should be right here.** Only `shadow.rs` reads the journal (through `writes_into`, `asked_any` and,
  with the switch on, the striped watch's own calls); `copied`
  only ever grows (no path sets a page back to "never taken"), which is what the chunk marks and the clean spans
  rest on. Every write still reaches the journal before a refresh can call the page clean: the kernel's answers
  under the stripe lock that also orders them, the guards' through a pending note that other refreshes of the same
  pages wait for, ours through `wrote`. Vodka's and MiniXS's tests pass here (write faults on mapped views from
  eight threads at once, the off-lock arming races, pending notes, the journals across a stripe boundary, the
  plans, 20,000 random refreshes with and without the chunk skip), and five of ours (pruning, remapped ranges,
  `writes_into`/`asked_any`, the epochs, and the kernel's write watch on real memory).
- **Why it is off.** Vodka and MiniXS have it always on. Here it was fitted to four later upstream changes and to
  this tree's pruning, and what it replaces sits under every buffer and texture the title writes. A write it missed
  would show as a stale buffer or texture, in the title only. It needs a run before it is the default.
- **Boundary with vodka-host.** This branch has all of it: the watch, `shadow/cold_skip.rs` and the three refresh
  functions in `shadow.rs` that use the marks (`update_free_striped`, `copy_stale_planned`,
  `copy_stale_pieces_planned`). If vodka-host also ported `cold_skip` for the CPU upload path, its
  `shadow/cold_skip.rs` should be the same file (this one adds `Written::pages_mut`), and its changes to
  `update_free` and `copy_stale` are the ones to drop in favour of the hand-over here, since the marks exist only in
  the striped journals.

## 2026-12-10: round 2, shader translator (vodka)

Source: vodka (skuza-oss/vodka, GPL-3.0-or-later), tag `v0.5.2` (9ce1d88; the clone's `HEAD` is the older v0.5.1).
Each pass goes in as its own commit once `cmac-shader`'s full tests pass with it. What is not in yet stands below as
a plan, in the order to do it in, and moves up to "Ported" as it lands.

### Merged onto upstream #5460 (2026-12-11)

This section's branch was made on the old base (`d173168`). On 2026-12-11 it was merged onto the translator branch,
which already had upstream LarpCity's newer translator (larpcity/larp #5460, GPL-3.0-or-later: in `opt.rs` the eight
rounds, `factor_select_i1` (in `FOLD`) and `coalesce_raw_loads` (in `LOADS`); in `lower.rs` the mesh count plan
"M1", `find_mesh_alloc` and `emit_mesh_alloc`; and the raw views' shifts packed into `t252`). Upstream's code is the
base; each pass of ours was compared with what #5460 does:

- **Dropped as a duplicate: `meshexact` (`CMAC_MESH_EXACT`).** Upstream's M1 tells the host a mesh program's own
  counts, clamped to the maxima, from the same console request (`s_sendmsg` 9, `m0 = vertices | primitives << 12`),
  and does more: constant or packed `m0`, a count made from several scalars, counts not proven the same in the
  whole group passed through LDS from thread 0, an empty group returned early, the same guards on exports and
  indices, and a cull of primitives past the count. Gone with it: `emit/meshexact.rs`, `emit/meshcounts.rs`, their
  hooks in `lower.rs`, `shader.rs` (the count report's buffer), `bitcode.rs` (`block_count`), `emit/mod.rs` and
  `lib.rs`, and the switch from `SWITCHES` (so the cache's key no longer has it). Upstream's M1 has no switch: it
  is always on. The test `a_mesh_program_with_a_count_request_tells_its_own_counts` now checks that upstream's
  plan takes the program the port's test was written for: its two clamps come right before `setMeshOutputCounts`,
  the module is the same on a second run, a program without a request tells the maxima, and both pass the
  validator.
- **Kept beside upstream's: `WIDE`.** Upstream's `coalesce_raw_loads` (`LOADS`) joins only one-dword loads, read by
  their first lane, through the host's own tables (`t252`, `t253`, `t255`) or the memory and heap views within one
  16-byte granule, at most 24 bytes apart, and refuses any other raw SRV, because a joined load that crosses the
  end of a view may read 0 for all of it on some drivers. Vodka's `WIDE` joins loads of one, two or three dwords
  through any raw SRV into one of up to four (see "Raw loads" below for the same risk, which vodka ships with). The two had the same name: vodka's
  is now `coalesce_wide_raw_loads`, still bit **4096**, and runs after upstream's in a round (the rounds' passes
  that follow the walk). Upstream's test `p3c2_wider_mask_narrowing_cse_and_post_clamp_s3c_coalescing` runs
  `optimise(ALL)` and expects loads that `WIDE` joins (title SRV loads more than 24 bytes apart or out of order)
  to stay apart; see the test's comment for how it was adapted.
- **Kept: `SELECTS`.** One of its four rules, `select(c1, or(c2, x), x)` to `or(c1 & c2, x)`, is upstream's
  `factor_select_i1`'s second form; upstream's runs first in a round and only where the inner `or` is read once,
  in the same block, after `c1`, so vodka's still finds the rest. The other three rules and
  `narrow_guarded_selects` have no counterpart upstream.
- **Kept: `RAW_READS`, `NARROW`, `GUARDS`, `BARRIERS`, `PLACE`, `f16native`, `host_max_wave`.** Nothing in #5460
  does the same. Upstream's wider-mask reuse of raw loads in `merge` is common-subexpression work and does not join
  or narrow loads.
- **Bits.** Upstream's bits (`DEAD` 1, `FOLD` 2, `REUSE` 4, `FACTS` 8, `LOADS` 16, `FIRST` 32, `FIXED` 64) are as
  they were; none of ours is the same, so no bit was moved. `MODULE` and `ALL` keep every bit of both.
- **Rounds.** `optimise` has upstream's eight rounds (vodka's four), `factor_select_i1` before the walk and
  upstream's `coalesce_raw_loads` after it, then vodka's `SELECTS` and the round passes; the effects are made
  again at the top of a round where a pass of ours has added a function.
- **Packed shifts.** Upstream now reads a raw view's shift from `t252` bits 28..29 as `(entry >> 26) & 12` in
  place of a `t253` load. The shared helpers' bound of 12 on a `t253` dword still holds where `t253` is read,
  and the packed form is bounded by its own mask, so the address splits of `WIDE` stay exact. `PLACE` may find
  fewer `t253` reads to move: that only leaves work undone.

- **Tests adapted to the newer base** (each with a dated comment): vodka's `a_branch_on_a_constant_goes_one_way`
  (upstream's `simplify_cfg` now threads an empty block with one way in past itself, so the join's value comes
  from the entry), vodka's `raw_load_mask_narrows_trailing_lanes_and_keeps_leading_ones` (upstream's walk folds the
  2 GiB clamp of a literal address to the literal), upstream's `p3c2_...` (above) and the dominator-tree test
  (upstream's rounds with `ROUNDS`).
- **Set A, merged after (2026-12-11).** `merge` has both upstream's reuse of a raw load by a wider one
  (`known_raw` over the dominator tree for reads that cannot change, `read_raw` in the block) and vodka's
  `DOM_LOADS` and heap-index kinds; the walk's undo marks hold all of them and vodka's or-pairs. Vodka's `class`
  takes reads of the host's tables as values without an effect, so upstream's wider-mask reuse was made to look
  at those reads too (else upstream's `p3c2` test loses a reuse); `fixed_read` has vodka's stricter binding test,
  which already counts the memory table upstream added; `learn` keeps upstream's depth of 32 (the or-pairs keep
  vodka's 8). Tests of set A adapted, with dated comments: the integer-bound test runs without `FOLD` (upstream's
  `simplify` now drops that clamp too), the late-reuse test expects upstream's wider-mask reuse to take the first
  of two reads before `RAW_READS` can join them (one read more than vodka leaves in that case), and the or-pairs
  test takes upstream's `flag & (p | q)` for the join's select.
- **Set B, merged after (2026-12-11).** It merged without a conflict, but `SCAN` no longer found its loop: the
  loop leaves through an empty block on each side into the join, and upstream's `simplify_cfg` (step 4) threads
  such blocks away in the rounds before `SCAN` runs, so a real program would never have matched either. The
  matcher now takes each way out with or without its empty block; vodka's tests, including the one that runs the
  old and the new loop on random lists, pass with all bits on.

The SET 1 / SET A / SET B regions of `opt.rs`, their stubs, bits and calls are as they were.

Ported:

- **Rectangle lists as a four-vertex strip** (vodka 513dffb, Antigravity, its sprint 3 "S4"): `emit/rect.rs` is
  vodka's file (this tree's was still the common ancestor's), with its two tests. A rectangle's geometry stage emits
  one strip of four vertices in place of two cut triangles of six; flat values are the first input's on all four;
  a pixel shader that reads barycentrics or per-vertex inputs keeps the two triangles. Switch:
  **`CMAC_RECT_STRIP`**, on unless `0` (ours; vodka has none and always does). The stage is made with its pipeline
  and is no kept translation, so the switch is not in `cmac_shader::SWITCHES` and no shader cache is rebuilt; a
  pipeline the host kept keeps the stage it was made with. To look at in the game: anything drawn as rectangles
  (menus, the map, full-screen effects, tiled lighting) for a missing half or a wrong flat colour.
- **Sampler waterfall collapse** (vodka 15818ed, Antigravity, sprint 3 "S1"): `resource.rs` `track` and
  `Tracer::sampler_waterfall_is_dead`, merged without a conflict, with vodka's test
  (`resolved_sampler_waterfall_collapses_only_when_its_words_are_local`, which now also checks the switch off). A
  sampler the code keeps per lane is resolved once, yet the console compiler's waterfall around its sample still
  compares the sampler's four dwords lane by lane. Where those words and masks are used by nothing outside that
  loop, and the loop holds nothing but the sample, fixed table loads, the first-lane reads, the compares and the
  mask arithmetic, the loop is proven like any other waterfall and the sample runs once. Switch: bit **65536** of
  `CMAC_SHADER_OPT` (`emit::SAMPLER_WATERFALL`, ours; vodka has none), on by default as the port is vodka's code
  unchanged. The shader cache is rebuilt once (the switch's value and `resource.rs` are in its key). To look at:
  texture sampling in compute passes (reflections, volumetrics, water) for wrong or missing textures.
- **#4038 parallel shader indexing** (vodka 6d08b4d, after larpcity/larp #4038): `cmac-gpu`
  `pipeline/created.rs`. Vodka hashed its old `parse_shaders`' containers on up to 8 threads after reading the whole
  store into memory. Here `hash_containers` is vodka's scheme (a thread for every 64 containers, chunks of 16 to
  256 taken by whichever thread is free, one thread for a small store) and both readers use it: the listed thread's
  `ListedShaders::new`, whose bytes are in memory already, and the saves' `shader_index`, which still streams the
  file and now gathers whole records up to 16 MiB (`INDEX_BATCH_BYTES`), hashes them together and uses the buffer
  again, so its memory stays bounded however large the store. A record longer than the bound, and every record with
  one thread, is hashed in place in the read buffer as before. Switch: **`CMAC_SHADER_INDEX_THREADS`** (ours):
  unset, the logical processors up to 8 as vodka; a number, that many; `1`, the scan as it was. Three tests: the
  hashes match one thread's in order, the batched index equals the streamed one for several bounds and torn ends,
  the switch's values. No translation changes: nothing to look at in the game but a slightly shorter start.
- **The optimiser's tests against an interpreter** (vodka efcd2ae, its `pr3145_tests`): `opt.rs` now ends with
  that module: vodka's tests of the passes this tree had, and an interpreter that runs 400 random structured
  programs on six inputs before and after every set of passes and compares what they store. They passed on this
  tree's optimiser unchanged. Each pass below added its own tests there and its bit to the interpreter test.
- **`dedup_barriers`** (vodka efcd2ae, #3145): of two group barriers in a block with no memory read or write
  between them, the one whose flags the other covers is left out. Exact: every thread that passes one passes the
  other and nothing touches memory between them. Bit **131072** (`opt::BARRIERS`, ours; vodka runs it with bit 1),
  on by default, vodka's code unchanged, its test plus the bit off.
- (Left out on 2026-12-11, when this branch met upstream #5460: upstream's mesh count plan does the same, always
  on; see "Merged onto upstream #5460" above. The bullet below is what the port was.)
  **`meshexact`: exact mesh output counts** (vodka b766927, which took it from GIMZZY v3.0.0): new
  `emit/meshexact.rs` (the switch, the count plan, the tallies) and `emit/meshcounts.rs` (the lowering's side, a
  child module of `lower.rs`), both vodka's files, with its hooks in `lower.rs` (`mesh_prologue`, whose culls are
  now `mesh_pre_cull`, `export`, `emit_indices`, the block loop, `Lowered`), `shader.rs`, `bitcode.rs`
  (`block_count`), `emit/mod.rs` and `lib.rs`. The mesh lowering here was still the common ancestor's, whose own
  comment asked for this ("pass the program's own counts if that shows in frame time"). A mesh program tells the
  host the declared maxima and culls every unused primitive one by one. With the port, a program whose console code
  asks for its outputs in the usual way (one `s_sendmsg` 9 from a branch only thread 0 takes, with
  `m0 = vertices | primitives << 12` made of two scalars set before that branch) makes `setMeshOutputCounts` with
  those two scalars, clamped to the maxima, at the exit of the block before the branch, which every lane runs once
  and no loop holds; a lane at or past a count writes nothing, and a primitive naming a vertex past the vertex
  count is culled. Any other mesh program keeps the maxima, counted by reason (`emit::mesh_exact_summary`).
  Switch: **`CMAC_MESH_EXACT`**, in `SWITCHES` (the cache's key): unset, `1` or `on` is live, as vodka's default;
  `0` or `off` keeps the maxima. Vodka's `report` and `verify` modes add to a buffer the host must show; neither
  vodka nor this tree has that half (GIMZZY's `meshreport`), so here they are read as off and named as not known,
  and their lowering stays in the file. Tests: vodka's switch test, and ours
  (`a_mesh_program_with_a_count_request_tells_its_own_counts`): a synthetic program with the request has a plan in
  the right block, its live module differs from the maxima one, both pass `dxil.dll`'s validation, and a program
  without a request is the same module either way. **This is the first thing to look at in the game**: the world's
  materials are mesh pipelines. Look for missing or torn geometry (buildings, roads, vehicles, plants, people) and
  compare with `CMAC_MESH_EXACT=0`. What vouches for it besides the tests: the counts are the scalars the console
  itself allocates its outputs by, and vodka has shipped it live since its 0.3.0 on NVIDIA cards. It has not run
  on an AMD card anywhere.
- **`GUARDS`: guarded select elimination** (vodka c89b114, Antigravity, sprint 8, the pass its notes credit with
  13,959 instructions, 5.36 % of its corpus): `Demand`, `propagates_demand`, `remove_guarded_selects` and the
  helper `rewrite_values`, vodka's code unchanged, in `opt.rs`. The lowering guards every register write with the
  lane's condition (`select(c, new, old)`) and then reads that register behind the same condition again. A select
  whose result is read only where its own condition holds (or only where it fails), straight or through
  arithmetic of the lane's own values, is replaced by the arm it gives there. Exact for what is read: the lanes
  where the value differs are those nothing reads it in. Reads through memory, handles, wave and quad operations,
  joins and branch conditions count as reading it always. It runs after the rounds with the dead code gone, and
  one more walk looks at what it changed, as in vodka. Bit **2048** of `CMAC_SHADER_OPT` (`opt::GUARDS`, vodka's
  number), on by default. Tests: vodka's three, and the interpreter test with the bit in three of its sets.
- **`SELECTS`: select trees** (vodka efcd2ae, #3145): `simplify_select_trees` and `narrow_guarded_selects`,
  vodka's code unchanged. `select(c1, select(c2, a, b), b)` becomes `select(c1 & c2, a, b)`, and its mirror with
  `or`; a select, `and` or `or` that both arms of a select share is taken out of it; and in the arm a select takes
  where its condition holds (or fails), through values read once that only compute, another select on the same
  condition gives its arm for that case. All of it is plain algebra on selects, the same value for every input.
  They follow the walk in every round, as in vodka. Bit **262144** (`opt::SELECTS`, ours; vodka runs them with bit
  2), on by default. Tests: vodka's (seven nested selects come down to two) and the interpreter test with the bit
  in two more sets.
- **The optimiser laid out for three people** (388fbc9, 6004a32): every pass still to port had its
  `CMAC_SHADER_OPT` bit reserved, its call put into `optimise` (`round_passes`, `after_rounds`) in vodka's order
  and a stub in its set's part of `opt.rs`; vodka's small readers that several passes share went into one block,
  unchanged; the dominator tree keeps vodka's `idom` and `depth`; `Module` has vodka's `fast_fp`,
  `strict_outputs`, `allow_fmad_contract` and `whole_quad`; `host_max_wave` is vodka's. The bits 256 and 512
  (vodka's fast multiply and fast maths, not exact) are off unless named. The rest of the port was split three
  ways (set 1 here; sets A and B on their own branches, each with its own section below).
- **Raw loads: `WIDE`, `RAW_READS`, `NARROW`** (vodka 513dffb, 175d868, 2a524c5, efcd2ae; `narrow_raw_loads` as
  968eb93 leaves it, PR #142 by nuntax), vodka's code: `coalesce_raw_loads` with `raw_load_terms_offset` and
  `raw_addr_base_offset`; `coalesce_raw_reads` with `widen_raw_reads`, `raw_read`, `raw_read_args`,
  `split_byte_address` and `struct RawRead`; `narrow_raw_loads`. `WIDE` (bit **4096**, vodka's number) joins the
  raw SRV loads of a block, between two writes, through one handle, at addresses that are the same terms plus
  literal offsets no more than a dword apart, into one load of up to four dwords at the first one's place; the
  extracts of the others read their lanes of it. `RAW_READS` (bit **1<<24**) does the same for adjacent masked
  reads. `NARROW` (bit **1<<25**) cuts a wide raw load down to the components up to the last one read, never
  moving its start (the RTX 50 white-cutscene fault of PR #142 came from moving it). Why they hold: the joined load
  reads the same bytes (the views are contiguous and read-only: SRVs, and no write stands between); an address
  is split only where its sum provably cannot wrap; a clamp of the address below 2 GiB is taken off and put back
  on the joined address. One difference remains in principle: a separate load of a dword past the end of a view
  gives 0 while the dword before it gives its value; in a joined load a driver that checks bounds for the whole
  load rather than per dword could give 0 for both. Vodka ships these on with that; so does this port. All on by
  default, as vodka. Tests: vodka's eight
  (joining two, three and four dwords; offsets that may overlap are not joined; across a linear edge until a
  barrier; stores, atomics, barriers and status reads stop a run; wrapping or saturating adds are not taken as
  affine; tagged heap entries and view shifts; scalar raw SRV loads unless a write stands between; trailing
  lanes narrowed, leading ones kept), the last with its address check adapted (this tree's lowering keeps raw
  load addresses below 2 GiB with a `UMin`), and the interpreter test over the bits. Two upstream tests were
  adapted: the dominator-tree test compares the rounds as they were, and the idempotence test leaves `NARROW` out
  (a narrowed load leaves room for one more join on a second run; with it a second run never adds instructions).
  To look at in the game: anything reading constants and structured data in compute passes (lighting, culling,
  particles); a wrong value shows as flicker, missing objects or black or white surfaces, and on RTX 50 cards
  white cutscenes (the PR #142 case). To compare, `CMAC_SHADER_OPT=0x7CFF2CFF` is the default without these three
  bits (the default is `0x7FFF3CFF` once every bit is in).
- **Descriptor expressions: `PLACE`, `FOUR_LANE`** (vodka 513dffb, sprint 3 "S3"; the four-lane reads of 6d08b4d,
  OceanDrive), vodka's `place_descriptors`, `descriptor_op` and `key_of` (here `descriptor_key`, with its key type
  `DescriptorKey`, as this tree has no `Key`). `PLACE` (bit **1<<20**; vodka runs it with `FIXED`) numbers, over the
  whole program, the expressions that are the same for the draw: arithmetic on constants and user-data rows, reads
  of the host tables, heap handles of a uniform index. Those read or made in more than one block, or inside a loop,
  are made once in the block that dominates every place they were, outside the outermost loop; the copies go.
  `FOUR_LANE` (bit **1<<23**) lets a table read of two, three or four dwords move as well (without it: one dword,
  as 513dffb). Why it holds here: only constants and values already proved the same take part, so a loop's phi, a
  lane read or a buffer the program reads stops it; a moved read gives the value it gave at its own place, as
  nothing in the program writes these tables. Moving a read to where it was not made before is safe because of
  bounds this tree's host gives: `t<SLOT_TABLES>` is a view of the list chunk in a one-view table (`cmac-gpu`
  `draw.rs`), which has bounds, and a slot read at a literal offset is filled for the draw; the stride and shift
  tables are root views without bounds of `SLOT_STRIDES_COUNT` dwords each (`descriptor/host.rs`), and a read of
  them moves only where its address is proved inside that (the lowering clamps the heap index with a `UMin`). A
  four-dword read is one the program made itself or `WIDE` joined from reads it made, so its slots are named by
  the program too. Both on by default, as vodka. Tests: vodka's two (a loop with table reads and heap handles on
  both sides of a branch: one of each before the loop, what varies stays; the same slot read on both sides of a
  branch: one read left), and one of ours for the four-lane reads (two, three and four dwords move only with the
  bit; a mask that is not a run from the first dword never). To look at in the game: anything that picks textures
  or buffers through descriptor tables (most of the frame); a wrong slot shows as wrong textures, black objects
  or a device removal. To compare, `CMAC_SHADER_OPT=0x7F6F3CFF` is the default without these two bits.
- **Loop-invariant code and sibling heap handles: `HOIST`** (vodka 513dffb, Antigravity, sprint 3 "S3", as
  at v0.5.2; upstream's newer translator, #5460, has neither): vodka's `hoist_loop_invariant`,
  `is_hoistable_pure`, `operands_outside_loop` and `hoist_heap_handles`. Bit **1<<21** (`opt::HOIST`, ours;
  vodka runs them with `REUSE`), on by default, in every round as in vodka. The first moves what a loop computes
  the same way on every pass (handles, annotations, arithmetic of values made before the loop) into the block
  that dominates the loop and branches only to its header; the second makes a uniform heap handle (and the
  arithmetic of its index, and its annotation) that two sides of a branch each make once in their common
  dominator. Why they hold: an instruction moves only if every operand is made outside the loop (or dominates the
  common block), so it gives the same value there; it reads nothing a store can change and asks nothing of the
  other lanes; the preheader runs exactly when the loop is entered. Adapted in three places, each stricter than
  vodka: (1) this tree's `class` does not take a host table's read as pure (vodka's does; set A owns `class`),
  so `is_hoistable_pure` asks `is_host_table_read` itself and the answer is vodka's; (2) a read that is pure
  only because the program writes nothing there (a constant buffer's row, a size query, a constant table's
  element) moves only from the loop's header, as vodka already moves the host tables' reads: from a block the
  loop runs on some paths only it would read where the program never did, perhaps at a row the path kept in
  range (a root view has no bounds); (3) `hoist_heap_handles` moves an integer division or remainder of an
  index only by a literal that cannot fault (not 0, and for a signed one not -1). Vodka's `Key` is this tree's
  `DescriptorKey`. What the argument rests on: a uniform heap handle's index is a value of the wave's scalars
  (the lowering marks any other one non-uniform), so it is the same for every lane where it is moved to.
  Tests: vodka's two (a loop with a table handle, a host table read and heap handles: the invariant ones go
  before the loop, the read at the counter and the non-uniform handle stay; the same handle chain on both sides
  of a branch made once before it), each also with the bit off; ours for the adaptations (a row read on one
  side of a loop's branch and a division there stay, the header's read and plain sums go; an index divided by
  16 moves with its handle, by a value or signed by -1 it stays); the interpreter test with the bit, and a
  count that random programs do hold loop-invariant code that moves (more than 10 of 400) and store the same.
  To look at in the game: anything; a wrong move shows as wrong textures or values in loops (lighting, culling,
  particles). To compare, `CMAC_SHADER_OPT=0x7FDF3CFF` is the default without this bit.
- **Small diamonds as selects: `DIAMONDS`** (vodka 6d08b4d, which took it from OceanDrive 73a5cfdb78; upstream's
  newer translator, #5460, has no such pass: its `simplify_cfg` folds only diamonds whose arms are dead): vodka's
  `fold_simple_diamonds`, unchanged but that it says whether it folded, then this tree's `simplify_cfg` in place
  of vodka's `merge_linear_blocks` (the same join of a block with its only successor). Bit **1<<22**
  (`opt::DIAMONDS`, ours), on by default, once after the rounds with `DEAD` (vodka: with `FIXED`, `FOLD` and
  `DEAD`, after `place_descriptors`). A branch whose two arms are one block each, with no other way in and no join
  of their own, that run into the same block, hold only arithmetic, casts, compares, selects and extracts (no
  division) and four instructions between them at most, becomes straight code: both arms run and each join takes
  a select on the branch's condition. Only where the condition is a sign test (`x < 0`, what the heap's view
  shift leaves once `PLACE` has moved its reads) or an arm takes apart a value made before it. Why it holds:
  nothing in the arms can fault, read or write, a value of an arm is read only by the join, and every lane
  selects on its own condition. Vodka has no test of it; ours: a sign-test diamond becomes one select (and a join
  of the same value from both arms none) and stores the same for inputs at the range's edges; a diamond on any
  condition taking a value apart folds; one whose join is a loop's latch folds and the loop stores the same, and
  `optimise` leaves it with the bit off; what stays (a division, a call, a store, five instructions, a second
  way into an arm, an unsigned compare or a compare with 1 and no extract); 200 random arms of every operation the
  pass moves store the same folded, over the interpreter; the interpreter test of set 1 with the bit. To look at
  in the game: anything drawn through the heap's views; a wrong fold shows as wrong values where a shader picks
  between two (a texture or a colour from the wrong side). To compare, `CMAC_SHADER_OPT=0x7FBF3CFF` is the
  default without this bit.
- **The wave-wide retry as vodka has it: `CMAC_WIDEN_SEEDED`** (vodka b766927, `emit/mod.rs`, which runs it without
  a switch; the switch is ours). Upstream's newer translator (#5460) seeds the retry from the branches the first
  attempt names, as this tree did already (upstream #1769), but has none of the rest. With the switch on (the
  default, as vodka; `0` or `off` gives this tree's retry as it was): (1) `widen_seeded`: where the first per-lane
  attempt names no branch to widen, its error stands and nothing is lowered again; else the rounds start with those
  branches wide and keep the attempt's IO (`io::raise` of the program is the same whichever branch is wide);
  (2) `BARRIER_IN_WIDE`: a program whose console waves are the host's is widened in a group of several waves only
  while no group barrier (`s_barrier`) stands in a widened branch's region (`barrier_in_wide`, by
  `lower::branch_regions`), as a wave that skips the branch would leave the others waiting at the barrier: a
  hang; such a program goes on to its other forms, and the SCC case is refused rather than translated into a
  barrier only some waves reach; (3) where the retry fails for another reason than the mask while the program has
  edges to thread, each lane's own descriptors (split joins) wait until the threaded form has been tried; (4) the
  threaded form, stopped by a lane mask in a compute program, is retried wave-wide before split joins. Part of the
  shader cache's key (`SWITCHES`). Tests: vodka's `widen_tests.rs` (five: the SCC program, one wave with and
  without a barrier, several waves without one, a barrier after the join, a barrier in the region refused in 64
  threads of wave32 and 128 of either), with the host's wave set rather than taken from the thread; ours: the
  named skip widened in one pass on and off, the barrier case widened with the switch off and refused with it on,
  and the switch's values. `buffer_tests.rs`'s widening tests pass unchanged. To look at in the game: compute
  passes with group barriers (culling, light lists, tiled lighting) translating where they did not, or a program
  now refused (its pass missing) where it translated before; a hang that went away. `CMAC_WIDEN_SEEDED=0` to
  compare.
- **The classifiers' tile flags: `CMAC_CLASSIFIER_UINT`** (vodka's `by_hash.rs` as at v0.5.2; upstream's newer
  translator, #5460, types them always, without a switch). The shadow and raster classifiers read packed tile
  flags (user data 4, dword 480), typed `R32_UINT` by the rule upstream merged. Vodka types them only when the
  switch is set, because with them typed the tiled shadows broke on an RTX 5060 (the scene lost most of its
  shadows). **Default here: on** (typed unless `0` or `off`), which is not vodka's: upstream's typing is in this
  tree and on, and a default is not turned off without the user's word. `CMAC_CLASSIFIER_UINT=0` is vodka's form;
  note that vodka turns it on for any value set, this tree off for `0`/`off` only. Part of the shader cache's key
  (`SWITCHES`; the three programs' own digests change with it too). Test: the switch's values, the three programs
  typed on and untyped off, no other program changed. To look at in the game: the tiled shadows (sun shadows over
  the scene) on NVIDIA. If they go missing or break, try `CMAC_CLASSIFIER_UINT=0`; if that mends them, the
  default should follow vodka.
- **Not ported this round** (the helpers' sets ran out before anything was committed; the coordinator dropped
  them): set A (`INT_RANGE` 128, `DOM_LOADS` 8192, `PEEPHOLES` 1<<19, the walk's part of `IDIOMS` 1024) and set B
  (`WAVE_UNIFORM` 1<<26, `SCAN` 1<<27, the after-rounds part of `IDIOMS`, `MINMAX` 1<<28, `UNIFORM_FIRST` 1<<29,
  `NATIVE_OPS` 1<<30, `FAST_MUL_LEGACY` 256, `FAST_FP` 512). Their bits are reserved and do nothing; their
  stubs say "STUB". (Set 1's last items followed in a second pass the same day: see the entries above and below.)
- **Set 1 joined up** (2026-12-10, second pass): every set-1 item is in (`WIDE`, `RAW_READS`, `NARROW`, `PLACE`,
  `FOUR_LANE`, `HOIST`, `DIAMONDS`, `CMAC_WIDEN_SEEDED`, `CMAC_CLASSIFIER_UINT`). Before each, upstream's newer
  translator (#5460, the tree it is being merged onto) was read for the same work: it has none of these passes or
  switches (its `simplify_cfg` folds dead diamonds only; its retry is seeded as this tree's was), so nothing was
  left out for being upstream's already. The dominator tree's `idom` and `depth` lost their `allow(dead_code)` (set
  1's passes read them), as did set 1's test imports; `CMAC_SHADER_OPT`'s description in `emit/mod.rs` names the
  two new bits. Still to do when sets A and B are merged (not set 1's to do alone): drop the shared helper block's
  `allow(dead_code)` in `opt.rs`, keep one copy of `low_zero_bits`/`nonwrapping_max_sum` (set 1's are
  `set1_low_zero_bits`/`set1_nonwrapping_max_sum`), drop the `allow(dead_code)` of `Module`'s `fast_fp`,
  `strict_outputs`, `allow_fmad_contract` and `whole_quad` in `bitcode.rs` (set B's file), and port
  `tests/scalar_scc.rs` with vodka's `sign_set` in `lower.rs` (set B's file).
- **`interphigh`** (vodka b766927, after GIMZZY): nothing to port. This tree's `v_interp_p2_f16` already writes
  the half `op_sel[3]` names and applies the output modifier and the clamp before the one rounding (upstream's
  form, always on, with its tests `interp_p2_f16_op_sel_writes_the_high_half_and_keeps_the_low` and
  `interp_p2_f16_clamp_and_omod_apply_before_the_rounding`). Vodka's `CMAC_INTERP_HIGH_HALF` switch and its
  tally are left out: they would only add a way to turn a fix off.
- **`f16native`: the short 16-bit float narrowing** (vodka b766927, which took it from GIMZZY v3.0.0): new
  `emit/f16native.rs` (the switch, the tallies, CPU models of both sequences and their tests) and, in `lower.rs`,
  `f16_bits` split into `f16_emulated` (the 43 operations as they were, byte for byte) and `f16_short` (19 to 24
  operations), with `kind` and `exact` passed at the ten call sites as vodka has them, and
  `emit/mod.rs` (`begin`/`attempt`/`settle`), `bitcode.rs` (`inst_count`), `lib.rs`. Every 16-bit float result of
  the console code is computed as an f32 and rounded to 16 bits on its bits. The emulation spends most of its
  operations on results below the smallest normal half (a variable shift, a sticky bit, a tie test). The short
  form takes `|x| * 2^24` exactly (24 added to the exponent field), rounds it to an integer with the host's
  `Round_ne` or `Round_z`, which D3D fixes exactly, and converts that integer; the normal halves, infinities and
  NaNs go as before. Results that are always a half already (`EXACT_KINDS`: max, min, median, the roundings to an
  integer, without an output modifier) skip the rounding. Vodka's one-operation `legacyF32ToF16` path under its
  `FAST_FP` is not ported. Switch: **`CMAC_F16_NATIVE`**, in `SWITCHES`: unset, `1` or `on` is the short form,
  as vodka's default; `0` or `off` the emulation; `report` counts only (`emit::f16_native_summary`). Tests:
  vodka's five (every half round-trips in every form; sampled f32s give the same bits as the emulation and as IEEE
  rounding; NaNs and infinities; each producing operation), its ignored `f16_every_f32` over all 2^32 inputs in
  both rounding modes, run once here in release, and upstream's interpolation test made to hold in both forms. The
  typed buffer tests that run on this PC's card (`d16` data) pass with the short form live. To look at: banding
  or speckles in dark gradients, skies, fog and post effects (16-bit maths is everywhere in the pixel programs);
  compare with `CMAC_F16_NATIVE=0`.
- **Switch bits**: `CMAC_SHADER_OPT` bits that are no pass over the module start at `1 << 16`
  (`emit::BEFORE_MODULE`), so vodka's own numbers (128 to 8192) keep their meaning. Tests set the switch for their
  thread with `emit::with_shader_opt`.

How to merge (found this round):

- The common ancestor is vodka ce75e9b ("base: upstream cnf src_3"), the same as upstream's first import 85b5b41a in
  every `cmac-shader` file but `by_hash/code.rs`. Take base and vodka's files with `git archive -o`, turn CRLF into
  LF (the clones check out with autocrlf), then `git merge-file --diff3 ours base theirs` file by file.
- Conflicts of that trial merge: `opt.rs` 40, `lower.rs` 31, `emit/mod.rs` 18, `structure.rs` 12, `ir.rs` 7,
  `by_hash.rs` 6, `lib.rs` 5, `bitcode.rs` 4, `shader.rs` 3, `alike.rs` 2, `whole.rs` 2, `gfx10/mod.rs` 2 and one
  each in `sites.rs`, `code.rs`, `idle_lds_reads.rs`, `stripped_gone.rs`. `container.rs` and `halves.rs` are already
  vodka's byte for byte; `rayquery.rs` and `gfx10/fields.rs` merge to this tree's file.
- Most conflicts are both sides porting the same community or upstream change, and this tree has the later, reviewed
  form: **keep ours** there. Checked: `structure.rs` (vodka's BDD hash chains against upstream's open-addressed
  tables and `forced_vars`, #3436; the cleanly merged leftovers of vodka's are dead code), `gfx10/mod.rs` (no line
  of vodka's is missing here), `ir.rs` and `by_hash.rs` (#432: vodka's `LOOPS_OPEN` list and `ir::with_loops_open`
  must **not** be ported; upstream 2fb7dd36 dropped that half, "leaving its cautious half out hung the card"),
  `opt.rs` `simplify_cfg` (vodka's own port of #3758; ours is upstream's with its 14 tests).
- Only vodka's own work is to be ported: Antigravity's sprints, the GIMZZY ports (`meshexact`, `interphigh`,
  `f16native`), OceanDrive's pass, larpcity #3145 as vodka holds it (no branch of the upstream clone carries it) and
  PR #142.

Still to port, in order of gain for risk (each its own commit, `cmac-shader`'s full tests after each):

1. (done, above: the sampler waterfall collapse)
2. (done, above: #4038 parallel shader indexing)
3. **`opt.rs`**, with this tree's file as the body. Vodka's has 227 functions against 74 here; about 180 are pure
   additions and 14 shared ones differ and need a merge by hand: `simplify` (1,143 lines against 206), `merge`,
   `learn` (`or_pairs`, selects of bits), `optimise`, `class`, `fixed_read`, `fixed_funcs`, `usage`,
   `inst_key_hash`/`inst_key_eq` (vodka's `KeyCtx` lets float sums commute under fast math), `dominator_tree`,
   `Facts::new`, `drop_unused_functions` (2bfa923). Keep what only this tree has: `retype_float_phis` and the bitcast
   helpers (#3883), the dominator tree kept across rounds, `dead_clean`, and the `legacy` hooks
   (`self.legacy`, `nonfinite_cache`). Vodka's bits: 128 `INT_RANGE` (def3cc7), 1024 `IDIOMS` (250f2de, 2a524c5),
   2048 `GUARDS` (c89b114), 4096 `WIDE`, 8192 `DOM_LOADS` (513dffb, 175d868, efcd2ae). Its other passes run under
   the old bits only and need bits of their own here (from `1 << 16`, leaving vodka's numbers free):
   `dedup_barriers`, `merge_linear_blocks`, `place_descriptors` with `hoist_loop_invariant` and
   `hoist_heap_handles` ("S3"), `fold_simple_diamonds`, `coalesce_raw_reads`, `narrow_raw_loads`,
   `simplify_select_trees` with `narrow_guarded_selects`, `fold_uniform_wave_reads` with
   `collapse_invariant_wave_waterfalls`, `rewrite_interval_scan_loops`. Order inside: `dedup_barriers` (done,
   above); `merge_linear_blocks` is not needed on its own, as this tree's `simplify_cfg` already joins a block
   with its only successor (run `simplify_cfg` after `fold_simple_diamonds`); then `place_descriptors`, then
   **`fold_simple_diamonds`**
   (OceanDrive 73a5cfdb78 by vodka 6d08b4d; it needs `place_descriptors`, `op_of`, `rewrite_values`) and the
   **4-lane descriptor load** (one line of the same commit in `place_descriptors`' safety test: a table load mask of
   1, 3, 7 or 15), then `coalesce_raw_loads` and **`narrow_raw_loads` only as 968eb93 leaves it** (PR #142 by
   nuntax: no shifting of leading components), then the rest. Later fixes to take with them: 2bfa923, c3fd1d4,
   6afd6b4 (`heap_index_kinds`), 4cfce85. **Check first**: `unsigned_max` (the heart of `INT_RANGE`, and used by
   `place_descriptors`' `fixed_table_offset`) takes a `SLOT_SHIFTS` dword to be at most 12, a tagged table entry
   times 16 to be below `CONSTANTS_REACH`, and every literal table slot to be filled by the host for the draw. Here
   a `SLOT_SHIFTS` dword is `SHIFT_STRUCTURE` (0x80) for a slot that shows a ray-tracing structure (no raw read goes
   through such a slot, so it may still hold; it has to be argued, not assumed), and the host's side of the other
   two is `cmac-gpu`'s. Vodka's tests for these passes (`mod tests`, lines 9271 to 9534 and 8837 to 9216 of its
   `opt.rs`) build their modules by hand; they do not test those host facts.
4. **256 `FAST_MUL_LEGACY` and 512 `FAST_FP`** (15818ed, 99b03b8; `bitcode.rs` fast-math flags, `lower.rs`
   `legacy_product`): not exact by design. Vodka had to guard them (f9586a2, the water foam fault) and to take
   the multiply-add contraction out again for position invariance (c3fd1d4). This tree has `CMAC_LEGACY_MUL=data`
   for the same idea. Port them off by default.
5. **`lower.rs`**: the cleanly merged part of vodka's is 1,477 lines added and 216 removed; the last conflict is
   the test module (1,281 lines here, 706 in vodka's). Vodka's own there: max/min with a clamp or a normal constant
   and the uniform first-lane read of a native wave (15818ed; with `alike.rs`'s stricter `rule`: the accumulator of
   `v_fmac`/`v_mac`, the lane bit of `v_cndmask`, the longer `alike_nowhere`), the native intrinsics of sprints 4
   to 6 (`legacyF32ToF16`, `IBfe`/`UBfe`, `IsNaN`/`IsInf`/`IsFinite`), and the hooks of item 6. d45aa95's
   `USER_ZERO` is here already (#2811).
6. (done, above: `meshexact`, `f16native`; `interphigh` was here already; `widen_seeded` with `widen_tests.rs`,
   2026-12-10, above.) Left of b766927: `tests/scalar_scc.rs` (it tests vodka's SCC of a signed scalar add or
   subtract, `sign_set` in `lower.rs`, where this tree still answers "the carry of a scalar operation": a
   `lower.rs` change, set B's file this round, not the widening's), and the host's half of the mesh count report
   (GIMZZY's `meshreport`).
   Upstream c41a3b27 ("keep the integer f32-to-f16 conversion; drop native 16-bit", newer than this tree's sync)
   is about true 16-bit float types, not this integer short form; when it is synced, `f16_emulated` is where its
   side lands.
7. (done, 2026-12-10, above: `CMAC_CLASSIFIER_UINT`, this tree's default kept on.) Vodka types the classifiers'
   tile flags `R32_UINT` only when asked, as the tiled shadows broke with it on an RTX 5060. Which default is right
   needs a game run.

Not this agent's: `tests/shadow_atlas.rs` and the two `by_hash/code.rs` patches (#2806, vodka-rt); `emit/host.rs`'s
v0.5.2 note on one device shared by every thread belongs with vodka's PR #153 in `apps/cmac` (vodka-052).

Before item 3: upstream main, after this tree's sync, has eba0bf25 (xinsys), which adds 2,811 lines to `opt.rs`,
1,049 to `bitcode.rs` and rewrites about 4,000 of `lower.rs`. It is another line of the same optimiser. Decide which
comes first; the two meet in the same functions.

## 2026-12-10: round 2, shader translator (vodka), set A

Source: vodka (skuza-oss/vodka, GPL-3.0-or-later), tag `v0.5.2`; line numbers are those of its
`crates/cmac-shader/src/emit/bitcode/opt.rs` there. Branch `port2/translator-a`, from 786c1d0. This takes the place of
the "not ported this round" line above for set A. Every bit is on by default (`CMAC_SHADER_OPT` unset), and each pass
runs in the dominator-tree walk of `merge`. Each one came with vodka's tests and one of ours for the bit off, and its
bit is in the interpreter test (`set_a_leaves_what_random_programs_store`).

Since the coordinator's word, only what upstream's newer optimiser (larpcity/larp #5460) does not do itself is
ported. That optimiser's `simplify` and `learn` are newer than this tree's, and the branch is to be merged onto it.

Ported:

- **`INT_RANGE`, bit 128** (def3cc7, Antigravity's sprint 2): `simplify_integer` (2072) and `nonwrapping_max_sum`
  (2058), unchanged, after the folds. They drop guards the lowering put on byte offsets where the unsigned bounds
  show the guard cannot change the value: the wrap test of a sum that cannot wrap, a UMax or UMin that changes
  nothing, an `and` that clears no bit the value can have. Chains of integer casts become one. The bounds rest on two
  host facts, checked in `cmac-gpu`: a tagged table entry times 16 is within `CONSTANTS_REACH`, and every
  `SLOT_SHIFTS` dword that a raw read goes through is 0, 4, 8 or 12. Commit c3e5a5a.
- **`DOM_LOADS`, bit 8192** (efcd2ae, #3145 as vodka holds it): `memory_regions` (3523) and the walk's reuse of a raw
  SRV load from a dominating block while no write, atomic or barrier stands between. The key is a tuple
  (`raw_srv_key`) because this tree has no `Key`. Also vodka's `class` (3326): a read of the host's own root tables
  is a value without an effect. Commit ee2a819.
- **`IDIOMS`, the walk's part, bit 1024** (250f2de, 2a524c5, sprints 6 and 7): `fold_idiom` (1654) with
  `uniform_inst` (3744), and vodka's `fixed_read` (3688) and `fixed_funcs` (3384). These rewrite to the host's own
  operations:
  - shift-and-mask as Ubfe/Ibfe;
  - counts of low ones as their width;
  - the two-half lane count as the lane clamped to the wave;
  - a half-float round trip (fast maths only);
  - first-lane and lane reads of values every lane holds alike.

  `has_effect` reads a function made during the walk off the function itself, because the folds create `dx.op`
  declarations after the round's effects were taken (vodka takes them anew). Set B owns the after-rounds part of
  the bit. Commit 34dc99e.
- **`PEEPHOLES`, bit 1<<19** (vodka's folds under `FOLD`, its `simplify` 2152-3294; 15818ed, 99b03b8, 175d868,
  250f2de, c3fd1d4). They live in `peephole`, which runs right after `simplify`, so the merge keeps both trees'
  `simplify` as they are.
  - **Integer and call folds** (commit 1bb34c5), with the helpers `match_mbcnt_excess_32` (1256), `u32_upper_bound`
    (1284), `split_add_sub_k` (1353), `low_zero_bits` (1382) and `is_wave_uniform_handle_index` (1400):
    - masks within the value's bound;
    - multiplication by a power of two as a shift;
    - `x - x`;
    - the lane-count and countbits pairs;
    - shift pairs;
    - constant runs of add, `and` and `or`;
    - comparisons against a bound, and of a count or a UMin with zero;
    - ballot words past the host's wave;
    - Countbits, FirstbitLo and Bfrev of constants;
    - the IMax/IMin/UMax and IMad/UMad identities;
    - the Ubfe folds;
    - a heap handle of a wave-uniform index marked uniform.

    Vodka's `call_commutes` (166) keys commuting calls either way round. Here `commute_call_operands` puts their
    operands in one order instead (constant last), so the shared key functions stay as upstream has them. With it
    comes `heap_index_kinds` (4216; 6afd6b4, 4cfce85): a heap index used uniformly and one used non-uniformly are
    never joined, because that crashes AMD's compiler. This matters here as cmac can run on an AMD card.
  - **Float folds** (commit f6a9086): Bin (2156-2211), FMax/FMin (2987-3175), FMad (3176-3253), and Saturate/FAbs
    (3254-3289), with `negated_float` (1444), `unary_float_arg` (3296) and `is_unit_interval` (3304). Vodka's
    `f32_value` is copied in as `set_a_f32_value`, because `bitcode.rs` is set B's. Without fast maths only exact
    folds happen:
    - FMax/FMin of two finite constants (never a +0/-0 pair);
    - FMax/FMin of a bounded value with itself;
    - nested FMax/FMin absorbed or with their constants joined;
    - FMad of three constants, unless the zero's sign could differ.

    The rest needs `FAST_FP` (512, off by default, wired by set B).
  - **Pairs that hold** (commit 82e364a): vodka's `or_pairs` in `Facts` (528-571), `bool_not` (1029) and
    `fold_with_facts` (1116). Below a branch, a pair of bits of which one holds makes an `or` of them true and
    collapses an execution-mask select to its arm. The pairs are found by `learn_or_pairs`, which takes vodka's
    `learn` (1045) steps that lead to a pair. It runs apart from `learn`, which stays as both trees have it.
    Upstream's `learn` reads i1 selects but keeps no pairs. The pairs need `FACTS` too.

Upstream has these since #5460, so they were not ported:

- division and remainder by a power of two;
- an `xor` of an `xor` with constants;
- `and`/`or` absorption, and a value with its own `not`;
- an inverted select condition, and i1 selects as `and`/`or`/`xor`;
- the UMin identities and bounds (`known_u32_max`);
- the bitcast folds (upstream's refuse signalling-NaN patterns; vodka's `fold_bitcast` does not);
- `learn`'s i1 select arm and common conjuncts.

Vodka's tests that asked for those folds were adapted and say so where they do: `% 32` became `& 31`, and the select
and division parts of two tests and the exit condition of the pairs test (written as the `or` this tree's `learn`
reads) were left out. The uniform heap handle check of `folds_add_sub_shift_mask_bfrev_...` belongs to set B's
`WAVE_UNIFORM`. Two lowering tests in `lower.rs` that count instructions now count them under
`emit::with_shader_opt` with these bits off, because they are about the lowering:

- `wave32_pixel_lane_number_stays_in_the_console_wave` (`INT_RANGE` and `PEEPHOLES`);
- `a_reciprocal_is_corrected_only_where_a_rounding_reads_it_soon` (also `IDIOMS`).

Known gap: vodka's `optimise` (759-763) also drops unused declarations when `DEAD` is off; this tree's does not. It
only matters for a pass set without `DEAD`. The `allow(dead_code)` marks on shared items stay, as set B may still
leave some of them unused.

To look at in the game, and the switch value that turns each one off (from the default `0x7FFF3CFF`):

| Bit | Turned off | What a fault would look like |
| --- | --- | --- |
| `INT_RANGE` | `0x7FFF3C7F` | wrong textures, black objects or a device removal |
| `DOM_LOADS` | `0x7FFF1CFF` | flicker or stale data where compute passes read a buffer |
| `IDIOMS` | `0x7FFF38FF` | wrong per-lane or per-wave results (lighting tiles, culling); this value also turns off set B's half |
| `PEEPHOLES` | `0x7FF73CFF` | wrong clamps or textures. On an AMD card, a driver crash at pipeline creation is what `heap_index_kinds` guards against |

`0x7FF7187F` turns all four off.

## 2026-12-10: round 2, shader translator (vodka), set B

From vodka (skuza-oss/vodka, GPL-3.0-or-later), as at v0.5.2 (9ce1d887). Line numbers are vodka's at v0.5.2
(`emit/bitcode/opt.rs` unless named). Before each pass, upstream LarpCity's newer translator (#5460) was checked; only
what it lacks is ported.

- **`WAVE_UNIFORM`** (1<<26, on): `wave_uniform_set` (6264), `fold_uniform_wave_reads` (6457),
  `collapse_invariant_wave_waterfalls` (6688), with vodka's seven tests (11516, 11660, 11769, 12132, 12223, 12332,
  12392). Ours:
  - a value made in a loop whose lanes leave it apart is not uniform after it;
  - the first-lane heap indices the AMD host guard wants stay (`heap_first_lane_enabled`);
  - a waterfall whose way out is its own preheader stays;
  - only instructions still in blocks are looked at (removed ones keep stale function numbers).
- **`IDIOMS`, after the rounds** (on): `retype_float_joins` (1792), and `fold_quad_derivatives` (1741, with
  `quad_difference` 1720) in the blocks the lowering marks whole-quad (`Module::mark_whole_quad`; lowering:
  `quad_read`). Vodka's tests 8527, 8594 and 8646.
  - Ours: an integer constant with a signalling NaN's bits keeps its join an integer (`can_free_bitcast`; a host may
    quiet such a float constant), so vodka's test 8594 runs its sNaN case as an integer.
- **`MINMAX`** (1<<28): not ported, upstream has it since #5460 (its `max_min` leaves out the ±0 fix-up for
  `a == b`, normal, infinite and NaN constants, and operands that cannot be negative). The bit stays inert here.
- **`NATIVE_OPS`** (1<<30, on; vodka's lowering, `lower.rs` 114, 187, 5823, 6112). It covers:
  - `UBfe`/`IBfe` for a constant width of 1 to 31 (and a constant `s_bfe` operand or `v_bfe` width kept
    constant);
  - `IMul`/`UMul`'s high dword;
  - `UMad`/`IMad` for `v_mad_*32_*24`;
  - `IsNaN`/`IsInf`/`IsFinite`/`IsNormal` or one compare of the bits for a constant class mask, with abs/neg
    applied to the bits.

  Every case gives the console's bits. Tests: vodka's 8249, and ours over every constant width and offset. Vodka
  has these always; here they are behind the bit.
- **`UNIFORM_FIRST`** (1<<29): only `alike.rs`'s stricter reading of vodka 15818ed is in (`rule` 477,
  `alike_nowhere` 586, test 629). It applies to the `by_hash::ALIKE` programs, which may now take the halves'
  exchange where they took a lane's own value. "S5" itself (a compute program's first-lane read of an alike value as
  the lane's own) is not in, and the bit is inert. It would make `alike.rs` part of every compute translation,
  while the cache key takes it only for `by_hash::ALIKE` programs (`lib.rs` `scoped_sources`, `by_hash`'s
  digest, `tests/sources.rs`). Those files are outside this part of the port. Making "S5" right needs `alike.rs`
  keyed for every compute program and the one more reference listed in `tests/sources.rs`. (2026-12-11: "S5" is
  in now; see the last section.)
- **`SCAN`** (1<<27, on): `rewrite_interval_scan_loops` (7058), vodka's matcher. The rewrite is ours, for the same
  result in every lane:
  - a lane reads the record at its place among the running lanes (a prefix count), a round takes as many records
    as lanes run, and hits are taken by least index (`WaveActiveMin`). Vodka's lane index, 32 records a round and
    first ballot word skip records when a wave runs fewer than 32 lanes;
  - a count of 0 reads one record, as the old loop does (its test is at the bottom);
  - a record whose index is -1 ends the search;
  - an `or` out of the loop must be made of counts only;
  - nothing in the loop may write;
  - only programs with thread indices qualify (no helper lanes);
  - the old load's own arguments are used.

  `Shader::finish` sets the wave-operations flag wherever they are used (vodka's), since the scan can add them.
  Tests: vodka's 11555 (it asks for the prefix count, not a ballot) and 12457. Ours: a lockstep wave interpreter
  checks waves of 1 to 64 lanes against each lane's own run of the old loop, and the cases that must stay are
  checked too.
- **`FAST_FP`** (512) and **`FAST_MUL_LEGACY`** (256): both off unless named (`OFF_BY_DEFAULT`; vodka has them
  on). Neither is exact.
  - `Shader::finish` sets `fast_fp`, `strict_outputs` and `allow_fmad_contract`. The strict outputs are position,
    render-target and viewport index, and depth. Ours adds clip and cull distance, which vodka's comment names and
    its list leaves out.
  - `strict_fp_insts` and `may_be_non_finite` (vodka `bitcode.rs` 562, 499).
  - The writer's fast flags, 0x1f (`bitcode.rs` 1375).
  - `contract_non_strict_fmad` (5766): it does nothing without both fields.
  - The lowering's short forms (`lower.rs` 5601, 5651, 5906, 6089): max/min without the signed-zero fix-up,
    `legacyF32ToF16`, med3 as a clamp or min/max, and turn sine/cosine without the exact zeros.
  - `FAST_MUL_LEGACY`'s plain product (`lower.rs` 6137, with `has_class_check` 3577). `CMAC_LEGACY_MUL` works as
    before without it.
  - Tests: vodka's 9696 and 12912. Vodka's 9536 and 9634 test the folding of fast-maths `simplify` arms, which are
    set A's.
- Commit 73799ff wrote 16 comment lines of `lower.rs` with their non-ASCII characters encoded twice; 8716d44 puts
  them back.

## 2026-12-11: round 2, shader translator, the last item ("S5") and upstream's lane-pairs row

- **`UNIFORM_FIRST`** (1<<29, on): vodka's "S5" (skuza-oss/vodka, GPL-3.0-or-later, 15818ed; `lower.rs` 3567,
  3659 and 11899 at v0.5.2) is in. Upstream's newer translator has nothing like it.
  - Where a compute program's console wave runs as one host wave and nothing is exchanged, `Lower::new` runs
    `alike::find` for a program with a `v_readfirstlane_b32`. One host wave means the declared wave size, or a
    wave32 program on a 32-lane host.
  - `alike` is then kept with no exchange (`is_none_or`). A first-lane read of an alike value is the lane's own
    value, with no `WaveReadLaneFirst`. A scalar or constant source keeps its wave operation when nothing is
    exchanged (`self.exchange.is_some()`).
  - Ours: it sits behind the bit, which vodka does not have. With the bit off the lowering is the old one.
  - It was already in the default set (not in `OFF_BY_DEFAULT`) but did nothing; it stays on, as in vodka.
  - To compare with it off: `CMAC_SHADER_OPT=0x5fff3cff` (the default without 1<<29).
  - Cache key: `alike.rs` stays scoped. Tag 12 now also keys every compute program with a first-lane read
    (`by_hash::uniform_first_gate`, from the new `CodeFeatures::first_lane_read` of the patched code; with no
    program it fails closed). It is wider than the lowering's own test, so every program S5 can change keys the
    file. `tests/sources.rs` lists the second `alike::find` site.
  - Tests: vodka's only test for S5 (`scalar_math_propagates...`, `alike.rs`) was in already. Ours:
    - `uniform_first_takes_a_first_lane_read_of_an_alike_value_as_the_lanes_own` (`lower.rs`): bit on and off,
      the lane's own value, a scalar source, a wider host;
    - `the_uniform_first_bit_is_on_by_default_and_can_be_left_out` (`mod.rs`);
    - `tag12_for_compute_programs_with_a_first_lane_read`, and the alike slot of
      `flipping_each_scoped_digest_changes_only_matching_programs` (`by_hash.rs`);
    - the first-lane case in `scan_features_detects_...` (`gfx10`);
    - `scoped_reachability_witness` now has a first-lane body: `alike::find` runs for an unlisted program only
      where tag 12 keys it.
  - Not in the interpreter test (`random_programs_keep_their_stores`): that test runs the module passes, and S5
    changes the lowering. `SAMPLER_WATERFALL` and `NATIVE_OPS`, also lowering bits, are not there either.
- **Lane pairs for the local shadow tile classifier** 2620618869072a85 (larpcity/larp, GPL-3.0-or-later, Pyiner's
  branch `fix/linear-local-shadow-visibility`, fa3870da, from the local upstream clone):
  - Its `whole.rs` row and comment, placed after the shadow-mask rows as upstream has it. The branch says it clears
    the 16-pixel wall grid on an RTX 4090.
  - It applies only on a 32-lane host, where the first form is stuck. If lane pairs refuse the program, the other
    forms follow.
  - It is not in `STRIPPED_GONE` or any other list, as upstream. #3854's atlas change stays out.
  - The comment leaves out the effect-file prefix of the program's name.
- Checks (MSVC, offline, locked): `cargo clippy -p cmac-shader --all-targets -D warnings` clean;
  `cargo test -p cmac-shader --no-fail-fast` all passed; `cargo clippy -p cmac-gpu -p cmac --all-targets -D warnings`
  clean; `cargo test -p cmac-gpu` 911 passed.

## 2026-12-11: `cmac recommend --json` and `--now`, for the launcher's recommended settings

The launcher's PC Checks page now has a "Recommended settings for lower-end PCs" card. The release packages'
recommended-settings button (in "Left out" above) now has a counterpart. The card does not copy cmac's table: it runs
the cmac built into the launcher, `cmac recommend --json`, off the window's thread with a 20 s limit. Nothing is ever
applied by itself. The table is cmac's (CNF-Larp, GPL-3.0-or-later), built from the LarpCity community's
settings-by-spec reports and cmac's own findings.

- `apps/cmac/src/main.rs`, `apps/cmac/src/recommend.rs`: two flags on `recommend`.
  - `--json`: one line of JSON in place of the text: `version` (1), `hardware` (the line, card, VRAM in MB, RAM,
    threads, OS, display), `family`, `tier`, the `settings` file, every change (`place` `settings`/`menu`, `key`,
    `from`, `to`, `why` as the message key, `reason`, `evidence`), the `advice`, and `applied`. `applied` is the
    number written with `--apply`, else null.
  - `--now KEY=VALUE` (repeatable): what this start will have for a key. It goes before the files' value.
    The launcher writes the output size, the upscaler's mode and frame generation at every start, and names the
    console with `--console`. A pair with no `=` or no key is refused.
  - The text output is unchanged without the flags.
  - Tests: `now_pairs_are_read_by_key_and_bad_ones_refused`, `now_values_go_before_the_files`,
    `the_json_is_one_line_with_every_change`, `control_characters_are_escaped`.
- Where Apply puts a line (launcher side, `apps/mudskipper/src/launcher/recommend.rs` and `cmac.rs`):
  - The console, output, upscaler mode and frame generation go into the launcher's own choices, so the Settings page
    shows them and the next Play writes them. Their marks are forgotten so that write wins over an F1 change.
  - The rest goes into cmac's `settings.ini` or `menu_style.ini` as cmac's own `--apply` writes it, or into the one
    settings store where that is on. No title folder is made.
  - On Mudskipper's engine only the output, the mode and frame generation apply; the rest is shown as CMAC only.
- Kept as cmac has it: the frame-generation line's guard is "only where unset" (`Is("default")`). The launcher
  always names frame generation, so the line does not show under the launcher.
- No new `MUD_*`/`CMAC_*` switch.
- Checks (MSVC, offline, locked): `cargo clippy -p cmac-hle -p cmac --all-targets -D warnings` clean;
  `cargo test -p cmac-hle -p cmac` passed (cmac 137, cmac-hle 518).

## 2026-12-11: round 3, MiniXS rc.8 and its AMD hang fixes

Branch `sync3/minixs` (from `main` 559e32d). Source: MiniXS (Androtim/MiniXS, GPL-3.0-or-later, by Androtim and
its contributors), branch `v2.1` at bd01c3c (tag `v2.1.2-rc.8`, #601). Round 2 above took MiniXS to rc.7 (c3edca5) and
left its AMD fixes to the larp-amd pass; this round takes them, after a tester's AMD run that hung the card.

The run: an RX 9070 XT (RDNA 4, PCI 1002:7550, 16 GB, driver 32.0.32029.2010), a Ryzen 9800X3D, 31 GB of RAM; ray
tracing off (`CMAC_RT=off`), FSR 4 upscaling with FSR frame generation 2x, Anti-Lag 2 on, 1080p windowed. About
20,500 pipelines were made from their blobs while the title was held (about 4 minutes, 12 workers); 8 s into the
world the device was removed, `DXGI_ERROR_DEVICE_HUNG` (0x887A0006), DRED off, 1.2 s after frame generation found
the pipeline that draws into the presented picture (its HUD-less colour), with 33 lists of one graphics submission
on the card.

Every port has its own switch and MiniXS's default for AMD cards. NVIDIA keeps what it had, except where MiniXS
has a fix on for every card (said in the table). Every change carries a comment dated 2026-12-11 naming MiniXS's
commit and the original source.

### MiniXS's AMD hang fixes

| What | Source | Files | Switch | AMD | NVIDIA |
|---|---|---|---|---|---|
| With ray tracing off, programs translated with ray queries are dropped, not run on the empty top level (no instance; every ray misses). Windows AMD drivers hung (0x887A0006) on dispatches over an empty top level. | MiniXS ccf6498 (#567, Androtim) | `cmac-gpu` `rt.rs` (`empty_tlas_fallback_enabled_for`, `off_drops_queries`, `structure`, `heap_structures`) | `CMAC_EMPTY_TLAS_FALLBACK` (`1` binds the empty top level, `0` drops; also `on`/`off`, `true`/`false`, `yes`/`no`) | Native Windows: dropped. Wine/Proton (RADV): bound, as before | Bound, as before |
| Overlapping runs of copies on the copy queue go in one list with global enhanced barriers between them only where allowed; otherwise a list and an `ExecuteCommandLists` each (the fallback that was already there). AMD's copy engine (SDMA) hung on the global barriers. | MiniXS ccf6498 (#567), after larpcity/larp #2593 | `cmac-gpu` `host.rs` (`copy_send_refs`, `copy_enhanced_barrier_enabled_for`) | `CMAC_COPY_ENHANCED_BARRIER` (`1`/`0`) | Off: one list per run | On, as before |
| At most 4 pipeline workers (at the menu and in play) on an RX 9000 card when no count is asked. AMD's compiler (`amdxc64.dll`) hung and crashed with many pipelines made at once on RDNA 4. | MiniXS e7a8ae4 (#482) and c7ae275 (#490), Androtim | `cmac-gpu` `pipeline/make.rs` (`worker_count`, `rdna4_worker_cap`) | `CMAC_PRELOAD_RDNA4_CAP` (`0`/`off` no cap, a number that cap; `CMAC_PRELOAD_THREADS` and its twins still win) | RDNA 4 under native Windows: 4. RDNA 2 and 3, Wine: unchanged | Unchanged |
| FSR frame generation pinned to FSR 3.1 on an RX 9000 card when `CMAC_FSR_FG_VERSION` is unset: FSR 4.0's frame generation hung the card there (0x887A0005 / 0x887A0006). A default, not a recommendation, because the reason is a hang. | MiniXS 81345dc (#522, Androtim); larp-amd pins 3.1 under AMD's swap chain for the same RX 9070 XT hang | `cmac-gpu` `fsrfg.rs` (`fg_version_wanted`, `RDNA4_FG_VERSION`, `Context::make`) | `CMAC_FSR_FG_VERSION` (`default` takes the runtime's newest, `4.0` asks for it; `default` is now taken as such on every card, where it was matched as a version name and said "no match") | RDNA 4: 3.1 (newest 3.1.x offered; a failed 3.1 context retries unpinned, as before). Other AMD: unchanged | Unchanged (NVIDIA does not use FSR frame generation by default) |
| A view-heap slot made null again (`HostHeap::unmake`) also has its shift cleared. A slot that had shown a ray-tracing structure kept `SHIFT_STRUCTURE`, so a program that picks structures from the heap took the null view for one and traced it. | MiniXS 0c335c9 (#473, Androtim, its "AMD RDNA 2 RT guard") | `cmac-gpu` `descriptor/host.rs` (`unmake`, `unmake_shift_reset`) | `CMAC_UNMAKE_SHIFT_RESET` (on unless `0`) | On | On (MiniXS has it on every card; a pure fix) |
| A buffer view made by element that would end past a buffer's first 4 GiB is made a null view (same format, stride and flags; one element), said once. Microsoft's runtime removes the device for such a view. Not under Wine, as upstream's AMD release. | MiniXS 3112463 (#446, Androtim), from larp-amd 05e4140; upstream's AMD release has the same (larpcity/larp 59e84336) | `cmac-gpu` `byteviews.rs` (`LIMIT`, `element_view_end`, `safe_null_buffer_desc`, `big_view_null`) | `CMAC_BIG_VIEW_NULL` (on unless `0`) | On | On (MiniXS and upstream's AMD release have it on every card; a device with byte offset views never takes this path) |

Already here, nothing to port: RDNA 2 detection by PCI device id (`amdgen.rs`, from larp-amd in round 2), coherent
views on AMD (`CMAC_COHERENT_VIEWS`, `lower.rs`), the RX 9000 mesh program left out (MiniXS's `RDNA4_SKIP`,
8e223f7, is this tree's `CMAC_AMD_LEAVE_OUT` from larp-amd, and the run's log shows it in effect), and the rest of
ccf6498: the cross-queue order of ray-tracing reads and writes (`note_rt_read`, `note_rt_write`) and the barriers
before a structure copy (`pre_copy_uav_targets`) came with upstream #5484 and #5507. Searched in MiniXS's `v2.1`
history (subjects and diffs naming 0x887A, hangs, device removal, RDNA, AMD) for any other AMD device-removal fix:
none other.

### MiniXS rc.8 (bd01c3c), engine parts

Read by file against this tree. Its launcher, CLI branding and README are out of scope.

Taken:

- **The field-of-view hook's fast path** (`CMAC_FOV_FAST`; MiniXS's own, its `WORK_ACTIVE`). `cmac-hle` `fov.rs`:
  while no FOV row has a value and the eased factor has settled at 1, the viewport hook returns after one atomic
  load. `set` takes the eased state's lock (MiniXS's audit fix) so the hook's turning the work off cannot lose a
  value set meanwhile. A speed change, so as this tree's rule: unset, on with an NVIDIA card (`cmac_gpu::card_is_nvidia`)
  and off on others (upstream's AMD release does not have it); `1` or `0` decides on any card. Off, the hook is as
  before. One test.

Already here (round 2 or before, in this tree's form):

- The lock-free `made_ready` look in `HostHeap::make_from` and its clears, among them `unmake`'s (vodka 43d60e8,
  `CMAC_MAKE_FROM_FAST`). MiniXS's added clears in `make_null` and `make_null_for` change nothing here: this tree's
  one `make_null` call follows a clear, and `make_null_for` is used for a list's own slots only.
- The per-list byte-view cache, cleared in `tables_done` (MiniXS's other audit fix; vodka 2d1dc51 in round 2), the
  standing-table fast path (`CMAC_STANDING_FAST`, vodka 6ccc959) and the hoisted draw context; the other draw.rs CPU
  paths of vodka v0.5.0 are here in round 2's forms.
- `rt.rs`: `compactable_after_build` (this tree never strips `ALLOW_COMPACTION`, round 2's note), reads of title memory
  in place (`host::read_to`), the zero-clone live table (`live_parts`).
- Streamline: `eWarnOutOfVRAM` (39) accepted, the `BUFFER_BACKBUFFER` subrect (#5193).
- The fence-wait detour's 25 ms (`CMAC_FENCE_WAIT_MS`, #5602) and the 1.5 ms spin margin (`frame.rs`).

Left to the two other round 3 passes running at the same time (their sources, so as not to port them twice):

- Upstream LarpCity merged after round 2's 0e2680dc: 1c319030 (#2268, the overlay's `UploadSlot` pool, flat squeeze
  taps, the F9 overlay's frame drop), c682b660 (#4409, Streamline's kept inputs at `buffers() + 2` with
  `host::retire`, Wine's `setDynamicMFGParams` log lines), 11d75f2a (#3372, card waits in 1 s slices with a device
  removal check in release builds, `host/card_wait.rs`) and 762f6076 (#2776, descriptor list words packed in 4-byte
  steps in a list's scratch, `scratch_words`). The upstream pass.
- vodka v0.5.3 to v0.5.5: the `HWND_MESSAGE` raw-input mouse thread (`CMAC_MOUSE_RAW_THREAD`), `AtomicPair` and the
  dual-camera latch (79a6612), and the cold-outlined `cardzones::times` (8c65543). The vodka pass.

Left out by rule: the tier-aware stream pool floor (1800 or 2400 MiB) and card target margin (1/16 at 7 GiB and
over) in `pager.rs` and `cardmem.rs`, which set budgets by the card's size.

### What the run shows, against these ports

Most likely, **FSR 4.0's frame generation on RDNA 4** (now pinned to 3.1 there):

- The FidelityFX runtime offered frame generation 4.0.2 and 3.1.6, nothing pinned it, so the runtime took 4.0.2.
- MiniXS made the 3.1 pin for exactly this card class and these codes, and larp-amd pinned 3.1 after an RX 9070 XT
  went down when its 4.0 frame generation was made.
- The removal came 1.2 s after the HUD-less pipeline was found, from which frame generation is fed the colour
  without the interface: a new input on its own dispatches.
- Frame generation's work is recorded by the FidelityFX runtime, not in cmac's host lists, so the removal report's
  33 lists (the title's compute and draws) would not name it; DRED was off.

Second, **ray queries traced over the empty top level with rays off**:

- `CMAC_RT=off` made Ready with only the empty top level bound ("host ray tracing: off, only the empty top level is
  bound"), so every ray-query program of the title ran over it, which is what ccf6498 removes on native Windows AMD.
- Upstream's AMD release (v1.3.1-amd-rc.4) has no ray-tracing-off path: it never runs these programs this way.
- Darner's light stand-in (on only with rays off) first ran at 15:20:14.0 to 14.6, 1.7 to 2.4 s before the removal;
  its own passes ran for those frames without a fault.

Less likely for this run:

- The copy queue's global barriers: the submission at the removal was the graphics queue's; a copy-engine hang
  would show as the graphics queue waiting on the copy fence, which the report cannot tell apart, so it is not ruled
  out.
- The RDNA 4 worker cap: the hang came with no pipeline creation running ("pipelines: no creation running"), and
  the cap is against the driver's compiler crashing on the CPU, not a card hang. It will make a first start slower
  on RDNA 4: 4 workers where the run had 12.
- The 4 GiB guard: this card has byte offset views (`byte_offset_views=true`), so it never makes views by element.
- The shift reset: it matters for programs that pick structures from the heap after a slot was made null; with rays
  off and the drop above those programs no longer run on native Windows AMD.

Differences from upstream's AMD release that are on for this card, not changed here (the AMD defaults are the
coordinator's):

- **View heaps of 2,097,152** (the run: `views=2097152 missing_wide_variants=0`). Upstream's AMD release, and MiniXS
  since 4997a46, use 1,000,000 unless `CMAC_VIEW_HEAP=uncapped`. MiniXS's reason (the replacement shaders' built-in
  slots read garbage, a black picture on RDNA 3) is answered here by the wide replacement variants (the
  `heap-2097152` folder), but the larger heap is not what upstream's AMD release was tested with.
- **No pipeline worker cap on AMD below RDNA 4**: upstream's AMD release caps AMD at 8 (LarpCity #208, the same compiler
  crashes); the run had 12. Round 2's larp-amd pass did not take that cap.
- **Ray tracing off with Darner's stand-in** (`CMAC_RT=off`, `crate::light`): no such path upstream.
- **The vodka submission switches on for AMD**: `CMAC_FOLD_SENDS` and `CMAC_SEND_AS_PREPARED` were on in the run,
  with the other vodka speed switches; upstream's AMD release has none of them. A run with `CMAC_FOLD_SENDS=0` and
  `CMAC_SEND_AS_PREPARED=0` would tell whether any of them takes part.
- The run also said "memory value not met at a present" at 15:20:08 and 09, before the stand-in and the HUD-less
  pipeline.

To tell the first two apart on the next AMD run: `CMAC_D3D12_DRED=1`, and once with `CMAC_FSR_FG_VERSION=default`
(the old frame generation version) and once with `CMAC_EMPTY_TLAS_FALLBACK=1` (the old ray query binding).

### Notes

- Darner's lighting (`crate::light`) is not changed. With the drop on native Windows AMD, the title's ray-query
  programs leave what their images last held instead of misses, the condition MiniXS runs the same estimate under
  (its `ambient.rs`) and the one Darner's own text describes ("what the probes' memory held"). If it looks different
  on AMD, `CMAC_EMPTY_TLAS_FALLBACK=1` gives the old binding.
- New switches, all run-time only and in the warm manifest's `RUNTIME_ONLY` list (`CMAC_PRELOAD_RDNA4_CAP` by its
  `CMAC_PRELOAD_` prefix): `CMAC_EMPTY_TLAS_FALLBACK`, `CMAC_COPY_ENHANCED_BARRIER`, `CMAC_PRELOAD_RDNA4_CAP`,
  `CMAC_UNMAKE_SHIFT_RESET`, `CMAC_BIG_VIEW_NULL`, `CMAC_FOV_FAST`. Each is in `docs/environment-variables.md`, and
  `CMAC_FSR_FG_VERSION`'s row says the RDNA 4 default. They have no Mudskipper twin; `docs/parity-classes.txt` (not
  in this branch's scope) needs a line each.
- Tests: `empty_tlas_fallback_defaults_off_on_native_windows_amd_and_honors_override` and
  `the_switch_reads_yes_and_no_words_only` (`rt.rs`), `copy_enhanced_barrier_defaults_off_on_amd_and_honors_override`
  (`host.rs`), `rdna4_caps_the_workers_at_four_unless_set` (`make.rs`),
  `rdna4_defaults_to_fsr_31_when_unset_while_allowing_explicit_opt_in` (`fsrfg.rs`),
  `the_unmake_shift_reset_is_on_unless_turned_off` (`descriptor/host.rs`), `element_view_end_guards_4gib_limit` and
  `safe_null_buffer_desc_resets_range_and_preserves_kind` (`byteviews.rs`), `a_value_set_gives_the_hook_work`
  (`fov.rs`). MiniXS's where it had one.
- Checks (MSVC, offline, locked, in `nvidia/cmac`): `cargo clippy --workspace --all-targets -- -D warnings` clean;
  `cargo test --workspace` passed (2,278 tests in 40 suites, none failed; cmac-gpu 919, cmac-hle 519);
  `cargo build --release -p cmac` built. The game was not run: the ports are untested on an AMD card.

## 2026-12-11: round 3, vodka v0.5.3 to v0.5.5

Branch `sync3/vodka`. Source: vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza-oss) `v0.5.2..v0.5.5`: cde79c7
(mirror makeup, larpcity/larp #3260 + #3261), 79a6612 (v0.5.3), 901ec6c (v0.5.4) and 8c65543 (v0.5.5). Every item
was compared with this tree by content. Fixes are on by default, as vodka has them. Speed and behaviour changes
sit behind a `CMAC_*` switch (vodka's name where it has one): on by default on an NVIDIA card where vodka has
them on, and **off on an AMD card**, as upstream's AMD release does not have them. The card is read by
`cmac-gpu` `hwinfo::amd_card` (the host device's adapter once it is made, else the first card DXGI lists), and
the switches by `hwinfo::on_unless_amd`: `0`/`off`/`false`/`no` turns one off, any other value on, unset leaves
the card's default, and each says once in the log how it stands. Nothing was run in the game.

Ported:

- **Borderless window 1 px short** (79a6612, its PR #196 by endcerro, vodka issue #207). `cmac-gpu` `host.rs`
  (`switch_borderless`, `Borderless::composed`; the `OVERSIZED_SWAPCHAIN` static is gone). `CMAC_NO_TEARING` and a
  swap chain larger than the monitor no longer make the borderless window 1 px short; only
  `CMAC_BORDERLESS_COMPOSED=1` does. A fix: on every card.
- **DLSS-G's out-of-VRAM warning** (901ec6c, vodka issue #205). `cmac-gpu` `slfg.rs` (the most frames read at the
  switch, and `after_present`). `slDLSSGGetState` returning `eWarnOutOfVRAM` (39) is a filled state, as
  `slDLSSGSetOptions` already took it: the most-frames count and the shown-frames count are read from it instead
  of falling back to one frame or skipping the present. A fix; no switch. Our Streamline backend only (opt-in).
- **Reflex paused while XeSS frame generation runs** (79a6612, vodka issue #224). `cmac-gpu` `reflex.rs`
  (`wanted_now`, `reflex_with_xefg`). XeSS FG runs its own XeLL pacer and doubles the presents; the driver's
  Reflex sleep is off while it is asked for. `CMAC_REFLEX_WITH_XEFG=1` keeps both. A fix: on by default (Reflex
  is an NVIDIA call, so nothing changes on AMD). The menu's status line is not changed (its text is an i18n key
  and the locale files are outside this port's paths).
- **Hide the pipelines banner** (8c65543, vodka issue #223). `cmac-gpu` `pipeline/make.rs`
  (`hide_pipeline_banner`). `CMAC_HIDE_PIPELINE_BANNER=1` keeps the progress banner off the screen; the hold and
  the making go on. Default off, the same on every card. No F1 row (no new strings).
- **Compile RAM guard** (901ec6c, vodka issue #239). `cmac-gpu` `pipeline/make.rs` (`compile_ram_guard`,
  `ram_guarded`, `waits_for_phys`, `avail_phys_bytes`, `wait_for_commit_headroom`). On a PC of more than 24 and
  up to 32 GiB at most 8 workers make pipelines at once (12 before; a number in `CMAC_PRELOAD_THREADS` and the
  like is not capped), and the workers past the first two also wait while the free physical memory is under
  2 GiB, until it is back over 3 GiB. Switch `CMAC_COMPILE_RAM_GUARD` (ours; vodka has it always on): on, **off
  on AMD**.
- **The commit wait ends with the bulk** (79a6612, its PR #209 by Ioneelll). `pipeline/make.rs`
  `wait_for_commit_headroom`: a worker waiting for commit headroom goes on once the hold and the render phases are
  over. Ours already waited before taking a pipeline (the deadlock half of that PR). A fix; no switch.
- **DirectStorage workers at normal priority** (79a6612, vodka issue #185). `cmac-hle` `modules/dstorage.rs`
  (`worker_priority`, `work`, the doc of `dstorage_workers_for`, the test). Unset, `CMAC_DSTORAGE_PRIORITY` is now
  normal (was below normal); `below` is the way back, `normal` stays normal. On every card, by the coordinator's
  word: the in-world one-second hitches had no pipeline work behind them while the card sat underused, and with
  the title's threads uncapped (`CMAC_TITLE_PRIORITY_MAX`) on 16 threads below-normal decompression can starve.
- **Alias-pool overlap limit** (79a6612, larpcity/larp #1816 by hasmangreg and ivorycrayon, vodka issue #215).
  `cmac-gpu` `poolheap.rs` (`One::bytes`/`spans`, the `allow` matrix in `lay_out`, `pack_one_order`,
  `pack_alias_heaps_within`, `alias_overlap_limit`, `allowed_overlap`). Two members that share a page overlap on
  the host by no more than the bytes they have in common on the title's pages, scaled to their host sizes: the
  bright red, blue and purple outlines along water's edges. The heaps may take a little more memory. Switch
  `CMAC_ALIAS_OVERLAP_LIMIT` (vodka's): on, **off on AMD**.
- **Oversized bottom levels in a slab** (79a6612, its PR #178 by Jaerin, vodka issue #158). `cmac-gpu` `rt.rs`
  (`Placement`, `needs_blas_slab`, `placed`, `built`, `copied`, `record_jobs`). A bottom level larger than the
  range the title gave it is built or copied into a range of a slab (as a prebuilt structure is; a top level's
  instances are turned into host addresses through the map) instead of being refused. With it: a copy checks
  its source was not replaced between the sizing and the record, holds both slab ranges until the list has run,
  an update goes only into the structure it updates, a slab range is reused for an update whatever its length,
  and a structure's size is its own, not its range's. A fix: on every card; `CMAC_BLAS_SLAB=0` (ours) refuses
  them as before.
- **Camera turn-rate limit removed** (79a6612, its issue #117; from SAS CNF CMAC LAUNCHER 1.4.2 by SASKOMANDO,
  GPL-3.0, 3c3ed03, via larpcity/larp #3362). `cmac-game` `hooks.rs` (`Hooks::turn_limit`, title+0x8752D4, a
  `ja rel32` made six nops, and its test) and `apps/cmac` `hooks.rs` `turn_limit`, called from `run.rs` after
  `first_person`. Fast turns keep full motion vectors (less ghosting in the upscaler and frame generation).
  `CMAC_TURN_LIMIT=1` keeps the limit, `=0` removes it; unset it is removed on NVIDIA and **kept on AMD**.
- **Raw mouse input on its own thread** (79a6612). New `cmac-hle` `modules/gameinput/mouse/raw_thread.rs`
  (thread `cmac-raw-mouse`: a message-only window, `RIDEV_INPUTSINK`, above normal priority); `mouse.rs`
  (`raw_thread_wanted`, `register_raw_mouse_inner` notes the window without registering it while the thread has
  the input, `add_raw_motion` taken out of the `WM_INPUT` arm unchanged, `raw_thread_input` counts a report only
  while the title's window has the mouse captured and the focus). The counts no longer wait for the title's
  once-a-frame message pump. Should the thread not start within half a second, the title's window is used as
  before. Never started in tests. Switch `CMAC_MOUSE_RAW_THREAD` (vodka's): on, **off on AMD**.
- **AtomicPair and the same-tick latch** (79a6612). `cmac-hle` `mousehook.rs`: the direct camera's counts are one
  `AtomicU64` (`AtomicPair`, so a report's dx and dy go to the same frame), and with `CMAC_MOUSE_RAW_THREAD` on a
  second camera of the same title tick gets the same motion up to 50 ms later (`share_latched`, with the tick
  from `ENGINE_TIME_MS`), as within 1.5 ms before. The stick path's two counters in `gameinput/mouse.rs` stay as
  they are (a split report only moves counts to the next poll there, through a smoothing filter, and the tests
  read those counters directly).
- **Camera look locked by the title** (8c65543, vodka's `mouselook.rs` `LOOK_LOCKED_BY_BLOCK`), fitted to our
  Darner look hook: `cmac-hle` `mousehook.rs` (`look_returned`, `camera_live`). When the title's look function
  runs with the look turned off on its block (`[block + 0x34c]` zero, or a zero look scale), no mouse motion is
  put on the camera and the mouse goes to the right stick for the minigame. A fix: on every card, no switch.
- **The title's language** (8c65543, its issue #231, after its PR #137 by megumiss). `cmac-hle`
  `modules/kernel.rs` (`GetUserDefaultLocaleName`, served for kernel32, kernelbase and the
  `api-ms-win-core-localization-*` API sets; `parse_game_language`, `game_language_override`,
  `write_locale_wide`, tests) and `modules/xpackage.rs` (`user_locale`, slot 0x58). `CMAC_GAME_LANGUAGE=<tag>`
  (`es-MX`, `zh-CN`, `fr-FR`...) is the locale the title is told. Unset (or `auto`/`default`/`system`):
  Windows' own answer as before, and the package runtime's user locale stays not implemented, where vodka
  answers Windows' locale there too (that would change the title with no switch set). Not the layer's own menu
  language (`CMAC_LANGUAGE`). Default off, the same on every card. No F1 row and no launcher field (no new
  strings; the launcher is not part of this port).
- **Warm manifest**: our `pipeline/manifest.rs` is upstream's, a superset of vodka's. Taken: its run-time
  switches (`CMAC_VSYNC`, `CMAC_WEATHER_FIX`, `CMAC_KEPT_MIPS_MB`, `CMAC_GAME_LANGUAGE`, `CMAC_HIDE_PIPELINE_BANNER`,
  `CMAC_MOUSE_RAW_THREAD`) and this round's (`CMAC_TURN_LIMIT`, `CMAC_REFLEX_WITH_XEFG`, `CMAC_COMPILE_RAM_GUARD`,
  `CMAC_ALIAS_OVERLAP_LIMIT`, `CMAC_BORDERLESS_COMPOSED`, `CMAC_DSTORAGE_PRIORITY`, `CMAC_BLAS_SLAB`) leave the
  manifest's identity, in a list of their own (`RUNTIME_ONLY_VODKA_ROUND3`) so the shared list merges as it is.

Already here (compared, nothing to change): the mirror makeup (cde79c7: compact pixel exports to the enabled
`SV_Target` rows and the bounded scalar table reads); upstream's #5461, #5464, #5466, #5470/#5122, #5473, #5488,
#5490, #5504, #5507 and #5522 (through the upstream and MiniXS rounds); startup worker scaling with
`CMAC_PRELOAD_THREADS`/`CMAC_PRELOAD_CPU`; the alias pool's heaps at high residency priority
(`CMAC_RESIDENCY_ALIAS_POOL`); `slDLSSGSetOptions` taking 39; the live F10 frame cap (upstream #3563's `set_cap`,
vodka #219); `RESULT_WARN_OUT_OF_VRAM` already 39; the KBM prompts (ours draws unbound right-stick prompts as
vector mouse icons already).

Left out, and why:

- vodka's `narrow_guarded_selects` dead-select fix (8c65543, the red smoke): the coordinator ports it.
- Async-compute graphics-only states and the Async Compute Queue toggle (79a6612): no host compute queue here
  (`computecheck.rs` reports only; the host's compute queue is a direct queue).
- Stuck-FG recovery and the two-frame `dlssg_rearm` split (79a6612, 8c65543): our Streamline backend has no
  watchdog or re-arm; DLSS-G goes through our NGX path by default.
- The RR moire fix (8c65543, `rr/convert.rs`, PR #242 by Jaerin): there is no ray reconstruction converter here.
- The XeSS `frame_generator = xess` ini fix (8c65543, #265): our frame generator choices are DLSS, FSR, MVFG and
  DittoSR (3 is MVFG); XeSS FG stays on `CMAC_XESS_FG`.
- 16:10 presets and the ultrawide changes (8c65543, PR #233 by SixEyedVixen): they rest on vodka's vendored
  ultrawide patcher's hosted mode (`start_at`, `settle`, `ui_size`, its options file) started from its
  `mods.rs`; ours is a different port of that mod (no options file, opt-in `CMAC_ULTRAWIDE`, no back-buffer
  budget hook to size), so the Resolution choices are left as they are.
- The control-enabled bit and the minigame right-stick list (8c65543, `native_actions.rs`): there is no such
  module here.
- Retired `.dxil` overrides (8c65543, #227): vodka's packaging; nothing ships them here.
- Never ported, by the brief: vodka's launcher and scripts (the launcher language, auto-minimize, the texture
  retention field, the pagefile check of 901ec6c), `apps/cmac/src/mods.rs` native mod loading, MFG-Unlocker
  detection (`CMAC_MFG_STREAMLINE_MOST`), OptiScaler, the winmm/dxgi proxies, `CMAC_HOST_NAME`, anything that
  downloads at run time.

Shader translation: nothing here changes what the translator emits (the mirror makeup was already in), so no
pipeline is translated or compiled again for this round.
Checks (MSVC, `--offline --locked`, in `nvidia\cmac`, `CARGO_BUILD_JOBS=4`): `cargo clippy --workspace --all-targets
-- -D warnings` clean; `cargo test --workspace` passed (40 suites, 2280 passed, 0 failed, 64 ignored; no flaky
test); `cargo build --release -p cmac` built. Nothing was run.

## 2026-12-11: round 3, ours: the clothing fix, the hitch report, CMAC on AMD as LarpCity's AMD release

(Later the same day this tree stopped playing on AMD cards at all: CMAC on an AMD card is now cmac's own AMD
release built in `amd/cmac` with our menus added, `amd/cmac-port-notes.md`. The tester's RX 9070 XT blacked out
both screens on this tree run in the "AMD mode" below. `AMD_AS_CMAC_AMD` was removed; the blob-queue line at its
end still holds for the NVIDIA preload.)

Branch `fix/amd-crash-clothing-hitches` (from `main` 559e32d), with the MiniXS and vodka sections above merged in.
The user's report of 2026-12-11: clothes (chains, shirts, hats) drawn deformed in some situations; an AMD tester's
CMAC run that hung the card; hitches of about a second in the world.

- **Clothing: `narrow_guarded_selects` no longer rewrites through a dead select** (`cmac-shader`
  `emit/bitcode/opt.rs`, the `SELECTS` pass). From vodka (skuza-oss/vodka, GPL-3.0-or-later) 8c65543 (v0.5.5, its
  #222, isolated by Heyguys34): values already dead give back the uses they hold before the backward walk, and a
  select no live code reads is skipped. Without it, rewriting a dead select changed an operand it shared with a
  live arm, so the live value came out wrong (vodka: red smoke and explosions; here the likely cause of the
  deformed clothing). Two tests: vodka's, changed to read its inputs through `dx.op.loadInput.i32` (through
  `bufferLoad` the interpreter reads zeroed memory, so the cases were all alike and it passed without the fix), and
  ours, which fails without the fix. A translator change: every shader is translated again once; pipelines whose
  DXIL is unchanged keep their blobs.
- **Hitch report** (`cmac-gpu` `stall.rs`, ours): a frame not done after 500 ms has what our threads wait for said
  at info level while it lasts (`hitch: a frame not done after ...`, the stall report's lines, without
  `stalls.log`), once a frame and for at most 60 frames a run. No switch: on with the stall watcher (`CMAC_STALL_S`
  not 0). The user's run had in-world frames of 0.8 to 1 s with no pipeline work and the card part idle, and
  nothing said what they waited for. "0 threads of ours noted a wait" points at the title's own threads (streaming).
  The DirectStorage workers at normal priority (vodka #185, in its section above) are the change made for them.
- **Pipeline worker caps, merged** (`cmac-gpu` `pipeline/make.rs`): MiniXS's RDNA 4 cap passed any count asked, and
  the launcher asks for `max` while it prepares the pipelines, so the cap would never have applied during the
  preload. Merged with vodka's compile RAM guard: both caps apply unless a number is asked (vodka's escape hatch).
- **The launcher's AMD mode** (`apps/mudskipper` `launcher/cmac.rs`, `AMD_AS_CMAC_AMD`): with an AMD card, CMAC
  starts with the switches of the NVIDIA-only fork ports that change what is sent to the card or how its memory,
  views and shaders are made set to their own off, and `CMAC_SHADER_OPT=0x7f` (upstream's AMD release's passes:
  DEAD to FIXED; vodka's translator passes off), `CMAC_D3D12_DRED=1` (a lost device names where each list
  stopped). larp-amd's fixes and upstream's own switches are left alone. The user: "cmac nvidia cannot run an amd
  card, cmac amd can". A switch typed in Extra wins. The launcher also sets `CMAC_PIPELINE_BLOB_QUEUE_MB=0` for
  its preload passes only: the 256 MB bound (vodka's) dropped a blob in the user's preload of 89,700 pipelines,
  and a dropped blob is compiled again in the game.

## 2026-12-11: round 3, upstream LarpCity (both mains to ddeceb8c / 4e2e51ad)

Checked against larpcity/larp (GPL-3.0-or-later) on 2026-12-11. Base: this tree's `nvidia\cmac` as of 559e32d,
which is the forge's `main` 0e2680dc (round 2 above) with `release/v1.3.1` 072601bb (#4870). New heads: the
forge's `main` ddeceb8c and GitHub's `main` 4e2e51ad, which is ddeceb8c plus one commit (#3522). Past 0e2680dc
that is 162 commits and 14 pull-request merges on the forge's `main`, among them #5804 (lysergia25, e04f8f0a),
which merges `release/v1.3.1` into `main`.

How: a real three-way merge, in a scratch clone of upstream. A branch at 0e2680dc got this tree's `nvidia\cmac`
as one commit (files that differed from upstream by line endings only were put back first). Then the forge's
`main` was merged into it, then GitHub's `main`. Whole-file conflicts (files both sides added, from the release
merge) were merged again with `git merge-file` on LF copies, with 072601bb as their base. Every conflict was
resolved by hand. Only the files the merge changed were copied back here, byte for byte, so every other file
keeps its bytes (the replacement shaders' bytes are part of cache keys). After the merge, every upstream commit's
added lines that upstream's `main` still has were checked against the result, line by line: what is missing is
written below, under "Done by hand" or "Left out". No `Cargo.toml` or `Cargo.lock` changed upstream in this
range, so no new crate was needed.

Taken (PR, author, commits):

- **AMD device removal and hangs.**
  - #3372 (larping-clanker; merge 11d75f2a; c7b642a4, 96a02bf9, ce38c9cf, 2544e5b0): the wait for the card is
    made one second at a time in every build, not one endless wait in a release build. A removed device ends
    the run with its reason; a long wait is logged after 10 s and every 60 s after; the synchronous submission
    wait is bounded the same way.
  - #5930 (Yahia Kemari, a06698e2, a rebuild of byburak3525's #3640): the dynamic descriptor ring finds a free
    run that lies across its search start. Before, it refused one while the ring had room.
  - #4123 (volkra, 98afe781, the fix of #3845): each thick 3D depth slab gets its whole mip chain again, as
    addrlib gives it.
  - #5401, #3169 and #3541 of the list for this round were in already (round 2).
- **Shader translator.** All of these are in as upstream wrote them (each one's lines checked); none of them
  changes `emit/bitcode/opt.rs`.
  - #5912 (vanya890, ca056094): `readfirstlane` with no lane in EXEC returned the upper half's lane 0.
  - #2096 (egemego, ddeceb8c): wave32 `lane_uniform` tracks the implicit destination VGPR reads; the DPP
    `row_mask` uses `console_lane`.
  - #5918 (Yahia Kemari, 2d9f0628, a rebuild of #4915): an inline float of a 64-bit operand is read as a double.
  - #2068 (YoshiNb, be8a6e74): operandless VOP1, and the VOP3 CMPX execution mask, decoded.
  - #5604 (jstBRA, ee93df2d): ballot extracts in conditional regions rewritten; `WAVE_READ_AT` wraps its lane
    mod 64.
  - #2088 (YoshiNb, 59c31ead): decode slots set up only as control flow reaches them.
  - #5601 (Christopher Pearce, 28560643): `CS_ShadowRenderTiledCascadesAlphaCB` keeps its whole-wave filter
    decision on NVIDIA.
  - #5603 (jstBRA, 9e7b1c3c): the structured `-O3` form of `191ecaed66eea3b1.compute.hlsl`, against the
    Blackwell ptxas out-of-memory failure (`STRUCTURED_O3_MAX_BYTES`).
  - #5378 (dtoasted, 7aca5240): `cmac-shader`'s tests link on hosts that are not Windows.
- **Stability, crashes, leaks and stutter (graphics).** #1485 global barriers deduplicated (eyyun, 17cbb1e7);
  #1025 `Held::retain` and the finals' allocations (SteamEngineAmur, d6310f96); #2776 descriptor list words packed
  in command-list scratch (Anon0ne, 717ed750, acb0cc33, 568f06e0); #3035 mip store trims once per title frame
  (Anon0ne, af15a7e6, 15b2254a); #3328 write-combined demand tracking (Assaf112, 70b35b72 to 4eab6e0c); #2676 the
  memory account at info when the card passes its budget (BeegSchmooze, 73e365cb to 36b2e01c); #2268 the
  overlay's upload pool (Kisanae, 2e5ab085, 3ddf94da, 9c8abfa4); #4974 pages past the directory offsets left
  unmapped (Saurabh Bhoir, bc1f1dbb); #1998 cached alias layouts checked against the resources (egemego, 5345a1c9);
  #2004 meshlet decode bounds and NaN/Inf vertices before BLAS builds (egemego, c5f9a1d1); #4620 pooled heap growth
  retried after a passing out-of-memory (cjt42554-crypto, f6c29944); #4927 the console prebuild call guarded
  (Saurabh Bhoir, de4ae5b4); #2891 pending descriptor work recorded while table entries are rebuilt (0nezer0,
  f558d4a7); #5409 a list's table constant fills checked at its close (SnakeD, ce8bda10); #5119 buffer objects'
  uploaded copies in the layer's card heaps (liam-mcelhaney122, 8e8c8aaf); #4448 the mip lock let go before
  upload memory is read (o w s, 13d9b4f1); #1945 the pipeline catalogs mapped, not copied (KelboLive, 0427db34;
  `CMAC_CATALOG_MMAP`); #2993 the warm start says whether it reuses blobs (KelboLive, 77482fb1); #5890, #5003,
  #5011 the warm manifest kept across the launchers' input knobs, `CMAC_DSP_REVERB`, `CMAC_SUBRENDER_WORKERS`
  and the input script's path (Yahia Kemari, ec83def5; Saurabh Bhoir, f882d559, 443a1fa7); #4925 the
  `preload_threads` setting (Saurabh Bhoir, f331b99e); #5891 every thread's stack at the first stall report
  (Yahia Kemari, b63acff4); #5894 compute roots of dropped indirect dispatches (Yahia Kemari, 512af788); #5120
  only presents the swap chain took counted (liam-mcelhaney122, cb8246a6); #4909 the frame line's copy time in
  nanoseconds (s3lverd, d471e943); #3000 GPU time by render phase under `CMAC_CARD_TIMES` (Juliano Laranjeira,
  f7a5e70d); #1812 streamed content given up, at info in every build (GreatJack12, aea0b5d9); #4409 frame
  generation's evicted kept inputs retired, and Streamline's per-present line under Wine quieted (chrisohearn,
  c682b660); #4681 the radar viewport with screen-edge layout (Assaf112, c4e236a2); #3004, #3010 fewer
  allocations (vanya890, 8bad4943, d166e2f1); #3756 FSR dispatch slots on the stack (Youness El Alami, d5d83e63);
  #5821 host tests skipped on a card the start refuses (lysergia25, 2e8eac1d); #3165 physical RAM in the F9 panel
  (vanya890, c0938a20).
- **System layer, loader and core.** #2144 memcheck, a checked reader of title memory for the input hooks
  (Nicolas Ferreira, fdec0c3f, 0d90d285, 2139d1b3, d48bc818, b011e16a); #2264 AVX2+FMA in the partitioned
  convolution (Kisanae, e902f10e); #4887 the host-abort line (Pavan Rikhi, 6a0612c0); #2314 the driver's shader
  heap size reported exactly (amazedturnip, dce9910b); #4359 title DLL import names kept inside the title folder
  (s3lverd, 1670208a); #2265, #3323, #5126 crash and stub-page checks (turnip, d8d21dec, 7d241d31;
  liam-mcelhaney122, 58f9c9c6); #3303, #5847 `CMAC_LOG`/`RUST_LOG` parse warnings and trimming (turnip, 67c88eae;
  RedactedMule, cdbdb3b8); #1274, #5876, #5848, #5856, #5853 padded and non-text switch values (skid, eff554d7;
  vanya890, 5993224a; RedactedMule, f8e92431, ae120169, 7f7f6c68); #3335 Agility SDK version (turnip, 0c18380f);
  #3517, #5863, #5914 DirectStorage bounds (turnip, ed1373a7; RedactedMule, 2e1e2055; Yahia Kemari, 9344c6e9);
  #3702, #4096, #3944, #4929, #3091 XG and XMem bounds and buffers (Assaf112, 095bf0e5, 8adda889, 6d3cdb61; Saurabh
  Bhoir, 39ae98e6; vanya890, fda23670); #3639 `..` on short virtual-drive paths (byburak3525, 0168450d); #3946,
  #5129, #4558, #3557 saves and storage (Youness El Alami, 64c7f0d3; liam-mcelhaney122, 944f5b59; cjt42554-crypto,
  b86ec277; turnip, 3a8ea84f); #4970, #2205 relaunch handle and the `WM_CLOSE` target (Saurabh Bhoir, 9f925240,
  85cebaae); #4222 manifest TitleId parsing (turnip, 7c263453); #2232 PE entry point check (turnip, 2b09866f);
  #3309 nvprofile query failures (turnip, 3370524b); #2783 the picture's window erased black (scratchyone,
  0a937028); #4486 repeated spatial endpoint warnings counted (Youness El Alami, ad3d6654); #2697 the recording
  threads' TLS cache (Bryan Valverde, c726e095); #5875 zip-logs takes the launcher's stderr file (vanya890,
  15cc1ce4); #5854 `CMAC_TRACY_WAIT` checked (RedactedMule, 213cf2c0); #3522 a process-unique temp name for
  `write_if_changed` (turnip, 4e2e51ad, GitHub's `main` only). Tests: #5722 (Assaf112, f9373ede), #1829 the switch
  registry (Daan, 3c89278c, 7fb6e54b, ea4fd37a), #3111 (turnip, d3df288f), #5855 (RedactedMule, 519e1a0b).
- **Input and the F10 menu.** #2228 (Mike, 984f8ded); #1262 seat probe states logged (vanya890, f071be55); #2702
  input script steps timed from when the title gets input (arthurbcanfild, 6f1211db); #2087 PlayStation pads keep
  their rumble slots (YoshiNb, ab5927c5); #2258 keyboard map routing and the Ctrl alias (Saurabh Bhoir, 38636f3d);
  #3562 the still cursor hidden in controller play (Samim D., 3e9fdb0d); #3189 the cursor clip put back (Jeff
  Mitchell, f4c3c8ab); #4215 the Default hint names the profile's key (Pedro Castro, bc1bccdb); #2756 the world
  map ring on ultrawide (Jean-François Morin, 3363f3ad); #2149 action names for the logs (Nicolas, 013fcd68);
  #2626 controls no longer revert after a rebind (Youness El Alami, 792dc65c); #2535 extra bindings kept in backups
  (Andper, b31fd01d); #3401 an invalid size variable no longer hides `CMAC_RESOLUTION` (turnip, ac7a3986); #3649
  session and total playtime (Youness El Alami, 8351b169); #5840, #5844, #5878 locale keys for a setting, the HUD
  placement choices and every start reason (RedactedMule, ad1d0288, 49351f92; vanya890, 8a363853); #5869 vehicle
  bindings of older Classic profiles (vanya890, d54186ec); #5872 an explicit 4K kept by `recommend` (vanya890,
  dc522b9b).
- **Docs.** #3608 exit `-805306369` is Windows ending a hung `cmac.exe` (BeegSchmooze, ed8d2d65); #4248 two
  signatures of `+0x2219650` (Youness El Alami, d3079367); #5728 checking extracted archives (Mert Bak, ca740a91);
  #5729 the loader's hint for the same (Mert Bak, 067066f2); #4809, #4152 keys in the controls page
  (bangforyourbuck-sudo, 690874fc, 8ed653cc); #3177 Steam Controller on Windows (Youness El Alami, d0508671);
  #2574 NVIDIA driver cache sizing (Youness El Alami, d62a65b6); #5730 the decoded cache's disk-space guard (Mert
  Bak, d2df6634); #1988, #1852 the nested `AGENTS.md` guides and `docs/agents/` (Tevan Carrell, 63fb3322; Pavan
  Rikhi, fe6457b6).
- **The release merge #5804** (lysergia25, e04f8f0a). Most of `release/v1.3.1` was here already from the
  release-line syncs (round 2 and before), so most of the merge changed nothing here. What it has beyond them
  came in, except what "Left out" names.

Done by hand (each with a dated comment where it is):

- **#3372** `cmac-gpu` `host.rs`: upstream's bounded wait takes the place of this tree's diagnostics-only 10 s
  line and the release build's endless wait. `CMAC_CARD_WAIT` (vodka b766927, off unless set) keeps its report
  and watchdog.
- **#5930** `descriptor/host.rs`: this tree searches the ring with vodka 468eb24's bitset (`DynamicSlots::take`,
  and slot by slot with `CMAC_DYNAMIC_BITSET=0`). Upstream fixed its own slot-by-slot search (`free_run`); here
  both of this tree's ways take upstream's second bound (`search_back`, from its `search_order`). `free_run`
  stays as a test-only reference, and a new test checks that both ways find what it finds, for every start and
  length on rings of 4 to 130 slots.
- **#4620** `heaps.rs`: the search moved from `take` to `Pool::request` as upstream; vodka 4880fc4's
  `empty_since` mark moved with it; upstream's test heaps carry the field.
- **#2676** `hostmem.rs`: `wanted` keeps `CMAC_MEMORY_EVERY_MS` (R2-B3). The short line's "over the budget" flag
  is its own (`SHORT_OVER`): with one flag for both, the short line hid every pass from the account. This tree's
  test module is `every_tests` beside upstream's `tests`.
- **#2268** `overlay.rs`: each place's upload is a pooled `Held`, in this tree's per-place recording.
- **#3000** `cardzones.rs`: the costs line still goes through `logged` (F2 recordings); the render-phase line is
  upstream's.
- **#1945** `pipeline/created.rs`: the mapped `Catalog` feeds this tree's parallel hashing (vodka 6d08b4d,
  `hash_containers`) in `shader_index_with`. `read_complete`, which upstream dropped, stays for MiniXS's reading
  back of one container (`CMAC_SHED_DXIL`). The test's `ListedRead` has the two new fields; its loop covers
  `most` 2 and 8.
- **#4925** `pipeline/make.rs`: this tree's memory-capped worker presets stay. `resolve_asked_workers` takes the
  variable first, then the `preload_threads` setting, both through this tree's `requested_workers`, so a named
  mode from the setting is capped by memory as the variable's is. Upstream's `asked_workers` is not taken; its
  tests are adapted (one more: `max` on 15 GB gives 4 and 4).
- **#2993**, **#2702** `make.rs`: the warm-start line and the input script's hold release fit this tree's
  `started`/`warm_at` and `end_hold`.
- **#5890** `manifest.rs`: `RUNTIME_ONLY` is this tree's names plus #5890's five (43).
- **#5891** `stall.rs`: the first report dumps the stacks, as upstream now has it, unless vodka's
  `CMAC_STALL_STACKS_FIRST=0` keeps them for the second; the second always dumps (`stack_reason_at`, with
  upstream's test on it).
- **#1998** `texture.rs`: the staleness check covers both kinds of this tree's alias plan (`AliasPlan::Direct`
  from vodka, and `Through`); a stale plan is dropped and logged, so a `CopyResource` is never made between
  textures that no longer match. Upstream's tests are at the end of the file.
- **#2004** `rt.rs`: `POSITIONS_ROOT` and the meshlet bounds tests beside this tree's pool tests.
- **#5603** `191ecaed66eea3b1.compute.hlsl`: upstream's structured form, with vodka efcd2ae's
  `CMAC_TILE_LIST_UINT` build carried over (the unsigned tile list, the atomic marks).
- **#5601** `by_hash.rs`: `rule_for_host` (upstream's NVIDIA rule) before this tree's `rule_with` (the SSR pre
  passes).
- **#2626**, **#2535** `settings/extra.rs`, `settings/look.rs`: the controls store and `selection` are upstream's;
  this tree's F1 side card reads `selection` (a sensitivity between the presets shows as it is). `look.rs`'s
  tests module is `pub(super)` for `share`'s tests. This tree's test of #4570 checks `selection` now.
- **#3649** `settings/menu.rs`: the playtime line shows on the classic panel only, and only once `menu.playtime`
  is in the catalogue. The side card's painter (`mudskipper_menu`) has no place for it and is not changed here.
  The menu is drawn again when the playtime's minute turns; the Performance tab still once a second.
- **#5844** `settings.rs`: `display_choice` falls back to the English text when a key is not in the catalogue.
- **#5878** `settings/file.rs`: a start reason whose key is not in the catalogue shows its English sentence, not
  the key. Upstream's test passes over this tree's own two reasons (the translated screen effects and the code
  patches), which have no catalogue sentence.
- **#3401** `settings.rs`: `env_with` with upstream's fall-through, which also takes this tree's
  `CMAC_RESOLUTION_ANY` sizes (`any_size`). The warning keeps this tree's wording (upstream lists the values with
  the release line's `env_values`, which is not here).
- **#3557** `xgamesave.rs`: `read_blob` with MiniXS's retries of passing file errors.
- **#1262** `vehicle.rs`: the seat probe's reasons and handles, with this tree's bicycle seat (`Seat::Rider`).
- **#2228** `gameinput.rs`: both doc texts of `host()`.
- **#2697** `subrender.rs`: upstream's tests join this tree's module; one `*` before an auto-deref dropped for
  clippy.
- **#5848** `sparse.rs`: upstream's `wine_no_sparse` test beside this tree's.
- **#4409** `slfg.rs`: the kept inputs and the Wine log line are in; the release line's #4478 count of frames
  frame generation did not show is out (below).
- **#5120** `overlay/perf.rs`: its test-only `presents` is this tree's `presents` already.
- **The release merge** `host.rs`: two commit-line tests it brings a second time are not taken twice.
- Test modules moved to the end of their files for clippy (`items_after_test_module`): #5854 `cmac-tracy`,
  #1274 `capture.rs`, #1998 `texture.rs`, #4222 `runtime.rs`. Two `is_multiple_of` and one `slice::from_ref` in
  upstream's tests (#2004, #1945), and `..` in #1945's `ListedRead` pattern, for the same reason.
- `dstorage/store.rs` (#3517's test) names its fake file `wrap.bin`, and `.gitignore` leaves out the game
  archive pattern: no file kind of the title is named.
- Docs: `troubleshooting-and-crashes.md` takes #3608's row, #4248's second signature (this tree's Series S entry
  is the first), and #5728's check worded without the game's file names. `environment-variables.md` takes the
  `preload_threads` setting (#4925), `CMAC_CATALOG_MMAP` (#1945), `CMAC_SUBRENDER_WORKERS` (#5003, with this
  tree's `CMAC_SMALL_CPU` note) and the input script's manifest note (#5011). `faq.md` keeps this tree's
  numbering; its playtime line says it is the classic panel's. `controls-and-input.md` and
  `setup-and-quickstart.md` keep this tree's text where they conflicted.

Left out:

- Tools, CI, Linux and Nix: `tools/` (#5290, #5307, #5842, #5837, #5845, #3829, #3037, #5870), CI (#5811,
  #5899), the Linux scripts, Nix flake and `docs/linux.md` (#5806), `SECURITY.md` (#5025) and the `CLAUDE.md`
  of #1852 (the `AGENTS.md` guides are in).
- On the list of things not to port: #4478 of the release line (OptiScaler and MFG Unlocker use and their
  detection: `fgtools.rs`, `mfg.rs`, the frame-generation count that rests on them, the F10 row,
  `docs/frame-generation.md` and the MFG Unlocker docs); #2209 (`winmm` classification for mods); #3360 (shared
  mod folders on Proton). `mods.rs` and the README stay this tree's.
- Docs for packages and tools this tree's players do not use: #5727 (the rc.3 `user.env` notes) and #4673 (a
  third-party launcher).
- The release line's HDR rows (settings, F10 and their variables' docs): this tree has its own HDR from Darner.
  The release line's texture-detail lines by card size in `recommend`: nothing lowers textures by card size here
  (2026-12-08). Its first-start offer of recommended settings: this tree's `recommend --json`/`--now` (above) stays
  as it is.
- #2220 (gaoxin, d85f89c8): the F9 panel's VRAM target and remaining budget. This tree's VRAM row is its own (use
  and budget with a bar), with no target row to label.
- Credit lines of the weather module that name the game.
- The root catalogues (`locales\*.json`, outside `nvidia\cmac`) are not changed here. The new keys the merged code
  reads (`menu.choice.centered`, `menu.choice.screen_edges`, `menu.playtime`, and four start reasons) are in a
  separate patch with upstream's words in every language this repository has (choice names with a capital, as
  the others). Until it is applied the code shows English or nothing (above), and #5878's test
  `every_start_reason_in_the_table_has_a_localised_sentence` fails (the weather fix's and the local shadows'
  reasons have no sentence).

New switches: `CMAC_CATALOG_MMAP` (#1945, on; `0` copies the catalogs as before) and the `preload_threads` setting
(#4925). Names only tests read: `CMAC_TEST_F10_CONTROLS_CHILD` (#2626), `CMAC_SYNTHETIC_CATALOG_MMAP` (#1945),
`CMAC_SWITCH_TEST_EXPECT_DRED`, `CMAC_SWITCH_TEST_EXPECT_NAMES`, `CMAC_SWITCH_TEST_WARN_CASE` (#5848, #5856), and
the switch registry test's samples (`CMAC_DLC`, `CMAC_FOO`, `CMAC_FOO_BAR`, `CMAC_KEPT`, `CMAC_A`, `CMAC_B`;
#1829). `docs/parity-classes.txt` (not changed here) has a line for none of them yet.

The switch registry test (#1829) holds every name in `docs/environment-variables.md` to a mention in this tree's
code. It found two rows of this tree's: the display refresh row (read nowhere; dropped) and the name of upstream's
switch for keeping the title's TAA in this tree's `CMAC_SKIP_GAME_TAA` row (no such switch here; reworded).

Checks (MSVC, offline, locked, in `nvidia\cmac`): `cargo clippy --workspace --all-targets -- -D warnings` clean;
`cargo build --release -p cmac` built; `cargo test --workspace --no-fail-fast` passed but for #5878's
`every_start_reason_in_the_table_has_a_localised_sentence`, which needs the catalogue patch. With that patch's
catalogues, in a scratch copy, `cargo test -p cmac-core -p cmac-game -p cmac-hle --lib` passed (57, 97, 600).

## 2026-12-11: round 3 upstream sync merged into this tree, and round 4, upstream LarpCity to e2123dc7

**Round 3 into this tree.** The round 3 upstream sync (the section above) was made in a worktree from 559e32d,
beside the MiniXS and vodka round 3 ports and this tree's own fixes (the clothing fix in `opt.rs`, the hitch
report). Each file it changed was merged here three ways: this tree's file, 559e32d's, and the worktree's; a file
this tree had not changed was copied. Conflicts, each kept on both sides:

- `cmac-gpu` `pipeline/manifest.rs`: `RUNTIME_ONLY` has MiniXS's five names and upstream #5890's five (48 in
  all); vodka's round 3 list stays a list of its own.
- `cmac-gpu` `stall.rs`: upstream's typed `said` (`0u32`) with the hitch report's state beside it.
- `cmac-game` `hooks.rs`, `cmac-hle` `mousehook.rs`, `cmac-hle` `modules/kernel.rs`: the test modules have vodka's
  tests and upstream's (render phases, HUD names, `host_abort_line`) side by side.
- This notes file: both 2026-12-11 sections.
- The root catalogues: the round 3 catalogue patch is applied (seven keys the merged code reads, in all nine
  languages). The ten launcher keys changed here today are as they were.
- `docs/parity-classes.txt`: a line for `CMAC_CATALOG_MMAP` (#1945) and for the names only tests read
  (`CMAC_SYNTHETIC_CATALOG_MMAP`, `CMAC_TEST_F10_CONTROLS_CHILD`, `CMAC_SWITCH_TEST_EXPECT_NAMES`,
  `CMAC_SWITCH_TEST_WARN_CASE`, and the switch registry test's `CMAC_DLC`, `CMAC_FOO`, `CMAC_FOO_BAR`,
  `CMAC_KEPT`); `docs/parity-matrix.md` written again by `cargo xtask switches --parity`.

**Round 4.** Checked against larpcity/larp (GPL-3.0-or-later) on 2026-12-11: the forge's `main` and GitHub's `main`
are both e2123dc7, 16 commits past 4e2e51ad (round 3's GitHub head). Each file the taken commits change was merged
three ways: this tree's file, 4e2e51ad's, and e2123dc7's (for `docs/environment-variables.md`, 4e2e51ad's with
#5952's change only, as #2273 is left out). `opt.rs` would not line up that way (this tree's is three times
upstream's, with the vodka passes), so #5929's patch was applied to it hunk by hunk.

Taken:

- **#1642** (ebd92b72): a pipeline already dropped in this frame by the wait budget (`CMAC_PIPELINE_WAIT_MS`)
  returns at once (`SkipInFlight`) instead of escalating into a same-frame full wait or an inline compile; the
  guard is the frame of the last drop (`dropped_frame`) in place of a flag; `peek` for the draw paths that must
  not queue or wait (`draw.rs`, `hudless.rs`, `list.rs`, `pipeline.rs`, `pipeline/make.rs`).
- **#3327** (1c272a7d): the manifest's `SizeMB` saturates into the storage size instead of wrapping.
- **#4276** (9ca2288e): a pad keeps the map cursor until the mouse is used on purpose (4 counts or more, a click,
  the wheel); synthetic stationary mouse moves are ignored (`mapmouse.rs`, `gameinput.rs`, `gameinput/mouse.rs`).
- **#5945** (99fc252f): the bindings are read by each control's key with its other spellings from `CONTROLS`, in
  one order shared by the runtime and the F10 backup (`gameinput/mouse.rs`, `settings/share.rs`'s tests).
- **#5929** (5a5ff148): flipped comparisons (`b > a`, `a < b`) are one value for `merge` and for the dominated
  facts; `learn` resolves the replacements as it walks.
- **#4764** (79781057): the AVX2/BMI2 BCPack decoder, picked at run time, with the first decoder kept for the tests
  (`bcpack.rs`, `bcpack/avx2.rs`, `bcpack/bc7_fast.rs`, `bcpack/reference.rs`).
- **#5956** (938a268f): an SSE2 path for the shadow copies' changed runs on processors without AVX2.
- **#5948** (e2123dc7): the view-heap probe logs its HRESULT.
- **#3293** (316c125b): the preferred UI languages are asked again when the list grows between the two calls.
- **#5925** (fc99aeea): `cmac nv-profile` can isolate NVIDIA's DXCache folder (`--isolate-dxcache`,
  `--dxcache-dir`) and cap its size (`--dxcache-mb`), all opt-in; it no longer changes another program's NVIDIA
  profile unless `--allow-existing-profile` is given.
- **#5952** (88c6e169): `cmac config` also shows the compiled pipeline folder and what chose it.

Done by hand:

- `pipeline/make.rs` `ready`: #1642's re-check after `start` and its `run_budgeted_wait`, with this tree's
  `start(.., false)`, the culling chain's full wait (`CMAC_CULL_FIRST`) and the give-up rule
  (`CMAC_PIPELINE_WAIT_MOST_S`) inside it. `run_budgeted_wait` keeps upstream's eight arguments
  (`allow(clippy::too_many_arguments)`).
- `gameinput/mouse.rs`: #4276's motion check is in `add_raw_motion`, which the title's window and vodka's raw input
  thread both call (upstream has it in the `WM_INPUT` arm). #5945's bindings replace this tree's lists of
  spellings. The tests' lock is upstream's `INPUT_TEST_LOCK`, shared with `mapmouse`'s tests.
- `bcpack/bc7_fast.rs`: the rotation through this tree's `rotation`, so `CMAC_BC7_ROTATION_FIX=1` holds on the fast
  BC7 path too. `bcpack.rs` keeps the rotation fix's test beside upstream's. Two doc comments of #4764 changed for
  clippy (an empty line after one, one over nothing).
- `runtime.rs`: #3327's test module after #4222's, both at the end.
- `opt.rs`: `canonical_cmp` after vodka's `Tree` helpers; the facts walk calls `learn` with the replacements;
  vodka's `learn_or_pairs` and its `DescriptorKey` (for `PLACE` and `HOIST`) are as they were, as upstream changes
  only `merge`'s keys and the facts. `narrow_guarded_selects` and its two tests are unchanged.
- `nvprofile.rs`: the DXCache settings are on a line of their own after the heap's. Upstream puts them on the heap's
  line, which the Mudskipper launcher reads (`heap_in`): an unset DXCache folder's "not set" there would read as
  the driver's 512 MiB heap.
- `shadow.rs`: one `vec!` in #5956's test made an array, for clippy.
- `docs/environment-variables.md`: #5952's rows.

Left out: #2273 (Unix data folder), #2608 (CI), #3316 (`winmm` mod host path: mods are not ported), #5927 (release
process in `AGENTS.md`), #5864 (cmac's own German catalogue; this tree uses the root catalogues, and all 28 keys it
translates are in them already, so no key was added).

No new switch in round 4 (the names in #4764's tests were there before).
Checks (MSVC, offline, locked, `CARGO_BUILD_JOBS=8`, in `nvidia\cmac` with its own `target`): `cargo clippy
--workspace --all-targets -- -D warnings` clean (after four clippy fixes in upstream code: #4764's two doc comments,
#1642's argument count, #5956's `vec!`, #3327's `u64::MAX &`); `cargo test --workspace --no-fail-fast` passed, every
test binary (cmac 166, cmac-core 65, cmac-formats 87, cmac-game 98, cmac-gpu 1031, cmac-hle 614, cmac-loader 113,
cmac-shader 341 and its test files, the rest), among them the clothing fix's two `narrow_guarded_selects` tests and
#5929's four; `cargo build --release -p cmac` built, with `target\shader-replace` compiled again for the changed
`191ecaed66eea3b1` source. In the repository root: `cargo test -p xtask` passed (12) after the parity classes
above, and `cargo xtask switches --parity` wrote `docs/parity-matrix.md` (1383 rows).

## 2026-12-11: MiniXS v2.1.3-rc.1

Source: MiniXS (Androtim/MiniXS, GPL-3.0-or-later, by Androtim and its contributors), tag `v2.1.3-rc.1`, c057e8c
("multi-CCD/hybrid CPU offload, Streamline FG HUD readout & upstream #4927/#5011", its #608; co-authored by
CaullenOmdahl and ramon-victor). Round 3 above took MiniXS to bd01c3c, which is also the tag `v2.1.2`, so c057e8c is
the only new commit. Every file it changes was read against this tree. Every change carries a comment dated
2026-12-11 naming MiniXS and c057e8c. MiniXS says the release does not change the shader cache; nothing here
changes what the translator emits either, so no pipeline is translated or compiled again.

### Taken

- **`CMAC_CORES=ccd0`** (`cmac-hle` `modules/placement.rs`: `Mode::Ccd0`, `ccd0_of`, `one_cache_mask`, `better`
  now takes the process's processors). MiniXS's own, for its issue #607 (CaullenOmdahl). As `fast`, but where the
  largest third-level caches are alike over several core complexes (a Ryzen with two complexes and no stacked
  cache), one complex is taken whatever its size: the one with the most of the process's processors, the
  lowest-numbered at a tie (MiniXS's `plan_masks`). A new word of an existing switch, used only when typed, so
  nothing changes by default. Read with the caches whatever `CMAC_CACHE_CORES` says (the word asks for one cache).
- **`CMAC_CORES_BG`** (new switch, **off**; `1`/`on`/`true`/`yes` turns it on; on in MiniXS). With `CMAC_CORES`
  `fast` or `ccd0` binding the title's threads and at least 4 of the process's processors left over (Intel's
  E-cores, a Ryzen's second complex; MiniXS's `MIN_BACKGROUND_THREADS`), the layer's heavy background workers are
  bound to those: the pipeline workers kept for play, the pipeline blob writer and the DirectStorage workers.
  `cmac-hle` `placement.rs` (`Plan`, `plan`, `background_of`, `cores_bg`, `bind_mask`, `background_thread`,
  `Side::Background`, the diagnostics report's fourth count), `modules/dstorage.rs` (each worker calls
  `placement::background_thread` first); `cmac-gpu` new `thread_hooks.rs` (`on_background_thread`, MiniXS's whole
  pattern beside `on_frame_thread`), `lib.rs` (the module and its export), `pipeline/blobs.rs` (the writer),
  `pipeline/make.rs` (`offload_worker`, called in `spawn_worker`'s loop). Off by default, the parity rule: it is
  a change of where threads run, not a fix, and the DirectStorage workers stream the world, so on slow cores they
  may stream it later (the in-world hitches of round 3 were streaming waits). Off, nothing is registered and
  every hook returns at once (`background_thread` reads the switch first, so a test that starts a DirectStorage
  worker asks the host nothing). With `CMAC_TITLE_SLOW_CORES=2` on an Intel hybrid the title's job workers share
  those cores with them.
  - Differs from MiniXS: MiniXS binds its in-world pipeline workers as they start (outside a preload). Here a
    worker kept for play (index under the steady count) moves once the bulk is made (the menu's hold and the
    render phases, `bulk_building`), looked at as it takes its next pipeline, so the menu's hold keeps every core
    for the bulk as MiniXS keeps its preload bursts; the hold's extra workers leave and never move; a preload run
    (`CMAC_PRELOAD`, and the preload before the title) moves none. A worker does not move back.
  - Not here to bind: MiniXS's cache pruner (`cacheprune.rs`, this tree has none) and its separate catalog
    writer thread (this tree saves the list on the one blob writer).
- **The shown frame rate with any frame generation** (no switch; a display fix). MiniXS's F9 HUD readout of
  Streamline's DLSS-G (`compute_shown_fg_fps`). This tree's F9 panel already multiplied the title's rate by
  Streamline's and XeSS's shown frames (`overlay/perf.rs` `generation`), and is unchanged. The F1 performance
  page (`perfpage.rs`: the "presented" rate and the frame generation line), the recording's per-second line
  (`record.rs`) and the frame generation text of the specs panel and the recording's header (`specs.rs`
  `generation_text`) read our own frame generation only, so with DLSS-G through Streamline or XeSS's they said
  "off" and showed no shown rate. They now read `perf::generation` through one rule, `perf::shown_fg_fps`:
  through Streamline's or XeSS's swap chain the title's rate times the frames shown for each, with ours the rate
  of our presents; nothing while none is generated. For our own frame generation the text and the rates are as
  before. No new strings; `crates/mudskipper-menu` and the locales are not touched.
- **Warm manifest** (`cmac-gpu` `pipeline/manifest.rs`, `RUNTIME_ONLY_MINIXS_213`): `CMAC_CORES` and
  `CMAC_CORES_BG` leave the manifest's identity, as in MiniXS's list (in a list of their own so the shared list
  merges as it is). `CMAC_CORES` was in the identity here, so a run that sets it saves the manifest once anew.
- Docs: `docs/environment-variables.md` has rows for `CMAC_CORES` (none before) and `CMAC_CORES_BG`.

### Already here, or left to the upstream pass

- `CMAC_CORES=fast` taking the first complex of two alike when it has the console's 14 processors (MiniXS's
  "fixes symmetric dual-CCD Ryzen pinning"): already here as upstream's `largest_cache_mask` (R5-3 merge,
  2026-12-07). MiniXS's version picks by the process's processors rather than the lowest number; the same on a
  PC whose processors are all the process's, so `fast` is left as upstream has it.
- larpcity/larp #4927 (de4ae5b, `bvh.rs`: the console prebuild call guarded when nothing is bound, a null `info`
  written safely, an empty packed index buffer sized without the format's maximum) and #5011 (443a1fa,
  `CMAC_INPUT_SCRIPT` out of the warm manifest's identity, its docs row): both are in upstream `main` before
  e2123dc7, which the upstream pass running now merges; not ported here so they are not taken twice. #5011's
  `CMAC_INPUT_SCRIPT` is in this tree's runtime-only list already; this tree's `packed_indices_len` already
  stands apart (from an earlier upstream merge) without #4927's empty-buffer case and its two guards.
- `CMAC_MOUSE_RAW_THREAD` as runtime-only (MiniXS's list): already in `RUNTIME_ONLY_VODKA_ROUND3`.

### Left out

- MiniXS's `NOTICE` entry (#46) and README: its own credits; this section names the sources.
- Nothing in c057e8c touches mod loaders, proxies, downloads, texture budgets by card size or Darner's lighting.

### Notes

- New switch: `CMAC_CORES_BG` (no Mudskipper twin; `docs/parity-classes.txt` in the main tree needs a line). New
  word: `ccd0` for `CMAC_CORES`, whose line there names its counterparts already.
- Tests: `ccd0_takes_one_complex_and_the_background_takes_the_rest` (`placement.rs`, MiniXS's ten topologies on
  this tree's pieces), `ccd0` in `cores_mode_reads_each_word_whatever_its_case`,
  `only_workers_kept_for_play_move_to_the_spare_cores_after_the_bulk` (`make.rs`, MiniXS's with the bulk),
  `shown_fg_fps_covers_streamline_xess_and_ours` (`perf.rs`, MiniXS's on this tree's counts), and the manifest's
  `runtime_knobs_never_name_a_description_input` over the new list.
- Checks (MSVC, `--offline --locked`, in `nvidia\cmac`, `CARGO_BUILD_JOBS=6`): `cargo clippy --workspace
  --all-targets -- -D warnings` clean; `cargo test --workspace` passed (40 suites, 2,294 passed, 0 failed, 64
  ignored); `cargo build --release -p cmac` built. Nothing was run in the game; `CMAC_CORES_BG` and `ccd0` are
  untested on a hybrid or two-complex processor.
- Merged into this tree on 2026-12-11 after the round 4 upstream pass (each file three ways: this tree's, the snapshot's base and its result); only this notes file conflicted (both sections kept). `docs/parity-classes.txt` has `CMAC_CORES_BG`, the `ccd0` word on the `CMAC_CORES` line, and `CMAC_CORESX` (the manifest test's longer name).

## 2026-12-11: round 5, speed against LarpCity's main build

The user (RTX 5070 Ti 16 GB, Ryzen 7 9800X3D, 31 GB) finds LarpCity's main build (larpcity/larp) running better
than CMAC. Worktree `perf-stock`, base 4ebd28c; compared with LarpCity `forge/main` e2123dc7 (this tree's last
upstream base). Nothing was run in the game.

### Evidence

- No log of LarpCity's own build is on this PC (searched the game material folder on the desktop, Downloads,
  `%LOCALAPPDATA%`, `%APPDATA%`, the top of `D:\` and the game's folder; the only other cmac is the launcher's
  own). So the comparison is ours against ours over time, and the code against LarpCity's.
- The user's last run (CMAC e1e10cb, 21:33 to 21:54, 1440p output, DLSS quality, so 1707x960 rendered):
  uncapped and without frame generation, in the world 34 to 46 fps (session watch's minutes 3 to 12: 44.4,
  45.6, 36.2, 37.7, 41.0, 44.8, 34.6, 38.8, 34.0, 37.9), 7,000 to 11,000 draws a frame, preparing 3 to 6 ms a
  frame, the card 94 to 100% busy (the card clock's "nothing of ours queued" share), 0.0 to 0.4 ms a frame
  waiting for the GPU, Reflex sleeping 6 to 19 ms before each game tick. The card is the limit, not the
  processor or the submitting thread.
- From minute 13 frame generation (DLSS-G, 2x) was on with the F1 cap at 60: 25.4 to 30.2 fps rendered, 1.7 to
  5.8 ms a frame waiting for the GPU. The next start's log says "frame interval: the cap counts the frames
  shown, so the title's are held to it over 2 interval=33.333ms": the title was held at 30.
- The runs of 9 and 10 December (cap 60, 2x): 30.0 fps rendered in every minute (26.3 to 31.8), the card only 63
  to 89% busy: held by the cap, not the card.
- Start: the runs up to 03:20 on 11 December had every queued pipeline made 21 to 27 s after the workers
  started (`manifest_skipped` about 81,900); the three from 16:43 on (v1.3.1's launcher) took 71 to 83 s
  (`manifest_skipped=0`, 92 to 115 s of translating). Every one of those starts logged "pipeline warm manifest: made under another build, driver or
  another setting a pipeline depends on; not used, written anew", and the launcher's preload pass logged the
  same: each threw the other's away. The same starts also logged the compile RAM guard holding the workers
  past the first two (free memory 784, 903 and 1,654 MB, under its 2 GiB) and 8 workers where there were 12.

### Ranked suspected costs

1. The frame-rate cap with frame generation (ours since 2026-12-08, the user's word: "if the cap is 60 and
   frame gen is on 2x then we can only get 30 real and rest fake"). LarpCity's cap holds only the title's own
   frames (30, 40 or 60; no uncapped): 60 with 2x renders up to 60 and shows up to 120. CMAC at the same F1
   values renders at most 30 and shows 60. On this PC (about 40 fps rendered when the card is the limit)
   LarpCity would show about 80 where CMAC shows 60, and CMAC's own counter reads 30. Not changed (the
   user's rule); to match LarpCity, choose a cap twice as high (120 with 2x) or uncapped in F1.
2. Pipelines at the start (fixed here): the warm manifest was thrown away on every start since v1.3.1 (below).
3. The compile RAM guard (vodka 901ec6c, on by default except on AMD): on this PC it caps the workers at 8 (was
   12) and holds all but two while less than 2 GiB of memory is free, which this PC had at every start since
   it came in. Likely most of the rest of the start's 71 to 83 s. Only while the bulk is made (`bulk_building`),
   not in play. A default change only (`CMAC_COMPILE_RAM_GUARD=0` in the launcher's Extra): for the user.
4. DLSS frame generation's own card time: with it on, the card limited the frame at 25 to 28 fps in places
   under the 30 cap (1.7 to 5.8 ms a frame waiting for the GPU). The same in LarpCity; protected (DLSS-G stays
   NVIDIA's generator).
5. Darner's green-speck scrub (`CMAC_LIGHT_AMBIENT_CHROMA_SCRUB=1`, set by the launcher): one compute pass over
   the diffuse resolve each frame with rays on, not in LarpCity's default. Small; protected.
6. Memory: 0.8 to 1.7 GB of the 31 GB free at each start, the process at 23 GB of commit in play. Paging
   would show as hitches, not as a lower rate. Worth closing other programs before a comparison.

### What else was compared (no cost found)

- What the launcher hands cmac (`apps/mudskipper/src/launcher/cmac.rs` `cmac_env`) against LarpCity's own
  recommendation for a 16 GB RTX 50 card (`recommend.rs`: Series X, 1440p, DLSS quality, 2x): the same, plus
  `shadow_soft_shadows` low (the title's high: cheaper) and the console's own RT shadow levels (protected).
  `graphics_preset=console` changes no value the title has.
- DLSS preset, Reflex, the TAA skip (off in both), `CMAC_ANISO` / `CMAC_MIP_BIAS` (off), sharpening (off), the
  shadow atlas layout (a bit layout, no extra work), `CMAC_SEND_BAR`, `CMAC_CARD_WAIT`, `CMAC_POP_WATCH` (off).
- The card work added beside LarpCity's: Darner's passes (`light.rs`; the stand-in does not run with rays on
  and no band), F2's pictures (only while taking), the pop watch (off), and vodka's eight new replacement
  shaders (faster rewrites of translated shaders). The overlays and the performance panel do nothing while
  hidden (one flag at the present; the sampler returns at once).
- The translator: vodka's `CMAC_F16_NATIVE` (19 to 24 operations a narrowing where LarpCity's emulation takes
  43) and the other translator ports are faster or the same by construction; no measurement without the game.
- `CMAC_SIM_STEP` (ours, on): LarpCity uncapped has no such row; its cap of 60 gives the same 16.7 ms step.

### Changed

- `crates/cmac-gpu/src/pipeline/manifest.rs`: `CMAC_PIPELINE_BLOB_QUEUE_MB` (the bound on the blob writer's
  queue, vodka 9ce1d88) is runtime-only for the warm manifest (`RUNTIME_ONLY_ROUND5`, kept apart so the other
  lists merge as they are). The Mudskipper launcher sets it to 0 for its preload passes only (v1.3.1), so the
  pass and the game each discarded the other's manifest and the game described every listed pipeline again.
  The bound says how many bytes of finished blobs may wait for the disk, never what a pipeline is described
  as, and a pipeline the manifest passes over still has its blob checked on disk. No switch: it only stops a
  switch that changes nothing in a description from discarding the manifest. Test:
  `the_launchers_preload_pass_and_its_game_share_the_manifest`; `runtime_knobs_never_name_a_description_input`
  covers the new list.

### Left for the user's word

- The cap counting the frames shown (item 1): kept; choose 120 or uncapped with 2x for LarpCity's behaviour.
- `CMAC_COMPILE_RAM_GUARD` (item 3): on by default; `=0` gives back 12 workers and no wait on this PC's starts,
  at the risk of paging on a PC whose memory really runs out.

## 2026-12-11: round 5, vodka speed gap

Branch `wip/perf-vodka` (from 4ebd28c). The question: the user's RTX 5070 Ti / Ryzen 7 9800X3D runs vodka (skuza-oss/vodka,
GPL-3.0-or-later, by skuza-oss) v0.5.5 (8c65543) noticeably faster than this tree. Every speed-related difference was
compared by content: vodka's `CMAC_*` names against ours (vodka 250, ours 526; 44 of vodka's are not here, most of them
features or never-port items), vodka's own "Default ON in VODKA" switches, its launcher's defaults
(`launcher/src-tauri/src/process.rs` and `config.rs` at v0.5.5), and the "left out" lists of vodka rounds 1 to 3. Nothing
was run in the game.

### Ported (on by default on an NVIDIA card where vodka has it on, off on an AMD card)

- **Deferred command lists on by default on NVIDIA** (`CMAC_DEFER_LISTS`). Source: larpcity/larp #3863 (Jonas G.
  Morsch; happyrain01's lock per table) as vodka carries it (a6ec222, 8d16ed3, 2d1dc51, 225e47f, 9ac7af7, 9ce1d88's COM
  pins), on in vodka since 6d08b4d with the note that it measured 6.8% more frames a second in a busy area, the card at full use; vodka's `thin.rs` is
  unchanged from v0.5.2 to v0.5.5, and round 2 ported it from v0.5.2. Ours was off by default (round 2: upstream keeps
  it experimental). Now `cmac-gpu` `list/thin.rs` `asked_for` reads the switch as `hwinfo::on_unless_amd` does
  (`hwinfo::switch_on_unless_amd`, made `pub(crate)`): unset, on for NVIDIA, off for AMD; `0`/`off`/`false`/`no` off;
  `auto` on and tried; any other value on (vodka's reading). Said once in the log. **This changes an existing default
  (off to on, NVIDIA only), as the source did (6d08b4d).** Test: `the_switch_is_on_unless_refused_or_on_an_amd_card`.
- **In-world pipeline worker cap** (`CMAC_IN_WORLD_PIPELINE_WORKERS`, vodka's name). Source: vodka a89d025 (its 6-core
  pack, after MiniXS #501), as at v0.5.5 (`in_world_worker_cap`, `in_world_requested_cap`, `pop_requested` in
  `pipeline/make.rs`). Here 8 steady workers (16 threads, 31 GB, the RAM guard) took the title's new pipelines in play
  beside its threads. Now, outside the menu's hold, the render phases, a preload run and the make before the title
  (`unbounded_now`), workers below `(logical / 6).clamp(1, 3)` take anything, those below
  `(logical / 3).clamp(2, 3)` only what a draw or dispatch asks for (`Queue::pop_requested`; `Queue::mark_taken` is
  `pop`'s old tail, shared), the rest wait. Ours on top: a held-back worker waits a tenth of a second at a time, and a
  pipeline queued in play wakes every worker (`wake_workers`), so a held-back worker cannot swallow the wake-up an
  eligible one needed (vodka's `next` waits with no timeout after a single `notify_one`). Unset: vodka's counts on
  NVIDIA (2 and 3 on the user's PC), no cap on AMD; a number sets the first count; `0`/`off` no cap (vodka reads `0` as
  1). Tests: `the_in_world_cap_follows_vodkas_counts_and_its_switch`,
  `workers_past_the_in_world_cap_take_only_what_is_asked_for_then_nothing`,
  `pop_requested_takes_only_what_a_draw_asked_for`.
- Both, with `CMAC_THIN_THREADS`, leave the warm manifest's identity (`pipeline/manifest.rs`
  `RUNTIME_ONLY_VODKA_ROUND5`), so trying `CMAC_DEFER_LISTS=0` for a run keeps the manifest. `docs/environment-variables.md`
  has rows for both.

### Compared, already the same or ours is a superset (nothing to do)

Frame pacing (`CMAC_FRAME_SPIN_US` 1500, `CMAC_FENCE_WAIT_MS` 25, `CMAC_MMCSS_RELAY` by processor count), send-as-prepared,
folded sends (vodka's `CMAC_COALESCE_SENDS`), empty-group marks, cull-first, DONE_WAITERS, the 8-shard fed heap with
coalescing, dynamic-slot bitset, table bulk decode, hosted shared, shape tags, frame filter, list touched, AVX2 safecopy,
row-band detile, alias direct copies, arena keep, make_from fast, standing fast, byte-view cache, uses MRU, mips waves,
heap gap, the native stream pool, filled levels, tex pools, spare trim, the warm manifest (ours is upstream's superset),
the compile RAM guard and commit waits, the translator's passes (set 1, A, B, S5, f16native: on as in vodka), RT fast
trace (top levels), live slab, BLAS slab, compaction kept across updates, the audio suite (libopus, async Opus/DSP,
priorities, buffers), DirectStorage priority, subrender workers (unset: the most, 8, as vodka's launcher's 8), quad
variants not waited for (`CMAC_QUAD_VARIANT_WAIT` off in both), nvprofile (ours from Darner).
Not a difference for the user's PC: vodka's Intel `clzero` load-time patch (bcda79b, larpcity/larp #4648) runs only on
processors without `CLZERO`; a Ryzen has it. `CMAC_HEAP_SCATTER`, `CMAC_VIEW_STRIPES`, `CMAC_LAZY_PIPELINES` and
`CMAC_WAIT_PIPELINES=1` are opt-in in vodka.

### Left out, and why (each a difference that can cost frames on NVIDIA)

- **True async compute queue** (vodka `CMAC_ASYNC_COMPUTE`, on, noted as 14.2% better 1% lows in a busy area; fb9c548, its 0.5.3 fixes in
  79a6612 for #206/#165/#220). Not done in this round's time: it cannot be made correct and tested in it. Plan, in
  this order:
  1. Play once with `CMAC_ASYNC_COMPUTE=report` (round 2's `computecheck.rs`) and read "async compute check".
  2. Plumbing as fb9c548: `allocators.rs` a third kind `COMPUTE` (`KINDS`, `FREE`, `Taken::by_kind` to 3);
     `queues.rs` `COMPUTE_TYPE` becomes `compute_type()` read by `host.rs` `create` (line ~3484) and
     `allocator_kind(compute_queue)`; `host.rs` `make_list`/`new_list_for(compute)`, `HostList::compute`, a second
     small-list pool for compute preludes, `copy_back_list(compute)`, `open_side` by kind; `list.rs` `new_list` passes
     `kind == 2`; **and `list/thin.rs`**, whose translators make the back lists: a compute title list must get a
     compute back list (vodka's thin path predates its async compute and never had to).
  3. States: every transition the layer records on a compute list masked to the compute-legal set (vodka 79a6612's
     `COMPUTE_STATES` = COMMON, VERTEX_AND_CONSTANT_BUFFER, UNORDERED_ACCESS, NON_PIXEL_SHADER_RESOURCE,
     INDIRECT_ARGUMENT, COPY_DEST, COPY_SOURCE, RAYTRACING_ACCELERATION_STRUCTURE): `own_use`/`own_back`, the prelude
     fills, `card_constants_at`'s read state, the copy-dest-to-read of chunks; a transition that masks to no change is
     dropped.
  4. Enhanced barriers on compute lists: narrow only sync and access with `computecheck.rs`'s correct bit sets (vodka's
     tables are wrong, round 2: layouts 18 to 23 are the direct queue's, 24 to 29 the compute queue's; the
     acceleration-structure access bits are 0x4000/0x8000); **never rewrite a layout**: a barrier that needs a
     graphics-only or direct-queue layout cuts the title list and runs on the graphics queue between the two compute
     parts, ordered by fence waits (`Host::order`).
  5. The depth twins' refresh is a draw and may not be recorded on a compute list: route it to the graphics queue.
  6. An ignored hardware test with the D3D12 debug layer recording these on a compute list, failing on any message.
  7. Switch `CMAC_ASYNC_COMPUTE` on by default on NVIDIA only after a play test; off on AMD.
- **`FAST_FP` (512) and `FAST_MUL_LEGACY` (256)**: vodka has both on (its `parse_shader_opt` takes `ALL | FAST_MUL_LEGACY
  | FAST_FP`); ours keeps them off as not exact (round 2, set B). A default change of the translator would re-translate
  every shader on the next start and change pictures slightly; a choice for the user, not made here. To try:
  `CMAC_SHADER_OPT=0xffffffff` (every bit, the two included; one full re-translation, and again when unset).
- **`CMAC_PLACE_MOVE`** (vodka on; ours off, round 2: adapted and untried). It matters only when title buffers spill to
  the PC's memory, rare on a 16 GB card. A choice.
- **Async geometry pipelines** (vodka 6ac2444 v0.2.1, kept "non-blocking by default" in 0.5.3): with the watchdog fed,
  vodka does not wait for a non-lasting depth-tested geometry or shadow pipeline (`is_async_geometry`,
  `GraphicsState::is_depth_tested_geometry`; `CMAC_WAIT_PIPELINES=1` waits). Ours waits for every pipeline in full there
  (`waits_for_all`). It trades a hitch for missing geometry or a cached shadow for some frames; with the warm manifest a
  warm run meets few late pipelines. Not taken without a play test.
- **Sprints 5 to 8 list coalescing, the 64-way striped `watch.rs`, 4 KiB dirty tracking, `cold_skip`**: as rounds 1 and
  2 (plans there); each is a rewrite of a core path that needs the title to check.
- **vodka's DLSS-G through Streamline with 2 back buffers** (0.5.2): a different design from ours (NGX evaluated by the
  layer, paced by its own thread); compare in game only.

### vodka's launcher defaults against ours (for the launcher's owner; not changed here)

vodka sets `CMAC_RT=hardware`, `CMAC_SUBRENDER_WORKERS=8`, async compute on, tearing allowed, VSync off, and runs its
`nvprofile` before every play. Ours (`apps/mudskipper/src/launcher/cmac.rs`): ray tracing by the launcher's level with the
sun's and local lights' RT shadows held at the console's low on NVIDIA RTX (cheaper than vodka's), no subrender count
(the same 8), tearing as the window mode gives. Our launcher does not run `cmac nvprofile` before play (only
`pcchecks.rs` reads the shader heap); that could be suggested to the launcher's owner.

Checks (MSVC, `--offline --locked`, in `nvidia\cmac`, `CARGO_BUILD_JOBS=4`): `cargo clippy --workspace --all-targets
-- -D warnings` clean; `cargo test --workspace --no-fail-fast` passed (42 suites, 2,610 passed, 0 failed, 72 ignored).
No release build; nothing was run in the game. Neither the shader replacements nor the translator changed.

## 2026-12-11: round 5, picture quality and the best of the other projects

Branch `wip/best-of` (from 4ebd28c). The picture side of vodka (skuza-oss/vodka, GPL-3.0-or-later, `origin/main`
8c65543 = v0.5.5) was compared with this tree item by item: replacement shaders, translator rules, post effects,
the upscalers and sharpening, DLSS's inputs and presets, samplers and mip bias, ray tracing and its denoising,
lighting, HDR, draw distance and texture settings. Then MiniXS (Androtim/MiniXS: `v2.1` after c057e8c, `main`,
`exp/minixs-x-vodka` 83be6c9 and its other branches), larp-amd (iceboerg00/larp-amd) and the projects in
`CREDITS.md`. Speed items were left to the speed agents. Nothing was run in the game.

### Taken

- **DLSS gets the title's reactive mask** (vodka accc12a, Antigravity, "DLSS Preset K + mip-bias + reactive
  mask"; vodka has it always on). `cmac-gpu` `dlss.rs` `dispatch`: the FidelityFX dispatch's reactive resource
  (`FfxApiResource` at 0xD8, the mask the title makes for its see-through effects) is read as the other inputs
  are and set on every evaluation as `DLSS.Input.Bias.Current.Color.Mask` (null when there is none, so no mask of
  an earlier frame stays in the map). DLSS then trusts the new frame over its history where the title marks it:
  less ghosting and smearing behind smoke, sparks and particles. Switch **`CMAC_DLSS_REACTIVE`** (new):
  `hwinfo::on_unless_amd`, so on for NVIDIA (vodka's default) and off on an AMD card (where DLSS does not run).
  It reads one more title resource per dispatch, nothing else.
- **RCAS and CAS sharpening of DLSS's picture** (vodka 69079db, skuza-oss, "replace NIS with HDR-safe AMD RCAS
  (default 0.2) and CAS sharpening"). `cmac-gpu` `sharpen.rs`: vodka's shader (AMD FidelityFX's RCAS and CAS as
  vodka wrote them, both working on a hue-keeping perceptual Reinhard curve in linear HDR with a neighbourhood
  ceiling on the way back, so bright edges get no dark rings) beside this file's NVIDIA Image Scaling, chosen by
  **`CMAC_SHARPENER`** (new): `nis`, `rcas`, `cas`; unset, `rcas` (vodka's) unless the card is an AMD one, where
  `nis` stays. Adapted: vodka's zero-copy target (DLSS writing into vodka's texture) is not taken; the pass keeps
  this file's copy of the output, so the DLSS call and its barriers are as they were, and only the shader, its
  four constants and its 8 by 8 groups change with the filter. The strength stays the menu's Upscaler sharpening
  (`CMAC_SHARPENING`), **off by default as before**: vodka's default of 0.2 is not taken (it would change the
  menu's default on every engine's shared row); it is a launcher suggestion instead. The menu's status line names
  the filter: three new strings, `status.sharpen_filter`, `status.sharpen_filter_failed`,
  `status.sharpen_filter_mode`, in all nine locales (the old `status.sharpen_nis*` stay; `amd/cmac` reads them).
  Tests: every filter compiles for SDR and linear HDR (vodka's test with NIS added), the switch's words. FSR keeps
  its own RCAS.
- **`CMAC_MIP_BIAS=auto` and `auto-soft`** (vodka `mip_bias.rs` at v0.5.5, after its 7bb2154 for larpcity/larp
  #2018). `cmac-gpu` `sampler.rs` (`AutoBias`, `set_render_ratio`, `auto_offset`, `Sharpen::with_auto`) and
  `dlss.rs` (the ratio noted at the title's frame reset from the scale asked, and at each dispatch from the real
  sizes). While DLSS or FSR upscales, `auto` adds `log2(render width / output width) - 1` (NVIDIA's DLSS guide:
  -1.585 at 1080p from 720p), `auto-soft` the `log2` only. Two new words of an existing switch; **off unless
  set**, as in vodka. Adapted: only samplers in descriptor heaps, at their making (vodka's rule: a pipeline's own
  samplers keep the title's bias, so no pipeline is made again), and on this file's rule of anisotropic samplers
  with mips only (vodka biases every linear one; ours left trilinear ones alone because the title reads data such
  as its depth pyramid through them). A number still works as before, on static samplers too.
- **Warm manifest** (`pipeline/manifest.rs`, `RUNTIME_ONLY_ROUND5_PICTURE`): `CMAC_DLSS_REACTIVE` and
  `CMAC_SHARPENER` leave the manifest's identity (both act on the layer's own passes after the title's).
- Docs: `docs/environment-variables.md` rows for `CMAC_DLSS_REACTIVE`, `CMAC_SHARPENER` and the new words of
  `CMAC_MIP_BIAS`.

No change to `shaders/replace` or to the translator: no pipeline is translated or compiled again for this round.

### Compared, already here or kept as ours

- **Replacement shaders and translator rules**: every per-program rule hash of vodka's `emit/by_hash` (158) is in
  this tree (160); the replacement set was checked line by line in round 2; vodka v0.5.3 to v0.5.5 changed no
  replacement and only the translator lines rounds 3 took (mirror makeup, dead selects).
- **DLSS's creation flags and evaluation parameters**: the same as vodka's (HDR, low-res and jittered vectors,
  inverted depth, auto exposure, the sanitized pre-exposure, `Sharpness` 0), but for the reactive mask (taken) and
  Ray Reconstruction (below).
- **DLSS preset**: ours asks `M` (LarpCity's default, the newer transformer model), vodka `K`. Kept: `M` is the
  later model and LarpCity's choice; `CMAC_DLSS_PRESET=K` gives vodka's.
- **Screen effects** (depth of field, dark edges, heat haze, aim vignette), draw distance, crowd and traffic,
  motion blur, film grain, lens flares, the texture distance rows (vodka's `tex_lod_scale_*`, renamed here), the
  20 fps cap, Native on Series S: all here from the earlier vodka rounds.
- **HDR10 output** (vodka's `hdr` row): this tree's HDR output is its own, from Darner (`hdr.rs`), and the HDR rows of other sources stay out as earlier rounds decided; not taken.
- **Window mode** (vodka's `display_mode`): borderless and windowed are here as their own rows.
- **The title's TAA under an upscaler**: `CMAC_SKIP_GAME_TAA`, as upstream has it.
- **MiniXS**: nothing new after c057e8c on `v2.1`; `main` and the `feat/*`, `fix/*`, `perf/*` branches are speed
  and memory work. `exp/minixs-x-vodka` (83be6c9) is vodka v0.4.15's engine on MiniXS v2.1 (replacements, DXIL
  passes, FAST_FP with a water-foam guard); this tree has vodka's later v0.5.5 work, and `FAST_FP` is off here
  unless named, so its water-foam guard has nothing to guard.
- **larp-amd**: its picture items are AMD frame generation (FSR's swap chain, its flicker fix) and HDR luminance,
  left out in round 2 for reasons that still hold; nothing newer that helps NVIDIA.

### Left out, and why

- **DLSS Ray Reconstruction** (vodka `rr.rs`, `rr/convert.rs`, `rr/gbuffer.rs`, about 1,670 lines, with hooks in
  `draw.rs` that note the title's G-buffer targets and view constants, `cmac-hle` and `run.rs`, a menu row, its
  denoiser patches and the RR moire fix 8c65543 / PR #242 by Jaerin). It is the largest picture item vodka has
  and this tree lacks, but it reaches into the draw path, needs NVIDIA's `nvngx_dlssd.dll`, a new F1 row in every
  engine's menu (`crates/mudskipper-menu` is not ours to edit) and a game run to check the G-buffer guesses.
  Far longer than this round allows; the next candidate for a picture round.
- **vodka's sharpening default of 0.2**: see the RCAS item; a launcher suggestion.
- **vodka's zero-copy sharpening target**: see the RCAS item (a speed detail, and it changes the DLSS call).
- **XeSS upscaling** (`xess.rs`): vodka's needs a run-time download of Intel's files (never ported).
- **The Upscaler sharpening row's description** still says NVIDIA Image Scaling runs under DLSS (`about` in
  `cmac-game` `settings.rs` and `setting.upscaler_sharpening.about` in all nine locales, shared with `amd/cmac`).
  With `CMAC_SHARPENER` unset that is now RCAS; the status line under the row says which. Left for the menu owner
  so the shared text changes once on every engine.
- **The other projects in `CREDITS.md`**: VIctory and its forks (DexNom, Belobug, ZJOU, myokex) are Mudskipper's
  AMD engine's sources, not LarpCity forks, and their picture item (the RT-off ambient light) overlaps Darner's
  protected lighting (round 2 left it out for the same reason); Darner's own lighting is protected and its
  screen-effect strips are here through vodka; VI-Ultrawide is built in (v0.1.9); larp-weather-fix was read
  beside upstream's weather fix, which this tree ships. No new clone was made this round.

### New switches

- `CMAC_DLSS_REACTIVE`: on, off on an AMD card. The title's reactive mask to DLSS.
- `CMAC_SHARPENER`: `rcas` (`nis` on an AMD card). The filter that sharpens DLSS's picture.
- `CMAC_MIP_BIAS` new words `auto`, `auto-soft` (unset as before: nothing).

`docs/parity-classes.txt` in the main tree needs lines for `CMAC_DLSS_REACTIVE` and `CMAC_SHARPENER`
(hardware-only: DLSS, cmac only), left to the coordinator.

## 2026-12-11: round 5, LarpCity main to 96323425

Checked against LarpCity (larpcity/larp, GPL-3.0-or-later) on 2026-12-11: the forge's `main` 96323425, 31 commits
(no merges) past e2123dc7 (round 4). Method as round 4: each file a taken commit changes was merged three ways with
`git merge-file` on LF copies (this tree's file, e2123dc7's, 96323425's), and only the files that changed were written
back, with this tree's line endings. Where a file is also changed by a commit left out, that commit's diff was undone
on 96323425's copy first (#2530 on `run.rs` and `settings.rs`, #2086 and #4195 on `host.rs`). No file under
`shaders/replace` is changed. No `Cargo.toml` or `Cargo.lock` changes upstream in this range.

Taken (PR, author, commit):

- **Graphics.**
  - #2259 (Juliano Laranjeira, 2447376c): `copy_into_block` is bracketed by a COPY_SOURCE barrier where the
    subresource's layout cannot be read by a copy (black phone photos on AMD); `barriers.rs` `holds`,
    `subresource_in_range`, `resolve_subresource_layout`, `list.rs`, `resource.rs`, `host.rs`.
  - #3330 (Logan, 3bd694ac): a submission's lists go to the card in more than one `ExecuteCommandLists` call where a
    title texture's barrier ends its execution scope (SyncBefore/SyncAfter NONE, Debug Layer ID 1417), inside the
    existing fence groups; barrier-free reads and the copyback list take part (`barriers.rs` `after_side`,
    `scope_cut`; new `host/scopes.rs`; `copyback.rs` `Behind`; `barriers/scope_hardware_test.rs`).
  - #5951 (Yahia Kemari, 45c85098) with its test seam #5999 (Yahia Kemari, 0c006d34): the frame-generation size
    warning names a size `CMAC_RESOLUTION` takes that the window shows whole (`output_mode.rs` `set_output_sizes`,
    `settings.rs` passes the resolution setting's choices).
  - #4195 (Aimar, 54dff60f), its Windows part: Alt+Enter back from borderless keeps the window's live
    `WS_VISIBLE` (`restored_style`), so a style saved before the window was shown no longer hides it.
  - #5997 (vanya890, 540346c1): `Kind::Card` pool tests serialised across `heaps.rs` and `shadow.rs`.
  - #4990 (Kevin Rojo, daf77783): `cmac tdr` shows Windows' GPU timeout (`TdrDelay`, `TdrDdiDelay`) and with
    `--delay <s>` (Administrator, restart) raises it; `--reset` deletes both (`apps/cmac` `tdr_cmd.rs`, `tdr.rs`).
  - #6016 (vanya890, with christopear and RedactedMule, c2f2cc12): the pipelines banner says how many of the batch
    were loaded from a blob, skipped (already on disk) and made new, under one "Preparing pipelines" title.
- **Shader translator.**
  - #5329 (Yaroslav Gontovoy, 94d17b14): idle LDS reads guarded in the static sphere emitter.
  - #3641 (byburak3525, 51043419): `_g16` image address counts and `ds_wrap_rtn_b32` data operands decoded.
  - #5437 (Imontlaji, 2de369b2): the console's pixel-shader waterfall loops kept on Windows AMD RDNA 1
    (`CMAC_PS_KEEP_WATERFALL`; on only on an AMD card without native barycentrics, so never on an NVIDIA card).
  - #1837 (DanteP, ebee99cf): `s_add_i32`, `s_sub_i32` and `s_addk_i32` set SCC to their signed overflow.
  - #4916 (s3lverd, 1b239079): an inline float of a 16-bit integer operand is read as its f32 bits.
  - #4694 (cjt42554-crypto, 5f05d69b): guest MODE.IEEE writes honoured in `v_med3_f32` (`FloatMode`, `IeeeUses`).
  - #5980 (ExzoTikStyle, Kal0s-design, 5abd782a): no wave-wide widening around `s_barrier` in a group of several
    console waves, the loop header a widened region reaches again included.
- **System layer and input.**
  - #4371 (s3lverd, 4c51d532): a panicking DirectStorage request fails with `E_FAIL` instead of losing its worker.
  - #4358 (s3lverd, 6c5788a7): PE section raw ranges and export directories checked against their bounds.
  - #6003 (mihalij, dc23d758; the fix of #5954): a raw mouse packet's two axes are added and taken as one word.
  - #6021 (mihalij, f4947489): seat and camera changes at info in a release `play.log`.
  - #5444 (HolyRoses, abf69ac8): Nintendo prompt labels (`CMAC_PROMPTS=nintendo`, `switch`, `switch-pro`; and under
    `auto`, after an SDL Switch Pro or paired Joy-Con), the F1 prompts row's Nintendo choice.

Done by hand (each with a dated comment where it is):

- `host.rs` `send_groups`: vodka 7a943dd's reused marks (`CMAC_REUSE_MARKS`) send each group through #3330's
  `execute_scoped`, with the group's start as the scopes' base; upstream's `fence_groups` is the way without it.
  `CMAC_FOLD_SENDS` puts the held sends ahead of the lists after the scopes are planned: `Scopes::shift` moves the
  cuts with them (ours). `CMAC_SUBMIT_SCOPES=0` (ours) sends each group in one call, as before #3330.
- `barriers.rs` `title_groups`: `CMAC_ASYNC_COMPUTE=report`'s counting kept before #3330's `stated` call.
- `host.rs` `switch_borderless`: only #4195's `restored_style` and its test; the Wine-only `WS_POPUP`
  (`borderless_style`) and the live-window test (a desktop) are not taken.
- `gameinput/mouse.rs`: #6003's `RAW_MOTION` in place of `RAW_DX`/`RAW_DY`; this tree's shared `add_raw_motion`
  (the title's window and vodka's raw input thread, round 4) is named `add_raw_report` and adds through #6003's
  `add_raw_motion`. `gameinput/sdl.rs`: #5444's test `Api` has this tree's `rumble_gamepad_triggers: None`.
- `dstorage.rs`: #4371's `run_job` with this tree's idle count (`lanes.idle`).
- `pipeline/make.rs`: #6016's counts in this tree's Mudskipper look (the name and count on the title band, the title,
  the counts, the rose bar) and beside `CMAC_PLAY_COMPILE`'s panel and `CMAC_HIDE_PIPELINE_BANNER`; upstream's test
  reads this tree's rows. The launcher's `PROGRESS preload` lines (`apps/cmac` `run.rs`) are not changed.
- `shader_cache.rs`: #5437's key part after this tree's AMD workaround bytes.
- `emit/lower.rs`: #4694's `float_mode` feeds vodka's `f16_narrow`/`f16_bits` (`CMAC_F16_NATIVE`); `def_block` and
  `IeeeUses::find`'s `phi_at` are this tree's `FxHashMap`.
- `emit/mod.rs`: #5980's `barrier_in_wide` takes the place of vodka b766927's (the same region check, plus the loop
  header); the check runs whatever `CMAC_WIDEN_SEEDED` says (vodka had it with the switch on only). Its tests are
  `widen_barrier_tests`, as `widen_tests` is vodka's file. Two `clone` of a `Copy` value in its tests dropped for clippy.
  Vodka's test of the switch off (`widen_tests`, it took the skip wave-wide around a barrier only some waves reach)
  now expects the refusal with the switch off too: `without_the_switch_the_barrier_in_several_waves_is_asked_about_too`.
- `emit/bitcode.rs`: #1837's test-only `listing` placed above the test module (clippy's `items_after_test_module`).
- Root catalogues: the four keys #6016 reads (`overlay.preparing_pipelines`, `overlay.pipelines_loaded`,
  `overlay.pipelines_skipped`, `overlay.pipelines_new`) in all nine languages, upstream's words; the two old keys
  stay (CMAC for AMD reads them).
- Docs: `environment-variables.md` takes #5444's `CMAC_PROMPTS` row and #5437's row, and `CMAC_SUBMIT_SCOPES`;
  `troubleshooting-and-crashes.md` takes #6016's explanation of the counts; `controls-and-input.md` #5444's text.

Left out:

- #5974 (ExzoTikStyle, 6827bce9, guarded uses by dominating branch facts) and #5949 (ExzoTikStyle, 1d5d20da,
  invariant DXIL handle hoisting): both are opt-in upstream (off unless `CMAC_SHADER_OPT` names their bit), so they
  change nothing by default there. Here their bits are taken (128 is vodka's `INT_RANGE`, 512 `FAST_FP`), this
  tree's `opt.rs` is twice upstream's with vodka's passes (its `HOIST`/`PLACE` already hoist uniform heap handles,
  on by default; `GUARDS`/`SELECTS` narrow guarded selects), and the two add about 2,600 lines to it, with a new
  module: too long to port by hand tonight. Candidates for a later round, on free bits (`1 << 14`, `1 << 15`).
- #2530 (Kassadd, 2116141f, the pause menu's gamepad entry to the settings): it patches the title's pause-menu
  resource stream and its script-event dispatcher at fixed addresses (700 lines) to open upstream's settings menu;
  this tree's F1 menu is its own, and the hook cannot be proved without a game run. Not small and clean.
- #4195's Wine part (`WS_POPUP` on borderless under Wine) and its live-window test.
- #2086 (YoshiNb, a1a377c3): the present log line's total interval, for upstream's `tools/frame-report`, which this
  tree carries changed; with the tools.
- Tools: #6017, #5992, #5991, #2838 (`tools/` here is not upstream's unchanged). Docs: #6032 (`SECURITY.md`), #6023
  (README credit links). #2075 (the Persian catalogue under `locales/`: this tree uses the root catalogues).

New switches: `CMAC_PS_KEEP_WATERFALL` (#5437; upstream's default: on only on a Windows AMD card without native
barycentrics, off on NVIDIA) and `CMAC_SUBMIT_SCOPES` (ours, on; `0` sends each fence group in one call). New words
of an existing switch: `CMAC_PROMPTS=nintendo` (`switch`, `switch-pro`). `docs/parity-classes.txt` (not changed here)
has no line for them yet.

Translated output: #5329, #3641, #1837, #4916, #4694 and #5980 change what the translator emits for the shaders they
touch; #5437 only on an AMD RDNA 1 card. Every changed translator source is part of the shader cache's key, so every
player's shaders are translated and their pipelines made again once, on the first start of this build.
Checks (2026-12-11, in `nvidia/cmac`, this tree's own target folder): `cargo clippy --offline --locked --workspace
--all-targets -- -D warnings` finished with no warning; `cargo test --offline --locked --workspace --no-fail-fast`
exit 0, 44 test results, 2,673 passed, 0 failed, 74 ignored (the first run failed vodka's switch-off widen test, changed
as above). In the worktree root, with `MUD_D3D12_ADAPTER=__ci_no_hardware__`: `cargo test --offline --locked -p
mudskipper-gpu --lib rt::replace`, 9 passed, 0 failed. No game was run.

## 2026-12-11: CMAC for AMD removed

The user: "for amd, remove cmac+, all engine details everything, keep mudskipper and all engine details". The
launcher starts cmac on no AMD card (`MUD_ENGINE=cmac` included); `amd/cmac`, its port notes and the pack of cmac's
official Windows AMD package are gone, with Home's Engine choice and the launcher's CMAC for AMD texts. This tree's own
AMD code from upstream (`cmac-gpu` `antilag.rs`, `amdgen.rs`, the larp-amd ports above) stays as upstream has it.
Nothing under `nvidia/cmac` changed.

## 2026-12-11: round 6, LarpCity main to 53ce8118, and MiniXS

Worktree `up6`, branch `wip/cmac-up6`, base 5428f6e. Checked against LarpCity (larpcity/larp, GPL-3.0-or-later) on
2026-12-11: the forge's `main` 53ce8118, 12 commits (no merges) past 96323425 (round 5). Method as rounds 4 and 5: each
file a taken commit changes was merged three ways with `git merge-file` on LF copies (this tree's file, 96323425's,
53ce8118's; for `docs/faq.md` ff15528a's, as #1208 is left out). Only `dlssfg.rs` conflicted (this tree's
`MOST_GENERATED` of 3 against upstream's 5, beside #3782's new constant); `safecopy.rs` was merged by hand (below).
No file under `shaders/replace` is changed. No `Cargo.toml` or `Cargo.lock` changes upstream in this range. Every taken
item carries a comment dated 2026-12-11 naming LarpCity, the pull request, its commit and author.

### Taken (PR, author, commit)

- **#4774** (shreezzz, 8c61cff6), speed: reads in place of the title's memory (`cmac-gpu` `safecopy.rs`, the refresh
  phase's copies and `copy_known`) of up to 1 KiB use a leaf SSE2 routine (64-byte, then 16-byte moves, then 8/4/2/1
  byte tails; no `rep movsb` start-up, no saved registers), as LarpCity's main build does. Done by hand: this tree
  already had vodka a6ec222's AVX2 routine for reads of 64 bytes or more (`CMAC_SAFECOPY_AVX2`, on). The dispatcher
  `read_in_place` now asks in this order: up to 1 KiB the SSE2 routine (`CMAC_SAFECOPY_SMALL`), else 64 bytes or more
  the AVX2 routine where it is on, else `rep movsb`. So a short read is as LarpCity's and a long one as before. The
  vectored handler sends a fault in either routine's range to that routine's own failure return. Upstream's tests are
  in a module of their own beside the AVX2 tests (`tests` beside `avx2_tests`); its microbenchmark is `#[ignore]`d as
  upstream has it. Switch `CMAC_SAFECOPY_SMALL`, new, **on** (LarpCity always uses the routine; `0`/`off`/`false`/`no`
  turns it off, to compare), read once like `CMAC_SAFECOPY_AVX2`.
- **#3782** (chefulano, 31931924): after DLSS frame generation's evaluation fails with 0xbad00005 (invalid
  parameter), the loaded `nvngx_dlss.dll` and `nvngx_dlssg.dll` are compared once and one warning names both paths
  and versions where they differ (`cmac-gpu` `dlssfg.rs`; `dlssg_version` reads the loaded file through the same new
  helper). Log only; nothing runs on a healthy frame. This tree's `MOST_GENERATED` stays 3 (a 4x rate; upstream 5).
  The warning's text has upstream's Wine sentence, shown only under Wine (`host::on_wine`, already here); it is text,
  not a path that behaves differently, and its tests read it, so it was left as upstream has it.
- **#3313** (zorde23, with vanya890, 2566fff2): the achievement progress the title reports offline is kept on this
  PC. The title asks for a token before each progress update; that call now reads the update's body (bounded, strict
  JSON, at most 64 KiB) and keeps each numeric id with its highest percentage in `achievements.txt` beside the title's
  `settings.ini` (written beside and renamed over, only when a percentage goes up). The token request fails exactly as
  before; nothing goes over the network. `cmac-hle` new `achievements.rs` (upstream's whole, with its tests),
  `lib.rs`, `modules/xuser.rs`, `runtime.rs` (`achievements_file`). Switch `CMAC_ACHIEVEMENTS`, new, ours, **on**
  (upstream always records; `0` leaves the file alone), read once with `cmac_core::switch`.
- **#6039** (mihalij, with Pedro Castro, 0a0bc137): ABC int and uint pool entries read as full 32-bit values (counts
  and indices stay u30), so a pool with -1 or 2^30 no longer makes the asset-class rename give up (`cmac-formats`
  `abc.rs`, two tests).
- **#4550** (cjt42554-crypto, 3c5225dc), shader translator: an inline ray's validity check compares its extents by
  their bits, so it agrees with the range traced where a driver flushes subnormals (`cmac-shader` `emit/rayquery.rs`).
- **#4524** (cjt42554-crypto, 571e4875): `CMAC_WARP=1` takes only a software adapter (`Host::warp_adapter`; the shader
  tests' WARP paths in `emit/host.rs`, `buffer_tests.rs`, `lower/perm.rs`, `rayquery.rs`). Test and developer path.
- **#2922** (Arno DUBOIS, 53ce8118): the med3 clamp test of a NaN between -0 and +0 takes either zero sign on any
  backend (`buffer_tests.rs`). Test only.
- **#6036** (mihalij, ca83220c): the write-combined heap's tests check the exact final overlap (`finals::meeting` is
  built for the tests too). Test only.
- **#4948** (Saurabh Bhoir, ff15528a): `docs/faq.md` explains that the internet connection seen with frame generation
  on is NVIDIA Streamline's. Numbered 14 here (this file has one question fewer than LarpCity's).

Docs: `docs/environment-variables.md` has rows for `CMAC_SAFECOPY_SMALL` and `CMAC_ACHIEVEMENTS`.

### Left out

- #1208 (skid, with vanya890, 16e7939b): the 16 GB RAM / 8 GB card starting profile (two example files, README, faq,
  setup and troubleshooting text). It describes LarpCity's automatic streaming budget by card size and its F10 "new
  look" memory rows; this tree lowers no budget by card size (the user's rule) and has its own menus, so the text
  would be wrong here. Part of it is also about the Linux package.
- #6038 (vanya890, 82aecdd6): the `CMAC_CONTROLS_INI` row's search order. This tree's `environment-variables.md` does
  not carry that row (nor `CMAC_SDL_PATH`'s); the variable is named in the quoted-paths paragraph only.
- #6048 (mihalij, 9dde1ded): `tools/frame-report` (skips zero-length present samples). `tools/` here is not
  upstream's unchanged (as round 5's tools items).

### Translated output

#4550 changes what the translator emits for shaders with an inline ray query; #4524 changes `emit/host.rs`. Every
changed translator source is part of the shader cache's key, so every player's shaders are translated and their
pipelines made again once, on the first start of this build.

### MiniXS

Read Androtim/MiniXS (GPL-3.0-or-later) again: `v2.1` is still c057e8c (tag `v2.1.3-rc.1`, taken in the section of that
name), and no tag or branch is newer. `main` (8a58d63) is MiniXS's v2.1.0 line, behind `v2.1` (their merge base is
9fb5c96, the merge of v2.1.0-rc.4 and rc.5, which `v2.1` contains), plus two commits of its own. Round 2's MiniXS
section read all of it already:

- #531 (Shashank Mahajan, 8a58d63, a high-performance adapter for the start-up VRAM estimate): already here, as round 2
  says. It is in MiniXS's own `play.rs` CLI; this tree reads the card through `cmac-gpu` `hwinfo.rs` and `adapter.rs`,
  which ask DXGI for the high-performance adapter first. Nothing for the launcher either: the Mudskipper launcher does
  not estimate a VRAM budget.
- #507 (Arthur, 92e2f33, what `CMAC_SKIP_BINK` and `CMAC_SKIP_INTRO` skip, docs): this tree's rows already say it
  (from LarpCity), in other words.
- rc.4 (b33d725, #501) and rc.5 (49aed73, #502): in round 2's table (save retries and storage priority taken; the
  6-core scheduler and the sync pipeline wait already here; the "General Smart Memory Engine" left out under the
  card-size rule).

No MiniXS item was ported this round; nothing new is there.

### New switches (no Mudskipper twin; `docs/parity-classes.txt` needs a line for each)

- `CMAC_SAFECOPY_SMALL`: on; `0` sends reads in place of up to 1 KiB to vodka's AVX2 routine or `rep movsb` as before.
- `CMAC_ACHIEVEMENTS`: on; `0` leaves `achievements.txt` alone.

Both are left out of the pipeline warm manifest's identity (`cmac-gpu` `pipeline/manifest.rs`, a list of their own,
`RUNTIME_ONLY_ROUND6`, checked by `runtime_knobs_never_name_a_description_input`): neither touches a pipeline, so
setting one for a run keeps the manifest.

### Commits (branch `wip/cmac-up6`)

- 3dcc168 `perf(cmac): copy short title reads with larpcity's sse2 routine` (#4774, `safecopy.rs`)
- a0f45ce `feat(cmac): keep the title's achievement progress on this pc` (#3313)
- a290e8d `fix(cmac): take larpcity's fixes from main up to 53ce8118` (#3782, #6039, #4550, #4524, #2922, #6036)
- 7b6c646 `docs(cmac): list round 6 switches and the streamline faq entry` (doc rows, the manifest list, #4948)

### Checks (2026-12-11, MSVC, `--offline --locked`, `CARGO_BUILD_JOBS=4`, a target of its own)

- In `nvidia\cmac`: `cargo clippy --workspace --all-targets -- -D warnings` finished with no warning or error (exit 0).
- `cargo test --workspace --no-fail-fast`: exit 0, 44 test results, 2,706 passed, 0 failed, 75 ignored. Among them the
  new ones: `safecopy::tests` (two; the microbenchmark ignored as upstream has it) beside `safecopy::avx2_tests`,
  thirteen `achievements::tests`, six `dlssfg::dlssg_version_tests` of #3782, the two `abc` tests of #6039,
  `emit::host::explicit_warp_selection_requires_a_software_adapter`, the `wcheap` tests of #6036.
- In the worktree root (target `up6-target-root`, `MUD_D3D12_ADAPTER=__ci_no_hardware__`): `cargo test -p
  mudskipper-gpu --lib rt::replace`, 9 passed, 0 failed.
- The build needs `crates/cmac-formats/src/bcpack-tables.bin`, which git ignores; it was copied (read only) from the
  main tree into the worktree and is not committed.
- Nothing was run in the game.

## 2026-12-11: round 6, vodka v0.6.0, memory, texture streaming and heaps

Branch `wip/vodka6-mem` (from 5428f6e). Source: vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza-oss),
the commits after this tree's last vodka round (8c65543, v0.5.5) up to `origin/main` 88d765f that touch
memory, texture streaming and heaps. Every item was checked against this tree's code (not only these notes)
before it was ported. Nothing was run in the game.

### Taken

- **Ray tracing's fixed tiles in small heaps of their own** (vodka ec760fe, v0.6.0 wave 1, its port of
  LarpCity PR #5692, commit 15e0c686, without the PR's chunk moves). `cmac-gpu` `heaps.rs`: a fifth kind of
  heap, `Kind::CardTilesFixed`, 4 MiB heaps in the card's memory (`FIXED_TILE_HEAP`), taken by `tiles` for the
  ray tracing pool's chunks of 4 MiB or less (the structures' 64 KiB tiles and the positions' pool's 1 MiB,
  `crate::sparse`), which never move and go back in no order. Among the frame's buffers in the 128 MiB heaps
  they kept those heaps from emptying; vodka measured about 90 MB of a 6 GB card back to the texture
  streamer, the frame rate unchanged. Each heap now knows its own size (`Heap::size`), so a fixed heap is
  empty against 4 MiB and goes back with its own size counted; the fixed heaps are at the card heaps'
  residency priority (`Critical`, as `Kind::Card`). Geometry's chunks and anything larger stay in the
  buffer heaps, as in vodka. Switch **`CMAC_FIXED_TILE_HEAPS`** (new): on (vodka has it with no switch);
  `0`/`off` puts the tiles back in the buffer heaps. Test: `fixed_chunks_have_small_card_heaps_of_their_own`.
- **Same-sync merge of a `Barrier` call's global barriers** (vodka 505b2e6, v0.6.0 wave 2, "OceanDrive
  barrier merge", adapted from OceanDrive 58d4718b8b). `cmac-gpu` `barriers.rs` (`merge_globals`, called from
  `Read::coalesce_globals`): entries with the same sync scopes merge into one with both accesses (where
  neither is `NO_ACCESS` and D3D12 takes the pair in a global barrier, `Global::global_takes`), then an entry
  another entry of the call covers on both syncs and both accesses goes, with the aggregate scopes counted
  (`DRAW` covers index input, vertex and pixel shading, depth and render target; `ALL_SHADING` covers vertex,
  pixel and compute shading). `FULL` keeps split halves beside it; split halves are never merged, dropped or
  used to cover. Ours on top of vodka's: (1) a specific access never covers `COMMON` (vodka's bitwise test lets
  `UNORDERED_ACCESS` cover `COMMON`, which would drop a barrier that flushes every write for one that flushes
  some; this tree's `Global::subsumes` already refused that), (2) only an entry still kept may cover another
  (vodka tests every pair at once, so two entries that cover each other, as two with `ALL` before and the
  same accesses, would both go). Switch **`CMAC_BARRIER_MERGE`** (vodka's name): on; `0`/`off` keeps this
  tree's subsumption alone (LarpCity's, as before), not vodka's exact-duplicate pass. Tests: vodka's five
  (renamed to `merge_globals_*`), plus `merge_globals_keeps_one_of_two_that_cover_each_other` and the
  `COMMON` case; this tree's existing `coalesce_globals` tests run through the merge (the switch is on).
- **No device made by a CPU fence wait** (vodka 88d765f, "avoid initializing the GPU on CPU fence waits").
  `cmac-gpu` `host.rs` `settle_now`: takes the host only if it is made already (`host_if_initialized`), as
  no flight can be in the air before it is; a fence wait early in the start no longer makes (or waits on the
  making of) the D3D12 device. No switch: it changes nothing once the device stands.
- **Larger streamed-texture heaps on a card with room** (vodka 88d765f, "Reduce texture streaming stalls":
  "allocating textures in larger blocks when VRAM permits"). `cmac-gpu` `texheap.rs` (`block_size`,
  `streaming_room`, `BLOCK_STREAMING`): where the budget is 6 GiB or more and the use is at least 4 GiB under
  the target when the first streamed texture is placed, the pools' largest heap is 128 MiB instead of 64 (the
  two busiest pools take half, `d3d12ma/shim.cpp`), so a burst of textures makes fewer heaps, each a driver
  call that can hold up recording. Adapted: vodka's else-branch (32 MiB on any card short of that room) is not
  taken; this tree's rules stay for everything else (32 MiB under 10 GiB of the card's own memory or a tight
  budget with the size-segregated pools, 64 MiB otherwise, `CMAC_TEX_BLOCK_MB` first), so nothing a smaller
  card gets changes. No texture is placed coarser and no budget changes. Switch **`CMAC_TEX_BLOCK_STREAMING`**
  (new): on (vodka has it with no switch); `0`/`off` keeps 64 MiB. Test:
  `streaming_blocks_require_budget_and_headroom`.
- **`CMAC_D3D12_DRED=hw`** (vodka a446760, v0.6.0 wave 8.1). `cmac-gpu` `host.rs` (`dred_hw_on`,
  `dred_hw_word`): `hw` turns the runtime's device-removed data on (breadcrumbs, page faults, object names)
  without this layer's notes of every command or program (`dred_on` stays off, with what it costs); the
  report reads the data as with `1`. A new word of an existing switch, off unless set. Test:
  `the_hw_word_is_read_trimmed_quoted_and_in_any_case`.
- Warm manifest (`pipeline/manifest.rs`, `RUNTIME_ONLY_VODKA6_MEM`): `CMAC_FIXED_TILE_HEAPS`,
  `CMAC_BARRIER_MERGE` and `CMAC_TEX_BLOCK_STREAMING` leave the manifest's identity (none is part of a
  pipeline's description; vodka lists `CMAC_BARRIER_MERGE` runtime-only too).
- Docs: `docs/environment-variables.md` rows for the three new switches and the `hw` word.

### Already here (nothing to do)

- Wave 1's mimalloc tuning (`CMAC_MIMALLOC_TUNE`, from MiniXS 179d80e / Praisser 03ad2d8, round 2), #5399
  (`slots_showing_batch`, the deduplicated retirement, upstream 0605797f) and #5646 (`asked_any`,
  `writes_into`, the lock-free `card_dirty` hints, upstream b99238c7).
- Wave 3's DXIL shedding: this tree has it as `CMAC_SHED_DXIL` (MiniXS 179d80e, round 2), **off**. Vodka 0.6.0
  has it on by default. Not changed: round 2's reason holds (this tree lets most pipelines go after the start
  and makes them again at their first draw, so with shedding a read back of the code from the shader cache is
  the common case in play; whether that shows as hitches needs a run). `CMAC_SHED_DXIL=1` gives vodka's.
- The streaming pressure and the target margin of #5691 (`cardmem.rs` `band_drop`, `Pressure`,
  `pressure_tick`, the budget less a thirty-second) are this tree's already, from LarpCity.
- Wave 8.1's copy-queue use-after-free fix: this tree never skipped `behind_copies` for `execute_own`
  submissions (that skip came with wave 2's "host hots", not taken), so the fix has nothing to fix here.
  `MOST_PENDING_CLOSES` is not in this tree.

### Left out, and why

- **Sparse alias pool** (LarpCity PR #5693 as vodka ec760fe ports it, about 600 lines of `poolheap.rs` with
  `resource.rs`, `host.rs` `owned_title_buffer_reserved`, `poolheap::send` before every submission) with its
  race fixes, wave 6C ab873b8 (the copy queue against the pool's tile mappings) and wave 8.1 a446760's
  `CMAC_ALIAS_TILED`. A rewrite of the alias pool's layout into reserved resources whose 64 KiB tiles are
  mapped as the title maps its pages; this tree's `poolheap.rs` is its own (MiniXS's multi-order packer
  `CMAC_ALIAS_PACK`, the overlap limit, `CMAC_RESIDENCY_ALIAS_POOL`), so it would be a port by hand, needs two
  later race fixes in vodka already, and cannot be proved without the game. Vodka measured 389 MB for what
  took 476 to 499 MB placed: little on a 16 GB card. Left with its fixes.
- **Direct VRAM writes** (LarpCity PR #5707 as vodka 505b2e6 ports it: `heapfeed/direct.rs`,
  `shadow/objdirect.rs`, `CMAC_HEAP_DIRECT`, `CMAC_OBJECT_DIRECT`) with wave 6A ddc2baa's fixes (post-cut
  writes, memcpy order, objdirect epoch races). Both switches are **off by default in vodka** (opt-in), the
  feature is about 900 lines across the fed heap and buffer objects, and it needed a round of race fixes
  there. Left with its fixes.
- **"Host hots"** (vodka 505b2e6, OceanDrive 58d4718b8b): the early `pieces_send`/`small_send`/
  `signal_copies` before the submission's write-watch asking, and skipping `behind_copies` on `execute_own`
  submissions. Vodka's own wave 8.1 (a446760) found the skip caused a copy-queue use-after-free and device
  hangs (0x887A0006) and put the wait back; the early drain alone touches the submission's send order, which
  this tree has reworked (fold sends, scopes, reused marks), and cannot be checked without the game. Not
  taken.
- **RT scoped UAV barriers** (vodka 505b2e6, `rt.rs`): the global UAV barriers around the structure builds
  and their input decoders become barriers on the known resources. The global barrier before the decoders
  and builds also orders the title's own shader writes to the buffers they read (this tree's comment says
  so: "the decoders can read title shader writes, just like the builds"); a barrier scoped to the decoded
  output no longer does. On NVIDIA a UAV barrier costs about the same scoped or global, so the gain is small
  against a risk of broken ray-traced geometry. Not taken.
- **Streamed texture heap compaction** (LarpCity PR #5691 as vodka 3fa131b ports it: `d3d12ma/shim.cpp`'s
  counted pieces, `cmac_d3d12ma_sparse`/`_relocate`/`_where`, `/EHsc` in `build.rs`, `mips.rs` `compact`,
  `texheap.rs`, `pager.rs`'s elastic budget, `texevents.rs`) with wave 3.1 cab1ce0 (only within 256 MiB of
  the target) and 88d765f's cadence change (`check_compaction`, at most once a frame, `try_lock`). About
  1,400 lines in C++ and Rust against files this tree has reworked (`shim.cpp` has the size-segregated pools
  and tight alignment, `pager.rs` is half again vodka's); not portable and provable in this round's time. With
  3.1's gate it would act only near the budget, which a 16 GB card seldom reaches. Candidate for a later
  round, gate included.
- 88d765f's GPU detile scratch pool (`detile_gpu.rs`): part of wave 6B's GPU detiling (#5479), ported by
  another agent this round, not this one.

### New switches

- `CMAC_FIXED_TILE_HEAPS`: on. Ray tracing's fixed tiles in 4 MiB card heaps of their own.
- `CMAC_BARRIER_MERGE`: on. Same-sync merge and aggregate-aware subsumption of a call's global barriers.
- `CMAC_TEX_BLOCK_STREAMING`: on. 128 MiB streamed-texture heaps on a card with room.
- `CMAC_D3D12_DRED=hw`: a new word of an existing switch (unset as before: off).

`docs/parity-classes.txt` in the main tree has no line for the three new switches (cmac only, no
Mudskipper twin), left to the coordinator.

## 2026-12-11: round 6, vodka's experimental Frame Warp (NVIDIA Reflex 2)

Nothing was ported. Branch `wip/framewarp` has no commits for this area and `nvidia/cmac` is unchanged.

- **Frame Warp, Reflex 2 only** (vodka, skuza-oss/vodka, GPL-3.0-or-later; author skuza-oss; 3c70b8f, a1070b5,
  09a4fe7, a207513 and the camera prediction and "keep Frame Warp INI-only" parts of 360e65a, end state as of
  `origin/main` 88d765f): at present time it shifts the HUD-less 3D picture toward the newest mouse or stick
  aim (input newer than the rendered view, with a radial angle budget of 1.9 degrees and an orbit worked out
  from recent camera positions), then draws the HUD on top unwarped. It is off by default and turned on only by
  `frame_warp = on` in `settings.ini` (page Picture). After 360e65a that key is INI-only: it is kept in the
  file but neither vodka's F10 menu nor vodka's launcher lists it, and it has no environment variable of its own.
  Its tuning variables are `CMAC_FRAME_WARP_WITH_FG`, `CMAC_FRAME_WARP_MAX_DEG`, `CMAC_FRAME_WARP_INPUT_DELAY_MS`
  and `CMAC_FRAME_WARP_TRACE`, and `CMAC_LATEWARP_PATH` names the DLL's folder.
  **Left out, as the job's stop rule says.** The end state needs NVIDIA's `nvngx_latewarp.dll` (NGX feature 15),
  and this tree does not carry it. Checked: `git grep -i latewarp` finds nothing in the worktree. The DLSS pack
  (`apps/mudskipper/build.rs` `dlss_pack`, every file of the repository's git-ignored `dlss` folder) holds
  `nvngx_dlss.dll`, `nvngx_dlssg.dll`, `sl.common.dll`, `sl.dlss.dll`, `sl.dlss_g.dll`, `sl.interposer.dll`,
  `sl.pcl.dll`, `sl.reflex.dll` and their licence texts, and no `nvngx_latewarp.dll`. Vodka does not ship the
  file either. Its code looks for it beside the program, in `dlss\` or `streamline\`, in the folders
  `CMAC_LATEWARP_PATH`, `CMAC_DLSS_PATH` or `CMAC_STREAMLINE_DIR` name, and last in the NVIDIA driver's
  over-the-air model store (`C:\ProgramData\NVIDIA\NGX\models\latewarp`), which the driver fills by
  downloading. That store is not on the user's PC either. No DLL-free part is left: 3c70b8f also had a
  native D3D12 compute reprojection and an "async reprojection" mode that worked without the DLL, but a207513
  removed both, so vodka's end state is Reflex 2 only. Porting the earlier compute path would not be vodka's
  end state, and porting only the input and overlay hooks would be a part-port with nothing behind it.
  A part-port was not allowed, so nothing went in.

### For a later port, if NVIDIA's `nvngx_latewarp.dll` is ever carried

- Vodka's hooks outside `framewarp.rs` would go into: `cmac-gpu` `dlss.rs` (NGX search path list),
  `dlssfg.rs` (capture of depth and camera, `take_for_framewarp`, the warp with frame generation), `host.rs`
  (the warp before HUD planes, `before_resize`), `overlay/perf.rs` (the expanded overlay's frame warp rows),
  `pipeline/manifest.rs` (`CMAC_LATEWARP_PATH`, `CMAC_FRAME_WARP` as runtime-only), `cmac-game` `settings.rs`
  (the `frame_warp` entry and `Setting::ini_only`), `cmac-hle` `settings.rs`, `settings/file.rs` and
  `settings/menu.rs` (INI-only filtering), `firstperson.rs`, `modules/gameinput.rs` and `mouselook.rs`.
- Vodka's off path is not fully free of work, so a port would have to gate these behind the mode:
  `dlss.rs` calls `latewarp_search_dir()` at every NGX start even with Frame Warp off, which scans several
  folders and the driver's model store four levels deep and may add a folder to NGX's search list;
  `dlssfg::dispatched` takes `snapshot_consumed()` every frame when frame generation is on;
  `mouselook.rs` after 360e65a resets the look latch on every discard (`discard_raw`) and calls
  `mark_input_consumed` on every fresh drain whether Frame Warp is on or not, which changes input timing
  with it off; `gameinput.rs` always calls `set_menu_locked` and `record_stick`.
- What the launcher (`apps/mudskipper`) would need: copy `nvngx_latewarp.dll` with the other DLSS files (the
  DLSS files page and the DLSS pack), pass its folder as `CMAC_LATEWARP_PATH` or keep it in the DLSS folder
  `CMAC_DLSS_PATH` already names, and keep `frame_warp` out of any settings page, as vodka's launcher does
  after 360e65a (it is INI-only). Vodka's own launcher change (`launcher/src/controls.ts`, a Frame Warp row
  added in 3c70b8f and removed again in 360e65a) needs no counterpart.
- Credit, if ported: vodka (skuza-oss/vodka, GPL-3.0-or-later), author skuza-oss.

## 2026-12-11: round 6, vodka v0.6.0: submission, pipelines, RT and picture fixes

Branch `wip/vodka6-gpu`. Source: vodka (skuza-oss/vodka, GPL-3.0-or-later), range 8c65543..origin/main.
All work is in `nvidia/cmac` (CMAC for NVIDIA). Nothing in the Mudskipper engine or `apps/mudskipper` was touched.

### Taken

- **Ordered submit-ahead** (vodka c0014e1, skuza-oss; LarpCity #5706). A FIFO worker thread
  (`cmac-gpu` `submitahead.rs`, new) sends the title's command list submissions, signals and waits in the
  order they were made, so the title's thread does not wait on the submission work. `queue.rs` hands
  `submit_cut`, `signal` and `wait` to the worker while it is on. The worker is drained before a fence
  wait with no event (`fence.rs`), before the held line is released, at present, before suspend and for a
  null-queue execute. The 5 s meter line reports its counts. Switch `CMAC_SUBMIT_AHEAD`, **off** unless
  set to 1 (vodka's and LarpCity's default). PIX markers are not routed through it (debug only).
- **Volumetric froxel shader** (vodka c0014e1; the shader is OceanDrive's, SpaYco and contributors,
  GPL-3.0). `shaders/replace/6697dff15287e544.compute.hlsl` and `volumetric_froxel_march.hlsli`, byte
  copies with a credit comment. No switch: shader replacements follow the existing replacement switch.
  The root `rt::replace` test passed after it (9 passed).
- **GPU detiling of streamed block-compressed levels** (vodka 682ed12, skuza-oss; LarpCity #5479).
  `cmac-gpu` `detile_gpu.rs` (new) is a compute shader that detiles a streamed level on the card. `mips.rs`
  sends eligible changed levels to it as `Op::GpuUpload`: whole rows, depth 1, no hashing. Everything else
  stays on the CPU path. `host.rs` `mips_send` records the dispatch and the copy into the texture, and
  keeps the scratch buffers alive until the copy is done. Vodka's origin/main version of the file is
  used, which includes 88d765f's bounded scratch pool (8 MiB arenas, at most 2). Switch
  `CMAC_GPU_DETILE`, **on** unless `0` or `off` (vodka's default). Its hardware test
  `gpu_matches_cpu_detile_byte_for_byte` passed on the RTX 5070 Ti with the debug layer clean.
- **Shoreline blue fringe** (vodka f66e98a; vodka pull request #443 by rison1337). In the alias pool
  (`poolheap.rs` `lay_out`), the shoreline pass's RGBA32F storage texture and the packed-float render
  target never share host memory unless they share all their bytes. Their host layouts differ, and the
  partial overlap showed as a blue fringe at water's edges. Switch `CMAC_ALIAS_FLOAT_APART`, **on**
  unless `0` or `off`. Only the placed packer is covered; this tree has no tiled packer (that comes with
  wave 1).
- **Fed heap wait backoff** (vodka f66e98a). In `heapfeed.rs` `writers_done`, after its spins and 256
  yields the wait sleeps 1 ms at a time, so a higher-priority submitting thread cannot starve the title's
  writers. Switch `CMAC_FEED_WAIT_SLEEP`, **on** unless `off` or `0`.
- **Relay priority default** (vodka f66e98a, after Xmarc/recompdev): vodka makes ABOVE_NORMAL the default
  for the relay and lander on every processor count, MMCSS "Games" only when `CMAC_MMCSS_RELAY=1`. Ported in
  the worktree, then **not taken as the default** when merged (2026-12-11, the coordinator): the user's rule keeps an
  existing default until they say otherwise, and a tester's 9800X3D (16 logical, not hybrid) had CMAC's best lows
  of the three engines with MMCSS on. So MMCSS above 12 logical processors stays the default; `CMAC_MMCSS_RELAY=0`
  gives vodka 0.6.0's above normal (worth an A/B on a hybrid processor).
- **Fat LTO** (vodka f66e98a). `[profile.release]` now uses `lto = "fat"` instead of `"thin"`. The diag
  and tracy profiles inherit it. `Cargo.lock` is unchanged. Release links take longer.
- **Replacement shader build lock** (vodka 2185717). `apps/cmac/build.rs` holds
  `target/shader-replace.lock` over the freshness check and writes, so debug, release and test builds
  cannot rename the same staging file under each other. Vodka's `File::lock` is newer than this
  workspace's minimum Rust version (1.88). The lock here is the file opened with no sharing, retried
  every 100 ms for up to 30 minutes. No switch: build only.
- **Hitch line** (vodka 360e65a, skuza-oss, adapting recompdev/tequila b1bafc74, GPL-3.0). A presented
  frame whose interval reaches `CMAC_HITCH_MS` (default 65; `0` turns it off) is logged at warn, outside
  the menu's hold. The line gives the frame's present, frame generation, preparation, pre-preparation,
  GPU wait, translator wait, Reflex sleep, frame pacing wait, fed heap wait and pipeline wait. It also
  gives the draws and the pipelines being made. The times overlap across threads and cannot be summed.
  The counters are in `host.rs`, fed from `thin.rs`, `reflex.rs`, `frame.rs`, `heapfeed.rs` and
  `pipeline/make.rs`.
- **Translator thread priority** (vodka 360e65a, from tequila). The deferred lists' translator threads
  (`list/thin.rs`) run at ABOVE_NORMAL and opt out of Windows 11 power throttling. Switch
  `CMAC_THIN_PRIORITY`, **on** unless `0`, `normal` or `off` (vodka's default). With `CMAC_THIN_CORES`
  set to `1`, `fast` or `pcores`, they are bound where the title's frame threads are. That switch is
  **off** unless set.
- All the new switches are listed as runtime-only in `pipeline/manifest.rs` (`RUNTIME_ONLY_VODKA6_GPU`),
  so they never change the warm pipeline blobs' identity.

### Already in this tree

- **Wave 8** (vodka 05788f5: LarpCity #2004, #5484, #5507) is already here from the earlier LarpCity
  syncs: meshlet bounds checks and the NaN/Inf BLAS sanitize in `rt.rs`, the deduplicated copy barriers
  (`pre_copy_uav_targets`) and the cross-queue RT ordering test in `host.rs`. Nothing was ported.

### Left out

- **Keep DLSS Super Resolution with Ray Reconstruction** (f66e98a): this tree has no Ray Reconstruction.
- **Fed heap direct path backoff** (f66e98a, `heapfeed/direct.rs`): that file comes with wave 2, which
  is another agent's.
- **Tiled half of the shoreline fix** (f66e98a): it needs wave 1's tiled packer (LarpCity #5693). Whoever
  ports wave 1 should apply `incompatible_float_alias` there too.
- **Preloading the no-depth graphics pipelines** (7240810) and **preloading before cutscenes** (3db3d95):
  both are built on vodka's lazy pipeline tiers and asynchronous geometry pipelines. Neither is in this
  tree, and asynchronous geometry pipelines were left out on purpose in round 5. This tree keeps drawn
  pipelines through LarpCity's own mechanism when they are made. Keeping every never-drawn no-depth
  pipeline resident is a memory trade-off on a 31 GB PC, left for the user to decide.
- From 360e65a:
  - **Camera prediction and Frame Warp**: these belong to the Frame Warp agent.
  - **Background workers on efficiency cores** (`CMAC_BG_ECORES`) and the "effective frame threads"
    count: these need `cmac-hle` placement, storage worker and pipeline worker changes. This tree's
    placement module, storage scheduler and pipeline worker count differ from vodka's (there is no
    `sync_worker_priority`), so the change would be a heavy adaptation that cannot be proven without a
    game run.
  - **Broader graphics pipeline retention** (`CMAC_KEEP_GRAPHICS_PIPELINES` base/all): built on vodka's
    preload tiers.
  - **`CMAC_PIPELINE_BANNER`** startup mode and **`CMAC_IN_WORLD_PIPELINE_WORKERS`**: this tree's
    progress banner and worker count are not vodka's.
  - **The DLSS frame generation pause reasons**: Frame Warp agent's file area, and a log detail only.
  - **The launcher and settings parts.**

### For the coordinator

- `docs/parity-classes.txt` needs lines for the new switches. These are cmac-only (NVIDIA path):
  `CMAC_SUBMIT_AHEAD`, `CMAC_GPU_DETILE`, `CMAC_ALIAS_FLOAT_APART`, `CMAC_FEED_WAIT_SLEEP`, `CMAC_HITCH_MS`,
  `CMAC_THIN_PRIORITY`, `CMAC_THIN_CORES`. The existing `CMAC_MMCSS_RELAY` line ("raised by processor count") stays right: that default was kept.
- 88d765f's `detile_gpu.rs` scratch pool bound was taken with 682ed12, because the file is new in this
  branch. The memory agent should not port that part again.
- If wave 3's `made_ahead` lands in `mips.rs` `landed`, its condition should also count the GPU detile
  ops: `d.upload.is_some() || !d.gpu.is_empty()`.
- The ignored file `crates/cmac-formats/src/bcpack-tables.bin` was missing from this worktree, and
  clippy cannot build without it. It was copied read-only from the main tree into the worktree. It is
  gitignored and not committed.

## 2026-12-12: round 7, LarpCity main 53ce8118..aad142541

LarpCity's main (larpcity/larp, GPL-3.0-or-later) from our round-6 sync 53ce8118 to forge/main aad142541, 305
commits, merged into the CMAC Engine (`nvidia/cmac`) by the three-way method of earlier rounds: for each file a
taken commit changes, `git merge-file` of this tree's file against the commit's parent and the commit itself, then
every conflict read by hand. Every code change carries a comment with the pull request, its author, the source
commit and the date. Branch `wip/cmac-up7`, base 3104b01; commits listed at the end.

### Taken

Shader translator (`crates/cmac-shader`; its sources are part of the shader cache's key, so every player's
programs are translated once more on the first start after this round):

- #6196 (ExzoTikStyle, with vanya890; after #3913 by ZerefDragnee1l), 51ad22ead: an instruction's words and
  operands are kept inline (no heap allocation per decoded instruction) and the IR's register reads are made once.
  Same output, translated faster. In `gfx10/fields.rs`, `gfx10/mod.rs`, `ir.rs`, `ir/tests.rs`, `emit/lower.rs`,
  `emit/sites.rs`, `emit/sites/plan.rs`, with its test `tests/perf_parity.rs` (one `256 + 0` written `256` for
  the code checker). Its test pinned LarpCity's own DXIL bytes; ours differ (this tree's translator carries
  other ports), so six of the nine values are now ours. They were checked the same with #6196 taken back out of
  this tree, so #6196 changes no byte of our output.
- #4316 (ilovetoscam), f2cb0c1de: DXIL bitcode is written straight to bytes, not to words copied into bytes at the
  end (`emit/bitcode.rs`), with its test.
- #5017 (Aiden Cabrera), bc75693d3: the translator speedups were already here (vodka); only its test
  `fx_words_hashes_a_boxed_condition_set_as_its_slice` (`structure.rs`) was new and is taken.
- #5515 (Vezlin1), fd9ea6beb: `norm_quotient`'s divide and remainder loop is a bit-exact two-step float split
  (`emit/lower.rs`).
- #4501 (hol0slic3r), 729e24ee4: integer median bounds and extreme operands are folded (`emit/lower.rs`).
- #3387 (Xyzstk), 55f2ee00e: a partial host wave in a group of mixed sizes gets the last thread range
  (`emit/lower.rs` `wave_base`), with its new tests `emit/tail_tests.rs` (listed in `sources()`).
- #5970 (ExzoTikStyle), c50948c19: `SLOT_STRIDES` slot words are found through composite descriptors.
- #2095 (egemego), d09d7bbb7: bitwise abs/neg source modifiers, `v_cvt_rpi_i32_f32` without double rounding,
  `v_interp_*_f16` modifiers and `image_get_lod`'s slice read are right.
- #5272 (RedactedMule), f1187e4b1: the SM 6.6 card tests are skipped cleanly without a capable device (tests only).
- #4871 (montesbelosent-cloud), 35746f066: seven hand-written ray-query replacements in `shaders/replace` clamp a
  negative TMin (0273..., 0873..., 51ad..., a1b2..., afee..., b0f7..., e8c9...). None of the seven is
  Darner-credited. A negative TMin is invalid in D3D12; the translator already clamps its own (`clamp_tmin`).

GPU (`crates/cmac-gpu`):

- #6127 (Jeff Mitchell), b6326a02c: while DLSS or FSR upscales, the render size is held so neither side passes
  4096 pixels, the most the title's tiled lighting lists (256 tiles of 16 pixels); past that line the picture went
  unlit. Only outputs whose render side would pass 4096 change (for example `native` at 5120x1440 renders
  4096x1152). Behind our new switch `CMAC_RENDER_LIT_CAP`, on (upstream has none; it fixes a visible bug, and
  nothing below 4096 a side changes); `0` renders the size asked, as before. `dlss.rs`.
- #6123 (Logan), 88394f664: the early-fence-wait fix itself was already here (vodka 88d765f, our comment kept); its
  test `early_fence_wait_does_not_create_a_host` and the shared run-alone test helper are taken (`host.rs`).
- #3518 (Zeref), 013de34b6: `GetCachedBlob`'s pointer and length are checked before a slice is made of them
  (`pipeline/blobs.rs`), with its test.
- #4133 (Zeref), da861bfdd: the null-fill block is sized to the fill, and the sampler heap keeps its linear
  fallbacks (`descriptor/host.rs`); our fallback writes stay, both tests kept.
- #6050 (vanya890), 7605b3868: a 1 MiB scratch chunk tier between the small and large ones (`host.rs`).
- #2214 (gaoxin), ee0010673: clustered copy planning checks and inserts an interval in one pass (`host.rs`
  `Spans::add_if_uncovered`, `try_add_disjoint`; the old pair kept for tests).
- #6116 (vanya890), 99f056396: a D3D12 host that cannot start says why (no device, or a setup step that failed),
  in the log and in the troubleshooting page's `78` row (`host.rs`). Our #5437 note kept beside it.
- #6111 (vanya890), 205df7dde: Streamline frame generation counts and logs why a frame is not given to it
  (`dlssfg.rs`). Log only; DLSS frame generation stays NVIDIA's frame generator.
- #6107 (vanya890), 79ada1ffd: `GetFrameStatistics` answers "not available" rather than zeros (`frame.rs`).
- #5850 (RedactedMule), b44b6c9ed: switches read by hand are trimmed (cmd keeps the space in
  `set X=1 && ...`): `bcpack.rs` (cmac-formats), `cardmem.rs`, `descriptor/host.rs`, `descriptor/host/stripes.rs`,
  `finals.rs`, `heapfeed.rs`, `host.rs`, `memory.rs`, `mips.rs`, `passrec.rs`, `pipeline/host.rs`,
  `pipeline/make.rs`, `regions.rs`, `writers.rs`, `dstorage/store.rs` (cmac-hle), `emit/host.rs` (cmac-shader),
  `cmac-tracy`. Values that were read right before read the same.
- `pipeline/manifest.rs`: `CMAC_CRASH_DUMP` and `CMAC_RENDER_LIT_CAP` listed runtime-only (`RUNTIME_ONLY_UP7`),
  so neither changes a pipeline's identity.

HLE, loader, core and the app:

- #4913 (s3lverd), 9670f4c6e: work the title schedules holds its own call and runs only while that call is still
  the one on its block, so a canceled call's queued work no longer runs or completes a newer call (`xasync.rs`).
- #4991 (startRED), 205179455: the console instruction handler asks `QueryWorkingSetEx` before `VirtualQuery` for a
  resident writable page (`cmac-loader` `console_insn.rs`, one more windows-sys feature,
  `Win32_System_ProcessStatus`, no new crate). Two counters added to our `report!`.
- #6188 (ExzoTikStyle, with vanya890; after #1832 by smacket-dev), 83dd1af61: a crash nobody handles writes a memory
  dump next to the crash log (`cmac-loader` `crash_dump.rs`, new; `crash.rs`). `CMAC_CRASH_DUMP`: `small` by default
  as upstream (about 250 MB), `full`, or `0`; the newest 3 kept. Our hang dumps (`minidump.rs`, `CMAC_DUMP`) are
  untouched. The troubleshooting text upstream added names the title's files, so ours was kept and the switch is
  in `docs/environment-variables.md`.
- #6110 (vanya890), 08ecc8198: the crash report goes on when stderr cannot be written (`crash.rs`).
- #2755 (Thiago Diogo), e59310e27: a console line that cannot be written no longer ends the game: `println!` and
  `eprintln!` go through `cmac_core::out` (new) in cmac, cmac-gpu, cmac-hle, cmac-loader, cmac-shader and
  cmac-tracy. Our #3313 line in cmac-hle kept.
- #3056 (vanya890), d05f66c16: DirectStorage's wait samples are a bounded reservoir (diagnostics).
- #2436 (couldbelightz-glitch), f2905a2a7: the haptics ring copies samples in contiguous runs.
- #2903 (HolyRoses), 96932eb17: the APU batches unchanged unity-pitch interpolation.
- #3827 (vanya890), 845a27ae0: repeated spatial-audio start lines are coalesced.
- #6130 (Jeff Mitchell), 6bf24d1fb and #4153 (GhostCode), 6cb922133: tests only (runinfo lock, range allocator
  contention). The #4153 test casts its functions through `*const ()` for this compiler.
- One test in `emit/lower.rs` (#2095's) had `| 0u32` dropped for the code checker.

### Already here

- #3326 (late submissions split): vodka's send-as-prepared (`CMAC_SEND_AS_PREPARED`).
- #3635 (detiles on four threads): vodka's detile threads.
- #3732 (texevents read_late reservation): ported in round 6 from its open PR with the epoch fix
  (`CMAC_LATE_READ_UNDO`, on); the merged version is the same.
- #6005 (refused replacement pipelines retried from the translation): vodka 490597c (`CMAC_REPLACE_FALLBACK`).
- #6123's fix (vodka 88d765f), #5017's speedups, #3958, #3586.

### Left out

- #6202 (shader-cache native metadata and bounded background writes, supersedes #3941): it rewrites the cache's
  entry path and the rules by hash that vodka's screen-effect strips (16cf2f1, c8f4ca2, after Darner's
  `shader_cache`) and MiniXS's DXIL shedding are built on: 35 conflicts, about 830 lines, in `shader_cache.rs`,
  `pipeline.rs`, `emit/by_hash.rs` and `emit/mod.rs`. A safe merge needs a round of its own with a game run.
- #6204 (RT structures kept whole): its behaviour changes apply only to NVIDIA under Wine; native Windows is
  unchanged by its own description.
- #5655 (`CMAC_VIEW_AGE`): on under Wine only, off on Windows; Wine is left out.
- #6151 (midframe pacer default by graphics queue count): Wine/vkd3d-proton only.
- #1879 and #6214 (safe mode and crash-loop recovery): built around the mods folder and MFG-Unlocker (never
  ported), and it turns DLSS frame generation off and lowers budgets; the launcher has no path to it.
- #1446 (F9 panel shows Streamline's presented fps): a panel change that conflicts with our panels (menus are
  kept one to one with the AMD engine); for the coordinator.
- #6182 and #6145: tests only, on code that differs here.
- #3825 and #3832: picture detail, not a fix of a visible bug.
- #6121, #5459: AMD only (AMD cards do not play this engine). #6120: not applicable here.
- #5857 (the release line merged into main): AMD, Linux and Wine; its Windows fixes are already here.
- CI, docs-only, tools, agents and Linux/Wine items: #6007, #5996, #6148, #5647, #2243.
- Features: #5656, #2767, #4160, #6109, #3524, #3534, #6034, #6054, #6033, #2985, #1552, #3200, #6184, #2930,
  #4738. Italian locale #2688. #2113 (VirtualAlloc measured through the memory API set): measurement only.

### Defaults upstream changed that this tree overrides

None found among the taken commits; every taken switch keeps upstream's default (`CMAC_CRASH_DUMP=small`) or is
ours (`CMAC_RENDER_LIT_CAP`, on).

### New switches

- `CMAC_CRASH_DUMP` (upstream's): `small` (default), `full`, `0`.
- `CMAC_RENDER_LIT_CAP` (ours, with #6127): on; `0` renders the size asked.
Both need a line in `docs/parity-classes.txt` (NVIDIA engine only).

### Commits (branch `wip/cmac-up7`)

- 002c3ee fix(cmac): larpcity round 7 crash, console and hle fixes
- 7d4c0e8 perf(cmac): larpcity round 7 shader translator speed and fixes
- 2a1ef04 fix(cmac): larpcity round 7 gpu fixes and lit render size cap
- fdd3d9d test(cmac): pin the cmac engine's own dxil in the perf parity test

## 2026-12-12: round 7, vodka v0.6.0..v0.6.3 and vodka open PRs

Branch `wip/cmac-vodka7` (from 3104b01). Source: vodka (skuza-oss/vodka, GPL-3.0-or-later), the commits
after this tree's last vodka round (v0.6.0, 88d765f) up to tag `v0.6.3` (b419376, = `origin/main`), engine
side only (vodka's Tauri launcher, updater, installer, packaging, CI and scripts were not looked at for
porting). Every item was checked against this tree's code, not only the notes. Nothing was run in the game.
All work is in `nvidia/cmac` (the CMAC Engine). Nothing in `crates/mudskipper-*` or `apps/mudskipper` was
touched.

### Taken

- **Shared texture upload arenas** (vodka a3afc7a, v0.6.1, by skuza-oss, its adaptation of iPixzl's texture
  streaming work, "reduce texture loading stalls that can cause frame drops when aiming or during
  gunfights", vodka issue #680). `cmac-gpu` `texevents.rs` `upload_then`: a thread short of room in the
  32 MiB upload arena takes a spare arena, else waits (up to 2 s, `ARENA_WAIT`) for the one another thread is
  making, else makes it and keeps it as a spare (at most two, `SPARES`), instead of every thread making an
  arena of its own and all but one being let go (each a driver call on the reading thread). With the second
  switch the next arena is made on a thread of its own (`cmac-upload-arenas`) once a quarter of the current
  one is cut. This tree's `upload_then` was vodka 0.6.0's line for line, so the change went in as it is.
  Switches **`CMAC_UPLOAD_ARENA_SHARED`** and **`CMAC_UPLOAD_ARENA_AHEAD`** (vodka's names, in
  `perf_flags.rs`): both on, `0`/`off` as before. Tests: vodka's two (`texevents::arena_tests`).
- **Decoded zlib working set** (vodka bc10254, v0.6.2, "smoother camera zoom": "the game now reuses recently
  decoded textures"; vodka measured the median slowest frame per zoom fall from 62.8 ms to 45.1 ms).
  `cmac-hle` `modules/dstorage/inflate_cache.rs` (new, vodka's file with the comments ours) and
  `dstorage.rs` `execute`: plain zlib storage requests (no BCPack) of 4 KiB to 4 MiB are answered from their
  decoded bytes kept in RAM, a file's by its open (`File::generation`, new for every open) and the range
  read, a memory source's by the blake3 hash of its bytes, so a source overwritten between reads is never
  answered from old bytes. Sixteen shards with a second-chance eviction. The bytes written are the decode's.
  Budget by installed RAM: 768 MiB at 48 GiB or more, 512 MiB at 24 GiB or more (the user's 31 GB PC), 192
  MiB at 15 GiB or more, none below. Switches **`CMAC_INFLATE_CACHE_MB`** (vodka's; `<n>` MiB up to 2048,
  `0` off; trimmed here) and **`CMAC_INFLATE_STATS`** (`1` logs the hits every 1,024 requests). Tests:
  vodka's four.
- **Responsive startup input** (vodka b419376, v0.6.3, its issues #756 and #781). `cmac-gpu`
  `pipeline/make.rs`: `holding_input` (the input gate `cmac-hle` `gameinput.rs` reads) lets the menu's input
  through during the startup compile where the render phases' wait is placed (`PHASES_HOOKED`, set by the
  detour before the title runs); pressing start loads the world, and the title waits at its render phases
  until the queued pipelines are made, as a first run's second batch always did. The compile itself goes by
  the new `startup_active` (the old hold): the burst of workers (`leaves`), their priority (`raised_now`),
  the driver compiler's priority (`bulk_building`), the commit wait, the "waited in play" line
  (`long_in_play`) and the hitch line (`host.rs`) are unchanged. Ours on top of vodka's: the world-load
  window (`CMAC_KEEP_WORLD_LOAD`, on here) opened only at the hold's end, so a world load begun during the
  compile would not keep its second batch; `render_phases_building` (called by `apps/cmac` `hooks.rs`
  `phases_created` before the title's routine) opens it there when the compile is still under way and the
  input was let through (`WORLD_LOAD_BEGAN`, `world_load_hold`). Switch **`CMAC_STARTUP_INPUT`** (new;
  vodka has none): on, `0`/`off` keeps the hold as before. A build without the detour keeps the hold. Test:
  `only_a_placed_render_phase_wait_lets_the_menus_input_through` (vodka's gate cases plus ours).
  Scripted input (`gameinput/script.rs`, `input_given_at`) still counts from the compile's end.
- **Nightclub fog: the local-light march retired, behind a switch that starts off** (vodka a3afc7a,
  v0.6.1, its issues #663 and #675). Vodka 0.6.1 retires the volumetric froxel light-march replacement
  `6697dff15287e544.compute` (taken in round 6 from vodka c0014e1, OceanDrive's shader) because it leaves
  bright blocks in nightclub fog, so the title's own program runs. It changes the picture, so here it waits
  behind **`CMAC_RETIRE_LOCAL_LIGHT_MARCH`** (new): off; `1`/`on`/`true`/`yes` retires it (`shader_replace.rs`
  `entry`, `retired_for`). The shader file stays. The replacements' identity (`identity`) changes only with
  the switch on, so the warm manifest of a run without it is kept. Not Darner-credited code. Test:
  `the_local_light_march_is_retired_only_when_asked`.
- Warm manifest (`pipeline/manifest.rs`, `RUNTIME_ONLY_VODKA7`): `CMAC_UPLOAD_ARENA_SHARED`,
  `CMAC_UPLOAD_ARENA_AHEAD`, `CMAC_INFLATE_CACHE_MB`, `CMAC_INFLATE_STATS` and `CMAC_STARTUP_INPUT` leave
  the manifest's identity (none is part of a pipeline's description; vodka lists the two arena switches
  runtime-only too). `CMAC_RETIRE_LOCAL_LIGHT_MARCH` stays in it (it changes a pipeline's shader).
- Docs: `nvidia/cmac/docs/environment-variables.md` rows for the six new switches and a line on the
  world-load window under `CMAC_KEEP_WORLD_LOAD`.

### Already here (nothing to do)

- **Aligned DLSS reflection tiles** (vodka b419376, v0.6.3, its issue #807): vodka 0.6.2 had made scaled
  DLSS sizes pixel-exact, which broke the title's 16-pixel tiles (lines on reflective surfaces), and 0.6.3
  put the 16-pixel alignment back for scaled modes. This tree never took 0.6.2's pixel-exact sizes:
  `cmac-gpu` `dlss.rs` `render_size` always rounds to whole 16-pixel tiles. The one difference left is
  vodka's native DLAA at the exact output size (1080 lines render 1072 here); not taken, a picture change
  for 1080-line outputs only (1440 and 2160 are whole tiles already).

### Left out, and why

- **Van break-in mouse route** (vodka b4006e4, by Joldibaev, its PR #683, issue #674): it adds two action
  hashes to vodka's `native_actions.rs` `MINIGAME_RIGHT_STICK_HASHES`, the list behind vodka's camera-look
  fallback by enabled actions. This tree has no such list or fallback (`git grep` finds no
  `native_actions`): its mouse goes to the right stick in a minigame by the look block's own state
  (`cmac-hle` `mousehook.rs` `LOOK_LOCKED_BY_BLOCK`, from vodka 8c65543). Whether that already catches the
  van's break-in needs a game run; worth a try in the game (hold Alt for the right stick otherwise).
- **Shader discovery and the second pass's skipped reads** (vodka f00a768, by Altroo, its PR #690): it
  changes vodka's `cmac translate` shader preparation (`prepare_shaders`, a counting pass, then a second pass
  that rereads every file). This tree's `translate.rs` has no `prepare_shaders` and reads each file once.
  Nothing to port.
- **The rest of a3afc7a's iPixzl work**: textures committed not resident and made resident by a paging
  queue that the host queues wait on (`residency.rs`, `CMAC_ASYNC_RESIDENT`, with `residency::settle` before
  every view and queue waits in `host.rs`), one heap creation per kind at a time and upload heaps made
  ahead and kept (`heaps.rs`, `CMAC_HEAP_GROW_ONE`, `CMAC_UPLOAD_HEAP_RETAIN`), the pooled mip read buffers
  (`mips.rs`, `CMAC_MIPS_READ_POOL`, with `dstorage.rs`'s zeroed tails), and D3D12MA's allocation-info cache
  and narrowed heap search (`d3d12ma/shim.cpp` and `D3D12MemAlloc.cpp`, `CMAC_TEXTURE_ALLOC_INFO_CACHE`,
  `CMAC_TEXHEAP_FAST_SEARCH`). About 900 lines across resource creation, queue submission and this tree's own
  allocator shim (size-segregated pools, tight alignment); the residency part changes when every streamed
  texture becomes usable and cannot be proved without the game. Not portable and provable in this round's
  time. Candidates for a later round; the arena part (above) was the self-contained piece.
- **The rest of v0.6.2's streaming and binding work** (bc10254: LarpCity PRs #4910 by s3lverd, #5400 by
  qwe4559999 and #5698 by MrHumanRebel; vodka PRs #664, #682, #688 and others): `texevents.rs`'s
  `handles_sent` batch and `distinct_handles`, `descriptor/stage.rs`'s `mips_changed`, `descriptor.rs`,
  `draw.rs`, `pipeline/created.rs`, `ownedslab.rs`, `poolheap.rs` and `mips.rs` (about 2,500 lines). Too
  large for this round; the LarpCity parts may come with the LarpCity helper's own round (check for double
  ports). Also not taken: `streaming_workers` (two storage workers on a processor of 12 threads or fewer):
  this tree has no efficiency-core placement for those workers, and the user's 16-thread processor is not
  affected.
- **Series S DLAA** (bc10254, v0.6.2): an experimental new upscaler mode (DLAA at up to 2560x1440 on the
  title's Series S profile, with vodka's launcher and settings rows). A new picture mode, not a speed or
  stability fix; it also needs settings and menu text. Not taken.
- **Launcher, updater, installer, packaging, CI** (vodka eb68b6c, b293c05, 2e252a4, 8ad015a, 1cc3973,
  f6e2b6c and the launcher parts of the releases): not ours.
- **v0.6.2's input, vehicle, prompt and crash-report changes** (`mnk.rs`, `mouselook.rs`, `gameinput.rs`,
  `native_actions.rs`, `settings`): features and fixes against vodka's own input stack, which this tree's
  differs from; not speed or stability.

### vodka's open pull requests (updated 2026-12-11 or 2026-12-12)

`git for-each-ref --sort=-committerdate refs/remotes/origin/pr` lists 283 refs updated on those two days.
They were sorted by subject; the engine speed and stability ones were looked at more closely.

- Taken: **#905** (bc3e152, by rinsrevenge, vodka issue #481: "thread 'cmac-list-5' has overflowed its
  stack" while pipelines were being made). `cmac-gpu` `pipeline/make.rs` `worker_stack` (now
  `worker_stack_for`), `pipeline.rs` `worker_stack_size`, `list/thin.rs` (the `cmac-list-*` translators,
  which make a pipeline a draw waits for on their own stack) and `apps/cmac` `translate.rs` `pool`: these
  threads get an 8 MiB stack (reserved, not committed). Adapted to this tree's existing
  **`CMAC_WORKER_STACK_MB`**: its unset default on Windows changes from the Rust default (2 MiB) to 8 MiB,
  as the source changes it; Wine keeps 64 MiB, `0` keeps the Rust default, `<n>` as before. The translators
  never had a stack size before. Test: `pipeline_threads_have_an_8_mib_stack_by_default`.
- Already in v0.6.1 to v0.6.3 (so covered above): #677 (arenas), #683 (van), #690 (discovery), and the
  v0.6.2 credits list (#603 to #688 by Altroo, #664 by Anon0ne and the rest).
- Looked at and left for a later round (clear fixes, but each touches files this tree has reworked and
  could not be ported and checked in time): #857 (kstaff123, a panic while making a pipeline counted as a
  failure instead of hanging the startup compile; `make.rs` worker loop, needs this tree's
  `forget_described`/`unless_on_disk` paths checked), #856 (kstaff123, zlib blocks whose checksum trailer
  is cut short, vodka issue #827; 258 lines in `dstorage.rs`), #909 (Altroo, pooled command list scratch
  buffers), #889 and #844 (deferred list chunk slots and command streams), #870 (inline descriptor watch
  sets), #804 (heap submissions woken by the last writer), #793 (VRAM headroom before streaming requests
  fail), #783 (first pipeline use on shared shaders), #765 (driver cache scan), #726, #725 and #721
  (descriptor buckets, blend descriptions, retired staged descriptors), #692 (heaps let go only at a reset),
  #695 and #693 (ray tracing scratch and probes), #670 and #669 (sparse heap index, recording priority),
  #919 (a host RAM floor for new card copies), #904 (indirect dispatches split in eight, vodka issue #502).
- Left out by kind: launcher, updater, installer, i18n, docs, CI and tests-only pull requests; input and
  controller features (gyro, DualSense, flight keys, horn key, sprint modes, trigger minigames); ultrawide
  and HDR options; Linux/Wine-only paths (#743 to #747, #649, #356); mod loading (#790); anything that
  downloads at run time (#587, the launcher's own updates); picture changes (#902, #893, #465, #404, #303,
  #312, #330, #331, #533) under the "nothing graphical" rule.

### New switches

- `CMAC_UPLOAD_ARENA_SHARED`: on. Shared texture upload arenas with spares.
- `CMAC_UPLOAD_ARENA_AHEAD`: on. The next upload arena made ahead on its own thread.
- `CMAC_INFLATE_CACHE_MB`: by installed RAM (512 MiB on the user's PC); `0` off. Decoded zlib working set.
- `CMAC_INFLATE_STATS`: off. Its hit counts in the log.
- `CMAC_STARTUP_INPUT`: on. The first menu takes input during the startup compile where the render phases
  wait.
- `CMAC_RETIRE_LOCAL_LIGHT_MARCH`: off. Retires the local-light march replacement (vodka 0.6.1's nightclub
  fog fix); a picture change.
- Existing `CMAC_WORKER_STACK_MB`: unset now means 8 MiB on Windows (was 2 MiB), as vodka PR #905 has it.

`docs/parity-classes.txt` in the main tree has no line for these (cmac only, no Mudskipper twin), left to
the coordinator.

### Checks (2026-12-12, worktree `D:\mudskipper-wt\vodka7`, target `D:\mudskipper-wt\target-vodka7`)

- `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` in `nvidia/cmac`: passed.
- `cargo test --offline --locked --workspace --no-fail-fast` in `nvidia/cmac`: passed (exit 0, no failure;
  `cmac-gpu` lib 1095 passed, 50 ignored; `cmac-hle` lib 639 passed, 8 ignored).
- The root `mudskipper-gpu` `rt::replace` test was not run: no file under `shaders/replace` and nothing in
  the shader translator changed (only which replacement the loader picks, behind a switch that is off).
- Nothing was run in the game.

### Credits

vodka (skuza-oss/vodka, GPL-3.0-or-later): skuza-oss and skuzadev (releases v0.6.1 to v0.6.3), iPixzl (the
texture streaming work vodka adapted in v0.6.1), rinsrevenge (PR #905). OceanDrive (SpaYco and
contributors) for the froxel shader the new switch can retire.

## 2026-12-12: round 7, MiniXS v2.1.3-rc.1..v2.2.0-rc.2 and MiniXS open PRs

Worktree `minixs7`, branch `wip/cmac-minixs7`, base 3104b01. Source: MiniXS (Androtim/MiniXS, GPL-3.0-or-later, by
Androtim and its contributors). The last MiniXS port was tag `v2.1.3-rc.1` (c057e8c, section "MiniXS v2.1.3-rc.1");
round 6 found nothing newer. Since then MiniXS has two commits: d690c55b (tag `v2.2.0-rc.1`, its #633, the
"shader/RT/Linux/DirectStorage/HDR/CPU rollup", a squash of its PRs #562, #586, #600, #613, #619, #622, #623, #626,
#627, #628, #629 and of ports of LarpCity pull requests from the gamingwithhomie/larp collection and of vodka v0.6.3)
and b42c54b2 (tag `v2.2.0-rc.2`, its #637). Every file the two change was read against this tree, and each LarpCity
pull request they carry was looked up in LarpCity's history (forge `main` aad142541) to see whether this tree has it
(merged before round 6's 53ce8118) or whether it is new since round 6 (then the LarpCity main pass of this round takes
it, not this one). Every change here carries a comment dated 2026-12-12 naming MiniXS and the commit.

### Taken

- **Warm manifest kept across pad, upscaler-version and texture-placement changes** (no switch; part of the
  manifest's identity rule). MiniXS d690c55b, its #626 by PEVsufferer. `cmac-gpu` `pipeline/manifest.rs`: a new list
  `RUNTIME_ONLY_MINIXS_220` (kept apart so the shared lists merge as they are), read in `affects_blobs` and checked
  in `runtime_knobs_never_name_a_description_input`: `CMAC_DS_HAPTICS`, `CMAC_DS_LIGHTBAR`, `CMAC_DS_TRIGGERS`,
  `CMAC_DS_TRIGGER_STRENGTH`, `CMAC_HAPTICS_GAIN_DB` (the DualSense's feedback, read in `cmac_hle` `gameinput`),
  `CMAC_FSR_VERSION` (the FidelityFX library's version, `fsr.rs`; LarpCity c092ebec8 lists it too, so the main pass
  may add it to `RUNTIME_ONLY` as well, which is harmless) and `CMAC_TIGHT_ALIGNMENT` (where placed textures go in
  their heaps, `d3d12ma/shim.cpp`; the CMAC speed pack sets it). None reaches a pipeline's description; in the
  identity, changing one threw the whole manifest away, and the next start described every drawn pipeline again
  (a minute or more of worker time). The rest of MiniXS's list was here already (the controls and prompts from
  LarpCity #5890 in round 3, the stall switches, and the places in `PLACES`). Left out of it: `CMAC_KEYBOARD_LAYOUT`
  (not read in this tree) and `CMAC_MFG_UNLOCKER` (a mod loader's switch). MiniXS's test,
  `changing_controls_places_or_texture_placement_reuses_the_warm_manifest`, is taken with this tree's names. A run
  that sets one of these names saves its manifest once anew, then keeps it.
- **`CMAC_LDS_MEET_ALL`** (new switch, **off**; `1`/`on`/`true`/`yes` turns it on; off in MiniXS too). MiniXS
  d690c55b, its PR #562 by baron-of-binary (ef887978). `cmac-shader` `emit/lower.rs`: `lds_meet_all_enabled` (read
  once) and its test seam beside `lds_use`; the three places where `lds_left_out`'s result leaves out a meeting of a
  split wave64 program's two host waves (at a block's start, before its exit, before an LDS read) keep the meeting
  when it is on. `lib.rs`: the name is in `SWITCHES`, so it is part of the shader cache's key (and of the warm
  manifest's). What it fixes: where the analysis misses a dependency across the halves, one host wave reads shared
  memory the other half has not written yet; MiniXS's contributor saw it on NVIDIA as a blown-out white glow in dark
  areas (the ray-traced resolve) and found it gone with the switch on an RTX 4090 under Windows 11. A visible-bug fix,
  so off by default as the round's rule asks; slower where it applies (more meetings). MiniXS's two tests
  (`test_seam_overrides_enabled`, `in_switches_so_cache_key_covers_it`) are in a test module beside the switch in
  `lower.rs` (MiniXS has them in `buffer_tests.rs`, but there the `lower` module is not reachable from the crate's
  root). Docs row in `docs/environment-variables.md`. The comment in MiniXS's says "as the Darner translator does": it
  names another translator, not Darner's lighting; nothing Darner-credited is touched.

### Already here

- The pipeline wait budget's newest frame (MiniXS #627): LarpCity a17f13845, in this tree (`make.rs`
  `run_with_frame_budget`, with its test).
- DirectStorage: a panicking request fails instead of losing its worker (#628) and a queued read keeps its file open
  (#629): this tree has LarpCity's versions (`dstorage.rs` `run_job` under `catch_unwind`, and `QueuedRequest`, which
  holds a reference on the file until the read has run or is dropped, with tests).
- The mirror makeup fix (MiniXS #600, LarpCity #3260 and #3261), the `tdr` command (#622, LarpCity #4990, with the
  removal note), LarpCity #5329, #3641, #5604, #4550, #4774 (and the routing of the views' and guards' reads through
  the dispatcher), #2259 (`copy_bracket`), #4195 (`WS_VISIBLE` kept), #4916, #5918, #5980 and #1837: all merged in
  LarpCity before 53ce8118 and in this tree.

### Left to the other passes of this round

- New in LarpCity's main since 53ce8118, for the LarpCity main pass: #6007 (Wine detection), #4871 (seven ray-query
  replacements clamp a negative TMin), #3518 (`GetCachedBlob` guards), #3586 (inline ray TMin), #2903 (audio
  interpolation batching), #2095 (RDNA 2 bitwise abs/neg, `v_cvt_rpi_i32_f32`, `image_get_lod`) and 44b6a8dd (the
  replacement of `0aa7934094794dbf` for RADV, MiniXS #623/#631, which is also a Linux AMD fix).
- vodka v0.6.3's responsive start-up menu input and exact native DLAA size (vodka b4193766, carried in d690c55b's
  `pipeline.rs`, `hooks.rs` and `dlss.rs`): for the vodka pass.

### Left out

- **#637 (b42c54b2), the 8 GB auto stream budget**: it moves the card-size threshold of MiniXS's automatic streaming
  budget floor from 6,200 to 9,000 MiB, so 8 GB cards get the 1,800 MiB floor instead of 2,400: a budget lowered by
  card size, against the user's rule. This tree has no automatic stream budget by card size anyway
  (`compute_auto_stream_budget_bytes` is MiniXS's own `play.rs`/`pager.rs` code). Its two small guards in `host.rs`
  (`centered_rect`'s `max(1)`, `pin`'s null `lparam`) belong to MiniXS's borderless-windowed mode, which is not here.
- HDR interface plane blended against paper white, the overlay's nits, `CMAC_HDR_OVERLAY_NITS` (#619): a picture
  change, not a crash fix.
- Borderless windowed display mode (#613, its locale strings and docs): a feature, not speed or stability; this tree
  has its own launcher and window handling.
- Numbered native-size capture frames (#586, `CMAC_CAPTURE_NATIVE`): a capture tool.
- `CMAC_SHADER_REPLACE` docs (#562's other commit): they describe a binary with an embedded replacement set; this
  tree reads its replacements from a folder only, so the text would be wrong here.
- MiniXS's `NOTICE` and the build fix-up commit (adapter helpers moved, a test tuple): its own credits and layout.

### MiniXS open pull requests updated on 2026-12-11 or 2026-12-12

Listed read-only with `gh pr list -R Androtim/MiniXS --state open`: #639, #636 and #635 (the others folded into
d690c55b are closed).

- **#639** (Rodrigo, de42f0fe, `CMAC_INDIRECT_GUARD=1` clamps indirect records from the start): left out. It turns
  on, from the start, MiniXS's clamp of every indirect execution, which MiniXS turns on after it drops a dispatch
  (`indirect::guard`/`guarded` and its general `bound`). This tree has neither: LarpCity removed that general clamp
  (only split records are clamped, `bound_split`), so the switch would have nothing to turn on, and bringing the
  clamp back is a larger port of an older mechanism. A diagnostic for hangs, not a fix.
- **#635** (Gabriel Amarilha, fd6fa7bb, a per-list memo of `readable`'s answers in `draw.rs` and `HELD_LATELY` from 8
  to 256): left out. It is built on MiniXS's old v2.1.0 line, changes the hot draw path's answers (a stale answer
  would skip a refresh: wrong textures), and its new place for a held copy takes the low bits of a multiplicative
  hash (`copy * K % 256`): the product's low bits follow only the pointer's low bits, which are zero for an aligned
  allocation, so a heap pointer (16-byte aligned) reaches 16 of the 256 places. Unprovable without game runs; not
  ported.
- **#636** (CI: ask for a description in a report): CI, never ported.

### Commits (branch `wip/cmac-minixs7`)

- a91e2d4 `perf(cmac): keep the warm manifest across pad and placement switches`
- a984e82 `fix(cmac): add the off-by-default lds_meet_all switch from minixs`

### Notes

- New switch: `CMAC_LDS_MEET_ALL` (no Mudskipper twin; `docs/parity-classes.txt` in the main tree needs a line).
- Translated output: `lower.rs` and `lib.rs` are translator sources and `SWITCHES` gained a name, so the shader
  cache's key and the warm manifest's identity change once: every player's shaders are translated and their
  pipelines described again on the first start of this build (as with the LarpCity main pass's translator changes).
  With `CMAC_LDS_MEET_ALL` unset the translated code is as before.
- Checks (MSVC, `--offline --locked`, in `nvidia\cmac`, `CARGO_BUILD_JOBS=3`, target `target-minixs7`): `cargo
  clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace --no-fail-fast` passed (44 test
  result lines, 2,741 passed, 0 failed, 76 ignored), among them the new manifest test and the two `CMAC_LDS_MEET_ALL`
  tests. In the worktree root (target `target-minixs7-root`, `MUD_D3D12_ADAPTER=__ci_no_hardware__`): `cargo test -p
  mudskipper-gpu --lib rt::replace` passed (9 passed, 0 failed). Nothing was run in the game; `CMAC_LDS_MEET_ALL=1` is unproven in this tree (no test
  translates a split program with it on).
- For the coordinator: the CMAC speed pack's own switches (`CMAC_SPEED_PACK`, `CMAC_CLEAR_NATIVE`, `CMAC_PLACE_MOVE`)
  are not in any runtime-only list, so turning the pack on or off for an A/B throws the warm manifest away (only
  `CMAC_TIGHT_ALIGNMENT` is covered now). None of them reaches a pipeline's description; a list of their own beside
  the others would keep the manifest. Not done here (outside MiniXS).

## 2026-12-12: round 7, LarpCity open pull requests

LarpCity's forge (git.larpcity.xyz, larpcity/larp) had 910 open pull requests updated between 2026-12-10 and
2026-12-12 (read through its public API, no login; titles, labels, sizes and descriptions treated as data). Of
those, 304 have a title that says perf, speed, stutter, hitch, crash, hang, leak, memory, pipeline, preload or
compile; 155 of them are under 400 changed lines and not for another platform, launcher scripts or CI. Each of
those 155 was checked three ways against `forge/main` aad142541 (what the round-7 upstream helper merges) and
against this tree (branch `wip/cmac-prs7`, base 3104b01): whether its added lines already stand in `forge/main`
or here, and how its own change (its merge base to its head) merges three ways into this tree's files. A pull
request whose change is already in `forge/main` was left to the upstream helper. Taken are the ones that are
one change in one place, read to the end, with the source's tests running here; each behind its own switch,
off, as none is merged upstream, except the one crash fix with tests (#5124), which is on. None changes what
is drawn: each leaves the same bytes, views or copies, only found or made faster.

### Taken (commits of `wip/cmac-prs7`)

| PR | Branch, author | What | Where | Switch |
|---|---|---|---|---|
| #5124 | `pr/host-oom-retry` (liam-mcelhaney122) | An `E_OUTOFMEMORY` from making a command allocator or list, or from a list's reset, went straight to the caller, which for a host list's reopen ended the run. It is now tried again up to five times over about two seconds (10, 50, 200, 500, 1000 ms), the reset allocators kept for reuse let go first, and for three seconds after, idle host copies of title memory go after the shortest wait (2 s). Adapted: the pull request empties one global free list of allocators, which this tree no longer has (upstream #5573's per-thread pools), so each thread's pool is listed when made (`HOMES`) and emptied through that list. The source's six tests pass here. | `cmac-gpu` `host.rs` (`again_on_oom`, `relieve`), `allocators.rs`, `shadow.rs` (`let_go_idle`) | `CMAC_OOM_RETRY`, **on** (a crash fix with tests). `0`: one try, as before. Every card. |
| #4969 | `perf/mip-upload-wc` (owsware) | An unsent loaded mip level the title reads is read straight from its write-combined upload memory, where plain loads are slow (a 206 ms read inside a 238 ms present gap in the pull request's trace). Rows that start on 32 bytes are read with AVX2 streaming loads; the bytes are the same. Its companion #4448 (the read after the lock is let go) is already here. The source's test runs with the switch on and off. | `cmac-gpu` `mips.rs` (`tight_upload`, `tight_rows`) | `CMAC_UPLOAD_READ_STREAM`, off. Every card. |
| #2839 | `heap-pass-own-slots` (TreXito) | After a whole walk of the graphics heap's buffer-view slots, the next pass walked nearly all of them again (70,149 of 72,800 found the same, 60-180 ms of a frame): the pass's own look rewrote each slot and named it for the next pass. The look is marked as the pass's own on its thread (`HeapPassWalk`) and such a rewrite is not named; a title write on another thread still is. The source's two tests. | `cmac-gpu` `descriptor/host.rs` (`note_buffer`), `draw.rs` (`heap_buffers`) | `CMAC_HEAP_PASS_OWN_SLOTS`, off. Every card. |
| #2252 | `perf/draw-watch-buckets` (Kisanae) | The heap pass scanned every watched range of a heap's buffer views for each pass told of changed memory, the first recording CPU cost in the pull request's profile (8,500 to 10,600 draws a frame, i9-12900KS, RTX 4080). The ranges are indexed by the 1 MiB buckets they meet (over 4 MiB apart) and a pass visits only the buckets near the changes, each range once. The source's two tests, the first also against the switch off. | `cmac-gpu` `draw.rs` (`Picks::slots_meeting`) | `CMAC_WATCH_BUCKETS`, off; read when a heap's `Picks` is made. Every card. |
| #5349 | `mcp/sdl-hotplug-scan-v2` (vsf16; a draft upstream) | The SDL thread listed the pads (`SDL_GetGamepads`) at every 1 ms tick. They are listed every 8 ms, or at once when an open pad reports it went; the open pads are still read at every tick. The source's four tests. | `cmac-hle` `gameinput/sdl.rs` (`Thread::tick`) | `CMAC_SDL_PLUG_SCAN`, off. Every card. |
| #5404 (half) | `github-pr/5404` (snakeed, opened on GitHub and copied to the forge) | A copy within one buffer, and a texture copy from an unaligned source, each made a committed card buffer for its staging. With the switch on it is placed in the layer's pooled heaps of the card's memory (`crate::heaps::buffer`, given back when the buffer goes), committed as before where it does not fit. | `cmac-gpu` `list.rs` (`transient_copy_buffer`) | `CMAC_COPY_STAGING_PLACED`, off. Every card. |
| #3751 | `record-thread-priority` (Psy4Jok3r) | Opt-in upstream too: the threads that record the title's lists are raised to `THREAD_PRIORITY_HIGHEST`, the level of the title's job threads (2.3 to 3.6 ms less a frame on an 8-core Ryzen 7 3700X with an RTX 3080 in the pull request; no change when the card is the limit). `ab` alternates at every frame-rate line for an A/B in one run. The mode is read in `list.rs`, not `perf_flags.rs` as in the source, to touch one file fewer. The source's test. | `cmac-gpu` `list.rs` (`recording_priority`), `host.rs` (the meter's line) | `CMAC_OPT_RECORD_PRIORITY`, off (as the source). `1`/`on` or `ab`. Every card. |

All seven are runtime-only: listed in the warm manifest's new `RUNTIME_ONLY_ROUND7_PRS` (`pipeline/manifest.rs`), so
setting one for a run keeps the manifest. None has a Mudskipper twin; `docs/parity-classes.txt` needs a line for each.

### Already in `forge/main` (left to the round-7 upstream helper)

#1552, #1961, #2088, #2113, #2214, #2390, #2436, #2697, #2993, #3004, #3010, #3056, #3091, #3165, #3522, #3635,
#3756, #3825, #3946, #4316, #4448, #4620, #4738, #4774, #4914, #4925, #4974, #4991, #5011, #5017, #5126 (their
change, or a version of it, is in `forge/main`; the pull request is still open on the forge).

### Already in this tree

#2265 (the crash reporter's module path clamp) and #3522 (the loader's per-process staging name), both through
round 6; #2165 (rectangle inputs by slot), #3100 (the recycled draw states' cap), #3118 (the frame-flip scratch),
#3183, #3221, #3242 (RAM-scaled reserves and workers), #4910 (the heap pass's long change logs,
`CMAC_CHANGE_LOG_LONG`, issue #3919), #4136 (the heap pass leaves an unchanged slot in place: `Picks::update`),
#2689 and #3895 (the small streaming categories keep their budget: `CMAC_STREAM_SMALL_KEEP`, from larp-amd),
#4772 (the culling chain's pipelines, two thirds here already).

### Looked at and left

- **#4682** (h1ntdev, no PSO retries after device loss): only after the device is lost, when the run is over anyway.
- **#1586** (recover pipeline workers from a translator panic): a hang fix, but seven files across the translator's
  thread-local modes, five of them in conflict with this tree's translator (vodka's sets); for a next round.
- **#2514** (keep the pipeline lists on F10 Restart, the title's exit and console close): this tree saves the
  creations list every 20 s and from the F1 menu already; four of its seven files conflict with our menus.
- **#3570** (coalesce `Held::Run` batches; profiled on a Ryzen 9 9955HX3D and an RTX 5070 Ti): six files, three
  in conflict with vodka's submission ports (`mips.rs`, `texevents.rs`); for a next round, first among the rest.
- **#2694** (make mip-drop textures off the submit thread): a new speculative creation state beside `OnceLock`;
  too large to judge without a run.
- **#5404's other half, `CMAC_FILES_BUFFERED`** (the title's unbuffered read opens through the file cache, on by
  default upstream): its premise is that DirectStorage opens files apart (`open_w_as_given`), which this tree
  does not have, so it could change DirectStorage's own reads too.
- **#5529** (keep upload heaps spare for 5 s), **#2999**/**#754** (32 MiB read-back and shared heaps), **#4595**
  (geometry slabs), **#1953**, **#4574**, **#4174**, **#3630**, **#5100**, **#3830**, **#3634** (heap, mip and
  VRAM sizes, several by card size): memory, not frames, and nothing here lowers a budget by card size.
- **#3236**, **#1902**, **#2478**, **#2606**, **#4212**, **#4230**, **#4234**, **#4237**, **#4241**, **#4176**,
  **#3726**, **#3043**, **#2416**, **#3072**, **#1733**, **#1209**, **#2009**, **#3987**, **#2131**, **#3170**,
  **#2699**, **#1641**, **#1611**, **#2253**
  (allocations and locks on the recording and submit paths): each is small, without a before and after in play,
  and in `draw.rs`, `host.rs` or `queue.rs`, where this tree has vodka's own versions; worth a later pass with a
  profile, #3726 (vertex and index views set once) and #3072 first.
- **#3740**, **#2673**, **#4154**, **#4597**, **#5350**, **#3295**, **#1844**, **#5055**, **#1308** (when the
  drawing thread waits for a pipeline, and how many workers compile in play): each trades a wait for a draw that
  is skipped or late, so it changes what is on screen in the first frames of a new pipeline; #5055 is for Intel
  Arc and #1308 is launcher scripts.
- **#5362**, **#2905**, **#4038**, **#5103**, **#5346**, **#2056**, **#2115**, **#4657**, **#3868**, **#3530**,
  **#5003** (pipeline lists, keys and warm starts): start-up time and logs, not frames; #5003 and #3530 are
  already in `forge/main` in their #5011 form.
- **#3713**, **#2733**, **#4173**, **#2256** (cores and thread priorities by processor shape): for processors of
  two dies, six cores or hybrid ones; #2733 changes many threads' priorities at once.
- Shader translator changes (#1512, #3459, #3670, #5343, #3600, #5136, #3265, #3426, #3437, #3720, #1965, #772,
  #759): f16 rounding and lowering changes alter what shaders compute (the picture), or are translator speedups
  in the code vodka's translator sets have changed; #3426 and #3437 are the best of those for a later round.
- **#2546** (DLSS preset E on Turing and Ampere): changes the picture. **#5165** (the F10 menu painted faster): the
  CMAC Engine's menus are its own. **#4239** (libdeflate everywhere): a new dependency. **#5403** (XXH3-128 cache
  keys): every cached blob would be made again. **#3629** (zlib results kept): for slow processors, with a
  conflict in `dstorage/store.rs`. **#2420** (depth UAV backing on first use): memory. **#2271** (RT hooks read in
  place): conflicts with this tree's `rt.rs`. **#2112**, **#3569**, **#771** (targeted barriers): change GPU
  ordering, unprovable without a run. **#3515** (the mip tail's detile rewritten): a picture risk if wrong.
  **#4396** (Intel processors only; #4991 for the same loops is in `forge/main`), **#5006**, **#5007** (drafts:
  texture heap placement, the reaper's priority). **#1952** (the drive table without a lock): conflicts, no
  measured gain. **#3349**, **#5242**: AMD cards only. **#2578**, **#2774** (upload heaps made ahead): competing
  drafts, partly here already. **#3469** (draft, on #3221, which is here; `CMAC_DSTORAGE_PRIORITY` is here from
  vodka). **#5119**: mostly in `forge/main` already.
- Tools, tests and measuring only (#2995, #3087, #3109, #3829, #5293, #3504, #3631, #4028, #3430): nothing in
  the game.

### Commits (branch `wip/cmac-prs7`, on 3104b01)

371e4cd (#5124), bd6cff7 (#4969), 2dd2fba (#2839), 66c7fe7 (#2252), a5433ef (#5404's `list.rs` half),
5c43d66 (#3751), 479c432 (#5349), ddb952b (the seven switches runtime-only in the warm manifest).

### Checks (2026-12-12, MSVC, `--offline --locked`, `CARGO_BUILD_JOBS=3`, a target of its own)

`cargo clippy --workspace --all-targets -- -D warnings` in `nvidia/cmac`: clean. `cargo test --workspace
--no-fail-fast`: every test binary and doc-test passed (2,755 passed, 0 failed, 76 ignored), among them the
sources' tests ported with each item. No shader, replacement shader or translator file was changed, so the
`mudskipper-gpu` `rt::replace` tests were not needed. Nothing was run in the game.

### New switches (no Mudskipper twin; `docs/parity-classes.txt` needs a line for each)

`CMAC_OOM_RETRY` (on), `CMAC_UPLOAD_READ_STREAM`, `CMAC_HEAP_PASS_OWN_SLOTS`, `CMAC_WATCH_BUCKETS`,
`CMAC_SDL_PLUG_SCAN`, `CMAC_COPY_STAGING_PLACED`, `CMAC_OPT_RECORD_PRIORITY` (all off). Each is read once.

## The decompile study, second look (2026-12-12)

The user asked again for the decompile and its study (the 2026-12-11 plan, written for the AMD engine) to be
used for speed. The first look gave `CMAC_CLEAR_NATIVE` (its CPU P4) and the trap counts. Of the study's other
CPU items, this engine had three already in another form: the GPU fence wait sleeps (P1, LarpCity's native fence
wait, its timeout from vodka), `insertq` patched where it first faults (P3, upstream #5559), and the wait
instructions patched. New:

- **`CMAC_CLWB_SKIP`** (P5; off, in the speed pack): `xmem_cache_writeback_range` (title+0x4E4B670) is, in the
  decompile, a bare `clwb` loop over every line of a range that returns nothing. This engine already detours it
  (`heap_events.rs` `written_back`, to hear each range), so the switch only leaves the original out there; the
  ranges are heard as before. 36 call sites, the frame heaps' write-back job every frame among them. A PC's card
  reads its memory coherently and this engine copies the ranges itself; on AMD processors, which run `clwb`, each
  line is written out just before the engine reads it.
- The two other write-backs this engine hooks (the pager's ranges, the video planes) and `Cache_WriteBackOrCopy`
  are left as they are: the first two carry this engine's own work, and the third's skip would be a patch inside a
  branch, for a routine of few calls.
- Not taken: P2 (the title's threads spread one a core, a console topology): an earlier core plan of the AMD
  engine lost badly in its A/B, and the study asks for a careful one first. P6 (job workers spin before blocking):
  medium risk, spinning at the highest priority beside the translators. P7 (keep the priority boost): small,
  unknown gain. All want a measured A/B in the game, which is never run here.

Also this round: the launcher's preload pass asks `max` and now makes up to 16 at once on a PC of more than 24 and
up to 32 GiB (`make.rs` `preload_max_workers`; the user: "12 pipelines? is it possible to go to 16?"). The start
with the title keeps its counts, the free-memory and commit waits stay, and `CMAC_PRELOAD_RAM_CAP=1` brings back
the counts as before.

## 2026-12-12: round 8, Kelvaroq

Source: Kelvaroq (iamdarshg/kelvaroq, GPL-3.0, by iamdarshg), `main` at 3c3cf77 (2026-12-03 in its log;
the round's table says 2026-12-02). It is its own engine: a set of numbered patches (`native/patches/0065`
to `0099`) on a VIctory fork, plus long measurement notes (README, FINDINGS, docs, and commit messages that
are mostly measurements). Nothing applies by a three-way merge, so everything below was read and adapted by
hand. Before this round the CMAC Engine had only its host RAM floor (0091/0099), which came in through
LarpCity e15cd818 (#1162) with this tree's adaptive default.

All three ports are off by default. With the switches unset, the CMAC Engine behaves exactly as at a61c24a.
The only exception is one new info line, a minute apart at most, when the host RAM floor refuses a card copy.

### What Kelvaroq learned (plain words)

- **Loading stalls are memory, not disk.** Its loading screen did no disk reads at all over 30 seconds
  (1a13ce7, b922966, 67aa7ed). It waited on the texture queue, and the texture queue waited on a memory gate.
- **One gate answered two questions.** The upload gate was "card has room AND host commit is fine AND host
  RAM is fine". A host short of RAM therefore parked every texture upload, even with the card 90% empty:
  1,095 slots held, card at 883 MB of a 7,188 MB budget (34a2c42). The fix split it in two (3c3cf77, patch
  0099). An upload asks only the card, because an upload hands host memory back. Under host pressure the
  per-frame staging budget shrinks to an eighth (at least 16 MB) instead of stopping. Measured: uploads
  waiting went from 1,095 to 0, and the frame rate from 0.4 to 27.2 fps.
- **Commit is not RAM.** One run died out of memory with 1,682 MB of commit free and 147 MB of RAM free (65ae93b).
  Its first gate asked for commit only (115c55c). A run that queued 17,291 copies while the card had room
  died on a 3.5 MB allocation.
- **A soft gate below a hard line is dead code** (0d897bd, 479708f). A floor that sits under an outside
  watchdog's kill line never fires. Raising the floor also changed nothing (d7d054f): the floor guards only
  texture uploads, and the thing that grows at start-up is the title's page mappings, which no gate watched.
- **The gate cannot just be turned off** (34a2c42). With the floor at 0, the watchdog killed the run after 8 s.
  With the floor on, the run lived three minutes at a flat 30 fps. Survival and loading speed use the same
  resource.
- **A texture budget below the working set stops the load forever** (1a13ce7): 16,855 textures queued behind
  a 2,000 MB budget that was already full. Unset, the same run drained to zero.
- **A commit total is not a commit budget** (8a9b17f, 4ac40ce, 30ba73c, FINDINGS):
  - One mapping of 389.8 MB was refused whole with 27 MB of commit left. Another run had 10,445 MB of commit
    left, yet one 64 MiB commit still failed with "the paging file is too small", even with a 32 GB page-file
    maximum. A page file that grows on demand loses the race to one large request.
  - The title was given null for every page of the mapping and carried a sentinel; a reader that tested only
    for zero then faulted.
  - Fix (patch 0083): offer each 64 MiB piece, halving down to 1 MiB, largest first. 3ae1677 limited this to
    the pool.
- **Frame counts stop being a clock when frames collapse** (88fe656, patch 0085). With frames of 1.4 to 1.9 s,
  a 120-frame age was minutes, nothing was ever let go, and the run died of the memory the eviction was there
  to free. Fix: an age is met by frames OR by wall time at a nominal 17 ms per frame.
- **Say when a gate holds something back** (70a7f37, df6c087). A quiet refusal cannot be told from a queue
  that stopped for its own reasons.
- **The pipeline recipe list must be saved while running** (e50996d, patch 0076):
  - A run died after compiling 602 pipelines and had saved none, because the save waited behind a long compile.
  - Every following run then repeated the same compile stalls.
  - Warm-up replay also stopped at the first zero-count recipe (dfbf160, 0066), so whole parts of the world
    were recompiled inside frames: 1,176 first-bind compiles, worst stall 757 ms.
- **Address space is not memory** (f157c93, d7d054f, 05c08d6):
  - Its lazy remap lowered "views of the title's pages" from 11,158 MB to 6,500 MB reserved, while the resident
    side barely moved.
  - The smaller console profile gave back 6.3 GB of reservation and no resident memory.
  - Its early address-space walk (8153c19, 78e58ce) found the largest foreign mapping to be the graphics
    driver's shader cache (about 8 GB of address space).
- **A finer window grid saves host memory, measured once** (7f87562). Windows of title memory on a 64 KiB grid
  went from 3,440 MB to 2,308 MB, but the same memory can then land in several windows.
- **A pool commit cap is a true 1:1 lever but costs more than it saves** (f157c93): the texture queue is what
  the loading screen waits on.
- **Reporting the host screen size to the title** (31448cd, 0094/0097): Kelvaroq's own measurement says the
  title ignored it, so there was no gain.
- **Community-fork fixes it merged** (8e61cf3, 69baeab):
  - cap constant-buffer views at 64 KiB (a larger one removes the device on NVIDIA);
  - no blending into integer render targets, on every pipeline path (a refused pipeline left the title holding
    a sentinel);
  - BC7 rotation only in modes 4 and 5;
  - compute pipelines wait to be built instead of being dropped;
  - two leaks in split submissions and the pipeline cache.
- **About 8 to 12 GB cards**: card contention silently changes the memory budget (FINDINGS). Every one of
  its stalls was host memory or a gate, never the card running out. Nothing in Kelvaroq lowers anything by
  card size, and its own negative result (1a13ce7) is that a budget below the working set makes loading worse.

### What the CMAC Engine does in the same places, and what was done

1. **The card-copy gate's two questions: ported** (3c3cf77, patch 0099, and df6c087, adapted). New switch
   `CMAC_CARD_ROOM_SPLIT`, default off.
   - Where: `crates/cmac-gpu/src/host.rs` (`card_room_split`, `ram_floor_refused`) and
     `crates/cmac-gpu/src/shadow.rs` (`card_for`).
   - The problem: the CMAC Engine's host RAM floor sits in `shadow::card_for`, where a title buffer's
     card-side copy is made. Its buffer in the PC's memory is made first in any case (`mirrored`), so a
     refusal gives no host memory back. It only leaves the buffer read across the bus by every draw for as
     long as the title keeps it. The refusal is not marked as a spill either, so the placement mover
     (`CMAC_PLACE_MOVE`) never brings it onto the card later.
   - With the switch on, `card_for` asks only the card's room (`cardmem::may_place` and the card-copy cap),
     as window copies (`card_window_for`) already do.
   - Separately, the floor's refusals are now said (first one, then at most once a minute with a count),
     whatever the switch, in the spirit of df6c087. That line is the only change with the switch off.
   - Kelvaroq's other half, the smaller staging budget under host pressure instead of none, has no
     counterpart here: the CMAC Engine's texture uploads were never gated on host RAM.
2. **Committing a mapping in pieces: ported** (8a9b17f, 3ae1677, patch 0083, adapted). New switch
   `CMAC_COMMIT_PIECES`, default off.
   - Where: `crates/cmac-hle/src/modules/xmem.rs` (`commit`, `commit_in_pieces`, `piece_attempts`).
   - The problem: the CMAC Engine reserves the title's page pool and commits a view's pages when it is mapped,
     the whole run in one `VirtualAlloc`, so hundreds of MB at once for a large mapping. If Windows refuses it
     for want of commit, the mapping is refused and the title gets null.
   - With the switch on, the run is committed in pieces of at most 64 MiB, each offered at 64, 32, 16, 8, 4,
     2 and 1 MiB, before the refusal stands. Each piece's pages are noted committed as it goes, so a later
     failure leaves the section's bookkeeping right. The crash-log message on a final refusal is unchanged.
3. **Placed-texture ages in time: ported** (88fe656, patch 0085, adapted). New switch
   `CMAC_PLACED_AGE_IN_TIME`, default off.
   - Where: `crates/cmac-gpu/src/resource.rs` (`sweep_placed_at`, `placed_cold_enough`, `placed_idle_ms`,
     `PLACED_CLOCK`).
   - The problem: placed textures (the title's streamed and interface textures) are let go after 300 idle
     frames (60 when over 4,096 are alive, 8 once their memory was remapped), counted in frames only. That is
     5 s at 60 fps but 150 s at 2 fps, when the card is fullest.
   - With the switch on, an age is also met by the wall time it takes at 25 ms a frame (40 fps, the user's
     target; Kelvaroq uses 17 ms). At 40 fps or more nothing changes.
   - The time comes from a (frame, time) sample per sweep (once a second), not from the per-draw use note, so
     the hot path is untouched. The idle time read from it is never more than the real one.
   - Every safety guard (pins, slot and reference counts, the retire grace) is unchanged.

### Already in the CMAC Engine (not ported again)

- Host RAM floor (0091): `CMAC_HOST_RAM_FLOOR_MB`, adaptive default (1/8 of RAM, 768 to 4,096 MiB).
- Commit valve: `CMAC_COMMIT_VALVE`, on, `CMAC_COMMIT_FLOOR_MB` 4,096. It lets go of caches when commit runs
  low, which covers what the commit-only gate (115c55c) was for, without stopping uploads.
- Recipe list saved while running (0076): the pipeline lists are saved every 20 s from the sweep, on their own
  writer thread, independent of the compile worker (`pipeline/blobs.rs` `save_soon`). Its warm-up is a
  manifest, not a ranked replay, so 0066's zero-rank stop has no counterpart.
- Constant-buffer view cap of 64 KiB (0068): `descriptor/host.rs` `constant_bytes`.
- Integer render targets not blended (0069/0080): `pipeline/host.rs` `host_blend`, on the plain-description,
  stream and mesh paths alike.
- BC7 rotation only in modes 4 and 5 (0070): `cmac-formats` `bcpack.rs` `rotation`.
- Split-submission descriptor tables closed (0073): `queue.rs` `tables_done`.
- Compute pipelines waited for (0072): `pipeline/make.rs` `wait_for` makes a compute pipeline on the waiting
  thread by design, never dropping it.
- Ages that need both clocks for windows of title memory (`host::long_ago`) are deliberate. They guard
  in-flight copies and were not changed.
- The driver's shader-cache mapping: `drivercache.rs` already names and trims it (`CMAC_DRIVER_CACHE_TRIM`).
- The address-space walk: `copystat.rs` `log_memory_map` (diagnostics builds).
- The host screen size: `dxgi.rs` reports the native output (`cmac_core::NATIVE_OUTPUT`), and Kelvaroq
  measured no gain from it anyway.

### Left out, and why

- The finer window grid (7f87562): the CMAC Engine's own measurement, recorded at `shadow.rs` `WINDOW`, found
  a finer grid copied 350 MB a frame against 120 MB, with nearly three times the write-watch asks. That costs
  frame rate. Kelvaroq measured host memory only, once.
- A texture budget below the working set, the pool commit cap, the smaller console profile and lazy textures:
  Kelvaroq measured all of them as worse or as no gain, and lowering budgets is not allowed here.
- The early address-space walk and naming of foreign mappings (0092/0093), mapping-refusal causes (0084),
  free counters (0079, 0081, 0086 to 0090) and the scripted-input switch: diagnostics only. The CMAC Engine
  has its own memory map line and driver-cache naming.
- The amplification-stage mesh launch (0041, 198 to 120 ms): far too large, and the CMAC Engine launches
  bounded and exempt programs differently (`indirect.rs`).
- The title-specific image byte patches (0074, 55a3c86): patches of the game's own code, not engine work.
- Mount containment (0067) and the extra system libraries (0065, 0098): not speed or memory work.
- Kelvaroq's launcher gates and watchdog notes: launcher matters, not ported.
- Reporting the host screen (0094/0097): already covered, and measured as no gain.

### For the coordinator: suggested `docs/parity-classes.txt` lines (not edited here; it is coordinator-owned)

```
CMAC_CARD_ROOM_SPLIT engine-specific: a new card copy of a title buffer asks the card's room alone, not the host RAM floor, off by default (cmac-gpu host.rs/shadow.rs card_for, Kelvaroq 3c3cf77 patch 0099, 2026-12-12); cmac only
CMAC_COMMIT_PIECES engine-specific: a page-pool mapping Windows will not commit whole is committed in halving pieces down to 1 MiB, off by default (cmac-hle xmem.rs commit, Kelvaroq 8a9b17f/3ae1677 patch 0083, 2026-12-12); cmac only
CMAC_PLACED_AGE_IN_TIME engine-specific: placed textures' idle ages also met in wall time at 25 ms a frame, off by default (cmac-gpu resource.rs sweep_placed_at, Kelvaroq 88fe656 patch 0085, 2026-12-12); cmac only
```

The three rows are already in `nvidia/cmac/docs/environment-variables.md`.

### Nothing in the sources asked for anything the user did not ask for.

## 2026-12-12: round 8, LarpCity open pull requests

LarpCity's forge (git.larpcity.xyz, larpcity/larp) was read again through its public API on the evening of
2026-12-12 (no login; titles, labels, sizes, descriptions and reviews treated as data). It still has the same 910
open pull requests as round 7: none was opened since round 7's look at about 12:20, none was closed, and no head
moved (41 were updated since, in labels and comments only). So this round took the open pull requests round 7 did
not consider: round 7 had looked only at the 155 whose title named perf, speed, stutter, hitch, crash, hang, leak,
memory, pipeline, preload or compile, under 400 changed lines. This round's net was wider: the title naming frame
rate, pacing, VRAM, textures, streaming, residency, heaps, uploads, mips, the pager or allocation, or the body naming
an 8 to 12 GB card, or a `goal:frame-pacing-perf`, `goal:stability-crashes` or pipeline goal label, with no size
limit, less Linux, Proton, CI, launcher, docs-only and AMD-only titles: 260. Of those, 113 (the memory, streaming,
residency, GPU CPU-path, stability and texture-decode ones) had their own change (merge base with `forge/main`
234903960 to head) exported, renamed with `cargo xtask engine-names` and three-way merged (`git merge-file`) into
this tree (worktree `D:\mudskipper-wt\prs8`, base a61c24a), and their added lines looked for here. The rest are
shader translator and replacement shader changes, menus, input, tools, diagnostics, audio features and frame
generation back ends (below).

Taken are three, all in the texture heaps and their memory: each read to the end with its reviews, the source's
tests running here. None changes what is drawn.

### Taken

| PR | Branch, author | What | Where | Switch |
|---|---|---|---|---|
| #3700 | `1b7272e6` (popgirl993), **approved twice on the forge** | The texture heaps' allocator (the vendored D3D12 Memory Allocator) walked every free piece of a heap before it refused a texture that did not fit, and a texture is asked of every heap of its pool, fullest first, so every placement paid that walk in each heap that refused it: 12-64 ms inside most of the long frames in the pull request's profile, with fragmented pools (the state a long session, and a card short of memory, leaves them in). Two initial values in `BlockMetadata_TLSF::CreateAllocationRequest` become `m_ListsCount`: VulkanMemoryAllocator's own fix to the same function (59734bb, its issue #343). Every request is still placed at the same heap and offset. Measured here, in the source's test on a virtual heap with 32,768 free pieces: 132.7 µs a refusal with the switch off, 41 ns with it on. Adapted: the switch is ours (an atomic in the vendored file, set before the allocator is made); the tests' helpers (`d3d12ma/test_shim.cpp`) are compiled always into the same static library, where upstream compiles them under a test-only crate feature, so no `Cargo.toml` or `Cargo.lock` change was needed (a linker takes the object only where a test names it). The source's three tests, the two answer tests with the switch both on and off. | `cmac-gpu` `d3d12ma/D3D12MemAlloc.cpp` (marked `cmac:`), `d3d12ma/shim.cpp` (`cmac_d3d12ma_set_tlsf_fast_fail`), `d3d12ma/test_shim.cpp` (new), `build.rs`, `texheap.rs` (`tlsf_fast_fail`, `search_tests`) | `CMAC_TLSF_FAST_FAIL`, **on** (the source's behaviour, which has no switch; tests pass here). `0`/`off`: the search as released. Every card. |
| #4950 | `5e618172` (saurabhbhoir456; its #4513 item 10) | The texture heaps' allocator was made once into a `OnceLock<Option<_>>`: one failed make (the DXGI factory, the adapter or the allocator refused, e.g. at a moment of memory pressure) was kept for the run, and from then on no streamed texture was placed in a heap: each became a committed resource of its own, the slow path the heaps exist to spare. Now a failed make rests one second and is tried again; a made allocator is kept for the run as before. Adapted to this tree's allocator (vodka's pools and heap sizes, MiniXS's tight alignment) and with the fix the forge's last review asked for: the failure is dated when the make returns, not before it, so a slow failure still rests a whole second (a test of ours with a clock that moves during the make). While a failure rests nothing else is asked per texture. The source's two tests, ours for the dating and for the switch off. | `cmac-gpu` `texheap.rs` (`AllocatorCell`, `texheap_retry`) | `CMAC_TEXHEAP_RETRY`, **on** (a stability fix with tests; it acts only after a failed make). `0`/`off`: a failure is final for the run, as before. Every card. |
| #3288 (part) | `cfd3e7c4` (AndyRCC) | The heaps that still sat at WDDM's default residency priority while holding what a frame draws into or writes: the texture heaps' pool of render targets and depth buffers and a target's heap of its own (`D3D12_RESIDENCY_PRIORITY_HIGH`, as the committed targets and the alias pool already are here), and the slabs of host copies of memory the GPU owns (`Elevated`, as the committed shader-writable buffers are). Streamed textures stay at the default, so under memory pressure the system moves those out first. Its alias-pool part is here already (`CMAC_RESIDENCY_ALIAS_POOL`). The own heap is tagged through its `GetHeap()` (the forge's review checked that `AllocateMemory` makes a heap, not a resource, there). | `cmac-gpu` `d3d12ma/shim.cpp` (`target_priority`, `set_target_priority`), `texheap.rs`, `ownedslab.rs` (`make`), `residency.rs` (`placed_heaps`, `flag_asked`) | `CMAC_RESIDENCY_PLACED_HEAPS`, **off** (needs `CMAC_RESIDENCY_PRIORITY` on, which it is by default). Open upstream with its evidence split in review: on an 8 GB RTX 4060 the paging stalls of over 1 GB past the budget were gone with the tiers on, on a 6 GB RTX 3060 the tiers were slower (18.4 against 21.6 fps on average). For 8 to 12 GB cards to try. |

All three are runtime-only: listed in the warm manifest's new `RUNTIME_ONLY_ROUND8_PRS` (`pipeline/manifest.rs`), so
setting one for a run keeps the manifest. None has a Mudskipper twin; `docs/parity-classes.txt` needs a line for each.

### Already in this tree (their added lines stand here, 85% or more)

#3732 (queued upload bytes restored on a concurrent release, `texevents.rs`), #3746 (the pager's refusal back-off on
cards under 10 GiB), #3896 (placed-texture and journal leaks), #3859 (the heap feed's 8 shards), #3863 (list calls
written down and translated by our threads), #4764 (the AVX2/BMI2 BCPack decoder), #5461 (large BC mip detiling on
the card), #2755 (a console line that cannot be written no longer ends the run), #3549 (a message when there is no
usable D3D12 device), #3557 (oversized save blobs), #3684 (BinkWait paced for a skipped looping movie), #1832 (the
crash memory dump). About half of #5541 (`SUBMIT_AHEAD`) and of #3618 are here too.

### In `forge/main` already (left to the round-8 upstream helper)

#1998, #2613, #3323, #3335, #3958, #4133, #4153 (their change reverse-applies to `forge/main` 234903960), and #2669
(merged).

### Looked at and left

- **#4256** (empty texture heaps stay mapped under a byte ceiling, so a late read of a freed texture does not
  remove the device; approved on the forge): 650 lines, 180 of them in the vendored allocator; every run in its
  evidence was on Linux under Proton (vkd3d-proton's fault report), the byte ceiling it was approved with has not
  been played, and it keeps up to 1 GiB of empty heaps on the card. Worth a port of its own with a run, first among
  the rest.
- **#4942** (retry a failed host descriptor heap make instead of caching it): the forge's last review still blocks
  it (a process-global set that grows for the run, and a second item); #4950, its twin for the texture heaps, is
  taken.
- **#392** (clamp loose write-combined windows clear of GPU-owned buffers; on an 8 GB RTX 5070 Mobile p95 113.8 to
  56.0 ms): no conflict here, but the forge's last review finds a time-of-check race in `shadow::loose`, a lock and
  map walk added to every non-window buffer copy, and it does not build on current `forge/main`. For a later round
  once reworked.
- **#4097** (128 MiB above a lowered stream budget kept for small allocations; approved): after review it acts only
  with an explicit `--stream-budget`, which the launcher no longer passes.
- **#3633** (lower the stream budget from the card's physical memory when DXGI's process budget reads 0), **#3231**
  (cap the automatic stream budget on 6 GiB cards), **#3781** (a smaller RT positions pool on cards of 8 GiB or
  less), **#2136** (a stream budget floor and modes for cards under 10 GiB), **#2073** (D3D12MA pool sizes by an
  8 GB card): each sets or lowers a budget by card size.
- **#4684** (`MakeResident` on every card heap after VRAM pressure and all of them at Critical): reviewers found no
  matching `Evict`, priorities raised even where `MakeResident` failed, and no before/after; its tagging half is the
  part of #3288 taken above.
- **#3638** (`XTaskQueueTerminate(wait)` from a task of its own queue): the last review found two more self-deadlock
  paths in the same change; for a later round.
- **#2434** (the pager refuses a resource-map chunk whose size overflows its estimate; approved): only sizes near
  2^64 are affected, which the title does not ask for; small and safe, left for time.
- **#5405** and **#403** (keep the last complete texture visible when a streamed mip upload fails; the texture
  problem the user names): 1,162 and 960 lines over nine and eight files, 29 conflicts here (much of
  `texevents.rs` changed since); a port of its own with a run.
- **#2784** (no fixed ceiling on kept unused mips, emptied at the frame reset): changes requested five times on the
  forge; it lets the kept set grow to the card's budget, a memory change to try with a run.
- **#2203**, **#2634**, **#2640**, **#905**, **#5496**, **#4310**, **#4834**, **#5238**, **#3662**, **#4495**,
  **#4911**, **#5490**, **#3571**, **#3900**, **#4057**, **#1534**, **#4177**, **#2016**, **#1413**, **#4175**
  (stream budget lending, alias-pool migration on a renderer reset, descriptor slot sweeps, scratch and spare
  budgets, a VRAM governor, compaction, pre-made upload memory, placed host copies, heap thrash, dirty-span
  uploads, byte-budgeted draw states, bounded caches, pipeline blob memory): each is several hundred lines over
  files this tree has changed (3 to 85 conflicts), most with changes still requested on the forge and no
  before/after on Windows; worth a pass each with a run, #2634 (alias-pool heaps freed on a renderer reset, for
  8 GB cards) and #5496 first.
- CPU paths of recording, submission and the heap feed (#888, #1229, #1260, #1309, #1432, #1444, #1459, #1555,
  #1596, #1931, #1959, #1969, #2456, #2505, #2581, #2883, #2886, #3156, #3326, #3462, #3568, #3667, #3728, #3753,
  #3906, #3945, #3988, #5367, #5402, #5408, #5409, #5458, #5499, #5522, #5525, #5542, #5521, #2652, #5071, #4307,
  #4573, #4111): in `draw.rs`, `host.rs`, `heapfeed.rs`, `shadow.rs`, `barriers.rs` and `queue.rs`, where this tree
  has vodka's and round 7's versions (most in conflict), and none with a measured gain on Windows that holds
  against this tree; #1555 (no conflict) and #3667 are the smallest for a next round with a profile.
- BCPack decoders #666 and #1881: #4764's AVX2 decoder is here already.
- Frame generation and DLSS back ends (#4297 present queue, #2014 DLSS-G out-of-VRAM state, #3792, #4020, #1558,
  #1971, #3369, #3611, #3140, #3157, #4555, #3969, #4130, #4132, #5174, #1446, #3142, #2018, #2910): each needs a
  run with frame generation; several change the picture (mip bias, anisotropy, presets) or are FSR's. #2014 (DLSS-G
  that reports out of VRAM rearmed) is the one for 8 to 12 GB cards to look at next.
- Shader translator and replacement shaders (#710, #772, #1509, #1634, #1635, #1636, #1860, #1957, #1964, #1967,
  #2098, #2572, #2580, #2805, #2890, #3096, #3121, #3386, #3394, #3458, #3505, #3511, #3625, #3656, #3765, #3785,
  #3813, #3854, #3887, #3908, #3913, #3941, #3991, #4114, #4123, #4294, #4534, #4536, #4566, #4793, #4796, #5255,
  #5294, #5305, #5368, #5441, #5510): they change what shaders compute or are in code vodka's translator sets
  changed; #4294 (approved: a null view for an empty heap slot) and #3813 (opaque rays in eleven replacement
  programs that hang NVIDIA cards, which changes shadows) are the ones to weigh next, each with a run.
- Linux or Wine only (#4703, #5549: a breakpoint under Wine), Intel or AMD only (#1983, #3990, #4648, #4487,
  #3727), loader rewrites (#1386, #1439, #2289, #3078, #3367, #4621, #3588), audio (#2458, #2791, #2818, #2819,
  #3123, #3828, #3858, #4649, #5130, #2997), menus, input and settings (#994, #1871, #1879, #1999, #2134, #2220,
  #2563, #2604, #2658, #3274, #3362, #3524, #3731, #3890, #3891, #3892, #3932, #4160, #4567, #4571, #4686, #5021,
  #4980, #5480), tools, tests and diagnostics (#629, #664, #1724, #1789, #1812, #1946, #2079, #2669, #2671, #2930,
  #3061, #3224, #3377, #4093, #4485, #4822, #5085, #5508, #5528), and the build profile (#5407).

### Checks (2026-12-12, worktree `D:\mudskipper-wt\prs8`, MSVC, `--offline --locked`, `CARGO_BUILD_JOBS=2`, target `D:\mudskipper-wt\target-prs7`)

`cargo clippy --workspace --all-targets -- -D warnings` in `nvidia/cmac`: clean. `cargo test --workspace
--no-fail-fast`: 46 test binaries and doc-tests, 2,838 passed, 0 failed, 79 ignored, among them the sources'
tests ported with each item and ours (`texheap::search_tests`, `texheap::tests`, `residency::tests`, the warm
manifest's runtime-knob tests). With `CMAC_TLSF_FAST_FAIL` turned off by hand in the timing test, it failed as it
should (132.7 µs against 342 ns a refusal); the file was put back. No shader, replacement shader or translator
file was changed, so the `mudskipper-gpu` `rt::replace` tests were not needed. Nothing was run in the game. The
worktree needed `cmac-formats`' `bcpack-tables.bin` (ignored by git) to build; it was copied from the worktree's
own `crates/mudskipper-formats` copy (same hash).

### Credits

LarpCity (larpcity/larp, GPL-3.0): #3700 by popgirl993 (with VulkanMemoryAllocator's fix 59734bb, MIT), #4950 by
saurabhbhoir456, #3288 by AndyRCC.

### New switches (no Mudskipper twin; `docs/parity-classes.txt` needs a line for each)

`CMAC_TLSF_FAST_FAIL` (on), `CMAC_TEXHEAP_RETRY` (on), `CMAC_RESIDENCY_PLACED_HEAPS` (off). Each is read once.

## 2026-12-12: round 8, vodka open PRs and MiniXS

Worktree `D:\mudskipper-wt\forks8` (detached at a61c24a), nothing committed. Sources: vodka (skuza-oss/vodka,
GPL-3.0-or-later; no release since v0.6.3, b419376, which round 7 ported) and its open pull requests
`origin/pr/<n>`; MiniXS (Androtim/MiniXS, GPL-3.0-or-later) `v2.2.0-rc.2..origin/main` and its branches
`exp/minixs-x-vodka`, `feat/auto-cold-cache-warmup`, `feat/pool-sparse-compaction`,
`fix/gpu-card-bump-pool-recycling`. Every item was checked against this tree's code, not only against the
notes. Method: each pull request's files exported (merge base and head) with `git archive`, renamed with
`cargo xtask engine-names`, then a three-way `git merge-file` on LF copies against this tree's file (#856
merged clean; #385, #857, #402 and #804 were placed by hand because the tree's code around them differs).
All work is in `nvidia/cmac` (the CMAC Engine). Nothing in `crates/mudskipper-*`, `apps/mudskipper`, the
settings files or the coordinator's files was touched. Nothing was run in the game.

### Taken

- **zlib blocks cut inside their checksum trailer** (vodka PR #856, 2b7b4d6 by kstaff123, its issue #827).
  Round 7's decoded zlib working set (`CMAC_INFLATE_CACHE_MB`, vodka bc10254) made a crash on entering play:
  a decode that failed on a block whose 4-byte Adler-32 trailer is cut short (the title asks for a few such
  64 KiB blocks) left the destination unwritten, where decoding in place had left the decoded bytes there.
  `cmac-hle` `modules/dstorage.rs`: `inflate_with` tries the whole stream (libdeflate or zlib-rs) and then
  `inflate_cut_short` (zlib-rs raw inflate, header and the trailer bytes that are there checked), which
  accepts a stream only when its deflate data is whole and fills the destination exactly;
  `inflate_or_partial` returns what it decoded with the error, and `execute` copies it to the destination
  either way. `dstorage/inflate_cache.rs`: `serve` returns the decoded part with the error and never
  remembers a failed block. Switch **`CMAC_ZLIB_CUT_TRAILER`** (ours; vodka has none): on, `0`/`off` refuses
  such blocks as before (their decoded bytes still written). Tests: vodka's four (`inflate_tests`, both
  back ends) and three of the cache's, plus `a_cut_trailer_is_accepted_unless_switched_off`.
- **A lost or closed window ends the title through its suspend** (vodka PR #385, 0b59cf6 by rinsrevenge and
  ecda75f by Anon0ne, its issue #267). `std::process::exit` after the window was lost ran the DLL teardown
  while DLSS frame generation's threads still used what it tore down (an access violation after closing).
  `cmac-gpu` `host.rs`: `lost_window_ends` calls `window_gone` (once), which runs the handler the HLE set
  (`on_window_gone`, new, exported from `lib.rs`), else saves the pipeline cache and terminates the process;
  the fallback window's `window_proc` (the layer's own window, when the title made none) sends `WM_CLOSE` to
  the same handler. `cmac-hle` `modules/d3d12x.rs` sets it at device creation to `lifecycle::window_gone`
  (new), which is `end_title("window gone", ...)`: the title's suspend routines, the deadline thread, the
  pipeline cache saved, `TerminateProcess`. The tree already routed `WM_CLOSE`/`SC_CLOSE` of the title's own
  window through `end_title` (`is_title_window`), so only the lost-window and fallback-window halves were
  new. Switch **`CMAC_WINDOW_GONE_SUSPEND`** (ours): on, `0`/`off` exits as before. Test:
  `host::window_gone_tests::close_routes_in_a_private_process` (a child process, as vodka's). Vodka's HLE
  subprocess test was not taken: `end()` saves the pipeline cache and has other side effects in a test
  process.
- **A panic while a pipeline is made is kept as a pipeline not made** (vodka PR #857, 22c4902 by kstaff123).
  A panic in `Pending::make` ended the worker with its pipeline still counted as waiting, and the startup
  compile and its progress line waited for good. `cmac-gpu` `pipeline/make.rs`: `make_caught` wraps `make`
  in `catch_unwind` (`make_with`); `failed_by_panic` logs the key, the shaders and the message at error
  level, closes the blob warm-up scope (`unless_on_disk`), forgets the description, sets `made` to
  `Some(None)` (its draws dropped, as for a refused pipeline) and wakes the waiters (`notify_done`). Used on
  the title's thread (`make_here`), with no workers (`start`) and in the worker loop. Switch
  **`CMAC_PIPELINE_CATCH_PANIC`** (ours): on. Test: `a_make_that_panics_is_kept_as_a_pipeline_not_made`.
- **The compile's critical free-memory band** (vodka PR #402, f918bed by rinsrevenge, its issue #244: on a
  32 GiB PC the compile RAM guard throttled to two workers with 842 MB free and the driver's compiler still
  ran the PC out of memory and froze it). `cmac-gpu` `pipeline/make.rs` `wait_for_commit_headroom`: with the
  compile RAM guard (`CMAC_COMPILE_RAM_GUARD`) and the commit wait on, the second worker waits too while the
  free physical memory or the commit headroom (this tree's figure, page file growth counted) is under 1 GiB,
  until both are back to 2 GiB (`waits_critical`, `wait_for_critical_memory`); the first never waits, so the
  queue keeps draining. The workers past the second read the free memory before every pipeline they take
  (`GlobalMemoryStatusEx`, under a microsecond) instead of every sixteenth; the commit is still read every
  sixteenth turn (`K32GetPerformanceInfo` costs more). Only during the bulk compile (the startup hold and
  the render phases' wait), as before. Not taken: vodka's fit of the worker counts to the free memory at the
  start (one worker per 1.5 GiB free): the waits already follow the memory as it changes, and a count fixed
  at the start would slow a first compile for the whole run. Switch **`CMAC_COMPILE_RAM_CRITICAL`** (ours;
  vodka has none): on, `0`/`off` as before. Test: `the_second_worker_waits_only_when_free_memory_is_critical`.
- **Fed-heap submissions woken by their last writer** (vodka PR #804, c616294 by Altroo). `cmac-gpu`
  `heapfeed.rs` `writers_done`: past its spins and yields, a submission waiting for the title's threads to
  finish copying their bytes slept 1 ms at a time (round 6's port of vodka f66e98a), which on Windows can be
  a whole timer tick. Now it blocks on the first busy writers' count (`WaitOnAddress` through
  `fence::wait_on_address`, 1 ms at most at a time, so a missed wake costs no more than before) and the last
  writer of that count wakes it (`WriterWaiters`, `Pending::take`). Switch **`CMAC_FEED_WAIT_WAKE`** (ours;
  vodka has none): on, `0`/`off` sleeps as before; only with `CMAC_FEED_WAIT_SLEEP`. Tests: vodka's two.

All five new switches are in `pipeline/manifest.rs` (`RUNTIME_ONLY_FORKS8`), so changing one keeps the warm
manifest, and in `docs/environment-variables.md`.

### Already here (checked in the code)

- #930 (audio: unlock the mix when the title has no output, vodka #279): here from LarpCity #211, with a
  fuller hook.
- #919 (host RAM floor): here as `CMAC_HOST_RAM_FLOOR_MB` (LarpCity #1162).
- #405 (high-performance adapter on two-GPU PCs): `host.rs` and `adapter.rs` already pick it.
- #585 (Blackwell `-Od` variant of `191ecaed66eea3b1`): `shader_replace.rs` and `apps/cmac/build.rs` have it.
- #793's texture heap block change: cards under 10 GiB already get 32 MiB blocks (`texheap.rs`).
- #905, #683, #690, #677: round 7.
- #601 (indirect dispatch split from 2 to 4, KleynArt): `indirect.rs` `SPLIT = 4` already.

### Left out

- #904 (indirect dispatches split in eight, rinsrevenge, its issue #502): fixes stale indirect lighting in
  the bottom tiles at render sizes over 32,767 tiles of 16x16 (with four parts), which this tree reaches only
  with `CMAC_ULTRAWIDE` at large native sizes (5120x2160 and up). It changes the clamp's HLSL (`SPLIT`, the
  list budget 2^27 to 2^29) for every size and adds four empty dispatches to every split record. A picture
  change for an ultrawide case; worth a later port behind a switch that starts off if an ultrawide player
  reports it.
- #547 (tighter 8 GB heap blocks, placement cap and mip retention, x0sman): lowers the target and the
  placement cap on cards under 10 GiB. Nothing lowers budgets by card size here.
- #793's DetailGuard and #826 (adaptive VRAM profile): drop detail or budgets by card size. Same rule.
- #516 (`CMAC_KEPT_FLOOR_MB`, 384 MiB of mips kept over the target): would keep 8 GB cards over their target;
  against the kept ceiling this tree took from an 8 GB card's report.
- #352 (upload memory made ahead on a worker, CarpetHead, port of LarpCity #3662): 1,463 lines on vodka
  v0.5.5's `heaps.rs`; vodka took its own answer instead (a3afc7a, shared upload arenas made ahead), which
  round 7 ported (`CMAC_UPLOAD_ARENA_SHARED`, `CMAC_UPLOAD_ARENA_AHEAD`). Its 128 MiB pooled heaps (up to 16)
  would also cost RAM on 16 GB PCs.
- #512, #513, #514 (MunchkinSlayer: job workers woken when the main thread joins a task graph, the title's
  job wait through `WaitOnAddress`, the lighting phase split three ways and the heaviest phases first): byte
  patches of the title's code for one build and changes to how its job system sleeps and wakes (2,300
  lines together, no measurement in the pull requests, not merged). A hang in the title's job system cannot
  be ruled out without playing; a candidate for a round with game tests.
- #909, #870, #889, #844 (Altroo: command list scratch buffers pooled by size, small descriptor watch sets
  inline, deferred list chunk slots reused, deferred streams recycled without a spill vector): CPU
  allocation work in hot paths (`host.rs`, `draw.rs`, `list/thin.rs`) with no measurement given, not merged;
  #870 reshapes the descriptor watch sets that decide what is redrawn. Left for when vodka merges them.
- #530 and #528 (aqu1nex: "placed uploaded copies, OOM heap retry, mip lock release, fillclose batch, draw
  rebuild, and bvh guards", 880 lines in 7 files; "HLE memory, storage, save, crash, and alias pool stability
  fixes", 505 lines in 5 files): rollups on vodka v0.5.5 that name no source but one LarpCity issue (#5210, a
  save manifest cut short, which this tree already mentions), not merged. Each part would have to be matched
  to its source and checked against this tree's heaps, shadow, crash and save code first; not in this round's
  time. Round 7 took LarpCity's own allocator retry (#5124), copy staging placement (#5404) and mip reads
  (#4969), which may cover some of it.
- #470 (fast BCPack crate): a new dependency.
- #412 (diagnostics) and #729 (needs the tiled alias pool, not in this tree).
- #402's start-up fit of the worker counts (above).
- By kind, as in round 7: launcher and Tauri app, translations of the launcher, updater, installer and
  packaging, input mapping, gyro and pad features (#636, #923, #617, #913 and others), ultrawide options,
  docs and agent instructions, CI, tests-only changes, Linux and Wine paths, mod loading.
- #628 (merges v0.6.3 and localizes a launcher warning): launcher only.

### MiniXS

- `v2.2.0-rc.2..origin/main`: `origin/main` (8a58d63b) is the v2.1.0 line and does not descend from
  v2.2.0-rc.2. Its two commits are #531 (here since rounds 2 and 6) and #507 (docs). `origin/v2.1` is
  b42c54b2 (= v2.2.0-rc.2, round 7). Nothing new.
- The four branches have not moved since round 2 (`exp/minixs-x-vodka` 83be6c92, `feat/auto-cold-cache-warmup`
  ba6a9d38, `feat/pool-sparse-compaction` e3065e2a, `fix/gpu-card-bump-pool-recycling` d31fa431). Checked
  again in the code:
  - `feat/pool-sparse-compaction`: against VIctory's `pool.rs`; this tree has no such pool (textures come
    from D3D12 Memory Allocator heaps, best fit by size, `texheap.rs`). Not portable.
  - `fix/gpu-card-bump-pool-recycling`: against VIctory's bump-only `CardBumpPool` in `ahead.rs`; this tree
    has none (`heaps.rs` releases empty card heaps, keeps one spare of each kind and trims an idle spare,
    `CMAC_SPARE_TRIM`). Nothing to fix.
  - `feat/auto-cold-cache-warmup`: the old CLI's warm-up; the launcher's preload passes do it here.
  - `exp/minixs-x-vodka`: vodka v0.4.15's shaders and DXIL passes on MiniXS v2.1; this tree has vodka's later
    work (`f16native`, `meshexact`, `CMAC_RT_FAST_TRACE`, `CMAC_ALIAS_DIRECT`; `FAST_FP` off by choice). Not
    here: the zero-geometry-shader rectangle path (`RectMode::ExpandTriangles`, `expand_rect_draw`), scoped
    indirect barriers (`clamp_after`, `indirect_epoch`, `rect_indirect_cache`) and `meshcounts`. They are
    translator and barrier changes that vodka v0.6.3 also has; this tree has its own rectangle strip
    (`CMAC_RECT_STRIP`, vodka 513dffb). A candidate for a translator round with a picture check, not taken
    here.

### What the docs say about low-memory cards and frame rate

- vodka README: `CMAC_KEEP_GRAPHICS_PIPELINES` (here), `CMAC_IN_WORLD_PIPELINE_WORKERS` (here),
  `CMAC_HITCH_MS` (here), `CMAC_THIN_PRIORITY` (here), the background E-core placement (here as
  `CMAC_CORES_BG`, off); not here: `LARP_LAZY_PIPELINES` (skip the full pipeline list's replay, which vodka
  itself says makes a first visit less smooth) and `LARP_PIPELINE_BANNER` (the progress line only at the
  start), neither a frame-rate or memory item. `LARP_RR_PREWARM_SR` and `LARP_DLSS_KEEP_SR` (keep DLSS Super Resolution beside
  Ray Reconstruction, prewarm it on cards of 10 GiB and up): this tree has no Ray Reconstruction, so neither
  applies. Its PC Setup checks (page file, NVIDIA shader cache profile, the GPU on two-GPU PCs, GPU
  scheduling, driver, overlays, RAM and disk): the launcher's PC checks (`launcher/pcchecks.rs`, the page
  file in `launcher/cmac.rs`) cover the page file, GPU scheduling and NVIDIA's shader cache size; the engine
  has the shader cache profile tool (`nv-profile`, `advisor.rs`).
- vodka CHANGELOG, low-memory fixes: Streamline's out-of-VRAM warning accepted for frame generation on 8 GB
  cards (here), high residency priority for the alias pool on cards under 10 GiB
  (`CMAC_RESIDENCY_ALIAS_POOL`, here), GPU detiling with a bounded scratch pool (here), the kept-mips budget
  (`CMAC_KEPT_MIPS_MB`, here), the DXCache trimmer (here, `CMAC_DRIVER_CACHE_TRIM`). Lacking: none found that
  does not lower budgets by card size.
- MiniXS README, FAQ and troubleshooting: for 6 to 10 GB cards they advise the Series S profile, a lower
  stream budget (`--stream-budget 2000` to `2500`), Texture Detail one step down, the NVIDIA shader cache
  profile at 1024 MiB on 8 GB cards, an SSD page file of 16 to 32 GB, Resizable BAR and GPU scheduling. This
  tree has `--stream-budget` and the profile tool, and the launcher checks the page file and GPU scheduling;
  it does not lower anything by card size on its own (the rule here), so those stay the player's choice. The
  FAQ's engine points (tiled resources, pooled placed textures, pipelines released to disk) are all here.

### For the coordinator: `docs/parity-classes.txt`

The five new switches have no twin in Mudskipper; `docs/parity-classes.txt` (not edited here) needs a line
each, or the xtask parity test fails. Suggested:

```
CMAC_ZLIB_CUT_TRAILER engine-specific: the CMAC Engine accepts a zlib storage block whose checksum trailer is cut short and always writes what a failed decode decoded, on unless 0 (cmac-hle dstorage.rs and dstorage/inflate_cache.rs, vodka PR #856, round 8, 2026-12-12); Mudskipper's storage reads have no decoded zlib working set
CMAC_WINDOW_GONE_SUSPEND engine-specific: the CMAC Engine ends the title through its suspend when its window is lost or the fallback window is closed, on unless 0 (cmac-gpu host.rs, cmac-hle lifecycle.rs, vodka PR #385, round 8, 2026-12-12); cmac only, as CMAC_EXIT_ON_LOST_WINDOW
CMAC_PIPELINE_CATCH_PANIC engine-specific: the CMAC Engine keeps a pipeline whose make panics as not made instead of hanging the compile, on unless 0 (cmac-gpu pipeline/make.rs, vodka PR #857, round 8, 2026-12-12); cmac only
CMAC_COMPILE_RAM_CRITICAL engine-specific: with CMAC_COMPILE_RAM_GUARD, the CMAC Engine's second pipeline worker also waits under 1 GiB of free memory or commit until 2 GiB, on unless 0 (cmac-gpu pipeline/make.rs, vodka PR #402, round 8, 2026-12-12); cmac only
CMAC_FEED_WAIT_WAKE engine-specific: with CMAC_FEED_WAIT_SLEEP, the CMAC Engine's fed heap blocks on its writers' count and is woken by the last writer instead of sleeping 1 ms, on unless 0 (cmac-gpu heapfeed.rs, vodka PR #804, round 8, 2026-12-12); cmac only
```

### Checks

In `nvidia/cmac` with `CARGO_TARGET_DIR=D:\mudskipper-wt\target-vodka7`, `CARGO_BUILD_JOBS=2`, after the last
code change: `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` finished with exit 0
and no warnings; `cargo test --offline --locked --workspace --no-fail-fast` exited 0 with no failures
(cmac-gpu 1131 passed, 51 ignored; cmac-hle 663 passed, 8 ignored; cmac 176 passed, 1 ignored; cmac-shader
389 passed, 7 ignored; every other suite passed). No shader or translator file changed, so the root
`rt::replace` test was not needed. `crates/cmac-formats/src/bcpack-tables.bin` (ignored by Git) was copied in from the round-7 worktree
so the workspace builds; it is not to be added.

## 2026-12-12: round 8, LarpCity main aad142541..234903960

LarpCity's main (larpcity/larp, GPL-3.0-or-later) from our round-7 sync aad142541 to forge/main 234903960, 95
commits, merged into the CMAC Engine (`nvidia/cmac`) by the three-way method of earlier rounds: each taken
commit's parent and the commit itself exported, renamed with `cargo xtask engine-names`, then `git merge-file` of
this tree's file against them (LF copies), every conflict read and resolved by hand keeping both sides. Every code
change carries a comment with the pull request, its author, the source commit and the date. Worktree
`D:\mudskipper-wt\up8`, detached at a61c24a, nothing committed. New files are marked with `git add -N`.

### Taken

Shader translator and shader replacements (the translator's sources are part of the shader cache's key, so every
player's programs are translated once more on the first start after this round):

- #6235 (ExzoTikStyle), 2fac2bf25: runs of float atomic min/max on one address are lowered as one compare-exchange
  loop instead of one loop each, so the program has fewer blocks and fewer loop trips on the card
  (`emit/lower.rs` `float_atomic_run`, `emit/bitcode.rs`, its hardware test in `emit/buffer_tests.rs`). The
  `bitcode.rs` conflict was resolved by adding its `blocks_and_phis` test helper to this tree's own test block.
- #6234 (ExzoTikStyle), e180dc90c: three shadow ray-query replacements
  (`shaders/replace/1250dc0656b3c091`, `fb515ca95d694c18`, `ffd9788ba9fec033`) share one inline ray-query walk
  instead of one per query, with the query lists they are checked against (`apps/cmac/tests/shadow_queries/*.txt`,
  new) and the test in `apps/cmac/tests/shader_sources.rs`. Its third test (`shadow_replacements_keep_wave32_on_both_host_profiles`)
  is left out: it reads a replacement list and heap-limit folders LarpCity's build script makes and ours does not;
  the build compiles the three with dxc and fails on an error (they compiled). The procedural-primitive skip flag is
  kept on all seven ray queries. Not one of Darner's files; the picture is the same, the work per shadow ray is less.
- #6012 (vanya890), 7dad045c8: the `v_mbcnt_lo` hardware check runs one lane, so it holds on every card (test
  only, `emit/buffer_tests.rs`).
- #1586 (mihalij, with ExzoTikStyle and vanya890), cf0996a2b: a translator panic no longer kills a pipeline
  worker or leaves a waiter asleep for good. `pipeline.rs` `catch_translation` takes a panicking translation as a
  failed one (kept as failed, asked once); `pipeline/make.rs` `catch_make` marks the pipeline unavailable and
  wakes its waiters; the translator's thread-local mode flags are restored on unwind through the new
  `cmac-shader/src/scope.rs` (`emit/lower.rs`, `ir.rs`, `structure.rs`), with tests. This tree has no forced
  32-lane mode (that came with #5982, not taken), so that one line of LarpCity's test is left out.

Card memory, streaming and submission (`crates/cmac-gpu`):

- #6271 (aptenstudio, with yahiake, mihalij and others; issues #5320 and #6070), 3f516a155, two parts:
  - The heap of an alias pool layout the title replaced (an in-game upscaler change) stayed on the card for the
    rest of the session. Now the view slots that still show a resource placed there are found and made again at a
    submission, and the heap leaves with its last resource (`poolheap.rs` `Replaced`, `replaced_due`,
    `replaced_looked`; `descriptor.rs` and `descriptor/host.rs` `slots_placed_in`, `remake_placed_in`, `Again`;
    `host.rs` `let_replaced_pools_go`; `resource.rs` `written_is`; `shadow.rs` `copies`). Pool sharing is on for
    cards under a 10 GB budget, so this is memory an 8 to 10 GB card gets back. New switch
    `CMAC_POOL_LET_GO`, on as in LarpCity; `0` drops the layout as before. Adapted to this tree's kept slots
    (`KeptSlots`: the lock-free bit, then a copy under the stripe), its `RwLock` texture copies (`try_read`) and
    vodka's lock-free draw look in `make_from` (taken only for a plain making).
  - Pooled textures the title discards for its shaders to read or write are given zeros first (a clear of a
    render target, or copies of zeros), which ends the green and red fringes on the water on cards where the pool
    is shared (`barriers.rs` `taken`, `zero_textures`, `zeroed_batch`, `copied_batch` and the rest, with tests and
    hardware tests). It changes what the picture shows, so it sits behind the new switch `CMAC_DISCARD_ZEROS`, off
    (the picture rule); LarpCity has it on. Recorded through this tree's `Rec::list7` (counted as work).
- #6200 (ExzoTikStyle, after MrHumanRebel's #5695), 7b84ad193: the fed graphics heap's copies are sent early once
  512 KiB are queued and the readers before them have retired (`heapfeed.rs` `QUEUED_BYTES`, `try_early`;
  `host.rs` `heap_early`, `try_feed_early`; `shadow.rs` `test_fed`). This tree's heap feed is sharded (LarpCity
  #3859 with vodka 45c0aaf), so the queued count is also kept by the shard path; behind the new switch
  `CMAC_HEAP_FEED_EARLY`, off (adapted, and only a game run can show it helps).
- #6195 (ExzoTikStyle, supersedes #2886), fbb66d80a: the release reaper's admission is bounded (4,096 entries,
  64 MiB) and resources it cannot size are retired at once; releases go as one entry per batch (`host.rs`
  `ReleaseEntry`, `ReaperBatch`, `bury`). Inside the existing `CMAC_OPT_RELEASE_HELD` path; no new switch.
- #6291 (ExzoTikStyle), 389ef4206: the idle-window sweep retires the windows it lets go in batches of up to
  16 MiB (one reaper entry a batch, not one a window), makes its memory queries outside the table's lock, and
  prunes dead card entries even when nothing is let go (`shadow.rs` `let_go_idle_from`, `idle_window_test`,
  `retire_idle`, `batch_shadow_chunks`, with three tests; `host.rs` `retire_release_many` opened to it). This
  tree's waits are kept in the sweep's test: the shortest wait after the host refused memory (open pull request
  #5124, `CMAC_OOM_RETRY`) and under the commit valve's floor.
- #6276 (Yahia Kemari), 134918fa5: GPU memory is let go after the locks that guard it, not under them: a slab heap
  let go is handed back and dropped after the slab lock (`ownedslab.rs` `Placing`), and a mip read's memory is
  made and zeroed before the mip table's lock (`mips.rs`). Fewer threads held up behind a driver release.
- #6124 (Logan), 559c45bc4: a buffer several bottom levels share is counted once in the live ray-tracing parts
  (`rt.rs` `live_parts`, deduplicated with a fast set instead of a sort). Vodka's read-lock fast path and this
  tree's `upload_live_tables` kept.
- #3438 (BeegSchmooze, issue #3237), 0d8cd4eca: a kept view the title asks for again gets a second chance before
  it is dropped at the cap, so a view still in use is not read as no view (low mips) when driving back into an
  area (`descriptor.rs` `entry_kept`, `asked_again`, with tests).
- #2416 (Artemiy, with vanya890), 62cdad99f: a pipeline bind keeps its pipeline and root signature under one lock
  (`host.rs` `keep_pipeline`, `bound_pipelines`), a submission's set of objects sent is kept per thread
  (`SentObjects`), and mesh draws, the budget zeroing and region resolves use the list7 cast once instead of a
  cast each call (`draw.rs`, `host.rs`, `list.rs`); `draw.rs` also skips building an empty view list. Through
  this tree's `Rec::list7`, so those calls count as work for the empty-list skip.
- #6286 (ExzoTikStyle, with vanya890, TankTopGorilla and mihalij; carries #6031 forward), c9d026b06: at a present
  only the presenting queue passes its unmet waits; other queues keep theirs, so a consumer is not run before its
  producer publishes (`queue.rs`, `fence.rs`, `host.rs`, `dlssfg.rs`, `list.rs` `ValueWait::for_test`, tests in
  `queue.rs` and `list/wait_tests.rs`). New switch `CMAC_PRESENT_RELEASE_SCOPED`, on as in LarpCity; `0`
  forces every queue at a present as before.
- #3285 (Rudra), 512cfb7a6 and d063ce6aa: committed render targets placed in heaps of their own, an opt-in test
  (`placedrt.rs`, new; `resource.rs`; `poolheap.rs` `castable_info` opened to it; `host.rs` `placedrt::second`).
  Behind the new switch `CMAC_COMMITTED_RT_PLACED_TEST`, off as in LarpCity.
- #6192 (mihalij), 47cffcc37: `CMAC_ALIAS_SHARE` keeps the warm pipeline manifest (it picks memory, not a
  pipeline's description). Listed with this round's new switches in `pipeline/manifest.rs` `RUNTIME_ONLY_UP8`,
  with the keep test.

Loader and system calls:

- #4383 (s3lverd), b20145818: the loader's `layout()` reads are bounded by the image's size
  (`cmac-loader/src/relocate.rs`).
- #6248 (mihalij), 342140d27: the zero-format 1D tiling probe the title makes is answered
  (`cmac-hle/src/modules/xg.rs`).
- #6267 (Yahia Kemari), 3771517c8: a storage file's length is asked once and kept, not before every read
  (`cmac-hle/src/modules/dstorage.rs`, `File::len`). Vodka's per-open generation kept.

### New switches

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_POOL_LET_GO` | on (as LarpCity) | A replaced alias pool layout's heaps leave the card once no slot shows them (#6271). |
| `CMAC_DISCARD_ZEROS` | off (LarpCity: on) | Zeros for pooled textures the title discards for its shaders (water fringes, #6271). |
| `CMAC_PRESENT_RELEASE_SCOPED` | on (as LarpCity) | A present forces only its own queue past unmet waits (#6286). |
| `CMAC_HEAP_FEED_EARLY` | off (LarpCity: on) | Fed heap copies sent early from 512 KiB queued (#6200), adapted to the shards. |
| `CMAC_COMMITTED_RT_PLACED_TEST` | off (as LarpCity) | Committed render targets placed in heaps of their own (#3285). |

All five and `CMAC_ALIAS_SHARE` are runtime-only in the warm manifest. None has an AMD twin: they need lines in
`docs/parity-classes.txt` (coordinator's file) before `cargo xtask switches --parity` and the xtask test.

### LarpCity defaults this tree overrides

- `CMAC_DISCARD_ZEROS` off here, on in LarpCity: it changes what the picture shows (the picture rule).
- `CMAC_HEAP_FEED_EARLY` off here, on in LarpCity: adapted to this tree's sharded heap feed and unproven here.
- #6004 79a3a4670 (record priority): already here as `CMAC_OPT_RECORD_PRIORITY` from the round-7 pull request
  port; ours kept.

### Left out

- #5963 (Yahia Kemari, rebuild of #3746), 4b2816246: this tree already has the scoped wake signals and the refusal
  backoff (vodka's version, more refined). The rest (a refused map's rollback wakes its waiters, the streak kept
  across that wake, test observability) saves under 1 ms of a streaming thread's park and would need rewriting
  for vodka's reserve-first hand-out (19 conflicts).
- #4114 (Xyzstk and others), ba0bd057b: compute EXECZ scalar joins and group barriers. It changes how many compute
  programs are lowered and refuses some it translated before (their dispatches would drop); only a game run can
  show the picture is unharmed, and it conflicts with this tree's translator.
- #5982 960492f8d (3,351-line translator change, 11 conflicts) and #5978 36b33a353 (opt-in loop-invariant motion,
  not on by default, 9 conflicts): too large for this round.
- #5928 63302cab9: the warm manifest keyed by an explicit source list; risky with this tree's many extra sources,
  start-up only.
- #6236 73487896b: menu input during warm-up (interface; conflicts with this tree's preparation flow).
- #6164 eab552ed5: our program eae3498e6553afa8 is vodka's native 32-lane replacement; the bug was in the
  translation under Proton, and its uint change would desync from our float4 read.
- #6288 97935c848: texture dimension and mip limits checked earlier. Validation only; it could refuse a texture
  the host makes today, with no speed or memory gain.
- #5858 e9975a116 and #5852 d2713d0ab: how a few switches' values are read (numbers past their width, off-words in
  any case). Nothing changes at default settings; #5858 also touches a translator source.
- #5590 9e562c072: lowering of two dot-product instructions no known program here needs.
- #2027 7553af899: library-loading hardening; not speed or stability, and it touches how the upscaler's libraries
  load.
- #6282 f0a37eae0: integrated graphics only; discrete cards unchanged by its own tests.
- #6203 db0d228ac: an experimental record-set guard for one title build.
- #2960 18f73e6b9: a test of code that differs here.
- #3784 9791c96c0: needs the `fast-bcpack` crate, not in the offline cargo cache.
- #6198 a6fb249f1: `cmac-hle` settings files (coordinator's uncommitted work) and diagnostics.
- #3890 16c3f3c7e: an input feature. #4255 (sgd5): a shader survey scanner. #1844 ee38f8817 and #4955 49c242ad2:
  diagnostics only. #6190 1ecdb2e36: Wine only. #3624 13c765778: FSR frame generation proxy (NVIDIA keeps DLSS
  frame generation).
- CI, documentation, tools, Linux and launcher commits: #6100, #6277, #4959, #6245, #6253, #6042, #5073, #6108,
  #5446, #6027, #5593, #1589 and the measurement tools.

### Clippy fixes in ported code (no behaviour change)

- `host.rs` `drain_ready_in_place` (#6195): `append` for `extend(drain(..))`.
- `shadow.rs` `let_go_idle_from` (#6291): `BTreeMap::extract_if` is newer than the workspace's minimum Rust (1.88);
  the keys are collected and removed under the same lock instead.
- `heapfeed.rs` test (#6200): the constant assertions are `const` blocks.
- `pipeline.rs` test (#1586): `Some(x.ok()?)` written `x.ok()`.

### Checks run (2026-12-12)

- `nvidia/cmac`, target `D:\mudskipper-wt\target-up7`, `CARGO_BUILD_JOBS=2`:
  `cargo clippy --offline --locked --workspace --all-targets -- -D warnings`: clean.
  `cargo test --offline --locked --workspace --no-fail-fast`: 46 test binaries, 2,908 passed, 0 failed, 86 ignored.
- Worktree root, target `D:\mudskipper-wt\target-up7-root`, `MUD_D3D12_ADAPTER=__ci_no_hardware__`:
  `cargo test --offline --locked -p mudskipper-gpu --lib rt::replace`: 9 passed, 0 failed.
- The game and the built executables were not run.
- `crates/cmac-formats/src/bcpack-tables.bin` (git-ignored, needed to build) was copied from this worktree's own
  AMD copy, the same bytes (SHA-256 checked); it is not added.

## 2026-12-17: vodka 0.7.2's promoted bindings, the constant views (`CMAC_PROMOTE_BINDINGS`)

The first of vodka's 0.7.2 "GPU and shader performance" items brought into the CMAC Engine (`nvidia/cmac`), in the
main checkout on `feature/nvidia-rev3` at 02d0170, nothing committed. vodka (skuza-oss/vodka, GPL-3.0-or-later)
made them in one squashed commit, 60e4ffd (2026-12-14, v0.7.2), so nothing could be merged commit by commit: the
feature was read at vodka v0.7.7 (6a4f304) and written again for this tree's translator and layer, which differ
from vodka's in the places it touches. vodka's promoted bindings follow @frizzynero's Whiskey v0.1.1
(nerofrizzy/Whiskey); the isolation of the two sun-tile programs that must stay unpromoted is vodka 0.7.3's, found
by @PandaChanMan. Every code change carries a dated comment that names vodka and the release.

Why: at one save spot and the same draw count, almost every translated pass took 1.4 to 2.3 times as long on the
card here as on vodka 0.7.5, and vodka 0.7.7 with `LARP_PROMOTE_BINDINGS=0` lost 1.9 ms of graphics queue time a
frame (19.13 ms against 17.25 ms; the coordinator's runs, 2026-12-17).

### Taken

- Promoted constant views in the translator (`cmac-shader`, new `emit/lower/promote.rs`, hooks in
  `emit/lower.rs`): a table's constant view at a fixed place, which the translation reads through the stage's
  table list in `t252` and a raw buffer view, is read instead through a root constant buffer view of the stage's
  own, `b128` on in the root views' space, with `cbufferLoadLegacy`. The plan is vodka's: only places every use
  of which is a constant view read at a fixed place below 64 KiB (the 64 KiB test is ours); the places read most
  first, at most 14 in a compute stage, 8 in a pixel stage and 3 in a vertex or mesh stage; a stage's share of
  the root signature's 64 DWORDs (compute 64, pixel 36, vertex and mesh 28) caps how many, and a stage past its
  share is lowered again with fewer, then with none (`CMAC_ROOT_BUDGET_GUARD`). Never promoted: the two sun-tile
  compute programs 2f03a2df10503cef and 9991e29feaa26e3e (vodka 0.7.3 and 0.7.6), and the three GI programs whose
  spare constants this tree's replacements own. `HostShader::promoted` says which register reads which table
  entry.
- The layer (`cmac-gpu`): `pipeline/host.rs` lays a promoted view out as a root constant buffer view and keeps
  it apart from the title's root views (`Stage::promoted_cbvs`), leaves promoted entries out of the stage's table
  plan, and makes a pipeline whose root parameters pass 64 DWORDs once more from its stages' unpromoted forms
  (`Lean`, vodka's "lean" stages). New `draw/promoted.rs` points each promoted view at the bytes its table entry
  names at every bind, from the sources the unpromoted read has (`table_constants`, now with the heap view
  optional) and zeros for a null view.
- Shader cache (`shader_cache.rs`): an entry carries its promoted bindings behind everything else and only when
  it has some, so an entry without them is the bytes it was. A program with a replacement shader keeps its
  unpromoted form in an entry of its own (`shader-unpromoted.dxil`), as the replacement is written against it;
  a program the trial in force runs as translated (`CMAC_TRIAL_TRANSLATE`) has the promoted form.

### The cache key (the owner's rule: with the switch off nothing a player keeps is invalidated)

The translator's key hashes the code of every translator source, so code added for a switch that is off would
still have changed every key. New here (`cmac-shader` `lib.rs`): code added for a later switch stands between the
whole-line comments `// cmac-key:added-begin` and `// cmac-key:added-end`; with no later switch on, a source is
hashed without those lines (`baseline_code_of`), new sources are in `later_sources()` and new switches in
`LATER_SWITCHES`, neither in the lists the key is made from; with `CMAC_PROMOTE_BINDINGS` on, the whole code, the
later sources and the later switches' values are hashed too, so every translation has another key and old and new
entries never mix. Existing lines of a keyed source are never changed for a later switch, only lines added.
`tests/key_baseline.rs` pins the BLAKE3 of the baseline code of each keyed source and of the list as a whole to
what a clean export of 02d0170 gives (`tests/key_baseline/pinned.in`).

### New switches

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_PROMOTE_BINDINGS` | off (vodka: on) | Promoted constant views. On, every translation is made again under a key of its own. |
| `CMAC_PROMOTE_CBVS` | all (as vodka) | With the first: the stages it promotes in (`all`, `cs`, `ps`, `hashes`, `0`). |
| `CMAC_ROOT_BUDGET_GUARD` | on (as vodka) | With the first: a stage past its share of the root signature is lowered again with fewer. |

Lines for the three, and for the two variables of the baseline test, are in `docs/parity-classes.txt`;
`docs/parity-matrix.md` was written again by `cargo xtask switches --parity`.

### Left out for now

- vodka's promoted shader resource views, table views and samplers (`LARP_PROMOTE_SRVS`, `_TABLE_SRVS`,
  `_TABLE_UAVS`, `_SAMPLERS`).
- The `.cbvs`/`.srvs`/`.tsrvs`/`.tuavs` sidecars of vodka's replacement shaders: a replaced program stays
  unpromoted here.
- vodka's per-list cache of scratch copies by address (and its 0.7.3, 0.7.4 and 0.7.6 fixes): every bind asks
  for its bytes again; a constant view off 256 bytes in fed memory costs a scratch copy at each bind.
- vodka 0.7.7's one-stage-at-a-time lean fallback (#2810): every promoted stage of a pipeline past 64 DWORDs goes
  unpromoted together.

## 2026-12-18: promoted table views in the layer, and the promoted forms of the three GI replacements (`CMAC_PROMOTE_REPLACED`)

The second step of the 2026-12-17 section, same checkout, nothing committed. From vodka (skuza-oss/vodka,
GPL-3.0-or-later) 0.7.2 to 0.7.7 (read at 6a4f304): its "tier 3" promoted bindings, a texture or buffer view of a
table bound as a root descriptor table of one view, and the sidecars that give its own replacement shaders the
same bindings. vodka's promoted bindings follow @frizzynero's Whiskey v0.1.1 (nerofrizzy/Whiskey).

Why: the two GI compute programs the coordinator named run in 0.280 ms and 0.298 ms here against 0.165 ms and
0.193 ms on vodka 0.7.7 with its bindings promoted, and 0.261 ms and 0.277 ms without (the coordinator's runs,
2026-12-17): vodka's gain there is all in these bindings.

### Taken

- Table views in the layer (`cmac-gpu`). `cmac_shader::emit::Promoted` has `table_srvs` and `table_uavs` beside
  its constant views: register in the new space 2 (`PROMOTED_TABLE_SPACE`, vodka's `PROMOTED_TABLE_SRV_SPACE`),
  table root parameter, entry and shape. `pipeline/host.rs` lays each out as a root descriptor table of one view
  (`Stage::promoted_tables`), and new code in `draw/promoted.rs` points it at every bind at the host slot the
  stage's list has for the entry (`bind_promoted_tables`). This is where the port departs from vodka: vodka makes
  a slot of its own for each promoted view at the bind and builds no list for it; here the entry stays in the
  stage's table plan and its list, so its view is made, kept alive and kept right by the code that does so for a
  read through the list, and the bind only reads the list's word. What the card saves is the same (no load of the
  list, no view picked from the heap by a computed index); what the processor saves on vodka by skipping the list
  is not saved here. A raw buffer view's shift goes into a user-data dword (`USER_PROMOTED_SHIFTS`, two bits a
  view, vodka's `USER_PROMOTED_SRV_SHIFTS`). The shader cache's entry writes the new lists (`PRM2`).
- The promoted forms of replacements (`shader_replace.rs`): with `CMAC_PROMOTE_REPLACED`, a compute replacement
  that has `promoted/<hash>.compute.dxil` and `<hash>.compute.promoted` in the replacement folder runs that
  form. The declaration is one file where vodka has four (`.cbvs`, `.srvs`, `.tsrvs`, `.tuavs`):
  `cbv|srv|uav <register> <table root parameter> <entry> [tex2d|buf|raw]` and `shifts <user-data dword>`. The
  form is refused, and the replacement runs as it is, unless every register its container binds in the promoted
  spaces is declared with its kind, the replacement in the pipeline is the folder's ordinary one, the stage reads
  lists, the tables named are the stage's, and the shifts dword is free. `pipeline/host.rs` lays the form's
  bindings out, creates the pipeline from its code and falls back to the replacement if the host refuses it or
  the root signature has no room; the GI slot variant (`CMAC_REV7=gi`) is not used for a stage that runs a
  promoted form.
- Three sources, `nvidia/cmac/shaders/promoted/`: the temporal GI pass 34fb51b8a0312e82, the probe pass
  2dc364df5d3278b8 and the translucent probe pass 940c2635dc1312f4, as vodka 0.7.7 ships them, with one change:
  vodka's root shader resource views for raw buffers (`t128..` in space 1, its `.srvs`) are views of tables like
  its other raw buffers (the next `t` registers in space 2), their shifts after the others' in `ud[1].w`. The
  layer has no root shader resource view tier. The build compiles them into `target/shader-replace/promoted/`
  and copies the declarations there (`apps/cmac/build.rs`).

### What stays the same with the switches off

`CMAC_PROMOTE_REPLACED` unset: the `promoted/` folder is not read and is no part of the replacement folder's
identity, no stage has a promoted form, and the replacements' own sources and outputs are untouched (the new
sources are in a folder of their own). The translator's baseline key is unchanged: the additions to keyed sources
stand between the `cmac-key:added` marks (`tests/key_baseline.rs`). With `CMAC_PROMOTE_REPLACED` set, the
replacement identity that names warm pipeline manifests changes, and a pipeline of a promoted form has another
root signature and other code, so another cached pipeline.

### New switch

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_PROMOTE_REPLACED` | off | A compute replacement with a promoted form runs it. Independent of `CMAC_PROMOTE_BINDINGS`. |

A line for it is in `docs/parity-classes.txt`; `docs/parity-matrix.md` was written again.

### Left out for now

- The translator's side of the table views (vodka's `plan_promoted_table_srvs`): no translation has any yet, so
  only the three promoted forms use the layer's new code.
- vodka's root shader resource views, bundles of several promoted views behind one table, promoted samplers, and
  the promoted form of f0c91b4d2578f5bf (vodka has sidecars for it too).

## 2026-12-18: a list keeps where its promoted constant views read (the processor's side of `CMAC_PROMOTE_BINDINGS`)

Same checkout, nothing committed. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 0.7.2 to 0.7.7 (read at
6a4f304): its cache of a list's promoted constant views by address (`cbv_gpu_cache`, `prepare_cbv_cache`,
`cached_cbv` in `larp-gpu`'s `draw.rs`), with what its 0.7.3, 0.7.4 and 0.7.6 settled about it. vodka's promoted
bindings follow @frizzynero's Whiskey v0.1.1 (nerofrizzy/Whiskey).

Why: the coordinator's first timed runs of the constant views (2026-12-18, the standing spot, about 6,100 draws a
frame) gave the card back about 2.7 ms a frame (graphics queue 20.95 ms to 18.19 ms) and cost the processor:
preparing a frame 3.3 ms to 4.75 ms, of it the copies at submission 0.10 ms to 0.96 ms (1.3 MB a frame), the
translation workers' time 1.6 ms to 3.2 ms a frame, and the submitting thread's wait for the card down to
0.42 ms, so the processor's work per bind now costs frames. The first port asked for every view's bytes again at
every bind and copied a view off 256 bytes into the list's scratch memory each time.

### Taken

- `draw/promoted.rs`, `Kept`: a draw state keeps, for its list, the host GPU address each range of bytes (title
  address, size) was bound at, and a later promoted view of the same bytes in the list is pointed there with
  nothing asked, copied or counted again. Kept are bytes of the fed heap bound where they lie, and bytes copied
  into the list's scratch memory when the list is submitted or closed (every such copy of one range in a list is
  made at the same moment, so a second would hold the same bytes). Not kept, as in vodka since its fixes: what is
  read or copied on the card in the list's order, and a piece's system copy read at the bind.
- What the answers stand under. vodka's scope is its list, the list's refreshes, its count of changes and an
  epoch it moves at every draw or dispatch that may write buffers. Here: the list and its refreshes
  (`HostList::refresh_key`, emptied by a title copy), the count of changes of the host copies
  (`descriptor::stage::seq`) and the frame, as the layer's memo of host copies and its recorded input buffers
  stand; and everything is forgotten at the bind after one that may write buffers on the card (a dispatch, a
  stage that stores), when the list's tables are done and when the state is cleared. vodka's opt-in reuse across
  such writes (`LARP_CBV_SCRATCH_REUSE`) is not taken.
- The bind's own cost. Bytes of the fed heap on 256 bytes are bound from the feed's one copy with no count taken
  of the copy or of its buffer (two counts every recording thread moved at every bind); the address of a scratch
  copy is the one the list gave, not asked of the buffer again; and the counts the log line reads are the draw
  state's own until its list changes (the first port moved a shared counter at every bind).
- The log line `promoted bindings: constant views bound as root views so far` now comes every 2^24 binds and
  adds, of the views bound at their bytes: `kept` (found in what the list kept), `in_place` (fed heap, where they
  lie), `copied` and `copied_bytes` (scratch copies). What is left of `bound` was read on the card.

### What stays the same

No switch of its own: it is part of `CMAC_PROMOTE_BINDINGS`, and with that unset no stage has a promoted
constant view, nothing is kept and no translation, cache key or pipeline key moves (the one line that runs at
every bind then swaps a flag). With it set, the translations and the pipelines are those of the first port: the
shader cache and the pipelines made for it are used as they are. The bytes a view reads are those the first port
bound for it, from the same source at the same moment.

- The bind reads a table's records together: a stage's promoted constant views are kept in the order of their
  tables (`Stage::promoted_cbvs`), and the table's root value, its heap, what describes it and the hold on a
  persistent table against its rewriting (`list::table_reading`) are taken once for a table's views, not once
  for each.

### Bytes off 256 bytes bound where they lie (`CMAC_PROMOTE_CBV_ROWS`, ours)

Not in vodka, which copies a promoted constant view's bytes into the list's scratch memory when they do not lie
on 256 bytes of a buffer (a root constant buffer view begins on 256 bytes). The title's constants mostly lie in
its graphics heap, fed in the card's memory, on 16 bytes: about one in sixteen is on 256. With what a list
keeps, each such range is still copied once a list at the list's submission, on the submitting thread.

- The translator (`emit/lower/promote.rs`): with the switch, every load from a promoted constant view adds the
  rows of 16 bytes the host gives for the view, four bits a view in user-data words of the new kind
  `USER_PROMOTED_ROWS` (0x10d), read once in the entry block. A load at a fixed offset becomes
  `cbufferLoadLegacy(view, rows + row)`; one at a computed offset adds the rows' bytes to its address.
- The layer (`draw/promoted.rs`): for a stage whose translation asks for the rows word, bytes of the fed heap
  that lie on 16 bytes are bound at the 256 bytes below them in the fed heap's buffer, the rows between set in
  the stage's rows word, where the view still ends within 64 KiB and within the buffer. The card then reads the
  same bytes the unpromoted read finds through the heap view, with no copy and no fill step. Other bytes are
  bound as before with rows 0. A list keeps such an answer for stages that add rows only.
- With the switch off (the default) the translations with `CMAC_PROMOTE_BINDINGS` are byte for byte those
  without the new code (checked over the archive, below), and no stage asks for a rows word, so nothing is
  bound below its bytes.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_PROMOTE_CBV_ROWS` | off | With `CMAC_PROMOTE_BINDINGS`: promoted constant views' loads add host-given rows; fed bytes off 256 bytes are bound where they lie. Changes the translations (a shader cache of its own, new pipelines). |

It is a later switch (`cmac_shader::LATER_SWITCHES`): hashed into the keys only while `CMAC_PROMOTE_BINDINGS` is
on. A line for it is in `docs/parity-classes.txt`; `docs/parity-matrix.md` was written again.

To be measured before it is believed: whether a row the card adds to each constant load costs the card time
(the promoted read's gain was measured with fixed rows).

### Left out for now

- vodka's cache of a whole stage's promoted arguments (`LARP_PROMOTED_STAGE_CACHE`).
- The promoted forms of replacements (`CMAC_PROMOTE_REPLACED`) add no rows: their constant views off 256 bytes
  are copied once a list.

## 2026-12-18: vodka's table views in the translator, textures and typed buffers (`CMAC_PROMOTE_TABLE_SRVS`)

Same checkout, nothing committed. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 0.7.2 as read at 0.7.7
(6a4f304): its third tier of promoted bindings, the table views (`LARP_PROMOTE_TABLE_SRVS`,
`plan_promoted_table_srvs`, `table_srv_candidates`, `promoted_table_srv_info`, the hook in `handle`,
`table_srv_handle` and its resource records in `larp-shader`'s `emit/lower.rs` and `emit/shader.rs`). vodka's
promoted bindings follow @frizzynero's Whiskey v0.1.1 (nerofrizzy/Whiskey).

Why: after the constant views, a pixel program that samples a dozen textures of a table still reads, for each
and in every block that uses it, the word the stage's list has for the entry (a raw buffer load through `t252`)
and makes its handle from the view heap at that index. The layer's side was there since the promoted forms of
the GI replacements (above): a root descriptor table of one view for each such view, pointed at the slot the
list has for the entry.

### Taken

- The plan (`emit/lower/promote.rs`, `plan_promoted_tables`): the table places a texture or a typed buffer is
  read at, loaded at a fixed place of a table outside the waterfall loops, as a shader resource view; the most
  read first; vodka's shares of the root signature after the promoted constant views (20, 12 and 6 views of 58,
  34 and 24 DWORDs for a compute, a pixel, a vertex or mesh stage), one DWORD a view. A place read as two
  shapes is left out. Registers `t0` on in the promoted tables' space (2).
- The handle (`emit/shader.rs`, `table_srv_handle`; the hook at the head of `Lower::handle`): a use of a planned
  place whose shape is the planned one takes `createHandleFromBinding` of the register, made once in the entry
  block and annotated as the use's handle was; the module's resource list and the container's bindings name the
  view with its class (`Texture2D<vector<float, 4> >` and the like, a vector type added to the bitcode writer).
- `HostShader::promoted.table_srvs` names the views whose handle was made; the layer lays out their root tables
  and binds them as it does a promoted form's (`pipeline/host.rs` `promoted_params`,
  `draw/promoted.rs` `bind_promoted_tables`), and keeps their entries in the table's list.
- The root budget guard counts the tables: a stage past its share is lowered again with less, then with none.

### Where it differs from vodka

- Off unless `CMAC_PROMOTE_TABLE_SRVS` is set (vodka: on unless `0`), and nothing without
  `CMAC_PROMOTE_BINDINGS`. Values as vodka's switch without `raw` and `tex`: `1` or `all`, `cs`, `ps`, or the
  hashes of programs.
- No raw buffers. A raw view of a table here is often bytes the list names by their place in the fed heap's
  view, with no view of their own; a table of one view would need one made at every new address.
- The table's list stays. vodka takes a place only when every use of it can be read by register and rules a
  place out for one use that cannot; here such a use reads the view through the list as before, so other uses
  do not rule a place out, and a use whose handle is of another shape or component type than the register's
  takes the list too. The component type is the first handle's asked for the register, not looked for in the
  plan.
- No joined tables (`LARP_JOINED_TABLES`), no table samplers (`LARP_PROMOTE_SAMPLERS`), no unordered-access
  views from the translator.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_PROMOTE_TABLE_SRVS` | off | With `CMAC_PROMOTE_BINDINGS`: textures and typed buffers at fixed places of tables are read by register, each a root descriptor table of one view. Changes the translations (a shader cache of its own, new pipelines). |

It is a later switch (`cmac_shader::LATER_SWITCHES`): hashed into the keys only while `CMAC_PROMOTE_BINDINGS` is
on. A line for it is in `docs/parity-classes.txt`; `docs/parity-matrix.md` was written again.

With the switch unset the planner returns nothing and no translation changes: the baseline key test stands
(`tests/key_baseline.rs`), and the offline translation of the archive is compared below.

## 2026-12-18: the host's half conversion alone (`CMAC_F16_HOST`), and vodka 0.7.7's strict set and legacy product for the fast float bits

From vodka (skuza-oss/vodka, GPL-3.0-or-later): 99b03b8 (the half part of its `FAST_FP`), and, as they stand at
v0.7.7, `strict_fp_insts` / `strict_fp_cone` (`larp-shader` `emit/bitcode.rs`; the split adapted there from
Arkenoz's vodka PR #1141, 1dad346e) and the one-compare form of `legacy_mul` (`emit/lower.rs`).

### Why

Offline, the same four programs translated by this tree and compared by their operations: a pixel program that
computes in 16-bit floats came out several times larger here. Two settings of the measured profile explain it,
both chosen for exactness: `CMAC_SHADER_OPT=rev9` leaves `FAST_FP` and `FAST_MUL_LEGACY` out, and
`CMAC_LEGACY_MUL=off` tests both factors of every legacy product. With `FAST_FP` vodka narrows a 16-bit result by
one host operation and, in its clean-up, takes a half that is widened straight after its narrowing as the f32 it
was narrowed from; here each narrowing is the exact sequence of `CMAC_F16_NATIVE` (19 to 24 operations) and the
value is widened again by another.

What the fast bits change on an RTX card, by this crate's own on-card tests run with
`CMAC_SHADER_OPT=0xffffffff` (11 of them fail, as they should): the card's conversion rounds toward zero where
the console rounds to nearest, gives 65504 where the console's overflow is an infinity, and makes every NaN
`0x7fff`; a median of three with a NaN among them is another input than the console's; a fast legacy product
gives -0 for a finite factor times 0 and a NaN for 0 times an infinity read from memory.

### Taken

- **`CMAC_F16_HOST`** (off unless set; `emit/mod.rs` `half_host`, `emit/lower.rs` `f16_bits`,
  `emit/bitcode/opt.rs`, `Module::half_host`): the host's `legacyF32ToF16` at every narrowing and the fold of a
  narrowing widened again, and nothing else of `FAST_FP`: no fast-maths flags, no multiply-add, the exact
  maximum, minimum, median, sine and legacy product. vodka has no switch for this part alone. Not exact: the host
  rounds as it likes whatever mode the program set (toward zero on NVIDIA and WARP), a NaN's sign and payload are
  the host's, and a value that is not narrowed between two operations keeps the bits a half would have lost and
  stays finite past 65504.
- **The strict set** (`emit/bitcode.rs`, `Module::strict_fp_split`, taken by `strict_fp_insts` while the module
  is written with fast maths): the cones of the strict outputs and of the NaN and infinity tests are walked
  first, the local guards (a float division; an add, subtract or multiply of what may be no finite number) are
  set after. The form of v0.5.2 set the guards first, and the walk, which takes a set mark as "seen", stopped at
  a division: what feeds a division in front of a position, a depth or a NaN test was written with fast-maths
  flags. Without `FAST_FP` the set is the one it was (only the `COLOR_MAD` contraction reads it then).
- **The legacy product** (`emit/lower.rs`, `legacy_mul`): with `FAST_MUL_LEGACY`, where exactly one factor may
  be an infinity or a NaN and the program tests no float class, one compare of the other factor against zero and
  a select (none where it is a constant other than zero), in place of the tests of both factors.

### Where it differs from vodka

- All of it is off unless asked: `CMAC_F16_HOST` is a later switch and a gate of them
  (`cmac_shader::LATER_GATES`), and `FAST_FP` / `FAST_MUL_LEGACY` are off unless `CMAC_SHADER_OPT` names them
  (vodka: on for every card but Radeons outside its list).
- vodka's later `may_be_non_finite` (an exponential, a logarithm and a reciprocal square root proven finite by
  bounds) is not taken: ours counts every one of them as possibly not finite, which keeps more operations strict.
- vodka's `CLASS_CONE_MUL` (the host's product where a program tests float classes but no test reads the
  product; a pass over the module) was not taken with this section; it is taken in the next one.

### Keys

- `CMAC_F16_HOST` set: every key is another (`later_key`), as with `CMAC_PROMOTE_BINDINGS`.
- `CMAC_SHADER_OPT` naming `FAST_FP` or `FAST_MUL_LEGACY`: the keys take in the form of the two
  (`emit::fast_fp_key`, hashed by `cmac-gpu` `shader_cache.rs`), so a translation made with either bit by an
  earlier build is not served. With neither named and no later switch set the keys are the ones they were
  (`tests/key_baseline.rs`).

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_F16_HOST` | off | The console's 16-bit float results are narrowed by the host's one conversion operation, and a half widened straight after its narrowing is the f32 it was narrowed from. Not exact. Changes the translations (a shader cache of its own, one pipeline rebuild). |

A line for it is in `docs/parity-classes.txt`; `docs/parity-matrix.md` was written again.

## 2026-12-18: vodka 0.7.7's class-cone product (`CMAC_CLASS_CONE_MUL`), measured room for promoted views (`CMAC_PROMOTE_ROOM`), and bundled table views (`CMAC_PROMOTE_BUNDLE`)

Source: vodka (skuza-oss/vodka, GPL-3.0-or-later) as at v0.7.7: `larp-shader` `emit/bitcode/opt.rs`
(`relax_class_products`), `emit/lower.rs` (the bundle's plan), `larp-gpu` `pipeline/host.rs` (`BundlePlan`),
`draw.rs` (`promoted_bundle_slot`, `finish_bundle`, `FlatBundleCache`, `bundle_run`), `descriptor/host.rs`
(`copy_bundle`). vodka's promoted bindings and their bundles came after @frizzynero's Whiskey v0.1.1; its strict
set after Arkenoz's vodka PR #1141. Only the source was read; the measurements named below are offline
translations.

### Why

At one save spot and draw count the passes CMAC translates ran 1.4 to 2.3 times slower on the card than vodka's.
Counted offline on fourteen of the heaviest programs, two things were left after the earlier sections: with the
fast float bits a program that tests a float class anywhere kept the exact legacy product everywhere (vodka
relaxes those no test can see), and a stage with more views than DWORDs of the root signature kept reading the
rest through the heap (vodka gives them one table between them). A third was ours alone: the planners' estimate
of a stage's fixed DWORDs left a mesh stage with 20 DWORDs of user data no table at all, though four or five
DWORDs were free.

### Taken

- **`CMAC_CLASS_CONE_MUL`** (on unless `0`/`off`/`false`/`no`; it acts only with `FAST_MUL_LEGACY` named in
  `CMAC_SHADER_OPT`, which is off by default; `emit/lower.rs` `legacy_mul`, `emit/bitcode.rs`
  `note_class_product` / `note_class_input` / `backward_cone`, `emit/bitcode/opt.rs` `relax_class_products`): in
  a program that tests a float class, a legacy product whose factors pass the fast product's test is written in
  its exact form and noted; before the clean-up, each noted product that is neither in the strict set nor in the
  backward cone of what a class test reads is replaced by the plain product. The others stay exact.
- **`CMAC_PROMOTE_ROOM`** (off unless set; `emit/lower/promote.rs` `guarded`, `measure`, `measured_cap`): where
  a planner left a candidate out for want of room by its estimate, the stage is lowered a second time with the
  room counted from what the first lowering declared (its user data, its root views, its tables), and the second
  form is taken where it holds more views and is within the stage's cap as the host declares it. Ours, not
  vodka's: vodka's estimate is another and its mesh stages have the room.
- **`CMAC_PROMOTE_BUNDLE`** (off unless set; needs `CMAC_PROMOTE_BINDINGS` and `CMAC_PROMOTE_TABLE_SRVS`):
  - Translator (`emit/lower/promote.rs` `plan_promoted_tables`, `PROMOTED_BUNDLED`, `BUNDLE_MOST`,
    `table_view_dwords`): where a stage reads more textures and typed buffers at fixed places of tables than it
    has DWORDs for, the most read keep a table each, all but the last DWORD, and that one is the table of up to 48
    others, registers in a row. The code is the same as with a table each (each view is read by its register);
    the mark is a bit in the view's shape byte in `Promoted::table_srvs`, so the cache's record of a
    translation has the form it had.
  - Root signature (`cmac-gpu` `pipeline/host.rs` `promoted_params`, `PromotedBundle`): one descriptor table
    whose range is the bundle's registers from the lowest to the highest.
  - Bind (`draw/promoted.rs` `bind_promoted_bundle`, `Bundles`; `descriptor/host.rs` `copy_views`): the table
    is pointed at a run of the list's dynamic view slots that holds, at each register's place, a copy of the
    view the stage's list names for the entry, and the null view between. A list keeps its runs by the heap and
    the slots copied, in order, and gives them back with its other dynamic slots.

### Where it differs from vodka

- All three are opt-in or act only under an opt-in bit (vodka: on by default).
- The runs' cache is the list's own and is never invalidated: a slot a live list named shows the same view until
  the list ends (`descriptor/stage.rs`), a list's single slots are written once, and the null slot does not
  change, so a copy equals its source for as long as the list can bind it. vodka keys runs by the table's
  records as well (`BundleRecordCache`, `LARP_BUNDLE_RECORD_CACHE`) and has sub-ranges and runs of whole tables
  (`LARP_BUNDLE_SUBRANGES`, `LARP_BUNDLE_RUNS`); none of those is taken.
- vodka copies from a processor-side copy of the heap (its `shadow`); CMAC has none, so `copy_views` reads the
  shader-visible heap's slots. **That is outside D3D12's rules** (corrected 2026-12-18; this line said "allowed"):
  see "The condition for offering `CMAC_PROMOTE_BUNDLE`" below.
- `CMAC_PROMOTE_BUNDLE_FRESH=1` is ours: no run is kept, every bind copies. A check for a stale run; no key
  changes with it.
- Raw buffers are not in a bundle and not root views yet (vodka binds a mesh stage's raw tables as root views).
- With no free run of slots the draw or dispatch is dropped with one warning, as vodka's.

### Keys

- `CMAC_PROMOTE_ROOM` and `CMAC_PROMOTE_BUNDLE` are later switches (`cmac_shader::LATER_SWITCHES`): hashed, with
  `emit/lower/promote.rs`, only while a gate (`CMAC_PROMOTE_BINDINGS`, `CMAC_F16_HOST`) is set. With no gate set
  the keys are the ones they were (`tests/key_baseline.rs`).
- `emit::fast_fp_key` names the class cone, so a translation made with `FAST_FP` or `FAST_MUL_LEGACY` by an
  earlier build, or with `CMAC_CLASS_CONE_MUL=0`, is not served for one made with it.

### What a run shows

Log lines (info): `promoted bindings: bundles of views bound as one root table so far` with `bound`,
`from_cache`, `built`, `views_copied`, `null_views`, `no_free_run`, `uncached`; warnings `draw: dropped, no free
run of view slots for its stage's bundle of promoted views` and `promoted bindings: a bundled view's list has no
slot for it, it reads the null view`.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_CLASS_CONE_MUL` | on (acts only with `FAST_MUL_LEGACY` in `CMAC_SHADER_OPT`) | A legacy product no float-class test can see is the host's plain product, in programs that test a float class. Not exact, as `FAST_MUL_LEGACY`. |
| `CMAC_PROMOTE_ROOM` | off | A stage whose planners left views out by their estimate is lowered again with its measured room. Changes the translations of those stages. |
| `CMAC_PROMOTE_BUNDLE` | off | The views past a stage's DWORDs share one root descriptor table, filled by copies at the bind. Changes the translations of those stages. **A trial only: not to be offered until its copies read a heap that is not shader-visible (the condition below).** |
| `CMAC_PROMOTE_BUNDLE_FRESH` | off | Check for the bundle: no run of copied views is kept. |

Lines for the four are in `docs/parity-classes.txt`; `docs/parity-matrix.md` was written again.

### The condition for offering `CMAC_PROMOTE_BUNDLE` (2026-12-18, after its first runs on the rig)

**`CMAC_PROMOTE_BUNDLE` is not to be offered to players, nor set in a build that ships, as it is.** The bind
fills a bundle's run with `ID3D12Device::CopyDescriptorsSimple` whose source slots are in the shader-visible view
heap (`cmac-gpu` `descriptor/host.rs` `HostHeap::copy_views`). D3D12 gives an application's descriptors in a
shader-visible heap to be written, not read: the debug layer has a message for a copy out of one
(`D3D12_MESSAGE_ID_COPY_DESCRIPTORS_WRITE_ONLY_DESCRIPTOR`). It ran on the rig's NVIDIA driver (72 million views
copied over two runs, 61.4 and 61.6 fps against 60.8 to 60.9 without it), and a third run with the bundle on and
the card timers on ended in an abort inside the NVIDIA driver after 182 s. That abort's stack, read afterwards,
is not in a descriptor copy: the driver failed directly under `SetPipelineState` of a compute dispatch
(`draw.rs` `bind_variant`), before any promoted bind of that dispatch had run, so the copy is not shown to be its
cause; its cause was still open when this was written (`CMAC_LAST_PIPELINE`, below, was made to name the
pipeline of the next one). A driver is free to fail on such a copy either way.

The form that may be offered is vodka's: a second view heap that is **not** shader-visible, written beside every
slot a list can name (each staged slot where `descriptor/stage.rs` makes its view, each single slot where
`make_held`, `raw_at` and `make_null_for` write it, and the null slot), and `copy_views` reading its sources from
that heap. The runs' cache, their life with the list's dynamic slots and the translator's side need no change.
Until that is written and has had its own runs on a card, the switch is a trial only. What was read and found to
hold as it is: the run's slots are released only where the list's single slots are; a slot a live list named is
not rewritten before the list ends, so no thread writes a slot the copy reads; and with no free run of slots the
draw is dropped and counted, nothing is overwritten.

With `CMAC_PROMOTE_BUNDLE` unset none of this code runs: no translation carries a bundled view (`PROMOTED_BUNDLED`
is set only by `plan_promoted_tables` under `promote_bundle_enabled`, and a translation cached with the switch
set has another key), so no stage has a `PromotedBundle`, `bind_promoted_bundle` is not called, no slot is taken
for a run and `copy_views`, whose only caller that is, copies nothing.

### Checks (2026-12-18, builds 6 and 7; offline, no engine run)

- `cargo test --locked -p cmac-shader -j 3 -- --test-threads 3`: lib 430 passed, 0 failed, 7 ignored; every
  integration test ok (`tests/key_baseline.rs` among them). `cargo test --locked -p cmac-gpu -j 3`: 1378 passed,
  0 failed, 68 ignored. `cargo clippy --locked -p cmac-shader -p cmac-gpu -p cmac --all-targets -- -D warnings`:
  exit 0. `cargo xtask switches --parity`: exit 0; `cargo test --locked -p xtask`: 18 passed.
- The title's whole shader archive translated offline (`cmac.exe translate <archive> --list`, every emitted shader
  dumped): with no new switch set, build 6 and build 7 each give 25,694 files byte-identical to the dump of the
  build before this work (differ 0, missing 0).
- The same with `--validate`: profile C on build 6 (bindings, rows, table views, every bit of `CMAC_SHADER_OPT`,
  `CMAC_LEGACY_MUL=data`) and bindings + rows + table views + `CMAC_PROMOTE_ROOM` + `CMAC_PROMOTE_BUNDLE` on build
  7 each validate the same 25,623 programs as the dump with no switch, with the same validator errors (the
  programs whose vertex plus primitive output is over the limit, as before this work). Room and bundle change
  8,508 of the 25,696 files against bindings + rows + table views alone.
- Fourteen of the heaviest programs, heap handles left in the code (base | bindings+rows+tables | + room |
  + bundle | vodka 0.7.7): pixel 48e74d16 65 | 54 | 43 | 21 | 10; pixel 6318f669 68 | 17 | 13 | 4 | 0; mesh
  9b330a4c 57 | 57 | 46 | 32 | 50; compute 776d835d 94 | 27 | 27 | 16 | 3. What is left is raw buffers and, in
  compute, writable textures.
- New tests: `views_past_the_stages_dwords_share_one_table_only_with_the_switch_on` and
  `a_view_the_estimate_left_no_room_for_is_promoted_from_the_measured_room` (`emit/buffer_tests.rs`, the first on
  the card), `class_cone_tests` (`emit/bitcode/opt.rs`), `a_bundles_views_share_one_table_after_the_tables_of_one_view`
  (`pipeline/host.rs`), `a_bundles_run_is_found_again_only_for_the_same_slots_of_the_same_heap_in_their_order`
  (`draw/promoted.rs`). Not covered by a test: the bind of a bundle on a device (the copy into the list's
  dynamic slots and their life); its first run on the measuring rig is its first execution.

## 2026-12-18: the processor's side of the table views (`CMAC_STANDING_FAST_BYTES`, `CMAC_PROMOTE_KEEP_PAST_CHANGES`)

Ours, found by reading after the rig measured 0.3 ms more preparing a frame with the promoted bindings on. vodka's
own answer to the same cost is its `PromotedStageCache` (`larp-gpu` `draw.rs`, `LARP_PROMOTED_STAGE_CACHE`), which
is not taken yet.

- **Counts** (no switch; inside `CMAC_PROMOTE_TABLE_SRVS` and `CMAC_PROMOTE_BINDINGS` code, nothing bound
  differently): the binds of table views were counted on three counters shared by every recording thread, at
  every view of every bind; they are the state's own now (`draw/promoted.rs` `Kept::tables`, `tell_tables`). The
  constant views' counts were added to the shared ones whenever any host copy had changed between two binds,
  which is nearly every bind; now when the list or frame is another and every 4,096 binds (`TOLD_EVERY`).
- **One look a table** (no switch): `bind_promoted_tables` finds a table's list once for a run of views, not
  once a view (`listed_words`).
- **`CMAC_STANDING_FAST_BYTES`** (off unless `1`; `draw.rs` `standing_fast_bytes`, `reads_a_slot_by_bytes`): the
  standing-list fast path (`CMAC_STANDING_FAST`, vodka 6ccc959) was refused for any stage whose program takes
  some entries as slots alone, at any table with an entry named by its bytes' place; every stage with a promoted
  table view is such a stage. With the switch it is refused only where the stage reads such an entry, which is
  where the full path makes a view.
- **`CMAC_PROMOTE_KEEP_PAST_CHANGES`** (off unless `1`; `draw/promoted.rs` `keep_past_changes`, `Kept::moved`,
  `meets`): a list's kept answers (where a promoted constant view's bytes read) were all dropped whenever any
  host copy changed anywhere (`descriptor::stage::seq`, some 15,000 changes a frame); on the rig 36% of the
  constant-view binds were answered from them. With the switch only the answers whose bytes meet a changed span
  are dropped (`descriptor::stage::changes_in`; all of them past 32 changes between two binds or where the log
  no longer has them). Still dropped as before: after a bind that may write buffers on the card, and when the
  list, its refreshes or the frame are others.
- The line `promoted bindings: constant views bound as root views so far` says three more counts:
  `dropped_after_write`, `dropped_other_list`, `dropped_by_change` (kept answers dropped, by cause).

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_STANDING_FAST_BYTES` | off | A standing list is placed as it is also for a stage that takes entries as slots alone, where it reads none of them by bytes' place. Host only, no key change. |
| `CMAC_PROMOTE_KEEP_PAST_CHANGES` | off | Kept answers of promoted constant views outlive changes of host copies that do not meet their bytes. Host only, no key change. |

Lines for both are in `docs/parity-classes.txt`; `docs/parity-matrix.md` was written again.

### Checks (build 8)

- `cargo clippy --locked -p cmac-shader -p cmac-gpu -p cmac --all-targets -- -D warnings`: exit 0.
  `cargo test --locked -p cmac-gpu -j 3 -- --test-threads 3`: 1380 passed, 0 failed, 68 ignored (new:
  `a_stage_reads_a_slot_by_bytes_only_at_an_entry_it_takes_as_a_slot_and_reads`,
  `a_change_meets_an_answer_only_where_their_bytes_overlap`). `cargo xtask switches --parity`: exit 0.
- Not covered by a test: either switch on a device. Neither changes a translation.

## 2026-12-18: vodka 0.7.7's promoted root shader resource views, fixed offsets only (`CMAC_PROMOTE_ROOT_SRVS`), and a note of the pipeline being set (`CMAC_LAST_PIPELINE`)

From vodka (skuza-oss/vodka, GPL-3.0-or-later) as at v0.7.7: its promoted root shader resource views
(`LARP_PROMOTE_SRVS`, `promoted_srv_reg`, `USER_PROMOTED_SRV_SHIFTS` with the packing of `LARP_PACKED_SHIFTS`,
`promoted_srv_gpu` in `larp-gpu`'s `draw.rs`), after @frizzynero's Whiskey v0.1.1. Narrower than vodka's on
purpose.

### Why

After bindings, rows, table views, room and the bundle, the heap handles left in the heaviest programs were
mostly raw buffers read through a table's list (a read of the list, an index into the view heap, then the load).
A buffer view cannot be a table view here without a view of its own at the bind (its list entry may be bytes
named by their place in the fed heap's view), and views made at the bind were ruled out. A root view needs no
view: it is an address.

### Taken

- **Translator** (`cmac-shader` `emit/lower/promote.rs`: `promote_root_srvs_enabled`, `plan_promoted_srvs`,
  `srv_candidates`, `promoted_srv_reg`, `promoted_srv_shift`, `promoted_raw_smem`; the hook in `emit/lower.rs`
  `smem`, in a marked block; `Promoted::srvs` in `emit/mod.rs`). A table place is a candidate where every use of
  its descriptor is a scalar buffer load (`s_buffer_load_dword[xN]`) at an offset fixed in the code, of a view
  the stage's layout names a shader resource view, loaded at a fixed place of a table outside the waterfall
  loops, with the reads ending within 64 KiB. Each taken one is `t<160 + n>` in the root views' register space,
  a root shader resource view (two DWORDs), and its loads are raw loads through it at the code's offset plus the
  view's shift: two bits of the stage's `USER_PROMOTED_SHIFTS` dword, in units of 4 bytes, read once in the
  entry block. `Promoted::srvs` carries, for the host, the table's root parameter, the entry and the end of the
  code's reads.
- **The planner gives way to table views.** A raw root view takes two DWORDs and a table view one, so raw views
  get only what is left of the stage's share after its promoted constant views and after one DWORD for every
  view that can be read by register (up to that planner's most): 6, 5 and 2 at most for compute, pixel and
  vertex or mesh stages, 16 a stage in any case (the shifts dword). With `CMAC_PROMOTE_ROOM` the room is the
  measured one. Under the root budget guard a stage past its cap is lowered again with less, as before.
- **Host** (`cmac-gpu` `pipeline/host.rs`: `Stage::promoted_srvs`, the root parameter beside the title's own
  root views, and `Plan::of`, which leaves the entry out of the table's list as it does a promoted constant
  view's; `draw/promoted.rs` `bind_promoted_srvs`, `read_promoted_views`, `promoted_srv`; `draw.rs` calls it
  before the user data is filled). At a bind the entry's record gives the view; its bytes are found in the host
  copy the view's slot would be made on (`descriptor::host::buffer_copy`), brought up to date for the list only
  as far as the code reads, and the root view is set at the 16 bytes at or below the first byte, the rest going
  into the shifts dword. No view is made, no slot taken, no descriptor copied.
- **A list keeps where such a view's bytes are** (`Kept::raws`), dropped exactly where the constant views' kept
  answers are; not kept for a buffer object's copy, whose every use is asked.
- **The cache entry** (`shader_cache.rs`): a block `PRS1` after `PRM2`, only where a translation has such views.

### Where it differs from vodka

- Off unless set (vodka: on). Only reads at offsets fixed in the code (vodka also takes reads at computed
  offsets and vector loads): a root view has no end, and with fixed offsets the host knows the last byte read.
- **A view shorter than the code's reads.** The console reads zeros past a view's end. Here: where the host copy
  reaches as far as the reads do, the view is bound all the same and the reads past it read what follows it in
  the copy (as the list's form of bytes named by their place already does for such reads), counted
  (`view_shorter_than_reads`) and warned once; where the copy ends before the reads, the root view is the buffer
  of zeros (64 KiB), counted (`copy_shorter_than_reads`) and warned once. No read leaves a host buffer.
- On the 14 sample programs vodka's own raw root views leave it with more heap handles than it has without them
  (with `LARP_PROMOTE_SRVS=0`: 47 fewer instructions and 21 fewer handles), because its planner puts those
  buffers in tables when root views are off. Here they cannot go in tables, and they never take a table view's
  DWORD, so the comparison does not carry over; the numbers below are this tree's.

### Keys

`CMAC_PROMOTE_ROOT_SRVS` is a later switch (`cmac_shader::LATER_SWITCHES`): hashed, with `emit/lower/promote.rs`,
only while a gate is set. With no gate set the keys are the ones they were (`tests/key_baseline.rs`); with
promotion on and this switch unset the translations are the ones they were (checked on the archive, below).

### What a run shows

Log line (info): `promoted bindings: buffer views bound as raw root views so far` with `bound`, `at_bytes`,
`kept`, `view_shorter_than_reads`, `null`, `other_views`, `missed`, `copy_shorter_than_reads`, at each doubling of
the binds from 65,536. Warnings, each once: `promoted bindings: a raw root view's buffer view is shorter than the
code's reads, which read on in its host copy`; `... a raw root view's host copy ends before the code's reads, it
reads zeros`; `... a raw root view's bytes could not be had, it reads zeros`; `... a table entry read as a raw
root view holds no buffer view, it reads zeros`; `draw: dropped, no buffer of zeros for its stage's raw root view
that reads nothing`. A fault of this switch would look like: a stage reading zeros or shifted fields from one
buffer (wrong lights or materials on one pass), not a missing texture.

### `CMAC_LAST_PIPELINE` (ours, a diagnostic)

A run on the rig ended in an abort inside the NVIDIA driver, in `SetPipelineState` of a compute dispatch
(`draw.rs` `bind_variant`), with nothing in the log to name the pipeline: a fast-fail runs no handler of the
process. With `CMAC_LAST_PIPELINE=<file>` each recording thread notes the pipeline it is about to set in a line
of its own in that file, before the host call, and marks the line when the call is back (`draw.rs` `last_set`).
The file is mapped (64 lines of 256 bytes), so a note is a copy into memory and is the file's even when the
process is ended at once. After such an abort, the line that still reads `SETTING` with the faulting thread's
name is the pipeline. Off unless set; nothing is bound differently.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_PROMOTE_ROOT_SRVS` | off | With `CMAC_PROMOTE_BINDINGS`: buffer views of tables read only at fixed offsets are raw root views at the host address of their bytes. Changes the translations of those stages. Supported without `CMAC_PROMOTE_ROOM` and without `CMAC_PROMOTE_BUNDLE`. |
| `CMAC_LAST_PIPELINE` | off | A file's path: each recording thread notes there the pipeline it is setting. Host only, no key change. |

Lines for both are in `docs/parity-classes.txt`; `docs/parity-matrix.md` was written again.

### Not taken yet: vodka's promoted stage cache (`LARP_PROMOTED_STAGE_CACHE`), for whoever goes on

vodka keeps, for each recording state, what a stage's promoted bindings resolved to (`PromotedStageCache` in
`larp-gpu`'s `draw.rs`: 64 sets of 2 ways keyed by the stage, the pipeline and a snapshot of up to 4 tables; up to
24 root arguments an entry) and sets them again without resolving any, where nothing they rest on moved. It was
read against this tree on 2026-12-18 and not ported, for these reasons, which are also the work:

- Its safety is a set of counters compared at each use (`PromotedStageEpoch`: the list, the list's refresh
  epoch, an indirect-arguments epoch, a staging sequence, staged views moved, staged views published, texture
  writes, buffer objects emptied, a live-table serial, the heap) and a flag from each resolve that its answer is
  steady. This tree has the list's refresh epoch (`host.rs` `refresh_epoch`), staged views moved
  (`descriptor::stage::moved`), a persistent table's writes (`tablefill::writes`), texture writes
  (`HostList::texture_writes`) and buffer objects emptied (`draw.rs` `objects_emptied`); it has no published
  counter, no indirect epoch, no staging sequence and no live serial, and its resolves give no steady flag. Each
  missing one has to be found or shown not to be needed here before an entry may be replayed; a wrong replay is
  a stale address or a view of another texture, with no error.
- What it would save here differs from vodka. Table views here are bound from the stage's lists
  (`bind_promoted_tables` reads the words `table_lists` made), not resolved one by one, and constant views and
  raw root views already keep their answers for the list (`promoted::Kept`). What is left for a stage cache to
  save is the reading of the tables' records and the calls that set the arguments, which `sent` already drops
  where the value is the one set. Its gain should be measured (the time under `draw: bind (pipeline, roots,
  tables)` with `CMAC_PROMOTE_BINDINGS` on) before it is written.
- A switch for it would be host only (no key change): `CMAC_PROMOTED_STAGE_CACHE`, off by default.

Also read and not taken: vodka's `PlaceSlab` and `BundleRecordCache` (the second only matters with the bundle).

## 2026-12-18: kept answers in the fed heap outlive binds that may write (`CMAC_PROMOTE_KEEP_PAST_WRITES`), and a bind's parts timed (`CMAC_PROMOTE_TIMES`)

Ours, on top of the list's kept answers for promoted constant views (after vodka's `cbv_gpu_cache`).

### Why

The rig's counters for runs with promoted bindings (the street and the balcony spots, 168 million binds of
promoted constant views each): about half the binds were answered from what the list kept, and 44 to 50 million
kept answers were dropped after a bind that may write buffers on the card (`dropped_after_write`), against 2
million dropped by changes of host copies before `CMAC_PROMOTE_KEEP_PAST_CHANGES` and a few thousand with it.
Nine in ten of the answers found again were bytes of the fed heap bound where they lie (`in_place`, `below`).

### What

vodka drops every cached constant view at each dispatch and each draw that writes buffers (its indirect epoch),
and does not cache an answer in the fed heap at all: it works the address out at every bind. Here such an answer
is kept, and with this switch it is not dropped by a writing bind (`draw/promoted.rs` `Kept::lying`,
`keep_past_writes`). It is an address that is the same for the run: the fed heap's copy and its card buffer are
made once and never let go, what shaders write of the fed heap stays in that buffer, and the card reads the bytes
there at its draw in the list's order. Looking it up again would only ask the list to hold the copy, which the
list does until it is reset. The answers copied into the list's scratch memory (a copy of title memory made when
the list is submitted) are dropped by a writing bind as before: after a write on the card the bytes may have to
be read on the card instead. vodka revalidates those behind `LARP_CBV_SCRATCH_REUSE`, off by default; not taken.
The answers still go where the list, its refreshes or the frame are others, and by changes of host copies as
before.

Host only: no translation and no key changes. What a run shows: in the line `promoted bindings: constant views
bound as root views so far`, `kept` rises and `in_place` and `below` fall by about what `dropped_after_write`
falls. A fault of this switch would look like a pass reading stale constants (a light or a matrix of an earlier
draw) after a compute pass; none is expected, since the address bound is the one a look-up would give.

### `CMAC_PROMOTE_TIMES` (a diagnostic)

One bind in 256 on each recording thread is timed, whole and by its parts (`draw/promoted.rs` `times`, the
guards in `draw.rs` `bind_variant`): the stage's lists of its tables' views, its views bound as tables of one
view, its promoted constant views, its bundle and raw root views. Line (info), every 16,384 timed binds:
`promoted bindings: nanoseconds a bind, of the last binds timed` with `whole`, `lists`, `table_views`,
`constant_views`, `bundle_and_raw_views`. Made to size a memo of a stage's promoted arguments before writing it.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_PROMOTE_KEEP_PAST_WRITES` | off | Kept answers in the fed heap are not dropped after a bind that may write buffers. Host only. |
| `CMAC_PROMOTE_TIMES` | off | Times one bind in 256 and says the averages. Host only. |

## 2026-12-18: two fixes for stale user-data reads on NVIDIA, from vodka's open pull requests #3894 and #3920

Both are about one fault: on NVIDIA drivers a read of a stage's user data (root constants) at a row the code
names can return a stale value in the stages of a graphics pipeline. The translation's own reads avoid it by
adding a dword the host keeps at 0 to the row (`USER_ZERO`), so the driver cannot know the row when it compiles
the program; LarpCity #2811 found it and it has been in this tree since. Each pull request closes reads that
were left without the zero. Source: skuza-oss/vodka, GPL-3.0-or-later, read from local clones of the pull
requests' heads; nothing of theirs was built or run.

### #3894 (subbon, after shiroaki193's #3213; head 5493e68): promoted constant views read at a named row

With `CMAC_PROMOTE_BINDINGS` a constant view that moved to a root parameter is read by `cbufferLoadLegacy` at a
row the code names, the same shape as the fault. vodka adds the host's zero to that row in the stages that want
it. Here (`emit/lower/promote.rs` `promoted_zero`, `promoted_past`; the field `promoted_zero_bytes` in
`lower.rs`): where `CMAC_PROMOTE_CBV_ROWS` is on, every promoted read already adds a value the host sets (the
row nibble of `USER_PROMOTED_ROWS`), so nothing changes, and profiles A and C translate to the same bytes as
before (checked offline against build 9's dumps). Where the rows switch is off, a promoted read in a vertex,
pixel or mesh stage on an NVIDIA host now adds the zero (rows for `cbufferLoadLegacy`, the zero times 16 for
byte offsets); compute stages and other hosts read as before. No new switch: it is part of
`CMAC_PROMOTE_BINDINGS`, and `promote.rs` is hashed into the keys only while a promotion switch is on, so a run
without promotion keeps its keys and every promoted profile gets new ones with this build. Test:
`a_promoted_constant_view_reads_at_a_row_with_the_hosts_zero_where_the_stage_wants_it` (`emit/buffer_tests.rs`).
Not seen on a device: the fault itself was never reproduced here; the port follows upstream's reading.

### #3920 (Franco Soto Alva; head 48c7a1b): the quad mask stage and one hand-written replacement (`CMAC_STALE_ROW_FIXES`)

Two more reads at a named row in graphics stages:

- The pixel stage made for a pipeline that has none (depth or stencil only) with a quad mask
  (`emit/mod.rs` `quad_mask_ps`) reads its mask at row 0. With the switch, on an NVIDIA host, it reads the zero
  at row 0 (user-data dword 1, `USER_ZERO`) and the mask at row 0 plus that (`quad_mask_ps_zeroed`).
- The hand-written replacement of pixel program c3f65a5eb6b8cbb3 (`shaders/replace/c3f65a5eb6b8cbb3.pixel.hlsl`)
  reads the addresses of its two tables at row 2 (`ud[2]`). With the switch the replacement was retired
  (`cmac-gpu` `shader_replace.rs`, `LITERAL_ROW`) and the title's own program ran as translated, which adds the
  zero. Since 2026-12-22 the replacement stays instead, and an NVIDIA host runs its second build, which reads the
  row at 2 plus the host's zero (`user-zero/`, `KEPT_ON_NVIDIA`, `apps/cmac/build.rs` `USER_ZERO`): its
  translation has never run by default here, and vodka's releases still run the replacement.

Upstream applies both always. Here they waited behind `CMAC_STALE_ROW_FIXES` (off unless `1`, `on`, `true`,
`yes`) until 2026-12-22; since then the switch is on unless `0`, `off`, `false` or `no` (the note under the
table). They waited because each puts another program into pipelines: the first changes the code and the root signature of
depth-only pipelines with a quad mask, the second swaps a replacement that was written to be cheaper than the
translation for the translation (the replacement's header says the translation carries a loop guard and reads
three table words again in each copy; its cost on the card is not measured here). Keys: no shader cache key
changes (the quad mask stage is no cache entry, and a retired replacement leaves the program's translation,
whose entry is its own); the replacement folder's identity, which the warm pipeline manifest carries, changes
only with the switch on, and a pipeline's saved blob is named by its code, so entries of the two settings never
mix. Pictures: none expected to change where the driver answered right; where it answered stale, the quad mask
would have killed the wrong pixels of a depth-only draw, and the replaced program would have sorted items into
the cells of the wrong tables. Neither was seen here. Tests:
`the_quad_mask_stage_reads_its_mask_at_a_row_with_the_hosts_zero_only_where_asked_and_wanted` (`emit/mod.rs`),
`the_stale_row_fixes_are_on_unless_switched_off` (`emit/mod.rs`), and in `shader_replace.rs` the two tests named
under the table (they replace `the_literal_row_replacement_is_retired_only_when_asked_and_only_that_pixel_program`).

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_STALE_ROW_FIXES` | on (since 2026-12-22) | NVIDIA host: the quad mask stage adds the host's zero to its row; the graphics replacements that read a named row are retired for their translations. |

2026-12-22: on by default, and wider. The owner's objects, later clothes, turned black, blue or took another object's
textures, more the longer the game ran (RTX 5070 Ti, driver 616.92). 2.1.0 had brought back eight hand-written graphics
programs that read `ud[2]` and `ud[3]` at the named row (43e24028, 43fc2af1, 64ea0f34, 6539386a, 456f02b5, 2d0cace6
pixel; f841ad74, 5bd95fde mesh), the first of them the main G-buffer program of buildings, props, roads and vehicles.
vodka retires the same ones for black objects that get worse over a session (its #109, f12cd37). `shader_replace.rs`
`RETIRED` names 17 that are off on any host; on an NVIDIA host every other graphics replacement is off too but two
(`KEPT_ON_NVIDIA`): 7c649c422f6208e4, the final full-screen pass, which draws no objects and carries the guard against
the purple outlines, and c3f65a5eb6b8cbb3, which sorts items into the depth slices of a grid. Both read `ud[2]` too, so
an NVIDIA host runs each in a second build that reads the row at 2 plus the host's zero (`user-zero/`, compiled with
`CMAC_USER_ZERO`), refused where the translation's zero is not at user-data dword 10. The direct tile vertex program,
loaded past the retirement, is left out on NVIDIA as well. And in vodka 0.7.7's translator the title's own root constant
buffer gets the zero as a promoted one does (`larp-shader` `lower.rs` `cbv_row_unknown`; this tree's, not vodka's). Tests:
`the_graphics_replacements_are_retired_by_name_and_on_nvidia_all_but_the_kept_one`,
`no_graphics_replacement_of_the_source_folder_but_the_kept_one_runs_on_an_nvidia_host`. The cost of the translations on
the card is not measured. Keys: unlike the opt-in of 2026-12-18, this build moves every shader cache key where a
promotion switch is on (the launcher's profiles), because `emit/mod.rs` is then hashed with its added lines and they
changed: all 25,753 programs are translated again at the first start (129 to 459 s in the owner's earlier full passes),
and the pipelines of the retired programs and of the zeroed quad mask stage are made again.

With it, leftover bytes a draw could read: a constant view's scratch memory and card copy are zeroed to the next 256
bytes (after vodka c29e142); a raw root view shorter than the code's reads is copied with zeros after it instead of
reading on into what follows (`draw/promoted.rs` `short_srv`, after vodka's `promoted_srv_gpu_with`; its count
`not_zero_past_view` is in the log at each doubling and at F4); a root constant view whose bytes cannot be had reads
zeros and no longer the constants of the draw before it.

## 2026-12-18: a persistent table's records read into a snapshot, its rewrite lock let go before the work (`CMAC_STAND_SNAPSHOT`)

From vodka v0.7.7 (skuza-oss/vodka, GPL-3.0-or-later), `crates/larp-gpu/src/draw.rs`: `fn stand` (it takes the
table's read guard together with the write count, captures the records, then drops the guard: "No driver calls,
staging, residency waits or scratch uploads under the rewrite lock") and `TableSnapshot::capture`. The lock itself
is larpcity/larp #3863 (happyrain01, Jonas G. Morsch), in this tree since 2026-12-10. Read from source and ported
by hand; found by the host agent's reading of both trees after hitches of 45 to 107 ms when driving, where the
submitting thread waited for translation.

What was wrong: `State::stage_lists` took the lock of a persistent table (`crate::list::table_reading`) before
its standing check and held it to the end of that table's turn, so across `State::stand`, which makes host views,
waits for residency and uploads the list's words for a table seen for the first time, and across the views made
after it (twins, views by bytes' place). A title thread rewriting a global table takes that table's lock for each
translating thread in turn and keeps those it has, so one slow bind kept the rewriting thread waiting and, behind
it, every other draw of that table.

With the switch (`draw.rs` `stand_snapshot`, `StandSnap`):

- `stage_lists` takes the lock where it did. A standing list placed as it is (`CMAC_STANDING_FAST`) has its check
  under it and lets it go at once, as before.
- Otherwise the hold goes to `stand`, which under it reads the write count, the layout (`tablefill::entries`) and
  the records the bind may read, each whole and once (`descriptor::read_record`): every entry's where the list is
  built or taken again (a staged slot may have moved); for a standing list those of the entries the stage reads,
  and only if something is owed, a count moved or the list has entries named by their bytes' place; and the
  records at the stage's half places. Then the hold ends.
- All below reads the snapshot: `list_entry`, `bytes_word`, `read_entry`, `view_entry`, `half_twins` take the
  record's place as before, which is now the snapshot's copy (a handle with bit 63 set, `SNAPPED`), and find its
  record and view through `descriptor::staged_record_in` and `view_in`, which parse the same words the handle's
  readers parse.

Exactness: the words a list gets are those of the same records; only where the lock ends differs. Without the
switch a record was read again at each use (up to three times), all under the lock; with it once. vodka's sparse
capture is narrower than ours for a standing list (it also leaves out entries whose work cannot be owed); ours
takes every entry the stage reads, a few dozen at most.

A rewrite that lands after the snapshot: the bind finishes with the list of the table as it was, which is what
it would have made had it run a moment earlier, and keeps the write count read under the same hold as the
records (`Built::writes`, as before and as vodka pairs them). The rewrite bumps the count while it holds every
translating thread's lock of the table, so the next bind of that table waits for the rewrite's end, finds
another count and builds the list anew. A view the snapshot names that has ended since is found ended by its
generation (`descriptor::view_at`, `stage::take`) and reads the null slot, as at any bind; the title releases
nothing a list not yet submitted reads, and a submission waits for its translation. Nothing was found that a
late write can do here and not in vodka. Two differences remain, both on the careful side: the standing-fast
check still takes the lock (vodka reads the count unlocked there), and the counts a list stands under are read
before any record (vodka samples its scope after the snapshot). Diagnostics builds read one record at its handle
after the hold for a compare (`constcheck::read_past`); release builds do not.

Host only: no translation, no shader cache key, no pipeline key. Tests:
`a_binds_snapshot_holds_the_records_it_took_and_no_others` (`draw.rs`),
`a_record_read_before_names_what_the_record_at_its_handle_names` (`descriptor.rs`). Not run on a device here.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_STAND_SNAPSHOT` | off | A persistent table's bind reads its records under the rewrite lock into a snapshot and works from it with the lock let go. Host only. |

## 2026-12-18: a slow draw or dispatch said with its time by part (`CMAC_DISPATCH_TIMES`)

Ours, no upstream code. The rig's hitch reports named single translated calls of 10 to 280 ms on
one recording thread, nearly always a compute dispatch, and the table rewrite lock was not it
(0 to 1.6 ms a hitched frame). Nothing said what in such a call took the time.

With `CMAC_DISPATCH_TIMES=1` (over 5 ms; another number: over that many milliseconds) every
draw, mesh dispatch, dispatch and indirect execution's preparation is timed on its recording
thread, and one that took longer logs one line, "slow call: a draw or dispatch took long on its
recording thread, milliseconds by part", with the pipeline's name (its shaders' hashes), the
frame, and the time of each part:

| part | what it is |
| --- | --- |
| `before` | from the call's start to its bind |
| `heaps` | the list's state set again, the descriptor heaps, the root signature |
| `pipeline_set` | `SetPipelineState` and the list's hold of the pipeline |
| `lists` | the stages' lists of their tables' views, sampler tables |
| `memory` | title memory by address made ready (`State::memory_ready`, `memory::ready`) |
| `promoted` | the promoted bindings |
| `roots` | user data and the other root arguments |
| `heap_views` | the pass over the view heap's buffer views and their shifts |
| `root_uavs` | the root views a stage writes through |
| `inputs` | a draw's vertex and index buffers and its targets |
| `call` | after the bind up to and with the host call |
| `after` | after the host call (the light stand-in, the scrub) |

Host only: nothing is bound differently and no key changes. With the switch set a call reads
the clock some twenty times, a few milliseconds a frame over the recording threads at 20,000
calls, so it is for a run that looks for the cause, not for a timed one. At most 4,000 lines a
run. The host call of an indirect execution is its caller's and is not in the time. Test:
`a_timed_calls_parts_are_the_times_between_its_marks_and_add_up_to_it` (`draw.rs`).

## 2026-12-18: mesh programs of 64, 96 or 128 threads folded to 32 that loop (`CMAC_MESH_FOLD`)

After DropItLikeItsHot v1.5-playtest-rc3 (`LARP_MESH_FOLD`, its
`crates/larp-shader/src/emit/bitcode/opt/mesh_fold.rs`, GPL-3.0-or-later), which ported it from
larp-more-better v0.4.1 (github.com/larp-more-better/larp-more-better, GPL-3.0-or-later; its
`W14-MESH-WORKGROUP-FOLD` and `LARP_E3_MESH_FOLD_DYN`, of the LarpCeption authors' "Epoch-3"
line). Read from DropItLikeItsHot's source at that tag and written by hand onto this tree's
`bitcode::opt` helpers; nothing was built from either project.

What it does. On a host whose widest wave is 32 lanes, a triangle mesh program declared with
64, 96 or 128 threads in one row, whose lanes never interact, is declared with 32 threads and
loops 2 to 4 times over what was its body: lane `n` of pass `k` does what thread `n + 32k`
did. Where every output write's index is the thread's own, only as many passes run as the
meshlet's counts need (`(min(max(vertices, primitives), threads) + 31) >> 5`), none for a
culled meshlet. The card then schedules a quarter of the threads for a meshlet of up to 32
vertices and primitives.

What is taken as upstream has it: the checks (`Module::fold_scan`), the loop
(`Module::fold_loop`), the trip count. What is ours: the counts. Upstream's counts come from
vodka's `LARP_MESH_EXACT`, each lane handing its own values to the count call, and its fold
refuses counts that depend on the thread's index. This tree's count plan (upstream LarpCity
#5460, `lower.rs` `emit_mesh_alloc`) either proves the counts the same in every thread or
sends thread 0's through two dwords of group memory behind a barrier. The second form is what
the title's instanced meshlets have: of the ten mesh programs its frames spend most card time
on, eight (89a62261, df4b2c77, adc5c689, ff2afa5e, 903776ba, f4fa58d1, fe660f2d, 9b330a4c)
use it, and upstream's fold would refuse all eight twice over (group memory; counts tainted
by the thread index). So this fold makes the counts once before the loop, by a copy of the
code before the count call in which the thread's index is the constant 0
(`Module::fold_at_thread0`): what thread 0 computed, in every lane alike, with no group
memory and no barrier, and the declaration of the group memory leaves the module. Upstream's
`v2` form and its move of shared reads before the loop (`mesh_fold/hoist.rs`) are not taken.

What "exact by its own checks" rests on. Checked for every program, else it is left as it was
(the module is put back whole): 64, 96 or 128 threads in one row, triangles; no group memory
but the count plan's two dwords, named by nothing but that plan's two stores, one barrier and
two loads in the one shape the lowering makes; no other store, atomic or barrier; no discard
and no write but the mesh outputs'; no quad operation, and no wave operation but
`waveReadLaneFirst`; no `threadId`, and of `threadIdInGroup` only x; exactly one count call;
no return and no output write before the counts are made; the counts not made in a loop; and
afterwards that every value is defined where it is read and every phi names its
predecessors (`Module::fold_formed`). Not checked, assumed, as upstream assumes it: that the
host puts threads `32k .. 32k + 31` of a group in one wave in that order, so that a first-lane
read in pass `k` reads what it read in the group's wave `k` and thread 0 is the first lane of
its wave; and that a group of 32 threads is one wave of 32. And one reading of the programs
themselves: a lane whose index is at or past both counts writes nothing that is kept, so a
pass of such lanes can be left out. Nothing here has run on a card: the first picture check
is the rig's.

Keys. A later switch and a later source (`LATER_SWITCHES`, `LATER_GATES`, `later_sources`):
off, no key and no byte of any translation changes; on, every translation's key changes.
`CMAC_MESH_FOLD=say` is on as `1` is (with a key of its own) and writes a line a mesh program
to the error stream, for an offline translation. In a run, `shader_cache.rs` logs "mesh fold:
mesh programs of 64, 96 or 128 threads translated in this run so far" with the folded, the
ones by counts, the ones with thread 0's counts, and each refusal's reason and count.

Tests: three on made-up modules in `mesh_fold.rs` (uniform counts; thread 0's counts, with no
group memory or barrier left and the count the copy with index 0; refusals that leave the
module as it was), and the title-shaped mesh program of `buffer_tests.rs`
`m1_mesh_alloc_oob_phase_b_and_lds_broadcast` folded in both forms and passed through the DXIL
validator, with the same bytes as before once the switch is off again.

| switch | default | what it does |
| --- | --- | --- |
| `CMAC_MESH_FOLD` | off | set and not `0`/`off`/`false`/`no`, on a host of 32-lane waves: mesh programs the checks pass are folded; `say`: on, and a line a program to the error stream |

## 2026-12-18: a compute program's light role found where its pipeline is made (`CMAC_LIGHT_ROLE_AT_MAKE`)

Ours. Measured on the rig by the host side: after each compute pipeline's first dispatch,
`light::scrub_after` (the green speck scrub, which the launcher turns on) asked for the
program's role once (`HostPipeline::light_role`), which reads names in the program's container;
the container had been let go, so it was read back from the file of created shaders on the
translating thread, 14 to 50 ms a time. With `CMAC_LIGHT_ROLE_AT_MAKE=1`,
`pipeline/host.rs` `build_as` takes the role from the container before anything there
translates the stage, if the shader still holds it, and the pipeline is made with its answer.
The same answer: `light::seen` reads nothing but the container's bytes. A shader that holds
no container at that point (it is let go once the shader is on disk and translated: a second
build of the same pipeline, or a preparation that translated ahead) is left to the first
dispatch as before, where the host side's container index (`CMAC_CONTAINER_INDEX`) answers.
The waits came in groups on the rig (33.0, 33.5, 32.6, 33.0 ms): several lists wait on the
one pipeline's `OnceLock` while one of them scans. The switch logs how many
compute pipelines had their role at the make and how many were left. Host only, no key.
Test: `a_compute_programs_light_role_at_make_is_what_its_container_says_and_nothing_without_one`.

## 2026-12-18: the heap pass against vodka 0.7.7's, read side by side (nothing ported)

Read at tag v0.7.7 (`crates/larp-gpu/src/draw.rs` `heap_buffers`, `run_heap_pass`,
`HeapPassGate`; `descriptor/host.rs`; `host.rs`), GPL-3.0-or-later. The pass has the same
shape in both: once a frame, on the translating thread of the first list that binds a program
picking buffers from the view heap by index; no cap and no spreading of the slots looked at;
the same fall-back to every slot at a heap's first pass and when a change log lost entries;
logs of 262,144 entries in both; host copies made on the calling thread in both. Differences:

1. vodka's pass never names its own slots for the next pass (`descriptor/host.rs`
   `queue_buffer_change` skips `By::HeapPass`; credited there to iceboerg00/larp-amd
   9fc9808c). Here the same fix is `CMAC_HEAP_PASS_OWN_SLOTS` (from larpcity/larp #2839),
   off by default. Measured on the rig with it off: a pass over every slot at world entry
   (232 ms, 86,807 views) and the next frame's pass over 82,650 of them again (40 ms).
   With it on, two pairs of runs: the pass after the whole walk 8.5 and 8.3 ms over 300 to
   400 views, against 39.7 and 39.6 ms; the whole walk itself stays 232 to 299 ms.
   vodka's change set is also a lock-free bit set; ours a mutex over a hash set.
2. The gate. vodka: `HeapPassGate::turn` with `LARP_HEAP_PASS_DEFER_WAIT` (on by default)
   takes the pass's lock with `try_lock`; a list that finds a pass running does not wait, it
   notes the pass owed and settles in `settle_before_close` (waits for it, or runs it, before
   the list closes). Ours (`HeapPass::begin`): a list of the same frame returns at once and
   never settles (what it reads of such buffers may be a pass old, a shortcut the file
   names); a list of the next frame claims its frame and then waits on the lock while the
   earlier pass runs. Design for a port, not written: keep the claim; replace the wait by
   `try_lock`; on failure leave the claim undone (so a later list of that frame can run the
   pass) or note it owed in the state, and settle where the list is closed. The settle needs
   a call at list close, in files outside this work's set, and it removes a wait only when a
   pass crosses a frame's end, which is the world-entry pass and not a cost in play.
3. The refresh step. vodka queues every span's refresh under one hold of the list's deferred
   lock (`HostList::defer_refresh_batch`, `DeferredRefreshBatch`), with a filter for copies
   held lately; ours asks span by span. Ours skips an unwatched copy already refreshed this
   frame (`Shadow::whole_due`), which vodka's does not have.
4. vodka's copy lookup can fail and be tried again (`UploadUnavailable`: a first upload
   refused is not kept as a null view); ours cannot.

## 2026-12-18: the hitches measured this morning, their causes and what answers each

Measured on the rig by the lead and the host side (`CMAC_THIN_HITCH_MS`, `CMAC_DISPATCH_TIMES`),
on spins of the camera in the world; nothing here was measured by this work's own runs.

| what was seen | cause, as measured | what answers it | measured with the answer |
| --- | --- | --- | --- |
| a hitch in play at a compute pipeline's first dispatch, 14 to 50 ms on a translating thread, in groups of near-equal waits (33.0, 33.5, 32.6, 33.0 ms) | `light::scrub_after` asks the pipeline's light role once; that reads names in the program's container; the container had been let go, so `created::load_shader_bytes` read the 197 MB file of created shaders from its start, hashing every container on the way; several lists waited on the one pipeline's `OnceLock` | `CMAC_CONTAINER_INDEX=1` (host side: one seek through the file's index); `CMAC_LIGHT_ROLE_AT_MAKE=1` (this work: the role taken where the pipeline is made, while the container is held, so that nothing is read at the dispatch) | read-backs 0.3 to 1.3 ms each with the index; the role at the make not yet measured |
| the frame of world entry, 232 to 299 ms | the heap pass (`State::heap_buffers`) looks at every slot of the heap once: 86,807 views | none yet: the walk is needed once; see the heap pass section above for the gate's design | unchanged |
| the frame after it, 39.7 and 39.6 ms | the pass names the slots its own walk rewrote, so the next pass looks at 82,650 views again | `CMAC_HEAP_PASS_OWN_SLOTS=1` (from larpcity/larp #2839; vodka has it always) | 8.5 and 8.3 ms over 300 to 400 views, two pairs of runs |
| "heaps, root signature, pipeline" 6 to 36 ms at some first uses (5 to 51 ms in another run) | most likely the driver's work at a pipeline's first `SetPipelineState`; not proven | `CMAC_PSO_PREBIND=1`, a trial (host side, from vodka v0.7.7's `LARP_PSO_PREBIND`) | not yet measured |

With `CMAC_CONTAINER_INDEX=1` and `CMAC_HEAP_PASS_OWN_SLOTS=1` together, on the build whose
shaders were unchanged: 7 hitch reports a spin, all at world entry and none in the spin, against
14 to 19; longest frame 40.2 ms against 56 to 75.

What it was not: the persistent tables' rewrite lock, the first suspect, did not show in the
timings.

## 2026-12-18: where the card's time stands against vodka 0.7.7, and the next steps (not written)

Measured on the rig by the lead, the balcony view with the camera held. Timed runs, the
graphics queue a frame: 18.10 ms with the first profile (promoted
bindings, constant rows, table views), 16.81 ms with the shader passes and the data
multiply on top (profile C), 16.63 ms with the room and the bundle as well; vodka 15.19 ms.
About 0.8 ms of ours is the timer keeping empty lists, so the gap on the card was about 0.6 ms.
At the smaller render scale both engines scale alike: 66.4 fps and 14.9 ms against 66.5 fps
and 14.6 ms, the card 97 to 99% busy in both, so the frame is the card's and the gap there is
about 0.3 ms. Build 11 with the full set held 61.0 fps at a 16.4 ms median against vodka's 62.1
to 62.5.

There is no single large item left on the card. Offline, the instructions of the programs the
timed runs named, ours with profile C against vodka's (no switch of ours in brackets):

| program | vodka | ours, C | ours, no switch |
| --- | --- | --- | --- |
| pixel 6539386a | 1,172 | 1,278 (109%) | 1,609 |
| pixel 6318f669 | 1,533 | 1,739 (113%) | 2,673 |
| pixel 48e74d16 | 4,407 | 5,109 (116%) | 6,688 |
| pixel 94d28115 | 7,300 | 7,543 (103%) | 8,775 |
| pixel 59b1ba49 | 1,434 | 1,503 (105%) | 7,061 |
| pixel 398971d1 | 10,378 | 10,088 (97%) | 12,116 |
| mesh 9b330a4c | 4,729 | 5,015 (106%) | 6,216 |

Next steps, each behind its own later switch (each changes every key when on), with what is
over vodka's count now and an estimate of the queue time, which is inference from these counts
and not a measurement:

1. Compare and select chains: select 425 against 264, fcmp 254
   against 146 and icmp 146 against 91 on 48e74d16; select 648 against 384 and icmp 366 against
   135 on 94d28115; select 485 against 308 on 398971d1. About 5% of those programs. 0.1 to
   0.2 ms.
2. Buffer loads: `rawBufferLoad` 24 against 7 on 6318f669, 19
   against 11 on 59b1ba49. 0.05 to 0.15 ms.
3. Views still taken from the heap by index: `createHandleFromHeap` 17 against 6 on 6539386a
   (the largest single gap of the first timed run, 0.509 against 0.370 ms), 17 against 0 on
   6318f669. 0.05 to 0.1 ms.

Corrected later that day. (a) The two names first written beside steps 1 and 2,
`LARP_GUARD_SELECTS` and `LARP_SMEM_VEC`, are DropItLikeItsHot's (`LARP_LMB_GUARD_SELECTS`,
`LARP_SMEM_VEC`), not vodka's: vodka 0.7.7 has neither, and what it has for the same ends is
its pass bits (all ported here with vodka's numbers) and the switches listed in the section on
the replacements below. (b) The three estimates were taken from the heaviest programs alone.
The timed pair of that morning shows the difference spread over every program's draws (12% by
pixel program), so they are low by about the ratio of all draws to those few.

The mesh fold (`CMAC_MESH_FOLD`) removes no instructions: 9b330a4c goes from 5,015 to 5,104.
It runs one wave that loops where four ran, three of them mostly behind guards for a small
meshlet, and drops the barrier and the group memory of 1,311 programs. Expected 0 to 0.2 ms of
queue; not measured when this was written. Offline, the whole archive with profile C: 8,996
mesh translations of 128 threads, 8,908 folded (all with passes by the counts, 1,311 of them
with thread 0's counts), 88 left (83 for a quad or cross-lane wave operation, 5 for group
memory in a shape the checks do not know); the validator's answer is the same as without the
fold, program for program (8,694 of 8,765 mesh programs pass; the 71 that do not are refused
for their output size either way).

## 2026-12-18: the replacements against vodka 0.7.7's, and the promoted forms that were not on the rig

Read only: vodka's replacement folder as built from its source at 0.7.7 against this tree's,
both counted with `dxc -dumpbin`.

- Of 92 compute replacements both carry, none is byte-identical (vodka's are compiled against
  its own heap layout constants, ours against `view_heap_layout.hlsli` for both heap sizes), six
  have the same code text and ten the same instruction count. vodka's is smaller in 37 and ours
  in 45; ours by up to a fifth on the three largest (1250dc06 31,159 against 38,980, ffd9788b
  34,324 against 42,111, fb515ca9 29,490 against 36,702). None can be taken as compiled.
- The three with a promoted form here (2dc364df, 34fb51b8, 940c2635) compile to vodka's programs
  instruction for instruction: 1,717, 1,450 and 1,999 instructions on both sides (one `and` and
  one `shl` apart in two of them). The unpromoted forms are 1,984, 1,684 and 2,281.
- f0c91b4d2578f5bf has a promoted form in vodka (2,327 instructions, every binding direct) and
  had none here (2,603, with 35 views taken from the heap by index and 78 raw loads against
  29). It was left out with the root views and the samplers, see "Left out for now" above. It
  is 0.098 ms a frame here and below vodka's heaviest forty there. Ported the same day:
  `shaders/promoted/f0c91b4d2578f5bf.compute.hlsl` and `.promoted`, vodka 0.7.7's source
  (Antigravity's replacement of 5ffa8f6 with vodka 0.7.2's direct bindings) and its four
  sidecars, with its three root raw buffers as views of tables (t20 to t22, their shifts after
  the four raw table views' in dword 7, from bit 0 up). Compiled alone with the build's dxc
  flags it is 2,327 instructions, vodka's count (one `shl` and one `and` apart).
- Only in vodka: 0aa7934094794dbf (a replacement for a stale read under VKD3D on RADV, from
  iws322112 by way of lucasreis1; no use on this host) and 6f225b641c5b0708 (the tiled
  local-lights form of the volumetric march, added 2026-12-16; not among either engine's
  heaviest forty at the balcony). vodka's `.interface` for e4a9f58e3acfcf7b lets it run that
  replacement without translating the program; this tree translates it. Six pixel sources vodka
  still carries and this tree does not (2d0cace6, 43e24028, 43fc2af1, 456f02b5, 64ea0f34,
  6539386a) are in its `retired_shaders.rs` and are not built.

A delivery error of this work, found by this reading: from build 7 on, the folder delivered
beside the program as `promoted\` was a copy of `shaders/promoted` (the `.hlsl` sources) and
not of `target/shader-replace/promoted` (the compiled `.dxil`). `load_promoted` returns
nothing for a missing file, so `CMAC_PROMOTE_REPLACED` changed nothing in any rig run of builds
7 to 11, and nothing said so: the line "the promoted forms in promoted/ are used" is written
when the switch is on, not when a form is loaded. A timed pair of that morning shows it
(34fb51b8 0.240 against vodka's 0.146 ms, 2dc364df 0.257 against 0.171, 940c2635 0.183 against
0.119: this tree's figures without the switch). So the loader now says once, at INFO, how many
promoted forms it loaded of those `promoted/` declares and names each declaration without its
`.dxil` (`say_promoted`, `promoted_in`), and warns when not every declared form was loaded.

The same pair of runs, by the pixel program of the draws (the 25 programs in both engines'
heaviest thirty): 2.971 ms here against 2.641 in vodka, 21 of the 25 slower here, with fewer
draws a frame (5,730 against 6,143). The forty heaviest kinds are level only because the two
engines' heaviest pipelines are not the same ones; the difference of the queues (16.86 against
15.33 ms) is spread over every program's draws. And 189 host lists a frame against 102: the 96
of ours with no draw are title lists with barriers or state alone (not `list.prelude()` lists,
as first written here: that one is made only for card fills), where vodka since a7bcea2
records such work on the tail of the title list before (`flush_prelude`); list starts cost
0.439 against 0.247 ms a frame, and with the timings on the lists' read-backs 1.555 against
0.826 ms. The layer's own reading of the time between lists (the pipeline agent's) has this
tree ahead of vodka there once the timing's own cost is taken out (0.62 against 0.96 ms a
frame), so what is left of the difference is the programs. For reading such pairs,
`CMAC_CARD_TIMES` has a
second line after the costs: the time by class over all kinds (draws with a mesh stage, draws
without one, compute, layer, list start, other, between lists), each with its kinds, stretches
a frame and microseconds a stretch (`cardzones.rs`, `class_of`, `classes_said`).

## 2026-12-18: what the driver was given when it stopped the process (`CMAC_LAST_PIPELINE`, more words)

Twice that morning the display driver ended the process on purpose (0xC0000409, the same
offset in its user-mode library) inside `SetPipelineState` for a compute pipeline, once from a
dispatch and once from an indirect execution, both with promoted profiles on. Read: the title
pipeline is retained by the recording and the list keeps the pipeline state after the set;
every foreign compute pass that was traced (the indirect clamp and check, the light passes,
ray tracing, the depth plane) resets the layer's record of what the list has; the promoted
path sets no root signature, heap or pipeline of its own; the pipeline workers were idle and
memory was not short. No fault of this layer was found; that is a reading, not a proof. The
leading suspect, an inference: the driver finishes a compute pipeline at its first use, with a
promoted root signature.

So the line `CMAC_LAST_PIPELINE` writes before each set now also carries `first=` (whether
this pipeline state was ever set before in the process), `root_set=` (whether the root
signature was set just before it), `pso=`, `root=` and `before=` (the pipeline state the list
had). `CMAC_PSO_PREBIND` (the pipeline agent's) binds a new pipeline once on a list of its own
before the title's lists use it, which is the trial that would move such a stop off the frame.

## 2026-12-18: what separates this translator's programs from vodka 0.7.7's (measured offline, nothing ported)

Fourteen programs (six pixel, one mesh, seven compute) translated by both, this tree with
`CMAC_PROMOTE_BINDINGS`, `CMAC_PROMOTE_CBV_ROWS`, `CMAC_PROMOTE_TABLE_SRVS`,
`CMAC_SHADER_OPT=0xffffffff` and `CMAC_LEGACY_MUL=data`, vodka with its defaults, both for an
NVIDIA host with waves of 32, counted with `dxc -dumpbin`:

| | here | vodka 0.7.7 |
| --- | --- | --- |
| instructions | 102,610 | 96,486 |
| `select` | 16,185 | 14,431 |
| `br` | 2,454 | 3,346 |
| views taken from the heap by index | 528 | 243 |
| views bound directly | 278 | 601 |

The front end gives the same for both (43,294 IR instructions, 35,234 vector instructions,
1,841 guarded). vodka's pass bits 1 to 16384 are all in this tree under vodka's numbers.
What each of vodka's switches is worth, turned off alone, in instructions over the fourteen:
`LARP_UNIFIED_ABI_PLANNER` 1,383, `LARP_BUNDLE_TABLE_SRVS` 838, `LARP_PACKED_SHIFTS` 343,
`LARP_WAVE_UNIFORM_OPT` 158, `LARP_ABI_WIDE_LOADS` 119, `LARP_PROMOTE_TABLE_UAVS` 90,
`LARP_GFX_REG_OPT` 23; they overlap, and together they are about 2,500 and nearly all of the
285 views this tree still takes from the heap. `LARP_PROMOTE_SAMPLERS`, `LARP_JOINED_TABLES`,
`LARP_EXEC_EDGES`, `LARP_JOIN_EDGES`, `LARP_MATERIAL_READS` and fourteen others change nothing
on these programs. The rest of the difference, about 3,500, is in no switch: vodka's lowering
writes raw loads typed as float where this tree loads integers and casts, bounds an offset
another way, guards fewer multiplies, and branches where this tree selects (in 6539386a 111
instruction shapes differ in count). This tree's own extras over the same profile:
`CMAC_PROMOTE_ROOM` 299 fewer, `CMAC_PROMOTE_BUNDLE` 228, `CMAC_PROMOTE_ROOT_SRVS` 91,
`CMAC_CLASS_CONE_MUL` none. 398971d1, 17% slower on the card with 3% fewer instructions, has
the same bindings in both and vodka's control flow (584 branches against 449, 308 selects
against 485, 390 raw loads against 228, most behind those branches).

## 2026-12-18: vodka 0.7.7's translator as a second translator (`CMAC_SHADER_TRANSLATOR=vodka077`)

Off unless set, and for NVIDIA cards alone. With it unset every translation is this tree's own
under the keys it had (the edits in `shader_cache.rs` lie inside the key's added marks). The
owner's decision of the day: rather than port vodka's lowering piece by piece into this tree's
translator (the section before this one lists what separates the two), take vodka's translator
whole behind one switch, measure it, and port back only what is missed.

What was taken: `crates/larp-shader` of vodka v0.7.7 (skuza-oss/vodka, GPL-3.0-or-later, commit
6a4f304a73eb96a7ba3504a956ec93f4d6527614), every file as it is upstream, into
`nvidia/cmac/crates/larp-shader`; its authors and the contributors its own comments name keep
their credit there. No file of it is edited, so a later release can be dropped in the same way.
Two things make that possible: the workspace gives this tree's tracing crate the name the
sources use (`larp-tracy = { package = "cmac-tracy" }`; the macros are the same text), and all
adaptation is on this side. Left out: its `translation/` folder (five tables of digests, 14 MB,
which only shorten vodka's own cache keys; its build script then says the table is unavailable
and uses source keys). Its `LARP_*` switches keep their names; they are not player-facing and
each moves this tree's key in the mode through vodka's own settings hash.

The adaptation:

- `cmac-gpu/src/vodka077.rs`: gives that translator the host's facts (NVIDIA, the wave size,
  the view heap's limits), calls it as vodka's shader cache does (the quad mask variant, the
  form without promoted bindings, the screen effects by program), and turns its record into
  this tree's. The two records have the same fourteen common fields and the same four promoted
  lists; what vodka's has more (the bundle's size, the sampler tables, the shift base of raw
  unordered-access views, packed shifts) and whether a mesh stage is the reduced form are kept
  by the translation's code, in the cache entry (a `VK77` block) and on the layer's record of a
  translation. One number differs between the two crates and is mapped: vodka's dword of the
  promoted raw views' shifts is user data `0x10b`, which here is the table word; this tree's is
  `0x10c`. The dword means the same in both.
- `shader_cache.rs`: the front door. A program without a replacement goes to vodka's translator
  under entry names of its own; the build key takes in vodka's source digest and settings hash.
  A program the replacement folder has code for keeps this tree's translation, so every
  replacement and promoted form fits as it did.
- `pipeline/host.rs`: a stage of that translator is laid out as vodka's layer lays it out
  (`larp-gpu` `pipeline/host.rs` at the same commit): raw root views from `t128`, a raw table
  view's place in the shifts dword 15 less its register, the bundle the last views of the list,
  one table of samplers for each sampler table, the unordered-access views one table of one or
  one table over their registers.
- `draw.rs`, `draw/promoted.rs`: the binds of the unordered-access bundle and of the sampler
  tables (the latter's handle from the host agent's `promoted_sampler_table_gpu`), and the
  bundles' raw views among the stage's shifts.
- `pipeline/host/linked.rs`: vodka's translator keeps a mesh program above the hardware output
  limit as a depth-only form; a pipeline with a pixel stage is made from the pair linked anew
  (`link_mesh`, `link_pixel`) or refused, as vodka's is.
- `apps/cmac/src/translate.rs`: the offline command translates by that translator with the
  switch set, program by program as vodka's own command does, so its dumps can be compared
  with vodka's byte for byte.

Deviations from vodka, each on purpose: programs with a replacement stay on this tree's
translator; `promoted_cbv_shift` is off (a way of binding this layer has not); the promoted
ranges stay volatile, as this tree's are (the next section is the switch for the others);
`link_pixel` runs with the pixel program's screen effects left out, as its translation has
them; vodka's per-stage lean choice is this tree's all-or-nothing one.

What the mode gives up for the programs it translates, being this tree's own work that vodka
0.7.7 has not: `CMAC_MESH_FOLD`, `CMAC_STALE_ROW_FIXES`, `CMAC_PROMOTE_CBV_ROWS`, `_ROOM`,
`_BUNDLE`, `_ROOT_SRVS`, `CMAC_LEGACY_MUL`, `CMAC_CLASS_CONE_MUL`, `CMAC_F16_HOST` and the small
by-hash ones. Whatever of these a run misses is to be ported onto the vendored crate as a
small, listed patch set, not before.

Checked offline (build 13a, 2026-12-18, the fourteen sample programs, vodka's own exe built from
the same commit beside it): with no replacement folder on either side all fourteen dumps are
byte for byte vodka's, and the call the layer makes at run time gives the same bytes as the
offline one for each; with each side's replacements eleven are, the other three (2dc364df,
34fb51b8, 940c2635, compute) being the three both sides replace, which here are this tree's
no-switch output. With the switch unset the fourteen are build 12's, with profile C too. Not
yet run on a card.

The whole archive the same way (2026-12-18, build 13a): 25,688 files from each side with no
replacement folder, every one byte for byte vodka's, and the run-time call the same bytes as the
offline one for each; both sides leave the same 201 programs untranslated (195 whose resources
vodka's tracker does not follow, 6 compute programs it does not emit). With this tree's
replacements 25,694 files: 89 differ from vodka's and 6 have no file of vodka's, and all 95 are
this tree's no-switch output, the 95 programs the replacement folder has code for.

The warm manifest's identity takes the translator in as the shader cache's key does (build 13c,
`pipeline/manifest.rs` `translation_settings_for`: `vodka077::key`, nothing with the switch
unset). Before that a flip of one of the vendored crate's own `LARP_*` switches moved the shader
keys and not the manifest, which takes in `CMAC_` names alone, and the changed pipelines
would have been made at first use.

The shader cache reads an entry of vodka's translator with its raw root views where that
translator numbers them (build 13d, `shader_cache.rs` `decode` and `decode_promoted`; an
entry is vodka's where it holds what that translator says beyond the record). vodka numbers
them from `t128` and this tree's translator from `t160`, and the reader took `t160` for
both: an entry of vodka's with such a view was no entry, deleted and translated again at
every start (three times at each, by the code: the reader tries the cache twice before it
gives a translation out uncached). On the rig the second and later starts of build 13b with the switch each missed 10,902 of 19,549 programs and spent some 2,200
thread-seconds translating (56 with the switch unset), about five minutes more before the
world was settled; the frame rate was not touched, since the translations are the same bytes
each time and every pipeline blob was reused. All fourteen programs of the quick set have
such views as vodka's translator makes them (`t128` to `t143`, space 1). The entry's bytes
are as they were; `shader_cache.rs` is a keyed source, so the keys of the opt-in profiles
and of the translator mode move once, and the keys with no switch do not.

The switch was first named `CMAC_TRANSLATOR` (build 13a). The parity tool pairs names after
their prefix, and `MUD_TRANSLATOR` is the AMD build script's digest of its translator sources,
not a switch: the two were listed as twins. Renamed `CMAC_SHADER_TRANSLATOR` from build 13b.

Two things about the build. The vendored sources have 34 style lints under this toolchain's
clippy (the lint table is the same as vodka's; the clippy is newer), and its files are not
edited, so the clippy check of this workspace leaves that crate out (`--workspace --exclude
larp-shader --no-deps`). And the lock file gained the one package and no version of another
changed, though cargo wrote its entries in another order.

## 2026-12-18: data called static while set in the root signature (`CMAC_STATIC_RANGES`)

Off unless `1`. From vodka 0.7.7 (skuza-oss/vodka, GPL-3.0-or-later, 6a4f304, `larp-gpu`
`pipeline/host.rs` and `draw.rs`), whose root signatures say of the data a stage only reads
that it is static while set at execute, "unlocking scalar/uniform constant-cache loads on
NVIDIA Ampere" in its own words. This tree called nearly everything volatile. With the switch,
under vodka's conditions and none looser: the range of the table lists, every root constant
view, and the title's root views and the raw root views of tables' buffers where no stage of
the pipeline stores to buffer memory. Stricter than vodka in two places for the first
measurement: ray tracing's structure views and the promoted views' tables stay volatile.

The flag alone would break a promise: this tree's bind skips a root argument the list already
has, and a host copy of a title buffer is written by the list's own dispatches, storing draws
and copies. vodka sends a static argument again once the list may have written buffer memory
since, and so does this port: a count of such writes by list (`draw.rs` `DATA_WRITES`: every
buffer or global barrier through `HostList::noted_barrier`, every dispatch, every mesh draw,
every draw whose stage stores), the static parameters of each stage (`Stage::static_params`),
and `Sent` sending the stale ones again, at their next set or at the end of the bind.

What is never rewritten between set and execute, read from the code: a scratch chunk of table
lists is append-only for its host list and its one view is written before the first set into a
slot held until the submission has run; a root view inside a block the list handed out lies in
the list's own upload memory, filled once at submission. A title buffer's host copy is brought
up to date at submission, before the list runs.

Keys: none of `shader_cache` moves. A pipeline's blob is named from its root signature, so with
the switch on each pipeline has another blob and is made once more; the warm manifest's
identity takes the switch in with the environment. With the switch off nothing moves.

## 2026-12-18: a late game tick said, and an indirect execution's parts timed

Measurement only, from the host agent's patch 13 (`handoff\host-agent-13.patch`), merged for
build 13b. Under `CMAC_THIN_HITCH_MS` an indirect execution's time is split three more ways
(`draw.rs` `execute_indirect`): its records found, brought up to date and clamped; its bind
where it is a dispatch's; the driver's call. `CMAC_TICK_HITCH_MS=<n>` (`thinhitch.rs`, one
call in `frametrace.rs` `tick`): once the title has begun no game tick for n ms after ticks
that came sooner, what each of the layer's threads waits for and the state of its locks are
said; `CMAC_TICK_HITCH_STACKS=<n>` prints every thread's stack at the first n of them, which
stops the threads for the print. Both names are among the manifest's runtime-only switches, so
setting them makes no pipeline anew. Off unless set; nothing else changes.

## 2026-12-18: every kind of the card's time into a file (`CMAC_CARD_TIMES_FILE`)

Measurement only. With `CMAC_CARD_TIMES`, `CMAC_CARD_TIMES_FILE=<path>` adds every kind of work
of each report to that file, one line a kind, tab between the fields: the report's number, its
frames, the class (those of the class totals line), the kind's name as the log has it, ms a
frame, stretches a frame, the longest stretch in ms (`cardzones.rs` `kinds_filed`,
`kind_line`). The log's line names the heaviest forty, which on the rig held 1.6 of 8.3 ms of
compute; the rest lay in some 850 kinds it does not name. Runtime-only for the warm manifest.
The same for vodka 0.7.7's `cardzones.rs` is `handoff\vodka-card-times-file.patch`
(`LARP_CARD_TIMES_FILE`, not compiled here), so the two files join by program hash.

## 2026-12-22: DLSS 5's eight controls and its two fixes (vodka 10616aa, 92f2070, ac7cda8)

Written by reading; not compiled and no test run when this was written. No new switch.

**The controls (vodka 10616aa, after amazedturnip, vodka #2531; with e061d58).** `cmac-gpu` `dlss/nr.rs` is vodka's
file at e061d58 with ours kept (`GIVEN_UP`'s two sorts, `crate::host::fail`, `failure_status`): passes 1x to 3x
chained through the work textures, the style (natural, standard, cinematic), strength (the resolve's `g_mix` in
`nr/shader.hlsl`), detail, local tone, skin detail (auto or 0 to 100%), auto mask and the model preset (auto, A, B),
each asked through `ask_*` and read back through a getter. All eight are changed while playing, with no restart.
e061d58 is taken with it: it keeps the single pass's start and recovery threshold as it is today (two work textures
and the full-size resolve), and only the extra passes wait for room. A card of 8 GB or less stays at 1x
(`allows_neural_stacking`). vodka counts a pass by its video memory advisor, which CMAC does not have: its figures
(260 MiB a pass and 160 MiB more at 1920x1080) stand in `nr.rs` (`neural_pass_mib`).

Settings: eight `Target`s and rows after `neural_rendering_scale` in `cmac-game` `settings.rs`
(`neural_rendering_passes`, `_style`, `_strength`, `_detail`, `_local_tone`, `_skin_detail`, `_auto_mask`,
`_preset`), `[picture]` keys of `settings.ini` with no variable, applied at once by `cmac-hle` `settings.rs` `ours`.
F1 shows them under Upscaling after DLSS 5's two rows (`mudskipper-menu` `rows.rs`; NVIDIA cards only), dimmed
while DLSS 5 is off. The launcher shows them under DLSS 5's row while it is on (`choices.rs` `NEURAL_ROWS`, kept in
its own file as `nv_neural_*`, never in the Extra settings), hands them to F1's file on an RTX card whether DLSS 5
is on or not, and follows what F1 changed (`cmac.rs` `FOLLOWED`, `adopt`).

**A default that changes, vodka's way.** DLSS 5 stays off by default. With it on, the style was the fixed Standard
before; it is Natural now unless chosen otherwise (vodka's default, which keeps the game's exposure and colours).
The other seven defaults are what ran before: one pass, full strength and detail, no local tone, the model's own
skin detail, auto mask on, the driver's preset.

**The folders shared for writing (vodka 92f2070, from rdj415, vodka #4710).** `nr/runtime.rs` holds every folder
from the drive's root down to the model's open, so none can be swapped under it; they were opened shared for
reading only, so a file could not be replaced by a rename in any of them while DLSS 5 ran (vodka's settings saves,
its #4700). They are opened shared for reading and writing now (`open_component`, `open_pinned_model`,
`check_handle`); the model file itself stays shared for reading only. In this tree, read and not tried: the
title's `settings.ini` is not in such a folder (`mudskipper\cmac\data\<title>`; the model is under
`mudskipper\components`), so F1's saves were never hit; Ready Check moves each component file into place by a
rename (`addons.rs` `keep`), so a file put beside the model while a game ran with DLSS 5 on is what it frees here.
No other file was looked for.

**The signed model run directly (vodka ac7cda8, from mfolofy, vodka #3219).** On an RTX 50 card with NVIDIA's
signed model in place, an NGX that says nothing at all about feature 18 (no availability, no driver need, no init
result) was refused: `DLSS neural rendering: off until it is turned on again: NGX did not offer DLSS 5. Check
driver and runtime`. Now `select` takes `Route::SignedDirect` there, with a known driver at or above the floor,
and the model is started as openNR's is (`runtime/direct.rs`). An NGX that answers is believed as before: available
takes `SignedNgx`, an init error or an old driver is still a refusal. Every start logs `DLSS neural rendering: NGX
capability probe` with what NGX said. The owner's four runs with DLSS 5 on (RTX 5070 Ti, driver 616.92) all took
`SignedNgx`; none was refused, so the new route was not taken there.

Not taken from vodka's later DLSS 5 work, each for its reason: the advisor's own accounting of stacked passes (no
advisor here); 9bb1350 (RTX PRO 5000 named), 2d9c4a5 (card memory kept back for stacked NGX and frame generation),
635b010 (timing readbacks pooled), 3bfdc0f (wording of diagnostics) and ce38f2d (a yellow-cast slider) were not
asked for; 15449c1 needs a `Card::Ada` this tree does not have; 07f9db8 is Ray Reconstruction's, which is ruled out.

Tests: `neural_rendering_controls_are_live_picture_settings_with_no_environment_lock` (`cmac-game`),
`neural_rendering_round_trips_launcher_and_f1_choices` and
`dlss5s_controls_are_placed_named_and_dimmed_while_it_is_off` (`cmac-hle`), vodka's own in `nr.rs` and
`nr/runtime.rs` (`signed_direct_requires_a_known_driver_and_complete_ngx_silence` among them), and the launcher's
`dlss_5s_controls_go_to_f1_and_follow_it` and `dlss_5s_controls_stand_only_while_it_is_on`.

## 2026-12-22: LARP More Better v0.8.1's translator as a third translator (`CMAC_SHADER_TRANSLATOR=lmb081`)

Off unless chosen (the launcher's Settings > Advanced, F1's Shader translator, or the variable), for NVIDIA cards
alone. What it does to the frame rate has not been measured, and no picture of it has been seen in the game.

**The crate.** `crates/lmb-shader` is LMB's `crates/larp-shader` at 82a3657 (GPL-3.0-or-later) whole, passes, tables
and tests. Changed: its switches are `CMAC_LMB_*` in place of `LARP_*`; the shift a raw view's slot word carries is
read from bits 28 to 31, where this layer packs it (LMB packs it from bit 27); the fixtures of its tests are read
from a folder (`CMAC_LMB_FIXTURES`), as this repository keeps no compiled shaders. Taken whole and not pass by pass:
the passes lean on each other and on what its own lowering writes down, and an edit of `larp-shader` or
`cmac-shader` would have every player translate every shader again with the new thing off.

**The layer.** `cmac-gpu/src/lmb081.rs` stands beside `vodka077.rs`: the host's facts, the key, the entries (names
that begin `lmb081`), what the translator reads through root parameters of its own (`More`), and the ways into it
that `pipeline.rs`, `pipeline/make.rs`, `pipeline/host.rs` and `queue.rs` take in place of `shader_cache`'s. Each
asks first whether the switch is set. `pipeline/host.rs` plans the root signature's new parts (constant views in
space 2, lists of view slots as constant buffers in space 3, fixed views in space 4) and `draw.rs` and
`draw/promoted.rs` bind them; a list bound as a constant buffer starts at a multiple of 256 bytes, in such a run
alone.

**What keeps another translation in such a run.** The programs with a replacement shader and those with a screen
effect left out keep this tree's. A program LMB's translator does not translate, or whose mesh stage is over the
host's output limit, takes vodka 0.7.7's, counted in the log (`programs that take vodka 0.7.7's translation`). A
first stage and a pixel stage whose interfaces do not agree in 16 and 32-bit elements are both made again in the
plain form.

**The keys.** No file the other translators' keys are made of was touched; `lmb081/tests.rs` holds the digests of
those sources by value. The new translations and their pipelines are entries of their own beside the old ones, so
going back finds the old ones whole.