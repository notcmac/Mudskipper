# Mudskipper's documentation

Start with the page that fits what you want to do. The project's front page is the [README](../README.md); the projects this one builds on are in [CREDITS.md](../CREDITS.md).

## Playing

| Page | What it covers |
|---|---|
| [The launcher, page by page](launcher.md) | Every page of the launcher, the themes, texture detail, the F1 menu, extra settings and the engine |
| [Keys in the game](keys.md) | The keys, the controller's combinations, and how to change them |
| [If something goes wrong](help.md) | The usual problems and how to report a new one, what it doesn't run on, and how to uninstall it |
| [How we measure](how-we-measure.md) | What stands beside every frame rate we publish, and the older numbers |
| [Best settings for your graphics card](best-settings-by-card.md) | What to choose on every RTX 20 to 50 and Radeon RX 6000 to 9000 card, for the best picture or the most frames. The same list as plain text is [BEST-SETTINGS.txt](BEST-SETTINGS.txt). |
| [Release notes](release-notes/) | What changed in each version. Older notes name pages that are gone. |

The CMAC Engine (the one core engine every card plays on since Mudskipper's own AMD engine was retired on 2026-12-22) has its own pages in [`nvidia/cmac/docs`](../nvidia/cmac/docs): [setup](../nvidia/cmac/docs/setup-and-quickstart.md), [controls](../nvidia/cmac/docs/controls-and-input.md), [crash addresses](../nvidia/cmac/docs/troubleshooting-and-crashes.md) (for developers), [how its own advice works](../nvidia/cmac/docs/recommended-settings.md), [every switch](../nvidia/cmac/docs/environment-variables.md) and a [FAQ](../nvidia/cmac/docs/faq.md).

## How it works

| Page | What it covers |
|---|---|
| [Architecture](architecture.md) | The parts of Mudskipper and how they fit |
| [Frame generation](../nvidia/cmac/docs/frame-generation.md) | How Mudskipper's own frame generation makes its frames from the game's motion vectors |
| [The native path](../nvidia/cmac/docs/native-path.md) | How the engine takes over single steps of the game's drawing |

## Working on it

| Page | What it covers |
|---|---|
| [Build it yourself](building.md) | From a clone to `mudskipper.exe`, and what is in each folder |
| [Contributing](../.github/CONTRIBUTING.md) | Building, the checks, commit style |
| [Working on the CMAC Engine](../nvidia/cmac/CONTRIBUTING.md) | The engine's parts, its rules for shaders and caches, tests, measuring |
| [Asset policy](asset-policy.md) | Rule number one: what may be stored here and what may not |
| [Where the code came from](where-the-code-came-from.md) | The changes brought into the CMAC Engine from other projects: project, author, commit, licence, and what was taken |
