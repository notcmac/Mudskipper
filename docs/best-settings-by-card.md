# Best settings for your graphics card

For Mudskipper 2.2. The launcher knows this list: the first setup picks your card's preset (Potato,
Low, Medium, High or Ultra) and fits it to your card, and
**Ready Check > Recommended settings** has every setting for it. There nothing changes until you
press Apply. All the presets are in the bar at the top of **Settings**.

> **These are starting points, not measurements.** They come from the size of your card's memory, its
> generation, about 170 player reports read on 2026-12-09, and play on an RTX 5070 Ti. Nobody has
> measured every card here, and 2.2 has not been measured on a Radeon card. The same list, with what
> to do when memory is full, ships with each release as [BEST-SETTINGS.txt](BEST-SETTINGS.txt).

One engine plays on every card since 2.2, the CMAC Engine: DLSS on NVIDIA RTX cards, FSR on Radeon
cards (FSR 4 on RX 9000, FSR 3.1 on RX 6000 and 7000).

| Your card's memory | Graphics preset | Console | Output | Upscaler | Ray tracing | Ray Reconstruction |
|---|---|---|---|---|---|---|
| **6 GB** (below what the game needs) | Low (4 GB or less: Potato) | Series S | 1080p | Performance | Off | Off |
| **8 GB** | Low | Series S | 1080p | Balanced (xx50, xx60: Performance) | Off | Off |
| **10 to 12 GB** | Medium (xx50, xx60: Low) | Series X | 1440p (xx50, xx60: 1080p) | Balanced | Low | On with a 4070 or 5070 |
| **16 GB** | Medium (xx60: Low) | Series X | 1440p | Balanced | Medium (xx60, RX 6000: Low) | On with an RTX 40 or 50 that is no xx60 |
| **24 GB and more** | High (RTX 3090: Medium) | Series X | 1440p or your screen's | Quality (RTX 3090: Balanced) | Medium | On with a 4090 or 5090 |

- An RX x600 counts as an xx60 card. An RX 7900 XT (20 GB) goes with the 16 GB cards.
- On a 1080p screen, a card of 10 GB or more takes 1080p and Upscaler Quality.
- **Draw distance** is High on 6 and 8 GB cards and Console on the others. **Texture detail** is Full on
  every card of 8 GB or more.
- **Frame generation** is off in this list: it puts more frames on screen without making the game run
  faster. Turn it on after the rest feels right. DLSS on RTX 40 and 50, Mudskipper's own (GDFG) on
  every other card.
- 8 GB cards play as an Xbox Series S because as a Series X they gave 2 to 12 fps in 10 player reports.
- Ray tracing stays at Low rather than Off from 10 GB up: with it off, shop windows lose their
  reflections and lit signs their glow.

Where the numbers come from: [best-settings-sources.md](best-settings-sources.md), and the table itself
in `apps/mudskipper/src/launcher/recommend.rs`.
