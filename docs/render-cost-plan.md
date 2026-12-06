# Rendering cost plan: indirect lighting, scene geometry, shadows

Written 2026-12-02 at the user's request: investigate three of the game's rendering stages one by one, find exactly what makes each cost what it does, and plan how to cut their card time **while keeping or improving the picture**. The user's list:

1. Indirect lighting (screen probes, light cache, final gather): ~5.7 ms.
2. Scene geometry (mesh shaders drawing into the G-buffer): ~4–5 ms.
3. Shadows (cascaded shadow maps): ~1.7 ms.

The user also said the lighting quality is already poor, and that a complete rewrite or replacement is welcome where the present approach is inefficient.

Nothing here is built yet. This plan follows on from docs/gpu-plan.md (whose items are built, measured or set aside), docs/card-time.md and docs/perf-plan.md.

**Where the findings come from:**
- the recorder (card timestamps per program);
- mudskipper's own code: the translator, the runtime and the stand-in lighting;
- the earlier docs.

The game's own shader files are not read, and nothing here needs them.

---

## 1. The numbers this starts from

Recording 2026-12-02 19:05 (a heavy street, card measured in 29 windows of two seconds), and 11:45 (a lighter scene, 31 windows), per frame:

| | 19:05 | 11:45 |
|---|---:|---:|
| Card busy | 33.2 ms | 28.8 ms |
| The game's commands | 25.6 ms | 21.3 ms |
| of them: ordinary draws / mesh draws / compute | 2.2 / 11.0 / 12.4 | 2.1 / 7.1 / 12.1 |
| **Indirect lighting** (the programs below) | **4.6** (families: 3.1 + 2.6 = 5.7 with smaller ones) | **4.9** |
| **Scene geometry** (mesh programs into the G-buffer, top list only) | **6.4** | **4.0** |
| **Shadows** (the four cascade programs) | **1.7** | **1.1** |

**How the recorder books time (`host/costs.rs` 8–14, 699–753), which matters for everything below:**
- A command's time runs from the end of what ran before it to its own end.
- So a draw that follows a full wait also carries the card refilling after that wait. The wait can be one of our argument-clamp passes, one of the game's barriers, one of our state changes, or a list's start.
- The waits themselves go to BETWEEN and the clamp passes to OURS, but the refill after them lands on the next program.
- About 1,000 such cold starts happen a frame: ~170 clamp passes, ~584 game barriers, ~148 points of our state changes, ~225 list starts.
- card-time.md (line 106) measured the refill: leaving out the clamps saved 1.96 ms against 1.26 ms for the passes themselves.
- Part of every per-program number here is therefore ours, not the program's. Step R0 splits it out.

---

## 2. Ground rules

- **One switch per change.** `off` is the old behaviour. Live in F1 wherever the change allows, so the `]` timed test can turn it off and on in one recording.
- **The picture stays the same or gets better.**
  - Translator changes must be exact: the same values.
  - Runtime changes must give the same frames.
  - The lighting replacement (section 3.5) is the one deliberate picture change. It is built off by default, compared against the title's lighting in the same recording, and only made the default if the user judges it better.
- **Translator changes re-translate every shader (one long load), and the shader cache keys on them.** They are grouped into one re-translation (R2).
- **Each build is checked with a recording.** Same spot within a recording (the `]` test alternates), card measuring on.
  - Translator changes cannot be turned on and off live. They are judged per program, per draw or dispatch (µs a command), against R0's recording.
- **Working names.** Switch names below are working names, without the `MUD_` prefix until the code reads them.

---

## 3. Indirect lighting (~5.7 ms)

### 3.1 What runs

| Program | Dispatches | ms a frame (19:05 / 11:45) | Console instructions, by class |
|---|---:|---:|---|
| `CS_Gather_Classified_18` | 1 | 1.50 / 1.12 | 2,959: vector 71% (legacy products 18%, transcendental 3.3%), scalar memory 11%, scalar 16% |
| `CS_ScreenProbes_ActivateRays` | 1 | 1.19 / 1.14 | 66,501: **scalar 79%**, vector 15%, buffer 3% |
| `CS_GenerateShaderBinOffsets` | 7 | 0.99 / 0.87 | 276: vector 59% (**cross-lane 10.9%**), scalar 33% |
| `CS_Gather_Classified_2` | 1 | 0.54 / 1.33 | the same 2,959 (one program, another tile class) |
| `CS_FinalGather_0_1_1_0` | 1 | 0.22 / 0.20 | |
| `CS_ScreenProbes_TemporalResolve_ReflectiveCaustics` | 1 | 0.07 / 0.20 | |
| the 13 trace programs (all rays miss) | 17 | ~0.12 (card-time.md 122–141) | |
| ours: stand-in lighting and reflections | 12 | 0.41 | |

### 3.2 What makes it cost this much

**1. Not the rays (certain).**
- Without ray tracing every ray misses at the first node. The 13 trace programs take 0.12 ms together, and leaving them out saves at most 0.35 ms (card-time.md 122–141).

**2. `ActivateRays`: data-driven, scalar-heavy (certain, plus inferred).**
- One dispatch of 3,600 groups of 32 threads. It reads ~30 buffers and loops over counts it reads from them.
- Its time follows its data (card-time.md 237–249):
  - 0.12 ms when its list ran alone in a replay;
  - 0.73 ms in a first pass;
  - 23–25 ms in a replay whose memory had spilled;
  - unchanged with every loop cut at 1,024 iterations (`MUD_SHADER_LOOP_LIMIT`).
- In the game it is a steady 1.1–1.2 ms.
- **What our translation adds to scalar code:**
  - **SGPRs are not kept as scalars** (certain). Every console register is an `i32` value with nothing marking it as wave-uniform (`lower.rs` 3–7), so the card's compiler must work uniformity out again.
  - **Joins can lose uniformity.** Where a path never wrote a value, `0` is fed in at the join (`lower.rs` 12739–12743). After a branch the lanes may not all take, that can make the joined value per-lane (inferred).
  - **Guarded writes.** Every vector write under a lane guard becomes `select(guard, new, old)`, so the old value stays live (`lower.rs` 5794–5810).
  - **Scalar loads from heap-picked buffers** are two dependent loads: the strides table, then the data (`lower.rs` 8612–8675, 10135–10191).
  - **Wave size.** A console wave64 compute program with no cross-lane code gets no `WaveSize` (`lower.rs` 2591–2593). If the driver runs it at wave32, each scalar instruction is issued twice per 64 console lanes (inferred).
- With 79% of the program scalar, these are the likely costs. Which ones apply is unproven: no register, spill or wave-size figures for our DXIL are read anywhere yet.
- The data it loops over may be degenerate when every ray misses (inferred).

**3. `GenerateShaderBinOffsets`: a small scan our translation makes dearer (certain mechanism, inferred size).**
- 276 instructions, 7 dispatches of ~0.14 ms each, one after another with waits between.
- DPP outside whole-wave sections becomes a computed source lane (5–8 integer ops), `WaveReadLaneAt` and selects (`valu.rs` 72–200). `v_mbcnt` is ~9 ops (`valu.rs` 2476–2524).
- If the program has atomics, its group barriers keep a device-wide fence (`lower.rs` 1464–1491).
- By its name, it sorts rays by the shader of what they hit, which is nothing when every ray misses (inferred). Most of the bins it builds are then empty.

**4. `Gather_Classified_*`: ALU work, and its family is not proven (certain, plus unknown).**
- **Legacy products** (18% of its vector instructions; `lower.rs` 5277–5343, `opt.rs` 598–665):
  - each one left with its zero test costs a compare and a select more than a product;
  - `LEGACY_MUL=data` with B3's ranges removes some, not all.
- **Scalar memory** (11%):
  - a dynamic-offset `s_buffer_load` is one `cbufferLoadLegacy` per dword, plus ~8 ops of shifts, compares and selects (`lower.rs` 9298–9322);
  - an x16 load is 16 such loads.
- **Classes:** `_2` swings 0.5–1.3 ms between scenes, so its dispatch is likely sized by how many tiles fall in its class (inferred).
- **Which family it belongs to is unknown.**
  - The recorder counts it under "final gather and raymarched local lights" only because of its name (`host/costs.rs` 782–796).
  - If it shades local lights directly, ~2 ms of the 5.7 ms is not indirect light, and a replacement of the indirect chain would leave it in place. R0's READS line decides.

**5. Our own stand-in (certain).**
- **Cost:** 0.41 ms a frame, plus a UAV barrier after each step (`ambient.rs` 3336–3372).
- **Where it runs:** after the title's dispatches, through `ambient::after` (`ambient.rs` 3451; called at `draw.rs` 4422–4428, 6720–6726).
- **What it reads:** the title's descriptors in place (`draw.rs` 4458–4787).
- **Picture problem:** it rebuilds normals from depth (`normal_at`, `ambient.rs` 1001). It never reads the G-buffer's normals or albedo. That rebuild is where the crease shading came from (triangles standing out on clothing).

**6. Nothing can leave out or replace a title pass in a release build (certain).**
- `MUD_SKIP_PIPELINES` (by shader hash) exists only in diagnostics builds (`pipeline.rs` 640–662).
- Otherwise we can only overwrite after a pass.
- Programs get a role by name at load (`ambient.rs` 220–259, kept at `pipeline.rs` 129). `ActivateRays`, `GenerateShaderBinOffsets`, `FinalGather` and `Gather_Classified` have none.

### 3.3 Is it unnecessarily expensive?

**Yes, for this machine.**
- The chain is built around ray tracing. Without it, its front end (deciding which probes get rays, binning them by hit shader, the traces) prepares rays that all miss. The result is the sky's light with screen-space help.
- About 2.2–2.5 ms a frame (`ActivateRays`, `GenerateShaderBinOffsets`, traces, binning, `RayMiss`) goes to that.
- Our stand-in then spends 0.41 ms correcting the outcome indoors (bounding missed rays, floors, indoor limits), with normals rebuilt from depth.
- That is the "fundamentally inefficient" case the user describes: a **replacement is justified** (3.5).
- The exact translator work (section 6) still pays for whatever stays, `Gather_Classified` above all.

### 3.4 Options, ranked

| # | What | Where | Picture | Expected | Decided by |
|---|---|---|---|---|---|
| L1 | Exact translator work on these programs: guarded runs, wave size 64 for scalar-heavy console wave64 programs, lookups hoisted out of loops, scan patterns as wave intrinsics, more legacy proofs, whole-row constant loads (section 6) | `mudskipper-shader/src/emit/` | same | 0.5–1.5 ms on the chain, more across the frame | R0 census and spread lines, then R2 |
| L2 | Release-build hooks: leave out a title dispatch by role, or replace it with ours (off; nothing changes until a switch uses them) | `pipeline.rs` 129 (roles), `draw.rs` beside the builder rule at 4326 and 6472, `ambient.rs` `role()` | same | 0 by itself | needed by L3 |
| L3 | **Replacement indirect light** (3.5): our own half-resolution screen-space GI with a radiance cache. It writes what the title's resolve writes, and the title's front end is left out | new `gi.rs` (+ HLSL), `ambient.rs`, `draw.rs` | **meant to be better**; the user decides | **2–3 ms net** (inferred), plus the stand-in's 0.41 | R0 READS line; R3 recording and pictures |
| L4 | Hybrid: keep the title's final gather and resolve, feed them our probe radiance | as L3 | same or better | 1.5–2.3 ms | only if R0 finds the probe buffers' layout from our runtime alone (not likely) |

**Set aside** (section 9): the title's lower GI preset, and running the probe front end every other frame. Both lower the picture.

### 3.5 The replacement: design

**Aim:** lighting that looks better indoors and at least as good outdoors, for ~1 ms in place of ~3 ms.

**What it must write (from our runtime's own bindings; `draw.rs`, `ambient.rs`):**

| Resource | Place in the title's table | Format |
|---|---|---|
| Diffuse indirect light, the resolve's output (tiled lighting reads it) | UAV (1,176), and (1,184) in the `_CB` variant | R32_UINT holding R9G9B9E5, at render size (the size of depth at (0,688)) |
| The resolve's history, which carries into the next frame | `ambient.rs` 268–275 | as the output |
| Rough reflections (only if R0 shows the cut set reaches them) | (1,128) / (1,144) | R32_UINT holding R9G9B9E5, picture size |

R1's READS (7.4) corrects this table: the tiled lighting reads three of the resolve's outputs, (1,176), (1,160) and (1,208), and the resolve's (1,128)/(1,144) are not reflections.

**What it reads:**
- **Depth** (0,688) and the 288-byte view constants (1,0).
- **The sky probe** (0,832): an R9G9B9E5 cube.
- **The title's screen radiance** from `CacheScreenSpaceRadiance`, UAV (1,16): R11G11B10F at half size. This is a lit picture of what is on screen, and the natural source of bounce light.
- **The G-buffer's normals.** Not bound to anything of ours yet; R0's READS line finds them. Until then, `normal_at` as today.
- **Motion vectors**, known today only at the FSR call. R0 finds where they are written in the frame.
- **Our room estimate and cells** (stand-in lighting) for light that is off screen indoors.

**Passes (all ours, compute, at the 1080p render size or half of it):**
1. **Trace at half resolution.**
   - For each pixel of a 960×540 grid, a few rays (2–4) march the depth buffer in screen space and take the screen radiance where they hit.
   - Missed or off-screen rays take the sky probe outdoors and our cell estimate indoors.
   - Ray directions come from a blue-noise sequence turned each frame.
2. **Radiance cache.** A coarse world-space grid of irradiance around the camera, filled from the traced hits and kept over frames. It stands in when the screen has nothing, and steadies the result.
3. **Temporal accumulation**, reprojected with the motion vectors and rejected on depth and normal mismatch.
4. **Spatial filter**: an edge-stopping blur on depth and normal, two to three passes.
5. **Upsample to render size** with depth and normal weights, writing R9G9B9E5 into the resolve's output and history.

**Budget, inferred for this card at 1080p:**
- trace 0.3–0.5 ms;
- cache 0.1–0.2 ms;
- temporal and filter 0.2–0.3 ms;
- upsample 0.1 ms;
- **in all 0.7–1.1 ms**.

**What it replaces: the cut set.**
- Every title pass whose outputs are read only by passes in the set, or by the resolve's output we now write.
- From the names: `ActivateRays`, the traces, ray and shader binning (`GenerateShaderBinOffsets`), `ScreenProbe_RayMiss`, the probes' spatial filter, `FinalGather`, the probes' `TemporalResolve`.
- **R0's READS line decides the exact set.** The air and froxel lighting (`AccumulateLocalLightInscatteringVolume`, `ApplyProbeIrradiance`) read the probes too.
  - If those readers stay, the probe buffers they read must stay filled: either their producers stay in the set we keep, or our cache writes a stand-in they can read.
- Our stand-in's raise, floor and indoor limits retire with the title passes they correct. Its sky sampling, mirror and reflection steps stay.

**Why it should look better (and where it may not):**
- **Better:**
  - real occlusion and colour bleeding from what is on screen;
  - the G-buffer's own normals (no crease shading);
  - no sky light leaking into rooms. That leak is what the stand-in has fought (shiny bed, black wall views, the blue bridge girder).
- **At risk:**
  - light from things off screen (the cache and the sky help);
  - thin objects in screen-space marching;
  - ghosting on fast motion (rejection and clamping help);
  - the title's outdoor look (kept close by taking the sky probe and the title's own screen radiance).

**How it is checked:**
- An F1 switch, "Our indirect light (test)", live.
- The `]` test alternates it with the title's lighting in one spot. The user judges the pictures, indoors and out, by day and by night.
- A debug view shows our result next to the title's resolve output while the title's chain still runs, so the two can be compared before anything is left out.

**Stages:**
- **R3a:** learn the bindings and readers (R0), the hooks (L2), and our GI shown only in the debug view.
- **R3b:** our GI writes the resolve output and the cut set is left out (switch on).
- **R3c:** tuning against the user's eye, then the decision on the default.

---

## 4. Scene geometry (~4–6 ms)

### 4.1 What runs

| Program | ms (19:05) | Draws | µs a draw | Console instructions |
|---|---:|---:|---:|---|
| `MSR_VS_TransformSkinD_DetailMapsOff_NoDeform + PS_VehicleLiveryOffDetailMapsOffDeferred_NoDeform` | 1.47 | 353 | 4.2 | 5,979 (legacy 14%, scalar 17%) |
| `MS_VS_TransformD + PS_DeferredTextured` | 1.29 | 1,200 | 1.07 | 1,409 (legacy 12.6%, scalar 21%) |
| `MSR_VS_TransformSkin + PS_Textured_Eight` | 0.77 | 258 | 3.0 | 6,912 (legacy 18.3%) |
| `MS_VS_Transform + PS_DeferredTextured` | 0.50 | 100 | 5.0 | 1,953 |
| `MSNC_VS_TransformSkinD + PS_DeferredTextured` | 0.45 | 304 | 1.5 | 1,413 |
| `MS_VS_PropFoliageDeferred + PS_PropFoliageDeferredTo_GBuffer` | 0.35 | 130 | 2.7 | |
| `MSR_VS_TransformSkin_AlphaPrepass + PS_AlphaPrepass` | 0.35 | 118 | 3.0 | |
| `MS_VS_Transform_PositionOnly` | 0.32 | 245 | 1.3 | |
| vehicle bodies (`…LiveryOffOnly…`), `MSR_` and `MS_` | 0.28 + 0.27 | 23 + 20 | 12–13.5 | |

The names are the game's own (taken from its shader containers, `pipeline.rs` 226–238). What `MS_` / `MSR_` / `MSNC_` mean is not known from our code, and nothing below depends on it.

### 4.2 What makes it cost this much

**1. A fixed cost per draw, and the refill after waits (certain, and inferred).**
- The main world program costs 1.07 µs a draw over 1,200 draws. That is close to a fixed per-draw cost.
- Halving the render resolution barely changed mesh time (gpu-plan.md 2), so it is not pixel-bound.
- **Per draw, on the card:**
  - a one-record `ExecuteIndirect` (0.31 µs on the B1 bench);
  - the root arguments again after any root signature change;
  - 0.06 µs of timestamps while measuring;
  - a share of the ~1,000 cold starts (section 1).
- **On the CPU, per draw:** `bind` (`draw.rs` 2651) changes descriptor heaps, root signature, pipeline, tables, root constants and root views only when they differ. The batched clamp lookup is at `draw.rs` 6398–6448 and 6568–6576.

**2. Every host pipeline has its own root signature (certain).**
- `pipeline/host.rs` 677. A pipeline change is therefore always a root signature change too, and a root signature change clears every root argument (`draw.rs` 2735–2747), so they are all sent again.

**3. Mesh output space declared at up to 256 vertices and primitives, against at most 128 written (certain, size inferred).**
- Lane n writes only vertex n and primitive n.
- The declared maxima are lowered to the lane count only when the outputs would not fit in 32 KiB (`lower.rs` 6024–6036).
- Output space is reserved per group from the declared maxima on AMD's mesh path (inferred). Twice the space needed can halve how many groups run at once.

**4. Heavy vertex programs (certain).**
- Vehicles and skinned characters run 5,979–6,912 console instructions, with legacy products 14–18% of the vector work.
- They cost 3–13 µs a draw: these draws are ALU-bound, not per-draw-bound.
- **Constant buffers read per lane** (a dynamically indexed array, where bone matrices may come from) are one load plus a compare and select chain per dword (`lower.rs` 11666–11695, 9298–9322). A `dwordx4` is four loads and twelve selects.
- Guarded writes and scalar uniformity (3.2) apply here too.

**5. Outputs widened (certain).**
- 16-bit attribute pairs are written as two 32-bit rows and rounded back in the pixel shader (`lower.rs` 12116–12145, 12277–12291, 10517–10580), which doubles that attribute data.
- Fixing it needs native 16-bit (gpu-plan.md B2, set aside); see 4.4 G6.

**6. Every draw recomputes everything (certain).**
- The G-buffer draw and each shadow cascade re-run the console program. Outputs go only to the rasteriser.
- The game already skins peds once a frame in compute (`CS_PedStandardSkinning`), and culls meshlets in compute (`BatchCullMeshlets`).
- The translator adds no culling of its own (`lower.rs` 12340–12431; `SV_CullPrimitive` is never written).

**Already done:** the UNORM/SNORM vertex decode (NORM, on by default on this card: `emit/mod.rs` 328–358; 5 operations a channel). None of the programs listed takes the four-group path for large outputs (none carries "×4"; perf-plan.md 412).

### 4.3 Is it unnecessarily expensive?

**Not fundamentally.** Translated mesh shaders, one call a draw, are a sound way to run the console's primitive shaders, and a rewrite would not pay. The waste is in the details:
- output space declared twice as large as used;
- a root signature per pipeline;
- constant reads a dword at a time;
- a select per guarded write;
- legacy tests;
- refills after our waits.

Each can be fixed exactly.

### 4.4 Options, ranked

| # | What | Where | Picture | Re-translation | Expected | Decided by |
|---|---|---|---|---|---|---|
| G1 | Declare mesh maxima at the lane count always (`MESH_MAXIMA_LANES`) | `lower.rs` 6033 (drop the `!fits` condition) | same (slots past the lanes are never written; the group-id stride does not depend on it, `lower.rs` 3700–3712) | yes | 0–1 ms across mesh draws | R0 bench (maxima 128 against 256), census of maxima against lanes |
| G2 | Per-lane constant reads as whole rows: one load and an extract per 16 bytes when the address is 16-aligned, one `raw_dwords` call with `PORT_CBV` (`CBV_ROWS`) | `lower.rs` 11666–11695, 9298–9322, 8739–8770 | same | yes | 0–1 ms on the skinned and vehicle programs | R0 census: such loads in the hot programs |
| G3 | One root signature shared by pipelines whose root signature blobs are equal (`SHARED_ROOTS`, F1) | `pipeline/host.rs` 677, `draw.rs` 2735–2747 | same | no | 0.1–0.3 ms | R0 CHANGES line and bench (a new root signature every draw) |
| G4 | The section 6 translator set: guarded runs, legacy proofs, uniform joins | section 6 | same | yes | 0.3–1 ms on these programs | R0 census |
| G5 | Fewer refills after clamp passes: only where R0's COLD line shows them costing more than the passes. See card-time.md 185–222 for what was tried: scan, wide tables, joined barriers, skipping unwritten records. A new candidate is the job table in card-side upload memory (`D3D12_HEAP_TYPE_GPU_UPLOAD`, already used elsewhere: `host.rs` 11549) | `indirect.rs` 577–679, `indirect/batch.rs` 537–623 | same | no | 0–0.7 ms | R0 COLD line |
| G6 | Packed 16-bit outputs (B2 step 5) | `lower.rs` 12116–12145, `container.rs` | last bit of some half values (toward the console's rounding) | yes | 0.2–0.8 ms | only if R0's bench shows output size matters |

**Set aside** (section 9): culling triangles in the mesh shader, skinning cached once a frame, dead outputs per pixel-shader pairing, merging draws (B1).

---

## 5. Shadows (~1.1–1.7 ms)

### 5.1 What runs

| Program | ms (19:05) | Draws | µs a draw |
|---|---:|---:|---:|
| `MSR_VS_CascadeShadows_drawskinned` | 0.61 | 450 | 1.36 |
| `MS_VS_CascadeShadows_draw` | 0.43 | 346 | 1.24 |
| `MS_VS_CascadeShadows_drawskinned` | 0.41 | 456 | 0.90 |
| `MSNC_VS_CascadeShadows_drawskinnedTexture + PS_CascadeShadows_texture` | 0.25 | 230 | 1.09 |

### 5.2 What makes it cost this much

- **About 1,250–1,450 draws a frame at about 1 µs each: this is the per-draw floor, not vertex work (certain from the numbers).**
  - The unskinned program costs more per draw (1.24 µs) than the skinned `MS_` one (0.90).
  - `MSR_VS_CascadeShadows_drawskinned` is 446 console instructions (vector 49%, scalar 37%).
- **No pixel shader** in three of the four (no "+ PS_" in their names). The fourth is the alpha-tested one.
- **The same per-draw costs as geometry (4.2):**
  - a one-record call;
  - a root signature change with every pipeline change;
  - output space declared at up to 256;
  - refills after waits.
  
  The shadow lists' own clamp passes and barriers are not yet split out.
- **Each cascade re-runs the console program for every draw (certain).** Re-skinning per cascade is not what costs (above).

### 5.3 Is it unnecessarily expensive?

**Only a little.**
- The draw count is the game's, and each draw is near the floor this API allows (0.31 µs for the call alone).
- What can come off is the same per-draw waste as geometry (G1, G3, G4) and the refills in the shadow lists.
- A rewrite (cached static cascades, cascades refreshed less often) would change the picture's timing or need to know what is static. It is not in this plan.

### 5.4 Options

| # | What | Expected | Decided by |
|---|---|---|---|
| S1 | G1, G3 and G4 apply to the shadow programs as they are | 0.1–0.4 ms | R0 census and bench |
| S2 | The shadow lists' waits: if R0's COLD line shows the shadow draws mostly cold (behind clamp passes or our state changes), take those waits out of the shadow passes. For example, the depth targets' state changes; G2 of gpu-plan.md removed them but saved nothing frame-wide, so it is checked per pass | 0–0.3 ms | R0 COLD line by pass |
| S3 | B1 (merging the shadow draws into multi-record calls) only if R0 finds runs of shadow draws with equal root constants. The bench gives at most 0.31 → 0.17 µs a draw | ≤0.2 ms | R0 GROUPS and CHANGES lines |

---

## 6. Shared translator work (one re-translation, R2)

Each item has its own launch switch (working names). It is in the shader cache's key only when on, so with all off the existing translations are used.

| # | Change | Where | Exact because | Checked by | Helps |
|---|---|---|---|---|---|
| T1 | **Guarded runs.** A run of vector writes under the same lane guard becomes one lane branch instead of a select per write; cross-lane reads, implicit derivatives and barriers end a run (`GUARD_RUNS`) | `lower.rs` 3541–3554, 5794–5810; `valu.rs` 58–67 | lanes outside the guard keep their old values either way | ISA tests with lanes masked (`isa_tests.rs` 3444–3446), `valu_tests`, WARP | every stage |
| T2 | **Mesh maxima at the lane count** (G1) | `lower.rs` 6033 | slots past the lanes are never written | mesh draw tests on the card and WARP | geometry, shadows |
| T3 | **Constant reads as rows** (G2, and dynamic-offset `s_buffer_load`: the dword index once, then only the rows it spans: 2 for x4, 5 for x16) (`CBV_ROWS`) | `lower.rs` 11666–11695, 8739–8770, 9298–9322 | the same bytes are read | emitter tests, `translated_compute_matches_pc` | skinned and vehicle programs, `Gather_Classified` |
| T4 | **Wave size 64 for console wave64 compute programs with no cross-lane code**, first for named scalar-heavy ones (`WAVE64_ALL`). "Forced wave sizes" measured nothing frame-wide before (findings.md 79), so it is judged per program | `lower.rs` 2591–2593 | the console's own wave size | `wave64_tests`, `translated_compute_matches_pc` | `ActivateRays` |
| T5 | **Scan patterns as wave intrinsics.** DPP `row_shr` 1/2/4/8 and `row_bcast` chains become `WavePrefixSum` / `WaveActiveSum`; `v_mbcnt` of a ballot becomes `WavePrefixCountBits`; constant quad DPP and swizzles in compute become `QuadReadAcross*` (B4 did this for mesh) (`WAVE_SCANS`) | `valu.rs` 72–200, 2476–2524; `lower.rs` 7225–7276 | the same lanes' values | `permlane_tests`, `wave64_tests`, card and WARP | `GenerateShaderBinOffsets` |
| T6 | **Heap lookups out of loops.** A scalar load from a heap-picked buffer whose descriptor index does not change in the loop takes its strides-table entry once, before the loop (`HOIST_PICKS`) | `lower.rs` 8612–8675, 10135–10191 | the same entry | emitter tests | `ActivateRays` |
| T7 | **More legacy proofs**, aimed at the remaining zero tests by what makes their factor possibly infinite (extends B3; `MUD_LEGACY_RANGES` stays the switch) | `bitcode/opt.rs` 598–665, `bitcode/opt/ranges.rs` | ranges proven, as B3 | `ranges::tests` evaluator, legacy product tests | `Gather_Classified`, mesh programs (≤0.8 ms in all: the `plain`–`data` gap) |
| T8 | **Uniform joins**, only if R0 shows lost uniformity: where a path never wrote a value, feed the join something that keeps it uniform instead of `0` (the validator refuses `undef`, `lower.rs` 5800) | `lower.rs` 12734–12746 | the dead path never reads it | emitter tests | scalar-heavy programs |

**Not touched:**
- the loops' iteration counters (hang safety);
- fast-math flags (fast reciprocals measured nothing, findings.md 79–80);
- native 16-bit math (B2), unless G6 is chosen.

---

## 7. Step R0: measure first (no picture change, no re-translation of what runs)

R0 adds lines to the recorder and a bench run.

**1. COLD**, per program, every card window:
- its commands that start cold (first in a list, after one of the game's barriers, after a clamp pass, after a state change of ours) and those that start warm;
- the time of each.

This tells how much of geometry's and shadows' time is refill, and after what. (`host/costs.rs` `sum` already knows what ran before each command.)

**2. GROUPS**, per program:
- groups a command: mesh groups from the batch clamp's group sums (`indirect/batch.rs` 372), dispatch groups from the indirect records;
- the spread (lowest, middle, highest) of `ActivateRays`' time and groups over the window.

**3. CHANGES**, per frame, by pass family (G-buffer, shadows, lighting):
- pipeline changes, root signature changes, descriptor heap changes, render target changes.

**4. READS**, once a window, for the lighting programs and `Gather_Classified`:
- each one's bound UAVs and SRVs (place, format, size);
- for each resource written, which later programs in the frame read it, and whether anything reads it the next frame.

This settles:
- what `Gather_Classified` is;
- the cut set of 3.5;
- where the G-buffer normals and motion vectors are.

It uses only the bindings our runtime sees (as `draw.rs`'s ambient lookups already do).

**5. CENSUS** of our own DXIL for the costliest programs. `MUD_SHADER_CENSUS` already counts by kind (`bitcode/census.rs`) but only in offline `translate`. R0 changes three things:
- the census leaves the cache key alone;
- it keeps its counts beside each translation;
- the recorder prints them next to MIX.

The counts it prints:
- guard selects;
- legacy zero tests left, by cause;
- per-dword constant loads;
- wave ops by kind;
- loop counters;
- mesh maxima against lanes;
- where the mesh counts are set;
- whether a wave size was given.

One re-translation fills it (a long load, no change to what runs).

**6. Bench** (`indirect/call_cost.rs`, run on the card by me, not in the game). It extends B1's bench with:
- 128-lane mesh groups with maxima 128 against 256;
- 4, 12 and 20 output rows;
- 1 to 64 groups a draw;
- a counts barrier;
- depth only;
- a new root signature every draw.

**7. The `]` test for R0 (3:00):**
- the base, then "stand-in lighting off" (`MUD_AMBIENT` is live), three times each;
- this shows whether `ActivateRays`' or `Gather_Classified`'s time follows our raise, which feeds the history they may read.

### 7.1 R0 as built (2026-12-02)

Nothing that runs changes: every new measure is off unless the card is measured or its F1 switch is on. The census changed the translator's source (counting only, the DXIL written is the same), so **the first launch of this build translates the shader cache again** (a long load, once).

**Recorder lines**, every two-second card window while the card is measured:
- **COLD** (`host/costs.rs`, `STARTS`, `start_of`): each of the game's commands is told by what came before it in its list:
  - warm (right after another of its commands);
  - first in a list;
  - after an argument clamp pass;
  - after other work of ours;
  - after the game's barriers;
  - after state changes of ours;
  - after copies or clears.

  Each kind gets a count and its ms, in all and per costliest program. It also gives what the commands not started warm took above their program's warm mean (programs with at least 8 warm commands), and the ms of those that have too few to compare.
- **SPREAD**: per costliest program, a command's time in µs (tenth, middle, nine tenths, longest), from quarter-octave buckets.
- **CHANGES** (`costs::note_bind`, counted in `draw.rs` `bind`): per family of pass (scene geometry, shadows, lighting and rays, other draws, other dispatches), the commands a frame and the pipelines, root signatures, descriptor heaps and render targets our host lists set for them. Shadows are told by name (`Shadow`), lighting and rays by `FAMILIES`.
- **GROUPS** (F1 "Read back what indirect commands ran (test)", `MUD_READ_BACK_WORK`): the flash watch's read-back (`flash.rs`), now built in release. The switch notes executions and direct calls without looking at frames or logging. Per costliest program it gives indirect commands a frame, those that ran empty, direct calls, and groups (or a draw's vertex instances) a command with its spread. Turned off, the lists already noted are still read.
- **READS** (F1 "Who reads what (test)", `MUD_READS_WATCH`, new `reads.rs`): over two frames every 120, each draw's and dispatch's table views and a draw's targets are noted by program. Per lighting or ray pass it writes:
  - each view: place, format and size, and a mark `#nnnn` that is the same for the same resource in every line;
  - which other programs write it;
  - which read it in the same frame;
  - which read what the pass wrote the next frame.

  Resources are matched by their object; views placed in memory by address. The two are not matched with each other.
- **DXIL** (`host/mix.rs`): the MIX worker also translates each costliest program again with the census forced on (`emit::census_of`, apart from the shader cache), by stage. It writes:
  - guarded selects;
  - legacy-product zero tests left;
  - constant dwords read per lane (new tag `CbvDword`, `lower.rs` 11690);
  - constant rows, buffer loads, texture reads;
  - lane reads, wave reductions, wave prefixes and quad operations;
  - loop counters, index clamps;
  - lanes, declared mesh maxima, and the wave size (or none given).

  Not counted: where a mesh program sets its counts.

**Bench** (`indirect/shape_cost.rs`, `mesh_shape_cost`), run on the RX 7900 XTX: 4,000 direct mesh draws of 128 lanes writing 128 small vertices and 64 triangles at 2560x1440, the least of three batches, µs a draw:

| Variant | µs a draw |
|---|---:|
| (a) maxima 128, 4 rows, 1 group | 0.172 |
| (b) maxima 256 | 0.172 |
| (c) 8 rows | 0.234 |
| (d) 12 rows | 0.201 |
| (e) 4 groups (0.063 a group) | 0.254 |
| (f) 16 groups (0.057 a group) | 0.909 |
| (g) 64 groups (0.036 a group) | 2.298 |
| (h) depth only, written, no pixel program | 0.023 |
| (i) a UAV barrier of everything before every draw | 1.571 |
| (j) another pipeline every draw, constants and table set again | 0.123 |
| (k) another root signature and pipeline every draw, the same | 0.140 |

What it says, for these shapes:
- **G1 (maxima at the lanes): nothing here.** 256 against 128 changed nothing. It stays set aside unless the census shows programs whose maxima differ from this shape.
- **G3 (shared root signatures): about 0.017 µs a change** ((k) against (j)). At the title's ~9,000 mesh draws, at most ~0.15 ms, and only where CHANGES shows a root signature set per draw.
- **A drain before a draw costs about 1.4 µs** here ((i) against (a)). COLD tells how many of the game's commands start after one.
- **Output rows cost, but not in order** (8 rows dearer than 12). G6 waits for the game's programs' rows from the census.
- (j) ran faster than (a); not explained, and not used.
- The 32 KiB limit on mesh outputs allows 4, 8 and 12 rows at maxima 128 (20 rows would need maxima of 64), so the plan's 20 rows were not tried.

**The `]` test (3:00, `overlay/script.rs`):** the card is measured in every step.
- 25 s as at the press, then 25 s with the stand-in's indirect light at 0 (`MUD_AMBIENT`'s level; 0 leaves the title's own output). Three times.
- Then 30 s with both read-back switches on.
- At the end, every setting is put back.

**Optional, the user's call, not needed by the plan:**
- **A stretch with the title's GI preset lowered.** This is a game setting in F1's Title tab, and it lowers the picture. It shows only how the chain's cost scales.
- **Shader statistics of our own translations** (registers, spills, wave size) with AMD's Radeon GPU Analyzer on DXIL taken from our shader cache. This is an outside download.

### 7.2 R0's recording (2026-12-02 22:22) and what it decides

A heavy spot, the `]` test as built, the card measured throughout. Base stretches (1, 3, 5) per frame:
- **Card 40.9 ms, 24.5 fps**: the card is the limit. The game's commands are 32.5 ms and ours 3.95 ms.
- **Families:** probes, cache, misses and binning 3.13 ms; final gather and raymarched local lights 2.96; reflections 0.30; traces 0.02.
- **Ours:**
  - argument clamps 1.20 ms (211 passes);
  - FSR 0.70;
  - card copies compared 0.52;
  - closing work 0.49;
  - stand-in 0.49;
  - changed bytes sent up 0.30;
  - uploads ahead of lists 0.15.

**Stand-in at 0 (stretches 2, 4, 6).**
- The stand-in fell from 0.49 to 0.41 ms: its indirect pass is ~0.08 ms; its reflections and the rest stay.
- **The title's lighting programs do not follow our raise.** Probes 3.13 → 3.13 ms; gathers 2.96 → 3.05.
- The card's −0.86 ms between the stretches is the scene: 373 fewer warm commands a frame.

**COLD, per frame (all the game's commands).**

| Started | Commands | ms |
|---|---:|---:|
| warm | 9,849 | 19.17 |
| after the game's barriers | 612 | 8.45 |
| after an argument clamp pass | 172 | 1.80 |
| after state changes of ours | 71 | 1.24 |
| first in a list | 28 | 1.21 |
| after other work of ours | 32 | 0.35 |
| after copies or clears | 42 | 0.29 |

- **3.5 ms above warm** where a program has warm commands to compare.
- **9.4 ms in programs with too few warm commands.** These are the big single dispatches; their time is their work.
- Among the costliest programs, a command after a clamp pass took **~18 µs above its program's warm mean**. Most are geometry's larger mesh draws.
- **The clamp passes are the largest cost of ours:** 1.20 ms of their own, plus the refill of the 172 commands after them (1.80 ms, against ~0.3 ms at warm cost). That is **~2.2–2.7 ms a frame**.
- Geometry is almost all warm time. `MS_VS_TransformD + PS_DeferredTextured`: 1,645 of 1,651 commands warm, 2.36 of 2.46 ms. **Its cost is its shading, not starts.**

**CHANGES, per frame.**

| Family | Commands | Pipelines | Root signatures |
|---|---:|---:|---:|
| scene geometry | 5,714 | 1,642 | 708 |
| lighting and rays | 1,072 | 1,068 | 857 |
| other dispatches | 2,845 | 886 | 524 |
| other draws | 1,198 | 425 | 165 |
| shadows | 122 | 76 | 68 |

- 2,322 root signatures a frame, at the bench's 0.017 µs: **~0.04 ms. G3 is set aside.**
- Shadows are 122 commands a frame here, so **S2 and S3 are set aside** for this spot.

**GROUPS (last 30 s).**
- **Geometry's indirect draws:** `MS_VS_TransformD`: 1,194 a frame, 635 of them empty, 3.7 groups a command (middle 1, nine tenths 6). `MS_VS_Transform_PositionOnly`: 425, 146 empty.
  - Empty records cost next to nothing on the card. SPREAD's middle for these programs is under a microsecond.
- **The big dispatches are steady:**
  - `ActivateRays`: 2,040 groups, 1.23–1.37 ms;
  - `GatherRaymarchedLocalLightsClassified16`: 2,295 groups;
  - `GenerateShadowMasks`: 32,400 groups.
- **`GenerateShaderBinOffsets`: 7 dispatches of 257 groups of 64, ~130 µs each.** That is slow for 295 instructions. The census does not count atomics; contention on a shared counter would fit (inferred).

**DXIL census (the 21 costliest programs).**
- **Mesh outputs already equal the lanes** (128 and 128 at 128 lanes): **T2/G1 has no target.**
- **Wave sizes are already given** to the costly compute programs: 32 for `ActivateRays` and the gathers, 64 for `GenerateShaderBinOffsets` and `Prop_BatchCull`. **T4 has no target.**
- **No constant dwords read per lane** in any of them: **G2/T3's per-lane part has no target.** The dynamic-offset `s_buffer_load` path is not counted.
- `GenerateShaderBinOffsets` already uses wave prefixes and reductions (4 each): **T5 has little target.**
- **Legacy-product zero tests left (T7) are the largest translator item:**

  | Program | Zero tests |
  |---|---:|
  | `GatherRaymarchedLocalLightsClassified16` | 698 of 12,513 instructions |
  | `PS_Textured_Eight` (pixel) | 502 |
  | `CSComputeSkinningPedBlendShapesVelocity` | 416 |
  | `Gather_Classified_3` | 253 |
  | vehicle pixel | 201 |
  | `LinearDepthSkin` mesh | 191 |

- **Guarded selects** are 9–121 per stage (T1: small).
- **`ActivateRays`** has 462 lane reads and 454 buffer loads in 11,220 instructions. Whether T6 or T8 apply needs the causes.

**READS (139 lighting and ray passes, six looks).**
- **`Gather_Classified_*` and `GatherRaymarchedLocalLightsClassified*` (32 tile classes each) are the air's lighting, not the probe GI.** They read:
  - the froxel volumes (60×34×64 R9G9B9E5, 45×26×512);
  - cloud density and multi-scattering, and the density shadow maps;
  - the light grid (60×34×192);
  - ray coordinates at 360×204 (`GenerateRayCoords`).

  So ~2.6 ms of the "final gather" family stays with any GI replacement.
- **The G-buffer at 1920×1080:**
  - albedo R8G8B8A8_UNORM_SRGB;
  - several R8G8B8A8_UNORM;
  - R10G10B10A2_UNORM, read by every light and both final gathers (likely the normals, written by a compute pass);
  - **motion R16G16_FLOAT, written by the G-buffer draws** (read by `TemporalResolve`, `Disocclusion`, motion blur);
  - depth R32_FLOAT_X8X24;
  - linear depth R32_FLOAT from `DepthProcessingHBO`.
- **The screen's lit colour** (R16G16B16A16_FLOAT, from the forward draws) is read by `CacheScreenSpaceRadiance`.
- **The irradiance cache** (`IrradianceCache_*`, 1280×2560 atlases) is read the next frame by `LightMixOutputScene_Emitters/Lights` and by the reflections' `Primary_Shade`. A cut set must keep it filled.
- **Two gaps leave the resolve's readers unseen:**
  - a compute pass's writes to textures are not marked: the write mark follows buffer stores only (`pipeline.rs` `stores`, image stores not counted);
  - two views of the same memory in different formats are not matched: the resolve's R32_UINT UAVs, against the R9G9B9E5 views placed at the same memory.

  Both are R1 work.

**Decided:**
- **R1** is the clamp passes first. The built, never-measured "Fewer argument clamp passes (test)" (`MUD_BATCH_PAST_WAITS`) goes into the `]` test. 103 of the 211 passes a frame open after the game's waits, the ones it keeps batches open past. Then the READS fixes and the L2 hooks (off).
- **R2** is T7, with the census counting zero tests by cause. T1 only if cheap. T2, T3 (per lane), T4 and T5 are dropped.
- **R3's cut set** leaves the air's gathers alone. What a replacement can take is the probe chain: ~3.1 ms, plus the final gathers and the resolve, ~0.3 ms.

### 7.3 R1 as built (2026-12-02)

Nothing changes unless a switch is on, and nothing re-translates.

**Clamp passes (G5):**
- **"Fewer argument clamp passes (test)"** (`MUD_BATCH_PAST_WAITS`, built 2026-12-01, never measured): a batch stays open past the game's waits when the dispatches before can only have written other buffers. It aims at the 103 of the 211 passes a frame that open after a wait.
- **New: "Clamp tables in the card's memory (test)"** (`MUD_CLAMP_TABLES_ON_CARD`, live, off).
  - A pass's first read is its table's count and job. Each list now has chunks of the card's memory that the CPU writes directly (`HostList::card_scratch`, 256 KiB chunks, shared between lists through a pool of their own). The pass takes its table there instead of from the list's upload memory across the bus.
  - The CPU never reads that memory.
  - Without resizable BAR it falls back to the upload memory.

**READS fixes (for R3a):**
- **A view writes** when it is an unordered access view and the program stores to its kind: buffer stores for buffers, as before, and **image stores for textures** (new `Translated::image_stores`, `pipeline.rs`).
- **Views are matched by the console memory they view** (`reads::key_of`, `resource::memory_of`): a resource's memory, or a placed view's address. So the resolve's R32_UINT views and the R9G9B9E5 views of the same texture are one.

**L2 hook** (`MUD_LEAVE_OUT=<names>`, launch only, none by default; `host/costs.rs` `left_out`, `draw.rs`):
- The game's dispatches of the named programs are left out, direct and indirect.
- Names are as the recording prints them; a final `*` takes every name that starts so.
- The picture is wrong while a pass is out. It is the measure of what leaving a chain out saves, and the hook R3b uses.

**The `]` test (3:26):** the card is measured in every step.
1. 22 s as at the press, then 22 s with "Fewer argument clamp passes" the other way.
2. 22 s as at the press, then 22 s with "Clamp tables in the card's memory" the other way.
3. Steps 1 and 2 again.
4. 30 s with both, and "Who reads what" on.

**To read from the recording:**
- card time, OURS' argument clamps and COLD's "after an argument clamp pass", each try against the stretch before it;
- the second lines' clamp passes a frame, and the dispatches a batch was kept open past;
- READS: who reads what the resolve and the final gathers write.

### 7.4 R1's recording (2026-12-02 22:54) and what it decides

The `]` test ran in full (206 s, nine steps, the card measured in each). The user saw no picture problem in any step.

**The clamp switches,** means a frame over each kind of step (windows within 2.5 s of a step's start left out):

| | As at the press (1, 3, 5, 7) | Fewer argument clamp passes (2, 6) | Clamp tables in the card's memory (4, 8) | Both (9) |
|---|---:|---:|---:|---:|
| OURS: argument clamps | 1.12 ms | 1.13 ms | **0.80 ms** | 0.80 ms |
| Clamp passes a frame | 198 | 202 | 203 | 201 |
| … of them after a wait | 98 | 99 | 99 | 97 |
| Dispatches a batch was kept open past | — | 3.6 | — | 3.6 |
| COLD: after an argument clamp pass | 1.74 ms | 1.79 ms | 1.73 ms | 1.75 ms |
| Card, a frame (second lines) | 36.1 ms | 37.1 ms | 36.1 ms | 36.2 ms |
| The game's commands | 28.8 ms | 29.5 ms | 28.9 ms | 29.2 ms |

- **The frame's card time moves 35.5–38.4 ms between stretches of the same settings** as the street changes. That buries 0.3 ms, so the timed passes are the measure.
- **"Clamp tables in the card's memory" took 0.31 ms a frame off the passes (28%), the same in all three steps it was on.**
  - What follows the passes is as cold as before (1.73 against 1.74 ms).
  - VRAM is unchanged (18.0 GiB).
  - **Now on by default** (`MUD_CLAMP_TABLES_ON_CARD=0` turns it off, live; F1 label without "(test)").
- **"Fewer argument clamp passes" found ~4 of the ~98 waits a frame it could pass, and saved nothing measurable.**
  - Before most waits, the dispatches are not known to leave the argument buffers alone.
  - It stays off, and 10's −0.5 to −1.5 ms for it is withdrawn.
- **What the clamp passes still cost here:** ~0.8 ms of passes and ~1.75 ms of colder commands after them, ~2.5 ms a frame. No further step on them is planned.

**READS (step 9, seven looks, all alike).** Views are now matched by memory, and writes to textures are seen.
- **The final gathers** (`CS_FinalGather_0_1_1_0`, `_1_1_1_0`) write five textures, and nothing but the probes' resolve reads them, that frame and the next:
  - `#bd44` R8_UINT;
  - `#577a` and `#f474` R11G11B10F;
  - `#ba80`, R9G9B9E5 through R32_UINT views;
  - `#6849` R16_UINT at 960×540.
- **The resolve** (`CS_ScreenProbes_TemporalResolve_ReflectiveCaustics`) writes, at 1920×1080 unless said:

  | Place | Memory | Format | Read by (same frame; next frame) |
  |---|---|---|---|
  | (1,176), (1,184) | `#7a82` | R32_UINT over R9G9B9E5 | the tiled lighting (`VS_TiledLighting + TL_PS_*`), ~180 variants; itself |
  | (1,160), (1,168) | `#dd89` | R32_UINT over R9G9B9E5 | ~120 of the same tiled lighting variants; itself |
  | (1,208) | `#1f58` | R16_UINT, 960×540 | the tiled lighting, ~180 variants; itself |
  | (1,152), (1,200) | `#d118` | R32_UINT | memory that `BilateralBlur`, `TemporalResolve2_Opaque_FrameStatistics` and `UpdateHistory` also write (placed memory reused within the frame) |
  | (1,128) | `#408f` | R16_FLOAT | ray budgeting, the SSR pre-pass, the VBuffer trace, `ResolveScreenSpace`, the ray requests, the bent cones |
  | (1,136) | `#1d4e` | R8_UINT | the bent cones |
  | (1,144) | `#aeef` | R8G8_UNORM | itself, the next frame |
  | (1,192) | `#b610` | R11G11B10F | `TemporalResolve2_Opaque_FrameStatistics` |

- **What the resolve reads besides the gathers' textures:**
  - two R9G9B9E5 textures (`#455c` at (t1,72), `#a862` at (t1,104)) that the tiled lighting reads too, and that no program writes in the two frames looked at (READS sees programs, not copies);
  - depth, the G-buffer's material masks (`#fde0`, `#2209`) and the exposure.
- **The air's gathers** (`CS_Gather_Classified_*`, `CS_GatherRaymarchedLocalLights*`) write 360×204 and 120×68×68 volumes. Only the air's passes read them (`ReconstructRaymarchClassified*`, `ProcessScatteringVolume`, `AccumulateLocalLightInscatteringVolume`, `CombineVelocityTextures`). As 7.2 said, they stay.

**What it decides for R3:**
- **The tiled lighting reads three of the resolve's outputs, not one.** Diffuse at (1,176) is the one 3.5 named. Also read:
  - a second R9G9B9E5 texture at (1,160), read only by material variants with clearcoat, wetness, transmission and the like, so most likely specular;
  - a 960×540 R16_UINT at (1,208).
- **3.5's row for rough reflections at (1,128)/(1,144) is wrong for this pass:** those are an R16_FLOAT and an R8G8_UNORM.
- **The resolve's other outputs feed reflections and the bent cones** (`#408f`, `#1d4e`), and the main temporal resolve's statistics (`#b610`).
  - Leaving the resolve out would leave those stale.
  - The resolve is under 0.31 ms, the floor of the PROGRAMS line.
  - So R3b has two ways, and R3a's debug view and the pictures choose between them:
    1. the resolve left out, our result in its three outputs, and its other outputs filled or left stale;
    2. the resolve kept, our result written over (1,160)/(1,176)/(1,208) right after it.
- **R3a also needs to find what `#455c` and `#a862` are** (a copy of last frame's output is likely).

### 7.5 R2 as built (2026-12-02)

**T7, more legacy proofs** (`bitcode/opt/more.rs`, hooked into `opt/ranges.rs` and `opt.rs`):
- **Behind its own launch switch**, `MUD_LEGACY_PROOFS`: on by default, with `MUD_LEGACY_MUL=data` and the range proofs only.
  - It is in the shader cache's key only when on.
  - So the first launch translates the shaders again, once. With `=0` the translations made before are served, as before.
- **The program's own memory.** A value read from a register array, from group-shared memory or from the program's constant table is as finite as everything put there.
  - That is the first contents plus every value stored. Group-shared memory starts with what memory holds, which is data under `data`'s model.
  - Its span is the hull of the same. A read at a constant index of a table takes that element alone.
  - An atomic on the memory, or a store to an address not known to be in one array, takes the proof away.
  - Before, every such read could be an infinity.
- **Spans round loops.** Spans are now found from no value up until nothing grows.
  - A join that keeps growing after two rounds goes to the infinity on that side. If they don't settle in 64 rounds, the spans are found as before.
  - So a loop's value that stays in a range (a transmittance times saturations) gets that range, where before it was any.
- **Products by a factor between -1 and 1** stay between 0 and the other factor, or within its size, with no spare widening. Adding an exact 0 is exact too.
  - Without this, a loop's product would grow by the widening every round.
- **A select's arm narrowed by its compare:** `select(x > k, x, y)` knows `x ≥ k` in that arm.
  - Less twice the smallest normal float, because a card that flushes compares smaller values as 0.
  - So `1 / select(x > 1e-3, x, 1)` is finite.
- **Tests:**
  - one case per proof against the range proofs alone, plus what stays unproven (a loop's sum under `exp2`, `select(x > 0, ...)`, a table element that is no number);
  - random programs with a loop, a register array and group-shared memory, run on 100 input pairs for 1–4 rounds, fused and not: every value lies in its span and everything proven finite is (`spans_and_marks_hold_for_random_loops_and_memory`);
  - B3's tests are unchanged, with the switch off.

**The census of zero tests by cause** (`census::KINDS` `legacy_quotient` … `legacy_form`; recording's DXIL line):
- For each test left, the census follows the factor it does not test back to the first value that may not be finite by itself:
  - a quotient by what may be 0;
  - a root or logarithm of what may be 0 or below;
  - `exp2` of what may be large;
  - the program's own memory;
  - another call;
  - other;
  - "with both finite", which should stay near 0.
- The DXIL line shows the causes in brackets after the count, e.g. "legacy-product zero tests 18 (for quotients 5, exp2 4 …)".
- It is a diagnostic only, and the translations don't change with it.

**T1 (guarded runs) is not built.**
- R0 counted 9–121 guarded selects per stage, each a single `v_cndmask` on the card.
- A branch in their place costs a test of the lane mask and a jump, and breaks the run at every cross-lane read and derivative.
- At best it saves a few µs a frame, at the risk of the gains going the other way.

**The `]` test (1:30):** three stretches of 30 s with the card measured, nothing else changed.

**To read from the recording** (at the R1 spot):
- the costliest programs' time per command (PROGRAMS: ms ÷ commands) against R1's base stretches (steps 1, 3, 5, 7):
  - `GatherRaymarchedLocalLightsClassified16` (698 zero tests in R0);
  - `Gather_Classified_3` (253);
  - the skinned and vehicle programs;
- the DXIL line, against R0's counts: the tests left and their causes. These choose what a later round of proofs aims at.
- A second recording with `MUD_LEGACY_PROOFS=0` at the same spot gives the plain A/B, if R1's recording is too far from this one.

### 7.6 R2's recording (2026-12-02 23:52) and what it decides

The full 1:30 run (`recording-2026-12-02-235253.txt`; one before it at 23:52:07 was cut short at the wrong spot and is not read).
- Proofs on, by default, with `MUD_LEGACY_MUL=data` and the range proofs.
- 29.3 fps mean (34.1 ms), 1% low 27.3, no hitches; R1's base stretches ran at 27.5 fps.
- The difference is the spot, not R2. Fewer commands ran: vehicles 144 against 200, the collision rays 36 against 59, and so on. Programs whose translation did not change cost the same time per command, within ±3% (the gathers in the air 1,565 against 1,560 µs).

**T7 removed almost nothing.**
- Every program translated alike in both recordings keeps its count of zero tests:
  - `GatherRaymarchedLocalLightsClassified16` 698;
  - skinned with eight textures 618;
  - vehicles 249;
  - `ScreenProbes_ActivateRays` 75;
  - the culling and composite programs as before.
- Only `Gather_Classified_1` lost 2 (201 → 199, 7 instructions).
- Names that show other counts are other pipelines of the same name. R0 and R2 both list `MS_VS_Transform + PS_DeferredTextured` at 1,645 instructions with 39 tests.

**Why: the causes.** The 20 costliest programs have 3,336 tests in 130,231 instructions (2.6%). By the first thing that may make the factor not tested an infinity or no number:

| Cause | Tests | Share |
|---|---:|---:|
| Roots and logarithms (a square root, reciprocal root or logarithm of what may be 0) | 1,969 | 59% |
| Quotients by what may be 0 | 945 | 28% |
| Other | 406 | 12% |
| `exp2` of what may be large | 10 | 0.3% |
| The program's own memory | 6 | 0.2% |
| With both finite | 0 | |

- R0's guess was memory, loops and saturations. It was wrong: those cover 6 tests.
- The tests are where the console's compiler put the zero-safe multiply on purpose:
  - `pow` as `exp2(y · log2 x)`, where `y` comes from memory and may be 0;
  - normalising, `v · rsqrt(dot(v, v))`, where `v` may be 0;
  - a divide as `a · rcp(b)`, where `b` may be 0.
- In each the 0 really may happen under `data`'s model. A light's falloff power is read from its buffer, and a vector may have no length, so the test is what keeps the result the console's.
- No exact proof removes them. A cheaper form, such as clamping the logarithm before the multiply, differs from the console's for tiny exponents and for logarithms of negatives.
- "With both finite" is 0, so the cause finder found a source for every test.

**The ceiling.**
- At about two instructions a test, the tests are about 5% of these programs' instructions.
- Even if all of them went, and the programs were bound by arithmetic and not memory, it is at most ~0.2–0.4 ms a frame, and not exactly.
- The exact translator work is done: T7 gives ~0, and T1 was not built.

**Decided:**
- `MUD_LEGACY_PROOFS` stays on. It is exact, the random-program tests pass, and its translations are made.
- No further round of proofs.
- The next step is R3a, the replacement's first part: our indirect light computed and shown in a debug view beside the title's, built off. It is the plan's one lever above 1 ms (~2.5–3 ms by 7.4).

### 7.7 R3a as built (2026-12-03)

**Our indirect light, in a view only** (`ambient/gi.rs`):
- **The switch:** `MUD_OUR_LIGHT`, F1 Lighting "Our indirect light (view)", live, off (0) by default.
  - 1 puts ours in the left half of the picture, left of a bright line, with the light as it is now (the title's resolve and the stand-in after it) in the right half.
  - 2 puts ours everywhere.
- **The title's chain still runs.** With the view on, the frame costs our passes on top. Nothing is left out yet (that is R3b).
- **Where it runs:** after the stand-in's passes at the title's resolve, writing the resolve's output (1,176) or (1,184), through the stand-in's hook (`ambient::after`). So it needs the stand-in's estimate (`MUD_AMBIENT` at a share, the default).

**What it computes:**
- **The screen's light.** After `CS_CacheScreenSpaceRadiance`, its half-size R11G11B10F picture of what visible surfaces send out is kept as R9G9B9E5 in a buffer of ours.
- **Near light, at half the resolve's size.**
  - Each texel marches two slices of the depth buffer, 10 steps each way, out to 4 m. That is 32 slices over a block of 4×4, turned by a Bayer pattern.
  - A bitmask of 32 sectors, each an equal share of the cosine-weighted hemisphere, marks what surfaces cover. Each surface is taken as 0.5 m thick.
  - A sector first covered takes that surface's light from the kept screen light.
  - This is screen-space indirect light with a visibility bitmask.
- **Far light,** in the sectors no surface covered: the stand-in's estimate as its `raise` takes it (the cells' light around, in the normal's direction).
  - Out of doors, at least the sky's light: half the mean of the title's sky probe, or the title's typical light when the probe was not read.
  - How far out of doors comes from the stand-in's `outdoors()`. That still follows the title's light, so R3b, which leaves the title's chain out, needs a measure of its own.
- **Filter:** a 5×5 blur at half size, weighted by depth and normal, takes in the whole 4×4 pattern. Then up to full size from the four texels around, weighted by depth and normal too.
- **No history over frames yet;** the upscaler steadies what is left.
- **Normals** from depth, as the stand-in's (`normal_at`). The G-buffer's are not bound to the resolve (7.4).

**What it costs, inferred:**
- Three passes and one copy: ~0.2–0.4 ms at 1080p.
- Buffers of ~43 MB, made the first time the view is turned on.

**Tests:**
- Our passes compile with the stand-in's source.
- Run on the card against made-up depth:
  - a flat wall facing the eye takes the estimate alone (1.00), whatever the screen's light;
  - a pit 0.5 m deep and 40 pixels across is 0.86 at its middle with a black rim and 1.14 with a rim of 2. By hand, its rim covers ~15% of the cosine-weighted hemisphere;
  - the view at 1 leaves the right half, and the sky, as they were.

**The `]` test (1:40):** card measured throughout:
- 20 s as at the start;
- 30 s with ours in the left half;
- 30 s with ours everywhere;
- 20 s as at the start again.

**To read from it:**
- the OURS line's "our indirect light (the view)";
- the card's time against the stretches as at the start;
- the user's eye on the two halves, indoors and out, by day and by night.

**What R3a does not settle yet:**
- whether the resolve is left out or written over in R3b (7.4's two ways);
- the cut set;
- `#455c` and `#a862`.

The view first has to show whether ours is worth it.

### 7.8 R3a's recording (2026-12-03 00:25) and what it decides

`recording-2026-12-03-002538.txt`, the `]` test of 1:40 at a heavier spot than R2's: 25.8 fps mean, the card 38.6 ms a frame.

**Our passes' cost** (OURS, "our indirect light (the view)", two commands a frame: the keep and the light):

| Step | Ours | Our work in all | Frame |
|---|---:|---:|---:|
| 1, as at the start | — | 3.83 ms | 25.7 fps |
| 2, ours in the left half | 0.31–0.33 ms | 4.15 ms | 25.2 fps |
| 3, ours everywhere | 0.34–0.35 ms | 4.12 ms | 26.1 fps |
| 4, as at the start | — | 3.86 ms | 26.4 fps |

- As inferred in 7.7 (0.2–0.4 ms).
- The frame rate between steps follows the scene: the game's commands ran 28.6–34 ms. It is not a measure of ours.

**What R3b could take here:**
- The probe chain ("Indirect light: screen probes, cache, misses, binning") was 3.13 ms a frame at this spot:
  - `ActivateRays` 1.31 ms;
  - `GenerateShaderBinOffsets` 0.98 ms over 7 dispatches.
- The air's gathers (3.66 ms) stay, as 7.2 decided.
- With ours at 0.35 ms in its place, that is about −2.8 ms net, ~25.8 → ~27.8 fps here, before any of the stand-in's 0.60 ms retires.

**The picture is the user's to judge.** R3b is built only if the left half (and ours everywhere) looks as good as the light as it is, or better, indoors and out.

**The user's judgement (2026-12-03):** ours looked the same, if not a little better. So R3b, which leaves the title's probe chain out with ours in its place, goes ahead (off by default, as every step).

### 7.9 R3b as built (2026-12-03)

**Ours in place of the title's** (`ambient/front.rs`, `ambient/gi.rs`):
- **The switch:** `MUD_OUR_LIGHT` at 3, F1 Lighting "Our indirect light" (the label lost "(view)"), live, off (0) by default. 1 and 2 are R3a's views, unchanged.
- **What 3 does:** ours is written over the resolve's diffuse light every frame, as 2 does, and the title's screen probes' front end and final gathers run at one resolve in N. At the others their dispatches are left out, direct and indirect (`draw.rs`, beside `MUD_LEAVE_OUT`).
- **N:** `MUD_OUR_LIGHT_EVERY`, F1 "Game's probes every", live, 1 to 15, 3 by default.
  - Always odd (an even number counts as the odd one above), so refreshes alternate between the title's even and odd frames and each of its alternating buffers is refreshed.
  - 1 runs them every frame: ours in place, nothing saved.
- **Nothing is left out unless ours wrote in place** at a resolve of this frame or the two before. The switch just turned on, the stand-in's estimate off, or a table not found: the title's chain runs in full.

**The cut set (from R1's READS, 7.4):**

| Left out between refreshes | Why it can be |
|---|---|
| `CS_ScreenProbes_*` before the resolve: placing the probes, `ActivateRays`, ray requests and binning, the trace, putting the results in, the spatial filters, the radiance mips | what they write is read by the probes themselves, the final gathers, and the shared ray resolves and binning (which then read the last refresh's) |
| `CS_ScreenProbe_RayMiss` | read by the probes alone |
| `CS_FinalGather_0_1_1_0`, `_1_1_1_0` | their five textures are read by the resolve alone. They are textures of their own, not placed memory another pass may reuse, so between refreshes they hold the last refresh's results |

| Kept every frame | Why |
|---|---|
| The resolve (`CS_ScreenProbes_TemporalResolve*`, 0.07–0.2 ms) | its other outputs feed the reflections' rays, the bent cones and the main temporal resolve's statistics, and the tiled lighting reads its second layer (1,160) and its 960×540 (1,208). Run every frame, they stay aligned with the frame (7.4's way 2) |
| `CS_CacheScreenSpaceRadiance` | the screen's light ours bounces |
| The irradiance cache | read the next frame by the emitters' and lights' light mix and the reflections' `Primary_Shade` |
| `GenerateShaderBinOffsets`, `GenerateRayBinOffsets`, the bins' clears, `CS_RaytracingResolve`, `CS_DummyResolve` | shared with the other ray passes |

**What goes stale between refreshes:** up to N−1 frames, twice that for buffers the title alternates frame by frame.
- **The resolve's inputs from the gathers.** So are its second layer (1,160), its 960×540 (1,208) and its hints to the reflections (`#408f`), in what they take from them. Ours does not write the second layer (as in R3a's view 2, which the user judged).
- **The probes' light that the see-through materials read** (`BLURTRANSMISSION`: skin, leaves, cloth).
- **The cache cells the probes' rays ask for.**
- **The stand-in's measure of the title's light** (`tally_raw` reads the gathers' result), so ours' out-of-doors share: a median over the picture, a few frames old.

This is not section 9's "front end every other frame": the diffuse light is ours every frame. Only what the probes alone keep up lags.

**Not done:**
- Ours does not write the second layer (1,160). If clearcoat, wet surfaces or leaves lag or differ, R3c writes it.
- The stand-in's `raise` still runs before ours (~0.08 ms), though ours writes over all but the sky.

**What it saves, inferred:**
- **Left out at refreshes' rate:**
  - `ActivateRays` 1.25–1.31 ms (measured, 7.8);
  - the rest of the probes' passes before the resolve, not measured one by one: ~0.3–0.6 ms of the family's other ~0.9 ms, which holds the cache and binning too;
  - the final gathers ~0.2–0.3 ms.
  - In all, ~1.7–2.2 ms a frame.
- **At 3:** two frames in three, ~1.1–1.5 ms; less ours' 0.35 ms, **~0.8–1.1 ms net**.
- **At 5:** four in five, ~1.4–1.8 ms, **~1.0–1.4 ms net**.
- 7.8's −2.8 ms counted the whole family. The shared binning (`GenerateShaderBinOffsets` 0.98 ms) and the irradiance cache stay. The binning may get cheaper with the probes' bins empty: the recording shows.
- **The card's time a frame is uneven:** a refresh costs the front end in full, ~2 ms more than the frames between.

**Tests:**
- the cut set by the names the recordings print, and what is kept;
- N odd and in range;
- one resolve in N refreshes, alternating even and odd;
- nothing left out unless ours wrote lately;
- on the card: in place writes ours everywhere, with no line, and leaves the sky;
- the `]` test's steps.

**The `]` test (1:40):** card measured throughout:
- 20 s with ours off;
- 30 s in place, the game's probes at one frame in 3;
- 30 s in place, at one in 5;
- 20 s with ours off again.

**To read from it:**
- FAMILIES' "screen probes, cache, misses, binning" and "final gather" (their time and dispatches a frame), and PROGRAMS' `ActivateRays` and `GenerateShaderBinOffsets`, against the stretches with ours off;
- OURS' "our indirect light";
- the card's time a frame.

**The user's eye, moving and turning:**
- characters' skin, leaves and cloth;
- car paint and wet ground;
- reflections;
- indoors and out.

Anything that trails or flickers in place and not with ours off is the staleness. F1 "Game's probes every" at 1 shows whether it goes away.

### 7.10 R3b's recording (2026-12-03 02:53) and what it decides

`recording-2026-12-03-025316.txt`, the `]` test of 1:40, card measured throughout, the card 100% busy (the frame is the card's time). Windows straddling a change are left out.

**The title's passes, a frame:**

| | Ours off (1) | In place, every 3 | In place, every 5 | Ours off (4) |
|---|---:|---:|---:|---:|
| "Indirect light: screen probes, cache, misses, binning" | 3.28 ms | 2.05 ms | 1.82 ms | 3.29 ms |
| "Final gather and raymarched local lights" | 0.94 ms | 0.68 ms | 0.65 ms | 0.94 ms |
| of them `ActivateRays` | 1.32 ms | 0.44 ms | 0.27 ms | 1.33 ms |
| `GenerateShaderBinOffsets` (7 dispatches) | 1.02 ms | 1.01 ms | 1.01 ms | 1.01 ms |
| "Reflections: rays, resolve, filters" | 0.33 ms | 0.32 ms | 0.32 ms | 0.33 ms |
| OURS "our indirect light" | — | 0.37 ms | 0.37 ms | — |

- **`ActivateRays` runs one frame in N exactly:** 1.32 / 3 = 0.44, 1.33 / 5 = 0.27.
- **Net, from the families:** at 3, −1.49 ms less ours' 0.37, **−1.1 ms**; at 5, −1.75 + 0.37, **−1.4 ms**. 7.9 inferred −0.8 to −1.1 and −1.0 to −1.4: the top of both.
- **The binning did not get cheaper** with the probes' bins empty between refreshes (1.01 ms throughout). It is shared with the reflections' rays and stays.
- **What is left of the probe family at 5** (1.82 ms): the binning 1.01, `ActivateRays` 0.27, and ~0.5 ms of the cache, the resolve and the rest that run every frame.

**The card a frame** (the second lines):

| | Ours off (1) | Every 3 | Every 5 | Ours off (4) |
|---|---:|---:|---:|---:|
| The card | 39.7 ms | 36.8 ms | 36.1 ms | 38.1 ms |
| The game's commands | 31.3 ms | 28.3 ms | 27.8 ms | 29.8 ms |
| of them, less the two families | 27.1 ms | 25.6 ms | 25.4 ms | 25.5 ms |
| Ours in all | 3.19 ms | 3.56 ms | 3.55 ms | 3.24 ms |
| The rest (barriers, copies, gaps) | 5.2 ms | 5.0 ms | 4.8 ms | 5.1 ms |
| Frame rate (summary) | 25.1 fps | 26.9 fps | 27.6 fps | 26.3 fps |
| 1% low | 22.8 fps | 24.7 fps | 25.1 fps | 24.4 fps |

- **Against the stretch with ours off after it** (the same view, the rest of the game's work within 0.2 ms): −1.3 ms at 3, −2.0 ms at 5. Against both stretches with ours off: −2.1 and −2.8 ms.
- **The first stretch was a heavier view** (the rest of the game's work 1.5 ms more), so the families' −1.1 and −1.4 ms are the measure. The card's time agrees with them within the view's drift, and the rest falls a little (−0.1 to −0.4 ms, likely the gaps around the dispatches left out).

**Uneven frames, as 7.9 said:**
- The card by frame number mod N: the refresh frame costs **+1.8 ms** over the frames between (38.0 against 36.2–36.3 ms at 3; 37.6 against 35.7–35.9 ms at 5). With ours off, the same split differs by 0.1–0.35 ms.
- From frame to frame the card changed by 1.8 ms on average at 3 and 1.7 ms at 5, within the stretches with ours off (2.15 and 1.05 ms).

**One hitch on switching ours on:** frame 506, 273.7 ms, at the moment step 2 began. R3a's test had the same at the same moment (frame 516, 270.2 ms). It is ours' first use, not in place itself; not looked into. With `MUD_OUR_LIGHT` set at the start, it falls in loading.

**The user's judgement, moving (2026-12-03):** the picture looked nicer in place. No trailing or flicker was reported. R3c sets the default and N. If something trails later, F1 "Game's probes every" at 1 shows whether it is the staleness, and R3c writes the second layer (1,160) or lowers N.

### 7.11 R3c: in place by default, taken back (2026-12-03)

The user judged the picture nicer in place (7.10) and chose to make it the default:
- **`MUD_OUR_LIGHT`:** 3, in place, when not set or not a number. `0` or `off` is the game's own light as before; 1 and 2 are R3a's views.
- **`MUD_OUR_LIGHT_EVERY`:** 5 when not set (−1.4 ms net in 7.10; 3 was −1.1 ms).
- **Both stay live** in F1 Lighting. F1 does not keep them from run to run; the launch settings do.
- **Ours' first use** (the ~270 ms frame of 7.10) now falls at the first resolve, in loading.
- **Not changed:** the `]` test (R3b's) sets both itself; ours needs the stand-in's estimate (`MUD_AMBIENT` at a share, the default) to leave anything out.

**Taken back (2026-12-03 04:40):** playing with it on, the user found that ours made dark areas look really bad, and set it to 0. `MUD_OUR_LIGHT` is off (0) by default again, as before R3c; `3` still puts ours in place. `MUD_OUR_LIGHT_EVERY` stays at 5, which counts only with ours in place. What goes wrong in the dark is not yet known: R3a's and R3b's judgements were in daylight streets.

### 7.12 R4's gate (recording 2026-12-03 04:39): set aside

`recording-2026-12-03-043908.txt`, the first 20 s of a `]` test (ours off). The DXIL line now gives a vertex or mesh program's outputs a vertex: all of them in dwords (a value a dword here), and of them the 16-bit values the console packs two to a dword, with what those take there (`emit/shader.rs` `outputs_of`, `host/mix.rs`; a diagnostic, no re-translation).

| Mesh program (with its pixel program) | ms a frame | Draws | Dwords a vertex | Of them packed halves | On the console | Packing would save |
|---|---:|---:|---:|---:|---:|---:|
| `MSR_VS_TransformSkinD_DetailMapsOff_NoDeform` (vehicles) | 2.44 | 583 | 47 | 25 | 14 | 23% |
| `MS_VS_TransformD` | 2.12 | 2,140 | 25 | 7 | 4 | 12% |
| `MS_VS_Transform` | 1.39 | 425 | 46 | 0 | — | 0 |
| `MSR_VS_TransformSkin` | 1.10 | 298 | 42 | 21 | 12 | 21% |
| `MS_VS_TransformSkinD_DetailMapsOff_NoDeform` | 0.96 | 88 | 47 | 25 | 14 | 23% |
| `MSNC_VS_TransformSkinD` | 0.85 | 565 | 15 | 3 | 2 | 7% |
| `MS_VS_CascadeShadows_draw` | 0.74 | 441 | 4 | 0 | — | 0 |
| `MS_VS_Transform_PositionOnly` | 0.62 | 785 | 4 | 0 | — | 0 |
| `MS_VS_PedTransformPreSkinD_Packed` (peds) | 0.57 | 315 | 51 | 31 | 17 | 27% |

- **Weighted by their time** (10.8 ms of the frame's ~15 ms of mesh work), packing would take **~14% of the output dwords** away. The shadows and the depth-only pass have none.
- **What that is worth, inferred:** R0's bench found output rows cost, but not in step with their number (8 rows dearer than 12), and these programs are 1,300–3,200 instructions a vertex, mostly per-draw or ALU-bound (4.2). With outputs a tenth to a fifth of their cost, 14% of them is **~0.1–0.3 ms**, at or under the bottom of G6's 0.2–0.8 ms.
- **What it would take:** native 16-bit types in the translator (gpu-plan.md B2, set aside), a full re-translation, and the last bit of some half values changed. It is also not known whether the host's signatures pack two 16-bit values into one component at all; if they do not, it saves nothing.

**R4 is set aside.** The numbers stay on the DXIL line, should a later step want them.

---

## 8. Order of builds

| Build | Content | Re-translation | Check |
|---|---|---|---|
| R0 | COLD, GROUPS, CHANGES, READS, CENSUS lines; bench; `]` test with stand-in off | once (census only, nothing that runs changes) | one recording at a heavy spot; bench on the card |
| R1 | Done (7.3, 7.4): clamp tables in the card's memory on by default (−0.31 ms); "Fewer argument clamp passes" measured as nothing and left off. Runtime, exact (revised by 7.2): the clamp passes (G5), first the `]` test of "Fewer argument clamp passes" against the base; the READS fixes (texture writes marked, views of the same memory matched); L2 hooks (off). G3 and S2 dropped | no | `]` test, switches against the base |
| R2 | Done (7.5, 7.6): T7 behind `MUD_LEGACY_PROOFS` (on) removed 2 of ~2,100 zero tests in the same translations, ~0 ms. The census by cause shows the rest are roots and logarithms (59%) and quotients (28%) the console's compiler made zero-safe on purpose, which no exact proof removes. T1 not built. Translator, exact (revised by 7.2): T7 with the census of zero tests by cause, T1 if cheap (launch switches, each in the key only when on). T2–T5 dropped | **yes, once** | per program µs a command against R0; ISA and WARP tests; picture check |
| R3a | Done (7.7, 7.8): our indirect light (screen-space with a visibility bitmask, the stand-in's estimate further away) shown in the left half of the picture or everywhere, `MUD_OUR_LIGHT` 1 or 2 (off); the title's chain still runs. Ours costs 0.31–0.35 ms; the user judged it the same as the title's, if not a little better | no | pictures; the OURS line |
| R3b | Built (7.9), recorded (7.10): `MUD_OUR_LIGHT` 3 (off), ours in place; the probes' front end and final gathers run one frame in `MUD_OUR_LIGHT_EVERY` (3), the resolve every frame. Measured −1.1 ms net at 3, −1.4 ms at 5; the refresh frame +1.8 ms over the others. The user judged the picture nicer in place | no | `]` test (ours off, in place at 3 and at 5); the user's judgement, moving |
| R3c | 7.11: ours in place on by default for a while, taken back: dark areas looked really bad with it. Off (0) by default again; the game's probes every 5 when it is on. What goes wrong in the dark is open | no | the user's eye, indoors and out, day and night |
| R4 | Set aside (7.12): G6 packed 16-bit outputs. Packing would take ~14% of the costly mesh programs' output dwords away, ~0.1–0.3 ms inferred, for native 16-bit and a full re-translation | — | the DXIL line's outputs (recording 04:39) |

R1 and R3a can be built together once R0 is read. R2 waits for the census.

---

## 9. Set aside, and why

- **The title's lower GI preset** (`globalIlluminationQuality` 0, F1 Title tab): halves the title's probe counts and turns features off. The picture loses, so it is a measurement reference at most (R0, optional).
- **The probe front end every other frame:** about 1–1.5 ms, but a frame of lag in the lighting is a picture change. Only if the replacement fails.
- **Culling triangles in the mesh shader:** lane n still computes vertex n, so vertex work does not shrink. It needs a shared-memory exchange and a barrier, and must match the cull mode, winding and sample positions exactly. The game already culls meshlets. At most ~0.2 ms, possibly a loss.
- **Skinning cached once a frame for the cascades:** the unskinned shadow draws cost more than the skinned ones, and peds are already skinned in compute. About 0, at high risk.
- **Dead outputs per pixel-shader pairing:** the driver likely prunes them when it builds the pipeline, and it would need a translation per pairing. About 0 (R0's census can reopen it).
- **The four-group path for large outputs:** none of the costly programs takes it.
- **The NORM decode:** already on.
- **Merging draws (B1) beyond S3:** at most 0.25 ms (gpu-plan.md B1).

---

## 10. What it could add up to

These are estimates. R0 replaces them with measurements before anything else is built, and whatever measures as nothing is set aside.

| Area | Now (19:05) | Exact work (R1, R2) | With the replacement (R3) |
|---|---:|---:|---:|
| Indirect lighting (with our stand-in) | ~5.1–6.1 | −0.5 to −1.5 | −2 to −3.5 (in place of the exact work on the passes it replaces) |
| Scene geometry | ~6.4 | −0.5 to −2 | |
| Shadows | ~1.7 | −0.2 to −0.5 | |
| **The frame** (33.2 ms in that street) | | **−1.2 to −4** | **−3 to −6**, to about 27–30 ms (33–37 fps uncapped; frame generation doubles what is shown) |

**Revised after R0 (7.2):**
- **Clamp passes, measured in R1 (7.4):** −0.31 ms from their tables in the card's memory; keeping batches open past the game's waits passed ~4 of ~98 waits and saved nothing. Before R1: −0.5 to −1.5 ms if keeping batches open past the game's waits halves the passes (inferred; the `]` test measures it).
- **T7 (and T1):** −0.2 to −0.5 ms.
- **The replacement:** −2 to −2.5 ms net. It can take ~3.4 ms of probe chain, not 5.7; the air's gathers stay.
- **In all:** exact work **−0.7 to −2 ms**; with the replacement **−2.7 to −4.5 ms**.

**Revised after R1 (7.4):** exact work **−0.5 to −0.8 ms** (−0.31 of it measured and on by default; T7 and T1 to come); with the replacement **−2.5 to −3.3 ms**.
- G1, G3, T2–T5 and S2/S3 measured or counted as nothing here.

**Revised after R2 (7.6):**
- **T7:** ~0 ms. The zero tests left are needed to keep the console's results, and all of them are at most ~0.2–0.4 ms, not exactly.
- **Exact work in all:** −0.31 ms, measured and on by default.
- **With the replacement:** −2.5 to −3 ms. The replacement is now the only lever above 1 ms.

**Revised with R3b's cut set (7.9):**
- **The replacement:** −0.8 to −1.4 ms net (inferred; R3b's recording measures it).
  - The binning shared with the other ray passes and the irradiance cache stay.
  - The resolve stays, to keep its other outputs aligned.
- **With the exact work:** −1.1 to −1.7 ms.

**Measured with R3b (7.10):**
- **The replacement:** −1.1 ms net with the game's probes every 3, −1.4 ms every 5 (from the families; the card's time agrees within the view's drift).
- **With the exact work:** −1.4 to −1.7 ms.
- **At the test's spot:** the card ~38.9 → 36.8 ms at 3 and 36.1 ms at 5; 25.1–26.3 fps with ours off, 26.9 and 27.6 fps in place.
- **Left in the probe family:** the binning (1.0 ms, shared with the reflections) and ~0.5 ms that runs every frame. The stand-in's 0.53 ms stays while ours needs its estimate further away.
- **Off by default (7.11):** on, at 5, −1.4 ms, with the exact work −1.7 ms; as it stands by default, the exact work's −0.31 ms.

**After R4's gate (7.12):** the plan's steps are done or set aside. G6 would be ~0.1–0.3 ms. What is left above that is ours in place, once it looks right in the dark.
