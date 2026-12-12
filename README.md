# Mudskipper

Mudskipper runs an Xbox Series title on a Windows PC, from your own copy of the game. It works on **NVIDIA** and **AMD** graphics cards, and it comes as one file: a launcher that checks your PC, sets things up, compiles the game's shaders ahead of time and starts the game.

It brings together the best of the open-source work on this title: the larp engine and its forks, VIctory and its forks, and our own fixes, menus and launcher on top. [CREDITS.md](CREDITS.md) lists every project it builds on.

> This repository holds no game files, code or assets. You need your own copy of the game. The project is not affiliated with or endorsed by the game's developer or publisher. Please read the [legal notice](#legal-notice).

<!-- The launcher's pictures (2026-12-11): drawn by its own render test
     (`embedded_assets_decode_and_tabs_render`, MUD_LAUNCHER_SHOTS) with sample PCs, and kept as files
     of the v1.3.0-rc.2 release, not in the repository: the asset policy allows only text here. -->
<p align="center">
  <img src="https://github.com/notcmac/mudskipper_cmac/releases/download/v1.3.0-rc.2/launcher-home-nvidia.png" alt="The launcher's Home page on an NVIDIA card: ready to play, the next run's settings, and the row of checks" width="49%">

  <img src="https://github.com/notcmac/mudskipper_cmac/releases/download/v1.3.0-rc.2/launcher-pc-checks.png" alt="PC Checks: the page file, driver and shader cache, each with a fix" width="49%">
  <img src="https://github.com/notcmac/mudskipper_cmac/releases/download/v1.3.0-rc.2/launcher-settings.png" alt="Settings, Graphics: upscaler, frame generation, frame cap and Reflex" width="49%">
</p>

## New in 1.4.1

- **The CMAC Engine** is the NVIDIA engine's name all the way down: window, Task Manager, F5, logs, driver profile and `CMAC_` switches.
- **A faster first start** on NVIDIA: PCs with 25 to 32 GB of memory compile up to 16 pipelines at once, and the time left is truer.
- **A smoother launcher**: a short opening, a smooth glow and logo, and a pipeline bar whose light stays in the bar.
- **An opt-in speed pack** for NVIDIA (`CMAC_SPEED_PACK=1`, see [Extra settings](#extra-settings)).
- Coming from 1.4.0 on NVIDIA, the first start prepares every pipeline again, once.

Every change: [docs/release-notes/v1.4.1.md](docs/release-notes/v1.4.1.md).

## What plays on your card

| Your graphics card | Engine | Upscaling and frame generation |
|---|---|---|
| **NVIDIA RTX** (and any card that is not AMD) | **The CMAC Engine**, packed inside `mudskipper.exe` | DLSS, DLSS frame generation, Reflex |
| **AMD Radeon** | **Mudskipper**'s own engine, with the same F1, F3 and F11 menus | FSR 4 (RX 9000 cards) or FSR 3.1, FSR frame generation, Anti-Lag 2 |

The launcher picks the engine for your card by itself: AMD cards always play Mudskipper's own engine.

**The CMAC Engine** is our own build. It started from [larp](https://git.larpcity.xyz/larpcity/larp)'s open-source code and has the best of the vodka, MiniXS and larp-amd forks merged in, plus a lot of our own work: the F1 settings menu, the F11 mod menu, and speed and memory changes. **Mudskipper's own engine** grew from [VIctory](https://github.com/Marvisak/VIctory) and is tuned for Radeon cards.

## What makes it easy

- **One file.** Download `mudskipper.exe`, put it in the game's folder, double-click it.
- **A launcher that tells you what is wrong.** A row of checks along the bottom turns green when you are ready to play. **PC Checks** looks at your driver, page file, shader cache and Windows settings and offers to fix them, and on a lower-end PC it can apply the CMAC Engine's recommended settings for your card. The **Engine** chip in the bottom row shows what each engine needs and whether it is there. **Settings > Console** shows live output while the game runs and makes a bug report.
- **No stutter from shaders.** The launcher compiles the game's pipelines before you play.
- **Menus in the game.** F1 for settings (upscaling, frame generation, ray tracing, field of view, screen effects, controls), F11 for the mod menu.
- **Best settings for your card.** A list for every RTX 20 to 50 and Radeon RX 6000 to 9000 card ships with each release.
- **Nine languages.**

## What you need

- Windows 10 or 11 (64-bit) and a processor with AVX2
- An NVIDIA RTX or AMD Radeon card with **8 GB** of video memory or more (12 GB or more recommended) and **Resizable BAR** turned on in the BIOS. On an 8 GB card, play at 1080p with ray tracing **Off**: Windows gives the game only about 6.3 to 6.8 GB of it, and ray tracing overflows that.
- **32 GB of RAM** (64 GB recommended; a 16 GB PC gets lighter settings by itself)
- A big enough page file: let Windows manage it, or set it to 64 GB or more
- Your own copy of the game

## Play

1. Download `mudskipper.exe` from the [Releases](../../releases) page. That one file is all you need. Versions marked "pre-release" are release candidates: newer, and still being tested.
2. Put it in the game's folder: the one with `MicrosoftGame.config` in it.
3. Double-click it. The launcher opens, finds the game and your card, and shows its checks.
4. Press **Play**. The first time it asks to compile the game's pipelines: choose **Compile now**. It takes a while once, and the game then runs without stutters.
5. In the game, press **F1** for the settings menu.

The launcher stays open while you play and after the game closes. Your saves, settings and logs are kept in `%LOCALAPPDATA%\mudskipper`; before every Play the launcher backs up the saves to `save-backups` there (the newest 10).

**Best settings for your card:** `BEST-SETTINGS.txt` on each release, also [docs/best-settings-by-card.md](docs/best-settings-by-card.md).

**Before playing,** close programs that use the graphics card or a lot of memory (browsers with many tabs, screen recorders). Windows gives the game less video memory while they run.

### Extra settings

Engine switches go in the text box at the bottom of **Settings > Performance**, as `NAME=value`, several separated by `; ` (for example `CMAC_SPEED_PACK=1; MUD_SKIP_INTRO=1`). Delete one to turn it off. `CMAC_SPEED_PACK=1` turns on four NVIDIA speed changes that leave the picture as it is; it is off by default, and Intel processors should gain the most from it. Every switch of both engines is listed in [docs/parity-matrix.md](docs/parity-matrix.md), and Mudskipper's are explained in [docs/reference.md](docs/reference.md).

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
| `F11` | Mod menu: Player, Vehicle, World and Teleport |

**Mod menu on a controller:** hold `RB` and press left on the d-pad. The key and the buttons can be changed in F1 > Controls > Mod menu. The launcher's **Info** page lists these keys too.

A PlayStation controller works too, with its buttons, light bar and adaptive triggers.

## If something goes wrong

| Problem | What to do |
|---|---|
| The launcher's bottom row is not all green | Click the amber or red check: it opens the page that fixes it. |
| Windows Defender blocks or deletes `mudskipper.exe` | A false alarm: the file is not signed and carries other programs inside it. Restore it and add the game's folder to Defender's exclusions, or build it yourself (below). |
| Stutters | Let the launcher compile the pipelines (Play, then **Compile now**). After a new graphics driver this runs again. |
| The game won't start or crashes | The launcher says the likely cause when the game closes. If that does not help: **Settings**, **Performance**, **Safe settings**, then try again. |
| "Device Removed" on NVIDIA | Open **PC Checks**: it raises the driver's shader memory for you. More: [On an NVIDIA RTX card](docs/reference.md#on-an-nvidia-rtx-card). |
| Low frame rate | Lower the game's graphics or ray tracing, or pick a faster upscaler setting under **Settings**, **Graphics**. |

To report a bug, press `F4` when it happens, then make the launcher's bug report (**Settings**, **Console**, **Bug report**: a zip on your Desktop) and attach it to an issue. It holds the logs and what the launcher found on your PC, with your Windows user and computer names taken out. What each crash code means: [docs/crash-guide.md](docs/crash-guide.md).

## Build it yourself

You need [Rust](https://rustup.rs/) (the version is pinned in `rust-toolchain.toml`) and Visual Studio Build Tools with "Desktop development with C++".

```powershell
git clone <this repository's URL> mudskipper
cd mudskipper

# 1. CMAC, for NVIDIA. Build it first: mudskipper.exe packs it inside.
cd nvidia\cmac
cargo build --locked --release -p cmac
cd ..\..

# 2. Mudskipper and the launcher.
cargo build --locked --release -p mudskipper
```

The program is `target\release\mudskipper.exe`. To pack NVIDIA's DLSS files into it, put them in a `dlss` folder at the top of the repository before step 2 (they are not in the repository). Without them, NVIDIA cards use FSR instead.

Before sending changes, run the checks in [CONTRIBUTING.md](CONTRIBUTING.md).

## Find your way around

| Folder | What is in it |
|---|---|
| `apps/mudskipper` | The launcher and the program that runs the game |
| `crates/` | Mudskipper's own engine: graphics, shader translation, loader, runtime services, the shared menu |
| `nvidia/cmac` | The CMAC Engine, built from larp's GPL source ([what we brought in, change by change](nvidia/cmac-port-notes.md)) |
| `docs/` | The documentation. Start at [docs/README.md](docs/README.md) |
| `locales/` | The launcher's and menus' text in nine languages |
| `xtask/` | The repository's own checks |

## Credits

Mudskipper is made by **Mud** and **Cmac**, on top of a great deal of other people's work:

- **[larp](https://git.larpcity.xyz/larpcity/larp)** by larpcity and its contributors: the source the CMAC Engine, which NVIDIA cards play, is built on (GPL-3.0-or-later).
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its contributors, and **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)**: where Mudskipper's own engine comes from.
- **[vodka](https://github.com/skuza-oss/vodka)**, **[MiniXS](https://github.com/Androtim/MiniXS)**, **[larp-amd](https://github.com/iceboerg00/larp-amd)** and **[Darner](https://github.com/tyr0nsur/Darner)**: forks whose speed, memory, picture and AMD work we carry.
- GIMZZY, DropItLikeItsHot, OceanDrive, VI-Ultrawide, DexNom, Belobug, FQY55kai, myokex and many more.

**[CREDITS.md](CREDITS.md) has the full list**: every project, its licence and what we took from it. Commits taken from elsewhere name their source and author.

## Legal notice

Mudskipper does not condone, encourage, or support piracy in any form. Users are solely responsible for how they obtain their game files. Please ensure that all game files are acquired through legal and ethical means in accordance with applicable laws. Mudskipper and its developers accept no responsibility for illegally obtained game files or their use.

## Licence

GPL-3.0-or-later, as larp and VIctory. See [LICENSE](LICENSE); the files it does not cover are named in [docs/asset-policy.md](docs/asset-policy.md).
