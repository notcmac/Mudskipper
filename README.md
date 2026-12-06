# Mudskipper

A fork of [VIctory](https://github.com/Marvisak/VIctory), a compatibility layer that
runs an Xbox Series title natively on Windows from files you supply yourself. This
fork targets AMD RDNA 4 (Radeon RX 9070 XT) and aims for a **steady 30 fps** first,
then for higher frame rates and a correct picture.

Until 2026-12-03 this fork was called **ReVIctory**. Its settings were named
`VICTORY_*`; they are `MUD_*` now, and the old names still work (in the environment,
in `play.ps1 -More`, and in the launcher's settings box). The program is
`mudskipper.exe`, the user folder `%LOCALAPPDATA%\mudskipper` (an old
`%LOCALAPPDATA%\revictory` is moved there on the first start) and the config file
`mudskipper.toml` (an old `victory.toml` is still read).

> **This repository contains no game files, code or assets.** You need your own copy
> of the game. The project is not affiliated with or endorsed by the game's developer
> or publisher.

- [Status](#status)
- [Requirements](#requirements)
- [Quick start](#quick-start)
- [The launcher](#the-launcher)
- [Script options](#script-options)
- [The portable scripts](#the-portable-scripts)
- [The in-game overlay](#the-in-game-overlay)
- [AMD FSR upscaling and frame generation](#amd-fsr-upscaling-and-frame-generation)
- [Streaming](#streaming)
- [Graphics memory](#graphics-memory)
- [Ray tracing](#ray-tracing)
- [Logs, profiles, captures and troubleshooting](#logs-profiles-captures-and-troubleshooting)
- [How it works](#how-it-works)
- [Documentation](#documentation)
- [Credits](#credits) · [License](#license)

---

## Status

*As of 2026-11-29.* Measured on one PC: Ryzen 9 9950X3D, 64 GB RAM, Radeon RX 9070 XT
(16 GB), game on an internal NVMe drive, Series X profile (2560×1440 rendered, 3840×2160
output), diag build, default settings.

| | |
|---|---|
| Frame rate | **25–30 fps** while driving, capped at 30; dips in the busiest areas |
| Frame time | The thread that prepares the title's work for the card (~25–35 ms) and the card itself (~85–95% busy) are now about equally the limit |
| Streaming | No freezes; textures and models keep up at normal speeds and catch up quickly at high speed |
| Graphics memory | ~80–90% of the budget Windows gives, with headroom kept on purpose |
| Ray tracing (`-RayTracing`) | Works, ~15 fps; being optimised |
| FSR | FSR 4 or 3.1 upscaling, and frame generation with the HUD kept out of it |
| Shaders | Every shader the title uses translates |
| Audio | Music, effects, TV and phone-call speakers, reverb |

**Working well:** streaming without freezes, TV and phone audio, car lamps, lit
interiors and outdoor lighting without ray tracing (a stand-in for the title's
traced indirect light), no popping objects, the intro movie playing as it should.

**Known issues:**

- Frame rate is not yet a steady 30 everywhere.
- Ray tracing costs about half the frame rate.
- A surface can still turn gray for a moment while its texture is swapped. Two fixes
  made this rarer (2026-11-29); not every cause is found.
- In some sessions trees and props vanish for single frames. One fault behind it is
  fixed; the flashes were still recorded after that, so the cause is not settled.
- Some cars and trucks lose their painted body at certain angles and look black. Being
  investigated.
- Frame generation can leave faint ghosts of moving things at low frame rates. FSR 4's
  ghosts less than 3.1's, but it is given a fixed camera in place of the game's.
- Interiors lit mainly by visible lamps can look slightly dimmer than intended
  (raise the lighting stand-in with `F7` or in the menu).
- The first run of a new build stutters until the driver has made its pipelines
  (see [Quick start](#quick-start), step 4).
- Mouths don't move with speech in cutscenes and conversations (blinks, brows and
  bodies do); being investigated.

## Requirements

- Windows 10 or 11, x64, a CPU with AVX2: Intel or AMD (the console's own instructions a
  CPU lacks are stepped over whatever its maker)
- A Direct3D 12 GPU with shader model 6.6 and mesh shaders, 12 GB of video memory or more,
  and Resizable BAR (Smart Access Memory) on. Developed on an RX 9070 XT (16 GB) and run
  on an RX 7900 XTX; NVIDIA RTX cards of 12 GB or more are aimed at: a run on one sets
  what the card needs by itself (`MUD_CARD_SETTINGS` below), and how far it gets is in
  [docs/nvidia-port-runlog.md](docs/nvidia-port-runlog.md). For its
  first 30 seconds a run says on screen what this PC lacks of these (nothing on a card
  that has it all).
  On a card of 10 GB or less the launcher's defaults are the game as on a Series S (its own
  mode for less memory, with its own upscaler), the game's graphics at low, 1080p and no ray
  tracing, and a run holds less on the card: at most 2 GB of the game's texture levels
  (`MUD_TITLE_TEX_POOL_MB=2048`), none of our
  copies in card memory the CPU writes (`MUD_WINDOWS_BAR_MB=0`), at most 512 MB of them on the
  card (`MUD_CARD_WINDOWS_MB=512`), and four pipeline workers (`MUD_PIPELINE_WORKERS=4`), and the output is 1080p where it is
  left at the game's default (4K); a value in Extra wins. On a card of
  20 GB or more (AMD or NVIDIA RTX) with 48 GB of RAM or more they are the choices of the PC it is tuned on.
- 32 GB of RAM at the very least; **64 GB recommended**
- [Rust](https://rustup.rs/) (the toolchain version is pinned in `rust-toolchain.toml`)
  and the MSVC build tools (Visual Studio Build Tools, "Desktop development with C++")
- Your own dump of the game

## Quick start

1. **Get the code.**

   ```powershell
   git clone https://github.com/ReTerryDavis/ReVIctory mudskipper
   cd mudskipper
   copy mudskipper.example.toml mudskipper.toml
   ```

   Edit `mudskipper.toml` and set `[paths].game_dir` to your game folder (the folder that
   holds the title's executable); steps 3 and 4 read the game's shaders from there.
   Everything the runtime writes goes to `%LOCALAPPDATA%\mudskipper` unless you set
   `cache_dir` or `data_dir` (keep them **outside** this folder).

2. **Build** (several minutes the first time, two or three after):

   ```powershell
   cargo build --locked --release -p mudskipper
   ```

3. **Put `target\release\mudskipper.exe` into the game's folder and start it.** Without
   arguments it opens [the launcher](#the-launcher), which needs nothing else next to
   it: the game is found there, and AMD's FidelityFX DLLs are inside the executable.

4. **Press Translate** (minutes; can be stopped and resumed), **then Warm used.** "Warm
   all" makes every pipeline ever recorded, about an hour the first time.

5. **Press Play.** Defaults: capped at 30 fps, the intro plays, the game's own upscaler.

**From the script instead**, with a `diag` build, which logs in detail and is what all
measurements are made with:

```powershell
cargo build --locked --profile diag -p mudskipper --features diagnostics
.\scripts\play.ps1 -Shaders
.\scripts\play.ps1 -WarmAll
.\scripts\play.ps1 -Exe "C:\Games\the game\the title's executable" -Log
```

Use your own executable's path; `-Build release` plays the release build. The first
line printed names the `mudskipper.exe` it runs.

Run either from a normal account window, not as administrator: the driver then keeps
its shader cache in the usual place.

Translate again only when the shader translator changes (the release notes or a commit
will say so). Warm again after a new build or a new GPU driver.

**Before playing,** close what holds the graphics card or a lot of memory (browsers
with many tabs, Discord or its hardware acceleration, AMD Chat, screen recorders):
Windows gives the game less video memory while they run. Each copy of the game commits
about 30 GB of memory, so make sure no earlier copy of `mudskipper.exe` is still running.

## The launcher

`mudskipper.exe` started without arguments opens a window that does what `scripts\play.ps1`
does, with the same settings (a test keeps the two alike). What is under the pointer is
explained at the bottom; `Enter` plays, `Esc` closes. The window, its taskbar button and
the game's own window show Mudskipper's logo, the executable's icon.

| Tab | What is in it |
|---|---|
| **Home** | The logo in the middle. On the left, **Detected hardware**: the graphics card a run draws on, its maker and memory, the processor, its maker, cores and threads, the RAM, the screen, the upscalers the card has (DLSS and FSR 3.1 on an NVIDIA RTX card, FSR 4 and FSR 3.1 on an AMD card, FSR 3.1 on any other) and, on an NVIDIA card, whether the DLSS files are in place. On the right, **Current settings**: what the next run gets. Under the logo, the profile in a line |
| **Graphics** | Upscaler and profile, what upscales (DLSS on NVIDIA RTX cards, FSR 4 or FSR 3.1 on AMD's, FSR 3.1 on any), frame generation (from the game's own motion vectors, paced by FSR's swap chain on NVIDIA cards as on AMD's) and the frames per game frame, the target frame rate with it, the output resolution, frame cap, Series X or S, borderless, ray tracing, the game's graphics levels |
| **Performance** | The fast renderer, larger streaming limits and software page table (all recommended), the log, extra GPU optimizations, the game's threads on the E-cores (Intel processors with two kinds of cores; on; always off on an AMD processor, shown greyed with "AMD CPU · OFF"), **Safe settings** (the first thing to try when something is wrong), **Restore defaults**, and launch overrides (`MUD_...=value` with `;` between several; these win over the rest) |
| **Game & Tools** | Where the game is (found by itself if `mudskipper.exe` is in its folder); **Translate**, **Warm used**, **Warm all** (shaders and pipelines ahead of time, in a window of their own; **Translate and warm before playing** does the first two before every start); the logs folder (`%LOCALAPPDATA%\mudskipper\logs`; what the game's process printed is in `launcher-output.txt` there); **Add DLSS files** (NVIDIA RTX cards: copies NVIDIA's Streamline files from a folder you pick, `sl.interposer.dll` and those beside it, into the `dlss` folder beside `mudskipper.exe`; nothing is downloaded) |

A switch shows its state in a word (`ON`, `OFF`; `N/A` where the run cannot use it); a
stepper has two arrow buttons, and a right click steps back.

The bottom bar shows what the launcher detected: a chip for the graphics card's maker (`NVIDIA GPU`, `AMD GPU`, `INTEL GPU`) and one for the processor's (`AMD CPU`, `INTEL CPU`), and below them the names ("Detected: NVIDIA GeForce RTX 5070 Ti (NVIDIA, 16 GB) · AMD Ryzen 7 9800X3D 8-Core Processor (AMD, 8 cores / 16 threads) · 32 GB RAM · E-cores off (AMD CPU)"). The same line opens `logs\launcher-output.txt` for each run, and the run's own log says it as "the PC as found".

The window hides while the game runs and comes back with its exit code. The FSR profile
and version, frame generation and the cap are shared with the menu in the game (`F1`);
the rest is kept in `%LOCALAPPDATA%\mudskipper\launcher.txt`. All other commands
(`mudskipper run`, `shaders`, `warm`, ...) work as before. Settings left over in the
environment are not passed on, as with the script.

## Script options

`scripts\play.ps1` sets everything the fork is played with. By default it turns on
`-Fast`, `-Stream`, `-SoftPages`, `-SlowCores` and `-MediumGraphics` and caps the title at 30 fps, or at what the menu in
the game was set to last.

| Option | What it does |
|---|---|
| `-Exe <path>` | The game's executable (needed to play) |
| `-Log` | Writes the log to `%LOCALAPPDATA%\mudskipper\logs\play-<time>….log` |
| `-Safe` | Without the newer, faster ways: the first thing to try when something is wrong |
| `-NoSoftPages` | The 2026-11-27 11:55 streaming path instead of the software page table ([Streaming](#streaming)) |
| `-NoFast`, `-NoStream` | Leave out the renderer switches or the raised streaming limits |
| `-RayTracing` | The title's own ray-traced lighting ([Ray tracing](#ray-tracing)) |
| `-Fsr3 quality\|balanced\|performance` | AMD's PC FSR 3.1 upscaler ([FSR](#amd-fsr-upscaling-and-frame-generation)) |
| `-Fsr4K <profile> -FsrVersion 4` | FSR 4 where the card has it |
| `-FrameGen` | With `-Fsr3`/`-Fsr4K`: AMD's FSR frame generation |
| `-NoSlowCores` | Leaves the game's threads where it puts them. By default (`-SlowCores`) its worker threads run on the E-cores of an Intel processor with P- and E-cores, the P-cores left to the renderer (`MUD_TITLE_SLOW_CORES=2`; `1` moves its main and render threads too; 15 to 22-33 fps on an i9-14900KF). No change where all cores are of one kind. Never on an AMD processor: the script, the launcher and `mudskipper.exe` each leave it off there |
| `-NoMediumGraphics` | The console's own graphics levels. By default (`-MediumGraphics`) the game's levels that the console sets above medium are held at medium for the run: sun and local shadows, hair, mirrors, tessellation, textures, decals, particle lighting, volumetrics and water (`MUD_TITLE_QUALITY`; with the upload queue off, 33 to 33-40 fps on an RX 7900 XTX). They start there; F1 → Game Settings can still change them while playing |
| `-LowGraphics`, `-HighGraphics` | The same levels at their lowest (the sun's shadows at 1, 1280 px, its smallest), or above the console's (3: the sun's shadows 4096 px, local light atlas tiles 1024, hair, mirrors, tessellation, textures, decals, particle and water lighting; volumetrics and water as the console has them). The launcher's Graphics tab: "Game graphics" Low, Medium (default), Console (Series X), High |
| `-Borderless` | Full-screen window without a frame, the picture at its own size in the middle (black sides on a wider screen) |
| `-Build release` | Runs `target\release\mudskipper.exe` instead of `target\diag` |
| `-Mudskipper <path>` | Runs another `mudskipper.exe` with the same settings (to compare builds; `-Victory`, its old name, works too) |
| `-Shaders`, `-Warm`, `-WarmAll` | Prepare shaders and pipelines instead of playing ([Quick start](#quick-start)) |
| `-StreamLog` | Also logs every streaming request |
| `-More @{ NAME = 'value' }` | Any other setting. Settings left over in the terminal are cleared, so use this for them. |

Useful settings for `-More`:

| Setting | What it does |
|---|---|
| `MUD_FRAME_INTERVAL_MS = '0'` | Uncapped (`'16.667'` caps at 60); also live in the menu, which keeps it for later runs |
| `MUD_MEMORY_SWEEP = '<frames>'` | With ray tracing (Ray-traced lighting, `MUD_BVH_BUILDER`): the pages of title memory we hold a copy of are looked at again for the title's writes over so many frames instead of 128 (about 8 s at 15 fps). What the title loads into memory we already copied (a room seen for the first time) reaches the rays only then and reads as black and flickers till it does; 16 (the default) brings it within about a second. Only pages written since are taken again. 0: as before (128 frames) |
| `MUD_FAULTS_RENEW = '<frames>'` | With ray tracing (Ray-traced lighting, `MUD_BVH_BUILDER`): pages of title memory a ray reaches without a copy on the card read 0 (black where it should hit) and are brought for the next frame, at most 128 a frame and 2,048 in the whole run; after those, such pages are never brought and those rays stay black. With this set, the 2,048 are counted again from 0 every so many frames (300: about ten seconds at 30 fps). The MEMORY line of an F2 recording shows the pages without a copy a frame and those taken. Unset or 0: as before |
| `MUD_FAULTS_QUIET = 0` | With ray tracing (Ray-traced lighting, `MUD_BVH_BUILDER`): once the 2,048 pages taken from the faults are used up, a page a ray reaches without a copy (title memory, or an address below 4 GiB or from 128 GiB on, which are never given one) is pointed at one page of zeros of ours instead of none. The rays read the same zeros as before (writes there are dropped, as before), so the picture is the same, but they no longer note the page: every ray that read such a page wrote a note across the bus into the PC's memory, every frame. A page that gets a copy later loses the zeros first. The MEMORY line of an F2 recording shows how many pages read the zeros. On by default (about 4 ms less on the card a frame); 0 or off: as before |
| `MUD_RT_WALK_OFF = 1` | For one measuring recording only (Ray-traced lighting on, measuring on): the ray-tracing node test reads nothing and answers a miss, so every ray's walk through the structures ends at once. **The lighting is wrong while it is on.** The ray-tracing programs' time against a recording without it in the same place is the walk's own time: the most a walk on the card's ray-tracing units could save. Unset: as before |
| `MUD_FIT = 0` | The run's fixed amounts of memory are fitted to the PC: they were set on a 24 GB card with 64 GB of RAM, and a card under 20 GB or RAM under 48 GB gets them smaller in step (a 12 GB card half). On the card: the room kept for render targets, windows' copies there and in card memory the CPU writes, title memory by address there; in the PC's memory: the spare scratch, snapshot buffers, large blocks and staging blocks kept for reuse. A card of 20 GB or more with 48 GB of RAM or more gets every amount as before, and a switch that names an amount (`MUD_CARD_WINDOWS_MB` and the like) is taken as it is. A card of 10 GB or less gets half again of the copies' amounts, an 8 GB card counts on at most 5 GB of its memory (the budget everything on the card follows; the rest stays for the driver, the game's own and the PC's other programs), and a pipeline the driver refuses for want of memory is made again up to three times, 200 ms apart. On by default; `0` or `off`: every amount as set |
| `MUD_REC_AUTO = 1` | An F2 recording starts by itself at the first frame shown and runs till the game ends (or F2 stops it): for a tester who cannot press F2, as at a loading screen that never ends. The file is in `%LOCALAPPDATA%\mudskipper\recordings` as any other. Unset: nothing |
| `MUD_FAULT_NOTES_LATE = '0'` | With ray tracing (Ray-traced lighting, `MUD_BVH_BUILDER`): a page of title memory a program reads by address and finds without a copy on the card is noted for the host at once, behind a branch after each read, as before. On by default: noted after the reads that follow it, before the program branches on, so the card has those reads on their way together; the same notes in the same frame and the same bytes read. On the 7900 XTX bench (`memory_read_cost`) a 128-byte node read through our lookups took 2.1-2.7x a plain read at once and 1.03-1.10x with the notes after; the five programs that walk the structures and read the triangles hit took 25-28 ms a frame in recording 054549. Part of the translation: the first run after a change translates again |
| `MUD_FRAMEGEN_VERSION = '3'` | FSR's own frame generation by FSR 3.1 instead of FSR 4 (its swap chain paces our in-between frames too). No longer offered in the launcher (2026-12-04) |
| `MUD_FRAMEGEN_MOTION = '1'` | With frame generation and `MUD_FRAMEGEN_VECTORS = '0'`: the in-between frames made by our own motion search, ported from the Playstation Window capture viewer (block matching over a brightness pyramid, then each pixel's motion chosen on the pictures, bicubic in-between frames), instead of FSR's; FSR's swap chain still paces and presents them. No longer offered in the launcher or F1 (2026-12-04: the game's motion vectors are better). Off by default |
| `MUD_FRAMEGEN_GAME_MOTION = '0'` | With `MUD_FRAMEGEN_MOTION`: the in-between frames' motion searched for in the pictures, as the Playstation Window does. By default (on) it is the game's own: the motion vectors and depth the upscaler gets, stashed at frame generation's prepare pass, each edge moving with the surface in front, carried to where things are at the in-between time, then checked on the pictures so the HUD stays still |
| `MUD_FRAMEGEN_VECTORS = '0'` | With frame generation: FSR's own interpolation (or `MUD_FRAMEGEN_MOTION`'s) in place of the new method, as before. By default (on; the only way the launcher and F1 offer since 2026-12-04) the in-between frames are by the new method (docs/framegen-plan.md, build FG2): for each in-between time, each pixel's motion found from the game's own motion vectors (the surface that reaches it, by fixed-point steps from its own motion, none and the largest of the tiles around; the nearest of those that land), then this frame and the last sampled along it (bicubic) and blended by time; where one falls off the picture, the other alone. The scene is read from the HUD-less pictures and the HUD is this frame's, unmoved. Frames without the game's motion (menus) get FSR's interpolation. No search: the brightness pyramid is not made |
| `MUD_DLSS = '1'` | NVIDIA DLSS Super Resolution upscales in place of FSR, on NVIDIA RTX cards, through NVIDIA Streamline: the game's FSR upscalings are handed to DLSS with the same textures, jitter, motion vectors and camera; FSR's context still answers the game's queries, and frame generation takes its inputs either way. The mode is the first of DLAA, Quality, Balanced, Performance and Ultra Performance whose render sizes hold the game's. Needs `sl.interposer.dll`, `sl.common.dll`, `sl.dlss.dll` and `nvngx_dlss.dll` (Streamline 2.14 or newer, signed by NVIDIA) in the `dlss` folder beside `mudskipper.exe` or `MUD_DLSS_DIR`. Where anything is missing or refused, FSR upscales (said once in the log); an upscaling DLSS refuses leaves FSR for the rest of the run. No downloads (Streamline's over-the-air updates are off). The launcher sets it on NVIDIA RTX cards ("Upscaled by": DLSS) and copies the files from a folder you pick (Game & Tools, "Add DLSS files"; its Home screen says whether they are in place). Written on an AMD card; on the RTX 5070 Ti of 2026-12-05 the files (Streamline 2.14.16) are in place and not yet seen in play |
| `MUD_DLSS_DIR = '<folder>'` | Where Streamline's DLLs for `MUD_DLSS` are, in place of the `dlss` folder beside `mudskipper.exe` |
| `MUD_DLSS_JITTER_FLIP = '1'` | With `MUD_DLSS`: the camera jitter given to DLSS with the other sign, should its picture shimmer or blur where FSR's does not |
| `MUD_FRAMEGEN_TIMES = '3'` | With frame generation by the new method: three frames shown for each of the game's, two in-between frames (at a third and two thirds of the way) made together at the game's present and shown by a thread of ours a third of the game's frame time apart, then the game's own (10 fps shown as 30); FSR's swap chain shows them with its own generation off, our overlay drawn on each. Frames without the game's motion (menus) go the usual way. If the game's next frame comes first, the rest of the in-between frames are left out. Default 2: one in-between frame, paced by FSR's swap chain (AMD's frame generation makes one at most). F1: "Frames per game frame" (live). Launcher: "Frames per game frame" 2x or 3x; with a target frame rate the game is held at a half or a third of it. Costs three copies of the picture a frame and the second in-between frame |
| `MUD_FRAMEGEN_DEPTH = '0'` | With `MUD_FRAMEGEN_VECTORS`: the new method's depth checks off (docs/framegen-plan.md, build FG3), both frames blended everywhere as FG2 did, which leaves ghosts behind and ahead of moving things. On by default: where the last frame's depth at a surface's place differs (it saw something else there, as a car since moved on), this frame alone; where no surface of this frame reaches a point (this frame covers what the last one saw, as just ahead of a moving car), the surface the last frame saw there, carried on by its own motion, from the last frame alone; neither, the nearer real frame unmoved. Not in F1 (part of "Frame generation") |
| `MUD_FRAMEGEN_SAME_MOTION = '0'` | With the new method's depth checks: their motion checks off (docs/framegen-plan.md, build FG3c), depth alone as FG3, which leaves a ghost of the car the camera follows on the road just behind it (about as near as the car). On by default: the last frame's surface is blended in only where its motion, at the partner and the pixels around it, agrees with this frame's too (within 2 pixels and 30 %); elsewhere this frame alone. Not in F1 (part of "Frame generation") |
| `MUD_FRAMEGEN_EDGE_LIGHT = '0'` | With the new method's depth checks: the edge light correction off (docs/framegen-plan.md, build FG3d), moved pixels keep the brightness of where they came from, as FG3c. The picture is darker toward the screen's edges (a vignette), so the in-between frames' edge bands came out brighter or darker than the real frames' and flashed while driving. On by default: that darkening is fitted from the surfaces both frames see, and each moved sample is made as bright as at its new place (at most ×2 or ½). Not in F1 (part of "Frame generation") |
| `MUD_FRAMEGEN_PICTURE = '0'` | With the new method's depth checks: their picture checks off (docs/framegen-plan.md, build FG3e), blended along the game's motion everywhere both frames see the same surface. On by default: where the two frames' pictures along the motion differ (a car's shadow moving over a road that stays put, a car's lights and their glow), the motion among its own, none and the largest nearby whose pictures agree, or this frame alone, so no half-dark shadows (flicker) or trails behind lights (ghosts). Where the depth checks take this frame alone (the road nearing the camera while driving forward), it is moved by such a motion too, so the shadow of the car the camera follows stays put instead of showing twice. Not in F1 (part of "Frame generation"); magenta in debug view 5 |
| `MUD_FRAMEGEN_EDGE_MOTION = '0'` | With the new method's depth checks: the bands at the screen's bottom and sides while moving (red in debug view 5, where this frame's surface has left the picture) moved on by the last frame's own motion again (docs/framegen-plan.md, build FG3e). On by default: by this frame's motion at the edge, as just inside, so no sharp line where the band meets the rest when the motion speeds up. Not in F1 (part of "Frame generation") |
| `MUD_FRAMEGEN_VIEW = '<0-5>'` | With `MUD_FRAMEGEN_MOTION` or `MUD_FRAMEGEN_VECTORS`: a debug view in place of the in-between frames, and only those shown (docs/framegen-plan.md, builds FG1 and FG3): 1 the game's motion (direction as colour, speed as brightness), 2 its depth, 3 the HUD in red (where the frame and its HUD-less picture differ), 4 this frame against the last one moved by the game's motion (dark where they match), 5 with the new method how each pixel was made (green both frames, blue this frame alone, red the last frame alone, yellow neither). 0 off. Also live in F1 (Frame generation debug view) |
| `MUD_DATA_LAND_US = '0'` | Off: as before. By default (3000), with `MUD_UPLOAD_AHEAD`: when a slot of a data texture (heights, blend masks, normals: formats gray does not stand for) was given the null view while its upload was on its way, the next submission waits up to this many microseconds a frame, instead of `MUD_TEXTURES_LAND_US`'s 1,000, for the uploads on their way, so the slot shows the real texture rather than zeros (the black road patches that flashed). Nothing is made up: it only waits. Frame lines: "waited longer for textures". Another number: that many microseconds |
| `MUD_STANDIN_LAND_US = '0'` | Off: as before. By default (3000), as `MUD_DATA_LAND_US`, for a slot that showed a texture and was given the gray stand-in while its new texture's upload was on its way: the next submission waits up to this many microseconds a frame for the uploads on their way, so the slot shows its texture rather than gray (the lighter, flatter patches that flashed on roads). Another number: that many microseconds |
| `MUD_COMPUTE_QUEUE = '1'` or `'2'` | The game's compute lists run on a compute queue of the card's own instead of the one drawing queue (off by default). Stage 1: in the one queue's order exactly (the drawing queue waits for each stretch of compute lists before anything after it), so the pictures are the same and nothing is saved yet; it checks the compute lists and the hand-offs between the queues. A compute list goes there after 3 recordings that touched no depth texture; one that touches one later is cut there and goes on in a drawing list. With `MUD_PRECISE_BARRIERS` a compute list's barrier groups are drained as without it. The recording says how many stretches and lists went there a frame. `'2'`: stage 2, the overlap: compute lists still never run ahead of earlier drawing work, but the drawing queue waits for them only where something ties the two (a texture both use, our copies in the card's memory both use, one of the game's waits met by work still on the card, what our card steps read that compute work still on the card may write, or a list behind compute lists in the same submission); the host fence is signalled on a third queue behind both. The recording counts those waits by why, and the drawing stretches that went beside compute lists without one. With `MUD_CARD_SPANS` its stamp lists make the drawing queue wait, so card-by-queue numbers are not those of the overlap |
| `MUD_ANISO = '16'` | Sharper textures on surfaces seen at a slant, such as the road and the ground just ahead: anisotropic filtering of at least this much (2 to 16) for every sampler the game made anisotropic (its surfaces' textures), so their sharp mips last farther from the camera. Every other sampler stays as the game made it: the game also reads data through its bilinear and trilinear ones (a depth pyramid, for what hides what), and changing those left things unseen or seen through. 16 by default; `0` or `off` gives the game's own filtering. A new value makes new pipelines, compiled once; the shader translations stay. It costs some texture reads |
| `MUD_MIP_BIAS = '-0.5'` | Added to the mip bias of the same samplers, the game's anisotropic ones (-2 to 2): below 0 every texture takes a sharper mip at every distance. Too far below 0, fine detail can shimmer or sparkle. Off by default; as with `MUD_ANISO`, a new value makes new pipelines once |
| `MUD_LOD_SCALE = '1.0'` | The game's level-of-detail distance (0.5 to 2.0): how far out it keeps detailed models and their sharper textures before swapping to plainer ones. The console's own setting is 0.75; 1.0 and up push that edge away from the camera. Higher costs more streaming, memory and draw time. Off by default; the game's `settings.xml` is left as it is |
| `MUD_TEXTURE_FILL_WAIT = '<ms>'` | With `MUD_TEXTURE_NO_WAIT=1` (F1 Textures: Don't wait for remaps): how long a frame textures never filled before may wait for the runtime to finish remapping memory, all threads together (0, no wait, as before; F1 Textures: New textures wait for remaps). Without it such a texture is filled with zeros where pages were away for that moment, and road decals can show black for a frame; with it on, picture quality was seen to suffer |
| `MUD_KEEP_MOVED_CHECKED = '1'` | Turn on the check of kept textures (F1 Textures: Check kept textures, off by default: on, gray road patches with black spots were seen): while a slot waits a frame for its new texture it keeps showing the old one only if that is the same texture by its bytes, else the neutral stand-in. Off, one of the same description was kept unchecked when the card had room, and for that frame a road could show another texture's surface (pink, green or black patches) |
| `MUD_KEEP_SIZED_CHECKED = '1'` | Turn on the check of kept textures of another size (F1 Textures: Check kept textures of another size, off by default: on, gray and black road patches and invisible objects were seen): while a slot waits a frame for its new texture in another size (sharper or blurrier) it keeps showing the old one only if the levels both have hold the same bytes, else the neutral stand-in; where they cannot be compared it is kept as before. Off, it was kept unchecked when the card had room |
| `MUD_TEXTURES_AT_ONCE = '0'`, `MUD_MOVED_LEVELS = '0'`, `MUD_SWEEP_FIRST = '0'` | Turn off the fixes of 2026-11-29 (gray textures, late scene data), to compare |
| `MUD_UNORDERED_NOW_KB = '0'` | Turn off the terrain page-table fix (from foxhound, build G): a small texture the game writes only from its shaders (its views picked from the view heap by index, never named by a command list) is made as soon as its view is written into the view heap, instead of waiting for a list that never names it. The terrain's page table is one: unmade, it read as nothing and the ground by the water showed one tile of the terrain atlas over and over, or black patches. By default (1024) textures up to 1,024 KB; a number sets that limit, `'0'` turns it off |
| `MUD_BC7_ROTATION_ANY_MODE = '1'` | Turn off the BC7 rotation fix (from foxhound, build G): the rotation bits of a block's header, which swap alpha with a colour channel, are read only in BC7 modes 4 and 5, the only modes that have them; elsewhere those bits belong to other fields, and reading them swapped colour channels in some texture blocks. `'1'`: read in every mode, as before |
| `MUD_LDS_FIRST_INIT = '0'` | Turn off the shared-memory set-up fix (from foxhound, build H): a compute program whose group's first thread sets up the group's shared memory (constants, under a test that only that thread passes) has it done whether that thread's lane still runs there or not. On the console a group whose first thread has left starts from what the group before it left there; on a PC card that is anything. Foxhound saw dark slabs on water along the horizon and beside rocks and boats from it. Part of the translation: changing it translates the shaders again |
| `MUD_LDS_BOUNDS = '0'` | Turn off the shared-memory bounds (from foxhound, build H): a program's reads of group-shared memory past its own give 0 and its writes there are dropped, as on the console. A card of 64-lane waves (AMD's) does this itself, so on one the check is made only in programs where the translation keeps memory of its own behind the program's (most mesh programs have none); other cards check everywhere. Part of the translation: changing it translates the shaders again |
| `MUD_MESH_LDS_WHOLE = '0'` | Size a mesh program's shared memory to the byte it asks for, as before, instead of the console's whole 512-byte granules (on by default). With the bounds check (`MUD_LDS_BOUNDS`) what a mesh program kept past its byte count read 0, and with `MUD_MESH_REAL_COUNTS=1` a street-lamp pole went invisible with a huge black triangle from it (2026-12-03). Part of the translation: changing it translates the shaders again |
| `MUD_MESH_COUNTS_SHARED = '0'` | With `MUD_MESH_REAL_COUNTS=1`: a mesh program whose counts differ between its threads no longer gives them through group-shared memory; it is tried at the end (`MUD_MESH_COUNTS_AT_END`), else draws the maxima. To find which plan of real counts left an invisible pole and black triangles over roads (2026-12-03). Part of the translation |
| `MUD_MESH_COUNTS_AT_END = '0'` | With `MUD_MESH_REAL_COUNTS=1`: a mesh program that would hold its outputs to the end to give its counts there draws the maxima instead, as without real counts. For the same search as `MUD_MESH_COUNTS_SHARED`. Part of the translation |
| `MUD_TRACK_GUARDS = '0'` | Turn off the descriptor tracking fixes (from foxhound, build K): working out which texture, buffer or sampler a game shader uses takes the lanes that run an access, not only those that reach its block (a sampler built on one side of a branch is told at a join after it), and a value a shader parks in a lane of a vector register and reads back in the same block is read back as itself rather than across lanes, with stricter checks of such lanes. More of the game's shaders translate. Part of the translation: changing it translates the shaders again |
| `MUD_GROUP_FENCE = 'device'` | Turn off group-scope barrier fences (performance plan 4.2, build L): in a game compute program that writes buffers or images but has no atomics, no global data share and no cache invalidations (so no group can know what another did), each group barrier fences those writes for the group only, as the console's barrier does, instead of waiting for them to reach memory every group sees. Programs whose groups can talk keep the device-wide fence. Part of the translation: changing it translates the shaders again |
| `MUD_THIN_BAKE = '0'` | Turn off bakes in order (from foxhound, build I): with lists written down (`MUD_THIN=1`), a list that draws the game's decoration bake (skin, tattoos, decals on clothes) is translated as the game records it, after everything every list handed over before it, so no later list can take the textures the bake needs before their upload has run (baked wrong, they show coloured noise for the whole scene). Mudskipper's own protection of bakes stays as it is. `'1'`: after its own list only. The game waits for it; the recording's second lines count the bake draws and the wait. Also live in F1 (Textures: Bakes in order) |
| `MUD_BAKE_MORE = '1'` | Test (from foxhound, build J): five more of the game's bake shaders (three decoration bake pixel shaders, and the vertex and mesh stages of ped texture compositing) are handled as bakes: every texture they might sample is uploaded before they draw, and their lists go in order. What they sample cannot be told from their code as the four known ones' can, so each such draw may wait for a whole texture pass (before that was told per draw, such passes stood 10-150 ms while driving). Off by default; the recording's second lines count their draws either way, and with it on what their passes take. Also live in F1 (Textures: More bake shaders) |
| (keys) F2, F4, ] | While playing, F2 starts and stops a recording of the overlay's numbers: a line for every frame (its time, the graphics card's and the submitting thread's time in it, the draws, when the game asked to present it and how long until it was shown, the swap chain's Present, how long the game was held for room in the line, what the line's thread worked, chose and waited at, what the submitting thread waited for (the submission lock, the card and why, title memory read with what read it), its preparing by part, and the shaders made, textures uploaded or memory-sweep wait in it) and a line a second with the frame rate over that second and the rest of the Performance tab, each stamped with the clock and the time since the start, a HITCH line for each frame of 50 ms or more and 1.6 times the typical with what the runtime did around it (shaders made, textures uploaded, the memory sweep's wait, the slowest list, skipped draws), a MARK line for each F4 (press it right after something happens), a SETTING line for each change in the menu, a head saying what the run uses (the frame cap, the upscaler, frame generation, the card's measuring, and the switches given at launch), with the card measured every two-second window the families of passes, the costliest programs, how the game's commands started (warm, or after what drains the card, and after the game's barriers by what our barriers made of them and after our state changes by which change: COLD; after our global barriers by what the game asked and what we waited for: GLOBALS) and how long one takes (SPREAD), the pipelines, root signatures, heaps and targets set by family of pass (CHANGES), what our translation of the costliest programs holds (DXIL), with the F1 switches below what their indirect commands ran (GROUPS) and who reads what the lighting passes use (READS), and our own work on the card by what it is (clamps, stand-in lighting, the upscaler, the present, texture uploads ahead of lists, the card copies' uploads, hashing and compare), and a summary at the end (with the share of frames slower than 35 and 40 fps, the doubled frames, and each part between F4 marks on its own). With F1 Pictures with F2 on (`MUD_REC_PICTURES`, below), the picture the upscaler is given for every frame too, saved beside the recording as a PNG each named by its frame's line, with a flipbook page. Saved in `%LOCALAPPDATA%\mudskipper\recordings`; F1 Performance shows where. Also F1 Tools, Recording. `]` runs the build's timed test by itself (docs/render-cost-plan.md, step R3b; `overlay/script.rs`): it waits for the shaders being made to settle (5 s with none, at most 90 s), starts a recording, and over 1:40 with the card measured holds 20 s with our indirect light off, 30 s with it in place of the game's (F1 Our indirect light at 3) and the game's probes at one frame in 3 (F1 Game's probes every), 30 s the same at one in 5, and 20 s with ours off again: FAMILIES and PROGRAMS give what the game's probes take, OURS ours, and the picture is yours to judge, moving (R3a's test held ours beside the light as it is, then everywhere, over 1:40; R2's test held 1:30 with nothing changed; R1's test turned the F1 switches Fewer argument clamp passes and Clamp tables in the card's memory each the other way twice over 3:26; R0's set the stand-in's indirect light to 0 three times; G5's turned Reads elsewhere on the card the other way three times; G4's tried its five switches over 5:20); each step is a named MARK (the summary's parts carry the names), and at the end the settings are put back and the recording stops. `]` again, or F2, stops it early, the settings put back all the same; the corner shows the step and the time left |
| (key) `[` | While playing with frame generation by our own in-between frames (`MUD_FRAMEGEN_VECTORS` or `MUD_FRAMEGEN_MOTION`, with the game's motion): the next in-between frame saved as PNG files in every debug view at once, in `%LOCALAPPDATA%\mudskipper\shots\<date>-<time>`: both real frames (`this-frame`, `last-frame`), the in-between frame as shown (`0-in-between`), the views 1 to 5 (`1-motion`, `2-depth`, `3-hud`, `4-this-vs-last-moved`, `5-how-made`), the new method's frame without and with its depth checks (`6-`, `7-`), and `about.txt` (the in-between time, the method, the switches). A recording running says `SHOT` with the folder. Not while the F1 menu is open |
| `MUD_REFLECT_BELOW = '<0..1>'` | Out of doors, shiny surfaces whose reflection points below the horizon (a painted girder under a bridge) take the light around them instead of the sky's, as a traced ray would on the console (1: all the way; 0, the default: off). F1 Lighting, Outdoor reflections (live); the readout at the centre shows the reflected way's height |
| `MUD_CLAMP_TABLES_ON_CARD = '0'` | The passes that check the game's indirect draw arguments on the card (~200 a frame, each between two full waits) read their tables of jobs from the list's upload memory in the PC's across the bus again, as before. On by default: they read them from memory of the card's own that the CPU writes directly, the pass's first read, which it waits for; the passes took 0.80 ms a frame in place of 1.12 in R1's test (docs/render-cost-plan.md 7.4). Needs resizable BAR (a recording's head says whether it is there); without it nothing changes. Live: F1 Switches, Frame pacing: "Clamp tables in the card's memory" |
| `MUD_STRIDES_ON_CARD = '1'` | The game's shaders read the table they look up every buffer they pick from the view heap by an index in (its stride, size and address; `SLOT_STRIDES`, 32 MB a view heap) from a twin in the card's own memory, written with it word for word, instead of from the upload buffer in the PC's memory over PCIe. Needs memory of the card's the CPU writes directly (resizable BAR, GPU upload heaps); a recording's head says whether it is there, and without it nothing changes. Off by default; F1 Switches, Frame pacing: "Lookup table in the card's memory (test)" (live). `'0'`: no twin is made at all |
| `MUD_BATCH_PAST_WAITS = '1'` | A batch of argument clamps (the game's draw arguments checked on the card before draws read them; each new batch a pass and a full wait on the card) stays open past the game's waits when the dispatches before can only have written other buffers than the ones it reads: every buffer the batch reads tells of shaders' writes, no shader of the list was declared to write one, and the dispatch stores neither by address nor through views it picks. Unsure, it ends as before. Off by default; F1 Switches, Frame pacing: "Fewer argument clamp passes (test)" (live), and a recording's second lines count the dispatches a batch was kept open past. Half the clamp passes of a frame opened after such waits (recording of 2026-12-01 23:44); in R1's test it passed only ~4 of them a frame and saved no measurable time (docs/render-cost-plan.md 7.4) |
| `MUD_SYNC_IN_JOB = '0'` | Turn off the memory copies in the game's call (docs/gpu-plan.md A1, build G1; on by default): the list that brings our copies in the graphics card's memory up to date goes in a call of its own again, once every earlier submission is sent. On, the card waited 0.3-0.45 ms a frame less between lists. Live: F1 → RUNTIME → FRAME PACING → "Memory copies in the game's call" |
| `MUD_DEPTH_READ_BOTH = '1'` | Test (docs/gpu-plan.md A4, build G2): a draw that writes neither depth nor stencil keeps its depth buffer in the read state shaders can also read, and shaders read depth buffers in that state, instead of the buffer moving to the write state and back between such draws and the passes that read it. Live: F1 → RUNTIME → FRAME PACING → "Depth kept readable (test)" |
| `MUD_SKIP_EMPTY_LISTS = '0'` | Send every list of the game's again (docs/gpu-plan.md, draw-less lists, build G4; on by default): on, a list into which nothing but settings was recorded (no draw, dispatch, copy, clear, query or barrier) is left out of its submission, its state list ahead of it still sent. Such a list does nothing on the graphics card, and the card takes ~7 µs to change into a list; a frame had ~225 of the game's lists, ~138 of them without a draw. Live: F1 → RUNTIME → FRAME PACING → "Leave out empty lists"; a recording's second lines count the lists and those left out |
| `MUD_PRELUDE_FOLD = '1'` | Test (docs/gpu-plan.md A3, build G4): a list of the game's ends with each texture it leaves in the state the last state list of ours moved it from, moved on as that one did, so the next list's state list ahead of it usually has nothing to do and is not made (~71 a frame, ~4 µs each on the card). A wrong guess costs a state change, never a wrong picture. Off by default. Live: F1 → RUNTIME → FRAME PACING → "Fold state lists (test)"; a recording's second lines count the state lists and the textures moved |
| `MUD_SEND_BAR = '0'` | The bytes a submission sends up written by the CPU into system memory and copied across the bus by the card, as before. By default (on) they are written straight into the card's memory, so the card has no copy to make (−0.2 ms a frame of the card's time in recording 130134; the submitting thread no slower) |
| `MUD_JOIN_PARTS = '<n>'`, `MUD_JOIN_LISTS = '<n>'`, `MUD_JOIN_BORROW = '1'` | How many parts of the game's submissions (cut at its waits for memory values) are prepared together and sent as one (1: none; with `MUD_JOIN_SEND = '1'` in one call), at most how many lists they hold (48), and whether a wait another queue's part will meet takes that part along first (off). Read at each part since build G4 (docs/gpu-plan.md A2): F1 → RUNTIME → FRAME PACING → "Parts joined", "Lists joined", "Join past other queues' writes (test)" |
| `MUD_CARD_REFRESH = '1'` | Test (docs/gpu-plan.md, build G5; with `MUD_CARD_STEPS` and `MUD_RELAY = '2'`): when a submission brings a host copy up to date over bytes that a copy at its place in a flight still on the card put through another host copy (a block of the game's constants read through another buffer over the same memory), our list in front of the submission copies those bytes on the card, out of the host copy the flight wrote, instead of the submitting thread waiting for that flight to land. The wait took ~22 ms every other frame in a busy street, the card ran dry behind it and the frames came in pairs (48 and 21 ms). Off by default. Live: F1 → RUNTIME → FRAME PACING → "Reads elsewhere on the card (test)"; a recording's second lines count those done and the submissions that waited instead |
| `MUD_READ_BACK_WORK = '1'` | Measuring (docs/render-cost-plan.md, step R0): what each of the game's indirect commands ran (groups, or a draw's vertices) is copied back from the card once its list has run, as `MUD_FLASH_WATCH` does but without looking at frames or logging, and a recording made while the card is measured writes per costliest program its commands a frame, those that ran empty and the work of one with its spread (GROUPS). Costs a little card time. Off by default. Live: F1 → RUNTIME → OVERLAY & INTERFACE → "Read back what indirect commands ran (test)"; the timed test (`]`) turns it on in its last 30 s |
| `MUD_READS_WATCH = '1'` | Measuring (docs/render-cost-plan.md, step R0): over two frames every 120, the views each draw and dispatch reads and writes (through its tables, and a draw's targets) are noted by program, and a recording made while the card is measured writes, for each of the game's lighting and ray passes, its views (format, size) and which other programs write them, read them in the same frame and read what it wrote the next frame (READS). Views are matched by the memory they view, so a pass's R32_UINT view and another's R9G9B9E5 view of the same texture are one; a view is written when the program stores to its kind (buffer stores for buffers, image stores for textures; step R1). Costs time on the game's threads in those two frames. Off by default. Live: F1 → RUNTIME → OVERLAY & INTERFACE → "Who reads what (test)"; the timed test (`]`) turns it on in its last 30 s |
| `MUD_REC_PICTURES = '1'` | For finding what looks wrong: while F2 records, the picture the upscaler is given (at the render size, before the upscaling and the game's UI) is copied on the card for every frame, read back once its list has run, made 8-bit and kept in memory; when F2 stops they are saved beside the recording, in a folder of its name ending `-pictures`: a PNG each named by its frame's line in the recording (`02-53-19.695_f000123.png` for the line `02:53:19.695 +00:02.9  frame 123 ...`), `pictures.csv` (file, frame, clock, seconds since the start, exposure, texels that are no number or infinite) and `flipbook.html`, which steps through them (arrow keys, shift for ten; space plays them at the pace they were shown) with the recording's lines of their frames beside them. A picture is the one sent to the card last before its frame was shown. Light is made 8-bit with one exposure for the whole recording, measured on the first picture that is not black, through ACES's filmic curve (not the game's own tone curve); texels that are no number or infinite show magenta. The corner shows how many are kept, then the saving. Costs a copy on the card and some CPU a frame while recording. Off by default. Live: F1 → RUNTIME → OVERLAY & INTERFACE → "Pictures with F2" |
| `MUD_REC_PICTURES_GB = '<n>'`, `MUD_REC_PICTURES_EVERY = '<n>'`, `MUD_REC_PICTURES_EXPOSURE = '<stops>'` | With `MUD_REC_PICTURES`: the memory the pictures are kept in until F2 stops, the last of them (4 GB: about 11 s at 60 frames a second at 1920×1080; fewer while the PC is short of memory); one upscaling in `n` kept (1, every one); the exposure so many stops brighter (darker, below 0) than measured, or `each`: each picture measured on itself (for a recording that goes from bright to dark) |
| `MUD_REC_PICTURES_BETWEEN = '0'` | With `MUD_REC_PICTURES`: while frame generation makes frames the pictures are, by default, the frames shown, in the order they are shown: each in-between frame (a cyan square edged black in its bottom-right corner, its name ending `_between`) and the real frame after it (`_real`), as presented (the output size, with the game's UI), at half the size each way, copied on the list FFX hands frame generation; FSR's own in-between frames (frames without the game's motion) are not taken. `0` or `off`: the upscaler's pictures, as without frame generation. |
| `MUD_DRAW_STATS = '1'` | For finding where the drawing programs' time goes: while the card is measured (F1 card-cost panel, Measure), each of the game's timed commands is also wrapped in a pipeline statistics query that counts its work (vertex, mesh and amplification shader lanes, the primitives the rasterizer was given, the pixels shaded; the first 1,024 commands of a list). The recording's WORK SPLIT line then splits each costliest drawing program's time by a least-squares fit into a fixed part a command and parts per lane, per primitive and per pixel. Measurement only: nothing drawn changes, but the queries may lengthen the times measured, so compare its splits, not its totals (off by default) |
| `MUD_LEAVE_OUT = '<names>'` | Measuring, and the hook the lighting replacement needs (docs/render-cost-plan.md, step R1): the game's dispatches of these programs, direct and indirect, are left out. Program names as a recording prints them, comma-separated; a name ending in `*` takes every name that starts so (`CS_ScreenProbes_*`). The picture is wrong while a pass is out (what it writes stays as it was); a recording made with it shows what leaving that chain out saves. Given at launch only; none by default. The log names each program left out |
| `MUD_LEGACY_PROOFS = '0'` | Turn off the range proofs' further proofs (docs/render-cost-plan.md T7, step R2; on by default, with `MUD_LEGACY_MUL = 'data'` and the range proofs only): values read from the program's own memory (register arrays, group-shared memory, its constant tables) are as finite as everything put there; ranges are followed round loops (a value that stays between 0 and 1 keeps that range); a product by a factor between -1 and 1 stays within the other factor; and `select(x > k, x, ...)` knows `x > k` in that arm. More legacy products then lose their zero tests. Exact under `data`'s model. Part of the translation: the first launch with it on translates the shaders again (with it off, the translations made before are used) |
| `MUD_LEGACY_RANGES = '0'` | Turn off the range proofs of legacy products (docs/gpu-plan.md B3, build G4; on by default, with `MUD_LEGACY_MUL = 'data'` only): the clean-up follows each value's range (saturates, clamps, squares, sums of those, divisions by values away from 0, logarithms and roots of positive values...) and drops the zero test of a legacy product (0 times anything is 0) where a factor can be neither infinite nor not a number, or never 0. Exact under `data`'s model. Part of the translation: changing it translates the shaders again |
| `MUD_MESH_QUAD_OPS = '0'` | Turn off the quad reads in mesh programs (docs/gpu-plan.md B4, build G4; on by default): a constant quad pattern (DPP quad permutations, quad swizzles) reads across with the host's quad operations, as pixel programs do, instead of four lane reads and their selects. Exact. Part of the translation |
| `MUD_LDS_FRONT = '0'` | Turn off the counts in front (docs/gpu-plan.md B5, build G4; on by default): a mesh program that keeps its real counts in shared memory keeps them in 128 dwords in front of the program's own instead of behind them, so on a card of 64-lane waves (AMD's) the program's reads and writes past its end need no bounds check, as in programs with nothing of ours behind (`MUD_LDS_BOUNDS`; the group barrier stays). Exact. Part of the translation |
| `MUD_RDNA_FLOAT = '<bits>'` | The exact RDNA shortcuts of the translation, as a set of bits (decimal or `0x` hex): 1 the host's max/min, 2 legacy products, 4 `med3` of ordered constants, 8 `fract`, 16 normalized buffer formats, 32 `v_cvt_pkrtz_f16_f32` as the host's conversion (docs/gpu-plan.md B6, build G4). All when unset; `'31'` as before build G4; `'0'` none. Nothing on other cards. Part of the translation |
| `MUD_SWEEP_LATER = '0'` | The once-a-second memory sweep's letting go of caches under memory pressure (the commit valve), its look at the card's memory, its letting go of empty pool blocks and its pipeline-library trim run on the submitting thread again, as before: there they held it 3-23 ms once a second and that frame's present came late (two frames shown close together). By default they run on the sweep's own background thread, one at a time; a recording shows each part's time |
| `MUD_CARD_RESULTS_HALVES = '0'` | The results of the compare of our copies in the graphics card's memory go into one area again, which starts over only once nothing of ours is on the card: with the card always busy, about every 30 frames everything sent to it is waited for (~20 ms; a present late and two frames shown close together, "waited for the card: lists in the air" in a recording). By default the area is two halves taken in turn, and a full half is left for the other, whose submissions have long since run |
| `MUD_WINDOWS_BAR_MB = '0'` | The title's memory outside its buffers (the windows: vertices, indices and constants from its own allocator) no longer goes into the card's memory through the bus; `MUD_CARD_WINDOWS_MB`'s copies take it instead. By default up to 8000 MB of it lies in the card's own memory, which the CPU writes directly through resizable BAR, while a fifth of the card's budget is free (textures keep their room): no copy on the CPU's side and nothing sent up before each submission. Against the copies, the submitting thread's copies in the card's memory took 2.4–2.6 ms a frame instead of 7.5. Another number sets the most; the recording's each-second line says how much went there |
| `MUD_CARD_WINDOWS_MB = '0'` | Windows that `MUD_WINDOWS_BAR_MB` leaves (by default, little; with `MUD_WINDOWS_BAR_MB = '0'`, all of them) stay in the PC's memory, read by the card over the bus, as before. By default up to 8000 MB of them get copies in the card's own memory while a fifth of the card's budget is free, the CPU's side staying where it was and what changed going up before each submission: on one route 32.7 fps without, 39.2 with, but the submitting thread's copies in the card's memory took 6–7.5 ms a frame instead of ~2. Title memory by address on the card counts under the same number. Another number sets the most |
| `MUD_WINDOWS_ROOM_PERCENT = '85'` | The share of the card's memory budget (what Windows lets the game hold, about 20 GB of a 24 GB card) up to which windows are placed on the card, through the bus or as copies; past it a window stays in the PC's memory for as long as the game keeps it, and every draw reads it across the bus. 50 to 90; 80 by default, as before; the launcher sets 85 on a PC like the one Mudskipper is tuned on (a card of 20 GB or more, AMD or NVIDIA, and 48 GB of RAM or more). Runs at 1080p and 1440p render (2026-12-05) left 1.1 to 2.2 GB of windows in the PC's memory at 80 %, the card at 83 % of its budget: try 85, then 90. Windows placed so take card memory textures could use: those runs turned no texture away for want of room, but watch for "for want of room" in a recording. The recording's second lines count the windows refused and why. Same on AMD and NVIDIA cards |
| `MUD_PARTLY_LOOK_FRAMES = '4'` | The most frames between looks at a texture the game streams in that was uploaded with only part of its memory there (its small levels): it shows blurred until a look finds the rest and uploads it again. 4 by default; `0`: the looks back off to about a second apart, as before. The launcher also keeps the game's Textures level at the console's 2 in the Medium preset (which has 1, a blurrier mip bias) on a PC like the one Mudskipper is tuned on (a card of 20 GB or more, AMD or NVIDIA, and 48 GB of RAM or more); Textures in F1, or `MUD_TITLE_QUALITY` in Extra, still sets any level. Same on AMD and NVIDIA cards |
| `MUD_SWEEP_BEHIND = '0'` | Freeing unused memory waits again for everything sent to the graphics card, at most every `MUD_SWEEP_SETTLE_MS` (each wait empties the card's queue: a hitch). By default it runs once a second while the card is still busy, since what it frees is held by nothing the card still runs. F1 Runtime, Frame pacing: "Free memory without waiting" (live); F1 Performance, Frame pipeline: "Sweep's full waits" counts both kinds |
| `MUD_SWEEP_SETTLE_MS = '<ms>'` | With `MUD_SWEEP_BEHIND = '0'`: how often, at most, freeing unused memory waits for everything sent to the graphics card (1500 as before; 0: only when it is idle anyway). With presents sent ahead each such wait empties the card's queue; F1 Performance, Frame pipeline: "Sweep's full waits" counts them and their length. F1 Runtime, Frame pacing: "Memory sweep's full wait" (live) |
| `MUD_SUBMIT_PREP = '1'` | Experimental: work prepared when the title submits it. No gain measured yet |
| `MUD_BATCH_BUFFER_STORES = '0'` | Every dispatch ends the batch of indirect-argument clamps at the game's next wait, as before. By default only dispatches whose shaders can store to buffers do (arguments are buffers; texture-only passes cannot change them), so fewer clamp passes and full waits run on the card |
| `MUD_CLAMP_SKIP_WAIT = '0'` | Every pass that clamps indirect draws' arguments waits for all the card's work before it, as before. By default a pass leaves that wait out when its batch only ended full and no shader stored to a buffer since the last pass, which waited already |
| `MUD_MENU_LARGE = '0'` | The menu (F1) at its old size (980 by 648 points); by default it takes most of the screen, up to 1560 by 1000 points, so more fits without scrolling |
| `MUD_MESH_REAL_COUNTS = '1'` | Mesh shaders tell the card the vertex and triangle counts the game's own culling left, where every thread of a group can know them before the first output (otherwise, and without it, the declared maxima, every slot past the game's count an empty triangle). F1's shader-cost panel says how many of the mesh shaders a run uses give their own counts, and why the others do not. Where the request is sent by one lane, the counts pass through group-shared memory, and where that lane may end the program on its own, every output is held to one block at the end. On by default with the fast renderer (`-Fast`, the launcher's default; 2026-11-30 on an RX 7900 XTX: 26 to 29 fps, the 90th percentile 52 to 36 ms, steady frame times); `'0'` turns it off. Its translations have a cache key of their own: switching translates every shader once, after that it is instant |
| `MUD_MESH_SPLIT = '0'` | Mesh shaders whose outputs pass DirectX's 32 KiB at 128 vertices (characters, spatter) run as one group instead of four (each doing all the vertex work), declared past the limit, which AMD's driver takes. F1's shader-cost panel marks the split ones `×4`. The first run with it translates every shader again; off again is instant |
| `MUD_SHADER_COSTS = '1'` | Times every draw and dispatch of the game on the card and shows the costliest shaders in F1 (Performance, "Shader costs on the card"; its button turns it on and off while playing). Costs the card a little while on. Off by default |
| `MUD_THIN_PROFILE = '1'` | Times every call our translating threads make, by kind (draws, barriers, constants, ...): the F1 stats' COMMAND TRANSLATORS then list the kinds that take longest. Costs a little time, for measuring only |
| `MUD_LIBRARY_STORE_LATER = '0'`, `MUD_LIBRARY_SAVE_IDLE = '0'` | The pipeline library as before: a pipeline made while the library is being saved waits for the save before the game can draw with it, and the library is also saved every 20 s while pipelines are being made (by default it is saved when they are all made, and those made during a save are stored after it) |
| `MUD_AMBIENT = '0'` | Turns the lighting stand-in off: the game's own light alone, darker interiors, about 0.6-0.9 ms a frame saved. By default its estimate is used in full (`1.0`) |
| `MUD_OUR_LIGHT = '3'` | Our own indirect light in place of the game's (docs/render-cost-plan.md 3.5, steps R3a to R3c; F1 Lighting, Our indirect light, live): `1` in the left half of the picture, left of a bright line, with the light as it is now in the right half; `2` everywhere, the game's lighting passes still running, so it costs our passes on top (the recording's OURS line); `3` everywhere in place of the game's: the game's screen probes and final gathers run only one frame in `MUD_OUR_LIGHT_EVERY`, which saves most of their time; `0` (the default) off (R3c made `3` the default for a while; dark areas looked worse, 7.11). It bounces the light of what is on screen (the game's own lit picture of the frame before) off nearby surfaces with their shadowing, at half size, and takes the stand-in's estimate for what is further away (so it needs `MUD_AMBIENT` at a share, the default; without it `3` leaves nothing out) |
| `MUD_OUR_LIGHT_EVERY = '3'` | With `MUD_OUR_LIGHT=3`: the game's screen probes (their passes before the resolve) and final gathers run one frame in this many, 1 to 15, odd (an even number counts as the odd one above; F1 Lighting, Game's probes every, live). `5` is the default (R3b's recording: −1.4 ms a frame, `3` −1.1 ms); `1` runs them every frame, saving nothing. The game's resolve and the rest run every frame; what only the probes keep up (the probe light skin and leaves let through, the resolve's inputs) is up to this many frames old, twice that for what the game alternates frame by frame (docs/render-cost-plan.md 7.9) |
| `MUD_OUR_LIGHT_FLOOR = '1'` | With `MUD_OUR_LIGHT` on: ours is never darker than this share (0 to 1) of the light as it was at that point (the game's resolve and the stand-in after it). Ours bounces the screen's light of the frame before, which with ours in place holds ours, so a dark frame made the next one darker with nothing below it. `0` (the default) off. Read at launch |
| `MUD_OUR_LIGHT_SKY = '1'` | With `MUD_OUR_LIGHT` on: the sky's least light goes by whether the game's own light is the sky's and the sky was seen lately (as the reflections' bound decides it), instead of by the stand-in's out-of-doors share, which fell to 0 in night streets (street lamps raise the screen's mean) and stayed up for seconds in a room entered by day. `0` (the default) as before. Read at launch |
| `MUD_OUR_LIGHT_GLOW_CAP = '8'` | With `MUD_OUR_LIGHT` on: the brightest light of the screen ours bounces, 0.5 to 32; brighter lamps are scaled down so one lamp makes no blotch around it. `32` (the default) as before. Read at launch |
| `MUD_OUR_LIGHT_SOFT_GLOW = '1'` | With `MUD_OUR_LIGHT` on: each step of ours takes the screen's light as the mean of the four texels around it, not one texel, so a small lamp doesn't light a whole step on its own. `0` (the default) as before. Read at launch |
| `MUD_OUR_LIGHT_WIDE_NORMALS = '1'` | With `MUD_OUR_LIGHT` on: ours takes a surface's facing across about 10 cm, as the stand-in's shading does, rather than from one texel's depth, where a low-poly surface shows each triangle flat. `0` (the default) as before. Read at launch |
| `MUD_OUR_LIGHT_TURN = '1'` | With `MUD_OUR_LIGHT` on: ours turns its sampling pattern each frame (over 16 frames), so the upscaler's history smooths out what a fixed pattern leaves as blotches. Watch for shimmer. `0` (the default) as before. Read at launch |
| `MUD_OUR_LIGHT_THICK_FAR = '1'` | With `MUD_OUR_LIGHT` on: surfaces more than 10 m away are taken as thicker, in step with distance (0.5 m up to 10 m), so far thin things (poles, railings) leave less of a halo. `0` (the default) as before. Read at launch |
| `MUD_OUR_LIGHT_FAST_TRACE = '1'` | With `MUD_OUR_LIGHT` on: the trace finds its steps' sectors without an arc cosine and a sine each (the sine from the cosine by the angle-difference rule): the same light but for rounding, at most one step of its 9-bit storage, and a little cheaper. `0` (the default) as before. Read at launch |
| `MUD_AMBIENT_FLOOR = '0.2'` | The default. With the stand-in's estimate (`MUD_AMBIENT = '1.0'`): indoors, no indirect light darker than that level (and never above the light the screen shows, so rooms at night stay dark), shaded by where the estimate finds light coming from; out of doors, by day or night, the game's own light stays. Also in the menu (F1, Lighting). `MUD_AMBIENT_FLOOR_SHAPED = '0'`: the same light on every surface |
| `MUD_AMBIENT_FLOOR_BRIGHT = '0'` | Bounds the floor above by the light the screen shows on average, as before. By default (on) it is bounded by the screen's bright light (its brightest few cells): indoors by day the average is the dark room around the windows, and the floor stayed far below its setting. F1, Lighting: "Floor by bright light" |
| `MUD_AMBIENT_INDOOR_MOST = '<multiple>'` | Indoors, the most of the game's own indirect light as a multiple of the stand-in's estimate of the room's light (default 1.5; 0: as before, up to 4 times the view's typical light). Beside windows the game lets in the sky's light through its missed rays, 4 to 6 times the room's, noisy: a red bed showed white and sparkling. F1, Lighting: "Indoor light limit" |
| `MUD_AMBIENT_FLOOR_KEEP = '0'` | The indirect light floor follows the screen's bright light of this frame, as before. By default (on), in a room it keeps the brightest of the last seconds (letting go over about 15 s): facing a bare wall the screen shows almost no light and the room fell nearly black. F1, Lighting: "Floor keeps the room's light" |
| `MUD_AMBIENT_SHADE_INDOORS = '<0 to 1>'` | Indoors, how much the game's own indirect light is shaded by the stand-in: darker in creases, corners and under things (the crease shade) and on surfaces facing away from the light the estimate found, brighter facing it. With ray tracing off the game gives every surface the same sky light, so walls, doors and characters looked flat. Default 1, up to 3 for more contrast; 0: as before. A bound on the light without the game's history, not a product, so it is not taken again each frame (as a product, at 2 it crawled while moving). F1, Lighting: "Indoor shading" |
| `MUD_AMBIENT_SHADE_OUTDOORS = '<0 to 3>'` | Out of doors, how much the game's own indirect light is shaded by the creases: darker in corners, at the feet of walls, under cars and overhangs, between things. With ray tracing off every ray the game traces misses, so in the shade every surface had the same sky light and looked flat. The light is held below that share of the game's own light around before its history (a bound, so it is not taken again each frame). Default 0.5 (half; 1 fully, up to 3 for more contrast); 0: as before. Uses Crease strength and Crease radius. Costs the creases' 12 depth reads a pixel out of doors too. F1, Lighting: "Outdoor shading" |
| `MUD_AMBIENT_RT_HOLD = '0'` | With ray tracing on (`MUD_BVH_BUILDER=1`) and the stand-in set (`MUD_AMBIENT`): on a frame the structure builder rests (one of its stages was dropped, so none runs that frame and the next) the stand-in alone lights the diffuse light, from its cells and points as they were the last time it ran, as before. By default (on) the game's diffuse light of each traced frame is kept with the depth, and on a rest frame each pixel takes the kept light of the pixel near it (within 8) whose depth matches its own (within 8%), so the frame is lit like the frames around it: no shimmer on floors with the stand-in, no black patches and flicker without it ("Indirect light" at 0). Where nothing matches (what just came into view) the stand-in's light stays; a copy more than 3 frames old is not used. Costs a copy of 8 bytes a pixel each traced frame and a search of 41 depths a pixel on a rest frame |
| `MUD_AMBIENT_SKY_MEMORY = '0'` | A view counts as indoors or out of doors by the game's own light alone, as before. By default (on) a view with no sky in it for about 6 seconds also counts as a room: its dark corners get the indirect light floor and its floors stop reflecting the sky. A bedroom lit by a sunset through its windows counted as out of doors by both light tests. A moment of sky in view counts as out of doors again. F1, Lighting: "Indoors when no sky is seen"; the readout's Sky row shows it |
| `MUD_REFLECT_RAYMISS_ROOM = '1'` | In a room with no sky in view for a while, the light the game's missed rays return (with ray tracing off, all of them: the sky's) is bounded by the room's light too, as the reflections are. Off by default: a test for a bed's sky-coloured sheen at low angles. F1, Lighting: "Missed rays indoors: room light" |
| `MUD_REFLECT_ROOM = '0'` | Indoors, reflections keep the sky the game's missed rays return wherever sky is seen near the place or high in the view, as before. By default (on) only where the reflected direction meets the sky on screen: beds and floors beside windows no longer show a speckled blue-white sky. F1, Lighting: "Reflections: room only indoors". `MUD_REFLECT_INDOOR_SKY` (0.25; 0 to 1, F1 "Indoor sky in reflections"): how much of the sky a reflection pointing at a window keeps indoors |
| `MUD_REFLECT_STANDIN = '0'` | Turns off the reflection stand-in |
| `MUD_STARTUP_CARD = '1'` | Shows the startup progress card (off by default) |
| `MUD_KBM_PC = '0'` | Turns off the PC-style keyboard and mouse, on by default since 2026-12-01 (then the keyboard is the plain stand-in table and the mouse does nothing). A controller works alongside them: both feed the one pad the game sees. A click in the game's window (or `F2` / `` ` ``) locks mouse look, `Esc`, `P` or `F2` frees the cursor. Sensitivity: `MUD_MOUSE_SENS`; invert: `MUD_MOUSE_INVERT_Y = '1'`. The keys follow the player and the game's own controls screen: on foot Space jumps, Shift runs, Ctrl crouches, R melee, Q cover, E/F interact, left mouse shoots, right aims; in a car W/S are gas and brake, A/D turn, Space handbrake, E horn, H headlights, left mouse shoots; aircraft and bicycles have their own keys. The menu (`F1`, game settings tab) shows what was detected |
| `MUD_KBM_CONTEXT = '0'` | With `MUD_KBM_PC`: the keys as before 2026-11-30, everywhere. `'foot'`, `'vehicle'`, `'aircraft'` or `'bicycle'`: those keys everywhere, if detection is wrong. A key held while getting in or out does nothing until pressed again |
| `MUD_KBM_AIRCRAFT_KINDS = '…'`, `MUD_KBM_BICYCLE_KINDS = '…'` | With `MUD_KBM_PC`: which vehicle kinds (the number the menu shows) take the aircraft or bicycle keys; every other vehicle drives as a car. None by default |
| `MUD_MOUSE_CLICK_LOCK = '0'` | With `MUD_KBM_PC`: a click no longer locks mouse look; only `F2` / `` ` `` do (as before 2026-11-30) |
| `MUD_MOUSE_SMOOTH = '1'` | With `MUD_KBM_PC`: mouse look smoothed as before 2026-11-30. By default each frame gets the mouse's own motion in it, nothing carried over; the game still caps how fast its camera turns, so raise its own look sensitivity first. `MUD_MOUSE_DEADZONE = '0.15'` and `MUD_MOUSE_CURVE = '2'` undo a dead zone or curve the game puts on its stick (small movements lost, or slow then sudden) |
| `MUD_MOUSE_DEVICE = '1'` | With `MUD_KBM_PC`: the game gets a mouse of its own (it asks for one; the menu's "The game asks for" row) instead of the mouse moving the right stick. Off by default: in the first try the camera did not follow it. The game asks for its mouse as an aggregate device, which this answers with it. The menu's "The game's use of it" row says whether the game reads it. Clicks still press the pad's buttons too |
| `MUD_KBM_STEER_MS = '250'`, `MUD_KBM_PEDAL_MS = '150'` | With `MUD_KBM_PC`, in a vehicle: how long A/D take to full lock and W/S to full throttle or brake (`'0'`: at once) |
| `MUD_D3D12_ADAPTER = 'NVIDIA'` | Picks a GPU by index or part of its name (hybrid-graphics PCs) |
| `MUD_CARD_SETTINGS = '0'` | Nothing is chosen for the card's maker. By default a run (from the launcher, the script or by hand) looks at the card it will draw on when it starts and, on an NVIDIA card, sets what such a card needs where it is not given by hand: `MUD_FAULT_NOTES_LATE=0` (the 59 programs that walk the ray-tracing structures come out as modules NVIDIA's compiler takes; noted late, it faulted on them and their pipelines were refused) , `MUD_INDIRECT_WIDE_NVIDIA=1` (an indirect dispatch of more than 65,535 groups runs whole, as on an AMD card; `0`: cut to 65,535, which loses the lowest tiles of a 2560×1440 picture), `MUD_DWORD_VIEWS=1` (below), `MUD_MESH_QUAD_OPS=0` (a mesh program's quad swizzles as lane reads: NVIDIA's quads in a mesh program are not threads 4n..4n+3, and characters and vehicles came out in shards), and the title's 32-bit graphics memory read by the card (renderer port 1, `MUD_PORT_CONSTANTS=1`) on a twin in the card's own memory (`MUD_PORT_TWIN=1`, with the title's constant buffers on 256 bytes, `MUD_TITLE_CBV_ALIGN=256`): read in place across the bus, an RTX 5070 Ti drew whole at 4-5 fps; on the twin, whole at 13-14. The twin tore with the launcher's **Fast** settings, so on an NVIDIA RTX card the launcher and `play.ps1` leave those out (`play.ps1 -FastOnNvidia` keeps them). On an AMD card or any other nothing is chosen and nothing changes, Fast included. The log says what was chosen. The launcher also takes the screen's size for the game's own output (4K) on an NVIDIA card with a smaller screen. docs/nvidia-port-runlog.md |
| `MUD_DWORD_VIEWS = '1'` | Chosen for NVIDIA cards (`MUD_CARD_SETTINGS`); off elsewhere. A buffer view of the title's that begins between two multiples of 16 bytes is made in place as a structured view of 4-byte elements. D3D12 makes raw views on 16 bytes only; an AMD card's heap has raw twins for the rest, whose descriptors the layer moves (`move_raw`), which NVIDIA's descriptors do not allow and whose heaps (1,000,000 views) have no room for. Without it such a view read a copy of its own bytes brought up to date from the title's memory (about 2,900 a frame of the city, 700 new copies a frame), which never held what a shader had written through another view of the same bytes that frame: on the RTX 5070 Ti the scene's triangles went between the wrong vertices and the culling was stale (2026-12-05). The card reads and writes such views in place byte for byte (test `raw_views_at_dword_offsets_on_the_card`). `0`: the copies, as before |

Every `MUD_…` setting is described in a comment where the code reads it.

## The portable scripts

`scripts\portable` is the older way without the source code (the launcher in
`mudskipper.exe` does all of it): put `mudskipper.exe` and the three `mudskipper-*.cmd` files next to the game's executable.

| File | Use |
|---|---|
| `mudskipper-play.cmd` | Starts the game with the same defaults as `play.ps1`. Add words in any order: `fsr3` (or `fsr4`), `balanced`/`performance`, `framegen`, `borderless`, `raytracing`, `nosoftpages` |
| `mudskipper-shaders.cmd` | Translates the shaders and makes the pipelines ahead |
| `mudskipper-settings.cmd` | The settings both use; also where the FSR DLL folder is set |

Logs go to `mudskipper-logs\` next to the game.

## The in-game overlay

**`F3`** shows the HUD: frame rate, frame time (with the p90 and the longest), GPU busy,
the submit thread's time, graphics memory (amber past the point where new textures stop, so above 93%
by default), late command lists and, while there are any, pipelines being compiled.

**`F5`** shows the system specs at the top right: the CPU, GPU and RAM by name (the RAM's size,
maker, type and speed as the firmware describes it), each with its load. The GPU's is Task Manager's:
its busiest engine, every program's use summed.

**`F1`** opens the menu; `F1` or `Esc` closes it. While it is open the game gets no input
and the cursor shows. `Q` and `E` change tabs. The panel at the right describes the
setting in focus.

| Tab | What is in it |
|---|---|
| **Performance** | Frame rate and its history, the frame's steps, command translators, CPU, video memory and RAM, the texture queue, pipelines and caches |
| **Game Settings** | Upscaling and frame generation, then the game's own quality levels |
| **Lighting** | The indirect light stand-in, crease shading and indoor reflections. `F6`/`F7` lower or raise the light, `F8` turns crease shading on or off, `F9` goes back to the run's start |
| **Runtime** | Frame pacing (with 30, 40, 60 fps and uncapped buttons), texture, pipeline and overlay switches, and the run's `MUD_…` variables |
| **Tools** | Write the counters or the video memory breakdown to the log, save the pipeline library and, in a diag build started with `MUD_RECORD`, capture a frame |
| **Cheats** | Only once turned on, see below |

**Game Settings.** Change one or more quality levels, then press **Apply**; **Revert**
drops changes not applied yet and **Restore all** goes back to the run's start. The game
takes them when its own settings update runs, which in play it may not do for a long
time: **Force apply** shows while a change waits.

**Cheats** (story mode). Turn the tab on under Runtime → Overlay & Interface → "Cheats
tab", or with `MUD_CHEATS=1`: heal, god mode, about $100,000, the wanted level,
vehicle repair, weather, time of day and eight of the game's dormant cheat vehicles
(numbered: their names are not in its code). Each calls the game's own function, whose
code is compared first; one that differs is shown as unavailable. God mode refills
health, so a hit that kills at once still kills. Armour and infinite ammo are not
offered. *No cheat has been confirmed to work in a logged run yet (2026-11-28).*

Menu choices are saved in `%LOCALAPPDATA%\mudskipper\overlay.txt`.

## AMD FSR upscaling and frame generation

The game's own upscaler is used by default. AMD's PC FidelityFX can replace it, and
can also make a frame between each two of the game's (frame generation).

**The DLLs** come with the repository in `bin\fidelityfx-2.4.0`, from AMD's
[FidelityFX SDK 2.4.0](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/tree/v2.4.0/Kits/FidelityFX/signedbin)
(`Kits/FidelityFX/signedbin`, MIT licence):

- `amd_fidelityfx_loader_dx12.dll`
- `amd_fidelityfx_upscaler_dx12.dll`
- `amd_fidelityfx_framegeneration_dx12.dll` (frame generation)

`play.ps1` uses that folder by itself, and `mudskipper.exe` has copies in it, which the
launcher writes to `%LOCALAPPDATA%\mudskipper\fidelityfx-2.4.0`. To use others, name
their folder with `MUD_FIDELITYFX_DIR` or `fidelityfx_dir` in `mudskipper.toml` (either
one wins), or put them into a `fidelityfx` folder next to `mudskipper.exe`. The portable
scripts set the folder in `mudskipper-settings.cmd`.

**Choose a profile** in the launcher, or with the script:

```powershell
.\scripts\play.ps1 -Exe <exe> -Log -Fsr3 quality
.\scripts\play.ps1 -Exe <exe> -Log -Fsr3 quality -FrameGen
```

| Profile | The game renders | Output |
|---|---|---|
| `quality` | 2560×1440 | 3840×2160 |
| `balanced` | 2258×1270 | 3840×2160 |
| `performance` | 1920×1080 | 3840×2160 |
| `ultra_quality` | 2880×1620 | 3840×2160 |

The game renders at the profile's share of the output a side (quality 2/3, balanced
1/1.7, performance 1/2, ultra_quality 3/4). With a smaller output (the launcher's Output
resolution, `MUD_OUTPUT=2560x1440`) it renders smaller too: at 2560×1440,
ultra_quality renders 1920×1080 and performance 1280×720, and everything after the
upscale (the game's own post-processing, frame generation) runs at 1440p rather than 4K.
The launcher's labels give the render size for the chosen output.

**Version:** `-Fsr3` uses the newest FSR 3.1 the DLL offers, even on a card with FSR 4.
`-Fsr4K <profile> -FsrVersion 4` uses FSR 4.1.2 where AMD's SDK offers it for the card,
FSR 3.1 otherwise. The log names the version it picked ("selected PC upscaler").

**What changes while playing** (`F1` → Game Settings, and Runtime for the cap), in a run
started with the PC upscaler:

| Setting | Changes |
|---|---|
| Frame generation on or off | At once |
| FSR 3.1 or 4 | At once, with a short hitch; about 350 MB more while both exist |
| Frame cap | At once, the game's own limiter and time step with it; kept for later runs |
| Profile, or the upscaler on or off | At the next start: the game sizes its textures by it when it starts |

What the menu saves applies to the next start unless the script names something else
(`-Fsr3`, `-Fsr4K`). To go back to the game's own upscaler, choose it in the launcher or
delete the `fsr_` lines in `%LOCALAPPDATA%\mudskipper\overlay.txt`. The live FSR version
and cap are new (2026-11-29) and little tested.

**Graphics memory:** about 0.65 GB more was measured with `quality` and frame generation.
It is counted in the budget by itself. On a 16 GB card, watch the overlay's memory line;
Windows' budget shrinks while other programs hold the card.

**Frame rate:** a lower profile frees up the card. Where the processor is the limit, as it
is in most busy places now, the frame rate stays the same.

**Frame generation:**

- Needs `-Fsr3` or `-Fsr4K` (it takes the PC upscaler's depth and motion vectors) and the
  frame-generation DLL; without the DLL the log names the file and the run only upscales.
- The in-between frames are ours, from the game's motion vectors (`MUD_FRAMEGEN_VECTORS`); FSR 4's
  swap chain paces them (`MUD_FRAMEGEN_VERSION=3`: FSR 3.1's). `MUD_FRAMEGEN_DEBUG=1` shows AMD's debug view.
- The game's HUD is kept out of interpolation (`MUD_FRAMEGEN_HUDLESS`, on), so text
  and the minimap don't smear.
- It adds about one frame of latency.
- For even pacing, cap the game at half the display's refresh, e.g.
  `-More @{ MUD_FRAME_INTERVAL_MS = '16.667' }` on 120 Hz (the default cap is 30).
- The overlay shows presented frames and, below them, the game's real frames.

## Streaming

Two streaming implementations are built in, chosen once at start
([docs/streaming-paths.md](docs/streaming-paths.md)):

- **Software page table (default).** On the console the title remaps 64 KiB memory
  pages while it streams. Doing that with Windows calls cost up to 2 ms per page and
  caused the freezes. This path keeps the remaps in a table of its own and maps a page
  only when it is touched. One rule keeps every GPU copy and texture in step with what
  the pages hold; it is written down in
  [docs/xbox-api-notes.md](docs/xbox-api-notes.md) ("The soft page table's invariant").
  Streaming requests are also served oldest batch first, which matches the order the
  title retires them in.
- **11:55 path (`-NoSoftPages`).** The streaming code of the 2026-11-27 11:55 build,
  which also streamed well without the table. It is kept as a fallback.

## Graphics memory

The layer keeps a GPU copy of what the title streams in, so the card can fill up. The
policy ([docs/xbox-api-notes.md](docs/xbox-api-notes.md), residency section):

1. **Evict above 85%** of the budget Windows reports, **load up to 93%**, and react when
   that budget changes. The gap is what lets textures load while others are let go
   (`MUD_VRAM_GAP`; `0`: both at 90%).
2. **Fewer detail levels** for new textures above 89%. Full detail returns once there
   is room again.
3. **Small textures are still made** when the card is full, in the gaps of existing
   texture blocks.
4. **Idle textures are evicted** before anything is refused, and half-empty texture
   blocks are repacked so whole blocks can be released.
5. **A slot never shows another texture's data, nor black.** It shows a neutral gray
   until its own texture is ready (`MUD_WAIT_STANDIN`; textures of numbers rather
   than colors, such as depths and heights, read zero).

Other programs using the GPU (browsers, chat apps) take from the same budget. Closing
them gives the game more room.

The title's buffers get copies in the card's own memory by the size of the budget: on a
budget of 20 GiB or more (24 GB cards and up) every buffer from 64 KiB, up to 8 GiB of
copies (steadier on an RX 7900 XTX); on 16 GB cards from 4 MiB (1 MiB with the fast
renderer, 256 KiB with Extra GPU optimizations), up to 2 GiB. `MUD_CARD_BUFFERS_MIN_KB` and
`MUD_CARD_BUFFERS_MB` change it.

## Ray tracing

`-RayTracing` turns on the title's own ray-traced lighting, reflections and global
illumination. The console's acceleration structures are rebuilt and traversed in the
layer ([docs/fork-ray-tracing.md](docs/fork-ray-tracing.md),
[docs/ray-tracing-cost.md](docs/ray-tracing-cost.md)). It currently halves the frame
rate.

Without it, a stand-in can fill in the indirect light and reflections the title would
trace (`MUD_AMBIENT`, on by default at `1.0`, `0` turns it off; `MUD_REFLECT_STANDIN`):

- it leaves light alone where the game already got it right, such as outdoor sky light;
- it fills in where the game's result is missing, such as dark interiors;
- a few bright lights cannot pump the whole scene.

On the NVIDIA engine (larp) the launcher's Ray tracing level is Off, Low, Medium or High.
With Off (`LARP_RT=off`) larp puts in a light estimate for the traced indirect light
(added 2026-12-06, `nvidia/larp/crates/larp-gpu/src/light.rs`): Darner's estimate, from
the screen-probe light, the surfaces' radiance, the air and the see-through volume, so
rooms and shade stay lit without rays. `LARP_LIGHT_AMBIENT` sets its share (unset: `0.8`;
`0`: off), `LARP_LIGHT_AMBIENT_AIR` the air's (unset: `1`). With ray tracing on it does
not run.

## Logs, profiles, captures and troubleshooting

| What | Where |
|---|---|
| Run logs (`-Log`) | `%LOCALAPPDATA%\mudskipper\logs\play-*.log` |
| The runtime's crash records | `%LOCALAPPDATA%\mudskipper\data\<title id>\crashes.log` |
| The runtime's minidumps (every thread; on a crash, and after 20 s without a frame: `MUD_HANG_DUMP`, `MUD_DUMP=0\|full`) | `%LOCALAPPDATA%\mudskipper\data\<title id>\dumps\` |
| Menu settings | `%LOCALAPPDATA%\mudskipper\overlay.txt` |
| Shader and pipeline caches | `cache_dir` in `mudskipper.toml` (default `%LOCALAPPDATA%\mudskipper\cache`) |

**Something is wrong:**

1. Try `-Safe`.
2. Try `-NoSoftPages`.
3. Delete `overlay.txt` to drop saved menu choices.
4. Keep the log; it names the setting behind most lines.

**Clearing the shader cache is not needed.** Translations are stored per translator
version and settings, so an old build never picks up a new build's shaders or the
other way round.

**Frame captures** for the replayer ([docs/replay.md](docs/replay.md)):

1. Delete any old `D:\mudskipper-captures\go`. Clear out old `capture-<n>` folders now, not
   while the game runs: each run makes its folder at launch and records shaders into it.
2. Launch with `-More @{ MUD_RECORD = 'D:\mudskipper-captures'; MUD_RECORD_FRAMES = '1' }`.
3. When the moment is on screen, run `New-Item D:\mudskipper-captures\go` (or press the button
   in the menu's Tools tab; either way delete `go` before the next launch). The game pauses
   a few seconds while it writes about 7 GB. In a cutscene it can take about 3 s longer to
   start (it waits up to 100 frames for one whose lists were all recorded).

`mudskipper replay <folder> --pixel x,y` then traces any pixel back through every draw.
This found the car-lamp flicker and the black walls.

**Frame recordings** (diag builds), for what shows for a frame only: `F11` starts one and
`F11` again ends it. It is written to `%LOCALAPPDATA%\mudskipper\captures` with each frame's
picture, what ran in it and what happened meanwhile. `MUD_REC_GB` sets how much memory
it may hold (4).

**Profiles:** `-More @{ MUD_PROFILE = '<from s>,<to s>,<ms>,<file>' }` samples the
busiest threads' stacks. Keep `target\diag\mudskipper.pdb` from the same build to read it.

## How it works

The layer loads the title's executable, answers its system calls (Xbox OS, Xbox Live
offline, DirectStorage, audio) and translates its graphics:

- **Console D3D12.X becomes PC Direct3D 12** (`crates/mudskipper-gpu`). The title's command
  lists are written down on its own threads and translated by twelve threads of ours.
  A submit thread joins the title's submissions, copies what the CPU changed in shared
  memory to the card, and brings back what shaders wrote.
- **RDNA 2 shaders become DXIL** (`crates/mudskipper-shader`), ahead of time and into a
  versioned cache.
- **Load-time patches** (`crates/mudskipper-loader`), each byte-checked against the
  title's code and switchable: larger constant and streaming rings, the descriptor
  writes reported to us, the frame-rate setting, the settings menu.
- **Runtime services** (`crates/mudskipper-hle`): memory and page mapping, DirectStorage,
  audio DSP, input, saves.
- **The Xbox GDK** headers installed locally were used as the reference for the
  console's API. Every constant, structure and function slot was compared against it,
  and the results are recorded in [docs/xbox-api-notes.md](docs/xbox-api-notes.md).
  Nothing from the GDK is in this repository.

## Documentation

| File | About |
|---|---|
| [docs/architecture.md](docs/architecture.md) | How the crates fit together |
| [docs/streaming-paths.md](docs/streaming-paths.md) | The two streaming paths |
| [docs/xbox-api-notes.md](docs/xbox-api-notes.md) | The GDK audits; the soft page table's invariant; residency |
| [docs/replay.md](docs/replay.md) | Recording and replaying a frame |
| [docs/card-time.md](docs/card-time.md) | Where the GPU's time goes |
| [docs/fork-ray-tracing.md](docs/fork-ray-tracing.md), [docs/ray-tracing-cost.md](docs/ray-tracing-cost.md) | Ray tracing and the lighting stand-in |
| [docs/title-patch-candidates.md](docs/title-patch-candidates.md) | Title-side patches: done, measured, candidates |
| [docs/title-menus.md](docs/title-menus.md) | The title's menus and settings |
| [docs/shader-status.md](docs/shader-status.md) | Shader translation census |
| [docs/findings.md](docs/findings.md) | What was learned on the RX 7900 XTX fork this one came from |
| [docs/nvidia-port-runlog.md](docs/nvidia-port-runlog.md) | NVIDIA cards: what a run on one chooses for itself, what was measured on an RTX 5070 Ti, what is still missing |
| [docs/README-fxceless.md](docs/README-fxceless.md) | Upstream commands and debugging switches |
| [docs/asset-policy.md](docs/asset-policy.md) | What may and may not be in the repository |

## Credits

This is a tree of other people's work with more on top. The history is kept, and
commits taken from elsewhere name the commit and its author.

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its contributors:
  the loader, the runtime services, the Direct3D 12 back end and the shader recompiler.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)**: the fork this
  line started from, and the people whose pull requests it carries.
- **VIctory on an RX 7900 XTX**: the porting approach, renderer patches and much of the
  submit pipeline this fork builds on.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)**: ray tracing fixes, cube
  gradients, sparse textures, the title profile and the PC FidelityFX bridge.
- **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**: the
  ambient light idea, pipeline workers, and work by romainhedouin.
- **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)**.
- **[myokex/victory-amd](https://github.com/myokex/victory-amd)**: the guard over every
  view of a page (with Spexivus, joroyt and tightfall), and Joshua Odom's reads into
  title memory.
- **Geckomacabre** and **cxy0072019-sketch**: the texture read-back.
- **[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only) was read for how the same title
  behaves under another layer; no code of it is here.
- This fork's changes were made with [Claude Code](https://claude.com/claude-code).

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE); the one file that is not covered
is named in [docs/asset-policy.md](docs/asset-policy.md).
