<h1 align="center">
  Mudskipper 3.0<br>
  <a href="https://github.com/notcmac/Mudskipper/releases/latest"><img src="https://img.shields.io/github/v/release/notcmac/Mudskipper?label=release&color=e8590c" alt="Latest release"></a>
  <a href="https://github.com/notcmac/Mudskipper/releases"><img src="https://img.shields.io/github/downloads/notcmac/Mudskipper/total?color=ff5c8a" alt="Total downloads"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-GPL--3.0--or--later-2b7489" alt="Licence: GPL-3.0-or-later"></a>
  <a href="https://discord.com/invite/UjhwgXUuue"><img src="https://img.shields.io/badge/Discord-join%20the%20server-5865F2?logo=discord&logoColor=white" alt="Discord"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078d6" alt="Windows 10 and 11">
</h1>

<p align="center"><b>Play your Xbox Series game on a Windows PC, on GeForce RTX or Radeon.</b><br>One setup, one launcher, free and open source.</p>

<h3 align="center">A joint project by <a href="https://github.com/OnlyMud">Mud</a> and <a href="https://github.com/notcmac">Cmac</a></h3>
<p align="center">Mud builds the AMD Radeon side, Cmac builds the NVIDIA GeForce side. Both build on <b>one core engine</b> and share one launcher.</p>

<p align="center">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-3.0-play.png" alt="The launcher's Play page, ready to play" width="820">
</p>

<h3 align="center">
  <a href="https://github.com/notcmac/Mudskipper/releases/latest">Download Mudskipper 3.0</a> &nbsp;·&nbsp;
  <a href="https://github.com/notcmac/Mudskipper/releases/download/screenshots/mudskipper-3.0-launch-video.mp4">Download the launch video</a> &nbsp;·&nbsp;
  <a href="https://discord.com/invite/UjhwgXUuue">Discord</a>
</h3>

<p align="center"><a href="docs/release-notes/v3.0.0.md">What's new in 3.0</a> · <a href="docs/help.md">Help</a> · <a href="docs/README.md">Documentation</a></p>

---

## Performance

### AMD Radeon

| RX 7900 XTX, 4K output, FSR Performance | Average | Slowest 1% |
|---|---|---|
| **The whole benchmark route** | **62.0 fps** | 44.3 fps |
| **Downtown**, the heaviest part | **58.4 fps** | 40.5 fps |

<sub>Measured by Mud: Core i9-14900KF, drawn at 1920x1088, console (PS5 Pro) graphics, ray-traced shadows Low, **frame generation off**, one flight with the 3.0 build. Its Radeon work is part of 3.0.</sub>

### NVIDIA GeForce

| RTX 5070 Ti, 1440p, Quality preset | Average | Slowest 1% | Average against 2.2.4 |
|---|---|---|---|
| **Beer RR, Ray Reconstruction and Crisp on** | **54.1 fps** | 39.6 fps | +9% (was 49.4) |
| **The three off** | **64.4 fps** | 42.9 fps | +10% (was 58.6) |

<sub>Ryzen 7 9800X3D, 32 GB, DLSS Quality (drawn at 1712x960), ray tracing High, Reflex on, **frame generation off**, CMAC Native. Both versions flew the same route on the same PC with the same settings. Our smooth frame pacing, which is on when you play, was off in these flights; one flight with it on gave 53.9 fps with the three on.</sub>

The two tables use different routes, resolutions and settings, so they do not compare the cards. The Benchmark page gives you your own numbers. [How we measure](docs/how-we-measure.md).

## What you get

- **Sharper reflections.** On GeForce RTX, Beer RR hands the raw rays straight to Ray Reconstruction, so chrome and wet roads look sharper. It costs frames and has its own switch.
- **Frame generation on every supported card.** DLSS frame generation on RTX 40 and 50, Mudskipper's own on the others, and Mud-Vision as a second choice on Radeon (experimental).
- **Five clear presets.** Potato, Performance, Balanced, Quality and Best picture, with one marked for your card.
- **Shaders prepared before you play.** One progress bar. The first time takes about 8 minutes on our PC, and can take 10 to 15 or more on a slower one.
- **Ready Check.** It looks for the usual causes of crashes and low frame rates and offers a fix where there is one. Nothing changes until you agree.
- **Marketplace and mods.** Add a source, install a mod with one click, switch it off or remove it again. The VISE mod menu is included.
- **Benchmark.** It flies a fixed route by itself and measures your settings.
- **Save backups.** Changed saves are backed up before you play. The last ten backups are kept.
- **Twenty themes**, which the in-game menus wear too, and keys and controller combinations you can change.

<p align="center">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-3.0-settings.png" alt="Quick setup: the five presets and the everyday settings" width="32%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-3.0-ready-check.png" alt="Ready Check: the usual causes of crashes and low frame rates" width="32%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-3.0-cyberpunk.png" alt="The Play page in the Cyberpunk theme" width="32%">
</p>

## One core engine

Every card runs the same core engine. What sits on top of it depends on your card:

| Your card | On top of the core engine |
|---|---|
| **GeForce RTX** | Two options, chosen on the **Play** page. **CMAC Native**, the default, does part of the console's drawing work directly for your card, which takes load off the processor. **CMAC** is the standard way. |
| **Radeon** | Mud's Radeon work: its own shaders and memory handling, on by themselves, and the Mud-Vision frame generator if you pick it. |

Menus, settings and saves are the same everywhere. CMAC Native is not a separate engine, and its average fps is about the same as CMAC's: where the processor is the limit, slow moments are slightly shorter. [How it works](nvidia/cmac/docs/native-path.md).

## New for Radeon in 3.0

- **Mud-Vision, a frame generator built by Mud for Radeon.** 2x, 3x or 4x. Your real frames go to the screen right away and the extra ones follow, with special care for car shadows, glass, hair, wires, leaves and water. Anti-Lag 2 stays on while it runs. It is experimental: pick it under **Frame generation**.
- **Key shaders rebuilt for Radeon**, most of all for the RX 7000 series.
- **Less data copied to the card** every frame.
- **More textures kept ready** on 20 and 24 GB cards.
- **FSR picked for you:** FSR 4 on RX 9000, FSR 3.1 on RX 6000 and 7000.
- **A sharper Potato preset**, with full console textures.

## New for GeForce in 3.0

- **About 10% more fps than 2.2.4** on our RTX 5070 Ti, as the table above shows.
- **CMAC Native**, a new option on top of the core engine and the default on RTX cards.
- **Faster shaders for RTX 50** built in, and **Tune my card** to find them on RTX 20, 30 and 40.
- **Less video memory** needed on cards under 14 GB.

## Radeon and GeForce side by side

| | NVIDIA GeForce RTX | AMD Radeon |
|---|---|---|
| **Upscaling** | DLSS | FSR 4 on RX 9000, FSR 3.1 on RX 6000 and 7000 |
| **Frame generation** | DLSS on RTX 40 and 50, Mudskipper's own on RTX 20 and 30 | Mudskipper's own, or Mud-Vision (experimental) |
| **Low latency** | Reflex | Anti-Lag 2 (it steps aside while frame generation runs, except with Mud-Vision) |
| **Reflections** | Ray Reconstruction with Beer RR | the game's own ray tracing |
| **Tested on** | RTX 5070 Ti | RX 7900 XTX: 2.2.4 and the development build of 29 December. 3.0.0 itself: not yet |

## Install

1. **[Download the setup](https://github.com/notcmac/Mudskipper/releases/latest)**, the file that ends in `-Setup.exe`, and run it. It asks for no admin rights. The file is not signed, so Windows may show a warning: choose **More info**, then **Run anyway**.
2. Choose the folder your game is in: the one with `MicrosoftGame.config`.
3. Pick a preset, or keep the one marked for your card, and press **PLAY**.

In the game, **F1** opens the settings and **F3** shows the frame rate ([all keys](docs/keys.md)). The first few sessions can still stutter when a new place or effect appears.

> **You need your own copy of the game.** Mudskipper does not include it and does not help you get it. It is an independent open-source project, not affiliated with or endorsed by the game's developer or publisher, Microsoft, NVIDIA or AMD. Please read the [legal notice](#legal).

## What you need

- Windows 10 (version 2004 or newer) or 11, 64-bit
- A GeForce RTX, or a Radeon RX 6000 or newer, with 8 GB or more; 12 GB recommended. Turn on Resizable BAR in the BIOS if your board has it.
- A processor with AVX2: any Ryzen, or an Intel Core from the 4th generation (2013) on
- 32 GB of memory. 16 GB works with lighter settings.
- A page file of 32 GB (40 GB with 16 GB of memory). Ready Check can set it for you.
- Your own copy of the game, version 1.0.2.1, on an SSD
- 20 GB free for shaders, besides the page file

With 8 GB of video memory, play at 1080p with ray tracing off. Every other card is in [best settings by card](docs/best-settings-by-card.md).

**Not supported:** GeForce GTX, Radeon cards before the RX 6000, Intel Arc, online play. Linux and the Steam Deck are not tested. [More on compatibility](docs/help.md#will-it-work-with).

## Help

Open **Ready Check** first, then see [the usual problems](docs/help.md) or ask on [Discord](https://discord.com/invite/UjhwgXUuue). **Report a problem**, on the launcher's **Play** page, packs the logs, takes your Windows name and PC name out of them, and sends them to our Discord when you press **Send**.

## Documentation

[What's new in each version](docs/release-notes) · [Every launcher page](docs/launcher.md) · [Keys](docs/keys.md) · [How we measure](docs/how-we-measure.md) · [Build it yourself](docs/building.md) · [All documentation](docs/README.md)

## Contributing

Mudskipper is open source under the GPL, and it is meant to be built on. Fork it, build it, change it; the licence lets you share your changes as long as you keep them open too.

- **Pull requests are welcome**: fixes, speed, new hardware, translations. Read [CONTRIBUTING.md](.github/CONTRIBUTING.md) first. It covers the checks to run and the rule that comes first: never send anything from the game.
- **Bugs and ideas** go through the [issue templates](https://github.com/notcmac/Mudskipper/issues/new/choose).
- **Security problems**: please report them privately, as [SECURITY.md](.github/SECURITY.md) explains.

## Credits

Mudskipper is a joint project by **[Mud](https://github.com/OnlyMud)** (AMD Radeon) and **[Cmac](https://github.com/notcmac)** (NVIDIA GeForce), built on top of a great deal of other people's work:

- **[larp](https://git.larpcity.xyz/larpcity/larp)** by larpcity and its contributors (GPL-3.0-or-later): the open-source engine the CMAC Engine starts from.
- **VIctory** by Marvisak and its contributors, and **fxceless/victory-fork**: the open-source line Mudskipper's first engine (AMD, retired in 2026) grew from. Neither repository is online any more; the credit and their licence (GPL-3.0-or-later) stay.
  <!-- 2026-12-13, the public launch: both links answered 451 (taken down), so the names stay as plain text. -->
- **[LARP More Better](https://github.com/larp-more-better/larp-more-better)** and **Beer**: Raw Reflections, varied weather, the PS5 controller feel, the achievements' table and much of 2.2's speed work.
- **VISE**, the mod menu packed in, and **[VIrage](https://github.com/VIrage-bench/VIrage)**, the tool that flies the benchmark's scene.
- **[vodka](https://github.com/skuza-oss/vodka)**, **[MiniXS](https://github.com/Androtim/MiniXS)**, **[larp-amd](https://github.com/iceboerg00/larp-amd)**, **[Darner](https://github.com/tyr0nsur/Darner)** and **[Kelvaroq](https://github.com/iamdarshg/kelvaroq)**: projects whose speed, memory, picture and AMD work we carry.
- GIMZZY, DropItLikeItsHot, OceanDrive, VI-Ultrawide, DexNom, Belobug, FQY55kai, myokex and many more.
- The launcher's opening tune, played until the end of 2026, was made by **m3dw1g**.

**[CREDITS.md](CREDITS.md) has the full list**: every project, its licence and what we took from it. If something of yours is here and is credited wrongly, or not at all, open an issue and we will fix it.

## Legal

**The game is not in here.** This repository and its releases do not include the game: not its executable, its archives, its textures, its models or its sound. The engine does carry replacement shaders ([nvidia/cmac/shaders/replace](nvidia/cmac/shaders/replace)), and many of those were made from the game's own shader programs, translated and decompiled, as their headers say. Mudskipper does not help anyone obtain, download, unlock or share games, and requests for game files are not answered.

**Bring your own copy.** You need your own legally obtained copy of the game, and you are responsible for how you obtain it. Mudskipper does not condone, encourage or support piracy in any form. Please make sure your game files are acquired legally, as the laws where you live require. Mudskipper and its developers accept no responsibility for illegally obtained game files or their use.

**Independent and unaffiliated.** Mudskipper is a free, independent, open-source compatibility project. It is not affiliated with, endorsed, sponsored or approved by the game's developer or publisher, Microsoft, Xbox, NVIDIA or AMD. All product names and trademarks belong to their owners and are used only to say what Mudskipper works with.

**Single-player.** The mod menu is for single-player play on your own PC.

**No warranty.** Mudskipper is provided as is, without warranty of any kind, as sections 15 and 16 of its licence say. You use it at your own risk. The launcher backs up your saves before you play when they've changed, and keeping your own backups is wise too.

**Rights holders.** If you believe something in this repository or one of its releases infringes your rights, please open an issue (or contact us on Discord) with the details. We will look into it promptly and remove material where that is right.

## Licence

Mudskipper is free software under the **GNU General Public License v3.0 or later**, as larp and VIctory are: see [LICENSE](LICENSE). The third-party files it carries keep their own licences, which are kept beside them and listed in [CREDITS.md](CREDITS.md):
- AMD FidelityFX (MIT);
- D3D12 Memory Allocator (MIT);
- libopus (BSD);
- libdeflate (MIT);
- SDL (zlib);
- VISE (MIT);
- Intel XeSS (Intel Simplified Software License);
- NVIDIA's DLSS and Streamline runtime files in the release `mudskipper.exe` (NVIDIA's licence, whose text ships with them).

The files the GPL does not cover are named in [docs/asset-policy.md](docs/asset-policy.md).
