# How we measure

A frame rate without its settings is just a number somebody liked. So ours come with everything beside them.

## What stands beside every number

- the card, the processor, the memory
- the output size **and** the size really drawn before the upscaler
- the upscaler and its mode
- ray tracing, Ray Reconstruction, Beer RR and Crisp, on or off
- frame generation. It's off in every number we lead with; frames made up by the card are not counted
- the average **and** the slowest 1%, which is what you feel as stutter

## How a flight works

The launcher's **Benchmark** page flies a fixed route by itself, the same every time. Nobody holds a controller, so nobody has a lucky drive. The route we compare versions on goes through downtown, half at noon and half at ten in the evening (it's the one with "downtown" in its name). Mods and frame generation are off while it flies.

Our own numbers are flown with smooth frame pacing off (`CMAC_FRAME_PACING=0`). It holds a frame that comes too early, so the picture runs evenly, and that hides what the engine can do. You have it on when you play, and on the Benchmark page too. One flight with it on, everything else as in our main number: 53.9 fps.

When we compare two versions, we fly both on the same PC on the same day, in turns (old, new, new, old), at the same settings. Then we read both logs and check the game really ran with the same settings.

## What we don't do

- show the best single flight
- call a lowered setting an engine gain
- call something a gain when it's smaller than the difference between two equal flights. On our PC that has been about 2 fps between single flights, and a lot more for the slowest 1%
- quote a number for a card nobody has measured

If we haven't measured it, we say so.

## The numbers for 3.0.0

RTX 5070 Ti, Ryzen 7 9800X3D, 32 GB. 2560x1440, **Quality** preset, DLSS Quality (drawn at 1712x960), ray tracing High, Reflex on, frame generation off, smooth frame pacing off, everyday programs open. The downtown route, all on the same morning, the two versions in turns.

| Version | Reflection extras | Average | 1% low |
|---|---|---|---|
| 2.2.4 | on | 49.4 fps | 34.1 |
| **3.0.0** | on | **54.1 fps** | 39.6 |
| 2.2.4 | off | 58.6 fps | 41.4 |
| **3.0.0** | off | **64.4 fps** | 42.9 |

That is 9% more on average with the extras on and 10% with them off. The slowest 1% got better with them on. With them off the difference is too small to call.

Each line is the mean of two flights: 49.3 and 49.6, 54.3 and 53.9, 57.9 and 59.2, 64.6 and 64.3. All 55 picture settings in the logs were the same in every pair. 3.0.0 flew with CMAC Native, its default on RTX cards; 2.2.4 did not have that option. "Reflection extras" are Beer RR, Ray Reconstruction and Crisp together.

## On a Radeon

The benchmark route, flown once by Mud on 29 December with that day's development build of 3.0: RX 7900 XTX, Core i9-14900KF, 4K output, FSR Performance (drawn at 1920x1088), console (PS5 Pro) graphics, ray-traced shadows Low, Ray Reconstruction not available, frame generation off.

| | Average | Slowest 1% |
|---|---|---|
| The whole route | 62.0 fps | 44.3 fps |
| Downtown | 58.4 fps | 40.5 fps |

The finished 3.0.0 has not been measured on a Radeon yet.

## Older versions

These were measured in other ways: other routes, other settings, sometimes one flight only. Don't compare them with the ones above.

**Mudskipper 2.2.4 on a Radeon**: two flights of the VIrage reference flight on an RX 7900 XTX, the **Ultra** preset of that version, 4K output, FSR Balanced, frame generation off. (We didn't write down the processor, the ray tracing level or the drawn size.) ([release notes](release-notes/v2.2.4.md)).

| Flight | Average | 1% low |
|---|---|---|
| 1 | 45.8 fps | 34.0 fps |
| 2 | 45.7 fps | 34.7 fps |

**Mudskipper 2.2**, measured with the launcher's own Benchmark page: the VIrage reference flight, a fixed 9-minute route. RTX 5070 Ti, Ryzen 7 9800X3D, 2560x1440, ray tracing and Ray Reconstruction on, frame generation off.

| Graphics preset | Average | 1% low | 95% of frames within |
|---|---|---|---|
| **Balanced** (DLSS Balanced) | 48.0 fps | 24.5 | 25.2 ms |
| **Best picture** (DLSS Quality) | 44.3 fps | 24.8 | 27.6 ms |

One flight each, with a browser open on the PC. Best picture was a lighter preset in 2.2 than it is since 3.0.0, so its row says nothing about today's.

What the speed work new in 2.2 did, over a shorter flight through downtown at Best picture:

| | Average | 99% of frames within |
|---|---|---|
| 2.2 (four flights) | 47.2 fps | 27.4 ms |
| 2.2 with its speed work turned off (two flights) | 45.8 fps | 32.7 ms |

**Before 2.2** there was no flight. Same PC, the same drive by hand, recorded with MSI Afterburner over five to six minutes:

| Build | Average | 1% low | 0.1% low |
|---|---|---|---|
| Mudskipper 2.1.3 (NVIDIA engine) | 56.2 fps | 28.3 | 23.0 |
| Mudskipper 2.1.2 | 50.8 fps | 27.4 | 21.1 |
| Mudskipper 2.0 | 53.6 fps | 28.7 | 22.8 |
| Another open-source port, average of its four runs | 50.7 fps | 22.8 | 16.1 |
| Mudskipper development builds, a week earlier | about 45 fps | about 26 | about 14 |

Held still at the same spot, 2.0 averaged 66.2 fps against 54.7 for 1.5.4, the public release before it. The 1% and 0.1% lows are the stutter figures: the higher, the smoother.

## Your own number

Open **Benchmark** in the launcher. The first time it asks to download the tool that flies (6.4 MB). Then press **Start benchmark** and leave the PC alone. Your numbers will differ from ours with your processor and card. If you post the result, post the settings too.
