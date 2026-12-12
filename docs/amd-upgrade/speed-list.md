# Speed and fixes list (kept up to date; started 2026-12-10, last update 16:10)

**Goal:** 45 fps 1% lows at native 1440p with hardware RT, VRAM ≤12 GB, RAM ≤16 GB, the Series X picture.

**Baseline (the user's drives this morning):** about 40 fps average, 10-s 1% lows about 22.

**Key facts:**
- While driving, the card is the limit (92-94% busy, 24-25 ms).
- Exact shader changes can only save about 0.2-0.4 ms, so 45 fps 1% lows while driving is unlikely with an exact picture. We still push every exact gain.

**13:30, speed chain results so far:**
- `TWIN_SETTLE_OWN`: mean −1.16 ms, median −1.3, p99 −3.7 (SO walk): becoming the default in the next build.
- `TEXTURE_SPLIT` didn't engage (the big textures are hashed in place); v2 written.
- `SUBMIT_PREP`: no gain (+0.5 ms). `COMPARE_QUEUE`: +1.8 ms worse. `LAND_REFRESH`: +1.5 ms mean, +10 ms p99. All stay off.
- **Async compute (`RECORD_THREADS=5; COMPUTE_QUEUE=2`): about −10 fps (−20%) in walks, in both repeats. Off; the user's async drive is no longer needed.**
- VRAM: `FOLLOW_PAGER` let go almost nothing; the growth is stale duplicate copies (1.9 GB) and idle unheld copies (2.4 GB). The `MUD_DEDUPE_STALE=1` walk is queued.
- Written for the next build: the range-hold fix (`ASK_HOLD_OWN`, up to −2 ms?), card steps beside (−0.4 to −0.6 ms), texture split v2 (−1.2 to −1.8 ms).

## Order (the user, 2026-12-11 12:20, updated 13:40)
1. Black shade (ray-traced bounce light): PAUSED at 12:50; the resume note is black-shade-notes.md.
2. The speed section: my runs, the build with the new line cuts and their walks (now).
3. Then the user's drives, with instructions (card-cost drive in heavy traffic first), then back to the speed list for anything they show.
4. Frame generation shadow flicker: shadows flicker at the front and back of moving objects (in their moving direction) with frame generation on. Fix it in a performant way; the user suggests a shadow-only mask (from the shadow maps or a shadows-only view) to guide frame generation.
5. Then back to the black shade.
6. Black cars: the same foundational approach (pixel trace, dumps against title memory, step by step), not more stop-gap switches.

**18:15, the user's decision:** "use ray traced reflections without stand in light and use that by default for now because ray traced light is bad, we will fix that at a later date." Corrected by the user: "with our stand in light". So the new default with RT on is RT reflections plus our stand-in light (`MUD_AMBIENT`) for the diffuse and indirect light; the RT light (the GI chain, and any RT shadow or AO family) is off. The RT agent is mapping the ray programs to reflections and light, and finding a clean way for the stand-in to replace the RT GI (no stale or black probes), then writing the mode. Fixing RT light (the black shade) moves to later.

**16:10, the user is away (night rule).** Being built and then tested without the user (night2 chain): texture split v2 A/B, `VIEWS_MERGED`, A2 `MUD_ASK_COLD`, `PLACED_SHARED` + the card-idle split, the VRAM holes fix (`DRAIN_HOLES_MB` + `UNPIN_CATCHUP`), the black-flash fix (`MUD_KEEP_OTHER=2` + `KEEP_DATA_AWAY=data` + the `REC_PREROLL` replay), frame-gen shadow v3, and the audio test (`MUD_XMA_PRIORITY=2`, WAV capture). Found today: the black flashes come from the gap when the title swaps a slot's texture (88 ms mean, up to 1 s); the audio crackle most likely from the time-critical mixer waiting on our normal-priority XMA decoder (cmac fixed the same); the drive dips: heavy views (45-50%), card spikes (25-30%), shader-compile freezes (10%, the most visible).

**15:25, drive 1 (heavy traffic, the user):** the card is the limit in traffic (24-28 ms card against 20-22 ms line work). `TWIN_SETTLE_OWN` (default) holds: copier wait 0.2-0.6 ms against about 2. `TEXTURE_SPLIT` v2 engaged (94% of in-place textures skip their hash), a modest gain; it goes default after one walk A/B. `ASK_HOLD_OWN` (the wait it targets was only 0.1 ms) and `CARD_STEPS_BESIDE` (about even) stay off. Next targets: the card in traffic (the drive's card costs are being read), and on the line the asking's "asking ahead" (2.5 ms) and view batch (1.9 ms). Duplicate-drop VRAM fix (`DEDUPE_STALE`): on by default, walk VRAM flat at about 10.9 GB.

## 🔵 The user's drives after the 15:05 build (prepared 14:45; replaces the list below)
1. **Heavy-traffic card-cost drive** (release, the user's FSR mode, frame generation OFF): Extra `MUD_SHADER_COSTS=1; MUD_AB=20,MUD_ASK_HOLD_OWN,MUD_CARD_STEPS_BESIDE,MUD_TEXTURE_SPLIT`. Drive through town traffic about 3-4 min; press F2 when driving starts and F2 again at the end. The A/B switches are invisible. It names the card's biggest costs in heavy scenes and measures the new line cuts there.
2. **Frame-gen shadow check** (release, frame generation ON): two short drives near moving cars or people, one with `MUD_FG_SHADOW_MASK=1`, one without. Does the shadow flicker at the front and back of moving objects go away, and does anything else look worse? Also: does uncapped frame generation feel smooth?
3. **Black-car data drive** (diagnostics build, for the root-cause hunt later): Extra `MUD_WAITING_LIST=1; MUD_VRAM_TITLE_CENSUS=1`, close traffic, F11 the moment a car goes black.

## (older) 🔵 Tests for the user (combined with my logging runs at the user's word, 2026-12-11 10:05; when the user is ready, I pause my chain between runs)
1. **Black cars drive** (diagnostics build, close traffic, F11 when a car goes black): `MUD_LAND_REFRESH=1; MUD_VOLUME_WRITERS=all; MUD_ZERO_UPLOADS=1; MUD_BLANK_READS=1; MUD_ZERO_PROBE=a00,b20,ac0,aa0; MUD_VRAM_TITLE_CENSUS=1`. Rides along: the texture census (where the VRAM growth goes) and the write-watch time split (diag logs it). Replaces my VC and WS walks. A tinted car means a record read zeros; black with no tint means late textures or the zero cubes.
2. **Uncapped presents feel check:** frame generation on (the default now has no refresh cap). Does it feel smooth and responsive?
3. **Shadows:** once the real cube cause is fixed (in progress).
4. **Card-cost drive:** `MUD_SHADER_COSTS=1; MUD_AB=20,MUD_COMPARE_QUEUE,MUD_TWIN_SETTLE_LATE,MUD_TWIN_MERGE` (the A/B switches are invisible; times every card part while driving, costs 0.3-0.5 ms). Replaces my TS walk; gives drive numbers for the compare queue. With the next build, `MUD_TWIN_SETTLE_OWN` and `MUD_TEXTURE_SPLIT` (big textures detiled in parts, about −0.8 to −1.2 ms of line in walks) join the A/B list. Then one drive with async compute (`MUD_RECORD_THREADS=5; MUD_COMPUTE_QUEUE=2`, about −1.2 ms of card standing).
5. **Black cars, alias pool test:** one drive with `MUD_ALIAS_SHARE=0` near traffic (+600 MB VRAM, test only). If the black cars disappear, the cause is pool memory discarded on reuse (the hitch agent then builds the exact fix).
6. If driving feels worse than before: `MUD_SUBMIT_FRAMES=1` brings back the old behaviour.

## ✅ Done (on by default)
| Item | Result |
|---|---|
| Heaviest list on several threads (`THIN_SPLIT`) | the user's drive: frame −2.6 ms, worst 1% −9 ms |
| Constant-buffer port (`PORT_CBV` + `KEEP`) | about −2 ms card; was only in test runs before, now in normal launches |
| Window refresh (`ASK_VIEWS_ONCE`) | refreshes 1,077 → 58 a frame, helper threads −9 ms |
| Descriptor view cache (`MIRROR_CACHE_MORE`) | translating threads −1.2 ms |
| RT structure lock (`RT_TOPS_MAP`) | the game's thread up to −1.3 ms while driving |
| Shader switches (`REORDERED_GUARDS`, `CVT_MAX_NAN`) | the game's shaders −1.85% |
| Lock fix (`MADE_LOCK_BITS=16`) | lock waits −90% |
| World entry (blocks, prewarm) | freeze 2.1 → 0.64 s |
| Commit-on-touch (memory) | RAM −2 GB |
| Memory: rest-fenced, drain idle floor (`REST_FENCED`, `DRAIN_IDLE_S=10`) | texture churn 10× less |
| Auto-steer for my walks (`MUD_AUTO_STEER`, off by default) | built, re-tuned |
| Intro skipped (user's request) | — |
| `SUBMIT_FRAMES=0` (04:45, two walk pairs) | +3 to +5% fps, line −0.7 to −1.0 ms, better 1% lows, −2.6 ms latency |
| RAM: P1, staging cap 3, shader let-go, DirectStorage idle free | −0.7 to −1.2 GB; walks now peak at 15.0-15.3 GB |
| Uncapped presents (the user's request) | +29% fps with frame generation on a 60-72 Hz desktop, −31 ms |
| Reflection fix `HOME_READ_ENDS` | reflections good at full speed |
| Line-thread cuts: `ASK_SPREAD`, `TWIN_COLD=480`, `TEXTURES_BY_RANGE` (05:45) | `TEXTURES_BY_RANGE`: frame −1.2 ms, p90 −4.5 ms, 1% lows +5 to +8 fps; the other two −0.2 to −0.6 ms each |

## 🟡 Built, waiting for a test
| Item | Expected | Test |
|---|---|---|
| Async compute (`RECORD_THREADS=5; COMPUTE_QUEUE=2`) | card −1.2 ms, +5% fps (standing) | a user drive; plus `JOIN_QUEUES` for its CPU cost |
| Memory: no CPU sides for card copies (`CARD_SIDES_BARE`) | RAM −1.5 to −3 GB | a later drive |
| Twin copier merge and fast cores (W8) | walk A/B: safe, no frame gain | keep off unless it helps a drive |
| `LEGACY_USES` (shader) | card −0.05 to −0.15 ms | cold-start comparison |
| RT throttle | — | dropped: Test 30 showed tearing isn't the flicker |

## 🔧 Visual problems being fixed
**09:10, VRAM and card results.**
- **VRAM going on by default** (about −0.97 GB, measured in VR0–VR3 and QB):
  - RT compaction + slab moves (−290 MB, steady; the user saw no visual difference, 10:10);
  - `MUD_BUDGET_SLOTS` (−141 MB);
  - `MUD_POOL_SPARE_MB=32` (−96 MB);
  - window quarantine 15 s (about −450 MB; the 5 s walk was clean, but one walk is thin).
  - Expected about 12.5 GB in the user's mode. The rest (about −0.5 GB) is item C, windows cut to what is asked: next.
- **Card:** `PRELUDE_FOLD` dropped for good (no state list goes). The compare after the lists costs about 0.25 ms per compare, about 4 a frame: the systems agent cuts it (about −0.5–0.8 ms).
- **Translator:** the shader agent is on the legacy-multiply overhead; `LEGACY_USES` and `CBV_RAW` comparisons are queued.

**08:35, black shade: the slot-46 result is in doubt.** No host slot is ever made from the zero cube (`MUD_SHOWN_FIND`), and no program reads it, so the earlier "fill lights the shade" result was probably confounded by launch-to-launch lighting. An alternating repeat is queued. The black shade cause is open again.

**🎯 08:15, SPECKLES FIXED (`MUD_ALIAS_WHOLE`):** the title overlaps the reflection pre-pass's targets with other textures only in PART (e.g. 500 KB of 900 KB), but our pool laid them over each other WHOLE, so a partner's writes landed on real pixels and gave NaN. With `ALIAS_WHOLE=1` (overlap only where the title nests one inside the other) the filter's NaN fall from about 20,800 and 35,000 to 0 and 197; VRAM about the same. Being made the default; the user checks by eye. The probe hang was its register colliding with host RT's counters (fixed, u240).

**08:05:**
- **Speckles:** neither a compute discard nor zeroing removes the NaN; only giving those textures their own memory does (`MUD_ALIAS_SHARE=0`). The memory agent is reading the pool layout lines to find the minimal fix.
- **Black shade (slot 46):** no table entry (`MUD_ENTRY_FIND`) and no cube program reads the zero cube. The reworked all-programs index probe is running.
- `POOL_KEEP` (keeping history bytes) made no visible difference, so it stays off.

**07:40 correction:** `MUD_ALIAS_BYTES` removes the overlaps (0 pairs), but the speckle NaN stay (367 and about 20.8K) and VRAM is +1.9 GB, so the overlap was NOT the cause. Only `MUD_ALIAS_SHARE=0` removes them (+600 MB). The memory agent is finding what that changes (zeroed own memory, discard or compression state).

**🎯 07:25, SPECKLES, REAL BUG FOUND (later ruled out, see 07:40):** our alias pool overlays two textures whenever they share any 64 KiB page, but the title lays them end to end with no common byte. So the reflection pre-pass's depth output sits on its own skip marker (0xFFFFFFFF = NaN as a float), and every skipped pixel reads NaN. The fix `MUD_ALIAS_BYTES=1` (overlap only where the title overlaps bytes) is being tested. It may also explain history buffers being wiped.

**07:20 update:**
- **Pool discards wipe history:** many pool textures are read before anything writes them after the title re-takes them from "undefined" (e.g. the irradiance cache's 256×256 history, 1280×720 targets). The console keeps those bytes and our discard wipes them, a likely cause of the irradiance cache's 69% zero light and other darkness. The fix (`MUD_POOL_KEEP`) is being built.
- `MUD_ALIAS_ZERO` didn't fix the speckles (NaN unchanged; 310 MB a frame zeroed), so it stays off. The NaN are written into shared pages during the frame; being traced.
- Slot 46: no title program (cube programs) and no RT replacement reads it. The all-programs probe plus a heap scan is running.
- Speed: `CARD_DIRTY_QUEUE` is on by default (line −0.5 ms). `PRELUDE_FOLD` drops no state lists in this build (being traced). The window-size test made VRAM worse (not adopted).

**🎯 06:35, SPECKLES ROOT CAUSE:** the reflection pre-pass skips about 229,000 pixels a frame and leaves its outputs unwritten there; the alias pool hands that memory over with another texture's float data (NaN) still in it, and the filter spreads it into the speckles. With pool sharing off (`MUD_ALIAS_SHARE=0`) the speckles are gone (NaN about 20,800 → 0), but VRAM is +600 MB. The memory agent is building zero-on-handover (cheap). The stale texture slots turned out mostly harmless (buffers re-made on read).

**05:55, stale texture slots found:** about 21,000 heap slots show an OLD live view for over a second after the game rewrote them, some waiting in the picked-by-index queue. A strong candidate for the cars' black-and-back and texture pop-in; the hitch agent is classifying them.

**🎯 05:15, BLACK SHADE PINNED TO ONE TEXTURE:** filling ONLY the 1×1 zero cube in the title's heap slot 46 (0xd57ae0000) lights the whole environment shade; filling only the zero volume (slot 41) does nothing for it. Next: who reads slot 46 and why (the census, and whether our heap mirror misses a later descriptor write the title makes there). Cube A's alias fix also works, but it was not the main cause.

**04:50:** the alias fix works (cube A now pairs with its writer), but the shade is unchanged. So cube A was a real bug, but the main cause is something reading the ZERO 1×1 defaults by index (slots 41, 46, 47 and 51; the earlier gray fill lit the shade 4×). Next: fill them one at a time, and find their readers in the shaders. The speckles come from NaN depth texels at native resolution (they don't appear under FSR quality); the depth runs are next.

**04:05 status:**
- **Black shade:** the first alias fix didn't engage (cube A still zero). The second version, with a watcher, is built and waiting for the next diagnostics build.
- **Speckles:** NOT from our RT. D1g (RT off) shows the same counts: the title's own reflection pre-pass (CS_RayPrePass_Opaque_SSR, translated) writes about 24,000 infinities and about 350 NaN a frame, and SpatialFilter turns 0 × inf into NaN (20-35K), where the console's legacy multiply gives 0. Fix candidate `MUD_LEGACY_IMAGES=1` (shader agent): the LI run is next.
- **Speed:** `SUBMIT_FRAMES=0` +5% fps in a walk (being confirmed). The line thread is broken down (16-18 ms); cuts are in progress (fewer kernel write-watch calls; ASK_SPREAD A2 walk).
- **RAM:** P1, the staging cap, shader let-go and DirectStorage idle-free are now defaults. Walk peaks are 15.0-15.3 GB total working set (goal ≤16).

**🎯 03:20, BLACK SHADE ROOT CAUSE FOUND (EW5):** the sky cache pass (`SkyRadianceCache_Camera_BlurAndApply`) writes the env cube A (sky in-scatter) through a format-42 write view, and that data is there. The shaders read A through a PLACED format-67 (R9G9B9E5) view of the same memory, whose host copy is ALL ZERO (16,384 of 16,384 texels) because it never receives the writer's data. The two other cubes are fine. The hitch agent is building the exact fix (an alias so the placed view sees the same bits). The light cookies were ruled out (no record names the zero defaults).

**03:05, shadows refined:** the old cube path is OFF on the console too: the flag is set at boot and never cleared, and forcing it on (KEEP) crashes the title because its pools are sized without it. The env cubes A/B/C are REAL 128×128 cubes, not the 1×1 defaults (entry watcher, EW3). The zero 1×1 cubes the gray fill fixed are read by index, most likely as light cookies (missing cookie = 1.0, white). Being traced: the light records' cookie slots, and whether our copies of the real cubes hold their GPU-written data.

**02:30 — SHADOWS ROOT CAUSE (very likely):** the passes that make the REAL environment cubes (GatherCube, sky_cube_reflection, PrefilterEnvMap, paraboloid_to_cube) NEVER run in our engine (none in 150 logs), so the title keeps its zero default cubes. The title code has two gates: a flag set by the reflectionQuality setter (+0x1c9bea9, never cleared) and the phase-0x12 registration (+0x798ed0, two state bytes). A probe and test switches (`cube-gate switches`, `cube-gate switches`, `cube-gate switches`, in the loader) are being built. The cube fill brightens the shade 4×. The speckles are a separate problem: NaN in the screen-probe spatial filter (D1f will trace it).

**02:10 update on the shadows:** the dump shows the title makes a set of 1×1 defaults (white, gray, black and zero), and their memory is exactly as intended. Our layout is right. The cubes that read zero are the title's deliberate ZERO defaults, and the title binds them in the sky, transmittance and sky-fallback slots of RT GI and reflections. Next: why it binds them instead of real (or white) cubes (shader and RT agents). The late-write theory is ruled out (`MUD_PICKED_JOURNAL` changed nothing).

**🎯 01:45, black shadows: CAUSE FOUND.** With the tiny 1×1 default lighting CUBES filled gray (`MUD_DEFAULT_CUBE_FILL`), the black shadows vanish completely (the ground in shade, under the truck, the porch). The game's CPU writes their memory page, but we read zeros, so the suspect is our layout (detiling) for tiny textures. Next: the exact texel (hitch agent), then check the cars too (car paint reflects those cubes).

**Latency done (03:35):** keep uncapped (+29% fps and −31 ms on a 72 Hz desktop), pace room 0.5 (0 saves 3 ms but doubles the jitter; the user's rule is smoothness first). `INPUT_LATE` (reworked) shows no gain without an fps loss, so it is shelved. AL2 and `FRAME_LATENCY` are neutral. `SUBMIT_FRAMES=0` (−2.6 ms) waits on the walk pair. What's left: the title's threads about 33 ms, our line about 14 ms (speed work, now being tackled), the card about 9 ms, the frame-generation half frame about 10 ms.

**Latency (02:35, standing, frame generation on, 1080p desktop):** uncapped is the default: 46.5 fps, input → real frame 79 ms. With the cap: 36 fps, 112 ms. `FRAME_LATENCY`: no effect. `SUBMIT_FRAMES=0`: −2.6 ms (a walk A/B is next). `INPUT_LATE`: −15 ms but −13% fps, so it is being reworked to cost no fps. Pace room 0.25 or 0 (−3 to −7 ms) is next.

**Overnight, 01:40:**
- **Refresh cap (the user's request):** the desktop went to 1920×1080 at 59-72 Hz at about 00:52 (it was 2560×1440 VSR). Presents were held to the refresh, which with frame generation halved the game to 30 fps. Uncapped presents (tearing, 3 buffers) are now the default: U1 showed 94 presents a second and 47 fps. ⚠️ But the frame-generation pacer then holds frames 97 ms (input lag 52 → 154 ms). Being fixed; otherwise the default goes back.
- **Black cars:** found that textures get uploaded before their streamed bytes land and stay black 2-10+ frames. `LAND_REFRESH` cut the mean from 768 to 262 frames, but most still take 2-10. Next: hold a texture's first upload until its memory is first written.
- **Shadows:** D1c showed the ambient inputs are fine, and the lit HDR image has no black pixels. So the black is crushed by exposure or tonemap, or comes later. D1d (levels) is queued. The irradiance cache is 80% zero texels (being checked).
- **RAM:** P1 −0.3 to −0.45 GB, but its pictures came out brighter, so it is being repeated in reverse order. `ALLOCATOR_POOL=64` rejected (fps halved). The staging cap −0.3 GB, its walk alone is queued. Heap split: our heap 2.6 GB (with 4,046 lists alive, 2,839 waiting on bury lag), another heap 1.5 GB (the driver?).
- **Latency:** AL2 is neutral with frame generation. Our line takes 17-18 ms of the 52.

**Overnight (00:45, the user asleep):**
- ✅ `MUD_HOME_READ_ENDS` is now the default (reflections good, full speed).
- **Shadows:** R1 (f607 rays forced to miss) made no difference: the shaded ground is pure 0 either way. R2 (b58e) and R3 (3592) all-miss hang the card, so that test is unsafe for that family. The RT programs read no zero or null slots (D1). The pictures show black speckles on lit skin (the "shimmer"). Next: D1b dumps what the GI passes write.
- **Black cars:** 35,544 slots a drive get pointed at a texture not there yet and come back 2-3 frames later. The shader agent's `MUD_ZERO_PROBE` tints a car part whose paint or material record reads zeros. A combined run is in the chain.
- **RAM:** 0b proved Task Manager's 16.0-17.5 GB is real RAM. P1 is worth about −0.45 GB, not 1.5-3. About 6 GB is unidentified: the `MUD_RAM_HEAPS` walk splits it. Walks for P1 A/B, the staging cap and the allocator pool are in the chain.
- **Frame-gen latency:** `MUD_LATENCY` measurement plus AL2 frame-generation marks are built; L1-L4 are in the chain. A waitable swap chain (`MUD_FRAME_LATENCY`) and a late input sample (`MUD_INPUT_LATE`) are built.

**Test 33 (00:05):**
- ✅ **Reflections fixed with the speed kept** (`MUD_HOME_READ_ENDS`): the user says "reflections are good". Measured 42.9 fps average, 1% lows 26 (earlier default drives: 40-41 and 23-25; Test 32: 35.0 and 20). Being made the default.
- ❌ The gray fill for the 1×1 lighting volume changed nothing: cars and shadows the same. The user: only some cars, and "not shading". Next: a diagnostics run tying freshly reloaded or zero textures to car paint; for the shadows, check what the GI passes output.

**Update 23:55:**
- **Black cars, narrowed to one texture.** The car, terrain and road vertex stages (MS_VS_TransformD, MS_VS_TransformTerrainNormalTint, the skinning and cascade stages) take their ambient light from a **1×1×1 default lighting volume**, which the game makes at load (0xd57a80000, slot 41). Its memory reads as zeros, so there is no ambient and shaded sides go black.
  - The slot is a second ("placed") view of that memory, filled from game memory.
  - The write-watch run: no list copy or clear writes it.
  - 🧪 Test switch `MUD_DEFAULT_VOLUME_FILL=80808080` (a neutral texel when it reads zeros), to see if the cars and shadows get fill.
  - 🔨 `MUD_VOLUME_WRITERS` (diagnostics) names the real writer for the exact fix.
- **Black shadows, likely the same root:** RT GI's hit shading probably reads the same zero ambient. Launch B (three GI passes skipped) didn't settle it: with host RT, a skip stops the pass rather than making it miss.
- **Reflections, fix keeping the speed:** `MUD_HOME_READ_ENDS` releases card-kept data wherever we read it another way. Test 33.
- **Auto-steer for my walks:** built. Its first walk sampled rows too high (it missed cars and fences), so it has been re-tuned; a second walk is next.

**Black cars, car parts going black, invisible car parts, road flicker (NOT ray tracing, the user):**
- Test 28 (more texture room): whole cars no longer go black, only parts. Texture eviction was part of it.
- Tests 29 and 31: `DRAIN_IDLE_S` and `REST_FENCED` cut texture churn 10× (now defaults), but cars still turned black. `ZERO_WAITS` wasn't the cause.
- **Found (Test 31, the F11 frames):** the SHADED side of the paint goes black while lit parts keep their colour.
  - Draws read the game's lighting volumes (3D textures, format 28) as all-zero copies, about 20k reads per 10 s, steadily. Their content never reaches us: likely GPU-written and overwritten by our refresh.
  - This may also be the very dark shadows.
  - 🔨 Next: identify the volumes' writers (shader agent), then a no-build test (`MUD_PICKED_WRITES=1`?), then the fix.

**✅ FOUND, Test 32: the reflection flicker comes from `MUD_HOME_GPU=2`** (GPU writes kept on the card; our copies of data the reflections read stay stale or zero).
- With `HOME_GPU=0` the reflections are "really good, no issues at all" (the user).
- 🔨 Fix keeping the speed (+15-19%): the memory agent hands claimed data back wherever the game reads it through textures or RT records.

**Very dark shadows (ray tracing) and black cars: NOT from `HOME_GPU`** (unchanged in Test 32).
- The cars' ambient volumes still read zeros. 🔨 Finding their writer (a GPU copy, DMA or file read).
- The shadows: per-program RT miss runs next.

**Reflection flicker (history):**
- Ruled out: the twin snapshot and the late-write tearing (Test 30 with the game held in step: no change).
- ❌ Slow-queue texture slots: Test 29 showed no magenta in reflections or shadows. Ruled out.
- **Reflections (Test 31 `RT_CHURN`):** while driving, about 1.5-2% of the scene's objects leave and return each frame (40-240 blinks a second), all chosen by the game itself. Our side is complete (0 missing).
  - 🔨 Next: tell level-of-detail swaps (harmless) from objects really dropped (a readback of ours may steer the game's choice).
- **Dark shadows:** shadowed areas are pure black, with no sky or bounce light, so GI gives about zero there.
  - That may be the same zero-filled lighting volumes as the black cars.
  - Otherwise: the per-program miss runs (f607, b58e, 3592).

## ❌ Ruled out (measured)
- Constant-buffer copies, slot prepare, late twin settle, draw read-first, fast-core scheduling, lane core and lane critical.
- Early submission prep (not exact), RT builds in stream, RT size-copy lock, RT top-level update.
- Prelude fold, submission join, window-batch trim, stale memos, even frame pacing.
- Half-size split segments (worse worst frames), twin snapshot, RT late-write tearing (for the flicker), placeholder alpha and keep-old-texture (for the black cars).

## 🏗️ Later
- Frame-gen input latency (the user's last item).
- Async compute with 8 threads (a game patch, several hours of my time, only if needed).
- RT structure memory (−0.6 to −1.2 GB VRAM).
- RAM heaps split.

## Outlook
- With the split, port 5 and async compute: about 40-44 fps average while driving, 1% lows near 30.
- 45 fps 1% lows: unlikely with an exact picture.
- Memory: RAM about 15-17 GB likely after the memory fixes; VRAM about 14 GB, with 12 GB hard.
