# Credits

Mudskipper is made by **Mud** and **Cmac**. It stands on a great deal of other people's work. This page lists the projects it builds on, the forks it carries work from, and the libraries it ships, so that each author can see what was taken and under which licence.

Where code was taken, the commit that brought it in names the source commit and its author, and some places in the code name the project in a comment. The record for the CMAC Engine up to 22 December 2026, change by change, is in [docs/where-the-code-came-from.md](docs/where-the-code-came-from.md); what came later is in the dated sections below.

**The CMAC Engine**, the engine every card plays, is built on **larp** (GPL-3.0-or-later), with work carried from the forks below. The name is ours; the source, its authors and its licence are larp's, and every file taken from it keeps its notices. Since 2026-12-12 its folder (`nvidia/cmac`), its crates (`cmac-*`), its program (`cmac.exe`) and its switches (`CMAC_*`) carry the CMAC name too; each upstream sync first runs `cargo xtask engine-names` on the upstream checkout, so its changes still meet ours file for file, and the credits stay as they are.

If something of yours is here and is credited wrongly, or not at all, please open an issue: we will fix it.

## The start of play (2026-12-22)

- The CMAC Engine's fix for the stutter at the start of play adapts [vodka v0.8.1](https://github.com/skuza-oss/vodka/releases/tag/v0.8.1) (`da4549a`), GPL-3.0-or-later, by skuza and the vodka contributors. From `crates/larp-gpu/src/pipeline/make.rs`: the bounded wait that keeps drawn pipelines queued while memory is short (`preload_delay`), the memory check at each admission near the floor (`RetentionChecks::allows`), the fresh reading after the driver's cache is trimmed, and the rule for when the game's own thread makes a pipeline itself. From `crates/larp-gpu/src/drivercache.rs`: the startup warm-map of the driver's shader cache (`needs_probe`, `compile_probe`, `warm_at_startup`; vodka commit `a40d8cf`) and its tests, with the indirect clamp's pipeline made on the same thread for a cache in more than one file (vodka commit `0a38d9b`, #4984, credit @fromthemoonx). CMAC sets guarded pipelines aside instead of stopping its workers, compiles the probe at every start, and runs it beside its own wait for the pipelines kept back.

## Launcher: Ready Check (2026-12-18)

- The Ready Check page follows the System page of [vodka 0.7.7](https://github.com/skuza-oss/vodka) (`launcher/src/pages/system.ts`, `launcher/src-tauri/src/pcsetup.rs`, `platform/windows/checks.rs`, `platform/windows/pagefile.rs`), GPL-3.0-or-later, by skuza and the vodka contributors: its checks and their wording, the passed checks folded away, the settings for the card's video memory, and its runtime list (`runtimes.rs`, `runtimePlan.ts`) with each package's source, SHA-256 pins and size limits. The code is the launcher's own Rust, drawn in its own kit.

## NVIDIA performance trials of 2026-12-15

- Rev 6 (2026-12-15) adapts the vodka contributors' proposed [sampler walk #2932](https://github.com/skuza-oss/vodka/pull/2932) at `c3d550d`, [pipeline state reuse #2946](https://github.com/skuza-oss/vodka/pull/2946) at `1f4f058` and [RT allocator #2954](https://github.com/skuza-oss/vodka/pull/2954) at `afaf7be`, including allocator tests. The optional two-buffer Streamline marker trial follows [vodka v0.7.5](https://github.com/skuza-oss/vodka/tree/926b76cb0a931daeb6f8bf04cd99907f4ff2f1cf). GPL-3.0-or-later.
- Rev 6 (2026-12-15) adapts the [LarpCity contributors' Reflex work](https://git.larpcity.xyz/larpcity/larp) from #6897 at `4499cc0`, including NVAPI and Streamline report handling, serialization and tests. The native timing option builds on #6864. GPL-3.0-or-later.
- Rev 9 (2026-12-16) adapts [vodka v0.7.5](https://github.com/skuza-oss/vodka/tree/926b76cb0a931daeb6f8bf04cd99907f4ff2f1cf) (GPL-3.0-or-later). Its `list/thin.rs` informed required-work priority, recording handoff, waiting and tests. The eligible early-depth pass follows `emit/shader.rs` and `emit/bitcode/opt.rs`. The mesh and pixel linking draws on `pipeline/host.rs` and `emit` in the same project. After testing the floating-point settings in `emit/mod.rs`, the trial limits the additional multiply-add contraction to eligible color writes. The optional local shadow reads follow `shaders/replace/trace_shadow_rays.hlsli`, including LarpCity #3765 through recompdev/tequila `94e3ef88`. The checked transfer of prepared constant locations uses Mudskipper's own table layout.
- Rev 8 (2026-12-15) also uses the vodka contributors' proposed [private lighting viewport and phase synchronization #3051](https://github.com/skuza-oss/vodka/pull/3051) at `4328c11`, [bounded recording lookahead #3164](https://github.com/skuza-oss/vodka/pull/3164) at `2451093`, [inline root constants #3165](https://github.com/skuza-oss/vodka/pull/3165) at `09e66e0` and [discard simplification #2512](https://github.com/skuza-oss/vodka/pull/2512) at `c109b7e` (GPL-3.0-or-later). The additional GI binding layout follows the v0.7.5 sidecars for `940c2635dc1312f4`. Compact copies, checked fill joins, their tests and priority ordering draw on v0.7.5 `host.rs` and `list/thin.rs`.
- Rev 8 (2026-12-15) adapts the [vodka v0.7.5 recording scheduler](https://github.com/skuza-oss/vodka/blob/926b76cb0a931daeb6f8bf04cd99907f4ff2f1cf/apps/larp/src/subrender.rs) and its tests, originally from larp-more-better and larp-frontier (GPL-3.0-or-later). This includes dependency-aware worker selection, dynamic weights, phase splitting, thread priority and the installation checks. The same release informs the compact submission metadata and indirect lighting work.
- Rev 7 (2026-12-15) adapts [vodka v0.7.5](https://github.com/skuza-oss/vodka/tree/926b76cb0a931daeb6f8bf04cd99907f4ff2f1cf) tiled lighting, signature checks, lazy submission actions and split targets. GI descriptor selection draws on the two upstream binding maps and the Whiskey v0.1.1 precedent via vodka. CMAC keeps a separate direct-draw pipeline and packs validated slot indices into spare root constants. GPL-3.0-or-later.
- Rev 7 (2026-12-15) adapts [vodka #1703](https://github.com/skuza-oss/vodka/pull/1703) at `50929d9`, `1d57b5b` and `4ea394e` to avoid redundant CPU image copies and recheck late slices. Grouped detiling extends the earlier vodka `682ed12` and LarpCity #5479 work. GPL-3.0-or-later.
- Rev 6 (2026-12-15) took inspiration from the [Yotikz v2.9](https://github.com/Kosko4578/yotikz/releases/tag/v2.9) contributors' use of GPU upload heaps at `1c2450f`. CMAC pairs an immutable input interval with each leased detile output and retains its own budget and fence handling. No Yotikz code was copied for this experiment.
- Rev 5 adapts the already-bound and ready pipeline checks from vodka v0.7.5 (`926b76c`, `pipeline.rs` and `pipeline/make.rs`). The vertex range and reusable root constant storage follow the separate proposed change [#2924](https://github.com/skuza-oss/vodka/pull/2924) at `c69e54e`. Credit to the vodka contributors, GPL-3.0-or-later.
- Rev 5 adapts [Kovak](https://github.com/Diegodevcpp/Kovak/commit/ce270e953e236e55c973d536e885c6efb2694314) `ce270e9` for the optional atomic buffer descriptor index, differential tests and inline barrier groups. Its `9bc3709` supplied the scratch creation guard. Credit to the Kovak contributors, GPL-3.0-or-later. The range allocator and per-range fence holds are specific to CMAC.
- Rev 5 adapts [LarpCity](https://git.larpcity.xyz/larpcity/larp) #101 (`641c812`) for constant ownership, #103 (`1d24bd6`) for presentation flags and frame generation cleanup and #6864 for optional Reflex marker placement. Credit to the LarpCity contributors, GPL-3.0-or-later.
- Rev 5 adapts MiniXS v2.2.1 (`4265fff`, #695) for submission storage and diagnostic sampling of old standing descriptors. Release decisions stay with CMAC. Credit to MiniXS contributors, GPL-3.0-or-later.
- Rev 5 takes inspiration from [Velox](https://github.com/fourgdata/velox/commit/0c53ff720e45ec7a8b79e68e75c8d1c4953e745a) #6316 for combining adjacent texture ranges within a single call. Credit to Velox contributors, GPL-3.0-or-later. CMAC keeps each synchronization and access mask unchanged.
- Rev 4 also adapts the [texture readback check](https://github.com/skuza-oss/vodka/blob/v0.7.5/crates/larp-gpu/src/copyback/buffers.rs#L442-L453) and [whole-submission handling](https://github.com/skuza-oss/vodka/blob/v0.7.5/crates/larp-gpu/src/host/sendprep.rs#L506-L520) from CUWF via vodka [#1048](https://github.com/skuza-oss/vodka/pull/1048), GPL-3.0-or-later. CMAC keeps its frame generation notification.
- Rev 4 adapts the [earlier worker notification](https://github.com/skuza-oss/vodka/blob/v0.7.5/crates/larp-gpu/src/list/thin.rs#L1149-L1160) and [instance batching and build-level dependencies](https://github.com/skuza-oss/vodka/blob/v0.7.5/crates/larp-gpu/src/rt.rs#L5342-L5398) from vodka v0.7.5 and its contributors, GPL-3.0-or-later. CMAC checks actual array ranges and retains destination hazards across scratch-only waits. The measured split controller and same-frame best fit policy are local experiments.

- [vodka v0.7.5](https://github.com/skuza-oss/vodka/releases/tag/v0.7.5) and its contributors, GPL-3.0-or-later. The optional worker priority and descriptor waits adapt `24c529a`, `a99e7d9` and `4d323f0`. The frame-based scratch comparison adapts `8ae22b0` at CMAC's original pool size. [PR #2874](https://github.com/skuza-oss/vodka/pull/2874) at `2ba0378` supplied the shared catalogue index idea and missing-shader case. CMAC shares its own binary keys only after validating the seed.
- [LarpCity #6894](https://git.larpcity.xyz/larpcity/larp/pulls/6894) at `ed28be4`, GPL-3.0-or-later. CMAC adapts the DLSS feature size check for changes of output resolution. The pre-exposure check was already here.
- Kovak 0.8.0 and Tequila 0.2.0 contributors, GPL-3.0-or-later. The optional largest-first batch order follows Kovak's adaptation of Tequila. CMAC retains the original submission slots and reuses the existing queue for promotion.

## The engines Mudskipper is built on

| Project | Licence | What it is here |
|---|---|---|
| **larp** by larpcity and its contributors (its own forge: [git.larpcity.xyz/larpcity/larp](https://git.larpcity.xyz/larpcity/larp); mirror: [github.com/larpcity/larp](https://github.com/larpcity/larp); earlier at gamingwithhomie/larp) | GPL-3.0-or-later | The engine every card plays. `nvidia/cmac` is our copy of it, kept in step with its main branch, its release lines for NVIDIA and AMD, and selected pull requests from its forge. We call our build the **CMAC Engine**. In 1.3.1 AMD cards could also play its AMD release line (`release/amd-v1.3.1`) as it ships, copied into this tree with our menus added and packed with the files of its official Windows AMD package; that went before 1.4, and AMD cards played Mudskipper's own engine until 2.2. |
| **VIctory** by Marvisak and its contributors | GPL-3.0-or-later | Where Mudskipper's own engine for AMD cards came from (retired on 2026-12-22): the loader, the runtime services, the Direct3D 12 back end and the shader recompiler. |
| **fxceless/victory-fork** and the people whose pull requests it carries | GPL-3.0-or-later | The fork this line of work started from. Neither it nor VIctory is online any more; their credit and licence stay here. |

## Forks and projects we carry work from

Each of these is a project in its own right. We took the parts named here, kept their authors' names with them, and put most behind a switch so a player can turn any one off.

| Project | Licence | What we took |
|---|---|---|
| **[vodka](https://github.com/skuza-oss/vodka)** by skuza and its contributors | GPL-3.0-or-later | Much of the CMAC Engine's speed and comfort work: frame pacing and submission in pieces; faster copies, descriptor and fed-heap paths; texture memory handling for 8 GB cards; the audio work; screen-effect toggles and world sliders; ray-tracing shader work and the shadow-atlas layout; deferred command lists and the cap on pipeline workers in play; explicit VSync; the game's reactive mask handed to DLSS (by Antigravity), AMD's RCAS and CAS sharpening of DLSS's picture (FidelityFX's algorithms, MIT, as vodka wrote them) and the mip bias that follows the upscaler's render size; the replacement-shader safeguard; the shader translator's optimiser passes (joined buffer reads, select and barrier folding, exact 16-bit rounding, mesh output counts and more); and, for the launcher, the ideas of PC checks, a components list, a console, update checks and plain crash messages. |
| **[MiniXS](https://github.com/Androtim/MiniXS)** by Androtim and its contributors | GPL-3.0-or-later | Memory work (the allocator's tuning, the guarded free, letting translations' host code go, the alias pool packer, tight texture alignment), the striped write watch, save retries on a locked file, the storage workers' priority, mouse-wheel scope zoom, Xbox trigger rumble through SDL, and fixes reviewed and carried from its releases. |
| **[larp-amd](https://github.com/iceboerg00/larp-amd)** by iceboerg00 and its contributors | GPL-3.0-or-later | larp on AMD cards: Radeon workarounds and fixes carried into the CMAC Engine on AMD and, by its own developer's hand, into Mudskipper's own AMD engine, which was retired on 2026-12-22. |
| **[Darner](https://github.com/tyr0nsur/Darner)** by tyr0nsur | GPL-3.0-or-later | NVIDIA speed work and the lighting stand-in used where ray tracing is off. |
| **[Kelvaroq](https://github.com/iamdarshg/kelvaroq)** by iamdarshg | GPL-3.0 | Its measured memory findings, carried into the CMAC Engine (2026-12-12, each behind a switch of its own, on by default since that evening): a new card copy of a buffer asks only whether the card has room, a page-pool mapping Windows will not commit whole is committed in pieces, and idle placed textures age by time as well as by frames. Its host RAM floor came earlier by way of larp. |
| **GIMZZY** (GimzzyLarpSrc) | GPL-3.0-or-later | The audio suite (decode-ahead, pooled buffers, mixer priority, denormal flushing), sending a submission as it is prepared, and the placement mover. |
| **DropItLikeItsHot** | GPL-3.0-or-later | Trimming the driver's shader cache from the working set, waiting in full for culling pipelines, and denormal handling. |
| **OceanDrive** | GPL-3.0-or-later | Shader translator work carried by vodka, and the merge of a barrier call's same-sync global barriers (by way of vodka v0.6.0, 2026-12-11). |
| **wizardslop** | GPL-3.0-or-later | Folding the engine's own sends into the title's submission. |
| **rison1337**, **Xmarc** and **recompdev** (tequila) | GPL-3.0-or-later | The shoreline's blue-fringe fix, the hitch line and the translator threads' priority, by way of vodka v0.6.0 (2026-12-11). |
| **[VI-Ultrawide](https://github.com/outcome/VI-Ultrawide)** by outcome | MIT | The ultrawide edits, built in as an option that is off by default. |
| **[larp-weather-fix](https://github.com/sov87/larp-weather-fix)** by sov87 | as stated in its repository | Read beside upstream's own weather fix, which is the one we ship. |
| **[DexNom/VIctory](https://github.com/DexNom/VIctory)** | GPL-3.0-or-later | Ray tracing fixes, cube gradients, sparse textures, the title profile and the PC FidelityFX bridge (Mudskipper's engine). |
| **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**, with work by romainhedouin | GPL-3.0-or-later | The ambient light idea and pipeline workers (Mudskipper's engine). |
| **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)** | GPL-3.0-or-later | Fixes carried into Mudskipper's engine. |
| **[myokex/victory-amd](https://github.com/myokex/victory-amd)**, with Spexivus, joroyt, tightfall and Joshua Odom | GPL-3.0-or-later | The guard over every view of a page, and reads into title memory (Mudskipper's engine). |
| **Geckomacabre** and **cxy0072019-sketch** | GPL-3.0-or-later | The texture read-back. |
| **Praisser** | GPL-3.0-or-later | Letting translations' host code go after the start, by way of MiniXS. |
| **VIda**, **VI-Patch**, **Boxon** and the other community builds the projects above credit | as each states | Fixes that reached us through the forks above, under their authors' names. |

Many single fixes come from pull requests on larp's forge. Their authors are named with each fix in the [port notes](docs/where-the-code-came-from.md).

**[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only) was read to learn how the same title behaves under another layer. No code of it is here.

## Libraries shipped with Mudskipper

| Library | Licence | Where |
|---|---|---|
| **AMD FidelityFX SDK** 2.4.0 (FSR upscaling and frame generation) | MIT | `apps/mudskipper/bin/fidelityfx-2.4.0/`, AMD's signed files, unchanged |
| **NVIDIA Image Scaling SDK** 1.0.3 | MIT | `nvidia/cmac/crates/cmac-gpu/src/nis/` |
| **D3D12 Memory Allocator** by AMD GPUOpen | MIT | `nvidia/cmac/crates/cmac-gpu/d3d12ma/`; its free-list search carries a fix from AMD's **VulkanMemoryAllocator** (MIT, 59734bb, by way of LarpCity #3700; 2026-12-12) |
| **libopus** 1.5.2 by Xiph.Org and contributors | BSD 3-Clause | `nvidia/cmac/third-party/opus-1.5.2/` |
| **libdeflate** 1.27 by Eric Biggers | MIT | `nvidia/cmac/third-party/libdeflate-1.27/` (Mudskipper's retired AMD engine built it too, 2026-12-13 to 2026-12-22) |
| **mimalloc** 3 by Microsoft | MIT | built from the `libmimalloc-sys` crate's copy (`Cargo.lock`): the CMAC Engine's allocator for Rust's blocks (and Mudskipper's retired AMD engine's, 2026-12-13 to 2026-12-22) |
| **SDL** 3 | zlib | packed with the CMAC Engine for PlayStation controllers |
| **DirectX Agility SDK** by Microsoft | Microsoft's licence for it | packed with the CMAC Engine |
| **Visual C++ runtime** (`msvcp140.dll`, `vcruntime140.dll`, `vcruntime140_1.dll`) by Microsoft | Microsoft's licence for Visual Studio's redistributable files | packed in the release's `mudskipper.exe` from Visual Studio's own folder (Microsoft's unmodified files), used only where Windows lacks them; not in this repository |
| **Intel XeSS** 3.0.2 (XeSS frame generation: `libxess.dll`, `libxess_fg.dll`, `libxell.dll`) by Intel | Intel Simplified Software License | packed in the release's `mudskipper.exe` from an `xess` folder (Intel's unmodified files and its `LICENSE.txt`, which is unpacked with them); not in this repository |
| The Rust crates named in `Cargo.lock` | each crate's own (mostly MIT or Apache-2.0) | built in |

Each library's licence text is kept beside its files.

## Not shipped

**NVIDIA DLSS and Streamline** are NVIDIA's. Their files are not in this repository and are never downloaded. The release's `mudskipper.exe` carries NVIDIA's DLSS and Streamline runtime files with their licence texts, under NVIDIA's licence for them; a build made from this repository has them only if you add your own copy (a `dlss` folder, see [Build it yourself](docs/building.md#the-three-folders-that-are-not-here)).

**The game** is not here in any form, and never will be. See [docs/asset-policy.md](docs/asset-policy.md).

## Music

The launcher's **opening tune**, played until the end of 2026, was made by **m3dw1g**.

## Tools

The **DirectX Shader Compiler** builds the replacement shaders.

## Thanks

To every tester who sent a log, and to everyone whose fixes we carry.

## Licence

Mudskipper is free software under [GPL-3.0-or-later](LICENSE), as larp and VIctory are. The files that licence does not cover are named in [docs/asset-policy.md](docs/asset-policy.md).

## Local 1.6 trial · 2026-12-17

- vodka v0.7.7 (6a4f304a73eb96a7ba3504a956ec93f4d6527614, GPL-3.0-or-later). The GPU work adapts staged and transient table caching, stripe snapshots and flat bundle reuse (draw.rs, descriptor.rs), dedicated RT slabs, prebuilt BLAS compaction (including upstream 0d66ded8f507), spare trimming and driver warming (heaps.rs, rt.rs, host.rs and drivercache.rs). The launcher follows the preparation and discovery code, graphics-presets.ts and the runtime catalog in runtimes.rs. The trial uses its own device, cache and submission lifetimes.
- Tequila (49973e7f50b6cb96efb03f3d2658d59bf44b4f96). Reference for heap feedback waits, hybrid worker policy and pipeline residency. This port retains its own wake and retirement rules.
- VISE 1.2.0 (bfa75e3b29f73e7f7b43ed05271ce52b6970d03d, MIT; c7dbaae95db574380e746c29ef195404c1e40a88 before 2026-12-28). The mod menu uses the documented core runtime API. Since 2026-12-18 the launcher carries the stock kit (`apps/mudskipper/build.rs` `vise_pack`), since 2026-12-28 with its script library, and installs it with the upstream licence notices for the core, ViceHook, Dear ImGui, Lua and Luau in `VISE\notices`. It replaces our own F11 mod menu, removed from both engines.
- vodka v0.7.7's Mods and Saves pages (`launcher/src/pages/mods.ts`, `pages/saves.ts`, `src-tauri/src/mods.rs`, `src-tauri/src/save_import.rs`; GPL-3.0-or-later) are followed section by section in `apps/mudskipper/src/launcher/window/library.rs` (2026-12-18).
- The component catalog also references the Menyoo DX12 and Online 4.3.1 release packages. These separate, optional downloads are not bundled code.
- The optional Discord presence client uses the public discord-rpc protocol (MIT). It sends the activity and elapsed time to a locally running client.
- DarlingLucia 2.4.9 inspired the small card heap comparison. CMAC checks the active adapter before choosing a heap size.
- The CMAC Engine's animated F1 menu (2026-12-22, `nvidia/cmac/crates/cmac-hle/src/settings/sheet.rs`): inspiration: LARP More Better v0.8.1's in-game panel (the gliding focus outline and its spring, the tab highlight, the opening, the Live / Restart marks, the toast and the frame-rate pill); no code copied.
- The second pass of the CMAC Engine's F1 menu (2026-12-22, `cmac-hle/src/settings/sheet.rs`, `settings/look/more.rs`, `cmac-gpu/src/overlay/stage.rs`, `spring.rs` and `glide.rs`): after LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later), `crates/larp-ingame-ui/src/shell.rs`, `paint.rs` and `input.rs`: the drawer that pulls out of the screen's edge on a spring (its stiffness and damping), the blurred picture behind it, a click outside that closes it, the row under the pointer lit, the search over every page, the banner of what waits for a restart with "later", the way back from a change, the frame rate in the header, the hold-to-repeat times and the line at the start that names the keys. Written anew for this engine; no code copied. The second drawer with a row's details, the way back from every change, the search's marked letters and the drawing on the card are Mudskipper's own.

## Launcher revamp · 2026-12-18

- vodka v0.7.7 (GPL-3.0-or-later). Home's compact updater (version, check, the new version with Install, the download's progress, restart and retry) and the Play settings menu beside PLAY (prepare and play, play now, play without mods, mods) follow vodka's launcher updater and launch menu. Both call Mudskipper's own updater and start paths.
## Launcher Settings page · 2026-12-18

- vodka v0.7.7 launcher (skuza-oss/vodka, GPL-3.0-or-later). The Settings page follows its layout: groups that open and close with a summary and a count of changes, the search over every setting, the changed settings with a reset for one, a group or all, and the video memory meter. The Advanced and Experimental rows map vodka's fields onto CMAC's own switches and the in-game menu's settings. The graphics presets were transcribed earlier (2026-12-17).

## In-game settings · 2026-12-18

- The F1 settings audit used vodka v0.7.7 (6a4f304a73eb96a7ba3504a956ec93f4d6527614, GPL-3.0-or-later), particularly the F10 categories and control choices in `settings/menu.rs`. Mudskipper draws its own panel and uses its own settings and input handlers.
- The same version's `larp-game/src/settings.rs` and `larp-hle/src/settings.rs` supplied the first-person field of view steps, panel sizes and stick settings. The input adaptations draw on `mouselook.rs`, `modules/gameinput/sticks.rs`, `modules/gameinput/mnk.rs` and `settings/menu.rs` for gameplay detection, stick response, aim sensitivity and sprint timing.
- The free-roam rain option adapts vodka's `apps/larp/src/rain.rs` and `larp-game/src/hooks.rs` through the existing weather update. This follows upstream work #2326 and #1652 (GPL-3.0-or-later), based on Larp Universal Rain Fix (MIT). The performance alert thresholds come from vodka's `larp-gpu/src/overlay/advisor.rs` and use Mudskipper's measurements.

## Photo Mode pictures and black bars · 2026-12-22

- vodka `0baee1c` (skuza-oss/vodka, GPL-3.0-or-later). Photo Mode pictures saved as full-size PNG files follow its `crates/larp-gpu/src/capture/photo.rs`, `capture.rs` and `crates/larp-hle/src/modules/display.rs` with their tests, the work of itzdaimy ([#1756](https://github.com/skuza-oss/vodka/pull/1756)). The row pitch of phone photos at sizes that are not 16:9 follows its `apps/larp/src/copyback.rs` and `copyback/buffers.rs` with their tests, after Aintor's [vodka-rdna #118](https://github.com/VGLALALA/vodka-rdna/pull/118). The bound on cube and cube array views (six whole faces) follows its `crates/larp-gpu/src/descriptor/host.rs` with its test. The pictures folder's row on the launcher's Saves page is Mudskipper's own.
- vodka `a5c12d3` (GPL-3.0-or-later), by weedude12 ([#340](https://github.com/skuza-oss/vodka/pull/340)). The option that removes the black bars of cutscenes and the idle camera (`CMAC_NO_LETTERBOX`, off by default) follows its `apps/larp/src/hooks.rs`, its tests and its launcher's texts. The patch was found by DriveLab (codefloe.com/eswrg1243124srg/DriveLab, MIT).

## Optional components · 2026-12-19

- vodka v0.7.7 (skuza-oss/vodka, 6a4f304a73eb96a7ba3504a956ec93f4d6527614, GPL-3.0-or-later), `crates/larp-gpu/src/streamline.rs` and `dlssfg.rs` and the launcher's `process/runtimes.rs`. CMAC's loading of the third-party MFG Unlocker (its residency, its first-start menu marked seen, Streamline's most lifted while it is loaded, kept apart from DLSS INT8's frame generation) and of the community DLSS INT8 runtime for RTX 20 and 30 cards (its modes, its settings file and its load before NGX or Streamline start) follow vodka's `load_mfg_unlocker`, `mfg_unlocker_loaded`, `mark_mfg_menu_seen` and `load_dlss_int8`. The MFG Unlocker (dashdogy/MFG-Unlocker) and the DLSS INT8 runtime (sdli1995/dlssg_for_sm86) are separate downloads from their own releases, installed by Ready Check where a player asks, and are not bundled.

## Streamed textures · 2026-12-22

- vodka `65c272d` (skuza-oss/vodka, in v0.8.0 and v0.8.1, GPL-3.0-or-later), "Repair incomplete streamed textures on a complete 2D read", a port of **Htaie**'s skuza-oss/vodka#4020. CMAC's `read_levels` and `record_pieces` in `cmac-gpu/src/mips.rs` and the tests in `mips/repair_tests.rs` follow its `crates/larp-gpu/src/mips.rs` and `mips/allocation_tests.rs`: a read that holds a texture's whole image rebuilds a texture that lacked pieces instead of copying the gap on (`CMAC_FULL_READ_REPAIR`, on).
- vodka `8ae22b0` (skuza-oss/vodka, v0.7.3, GPL-3.0-or-later), `crates/larp-gpu/src/detile_gpu.rs`, its `prepare`: the check of the card detile shader's stores against the footprint that is reserved and copied, before any scratch is taken. CMAC's `stores_fit` in `cmac-gpu/src/detile_gpu.rs`, with CMAC's own test; a piece it declines is detiled by the CPU as before. (The counts of what became of the card detile's pieces, `detile_gpu/tally.rs`, and the texture a drain left a copy out of, `Hosted::left_out`, are CMAC's own.)
- vodka `82200c5` (v0.8.0 and v0.8.1, GPL-3.0-or-later) and larp-more-better v0.8.1 (`82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/cardmem.rs`: the 150 calm frames after which the streaming pressure gives texture detail back, in place of 450, and larp-more-better's bound of a 12 GiB budget from which it asks them with nothing else. CMAC's `lower_frames` in `cmac-gpu/src/cardmem.rs`, with tests re-fitted from both (`CMAC_STREAM_PRESSURE_CALM`; only with `CMAC_STREAM_PRESSURE` on).

## DLSS 5 controls · 2026-12-22

- vodka (skuza-oss/vodka, GPL-3.0-or-later) `10616aa`, "Port live DLSS 5 Neural Rendering controls", by skuza after **amazedturnip** (vodka #2531), with `e061d58` for the pass count a card can afford. CMAC's `cmac-gpu/src/dlss/nr.rs` and `nr/shader.hlsl`, the eight settings in `cmac-game/src/settings.rs` and `cmac-hle/src/settings.rs`, their F1 rows and the launcher's rows follow its passes, style, strength, detail, local tone, skin detail, auto mask and preset, with its tests. vodka's video memory advisor is not in CMAC: the figures a pass is counted by stand beside the presenter.
- vodka `92f2070`, ported there from **rdj415** (vodka #4710): the folders DLSS 5 holds open above its model are shared for writing, so files in them can still be saved while it runs (vodka's atomic settings saves could not). vodka `ac7cda8`, from **mfolofy** (vodka #3219): NVIDIA's signed model is run directly on an RTX 50 card where NGX does not offer the feature. Both are in `cmac-gpu/src/dlss/nr/runtime.rs` and `runtime/direct.rs`, with their tests. GPL-3.0-or-later.

## DualSense trigger settings · 2026-12-22

- [LARP More Better](https://github.com/larp-more-better/larp-more-better) v0.8.1 (`82a3657af3d76bd4daaa305663344a59ff32d8b5`, GPL-3.0-or-later), `crates/larp-hle/src/modules/gameinput/playstation.rs` and `ps5_trigger.rs`. Its PS5 adaptive-trigger path (the title's own effects read by a hook and sent to a DualSense on USB and Bluetooth) was already the CMAC Engine's, by way of larp and vodka. Taken now, with tests of our own: the off choice of its "DualSense trigger rumble" setting (`TriggerRumble::Off`, here `CMAC_DS_TRIGGER_RUMBLE=0`) and a trigger strength in percent (`Intensity::Percent`, here `CMAC_DS_TRIGGER_STRENGTH=0` to `100`). The switch over the engine's own pull resistance (`CMAC_DS_TRIGGER_PULL`) is CMAC's own.

## DLSS Ray Reconstruction · 2026-12-22

- vodka v0.8.1 (skuza-oss/vodka, GPL-3.0-or-later), `crates/larp-gpu/src/rr.rs`, `rr/convert.rs` and `rr/gbuffer.rs`. CMAC's optional DLSS Ray Reconstruction (`cmac-gpu/src/rr.rs` and `rr/`, `CMAC_RR`, off by default) follows them since 2026-12-19: the G-buffer watch, the conversion of the title's targets into NVIDIA's guides and the fallback to DLSS Super Resolution, with their tests.
- vodka `2c10381` (GPL-3.0-or-later), `draw.rs` (`observe_rr_dispatch`, `probe_view_words`, `resolve_table_resource`) and `indirect.rs` (`PipelineFlags`). The two hooks that give DLSS the camera and the specular hit distance from two of the title's compute passes (`cmac-gpu/src/draw.rs`, `rr.rs` `Roles`) follow them, with the test of the flags.
- vodka's later Ray Reconstruction fixes (all GPL-3.0-or-later), with their tests: `5f2120c` (the G-buffer bindings of the newest fresh frame kept on a camera cut, `rr/gbuffer.rs` `camera_cut`); `2d46a58` and `72a165b` (the title's transparency mask joined with its reactive mask into the bias mask, `rr/convert.rs` and `dlss.rs`, with the mask's state handling adapted there from ZerefDragnee1l's LarpCity #1558); `02b49c4` (the test of the specular decode); `6e0cddb` (the conversion thread's stack); `07f9db8`, adapted there from larp-more-better v0.8.0 `b72e757d06` (GPL-3.0-or-later), and `fed3bf9` (preset E in place of F on NVIDIA drivers before 580.00, the driver's version shared with DLSS 5). Ray Reconstruction counted in the opt-in `CMAC_UPSCALER_ROOM` follows vodka v0.8.1's `cardmem.rs` `upscaler_on`.

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, `a7faaf5` and `f00685b`), `crates/larp-gpu/src/rr/water.rs`, `rr/convert.rs`, `rr.rs` and `draw.rs`: the water's own surface in Ray Reconstruction's guides, with its tests (`cmac-gpu/src/rr/water.rs`, `rr/convert.rs`; `CMAC_RR_WATER`, on unless `0`, as there). The idea is LARP More Better's water guide, as vodka's file says.

- LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/rrhit.rs` (its snapshot ported there from rickestrickster/larp v1.3.0-rr-release, GPL-3.0-or-later), `rrdecode.rs`, `dlss/mask_combine.rs` and `dlss.rs` (`resolve_exposure_contract`, `gpu_camera_matrices`): the reflections' hit distance copied at the title's temporal resolve, its sign and its misses decoded and the mean taken over the same surface alone; the sky told by the depth; the guard that keeps the bias mask to lone glints; the colour without values that are none; no exposure of its own for Ray Reconstruction; and the camera's shape from its projection (`cmac-gpu/src/rr/hit.rs`, `rr/convert.rs`, `rr.rs`, `dlss.rs`; 2026-12-22).

## Weather names in the log · 2026-12-22

- LARP More Better v0.8.1 (commit `82a3657`, GPL-3.0-or-later), `crates/larp-weather/src/brain.rs`: its list of the game's weather type names (`GAME_TYPE_NAMES`), which that project ported from **Beer** 0.13.0 by **Foxhound** (GPL-3.0-or-later as that port states it). CMAC's `cmac-hle/src/weather/names.rs` has the list so that the log's lines about the weather name a type instead of giving its hash. Varied weather itself came later, see the entry on it below.
- vodka `2c10381` (skuza-oss/vodka, GPL-3.0-or-later), `apps/larp/src/rain.rs`: the rain option's lines for a hook that could not be placed and for a rain type the game shows no rain for follow the ones it has.

## F3 performance card · 2026-12-22

- [LARP More Better](https://github.com/larp-more-better/larp-more-better) v0.8.1 (GPL-3.0-or-later). The NVIDIA engine's F3 card (`cmac-gpu/src/overlay/card.rs`) is inspired by its "Classic Detailed" performance HUD: the order of the card, the line graph of frame times with guide lines and marked spikes, the tags of what runs, the video memory bar's 85 % and 93 % steps and the dot of the frame generation line. Ideas and measurements only, no code copied: the painter, the colours and every figure's measurement are Mudskipper's own.
- The second pass of the F3 card (2026-12-22, `cmac-gpu/src/overlay/card.rs`, `glide.rs`) takes from the same version (`82a3657`), `crates/larp-ingame-ui/src/paint.rs`: a graph drawn at every present, the size that grows on a spring, the specs in the display and the place in the middle of the top. No code copied; the large panel's "limited by" line and its spread of frame times are Mudskipper's own.

## Ray tracing guards and Crisp · 2026-12-22

- LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later), `crates/larp-hle/src/rtultra.rs` ("RT Ultra: native tuning and correctness guards for the title's ray-traced reflections, global illumination, and local shadows") with its tests; that file names no source of its own. CMAC's `cmac-hle/src/rtguards.rs` follows its always-on guards (`CMAC_RT_GUARDS`, on unless `0`): the ultra preset's five degenerate reflection vectors and the six live ones made finite, the reflection upscale switch held at the build's value below ultra global illumination, and tile pointers held twice cleared before the reflections' teardown. The "Ray tracing quality" row (Off, Auto, Crisp, Max, Raw, RR; `CMAC_RT_QUALITY`, off by default) in F1 and the launcher follows its row of that name. The checks against the title's own instructions before anything is placed are CMAC's.
- The same file, its Ultra GI layer: the "Ultra ray-traced lighting" row (`CMAC_RT_GI_ULTRA`, its `LARP_RT_GI_ULTRA`) with the pixels between light probes (`CMAC_RT_Q3_PROBES`, its `LARP_RT_Q3_PROBES`) and the finer light probes with its warning about interior mirrors (`CMAC_RT_PROBE_ATLAS_32`, its `LARP_RT_PROBE_ATLAS_32`), and with it the other half of the reflection upscale guard (full-resolution reflections at ultra) and its frame update hook. All off by default, as there.
- The same file, its experimental layer: the "Experimental ray tracing" row (`CMAC_RT_EXPERIMENTAL`, its `LARP_RT_EXPERIMENTAL`), off by default.
- The same file, the reflection denoiser that follows DLSS Ray Reconstruction and gives the title's own values back when it stops: the "Reflection cleaning with Ray Reconstruction" row (`CMAC_RR_DENOISER`, its `LARP_RR_DENOISER`), the game's own by default.
- `crates/larp-hle/src/settings.rs` (`clamp_gi_ultra`): ultra global illumination held at high while the Ultra GI layer is off, which it always does; here the "Use high instead of plain ultra lighting" row (`CMAC_RT_GI_ULTRA_HOLD`), off by default.
- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), `apps/larp/src/gi_ultra.rs` (`951d032`): full-detail reflections (`CMAC_FULL_REFLECTIONS`, its `LARP_FULL_REFLECTIONS`), off by default; the switches were found by Beer and came by way of larp-more-better and @freyandere (#5090). The reflection ranges of the game's own ultra level there are after aqu1nex (VODKA #533), Nerr/larp-nerr `f73e22b` and sov87's larp-rt-ultra.
- vodka v0.9.0 `f00685b` (@man4red, #5188 and #5189): reflections stay whole and the probe buffers shrink again after ultra global illumination is left (`CMAC_RT_ULTRA_FIXES`, on unless `0`). In `cmac-hle/src/rtguards.rs`, in the same hook as the guards; giving the lists their own objects back before the teardown is CMAC's.

## LARP More Better's remaining parts · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later). CMAC's `cmac-hle/src/water_order.rs` and `cmac-hle/src/hairshadow.rs` are its `crates/larp-hle/src/water_order.rs` and `apps/larp/src/hair.rs` with their tests (its five `loom` model tests are left out: that crate is not a dependency here). The background frame rate cap (`cmac-gpu/src/frame.rs`, `CMAC_UNFOCUSED_FPS`) and the projection-only camera for frame generation (`cmac-gpu/src/dlssfg.rs`, `CMAC_FG_CAMERA`) follow its `LARP_UNFOCUSED_FPS` and `LARP_FG_CAMERA`; its `synced` camera is not taken. `apps/cmac/src/title_opt.rs` is its `apps/larp/src/title_opt.rs` with its tests: five small patches of the title's own processor work, on as there; the two parts it leaves off itself are not taken. `apps/cmac/src/spinfix.rs` is `LARP_TTAS_SPINFIX` of its `apps/larp/src/hooks.rs` with its tests: the title's lock, job queue and frame heap without their hot spots. `cmac-gpu/src/shadow/wide_small.rs` is its `crates/larp-gpu/src/shadow/wide_small.rs` with its tests: helper threads woken by the size of the work. `cmac-gpu/src/mips.rs` makes streamed textures ahead of the submission as its `LARP_MIPS_PRECREATE` does. `cmac-hle/src/joinwake.rs` is its `crates/larp-hle/src/joinwake.rs` with its tests: job workers woken when the main thread starts to wait. `apps/cmac/src/structure_pool.rs` is `ultra_plus_structures` of its `apps/larp/src/hooks.rs`. `apps/cmac/src/tree_quality.rs` with `tree_keys.rs` is its `apps/larp/src/run/tree_quality.rs` with its tests: tree quality high and ultra without missing trees. `crates/cmac-hle/src/modules/placement/roles.rs` (the title's threads by their part of a frame) and `dstorage/low_io.rs` (bulk reads at low I/O priority) are parts of its `placement.rs` and `dstorage.rs`; the first is on there and off here until it is measured on this engine (`CMAC_THREAD_ROLES=1`, the launcher's "Frame threads first" row). `cmac-hle/src/modules/dstorage.rs` and `dsp/convolution.rs` answer an idle storage question without a lock and skip silent reverb as its `LARP_DSTORAGE_FAST_EMPTY_PROBE` and `LARP_DSP_SILENCE_SKIP` do. `cmac-hle/src/crashguard.rs` and `cmac-hle/src/recguard.rs` are its files of those names with their tests: a child object that is gone is skipped, and a record list is trimmed before its 16-bit size wraps in a long session. The rows "Background frame rate", "16x anisotropic filtering", "Hair shadows in the sun" and "Frame generation camera" are its rows; the 16x filtering behind that row is CMAC's own from before.

## Beer RR (Raw Reflections) and the More Better presets · 2026-12-22

- Beer RR by Beer, as credited by larp-more-better. LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later). The "Beer RR (Raw Reflections)" row in F1 and the launcher, its check at the start (`cmac-hle/src/settings/beer_rr.rs`, from `crates/larp-hle/src/settings/boot.rs`) and the launcher's one-click "Beer RR (Crisp Reflections)" (from `launcher/apps/larp-launcher/src/gui/beer_rr.rs`). Off by default.
- The five graphics presets PS5 Pro, Series X, Series S, Low Spec 8 GB and High-End PC with their values (`crates/mudskipper-menu/src/lmb_presets.rs`, from `crates/larp-settings-core/src/presets.rs`). Not carried: what CMAC has no row for, listed as `NOT_CARRIED` in that file.

## Achievements · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later). The idea of an achievements summary on the launcher's start screen, near Play, is its Home trophies pill (`launcher/apps/larp-launcher/src/gui/achievements_view.rs`, `paint_home_trophy_pill`). Mudskipper's card on the Play page is drawn and counted by its own code (`apps/mudskipper/src/launcher/window/achievements.rs`, `page_home.rs`) from the file the NVIDIA engine already keeps (`nvidia/cmac/crates/cmac-hle/src/achievements.rs`, from LarpCity #3313 at `2566fff2` by zorde23 with vanya890, GPL-3.0-or-later). None of LARP More Better's code is in the card.
- LARP More Better v0.8.1 (`82a3657af3d76bd4daaa305663344a59ff32d8b5`, GPL-3.0-or-later), `crates/larp-hle/src/achievements/catalog.rs`: the table of the game's 54 achievements with their scores, steps and which are secret, the entry for having them all, and the English names and descriptions, which that file calls clean-room English summaries: they are LARP More Better's words, not the game's. The table is `crates/mudskipper-menu/src/achievements.rs`, the words are the `achievement.*` texts in `locales/`; the translations into the other eight languages are Mudskipper's. The defaults of the pop-up, its sound and the progress notes, and the 4.5 seconds a pop-up stays, are its as well (`crates/larp-hle/src/achievements/`). The rule of what is announced, the store, the badges, the sound, the pop-up, the browser in the F1 menu and the launcher's page are Mudskipper's own code and drawings.

## Add to Steam · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, GPL-3.0-or-later), `launcher/apps/larp-launcher/src/steam_shortcut.rs` with its tests, and `steam_roots` in `launcher/apps/larp-launcher/src/discover.rs`. The launcher's "Add to Steam" (Settings > Launcher > Steam library, `apps/mudskipper/src/launcher/steam.rs`) follows it: where Steam and its users are found, the strict reading of `shortcuts.vdf`, the new entry's fields and its id, nothing written while Steam runs, and the list replaced in one step. Mudskipper's own are that no entry already in the list is written again, the one backup kept beside the list, and the choice of the Steam user who signed in last.

## Falling rain and varied weather · 2026-12-22

- vodka `17b0a51` and `7e11294` (skuza-oss/vodka, GPL-3.0-or-later, by skuzadev, v0.7.4), as they stand in LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later): the scoped buffer barriers around a copy on the card of bytes shaders wrote (`cmac-gpu/src/barriers.rs`, `card_copy_before` and `card_copy_after`), without which the weather's particle count could be read as zero and the falling rain was not drawn.
- The raw views made over a typed view's bytes where a program reads or writes them raw (`descriptor/host.rs` `raw_twin`, `descriptor/stage.rs`, `draw/promoted.rs`) are CMAC's own: one per staged view, reaching as far as the typed view it stands in for. The idea of showing such a stage a raw view is vodka's (skuza-oss/vodka, GPL-3.0-or-later, by skuzadev, `17b0a51`, `raw_reinterpreted` and `HostViewKey::Raw` in `crates/larp-gpu/src/draw.rs`); LARP More Better v0.8.1 has no such views.
- LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later), `crates/larp-weather` and the choice in `apps/larp/src/weather.rs`, which that project ported from **Beer** 0.13.0 by **Foxhound** (`crates/beer-weather`, GPL-3.0-or-later as that port states it): varied weather, `cmac-hle/src/weather/varied.rs` and its folder.
- vodka `6cbc42c` (skuza-oss/vodka, GPL-3.0-or-later, by skuzadev, "Enable free-roam Rain Fix by default and preserve launcher and F10 overrides"), as LARP More Better has it too: the rain fix (`rain_fix`, `cmac-hle/src/weather/rain.rs`) is on where nothing is chosen, and a saved or chosen Off still turns it off.

## Sharpening without the copy · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), commit `94e8ede` ("sprint6(gpu): maintenance list coalescing, RT TLAS/barrier reuse, depth-twin skip, and zero-copy NIS sharpen", already in 0.7.7), `crates/larp-gpu/src/sharpen.rs` (`prepare_dlss_target`, `record_from`). The NVIDIA engine's `CMAC_SHARPEN_DIRECT` (`nvidia/cmac/crates/cmac-gpu/src/sharpen.rs`, off by default) follows it: DLSS writes a texture of the layer's and the sharpening pass reads that and writes the output, with no copy of the whole output. Mudskipper's own are the switch, the copy kept beside it, the check that DLSS writes the whole output, and the fall back to the copy when the texture cannot be made.

## Mouse, map keys and controllers · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), with their tests: `ff08ad6` and `e9debac`, `crates/larp-hle/src/mouselook.rs` (the raw mouse taken back after an overlay let go of it, its #4069 and #4921, credit @Gaetarra; `cmac-hle/src/modules/gameinput/mouse/raw_owner.rs` and `raw_thread.rs`); `c9d12af` (a turned wheel drops the presses still waiting); `a2442c8` (a new key press takes the map back from the mouse, its #4179, credit @HombaGay420); `ed4f9fb` (the key labels MB4, MB5 and Bksp, its #4944); `b9378de` (a PlayStation stick at rest reads exactly 0); and the second try of a trigger release a DualSense refused (`playstation.rs`).

## Small safety changes from vodka v0.9.0 · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), `crates/larp-gpu/src/pipeline/created.rs`, commit `4a770ce` (#4686). CMAC's key files, its guard list and its sampler list (`cmac-gpu/src/pipeline/created.rs`, `guard.rs`, `static_samplers.rs`) accept an editor's UTF-8 mark at the start, and one damaged byte loses one key instead of the file, with the test.
- vodka v0.9.0, `crates/larp-gpu/src/host.rs` (`LARP_D3D12_BG_MODE`), commit `15449c1` (#1176), and the warning about RivaTuner Statistics Server with DLSS frame generation, commit `e0a1e09` (#4897). CMAC's `cmac-gpu/src/driverwork.rs` follows both, asked once before the world appears.
- vodka v0.9.0, `crates/larp-gpu/src/streamline.rs` (`LARP_SL_PRELOAD`), commit `e64bf0c`, which that project took from larp-more-better v0.8.0 (`b72e757d06`, GPL-3.0-or-later). CMAC's `start_skipped` in `cmac-gpu/src/streamline.rs` and its call in `slfg.rs` follow it, with another default: a game run always starts Streamline.
- vodka v0.9.0, `crates/larp-gpu/src/cache_gc.rs` and the kept manifests of `pipeline/manifest.rs`. CMAC's `cmac-gpu/src/cache_gc.rs` and `pipeline/manifest/kept.rs` follow their rules (only files a dropped list named, only after some days unused, only outside play); the code is CMAC's own, and the clean-up is off unless asked for.
- vodka v0.9.0, `crates/larp-gpu/src/barriers.rs`, commit `09726bb` (#4719 by @manustik): split barrier halves are kept beside a full barrier also with `CMAC_BARRIER_MERGE=0`.

## Texture sharpness, 16x filtering, sharpening and DLSS 5 cards · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later) `951d032`, `crates/larp-gpu/src/sampler.rs`, `mip_bias.rs` and `pipeline/samplers.rs`: the game's own texture sharpness under an upscaler as a choice (sharp, soft or off, `CMAC_SECONDARY_MIP_BIAS`), the rule that a second bias never adds to it, and 16x anisotropic filtering for the samplers that filter that way (`CMAC_ANISO`), with their tests. CMAC's `cmac-gpu/src/sampler.rs` and `pipeline/samplers.rs`. From `e4cf540`, vodka's port of **akaydesu**'s skuza-oss/vodka#4160, only the test: CMAC already told comparison samplers by their filter.
- vodka `34dcd53` (GPL-3.0-or-later), `crates/larp-gpu/src/sharpen.rs` and `fsr.rs`: the sharpening pass's curve for HDR pictures, which keeps light above a value of about 5,000 that the older one cut (`CMAC_SHARPEN_BRIGHT_LIGHT`), and NVIDIA's NIS filter behind AMD FSR in place of FSR's own sharpening where it is chosen by name.
- vodka `25f7ef9` (GPL-3.0-or-later), `crates/larp-gpu/src/fsr.rs`, there from **VGLALALA**'s larpcity/larp #3606: FSR's inputs are looked up before any of them changes state, and every one is put back whatever becomes of the dispatch.
- vodka `9bb1350`, from **ripsnortntear** (skuza-oss/vodka#3200), and `15449c1`, from **HombaGay420** (skuza-oss/vodka#3790), GPL-3.0-or-later, `crates/larp-gpu/src/dlss/nr/runtime.rs`: the 48 and 72 GB RTX PRO 5000 Blackwell cards are known to DLSS 5, and an RTX 40 card with the MFG Unlocker loaded keeps it at 2x frame generation, which the card makes by itself.

## vodka 0.9.0: streamed memory, placed textures, texture reads · 2026-12-22

- vodka v0.9.0 ([skuza-oss/vodka](https://github.com/skuza-oss/vodka), GPL-3.0-or-later). The NVIDIA engine's streamed memory stays committed across reuse and gives itself back when memory is short (`a288e6c`, `105418f`, on the warm pool adapted there from ExzoTikStyle's larpcity/larp#6758; `cmac-gpu/src/pager.rs`, `commit.rs`).
- vodka v0.9.0 `136d72f`, `dd7dc80`, `8df4d24` and `7fa4e93` (its #4053), adapted there from tequila ([recompdev/tequila](https://github.com/recompdev/tequila), GPL-3.0) `49973e7`: a texture made for a view leaves its address with its memory, view slots wait for queued submissions, texture changes leave kept buffer lookups alone (`cmac-gpu/src/resource.rs`, `texevents.rs`, `descriptor/stage.rs`).
- vodka v0.9.0 `949b759`, `ab92a48`, `9606f07`, `3245c5d` (adapted there from Nik1313132's #4678), `0c08d94` and `7d50450` (adapted there from Davery239's #3592): the order of one address's texture reads and the undo of a dropped read (`cmac-gpu/src/texevents.rs`).

## Streaming while driving · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later). No plain zlib results written to the decoded-result store during play (`fd610c0`, `8bb6d89`, `crates/larp-hle/src/modules/dstorage/store.rs`).
- vodka v0.9.0: the last reads before a status entry the title waits for go first, and a raised worker is lowered outside the lock (`8c99259`, `ab92a48`, `c4a8763`, `crates/larp-hle/src/modules/dstorage.rs`).
- vodka v0.9.0: read and inflate buffers used again (`eaee8e6`, `105418f`, `dstorage/scratch.rs`, `dstorage/inflate_cache.rs`), a queue's enqueues under a lock of their own and the staging floor by installed memory (vodka 0.7.7, `dstorage.rs`).
- vodka v0.9.0: the padded depth of thin 3D mips (`25f7ef9`, `crates/larp-formats/src/texture.rs`).

## Engine fixes and guards of vodka 0.9.0 · 2026-12-22

[vodka](https://github.com/skuza-oss/vodka) v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), with its tests:

- `crates/larp-loader/src/crash.rs`: a crash record written in one piece from fixed buffers, the reports of heap corruption and of a stack overflow (`098ee80`, #4641, `de18274`, #5111). In `cmac-loader/src/crash.rs`. Leaving the player's folders out of the report (`scrub.rs`) is CMAC's own.
- `crates/larp-hle/src/modules/xasync.rs`: a null task queue handle refused (`8f6d27d`, #5061).
- `crates/larp-hle/src/modules/xmem.rs`: old memory reservations forgotten when their place is used again (`3d4510e`, which names larp-more-better v0.8.0 `b72e757d06`).
- `crates/larp-hle/src/modules/placement.rs`: the hint when Windows refuses the audio priority (`220fbdc`, #3208), the wake boost by title thread (`3ae4688`, `243ce9b`) and the audio threads' processors.
- `crates/larp-hle/src/runtime.rs`: the process kept at full speed when its window is covered.
- `crates/larp-hle/src/modules/kernel.rs`: every line of the title's debug output named as the title's.
- `crates/larp-loader/src/frame_batch_take.rs` and `apps/larp/src/batch_contexts.rs`: the counters, warnings and switches of the frame batches' recovery and pool (`7ed0c86`; @switchboy #1428, @BigBungus1234 #3402, @notgoodatstocks #4882).
- `crates/larp-gpu/src/host.rs` `apply_background_mode`: the driver's background work on shaders turned off (#1176), opt-in.
- `apps/larp/src/hooks.rs` and `hooks/watchdog_table.rs`, `crates/larp-loader/src/stacks.rs`: the title's lock and table guards and the report of a stalled lookup (`ee6a282`, #4766, #1889), opt-in; the instance list guard (`f87f5a6`; @0-afk620 #2700, @sanleesam #3217), opt-in.
- `crates/larp-loader/src/parachute_guard.rs`: the parachute mission's guard, opt-in.
- `apps/larp/src/heap_events.rs`: transient pages told apart by generation, and the second send of a retired one left out, opt-in (`db5ab17`, `a165752`).
- `crates/larp-hle/src/modules/dstorage.rs`: the smaller worker pool on up to 16 threads (`6d7f053`; @Koaio #3318, @andrewpozdnakov7-jpg, @Finesse9x #4268) and the decoded blocks given back while memory is short (`7d3ebbb`; @JamesCicada #1675), both opt-in.
- `apps/larp/src/run.rs` `apply_denoiser_patches` and `crates/larp-game/src/lib.rs`: the title's own denoisers taken out, opt-in.

## Beer RR: the sibling shader translations · 2026-12-22

- **Beer RR by Beer, as credited by larp-more-better.** LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-shader/src/emit/by_hash/rr_raw.rs` and `emit/lower/rr_raw.rs` with their tests (`tests/rr_raw_siblings.rs`), and `host_shader_rr_raw` of `crates/larp-gpu/src/shader_cache.rs` with its test. CMAC's two translators (`cmac-shader` and `larp-shader`) make the same second translations of five of the title's reflection programs, with the same instructions changed, beside the stock ones. CMAC's own are the markers that keep the siblings' code out of every stock translation's key, and the tests that hold the stock translations to what they were.
- vodka v0.7.7 (skuza-oss/vodka, GPL-3.0-or-later), `crates/larp-shader/src/emit/by_hash/code.rs`, `lds_bytes.rs` and `idle_lds_reads.rs`: "Full-resolution reflections (temporal resolves and spatial filters) by zeldapkmn, LarpCity #5225. Backported by MarkPorohnja in VODKA #902." CMAC's own translator (`cmac-shader`, `emit/by_hash/full_res.rs`) has them since 2026-12-22, for the modes that trace the reflections at the screen's resolution alone.
- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), `599d6c4`, `crates/larp-shader/src/emit/by_hash/local_wave_body.rs` and its use in `emit/lower.rs`, after motixo's PR #1850 by way of recompdev/tequila `49973e7` (GPL-3.0): the sampling body of three shadow mask programs runs in each half of a console wave for itself. In both of CMAC's translators (`emit/by_hash/local_wave_body.rs`, `emit/lower/local_wave_body.rs`), switched by `CMAC_LOCAL_WAVE_BODY`.
- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), `d43fc84`, `crates/larp-shader/src/emit/by_hash/wide_tiles.rs`, `src/wide_tiles.rs`, `tests/wide_tile_replacements.rs` and the lines it changed in sixteen shaders of `shaders/replace`: "Ported from @challi1337's #3916, adapted from fablinoo/kelvaroq (GPL-3.0-or-later)." Lighting tiles past pixel 4,096 keep the sun. In both of CMAC's translators and in the sixteen shaders, switched together by `CMAC_WIDE_TILES`.

## Beer RR · 2026-12-22

- Beer RR by Beer, as credited by larp-more-better: LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/rrraw/hit.rs`, `rrraw/distance.rs`, the parts of `rrhit.rs` they need (that file is itself ported from rickestrickster/larp v1.3.0-rr-release, GPL-3.0-or-later, `crates/larp-gpu/src/dlssrr.rs` `snapshot_hit_distance`) and `QueueFence` with the work behind a list's signal in `host.rs`, all with their tests. In CMAC (`cmac-gpu/src/rrraw/`, `rrhit.rs`, `host.rs`) they give DLSS Ray Reconstruction the reflections' hit distance straight from the ray trace. CMAC's own is that everything the pass needs is made before the world appears. Off by default.

## Beer RR, water and glass guides · 2026-12-22

- Beer RR by **Beer**, as credited by [LARP More Better](https://github.com/larp-more-better/larp-more-better) v0.8.1 (`82a3657af3d76bd4daaa305663344a59ff32d8b5`, GPL-3.0-or-later): the water and glass guide layers, `crates/larp-gpu/src/rrraw/guides/` (`mod.rs`, `surfaces.rs`, `water.rs`, `glass.rs`, `specular_motion.rs`), with their tests. CMAC's `cmac-gpu/src/rrraw/guides/` has the shaders as they are there. The parts of `list/thin.rs`, `host.rs`, `resource.rs` and `barriers.rs` that keep a surface with its command list until the frame's evaluate reads it follow the same release. The way onto CMAC's own guide textures (`rr.rs` `gather_raw` and `raw_targets`, `rr/convert.rs` `hit_target`) is CMAC's.

## Beer RR: the raw reflection chain · 2026-12-22

- **Beer RR by Beer, as credited by larp-more-better.** LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later): `crates/larp-gpu/src/rrraw.rs`, `rrraw/state.rs` and `rrraw/indirect.rs` with their tests, and the calls into them from `draw.rs`, `dlss.rs`, `dlssfg.rs`, `pipeline.rs`, `pipeline/host.rs`, `pipeline/dual.rs`, `barriers.rs`, `shadow.rs`, `resource.rs`, `rt.rs`, `cardmem.rs` and `host.rs`. CMAC's own are the preparation before the world (every pass and every sibling pipeline, or a stock run), the sibling as a pipeline of its own (`cmac-gpu/src/pipeline/raw.rs`), and the stand-down where LARP More Better ends the program.

## Beer RR (Raw Reflections): the title's side · 2026-12-22

- Beer RR by Beer, as credited by larp-more-better. LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit `82a3657`, GPL-3.0-or-later), `crates/larp-hle/src/rrtitle.rs` with its tests, the `rrtitle` calls of its `settings.rs`, `apps/larp/src/run.rs` and `apps/larp/src/hooks.rs`, and the part of `crates/larp-loader/src/tls.rs` that gives a rewritten TLS load its first bytes back for a comparison, with its tests. CMAC's `cmac-hle/src/rrtitle.rs` is that file: the seven places in the game's code that Beer changed, the seven that are only compared, the start-up gate, the undo and the test forms `hooks` and `full` (`CMAC_RR_RAW`, `CMAC_RR_RAW_TITLE`, on by default). CMAC's own are the stand-down, which gives the game its own reflections back before its world starts, the loader's `exchange_code` for it, and that the loader finds the rewritten loads again when asked instead of copying the game's code at every start.

## A third shader translator · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657af3d76bd4daaa305663344a59ff32d8b5`, GPL-3.0-or-later), its translator `crates/larp-shader` whole with its tests, and how its own layer drives it (`crates/larp-gpu/src/host.rs`, `pipeline.rs`, `pipeline/cs_canon.rs`, `shader_cache.rs`). The NVIDIA engine has it as `nvidia/cmac/crates/lmb-shader`, chosen by `CMAC_SHADER_TRANSLATOR=lmb081` (Settings > Advanced, or F1's Shader translator) and off otherwise. The crate names its own sources in each file's header, larp's and vodka's contributors among them.

## Ray tracing: the savings in recording structure builds · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit `82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/rt/opt.rs` with its tests and its calls from `rt.rs`: the memo of a structure's sizes by the shape of its description (`CMAC_OPT_RT_PREBUILD_MEMO`), a rebuilt structure's place taken from its record (`CMAC_OPT_RT_KEPT_PLACE`), a description read from title memory once (`CMAC_OPT_RT_ONE_READ`), and the per-thread memory of a warning said (`CMAC_OPT_RT_SAID_LOCAL`). In `nvidia/cmac/crates/cmac-gpu/src/rt/opt.rs`.

## LARP More Better's small savings in the path of a draw · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit `82a3657`, GPL-3.0-or-later): the kept fed heap uploads (`crates/larp-gpu/src/heapfeed/keep.rs`), the shared large copy (`heapfeed/fastcopy.rs`), the 64 places of a list's held copies and the constants filled once a list (`host.rs`), and the borrowed fed heap copy (`draw.rs`), with their tests. CMAC's are in `nvidia/cmac/crates/cmac-gpu/src/heapfeed/keep.rs`, `heapfeed/fastcopy.rs`, `host/heldlately.rs`, `draw/constants_once.rs` and `draw/held.rs`; CMAC's own are the cut of one large write into pieces, the stamp that ends a kept constants answer, and the switches' names.

- **vodka v0.9.0's quick look at a staged view and its pipeline flags.** vodka v0.9.0 (skuza-oss/vodka, tag at `e71f45a`, GPL-3.0-or-later): `crates/larp-gpu/src/descriptor/stage.rs`, commit ed4d78b (`Entry::publish`, `detach` and `snapshot`, `quick_meta`, `probe_or_take`), and `crates/larp-gpu/src/indirect.rs`, commit 59c056f (`PipelineFlags`). In CMAC: `cmac-gpu/src/descriptor/stage/quickmeta.rs` and `cmac-gpu/src/indirect/flags.rs` (2026-12-22).
- **vodka v0.9.0's views and root arguments of a draw.** vodka v0.9.0 (skuza-oss/vodka, tag at `e71f45a`, GPL-3.0-or-later): `crates/larp-gpu/src/draw.rs` and `descriptor/host.rs`, commits b28b04a and 3edc3b2 (`HostViewKey`), e3f5a2c (the records of a bind read once), 3d1091f (promoted views replayed by their content), 8385a72 (the vertex slots reset) and 5be1e92 (`BufferLayout`). In CMAC: `cmac-gpu/src/draw/hostviews.rs`, `cmac-gpu/src/draw/replay.rs`, `draw/promoted.rs` and `descriptor/host.rs`. CMAC's own is that a replay stands on the list's kept answers and is void when one of them is dropped (2026-12-22).
- **vodka v0.9.0's draw path.** vodka v0.9.0 (skuza-oss/vodka, tag at `e71f45a`, GPL-3.0-or-later): `crates/larp-gpu/src/draw.rs`, `descriptor.rs` and `descriptor/stage.rs`, commits 8c3a92e, 5d661a0, d1bcdd2, 4a50ea7, e0a93bd, 28f8fff, 7a81222, a597aec, ed4d78b and fcdd0d9, with their tests. In CMAC: `cmac-gpu/src/draw/stream.rs` and `cmac-gpu/src/descriptor/stripes.rs`. CMAC's own is that a change of host copies asks the staged memo's record afresh and takes that answer (2026-12-22).

## vodka's opt-in experiments · 2026-12-22

- [vodka](https://github.com/skuza-oss/vodka) v0.9.0 (`e71f45a`, GPL-3.0-or-later), each with its tests: `safecopy.rs` `sse2_cutoff` (`16e2d10`, `CMAC_SAFECOPY_SSE2_CUTOFF`); `indirect.rs` and `draw.rs` of `ffcd228`, the parts an indirect dispatch needs (`CMAC_INDIRECT_ADAPTIVE_SPLIT`), and of `8ad9591` and `5da65a1`, the shared argument clamp (`CMAC_CLAMP_HOIST`); `rt.rs`, what a frame compacts of the prebuilt structures (`07bf934`, `b79e623`, `CMAC_RT_COMPACT_MOST`) and the barriers that name their buffers (`CMAC_RT_SCOPED_BARRIERS`).
- vodka v0.9.0 `b9378de`, itself adapted from [tequila](https://github.com/recompdev/tequila) v0.3.0 (`49973e7`, GPL-3.0): Reflex's markers go in pairs and only while the mode is on. CMAC tells a frame of an earlier time by its number (`reflex/activation.rs`, `CMAC_REFLEX_PAIRED_MARKS`).

## The game's job workers' sleep and wake · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later): `apps/larp/src/hooks.rs` (`LARP_JOB_FUTEX`: the wake, the sleep and `mod worker_events`), `apps/larp/src/thread_policy.rs` and the count of the render half in `crates/larp-core/src/phase.rs`, all with their tests, and the longer list of kept answers of `crates/larp-gpu/src/shadow.rs` (`LARP_LOCK_SHARD`). In CMAC `apps/cmac/src/jobsleep.rs` with `jobsleep/`, and `cmac-gpu/src/shadow.rs`. On by default (`CMAC_JOB_FUTEX`, `CMAC_LOCK_SHARD`). CMAC's own are the short sleep of one worker of each pool, the comparison of the game's bytes before anything is written, the way back when only one place can be changed, and the counts of sleeps that ended by their time limit.

## DLSS Super Resolution beside Ray Reconstruction · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, `e71f45a`, GPL-3.0-or-later), `crates/larp-gpu/src/dlss.rs` (the preset by mode and card, the brief hold of the last picture, the standby and when it is let go; with Tequila `94e3ef8` and Xmarc / @recompdev as vodka credits them), `rr.rs` and `sharpen.rs` (the plain upscale of menu frames, `167cc7d`; the sharpening textures let go, `15449c1`, PR #3741 by @NebulaeTUT), `overlay/advisor.rs` (the card's generation), `dlssfg.rs` (the reserved count) and `drivercache.rs` (the `auto` rule, `e55a8b2`; a moved cache folder, #3816 by @HombaGay420), with their tests: CMAC's `cmac-gpu/src/dlss/keep.rs`, `dlss/autopreset.rs`, `rr.rs`, `sharpen.rs`, `slfg.rs` and `drivercache.rs`. CMAC's own are that the plain upscale is made before the world shows, and the film of water on wet roads for Ray Reconstruction with raw reflections.

## Card memory as one budget: vodka v0.9.0 and LARP More Better v0.8.1 · 2026-12-22

- A card memory budget of zero is "not known" (`CMAC_BUDGET_ZERO_UNKNOWN`, on): vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), commit `7b6aca2` (#4378, #4381), `crates/larp-gpu/src/cardmem.rs` (`pressure_figures`, `cached_tight_budget`), and LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit `82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/cardmem.rs` (`tight_budget`). In `nvidia/cmac/crates/cmac-gpu/src/cardmem.rs`, tests in `cardmem/budget_tests.rs`.
- The room for frame generation, Ray Reconstruction, DLSS 5 and Frame Warp (`CMAC_FG_HEADROOM`, `CMAC_FEATURE_RESERVE`), the kept mip store by every look at the card (`CMAC_KEPT_FOLLOW`) and the heaps' free space credited on every card (`CMAC_KEPT_HOLES`): vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), commits `2d9c4a5` (#3351), `635b010`, `5347af8`, `efeaa2a` (#4993), `7b6aca2` (#4378, #4381), `2d46a58` and `3c50204`, `crates/larp-gpu/src/cardmem.rs` and `mips.rs`. In `cmac-gpu/src/cardmem/room.rs`, `cardmem.rs` and `mips.rs`; that a budget of 10 GiB or more gives the room from above four fifths first is CMAC's.
- Idle card memory let go by age and a refused allocation made once more (`CMAC_VRAM_TRIM`, `CMAC_COMMIT_GIVE_BACK`): LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit `82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/cardmem/trim.rs`, `cardmem/trim/rules.rs`, `cardmem/commit.rs` and the trim parts of `shadow.rs`, `mips.rs` and `heaps.rs`, which name Kelvaroq's `card_budget/trim.rs` (GPL-3.0-or-later) as their source. In `cmac-gpu/src/cardmem/trim.rs`, `cardmem/trim/rules.rs`, `cardmem/commit.rs`, `shadow/trim.rs` and `mips/trimmed.rs`; the line under which a card with room is left alone and the minute's line are CMAC's.
- The title's streaming pool raised for a while (`CMAC_STREAM_POOL_RAISE`): the step from vodka v0.9.0, `crates/larp-gpu/src/pager.rs` (`elastic_next`, `elastic_tick`; LarpCity PR #5691), the ceilings, the memory it takes and the hold on the title's count of free pages from LARP More Better v0.8.1, `crates/larp-gpu/src/pager.rs` (`LARP_STREAM_POOL_12G`), `crates/larp-game/src/hooks.rs` and `apps/larp/src/hooks.rs`. In `cmac-gpu/src/pager/raise.rs`, `cmac-game/src/hooks.rs` and `apps/cmac/src/hooks.rs`.

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit `82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/nvapi.rs`, the native triangle parts of its `rt.rs`, `pipeline/host.rs` and `draw.rs`, and `crates/larp-shader/src/emit/rayquery.rs`: a hit's triangle from the NVIDIA driver in place of a copy of the positions (`CMAC_RT_NVAPI_NATIVE`), and no copies while it answers (`CMAC_RT_NVAPI_ELIDE_COPIES`). In `nvidia/cmac/crates/cmac-gpu/src/rt/native.rs` and `nvidia/cmac/shaders/replace/rt_native_triangles.hlsli`; the six replacements' second form is made from their own sources at build time, and the self test is CMAC's own.

- From the same release: a kept table placed without being gone through (`w4.rs`, `draw.rs`), the kept tables of a stage's own slots (`draw.rs`), the wait of a list for a running heap pass (`draw.rs`, `list.rs`), the kept placed views, the one question whether an entry is busy and the rarer note of a view's use (`descriptor/stage.rs`), the second copies followed only when asked for (`resource.rs`), the hash of a view's shape by pairs of words (`descriptor.rs`), the uploads signalled apart from the title's lists (`queues.rs`, `host.rs`), and the memory textures are read into (`mips.rs`) with the zeroed rest of a short read (`dstorage.rs`). CMAC's are in `nvidia/cmac/crates/cmac-gpu/src/draw/elide.rs`, `draw/settle.rs`, `descriptor/stage/savings.rs`, `host/preludesplit.rs`, `lmbsmall.rs`, `twingate.rs`, `mips/readpool.rs` and `nvidia/cmac/crates/cmac-hle/src/modules/dstorage.rs`.

## Inline compute binding from vodka v0.9.0 · 2026-12-22

- **vodka v0.9.0** (skuza-oss/vodka, commit `e71f45ab581e2a6e4562e3dd4413ee72a29add5b`, GPL-3.0-or-later): `crates/larp-gpu/src/pipeline/inline_v2.rs`, `pipeline/inline_v2/dxil.rs`, `draw/inline_bind.rs` and the version 2 part of `InlinePlan` in `pipeline/host.rs`, which are CMAC's `cmac-gpu/src/pipeline/inline_v2.rs`, `pipeline/inline_v2/dxil.rs` and `draw/inline_bind.rs` (`CMAC_INLINE_COMPUTE_V2`, on by default here): compute programs read their promoted views' heap slots from their root constants. CMAC's own are the inline form as a second pipeline beside the stock one, its making before the world only, and the store of its code. Its graphics half (`LARP_INLINE_GRAPHICS_BIND`) is `pipeline/inline_v2/pairs.rs` (`CMAC_INLINE_GRAPHICS_BIND`, off by default), and its version 1, the module `inline_cs` of `crates/larp-gpu/src/pipeline.rs` with the version 1 part of `InlinePlan` (`LARP_INLINE_COMPUTE_BIND`), is `pipeline/inline_v1.rs` (`CMAC_INLINE_COMPUTE_BIND`, off by default).

## LARP More Better: Frame Warp by depth, grouped barriers, shared root signatures · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later). CMAC's `cmac-gpu/src/framewarp/native.rs` and `native.hlsl` follow its `crates/larp-gpu/src/framewarp.rs`, `framewarp.hlsl` and the camera step of `framewarp/pose.rs`: the warp by depth in first person, and the turn without NVIDIA's file. `cmac-gpu/src/barriers/groups.rs` follows `record_buffers_and_textures` and `clamp_after` of its `barriers.rs` and the copy-back list of its `copyback.rs` and `copyback/readbacks.rs`. `cmac-gpu/src/barriers/held.rs` follows its held barriers in the same `barriers.rs` (`PendingBarriers`, `flush_for_dispatch`, `narrow_sync_after_for_dispatch`, `can_collapse_copy_wait`). `cmac-gpu/src/pipeline/canon.rs` follows its `pipeline/gfx_canon.rs` and `pipeline/cs_canon.rs`. CMAC's own are the prediction of the look, that the warp's interface stays in planes of its own, that everything is made before the world shows, that the copied buffers end in a state the next list can use, that the list itself records held barriers ahead of every command, the rule for which calls may be joined, and the root layouts for this engine's translators.


## Frame generation and the interface · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, `e71f45a`, GPL-3.0-or-later), `crates/larp-gpu/src/dlssfg.rs` (`streamline_frame`, `sl_stretched`, `shown_extra`), `streamline.rs` (`normalize_dlssg_formats`, `dlssg_rearm`) and `xefg.rs` (`record_present`), with their tests. DLSS frame generation through Streamline is given the picture before the interface and CMAC's own panel are drawn, and the exact formats of what it is given (`nvidia/cmac/crates/cmac-gpu/src/slfg/interface.rs`); it is taken up again when it stops showing generated frames or the window gets the focus back (`slfg/rearm.rs`); only presents that took the picture add generated frames to the rate; the XeSS multiplier is cleared by a plain or failed present (`xefg.rs`). vodka names larp-more-better v0.8.0 (`b72e757`, GPL-3.0-or-later) as the source of its format table. CMAC's own are the interface taken apart where the title draws it into its picture, and tags without a second copy by Streamline.

## Reflex timing · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, `e71f45a`, GPL-3.0-or-later), `crates/larp-gpu/src/reflex.rs` (where the simulation, the submission and the present end and begin, Streamline's sleep and limit) and `crates/larp-gpu/src/reflex/cpubound.rs` (when the sleep pauses, by what the driver reports of the card), with their tests. In CMAC: `nvidia/cmac/crates/cmac-gpu/src/reflex.rs` and `reflex/cpubound.rs`. The markers' tight places are off unless asked for.

## Smooth frame pacing · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, `e71f45a`, GPL-3.0-or-later), `crates/larp-gpu/src/frame.rs`, `frame/framepace.rs`, `host/vblanks.rs`, `outputrate.rs` and the back buffer count and the limit of presents in flight of `host.rs`, with their tests. vodka names MiB119, larp-more-better (`b72e757d06`) and tequila (`cbae3eddce`), all GPL-3.0-or-later, for parts of them. In CMAC: the files of the same names under `nvidia/cmac/crates/cmac-gpu/src/`.

## Yellow-cast reduction · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, `e71f45a`, GPL-3.0-or-later), `crates/larp-gpu/src/color_filter.rs` and the correction in `planes.rs` with its pixel test (its commit `ce38f2d`), a port of somacoder's larpcity/larp pull request 3069 (`7ed45974`). In CMAC: `nvidia/cmac/crates/cmac-gpu/src/color_filter.rs` and `planes.rs`.

## LARP More Better · 2026-12-22

- Frame generation 5x and 6x: LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-game/src/settings.rs` (the row's `5x` and `6x`), `crates/larp-gpu/src/dlssfg.rs` and `mvfg.rs` (five generated frames at the most) and `crates/larp-gpu/src/slfg.rs` (DLSS-G's own most, held to five). In CMAC: `nvidia/cmac/crates/cmac-game/src/settings.rs`, `cmac-gpu/src/dlssfg.rs`, `mvfg.rs` and `slfg.rs`, and the launcher's frame generation row. Its built-in multi frame generation unlocker is not part of this.

## Split lighting phase · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, `7de8424`, #5123, the cause traced by @Baboi2, GPL-3.0-or-later), `apps/larp/src/subrender.rs` and `apps/larp/src/hooks.rs`. The wait of the lighting phase's Part B before the reflection lighting (`nvidia/cmac/apps/cmac/src/subrender/schedule.rs`, `CMAC_LIGHT_62EB`), its count of who sets the block, and their tests. Mudskipper's own are the counting mode, the counts per block, the line a minute, the 250 ms limit on that wait, and the count and opt-in wait for the order of the other shared blocks (`CMAC_LIGHT_BLOCK_ORDER`).
- vodka v0.9.0 (skuza-oss/vodka, `0f7180a`, `06fb0ae`, GPL-3.0-or-later), `apps/larp/src/subrender.rs`. Recording workers woken after the task queue's lock is left (`schedule.rs`, `CMAC_SUBRENDER_DEFER_WAKE`), with its tests.
- vodka v0.9.0 (skuza-oss/vodka, `d16acab`, `2a8ce1a`, `ae805e0`, `60eb7f5`, `0a27c42`, GPL-3.0-or-later), `apps/larp/src/subrender.rs` and `crates/larp-hle/src/modules/waits.rs`. Four opt-in switches of the recording workers (`schedule.rs`, `nvidia/cmac/crates/cmac-hle/src/modules/waits.rs`: `CMAC_SUBRENDER_SKIP_YIELD`, `_TARGETED_WAKE`, `_LATE_PRODUCER`, `_WAVE_BOOST`), with their tests.

## No release beside a creation, and a shorter hold of the fed heap · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), `c694c8a`, `a165752` and `48490e3`, `crates/larp-gpu/src/host.rs`, `heapfeed.rs`, `heaps.rs`, `ownedslab.rs`, `staging.rs`: card memory no longer used is let go on a thread of its own and not on the title's. CMAC's `cmac-gpu/src/releases.rs` and the places that hand it their buffers, heaps and textures; the bound on what waits and the wait for creations in flight are its own.
- vodka v0.9.0, `86feda4`, `5be1e92` and `9e4d382` (its last after **lixonik**'s batching, #4538), `crates/larp-gpu/src/heapfeed.rs`: small writes of the graphics heap taken in one short hold of a shard's lock, shards let go one by one, gap barriers only near the small writes. CMAC's `cmac-gpu/src/heapfeed.rs`.
- vodka v0.9.0, `304bc04`, `crates/larp-gpu/src/safecopy.rs`: the compact AVX2 loop (`CMAC_SAFECOPY_COMPACT`, off by default).
- vodka v0.9.0, `8dfa9ed`, `640814a`, `93d865d`, `6b7af0d` and `6ac9aaa`, `crates/larp-gpu/src/host.rs`: a submission's uploads as the first lists of its own call (`CMAC_PRELUDE_UPLOADS`, off by default there; CMAC's `cmac-gpu/src/host/prelude.rs`, where every upload goes that way on an NVIDIA card under Windows), and readback objects' uploads ended in the common state (`CMAC_READBACK_COMMON`).
- vodka v0.9.0, `16e2d10` and `27b881a`, `crates/larp-gpu/src/host.rs`: the fed heap's small copies made by a shader (`CMAC_HEAP_SCATTER`, off by default; CMAC's `cmac-gpu/src/host/scatter.rs`).
- vodka v0.9.0, `eeed3cd` and `d1f9ef4`, `crates/larp-gpu/src/heapfeed/direct.rs`, there after LarpCity #5707 and **Nipeno**'s design: the fed heap written in place in card memory the CPU maps (`CMAC_HEAP_DIRECT`, off by default; CMAC's `cmac-gpu/src/heapfeed/direct.rs`).
- vodka v0.9.0, `74d9a04`, `crates/larp-gpu/src/host.rs`, `list.rs`, `texevents.rs`, `barriers.rs`: the card copies' lists in the submission's own call, title textures' uploads there or on the copy queue, and buffer barriers limited to the bytes touched (`CMAC_CARD_PRELUDE`, `CMAC_TEXTURE_ASYNC_UPLOAD`, `CMAC_SCOPED_BARRIERS`; CMAC's `cmac-gpu/src/host/ahead.rs` and `barriers/scoped.rs`). The limited barriers are there after Whiskey v0.1.2 by **@frizzynero**.
- vodka v0.9.0, `16437d3` (#4803, **@yadavsachinX**), `crates/larp-gpu/src/poolheap.rs`: where tiled textures of a pool conflict, the fewest bytes are moved apart (`CMAC_ALIAS_FEWEST_APART`).
- vodka v0.9.0, `613d1d9`, `crates/larp-gpu/src/poolheap.rs`, there from **nerofrizzy**'s Whiskey (`86cb4e1`) by way of recompdev/tequila (`49973e7`): a pool's memory packed in several orders and the smallest kept (`CMAC_POOL_PACK`, off by default; CMAC's `cmac-gpu/src/poolheap/pack.rs`).
- vodka v0.9.0, `04ae51c` (#4251, **@Rohan03x**), `crates/larp-gpu/src/resource.rs`: textures not drawn with for a while leave the card first when its memory is full (`CMAC_RESIDENCY_IDLE_LOW`, off by default; CMAC's `cmac-gpu/src/resource/idle.rs`).
- vodka v0.9.0, `2757e8c` (#4841, **@harkis123**), `crates/larp-gpu/src/host.rs`: what a read of the card's memory holds stays held until the card is done with it, also where the wait fails.
- vodka v0.9.0, `a093b0d`, `crates/larp-gpu/src/barriers.rs`: a texture's layout statements joined before its barriers are written (`CMAC_LAYOUT_JOIN`).
- vodka v0.9.0, `529f808` and `446fc38`, `crates/larp-gpu/src/byteviews.rs`, `descriptor/host.rs`: a refused view of the fed heap gives no offsets.
- vodka v0.9.0, `166e067`, `03bb7da` and `2839869`, `crates/larp-gpu/src/host.rs`: the report of a lost card written once, whole, with the reason last (CMAC's `cmac-gpu/src/host/removal.rs`).
- vodka v0.9.0, `d0456a4`, `crates/larp-gpu/src/host/sendprep.rs`, `texevents.rs`: the planning of a submission and the feeding of textures use their memory again and share the textures' layouts.

## Copies, write watch and geometry memory from vodka 0.9.0 · 2026-12-22

- vodka (skuza-oss/vodka) v0.9.0, GPL-3.0-or-later. Copies outside the shared locks: a buffer object's bytes at its unlock (`c54de2c`, with `Want::make_for_close` of `0585b40` and `60e4ffd`; `CMAC_UNLOCK_COPY_OFFLOCK`; `cmac-gpu/src/shadow.rs`, `staging.rs`), streamed geometry read where it lies (`72b2921`, `a9ddea7`; `CMAC_PIECES_READ_IN_PLACE`; `pieces.rs`).
- vodka v0.9.0, the write watch: guarded reads noted in a slot of each thread (`b114e86`, `6e0cddb`; `CMAC_READ_SLOTS`) and pages filtered before a list is made for them (`144e3aa`); `watch.rs`, `watch/striped.rs`.
- vodka v0.9.0, small copies and geometry: the fullest slab first and bounded growth (`c68d37d`, `2d2073b`; `CMAC_FED_DIRECT_PACK`; `directslab.rs`), geometry chunks and heaps by the budget (`a9d7e41`, `27b881a`, first heap kind in `7132b81`; `CMAC_GEOMETRY_HEAPS`, `CMAC_GEOMETRY_CHUNK_MB`, `CMAC_GEOMETRY_FULLEST_FIRST`; `pieces.rs`, `heaps.rs`), the piece of a buffer the host refuses given back (`d5800d0`, which names larp-more-better v0.8.0 `b72e757d06`; `heaps.rs`), and less bookkeeping (`f154032`; `CMAC_OWNED_MEMO`; `heaps.rs`, `pieces.rs`, `regions.rs`).

## Host buffers made ahead of need · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/copyslab.rs` with its tests: the standing slabs of PC memory for small copies of title buffers (`CMAC_COPY_SLABS`, `CMAC_COPY_SLABS_MB`) and the one maker of a new copy (`CMAC_ONE_MAKER`), in `nvidia/cmac/crates/cmac-gpu/src/copyslab.rs` and `shadow.rs` (`mirrored`, `slab_copy`, `lookup`). This tree counts the heaps in its own account of host memory, gives a piece back when its holder is dropped, lets idle heaps go at once under commit pressure, and adds the minute line and a long random test.
- LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/bufahead.rs` and its call sites in `shadow.rs` (`find_ahead`, `LooseAsk`, the window's buffer made with the windows' lock let go) and `descriptor/host.rs` (`ahead_range`, the fetch counts): host copies of buffers made ahead of their first draw (`CMAC_BUFFER_AHEAD` and its four caps), in `nvidia/cmac/crates/cmac-gpu/src/bufahead.rs`. This tree stops making ahead while the card is at its target or the PC's commit is short, and says the counters once a minute.
- LARP More Better v0.8.1 (`82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/card_pool.rs`: small written-before-read buffers of card memory placed in 4 MiB heaps (`CMAC_CARD_POOL`), at its two call sites (`host.rs` `make_card_budget` and the piece hashes in `card_before`). Its interface only, in `nvidia/cmac/crates/cmac-gpu/src/card_pool.rs`: the heaps and their free lists are this tree's own (`heaps.rs`, the 4 MiB heaps from vodka ec760fe), not More Better's bitmap allocator.
- vodka 0.7.7 (skuza-oss/vodka, `6a4f304`, GPL-3.0-or-later), `crates/larp-gpu/src/heaps.rs` (`request_growth`, `needs_room`, its `larp-upload-heaps` thread, `LARP_HEAP_GROW_ONE`): the idea of making a heap of placed buffers ahead on a background thread when its kind's room runs low. Here for every kind and written anew (`nextheap.rs`, `CMAC_NEXT_HEAP_AHEAD`); no code of vodka's is copied.

## Vehicle pool guards · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later). CMAC's `apps/cmac/src/vehfree.rs` and `apps/cmac/src/vehlock.rs` are its `apps/larp/src/vehfree.rs` and `apps/larp/src/vehlock.rs` with their tests, and the addresses of `VehFreeList` in its `crates/larp-game/src/hooks.rs`: before the game walks a list of its vehicle buffer pool, the same walk is made at most once over each node, and one that would never end is not run (`CMAC_VEH_FREELIST_GUARD`, `CMAC_VEH_REALLOC_FREE`, `CMAC_VEH_LOCK`, all on as there). CMAC's own in them: all three places are compared before the first is written, so that one that differs leaves the game's code untouched, and the tests on a stand-in image.

## DualSense PS5 feel, speaker and police radio · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-hle/src/modules/gameinput/haptics.rs`, `feel.rs`, `band.rs` and the pad reader of `playstation.rs`, with their tests. Its own credits name the standalone "dualsense-ps5-compatibility" mod, "DualSense PS5 Parity" and Sdore's "SAxense" (the Bluetooth haptics report) for this work. CMAC's `cmac-hle/src/modules/gameinput/haptics/more.rs` and `haptics/more/*.rs` are the parts of those files that CMAC's own `haptics.rs` (an earlier state of the same file) did not have: the PS5 build's haptic feel (`CMAC_DS_PS5_FEEL`), the pad's speaker and the police radio on it (`CMAC_DS_SPEAKER`, `CMAC_DS_SPEAKER_GAIN_DB`, `CMAC_DS_POLICE_RADIO`), a streaming pad's reports out of rumble emulation with the motors as a hum (`CMAC_DS_RUMBLE_HUM`), haptics over Bluetooth (`CMAC_DS_BT_HAPTICS`), the actuators' low-pass, and a wired pad's audio path with its headphone detection. Defaults as there. Not taken: its `feedback.rs` (the game's vibration slider as a gate) and its mod loader's part. CMAC's own in them: the last two switches, the police radio's off value leaving its two places unwritten, every place compared before the first is written with the one that differs named in the log, and the tests on a stand-in image.

## Occlusion test with AVX-512 · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-recomp/src/occlusion.rs` with its tests ("Clean-room Rust AVX-512 (with AVX2+FMA fallback) surgical recompilation of `CPreScanGraph` (#12) CPU software occlusion rasterizer & triangle binner"), and from `crates/larp-recomp/src/lib.rs` the switch and the comparison of the title's bytes before a routine is replaced; neither file names a source of its own. CMAC's `nvidia/cmac/apps/cmac/src/recomp/occlusion.rs` holds that file's four routines in both forms, unchanged, and `recomp.rs` beside it places them on game version 1.0.2.1 (`CMAC_OCCLUSION_AVX512`, on unless `0`, as the source ships `LARP_OCCLUSION_AVX512`). CMAC's own: the build's hash and the first 24 bytes of all four routines are compared before anything is written and all four or none are placed (through `cmac_loader::replace`, not the source's pool); a processor without AVX-512 keeps the title's routines (the source places its AVX2 form there by itself; here `avx2` asks for it), and so does a build of the engine without optimisation, whose routines would not give the title's bits for a depth that is no number; a plain reference with randomised tests (`recomp/occlusion/reference.rs`); and the source's Linux-only test against the game's file written for Windows (`recomp/occlusion/retail.rs`). The source's other `larp-recomp` modules, all off by default there, were not taken.

## Cache packs · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-pipeline/src/packfile.rs`. The layout of cmac's cache pack (`nvidia/cmac/crates/cmac-pipeline/src/packfile.rs`, used by `nvidia/cmac/crates/cmac-gpu/src/cachepack.rs`) is its data file's: the 52-byte header with a scope digest, and records with a 48-byte head of key, length and two CRC32 sums. More Better keeps its cache in such files; cmac only carries a player's own cache in one (`CMAC_CACHE_PACK_WRITE`, `CMAC_CACHE_PACK_READ`), and adds an identity record, a key that is the payload's BLAKE3, and a seal. Its writer thread, index file, shards, tombstones and compaction are not taken. Nothing is fetched and no pack is shipped.

## Thread-local reads without a call · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-loader/src/tls.rs` with its tests: the planner that proves which of the title's thread-local reads need no call (its keep-index pass), its guard elision, its legacy matcher, its page-wise transactional commit and its rewrite log, ported into `nvidia/cmac/crates/cmac-loader/src/tls/direct.rs` behind `CMAC_TLS_DIRECT` (off by default), `CMAC_TLS_ELIDE` and `CMAC_TLS_LEGACY_47118ED`. CMAC's own are the commit after every hook with the check against the live code, the index written into the rewritten functions instead of the image, the index-origin proof, and the tests that run every rewritten shape against the call on several threads.

## vodka's list translators · 2026-12-22

- [vodka](https://github.com/skuza-oss/vodka) v0.9.0 (`efb4938`, GPL-3.0-or-later), `crates/larp-gpu/src/list/thin.rs`, `list/thin/adapt.rs` and `queue.rs` with their tests: how the NVIDIA engine's translated command lists reach the card and which thread translates what. CMAC's `list/thin/send.rs` follows its wait on the first list missing, its choice of what a waiting submission translates itself and the early sending of finished lists before a memory wait (`86f9bf3`, `914f82d`, `cfa5027`); `boost.rs` its raising of the translator that is waited for (`f7f5f00`, `9dfe76a`); `stream.rs` its smaller number of raised translators under a streaming backlog (`86f9bf3`); `demand.rs` its early start of long lists (`55f4323`, `a43e795`, after Anon0ne's #3164); `thin.rs` its count on processors with two kinds of cores (`6c64949`) and its opt-in cap at 16 threads (`f2b22c4`, after amazedturnip's #3633); `adapt.rs` its fix to the `auto` mode's windows (`da49dd6`); `reserve.rs` and `spin.rs` its opt-in limits on translating ahead and its opt-in spin (`3dc4401`, `5f33dae`, `3db3959`, `4cfa97b`). `queue.rs` and `host.rs` follow its opt-in joining of held submissions (`6319af1`, `773405c`, after QuantumOracle's #4089), and `queue.rs` and `thin.rs` the waiting for translations on the `CMAC_SUBMIT_AHEAD` worker (`f20dbcb`, `08a579b`, `0fb3445`).
- The present queue (a queue of their own for the presents of the layer's own frame generation, `CMAC_PRESENT_QUEUE`): LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later), `crates/larp-gpu/src/present_queue.rs` and its callers in `host.rs` and `dlssfg.rs`; More Better has it from AMER v5.2.5 (`43caa0d`). In CMAC: `nvidia/cmac/crates/cmac-gpu/src/present_queue.rs`, `host.rs` and `dlssfg.rs`. Its Frame Warp on that queue, the out-of-band tag for Reflex and the `fallback` value are not part of this; Streamline's swap chain gets no such queue, there as here.

## First setup · 2026-12-22

- LARP More Better v0.8.1 (larp-more-better/larp-more-better, `82a3657`, GPL-3.0-or-later). That the launcher's first start is a setup in steps with no way to Play before them, and what it should ask about first (the game, a starting preset for the card, Steam), is its first start (`launcher/apps/larp-launcher/src/gui.rs`, `Page::Setup` and `finish_setup`, `gui/paint.rs` and `preflight.rs`). Mudskipper's nine steps (`apps/mudskipper/src/launcher/window/setup.rs` and `setup/`) are its own code and drawing, and nothing in them is changed without the player's press.
- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), `launcher/src-tauri/src/first_run.rs` (`image_version`): telling the game's build by its program's time stamp and image size, else by the version in its package's manifest. `setup/game.rs` does the same with code of its own and the numbers the NVIDIA engine already checks.

## Stop closes the game · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later): `cc6777b` (#4409, by @DeerL1o), `launcher/src-tauri/src/platform/windows/launch.rs`. Stop asks the game's window to close once, waits until a deadline that nothing moves, and ends the process by force only then or where it has no window; the tests follow its own (`apps/mudskipper/src/launcher/stop.rs`). The wait for a save still being written at the end (`nvidia/cmac/crates/cmac-hle/src/modules/xgamesave.rs`, `drain`) follows `shutdown` of its `crates/larp-hle/src/modules/xgamesave.rs` and `drain_saves` of `lifecycle.rs`.

## Crash causes, copied logs, settings, earlier versions and saves under 00000000 · 2026-12-22

- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), read for what its launcher does and written anew here: RivaTuner in frame generation (`e0a1e09`), the damaged archive's two addresses `+0x1330a44` and `+0x1330a4a` (`cd4a8c7`) and its other crash causes (`apps/mudskipper/src/launcher/crash.rs`, `crash/evidence.rs`, `doctor.rs`); what DLSS 5 takes on the card and that it is turned off first (`03d4372`, `memory.rs`); a settings file that cannot be read is kept, and a wrong value alone is put back (`4740ce7`, `d601add`, `67ab19f`, `settings_file.rs`, `choices.rs`); names, folders, mail and network addresses taken out of copied logs (`de18274`, `redact.rs`); one report to copy, with the last failure (`10461bb`, `diagnostics.rs`); which field of a profile is wrong (`profile_check.rs`); the smallest memory budget of 512 MB (`f12599c`, `nvidia/cmac/apps/cmac/src/main.rs`).
- vodka v0.9.0, `14ba971` and `76573e1` (`crates/larp-game/src/manifest.rs`, `apps/larp/src/run/legacy.rs`): the game's manifest found in any case and with a `.txt` ending, and saves kept under title 00000000 copied to the title's own folder, the originals left as they are (`nvidia/cmac/crates/cmac-hle/src/runtime.rs`, `nvidia/cmac/apps/cmac/src/run/zero_saves.rs`, `apps/mudskipper/src/launcher.rs`). Mudskipper's own are the once-only note and going on with a copy that was cut short.
- vodka v0.9.0, `launcher/src-tauri/src/updater/history.rs` (an earlier version put back, `apps/mudskipper/src/launcher/update/history.rs`), `launcher/src/dropdown.ts` (`8b2ad43`, a list's keys) and `launcher/src/scale.ts` (the interface's size, `apps/mudskipper/src/launcher/comfort.rs`).
- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), its output sizes: `crates/larp-game/src/settings.rs` (the 24 sizes and their shapes), `crates/larp-hle/src/settings.rs` (`settle_output`, `ui_layout`), `apps/larp/src/hooks.rs` (`backbuffer_budget`), `crates/larp-ultrawide` (`hosted`, `host_covers`; VI-Ultrawide by outcome) and `launcher/src/controls.ts` (sizes by aspect ratio): `nvidia/cmac/crates/cmac-game/src/output_sizes.rs`, `nvidia/cmac/crates/cmac-hle/src/settings/output_fit.rs`, `nvidia/cmac/apps/cmac/src/output_budget.rs`, `apps/mudskipper/src/launcher/outputs.rs` and `window/settings/output_sizes.rs`. Mudskipper's own: 3840x1200 and the picture of the black bars.
- vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), its benchmark page: `launcher/src-tauri/src/benchmark.rs` (warm-up, repeats, the current settings and up to three variants, the kept results, how the scene tool is installed and started) and `apps/larp/src/mods.rs` (`LARP_MODS_DIR_ONLY`): `apps/mudskipper/src/launcher/benchmark.rs`, `benchmark/tool.rs`, `window/page_benchmark.rs` and `nvidia/cmac/apps/cmac/src/mods.rs`. Mudskipper's own are the page's drawing and the timed test, which needs no download (`nvidia/cmac/crates/cmac-gpu/src/overlay/bench.rs`).
- VIrage 0.7.3 by The VIrage Team ([VIrage-bench/VIrage](https://github.com/VIrage-bench/VIrage), GPL-3.0-or-later): the scene tool the Benchmark page offers. It is not part of Mudskipper; it is downloaded from its makers' own release, and only when the player presses its button.

## The graphics heap in card memory · 2026-12-22

- LARP More Better v0.8.1, `82a3657`, `crates/larp-gpu/src/heapfeed.rs`: the title's graphics heap written straight into card memory, small writes gathered, writers counted apart, one store fence less (`CMAC_REBAR_FED_HEAP`, `CMAC_HEAPFEED_COALESCE`, `CMAC_HEAPFEED_SHARD_INFLIGHT`, `CMAC_HEAPFEED_FAST`; CMAC's `cmac-gpu/src/heapfeed/direct/rebar.rs`, on vodka v0.9.0's writes in place; what lists on the card read is kept from being written over in `names.rs`, ours).
- LARP More Better v0.8.1, `82a3657`, `crates/larp-gpu/src/poolheap.rs` (`is_rr_guide_target`, `exempt_from_pool`) and `cardmem.rs` (`shares_by_need`): that a 12 GB card shares the render-target pool's memory too, and that Ray Reconstruction's guides stay out of it. In CMAC: `nvidia/cmac/crates/cmac-gpu/src/poolheap/apart.rs`, with a rule of our own for the raw reflections' targets.

## Buffer objects written in place · 2026-12-22

- vodka v0.9.0 `shadow/objdirect.rs` (LarpCity #5707 after the design of Nipeno's `RicerBoy/DropItLikeItsHot#289`, its first use after ka1qux/clancy-larp `b7352bf0`): buffer objects written in place in mapped card memory (`shadow/objdirect.rs`, `CMAC_OBJECT_DIRECT`). CMAC keeps the small objects in their slabs and takes the copies from shared heaps.
- vodka v0.9.0 `c54de2c`, `mod unchanged` of `shadow.rs`: closes whose bytes did not change send nothing (`shadow/unchanged.rs`, `CMAC_UNLOCK_SKIP_UNCHANGED`).

## Shared host lists · 2026-12-22

- Shared host lists ("carriers", `CMAC_CARRIERS`): [vodka](https://github.com/skuza-oss/vodka) v0.9.0 (`efb4938`, GPL-3.0-or-later), `crates/larp-gpu/src/list/thin.rs`, `list.rs`, `host.rs`, `draw.rs` and `queue.rs` (`7e212c8`, `73c7d8b`, `7ab2025`, `7ffd323`, `c52887f`, `c859a81`, `08a579b`, `0fb3445`). In CMAC: `nvidia/cmac/crates/cmac-gpu/src/list/carrier.rs`, `host/carrying.rs`, `draw/segment.rs` and small calls in `list/thin.rs`, `list.rs`, `host.rs`, `draw.rs` and `queue.rs`. How the state a recording leaves behind is put back is written anew for CMAC, whose setters reach the host list at once.

## Low latency wait · 2026-12-24

- [COROQ](https://github.com/EternalEXE/coroq) v1.4.2 (EternalEXE/coroq, GPL-3.0-or-later), `engine/crates/coroq-gpu/src/presentation/lead/pace.rs` (the rule for how long a game tick waits, with its tests), `host/frame_time.rs`, `host/frame_time/spans.rs` and `host/frame_time/wait.rs` (the card's times of every list sent). In CMAC: `nvidia/cmac/crates/cmac-gpu/src/reflex/own.rs` and `cardpace.rs` (`CMAC_TICK_PACE`), for the graphics queue only and with CMAC's own hand-over with Reflex.

## Light from smoke and fire · 2026-12-25

- [Yotikz](https://github.com/Kosko4578/yotikz) 4.3 by yotikz_0 and its contributors (Kosko4578/yotikz, `743854c`, GPL-3.0-or-later): the program that lights smoke and fire keeps the wave width it was written for on cards that run 32 lanes, instead of being joined to 64 (its `OWN_WAVES`). In CMAC: `nvidia/cmac/crates/larp-shader/src/emit/mod.rs`, `cmac-gpu/src/vodka077.rs` and `shader_cache.rs`.

- [Yotikz](https://github.com/Kosko4578/yotikz) 4.3 as above: the soft light evened out over the whole of its rays' pattern, calmer reflections in glass, and the tiles of burning things and decals (its entries of `by_hash/code.rs`). In CMAC: `by_hash/code.rs` of `cmac-shader`, `larp-shader` and `lmb-shader`, `nvidia/cmac/shaders/replace/34fb51b8a0312e82.compute.hlsl` (and beside it in `promoted/`).
- [Yotikz](https://github.com/Kosko4578/yotikz) 4.3 as above: "Tinted see-through shadows" wait for the next start, as turning them on in the game stopped it. In CMAC: `nvidia/cmac/crates/cmac-game/src/settings.rs`.
- [Yotikz](https://github.com/Kosko4578/yotikz) 4.4 by yotikz_0 and its contributors (`1f1711e2c0675fa74bbbc7836882d9c07bf9f7e0`, GPL-3.0-or-later), `crates/yotikz-shader/src/emit/bitcode/weave.rs`, its hooks in `emit/shader.rs` and `emit/bitcode/opt.rs`, and the table `emit/by_hash/lanes.rs`: listed mesh programs rewritten on an NVIDIA card so that one thread makes the work of two or four lanes (`CMAC_MESH_LANES`). In CMAC: `nvidia/cmac/crates/larp-shader/src/emit/bitcode/mesh_lanes.rs` and, with the table unchanged, `emit/by_hash/mesh_lanes.rs`. And, written anew from its description and code: a submission that does not wait for the lock of the mip handles or of the table of waiting copies (`nvidia/cmac/crates/cmac-gpu/src/mips.rs`, `pieces.rs`).
- [Yotikz](https://github.com/Kosko4578/yotikz) 4.4 as above: soft light on what moves forgets its past sooner, at most six frames of it, with the last words of the programs that even it out (its entries of `by_hash/code.rs`). In CMAC: `by_hash/code.rs` of `cmac-shader`, `larp-shader` and `lmb-shader`, `nvidia/cmac/shaders/replace/34fb51b8a0312e82.compute.hlsl` (and beside it in `promoted/`).
- [Yotikz](https://github.com/Kosko4578/yotikz) by yotikz_0 and its contributors (`2759c07`, GPL-3.0-or-later), `crates/yotikz-gpu/src/driverthreads.rs`: the idea of keeping Windows' background compiler threads off the cores the title runs on. In CMAC: `nvidia/cmac/crates/cmac-gpu/src/aside.rs`, code of our own.
- [Yotikz](https://github.com/Kosko4578/yotikz) as above (`2759c07`), `crates/yotikz-gpu/src/pipeline.rs`: the sun's shadows computed at every pixel by the title's own other program, in place of its checkerboard one (`HALF_SHADOWS`, `FULL_SHADOWS`). In CMAC: `nvidia/cmac/crates/cmac-gpu/src/pipeline.rs`, `full_sun`.
- [Yotikz](https://github.com/Kosko4578/yotikz) as above (`2759c07`), `crates/yotikz-shader/src/emit/by_hash/code.rs`: twice the rays in the first pass over the opaque reflections, against small bright and dark squares on rough ground. In CMAC: `by_hash/code.rs` of `cmac-shader`, `larp-shader` and `lmb-shader`.
- [Yotikz](https://github.com/Kosko4578/yotikz) as above (`2759c07`), `crates/yotikz-gpu/src/turns.rs` and `crates/yotikz-hle/src/settings.rs` `turn`: two ways of one thing compared by turns within one run. In CMAC: `nvidia/cmac/crates/cmac-gpu/src/turns.rs` and `lend` in `nvidia/cmac/crates/cmac-hle/src/settings.rs`.

## A freeze, the card behind menus, memory Windows keeps back · 2026-12-24

- [tequila](https://github.com/recompdev/tequila) v0.6.0 (recompdev/tequila, `520ac57`, GPL-3.0-or-later), `apps/larp/src/hooks/node_lock.rs` (a motion task's lock that nobody gives back) and `crates/larp-gpu/src/cardawake.rs` with `lift` and `give_lift` of its `reflex.rs` (the card's clocks behind menus and black screens), with their tests. In CMAC: `apps/cmac/src/title_guards/node_lock.rs` (`CMAC_NODE_LOCK_PAIR`), `cmac-gpu/src/cardawake.rs` and `reflex.rs` (`CMAC_CARD_AWAKE`).
- **GetJinxedSis** ([Jinx](https://github.com/GetJinxedSis/Jinx), `4b1b305`): found and measured how much of a card's memory Windows keeps back and the registry values that lower it. The check, its fix and its Undo in `launcher/pcchecks.rs` are written from that description; no code was copied.

## Mods from a ZIP file and the VISE update · 2026-12-24

- [Jinx](https://github.com/GetJinxedSis/Jinx) (`9cd1ceb`, GPL-3.0): the idea that the launcher installs a mod from a ZIP file with a look at it first, switches or removes the whole mod later, and updates the VISE mod menu with a way back. Written anew from a description in words, none of its code copied, in `apps/mudskipper/src/launcher/window/library/zipped.rs` and `vise_swap.rs` with the ZIP reader Mudskipper had (`apps/mudskipper/src/launcher/addons.rs`); `MUD_MOD_INSTALLER`, on unless `0`. Mudskipper's own rules in it: no file that is there is written over, an install or an update is done whole or not at all, a removed mod is moved aside, each file is compared with the ZIP's checksum, and VISE is changed only for the version pinned in `vise_pins.rs`, its settings left alone.

## The card's memory given back near its budget · 2026-12-25

- [Darner](https://github.com/tyr0nsur/Darner) by tyr0nsur and its contributors (`bfa34126`, `6eeac56c`, GPL-3.0-or-later), `crates/darner-gpu/src/mips.rs`, `texheap.rs`, `texevents.rs` and `d3d12ma/shim.cpp`: the last textures of nearly empty texture heaps are copied into fuller ones, so that the empty heaps go back to the system (`CMAC_COMPACT_TEXTURES`). Darner names LarpCity pull request 5691 (larpcity/larp, GPL-3.0-or-later), as vodka (skuza-oss/vodka, GPL-3.0-or-later) has it, as its source. In `nvidia/cmac/crates/cmac-gpu/src/mips/compact.rs` (tests in `compact_tests.rs`), `mips.rs`, `texheap.rs`, `texevents.rs` and `d3d12ma/shim.cpp`. Ours: heaps of several sizes, half full heaps past the target, the line of each minute.
- Darner as above (`2985d174`), `crates/darner-gpu/src/heaps.rs`: near the card's budget the streamed geometry's heaps are one chunk large, and an empty heap is cut last. In `cmac-gpu/src/heaps.rs`. Ours: the small chunks for budgets up to 12 GiB.
- Darner as above (`5cc16033`, `67f13888`, `f53993eb`), `crates/darner-gpu/src/residency.rs`: on a full card, what a frame writes is never ranked below what Windows gives it. In `cmac-gpu/src/residency.rs` (`CMAC_RESIDENCY_AS_WINDOWS`) and `d3d12ma/shim.cpp` (`target_rank`).
- Darner as above (`153c8863`), `crates/darner-gpu/src/rt.rs`: geometry that two ray tracing structures of one call share is unpacked once. In `cmac-gpu/src/rt.rs` (`reuse`).
- Darner as above (`299129fc`, `8a09eb4d`), `crates/darner-gpu/src/indirect.rs` and `draw.rs`: which programs of the reflections can ask for more groups than one dispatch may have, and the picture sizes at which they cannot. In `cmac-gpu/src/indirect/sized.rs` (`CMAC_SPLIT_REFLECTIONS`).
- Darner as above (`5353ce58`), `crates/darner-gpu/src/mips.rs` and `shadow.rs`: cards of 6 and 8 GB keep fewer unused texture levels and fewer buffer copies. In `cmac-gpu/src/mips.rs` (`kept_limit`) and `shadow.rs` (`small_card_most`).
- [VCRR](https://github.com/sh4rron/vcrr) by sh4rron: the idea of few choices filled in from the card, with a star at what suits it, on the Settings page (2026-12-25). No code was taken.
- PengVIn: the idea of saying beside each setting what it costs, and plain preset names, on the Settings page (2026-12-25). No code was taken.

## Textures at speed, the launcher's opening and the game's loading picture · 2026-12-26

- [Yotikz](https://github.com/Kosko4578/yotikz) 4.3 by yotikz_0 and its contributors (`743854c`, GPL-3.0-or-later), `crates/yotikz-gpu/src/cardmem.rs`: textures keep the detail their distance asks for while the player drives fast. In `nvidia/cmac/crates/cmac-gpu/src/finer.rs`, `cmac-game/src/hooks.rs` and `apps/cmac/src/hooks.rs` (`CMAC_TEXTURES_AT_SPEED`). Ours: the title's own rule holds while its streaming pool refuses loads.
- [Darner](https://github.com/tyr0nsur/Darner) by tyr0nsur and its contributors (`b71ed859`, GPL-3.0-or-later), `native/crates/darner-pc/src/engine/finer.rs`: texture levels loaded for the size the picture is shown at. In the same files (`CMAC_TEXTURES_FOR_SCREEN`, off unless asked for).
- [Tequila](https://github.com/recompdev/tequila) v0.7.0 by recompdev and its contributors (GPL-3.0-or-later), `launcher/src/splash.ts` and `logo3d.ts`: the launcher's opening in test builds of December 2026, a logo as a solid of enamel and chrome, written anew. It was taken out on 2026-12-28.

## Parts taken for 3.0.0 · 2026-12-30

Paths without a folder are in `nvidia/cmac`. "Idea" means that no code was taken. Everything here is under the GPL-3.0-or-later unless a line says otherwise. A project without a link had no page that could be opened on 2026-12-31.

### [Clancy](https://github.com/ka1qux/clancy-larp) 3.1.6 by ka1qux and its contributors (`1de46de9`)

- Breaking car glass on RTX 50: which program to leave out, and the rule for it (`render/pipelines.rs`, `card.rs`). Idea. In `crates/cmac-gpu/src/pipeline/make.rs`.
- Card memory that Windows moved away comes back (`render/strayed.rs`, `stale.rs`, ideas from `hooks.rs` and `files_card.rs`, the shorter pause from the notes of 3.1.8). In `crates/cmac-gpu/src/residency/strayed.rs`. Off by default.
- Every program that draws tattoos is waited for (`pipeline/make.rs`). In `crates/cmac-gpu/src/cullfirst.rs` and `pipeline/make.rs`.
- Hotkeys a player can change (`gameinput/mouse.rs`). Idea. In `crates/cmac-hle/src/modules/gameinput/mouse/hotkeys.rs`.
- Five guards for places where the game can end: the end of an upload list, a request emptied while it is waited for, a shader freed while it is drawn with, room for the world's objects, the size of an entry (`engine/uploads.rs`, `requests.rs`, `shared_shader.rs`, `object_room.rs`, `apps/clancy/src/dead_ends.rs`, `entry_type.rs`): the places, the bytes compared, test cases. In `apps/cmac/src/title_guards/upload_list.rs`, `emptied_request.rs`, `drawn_shader.rs`, `world_objects.rs`, `entry_size.rs`. Off by default.

### [Mandy](https://github.com/MandyFR/mandy) by MandyFR, OreoFR and its contributors

- Six guards, by way of its files of the same names (v2.2.5). The places and the logic; the code is ours. In `apps/cmac/src/title_guards/`:
  - `many_doors.rs`, `no_model.rs`, `sound_effects.rs`, `lists_of_returns.rs`: first in COROQ v1.6.0 by EternalEXE
  - `light_cache.rs`: first in WingVIn (Radicle, `rad:z3LpR11DDTA6XyYrPfBAXGt4DGCho`; `89fc708`)
  - `cutscene_question.rs`: first in Darner
- Eight earlier guards, the count of texture memory, the sun's shadow around new things, a lighter way with ray tracing off, saves at high frame rates, colours in reflections, small things near the player and the light as the phone comes out (`0fa67fee4`, `8422e6cfb`, `915223629`, `73db5649a`, `5f9fd953c`, `7957a8217`, `e4fb84fb6`, `458c4b2c0`, `9d6fede03`, `d3a24fcf9`, `8f69786b5`, `548c33e53`, `e82516455`, `8e5c53967`, `6fb21350d`, `6503aa4fb`, `d41df1c7c`, `487f7eecb`, and `title_faults.rs`), these by OreoFR. The findings and the places; the code is written anew. In `apps/cmac/src/title_guards/` (`endless_search.rs`, `early_mark.rs`, `texture_records.rs`, `broken_halves.rs`, `script_end.rs`, `empty_pool.rs`, `unmade_pass.rs`, `late_leave.rs`, `still_things.rs`, `no_rays.rs`, `patience.rs`, `steady_corners.rs`, `phone_light.rs`), `apps/cmac/src/mips/count.rs`, `crates/cmac-gpu/src/driverwork.rs`, `pipeline/host.rs` and `crates/cmac-loader/src/gone_things.rs`.
- Three of the game's functions done sooner (`curves.rs`, `waits.rs`, `keys.rs`). In `apps/cmac/src/fast_title/`. Off by default. Mandy names larp-more-better v0.8.1 and COROQ for the idea behind `waits`.
- Mandy is built on larp; its own credits name more people.

### [Tequila](https://github.com/recompdev/tequila) by recompdev and its contributors

- 0.8.2: compute work beside the drawing, ideas from `larp-gpu` (`allocators.rs`, `host.rs`, `list.rs`, `list/thin.rs`). Written new in `apps/cmac/src/subrender/schedule/overlap.rs`, `crates/cmac-gpu/src/asynccompute.rs` and `barriers/compute.rs`. Off by default.
- 0.8.2, `rrraw.rs`: raw reflections accept a frame's rays that were numbered one picture earlier. In `crates/cmac-gpu/src/rrraw.rs`.
- 0.8.0: the idea of a mod page in the launcher and the open form of its lists. Code and look are new. In `apps/mudskipper/src/launcher/market.rs` and `market/` (from the top of the repository).
- `702ab48`: a picture that is read back lands only where the game asked for it. Idea. In `crates/cmac-gpu/src/resource/landing.rs`.

### [LARP More Better](https://github.com/larp-more-better/larp-more-better) 0.9.1

- The shortcut through the sun's shadow zones (`emit/by_hash/code.rs`, `hsm_cull_tests.rs`). Off by default.
- Compute beside drawing (`async_lend.rs`, `async_order_ring.rs`): the places of the calls, the mark, the wait that can be left out, empty completions. In the files named under Tequila. Off by default.
- 0.9.0, `audio_cmd_ring.rs`: eight places for the sound of a frame instead of two, the finding and the number. In `apps/cmac/src/title_guards/sound_places.rs`.

### [Yotikz](https://github.com/Kosko4578/yotikz) by yotikz_0 and its contributors

- Late texture reads at the game's own priority: idea from the notes of 4.5.7 and 4.5.8. In `crates/cmac-hle/src/modules/dstorage/late.rs`. Off by default.
- NVIDIA's helper thread set aside while no frames are generated: one line of logic from 4.6.1. In `crates/cmac-gpu/src/aside.rs`. Off by default.

### Darner by tyr0nsur and its contributors

- The graphics card's tables worked out as the game fills them (`views.rs`, `recorder.rs`). Idea. In `crates/cmac-gpu/src/tabletold.rs`.
- Scripts that use an object that is gone (`script_null.rs`), and a frame pool asked for before it is set up. In `crates/cmac-loader/src/script_null.rs` and `frame_pools.rs`. The second also after `larp-dilih`, a fork of larp by dilih (`62dfe406`).
- A shader the driver never finishes (`20b353ba`, by trustno1-coder, by way of Tequila `70a3d42`). Idea. In `crates/cmac-gpu/src/pipeline/stuck.rs`.

### [Revive](https://github.com/VictoryX-dev/Revive) (GPL-3.0)

- Draw commands the game has not filled in yet, and leaving lone dispatches out (`vx-gpu/src/indirect.rs`, `draw.rs`, `a11e0fe1` to `33103b0c`). Idea. In `crates/cmac-gpu/src/indirect.rs`. Off by default.

### [Suspect](https://github.com/DKSus17/Suspect) by DKSus17 (`53365dd5`), and those it carries

- Five guards of PengVIn (GPL-3.0; Radicle, `rad:z2K8fticzSEZb5PF9YDFk2GHY3V3b`; `event_pool.rs`, `vehicle_lod_distances.rs`, `x3d_fixes.rs`, `entity_components.rs`, `page_transitions.rs`; its `x3d_fixes.rs` names mythical-larp and VIne-xmem). In `apps/cmac/src/title_guards/` (`event_pool.rs`, `vehicle_distances.rs`, `interior_bounds.rs`, `entity_parts.rs`, `page_transitions.rs`, `site.rs`).
- A clean end after a crash: DropItLikeItsHot by ParkerMcI (`crash_exit.rs`, `15c3e4a`). In `crates/cmac-loader/src/crash_exit.rs`.
- The second place of the list of drawn objects: grosterr, vodka #96, by way of Darner (`3a2e403d`). In `apps/cmac/src/title_guards.rs` and `crates/cmac-game/src/hooks.rs`.

### Others

- COROQ 1.5.1 by EternalEXE, by way of Tequila 0.8.0 (`ray_scene.rs`): with ray tracing off, the scene for rays is not built. The finding and its measurements. In `apps/cmac/src/title_guards/no_rays.rs`.
- vodka by skuza (0.8.1 `parachute_guard.rs`, 0.9.1 `script_guard.rs`), the LinkoArts fork of larp, and clancy-larp (`c1b11e4a1`, `14749f486`): scripts of missions that use an object that is gone. In `crates/cmac-loader/src/script_null.rs` and `script_guard.rs`.
- [VISE](https://github.com/letilav0/VISE) 1.2.0 by letilav0, **MIT**, shipped with its script library; inside it ViceHook 0.9.1 research, **MIT**, Copyright (c) 2026 Ethan Aldrich. Both licence files are installed with it.
- [RenoDX](https://github.com/clshortfuse/renodx) by clshortfuse, **MIT**, Copyright (c) 2025 Carlos Lopez Jr., by way of LARP More Better: its colour library (`shaders/hdr/renodx`, unchanged at `bfdb52d`, its licence beside it) is compiled into the HDR step, `shaders/hdr/join.hlsl` and `crates/lmb-shader/src/emit/join/hdr_join.ll`.
- [VI-Ultrawide](https://github.com/outcome/VI-Ultrawide) by outcome, **MIT**, Copyright (c) 2026 PicaroDL. In `crates/cmac-ultrawide`.
- **NVIDIA Image Scaling SDK** 1.0.3, **MIT**, Copyright (c) 2022 NVIDIA CORPORATION & AFFILIATES. In `crates/cmac-gpu/src/nis`, its licence beside it.
- vodka 0.8.1 (`a093b0d`): a filter of the sound decoder in AVX2. In `crates/cmac-opus/src/silk_fir_avx2.h`.

### Small stability fixes

- Vodka Continued by ClemEsBot1 and its contributors:
  - the shared pool's page mappings are kept until the card is done with them (`5b614d92`, ClemEsBot1). In `crates/cmac-gpu/src/poolheap.rs`.
  - the two limits on how much one particle program may ask of the card, and which program (`2ceec4ff`, samblian). The code is ours. In `crates/cmac-gpu/src/indirect/cap.rs`.
  - infinite reflection samples stay bright instead of turning black (`5f4b424e`, FIocker, after LARP More Better pull request 554 by Bionov). In `crates/cmac-gpu/src/rrraw/energy.rs`.
- The noise of the material masks: Bionov, LARP More Better pull request 552, by way of Suspect 3.2.1. One line in `f0c91b4d2578f5bf.compute.hlsl`, in `shaders/replace` and `shaders/promoted`.
- The game's idle threads raised a little, so that a busy processor does not starve the world's loader (`30f2e789`, grosterr, Darner's `placement.rs`). The rule only. In `crates/cmac-hle/src/modules/placement.rs`. Off by default.

### Lamp shadows, in `shaders/replace`

- The lighting's own shadow byte (`shadow_atlas_byte.hlsli` and the seven programs that include it): DexterZoo for [Jaxe](https://github.com/JaxeMaster/Jaxe) (pull request 364), by way of Vodka Continued (`fce3f097`).
- The waits in `559d9f0184e15fe3`, `0e64f14fae060d04` and `96ccb14ef981fd85`: OreoFR (Mandy), ka1qux (Clancy `2f3f9f6`) and COROQ, by way of Suspect (`d0f71dd4`, `f5610643`).
- The tile's place read from the lane that wrote it (`shadow_rays_tile_entry`): vodka #1601, after hodenbaer #2460, by way of Darner (`cd1ef4ba`).
- A tile judged by all its pixels (`07c93bfb77fecebb`, `4e816e1ef600ddcf`): trustno1-coder, Darner (`78d4dee8`, #1033, and `cd1ef4ba`).

### Mud-Vision

- Frame generation for Radeon by **Mud**, written for Mudskipper on top of its own GDFG. In `crates/cmac-gpu/src/gdfg/mudvision`. Off by default.
