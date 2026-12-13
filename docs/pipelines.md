# Shaders and pipelines, in plain words

Written 2026-12-06 for the master plan's S2.1, with the launcher's compile-before-play
question (S2.2). It holds for both engines: Mudskipper on an AMD card, CMAC on an
NVIDIA RTX card.

## The four steps

1. **Translating** turns the console's shaders into DXIL, the shader language Windows'
   Direct3D 12 understands. Our translator does it on the processor. Mudskipper keeps
   the results in its shader cache, so it happens once for each new translator build.
   CMAC uses its own replacement shaders and has no translating step.
2. **Compiling a pipeline** is the graphics driver turning DXIL plus the state it is
   drawn with (blending, formats and the like) into code for the card. It takes
   processor time and memory and uses the card hardly at all. The driver keeps what it
   made in its own cache on disk, keyed by the exact bytes and by the driver version:
   the same bytes on the same driver are found there again; a new driver starts
   empty.
3. **Preload** asks for the pipelines earlier runs listed, before they are needed. It
   is fast where the driver's cache already has them and slow where it does not.
4. **In play**, a pipeline the game needs that is not made yet is either waited for,
   which is a hitch, or skipped, which is a missing object, flicker or, at worst, a
   black screen.

So the fewer pipelines are left to make when the game starts, the smoother it plays.

## The question Play asks

When **Play** is pressed and 100 or more pipelines are still to be made, the launcher
asks:

> Compile all N pipelines before playing? This removes stutters and hitches. It can
> take 10 to 20 minutes or more depending on your PC and the number of pipelines
> (about M on this PC).

| Answer | Mudskipper (AMD) | CMAC (NVIDIA RTX) |
|---|---|---|
| **Compile now** | The shaders are translated and every known pipeline is compiled (`warm`), then the game starts | The launcher's preload passes make them, then the game starts |
| **Play now** | The game starts at once; its workers make the pipelines as it goes, those of earlier runs first, so there may be hitches until it has them | The game opens at once and makes them at its menu, the count at the top; the world starts when they are made. With `CMAC_PLAY_COMPILE=1` (off until the A/B, 7 Dec) it is not held: they are made in play, as on Mudskipper |
| **Always do this** | Compile now, and every later start compiles first without asking | The same |

- While Compile now runs, the bottom bar shows its progress with **PLAY NOW** and
  **CANCEL** beside it. CANCEL stops; PLAY NOW ends the compile and starts the game.
- **Always do this** is the **Always compile pipelines before playing** switch under
  **Game & Tools → Before playing**. Turn it off there to be asked again.
- Enter answers Compile now; Esc goes back without starting anything.
- **What are pipelines? (H)**, under the buttons, shows the four steps above in short in
  place of the answers; H or Esc goes back to them.
- Fewer than 100 to make, or a first start of CMAC (it has no list of pipelines yet):
  no question, Play starts as before.

### Why CMAC's Play now is sometimes not offered

NVIDIA's compiler keeps 70 to 130 MB of memory commit for each pipeline it compiles
fresh, until the process ends. Tens of thousands of them made inside the game would
pass the PC's commit limit. The launcher's preload passes end each pass before that
and so give the memory back. So Play now is offered only where the pipelines left fit
in the memory this PC has to spare; otherwise the question says why, and Compile now
makes them in passes.

### How M is worked out

- After each compile of 200 pipelines or more lasting 20 seconds or more, the launcher
  keeps this PC's rate in `%LOCALAPPDATA%\mudskipper\pipeline-rate.txt`, a line for each
  engine (`<engine> <pipelines> <seconds>`).
- Until then it uses a measured rate scaled by the processor's threads, and the question
  says the time is an estimate:
  - Mudskipper: 1,000 pipelines about every 8.5 seconds on a 16-thread Ryzen 7 9800X3D
    (the plan's tester with an RX 9070 XT; 88,479 took about 13 minutes).
  - CMAC: 458 pipelines in 43 seconds on the same processor with an RTX 5070 Ti, CMAC's
    start included. NVIDIA's compiler is much slower than AMD's.

## Switches

| Switch | What it does |
|---|---|
| **Always compile pipelines before playing** (Game & Tools) | Compile first without asking. Off by default |
| **Translate and warm before playing** (Game & Tools) | Mudskipper: translate and warm the pipelines earlier runs used before every start |
| `MUD_CMAC_PRELOAD=0` | CMAC: no preload passes; CMAC makes its pipelines at its own start |
| `MUD_PLAY_COMPILE=1` | Mudskipper, the plan's S2.3: play while compiling. See below. Off by default |
| `MUD_DRIVER_CACHE_CHECK=1` | Both engines, the plan's S1.3b: a cleared store of compiled pipelines counts nothing as made. See the row below. Off by default |
| `MUD_RUN_GUARD=1` | Both engines, the plan's S1.3c: a warm, compile or preload pass beside a play run (or the other way round) does not start. Without it the clash is only logged. Off by default |

## One policy, two engines (S2.5)

The same steps go by different switches on each engine. Each row is one policy; where the
defaults differ, the parity rule keeps Mudskipper's side off until an A/B on an AMD and an
NVIDIA card.

| Policy | Mudskipper | CMAC |
|---|---|---|
| Make the pipelines before the game | `mudskipper warm`: the launcher's Compile now, and **Translate and warm before playing** | The launcher's preload passes: runs with `CMAC_PRELOAD=1` that make the list and leave. `MUD_CMAC_PRELOAD=0` turns them off |
| Those earlier runs used, in the run | Started as the game creates each one (`pipeline\make.rs` `early`) | All listed ones queued at the game's first creation (`pipeline\make.rs` `listed`) |
| Hold the game at its menu until they are made | `MUD_PRELOAD_ALL=1`, off by default; the launcher sets it with **Always compile pipelines before playing** on (2026-12-13) | Always, with the count at the top (`holding_input`); the menu's input is held only with `CMAC_STARTUP_INPUT=0`, which the launcher sets with **Always compile pipelines before playing** on (2026-12-13) |
| A press of X or A while held | Both engines (2026-12-13): the "compile all" notice at the top says the game waits for its pipelines so it plays without stutters or hitching, the count and a bar under it, for 8 seconds after the press | The same notice, the same words |
| Keep every pipeline once made | Always: Mudskipper never lets a made pipeline go, so it needs no switch | `CMAC_KEEP_PIPELINES`, on by default on an NVIDIA card in a PC with 64 GB of memory or more (since 2026-12-08: kept on 32 GB, the ~95,000 held up to ~12 GB and the game was paged out; below 64 GB CMAC keeps the ones earlier runs drew). Without it, one made only for the driver's cache is let go and made again at its first draw |
| Threads that make them | `MUD_PIPELINE_WORKERS` (default two thirds of the logical processors, 2 to 16), lowest priority (`MUD_PIPELINE_LOWEST=0`: below normal) | `CMAC_PRELOAD_THREADS` (`low`, `medium`, `high`, `max` or a number; default three quarters, 2 to 24), below normal (`CMAC_PIPELINE_LOWEST=1`: lowest, off until the A/B) |
| How long a draw waits for its pipeline | `MUD_PIPELINE_WAIT_MS` | `CMAC_PIPELINE_WAIT_MS` |
| Play while compiling | `MUD_PLAY_COMPILE=1`, off by default | Not yet. Its listed pipelines share one queue with what the game asks for and hold the game at its menu, so they need a queue of their own that can wait |
| A cleared store of compiled pipelines (S1.3b) | The graphics driver's own cache (AMD's `DxcCache`, NVIDIA's `DXCache`) under half the size the last warm left (`driver-cache.txt`): no pipeline counts as made, and the launcher says how many and about how long. `MUD_DRIVER_CACHE_CHECK=1`, off by default | CMAC's pipeline blobs under half the count the last passes left: the passes run again. The same switch, off by default |
| No compile beside a play run (S1.3c) | `run` holds the play mark; `warm`, `shaders` and `translate --warm` the compile mark | A run with `CMAC_PRELOAD` holds the compile mark, any other the play mark. The same marks, so each engine sees the other's. `MUD_RUN_GUARD=1` / `CMAC_RUN_GUARD=1` refuses a clash, else it is logged |

## Play while compiling (S2.3, Mudskipper, off by default)

With `MUD_PLAY_COMPILE=1`, Play now no longer leaves the rest to the game's first draws:

- About 10 seconds after the game starts drawing, the run makes every known pipeline no
  warm has made. Those earlier runs used come first, as a warm orders them.
- A quarter of the processor's physical cores do it, 2 to 6 threads, at the lowest
  priority. They run below the game and below the run's own pipeline workers, which still
  make what the game asks for first.
- They wait while frames run 20% over the frame cap's time, or the PC's memory commit is
  over 85% of its limit.
- A line at the top says "Compiling pipelines 12,345 / 88,479 · about 6 min left · there
  may be hitches until it finishes", and "waiting while the game needs the PC" while they
  wait.
- Each one made counts as warmed, so the launcher's count of those still to make goes
  down with it.

Still to do before it can be on by default:

- Measure the cost at 0, 2, 4 and 6 threads on an 8-core PC (fps and 1% low), and let the
  question recommend Compile now where it costs over 10% or hitches pass 100 ms.
- An A/B on an AMD and an NVIDIA card.
- CMAC's twin. CMAC's listed pipelines share one queue with what the game asks for, so
  they need a queue of their own that can wait.

The source: `apps/mudskipper/src/launcher/compile.rs` (the question and the rate),
`launcher/window.rs` (the dialog and PLAY NOW), `launcher/cmac.rs` (`to_compile`,
`fits_in_play`, the passes).
