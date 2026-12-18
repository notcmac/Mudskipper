# Mudskipper

**Play your own copy of an Xbox Series title on a Windows PC.** One file, `mudskipper.exe`, with two engines inside: one built for **AMD Radeon** cards and one built for **NVIDIA GeForce RTX** cards. The launcher looks at your card and starts the engine made for it.

[![Latest release](https://img.shields.io/github/v/release/notcmac/Mudskipper?label=release&color=e8590c)](https://github.com/notcmac/Mudskipper/releases/latest)
[![Discord](https://img.shields.io/badge/Discord-join%20the%20server-5865F2?logo=discord&logoColor=white)](https://discord.com/invite/UjhwgXUuue)
[![Licence: GPL-3.0-or-later](https://img.shields.io/badge/licence-GPL--3.0--or--later-2b7489)](LICENSE)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078d6)

> Mudskipper contains no game files, code or assets, and never will. You need your own legally obtained copy of the game. This is an independent open-source project, not affiliated with or endorsed by the game's developer or publisher, Microsoft, NVIDIA or AMD. Please read the [legal notice](#legal).

<!-- The launcher's pictures (2026-12-12, the public launch; drawn again from 1.5 on 2026-12-13): drawn by its own
     render test (`embedded_assets_decode_and_tabs_render`, MUD_LAUNCHER_SHOTS) with sample PCs, and kept as files
     of the v1.5.0 release, not in the repository: the asset policy allows only text here. -->
<p align="center">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/v1.5.0/launcher-home-nvidia.png" alt="The launcher's Home page on an NVIDIA card: ready to play, with the row of checks along the bottom" width="49%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/v1.5.0/launcher-home-amd.png" alt="The launcher's Home page on an AMD card" width="49%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/v1.5.0/launcher-pc-checks.png" alt="PC Checks: driver, page file, shader cache and Windows settings, each with a fix" width="49%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/v1.5.0/launcher-settings.png" alt="Settings: upscaler, frame generation, frame cap and more" width="49%">
</p>

**[Download the latest release](https://github.com/notcmac/Mudskipper/releases/latest)** &nbsp;|&nbsp; **[Join the Discord](https://discord.com/invite/UjhwgXUuue)** &nbsp;|&nbsp; [What's new in 1.6.0](docs/release-notes/v1.6.0.md)

## One file, everything inside

There is nothing to install, unzip or download on the side. `mudskipper.exe` carries:

- **the launcher**, which checks your PC, prepares the game's shaders and starts the game;
- **two engines**: Mudskipper's own engine for AMD Radeon cards, and the CMAC Engine for NVIDIA cards;
- **the upscalers**: NVIDIA's DLSS, DLSS frame generation and Reflex files, and AMD's FidelityFX (FSR) files;
- **the extras**: PlayStation controller support, the in-game menus in nine languages, and the VISE mod menu.

Put it in the game's folder and double-click it. The launcher reads your graphics card and picks the engine by itself:

| Your graphics card | The engine that plays | Upscaling and frame generation |
|---|---|---|
| **AMD Radeon** | **Mudskipper engine** | FSR 4 (RX 9000) or FSR 3.1, Mudskipper's own frame generation, Anti-Lag 2 |
| **NVIDIA GeForce RTX** (and any card that is not AMD) | **CMAC Engine** | DLSS, DLSS frame generation, Reflex |

Two engines, not one engine stretched over both: each is tuned for its own hardware, and they share the same menus, keys and launcher, so the game feels the same on either.

---

## AMD side: the Mudskipper engine

**Mudskipper's own engine, built by Mud for this project.** It is made to get the best performance and the best picture a Radeon card can give today, and every part of it is tuned for AMD's hardware.

- **FSR 4 on RX 9000 cards, FSR 3.1 on the rest.** AMD's own FidelityFX files are packed in, signed and unchanged.
- **Mudskipper's own frame generation.** Extra frames are made from the game's own motion data and shown on their own lane, with the HUD kept still. It's switched on and off in F1.
- **AMD Anti-Lag 2** for a quicker response.
- **Ray tracing on the card's ray-tracing hardware**: reflections and shadows.
- **Its own shader translator.** The console's GPU programs are turned into DirectX 12 for your Radeon, and the launcher compiles them before you play.
- **Memory and frame-time work.** Less video memory used, steadier frames, no audio crackle in heavy scenes, and a watcher that names the cause if the card stalls.
- **Mods.** `.dll` and `.asi` mods in a `mods` folder load as the game starts, just as on the NVIDIA side.
- **The same menus as NVIDIA.** F1 settings, the F3 performance panel and the VISE mod menu look and work the same on both engines.

### The first start on AMD: translate, then warm

The console's GPU programs can't run on a PC graphics card as they are. Before your first game, Mudskipper turns them into DirectX 12 code for your Radeon, and AMD's driver builds the game's pipelines from that code. The first time you press **Play**, choose **Compile now** (or turn on **Always compile pipelines before playing**). The bar goes through two steps:

1. **Translating shaders.** Mudskipper's own translator converts each of the game's GPU programs and keeps the result in its shader cache. This takes a few minutes. If you stop it, it carries on from where it was the next time.
2. **Warming every known pipeline.** AMD's driver compiles about 88,000 pipelines from those shaders and keeps them in its own shader cache. This is about 13 minutes on a 16-thread processor such as a Ryzen 7 9800X3D. A processor with half the threads takes about twice as long.

Plan on 10 to 20 minutes in all; then the game starts, free of shader stutter. **PLAY NOW** on the bar starts the game at any point. With **Always compile pipelines before playing** on, the game's start screen then waits until the pipelines are made, and pressing X or A there tells you why.

It happens once. It runs again after a new graphics driver (which empties the driver's cache), if you clear the shader cache in AMD Software, or after a Mudskipper update that changes the translator. The release notes say when that is.

> **Give it a few games.** The compile covers every pipeline the launcher knows of, but your first few games can still meet new ones: a place, a mission or an effect you haven't seen yet. Each new one is kept, so it stutters only that once. Play a few sessions, or for a while, and the stutter goes away for good.

---

## NVIDIA side: the CMAC Engine

**The CMAC Engine is not a copy of one port.** It starts from LarpCity's open-source engine and brings together the core work of the major open-source projects for this title: vodka, MiniXS, larp-amd, Darner, Kelvaroq, VI-Ultrawide and many single fixes from their contributors. Each is credited by name in [CREDITS.md](CREDITS.md), down to the change ([port notes](nvidia/cmac-port-notes.md)). On top of that sits a large body of our own work:

- **DLSS, DLSS frame generation and Reflex**, NVIDIA's own, packed in. Frame generation doesn't rebuild its frames when the HUD changes (a vehicle spawned, a menu switched), which used to cause a hitch of 40 to 57 ms.
- **The speed pack, on by default.** Faster shader maths, a lighter render-context clear on Intel processors, tighter texture memory, buffers moved back to the card when there is room, and cached lookups while command lists are translated. Any one can be turned off (see [Extra settings](#extra-settings)). The game's own anti-aliasing stays on since 1.5: leaving it out changed the picture, and benchmarks showed the pack is faster without it.
- **Memory work for every card size**: card copies that ask only whether the card has room, memory committed in pieces, idle textures aged out on time as well as frames.
- **Mudskipper's menus.** The F1 settings menu, the F3 performance panel and the VISE mod menu, the same as on AMD.
- **A faster first start** (below), and **ray tracing**, with Darner's lighting stand-in where ray tracing is off. Ultrawide output is an option.

### Against LarpCity and vodka

One tester's RTX 5080 ran the same route, at the same settings, through each NVIDIA build (RTSS, about 85 seconds each):

| Build | Average | 1% low | 0.1% low |
|---|---|---|---|
| **Mudskipper 1.5 (CMAC Engine)** | **49.9 fps** | **29.1** | **24.2** |
| vodka | 46.1 fps | 23.8 | 19.7 |
| LarpCity's main build | 41.3 fps | 14.4 | 4.0 |

The 1% and 0.1% lows are the stutter figures: the higher, the smoother. LarpCity and vodka were run the evening before, before that PC's page file was set to a fixed size, so their lows may be a little better on a fixed page file. Yours will differ with your processor.

### The first start on NVIDIA: 10 to 15 minutes, once

The first time you press **Play**, choose **Compile now**. The launcher prepares every one of the game's pipelines for your card, so you never stutter on a new shader in play. It is quicker than LarpCity's own first start, compiling up to 16 pipelines at once on most PCs. What you will see:

1. **A few minutes to reach about 2,500.** These are the ones the rest are built from.
2. **A jump to about 58,000.** That happens quickly.
3. **The rest over the next few minutes.**

Plan on 10 to 15 minutes in all. It happens once. It runs again only after a new graphics driver, or an update that changes the engine's shaders, and the release notes say when that is.

> **Give it a few games.** The compile covers every pipeline the launcher knows of, but your first few games can still meet new ones: a place, a mission or an effect you haven't seen yet. Each new one is kept, so it stutters only that once. Play a few sessions, or for a while, and the stutter goes away for good.

---

## The launcher

The launcher is where Mudskipper starts, and it does the setup for you.

- **It tells you what's wrong before you play.** A row of checks along the bottom turns green when you're ready. Click any amber or red one and it opens the page that fixes it.
- **PC Checks** looks at your graphics driver, page file, shader cache and Windows settings, and offers to fix each one in a click. On a lower-end PC it can apply recommended settings for your card.
- **No shader stutter.** It compiles the game's pipelines before you play, with a progress bar and an honest time left. If **Always compile pipelines before playing** is off, Play asks you to turn it on first. With it on, the game's start screen waits until every pipeline is made: pressing X or A there shows why, instead of starting.
- **Settings for everything**: upscaler, frame generation, frame cap, Reflex or Anti-Lag, ray tracing, field of view, screen effects and controls. Each engine shows only the settings it uses.
- **Your saves are safe.** Before every Play it backs up your saves (the newest 10 are kept). It can also start a fresh game or import a save.
- **A Console and bug reports.** You can watch the game's live output. One button makes a bug report zip, with your Windows user and computer names taken out.
- **Updates**: it tells you when a new Mudskipper is out, and nothing is downloaded until you say yes.
- **Nine languages.** It is friendly and readable, and it stays open while you play.

## What you need

- Windows 10 or 11 (64-bit) and a processor with AVX2
- An NVIDIA RTX or AMD Radeon card with **8 GB** of video memory or more (12 GB or more recommended) and **Resizable BAR** turned on in the BIOS. On an 8 GB card, play at 1080p with ray tracing **Off**: Windows gives the game only about 6.3 to 6.8 GB of it, and ray tracing overflows that.
- **32 GB of RAM** (64 GB recommended; a 16 GB PC gets lighter settings by itself)
- A fixed page file of 32 GB (32768 MB) or more, set by hand or by **PC Checks** (one that Windows sizes grows while you play, and that stutters)
- Your own copy of the game

## Get playing

1. Download `mudskipper.exe` from the [latest release](https://github.com/notcmac/Mudskipper/releases/latest). That one file is all you need.
2. Put it in the game's folder: the one with `MicrosoftGame.config` in it.
3. Double-click it. If Windows says it protected your PC, click **More info**, then **Run anyway**. The launcher opens, finds the game and your card, and shows its checks.
4. Press **Play**. The first time, choose **Compile now** and let it finish (see the first start on [AMD](#the-first-start-on-amd-translate-then-warm) or [NVIDIA](#the-first-start-on-nvidia-10-to-15-minutes-once)).
5. In the game, press **F1** for the settings menu.

Your saves, settings and logs are kept in `%LOCALAPPDATA%\mudskipper`. The best settings for every RTX 20 to 50 and Radeon RX 6000 to 9000 card are in `BEST-SETTINGS.txt` on each release, and in [docs/best-settings-by-card.md](docs/best-settings-by-card.md).

**Before playing,** close programs that use the graphics card or a lot of memory, such as browsers with many tabs or screen recorders. Windows gives the game less video memory while they run.

### Extra settings

Engine switches go in the text box at the bottom of **Settings > Performance**, as `NAME=value`, several separated by `; ` (for example `MUD_SKIP_INTRO=1`). Delete one to go back to its default. `CMAC_SPEED_PACK=0` turns the NVIDIA speed pack off. Every switch of both engines is listed in [docs/parity-matrix.md](docs/parity-matrix.md). The AMD engine's switches are explained in [docs/reference.md](docs/reference.md), and the CMAC Engine's in [nvidia/cmac/docs/environment-variables.md](nvidia/cmac/docs/environment-variables.md).

## Keys in the game

| Key | What it does |
|---|---|
| `F1` or `F10` | Settings menu |
| `F3` or `F9` | Performance panel (frame rate, card and memory use): small, full, off |
| `F5` | Your PC's specs |
| `F7` | First person |
| `F2` | Start or stop recording (the frame numbers, to a file) |
| `F4` | Mark this moment in the log (handy for bug reports) |
| `F6` | Free or lock the mouse |
| `F8` | Car camera centring: auto, stays put, the game's own |
| `Insert` | VISE mod menu |

**Mod menu on a controller:** hold `RB` and press left on the d-pad (VISE's own binding, set in its menu). Turn VISE, its plugins and scripts on or off on the launcher's Mods page. A PlayStation controller works too, with its buttons, light bar and adaptive triggers.

## If something goes wrong

| Problem | What to do |
|---|---|
| The launcher's bottom row is not all green | Click the amber or red check: it opens the page that fixes it. |
| Windows Defender blocks or deletes `mudskipper.exe` | A false alarm: the file is not signed and carries other programs inside it. Restore it and add the game's folder to Defender's exclusions, or [build it yourself](#build-it-yourself). |
| Stutters | Let the launcher compile the pipelines (Play, then **Compile now**). After a new graphics driver this runs again. The first few games can still find new pipelines; each is kept, so play a few sessions and it settles. Check that the page file is a fixed size (**PC Checks**). |
| The game won't start or crashes | The launcher says the likely cause when the game closes. If that does not help: **Settings**, **Performance**, **Safe settings**, then try again. |
| "Device Removed" on NVIDIA | Open **PC Checks**: it raises the driver's shader memory for you. More: [On an NVIDIA RTX card](docs/reference.md#on-an-nvidia-rtx-card). |
| Low frame rate | Pick a faster upscaler setting (DLSS Balanced, or FSR Balanced) or lower ray tracing under **Settings**, **Graphics**. Your card's best settings are in `BEST-SETTINGS.txt`. |

To report a bug, press `F4` when it happens, make the launcher's bug report (**Settings**, **Console**, **Bug report**: a zip on your Desktop), and attach it to a [new issue](https://github.com/notcmac/Mudskipper/issues/new/choose). What each crash code means: [docs/crash-guide.md](docs/crash-guide.md). For quick help, ask on [Discord](https://discord.com/invite/UjhwgXUuue).

## Build it yourself

You can build `mudskipper.exe` from this repository yourself. You need [Rust](https://rustup.rs/) (the version is pinned in `rust-toolchain.toml`) and Visual Studio Build Tools with "Desktop development with C++".

```powershell
git clone https://github.com/notcmac/Mudskipper.git
cd Mudskipper

# 1. The CMAC Engine, for NVIDIA. Build it first: mudskipper.exe packs it inside.
cd nvidia\cmac
cargo build --locked --release -p cmac
cd ..\..

# 2. Mudskipper, its AMD engine and the launcher.
cargo build --locked --release -p mudskipper
```

The program is `target\release\mudskipper.exe`. NVIDIA's DLSS and Streamline files are not in the repository. To pack them in, put your own copy in a `dlss` folder at the top of the repository before step 2. Without them, NVIDIA cards use FSR instead. AMD's FidelityFX files are in `bin/` and are packed in by themselves.

| Folder | What is in it |
|---|---|
| `apps/mudskipper` | The launcher and the program that runs the game |
| `crates/` | The Mudskipper engine (AMD): graphics, shader translation, loader, runtime services, the shared menus |
| `nvidia/cmac` | The CMAC Engine (NVIDIA) |
| `docs/` | The documentation. Start at [docs/README.md](docs/README.md) |
| `locales/` | The launcher's and menus' text in nine languages |
| `xtask/` | The repository's own checks |

## Contributing: forks, pull requests and issues are welcome

Mudskipper is open source under the GPL, and it is meant to be built on.

- **Fork it**, build it, change it. The licence lets you share your changes as long as you keep them open too.
- **Pull requests are welcome**: fixes, speed, new hardware, translations. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. It covers the local checks to run and the one rule that is never bent: nothing from the game goes into this repository.
- **Issues**: bug reports (with the launcher's bug report zip) and ideas, through the [issue templates](https://github.com/notcmac/Mudskipper/issues/new/choose).
- **Security problems**: please report them privately, as [SECURITY.md](SECURITY.md) explains.
- **Talk to us** on [Discord](https://discord.com/invite/UjhwgXUuue).

## Credits

Mudskipper is made by **Mud** and **Cmac**, on top of a great deal of other people's work:

- **[larp](https://git.larpcity.xyz/larpcity/larp)** by larpcity and its contributors (GPL-3.0-or-later): the open-source engine the CMAC Engine starts from.
- **VIctory** by Marvisak and its contributors, and **fxceless/victory-fork**: the open-source line the Mudskipper engine grew from. Neither repository is online any more; the credit and their licence (GPL-3.0-or-later) stay.
  <!-- 2026-12-13, the public launch: both links answered 451 (taken down), so the names stay as plain text. -->
- **[vodka](https://github.com/skuza-oss/vodka)**, **[MiniXS](https://github.com/Androtim/MiniXS)**, **[larp-amd](https://github.com/iceboerg00/larp-amd)**, **[Darner](https://github.com/tyr0nsur/Darner)** and **[Kelvaroq](https://github.com/iamdarshg/kelvaroq)**: projects whose speed, memory, picture and AMD work we carry.
- GIMZZY, DropItLikeItsHot, OceanDrive, VI-Ultrawide, DexNom, Belobug, FQY55kai, myokex and many more.
- The launcher's opening tune is by **m3dw1g**.

**[CREDITS.md](CREDITS.md) has the full list**: every project, its licence and what we took from it. If something of yours is here and is credited wrongly, or not at all, open an issue and we will fix it.

## Legal

**No game content.** This repository and its releases contain no game code, game data, game assets, encryption keys or any other copyrighted material from the game or the console. Mudskipper does not help anyone obtain, download, unlock or share games, and requests for game files are not answered.

**Bring your own copy.** You need your own legally obtained copy of the game, and you are responsible for how you obtain it. Mudskipper does not condone, encourage or support piracy in any form. Please make sure your game files are acquired legally, as the laws where you live require. Mudskipper and its developers accept no responsibility for illegally obtained game files or their use.

**Independent and unaffiliated.** Mudskipper is a free, independent, open-source compatibility project. It is not affiliated with, endorsed, sponsored or approved by the game's developer or publisher, Microsoft, Xbox, NVIDIA or AMD. All product names and trademarks belong to their owners and are used only to say what Mudskipper works with.

**Single-player.** The mod menu is for single-player play on your own PC.

**No warranty.** Mudskipper is provided as is, without warranty of any kind, as sections 15 and 16 of its licence say. You use it at your own risk. The launcher backs up your saves before every Play, and keeping your own backups is wise too.

**Rights holders.** If you believe something in this repository or one of its releases infringes your rights, please open an issue (or contact us on Discord) with the details. We will look into it promptly and remove material where that is right.

## Licence

Mudskipper is free software under the **GNU General Public License v3.0 or later**, as larp and VIctory are: see [LICENSE](LICENSE). The third-party files it carries keep their own licences, which are kept beside them and listed in [CREDITS.md](CREDITS.md):
- AMD FidelityFX (MIT);
- D3D12 Memory Allocator (MIT);
- libopus (BSD);
- libdeflate (MIT);
- SDL (zlib);
- NVIDIA's DLSS and Streamline runtime files in the release `mudskipper.exe` (NVIDIA's licence, whose text ships with them).

The files the GPL does not cover are named in [docs/asset-policy.md](docs/asset-policy.md).
