# Mudskipper's documentation

Start with the page that fits what you want to do. The project's front page is the [README](../README.md); the projects this one builds on are in [CREDITS.md](../CREDITS.md).

## Playing

| Page | What it covers |
|---|---|
| [Best settings for your graphics card](best-settings-by-card.md) | What to choose on every RTX 20 to 50 and Radeon RX 6000 to 9000 card, for the best picture or the most frames. The same list ships with each release as `BEST-SETTINGS.txt`. |
| [Release notes](release-notes/) | What changed in each version |

The CMAC Engine (the engine every card plays since Mudskipper's own AMD engine was retired on 2026-12-22) has its own pages in [`nvidia/cmac/docs`](../nvidia/cmac/docs): [setup](../nvidia/cmac/docs/setup-and-quickstart.md), [controls](../nvidia/cmac/docs/controls-and-input.md), [troubleshooting](../nvidia/cmac/docs/troubleshooting-and-crashes.md), [recommended settings](../nvidia/cmac/docs/recommended-settings.md), [every switch](../nvidia/cmac/docs/environment-variables.md) and a [FAQ](../nvidia/cmac/docs/faq.md).

## How it works

| Page | What it covers |
|---|---|
| [Architecture](architecture.md) | The parts of Mudskipper and how they fit |
| [Frame generation](../nvidia/cmac/docs/frame-generation.md) | How Mudskipper's own frame generation makes its frames from the game's motion vectors |
| [The native path](../nvidia/cmac/docs/native-path.md) | How the engine takes over single steps of the game's drawing |

## Working on it

| Page | What it covers |
|---|---|
| [Contributing](../.github/CONTRIBUTING.md) | Building, the checks, commit style |
| [Working on the CMAC Engine](../nvidia/cmac/CONTRIBUTING.md) | The engine's parts, its rules for shaders and caches, tests, measuring |
| [Asset policy](asset-policy.md) | Rule number one: nothing from the game is ever stored here |
| [Where the code came from](where-the-code-came-from.md) | The changes brought into the CMAC Engine from other projects: project, author, commit, licence, and what was taken |
