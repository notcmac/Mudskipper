# Credits

Mudskipper is made by **Mud** and **Cmac**. It stands on a great deal of other people's work. This page lists the projects it builds on, the forks it carries work from, and the libraries it ships, so that each author can see what was taken and under which licence.

Where code was taken, the commit that brought it in names the source commit and its author, and a comment beside the code names the project. The full record for the CMAC Engine, change by change, is in [nvidia/cmac-port-notes.md](nvidia/cmac-port-notes.md).

**The CMAC Engine**, the engine NVIDIA cards (and every card but AMD's) play, is built on **larp** (GPL-3.0-or-later), with work carried from the forks below. The name is ours; the source, its authors and its licence are larp's, and every file taken from it keeps its notices. Since 2026-12-12 its folder (`nvidia/cmac`), its crates (`cmac-*`), its program (`cmac.exe`) and its switches (`CMAC_*`) carry the CMAC name too; each upstream sync first runs `cargo xtask engine-names` on the upstream checkout, so its changes still meet ours file for file, and the credits stay as they are.

If something of yours is here and is credited wrongly, or not at all, please open an issue: we will fix it.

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
