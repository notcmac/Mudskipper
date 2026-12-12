# Mudskipper's documentation

Start with the page that fits what you want to do. The project's front page is the [README](../README.md); the projects this one builds on are in [CREDITS.md](../CREDITS.md).

## Playing

| Page | What it covers |
|---|---|
| [Best settings for your graphics card](best-settings-by-card.md) | What to choose on every RTX 20 to 50 and Radeon RX 6000 to 9000 card, for the best picture or the most frames. The same list ships with each release as `BEST-SETTINGS.txt`. |
| [Crash guide](crash-guide.md) | What each exit code and crash record means, and what to do |
| [Shaders and pipelines, in plain words](pipelines.md) | Why the launcher compiles before play, and what "translate" and "warm" do |
| [PlayStation controllers](playstation-controllers.md) | Buttons, light bar and adaptive triggers |
| [Full reference](reference.md) | Every launcher setting, script option and switch |
| [Release notes](release-notes/) | What changed in each version |

Larp+ (the engine NVIDIA cards play; AMD cards play Mudskipper's own) has its own pages in [`nvidia/larp/docs`](../nvidia/larp/docs): [setup](../nvidia/larp/docs/setup-and-quickstart.md), [controls](../nvidia/larp/docs/controls-and-input.md), [troubleshooting](../nvidia/larp/docs/troubleshooting-and-crashes.md), [recommended settings](../nvidia/larp/docs/recommended-settings.md), [every switch](../nvidia/larp/docs/environment-variables.md) and a [FAQ](../nvidia/larp/docs/faq.md).

## How it works

| Page | What it covers |
|---|---|
| [Architecture](architecture.md) | The parts of Mudskipper and how they fit |
| [The AMD engine](amd-engine/design.md) | Its design, with the interface and build specs beside it in [`amd-engine/`](amd-engine/) |
| [Shader translation status](shader-status.md) | What the translator handles |
| [Streaming paths](streaming-paths.md) | How the game's streamed memory reaches the card |
| [Ray tracing in this project](fork-ray-tracing.md) and [what it costs](ray-tracing-cost.md) | What the title does and what has been built |
| [Frame generation](framegen-plan.md) | Frame generation from the game's own motion vectors |
| [Recording a frame and running it again](replay.md) | The replay tool |
| [Xbox API notes](xbox-api-notes.md) | An audit of the runtime services against the GDK |

## Working on it

| Page | What it covers |
|---|---|
| [Contributing](../CONTRIBUTING.md) | Building, the checks, commit style |
| [Asset policy](asset-policy.md) | Rule number one: nothing from the game is ever stored here |
| [Switch parity matrix](parity-matrix.md) | Every `MUD_*` and `LARP_*` switch and its twin in the other engine; written by `cargo xtask switches --parity` from [`parity-classes.txt`](parity-classes.txt) |
| [Larp+ port notes](../nvidia/larp-port-notes.md) | Every change brought into Larp+ from upstream larp and from other forks: source, author, switch, and what was left out and why |
| [Safety-net census](integrity/safety-nets.md) | The fallbacks in the code and why each is there |

## Records

These pages are the project's working history: plans, measurements and reviews from the time they are dated. They are kept because they explain why things are the way they are. Where one disagrees with the code, the code is right.

- **Measurements:** [where the card's time goes](card-time.md), [what was learned on the RX 7900 XTX](findings.md), [NVIDIA run log](nvidia-port-runlog.md), [a friend's larp run](larp-friend-log-learnings.md)
- **Plans:** [GPU plan](gpu-plan.md), [performance plan](perf-plan.md), [rendering cost plan](render-cost-plan.md), [NVIDIA lighting port plan](nvidia-lighting-port-plan.md), [low detail always there](detail-in-place.md), [plan status ledger](plan-status.md), [round 2, stage A report](round2-stage-a-report.md)
- **Ports and reviews:** [AMD build to NVIDIA tree inventory](amd-to-nvidia-port-inventory.md), [AMD benefit register](amd-benefit-register.md), [merge guide of 2026-12-06](merge-guide-2026-12-06.md), [other ports compared](foxhound-comparison.md), [intake notes](intake/), [sources for the best-settings list](best-settings-sources.md)
- **The title:** [its menus and developer flags](title-menus.md), [patch candidates](title-patch-candidates.md)
- **Where this line started:** [the original fork's README](README-fxceless.md)
