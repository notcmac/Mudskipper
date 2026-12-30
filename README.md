<!-- Blanks stand in {{ }}. They are filled from the final flights and the testers' runs only, never from memory. -->

<h1 align="center">Mudskipper</h1>

<p align="center"><b>Your Xbox Series game. Your PC. No console under the telly.</b></p>

<!-- The picture is drawn by the launcher's own render test (MUD_LAUNCHER_SHOTS) on a sample PC and kept as a file
     of the "screenshots" release, not in the repository: the asset policy allows no pictures here. -->
<p align="center">
  <img src="{{PICTURE: the launcher's Play page, new, from the render test}}" alt="Mudskipper's Play page" width="820">
</p>

<table align="center">
  <tr>
    <td align="center"><h2>{{FPS_ON}} fps</h2>with Beer RR, Ray Reconstruction and Crisp on<br><sub>{{FPS_OFF}} fps with the three off<br>slowest 1%: {{ON_LOW}} and {{OFF_LOW}}</sub></td>
    <td align="center"><h2>{{GAIN_224}}</h2>against our own 2.2.4<br><sub>same PC, same route, same settings</sub></td>
    <td align="center"><h2>1 download</h2>the setup, that's it<br><sub>it asks for no admin rights</sub></td>
  </tr>
</table>

<p align="center"><sub>RTX 5070 Ti, Ryzen 7 9800X3D, 32 GB, 1440p, Quality preset, DLSS Quality (drawn at 1712x960), ray tracing High, Reflex on, frame generation off. Real frames, no made-up ones. Our smooth frame pacing is off in these flights; you'll have it on, which gave {{PACING_ON}} fps with the three on. <a href="docs/how-we-measure.md">How we measure</a>.</sub></p>

<h3 align="center"><a href="https://github.com/notcmac/Mudskipper/releases/latest">Download the setup</a></h3>

---

Mudskipper runs your own copy of one particular Xbox Series title on Windows. You bring the game, it brings the rest: a launcher that sets itself up for your card, and an engine that does the hard part.

It doesn't come with the game. If you don't own it, this is a very pretty launcher and nothing else.

> Mudskipper does not include the game. You need your own legally obtained copy of the game. This is an independent open-source project, not affiliated with or endorsed by the game's developer or publisher, Microsoft, NVIDIA or AMD. Please read the [legal notice](#legal).

## Why this one

- **The reflections.** On GeForce RTX, Beer RR hands the raw rays straight to Ray Reconstruction. Reflections in chrome and on wet roads come out sharper. It costs frames, so there's a switch, and both numbers are up there so you know what you're paying.
- **It gets ready before you play.** Shaders are prepared up front, with one bar that tells you how long. The first time takes about 8 minutes on our PC, and can take 10 to 15 or more on a slower one. Make a tea.
- **It tells you what's wrong.** Ready Check looks for the usual reasons a PC crashes or crawls, says it in plain words and offers a fix where there is one. Nothing changes until you say so.
- **It measures itself.** The Benchmark page flies a fixed route and gives you your own numbers. Don't take ours for it.
- **It looks after your saves.** Whatever changed is backed up before you play, and the last ten backups are kept.
- **It dresses up.** Twenty themes, and the fish wears every one of them. So do F1, F3 and F5 in the game. Our keys and controller combinations can be changed with a click.

## GeForce or Radeon

| | NVIDIA GeForce RTX | AMD Radeon |
|---|---|---|
| **Upscaling** | DLSS | FSR 4 on RX 9000, FSR 3.1 on RX 6000 and 7000 |
| **Extra frames** | DLSS frame generation on RTX 40 and 50, Mudskipper's own on RTX 20 and 30 | Mudskipper's own, or Mud-Vision (experimental) or Intel XeSS if you pick one of them |
| **Quicker controls** | Reflex | Anti-Lag 2 (it steps aside while frame generation runs, except with Mud-Vision) |
| **Reflections** | Ray Reconstruction with Beer RR | the game's own ray tracing |
| **Who tested it** | us, on an RTX 5070 Ti | {{AMD_TESTED: what was really run, by whom, on which card}} |

Same launcher, same menus, same saves on both.

## Get playing

1. **[Download the setup](https://github.com/notcmac/Mudskipper/releases/latest)**, the file that ends in `-Setup.exe`, and run it. Windows may show a blue box, because we haven't paid for a certificate. **More info**, then **Run anyway**.
2. Show it the folder your game is in: the one with `MicrosoftGame.config`.
3. Pick a preset, or keep the one it marks for your card. Press **PLAY**, the big one in the middle.

In the game, **F1** opens the settings and **F3** shows how fast it's running ([all keys](docs/keys.md)). The first few sessions can still meet a new place or effect; each one is kept, so it stutters only once.

## What you need

- Windows 10 (version 2004 or newer) or 11, 64-bit
- A GeForce RTX, or a Radeon RX 6000 or newer, with 8 GB or more. 12 is comfortable. Turn on Resizable BAR in the BIOS if your board has it.
- A processor with AVX2: any Ryzen, or an Intel Core from the 4th generation (2013) on
- 32 GB of memory. 16 works, with lighter settings.
- A page file of 32 GB (40 with 16 GB of memory). Ready Check sets it for you if you let it.
- Your own copy of the game, version 1.0.2.1, on an SSD
- 20 GB free for shaders, besides the page file

On 8 GB, play at 1080p with ray tracing off. Every other card is in [best settings by card](docs/best-settings-by-card.md).

**It won't run on** a GeForce GTX, a Radeon before the RX 6000 or anything else without ray tracing. Intel Arc isn't supported. Linux and the Steam Deck: not tested. Online play: no. [More on all of these](docs/help.md#will-it-work-with).

## Stuck?

Try **Ready Check** first, it's right more often than we are. Then [the usual problems](docs/help.md), then the [Discord](https://discord.com/invite/UjhwgXUuue). **Report a problem**, on the launcher's **Play** page, packs the logs and takes your Windows name and PC name out of them.

## The rest

[What's new in each version](docs/release-notes) · [Every launcher page](docs/launcher.md) · [Keys](docs/keys.md) · [How we measure](docs/how-we-measure.md) · [Build it yourself](docs/building.md) · [All documentation](docs/README.md)

## Join in

Mudskipper is open source under the GPL, and it is meant to be built on. Fork it, build it, change it; the licence lets you share your changes as long as you keep them open too.

- **Pull requests are welcome**: fixes, speed, new hardware, translations. Read [CONTRIBUTING.md](.github/CONTRIBUTING.md) first. It covers the checks to run and the rule that comes first: never send anything from the game.
- **Bugs and ideas** go through the [issue templates](https://github.com/notcmac/Mudskipper/issues/new/choose).
- **Security problems**: please report them privately, as [SECURITY.md](.github/SECURITY.md) explains.

## Credits

Mudskipper is made by **Mud** and **Cmac**, on top of a great deal of other people's work:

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
