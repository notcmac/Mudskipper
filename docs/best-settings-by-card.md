# Best settings for your graphics card

For Mudskipper 3.0. The launcher knows this list: the first setup picks your card's preset (Potato,
Performance, Balanced, Quality or Best picture) and fits it to your card, and
**Ready Check > Recommended settings** has every setting for it. There nothing changes until you
press Apply. All the presets are at the top of **Settings**.

> **These are starting points, not measurements.** They come from the size of your card's memory, its
> generation, about 170 player reports read on 2026-12-09, and play on an RTX 5070 Ti. Nobody has
> measured every card here. The only Radeon measured is an RX 7900 XTX, with 2.2.4. The same list, with
> what to do when memory is full, is in [BEST-SETTINGS.txt](BEST-SETTINGS.txt).

One engine plays on every card since 2.2, the CMAC Engine: DLSS on NVIDIA RTX cards, FSR on Radeon
cards (FSR 4 on RX 9000, FSR 3.1 on RX 6000 and 7000).

| Your card's memory | Graphics preset | Console | Output | Upscaler | Ray tracing | Ray Reconstruction |
|---|---|---|---|---|---|---|
| **6 GB** (below what the game needs) | Performance (4 GB or less: Potato) | Series S | 1080p | Performance | Off | Off |
| **8 GB** | Performance | Series S | 1080p | Performance | Off | Off |
| **10 to 12 GB** | Balanced (xx50, xx60: Performance) | Series X (xx50, xx60: Series S) | 1440p (xx50, xx60: 1080p) | Balanced (xx50, xx60: Performance) | Low | On with a 4070 or 5070 |
| **16 GB** | Balanced (xx60: Performance) | Series X (xx60: Series S) | 1440p | Balanced (xx60: Performance) | High on RTX, Medium on Radeon (xx60: Low) | On with an RTX 40 or 50 that is no xx60 |
| **24 GB and more** | Quality (RTX 3090: Balanced) | Series X | 1440p | Quality (RTX 3090: Balanced) | High on RTX, Medium on Radeon | On with a 4090 or 5090 |

- An RX x600 counts as an xx60 card. An RX 7900 XT (20 GB) goes with the 16 GB cards.
- On a 1080p screen, a card of 10 GB or more takes 1080p; the rest stays as in the table.
- An RTX card has no Medium ray tracing: Medium and High are the same there, and the launcher says High.
- **Detail distance** is Console on every card. **Texture detail** is 1 level down (−1) on 6 and 8 GB
  cards and on every xx50 and xx60, and Default on the others. +1 and +2 load finer textures further
  away and use more video memory. The list never picks them for you: try them with 16 GB or more.
- **Frame generation** is off in this list: it puts more frames on screen without making the game run
  faster. Turn it on after the rest feels right. DLSS on RTX 40 and 50, Mudskipper's own (GDFG) on
  RTX 20 and 30. On Radeon: Mudskipper's own too (**Default** under Frame generator), or Mud-Vision
  if you choose it there. Mud-Vision is experimental.
- 8 GB cards play as an Xbox Series S because as a Series X they gave 2 to 12 fps in 10 player reports.
- Ray tracing stays at Low rather than Off from 10 GB up: with it off, shop windows lose their
  reflections and lit signs their glow.

## What each preset sets

| Preset | Console | Upscaler | Ray tracing | Besides |
|---|---|---|---|---|
| **Potato** | Series S | Ultra Performance | Off | Everything off or at its lowest but the light, which is on Medium, and the screen effects, which stay yours, frame generation 4x. On Radeon the textures stay at the Series S's own and the picture is sharpened |
| **Performance** | Series S | Performance | Low | Textures 1 level down, sun shadows Medium |
| **Balanced** | Series X | Balanced | Medium (RTX: High) | Ray Reconstruction on fast RTX 40 and 50 cards |
| **Quality** | PS5 Pro | Quality | Medium (RTX: High) | Ray Reconstruction as above, finer reflections with it; sun shadows Ultra on 16 GB or more |
| **Best picture** | PS5 Pro (More Better) | Quality | High | Ray Reconstruction on every RTX card, and the game's own levels above Quality's |

Best picture is Quality with finer light, fog, water, hair and mirrors, on every card. From 10.5 GB up
it also shows more detail in the distance (Detail distance High), and from 16 GB up it has the
sharpest textures and the sun shadows at Ultra. Frame generation is off in it, as in Quality.

On a card under 10.5 GB ray tracing is Off in every preset but Best picture. No preset changes your
frame cap, VSync, resolution or window, or your screen effects (motion blur, depth of field, vignette,
film grain, lens flares, heat haze): turn those on or off as you like, in Settings or in F1.

The table itself, with the reasons beside the numbers, is in `apps/mudskipper/src/launcher/recommend.rs`.
