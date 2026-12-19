# Credits

Mudskipper is made by **Mud** and **Cmac**. It stands on a great deal of other people's work. This page lists the projects it builds on, the forks it carries work from, and the libraries it ships, so that each author can see what was taken and under which licence.

Where code was taken, the commit that brought it in names the source commit and its author, and a comment beside the code names the project. The full record for the CMAC Engine, change by change, is in [nvidia/cmac-port-notes.md](nvidia/cmac-port-notes.md).

**The CMAC Engine**, the engine NVIDIA cards (and every card but AMD's) play, is built on **larp** (GPL-3.0-or-later), with work carried from the forks below. The name is ours; the source, its authors and its licence are larp's, and every file taken from it keeps its notices. Since 2026-12-12 its folder (`nvidia/cmac`), its crates (`cmac-*`), its program (`cmac.exe`) and its switches (`CMAC_*`) carry the CMAC name too; each upstream sync first runs `cargo xtask engine-names` on the upstream checkout, so its changes still meet ours file for file, and the credits stay as they are.

If something of yours is here and is credited wrongly, or not at all, please open an issue: we will fix it.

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
| **larp** by larpcity and its contributors (its own forge: [git.larpcity.xyz/larpcity/larp](https://git.larpcity.xyz/larpcity/larp); mirror: [github.com/larpcity/larp](https://github.com/larpcity/larp); earlier at gamingwithhomie/larp) | GPL-3.0-or-later | The engine NVIDIA cards (and every card but AMD's) play. `nvidia/cmac` is our copy of it, kept in step with its main branch, its release lines for NVIDIA and AMD, and selected pull requests from its forge. We call our build the **CMAC Engine**. In 1.3.1 AMD cards could also play its AMD release line (`release/amd-v1.3.1`) as it ships, copied into this tree with our menus added and packed with the files of its official Windows AMD package; that went before 1.4, and AMD cards play Mudskipper's own engine. |
| **VIctory** by Marvisak and its contributors | GPL-3.0-or-later | Where Mudskipper's own engine for AMD cards comes from: the loader, the runtime services, the Direct3D 12 back end and the shader recompiler. |
| **fxceless/victory-fork** and the people whose pull requests it carries | GPL-3.0-or-later | The fork this line of work started from. Neither it nor VIctory is online any more; their credit and licence stay here. |

## Forks and projects we carry work from

Each of these is a project in its own right. We took the parts named here, kept their authors' names with them, and put most behind a switch so a player can turn any one off.

| Project | Licence | What we took |
|---|---|---|
| **[vodka](https://github.com/skuza-oss/vodka)** by skuza and its contributors | GPL-3.0-or-later | Much of the CMAC Engine's speed and comfort work: frame pacing and submission in pieces; faster copies, descriptor and fed-heap paths; texture memory handling for 8 GB cards; the audio work; screen-effect toggles and world sliders; ray-tracing shader work and the shadow-atlas layout; deferred command lists and the cap on pipeline workers in play; explicit VSync; the game's reactive mask handed to DLSS (by Antigravity), AMD's RCAS and CAS sharpening of DLSS's picture (FidelityFX's algorithms, MIT, as vodka wrote them) and the mip bias that follows the upscaler's render size; the replacement-shader safeguard; the shader translator's optimiser passes (joined buffer reads, select and barrier folding, exact 16-bit rounding, mesh output counts and more); and, for the launcher, the ideas of PC checks, a components list, a console, update checks and plain crash messages. |
| **[MiniXS](https://github.com/Androtim/MiniXS)** by Androtim and its contributors | GPL-3.0-or-later | Memory work (the allocator's tuning, the guarded free, letting translations' host code go, the alias pool packer, tight texture alignment), the striped write watch, save retries on a locked file, the storage workers' priority, mouse-wheel scope zoom, Xbox trigger rumble through SDL, and fixes reviewed and carried from its releases. |
| **[larp-amd](https://github.com/iceboerg00/larp-amd)** by iceboerg00 and its contributors | GPL-3.0-or-later | larp on AMD cards: Radeon workarounds and fixes carried into the CMAC Engine on AMD (until it went from AMD cards in 1.4) and, by its own developer's hand, into Mudskipper's AMD engine. |
| **[Darner](https://github.com/tyr0nsur/Darner)** by tyr0nsur | GPL-3.0-or-later | NVIDIA speed work and the lighting stand-in used where ray tracing is off. |
| **[Kelvaroq](https://github.com/iamdarshg/kelvaroq)** by iamdarshg | GPL-3.0 | Its measured memory findings, carried into the CMAC Engine (2026-12-12, each behind a switch of its own, on by default since that evening): a new card copy of a buffer asks only whether the card has room, a page-pool mapping Windows will not commit whole is committed in pieces, and idle placed textures age by time as well as by frames. Its host RAM floor came earlier by way of larp. |
| **GIMZZY** (GimzzyLarpSrc) | GPL-3.0-or-later | The audio suite (decode-ahead, pooled buffers, mixer priority, denormal flushing), sending a submission as it is prepared, and the placement mover. |
| **DropItLikeItsHot** | GPL-3.0-or-later | Trimming the driver's shader cache from the working set, waiting in full for culling pipelines, and denormal handling. |
| **OceanDrive** | GPL-3.0-or-later | Shader translator work carried by vodka, and the merge of a barrier call's same-sync global barriers (by way of vodka v0.6.0, 2026-12-11). |
| **wizardslop** | GPL-3.0-or-later | Folding the engine's own sends into the title's submission. |
| **rison1337**, **Xmarc** and **recompdev** (tequila) | GPL-3.0-or-later | The shoreline's blue-fringe fix, the hitch line and the translator threads' priority, by way of vodka v0.6.0 (2026-12-11). |
| **[VI-Ultrawide](https://github.com/outcome/VI-Ultrawide)** by outcome | as stated in its repository | The ultrawide edits, built in as an option that is off by default. |
| **[larp-weather-fix](https://github.com/sov87/larp-weather-fix)** by sov87 | as stated in its repository | Read beside upstream's own weather fix, which is the one we ship. |
| **[DexNom/VIctory](https://github.com/DexNom/VIctory)** | GPL-3.0-or-later | Ray tracing fixes, cube gradients, sparse textures, the title profile and the PC FidelityFX bridge (Mudskipper's engine). |
| **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**, with work by romainhedouin | GPL-3.0-or-later | The ambient light idea and pipeline workers (Mudskipper's engine). |
| **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)** | GPL-3.0-or-later | Fixes carried into Mudskipper's engine. |
| **[myokex/victory-amd](https://github.com/myokex/victory-amd)**, with Spexivus, joroyt, tightfall and Joshua Odom | GPL-3.0-or-later | The guard over every view of a page, and reads into title memory (Mudskipper's engine). |
| **Geckomacabre** and **cxy0072019-sketch** | GPL-3.0-or-later | The texture read-back. |
| **Praisser** | GPL-3.0-or-later | Letting translations' host code go after the start, by way of MiniXS. |
| **VIda**, **VI-Patch**, **Boxon** and the other community builds the projects above credit | as each states | Fixes that reached us through the forks above, under their authors' names. |

Many single fixes come from pull requests on larp's forge. Their authors are named with each fix in the [port notes](nvidia/cmac-port-notes.md).

**[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only) was read to learn how the same title behaves under another layer. No code of it is here.

## Libraries shipped with Mudskipper

| Library | Licence | Where |
|---|---|---|
| **AMD FidelityFX SDK** 2.4.0 (FSR upscaling and frame generation) | MIT | `bin/fidelityfx-2.4.0/`, AMD's signed files, unchanged |
| **D3D12 Memory Allocator** by AMD GPUOpen | MIT | `nvidia/cmac/crates/cmac-gpu/d3d12ma/`; its free-list search carries a fix from AMD's **VulkanMemoryAllocator** (MIT, 59734bb, by way of LarpCity #3700; 2026-12-12) |
| **libopus** 1.5.2 by Xiph.Org and contributors | BSD 3-Clause | `nvidia/cmac/third-party/opus-1.5.2/` |
| **libdeflate** 1.27 by Eric Biggers | MIT | `nvidia/cmac/third-party/libdeflate-1.27/`, which Mudskipper's engine builds too (`crates/mudskipper-deflate`, `MUD_LIBDEFLATE`, 2026-12-13) |
| **mimalloc** 3 by Microsoft | MIT | built from the `libmimalloc-sys` crate's copy (`Cargo.lock`): both engines' allocator for Rust's blocks (Mudskipper's engine since 2026-12-13, `MUD_MIMALLOC`) |
| **SDL** 3 | zlib | packed with the CMAC Engine for PlayStation controllers |
| **DirectX Agility SDK** by Microsoft | Microsoft's licence for it | packed with the CMAC Engine |
| The Rust crates named in `Cargo.lock` | each crate's own (mostly MIT or Apache-2.0) | built in |

Each library's licence text is kept beside its files.

## Not shipped

**NVIDIA DLSS and Streamline** are NVIDIA's. Their files are not in this repository and are never downloaded. The release's `mudskipper.exe` carries NVIDIA's DLSS and Streamline runtime files with their licence texts, under NVIDIA's licence for them; a build made from this repository has them only if you add your own copy (a `dlss` folder, see the README).

**The game** is not here in any form, and never will be. See [docs/asset-policy.md](docs/asset-policy.md).

## Music

The launcher's **opening tune** was made by **m3dw1g**. It plays when the launcher opens, whichever engine the card plays (AMD and NVIDIA), and the launcher's Info page credits it too.

## Tools

The **DirectX Shader Compiler** builds the replacement shaders. Much of this project's own code was written with [Claude Code](https://claude.com/claude-code).

## Thanks

To every tester who sent a log, and to everyone whose fixes we carry.

## Licence

Mudskipper is free software under [GPL-3.0-or-later](LICENSE), as larp and VIctory are. The files that licence does not cover are named in [docs/asset-policy.md](docs/asset-policy.md).

## Local 1.6 trial · 2026-12-17

- vodka v0.7.7 (6a4f304a73eb96a7ba3504a956ec93f4d6527614, GPL-3.0-or-later). The GPU work adapts staged and transient table caching, stripe snapshots and flat bundle reuse (draw.rs, descriptor.rs), dedicated RT slabs, prebuilt BLAS compaction (including upstream 0d66ded8f507), spare trimming and driver warming (heaps.rs, rt.rs, host.rs and drivercache.rs). The launcher follows the preparation and discovery code, graphics-presets.ts and the runtime catalog in runtimes.rs. The trial uses its own device, cache and submission lifetimes.
- Tequila (49973e7f50b6cb96efb03f3d2658d59bf44b4f96). Reference for heap feedback waits, hybrid worker policy and pipeline residency. This port retains its own wake and retirement rules.
- VISE (c7dbaae95db574380e746c29ef195404c1e40a88, MIT). The mod menu uses the documented core runtime API. Since 2026-12-18 the launcher carries the stock kit (`apps/mudskipper/build.rs` `vise_pack`) and installs it with the upstream licence notices for the core, Dear ImGui, Lua and Luau in `VISE\notices`. It replaces our own F11 mod menu, removed from both engines.
- vodka v0.7.7's Mods and Saves pages (`launcher/src/pages/mods.ts`, `pages/saves.ts`, `src-tauri/src/mods.rs`, `src-tauri/src/save_import.rs`; GPL-3.0-or-later) are followed section by section in `apps/mudskipper/src/launcher/window/library.rs` (2026-12-18).
- The component catalog also references the Menyoo DX12 and Online 4.3.1 release packages. These separate, optional downloads are not bundled code.
- The optional Discord presence client uses the public discord-rpc protocol (MIT). It sends the activity and elapsed time to a locally running client.
- DarlingLucia 2.4.9 inspired the small card heap comparison. CMAC checks the active adapter before choosing a heap size.

## Launcher revamp · 2026-12-18

- vodka v0.7.7 (GPL-3.0-or-later). Home's compact updater (version, check, the new version with Install, the download's progress, restart and retry) and the Play settings menu beside PLAY (prepare and play, play now, play without mods, mods) follow vodka's launcher updater and launch menu. Both call Mudskipper's own updater and start paths.
## Launcher Settings page · 2026-12-18

- vodka v0.7.7 launcher (skuza-oss/vodka, GPL-3.0-or-later). The Settings page follows its layout: groups that open and close with a summary and a count of changes, the search over every setting, the changed settings with a reset for one, a group or all, and the video memory meter. The Advanced and Experimental rows map vodka's fields onto CMAC's own switches and the in-game menu's settings. The graphics presets were transcribed earlier (2026-12-17).

## In-game settings · 2026-12-18

- The F1 settings audit used vodka v0.7.7 (6a4f304a73eb96a7ba3504a956ec93f4d6527614, GPL-3.0-or-later), particularly the F10 categories and control choices in `settings/menu.rs`. Mudskipper draws its own panel and uses its own settings and input handlers.
- The same version's `larp-game/src/settings.rs` and `larp-hle/src/settings.rs` supplied the first-person field of view steps, panel sizes and stick settings. The input adaptations draw on `mouselook.rs`, `modules/gameinput/sticks.rs`, `modules/gameinput/mnk.rs` and `settings/menu.rs` for gameplay detection, stick response, aim sensitivity and sprint timing.
- The free-roam rain option adapts vodka's `apps/larp/src/rain.rs` and `larp-game/src/hooks.rs` through the existing weather update. This follows upstream work #2326 and #1652 (GPL-3.0-or-later), based on Larp Universal Rain Fix (MIT). The performance alert thresholds come from vodka's `larp-gpu/src/overlay/advisor.rs` and use Mudskipper's measurements.

## Optional components · 2026-12-19

- vodka v0.7.7 (skuza-oss/vodka, 6a4f304a73eb96a7ba3504a956ec93f4d6527614, GPL-3.0-or-later), `crates/larp-gpu/src/streamline.rs` and `dlssfg.rs` and the launcher's `process/runtimes.rs`. CMAC's loading of the third-party MFG Unlocker (its residency, its first-start menu marked seen, Streamline's most lifted while it is loaded, kept apart from DLSS INT8's frame generation) and of the community DLSS INT8 runtime for RTX 20 and 30 cards (its modes, its settings file and its load before NGX or Streamline start) follow vodka's `load_mfg_unlocker`, `mfg_unlocker_loaded`, `mark_mfg_menu_seen` and `load_dlss_int8`. The MFG Unlocker (dashdogy/MFG-Unlocker) and the DLSS INT8 runtime (sdli1995/dlssg_for_sm86) are separate downloads from their own releases, installed by Ready Check where a player asks, and are not bundled.
