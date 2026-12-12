# NVIDIA cards: what a run chooses, what was measured, what is missing

One PC, 2026-12-05: Ryzen 7 9800X3D (8 cores, 16 threads), 32 GB of RAM, a fixed 80 GB
page file, GeForce RTX 5070 Ti 16 GB (driver 616.92), Windows 11 build 26300, a
2560×1440 screen at 143 Hz, Resizable BAR on. Series X profile throughout.

**The rule of this work: nothing an AMD or an Intel PC runs changes.** Every NVIDIA
difference is a setting that only a run on an NVIDIA card is given, or a code path only
such a card takes. No file of the shader translator (`crates/mudskipper-shader`) was
touched, so an AMD card's cached translations stay valid and its shaders are the same
bytes as before (checked, below).

The untouched source this work started from is kept beside the reference lists, in
`%LOCALAPPDATA%\mudskipper\nvidia-port` (`source-baseline-2026-12-05.zip`). Nothing
game-derived is in this folder of the repository: lists of shader names and logs stay
there too.

- [What a run on an NVIDIA card chooses for itself](#what-a-run-on-an-nvidia-card-chooses-for-itself)
- [How a refused pipeline is named without a run](#how-a-refused-pipeline-is-named-without-a-run)
- [Every program of the title on the card](#every-program-of-the-title-on-the-card)
- [Runs](#runs)
- [What the tree already had for 32-lane cards](#what-the-tree-already-had-for-32-lane-cards)
- [What is still missing](#what-is-still-missing)
- [That an AMD card's shaders are unchanged](#that-an-amd-cards-shaders-are-unchanged)

---

## What a run on an NVIDIA card chooses for itself

`mudskipper.exe` looks at the card it will draw on when it starts (`mudskipper-gpu`'s
`maker`): the one `MUD_D3D12_ADAPTER` names, else the first hardware card in the
system's high-performance order, the same pick as the device's. On a card of NVIDIA's
(PCI vendor 0x10de) it sets, where they are not given by hand:

| Setting | Why |
|---|---|
| `MUD_FAULT_NOTES_LATE=0` | The 59 programs that walk the title's ray-tracing structures translate to modules `dxil.dll` calls invalid while the notes are late. AMD's compiler takes them. NVIDIA's faults in itself (an access violation in `nvgpucomp64.dll`) and the pipeline is refused with 0x8007000E, so every dispatch of those programs was dropped. With the notes at once all 59 are valid and made |
| `MUD_INDIRECT_WIDE_NVIDIA=1` | An indirect dispatch of more than 65,535 groups runs whole, as on an AMD card. Cut to 65,535, the title's first tile list (67,440 groups at 2560×1440) loses the lowest tiles of the picture. The card ran every group once in the test `card_runs_wide_indirect_dispatches` (67,440, 115,200 and 2^20 groups). D3D12 names 65,535 as a dispatch's most, so a later driver may refuse it: `0` by hand cuts again |
| `MUD_DWORD_VIEWS=1` | A buffer view of the title's that begins between two multiples of 16 bytes is made in place as a structured view of 4-byte elements. D3D12 makes raw views on 16 bytes only; an AMD card's heap has raw twins for the rest, whose descriptors the layer moves (`move_raw`), which NVIDIA's descriptors do not allow and whose heap (1,000,000 views) has no room for anyway. Without it such a view (about 2,900 a frame of the city, 700 new copies a frame) read a copy of its own bytes brought up to date from the title's memory, which never held what a shader had written through another view of the same bytes that frame: the scene's triangles went between the wrong vertices and the culling's lists were stale (the first runs on this card). The RTX 5070 Ti reads and writes such views in place, byte for byte, bounded in bytes, with the debug layer silent (`mudskipper-gpu`'s test `raw_views_at_dword_offsets_on_the_card`) |

The launcher does the same for the runs it starts, shows DLSS or FSR 3.1 as the
upscaler, and on an NVIDIA card takes the screen's size for the game's own output (4K)
where the screen is smaller ("This screen (2560 × 1440)" in Output resolution): the
first runs here rendered for 3840×2160 on a 2560×1440 screen.

`MUD_CARD_SETTINGS=0` chooses nothing. A value given by hand stays. The log says what
was chosen ("settings chosen for the card's maker") and, when the device is made, what
the run has ("an NVIDIA card's settings").

On an AMD card, an Intel card or any other, nothing is chosen.

### How you see what was detected

The processor's maker is read too (CPUID: `AuthenticAMD`, `GenuineIntel`), beside the
card's (its PCI vendor: 0x10de NVIDIA, 0x1002 AMD, 0x8086 Intel). Where to look:

| Where | What it says |
|---|---|
| The launcher's bottom bar | Chips `NVIDIA GPU` / `AMD GPU` / `INTEL GPU` and `AMD CPU` / `INTEL CPU`; under them "Detected: NVIDIA GeForce RTX 5070 Ti (NVIDIA) · AMD Ryzen 7 9800X3D 8-Core Processor (AMD) · E-cores off (AMD CPU)" |
| `logs\launcher-output.txt` | That line first, for every run the launcher starts |
| The run's log | "the PC as found: graphics card and processor, each with its maker", with `e_cores` |
| The upscaler list | DLSS offered: an NVIDIA RTX card; FSR 4: an AMD card; FSR 3.1 alone: any other |

### E-cores on an AMD processor

The game's threads are never put on E-cores on an AMD processor (the user, 2026-12-05).
A desktop Ryzen has one kind of core, so nothing changes there; it matters on parts with
a second kind (the "c" cores of some laptop Ryzens). Three places hold it: the launcher
(the switch "Game threads on E-cores" shown off and greyed, `MUD_TITLE_SLOW_CORES` not
set), `play.ps1` (`-SlowCores` dropped, with a line saying so) and `mudskipper.exe`
itself (`mudskipper-gpu`'s `cores`: `MUD_TITLE_SLOW_CORES` read as off, logged). Intel
processors are as before.

## How a refused pipeline is named without a run

A run's log says only "host pipeline refused" with a code. The translator's own command
makes the same pipelines on the card, in seconds, and says why:

```powershell
$env:MUD_TRANSLATE_ONLY = '369cbe906ea72764,32ed072b9f845048'   # hashes from a run's log
$env:MUD_D3D12_DEBUG = '1'      # the debug layer's words with a refusal
$env:MUD_WAVE_WHY = '1'         # why a program keeps 64-lane waves
target\diag\mudskipper.exe translate <game folder>\a package archive --pipelines --validate --list
```

Without `MUD_TRANSLATE_ONLY` it goes through every program of the title: about 13
minutes with pipelines on this PC, a minute and a half without.

## Every program of the title on the card

26,084 programs in a package archive (14,247 vertex and pixel, 2,682 compute, 8,765 mesh,
195 geometry). All translate, for a 32-lane card as for a 64-lane one.

| | Before (nothing chosen) | Now (the card's settings) |
|---|---|---|
| Vertex, pixel, mesh, geometry pipelines made | all | all |
| Compute modules `dxil.dll` calls invalid | 59 | 0 |
| Compute pipelines made | 2,595 of 2,682 | 2,654 of 2,682 |
| Refused with 0x8007000E (the compiler faults) | 60 | 1 |
| Refused with 0x80070057 (64-lane waves) | 27 | 27 |

The 60 were the ray-walking programs (`rtdirectionalshadows` 25, `indirect_diffuse_lighting`
9, `indirect_light_probes` 8, `sr_tracing` 8, `shadowmask` 6, `deferred_tiled` 2,
`GpuParticleCollision` 1) and one more, below. They are dispatched whether ray tracing is
on or off: off, their rays miss, but what they write is read by the passes after them.

## Runs

The log's own frame lines (a mean over about five seconds each); "dropped" is draws and
dispatches left out a frame for want of a host pipeline.

| Run | Build | What | Frame rate in the world | Dropped a frame | Refused pipelines | How it ended |
|---|---|---|---|---|---|---|
| 03:11, 94 s | the older exe in the game folder, 4K output | before any warm | did not settle | – | 7 × 0x8007000E, 2 × 0x80070057 | window closed |
| 03:13, 68 s | same | before any warm | 0.9–19 fps at 866–2,716 draws, pipelines still being made | 259–1,394 | 12 and 2 | title suspended |
| 03:15 | same | Warm all: 88,552 pipelines in 1,565 s, 114 without a host pipeline | | | | |
| 04:07, 23 s | same | menu only | 30 fps (13 draws) | 0 | 13 and 2 | window closed |
| 04:08, 218 s | same | after the warm | **1.7–3.3 fps, median 1.9**, at 3,100–11,700 draws | 265–784 (none being made) | 14 and 4 | title suspended; no device loss |

What the 04:08 run says of where the time goes, per frame at about 2 fps:

- the 16 translator threads: 32,000–79,000 list calls in 3.1–6.3 s of their time, about
  1.6 s and 56 µs a call (the RX 7900 XTX findings: 36,000 calls in 0.23 s, 6 µs a call);
  lists waited 3–13 s in all for a free thread;
- the card about 60 % busy; the submitting thread stood 185 ms waiting for it;
- video memory 11.9 GB of a 14.1 GB budget; 4.6 GB of the PC's memory shared with the card.

So with every pipeline made the frame is held by the translating threads, not by the
card. Why a call costs ten times what it does on the AMD PCs is the open question of
this port (see "What is still missing").

### In the world, 2026-12-05 from 08:19 (scripted runs, Series X profile, 2560x1440)

Each run is 150–240 s from the title screen into the world, a screenshot every 20 s,
the title's own upscaler, the frame rate from the window's title; the runs' folders are
`%LOCALAPPDATA%\mudskipper\nvidia-port\runs\<name>`. The diagnostics build, with
`MUD_SHADER_COSTS=1` for the card's time per program.

| Run | Renderer port 1 (the title's 32-bit graphics memory) | Frame rate | Picture |
|---|---|---|---|
| placement-card-1 | in place | 4–6 | characters, vehicles, docks in shards (the host's quad reads in mesh programs) |
| mesh-quad-counts-notes, quad-off-strides-card | in place, `MUD_MESH_QUAD_OPS=0` | 4–6 | **whole** |
| quad-off-constants-copied, constants-copied-no-chunks | on copies (`MUD_PORT_CONSTANTS=0`) | 11–14 | torn: skinned characters and vehicles |
| copied-slots-393k | on copies, 393,216 dynamic view slots | 13–15 | torn as above |
| port-twin-1, -whole, -fills, -parts | a twin in the card's memory, what the CPU changed sent up (by 8-byte words, whole 64 KiB blocks, 4 KiB parts) | 10–17 | in shards |
| port-twin-back, -back-fills, -back-lines, -back-parts | the same, what shaders wrote read back about once a frame and merged into the title's memory | 11–17 | in shards; black wedges across roads |
| port-twin-private, -private-fills-2 | exact twin: the heap as private memory the kernel watches, each 4 KiB page written sent whole (fills read from the twin in `-fills-2`) | 12–19 | skinned characters, cars, plants in shards; buildings and roads mostly whole |
| port-twin-exact-words | exact twin, of each page written only the 8-byte words that changed (`MUD_PORT_TWIN_EXACT_WORDS=1`) | 10–15 | worse: buildings in shards too |
| twin-cbv-align | exact twin, the title's constant buffers on 256 bytes (`MUD_TITLE_CBV_ALIGN=256`) and those read in the twin where the title wrote them (9,182 a frame; 3,257 filled) | 13 | in shards; black wedges across roads |
| twin-at-submit-2 | as twin-cbv-align, synced as the title submits (the RTX 5070 tree's timing: 18.4 of 22.2 syncs a frame at our submissions left out) | 16 | in shards: characters, docks, props; buildings, water, trees whole |
| twin-prefix-in-place | as twin-at-submit-2, the heap's first 11 MiB in place at the title's address (no title buffer asked for them) | 16 | in shards as above |
| darner-twin | the RTX 5070 tree's own engine, its 02:32 switches (its twin, its constant-buffer patch, DLSS Quality) | 33–36 | **whole** (its balcony save) |
| twin-safe | our twin with `play.ps1 -Safe` (no Fast, Stream, SoftPages) plus `MUD_TITLE_CBV_ALIGN=256`; port 1 from the card's settings | 12–15 | **whole** |
| twin-nofast | our twin with `-NoFast` (Stream, SoftPages and `MUD_THIN` on) | 13–14 | **whole** |
| twin-fast-a | as twin-nofast plus 11 of Fast's: `MUD_PICKED_WRITES=2`, `MUD_TITLE_RING_PAGES=64`, `MUD_TITLE_SUBMIT_MERGE=1`, `MUD_PORT_GUARD`, `MUD_PORT_JOURNAL`, `MUD_PORT_DESCRIPTORS`, `MUD_GPU_ONLY`, `MUD_ASYNC_ALIAS`, `MUD_PLACED_ORDER`, `MUD_SEND_STAGE=1`, `MUD_MESH_REAL_COUNTS=1` | 12–13 | in shards |
| twin-fast-a1 | as twin-nofast plus five of them: `MUD_PICKED_WRITES=2`, `MUD_TITLE_RING_PAGES=64`, `MUD_TITLE_SUBMIT_MERGE=1`, `MUD_SEND_STAGE=1`, `MUD_MESH_REAL_COUNTS=1` | 12–13 | in shards |
| twin-ring64 | as twin-nofast plus `MUD_TITLE_RING_PAGES=64` alone | — | stopped while loading: the PC ran low on memory (not the run's fault), not run again |

Where the time goes. In place, the card spent 95.6 ms a frame in the title's mesh
programs against 12.3 ms with the memory on copies, and the frame's game work 180 ms
against 47 ms: on this card the programs read the title's memory in the PC across the
bus, which an RX 7900 XTX takes well and an RTX 5070 Ti does not. So the correct
picture is 4–5 fps and every faster way tried so far tears it.

Why the twin tears. The title keeps its constants and the skinning passes' output in the
same buffer, as a ring whose bytes are constants one frame and vertices the next. In
place there is one memory and nothing to keep in step. With a twin, what the CPU writes
has to go up before each submission, and the write watch notes view memory by 64 KiB
blocks: sent whole, a block puts the CPU's old bytes over vertices shaders wrote since
(`-whole`); sent by the bytes that changed, a constant the CPU writes again with the
value it had before shaders wrote over it is not seen and stays a vertex (`-1`, and the
read-back narrows that window to about a frame without closing it).

The exact twin (10:00–10:19). Knowing the CPU's writes page by page was the next step:
`xmem` now makes the title's 32-bit graphics heap one block of private memory the kernel
watches for writes when the twin is asked for (`MUD_PORT_TWIN=1`; its splits, page
mappings and parts answered without doing anything), and a sync sends the 4 KiB pages the
kernel names. That is the design of the RTX 5070 tree's `heap_twin` (credited in
`crate::port::twin`; none of its code is used). It is not enough: the title's constants
share 4 KiB pages with what the skinning passes write (about 1,100 such pages a frame),
so a page sent whole puts the CPU's stale copy of those vertices over them
(`-private`), and sending only the words that changed misses the CPU writing a word again
with the value it had (`-exact-words`, worse). Below the kernel's 4 KiB the two cannot
be told apart. The RTX 5070 tree's run of that design drew whole at 27.5 fps; that
build also patches the game's code to put its constant buffers on 256 bytes, the same
six sites this tree's `mudskipper_loader::constant_ring` patches (`MUD_TITLE_CBV_ALIGN=256`,
in the Fast choice: per-build offsets and byte signatures, as docs/asset-policy.md allows).

The twin with that patch, and synced at the RTX 5070 tree's moments (10:20–10:53).
With `MUD_TITLE_CBV_ALIGN=256` the twin reads 7,700–9,200 constant buffers a frame where
the title wrote them (`crate::port::twin::constants_at`), and since twin-at-submit the
twin is synced as the title submits (`twin::title_submits`, from the title's
`ExecuteCommandLists`), our own submissions' syncs left out unless a step of ours wrote
title memory since (`twin::ours`), as the RTX 5070 tree's `heap_twin` does. Still in
shards at 16 fps (twin-at-submit-2): neither the constants' placement nor the moment of
the sync is what tears. What differs from the in-place run that draws whole: the heap's
first two parts (11 MiB, `twin::HEAP_PREFIX`) were not in place but copied as other
title memory (private memory has no section view to open). In place at the title's own
address (twin-prefix-in-place) it changed nothing: no title buffer asks for them.

The twin is sound; a switch of the Fast choice is not (11:03–11:22). The RTX 5070 tree's
own engine, run on this PC with its 02:32 switches, draws whole at 33–36 fps (darner-twin).
Ours draws whole too when the Fast choice is left out (twin-safe, twin-nofast: 12–15 fps,
characters, the boat and the docks whole), and tears with it. One of Fast's switches
breaks the twin. So the explanations above (a page sent whole puts the CPU's stale
vertices over the card's) were drawn from runs that all had the Fast choice: the same
4 KiB pages sent whole, without it, draw whole.

The bisection (11:22–11:31). Eleven of Fast's switches tore it (twin-fast-a), and five
of those alone did too (twin-fast-a1): `MUD_PICKED_WRITES=2`, `MUD_TITLE_RING_PAGES=64`,
`MUD_TITLE_SUBMIT_MERGE=1`, `MUD_SEND_STAGE=1`, `MUD_MESH_REAL_COUNTS=1`. The twin's own
counts were the same whole and torn (21 syncs a frame, about 230 blocks of 64 KiB found
written, 7.1 MB sent, 17 syncs at our submissions left out): what these switches change
is not when or what the twin sends. The run with the bigger ring alone was stopped while
loading because the PC ran low on memory, and was not run again then (see "One switch at a
time" below for which it is). With and without them the frame rate was the same (12–13
against 13–14): on the twin, Fast buys nothing measured.

What a run on an NVIDIA card has now (11:40): the twin, without the Fast choice.
`mudskipper_gpu::maker::NVIDIA` gives `MUD_PORT_CONSTANTS=1`, `MUD_PORT_TWIN=1` and
`MUD_TITLE_CBV_ALIGN=256` (besides `MUD_MESH_QUAD_OPS=0` and the rest), and the launcher
(`Choices::fast_in_effect`) and `play.ps1` leave Fast's settings out on an NVIDIA RTX card
(`play.ps1 -FastOnNvidia` keeps them, to go on with the bisection). That is twin-nofast's
run: whole at 13–14 fps, where in place it was whole at 4–5. An AMD card's settings are
what they were, Fast and all (the launcher's tests `only_an_nvidia_card_gets_its_makers_settings`
and `an_nvidia_card_draws_whole_by_default`). The launcher's Performance tab says "Not used
on NVIDIA" beside Fast on such a card. Deployed to the game folder at 11:56 (release
build); the exe it replaced (09:48, in place) is `mudskipper.exe.before-nvidia-twin-20261205-1153`.
The AMD-mode list of this build: the baseline's 52,402 lines, SHA-256 `58FDCEFC…52BD4A`,
once "the PC as found" is taken out. Not yet played from the launcher with the release
build, nor with DLSS on the twin, nor for 30 minutes: the runs above were the diagnostics
build with FSR, 2.5 minutes each.

Tests on this PC: the GPU crate's library tests pass one by one, but run all in one
process the card's device is removed part way (0x887A0005, after the `indirect` tests;
every subset of them followed by an `interp` test passes) and the later device tests
fail with it. Not this change's: none of those tests reads the card's settings.

## One switch at a time, and the card's memory (2026-12-05, 13:15–13:45)

Each run: the diagnostics build through `auto-run.ps1` (`play.ps1` with the card's
settings, Fast left out as on any NVIDIA RTX card, `MUD_SHADER_COSTS=1`), 140 s, the
same save, one switch added. Frame rates from the window's title once in the world.

| run | added to the NVIDIA default | fps | picture |
|---|---|---|---|
| nv-default | nothing | 12–13 | geometry whole (on the road) |
| bis-ring64 | `MUD_TITLE_RING_PAGES=64` | 10–12 | geometry whole; square tiles on the deck (1:00) |
| bis-sendstage | `MUD_SEND_STAGE=1` | 11 | geometry whole |
| bis-merge | `MUD_TITLE_SUBMIT_MERGE=1` | 11–12 | geometry whole |
| bis-picked | `MUD_PICKED_WRITES=2` | 11–13 | geometry whole; square tiles of stale shadow on the ground (1:20, 1:40) |
| bis-meshcounts | `MUD_MESH_REAL_COUNTS=1` | 10–11 | **in shards**: houses, trees, the player, the road (1:00, 1:20) |
| nv-64k | `MUD_CARD_BUFFERS_MIN_KB=64` | **18–19** (27 in lighter streets) | geometry whole |
| nv-fastrest | Fast without the five above, with its `MUD_CARD_BUFFERS_MIN_MB=1` | 14–15 | geometry whole; small square tiles on props (2:18) |
| nv-fastrest-64k | as nv-fastrest, `MUD_CARD_BUFFERS_MIN_KB=64`, `MUD_LEGACY_MUL=data` | 15–21 (26 in lighter streets) | geometry whole |
| nv-release-64k | the release build, the new default (with `MUD_CARD_BUFFERS_MIN_KB=64`) | **20–25** | geometry whole; square tiles along shadow edges (1:00, 1:20, 2:20) |
| nv-release-4m | as nv-release-64k with the old 4 MiB (`MUD_CARD_BUFFERS_MIN_KB=4096`) | 9–13 | geometry whole; square tiles along shadow edges (1:20) |

The shattering with Fast is `MUD_MESH_REAL_COUNTS=1`: mesh programs giving the host
their own vertex and primitive counts (`mudskipper_shader`'s `Lower::plan_counts`)
rather than the declared maxima. AMD's driver takes those programs; on NVIDIA's the
picture explodes. It is part of the translation, so the shader cache keeps the two
forms apart. It bought nothing on this card (10–11 fps with it).

A second, smaller fault is not any one switch's: square tiles of about 16 pixels of the
picture the game draws (24 on the screen after FSR), along shadow edges, mostly while the
view moves: stale shadow, or light, in whole tiles. They come and go at the same spot
from run to run, without any of Fast (nv-release-4m), more often in the release build
than in the diagnostics one, and the runs started on the road (nv-default) show none in
the shots. That is judged from shots every 20 s, not counted; it is enough to say the
tiles of bis-picked and nv-fastrest cannot be laid on those switches alone.

Where the card's time went (nv-default's recording, `PROGRAMS` lines): the card 82 ms
a frame, the title's commands 64 of it (compute 44, mesh 17, draws 3.5);
`CS_ScreenProbes_TraceRays_*` 8.5 ms and `CS_Primary_RegisterAllocationRequests` 6.4 ms
lead. The second is straight-line code in its 32-lane form (no loop; checked in its
DXIL), so CNF-Larp's fix for stripped forms that loop (`STRIPPED_GONE`) is not what it
needs. What it and the others share is memory: on a card of 16 GB the copies of title
buffers go to the card's memory only from 4 MiB (`crate::shadow`'s `card_min_bytes`,
"card_buffers_min_kb=4096" in the log), and the smaller ones are buffers in the PC's
memory that shaders read and write across the bus. A 24 GB card has every buffer from
64 KiB on the card. With that on this card (nv-64k) the frame went from 82–90 ms to
52–55 in the same streets, the card's busy time from 82 to 52 ms, whole in that run.
It was made an NVIDIA card's default for an hour and then taken back out (next
section): in longer release runs it came apart. The submitting thread was then as long
as the card (55 ms against 52): the next speed is on the CPU's side, where Fast's own
thread switches would have helped had the rest of Fast drawn clean.

## 64 KiB taken back, and the shadow tiles parked (2026-12-05, 13:50–15:10)

Release build, 170–200 s each, shots every 10 s, the same save:

| run | NVIDIA default plus | fps | picture |
|---|---|---|---|
| rel-repeat | `MUD_CARD_BUFFERS_MIN_KB=64` (as nv-release-64k) | 20–25 | **in shards** at 2:40: boats exploded, the player black |
| rel-words | the same, `MUD_PORT_TWIN_EXACT_WORDS=1` | 19–24 | **in shards** at 1:30: a red wedge across a wall |
| rel-4m-long | `MUD_CARD_BUFFERS_MIN_KB=4096` (the default) | 9–13 | geometry whole; shadow tiles |
| rel-64k-picked | 64 KiB with `MUD_PICKED_WRITES=2` | — | never left the loading screen |
| rel-4m-wide | 4 MiB, `MUD_WAVE_WIDE=1` | — | the card lost (0x887A0006) 30 s into the world |

So `MUD_CARD_BUFFERS_MIN_KB=64` is not an NVIDIA default: the card's own 4 MiB stays
(`maker`'s test `only_an_nvidia_card_is_given_settings` holds that), and
the game folder's exe is the 11:56 build again; the 64 KiB build is kept beside it as
`mudskipper.exe.nvidia-64k-shatters-20261205-1349`. Why title buffers of 64 KiB to 4 MiB
copied into the card's memory come apart on this card, where an AMD card of 24 GB has them
there, is the speed's open question: +60–90 % fps in the runs that stayed whole.

The square shadow tiles, **parked at the user's word ("skip lighting process for now")**,
for whoever picks the lighting up. What they are: screen-aligned squares of about
24 screen pixels along every hard shadow edge, each wholly lit or wholly in shadow (one
even dark inside a lit ball), so a screen-space pass decides each tile by one sample. What
they are not, each tried in a release run:

| run | removed | tiles |
|---|---|---|
| rel-shadows-wide | the seven `shadowmask` programs taken from the approximate 32-lane form to the exact wave-wide one (`MUD_WAVE_WIDE` for those seven only; the card held) | still there |
| rel-clamp-strict | `MUD_CLAMP_SKIP_WAIT=0`, `MUD_BATCH_BUFFER_STORES=0` | still there |
| rel-safe | `play.ps1 -Safe` (no Fast, Stream, SoftPages, `MUD_THIN`) | still there |
| rel-twin-off | `MUD_PORT_TWIN=0` (the title's memory in place, 4 fps) | still there |
| rel-raytracing | `-RayTracing` (the structure builder runs: 0 of its dispatches skipped) | still there, sharper |

The 11 compute programs refused in every run are particles, triangle clipping and water
(the 64-lane ones of "What is still missing"), none of the shadow's. The RTX 5070 tree on
the same save draws the shadows smooth, with its two-lanes-per-host-lane translation
(`fold.rs`) and with it off (`DARNER_WAVE_FOLDED=0`; runs darner-ours-fold and
darner-ours-nofold, 22–35 fps; its saves copied aside and put back byte for byte), so
the fold is not what it does differently. Its findings name "square holes and dashed
edges in shadows" from pixel shaders' quad reads on helper lanes, and this tree has the
same `quad_read`; it also gives every multi-wave group a thread ticket where this tree
gives one only to 2-D groups with LDS to spare. Not followed further. The candidates
left: the screen-space shadow programs in this tree's idiom forms
(`shadowmask:CS_DilateDenoiseInfo`, local waves) and the cascade classification and
tiled rendering programs (`cascadeshadows_*`, "without skips").

Next for speed: the RTX 5070 tree's 33–36 fps on the same design: its thread that asks
the write watch ahead of the title (`heap_twin::ahead`), and its descriptor heaps'
syncs (`DARNER_HEAP_SYNC_FIRST`, `DARNER_SYNC_FINE`: those are of descriptor records,
not of the twin); and Fast's CPU-side switches one by one on top of nv-64k.

## What the tree already had for 32-lane cards

More than the plan this work started from assumed. Present before this work:

- the host's widest wave is read when the device is made, and is part of the shader
  cache's key with the view heap's limit and the RDNA switch, so an NVIDIA card's
  translations never mix with an AMD card's;
- a console wave64 compute program in host waves of 32: each half on its own where its
  cross-lane code stays in a half, two host waves that exchange through shared memory
  where it does not, and after those the forms `emit` tries in turn (without early-outs,
  without skips, each host wave as its own where that is exact, then approximate);
  `MUD_WAVE_WHY=1` says why a program keeps 64 lanes;
- `MUD_GROUP_SYNC` (which group barriers wait), `MUD_LDS_BOUNDS`, `MUD_LDS_FIRST_INIT`;
- view indices clamped to a null slot on a heap capped at 1,000,000 views, the dynamic
  slots taken out of the title's on such a heap;
- `MUD_D3D12_DEBUG`, `MUD_D3D12_DRED`, `MUD_D3D12_ADAPTER`, the launcher's choice of
  DLSS or FSR 3.1 by the card's maker, and the DLSS module (its files are NVIDIA's and
  are not here);
- memory amounts fitted to the card and the RAM (`MUD_FIT`).

Not in the tree (names as other trees of this family spell them, without our prefix,
since no code here reads them): `PIPELINE_WAIT_ONCE`, `GUARD_PIPELINE_COMPILER`,
`NAN_SCRUB`, `WATER_LIGHT`, `BVH_MISS`, `EXACT_WAVES`, `WAVE_LDS_LOOSE`, `LDS_DISJOINT`,
`RAM_TRIM_MB`, `DLSS_PRESET`, `REFLEX`. A refused pipeline needs no guard here: the
driver survives its own fault and answers with a code, and a refused pipeline's draws
are dropped at once, not waited for.

Where the plan was wrong for this tree:

- `mudskipper.toml` takes paths only; output size, upscaler and frame generation are
  launcher choices or settings;
- 0x8007000E was not memory and not a size limit: it was the invalid modules above;
- `MUD_DYNAMIC_SLOTS` is not read on a capped heap (the pool is 2^18 slots there), and
  no log of these runs shows a draw refused for want of a slot;
- the page file was already fixed at 80 GB.

## What is still missing

1. **27 compute programs keep 64-lane waves and are refused** (0x80070057; the debug
   layer: "Shader wants wave lane count of 64 but maximum wave lane count for device is
   32"). All have shared memory read and written in one lane-branch region; most also
   count lanes (`v_mbcnt`), read a lane (`v_readlane`) or use a mask as a number. They
   are not run, so what they do is missing:
   `GpuParticleEmit` (7: particles emitted from models), `GpuParticleUpdate:CS_Visibility`,
   `shadowmask` hair shadow masks (2), `vfx_proj_decal_trail` (9: liquid and decal trails),
   `vfx_triangleClip` (3), `water_shading:CS_TransmissionVolumetrics` (5: light through
   water). With `MUD_WAVE_WIDE=1` 21 of them are made (not the 6 whose thread groups are
   128, 512 or 1024), but that form puts group barriers inside branches and loops and
   once hung a card (docs/README-fxceless.md), and it would also move every program
   that is approximate today onto itself. It is not chosen. These need translator work
   and a look in play, one family at a time.
2. **`weatherParticle:CS_BeginUpdate` (7f61193d2c0e5f22)**: a valid module of 32-lane
   waves on which NVIDIA's compiler still faults, under every switch tried. It has an
   atomic add on shared memory; not narrowed further. Rain and snow particles are
   likely not updated.
3. **The frame rate** (above).
4. **DLSS in play.** The module is here (`mudskipper-hle`'s `dlss`, written against
   Streamline 2.14.16) and, since 2026-12-05, so are the files on this PC: copied from
   the owner's own Streamline SDK 2.14.16 (all signed by NVIDIA; `nvngx_dlss.dll`
   310.9.16) into `dlss` beside `mudskipper.exe`, by hand this once and from the
   launcher from now on (Game & Tools, "Add DLSS files"; nothing is downloaded and
   nothing of NVIDIA's is in the repository). The launcher's "Upscaled by" says DLSS
   without "(files missing)". Not yet seen in a play run.
5. **Frame generation by DLSS (DLSS-G) is not implemented.** Frame generation on an
   NVIDIA card is Mudskipper's own (the game's motion vectors) paced by FSR's
   frame-generation swap chain, which runs on NVIDIA cards too; the user asked for
   NVIDIA's own (2026-12-05). What it takes, as Streamline 2.14 has it: the swap chain
   made through Streamline's proxied DXGI factory (`slUpgradeInterface`) instead of
   FFX's (`framegen::Swap::create`) or DXGI's, so DLSS-G can hook `Present`; the
   `sl.dlss_g.dll` and `sl.pcl.dll` features loaded (the files are in the folder
   already); per frame the depth, motion vectors, HUD-less colour and UI colour
   tagged, the camera constants set (the title gives no matrices: a perspective is
   made, as for DLSS Super Resolution), `slDLSSGSetOptions` and the PCL markers
   (simulation, render submit, present) each frame; and the overlay drawn after
   generation, as FFX does for us. An NVIDIA-only path beside the FFX one; the AMD
   path untouched. A few hundred lines and several play runs to settle.

## That an AMD card's shaders are unchanged

`mudskipper translate <a package archive> --list` prints a hash of every emitted module. Run
as for an AMD RDNA card (`MUD_HOST_WAVE=64`, `MUD_HOST_RDNA=1`, `MUD_VIEW_LIMIT=2097151`;
with `MUD_HOST_RDNA=1` nothing is chosen for the PC's own card), the list of the
untouched source and the list of this build are the same file byte for byte
(`amd-mode-translations-baseline.txt` beside the baseline; twice the same before the
work, so the list is reproducible). Checked again after the processor detection
(build of 05:27): the same SHA-256 (`58FDCEFC…52BD4A`) once its one new log line, "the
PC as found", is taken out.

It does not cover the raw twins of buffer views an AMD card's heap has (the command has
no setting for them); no code of theirs was touched either.

## The NVIDIA picture whole by default (2026-12-05, 09:48 build)

What draws whole on the RTX 5070 Ti (driver 616.92): the title's 32-bit graphics
memory in place (renderer port 1, `MUD_PORT_CONSTANTS=1`, the launcher's and
`play.ps1`'s fast set) and a mesh program's quads as lane reads
(`MUD_MESH_QUAD_OPS=0`, `mudskipper_gpu::maker::NVIDIA`). What came out in shards:
the host's quad reads in mesh programs; the title's memory on copies
(`MUD_PORT_CONSTANTS=0`); and every form of a card-memory twin of that memory tried
(`MUD_PORT_TWIN=1`, `crate::port::twin`: changed words sent, whole blocks, 4 KiB parts,
fills from the twin, what shaders wrote read back about once a frame and merged by
4 KiB part and by 64-byte line; runs port-twin-1, -whole, -fills, -parts, -back,
-back-fills, -back-lines, 10-17 fps, cars, characters and roads in shards each time).
The twin stayed in the tree, off, for later work. (Superseded at 11:40, see "The
bisection" above: the exact twin without the Fast choice draws whole at 13-14 fps and
is now an NVIDIA card's default; every twin run of this paragraph had Fast.)

Held by two tests: `maker`'s `only_an_nvidia_card_is_given_settings` and the launcher's
`an_nvidia_card_draws_whole_by_default` (at 09:48: `MUD_PORT_CONSTANTS=1`,
`MUD_MESH_QUAD_OPS=0`, no twin; since 11:40: the twin, `MUD_TITLE_CBV_ALIGN=256`, no Fast).
The game folder's exe before this build (06:29, without the quad fix):
`mudskipper.exe.before-nvidia-whole-picture-20261205-0949`. The AMD-mode list of this
build: the baseline's 52,402 lines, identical, once "the PC as found" is taken out.
Cost: in place the card reads that memory across the bus, 4-5 fps at 2560x1440 on this
card; the speed is later work. With the launcher's "Fast" off an NVIDIA card runs on
copies, which tear.

## Round 2, Stage A baselines (2026-12-05, from 17:55)

Plan section 9 columns. The build for all of these is the release exe of 16:05 (SHA-256
`D7B72EE3…68BDE37`, the same as the game folder's and the AMD build folder's), with the
NVIDIA card's own defaults and no switch changed. Unattended: `scripts/play.ps1` from the
run tool `%LOCALAPPDATA%\mudskipper\nvidia-port\tools\auto-run-out.ps1`, with real Enter key
presses (A on the stand-in pad) at 20-90 s to get past the title's first screens. 330 s a
run. The figures cover the frames in the world after its first 60 s (rule: the first minute
after a load is discarded), from the run's F2 recording (`MUD_REC_AUTO=1`) and its log.

The scene is **S0, the save's own spot**: Key Lento, in the pickup at a street junction,
then on foot by the stilt houses over the water (S6's houses) as the presses move the
player. It is not yet one of S1-S6 by route.

"Rendered" is the title's own frames (the recording's frame lines); "presented" is the
frames shown, frame generation's included. Every target is on rendered frames.

| Run | Build · switch changed | Scene · render → output · upscaler/mode · FG · RT | Rendered fps median / 1% / 0.1% · presented fps | Frame time p50 / p95 / p99 / max (ms) · frames over 33 / 50 / 66 ms | CPU-bound % · GPU busy % | Submit thread (median ms a frame) | VRAM use / target / budget · windows refused · non-local | Commit · hard faults/s · PCIe MB/frame | Pipelines made in play · device removed | Checklist · notes |
|---|---|---|---|---|---|---|---|---|---|---|
| r2-a7-lfl-rtoff, -rton, -play-rtoff (17:55-18:03) | 16:05 release · none | S0 · not reached | not measured | – | – | – | – | – | – · 0 | The release build does not read `MUD_KEYS` (diagnostics only), so the runs stood at the title's "ACCOUNT PICKER (Y) / PLAYER (A)" screen until stopped. The driver now sends real key presses. |
| r2b-a7-lfl-rtoff | 16:05 release · none | S0 · 1920×1080 → 3840×2160 · FSR 3.1.6 Performance (`-Fsr3 performance`) · FG on (Mudskipper's, FSR swap chain) · RT off | **13.4** / 6.0 / 3.2 · 26.4 | 74.6 / 98.9 / 130.1 / 447 · 2676 / 2624 / 2443 of 2676 | not split yet (B1); CPU 70 % · GPU 91 % | 28.8 (card 67.0) | 12.4 / 12.3 / 14.5 GB · not counted in this tree (P row 2) · 4.2 → 4.8 GB | 55.7 GiB left · – · – (B3) | 17 · 0 | Not checked against AMD yet. Clouds banded into blocks, dark square patches in shadow (shot-240). 3 water programs refused (5dc3b259…, 6f225b64…, 926c46ba…). 1 table refused for want of dynamic slots, its draw dropped. 57 HITCH lines. 1 budget change. |
| r2b-a7-lfl-rton | 16:05 release · RT on (`-RayTracing`) | S0 · 1920×1080 → 3840×2160 · FSR 3.1.6 Performance · FG on (Mudskipper's) · RT on | **9.0** / 3.3 / 2.1 · 17.6 | 111.6 / 139.1 / 230.0 / 484 · all 1827 over 50; 1820 over 66 | CPU 56 % · GPU 93 % | 32.4 (card 102.6) | 13.9 / 12.7 / 14.9 GB (over its target) · – · 4.4 → 5.3 GB | 52.4 GiB left · – · – | 7 · 0 | Shadows in large stair-stepped blocks on the ground, the car and the player (shot-180). **931 budget changes** from Windows (14.3-14.9 GB, several a second): at the card's limit. 38 HITCH lines. |
| r2b-a7-fsrq-1440-rtoff (run folder r2b-a7-play-rtoff) | 16:05 release · none | S0 · 1706×960 → 2560×1440 · FSR 3.1.6 Quality (`-Fsr3 quality`) · FG on (Mudskipper's) · RT off | **14.6** / 7.5 / 4.3 · 29.0 | 68.3 / 87.8 / 111.3 / 392 · 3048 / 2998 / 1899 of 3050 | CPU 62 % · GPU 87 % | 25.2 (card 60.0) | 12.0 / 12.3 / 14.5 GB · – · 3.4 → 3.7 GB | 57.9 GiB left · – · – | 5 · 0 | Meant as the DLSS play setting. DLSS was not used: "sl.interposer.dll, sl.common.dll, sl.dlss.dll, nvngx_dlss.dll not in the folder", because the run's exe is in `target\release` and the DLSS files are beside the game folder's. FSR upscaled instead. 1180 HITCH lines (50 ms or more and 1.6 times typical). Kept as an FSR Quality row. |
| r2b-diag-lfl-rtoff-fgoff (diagnostic, 18:30) | 16:05 release · frame generation off (against r2b-a7-lfl-rtoff) | S0 · 1920×1080 → 3840×2160 · FSR 3.1.6 Performance · **FG off** · RT off | **14.3** (log lines, every 5 s; p10 13.6, min 12.7) · same (no generation). Run 1 by the same measure: 12.6 (p10 11.0, min 8.4) | no recording: `MUD_REC_AUTO=1` made none in this run without frame generation (it starts at the first frame through the recorder's frame hook; not looked into further) | – · – | – | 12.1 / 12.5 / 14.8 GB · – · 3.4 GB | – | – · 0 | Diagnostic only, for your note on frame generation: Mudskipper's own frame generation costs about 12 % of the rendered rate (14.3 → 12.6). The blocky clouds, the dithered blocks on window frames and the colour banding are **there without frame generation** too (shot-090, shot-241), so they do not come from it alone. Same 3 refused water programs; 1 budget change. |
| r2b-a7-play-dlss-rtoff (18:45) | 16:05 release · none (the launcher's play setting: `MUD_FSR_4K=ultra_quality`, `MUD_DLSS=1`, `MUD_DLSS_DIR` = the game folder's `dlss`) | S0 · 1920×1080 → 2560×1440 · DLSS Super Resolution Quality (Streamline 2.14.16) · FG on (Mudskipper's, FSR 3.1.6 swap chain, HUD-less) · RT off | **12.4** (log lines; p10 11.3, min 10.7, max 14.3) · not recorded | log line median 80.7 ms; no recording (none started) | – · log: GPU 22.5 ms, preparing 36.7 ms, copying back 29.7 ms a frame (medians) | – | 12.1 / 12.2 / 14.4 GB · – · 3.7 GB | – | – · 0 | DLSS ran ("NVIDIA Streamline's DLSS Super Resolution upscales in place of FSR"). Streamline: "Ignoring plugin 'sl.dlss_g' … not requested by the host". Same 3 refused water programs; 369 draws dropped a frame without a host pipeline (median); 3 budget changes. |
| r2b-a7-play-dlss-rton (18:52) | 16:05 release · RT on (`-RayTracing`), against r2b-a7-play-dlss-rtoff | S0 · 1920×1080 → 2560×1440 · DLSS SR Quality · FG on (Mudskipper's) · RT on | **10.8** (log lines; p10 10.2, min 9.6, max 12.2) · not recorded | log line median 92.9 ms | – · log: GPU 34.0 ms, preparing 48.7 ms, copying back 23.9 ms | – | 12.5 / 12.5 / 14.7 GB · – · 4.1 GB | – | – · 0 | 0 draws dropped a frame (RT's builder runs), so the 314-394 dropped in the RT-off runs are the builder's own. 2 budget changes (against 931 at 3840×2160 output). Same 3 refused water programs. By the same log measure the AMD-like RT-on run (r2b-a7-lfl-rton) is 8.8 (p10 7.9, min 2.6). |
| r2b-a7-play-dlss-rtoff/-rton, first launch (18:37-18:41, folders `*-badargs`) | – | – | not run | – | – | – | – | – | – | `play.ps1 -Fsr4K ultra_quality` fails its parameter check (`quality`, `balanced`, `performance` only), so no game started. Two queued shells from before a session restart also ran the same step at the same time. Re-run with `-Fsr4K quality` and `MUD_FSR_4K=ultra_quality` in `-More` (applied after the presets), as the launcher sets it. |

CNF/Cmac on this PC (A6), first attempt, `r2-a6-cmac` (18:25-18:30): the release package
as its own `bin\launch.ps1` starts it (60 fps cap from `options.ini`, its own `cache\` and
`data\`), with `CMAC_PERF_OVERLAY=1` and a pad script (`CMAC_INPUT_SCRIPT`, A every 10 s from
20 s). Its log: "Build unknown (b99f876b…)", every import bound ("0 missing"), "DLSS: NGX core
… preset M", "frame generation by DLSS available: at most 3 generated to each frame of the
title (4x)", "frame generation off at the start". First run, so it compiled its pipelines:
51,239 of 60,623 in the first 90 s, then about 1.5 a second (about 100 minutes left). The
title stayed on its "ACCOUNT PICKER (Y) / PLAYER (A)" screen through 13 scripted A presses:
cmac holds the title at its menu until the compile queue is empty (`pipeline/make.rs`,
`holding_input`). **It ended itself at 18:29:39, out of memory**:
`ptxas fatal : Memory allocation failure` (twice), `host pipeline: refused error=Not enough
memory resources are available to complete this operation. (0x8007000E) shaders=[compute
a41f0b553a07e79d]` (and 693d1d787d4a22eb), `memory allocation of 1572864 bytes failed`.
Windows (System log, event 2004, 18:29:24): "a low virtual memory condition … cmac.exe
consumed 97501249536 bytes". The PC's commit limit is 111 GB (31 GB RAM + the 80 GB page
file); cmac holds about 62 GB from its start, and its 12 pipeline workers (three quarters
of the 16 logical cores, `worker_count()`; no switch) compiling the largest compute programs
at once took it the rest of the way. This session's own process went down with it.

Second attempt, `r2-a6-cmac-2` (18:41-18:44): real Enter presses instead of the pad
script, from the first attempt's cache (53,375 files). Same end after 3.5 minutes: `memory
allocation of 4456464 bytes failed`; Windows, 18:44:31: "cmac.exe (1824) consumed
100590157824 bytes". The session went down again. **No further cmac runs**: each takes the
PC to its commit limit, and RustRover is open on it. cmac's first compile on this PC needs a
larger page file (yours to set), or cmac built with fewer workers. Its cache now holds
52,117 of the 60,623 pipelines.

The same measure for every run (the game log's 5-second lines in the world, the first minute
left out), rendered fps median: FSR Quality 1706×960 → 2560×1440 14.7; FSR Performance
1920×1080 → 3840×2160 12.6 (frame generation off: 14.3); DLSS Quality 1920×1080 → 2560×1440
12.4. The render size moves the rate little, so pixels are not what bounds these frames.

With RT off, the rendered rate is about half of the 30 fps target. The card is busy 87-93 %
of each frame, just under section 8's 95 % line for a GPU-bound frame, so B1 and B2 must split
the frame before E picks a lever. Its time a frame (60-103 ms) is mostly the title's compute
(A2: compute 43-47 ms, mesh 17-22 ms), and the frames also wait on title memory read through
the bus (A2: 45-75 ms a frame).

## Round 2, Stage E: Darner's speed on this card (2026-12-05, from 19:40)

The Darner-derived engine's reference run at the same save (17:4x, the play log `…-2628.log`,
its switches in that log's first line) rendered about 31 fps with 18 ms preparing, 1.2 ms
waiting for the card and 8 ms copying back; Mudskipper at S0 rendered 11-12 with 33-41 ms
preparing, 20-30 ms on the card and 28-30 ms copying back. Of Darner's 113 switches, 54 have
no Mudskipper counterpart; the copy-back ones were taken first. Every run below restores the
S0 save (`restore-s0.ps1`, SARC0015 v945) first, then plays with the launcher's play setting
(`-Fsr4K quality -FrameGen`, `MUD_FSR_4K=ultra_quality`, `MUD_DLSS=1`), DLSS SR Quality
1920×1080 → 2560×1440, Mudskipper's frame generation on, RT off; figures are the game log's
5-second lines in the world with the first minute left out (`log-row.ps1`).

The S0 save does not give the same path every run: in e0 the character stayed in the yard; in
e1 and e2 the game went on into a mission and drove at night (heavier: streaming while
driving). So e1 against e0 understates the change; e1 and e2 took the same route and compare.

| Run | Build · switch changed | Scene · render → output · upscaler/mode · FG · RT | Rendered fps median / 1% / 0.1% · presented fps | Frame time p50 / p95 / p99 / max (ms) · frames over 33 / 50 / 66 ms | CPU-bound % · GPU busy % | Submit thread (median ms a frame) | VRAM use / target / budget · windows refused · non-local | Commit · hard faults/s · PCIe MB/frame | Pipelines made in play · device removed | Checklist · notes |
|---|---|---|---|---|---|---|---|---|---|---|
| r2-e0-base (19:47) | 19:3x release (P1 sources + `nv` module, all NVIDIA-only switches off) · none | S0, stayed in the yard · 1920×1080 → 2560×1440 · DLSS SR Quality · FG on (Mudskipper's) · RT off | **11.4** (log lines; p10 10.2, min 9.5, max 12.6) · not recorded | log line median 88.0 ms | – · log: on the GPU 30.6, preparing 33.8, copying back 32.1 ms | – | 12.2 / 12.4 / 14.5 GB · – · 3.8 GB | – | – · 0 | Picture as before. 3 refused programs (the two water-light programs Darner leaves out, and 926c46bab3b86bd6); 317 draws dropped a frame (median), RT's builder. |
| r2-e1-wcnoback (19:54) | same exe · `MUD_NV_WC_NO_BACK=1` (Darner's `WC_NO_BACK`, min 1024 KB), against e0 | S0, went on to a mission: drove at night · same | **12.2** (p10 9.5, min 7.5, max 15.9) | 83.4 ms | – · GPU 39.2, preparing 30.1, copying back **12.6** ms | – | 12.4 / 12.4 / 14.5 GB · – · 4.6 GB | – | – · 0 | Copy-back 32.1 → 12.6 ms. Still one settle a frame: 46.7 ms waiting for the card, "title memory read … by a fill of upload memory". No stretched or exploding skin or clothes in the 11 shots; a cutscene at 300 s shows heavy banding in the trees (the colour defect on the user's list; e0 never reached that cutscene, so whether this switch plays a part is not known from it). |
| r2-e2-wcnoback-card64 (20:01) | same exe · + `MUD_CARD_BUFFERS_MIN_KB=64` (Darner's `CARD_BUFFERS_MIN_KB=64`), against e1 | S0, the same mission route as e1 | **22.0** (p10 16.1, min 3.6, max 39.9) | 46.1 ms | – · GPU 0.0, preparing 29.8, copying back 8.5 ms | – | 12.3 / 12.4 / 14.5 GB · – · 4.0 GB | – | – · 0 | **0 settles a frame** (was 1, 46.7 ms): the fill's source is now a copy on the card. The shots (60-300 s, driving at night) are whole: no tearing or shattering, which 64 KB card copies without WC_NO_BACK gave in 2 of 4 runs at 13:50. Darner's pair, together: 11.4-12.2 → 22.0. |
| r2-e3-wcnoback-card64-all (20:08) | same exe · + `MUD_CARD_ALL=1` (Darner's `CARD_ALL=1`), against e2 | S0, went on to the mission, then on foot into a shop | **22.7** (p10 17.7, min 15.5, max 31.7) | 44.1 ms | – · GPU 0.0, preparing 30.4, copying back 8.7 ms | – | 12.4 / 12.4 / 14.6 GB · – · 4.7 GB | – | – · 0 | 0.1 settles a frame (1.0 ms). Whole picture through 330 s (night driving, the shop's lit interior). Against e2 within the spread of one run, so not taken into the base: chain 5's base is e2's pair. |

"GPU 0.0" in e2 and e3: the log's GPU figure is the wait for the card in settles, and there were
none. The rendered rate is now bound by preparing (about 30 ms a frame on the submitting
thread), not by the card.

### Chain 5 (from 20:18): base = e2's pair (MUD_NV_WC_NO_BACK=1, MUD_CARD_BUFFERS_MIN_KB=64)

| Run | Build · switch changed | Scene · render → output · upscaler/mode · FG · RT | Rendered fps median / 1% / 0.1% · presented fps | Frame time p50 / p95 / p99 / max (ms) · frames over 33 / 50 / 66 ms | CPU-bound % · GPU busy % | Submit thread (median ms a frame) | VRAM use / target / budget · windows refused · non-local | Commit · hard faults/s · PCIe MB/frame | Pipelines made in play · device removed | Checklist · notes |
|---|---|---|---|---|---|---|---|---|---|---|
| r2-f0-base (20:18) | same exe · none (the base) | S0, into the world, driving · 1920×1080 → 2560×1440 · DLSS SR Quality · FG on (Mudskipper's) · RT off | **24.8** (p10 18.5, min 14.5, max 38.1) | 40.3 ms | – · GPU 0.1, preparing 30.3, copying back 7.4 ms | – | 12.3 / 12.4 / 14.6 GB · – · 4.4 GB | – | – · 0 | Base for the chain. 262 draws dropped a frame "without a host pipeline (0 being made)": never-made pipelines, not compile waits (see cmac-friend-log-learnings.md). Up to 477 texture slots at once showing the grey stand-in, the longest 35 s. |
| r2-f3-noncoherent (20:25) | same exe · + MUD_NV_NONCOHERENT_NO_BACK=1 | – | **not run**: "no game window within 120 s", no game output at all | – | – | – | – | – | – | Started 10 s after f0's game was force-closed; a start-up collision, not a result. To be run again. |
| r2-f7-lazy64 (20:27) | same exe · + MUD_NV_LAZY_COMPARE_MB=64 | S0, same route · same | **22.9** (p10 18.9, min 12.4, max 33.9) | 43.7 ms | – · GPU 0.1, preparing 32.0, copying back 7.5 ms | – | 13.6 / 12.7 / 14.9 GB · – · 4.9 GB | – | – · 0 | No gain against f0 (within one run's spread, slightly lower); 15 budget changes against f0's 1. Not taken. |
| r2-f1-darnerlight (20:34) | same exe · + `MUD_NV_LIGHTING=darner` (Darner's lighting, port defaults: ambient 0.8, air 1) | S0, a different route (on foot, then driving a side street at night) · same | 26.8 (p10 17.9, min 13.5, max 40.7): **not comparable**: frame generation went off at 51 s (`menu: MUD_FSR_FRAMEGEN = 0`, the overlay menu opened during the scripted keys) | 37.9 ms | – · GPU 0.0, preparing 27.8, copying back 6.2 ms | – | 12.1 / 12.2 / 14.4 GB · – · 4.4 GB | – | – · 0 | Picture: night scenes lifted with a teal cast and flat, posterised patches on the road and the leaves (shot-120). The Darner engine's own run at this save (r2-darner-ref-s0) is dark and natural with warm lamps, so the port alone does not give Darner's look. Darner ran with its whole set (lighting plus both shaders left out, NaN scrub, lift 0.03, `NO_NEUTRAL=2`); chain 6 runs that set together (r2-g4) and the lighting alone again with frame generation kept on (r2-g5). The menu's saved switches are now reset before each run.
| r2-f2-defrag-out (20:41) | same exe · + `MUD_NV_LEAVE_OUT=02384a60fda6f2d0` (the compute shader running in cmac's card removal) | S0; the route went another way (indoors, then a daytime street) · same | 24.5 (p10 19.8, min 17.0, max 36.9) | 41.0 ms | – · GPU 0.0, preparing 29.1, copying back 7.4 ms | 315 a frame (ray-tracing builder) | 12.6 / 12.3 / 14.4 GB · – · 4.1 GB | 39 | – · 0 | No gain over f0 (24.8). No removal, but f0 had none either. **Picture (daytime, shot-210)**: posterised colour in steps all over: the sky's clouds in hard bands ("blocky clouds"), a white shirt in stepped shades. It shows without Darner's lighting, so it is not the lighting. Cause found in Darner's notes: pipelines with static samplers loaded from the library can read through another run's samplers on NVIDIA, so the final composite reads its colour-grading tables unfiltered. Ported as `MUD_NV_SAMPLER_ORDER` (`nv/static_samplers.rs`); measured in chain 6. |
| r2-f4-lift003 (20:48) | same exe · + `MUD_NV_SHADOW_LIFT=0.03` | S0, another route · same | 27.5 (p10 22.6, min 18.4, max 34.4) | 36.5 ms | – · GPU 0.0, preparing 27.1, copying back 6.8 ms | 195 | 12.4 / 12.3 / 14.4 GB · – · 4.2 GB | 8 | – · 0 | **The lift never acted**: it lives in the two-plane composer (as in Darner), and no run here presents two planes (no "Darner's shadow lift" line in the log). The higher rate is the route's (scenes differ from run to run at this save: single runs vary by about ±10%). |

### Chain 6 (21:15-22:24): base = e2's pair; DLSS frame generation through NGX, the sampler order, lighting

Steady rate is the window title's fps from 120 s to the end (one sample each 30 s), the S0 save, 1920x1080 to
2560x1440, frame generation on.

| Run | Switch against the base | Steady fps (min-max) | Notes |
|---|---|---|---|
| r2-s1w-samplers-first | `MUD_NV_NGX=0`; the sampler order's first run | 16.3 (4-33) | Lists the static samplers; pipelines with them made outside the library (warm-up run) |
| r2-s2w-samplers-store | `MUD_NV_NGX=0`; 600 s | 20.4 (3-32) | 21 samplers primed; 1,000 pipelines stored under their places, none outside: the colour fix acts as designed |
| r2-g2-ngx-off | `MUD_NV_NGX=0` (Streamline SR, Mudskipper's frame generation) | **30.4** (27-33) | Fastest |
| r2-g0-dlssg | none (NGX DLSS SR and DLSS frame generation 2x) | 26.3 (22-31) | The user's rule: DLSS frame generation on NVIDIA |
| r2-g1-ngx-ownfg | `MUD_NV_DLSSG=0` | ~23 (17-28) | One loading-screen sample (282 fps, 185 draws) left out |
| r2-g3-rt | ray tracing on | 20.3 (19-22) | About 6 fps for ray tracing |
| r2-f3b-noncoherent | `MUD_NV_NONCOHERENT_NO_BACK=1` | 21.0 (15-25) | **Device removed** (`0x887A0004`, "submissions sent ahead"): stays off |
| r2-g5-darnerlight | `MUD_NV_LIGHTING=darner` | **28.9** (21-32) | No cost against g0; picture whole (shot-330: the lit deck at night) |
| r2-g4-darnerset | Darner's whole lighting set | not run | Skipped at the user's request to finish sooner; a picture check only |

Taken as NVIDIA defaults (`crates/mudskipper-gpu/src/maker.rs`): `MUD_NV_WC_NO_BACK=1`,
`MUD_CARD_BUFFERS_MIN_KB=64` and `MUD_NV_LIGHTING=darner`. NGX DLSS-G stays the default (the user's rule),
though Mudskipper's own frame generation rendered 4 fps more. Since 21:10 cmac is the NVIDIA engine; these are
Mudskipper's defaults where it plays on NVIDIA (`MUD_NV_ENGINE=mudskipper`, or no cmac found).