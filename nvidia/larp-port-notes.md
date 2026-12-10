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

## 2026-12-10: larp on AMD cards (branch feature/amd-larp-engine, not tested on an AMD card yet)

Larp can now be the engine on an AMD card, as a choice next to Mudskipper. The F1 and F11 menus, fonts and
translations are the same larp as on an NVIDIA card; the AMD parts come from upstream larp's AMD releases
(`release/amd-v1.3.1`), read on 2026-12-10.

- **Launcher**: Home has an **Engine** choice on an AMD card only: Mudskipper (the default, as before) or Larp
  (`amd_engine` in the launcher's choices file). `MUD_ENGINE` still decides over it. Larp on an AMD card gets
  FSR 4 or FSR 3.1 (the FSR version reaches larp's F1 start row), FSR frame generation at 2x at most, and an
  **AMD Anti-Lag 2** row in Graphics (`amd_antilag`; on by default, and it drives Mudskipper's `MUD_ANTILAG` too where Mudskipper plays). Reflex and the DLSS rows stay hidden there.
- **Anti-Lag 2** (`LARP_ANTILAG2`, F1 Upscaling, Latency): upstream's `larp-gpu/src/antilag.rs` as it is, started
  each game tick before Reflex's mark. It stands aside while frame generation runs. The row is hidden on NVIDIA
  cards, so their menu is unchanged.
- **F1 FSR version start row**: `fsr_version` in `menu_style.ini` was saved but never applied at start
  (`apps/larp/src/run.rs` `menu_choices` had no entry). Fixed for every card.
- **Shader translator** (`larp-shader`, on with an AMD card only; each switch's `0`/`1` says otherwise):
  `LARP_NO_LIVE_QUADS` (device removals 0x887A0006, upstream issues 353 and 430), `LARP_HEAP_FIRST_LANE`
  (issues 151 and 636), `LARP_BVH_FENCES` and `LARP_COHERENT_VIEWS` (issue 1119), with `set_host_amd` told by
  `larp-gpu/src/host.rs` (VendorId 0x1002). `LARP_HEAP_FIRST_LANE` and `LARP_BVH_FENCES` are twins of Mudskipper's
  `MUD_HEAP_FIRST_LANE` and `MUD_BVH_FENCES`. An NVIDIA card's translations come out as before, but the translator's sources
  changed, so every PC translates its shader cache once again on the first run.
- **Not taken in**: `LARP_LOOP_EXIT` and `LARP_JOIN_EDGES` (fewer registers in AMD's compiler, measured on an
  RX 7900 XT: speed, not crashes; they reshape every program's control flow) and `LARP_EVEN_PACING` (off by
  default upstream, not AMD's). Candidates after a first test on an AMD card.
  Also not taken in (found in the review before the first commit): the AMD line's second try with 32-lane forms
  for a program that does not translate on a card whose widest waves are 64 lanes (`translate_for_host`,
  `lower::with_forced_wave32`, `host_runs_wave64`, and `LARP_HOST_MAX_WAVE` / `LARP_HOST_WAVE` read by `host.rs`;
  ours reads `LARP_HOST_MAX_WAVE` only in the offline `apps/larp/src/translate.rs`), the compute-program retry
  without early-outs, and the opt-in `LARP_DEFER_DISCARDS` (off by default upstream). On an RDNA card such a
  program stays untranslated where upstream's AMD release translates it: expect a missing effect or draw, not a
  crash. A candidate for the next AMD pass.
- **Checks run** (2026-12-10): `cargo clippy --tests` of larp's workspace and of `mudskipper` and
  `mudskipper-menu` (GNU toolchain; larp's C/C++ and dxc steps stood in by empty outputs, `bcpack-tables.bin`
  copied in for the check and removed after), no warnings. The locales parse and are complete in all 9 languages,
  and the parity matrix was rewritten. No unit tests ran and nothing was built or run on a card.

## 2026-12-10: larp's release/v1.3.1 line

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
| `b9dc437` alias pool at the most pages its count holds (#4585; crash at `+0x2473e88` at high render sizes) | The code (`ALIAS_PAGES = 0xFFFF` in `apps/larp/src/hooks.rs`, with its test) was already here. Ported now: the `+0x2473e88` entry in `docs/troubleshooting-and-crashes.md` ("fixed in this build" in place of upstream's "after v1.3.1-rc.2"). |
| `3c47b30` alias pool heap at the render targets' priority by default (#4650) | Already here: `LARP_RESIDENCY_ALIAS_POOL` on unless `0`, with its test and its row in `environment-variables.md`. |
| `5d4fcd9` FOV rows: third and first person, on foot and in a vehicle | Already here: `larp-hle/src/fov.rs`, the four rows, the `fov` section of the shared row table, and all locale keys in the nine `locales/*.json`. |
| `2a22a4c`, `0ce1a25`, `ac0a31f` film grain, lens flares, motion blur and vignette rows, and the HDR rows | The end state of the three is already here: the rows (`settings.ini` and F1 only, no variable, as `0ce1a25` left them), the vignette restored, and the FAQ answer. Left out, as on 2026-12-09: the three HDR rows and `0ce1a25`'s HDR precedence rule. HDR stays removed on both engines (Round 5 R5-5), and `larp_gpu::hdr::ask_*` do nothing. |
| `58a568f`, `92add2a`, `7a487cf` weather fix (F1 row, `LARP_WEATHER_FIX`, the season following the story's chapters) | Already here as `58a568f` left it: one hook in `larp-hle/src/weather.rs` (the other two's `apps/larp` files folded into it), off by default, `docs/weather.md`, the row, and its parity line. |
| `c97c2fe` stop recommending a low `stream_budget` for 6 GB cards | The FAQ part was already here. Ported now: the 6 GB row and its warning in `setup-and-quickstart.md`; in `troubleshooting-and-crashes.md`, the exit-code table's Low VRAM fix and the `+0x2279daa` entry. Section C's older "set `stream_budget = 2000`" line now gives the same advice (default, or 2500 on 8-12 GB, never below the automatic value). |
| `5633e8b` larp's commit is RAM in use plus VRAM in use | Ported: FAQ 6's page-file step, and section 2F in `troubleshooting-and-crashes.md`. The "after v1.3.1-rc.2" wording is dropped, since `e1f99ec`'s commit fields are in this build. |

Checked and already here: `5ec740d`, `203218d` (with this tree's earlier place of `host_name::apply`), `e1f99ec`,
`314dc6d`, `091ee39`, `4683f8d`, `4ab3303` and `cb7c026`. Two release commits that were not asked for are here as
well: `3e29efd` (the session watch line) and `a228b4f` (recommended settings, without its texture lines, its
third-party tool advice and its first-start question).

Skipped:
- `2b07e5f` and `5ae2263` (OptiScaler, MFG Unlocker): Mudskipper does not use or recommend those tools.
- `e142346` (the release line's radicle mirror workflow): CI only.

Larp's `README.md` still advises `stream_budget = 2000` for the WaterTarget abort, as upstream's README does on
the release line: it is left as upstream has it.

## 2026-12-10: upstream main's fixes since this tree's base, and speed switches on by default

Source: larpcity/larp `main` at `d540178` (fetched 2026-12-10), the 730 commits since `deb2a0d`. Each was measured
by the share of the lines it adds that this tree already has: 460 were 85 % or more here (the 2026-12-09 sync), 202
were missing, most from 9-10 Dec. Of the missing ones, the runtime fixes and speed work below were taken, applied
with `git apply --directory=nvidia/larp` in upstream's order.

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
| `8f49177` commit headroom sampled on guarded pipeline completions (#4499) | `pipeline/make.rs`: the guarded keeps (drawn, quad variants, world load) are checked again against the headroom sampled at completion; this tree's `keep_all()` (`LARP_KEEP_PIPELINES`, NVIDIA with 60 GiB of RAM) stays unguarded. |
| `a0820f3` crash report reads validated (#5548) | `crash.rs`: the breakpoint TLS block read through this tree's `read_tls_block_words`. |
| `f6ce6b9` ray-traced local shadows take effect at the next start (#5260) | `larp-game` `settings.rs`: `rt_local_shadows` is `When::Start`, with its test. |
| `caa414f` a blank start variable leaves the choice to the F10 menu (#5152) | `larp-hle` `settings.rs` re-exports `env_chooses`; the `LARP_PERF_OVERLAY` row of `environment-variables.md` says so. |
| `4daa5d7` known cause and fix under documented crash addresses (#5348) | The crash table's entries merged with this tree's. |
| `d540178` `insertq` run natively where it first faults (#5559) | `LARP_PATCH_INSERTQ`, on unless `0`: on an Intel processor (no SSE4a) each `insertq` was an illegal-instruction exception, about 7,500 a second in play on an i9-13900K. Ours beside it: its thunk page stays executable while a new thunk is written (`PAGE_EXECUTE_READWRITE`; upstream makes it read-write, which faults a thread running an earlier thunk in that page), and Mudskipper's twin `MUD_PATCH_INSERTQ` (`mudskipper-loader` `console_insn_insertq_thunk.rs`), on unless `0`. |
| `60cf468` small fed-heap writes coalesced before upload staging (#936) | `LARP_HEAP_COALESCE`, on unless `0`; its tests' arrays made plain arrays (clippy). |
| `0605797` upload buffer retirement deduplicated, `slots_showing` batched (#5399) | `texevents.rs`: the tests appended at the file's end. |
| `6ba21c8` read-only layer root SRVs `DATA_STATIC_WHILE_SET_AT_EXECUTE` (#5497) | `pipeline/host.rs`: `root_descriptor_flags`, with its test. |
| `4f8d396` AMD root signatures: constants first, unused stages denied (#5401) | `pipeline/host.rs`: on AMD cards only (`is_amd`), so NVIDIA is unchanged; for larp on an AMD card (the AMD branch). Its two hunks beside `6ba21c8`'s `root_descriptor_flags` placed by hand. `LARP_ROOT_CONSTANTS_FIRST` and `LARP_ROOT_DENY_UNUSED` (`0`: off) are upstream's A/B switches. |

Left out: upstream's `tools/*` (measure, queue-report, pr-groups, frame-report) and CI; `ee741fe` and `0890fd3` (MFG
unlocker paths).

Taken by hand: `ed3fa31` and `a8ad2c1`, which take third-party repack and download-client wording out of the FAQ
(its question 8, the later ones renumbered), the troubleshooting page and the README.

On by default since 2026-12-10, at the user's word ("turn on all reccomened switches, ones weve added too, in
order to speed up game and make faster quicker, more fps, less hitches"), the low-risk ones of the day's switch
inventory; each is off again with `0` (in the launcher's launch overrides):

| Switch | Engine | Was | Now |
|---|---|---|---|
| `LARP_PIPELINE_WAIT_MOST_S` | larp | no bound | 15 s: a compile the driver hangs in costs one draw, not a freeze |
| `LARP_KEEP_WORLD_LOAD` | larp | off (upstream too) | on: the world's load pipelines kept (upstream measured a 1.6 s frame at world entry without), under the commit guard, at most 256 |
| `LARP_DSTORAGE_ORDER` | larp | fair | `oldest`, as Mudskipper's (`fair` for the old order) |
| `MUD_PIPELINE_CRASHED_NO_WAIT` | Mudskipper | off | on, as larp's `make` does |
| `MUD_PIPELINE_WAIT_MOST_S` | Mudskipper | no bound | 15 s |
| `MUD_PIPELINE_MAKE_HERE` | Mudskipper | off | on, as larp does by design |
| `MUD_QUIET_COUNTERS` | Mudskipper | off | on outside diagnostics builds, as larp counts |
| `MUD_XMA_PRIORITY` | Mudskipper | normal | above normal, as larp's `LARP_XMA_PRIORITY` |

## 2026-12-10: upstream's prompt and right-stick features

Five larpcity/larp commits (GPL-3.0-or-later), taken with `git apply --directory=nvidia/larp`, in the order upstream
landed them: 478d13d before b1e5ab9 and 06fed83, whose context holds its `prompts.rs` line. The prompt files
(`larp-game/src/prompts.rs`, `prompts/*.rs`, `larp-formats/src/abc.rs`) are now upstream's at 06fed83, apart from
three clippy fixes (below); `gfx.rs` is upstream's at 06fed83, 9c4b900 included (it came with upstream main's
fixes, the section before, "Taken whole").

- **69cb4e3, prompts follow the last device used** (`LARP_PROMPTS=auto` with `LARP_CONTROLS=auto`, live, prompts on
  screen included): key caps after a key, a click, the wheel or a mouse movement of 4 counts or more in a packet;
  PlayStation symbols after a DualSense/DS4 over HID; Xbox after another pad. The served icon movie carries all three
  looks, and a detour on the title's `getDefinition` (`class_lookup`, checked against its entry bytes) picks one.
  `LARP_CONTROLS=mnk`/`pad` choose once at start as before. By hand: the click/wheel note in `handle_window_message`
  (placed before our cursor hiding) and the `LARP_PROMPTS` row of `docs/environment-variables.md`.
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
- No new `LARP_*` switch; `LARP_PROMPTS` keeps its values. The launcher writes no `prompts` value, and the F1 start row
  already offers Auto, the default.
- **Mudskipper (AMD) twin: not made.** Its prompt-drawing code (`mudskipper-game/src/prompts*`, `gfx.rs`) mirrors larp's
  before this port, but its keys diverged: `MUD_PROMPTS=auto` never picks key caps, and its `keys` style names the plain
  stand-in pad (`pad::fallback_key`). The default PC keys (`MUD_KBM_PC`) come from per-situation tables (on foot, land,
  aircraft, bicycle) that switch while playing. Larp's key caps take one list, set once (`use_bound_keys`), so
  following the keyboard live would show the wrong keys until the prompts learn per-situation keys, which is a
  redesign. Mudskipper's `controls.ini` already binds `RightStickUp/Down/Left/Right` in any section (I/J/K/L in
  `[common]`) and has no in-game rebinding to extend.

## 2026-12-10: fork performance ports

Branch `feature/larp-fork-perf`. Four candidates from larp community forks were read; three were ported, each
behind its own switch with the source's default; one was not taken. Nothing comes from the VIctory line (VIctory,
victory-fork, Darner, ReVIctory, VIda, VIctory-xmem, Boxon, JustCity) or code they wrote. Checked with
clippy only (`--workspace --tests`, no warnings); not built or run in game yet.

- **Frame wait timer** (`LARP_FRAME_TIMER`, on; `0` off). `larp-gpu` `frame.rs`: the frame-event wait and the cap's
  wait sleep on a high-resolution waitable timer (one per thread, kept) to 450 us before the tick, then spin to it,
  instead of `thread::sleep`. From larpcity/larp PR #3906 (ZerefDragnee1l, branch
  `zeref/perf-streaming-dstorage-texevents-overlay-frame`, 6f93247b, open), its `frame.rs` part only (no
  `bcpack`, `dstorage`, `texevents`, overlay, `pager` or `mips` parts). The PR has it always on and no switch; the
  switch is ours. Its claim is the ~15.6 ms timer quantum, but Rust's own sleep has used a high-resolution timer on
  Windows 10 1803 and later since Rust 1.75, so the gain to look for is the spin's sub-millisecond end (at up to
  0.45 ms of one core per wait).
- **NVIDIA DXCache trimmer** (`LARP_DRIVER_CACHE_TRIM`, 60 s, on; `0` off; `LARP_DRIVER_CACHE_PRESSURE_MB`, 0 =
  never). New `larp-gpu` `drivercache.rs`, started from the meter's once-a-second line: five looks a minute apart
  find the driver's mapped `%LOCALAPPDATA%\NVIDIA\DXCache\*.nvph` views and take each new one out of the working set
  once (`VirtualUnlock`, 64 MB pieces): clean file pages to the standby list. RAM and paging only. From
  DropItLikeItsHot (RicerBoy, larp-dilih, GPL-3.0-or-later) d5e78d19, fbd2a3a4, 84779706, 46fd9740, written there by
  its author from its own memory runs (commit messages LD2/LD3, LM1, N12-long; its CREDITS name no other source for
  it, and no VIctory-line fork in the collection has such a file). Left out: its memory line (`LARP_MEMORY_LINE`,
  `memline.rs`, off there) and the later quiet-time trims (`LARP_DRIVER_CACHE_QUIET`, 1.3 RC4), which it wrote from
  the Atlas package's note C07 (a package that lists VIctory and Darner among its references). That package's runs
  found 344 pipelines first used late when the trim ran 9 s into the world entry, none when it ran at the menu: worth
  watching in the A/B.
- **Fold sends** (`LARP_FOLD_SENDS`, on; `0` off). New `larp-gpu` `foldsends.rs` and hooks in `host.rs` and
  `cardzones.rs`: the seven lists of the layer's own sent ahead of a graphics submission (readback objects' bytes
  twice, texture uploads, mip handles' copies, uploads into texture objects, card copies brought up to date, copies
  between card copies) are held while the submission is prepared and go first in its `ExecuteCommandLists`; the
  own read-back run, both fetches, `run_own` and the tile mappings send what is held first; the signal behind the
  sends (`sends_signal`) becomes the first group's; the card clock and the profiler's layers follow. From wizardslop
  (wizard369op, LARPSLOP 0.5.0, ca05808, GPL-3.0-or-later), its own code (its other ports in that commit, `hitch.rs`
  and `hoststall.rs`, say where they came from; this file names no source and carries its own measures). Our
  `host.rs` matched it site for site (the same seven sends ahead, the same four flush points, the same `submit`
  with `late`, `ends` and `marks`); only `tiles_send`'s closure form differs. Ours on top: wizardslop marks a loaded
  mip handle sent (`crate::mips::sent`) while its upload list is still held, so a title thread reading that level
  (`mips::level_image`, `Host::read_now`, its own thread) could read the card ahead of the upload; here the handle is
  marked once the list is on the queue (`foldsends::mips_sent`, `held_sent`). Claimed there: 16 to 10.9 calls a
  frame, the median frame 0.42 and 0.62 ms shorter (two interleaved rounds, FSR on).
- **Not taken: DILIH's thread set** (`LARP_RECORD_SIDE` priority, `LARP_PRIORITY_BOOST=keep`,
  `LARP_DENORMALS=flush`; DropItLikeItsHot 816a9f34, 55b60caf, b0270d04). Its source is "GIMZZY's larp fork v3.0.0"
  (GPL-3.0-or-later): a larp fork, but DILIH's CREDITS say it has "parts from Darner" and that GIMZZY ported
  `LARP_HEAPL_KEEP` from VIctory's `VICTORY_HEAPL_KEEP`; there is no repository link, and which of v3.0.0's parts
  are GIMZZY's own cannot be told. Not clearly larp-lineage or own work, so not ported. The denormal flush alone has
  a second, documented line (b0270d04: CNF's larp of 2026-12-07, from DelusionFix 1.5.2, GPL-3.0-or-later), and
  wizardslop ca05808 also flushes denormals on title threads (`placement.rs`); either could be read on its own later.

## 2026-12-10: launcher fixes from comparing stock larp with ours

Players said stock larp ran and looked better than ours on NVIDIA. The launcher's start of larp was compared with
stock larp's own start, setting by setting (in the session's notes, not in the repo). Fixed:

- **Game graphics**: the launcher started larp at Medium, which stock larp never sets (smaller sun shadows, lower
  levels). It now starts at **Console (Series X)**, the game's own levels, wherever larp plays (`choices.rs`
  `for_maker`). A launcher file saved before then at Medium is moved to Console once (`graphics_moved_once`; the
  file then says `defaults=2026-12-10`); a level chosen after stands. Mudskipper's engine keeps Medium. On an AMD
  card, switching Home's Engine moves a level left at one engine's default to the other's.
- **Warm manifest**: `LARP_PLAY_COMPILE`, `LARP_PIPELINE_WAIT_MOST_S` and `LARP_DSTORAGE_ORDER` were not among the
  manifest's run-time-only switches (`larp-gpu` `pipeline/manifest.rs` `RUNTIME_ONLY`), so the preload passes and the
  game had different identities and larp discarded its warm manifest each time.
- **Compiled pipeline count**: the launcher counted `cache\pipelines\blobs`, but larp writes its blobs to
  `blobs-windows-v1-<adapter>-<driver>-plain`, so every start looked like nothing was compiled. It now counts the
  newest `blobs*` folder (`larp.rs` `blob_count`).
- **Frame generation on RTX 20 and 30**: the launcher named DLSS frame generation whenever `nvngx_dlssg.dll` was
  among the DLSS files, but those cards cannot run it and larp does not fall back from a generator it is told to
  use, so they generated nothing. They get FSR's now (`larp.rs` `runs_dlss_g`, by the card's name).
- **Shipped with each release**: `docs/BEST-SETTINGS.txt`, settings by graphics card (the CI release step attaches
  it), with its sources in `docs/best-settings-sources.md`.

## 2026-12-10: the launcher names it Larp+, an Info tab, the same Home on every card

- **Larp+**: where the launcher names this engine on an AMD card it says "Larp+" (the Engine choice, the engine
  line "Larp+ engine (AMD)", the heading "LARP+ ENGINE (AMD)"), so players can tell it is our build of larp and
  not a copy (the user's word). The word saved in the launcher's file stays `larp`. A NEW tag stands under it.
- **Info tab**, the fifth: the keys (larp's `gameinput` and `mouse.rs`, the F11 mod menu with its pad pair, RB and
  the d-pad's left by default, `gameinput.rs` `CHORDS`), what the launcher is and how Larp+ differs from standard
  larp, credits, Discord and GitHub buttons (`DISCORD_URL`, `GITHUB_URL`: empty, so "Coming soon") and the notice.
- **Home**: the Detected hardware and Current settings panels have larp's rows on every card and engine, with
  AMD's own in NVIDIA's place (FSR 4 or FSR 3.1 for DLSS, Anti-Lag 2 for Reflex).
- **Refresh**: rounded tabs with a rose-to-orange line under the open one, a rose mark beside section headings,
  an orange edge under the top bar. The workspace version is 1.3.0.

## 2026-12-10 evening: review before the first commit

Clippy (`--tests`, GNU toolchain, `--locked`) of both workspaces, the locale, asset-policy and documented-switch
mirrors, and a read-only review of the whole diff in seven parts. Fixed:

- **larp's `Cargo.lock`** still had `mudskipper-menu` at 1.1.1 after the bump to 1.3.0, so a `--locked` build of
  larp stopped at once.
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
- **Docs**: `docs/best-settings-sources.md` (Anti-Lag 2 on, RTX 20/30 frame generation settled, Larp+),
  `docs/reference.md` (graphics default by engine), the `Cargo.toml` version note, and this file (9c4b900, the AMD
  line's wave-32 retry not taken).

Found and left for a decision or a test on a card:

- `MUD_ENGINE=mudskipper` typed in Extra, or larp not found, plays Mudskipper with the launcher's Larp+ choices
  (an upscaler profile Mudskipper's engine lacks, no `MUD_ANTILAG`, the top bar still saying Larp+).
- Switching Home's Engine twice can move a Game graphics level the player chose, as it cannot tell a chosen level
  from one left at the default.
- Anti-Lag 2's row is hidden where Mudskipper plays, but its value reaches Mudskipper's `MUD_ANTILAG`: turned off
  under Larp+, it stays off there with no row to turn it on.
- The save backup goes by folder name (local time) to find the newest and to prune, ignores `LARP_DATA_DIR` typed
  in Extra and `mudskipper.toml`'s `data_dir`, and on larp's path its result reaches only the log.
- A torn read while another thread patches an `insertq` site could, very rarely, emulate it with a wrong index
  (Mudskipper's and larp's thunks alike); and larp's thunk leaks a slot per fault once its 64 `TRIED` entries are
  full (not reachable with this title's 19 sites).
- The Info tab and README mark F6 and F8 as Larp+'s, but Mudskipper's engine binds them to its light and
  crease shading. Older, from before this branch: `docs/reference.md`'s Lighting row says F6/F7 for the light; `LARP_DISPLAY_REFRESH` is documented
  but not read; `rt.rs` `count()` lost a `return` before e6be08d (diagnostics builds count table programs twice).

## 2026-12-10: vodka ports, GPU submission, threading and frame pacing

Branch `port/vodka-submit`. From vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza): what its CHANGELOG lists for
0.3.0 to 0.5.1 under submission, threading, scheduling and frame pacing, and the README's Sprints 1-8 table. Each
item was compared by content with ours (both trees start from upstream cnf src_3, ce75e9b). Checked with clippy
(`-D warnings`) and tests for `larp-gpu` and the `larp` app; not built for release or run in game.

Ported, each behind its own switch with vodka's default:

- **Fence wait timeout** (`LARP_FENCE_WAIT_MS`, 25; `1` is the old value). `apps/larp` `hooks.rs`
  `fence_wait_detour`: the `WaitOnAddress` safety net wakes after 25 ms, not 1 ms. `fence::set`, the only writer of
  the value waited on, wakes waiters at once. From vodka f57e5a4 (0.5.1), its port of larpcity/larp #5602.
- **Frame spin 1.5 ms** (`LARP_FRAME_SPIN_US`, 1500; `450` is the old value). `larp-gpu` `frame.rs`, the spin at the
  end of `LARP_FRAME_TIMER`'s paced wait. The lesson: vodka uses the same sleep-then-spin (its `thread::sleep` is a
  high-resolution timer since Rust 1.75, like ours). a6ec222 cut its margin to 250 us; f57e5a4 (0.5.1) went back to
  1.5 ms after micro-stutter at 30/40/60 FPS caps and on 8-core and larger processors, with the timer waking 0.5 to
  1.5 ms late. Our 450 us is in that range, so it takes the 1.5 ms. This changes what `LARP_FRAME_TIMER` (on) does
  in the same way vodka changed it. Cost: up to 1.5 ms of one core per paced wait.
- **Relay and lander priority** (`LARP_MMCSS_RELAY`, unset: by processor count). `larp-gpu` `host.rs` (`lander`,
  `relay_worker`). Above 12 logical processors they register for MMCSS "Games" (`avrt.dll`, loaded on first use);
  at 12 or fewer they run at `THREAD_PRIORITY_ABOVE_NORMAL`. `1`/`on` and `0`/`off` force one or the other; `none`
  leaves them as before (ours). Under Wine, above normal is used. The same on every card. History in vodka:
  7bb2154 (0.3.2, its Boxon/MiniXS #482 pack) added the boost; a89d025 made it opt-in after MiniXS #501's livelocks
  on 6-core processors; f57e5a4 (0.5.1) settled the split by processor count after both threads at normal stuttered.
  The calls are our own `SetThreadPriority` on our own threads, not through the title's `placement` hook.
- **Cull first** (`LARP_CULL_FIRST`, on; `0`/`off` off). New `larp-gpu` `cullfirst.rs`, a `cull` mark on
  `pipeline::Shader`, and `pipeline/make.rs` `ready`. A pipeline with a program of the title's culling chain (depth
  pyramid, count resets, culls, read by name from the shader container) is waited for in full, past the opt-in
  frame budget, until `LARP_PIPELINE_WAIT_MOST_S` gives up. `LARP_SKIP_PIPELINES` never skips it. Without this, a
  dropped one left indirect draws with another frame's counts (flicker). From vodka 64253c8, its port of
  DropItLikeItsHot's (RicerBoy) `DILIH_CULL_FIRST`. Where the watchdog is fed, our default path already waited in
  full for these pipelines. The port adds the pyramid's pixel stage under a frame budget, the bypass of
  `LARP_SKIP_PIPELINES`, and builds whose watchdog is not known.
- **Driver compiler throttle** (`LARP_THROTTLE_NV_COMPILER`, off; `LARP_NV_COMPILER_PRIO`, -1). `larp-gpu`
  `pipeline/make.rs` `sync_driver_compiler_priority`, plus `Win32_System_Diagnostics_ToolHelp` for `windows-sys`.
  Once the title plays, D3D12's "D3D Background Thread"s and NVIDIA's compiler pool go below normal. The pool is
  found by thread start address: in `nvgpucomp64.dll`, or three or more threads from one address in
  `nvwgf2umx.dll`. They go back to normal while the title builds pipelines in bulk. Checked at most every 5 s, and
  only on an NVIDIA card. This is the 6-core pack's "ToolHelp32 throttling". From vodka abd2817 and 2d1dc51.
  9ac7af7 made it opt-in after a 3.9 s stall: a title thread in pipeline creation waited behind a throttled
  compiler thread. Off here too.
- **Send as prepared** (`LARP_SEND_AS_PREPARED`, on; `0`/`off` off; `report` times the cuts without making them.
  `LARP_SEND_AS_PREPARED_PARTS`: 2 at 12 logical processors or fewer, else 3. `LARP_SEND_AS_PREPARED_MIN_WEIGHT`:
  512, else 256). New `larp-gpu` `host/sendprep.rs` (vodka's file), hooks in `Host::submit`, `execute_late_group`,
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
  - With `LARP_FOLD_SENDS`: each group is a submission, so the sends held while it is prepared go as its first
    lists. That is the same as vodka's `coalesce_sends` with send-as-prepared.

Already here, or covered by what we have:

- **DirectStorage worker priority and its four priority classes** (vodka 0208882; f57e5a4 restored
  `BELOW_NORMAL` after a6ec222 had set them to normal). Ours already has both in `larp-hle` `dstorage.rs`.
- **Coalesced sends** (vodka `LARP_COALESCE_SENDS`, on since 0208882): `LARP_FOLD_SENDS` does the same thing here.
  vodka f9be808 kept `execute_own` out of it; ours never opens a fold there.
- **Bounded watch backoff** (vodka a89d025, MiniXS #501): it bounds the spin waits of vodka's 64-way striped
  `watch.rs` (`OFF_LOCK_OPEN`, pending journal notes). Our `watch.rs` has no such waits.
- **Command-list count reductions**: the sends ahead of a submission are folded (`LARP_FOLD_SENDS`), and empty or
  untouched title lists are skipped (`LARP_SKIP_EMPTY_LISTS`, `opt_skip_untouched_lists`).

Not ported:

- **Multi-threaded deferred command lists** (vodka `list/thin.rs` and `thin/adapt.rs`, 1,677 and 361 lines;
  `LARP_DEFER_LISTS`, `LARP_THIN_THREADS`).
  - Sources: a6ec222 (its port of larpcity/larp #3863), 6d08b4d (on by default), 9ac7af7 (batch-stealing and
    priority-promoted `thin::submitted`), 225e47f (the 6-translator default on 6-core processors).
  - Why not: the title's list calls are recorded as a stream, and worker threads replay them into host lists. Every
    list method in our `list.rs` and `draw.rs`, which have diverged from vodka's, would have to replay exactly. A
    miss is a wrong picture or a crash only the title shows, and none of it can be checked without it. The
    batch-stealing and the translator count are part of it.
- **True async compute queue** (vodka `LARP_ASYNC_COMPUTE`; fb9c548, on by default in 6d08b4d).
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
  `LARP_DIRTY_4K`, `LARP_COLD_SKIP`).
  - Why not: a 3,039-line rewrite of the write-watch core, which keeps title memory and the card's copies
    coherent. Ours has diverged from it, and a mistake there shows anywhere as wrong pictures or stale data. It
    needs its own port with tests on a card.

Left to the other agents: the `placement::SetThreadPriority` clamp and its 0.5.1 `TIME_CRITICAL` fix (vodka a89d025,
f57e5a4; vodka-audio), `placeline` (`LARP_PLACE_MOVE`, in 64253c8 beside send-as-prepared; vodka-vram), and the
`NtQuery` overlay figures of a89d025 (not in this area).

## 2026-12-10: vodka ports, host, descriptor, heap-feed and upload paths

Source: vodka (skuza-oss/vodka, GPL-3.0-or-later). Every commit there is by
its one named author, `skuza-oss`. These were compared with ours by content,
not by name. Every switch below defaults to vodka's behaviour and turns off
with `0`/`off`/`false`/`no`.

Ported:
- **AVX2 read in place** (a6ec222). `larp-gpu/src/safecopy.rs`: reads of 64
  bytes or more use a 128-byte unrolled AVX2 routine. Faults anywhere in its
  copy range go to its own failure return. Our `rep movsb` routine is kept
  for short reads and for when the switch is off; vodka's `rep movsq` change
  to that routine was not taken. Vodka's `why != 4` change was not taken
  either, since our `read_only_why` has no 4. `LARP_SAFECOPY_AVX2`, on.
  Tests (ours): every length and alignment against `rep movsb`, and a fault
  on a missing page.
- **Row-band detile** (bcda79b, 9b6eecb; larpcity/larp #3635).
  `larp-formats/src/texture.rs`: a detile of 16 MiB or more is split into
  bands of whole tile rows, on up to 4 threads, with at most 3 helpers over
  the process. Our thick/slab slice base is kept. `LARP_DETILE_THREADS`, on.
  Vodka's four tests came with it.
- **DONE_WAITERS** (b199bad; #4037). `larp-gpu/src/pipeline/make.rs`: the
  pipeline done condvar is locked to notify only when a thread waits. There
  are full fences on both sides; vodka has one on the notifier only.
  `LARP_DONE_WAITERS`, on.
- **Direct alias copies** (fb9c548). `larp-gpu/src/texture.rs`: one
  `CopyResource` for alias textures of the same shape and format family, in
  place of two copies through a buffer. Ours keeps depth textures on the
  buffer path. `LARP_ALIAS_DIRECT`, on.
- **Arena page keep** (682324b). `larp-gpu/src/pager.rs`: up to 256 MB of
  arena pages that are given back stay committed. `LARP_ARENA_KEEP` (MB):
  256 by default, 0 for the old decommit. A kept page holds its last owner's
  bytes, and a read after its release no longer fails. Test (ours) of the
  keep bits.
- **Lock-free `make_from` look** (43d60e8). `larp-gpu/src/descriptor/host.rs`:
  a `made_ready` key per slot is cleared before any change and published
  after the making. A draw's look at an unchanged, ready slot takes no stripe
  lock. Ours also publishes under the lock when it finds the slot unchanged.
  Not in diagnostics builds. `LARP_MAKE_FROM_FAST`, on.
- **Standing-table fast path** (6ccc959, simple form). `larp-gpu/src/draw.rs`:
  a standing list under the same counts, owing nothing, with no twin or
  byte view, is placed without lending or copying it. This is the same as
  `stand()`'s no-op path, whose `found` is empty after every bind. The
  expanded form needs vodka's Lasts refactor and was not taken.
  `LARP_STANDING_FAST`, on.
- **byte_views cache** (2d1dc51), narrower than vodka's. `draw.rs`: a byte
  view's single slot is taken again only for the same record, heap and
  class, under the same part, host list, live serial and counts, and only
  when `readable` called its memory steady. That is when a standing list
  would not look at its entry again either. Vodka keys by record for the
  whole list and skips `readable`, which can miss a barrier after a write.
  The cache is cleared with the single slots. `LARP_BYTE_VIEW_CACHE`, on.
- **`HostList::uses` MRU cache** (6ccc959). `larp-gpu/src/host.rs`: eight
  places (copy, states). The copy is zeroed before the states change, under
  the `named` lock, and read before and after the states, so torn pairs are
  never taken. It is cleared with `named`. It is not used for own copies,
  copy-back writes or diagnostics builds. `LARP_USES_MRU`, on.
- **Wave-batched `mips_send`** (0208882; #4404 map lookup). `host.rs`:
  textures are found by map, and the barriers of ops in a row go in one
  call. A copy within one texture is its own wave and its texture moves as
  before; vodka skipped its barriers. `LARP_MIPS_WAVES`, on (off: every op
  is its own wave, as before).
- **Heap gap** (2d1dc51, 43d60e8). `larp-gpu/src/heapfeed.rs`: the bridged gap
  goes from 512 to 2048 bytes and the bridged budget to 1 MiB, as vodka. This
  changes a default, as vodka did. `LARP_HEAP_GAP` (bytes; 512 is the old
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

Ported from vodka (skuza-oss/vodka, GPL-3.0-or-later) into `crates/larp-gpu`, for a tester's 8 GB NVIDIA card whose
textures stayed low or missing where vodka's did not (vodka is measured on an 8 GB card). Nothing lowers a texture or
a budget by card size; each behaviour has its own switch at vodka's default. Switches below are new unless said.

- **Native stream pool** (vodka's pager rework, its required-load and small-page fixes): `pager.rs`. The pager had
  lowered the title's whole streamed pool to the layer's share of the card (about a third of an 8 GB card); now
  only the ten category budgets are scaled and the title's native total stays, so required loads are not refused
  and retried. Small pages and blocks are counted against the budget before they are handed out, rolled back on a
  failure, and refused on an overflow. `LARP_STREAM_NATIVE_POOL`, default on (`0`: the old lowered total).
  Commit c8c753c, with vodka's tests adapted.
- **Views from the first filled level** (vodka's #764): `texevents.rs`, `texlevels.rs`, `texture.rs`,
  `descriptor.rs`, `host.rs`. A placed texture's views start at the first level whose bytes are mapped, watched
  for eight frames and remade when more arrive (no black up close while the finer levels stream).
  `LARP_FILLED_LEVELS`, default on. The drain remakes its views instead of mirroring them past an unchanged
  record (black squares after a drain): `LARP_DRAIN_REMAKE`, default on. Commit cecdeb3.
- **Size-segregated texture heaps** (vodka ed07de8, its 8 GB heaps): `d3d12ma/shim.cpp`, `texheap.rs`,
  `cardmem.rs`. Textures that are no targets go to pools by size (1 MiB or less, to 4 MiB, over 4 MiB), best fit;
  multisampled textures get their own heap; the largest heap is 32 MiB on a card under 10 GiB, 64 MiB otherwise.
  `LARP_TEX_POOLS`, default on (`0`: the pools as before); `LARP_TEX_BLOCK_MB` (8 to 256, unset) sets the heap
  size. Commit 16f412f.
- **Pipeline commit throttle** (vodka 5120b1b, its #129): `pipeline/make.rs`. During the menu's hold and the render
  phases' wait, workers past the first two wait before taking a pipeline while Windows' commit headroom is under
  4 GiB, until it is over 6 GiB. Read through this tree's `system_commit`, beside upstream #4499's drawn-pipeline
  guard (which stays). `LARP_PIPELINE_COMMIT_WAIT`, default on. Vodka's `LARP_PIPELINE_WORKERS` is read as a third
  name for the worker count, after `LARP_PRELOAD_THREADS` and `LARP_PRELOAD_CPU`. Commit 3d339d5.
- **Driver cache walk** (vodka's `drivercache.rs`): merged into ours from DropItLikeItsHot. Allocations skipped
  whole in a few queries, views under 4 MiB not asked their name, idle priority, a pause every 128 steps, each
  piece taken out only while its range is still the cache's view. Our switches and defaults stay. Commit ff509af.
- **Idle spare heap of card buffers** (vodka 4880fc4): `heaps.rs`, `host.rs` (one line in the sweep). On a card
  under 10 GiB at the layer's target, the 128 MiB spare card heap empty for five seconds is released.
  `LARP_SPARE_TRIM`, default on (vodka has no switch).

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
  `LARP_RESIDENCY_ALIAS_POOL` on, as our #4650 run on an 8 GB card measured the opposite. For a decision.

Needs a run on an 8 GB card: streaming in a dense area (native pool, required loads), close-ups for black or low
levels, VRAM use with the new heap pools, the pipeline preload on a PC with little commit headroom.

## 2026-12-10: vodka ports, features

Branch `port/vodka-features`. vodka (skuza-oss/vodka, GPL-3.0-or-later, by skuza) is a larp fork; its user-facing
features and stability fixes were compared with this tree by content. Each item below names the vodka commit and,
where vodka names one, the original author. Every new behaviour has its own switch at vodka's default.

- **Depth of field, dark screen edges, heat haze** (`depth_of_field` / `LARP_DEPTH_OF_FIELD`, `dark_edges` /
  `LARP_DARK_EDGES`, `heat_haze` / `LARP_HEAT_HAZE`; all on = the title's look; read once at the start). vodka
  16cf2f1 and c8f4ca2, which ported the strips from Darner (TrustNo1, v2026.12.04.01), which had them from VIda and
  ZiZc3's VI-Patch ("No Dark Edges"); gamingwithhomie/larp PR #591. New `larp-shader` `emit/postfx.rs` (whole, the
  header scrubbed) patches the console code before translation, only in programs of exactly the shape looked for and
  never in one with a code rule by hash; it is part of `sources()`, so the first start after this change translates
  every shader once again. `larp-gpu` `shader_cache.rs` reads the rows once at the first translation, sets the strips
  around each translation and keys only the changed programs apart (`postfx_key`); `pipeline.rs` keeps a stripped
  program's translation over its replacement (`shader_replace::has`). vodka's composite vignette strip is not wired:
  our `vignette` row stays the live `screenfx` one, and the dark edges row overlaps it (ours already neutralises the
  screen gradient with `vignette` off).
- **Aim and speed vignette** (`aim_vignette` / `LARP_AIM_VIGNETTE`, on; build 1.0.2.1 only). vodka 16cf2f1, after
  Darner's vi_patch (ZiZc3's VI-Patch by way of VIda). `larp-game` `hooks.rs` `AimVignette`, `apps/larp` `hooks.rs`
  `aim_vignette`: with the row off, the two `jne rel8` guards of the exposure spot meter's aiming and fast blocks
  become `jmp rel8` (both compared first, the first put back if the second fails). Nothing is patched at the default.
- **Draw distance, crowd and traffic** (`draw_scale` / `LARP_DRAW_SCALE`, `crowd_density` / `LARP_CROWD_DENSITY`,
  `traffic_density` / `LARP_TRAFFIC_DENSITY`; 100% = the title's own; live). vodka 225e47f, after larpcity/larp
  #2563. The draw scale writes `object_detail_distance` (vodka's `lod_scale`, renamed here), `grass_lod` and, below
  100%, the inverse of `small_cull_threshold` into the title's block, only where those fields are at the title's own
  (`larp-hle` `settings.rs`). Crowd and traffic: new `larp-hle` `population.rs` (whole) and five detours of the
  title's density getters (`larp-game` `Population`, `apps/larp` `hooks.rs` `population`) that multiply the returned
  `xmm0`; they are placed at every start (at 1.0 nothing changes) and a group not placed whole stays at 1.0. The
  getters' class names in vodka's comments were replaced by plain words.
- **20 FPS cap** (a `frame_rate` choice). vodka 968eb93, issue #144. No switch: one more value of an existing row.
- **Native / DLAA on Series S** answered as Quality, with one warning. vodka 5fc8088 by Dal Cerro Enzo (endcerro),
  vodka PR #46: the title asserts at a native render size on a Series S (`larp-gpu` `dlss.rs` `asked_scale`). No
  switch: it only keeps the title from its assert. Ultra Quality (0.77) and Native were already rows here, and 0.77
  was already told to NGX as MaxQuality (vodka c040410 / 0a58b07). vodka's menu hiding of Native on Series S is not
  ported: the row shows it, the layer answers Quality.
- **Stall stacks at the first report** (`LARP_STALL_STACKS_FIRST`, on; `0` = at the second, as before). vodka
  968eb93, issue #122: every thread's stack at 20 s without a frame, before the title's own 30 s watchdog ends the
  process (`larp-gpu` `stall.rs`).
- **RT-HOST notes on stdout** (`larp-shader` `emit/sites/plan.rs` `note`). vodka f12cd37, issue #42. No switch: a
  log line's stream. `plan.rs` is a scoped source, so only programs with ray-query sites translate again.
- **Display kept awake** (`LARP_KEEP_AWAKE`, on). vodka f12cd37, issue #96: `SetThreadExecutionState` (continuous,
  system and display required) from the start of the title to the end of `run` (`apps/larp` `run.rs`).
- **A destroyed window with no window of the title's ends the process** (`LARP_EXIT_ON_LOST_WINDOW`, on). vodka
  f12cd37, issue #121, adapted: vodka exits at once when the swap chain's window is gone; here the #1325 path (a
  new window of the title's takes the swap chain again) is kept, and only after 5 s with no visible window of the
  title's does the process end, with exit code 0 (`larp-gpu` `host.rs` `lost_window_ends`).

F1 rows: `depth_of_field`, `aim_vignette`, `dark_edges`, `heat_haze` in Display > Screen effects (after lens flares);
`draw_scale`, `crowd_density`, `traffic_density` in Graphics > Quality, new section `look.section.world_detail`
("Draw distance and population"). Strings in all nine locales.

Not ported:

- **Motion blur**: ours is already the title's own field (0x56C), as vodka's.
- **Simple F9 overlay** (vodka b957aa7, `LARP_PERF_OVERLAY=mini`): ours already cycles Off, Small, Medium with F9, and
  `mini`/`small` pick the small panel.
- **Borderless letterboxing** (vodka 2a14e27, SixEyedVixen, PR #22): already here (`planes.rs` `aspect_viewport`,
  `LARP_STRETCH`, the `+stretch` row).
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

- **libopus 1.5.2 and libdeflate 1.27, vendored** (682324b, from the Bandaid larp fork's Tier 1 CPU pack):
  `third-party/opus-1.5.2`, `third-party/libdeflate-1.27`, built offline with `cc` (already locked) by the new crates
  `larp-opus` and `larp-deflate`. The Opus decoder (`apu.rs` `Decoder`) uses libopus unless `LARP_OPUS=pure`
  (or `opus-pure`, `0`), with opus-pure kept as the fallback. The storage emulation's zlib (`dstorage.rs`
  `inflate_into`) uses libdeflate unless `LARP_INFLATE=zlib` (or `zlib-rs`, `0`). Tests compare each with the old
  path. What lies in the destination past a stream that ends short of it need not match: zlib-rs's fast copies write
  scratch there (the test found it). The decompressed bytes are the same, and the title's chunks fill the
  destination exactly.
- **Async Opus decoding and DSP convolution** (6afd6b4, LarpCity #3858; priorities from 43d60e8 and f57e5a4 v0.5.1):
  `LARP_AUDIO_ASYNC` (on unless `0`). The Opus commands run on 1 to 4 `larp-apu` threads, and a stream's commands
  all go to one thread, in order. Results are dequeued once done, and the event is re-signalled while signalled
  results are owed. The DSP's convolution blocks run on 1 or 2 `larp-dsp` threads, with the input copied when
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
  - `LARP_AUDIO_PRIORITY` (on): the XMA decoder thread runs at `TIME_CRITICAL` in MMCSS "Pro Audio" (avrt
    resolved at run time). An explicit `LARP_XMA_PRIORITY` still wins. With the switch off, the old default of
    above normal applies. **The effective default changes from above normal to time-critical.**
  - `LARP_AUDIO_BUFFER_MS` (60, max 500, `off`): the decoder decodes up to that much ahead, two frames per step,
    and the pass is bounded at 64 rounds. The title's read command refills the freed blocks from it at once, under
    the ring lock, with `try_lock` on the voice (it never waits).
  - `LARP_XMA_HOLD_MS` (50, max 1000, `off`): when the input runs dry, the voice is held warm. The title is told
    at once, and the partial block and decoder are kept until a refill or the timeout. A context with an overlap
    buffer still saves its carry and ends at once (ours; vodka has no carry).
  - `LARP_XMA_REFILL` (on): an ended voice goes on when refilled, which was already our behaviour. `0` keeps it
    ended.
  - Per-context voice buffers are pooled: made at context allocation, taken on enable, returned on disable.
- **Denormals and title priorities** (`placement.rs`):
  - `LARP_DENORMALS` (flush unless `keep`; b766927): FTZ+DAZ on `title_thread()`, on every title thread through
    a `CreateThread` start wrapper, and on the XMA decoder, `larp-apu` and `larp-dsp` threads.
  - New hook `SetThreadPriority` (a89d025 MiniXS #501, and f57e5a4 v0.5.1): title threads are capped by
    `LARP_TITLE_PRIORITY_MAX`, which defaults to `ABOVE_NORMAL` on 12 logical CPUs or fewer and to no cap above
    that; `off` disables it. `TIME_CRITICAL` (the title's mixer) is always kept. The cap has to come with the hook,
    since the TIME_CRITICAL fix lives in the hook.
  - New hook `SetProcessPriorityBoost` (b766927): Windows' wake boosts are kept unless `LARP_PRIORITY_BOOST=0` or
    `allow`.
- Not ported:
  - vodka's two XMA decoder workers. Out of this task's scope, and risky against our SLOT/DIRTY scheduler.
  - `LARP_ARENA_KEEP` (682324b), which is upload and heap work for another port.
  - XMA's two-level VLC and `quant_table()`, already in this tree.
  - vodka's reset of the read bit on a used-up input, which is not audio-crackle work.
- No NVIDIA gate: these are CPU-side audio fixes, not NVIDIA workarounds, so AMD and NVIDIA stay alike.

## 2026-12-10: upstream larp sync (main to 712074ef, the release lines' rc.4)

Checked against larpcity/larp (GPL-3.0-or-later) on 2026-12-10: `main` 712074ef ("test(core): keep crash report
facts reads nonblocking (#5714)"), `release/v1.3.1` 68ab8ca4 (tag `v1.3.1-rc.4`), `release/amd-v1.3.1` 2554c234
(tag `v1.3.1-amd-rc.4`). `release/arc-v1.3.1` (d9456f1c, Intel) and `release/linux-v1.3.1` (8e011c68) were not
taken: out of scope. rc.4 of both release lines is rc.3 plus a merge of dd35cab6, the forge's own `main` (its PRs
merged as "Merge pull request ..." from e221ce2a, not on GitHub's `main`); the NVIDIA line adds 68ab8ca4 on top.
Upstream's order was kept: GitHub `main` after d540178 first, then the forge PRs. Each was cherry-picked in a
scratch clone onto this tree's `nvidia/larp` and copied back file by file.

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
- #5573 allocators: upstream's thread-affine `home` beside this tree's `born` (`LARP_ALLOCATOR_TRIM`).
- #5616 insertq thunk: upstream's file whole; it replaces this tree's own fix of the same fault and no longer leaks
  a slot per fault once `TRIED` is full (the leak noted in the review above).
- #5646 shadow/watch: this tree's `sync_written_bounds`/`trim_found` kept before upstream's zero-alloc scan; both
  test sets kept; this tree's windows' copies (`Card` in the window path) get the new `has_dirty`/`has_sent` hints.
- #5660 wheel radial panels: beside this tree's wheel-phone switch; #3364's delivery uses the panels flag.
- #5653 `LARP_ALIAS_SHARE`: upstream's switch words, and this tree's `10` (by the budget) still means automatic.
- #5673 graphics queue lock: this tree's `send_ahead`/`send_held` kept, each submission under `with_queue`.
- #5690 streaming pressure: upstream runs it always; here it is behind `LARP_STREAM_PRESSURE` (off), as nothing may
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
- #3169 small copies packed: AMD only, upstream's default (`LARP_PACK_COPIES`).
- #1117 3840x1200: this tree's preload pass kept beside upstream's `uses_native_ultrawide`.
- #2577 4x deadline: in this tree's non-midframe branch; the midframe branch is as it was.
- #3606 quoted folder variables: `mods.rs` (MFG Unlocker) left out; `LARP_MFG_UNLOCKER_DLL` dropped from the doc's list.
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

New switches: `LARP_FSR_FG_VERSION` (unset: the newest provider, falling back), `LARP_WHEEL_RADIAL_PANELS` (off),
`LARP_PACK_COPIES` (on for an AMD card under a 10 GB budget on Windows, as upstream), `LARP_STREAM_PRESSURE` (off;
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
  0fa0a1fc, 381ef164, 41d94341, 6d7fe774, 8e5d070d) compile `rt_count`'s u252 atomics only with `LARP_RT_COUNTS`
  defined; vodka measured 6d7fe774 at 0.43 ms a frame on average with them and under 0.1 ms without. Switch:
  **`LARP_RT_COUNTS=1` at build time** (`apps/larp/build.rs` `build_defines`, default off as vodka has no way to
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
  `crates/larp-gpu/src/shader_replace.rs` (`NATIVE`, `native_allowed`) uses them on an NVIDIA host only; larp on
  AMD keeps the translation for those programs. Switch: **`LARP_NATIVE_REPLACE`**, default on (vodka ships them);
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
  out.
- vodka's `precise` stripping (d582f18; `#define P` emptied in 6871d6e4, 926c46ba, a10179ab, whose only change it
  was).

Next RC (not finished in time, nothing of them in this branch):

- **#2806 shadow-mask atlas layout** (vodka 6640001 "from community larp", refined in efcd2ae): the atlas byte as
  `round(63 sqrt(v)) << 2 | min(class, 3)` in seven replacements (96ccb14e, 0e64f14f, 002e93a6, 07c93bfb,
  dbdbf362, b1eb5db3, c0782359) and two `by_hash/code.rs` patches of the translated writers e6ac855a4cddb16d and
  eb9a057a81d18c42, with vodka's `tests/shadow_atlas.rs`. The shader half alone would mix two layouts, so none of
  it is in. It may be the cause of the RT local-shadow blocks on NVIDIA; needs an in-game check.
- **191ecaed66eea3b1** (efcd2ae): the tile list as `RWBuffer<uint>` with an atomic OR for the tile mark. Rests on
  the UAV view being R32_UINT, and vodka changed larp-gpu's typed-buffer atomics at the same time; not checked.
- **larp-shader passes**: `meshexact`, `interphigh`, `f16native`, OceanDrive's `fold_simple_diamonds`, 4-lane
  descriptor loads, the Sprint 1-8 / #3145 DXIL passes (vodka's `opt.rs` is 13,130 lines against this tree's
  3,878; a three-way merge leaves 40 conflicts), and `narrow_raw_loads` with PR #142's RTX 50 fix (968eb93).
- **Ray tracing**: `PREFER_FAST_TRACE` / `LARP_RT_FAST_TRACE` with vodka's fix #66 (f12cd37, top-level queries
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
  the engine's crash log of the last two minutes (larp's `larp\data\*\crashes.log`, Mudskipper's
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
