# Mudskipper

**Play your own copy of an Xbox Series title on a Windows PC.** One launcher and one engine, the **CMAC Engine**, for **NVIDIA GeForce RTX** and **AMD Radeon** cards alike. The launcher reads your card and sets the engine up for it (DLSS on RTX, FSR on Radeon); everything else (the launcher, the in-game menus, the mod menu) is the same on both.

[![Latest release](https://img.shields.io/github/v/release/notcmac/Mudskipper?label=release&color=e8590c)](https://github.com/notcmac/Mudskipper/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/notcmac/Mudskipper/total?color=ff5c8a)](https://github.com/notcmac/Mudskipper/releases)
[![Discord](https://img.shields.io/badge/Discord-join%20the%20server-5865F2?logo=discord&logoColor=white)](https://discord.com/invite/UjhwgXUuue)
[![Licence: GPL-3.0-or-later](https://img.shields.io/badge/licence-GPL--3.0--or--later-2b7489)](LICENSE)
![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-0078d6)

> Mudskipper contains no game files, code or assets, and never will. You need your own legally obtained copy of the game. This is an independent open-source project, not affiliated with or endorsed by the game's developer or publisher, Microsoft, NVIDIA or AMD. Please read the [legal notice](#legal).

<!-- The pictures are drawn by the launcher's own render tests (MUD_LAUNCHER_SHOTS, MUD_MENU_SHOT) on sample
     PCs and kept as files of the "screenshots" release, not in the repository: the asset policy allows only text here. -->
<p align="center">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-2.2-home-nvidia.png" alt="The launcher's Home page, ready to play" width="49%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-2.2-settings.png" alt="Settings: search, presets, the upscaler and frame generation, with the video memory meter" width="49%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-2.2-ready-check.png" alt="Ready Check: the usual causes of crashes and low frame rates, each with a fix" width="49%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/f1-2.2-picture.png" alt="The in-game F1 menu, Picture page" width="49%">
</p>

<p align="center">
  <b><a href="https://github.com/notcmac/Mudskipper/releases/latest">Download Mudskipper 2.2</a></b> &nbsp;·&nbsp;
  <b><a href="https://discord.com/invite/UjhwgXUuue">Join the Discord</a></b> &nbsp;·&nbsp;
  <a href="docs/release-notes/v2.2.4.md">What's new in 2.2.4</a>
</p>

## What's new in 2.2

- **One engine for every card.** Radeon cards now play on the CMAC Engine too, with FSR 4 or 3.1, frame generation and Anti-Lag 2.
- **Achievements** that pop up in the game, with a browser in F1 and a page in the launcher.
- **Raw Reflections (Beer RR)** for RTX cards: sharper ray-traced reflections, in one click.
- **A new F1 menu and F3 panel**, with search, a live frame-rate graph and a frame-time graph.
- **Weather that changes as you play**, and rain you can see falling.
- **A Benchmark page** that flies a fixed route by itself and compares your settings.
- **Smoother:** everything is prepared before the world appears, streaming keeps up better at speed, and the processor has less to do in every draw.
- **A guided first setup, Add to Steam**, a recommended graphics preset for your card, and PS5 controller feel and speaker sounds.

Full list: [2.2.4](docs/release-notes/v2.2.4.md) · [2.2.3](docs/release-notes/v2.2.3.md) · [2.2.2](docs/release-notes/v2.2.2.md) · [2.2.1](docs/release-notes/v2.2.1.md) · [2.2.0](docs/release-notes/v2.2.0.md) · [2.1.3](docs/release-notes/v2.1.3.md) · [2.1.2](docs/release-notes/v2.1.2.md) · [2.1.1](docs/release-notes/v2.1.1.md) · [2.1.0](docs/release-notes/v2.1.0.md) · [2.0.0](docs/release-notes/v2.0.0.md).

## How fast

**Mudskipper 2.2**, measured with the launcher's own Benchmark page: the VIrage reference flight, a fixed 9-minute route. RTX 5070 Ti, Ryzen 7 9800X3D, 2560x1440, ray tracing and Ray Reconstruction on. Frame generation is off, so these are real frames.

| Graphics preset | Average | 1% low | 95% of frames within |
|---|---|---|---|
| **Balanced** (DLSS Balanced) | **48.0 fps** | **24.5** | **25.2 ms** |
| **Best picture** (DLSS Quality) | **44.3 fps** | **24.8** | **27.6 ms** |

One flight each, with a browser open on the PC. You can fly the same route yourself: open **Benchmark** and press the big button.

What the speed work new in 2.2 does, over a shorter flight through downtown at Best picture:

| | Average | 99% of frames within |
|---|---|---|
| **2.2** (four flights) | **47.2 fps** | **27.4 ms** |
| 2.2 with its speed work turned off (two flights) | 45.8 fps | 32.7 ms |

**Older versions** were measured in another way, so do not compare them with the flights above. Same PC, the same drive, recorded with MSI Afterburner over five to six minutes:

| Build | Average | 1% low | 0.1% low |
|---|---|---|---|
| **Mudskipper 2.1.3 (NVIDIA engine)** | **56.2 fps** | **28.3** | **23.0** |
| Mudskipper 2.1.2 | 50.8 fps | 27.4 | 21.1 |
| Mudskipper 2.0 | 53.6 fps | 28.7 | 22.8 |
| Another open-source port, average of its four runs | 50.7 fps | 22.8 | 16.1 |
| Mudskipper development builds, a week earlier | about 45 fps | about 26 | about 14 |

Held still at the same spot, 2.0 averages 66.2 fps against 54.7 for our last public release (1.5.4). The 1% and 0.1% lows are the stutter figures: the higher, the smoother. Your numbers will differ with your processor and card.

## One engine for every card

| Your graphics card | Upscaling and frame generation |
|---|---|
| **NVIDIA GeForce RTX** | DLSS, DLSS frame generation, Reflex |
| **AMD Radeon** (RX 6000 and newer) | FSR 4 (RX 9000) or FSR 3.1, with AMD's own FidelityFX files packed in |

The launcher, setup, F1 menu, F3 performance panel, VISE mod menu, keys and saves are the same on every card. (Until 2.1, AMD cards played Mudskipper's own AMD engine; it was retired once the CMAC Engine played on Radeon cards too. Saves from it are offered for import on the Saves page.)

### The CMAC Engine

The CMAC Engine starts from LarpCity's open-source engine and brings together the best work of the open-source projects for this title, each credited in [CREDITS.md](CREDITS.md) down to the change ([where the code came from](docs/where-the-code-came-from.md)). On top sits our own work:

- **DLSS, DLSS frame generation and Reflex** on RTX cards, NVIDIA's own, packed in; **FSR** on Radeon cards.
- **Faster shaders.** The game's GPU programs are translated with a tuned translator, and the heaviest passes run in hand-optimised forms.
- **No building while you play.** Pipelines, including the shadow ones, are prepared before you enter the world.
- **The speed pack**, on by default: faster shader maths, tighter texture memory, fewer copies, smarter submission to the card.
- **Memory work for every card size**, from 8 GB to 32 GB.

## The launcher

<p align="center">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-2.2-benchmark.png" alt="The Benchmark page: a flight that measures by itself" width="32%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-2.2-achievements.png" alt="The Achievements page, one of them opened" width="32%">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/launcher-2.2-saves.png" alt="Saves: backups, import and a fresh start" width="32%">
</p>

- **Ready Check** looks over your PC for the usual causes of crashes and low frame rates (driver, page file, shader cache, Windows settings). It explains what it found and offers a fix, changes nothing until you say so, and anything it changes can be undone.
- **Prep and play** prepares every shader and pipeline before the game opens, with one progress bar for all of it.
- **First setup** takes a new player through nine short steps: the game, the PC, a graphics preset for the card, Steam.
- **Home** starts the game, turns on the extras you own, looks for updates and opens the console.
- **Settings** by topic, each explained beside the list, with search, presets and profiles you can save, rename and delete, and a meter for how much video memory the game gets. Only the settings your card uses are shown.
- **Benchmark** flies a fixed route through the city by itself, or measures where you play, and compares your settings. The flight uses [VIrage](https://github.com/VIrage-bench/VIrage), downloaded when you ask for it. A flight turns frame generation off so that only the game's own frames are counted; for testing, `MUD_BENCH_KEEP_FG=1` in Extra keeps it on, and that result is labelled "Shown with frame generation" because it counts every frame shown.
- **Achievements**: what you have, what is left and how far along you are.
- **Saves** are backed up before every Play (the newest 10 are kept). Import a save or start fresh in a click.
- **Mods**: turn VISE, its plugins and scripts on or off. `.dll` and `.asi` mods in a `mods` folder load with the game. Install a mod from its ZIP file after a look at what is in it, then switch or remove it as a whole; removed files are kept, not deleted. An older VISE is updated in a click, and put back in another. (`MUD_MOD_INSTALLER=0` turns the installer and the VISE update off.)
- **Console and bug reports**: watch the game's live output, and make a bug report zip with your Windows user and computer names taken out.
- **Updates** are checked and verified before they are installed, and nothing downloads until you say yes.
- **Five skins**, nine languages, and a window that remembers its size and place.

## The F1 menu

<p align="center">
  <img src="https://github.com/notcmac/Mudskipper/releases/download/screenshots/achievement-2.2-popup.png" alt="An achievement popping up in the game" width="50%">
</p>

Press **F1** in the game. The menu pulls out from the side, with the frame rate at the top; `/` searches it. Each row tells you what it does and when a change takes effect. The pages are the same on every card (only settings that belong to one card maker, such as DLSS, differ):

- **Picture**: window mode, resolution, frame cap, upscaler, frame generation, motion blur.
- **Effects**: field of view for third and first person, on foot and in a vehicle; vignette, film grain, lens flares and the aim and speed vignette; a rain fix and a weather fix.
- **Graphics (Experimental)**: the game's own detail settings.
- **Controls**: stick sensitivity and curves for each stick, controller and PlayStation options, and on-screen performance alerts.
- **Achievements**: all of them, with filters, sorting and your progress.

## What you need

- Windows 10 or 11 (64-bit) and a processor with AVX2
- An NVIDIA RTX or AMD Radeon card with **8 GB** of video memory or more (12 GB or more recommended) and **Resizable BAR** on in the BIOS. On an 8 GB card, play at 1080p with ray tracing **Off**.
- **32 GB of RAM** (16 GB works with lighter settings, chosen for you)
- A fixed page file of 32 GB or more (**Ready Check** sets it for you)
- Your own copy of the game

## Get playing

1. Download **`Mudskipper-2.2.4-Setup.exe`** from the [latest release](https://github.com/notcmac/Mudskipper/releases/latest) and run it. Pick where to install; no admin prompt. (Prefer one file? `mudskipper.exe` on the same release runs on its own from the game's folder.)
2. If Windows shows a blue SmartScreen box, click **More info**, then **Run anyway**. The setup is not signed yet.
3. Open Mudskipper, point it at the game's folder (the one with `MicrosoftGame.config`), and let **Ready Check** go green.
4. Press **Play**. The first time, let it prepare the shaders: 10 to 20 minutes, once. It runs again only after a new graphics driver or an update that changes the shaders.
5. In the game, press **F1** for the settings menu.

Running the setup again updates or repairs your install. Your saves, settings and logs live in `%LOCALAPPDATA%\mudskipper`. The best settings for every RTX 20 to 50 and Radeon RX 6000 to 9000 card are in `BEST-SETTINGS.txt` on each release and in [docs/best-settings-by-card.md](docs/best-settings-by-card.md).

> **Give it a few games.** The first few sessions can still meet a new place or effect. Each one is kept, so it stutters only once.

### Extra settings

Engine switches go in the text box at the bottom of **Settings > Advanced**, as `NAME=value`, separated by `; ` (for example `MUD_SKIP_INTRO=1`). The engine's switches are explained in [nvidia/cmac/docs/environment-variables.md](nvidia/cmac/docs/environment-variables.md).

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
| Windows Defender blocks or deletes Mudskipper | A false alarm: the files are not signed and carry other programs inside them. Restore it and add the install folder to Defender's exclusions, or [build it yourself](#build-it-yourself). |
| Stutters | Let the launcher prepare the shaders before playing. After a new graphics driver this runs again. Check that the page file is a fixed size (**Ready Check**). |
| The game won't start or crashes | The launcher says the likely cause when the game closes. If that does not help, reset the settings and try again. |
| "Device Removed" on NVIDIA | Open **Ready Check**: it raises the driver's shader memory for you. |
| Low frame rate | Pick a faster upscaler setting (DLSS or FSR Balanced) or lower ray tracing. Your card's best settings are in `BEST-SETTINGS.txt`. |

To report a bug, press `F4` when it happens, make the launcher's bug report (**Settings**, **Console**, **Bug report**: a zip on your Desktop), and attach it to a [new issue](https://github.com/notcmac/Mudskipper/issues/new/choose). For quick help, ask on [Discord](https://discord.com/invite/UjhwgXUuue).

## Build it yourself

You can build `mudskipper.exe` from this repository yourself. You need [Rust](https://rustup.rs/) (the version is pinned in `rust-toolchain.toml`) and Visual Studio Build Tools with "Desktop development with C++".

```powershell
git clone https://github.com/notcmac/Mudskipper.git
cd Mudskipper

# 1. The CMAC Engine. Build it first: mudskipper.exe packs it inside.
#    It needs the BCPack tables beside its texture reader (docs/asset-policy.md).
Copy-Item apps\mudskipper\bin\bcpack-tables.bin nvidia\cmac\crates\cmac-formats\src\
cd nvidia\cmac
cargo build --locked --release -p cmac
cd ..\..

# 2. Mudskipper's launcher.
cargo build --locked --release -p mudskipper
```

The program is `target\release\mudskipper.exe`. Three folders are not in the repository: `dlss` (NVIDIA's DLSS and Streamline files), `VISE` (the mod menu) and `xess` (Intel's XeSS 3.0.2 files: `libxess.dll`, `libxess_fg.dll`, `libxell.dll` and `LICENSE.txt` from Intel's `XeSS_SDK_3.0.2.zip`, checked against Ready Check's pins). Put your own copies at the top of the repository before step 2: a release build stops when one is missing or incomplete. To build without them, set `MUD_DLSS_PACK=0`, `MUD_VISE_PACK=0` or `MUD_XESS_PACK=0`. NVIDIA cards then use FSR, there is no mod menu, and AMD and Intel cards offer XeSS frame generation only with Ready Check's XeSS. AMD's FidelityFX files are in `apps/mudskipper/bin/` and are packed in by themselves.

| Folder | What is in it |
|---|---|
| `apps/mudskipper` | The launcher, which starts the CMAC Engine |
| `crates/` | What the launcher and the CMAC Engine share: the menus, the black box, settings and logging |
| `nvidia/cmac` | The CMAC Engine (every card) |
| `docs/` | The documentation. Start at [docs/README.md](docs/README.md) |
| `crates/mudskipper-core/locales/` | The launcher's and menus' text in nine languages |
| `tools/xtask/` | The repository's own checks |

## Contributing: forks, pull requests and issues are welcome

Mudskipper is open source under the GPL, and it is meant to be built on.

- **Fork it**, build it, change it. The licence lets you share your changes as long as you keep them open too.
- **Pull requests are welcome**: fixes, speed, new hardware, translations. Read [CONTRIBUTING.md](.github/CONTRIBUTING.md) first. It covers the local checks to run and the one rule that is never bent: nothing from the game goes into this repository.
- **Issues**: bug reports (with the launcher's bug report zip) and ideas, through the [issue templates](https://github.com/notcmac/Mudskipper/issues/new/choose).
- **Security problems**: please report them privately, as [SECURITY.md](.github/SECURITY.md) explains.
- **Talk to us** on [Discord](https://discord.com/invite/UjhwgXUuue).

## Credits

Mudskipper is made by **Mud** and **Cmac**, on top of a great deal of other people's work:

- **[larp](https://git.larpcity.xyz/larpcity/larp)** by larpcity and its contributors (GPL-3.0-or-later): the open-source engine the CMAC Engine starts from.
- **VIctory** by Marvisak and its contributors, and **fxceless/victory-fork**: the open-source line Mudskipper's first engine (AMD, retired in 2026) grew from. Neither repository is online any more; the credit and their licence (GPL-3.0-or-later) stay.
  <!-- 2026-12-13, the public launch: both links answered 451 (taken down), so the names stay as plain text. -->
- **[LARP More Better](https://github.com/larp-more-better/larp-more-better)** and **Beer**: Raw Reflections, varied weather, the PS5 controller feel, the achievements' table and much of 2.2's speed work.
- **VISE**, the mod menu packed in, and **[VIrage](https://github.com/VIrage-bench/VIrage)**, the tool that flies the benchmark's scene.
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
