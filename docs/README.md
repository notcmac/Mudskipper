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
| [Frame generation](framegen-plan.md) | Frame generation from the game's own motion vectors |

## Working on it

| Page | What it covers |
|---|---|
| [Contributing](../CONTRIBUTING.md) | Building, the checks, commit style |
| [Asset policy](asset-policy.md) | Rule number one: nothing from the game is ever stored here |
| [CMAC port notes](../nvidia/cmac-port-notes.md) | Every change brought into CMAC from LarpCity and from other forks: source, author, switch, and what was left out and why |

## Records

These pages are the project's working history: measurements and reviews from the time they are dated. They are kept because they explain why things are the way they are. Where one disagrees with the code, the code is right. (The AMD engine's plans, measurements and references went with that engine on 2026-12-22; they are in the history before that date.)

- **Measurements:** [what was learned on the RX 7900 XTX](findings.md)
- **Reviews:** [sources for the best-settings list](best-settings-sources.md)
