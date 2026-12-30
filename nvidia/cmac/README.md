# The CMAC Engine

This folder is the engine inside Mudskipper: the part that runs an Xbox Series title natively on Windows from files the user supplies. The launcher packs it and starts it, so there is nothing to download or set up here. To play, start with the [README of Mudskipper](../../README.md).

You need your own copy of the game. The project is not affiliated with or endorsed by the game's developer or publisher.

**What is in this folder besides our own code:** replacement shaders in [`shaders/replace`](shaders/replace). Many of them were made from the game's own shader programs, translated and decompiled; their headers say so, one by one. The game itself (its executable, archives, textures, models and sound) is not here.

## Pages

| Page | What it covers |
|---|---|
| [Controls](docs/controls-and-input.md) | Mouse, keyboard and controllers, and changing the keys |
| [Troubleshooting](docs/troubleshooting-and-crashes.md) | Exit codes and known crash addresses |
| [Every switch](docs/environment-variables.md) | The commands of `cmac.exe` and the `CMAC_*` switches |
| [Recommended settings](docs/recommended-settings.md) | How the engine's own `recommend` command chooses |
| [Frame generation](docs/frame-generation.md), [weather](docs/weather.md), [the native path](docs/native-path.md) | How single parts work |
| [Working on the engine](CONTRIBUTING.md) | The parts, the rules for shaders and caches, tests |

## Building

The steps, and what the build needs, are in [Build it yourself](../../docs/building.md).

### Running a source build in place

`target\release\cmac.exe` finds the shaders the build made in `target\shader-replace` by itself. With a target folder of your own, name that folder in `CMAC_SHADER_REPLACE`. A release build puts `D3D12\D3D12Core.dll` and `SDL3.dll` beside `cmac.exe`. For DLSS and FSR, name their folders in `CMAC_DLSS_PATH` and `CMAC_FSR_PATH`. Starting it from the launcher does all of this for you.

## Credits, origin and licence

This engine is a modified version of VIctory, by way of cmac, LarpCity's engine.

- **VIctory** by Marvisak and contributors (`GPL-3.0-or-later`).
- **[Darner](https://github.com/tyr0nsur/Darner)** and contributors (`GPL-3.0-or-later`) for DualSense HID, button prompts, `nv-profile`, HDR10, exposure, AMD `amdxc64` fixes, and Z-ROX controller hold.
- **[XCL](https://github.com/ivall/xcl)** by ivall and contributors (`GPL-2.0-only`) as behavioral reference.
- The original stock `cmac` is commit `1c2a608`, kept as the [`stock-original`](https://github.com/gamingwithhomie/larp/tree/stock-original) branch and the tag `v1c2a608-stock-original` of [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp), the Community Enhanced Fork this folder was taken from.
- Features ported from **Darner** (`GPL-3.0-or-later`) and community patches came with that fork. Its own list names these pull requests and issues of that repository: #1 (reverb), #3 (pipeline wait budget), #13, #48 and #53 (nine languages), #134, #136, #144 and #146 (input), #183 (replacement shaders for the wide heap) and #186 (frame pacing).

What came from which project since then is in [CREDITS.md](../../CREDITS.md) and [where the code came from](../../docs/where-the-code-came-from.md).

Licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE).
