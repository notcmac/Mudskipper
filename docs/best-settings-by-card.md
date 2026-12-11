# Best settings for your graphics card

What to choose in the Mudskipper launcher (`mudskipper.exe`) and in the game's **F1** menu, for
two goals:

- **Max quality (smooth):** the best picture that still plays evenly.
- **Max FPS:** the most frames on screen.

> **These are starting points, not measurements.** They come from the rules behind upstream
> larp's *Recommend settings for my PC* (larp v1.3.1; built from about 170 player reports in
> LarpCity's settings-by-spec forum, read on 2026-12-09), from the size of your card's memory,
> and from the launcher's own memory check. Nobody has measured every card in this list. Start
> here, then check with the in-game figures ([Check it in the game](#check-it-in-the-game)).

## Three things to know first

1. **The processor sets the frame rate.** Upstream's reports put the game at about **20 to 30
   frames a second on nearly every card**, from an RTX 2070 to an RTX 4090. The upscaler mode and
   the output size change the picture and the card's memory far more than the frame rate. What
   raises the number on screen is **frame generation**, where your card has it.
2. **Which engine plays.** On an NVIDIA card the launcher plays the game with the **Larp+**
   engine, our own build of larp. On an AMD Radeon card it plays with **Mudskipper's own** engine
   unless Home's **Engine** row is set to Larp+: see [AMD with the Larp+ engine](#amd-with-the-larp-engine-new).
3. **Keep the game's own quality levels.** **Game graphics** at **Console (Series X)**. Where larp
   plays (NVIDIA) the launcher starts there since 2026-12-10, and moves a Medium it saved before
   to it once. On an AMD card Mudskipper's engine starts at **Medium**, which lowers shadows,
   mirrors, water and more (textures stay). *Console (Series X)* sets nothing: the game uses its
   own levels for the console profile you run. This sheet only changes the options it names, each
   for a stated reason.

## Find your card

| Card | Memory | Your section |
|---|---|---|
| RTX 2060 (6 GB), RTX 3050 (6 GB) | 6 GB | [NVIDIA 6 GB](#nvidia-6-gb) |
| RTX 2060 Super, 2070, 2070 Super, 2080, 2080 Super | 8 GB | [NVIDIA 8 GB, RTX 20/30](#nvidia-8-gb-rtx-20-and-30) |
| RTX 3050 (8 GB), 3060 (8 GB), 3060 Ti, 3070, 3070 Ti | 8 GB | [NVIDIA 8 GB, RTX 20/30](#nvidia-8-gb-rtx-20-and-30) |
| RTX 4060, 4060 Ti (8 GB) | 8 GB | [NVIDIA 8 GB, RTX 40/50](#nvidia-8-gb-rtx-40-and-50) |
| RTX 5050, 5060, 5060 Ti (8 GB) | 8 GB | [NVIDIA 8 GB, RTX 40/50](#nvidia-8-gb-rtx-40-and-50) |
| RTX 2060 (12 GB), 2080 Ti (11 GB) | 11-12 GB | [NVIDIA 10-12 GB, RTX 20/30](#nvidia-10-12-gb-rtx-20-and-30) |
| RTX 3060 (12 GB), 3080 (10 GB), 3080 (12 GB), 3080 Ti (12 GB) | 10-12 GB | [NVIDIA 10-12 GB, RTX 20/30](#nvidia-10-12-gb-rtx-20-and-30) |
| RTX 4070, 4070 Super, 4070 Ti, 5070 | 12 GB | [NVIDIA 12 GB, RTX 40/50](#nvidia-12-gb-rtx-40-and-50) |
| RTX 3090, 3090 Ti | 24 GB | [NVIDIA 16 GB and more, RTX 30](#nvidia-16-gb-and-more-rtx-30) |
| RTX 4060 Ti (16 GB), 4070 Ti Super, 4080, 4080 Super, 4090 | 16-24 GB | [NVIDIA 16 GB and more, RTX 40/50](#nvidia-16-gb-and-more-rtx-40-and-50) |
| RTX 5060 Ti (16 GB), 5070 Ti, 5080, 5090 | 16-32 GB | [NVIDIA 16 GB and more, RTX 40/50](#nvidia-16-gb-and-more-rtx-40-and-50) |
| RX 6600, 6600 XT, 6650 XT, RX 7600 (8 GB), RX 9060 XT (8 GB) | 8 GB | [AMD 8 GB](#amd-8-gb) |
| RX 6700 XT, 6750 XT, 7700 XT | 12 GB | [AMD 12 GB](#amd-12-gb) |
| RX 6800, 6800 XT, 6900 XT, 6950 XT | 16 GB | [AMD 16 GB](#amd-16-gb) |
| RX 7600 XT (16 GB), 7800 XT, 7900 GRE | 16 GB | [AMD 16 GB](#amd-16-gb) |
| RX 9060 XT (16 GB), 9070, 9070 XT | 16 GB | [AMD 16 GB](#amd-16-gb) |
| RX 7900 XT (20 GB), 7900 XTX (24 GB) | 20-24 GB | [AMD 20 GB and more](#amd-20-gb-and-more) |

A laptop card, or one not listed: use the row with the same maker, series and memory size.

---

## NVIDIA cards (Larp+ engine)

### Every NVIDIA card, both goals

| Where | Option | Choose | Why |
|---|---|---|---|
| Launcher, GAME & TOOLS | **ADD DLSS FILES** | Add them if **Upscaled by** does not say DLSS | Without NVIDIA's DLSS files, FSR does the upscaling and frame generation |
| Launcher, GRAPHICS | **Upscaled by** | DLSS | |
| Launcher, GRAPHICS | **Game graphics** <sub>launcher.txt `graphics`; settings.ini `graphics_preset`</sub> | **Console (Series X)** (in F1 > Graphics: **Graphics preset** Console) | The game's own levels (see above) |
| Launcher, GRAPHICS | **NVIDIA Reflex** <sub>launcher.txt `nv_reflex`; settings.ini `reflex`</sub> | **On** (the default) | DLSS frame generation works best with it on |
| Launcher, GRAPHICS | **Frame cap** <sub>launcher.txt `nv_cap`; settings.ini `frame_rate`</sub> | **Uncapped** (the default) | With frame generation the cap counts the frames shown: a cap of 60 with 2x holds the game at 30 |
| Launcher, GRAPHICS | **Sharpening** <sub>settings.ini `upscaler_sharpening`</sub> | **Off** at Quality; **0.2 to 0.5** at Balanced or Performance | The launcher's own guidance |
| F1, Memory & Tools | **Streaming budget** <sub>menu_style.ini `stream_budget`</sub> | **Default** | larp sizes it for your card (on cards under 10 GB, a third of the card's memory). Higher fills the card and the frame rate collapses; lower starves the textures and can crash (`+0x2279daa`) |
| F1, Memory & Tools | **VRAM limit** <sub>menu_style.ini `card_budget`</sub> | **Default** | A limit above your card's memory limits nothing |
| F1, Graphics | **Texture detail** <sub>settings.ini `texture_detail`</sub> | **Full** | Mudskipper never lowers textures by the card's size |
| F1, Memory & Tools | **NVIDIA shader heap** <sub>NVIDIA driver profile of larp.exe</sub> | See your section (1024 or 2048 MiB) | At the driver's 512 MiB the game can stop with a lost device (`0x887A0005`) |

**The shader heap.** The launcher raises it for you: when you press Play, Windows asks once for
Administrator rights; say Yes (if you say No, it asks again after the launcher restarts). It picks 1024 MiB on a card under 10 GB and 2048 MiB otherwise. You
can also set it in F1 > Memory & Tools > NVIDIA shader heap (it asks for Administrator rights and
takes effect at the next start).

**Xbox Series S on NVIDIA.** When you set **Console** to **Xbox Series S**, the launcher greys out
Upscaler, Frame generation and Sharpening, and Home shows "Game's own" and frame generation Off.
Your DLSS and frame generation choices are still handed to the game (on purpose: larp's 8 GB setup
runs DLSS with the Series S profile). So **choose Upscaler and Frame generation first, then switch
Console to Xbox Series S.** In the game, F1 > Upscaling shows what is really in use, and you can
change it there.

**Xbox Series X in the launcher does not force Series X.** The launcher passes the console only for
Series S. With Series X chosen, the game takes the console from **F1 > Display > Console**
<sub>menu_style.ini `console`</sub>. If you applied F1's own recommendation once, that row may still
say Xbox Series S. Check it; a change there takes effect at the next start.

**Changes in F1 stay.** The launcher writes an option to the game only when you change that option
in the launcher. Something you set in F1 stays until you change the same option in the launcher.

**Frame generation on RTX 20 and RTX 30.** These cards have no DLSS frame generation. Since
2026-12-10 the launcher gives them FSR's frame generator by itself (before, with NVIDIA's
`nvngx_dlssg.dll` among the DLSS files, it asked for DLSS's and nothing generated). If you set the
generator in the game, choose **F1 > Upscaling > Frame generator** <sub>settings.ini
`frame_generator = fsr`</sub> **FSR**. FSR makes one in-between frame (2x). Upstream larp does not
propose frame generation on RTX 20/30 (reports at a base under 25 frames a second were poor), so
it is only in the Max FPS column below; try it and judge.

**3x and 4x** work on **RTX 50** cards only (DLSS). The launcher shows them on every card; anywhere
else you get at most 2x. Mudskipper does not use MFG Unlocker or other third-party tools for more.

### NVIDIA 6 GB

RTX 2060 (6 GB), RTX 3050 (6 GB). *Below the 8 GB that Mudskipper needs: expect trouble.* Both
goals are the same here: the launcher's memory check finds even 1080p tight on a 6 GB card.

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Console** <sub>launcher.txt `series_s`</sub> | Xbox Series S | Xbox Series S |
| **Output resolution** <sub>launcher.txt `output`; settings.ini `resolution`</sub> | 1920 × 1080 | 1920 × 1080 |
| **Upscaler** <sub>overlay.txt `fsr_profile`; settings.ini `upscaler_mode`</sub> | DLSS Performance | DLSS Performance |
| **Frame generation** <sub>settings.ini `frame_generation`</sub> | Off | Off |
| **Ray tracing** <sub>launcher.txt `nv_rt`; menu_style.ini `ray_tracing`</sub> | Off | Off |
| **NVIDIA shader heap** | 1024 MiB | 1024 MiB |

### NVIDIA 8 GB, RTX 20 and 30

RTX 2060 Super, 2070, 2070 Super, 2080, 2080 Super, RTX 3050 (8 GB), 3060 (8 GB), 3060 Ti, 3070,
3070 Ti.

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Console** | Xbox Series S | Xbox Series S |
| **Output resolution** | 1920 × 1080 | 1920 × 1080 |
| **Upscaler** | DLSS Balanced | DLSS Performance |
| **Frame generation** | Off | 2x, with F1 **Frame generator** = FSR (try it: see above) |
| **Ray tracing** | Off | Off |
| **NVIDIA shader heap** | 1024 MiB | 1024 MiB |

Why: Series X on 8 GB cards gave 2 to 12 frames a second in 10 or more reports. Balanced is the
sharpest mode that keeps an 8 GB card's memory free. Ray tracing takes about 0.8 GB more, which an
8 GB card does not have.

### NVIDIA 8 GB, RTX 40 and 50

RTX 4060, 4060 Ti (8 GB), RTX 5050, 5060, 5060 Ti (8 GB).

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Console** | Xbox Series S | Xbox Series S |
| **Output resolution** | 1920 × 1080 | 1920 × 1080 |
| **Upscaler** | DLSS Balanced | DLSS Performance |
| **Frame generation** | Off | 2x (RTX 50: up to 4x) |
| **F1 > Upscaling > Frame generator** | - | DLSS |
| **Ray tracing** | Off | Off |
| **NVIDIA shader heap** | 1024 MiB | 1024 MiB |

Frame generation on 8 GB: upstream left it out because 2 players saw the game's own rate drop with
it. The launcher's memory check says 2x fits at 1080p with ray tracing off. If the *1% low* gets
worse or VRAM goes over budget, turn it off.

### NVIDIA 10-12 GB, RTX 20 and 30

RTX 2060 (12 GB), 2080 Ti (11 GB), RTX 3060 (12 GB), 3080 (10 GB), 3080 (12 GB), 3080 Ti.

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Console** | Xbox Series S | Xbox Series S |
| **Output resolution** | 2560 × 1440 on a 16:9 screen of 1440p or more; otherwise Game default | 1920 × 1080 |
| **Upscaler** | DLSS Quality | DLSS Balanced |
| **Frame generation** | Off | 2x, with F1 **Frame generator** = FSR (try it) |
| **Ray tracing** | High | Off |
| **NVIDIA shader heap** | 2048 MiB; RTX 3080 (10 GB): 1024 MiB | same |

- **RTX 3080 (10 GB):** the launcher treats it as a small card: Game default gives 1080p and ray
  tracing starts Off. Choose 2560 × 1440 yourself. High ray tracing fits at 1440p by the launcher's
  memory check; turn it Off if VRAM goes over budget.
- **RTX 2060 (12 GB), RTX 3060 (12 GB):** slower cards with a lot of memory. If F1's *Card busy*
  reads 95% or more, use the Max FPS column's output and upscaler.

### NVIDIA 12 GB, RTX 40 and 50

RTX 4070, 4070 Super, 4070 Ti, RTX 5070.

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Console** | Xbox Series S | Xbox Series S |
| **Output resolution** | 2560 × 1440 on a 16:9 screen of 1440p or more; otherwise Game default | 1920 × 1080 |
| **Upscaler** | DLSS Quality | DLSS Balanced |
| **Frame generation** | 2x | 2x (RTX 5070: 4x) |
| **F1 > Upscaling > Frame generator** | DLSS | DLSS |
| **Ray tracing** | High | Off |
| **NVIDIA shader heap** | 2048 MiB | 2048 MiB |

With 2x the game's 25 to 30 frames show as 50 to 60. Turn it off if you notice input delay. Two
players run an RTX 4070 as Xbox Series X at 1440p; upstream's quick start pairs that with a
**Streaming budget** of 3000 MB. Series S is the safer start.

### NVIDIA 16 GB and more, RTX 30

RTX 3090, 3090 Ti (24 GB).

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Console** | Xbox Series X | Xbox Series X |
| **Output resolution** | 2560 × 1440 on a 16:9 screen of 1440p or more; otherwise Game default | 2560 × 1440 (or Game default on a 1080p screen) |
| **Upscaler** | DLSS Quality | DLSS Balanced |
| **Frame generation** | Off | 2x, with F1 **Frame generator** = FSR (try it) |
| **Ray tracing** | High | Off |
| **NVIDIA shader heap** | 2048 MiB | 2048 MiB |

### NVIDIA 16 GB and more, RTX 40 and 50

RTX 4060 Ti (16 GB), 4070 Ti Super, 4080, 4080 Super, 4090, RTX 5060 Ti (16 GB), 5070 Ti, 5080,
5090.

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Console** | Xbox Series X | Xbox Series X |
| **Output resolution** | 2560 × 1440 on a 16:9 screen of 1440p or more; otherwise Game default | 2560 × 1440 (or Game default on a 1080p screen) |
| **Upscaler** | DLSS Quality | DLSS Balanced |
| **Frame generation** | 2x | RTX 40: 2x. RTX 50: 4x |
| **F1 > Upscaling > Frame generator** | DLSS | DLSS |
| **Ray tracing** | High | Off |
| **NVIDIA shader heap** | 2048 MiB | 2048 MiB |

- **4K screen:** upstream proposes 2560 × 1440 output here too. 3840 × 2160 with ray tracing fits a
  16 GB card by the launcher's memory check, but no player report shows it looking or running
  better. If you try it, keep the upscaler at DLSS Quality and watch VRAM.
- **RTX 4060 Ti (16 GB), RTX 5060 Ti (16 GB):** slower cards with a lot of memory. If F1's *Card
  busy* reads 95% or more, use 1920 × 1080 and DLSS Balanced.

---

## AMD Radeon cards (Mudskipper engine)

What the launcher plays on an AMD card unless Home's **Engine** row is set to Larp+.
Upstream larp's player reports are for the larp engine, so the rows below lean more on this
launcher's own memory check and on the PC Mudskipper is tuned on (an RX 7900 XTX). Treat them as
a first guess.

### Every AMD card, both goals

| Where | Option | Choose | Why |
|---|---|---|---|
| Launcher, GRAPHICS | **Console** <sub>launcher.txt `series_s`</sub> | **Xbox Series X** | On this engine Xbox Series S turns FSR and frame generation off |
| Launcher, GRAPHICS | **Upscaled by** <sub>overlay.txt `fsr_version`</sub> | **FSR 4** on RX 9000; **FSR 3.1** on RX 6000 and 7000 | FSR 4 runs on RX 9000 cards; elsewhere the game falls back to FSR 3.1 |
| Launcher, GRAPHICS | **Ray tracing** <sub>launcher.txt `ray_tracing`</sub> | **Off** | On this engine it about halves the frame rate (to about 15), and it is still being tested |
| Launcher, GRAPHICS | **Game graphics** <sub>launcher.txt `graphics`</sub> | **Console (Series X)**, except where your section says | The game's own levels |
| Launcher, GRAPHICS | **Frame cap** <sub>overlay.txt `frame_interval_ms`</sub> | **Uncapped** | Use Target frame rate with frame generation |
| Launcher, GRAPHICS | **Sharpening** <sub>overlay.txt `MUD_SHARPEN`</sub> | **Off** at Quality; **0.2 to 0.5** at Balanced or Performance | The launcher's own guidance |
| Launcher, PERFORMANCE | **Fast renderer**, **Larger streaming limits**, **Software page table** <sub>launcher.txt `fast`, `stream`, `soft`</sub> | **On** (RESTORE DEFAULTS sets them) | Marked Recommended. If something goes wrong, SAFE SETTINGS turns them off |

**Frame generation on this engine:** **Frame generation** On, then **Frames per game frame** 2x, 3x
or 4x, and **Target frame rate** (the rate shown). The launcher's own examples: 60 with 2x, 90 with
3x, 120 with 4x each hold the game at 30. It adds about one frame of delay, and about 0.65 GB of
card memory was measured with FSR Quality.

In the game: **F1 > GAME SETTINGS** has **PC FSR upscaler** (next start), **FSR version** and
**Frame generation** (at once); **F1 > RUNTIME** has the frame cap.

### AMD 8 GB

RX 6600, 6600 XT, 6650 XT, RX 7600 (8 GB), RX 9060 XT (8 GB). *Mudskipper's engine wants 12 GB or
more. The launcher's memory check finds it about 8.5 GB at 1080p, more than an 8 GB card gives a
game.*

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Output resolution** <sub>launcher.txt `output`</sub> | 1920 × 1080 | 1920 × 1080 |
| **Upscaler** <sub>overlay.txt `fsr_profile`</sub> | FSR Balanced | FSR Performance |
| **Frame generation** <sub>overlay.txt `fsr_framegen`</sub> | Off | On, 2x, Target frame rate 60 |
| **Game graphics** | Console (Series X); Medium if VRAM goes over budget | Medium |

Medium keeps the game's own textures and lowers shadows, mirrors, water and more; the launcher's
own advice when this card does not fit is a lower output or Game graphics Low (Low also lowers the
textures, so try Medium first).

### AMD 12 GB

RX 6700 XT, 6750 XT, 7700 XT.

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Output resolution** | 1920 × 1080 | 1920 × 1080 |
| **Upscaler** | FSR Quality | FSR Performance |
| **Frame generation** | On, 2x, Target frame rate 60 | On, 3x or 4x (Target 90 or 120) |
| **Game graphics** | Console (Series X) | Console (Series X) |

Choose 1920 × 1080 yourself: on this engine Game default is 4K on a card over 10 GB. By the
launcher's memory check 1080p fits a 12 GB card and 1440p does not.

### AMD 16 GB

RX 6800, 6800 XT, 6900 XT, 6950 XT, RX 7600 XT (16 GB), 7800 XT, 7900 GRE, RX 9060 XT (16 GB), 9070,
9070 XT.

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Output resolution** | 2560 × 1440 | 2560 × 1440 |
| **Upscaler** | FSR Quality | FSR Performance |
| **Frame generation** | On, 2x, Target frame rate 60 | On, 3x or 4x (Target 90 or 120) |
| **Game graphics** | Console (Series X) | Console (Series X) |

3840 × 2160 needs about 12 GB by the launcher's check, which a 16 GB card only has with nothing else
using it (Discord, recorders and browsers take their share).

### AMD 20 GB and more

RX 7900 XT (20 GB), 7900 XTX (24 GB).

| Option | Max quality (smooth) | Max FPS |
|---|---|---|
| **Output resolution** | 3840 × 2160 | Game default (4K) |
| **Upscaler** | FSR Quality | FSR Performance |
| **Upscaled by** | FSR 3.1 | FSR 3.1 |
| **Frame generation** | On, 2x, Target frame rate 60 | On, 2x; 3x or 4x for more |
| **Extra GPU optimizations** <sub>launcher.txt `gpu_opt`</sub> | as it is | On (needs Translate and warm, GAME & TOOLS) |

The Max FPS column is what the PC Mudskipper is tuned on (RX 7900 XTX) starts with: FSR Performance,
FSR 3.1, frame generation on, Uncapped, Extra GPU optimizations on.

### AMD with the Larp+ engine (new)

Only if you set Home's **Engine** row to **Larp+** (new in 1.3, still being tested on AMD). Since
1.3.1 Larp+ on an AMD card is larp's own AMD release (v1.3.1-amd-rc.4), its engine unchanged, with our
F1, F3 and F11 menus and keys added; frame caps 30, 40, 60, 120 or 240, and FSR frame generation 3.1 on
RX 9000 cards, as larp's AMD notes advise. The NVIDIA rules apply, with FSR in place of DLSS:

- **Console:** Xbox Series S on 12 GB or less; Xbox Series X on 16 GB or more.
- **Upscaler:** FSR Balanced on 8 GB; FSR Quality on 12 GB or more. **Upscaled by:** FSR 4 on RX
  9000, FSR 3.1 on others.
- **Output:** 1920 × 1080 on 8 GB; 2560 × 1440 on 12 GB or more with a 16:9 screen of 1440p or more.
- **Frame generation:** 2x on 12 GB or more (FSR makes one in-between frame); Off on 8 GB for Max
  quality.
- **AMD Anti-Lag 2:** On (the default; the same row drives Mudskipper's engine). It stands aside
  while frame generation runs.
- **RX 9000:** if **F1 > Graphics > Global illumination quality** <sub>settings.ini
  `global_illumination_quality`</sub> is Ultra, set it to High: Ultra shows triangle artifacts on
  cars.
- **If the pause menu, map or phone close by themselves** (12 GB or more): **VRAM limit** Default and
  **Streaming budget** 3000 MB.
- Do not add OptiScaler or other third-party frame generation: Radeon players report device-removed
  crashes with them.

---

## Check it in the game

**NVIDIA (larp): F1 > Graphics > Performance.** Figures only, read once a second while shown.

- **Frame rate**: the game's own frames. **Shown with generated frames**: with frame generation.
  **1% low**: the stutter figure. A pink dot marks a figure under 30 frames a second.
- **VRAM used / target / budget**: if *used* is above *budget* the row is marked. See below.
- **Card busy**: 95% or more means the card is the limit, so a lower upscaler mode or output helps.
  Under that, the processor is the limit and graphics options will not raise the frame rate; frame
  generation will.
- **Output · upscaler** and **Frame generation**: what is really in use.

**F3 or F9** shows the performance panel while you play (its VRAM line is marked when over budget).
The launcher's **Performance overlay** row (PERFORMANCE tab) shows it from the start.

**F1 > Display > Recommend settings for my PC** shows larp's proposal for your PC, each line with its
reason, and changes nothing until you choose Apply. It follows the same rules as this sheet.

**AMD (Mudskipper engine):** F3 or F9 for the panel; **F1 > PERFORMANCE** for frame rate, 1% low and
**MEMORY AND VRAM**.

## If the card's memory is full

Signs: VRAM over budget, stutter, textures missing or blurry, a few frames a second. In this order:

1. **Ray tracing** Off.
2. **Output resolution** 1920 × 1080.
3. Close programs that hold the card (Discord, screen recorders, browsers). The launcher names them.
4. NVIDIA, 12 GB or less: **Console** Xbox Series S.
5. **Upscaler** one step lower (never Ultra Performance).
6. Last: **Texture detail** 1 level down (the launcher's own advice).

Never set the **Streaming budget** below Default.

**Other PCs:**

- **16 GB of system memory or less:** let Windows manage the page file, on an SSD, and close browsers
  and overlays. Players with 16 GB report crashes every 1 to 2 hours otherwise.
- **8 processor threads or fewer:** expect 15 to 25 frames a second whatever the graphics settings.

## Never use

- **Ultra Performance** upscaling: blue artifacts on shorelines. Also F1's **Performance preset**
  row, if you see it: it sets Ultra Performance and textures two levels down.
- **Native AA** (DLAA) with **Xbox Series S**: the game crashes at start (`+0x2219650`).
- **Xbox Series X or 4K** on an NVIDIA card of 12 GB or less.
- **Screen-space samples** <sub>settings.ini `ssro_sample_count`</sub> at 1: blocky sun shadows.
- **A Streaming budget above Default**, or a **VRAM limit** above your card's memory.
- **Third-party frame generation** (MFG Unlocker, OptiScaler, Lossless Scaling), and F1's
  **Multi-frame generation on RTX 30/40** row: Mudskipper does not use or recommend them.

## Not covered: NVIDIA Control Panel "Shader Cache Size"

Nothing in Mudskipper or larp sets or measures the driver's **Shader Cache Size** (NVIDIA Control
Panel, 3D settings), so this sheet has no advice on it. It is not the same thing as the **NVIDIA
shader heap** above, which is the one that stops the lost-device crash.

## Where the settings are kept

- Launcher: `%LOCALAPPDATA%\mudskipper\launcher.txt` and `overlay.txt`.
- larp engine (NVIDIA): `%LOCALAPPDATA%\mudskipper\larp\data\<title id>\settings.ini` and
  `menu_style.ini` beside it.
- NVIDIA shader heap: the NVIDIA driver's profile for `larp.exe` (`larp.exe nv-profile --mb 2048`).

---

Thanks to the players in LarpCity's settings-by-spec forum whose measurements upstream larp's
rules rest on. If a row is wrong for your card, tell us what you set and what F1 > Graphics >
Performance showed.
