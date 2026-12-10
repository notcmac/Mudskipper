# Mudskipper

Mudskipper runs an Xbox Series title on a Windows PC, from your own copy of the game.
It works on **NVIDIA** and **AMD** graphics cards. The launcher picks the right engine
for your card by itself; on an AMD card you can also pick Larp+, the engine NVIDIA cards
play, on the launcher's Home screen (**Engine**: Mudskipper or Larp+). Larp+ is our own
build of larp, not a copy of it: upstream larp's newest fixes plus ours, extra speed
switches, AMD support, our F1 menu and F11 mod menu. The launcher's **Info** tab says more.

| Your graphics card | Engine it plays with | Upscaling and frame generation |
|---|---|---|
| **NVIDIA RTX** (and any card that is not AMD) | **Larp+**, packed inside `mudskipper.exe` | DLSS, DLSS frame generation, Reflex |
| **AMD Radeon** | **Mudskipper**'s own engine (the default) | FSR 4 (RX 9000 cards) or FSR 3.1, FSR frame generation |
| **AMD Radeon**, Engine: **Larp+** (new, still being tested on AMD) | **Larp+**, as on NVIDIA: the same F1 and F11 menus | FSR 4 or FSR 3.1, FSR frame generation (2x), AMD Anti-Lag 2 |

**Status:** NVIDIA 1.0 is out. AMD plays too and is still being tuned; its 1.0 follows.

> This repository holds no game files, code or assets. You need your own copy of the
> game. The project is not affiliated with or endorsed by the game's developer or
> publisher.

## What you need

- Windows 10 or 11 (64-bit) and a processor with AVX2
- An NVIDIA RTX or AMD Radeon card with **8 GB** of video memory or more (12 GB or more
  recommended) and **Resizable BAR** turned on in the BIOS. Cards of 10 GB or less start
  on lower settings by themselves.
- **32 GB of RAM** (64 GB recommended; a 16 GB PC gets lighter settings by itself)
- A big enough page file: let Windows manage it, or set it to 64 GB or more
- Your own copy of the game

## Play

1. Download `mudskipper.exe` from the newest release on the
   [Releases](../../releases/latest) page. That one file is all you need.
2. Put it in the game's folder: the one with `MicrosoftGame.config` in it.
3. Double-click it. The launcher opens, finds the game and your card, and shows its
   choices.
4. Press **Play**. The first time it asks to compile the game's pipelines: choose
   **Compile now**. It takes a while once, and the game then runs without stutters.
5. In the game, press **F1** for the settings menu.

The launcher stays open while you play and after the game closes. Your saves, settings
and logs are kept in `%LOCALAPPDATA%\mudskipper`; before every Play the launcher backs up
the saves to `save-backups` there (the newest 10).

**Best settings for your card:** `BEST-SETTINGS.txt` on each release (also
[docs/best-settings-by-card.md](docs/best-settings-by-card.md)) lists, for every RTX 20 to 50
and Radeon RX 6000 to 9000 card, what to choose for the best picture or the most frames.

**Before playing,** close programs that use the graphics card or a lot of memory
(browsers with many tabs, Discord, screen recorders). Windows gives the game less
video memory while they run.

## Keys in the game

| Key | What it does |
|---|---|
| `F1` or `F10` | Settings menu |
| `F3` or `F9` | Performance panel (frame rate, card and memory use) |
| `F5` | Your PC's specs |
| `F7` | First person |
| `F2` | Start or stop recording (the frame numbers, to a file) |
| `F4` | Mark this moment in the log (handy for bug reports) |
| `F6` | Free or lock the mouse (Larp+) |
| `F8` | Car camera centring (Larp+) |
| `F11` | Mod menu (Larp+): Player, Vehicle, World and Teleport |

**Mod menu on a controller:** hold `RB` and press left on the d-pad. The key and the buttons
can be changed in F1 > Controls > Mod menu. The launcher's **Info** tab lists these keys too.

A PlayStation controller works too, with its buttons, light bar and adaptive triggers.

## If something goes wrong

| Problem | What to do |
|---|---|
| Windows Defender blocks or deletes `mudskipper.exe` | A false alarm: the file is not signed and carries other programs inside it. Restore it and add the game's folder to Defender's exclusions, or build it yourself (below). |
| Stutters | Let the launcher compile the pipelines (Play, then **Compile now**). After a new graphics driver this runs again. |
| The game won't start or crashes | In the launcher, open **Performance** and press **Safe settings**, then try again. |
| "Device Removed" on NVIDIA | Raise the driver's shader memory: see [On an NVIDIA RTX card](docs/reference.md#on-an-nvidia-rtx-card). |
| Low frame rate | Lower the game's graphics or ray tracing, or pick a faster upscaler setting in the launcher's **Graphics** tab. |

To report a bug, press `F4` when it happens, then send the newest log from
`%LOCALAPPDATA%\mudskipper\logs` (the launcher's **Game & Tools** tab opens the folder).
What each crash code means: [docs/crash-guide.md](docs/crash-guide.md).

## Build it yourself

You need [Rust](https://rustup.rs/) (the version is pinned in `rust-toolchain.toml`) and
Visual Studio Build Tools with "Desktop development with C++".

```powershell
git clone <this repository's URL> mudskipper
cd mudskipper

# 1. The NVIDIA engine (larp). Build it first: mudskipper.exe packs it inside.
cd nvidia\larp
cargo build --locked --release -p larp
cd ..\..

# 2. Mudskipper and the launcher.
cargo build --locked --release -p mudskipper
```

The program is `target\release\mudskipper.exe`. To pack NVIDIA's DLSS files into it,
put them in a `dlss` folder at the top of the repository before step 2 (they are not in
the repository). Without them, NVIDIA cards use FSR instead.

Before sending changes: `cargo test --workspace --locked` and `cargo xtask policy`.
[CLAUDE.md](CLAUDE.md) has the full list of checks and the git rules.

## Find your way around

| Folder | What is in it |
|---|---|
| `apps/mudskipper` | The launcher and the program that runs the game |
| `crates/` | Mudskipper's engine: graphics, shader translation, loader, runtime services, menu |
| `nvidia/larp` | larp, the NVIDIA engine, built from its GPL source ([notes](nvidia/larp-port-notes.md)) |
| `docs/` | Everything in detail. Start with [docs/reference.md](docs/reference.md): every launcher setting, script option and switch |
| `scripts/` | `play.ps1` and the portable scripts |
| `xtask/` | The repository's own checks |

## Credits

Mudskipper is made by **Mud** and **Cmac**. It is built on other people's work; commits taken
from elsewhere name their source and author.

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors: the
  loader, runtime services, Direct3D 12 back end and shader recompiler.
- **[larp](https://github.com/gamingwithhomie/larp)**: the NVIDIA engine.
- **[Darner](https://github.com/tyr0nsur/Darner)**: NVIDIA speed and lighting work.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)**, where this line
  started, and the people whose pull requests it carries.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)**,
  **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**,
  **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)**,
  **[myokex/victory-amd](https://github.com/myokex/victory-amd)** and the people they
  credit. The full list is in [docs/reference.md](docs/reference.md#credits).
- This fork's changes were made with [Claude Code](https://claude.com/claude-code).

## License

GPL-3.0-or-later, as VIctory and larp. See [LICENSE](LICENSE); the one file it does not
cover is named in [docs/asset-policy.md](docs/asset-policy.md).
