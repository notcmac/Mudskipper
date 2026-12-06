# NVIDIA path and Darner's lighting: the port plan

Written 2026-12-05 on the NVIDIA test PC: GeForce RTX 5070 Ti 16 GB (driver
616.92), Ryzen 7 9800X3D (8 cores, 16 threads), 32 GB RAM, Windows 11 build
26300, a 1440p 143 Hz monitor. **This is a plan. Nothing in it is built yet.**
Where it disagrees with the earlier plan documents in
`%USERPROFILE%\Desktop\pdf`, this one is newer and measured on this PC. It
builds on `docs/foxhound-comparison.md`, which compared this tree with the
fork Darner stands on.

**Switch names.** A switch this plan proposes is written without its `MUD_`
prefix (`DWORD_VIEWS`, `CARD_SETTINGS`, `LIGHTING`) until code reads it, as
the repository's switch test (`xtask/src/switches.rs`) requires. `DARNER_*`
names are Darner's own.

---

## 1. The request and the rules

What the user asked for (2026-12-05):

- One build for AMD and NVIDIA cards. The launcher recognises the PC and
  starts the AMD way or the NVIDIA way: FSR on AMD, DLSS on NVIDIA.
- First, the game runs on NVIDIA as it does on AMD. The scrambled geometry
  and broken culling seen on the RTX 5070 Ti are resolved. The target is
  AMD's picture quality ("near perfect textures") at 30 to 45 fps without
  hitches.
- Darner (`%USERPROFILE%\Desktop\nvidia_support_and_lighting`) is the
  starting point for NVIDIA. **Only its lighting is taken.** Everything else
  of Darner stays behind. Once in, the lighting is never changed or removed
  unless the user asks.
- The work goes into this tree. The user calls the exe in the game folder
  (`D:\<game folder>\mudskipper.exe`) the most up to date one.
  The message wrote `mudskipper.exe~`; no file of that name exists, so this
  plan takes it to mean `mudskipper.exe`.

The rules every step keeps:

1. **AMD and Intel do not change.** Every NVIDIA change sits behind a gate
   that is closed on an AMD or Intel PC (section 5.2), and each phase proves
   it (section 5.3).
2. **From Darner, only lighting code is copied** (section 4). The rest of
   Darner is read to understand a fault, never copied. Where that leaves a
   large job, the plan asks first (decision D1, section 7).
3. **Local only.** No git, no GitHub, nothing downloaded without asking.
4. **Nothing game-derived in the repository.** Shader lists, captures and
   screenshots stay under `%LOCALAPPDATA%\mudskipper\nvidia-port`.
5. **No personal names or addresses** in code, documents or notes.
6. **Licences.** Darner and Mudskipper are both GPL-3.0-or-later. Ported
   files keep Darner's credits, including the light estimate's own credits
   to beloooo's and avatarmanz's forks, and say where they came from.

---

## 2. Where things stand

### 2.1 The source, the exe and the files

| What | State on 2026-12-05 at 07:40 |
|---|---|
| This tree | Byte-identical to the untouched baseline `%LOCALAPPDATA%\mudskipper\nvidia-port\source-baseline-2026-12-05.zip` (all 388 files). It was replaced at 07:15. None of the earlier NVIDIA work of that morning is in it. |
| `mudskipper.exe` in the game folder | Built at 06:29 from that earlier work: card and processor detection, NVIDIA-only start settings, E-cores never used on an AMD processor, the launcher's redesign, the DLSS files copied beside the program. It does **not** have the view fix of section 3.1. |
| Earlier exes in the game folder | `mudskipper.exe.before-nvidia-port-20261205-0041` and `mudskipper.exe.before-launcher-20261205-0526`. |
| `dlss\` beside the exe | NVIDIA Streamline 2.14.16: `sl.interposer`, `sl.common`, `sl.dlss`, `sl.dlss_g`, `sl.reflex`, `sl.pcl`, `nvngx_dlss`, `nvngx_dlssg`, and their licences. The same files as Darner's `nvidia-sdk\Streamline\bin\x64`. |
| Earlier work's record | The session record Claude Code keeps under `%USERPROFILE%\.claude\projects` holds every edit of that morning. Phase 0 re-applies them from it. |
| Reference lists (game-derived) | `%LOCALAPPDATA%\mudskipper\nvidia-port\`: the AMD-mode list (`amd-mode-translations-baseline.txt`, SHA-256 starts `58FDCEFC`), the 32-lane list and per-program wave forms made for this plan (`*-2026-12-05.*`), and the tools. |
| `%USERPROFILE%\Desktop\info\plan-1440p-memory.pdf` | "The 1440p FPS issue (card memory and the bus)", made at 06:49. Not read for this plan: there is no PDF reader on this PC. |

### 2.2 What this tree already has for NVIDIA

- **Card detection** in the launcher: `Maker::of_this_pc` in
  `apps/mudskipper/src/launcher/choices.rs`. PCI vendor `0x10de` with "RTX"
  in the name is `NvidiaRtx`, `0x1002` is `Amd`, anything else is `Other`.
  The processor's maker is not detected (Phase 0 adds it back).
- **DLSS Super Resolution** (`MUD_DLSS`,
  `crates/mudskipper-hle/src/modules/dlss.rs`) through Streamline without
  hooks. It takes over FSR's upscaling, from the same inputs, so it runs
  only when the PC FSR upscaler runs. On this 16 GB card the launcher
  defaults to FSR Balanced with DLSS on. Files come from `MUD_DLSS_DIR`,
  else `dlss` beside the program.
- **FSR 3.1 and FSR 4** upscaling (`MUD_FSR_VERSION`) and **FSR frame
  generation** (`MUD_FSR_FRAMEGEN`, `crates/mudskipper-gpu/src/framegen.rs`).
- **32-lane forms in the translator** for console 64-lane compute programs
  (`emit_with_retries` and `widen` in `crates/mudskipper-shader/src/emit/mod.rs`),
  some exact and some approximate (section 3.2).
- **The 1,000,000-view cap** of NVIDIA's view heaps is handled: view
  indices are clamped to a null slot, and there are no raw twins.

Missing: DLSS frame generation and Reflex, the processor's maker, the NVIDIA
start profile, the NVIDIA geometry fixes, exact 32-lane translation, and
Darner's lighting.

### 2.3 Measured on this PC

Frame lines from the layer's own logs. A Darner-derived build (Darner's code
under another name, version of 2026-12-04) was run on this PC from 02:32 to
02:49, Series X profile, DLSS from 1706x960 to 2560x1440. Its log is in
`%LOCALAPPDATA%\darner\logs`.

| Run on this PC | fps median (10th percentile) | GPU wait, ms median | Preparing, ms median | Draws a frame, median |
|---|---|---|---|---|
| Darner-derived build, 02:32 | 27.5 (20.6) | 1.3 | 16.3 | 6,790 |
| Mudskipper, 04:12 | 2.0 (1.8) | 104.6 | 14.7 | 6,371 |
| Mudskipper, 06:34 | 2.5 (2.4) | 72.1 | 12.6 | 6,200 |

The CPU's share (preparing) is about the same in both. **Mudskipper's
frames wait 70 to 105 ms on the card**; Darner's wait about 1 ms. Finding
that card time is Phase 4, and part of it may be the faults below.

---

## 3. Why the game breaks on NVIDIA

### 3.1 Views off their element read stale copies (geometry, culling)

On AMD every buffer view of the title's heap has a raw twin: a 2^22-view
heap holds them. A shader that reads a buffer as raw bytes from an offset
that is not a multiple of 16 reads the twin. NVIDIA caps view heaps at
1,000,000, so there are no twins (`raw_twins=false` in every NVIDIA log),
and D3D12 refuses a raw view that does not start on 16 bytes. Such a view
was served from a copy of its own bytes (`shadow::exact`), refreshed from
title memory. That copy never sees what a shader wrote through another view
of the same bytes in the same frame.

- Before the fix, on NVIDIA: **2,910.8 such views asked for per frame, 710
  copies made per frame**.
- The fix of the morning (`DWORD_VIEWS`, NVIDIA only): a raw view that
  starts on 4 bytes but not 16 is made as a structured view of 4-byte
  elements over the same buffer, in place. A card test on the RTX 5070 Ti
  with the debug layer on read and wrote the same bytes as a raw view, with
  no view errors.
- With it (run of 07:12): **1.5 asked for per frame, 0.8 copies**.
- **Not yet seen in the world.** That run reached the world for about ten
  seconds before its window was closed at 07:13:15 (exit code 0), and its
  screenshots show loading art only.

Darner fixes the same fault another way: it widens the view down to the 16
bytes below and tells the translated shader the remainder
(`descriptor/host/viewstart.rs`, `emit/lower/viewstart.rs`). That changes
the translator. The host-only fix above leaves every translation as it was.

**This is the strongest candidate for the scrambled vertices and culling.**
Vertex data that skinning or culling compute writes, then a mesh program
reads through an unaligned view, came from a copy made before the write.

### 3.2 64-lane programs on a 32-lane card (lighting, shadows, effects)

The console runs compute programs in waves of 64 lanes. NVIDIA runs waves
of 32 and refuses `WaveSize(64)` (0x80070057). The translator tries other
forms. For this plan every compute program was translated alone as for a
32-lane card (`MUD_HOST_WAVE=32`, `MUD_WAVE_WHY=1`, `MUD_TRANSLATE_ONLY` per
program, with the 06:29 exe and its NVIDIA settings).

| Outcome on a 32-lane card | Programs |
|---|---|
| An exact 32-lane form | 168 |
| **An APPROXIMATE form**: each half-wave computes its own result | **35** |
| **Still needs 64 lanes**, so the card refuses it and its dispatches are dropped | **27** |

The approximate programs are mostly lighting: light clustering
(`tiled_lighting:CS_ClusterLightsWorldSpace*`), the irradiance cache,
indirect-diffuse fallbacks, shadow masks and shadow rays, the reflection
denoisers' temporal resolves, and `shader_binning_utils:CS_GenerateShaderBinOffsets`.
Darner's own notes say what that form does to the last two: it "breaks
cross-half prefix sums, LDS reductions, and lane-63 broadcasts".

The refused programs are effects: the triangle clip and its heap
defragmentation, particle emitters and particle visibility, decal trails,
hair shadow masks, and water transmission. Missing, they leave effects out
but do not break the world. Appendix B lists the categories; the full list
is in `%LOCALAPPDATA%\mudskipper\nvidia-port\wave64-forms-32lane-2026-12-05.csv`.

Darner translates most of these exactly:

- it folds each host lane over two console lanes (`darner-shader/src/fold.rs`);
- it checks each fold against a CPU model of the console's 64-lane wave
  (`oracle64.rs`);
- it splits shared memory between the two host waves where that is proven
  safe (`emit/lds.rs`);
- it widens single-wave groups safely, and widens a list of named scene
  programs.

Foxhound's earlier 32-lane fixes (water tiles, cloud squares, particle
emitters, the loop-stall check) were left out of this tree on purpose,
because they do nothing on a 64-lane AMD card (`docs/foxhound-comparison.md`).
On NVIDIA they matter.

**This is the main reason lighting looks wrong on NVIDIA**, and the reason
Darner's lighting cannot look like Darner's on approximate translations
(section 4.4).

### 3.3 Per-draw descriptor slots run out (missing draws)

Per-draw tables take "dynamic" slots from the same view heap as the title.
AMD's uncapped heap gives up to 1,048,576 of them. NVIDIA's capped heap gives
262,144 (`DYNAMIC` in `descriptor/host.rs`), leaving the title 737,855.

- The 07:12 NVIDIA run logged "no free dynamic descriptor slots" for a table
  of 135, and dropped that draw.
- Darner raised the number to 393,216 after see-through patches and a
  ghosted picture as an area streamed in.
- **That number does not fit here.** In six NVIDIA logs on this PC the title
  wrote views up to slot 736,799. 16% of the logged writes were above
  606,783, which 393,216 dynamic slots would leave for the title.

So this tree needs its own answer on capped heaps (Phase 1.2).

### 3.4 Card time (speed)

Frames wait 70 to 105 ms on the card where the Darner-derived build waits 1
ms (section 2.3). The cause is not known. Candidates:

- the per-view copies of 3.1, which the fix removes;
- forms that put group barriers in loops;
- the approximate forms of 3.2;
- mesh programs, which run 128 lanes with no wave size;
- memory over the card's budget: the amounts were tuned on a 24 GB card and
  are scaled for this 16 GB one (`fit.rs`);
- pipelines being compiled during the frame.

It is measured before anything is changed (Phase 4.1).

### 3.5 Smaller items

- **Late writes.** Darner saw skinned characters and a boat throw stretched
  triangles a few times a second in cutscenes, from pages the title writes
  after a submission was sent (`DARNER_CARD_STEPS_LEARN`, off by default
  there).
- **A window's reach.** Darner lets a read without a stated size reach 2 MB
  past its 4 MB cell (`DARNER_WINDOW_REACH_KB`). Too short, vehicle bodies
  drew triangles to their origin.
- **Sending changed words only** (`MUD_SEND_CHANGED`) stays off. Darner saw
  exploded geometry with its own version on.
- **Compiler crashes.** With `MUD_FAULT_NOTES_LATE=0`, the 59 ray-walking
  programs that crash NVIDIA's compiler become valid.
  `weatherParticle:CS_BeginUpdate` still crashes it.

### 3.6 DLSS is not the cause

DLSS only replaces the upscale at the end of the frame. The stretched
triangles are already in the picture before it, and the user's screenshot
of 05:59 was taken with FSR. DLSS is still part of the NVIDIA path (Phase 5).

---

## 4. Darner's lighting

### 4.1 What it is

Darner's lighting replaces the light the game's ray tracing would give,
with ray tracing off. Its defaults are set by `apps/darner/src/play.rs`
(`SETTINGS`).

| Darner switch (darner.exe default) | What it does | Kind | Mudskipper today | Port |
|---|---|---|---|---|
| `DARNER_AMBIENT` (0.8) | Light estimate: after `CS_ScreenProbes_TemporalResolve` the diffuse light is raised to an estimate made from the frame's own screen light, and bounded by a multiple of it | Host pass (`ambient.rs`) | Its own estimate, which has grown further (`MUD_AMBIENT`: raise and bound by the title's typical light, reflection stand-ins, our own indirect light) | Yes, as the NVIDIA path's |
| `DARNER_AMBIENT_AIR` (1) | Fog cap: bounds the air's light by the light around | Host pass | `MUD_AMBIENT_AIR`, bounded differently | Yes |
| `DARNER_AMBIENT_SPECULAR` (off), `_ALPHA`, `_BOUND` | Reflection estimate after `CS_RayMiss` | Host pass | `MUD_REFLECT_STANDIN` and its family | Yes, off (D5) |
| `DARNER_PROBE_NEUTRAL` (off; the menu's ON is 0.3) | Plain gray light where the estimate finds none | Host pass | None | Yes |
| `DARNER_AMBIENT_CHROMA_SCRUB` (off) | Removes green and cyan specks that stale probes leave on foliage | Host pass | None | Yes |
| `DARNER_AMBIENT_HOLD`, `_ONCE`, `_SHADE`, `_RT`, `_ASIDE` | A room's slow average, one bounce, crease shading, a band with ray tracing on, shaders built aside | Host pass | Partly (`MUD_AMBIENT_SHADE`, an RT hold of its own) | Yes |
| `DARNER_MIRROR_AMBIENT` (1) | Mirrors get the light around them | Host pass (`mirror.rs`) | None | Yes |
| `DARNER_SHADOW_LIFT` (0, live) | Gray shadow lift: brightens the darkest pixels before the HUD | Present pass (`compose.rs`) | None | Yes (the lift only; Darner's HDR10 output is display, not lighting) |
| `DARNER_WATER_LIGHT` (off) | Runs the two tiled water transmission programs | Pass choice | Both are refused on NVIDIA today (3.2) | Yes |
| `DARNER_BVH_MISS` (1) | Rays miss unbuilt structures (no purple plants) | Translator (`emit/intersect.rs`) | None | Yes, gated (4.3) |
| `DARNER_SHADOW_RAYS_LIT`, `DARNER_BVH_NO_HIT` (off) | Shadow rays and node tests without structures | Translator | None | Yes, off |
| `DARNER_NAN_SCRUB` (1) | NaN and infinity in written colours become 0 (no black blobs) | Translator (`emit/lower.rs`) | None | Yes, gated |
| `DARNER_ACTIVATE_RAYS`, `DARNER_RAYMISS_KEEP`, `DARNER_RT_RESOLVE`, `DARNER_RT_SKIP_DEAD` | Which ray passes run with ray tracing off | Pass choices | Its own choices (`MUD_LEAVE_OUT`, `draw.rs`) | Yes, as the NVIDIA path's |
| `DARNER_LEAVE_OUT` (face relocation and heat haze) | Two passes left out | Pass choice | `MUD_LEAVE_OUT` exists; heat haze runs | D3 |
| F1 LIGHTING page and presets | The rows above in the menu | Menu (`host/menu.rs`) | Its own F1 rows | Yes |

### 4.2 What stays mudskipper's on the AMD path

Mudskipper's own lighting stays exactly as it is on AMD and Intel:

- the estimate bounded and raised by the title's typical light;
- the reflection stand-ins by kind (glass, water, ray misses, rooms);
- our own indirect light (`MUD_OUR_LIGHT`);
- the ray-tracing hold;
- the light-probe diagnostics.

Darner's lighting does not replace them in the code. It runs beside them
as a second lighting path.

### 4.3 How it comes in

1. **A module of its own.** `crates/mudskipper-gpu/src/darner_light/` holds
   `estimate.rs` (from Darner's `ambient.rs`), `mirror.rs` and `lift.rs`
   (the shadow lift from Darner's `compose.rs`). Each file's header names
   Darner, the original credits, and the date and source of the port.
2. **One switch picks the lighting** (proposed `LIGHTING`: `mudskipper` or
   `darner`, read once at start).
   - The launcher sets `darner` on the NVIDIA path.
   - Unset means `mudskipper`, so AMD and Intel run as today.
   - With `darner`, mudskipper's estimate, our light and the reflection
     stand-ins do not run, because both lightings hook the same title
     programs. Mudskipper's `ambient::on()` answers false.
3. **Darner's switches keep their own words** behind our prefix, so they
   never collide with mudskipper's lighting switches. For example Darner's
   `DARNER_AMBIENT_AIR` is read as our prefix followed by `DARNER_AMBIENT_AIR`.
4. **One hook point.** Mudskipper's `draw.rs` already calls `ambient::after`
   at the same programs Darner hooks. A single dispatch there calls one
   lighting or the other. Darner's mirror roles (`Part::Mask`, `Part::Sky`)
   are added to `pipeline.rs` beside mudskipper's roles, and are read only
   on the Darner path.
5. **Root places are re-derived, not copied.** Darner's places are for
   Darner's translator. Darner reads depth at root place (0, 464), and
   mudskipper's translation of the same program puts it at (0, 688). Each
   of Darner's places (`LIGHT`, `DEPTH`, `RADIANCE`, `AIR`, `ALPHA`,
   `MISS_LIGHT`, `MISS_DEPTH`, the mirror's) is found again in this
   translator's output for the same program, using `MUD_EMIT_DUMP` and
   `mudskipper shader-info --disasm`. Each is then proven with a read-back
   test on the card.
6. **Translator parts are gated and keyed.** Rays missing unbuilt
   structures, shadow rays and the NaN scrub change translations only with
   `LIGHTING=darner`, and that switch is part of the shader cache key.
   Without it every translation is byte-identical, so the AMD list does not
   move.
7. **Menu and launcher.** An F1 LIGHTING (DARNER) page with Darner's rows
   (light estimate, gray shadow lift live, neutral probe light, reflection
   estimate, fog cap, water light, face relocation and heat haze), shown
   only on the Darner path. A Lighting row in the launcher.
8. **Kept as it is.**
   - The module head says it is the user's chosen lighting, not to be
     changed or removed unless the user asks.
   - A test pins `darner` as the NVIDIA path's default.
   - A memory note keeps the rule for later sessions.

### 4.4 What it depends on

- **Exact 32-lane translation of the lighting programs** (3.2, Phase 2).
  Darner's lighting looks right on NVIDIA partly because Darner's
  translator gets the probes, light clusters and shadow masks right. Put on
  top of approximate translations, it will not match. This is why decision
  D1 matters.
- Ray tracing off, as in Darner by default. Mudskipper's builder is off too.
- The game's graphics levels at the console's own, as in both trees today.

---

## 5. Two ways to play, kept apart

### 5.1 Detection

The launcher reads the card of the most memory:

- vendor `0x10de` with "RTX" in the name is the **NVIDIA path**;
- vendor `0x1002` is the **AMD path**;
- anything else gets the AMD path's defaults with FSR 3.1.

The processor's maker, read with CPUID, decides the E-core rule (Phase 0).
The launcher's home screen and its output file say what was found and which
path runs.

### 5.2 The gates

| Gate | Why it is closed on AMD and Intel | What it carries |
|---|---|---|
| The host's widest wave is 32 (`host_max_wave() == 32`) | AMD cards report 64 | 32-lane translator forms (Phase 2) |
| The host view heap is capped at 1,000,000 | AMD heaps take 2^22 views | The view fix and the slot answer (Phase 1) |
| The NVIDIA start settings, set only for vendor `0x10de` (`CARD_SETTINGS=0` turns them off) | A vendor check | `MUD_FAULT_NOTES_LATE=0`, `DWORD_VIEWS=1`, `LIGHTING=darner` and later switches |
| The launcher's `for_maker(Maker::NvidiaRtx)` | A maker check | DLSS, DLSS frame generation, Reflex, the lighting row |
| Streamline loaded only on an RTX card with its files present | `dlss.rs` checks | DLSS, frame generation, Reflex |

### 5.3 Proving AMD unchanged

This PC has no AMD card, so the proof is mostly static. A run on an AMD PC
by the user ends it. In every phase:

1. **The AMD translations are identical.** The AMD-mode list
   (Appendix C) has the same SHA-256 as the baseline's, `58FDCEFCâ€¦`.
2. **The launcher's AMD choices are identical.** A test pins
   `Choices::for_pc(.., Maker::Amd)` and its settings to the baseline's
   values.
3. **Nothing is set at start on an AMD card.** The start settings' log line
   says "none" without an NVIDIA card. A test covers this.
4. **Every change is behind a gate.** The source is compared with the
   baseline zip, and each changed line is checked against a gate in 5.2.
5. **The user plays on an AMD PC** before a build replaces the AMD players'
   exe.

---

## 6. The phases

Sizes: S is hours, M a day or two, L several days. The order is the order of
work. Phase 4.1, the measurement, is cheap and is done during Phase 1.

### Phase 0: restore the groundwork and take a baseline (M)

AMD: no change.

0.1 **Re-apply the morning's work** from the session record, file by file,
and compare each file with the baseline zip afterwards:
- card and processor detection: `crates/mudskipper-gpu/src/maker.rs`, the
  NVIDIA start settings list, `CARD_SETTINGS`;
- the E-core rule for AMD processors (`cores.rs`, the launcher,
  `scripts/play.ps1`);
- the launcher's redesign: the logo on the exe, the launcher and the game
  window; the home screen with detected hardware on the left and current
  settings on the right; the settings tabs' overlapping text fixed; the
  DLSS files button. Also the DLSS files copied beside the program,
  `apps/mudskipper/build.rs` and the two asset-policy exceptions for the
  icon;
- the view fix of 3.1 (`DWORD_VIEWS`) and its card test.

The 06:29 exe the user calls the most up to date was built from all of
these except the view fix.

0.2 Build release and diag, run the workspace tests, and run the AMD proof
(5.3, items 1 to 4).

0.3 **Baseline on NVIDIA.**
- One scripted run (`%LOCALAPPDATA%\mudskipper\nvidia-port\tools\auto-run.ps1`)
  to the opening rooms and to the docks of the user's screenshot.
- Keep the frame lines and screenshots.
- Take a one-frame capture in the world (`MUD_RECORD`, `MUD_RECORD_FRAMES=1`).

**Done when** the new exe behaves as the 06:29 exe plus the view fix, and
the AMD proof passes.

### Phase 1: geometry and culling right on NVIDIA (M to L)

1.1 **See the view fix in the world.**
- Screenshots at the docks and in the opening rooms, compared with the
  05:59 screenshot.
- A/B in one session with `DWORD_VIEWS=0`.

1.2 **Per-draw slots on the capped heap.**
- Measure the refused tables per frame in the busiest places.
- Answer in this tree's own way, on capped heaps only:
  - take per-draw slots from title slot ranges that no record store has
    written (the title's stores are already followed, `MUD_PORT_DESCRIPTORS`);
  - reuse an identical table within a frame;
  - give a list's slots back as soon as its submission has run.
- Uncapped (AMD) sizing keeps its tests unchanged.

1.3 **If stretched triangles remain:**
- capture the frame where they show and replay it (`mudskipper replay`,
  `docs/replay.md`) to find the draw and the buffer its vertices came from;
- then check late writes and a window's reach (3.5). Darner's notes say
  where to look; the fix is written here, not copied.

1.4 **Culling.**
- Compare draws per frame at the same place with the Darner-derived
  build's log (median 6,790), and with an AMD run if the user has one.
- The GPU culling programs translate exactly already (3.2). If the counts
  are far apart, capture both and compare.

**Done when:**
- the docks and the opening rooms show no stretched triangles and no
  missing objects;
- no draw is dropped for slots in a ten-minute run;
- the user confirms by eye.

### Phase 2: exact 32-lane translation (L; decision D1)

2.1 **The 35 approximate programs to exact forms.** Order:
1. shader-bin offsets;
2. light clustering;
3. the irradiance cache;
4. shadow masks;
5. the rest.

The forms are folding, a CPU check against the console's 64-lane result,
and safe widening of single-wave groups. They are ported from Darner if D1
allows, or written here on the same idea.

2.2 **The 27 refused programs**, with the same forms: triangle clip, particle
emitters and visibility, decal trails, hair shadow masks, water transmission.

2.3 **Compiler crashes.** Set `MUD_FAULT_NOTES_LATE=0` on NVIDIA.
`weatherParticle:CS_BeginUpdate` stays refused until its crash is
understood.

**Gate:** all of it only when the host's widest wave is 32. AMD
translations stay identical, by the AMD list.

**Tests:** for each form, a CPU check against the 64-lane result and a card
test on the RTX 5070 Ti.

**Done when:**
- the 32-lane census (Appendix C) shows no approximate program;
- every refused program is listed with its reason;
- a capture shows the lighting programs' outputs right.

### Phase 3: Darner's lighting (L)

The design is section 4.3.

3.1 Port `ambient.rs`, `mirror.rs` and the shadow lift into
`darner_light/`, with their headers and Darner's unit tests.

3.2 Re-derive every root place for this translator, each proven by a
read-back test.

3.3 Add the single lighting dispatch in `draw.rs` and the mirror roles in
`pipeline.rs`.

3.4 Port the translator parts (rays miss, shadow rays, NaN scrub), gated by
`LIGHTING=darner` and part of the cache key.

3.5 Port the pass choices: ray activation, RayMiss, resolves, water light.
The leave-outs follow D3.

3.6 Add the F1 LIGHTING (DARNER) page, the live shadow lift and the
launcher's Lighting row.

3.7 **Test** with screenshots at fixed places:
- the Darner path against mudskipper's lighting on NVIDIA;
- against the Darner-derived build at the same places;
- the user's eye.

**Done when** the NVIDIA path looks like the Darner-derived build at the
same places, the AMD path is unchanged, and the lighting is protected
(4.3, item 8).

### Phase 4: speed, 30 to 45 fps without hitches (L)

4.1 **Measure first.** Capture a frame in the world on NVIDIA and replay
it: `mudskipper replay <capture> --awake --loops 9 --timing detailed --top 40`
(`docs/card-time.md`). Name the programs that take the 70 to 105 ms.

4.2 Work through the candidates of 3.4 in the order the measurement gives.
Each change is NVIDIA-gated, with an A/B recording at the same place.

4.3 **DLSS.** DLSS Quality at 1440p (render 1706x960, as the Darner-derived
build ran) against FSR, for speed and texture sharpness.

4.4 **Hitches.**
- Warm the pipeline cache once the translator settles (`mudskipper warm`).
- Count frames over 50 ms on a ten-minute route.
- Check the card's memory against the budget on this 16 GB card, since the
  AMD tuning was done on 24 GB.

**Done when, on a fixed route:**
- median of 30 fps or more;
- 1% low of 24 or more;
- at most one frame over 50 ms a minute.

Results are reported against the Darner-derived build's 27.5 median here.

### Phase 5: DLSS frame generation and Reflex (M to L; NVIDIA only)

5.1 Extend `dlss.rs` and the presenter. This is our own code: Darner's
`streamline.rs` is read for the order of calls only.
- Streamline's proxies for the direct queue and the swap chain, with manual
  hooking as today.
- Per-present tags: depth, motion vectors and the picture without the HUD.
- Frame constants, and Reflex's latency markers (`sl.reflex`, `sl.pcl`),
  on while frame generation is on.

5.2 **Rollout.** 2x on RTX 40 and 50 first; more than 2x on RTX 50 after
that works. RTX 20 and 30 cards keep FSR frame generation.

5.3 **Choice.** FSR frame generation stays the AMD path's. On the NVIDIA
path the launcher picks DLSS frame generation where the card has it.

5.4 The files are already in `dlss\` beside the exe (2.1).

**Done when:**
- twice the frames are shown;
- the HUD is not doubled;
- a host list never fails to close in 30 minutes.

### Phase 6: the launcher, two ways to play (S to M)

- **Home** says which path runs and why:
  - NVIDIA: DLSS, DLSS frame generation, Darner's lighting, the NVIDIA start
    settings;
  - AMD: FSR 4, FSR frame generation, mudskipper's lighting, as today.
- **Rows** for lighting and frame generation type, shown only where they apply.
- **Tests** pin both paths' choices, and the AMD one to the baseline's.

### Phase 7: hand-over (S)

- `README.md`, a run log and this plan updated with the results.
- Memory notes updated.
- The exe deployed to the game folder after a timestamped backup of the one
  there.

---

## 7. Decisions for the user

| # | Question | Why it matters | Recommendation |
|---|---|---|---|
| D1 | May Darner's 32-lane translator work (`fold.rs`, `oracle64.rs`, `emit/lds.rs`, the safe widening) be ported? The request says lighting only. | It is the largest single piece of NVIDIA correctness, and the lighting's look depends on it (4.4). Written here from scratch it is the longest phase. | Allow it, gated to 32-lane hosts, with Darner's credits. |
| D2 | Is Darner's lighting for NVIDIA only, or also an opt-in on AMD (off by default)? | The AMD rule. | NVIDIA only by default; an AMD opt-in only if asked. |
| D3 | On the Darner path, leave out the heat-haze pass as Darner does? | Leaving it out was found here to cause the taser's full-screen rainbow bands (`docs/foxhound-comparison.md`). The face-relocation program is refused on NVIDIA anyway. | Run heat haze; leave the choice in the F1 page. |
| D4 | Re-apply the morning's work (Phase 0.1) to this tree? | The deployed exe has it and the source does not. | Yes. |
| D5 | Keep Darner's reflection estimate off by default? | Darner turned it off for green and purple vehicles. | Keep it off, as Darner ships it. |

---

## 8. Risks

- **Darner's lighting meets another translator.** Root places, formats and
  the order of passes can differ. Every place is proven by a read-back
  test before use (4.3, item 5).
- **Folded programs cost card time.** Each host lane does two lanes' work.
  Phase 4 measures it.
- **AMD cannot be played on this PC.** The AMD proof is static until the
  user plays on an AMD PC.
- **Slot changes touch code AMD also runs.** They stay inside the
  capped-heap branch, and the uncapped tests stay unchanged.
- **A 16 GB card against a 24 GB tuning.** Texture parity with the AMD
  reference card is limited by memory. Phase 4.4 reports what is lost.
- **Game files that change** (a different dump or update) move hashes and
  root places. The census and the read-back tests catch that.

---

## 9. Tests and acceptance

| Check | Where | Pass |
|---|---|---|
| AMD translations | Appendix C | SHA-256 equal to the baseline's |
| Launcher AMD choices | `cargo test -p mudskipper` | equal to the baseline's |
| Workspace tests | `cargo test --workspace` | all pass |
| Card tests on the RTX 5070 Ti | the view fix, read-backs of Darner's places, folded forms | pass with the debug layer on |
| 32-lane census | Appendix C | 0 approximate; refused programs listed |
| Geometry | screenshots at the docks and in the opening rooms | no stretched triangles; user's eye |
| Lighting | screenshots against the Darner-derived build | alike; user's eye |
| Speed | a ten-minute route | median (words left out)‰¥ 24, â‰¤ 1 frame over 50 ms a minute |
| Frame generation | a 30-minute run | 2x shown, no list failures |

---

## 10. What to expect

These are judgments from the measurements above.

| Outcome | Likelihood |
|---|---|
| Geometry right on NVIDIA after Phases 0 and 1 | High (about 75%). The two measured faults, 3.1 and 3.3, explain most of what the screenshot shows. |
| Lighting that matches Darner's, if D1 is allowed | About 70% |
| Lighting that matches Darner's, if D1 is not allowed | About 40% |
| 30 fps median in the opening rooms with DLSS, after Phase 4 | About 65%. A Darner-derived build reached 27.5 on this PC. |
| 30 to 45 real fps in the open world without hitches | About 30%. Darner itself reports 16 to 18 fps at native 1440p on its city route. |
| 45 fps or more shown with DLSS frame generation | About 70%, at the cost of a little input delay |

---

## Appendix A: Darner's lighting files and where they go

| Darner file | What of it | Destination here |
|---|---|---|
| `crates/darner-gpu/src/ambient.rs` (86 KB) | All: estimate, fog cap, reflection estimate, probe neutral, chroma scrub, hold, one bounce, RT band | `crates/mudskipper-gpu/src/darner_light/estimate.rs` |
| `crates/darner-gpu/src/mirror.rs` (16 KB) | All | `darner_light/mirror.rs` |
| `crates/darner-gpu/src/compose.rs` | The shadow lift only | `darner_light/lift.rs`, called from the present pass |
| `crates/darner-gpu/src/draw.rs` | The calls around `ambient::` and `mirror::` | The one dispatch in this tree's `draw.rs` |
| `crates/darner-gpu/src/pipeline.rs` | The `ambient` and `mirror` role fields | This tree's `pipeline.rs` |
| `crates/darner-gpu/src/pipeline/make.rs` | Water light, ray activation, RT resolves and dead passes | The NVIDIA path's pass choices (`host/costs.rs`, `draw.rs`) |
| `crates/darner-shader/src/emit/intersect.rs` | Rays miss, shadow rays, no hit | `crates/mudskipper-shader/src/emit/intersect.rs`, gated |
| `crates/darner-shader/src/emit/lower.rs` | The NaN scrub | `emit/lower.rs`, gated |
| `crates/darner-gpu/src/shader_cache.rs` | Cache keys of the above | `crates/mudskipper-gpu/src/shader_cache.rs` |
| `crates/darner-gpu/src/host/menu.rs` | The LIGHTING page's rows | `crates/mudskipper-gpu/src/overlay/ui.rs` |
| `apps/darner/src/play.rs` | The lighting defaults | The NVIDIA start settings and the launcher |

---

## Appendix B: 64-lane compute programs on a 32-lane card

Measured 2026-12-05 with the 06:29 exe. Groups of the title's programs, by
their names' first part:

| Outcome | Programs | Groups |
|---|---|---|
| Approximate | 35 | shadow masks and shadow rays (7), denoiser temporal resolves (4), scattering and transmittance (4), lens flares (4), indirect diffuse fallbacks (3), irradiance cache (3), light clustering (2), particle light atlas (2), decal resolves (2), shader-bin offsets (1), fire resolve (1), sky probe and volumetrics resolves (2) |
| Refused (64 lanes) | 27 | decal trails (9), particle emitters (7), water transmission (5), triangle clip (3), hair shadow masks (2), particle visibility (1) |
| Exact | 168 | |

The full list with hashes is outside the repository:
`%LOCALAPPDATA%\mudskipper\nvidia-port\wave64-forms-32lane-2026-12-05.csv`.

---

## Appendix C: commands

The AMD proof. The list's SHA-256 must equal
`amd-mode-translations-baseline.txt`'s:

```powershell
$env:MUD_HOST_WAVE = '64'; $env:MUD_HOST_RDNA = '1'; $env:MUD_VIEW_LIMIT = '2097151'
target\release\mudskipper.exe translate D:\<game folder>\a package archive --list > amd-list.txt
Get-FileHash amd-list.txt -Algorithm SHA256
```

The 32-lane census, and its per-program wave forms (about 5 minutes, 12 at
a time):

```powershell
$env:MUD_HOST_WAVE = '32'; $env:MUD_WAVE_WHY = '1'
target\release\mudskipper.exe translate D:\<game folder>\a package archive --list > nvidia-list.txt 2> wave-why.txt
powershell -File "$env:LOCALAPPDATA\mudskipper\nvidia-port\tools\wave64-per-program.ps1" -Hashes cs-hashes.txt -Out per -Parallel 12
```

A capture and its timing (diag build; `docs/replay.md`, `docs/card-time.md`):

```powershell
scripts\play.ps1 -More @{ MUD_RECORD = 'D:\mudskipper-captures'; MUD_RECORD_FRAMES = '1' }
mudskipper replay <capture> --awake --loops 9 --timing detailed --top 40
```
