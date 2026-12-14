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

## Master to-do from the decompile reviews (2026-12-12 00:55, updated through the night)

Status: ✅ tested and working · 🧪 written, waits on a test · 🔨 being written · 📋 found, not started · ❌ ruled out.

**Drive F (the user, 2026-12-12 12:24-12:32, play-1797078239, release 12:22) and my launches after it:**
- The user: no collapse; audio good (the crackle gone: ✅ **the audio set on by default**: `MUD_AUDIO_FAST`, `MUD_APU_ASYNC`, `MUD_AUDIO_PRIORITY`, `MUD_DSP_IR_CACHE`, `MUD_DSP_ASYNC`; the tests keep the synchronous default); road segments turning blue then fixing themselves; black flashing on buildings and roads; cars turning black and back; frame generation better but the UI still messed up, ghosting before and behind moving things; lights and shadows flicker.
- Memory: no collapse, but ours rose 15.5 → 21.2 GB in 5 minutes of traffic (texture blocks 2-2.5x the title's pool late). More to do.
- ✅ **Test walks run and steer to open ground** (the user's ask): `test-run.ps1 -Move` holds L3 (run) and auto-steers by default; the steering heads for the most open ground (`steer.rs`, `open_way`, tests); and with frame generation on its depth sample is now taken on the game's own list at the prepare pass (`host::steer_at_prepare`, its readback told by a sequence number): before, with frame generation on, no walk was steered at all (the present path skipped it).
- ❌ **GDFG's UI layer made the HUD worse:** with it on, the in-between frames smear the HUD's colours over the scene (play-1797079901's recording); with it off, the HUD is clean but for faint streaks (play-1797080536). In the world the texture the composite reads first (5 levels) is not the UI layer. `MUD_FRAMEGEN_UI_LAYER` is off by default now (`=1` on), until the right texture is found.
- ⚠️ One launch (play-1797080240, diagnostics) lost the device: a page fault at an address no allocation of ours holds, 20 s into the world; the same settings again (play-1797080536) ran clean. Watched.
- The blue and black flashes were not in 30 s of recordings yet.

**The fast drive's flashes (the user's Shift+F11 recording, rec-1797081847, and my launches after it):**
- All of it in the in-between frames, none in the real ones: the minimap garbled; black bands under the car (its shadow, fixed to the screen, against the road's motion); doubled edges (the plate, a trailer, overhead signs).
- ✅ **The UI:** `MUD_FG_TARGET_PROBE` (play-1797085700) showed the title draws its whole UI, the minimap among it, into one RGBA8 target of the picture's size and lays it over with the UI composite; the composite's first view (5 levels) was not it. `MUD_FRAMEGEN_UI_LAYER` takes the view of the picture's size with one level, on again by default; the HUD of the in-between frames sits between its real frames' (play-1797085911: the health bar 0.64 from the next real frame against 1.25 between real frames). The HUD mask told by the pictures is taken over the 3 x 3 around each point (the minimap's colour meeting the road's left holes). The minimap needs the user's drive.
- ⚠️ **My check of the 16:02 diagnostics exe (2026-12-12): the device is lost at the first present, every launch, before the world** (play-1797091413, -1475, -1493; the last with every new default of today off): right after the plain flip-model swap chain is made with the present queue, "swap chain did not present the frame 0x887A0005", then "trying to use a resource to which it does not have the required access privileges". That exe caught the GDFG two-modes work (FSR frame generation's swap chain being replaced) half done; told to that work. Re-check once every helper is done; the release build failed to compile at the same moment (the same work mid-edit).
- 🧪 **Started from the look-at-later list while the helpers work (2026-12-12 evening):**
  - **C5 stall watch (`gaps.rs`, always on):** a time-critical thread wakes every millisecond and logs each wake over 30 ms late as "STALL: the process stood still" with its time, plus a 10 s summary; the 186-357 ms stalls get named by time against the pager, census and memory lines. Unit-tested.
  - **`MUD_VRAM_OTHERS` off by default** (`others.rs`; `=1` on): the system's GPU memory counters walk every process in the kernel every 5 s and at each budget change, for a log line and the F1 panel only.
  - **S1 written slots' own time (`MUD_WRITTEN_SPAN_MS` 3 by default, `MUD_REWRITES_FIRST` on by default; `draw.rs`):** the main cause of gray flashes where a texture was. Unit-tested.
  - **C3 logging off the logging threads (`mudskipper-core/src/logging.rs`):** the play log's lines go to a writer thread (buffered, flushed whenever none wait; `last_words` waits up to 200 ms for them first), and with the play log on, stderr (launcher-output.txt) gets warnings and errors only: every line was formatted twice and written unbuffered by the thread that logged it. Unit-tested (500 lines in order).
  - **F5:** DirectStorage's file list for the walls trace is kept only while that trace is on (it grew by one per open for the process's life).
  - **F6:** the PAGER line tells the process's open handles (a count that only grows is a leak).
  - **F1 pager lock:** the pager's commits and decommits take the mapping's lock over their own range (`title_memory_remapping_at`; the whole lock unless `MUD_REMAP_RANGE_LOCK=1`, which the user's drive should A/B), and the PAGER line tells the longest change and the longest wait for that lock. Pager tests pass.
- 🧪 **#20 RT build work memory reused on its list (`MUD_RT_WORK_REUSE`, on; `0` off; `rt/work.rs`, `rt/builds.rs`):** compaction, 4 MiB slabs, slab moves and work trims were already on (compaction took 4,518 bottom levels from 1,109 to 428 MB). The ledger's "most 1688 MB" (1.7-2.2 GB today) is a loading spike of build work buffers: each of the game's hundreds of build calls a second took its own scratch and decoded-input buffers until its list was reset (~890 MB in ~98 buffers gone 3 s later). Now a later build on the same D3D12 list takes the buffers an earlier one is done with (the card runs one list in order; each use already has its barrier: no new waits, no picture change). Up to 0.9-1.4 GB off the spike if the game puts many builds on one list; steady 150-264 MB lower. Log: the `host built:` line's "reused on their list (MUD_RT_WORK_REUSE)" and the ledger's structure buffers "most". Next lever: `MUD_RT_HELD_TRIM=1` (off, untested) for ~314 MB of dropped structures held until list reset. Unit- and card-tested.
- 🧪 **#19 Lazy depth twins (`MUD_LAZY_TWINS`, on; `0` off):** every depth texture with unordered access (the lights' shadow maps) got a colour twin when its copy was made, used or not, and none was freed while the title kept the shadow map (112 twins, 207 MB in play-1797088780; lists use 1-3 a frame). Now the twin is made at the title's first unordered-access view, filled from the depth first, and let go after 10 s and 120 frames unused when nothing holds it and the depth lacks nothing it wrote (`resource.rs` `twin_for_view`, `twins_idle_pass`; `host.rs` `twin_use`; `list.rs` barriers). Up to ~200-350 MB. The census's "depth twins" part tells made, let go, alive. Unit- and card-tested; needs a drive to confirm shadows unchanged.
- 🧪 **#21 Budget reaction (`MUD_VRAM_SQUEEZE`, on; `0` off; `squeeze.rs`):** why drive E collapsed though the sweep saw the budget cut: the drain lets go only copies unused 10 s, and from 95% only those whose memory goes back; in traffic little qualified; the 12 GB aim turns itself off while the real line drains. Now, within 1/16 of the budget (at least 512 MB) or over it: sweeps every 500/250 ms, textures unused 5/2 s go, what gives memory back first, then (over) least-recently-used copies up to the overshoot (at most 1 GiB) so holes take new textures; idle windows, our idle buffers and spare batch buffers go early. Nothing a slot or list holds, no levels cut. Log: "the card's memory near/over its budget (MUD_VRAM_SQUEEZE, reaction N)" and "back under". Unit-tested; needs a drive with a budget cut.
- 🧪 **No motion vectors on the UI (the user, 2026-12-12: "why are motion vectors being applied to UI? if i move the camera and pause the game the UI is all fucked up"):** the user's recording (rec-1797086186, on foot, the full HUD) had the health bars scattered in blocks in the in-between frames: frames made from the picture with its UI. Three causes, three fixes: (1) a frame without the game's motion (menus, paused) went to FSR's interpolation, which moves what it finds moving, the menu with it: now the frame as it is; (2) a UI composite whose HUD-less copy found no slot (4, all busy with the lane and the present queue) left that frame with its UI in the pictures moved, and kept it as the next one's last: now the frame as it is, not kept (`hudless_missed`), and 8 slots; (3) where the UI layer covers a point (its alpha over the 3 x 3) and laying it does not remake this frame, this frame's point as it is, never the scene's motion. The frame-generation line counts (1) and (2). The recordings undercount the in-between frames (the user's 1.17 a game frame while our thread showed 2.1): on screen it was 2x but in menus and for the 3% made too late.
- ✅ **Frame generation judged perfect (the user, 2026-12-12 15:11, release, play-1797088305): don't touch it.** That run had an empty Extra box (none of the drive switches; `MUD_FG_SHADOW_MASK` off). The user's 15:01 diagnostics run with the full Extra box showed the garbled HUD. My three diagnostics runs on foot (A: nothing extra, rec-1797088931; B: `MUD_FG_SHADOW_MASK=4`, rec-1797089167; C: the full 15:01 Extra box, rec-1797089370) all kept the stamina bar clean in the worst in-between frames, but running on foot the game shows no minimap or health bars, so the user's HUD state was not reached: inconclusive. #22 made the memory switches default (`MUD_TEX_FOLLOW_TITLE`, `_LEVELS`, `MUD_DEDUPE_EVERY_MS=2000`, `MUD_TEX_FAMILY_SHARE`, `MUD_ALIAS_TITLE_PAGES`, `MUD_RT_STABLE_ORDER`) and left the shadow mask off as judged; the user's next test checks the full HUD with them. (Merged onto main on 2026-12-12, these six are off by default again at the user's word: each turns on with `1`, `MUD_DEDUPE_EVERY_MS` with `2000`.)
- 🧪 **`MUD_FRAMEGEN_STATIC` (on):** what stays put on the screen while the motion there says it moves (the car's shadow, panels) is taken unmoved from one real frame where the real frames agree there much better than along the motion. Card-tested (a still shadow over a moving road); needs the user's drive.
- ✅ **Test movement:** `-Move` runs and steers to open ground (looking 12 m past the player, turning early and gently); `-Drive` gets in by Y pulses once the game says the player is near a vehicle, then drives with the wheel steered and the pace by the room ahead (throttle, brake for what closes in). The user: driving tests are theirs (2026-12-12), and every test is asked of them from now on.
- ⚠️ My test script left `launcher.txt` empty once (a launcher killed mid-save, then restored as read): rebuilt from its known lines; the script keeps a known-good copy and never writes an empty one.

**🔵 Drive F, for the user (prepared 2026-12-12 12:25; release build of 12:22 or later: memory fixes 1-2, GDFG steps 1-3, the old search removed, Series X by default):** Extra box:
`MUD_RT_HOST=1; MUD_FSR_FRAMEGEN=1; MUD_TEX_FOLLOW_TITLE=1; MUD_TEX_FOLLOW_LEVELS=1; MUD_DEDUPE_EVERY_MS=2000; MUD_TEX_FAMILY_SHARE=1; MUD_ALIAS_TITLE_PAGES=1; MUD_RT_STABLE_ORDER=1; MUD_FG_SHADOW_MASK=4; MUD_AUDIO_FAST=1; MUD_APU_ASYNC=1; MUD_AUDIO_PRIORITY=1; MUD_DSP_IR_CACHE=1; MUD_DSP_ASYNC=1; MUD_LOCK_HOLDS=1; MUD_LATENCY=1`
5 minutes in town traffic as drive E, the pause menu three or four times. What it answers: the collapse (memory fixes 1 and 2 in traffic), GDFG's ghosting (the UI layer, the camera, the stencil classes; the frame-generation line counts the frames made with each), the audio crackle, black cars.

**🔵 Drive E, for the user (prepared 2026-12-12 07:25; release build of 06:40 or later):** Extra box:
`MUD_RT_HOST=1; MUD_FSR_FRAMEGEN=1; MUD_TEX_FOLLOW_TITLE=1; MUD_TEX_FOLLOW_LEVELS=1; MUD_DEDUPE_EVERY_MS=2000; MUD_TEX_FAMILY_SHARE=1; MUD_ALIAS_TITLE_PAGES=1; MUD_RT_STABLE_ORDER=1; MUD_FG_SHADOW_MASK=4; MUD_AUDIO_FAST=1; MUD_APU_ASYNC=1; MUD_AUDIO_PRIORITY=1; MUD_DSP_IR_CACHE=1; MUD_DSP_ASYNC=1; MUD_LOCK_HOLDS=1; MUD_LATENCY=1; MUD_AB=30,MUD_INPUT_SLACK`
5 minutes in town traffic, F2 at the start and the end, F4 at anything wrong; open and leave the pause menu three or four times. What it answers: the memory collapse (texture copies following the page map), black cars, shadow flicker with frame generation (v4), reflections' flicker (stable order), the audio crackle (the audio set), drive D's freezes (`LOCK_HOLDS`), input slack in traffic (invisible phases). New defaults it carries anyway: the present queue (frame generation's frames 21-26 ms against 33-40) and the title's threads on the E-cores only once the world begins.

**✅ Item 23, Series X settings (the user, 2026-12-12 morning: "make series x setting default"):** the launcher's Game graphics starts at Console (Series X) on Mudskipper's engine too (`Choices::default`, `tuned`); a file saved under older defaults at Medium (the launcher's or F1's next-start row) moves once (`graphics_moved_once`, `DEFAULTS_OF` 2026-12-12); the engine choice no longer swaps the level. Tests: `the_games_own_graphics_levels_by_default`, `an_amd_card_chooses_its_engine`; 268 app tests, clippy, release build. ✅ Check launch (play-1797070091, release, standing, RT and FG off, `MUD_TITLE_PRESET=dump`): the live levels against the game's own Series X preset `differs=nothing` (live preset 0xbeefbabe), and no Medium hold patched; standing 45.4 fps median (22.1 ms), our VRAM peak 13.2 GB. Drive E's speed and memory are then at Series X levels (volumetrics and water 4, the rest 2): lower fps than the Medium drives are expected.

**Drive E (the user, 2026-12-12 10:21-10:27, play-1797070856, release, Series X, RT + FG, the memory set, the audio set, `LOCK_HOLDS`, `MUD_AB=30,MUD_INPUT_SLACK`):**
- The user: RT reflections and shadows "perfect"; one black car; no stutters before the collapse; **the collapse at the end; frame generation ghosting a lot, around every moving object even at walking speed and on the UI, from the start, much worse than before.**
- ⚠️ **The collapse is the card's memory:** ours 22.6 GB at 10:26:30 against a budget the system had cut from 23.7 to 21.9 GB (another program); then every submission waited 60-110 ms (`LOCK_HOLDS`: the submission lock at host.rs:7023 held 1-2 s each 5 s), 7-9 fps. Not a leak, but peaks meeting: copies of placed textures 8.4 GB against the title's 4.0 GB in use (4.7 GB mapped), holes 0.2-3.4 GB, RT structures 0.6-2.8 GB, render targets 0.6 → 1.0 GB. One owner only grows: the lights' shadow maps (depth with unordered access, `0x80300006`, format 53) and their colour twins, 162 made, 1 freed: a ratchet up to the ~300 the title makes (about 700 MB).
- ✅ **Memory fix 1 (`MUD_TEX_FOLLOW_LEVELS`, `resource/follow.rs`):** every unmapped page is noted, not only those a texture starts in (a lowering or a move unmaps pages inside a texture); the look back passes over up to 64 records (records of textures moved away crowded the 4 looked at); a copy whose largest level the title unmapped and that only a slot views goes once unused for 1 s (watched every 0.5 s; a stale slot kept it whole 120,000 times in drive E). Unit-tested.
- ✅ **Memory fix 2 (`pool.rs` `read_where_placed`):** a typeless texture (`MUD_TEX_FAMILY_SHARE`'s) is told where the card reads it by a typed view of its family; before, every small typeless texture was placed again at 64 KiB: 291,781 in drive E against 99,562 kept at 4 KiB, the small copies 1,752 MB for 632 MB of the title's bytes. Unit-tested (`typed_of`).
- ✅ **Walk with fixes 1 and 2** (play-1797072896, diagnostics, Series X, RT + FG, 4 min, auto-steered): placed again at 64 KiB 4,803 (against 291,781); small copies 360 MB for 27,860 (971 MB for 29,053); fix 1 let 5,026 copies (1,348 MB) go as moved or dropped and 560 of 691 watched once unused; the blocks 1.29-1.66 times the title's pool in use (1.5-3.0 in drive E); ours 12.3-13.7 GB. A walk is not traffic: drive F confirms.
- ❌ Duplicates at one address: the dedupe (`MUD_DEDUPE_STALE`) let 228,254 stale copies (27.8 GB) go in drive E; what is left were used within 2 s of each other. Nothing to add.
- 📋 Still open for memory: lazy depth twins (1-2 h), budget cuts (react when the system lowers the budget), the repack blocked by old copies (they clear 10-20 s later).
- **Frame-generation ghosting, three launches (diagnostics, walking, a 4 s flash recording each: present queue + mask v4, mask off, present queue off):** the in-between frames' blend score the same in all three (0.37-0.43); our own interpolator makes every in-between frame in all three. The likeliest cause of "much worse": the base frame rate (Series X: about 29 fps against 35-40). So the plan the user asked for: more of the game's own data in frame generation (below), and the name GDFG (game data frame gen) once done.
- 🧪 **GDFG step 1, the UI as its own layer (`MUD_FRAMEGEN_UI_LAYER`, on):** the texture the title's UI composite reads is copied beside the HUD-less picture (`hudfirst`'s slots) and laid over the in-between frame as the composite does, premultiplied or by alpha, wherever that remakes this frame from its HUD-less picture (within 2 %); elsewhere the HUD as before. Built; needs a drive.
- ✅ **GDFG step 2, stencil classes:** the probe (play-1797074810) read the game's bits: 0x40 what moves, with 1 people (0x41), 2 vehicles (0x42), 5 hair (0x45); 0x03 foliage and trees; later passes set 0x08, 0x10, 0x20 and 0x80 over them. `MUD_FRAMEGEN_STENCIL_MASK` defaults to 0x47 (255 before: one car two classes from one frame to the next).
- 🧪 **GDFG step 3, the camera (`MUD_FRAMEGEN_CAMERA`, on, `fgcamera.rs`):** read from the velocity pass's constants (the same layout the NVIDIA side reads, kept apart); each frame's kept with its stash by the render size and jitter; in `vecflow` the same-surface check where only the camera moved a surface (its motion within a pixel of the cameras', with or without the jitter) uses the depth the two cameras give it in the last frame (within 4 %), not the 12 % rule; elsewhere as before. The maths has a CPU reference with tests (`fgcamera::by_cameras`). The frame-generation line counts the frames made with both cameras.
- ❌ **GDFG step 4, glass:** `CS_CombineVelocityTextures` is the motion blur's tiles (480x270, from the display size), not the upscaler's motion; the glass pass (`PS_AlphaVelocityDepthResolve`, reading a 2560x1440 R32G32 texture) resolves the glass's motion and depth into the targets, likely the motion the upscaler is given already. Nothing to add. (The game has motion blur: in-between frames of blurred frames look smeared; not changed, the game's look.)
- ✅ **GDFG step 1 in the world:** the title's UI texture there has 5 levels; its first is copied (the composite draws it).
- ✅ **Renamed GDFG** (game data frame generation): the counter's label, the launcher's and F1's English texts, the docs. Cmac's generator keeps its name (MVFG).
- ✅ **Old frame-generation paths removed (the user, 2026-12-12: frame generation now uses the game's own data):** the Playstation Window's motion search and its search-with-choice on the game's motion (the switches `FRAMEGEN_MOTION` and `FRAMEGEN_GAME_MOTION`, gone from the code and the docs): the passes `luma`, `down`, `search`, `median`, `choose`, `smooth`, `gameflow`, the brightness pyramid and the search's, choice's and game-motion textures (about 0.35 GB of the card's memory that `interp.rs` made at the first in-between frame on the default path too), their switches and tests; `between` stays as a copy (the frame itself after a reset). Shadow mask v1 and v2 (`MUD_FG_SHADOW_MASK=1`, `=2`, the `CHANGE` and `SEARCH` passes) are off now with a warning on the log; v3's patch pass and v4 stay. The default path is unchanged (the tiles keep their 1600-wide grid). Checks: diag and release builds, workspace tests (2872 passed), the GPU crate's tests with diagnostics (1508 passed, the in-between frame tests on the card), clippy (no warnings), `xtask policy`, the parity matrix regenerated.

**My run 2 (2026-12-12 02:44-02:48, play-1797043464, release 02:43, a 3-minute walk, RT on, FG off, every memory switch on, probes)**
- Walk: fps median 40.6 (engine lines); PresentMon displayed median 21.3 ms, 1% low 10.7 fps, stops up to 2.0 s. RAM: commit less the card 12.86 GB (working set 13.4). VRAM ours peak 15.4 GB, 13.3 at the end: texture blocks 4.26 GB (holes 0.47), alias pool 1.10, render targets 0.59, title buffers' card sides 1.01.
- **The stops, as `MUD_LOCK_HOLDS` showed them:** every ~12 s the relay took the line lock (`host.rs` relay_worker) and then waited 1.4-2.0 s on another lock while holding it; the submitting thread (at `card_steps.rs:789/1330`) and every list thread (execute-indirect translations "1.8 s, locks 1.8 s") stood behind it. First taken for a list's steps lock dropped under the line lock; runs 3 and 4 (below) found the real holder: the `MUD_RAM_HEAPS` probe's heap walk.
- ⚠️ **The black-car hold (`MUD_LEVEL_SWAP_HOLD=reads`) does not work yet:** 192 of 193 held status entries were let go at the 100 ms cap, their textures not on the card; each held entry still delays the game's streaming ~100 ms (38-52 a second). The ranges' slots do reach the card, 104-148 ms after landing on average (374 there, 56 at the cap), so the cap is shorter than the upload; and each entry waits for every range landed before it from any queue (`FIRST >= mark`), so one slow texture holds those behind it. Next: run 3 measures a 400 ms cap (`MUD_LEVEL_SWAP_HOLD_MS=400`); then per-entry ranges and upload priority for held slots.
- ❌ `MUD_TEX_RAM_RELEASE`: 5,948 pages let go, 5,888 filled again (3.1 ms each, 201 ms at most), 3 MB saved at the end. It thrashes with the follow and dedupe switches (our re-uploads read the pages). Stays off.
- ❌ `MUD_RING_FROM_TITLE=1` (the shortcut): the check still found 590-937 pages a sync that no allocation named. The shortcut stays unused; `check` stays as the probe.
- VRAM steps: only ±35-75 MB steps in this walk; the unknown sits at 1.05-1.1 GB.
- **Runs 3 and 4 (play-1797044792, play-1797045506) corrected the stutter finding:**
  - Run 3 (an A/B every 24 s of a switch that let a list's old steps go after its steps lock, with `DEFERRED_LOCK` watched): the stops came in both phases. At each, many list threads waited at once, at trivial places (a push onto a list's steps), for the same 1,211.8 ms: one process-wide lock. The stops (03:07:26, :38, :50, 03:08:02, ...) fell a second before each heap-sum line (03:07:27, :39, :51, 03:08:03, ...): ✅ **the cause was the `MUD_RAM_HEAPS=1` probe itself**: `HeapSummary` holds the process heap's lock for 1.2-2.0 s on the game's heap (24 ms in its unit test), and every allocation in the process waits. It is a short-run probe only now (its comment says so), and `MUD_AB` can pick it and `MUD_RAM_WALK`.
  - Run 4 (no heap sum, `MUD_AB=24,MUD_RAM_WALK`): no periodic stops at all; the address-space walk is innocent (27.7 against 28.0 ms mean). PresentMon: the slowest 1% averaged 14.3 fps against 2.5 in run 3; the worst present 1.0 s, a one-time stall at world entry (one execute-indirect translation running 1.45 s of CPU: the "first world frame" item).
  - ❌ That switch, the reset-unlocked one (no difference, 30.2 against 30.3 ms; its premise was the heap lock): removed again. Kept: the steps lock's watch in `MUD_LOCK_HOLDS` and `HostList::clear_deferred`.
  - Drive D's own freezes (0.15-0.6 s, no heap sum) came under VRAM pressure in traffic; my walks don't reproduce them. Drive E carries `MUD_LOCK_HOLDS=1` to name their holder.
- ⚠️ The black-car hold, run 3 with a 400 ms cap: every range's textures reached the card in 86-115 ms (none given up), yet every status entry still waited the full 400 ms. The ready check also asks `level_pre::settled`, which needs no upload sent ahead to be waiting anywhere, and none of the 13,902 sent ahead was ever found on the card (all given up after 2 s). Run 5 (play-1797046220) counted why: of 22,110 given up, 21,059 were "title memory changed since its read", 1,015 had no copy, 36 had not run; the copy-queue job had run for 13,500. Nothing uploads them again, because the game uses a texture only after its status is written, which the hold withholds: a circular wait.
  - 🧪 Fix 1, `level_pre::settled`: an entry waits only for the uploads of the scans up to the first that began after it was held (scans now one at a time, numbered; `settled_of`, unit-tested), not for every upload anywhere.
  - ❌ Fix 2 (tried in run 6, play-1797046852, removed): an upload taken as changed, whose copy-queue job had run, compared by its digest with title memory. None of 12,077 matched: the memory really changed after the upload read it. The uploads ahead read the new memory before their batch's bytes were all there: `done_since` takes batches to end in the order they began, which the game's 33 DirectStorage queues do not keep.
  - **Verdict:** in its present form the hold cannot work for moves or new textures, and it delays every streaming batch by its whole cap (status entries written 401 ms after their enqueue with a 400 ms cap; 100 ms by default). Drive E does not use it. 📋 The real fix needs the DirectStorage runtime to tell each batch's own landing (request → status entry), so that the uploads ahead read after their batch's bytes are there; then the hold, per batch. About 3-4 h.
- **Runs 7a-7c (standing, RT on; play-1797047170, -7315, -7460):**
  - ✅ RT order: as the game makes them, of about 40 main-scene gathers a second 4-27 have other entities, 15-37 the same entities with other flags, and 0-14 the same entries in another order. With `MUD_RT_STABLE_ORDER=1` the order never moves with the same entries (0 a second), for 60-64 µs a gather on the game's thread; fps the same (46.6 against 46.5). It can only steady the gathers where nothing else changed, so whether reflections flicker less is for the user's eyes: it rides in drive E.
  - ✅ The VRAM step at RT start: +341 MB (7a) and +324 MB (7c, `MUD_RT_PARTS=none`: nothing traced, no replacement bound) in the second of "host ray tracing's first structure copy", with 437-617 builder calls. So it is the driver's memory for building and copying structures, not the replacements' shader scratch. One-time, about 330 MB; no cheap lever. The +127-130 MB steps while loading are pipelines (640-950 made in that second).
- **Runs 8 and 9, presents and pacing (standing; play-1797047703, -8003):**
  - ✅ **`MUD_PRESENT_QUEUE` on by default** (run 8, the user's mode with frame generation on, `MUD_AB=20,MUD_PRESENT_QUEUE,MUD_FG_STEP_FAST`): the game's frames averaged 20.7-25.9 ms with it against 33.2-40.3 without, in every phase of the world (about 43 against 29-34 fps; p90 31-50 against 59-70 ms); input to the real frame handed over about 88 against 158 ms. The presents' copies no longer wait behind the next frame's lists. Without frame generation it changes nothing per frame, and the swap chain on our queue cost nothing measurable (run 9: 20.0-21.2 ms, as runs 7a and 7b's 21.4-21.6). `0` turns it off.
  - ❌ `MUD_FG_STEP_FAST`: no gain (with the present queue 23.9 against 20.7-25.9 ms; without, 40.3 against 33.2-36.0).
- **Runs 10a and 10b, audio (walks with the pause menu every 15 s, `MUD_AUDIO_STALLS=1`; play-1797048647, -8880):**
  - Baseline: the game's mixer thread (priority 15) and all its DSP and decoder calls ran on the slow E-cores (7,144 of 7,144 calls); ring takes found empty 1.29% (1,193 of 92,653 in the logged windows), late DSP blocks 1,473, mixer stall reports 15 (in bursts at the menu changes).
  - 🧪 With `MUD_AUDIO_FAST=1; MUD_APU_ASYNC=1; MUD_AUDIO_PRIORITY=1; MUD_DSP_IR_CACHE=1; MUD_DSP_ASYNC=1`: no audio call on the slow cores, empty takes 0.81% (610 of 75,092), late DSP blocks **7**, stall reports 5; DSP time on the mixer thread 322 → 7 ms a window, decoding 778 → 12 ms; fps 47.2 against 46.0. Clearly better by every count; stays off by default until the user's ear test (drive E carries it).
- **Run 11, input (standing, frame generation on, `MUD_AB=20,MUD_INPUT_SLACK,MUD_ANTILAG_FG_MARKS`; play-1797049111):** the input read to the real frame handed over stayed about 3.7 frames in every phase (73-85 ms at 20-23 ms frames), whichever was on. ❌ `MUD_ANTILAG_FG_MARKS`: no effect. 🧪 `MUD_INPUT_SLACK`: acts only while our line is the limit (traffic), which standing never is; needs a drive.
- **Runs 12-17, the night (diagnostics build, `MUD_SET_HOUR=23,5`, a picture a second; play-1797050105 and the five after):**
  - ✅ `MUD_LIGHT_INPUTS_PROBE`: at night the game has its four lighting volumes bound (slots 37459-37462: 32x32x32, 32x64x32, 256x2, 256x32x8), not the 1x1x1 zero default (slot 41); the cube flag set and no cube array, as on the console. So the light inputs are not what darkens nights.
  - Loaded at night (the save at 23:31, by the car): lit with RT off (mean 198-206 of 255 before the tone map), host RT with nothing traced (206) and host RT's default parts (210). The traced parts are not the cause either.
  - ⚠️ **A jump from day to night goes black, RT or not** (runs 28a and 29b, play-1797060538 and -0933, by the car; the save's clock follows the last `MUD_SET_HOUR` that held a minute): from 12:36 to 23:00 with host RT on, 93-96% of pixels under 1/255 for the whole 50 s; from 12:12 to 23:00 with RT off, 91-93%. Loaded at night the same spot is lit (198-210). Lead: the game's exposure does not adapt after the load (night light at a day exposure reads black), which would also darken nights reached by playing through the evening (the user's "night ground black"). The game builds a small average-luminance buffer in its post effects (`avgLuminanceCompute`, decompile line 6911499). ❌ Run 30b (`MUD_HOME_GPU=0`, play-1797061194): still dark (66-72% black), so not the home-GPU placement. But the lit night loads look washed out, almost like day (run 13's picture at 23:00), so which side is wrong (the jump, the load, or the lighting following the clock at all) needs the user's eyes: 🔵 what a night looks like on their screen, then pictures against that.
- **Run 18, walk A/B `MUD_AB=24,MUD_TEXTURE_SPLIT,MUD_ASK_COLD` (release, RT on; play-1797051075):** from the fourth minute on every combination ran 17.2-17.5 ms; the totals' spread (split 17.5 against 18.3) comes from the first phases, while the scene changed. ❌ `MUD_ASK_COLD`: no effect. `MUD_TEXTURE_SPLIT`: no gain in a walk again (as walk N1), its gain was in traffic only; stays off.
- **Runs 19 and 20 (release walks, RT on; play-1797051423, -1803, -2016):**
  - Run 19, `MUD_AB=24,MUD_READY_BEYOND_SPARES,MUD_WINDOW_UNION` with `MUD_WINDOW_KB=1024`: in the late phases every combination 16.8-17.6 ms. ❌ `MUD_READY_BEYOND_SPARES` for speed: no effect.
  - ❌ **`MUD_WINDOW_KB=1024` + `MUD_WINDOW_UNION=1`: more window memory, not less.** The same 150 s walk: windows the CPU writes through the bus 2,956-3,877 MB with them against 2,192-2,304 MB without; our VRAM 13.1 GB at the end against 12.6 (peak 17.4 against 16.1); fps the same. The census projection (VRAM −1.0 GB) does not hold; both stay off and leave the memory plan.
- **Run 21, `MUD_LOOP_PROBE=1` (diagnostics): the game never started.** The launcher's shader step panicked ("forward reference outside a phi", `bitcode.rs`), and one program's panic ended the whole step.
  - ✅ Fixed, the root: in a counted compute program `Lower::run` guards the lanes past the dispatch's count (the entry branches to `body` or to `done`, which returns at once) and moves the entry to `body`; the probe's handle is made there, but `probe_finish` wrote its note at every returning block, `done` among them, which `body` does not reach. Now `done` is left out (`Lower::guard_done`); nothing of the program ran there. 19 of 25,966 programs failed (all in `XboxBvhBuilder.dll`); now all translate. `MUD_INDEX_PROBE` shares `probe_finish`, so its crash of the card at load may have the same root.
  - ✅ The test `the_loop_probe_leaves_the_lanes_past_the_dispatch_out` fails without the fix (the same panic) and passes with it.
  - ✅ The shader step (`translate::precompile`) now catches a translator panic per program: that program fails ("the translator panicked: ...", listed with its hash), the rest go on. The writer's assertion now names the instruction and the operand.
  - An ignored test `translate_a_file_as_the_cache_does` translates a game file's containers as the cache does (`MUD_TEST_FILE`, `MUD_TEST_ONLY`), for such hunts.
- ✅ **Run 21b, the loop probe (diagnostics, 2-minute walk, RT on; play-1797056323):** no program's lane reached a loop limit; the limits cut nothing seen. `MUD_LOOP_LIMITS` stays at the stage limits (which guard against card hangs).
- **Loading A/B, five launches (release; play-1797056666 to -6956):** process to world 44.3 and 43.7 s as set (the launcher's `MUD_TITLE_SLOW_CORES=2`), **39.5 and 39.0 s with `MUD_TITLE_SLOW_CORES=0`** (the load 8.1-8.5 s against 9.4, and the start screen ready about one scripted Enter sooner), 43.4 s with `MUD_LOADING_FPS=1` (❌ no effect; it hardly engaged: 595 loading frames a second against 666). ✅ **`MUD_TITLE_SLOW_LATE`, on by default (new):** the title's threads stay where they named until the world begins, then all of them go where `MUD_TITLE_SLOW_CORES` says (`cores::follow_world`, once, at the first present in the world). Two launches (play-1797057670, -7743): process to world 40.2 and 41.3 s against 43.7-44.3 (the start screen about 2 s sooner, the load 8.8-9.0 s against 9.4); "the world began ... threads=57 mode=2", and in the world the mixer runs on the slow cores as before. `0` turns it off.
- **Runs 24a-24c, speckles (diagnostics, standing, RT off, target dumps at 40 s; play-1797057853, -8434, -9072):** the spatial filter's 2560x1440 RGBA16F output (`CS_SpatialFilter(_Std)`) holds 677-682K NaN (18% of its texels) and the caustics resolve's 4.0-4.6K, whatever the multiply: as set (`MUD_LEGACY_MUL=data`, the launcher's) 680,596; ❌ `MUD_LEGACY_IMAGES=1` 681,725; ❌ `MUD_LEGACY_MUL=exact` (the console's zero rule everywhere, retranslated) 677,032. So these NaN do not come from our multiply translation. They follow the pre-pass's infinities (`CS_RayPrePass_Opaque_SSR` 295-338K a frame, the game's "no hit" marks). 📋 Whether they reach the picture (the passes that read them may treat NaN as the console's do): a reflection picture check.
- **Runs 25 and 26 (release, standing, RT on; play-1797059937, -60082):**
  - ✅ Speckles in the picture: none in the reflections at midday (car paint, windshield). The isolated pixels `claude-tools\speckles.py` finds (about 7 dark and 40 bright a frame) are the game's dithered hair and stubble, which the upscaler's temporal pass resolves; the pictures are its input. So the spatial filter's NaN do not reach the picture here.
  - 🧪 `MUD_ALIAS_TITLE_PAGES=1`: the alias pool 1,096 MB against 1,632, render targets with memory of their own 607 against 470: about −0.4 GB for render targets (not the −0.9 to −1.3 estimated). Median frame 21.5 ms both (the frame-time gate passes). The total differed by the textures streamed (launch to launch). It rides in drive E for the user's eyes before it becomes a default.
- Pipelines in play: 0 created afresh in six walks (all from our library); only the probe's run (a new translation key) made 2,294. `MUD_WARM_ALL_COMPUTE` can only show in drives; run 22 warms them once so that drive E starts with them.
- Code checks: clippy found 4 errors in `mudskipper-loader` tests (a constant assertion, three function-to-integer casts) and the workspace tests one order-dependent failure (`rt::builds::tests::with_the_switch_unset_nothing_is_made`, card tests making size slots beside it). Both fixed: the card tests and that test now share a lock (`rt::testing::card_tests`). The diagnostics tests had a second one (`overlay::shared_menu::tests::clicks_open_a_page_and_press_a_row`): `ui`'s `every_tab_builds` and `shots`' `every_tab_is_drawn_and_written` drive the same global F1 menu (the shared menu is the default); the three now share `shared_menu::MENU_TESTS` (4 of 4 full overlay runs pass, 1,503 diagnostics and 1,395 default GPU tests). `host.rs` was over the asset policy's 640 KiB (658,816 bytes): six inline test modules moved to files of their own (640,645 bytes).

**Drive D (02:01-02:05, play-1797040901, release 00:54, RT + FG, TEX_FOLLOW + WINDOWS_FOLLOW + LEVEL_MOVE_KEEP)**
- The user saw stutters, a black car or two, frame-gen shadow flicker, and big fps drops.
- ❌ **It still collapsed**, at about 02:04:25. Every A/B phase went from 25-35 ms to 70-95 ms frames.
  - The cause: the game's texture pool stayed at 3.1-3.3 GB, but our texture copies grew 5.4 → 8.2 GB in 25 s (1.75× → 2.63×), putting VRAM at 20.5 GB against a budget of 21.0.
  - ✅ Root cause (the memory agent): the follow switch blocked the drain. A copy was spared if *any* page of it stayed mapped, and moved or lowered textures keep an edge page shared with a neighbour (4 KiB slots), so 811,000 sweep skips in 25 s; the drain let only 34-117 MB per 5 s go. Placed textures went 85k → 128k. Stale reuse (1.2-1.3 GB waiting for the census) and sRGB/UNORM doubles (about 0.5 GB) added to it.
  - 🧪 Fix `MUD_TEX_FOLLOW_LEVELS=1`: a copy is spared only while all its levels' pages are mapped and unchanged; a copy lowered in place is cut to the levels still viewed; one moved or dropped is let go. Expected peak 4.5-5 GB of copies instead of 8. With `MUD_DEDUPE_EVERY_MS=2000` and `MUD_TEX_FAMILY_SHARE=1` (🧪 done; the device test proved typeless BC copies read exactly through UNORM and sRGB views).
- Before the collapse, phases 2-7 ran 21-30 ms median (33-48 fps).
- PresentMon captured it: 25,272 presents, 74% independent flip. Click-to-photon median 2.3 ms, p99 57 ms.
- 🔨 Being analysed:
  - ✅ The A/B verdicts, line waits, precompiled calls and stutter causes (the CPU agent):
    - ❌ `KEEP_BOOST`: no gain (the line is "ready but not running" only 0.2-0.5 ms a frame). `COMPARE_SKIP_RING`: draw counts differed, so it needs a standing A/B.
    - The line's 4-7 ms off the processor is our helper joins (0.8-2.4 ms), locks (1.0-2.5), kernel memory calls (0.9-1.6) and D3D12 calls (0-0.85), not scheduling.
    - ❌ Compile-ahead step b is dropped: 25,450 0x1c8 and 2,689 0x218 calls, all during loading. 84,231 pipelines were made while loading and 11 in play, with 0 fresh compiles.
    - **The stutters:** 8 freezes of 0.15-0.6 s, about every 12 s. In each, the line waited on the `host::line()` lock (or another unmarked lock) held by another thread, under VRAM pressure with 2.2-2.4 GB spilled. ✅ My walks' every-12-s stops were the `MUD_RAM_HEAPS` probe (runs 3 and 4, 2026-12-12); drive D's own freezes: 🧪 drive E carries `MUD_LOCK_HOLDS=1` to name their holder. Some 1.7-2.0 s list translations to check too.
  - ✅ Pacing (the latency agent):
    - In the world, 95% of presents are already **independent flip** (the composed 26% was loading and menus), so `MUD_DPI_AWARE` isn't needed for a direct flip.
    - Displayed frames: median 12.7 ms, p99 38 ms. Every ~12.3 s the screen stops for 1.7-2.8 s: real-frame gaps, not the pacer (see the lock stutters).
    - Judder: each present's copy waits on the card behind the next frame's work, so display times swing (2.7 then 17.5 ms). ✅ High-priority present copies: `MUD_PRESENT_QUEUE`, on by default (run 8, 2026-12-12).
    - Input to screen is about 95-105 ms at 46 fps. The title waits 12.5 ms at its present for our line, which is the slack `MUD_INPUT_SLACK` targets.
  - ✅ black cars (the visuals agent):
    - They come from "new" slots, not moves: 1.98 M of 2.06 M new-texture writes show a null view, which reads black. Examples include car BC5 normal arrays and BC7 colour arrays.
    - Moves now show gray stand-ins (59% of moves), not black.
    - 🧪 Root fix, `MUD_LEVEL_SWAP_HOLD=reads`: a read's "done" is held until its texture slots are on the card (at most 100 ms, checked every 2 ms, no serial waits). It covers 2D arrays and new textures (the view is rebuilt from the last placed view in the slot) and logs the added delay. Test: a traffic drive after the collapse fix.
  - "who holds it" (the RT agent).

**My run 1 (02:18-02:27, play-1797042258, standing still, RT on, FG off, release 02:17)**
- ✅ First launch with the new loading defaults: shaders + warm took 330.8 s once (the key backfill and first-time scan). Game process to first frame was 2.4 s.
- ✅ `MUD_LOADING_FPS=1` works: presents were held 339 times (slept 5.3 s) at 60 fps.
- ⚠️ **Series X preset dump: the live settings are BELOW the Series X preset in 10 fields** (live → Series X):
  - directional shadows 1→2, local shadows 1→2, hair 1→2, mirrors 1→2, tessellation 1→2;
  - volumetrics 1→4, water 1→4, particle lighting 1→2, water lighting 1→2, water simulation 1→2.
  - lodScale matches.
  - ✅ Cause: the launcher's saved `graphics=medium` (`MEDIUM_GRAPHICS`, choices.rs:157) holds these at 1 through `MUD_TITLE_QUALITY`. That was the user's own choice on 2026-11-30, because volumetrics cost too much. 🧪 `MUD_TITLE_PRESET=seriesx` (the exact Series X values) is compiled in the current builds, not yet run in game. Ask the user whether to go to Series X settings once speed allows.
- ❌ `MUD_RING_FROM_TITLE=check`: 3,534-3,693 ring pages written that no allocation named, plus 286-330 ranges reaching the askings. The shortcut isn't safe as is (🔨 the CPU agent is finding those writers).
- RT order: the probe hashed the game's order before our sort, so it could not see the sort working; it now reports after the sort too. The entries change almost every frame with whatever moves. Verdict: a stable order only helps where two hits tie on static scenery (LOD fade pairs, decals); it can't make top levels identical while things move. Check in a picture walk.
- VRAM steps: unknown +323 MB in the second after RT's first replacement dispatches. That fits the driver growing a queue's shader scratch for the replacements that spill most. Confirm with one `MUD_RT_PARTS=none` run; the fix would be rebuilding the heaviest spillers. The loading steps (+224/+128 MB) are pipeline memory (0.15-0.28 MB each).
- Standing, FG off: 35 fps average, displayed median 21.8 ms; still one stop of up to 2.5 s (so the stutter happens standing too, good for the lock probe). Display latency median 39 ms.

**Memory (VRAM ≤12 GB, RAM ≤16 GB in traffic)**
- ✅/🧪 `MUD_TEX_FOLLOW_TITLE`, texture copies follow the game's page map. Walk: blocks 9.9 → 4.1 GB, holes 3.2 → 0.3 GB. Traffic: drive D.
- 🧪 `MUD_WINDOWS_FOLLOW_TITLE`, windows over the pool follow the page map: −2 to −2.5 GB.
- 🧪 `MUD_ALIAS_TITLE_PAGES`, the game's own render-target aliasing: −0.9 to −1.3 GB at 4K output. Needs a frame-time A/B (DCC). Its picture check passed after one fix: history textures now keep their bytes.
- 🧪 `MUD_HASH_POOL` (−0.15 GB) and `MUD_LAND_EARLY` (−0.1 to −0.3 GB).
- 🧪 RT memory no structure holds, about 1.1 GB: the "who holds it" probe is in the drive D build. 🧪 `MUD_RT_HELD_TRIM=1`: the positions pool mapped in 64 KiB chunks instead of 1 MiB (it held 355 MB for 294 in use), work buffers sized in quarter steps with at most 16 MB idle, and fuller slab moves (about −50 MB). Build results are identical. 🧪 The ≈320 MB of leases no level owns turned out to be ended levels' memory held 160-640 MB by lists while driving, until their recycle (64 submissions late). `MUD_RT_HELD_TRIM` now lets a build list's hold go once it has run.
- 🧪 `MUD_TEX_RAM_RELEASE`, dropping the RAM copy of streamed card pages: RAM −2 to −2.8 GB expected.
  - How it works: a page is let go 30 s after it lands, if it is unchanged and nothing else uses it. Any touch refills it from the file in about 1 ms, checked against the page's hash.
  - ✅ Hardened:
    - a refill decodes before committing, so the page is open only for one 64 KiB copy;
    - all our own reads wait for the refill;
    - a refused commit backs off and pauses releasing instead of crashing;
    - `gpu_memory` is unit-tested.
- 🧪 The "unknown" VRAM jump when RT starts (571→973, 574→1029, 1430→2237 MB in three logs, within 10 s of the first RT builds):
  - Not pipelines: only 5 new ones were made in that time. The likely cause is driver scratch for the replacement programs' spills, or the driver's own build memory.
  - `MUD_VRAM_STEPS` names each step and what started in that second. A second run with `MUD_RT_PARTS=none` splits ray tracing from builds.
- RAM split: none of the existing logs summed the heaps, so the unnamed 5.4 GB (drive C peak) waits for a drive.
  - Drive C's peak, 18.6 GB of RAM: the game's own 7.15 GB (4.65 of it the pager arena), our D3D12 buffers 4.34, Rust big blocks 1.42, texture staging 0.67, command memory 0.76+, unnamed 5.45.
  - 🧪 `MUD_RAM_HEAPS=1` (build E) now splits the process heap three ways: our Rust blocks, the game's `XMemAlloc`, and the driver/D3D12 runtimes.
- **Projection in traffic with every memory switch on** (from drive C, estimates):
  - VRAM 21.6 → **14-15.5 GB**, still 2-3.5 GB over the 12 GB goal.
  - RAM 18.6 → **14.3-15.9 GB**, under 16 GB but with little margin.
  - VRAM levers found (drive C's peak census):
    - Double copies at the same address: 2,051 MB in 25,329 copies.
      - 🔨 sRGB and UNORM views of the same BC1/BC7 bytes get two copies (755 MB). `MUD_TEX_FAMILY_SHARE` gives them one typeless copy with typed views: −0.4 to −0.6 GB, 2-3 h.
      - 🧪 Stale copies after the game reuses memory for a new texture (1.3 GB) are found only by the 10 s census. `MUD_DEDUPE_EVERY_MS=2000` looks every 2 s: −0.4 to −0.8 GB.
    - Windows: 894 windows, 4,660 MB (about 2.9 GB card-mapped).
      - 🧪 The existing `MUD_WINDOW_KB=1024` + `MUD_WINDOW_UNION=1`, a 1 MiB grid, leaves out 1,640 MB no ask covers: VRAM −1.0 GB, RAM −0.6 GB. Needs a frame-time A/B.
      - 🧪 The existing `MUD_WINDOWS_QUARANTINE_MB=256` would save −0.4 GB, but it shortens the device-loss safety margin (15 s, R27). Kept at 15 s unless a walk proves it safe.
  - **Updated VRAM projection with all of these:** about **12.2-13.7 GB**. The rest is the driver's "unknown" 2.3 GB and the RT structures.
  - 📋 Also left: driver "unknown" 2.3 GB, buffers' card sides 1.0 GB, render targets 0.95 GB, swap chain and upscaler 0.4 GB.
- (The earlier projection, VRAM about 13 GB and RAM about 14 GB, is replaced by the one above.)

**Speed (in traffic the CPU line is the limit; the card idles 7-9 ms a frame)**
- ❌ `MUD_KEEP_BOOST` (no gain in drive D); 🧪 `MUD_TITLE_ANY_MASK` (coordinate with audio on the E-cores), `MUD_LINE_WAITS` (where the line waits).
- 🧪 `MUD_FENCE_WAIT`, `MUD_PATCH_AT_LOAD`, `MUD_CLZERO_FAST`, `MUD_CLWB_SKIP`.
- 🧪 `MUD_COMPARE_SKIP_RING`: small. The card's 1 ms gap before compares is the card draining the last list.
- 🔨 Ring writes taken from the game's allocator: line/copier −0.5 to −2 ms (the CPU agent, 3.5-4.5 h in all).
  - The decompile check passed: every ring writer goes through a context's allocator, on its own thread, before the list closes.
  - 🧪 `MUD_RING_FROM_TITLE=check`, which changes nothing drawn, must show 0 misses on any drive.
  - 🧪 The shortcut (`=1`, 02:25): the twin's kernel walk skips the ring pages and sends the allocated ranges instead. It falls back to the full walk if needed. Run order: `check`, then an A/B with a flip-book look for stale constants.
  - ❌ The view-range askings: nothing to cut. The ring sits in the twin region and never reaches those askings; `check` now counts it to confirm (expect 0).
- The upscaler on the async lane. The upscale plus our frame-gen prepare costs 0.82-0.87 card-ms a frame.
  - ❌ Overlapping the upscale with the next frame: the rest of the frame reads its output, so it would mean reordering the game's frame tail (4-6 h, high risk, +1 frame of delay).
  - ✅ The timing is split: the card-cost ring now shows the upscaler and our frame-gen prepare pass apart.
  - 📋 Moving the prepare pass to the lane needs copies of depth and motion plus a cross-queue wait, so it nets at most 0.1-0.2 ms. It gets written (1.5-2 h) only if a drive shows the pass at ≥0.2 ms.
- Translator review: the exact shader-code gains left come to only about 0.3-0.6 ms.
  - ⏸️ Parked: ActivateRays loses its scalar code (22,505 lane reads against the console's 1,989; 256 registers plus spills against 49).
    - The cause is register pressure (102 of 106 scalar and all 256 vector registers), not divergence: `MUD_UNIFORM_BRANCHES` made it worse.
    - A fix would take 3-5 h for an uncertain 0.1-0.25 ms.
  - 🧪 `LEGACY_USES` A/B (−0.05 to −0.15 ms). RDNA3's native zero-multiply can't be reached from HLSL (5 spellings tried).
  - ❌ 16-bit mesh outputs: AMD's compiler stores them exactly like 32-bit, so nothing to save.
  - ❌ Root-signature sharing: 0.01 card-ms (536 changes × 0.017 µs). Maybe 0.1-0.3 ms of CPU for 2-3 h; parked.
  - ✅ The "5x branches and waits" census was wrong (the console IR drops waits); the real ratio is 0.9-1.7x. The census now counts the console's machine code, and `rga-work\SETTINGS.txt` warns about the old folders.
- 🧪 `MUD_TITLE_PRESET=dump` settles lodScale (1.0 vs 0.75). It logs every setting where the live values differ from the Series X and Series S presets, by name, read-only. Any short run of about 60 s.

**Loading and stutter**
- 🧪 Loading:
  - `MUD_SCAN_SKIP`, **on by default**: skips the 44 GB shader scan when nothing changed (file sizes, times, IDs, translator key, all cache entries present). Translate goes from about 41-45 s to 1-2 s; `=0` forces a scan.
  - `MUD_WARM_OWN`, **on by default**: each pipeline keyed by its own shaders, so after a translator change only changed pipelines are remade (−140 s). The first launch backfills the keys once.
  - `MUD_DSTORAGE_BATCH=1`: one DirectStorage lock per Submit (the traffic stalls), off by default and A/B-able.
- Launch time, broken down from the 00:37 run:
  - The steps: Translate 45.8 s (B1 should bring it to about 1 s), warm 1.0 s, game start to title entry 1.5 s, title to first frame 1.6 s, first frame to start screen 6.5 s (about 400 pipeline compiles), then the load 21.3 s.
  - In the load, the first 13 s read only 48 MB/s with 0.7 busy workers while the loading screen ran at about 1,000 fps.
  - Click to world, leaving out the user's wait at the start screen, is about 33 s once B1 is in.
  - ✅ A one-line "launch times" log is always on.
  - 🧪 `MUD_PIPELINE_PRELOAD`, **on by default**: the pipeline book opens on its own thread while the image loads (−0.3 to −0.7 s).
  - 🧪 `MUD_WARM_FOLD` (on: Warm-used inside the Translate process, −0.65 s) and `MUD_FSR_LOAD_ASIDE` (on: the FidelityFX SDK loads beside the image, −0.22 s). `MUD_LOADING_FPS_BOOT` also caps the boot and start screens.
  - ✅ An A/B with the game's loader threads off the E-cores during the load (`MUD_TITLE_SLOW_CORES=0`): −4.5 s; became `MUD_TITLE_SLOW_LATE`, on by default (loading A/B, 2026-12-12).
  - ❌ An A/B of `MUD_LOADING_FPS=1` (is the 1,000 fps loading screen slowing the load?): no effect (loading A/B, 2026-12-12).
- 🧪 Compile freezes:
  - `MUD_PIPELINE_WAITED_RAISE`: the compile a game thread waits on runs at highest priority. Fresh compiles average 487 ms and peak at 2.4 s; expected 30-60% shorter. A/B in a drive.
  - `MUD_WARM_ALL_COMPUTE`: every compute program in the package is warmed (CS_RaytracingResolve's 166-215 variants stream in during play). It costs one full scan plus warm-up.
- Compile ahead, the design:
  - The game's "precompiled" calls aren't an ahead-of-time list. 0x218 is tried inline at each compute creation. 0x1c8 queues background jobs for a graphics pipeline's variants right after its creation, from the game's own `.d3d12PipelineCache` file.
  - ❌ Answering them: the console driver's private format would take days to decode, and it would hide pipelines from our book.
  - ❌ (drive D: no in-play compiles at all) The plan, if drive D's `MUD_PRECOMPILED_LOG` shows 0x1c8 calls: at each call, queue host compiles of the variants it names at low priority, so they compile during loading. 2-3 h; 0 h if there are no calls.
- The original item: `MUD_PRECOMPILED_LOG` (rides in drive D). Then compile ahead from the game's own pipeline list, to end compile freezes: 3-6 h.
- 🧪 The first world frame's 1.8 s freeze: `MUD_WORLD_READY_MB=1` (1,600 MB). The windows are made resident during loading, and whatever is unused is released 30 s into the world. Expected about −1.2 s. 🧪 `MUD_LOADING_FPS=1` caps the loading screen (900+ fps) at 60, using the game's own loading state (`title+0x764b240`). The log shows the time slept.

**Visuals**
- ✅ RT reflections + RT shadows + stand-in light, `MUD_RT_PARTS` default: midday is good. 📋 The night check is owed.
- ✅/🧪 Black flashes:
  - `MUD_LEVEL_MOVE_KEEP` works (21k moves kept); the chained-move fix is in the next build;
  - the =2 pre-made copies, `MUD_SLOT_FREELIST`, `MUD_SLOT_CAUSES` and `MUD_DEFAULT_SLOTS` are written.
- 🧪 Frame-gen shadow v4 never ran in the default path. It is now wired into our own in-between frames (`MUD_FG_SHADOW_MASK=4`, the lane's compute list, 2x).
- 🧪 `MUD_FLIP_ON_CARD`: a reflection-flicker fix (not latency, per the review).
- 🧪 Night ground black: `MUD_LIGHT_INPUTS_PROBE` plus a night pixel trace, then the fix.
- 🧪 Black shade (RT light, parked): PT9 is ready (diagnostics build, midday). `claude-tools\pt9_split.py` splits the zero rays into misses, hits that resolve to 0, and rays never traced. The line is in `black-shade-notes.md`. The environment-cube theory is dead.
- 🧪 `MUD_RT_GI_GATE` (one reflection pass; optional) and `MUD_RT_CAPS_LOG` (✅ Series X caps, never hit).
- 🧪 Stable RT instance order, for flicker of objects in reflections: `MUD_RT_ORDER_PROBE` (order changed or set changed, per second) and `MUD_RT_STABLE_ORDER` (sorts the game's two lists at the gather; checked safe, since nothing keeps an index into them). Test: stand still for 60 s with each.
- 🧪 Shader loop limits can change pictures. The console has no limit; we cap pixel loops at 128 turns, mesh/vertex at 256 and compute at 4,096.
  - Programs with data-driven loops that could be cut: 3,345 pixel, 994 mesh, 112 vertex and 1,912 compute.
  - `MUD_LOOP_PROBE=1` (diagnostics) names the programs actually cut.
  - `MUD_LOOP_LIMITS=wide` (2^20) or `=console` (none) is the fix. The risk is a card hang on uncopied data; each setting needs a cold start.

**Latency and frame generation**
- ✅ Checked: the 4K output really is 3840x2160. The upscaler outputs 3840x2160 and the copy is 1:1; only the window reads as 2560x1440 to the non-DPI-aware game.
- ❌ (not needed: drive D showed 95% independent flip already) `MUD_DPI_AWARE=1`: the window and its buffers become the screen's real 3840x2160, for an independent flip instead of desktop composition. Mouse sensitivity is unchanged. Expected −4 to −8 ms and even frame-gen steps. Tearing may show without VRR.
- 🧪 `MUD_FG_STEP_FAST` (the pacer follows faster frames at once) and `MUD_INPUT_FRESH` (a fresh poll at the frame's first read, not an 8 ms cache).
- 🧪 `MUD_INPUT_SLACK`: an input hold sized by the line's slack. It grows only while the line is the limit, halves at once if frames slow, and drops to zero in menus. Expected −5 to −15 ms in traffic.
- 🧪 `MUD_ANTILAG_FG_MARKS`: Anti-Lag 2's frame-generation marks, checked against the SDK header; driver refusals are counted.
- ✅ PresentMon is ready, with nothing downloaded. AMD's signed copy, 2.x (`C:\Program Files\AMD\CNext\CNext\PresentMon-x64.exe`), runs without admin.
  - `test-run.ps1 -PresentMon` captures the game process, and `presentmon_summary.py` gives the present mode (the DPI check), tearing, displayed-frame percentiles, 1% lows and display latency.
  - Click-to-photon fills in only when the user plays, so it rides on the user's drives.
- Note: frame generation cannot lift 1% lows; they must come from real frames.

**Audio**
- ✅/🧪 XMA seam fix (on), `MUD_APU_ASYNC`, `MUD_AUDIO_THREAD_FREE`, `MUD_XMA_PRIORITY`, WAV capture in release.
- 🧪 Audio fixes, all off until the ear test:
  - `MUD_AUDIO_FAST`: the game's audio threads stay on P-cores, ahead of `SLOW_CORES` and `TITLE_ANY_MASK`. Opus is about 2x slower on the E-cores.
  - `MUD_APU_ASYNC`, hardened: FTZ/DAZ, off the E-cores.
  - `MUD_AUDIO_PRIORITY`: the XMA decoder in the Pro Audio class.
  - `MUD_AUDIO_STALLS`: the stall sampler now works in release (it never printed because it was diagnostics-only), plus a probe of the game's mix flags and semaphore.
  - `MUD_DSP_IR_CACHE`: reverb setup cached, output bit-identical.
- ❌ libopus 1.5 in place of opus-pure: only 1.12x faster on 9,841 real-sound packets, and identical output. In the game, Opus took 23-127 µs a packet against 15-48 µs on the bench. That gap is the E-cores and load, so `MUD_AUDIO_FAST` and `MUD_APU_ASYNC` are the levers. The bench is kept in `claude-tools\opus-bench`.
- 🧪 `MUD_DSP_ASYNC`: reverb convolution on two workers off the mixer thread (4-5% of the time-critical thread). Output is bit-identical with no added delay: the game already plays the previous block's result, so the console design gives a 21 ms window.

**Carried over from the older list (not yet in the sections above)**
- 🧪 Async compute, `RECORD_THREADS=5; COMPUTE_QUEUE=2`: card −1.2 ms standing, but the walk lost 20% on the CPU line. Kept as the 8-thread version (a game patch, several hours) or the partial "upscaler on the async lane" above.
- 🧪 Defaults still to decide after one A/B each:
  - `KEEP_OTHER=2` (black flashes halved in drive A);
  - `TEXTURE_SPLIT` v2;
  - `READY_BEYOND_SPARES` (night3 M1);
  - `ASK_COLD` (night3 M2, 40 s phases).
- 🧪 Translator comparisons queued: `LEGACY_USES` (card −0.05 to −0.15 ms) and `CBV_RAW`, a cold-start A/B each.
- 🧪 Speckles (NaN), root found. The pre-pass's own translation is fine.
  - The ~27,000 infinities look like the game's own "no hit" marks in its RG16F output, not ours. A one-run ISA listing (`tests/isa_listing.rs`) would settle it.
  - The ~350 NaN were another texture's bytes in shared memory, already fixed by `MUD_ALIAS_WHOLE`.
  - The last ~197 come from the default `MUD_LEGACY_MUL=data`, which assumes texture reads are finite, so the spatial filter's 0 × ∞ gives NaN where the console gives 0.
  - The exact fix already exists: `MUD_LEGACY_IMAGES=1` (in the cache key, so its first start retranslates). A/B in a diagnostics run.
- ✅ Pool discards wiping history, under `ALIAS_TITLE_PAGES`. Every re-take discarded the texture's bytes (e.g. the irradiance cache's 256×256 history). Fixed under the same switch: each 64 KiB tile records its last owner, and a texture keeps its bytes when it still owns all its tiles, as on the console. Unsafe with `MUD_COMPUTE_QUEUE` (off by default).
- 📋 The black shaded side of car paint: the car, terrain and road vertex stages take ambient light from the 1×1 lighting volume, which reads zeros. That is the same root as the night ground, and the light-inputs probe covers it. If the volumes really are missing, title-convention stand-ins for data formats (plan R3.1) are the fallback: 🧪 `MUD_STANDIN_TITLE=1` (one channel → white, two channel → flat normal; `=2` also whitens one-channel floats, but not the occlusion depth).
- ✅ RAM split, drive D at 02:03:50: 13.07 GB (commit less the card), under 16. Game memory 5.84 (texture pool CPU window 3.60), process heap 2.71, our D3D12 buffers 1.25, Rust big blocks 1.24, the game's other heaps 0.82, command memory 0.81, images 0.58, staging 0.32, unknown 0.94.
- 📋 The line's askings: page-reset cost and the view-batch guards (overlaps the ring-writes item; let `LINE_WAITS` decide).
- 📋 The desktop changing resolution or refresh rate mid-session (it went to 1920×1080 at 59-72 Hz once): the DPI/full-screen work above should settle it.
- Fallback work when the user is away: update the existing old-engine MVFG from the Desktop `mvfg-new-engine-plan.pdf`.

**Ruled out:**
- inline packets;
- job spin;
- the plan's CCD placement (the PC is an i9-14900KF);
- top-level reuse for speed (0.2 ms);
- the state-list barrier change (0.1-0.35 ms);
- RT structure eviction (70 MB);
- the GI-gate bytes as the light switch;
- the cube-texture shade theory;
- a "drop draws while compiling" mode.

**Tests waiting on the user:**
- drive D (release build 00:54; traffic). It carries:
  - textures, windows and black flashes with the chained-move fix;
  - the `KEEP_BOOST` and `COMPARE_SKIP_RING` A/Bs;
  - RT "who holds it";
  - `LINE_WAITS`, `PRECOMPILED_LOG` and `FRESH_WHY`.
  
  `TITLE_ANY_MASK` is held back until the audio E-core fix.
- an ear test: `MUD_AUDIO_FAST=1; MUD_APU_ASYNC=1; MUD_AUDIO_PRIORITY=1; MUD_DSP_IR_CACHE=1; MUD_DSP_ASYNC=1; MUD_AUDIO_STALLS=1` against an empty box, leaving several menus (needs a new build);
- the frame-gen v4 drive (`MUD_FG_SHADOW_MASK=4`, now wired);
- the DPI-aware drive (`MUD_DPI_AWARE=1`: present mode, sharpness, mouse feel);
- the latency A/Bs: `MUD_LATENCY=1; MUD_AB=20,MUD_FG_STEP_FAST,MUD_INPUT_FRESH`, then `MUD_LATENCY=1; MUD_AB=20,MUD_INPUT_SLACK,MUD_ANTILAG_FG_MARKS` (standing, then traffic);
- a night run (light inputs);
- the render-target aliasing A/B;
- RAM-release drives;
- a latency drive;
- RT order: stand still 60 s, probe, then sort (can ride with another walk);
- probes that can ride any drive after the next build: `MUD_RING_FROM_TITLE=check`, `MUD_TITLE_PRESET=dump`, `MUD_VRAM_STEPS=1`;
- RT start with `MUD_VRAM_STEPS` (and once with `MUD_RT_PARTS=none`);
- speckles: a diagnostics A/B of `MUD_LEGACY_IMAGES=1` (with `MUD_SHADER_SAVE` for the ISA listing); compare the spatial filter's NaN counts;
- loop limits: a diagnostics run with `MUD_LOOP_PROBE=1`, then pictures with `MUD_LOOP_LIMITS=wide` (cold start);
- compile freezes: `MUD_AB=20,MUD_PIPELINE_WAITED_RAISE` in a drive with fresh compiles, and one scan plus warm with `MUD_WARM_ALL_COMPUTE=1`.

**00:15 (12-12), the engine review from the decompile, merged from four read-only agents.**

Memory:
1. `MUD_TEX_FOLLOW_TITLE`: done. In a walk the blocks are 4.1 GB (1.54× the pool) with 0.3 GB of holes; drive D is next.
2. Windows over window A follow the page map: −2 to −2.5 GB (memory agent, now).
3. R2.2, the game's own render-target aliasing: −0.9 to −1.3 GB at 4K (memory agent, next).
4. RT memory no structure holds: −1.1 GB. The probe is in the 23:58 build.
5. R2.6, dropping the RAM copy of uploaded textures: −2 to −2.8 GB RAM.
6. Command memory and hash buffers: −0.45 GB.

Projected in traffic: VRAM about 13 GB at 4K output (about 10.5 GB native), RAM about 14 GB.

Speed (in traffic the CPU line is the limit; the card idles 7-9 ms a frame behind it):
7. `MUD_KEEP_BOOST` plus the line's off-processor breakdown (CPU agent, now).
8. `MUD_TITLE_ANY_MASK` (CPU agent, now).
9. The card's idle gap before the compares, 0.6-1.1 ms.
10. The upscaler on the async lane, 0.3-0.8 ms.
11. Ring writes taken from the title's allocator.
12. State lists, mesh packing and translator ranges.

Visuals and stutter:
15. Black flashes: moves are the cause. `MUD_LEVEL_MOVE_KEEP` is written but its hook did not install in game (byte clash, being fixed). Phase B and `MUD_SLOT_FREELIST` are written.
16. Compile ahead from the game's own pipeline list (device 0x1c8/0x218 answered E_NOTIMPL today): the log first (visuals agent, now).
17. Night ground: `MUD_LIGHT_INPUTS_PROBE` plus a night pixel trace (visuals agent, now).
18. Black shade: the environment-cube theory is dead (the console runs with FLAG=1 too); PT9 is next.
19. The Series X preset dump, for lodScale.

Ruled out:
- inline packets;
- job spin;
- the plan's CCD placement (the PC is an i9-14900KF);
- top-level reuse for speed (about 0.2 ms);
- dropping draws while a pipeline compiles.

**23:20, drive C (the user, traffic, RT + FG; play-1797030984.log):** "it felt good but it did collapse".
- fps ran 40-47, then 21-38, then 6-8 at the end.
- VRAM in use climbed 6 → 22 GB, reaching the 21.6 GB budget.
- Texture blocks reached 9.9 GB (3.2 GB holes), while the game uses about 3-3.5 GB of textures; 2.5 GB of windows sat in PC memory.
- The `WINDOWS_FIRST` A/B came out even (on mean 33.7 ms / median 22.8 against off 30.8 / 25.1), so it stays off.
- The fix that targets the cause is `MUD_TEX_FOLLOW_TITLE` (being written).

The 22:45-22:51 picture walks of the reflections + stand-in default at midday look right: no hang, 35-58 fps walking. The night check is still owed (the script's picture save failed).

The decompile plan's "GI gate" bytes turned out to gate only one reflection pass, so `MUD_RT_PARTS` stays the way the RT light is turned off.

**22:30, work resumed on branch feature/amd-engine-upgrade-menus with the game's decompile plan** (`Desktop\mudskipper-decompile-plan.pdf`; chapter 12 is its roadmap). Agents are writing:
- `MUD_RT_GI_GATE`: the game's own switch for no RT light (R1.1); also `MUD_RT_CAPS_LOG` (R0.3, Series S caps check).
- `MUD_TEX_FOLLOW_TITLE`: texture copies follow the game's page map (R2.1, VRAM −3 to −5 GB); also VRAM by owner (R0.10) and the launcher preset fix (R2.3).
- `MUD_SLOT_CAUSES`, `MUD_LEVEL_VIEW_SWAP`, `MUD_LEVEL_SWAP_HOLD`: black flashes at their source (R0.6, R2.4, R2.5).
- `MUD_FLIP_ON_CARD` and `MUD_FENCE_WAIT`: reflection flicker, latency and the spinning GPU wait (R1.2, R1.8).

Waiting on the user: my picture walk of the reflections + stand-in default (asked first), then drive C (memory), the frame-gen v4 drive, and the audio ear test.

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

## Results 2026-12-14 (the fps plan's switches, now on by default)

**The two drives (heavy traffic, release, every new switch on but `MUD_CORE_RULES` in the first):**
- **00:28** (round 1, play-1797208072, recording 002821): `MUD_AB` flipped `MUD_PRESENT_EARLY=auto` alone, 15 phases each way: 39.8 → 41.4 fps (mean 25.15 → 24.15 ms, p90 33.2 → 31.4). Round 1's `auto` took the lead-in as the time to the title's first submission after its release, which came at once (a small one) in 83-94 % of frames, so the budget stayed at 2 ms while our line stood 6.6-7.6 ms a frame at nothing.
- **01:13** (round 2, play-1797210788, recording 011335, 0 errors): `MUD_AB` flipped `MUD_CORE_RULES=turn` and `MUD_PRESENT_EARLY=auto` (4-5 phases of each combination): neither 39.1 fps, core rules alone 40.5, early release alone 39.8, both 39.1 (median 24.84 → 23.71 ms, the best of the four). Heavy traffic with early release + core rules: **36.3 → 42.7 fps, 1% low 10.2 → 21.0**. The user: "it felt really good"; all nine made default.

**What each switch did (01:13 unless said):**
- `MUD_PRESENT_EARLY=auto` (default `auto`): round 2's lead-in (until our line, having stood at nothing, gets its next work) read about 10.5 ms, so the budget went to its 8 ms top; the title let go 5.7 ms sooner on average (the longest 10.3 ms), once a frame; releases held for the flip rule 0-0.5 a frame, none let go unchecked.
- `MUD_CORE_RULES=turn` (default `turn`; nothing on AMD processors, with one core kind or with `MUD_CORE_PLAN`): the line's late helpers and urgent translators on the fast cores; +1.4 fps alone in the A/B.
- `MUD_UNFOLD_EARLY`: 6.9 submissions a frame unfolded by the translating thread (1.3-1.4 ms taken off the line), 1.1 by the line at their turn.
- `MUD_PRESENT_OFF_LINE`: the line's part of a present 0.19-0.21 ms (00:28: 0.46) against 1.8-2.2 ms before; the present thread 0.38-0.45 ms each; no waits, no failures.
- `MUD_QUICK_TAKES`: about 4,500-5,000 refreshes a line said "nothing new" from the bound (7.9-8.8 GB of ranges not walked); still about 45,000 walked.
- `MUD_DEPTH_PRECISE`: 28 calls a frame, 22 depth textures moved, 27 full drains of the card avoided (1 left).
- `MUD_UP_COPY_QUEUE`: 4-8 uploads a frame, 0.7-2.1 MB, through the copy queue; none refused for room.
- `MUD_STATE_FOLD`: 1-6 uploads a frame in 1-2 front lists; 0-1 state lists not made.
- `MUD_RT_COMPACT_LONG`: 6,588 short-lived bottom levels built as asked (no compaction paid) by the end.

**Findings:**
- In heavy traffic the frame follows the title's busiest thread (correlation 0.83-0.87 per frame) more than our line: what is left is mostly the title's own work, so further line cuts give less.
- The write-watch benchmark (`crates/mudskipper-gpu/tests/ask_split_bench.rs`): the askings do not scale across threads (split over threads they are no faster); the cost is resetting pages while other threads run, not the asking.
- The lazy close of lists (`CLOSE_LAZY`): not built (unsafe), so no switch reads it.
- `MUD_BAKE_HURRY`: never ran (00:28: 0 moved ahead, 0 translated by the waiting thread a frame); stays off. `MUD_UP_QUEUE`, `MUD_RT_FAST_TRACE=1`, `MUD_RT_COPY_ONE` stay as they were (untested).

## Results 2026-12-14 14:53 (two visual fixes, now on by default)

**The drive** (release, play-1797259953, recording 145300; Extra `MUD_RT_HOST=1; MUD_RT_UNTRACED_SHADOWS=1; MUD_MESH_SPLIT=0`): 0 errors, 0 pipelines dropped, no speed lost. The user: "shadow flicker is gone and the car problem is fixed"; both made default (the user: yes).
- **Car paint and mesh by screen position = the mesh split.** The parked cars drawn white, without paint, with a spike behind a wheel, depending on where they stood on the screen, came from the split of over-cap mesh programs into four host groups. Now `MUD_MESH_SPLIT` translates them unsplit by default on AMD cards (other makers' cards keep the split; `1` splits everywhere, `0` nowhere). A program whose unsplit pipeline the driver refuses is translated split and made so from then on (once per program in the log, counted). The form is in the shader cache key: the unsplit translations keep the key `MUD_MESH_SPLIT=0` gave, the split ones the old default key: settings already run with `MUD_MESH_SPLIT=0` (the 14:53 drive's) are served at once; any other settings translate every shader once on the first AMD run after the change.
- **Flicker = the untraced RT dynamic shadows.** With host RT tracing reflections only, the title's local-light shadow trace still ran with every ray missing, its traced half "lit" each frame (30 Hz flicker on light-pool and shadow edges). `MUD_RT_UNTRACED_SHADOWS` (now on by default, `0` off) turns the title's ray-traced moving shadows off in memory for the run, only with `MUD_RT_HOST=1` and `MUD_RT_PARTS` without shadows; saved settings untouched. 👀 Untested: with RT fully off the same chain probably runs with every ray missing and may flicker too (not changed).
- **Pictures exposure fix** (`MUD_REC_PICTURES`): the recording's exposure is measured again once 90 pictures in a row lie more than 2 stops from it; a dim fade-in first picture had washed out (and tinted green) a whole recording while the screen was right. Recording tool only, no effect on the game's picture.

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
| The fps plan's nine (2026-12-14): `PRESENT_EARLY=auto`, `CORE_RULES=turn`, `UNFOLD_EARLY`, `QUICK_TAKES`, `PRESENT_OFF_LINE`, `DEPTH_PRECISE`, `UP_COPY_QUEUE`, `STATE_FOLD`, `RT_COMPACT_LONG` | the user's drive 01:13: heavy traffic 36.3 → 42.7 fps, 1% low 10.2 → 21.0; "it felt really good" |
| Mesh programs unsplit on AMD cards (`MESH_SPLIT`, 2026-12-14, with a split fallback per refused program) | the user's drive 14:53: the parked cars' paint by screen position fixed, no speed lost |
| Untraced RT moving shadows off (`RT_UNTRACED_SHADOWS`, 2026-12-14, with `RT_HOST=1` and reflections only) | the user's drive 14:53: the 30 Hz shadow flicker gone |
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

## 👀 Look at later: work the engine could stop doing (the user, 2026-12-12: "is there anything we can remove from the engine that will speed it up?")
From the release run play-1797088305 (about 23-24 ms a frame). Each needs a 1% lows A/B before it goes, since some of it keeps pictures right. The CPU sweep's "can be removed" list will be added here.
- **Copying back, 2.8-4.7 ms a frame** (1.4 MB of the card's results read back for the CPU): find which readbacks nothing reads. The largest candidate.
- **Copies, 4.3-4.6 ms a frame** (11-12 MB of title memory uploaded): the "compare" and its hashing (69 MB of buffers) that decide what changed; a cheaper way to the same answer.
- **Diagnostics left on in release** (e.g. the "renderer port 7 (MUD_PORT_JOURNAL=1)" line every second): small, probably under 0.5 ms.
- **Periodic sweeps** (the census, the stale-copy look every 2 s, the ledgers): small on average, but possible spikes for the 1% lows.
- **Old switches checked on hot paths**: tiny each.
- From the CPU sweep:
  - 👀 **`MUD_VRAM_OTHERS` sampler** (`others.rs`: Windows' "GPU process memory" counters every 5 s and at each budget change, 6 samples in 0.5 s at one change): those counters walk every process's GPU memory in the kernel and are known to hitch; only a log line and the F1 panel use it. **Default off.** No risk, ~10 min.
  - 👀 Texture census (22-52 ms walk every 10 s on its own thread): keep the dedupe part; the statistics-only parts could go. Small.
  - RAM census (every 10 s): measured no effect before. Optional.
  - The per-second lines: keep, fix the writer (C3). The port 7 journal line: saves nothing measurable.
  - 👀 Info lines on hot threads (`shadow.rs:9174` ~10 a second, texback 4 a second, "first bind" bursts): lower to debug.
  - Keep: the ocean read-backs (boats float on them), the copy-backs, heap sync and twin walk (correctness; other threads, not the critical path).

## 👀 Look at later: the full-sweep findings (the user, 2026-12-12: "what ever they find add it to the todo list and we will work on it latter")
Four sweeps over the decompile (Desktop\test.c) and the decompile plan, findings only: CPU frame time and 1% lows; texture streaming and queues (blue roads, black flashes, black cars); shader and render bugs (light and shadow flicker in the real frames, shader streaming hitches); HLE RAM, threads and stability (the 32 GB commit, P/E core placement). Their ranked findings are added here as they report.

**HLE sweep: RAM, threads, stability (2026-12-12, no code changed):**
- ✅ **The "32 GB commit" is mostly the card's memory:** the AMD driver charges VRAM (16-18 GB) to our process commit. RAM by the plan's measure (commit less the card's) peaked at **14.9 GB, under the 16 GB goal**; the working set at 16.2 GB. It falls when VRAM falls. In RAM: the title's memory 5.2-5.9 GB, Rust big blocks 1.4, our D3D12 buffers 1.25, command allocators 0.68, staging 0.38, unknown 6.1 (heaps, driver, stacks).
  - 👀 A run with `MUD_RAM_HEAPS=1` splits the 6.1 GB unknown (no code).
  - 👀 Segment heap for the exe (IFEO `FrontEndHeapDebugOptions`=0x08): maybe a few hundred MB; A/B the frame time (no code).
- 👀 **F1 (high, 1% lows): the pager's commits and decommits take the whole title-memory remap write lock** (`xmem/pager.rs:411`, `:426` → `title_memory_remapping()`), nested under the title's own pager lock: it waits on every texture read of title memory, and title threads wait behind it. 400-990 commits + 400-990 decommits a second, 21-64 ms a second inside them; presents-apart maxima of 300-357 ms nearby (suggestive). Fix: (a) the range lock call `title_memory_remapping_at` (neutral without `MUD_REMAP_RANGE_LOCK`), (b) the longest change and longest lock wait in the PAGER line, (c) A/B the existing `MUD_REMAP_RANGE_LOCK=1`. 20-30 min, then a run.
- 👀 **F2 (high): commit/decommit churn in the pager's arena** (`pager.rs:529-558`, `:560`): about 1,000 a second come and go while the total stays flat; each decommit is an address-space lock plus a TLB shootdown over 32 threads, each commit zero-fill faults. Also the GPU side's arena guards: 1,500-4,600 VirtualProtects a second and 117-340 write exceptions. Fix: a warm pool (a new switch, proposed name PAGER_KEEP_MB, try 256): freed pages stay committed and are reused first; or decommit outside the locks. Up to 256 MB more RAM; check the title never relies on zeroed pages. 1.5-2.5 h.
- 👀 **F3 (medium): the title's job workers on E-cores in the world** (`MUD_TITLE_SLOW_CORES` mode 2, decided by loading times, not 1% lows): an in-world A/B of mode 2 against 0 judged on 1% lows. No code; one run.
- 👀 **F4 (low): XAsync starts one OS thread per delayed callback and per pending operation** (`xasync.rs:237`, `:856`): count them first (10 min); one timer thread if frequent (45-60 min).
- 👀 **F5 (low, leak): `WALLS_FILES` grows by one per DirectStorage open, never shrinks** (`dstorage.rs:167`, `:912`). 10-15 min.
- 👀 **F6: no long-session measure:** handle and thread counts every 10 s. 15-20 min.

**Render and shader sweep (2026-12-12, no code changed):**
- 👀 **R1 (high): lights and shadows flicker in the real frames.** After waiting for the flip of frame F-2 or F-3, the title reuses its per-frame constant blocks in place (pairs and threes: `DAT_1475e7640 + (frame&1)*0x80`, `DAT_1475df268 + (frame%3)*0x48`); on the console a flip means the card has finished that frame, ours is a clock tick, and our card reads those blocks in place (`MUD_PORT_CBV_KEEP=1`), so 2-4 submissions behind it can read the next frame's lights. Card-bound traffic is where the user sees it. The fix exists, never driven: **`MUD_FLIP_ON_CARD`** (`frame/flip.rs`, off). Test: a traffic drive with `MUD_AB=30,MUD_FLIP_ON_CARD` (the "flip after the card" line). Risk: some fps when card-bound. 15-20 min to read the drive.
- 👀 **R2 (high): the alias pool's discard wipes history the title reads.** Every take from the undefined layout is discarded (1,482,301 takes, `kept=0`), 54% of them (`own_pages` 795,785) on pages no other member used since, which the console would keep (the irradiance cache's history: 69% of its radiance zero in an earlier run). `MUD_ALIAS_TITLE_PAGES` (now on) keeps only plain 2D members. Fix: `MUD_POOL_KEEP` on by default (keeps bytes only where the same copy owned every block); one `MUD_POOL_READ_FIRST` run to list the rest. 20-30 min.
- 👀 **R3 (to check): seven of the title's own RT programs keep their structure walk under host RT** (`CS_IrradianceCache_ShadowTrace_WithFar`, `..._GatherVBuffer_WithFar`, `CS_Primary_GatherVBuffer_WithFar`, `CS_ScreenProbes_TraceRays_..._WithFar`, `CS_GatherAlphaVBuffer_WithFar`, `CS_LaserLightShadowRaytracing`, `CS_CollisionRaytraced`), assumed to read a root of zeros (`contract.rs:586-593`, `parts.rs:14-20`); a non-zero root (streamed console structures, one built by the title's own function) would give light that changes frame to frame, and links to the device-removed crash above. A probe of the roots: 30-45 min + a run.
- 👀 **R4 (lower): depth textures shaders write (the lights' shadow maps):** writes through heap-indexed views are not seen (`host.rs` `twin_use`, about 8595); the depth plane is never copied back to its twin (`record_twin_copy`, about `host.rs:2509`) though "cleared as depth 847x". A counter first: 30 min.
- 👀 **R5:** 201 "a texture picked by index was found changed since its upload" re-uploaded 4 frames late; 35 descriptor slots our tracker missed (old view until the fallback scan). No dropped swizzle found for the blue roads. (For the streaming sweep.)
- ✅ **Shader streaming is not a 1% lows cause now:** 0 draws dropped without a pipeline, 0 pipeline waits, 83,585 known from earlier runs.
- 👀 13 "read too early" warnings in 2 min (`MUD_PLACED_OTHERS` exists).
**Texture streaming sweep (2026-12-12, no code changed):** the title writes a slot again only after its streaming batch finished (`FUN_144ecc510` from `FUN_14555eb70`), and puts its own null view in for a non-resident texture: so a newly written slot showing gray, null or the wrong texture is our upload timing. Today: about 160 gray stand-ins a second while driving where a texture was shown (21,902 switched to another texture, 1,460 to another size, ~3,800 refused by `MUD_KEEP_MOVED`); null views (black) only 28-61 a run; another texture of the same format shown (`MUD_KEEP_DATA`) 61k-114k a run.
- 👀 **S1 (likely main cause of the gray, blue and white flashes): just-written slots lose their time to the rest of the pass.** `aside_texture_pass` (`draw.rs:2594`) starts one clock for the pass; `texture_pass` (`draw.rs:5174-5205`) times the just-written piece against it + 4 ms unless `MUD_WRITTEN_SPAN_MS` > 0 (default 0, `draw.rs:10355`), so a piece starting late stops at its first slot (`Why::Spent`) and the submission's 3 ms wait ends with them gray. "The frame's bytes or time spent" is the largest reason written slots missed the next submission (80,368 of 167,859). Fix: `MUD_WRITTEN_SPAN_MS=3` by default (its A/B: no fps cost, `log.md:608`), `MUD_REWRITES_FIRST=1` by default (order only, never tried), and a count splitting time from bytes. About half the gray-after-texture flashes. 20-30 min.
- 👀 **S2: the blue road is solid RGB blue with harsh flat edges (the user, 2026-12-12), not the gray stand-in lit by the sky** (the sweep's guess, wrong: the stand-in is 0x808080 and no stand-in, clear or fallback of ours is pure blue; a flat normal map in a colour slot would be lavender, not pure blue). Suspects for a pure blue patch: a texture read with the wrong channel mapping or format (one channel landing in blue, the others zero), a decal or road layer drawn with a wrong blend or write mask, or a render target's stale contents. Next: catch it: a diagnostics drive with Shift+F11 around the moment (or F2 with pictures) so the draw that paints it can be read; `MUD_STANDIN_MAGENTA=1` in the same drive still rules the stand-ins in or out (the blue unchanged: not ours). The black flashes: S1 and the magenta drive as before.
- 👀 **S3: slots switched to a texture whose copy has fewer levels show gray instead of a blurrier picture** (263,348 in one run; `MUD_LEVEL_VIEW_SWAP` covers only the same texture). a new switch (proposed name CLAMP_OTHER): show the copy clamped to its levels, ask for the rest, redo the slot when written. 1.5-2.5 h.
- 👀 S4: re-test `MUD_LEVEL_SWAP_HOLD=reads` with `MUD_LEVEL_SWAP_HOLD_MS=150` after S1 (it failed at its 100 ms cap: data reaches the card 104-148 ms after landing). One drive.
- 👀 **S5: upload stalls:** staging blocks freed and made again (146 made, 18 alive; `pool.rs:163-218`; `MakeResident` at `pool.rs:230` up to 22.5 ms): a new switch (proposed name STAGE_PLACED) (placed upload buffers in heaps made resident once). 1-1.5 h. Also ~700 MB of copies let go and asked for again within 5 s (for the VRAM work).
- 👀 S6: 871,984 slots in one run had a card copy but nothing proved it current (`resource.rs` `there_now`, `soft.rs:864` `unchanged_since`); the digest check rescues 101,841. A count by reason first. 30-45 min.
- Black cars: not null views (almost none); S2's magenta drive separates stand-ins from `MUD_KEEP_DATA`, the title's own null view and the RT black shade.

**CPU sweep: fps and 1% lows (2026-12-12, no code changed; play-1797088305, 46 fps, 21.7 ms):**
- Where the frame goes: our submitting line is the CPU critical path, 16.5 ms a frame (14.5 preparing: the write watch 4.0, lists' steps 5.5 with 15.5k of 15.9k refreshes copying nothing, card plan 1.4, copies 0.8), on the processor 75% of it; then 3.7 ms idle waiting for the title's next frame (most of it the title's 1.7-2.0 ms restart after its present), while the title waits 13.1 ms at its presents. The copy-back (4.2 ms), heap sync (5.4) and twin walk (2.2) are on other threads: load, not the critical path. The process uses 13-17 cores' time; translating the lists 115-165 ms of thread time a frame (48% on E-cores).
- 👀 **C1: return the title's present a little earlier** (`queue/behind.rs:370` `wait_presents`, `:1308`, `:1576`): once the line has begun the frame's last submission or has ≤ ~2 ms left, so the title's restart overlaps our work. −1 to −2.5 ms a frame while the CPU line is the limit (+5-10% fps there); up to ~2 ms more input latency. 1-1.5 h.
- 👀 **C2: A/B the existing `MUD_QUICK_TAKES` alone** (`watch.rs:153-177`): 6,543 refreshes a frame walked page by page to find nothing. −0.5 to −1.5 ms on the line. No code; one `MUD_AB` walk.
- 👀 **C3: logging blocks its thread and writes twice** (`mudskipper-core/src/logging.rs:28-39`: unbuffered to stderr and to the play log under a mutex, ~95 lines a second plus bursts from hot threads). A writer thread; no stderr copy when the play log is on. Under 0.2 ms average, but removes disk-stall spikes. 30-45 min.
- 👀 **C4: residency waits for new memory** (`host.rs:500-560`): 2,200 waits, up to 8.8 ms each (`pool.rs:1726` new texture blocks, `resource.rs:5407`, `pool.rs:1883`; `card_plan.rs:226` 2,785 small buffers of their own). Make blocks ahead on the ripener; place the small buffers in blocks. Removes up to 9 ms spikes. 1-2 h.
- 👀 **C5: name the 186-357 ms stalls** (4 of 14 five-second windows; the audio DSP gap 51-133 ms in the same windows, so a process-wide stall): the next run with `MUD_LOCK_HOLDS=1`, and an always-on 1 ms heartbeat thread logging its gaps over 30 ms. **This is where the 1% lows are.** 20-30 min.
- 👀 C6: the pager arena's commits, decommits and guards: 0.5-1.5 ms a frame on title threads (which have 13 ms of slack), not the stall cause in this log; see the HLE sweep's F2.
- C7: translation's CPU load (descriptor tables 62% of it; indirect execution 17.5 µs a call) is the main way to raise the line's on-processor share (the plan's W1-W11).
  - 🧪 Built 2026-12-12: **`MUD_TABLE_READ_MEMO`** (off; `1`, or `check` to count differences): entries of tables made afresh or found made in their list go through the list's entry memo, as direct entries do. The `MUD_THIN` line ends with "found done N of M" (`check`: "of them changing the list ... 0" expected) and "copies' tables changed" a frame. Expected −3 to −10 ms of thread time a frame.
  - W1-W11 otherwise built or settled (W1/W4/W5 built, W2/W6 measured losses, W3 not the translator's, W7-W9 the memory agent's, W11 dropped). A whole-table memo for direct tables was weighed and left: the entry memo's lookup measures 12-18 ns, so at most −2 to −5 ms. Shared counters bumped per draw (renderer port 5's, about 50k a frame in bursts) cost nothing measurable in a 24-thread bench at that rate; the memo stamp's counters are read-mostly.
  - 👀 The largest translation lever left is fewer tables made afresh: the existing **`MUD_PORT_CBV_COPIES`** (off, never A/B'd alone: −820 such tables a frame in one walk, about −8 to −20 ms of thread time) and `MUD_TABLE_TEMPLATES` (off for an old workaround; its check is prepared in plan-waste.md).

- ⚠️ The user's drive E and F logs were rotated out of the logs folder by my test launches (copies of drive E and the crash in my scratchpad). Keep copies of the user's drive logs from now on.

## 🧪 Test plan for the build of the whole to-do list (the user, 2026-12-12: "when they are all build il test all of them at once then il report my findings then we will turn them all off and test each one indevidualy")
1. My checks after one clean build (only once every helper has reported): all new switches off = today's good build; everything on starts and runs; the FG on/off cost (`MUD_AB=20,MUD_FSR_FRAMEGEN`); the memory items' lines.
- ⚠️ **My runs of the 17:02 build (all helpers' work in):** (1) release, mode 2 flipped live by `MUD_AB=20,MUD_FSR_FRAMEGEN`: the device lost at world entry, 2 of 2 (play-1797095078 and the next), 2 ms after a switch to "1 frames for one"; the diagnostics build with the same settings ran clean (play-1797095183: mode 2 paced 0.3-0.6 ms off, gap frames shown 1-2 per 5 s), release with mode 2 steady ran clean (play-1797095369). (2) Everything on (Test A's line), release, 2 min running: clean, 0 errors, 0 stalls over 30 ms, every switch's line present; the walkers' roots all zeros (`MUD_RT_WALKER_ROOTS`: R3's assumption holds); `MUD_PRESENT_EARLY` 4.7 ms sooner a frame; ~33-38 fps, VRAM 16.3 GB (play-1797095476). (3) Defaults, mode 2 steady, 2 min running: **a GPU hang 70 s in** (the drawing queue stopped 56 s, a present waited 56 s, the stall watcher's first catch: 35.5 s; TDR; hang dump kept; play-1797095674). Both sent back to the two-modes work (the present queue's order mark, live mode changes). Test A waits for those fixes.
- ⚠️ **Test A1, the user (play-1797096940, release 17:25, everything on): the ground had parts fully green and others fully blue; characters' necks normal → blue → normal → green → normal.** Solid single-channel colours: a texture reading the wrong data or channels. In that run `MUD_POOL_KEEP` kept 298,256 members' bytes and `MUD_CLAMP_OTHER` showed 3,241 slots from another copy. My 10 s recording on foot with everything on (rec-1797097313) found no solid green/blue blocks (`colorpatch.py`): not reproduced. The user: turn off what made it and test again. **Test A2: the nine switches that can change which texture or data a draw sees taken out** (`MUD_POOL_KEEP`, `MUD_CLAMP_OTHER`, `MUD_TABLE_READ_MEMO`, `MUD_PORT_CBV_COPIES`, `MUD_QUICK_TAKES`, `MUD_LEVEL_SWAP_HOLD`, `MUD_SWEEP_KEEP_RECENT`, `MUD_PLACED_OTHERS`, `MUD_PLANE_TWIN_CLEAR`); the single tests find which.
- ⚠️ **Test A2/A3, the user (release 17:25, the 20 switches; play-1797097406, play-1797098479):** "it felt slower", then "pretty bad stuttering", then "the whole thing feels a little worse since we turned on all of these switches". Found: (1) A2's late slowdown (22-27 fps) was memory: ours 21.7 GB (texture blocks 8.2 GB, ~2.5x the title's pool) while another program cut the budget to 22.3 GB; `MUD_VRAM_SQUEEZE` let go 4,407 textures (1.1 GB) in 25 s, their re-uploads doubled the copies (34 MB a frame): no collapse (drive E's was 7-9 fps), but #18 (texture copies growing in fast traffic) is the root. Averages otherwise as before (31.8 fps against 33.2 in the judged run, pacing 0.84 against 0.92 ms off); input lag 80-110 ms with defaults too (our pacer's way, as drive E's with FSR). (2) A3's stutter: **gap fill (mode 1) firing with 2x on** (40-62 gap frames a 5 s once real frames got uneven at ~28 fps), each dropping the next frame's in-between frames: steps 10-12 ms off. **Fixed: gap frames only while 2x is off** (`host/multi.rs`, `count == 0`). Also: `MUD_PAGER_KEEP_MB=256` too small (still 864 decommits a second). Next: the baseline (empty Extra box) for the user; switches back one at a time.
- ❌ **The user's verdict on the new switches (2026-12-12 ~18:25): "turn off all the switches i think they are all bad".** After the 6 low-risk picks (`MUD_PRESENT_EARLY`, `MUD_STAGE_SHELF`, `MUD_RESIDENT_AHEAD`, `MUD_FG_LEAN_VECTORS`, `MUD_FG_SWAP_LAST`, `MUD_CENSUS_LEAN`; play-1797099466) "theres hitches and visual bugs" (the logs: 45.8 fps, pacing p95 1.94 ms, 0 stalls, against the switches-off run play-1797099046: 39.8 fps, p95 3.56 ms, 0 stalls; scenes differ), then the 3 memory ones alone, then all off. The Extra box is empty; every new switch stays off by default. Still on by default from earlier today: #19 `MUD_LAZY_TWINS`, #20 `MUD_RT_WORK_REUSE`, #21 `MUD_VRAM_SQUEEZE`, #22's six, S1 (`MUD_WRITTEN_SPAN_MS`, `MUD_REWRITES_FIRST`), `MUD_VRAM_OTHERS` off, FSR frame generation removed, `MUD_FG_GAP_FILL` (only with 2x off).
2. **Test A, the user: everything on** (release build; frame generation toggle on in F1 for part of the drive, off for part; mode 1 gap fill is on by default). Extra box:
   `MUD_PRESENT_EARLY=1; MUD_RESIDENT_AHEAD=1; MUD_STAGE_SHELF=1; MUD_POOL_KEEP=1; MUD_CLAMP_OTHER=1; MUD_PLACED_OTHERS=1; MUD_SWEEP_KEEP_RECENT=1; MUD_PLANE_TWIN_CLEAR=1; MUD_PAGER_KEEP_MB=256; MUD_XASYNC_TIMER=1; MUD_INPUT_SLACK_DELTA=1; MUD_READBACK_AT_LOCK=1; MUD_CENSUS_LEAN=1; MUD_TABLE_READ_MEMO=1; MUD_PORT_CBV_COPIES=1; MUD_FG_LEAN_VECTORS=1; MUD_FG_SWAP_LAST=1; MUD_FG_LAST_HUDLESS=1; MUD_FG_FOLD_KEEP=1; MUD_FG_BATCH_BARRIERS=1; MUD_FLIP_ON_CARD=1; MUD_QUICK_TAKES=1; MUD_REMAP_RANGE_LOCK=1; MUD_RT_HELD_TRIM=1; MUD_WINDOW_KB=1024; MUD_WINDOW_UNION=1; MUD_LEVEL_SWAP_HOLD=reads; MUD_LEVEL_SWAP_HOLD_MS=150; MUD_RT_WALKER_ROOTS=1; MUD_LATENCY=1`
   Left out of A on purpose: `MUD_FG_RECORD_THREAD` (it turns the gap frames off: its own single test), `MUD_RECORD_THREADS=5; MUD_COMPUTE_QUEUE=2` (my thread-cost check first), `MUD_TITLE_SLOW_CORES=0` (its own A/B), `MUD_STANDIN_MAGENTA` (diagnostic drive), `MUD_RT_SKIP_WALKERS` (crash isolation only), `MUD_FG_PASS_TIMES`/`MUD_SHADER_COSTS` (measurement overhead; my run). Already on by default: today's #19-22 and S1, `MUD_FG_GAP_FILL` (mode 1); FSR frame generation is gone.
3. **Then each item alone, numbered** (filled in as the helpers report):
   - **GDFG modes (built, `gapframe.rs`, `framegen.rs` rewritten, `present_queue.rs`):** FSR/FFX frame generation removed (FFX DLL calls, its swap chain, its interpolator and fallback; the switches FG_OWN_PACER, FG_SKIP_PREPARE, FRAMEGEN_VERSION and FRAMEGEN_DEBUG removed; `MUD_FG_SHADOW_MASK=3` now off); every frame through our lane on a plain flip-discard swap chain (same present mode: 3 buffers, tearing, sync 0). The 16:02 device loss explained: a plain swap chain's buffers written on another queue than its own lose the device at the first present (FFX had hidden it): every present's list now runs on the swap chain's queue; a card test presents 6 frames, an ignored one reproduces the loss. **Mode 1 `MUD_FG_GAP_FILL` (ON by default; `0` off) with `MUD_FG_GAP_LATE` (1.25 of a frame):** a late real frame's gap filled by the last frame carried forward along its own motion (extrapolation: no added latency for on-time frames), at most one a real frame; UI never moved; holds the frame when unsure (no HUD-less picture, menus, camera cut). ~0.2-0.4 ms a frame of routing, ~0.35 GB VRAM. Not shown as frame gen on (the fps counter counts real frames). **Mode 2** = the F1 toggle (`MUD_FSR_FRAMEGEN` name kept), the same lane and pacing as the judged release. Look: no device loss in either mode; mode 2 still perfect; gap frames better than a held frame (screen-edge stretch turning fast, behind cars, the shadow under the car); input unchanged in mode 1. Log: "gap frames (MUD_FG_GAP_FILL ...)" every 5 s, "not made" near 0, making time under ~3 ms. Note: `MUD_FG_RECORD_THREAD=1` disables gap frames.
   - **`MUD_PRESENT_EARLY=1`** (C1, `queue/behind.rs`): the title's present returns once the line has begun the frame's last submission or has ≤ 2 ms left. +5-10% fps only where our line is the CPU limit; up to ~2 ms more input latency (could be neutral: `MUD_SUBMIT_FRAMES=1` lost before). Look: smoothness, feel of input; log "the title's present let go before its frame was sent (MUD_PRESENT_EARLY ...)" (ms gained = latency added).
   - **`MUD_RESIDENT_AHEAD=1`** (C4, `pool.rs`, `card_plan.rs`): 4 ready texture blocks kept beside the spares cap; the compare's hash buffers placed in ready card-side blocks. Fewer 9-20 ms residency stalls; ~96 MB more VRAM. Look: hitches; log residency "by place" `card_plan.rs:226` near 0, "MUD_RESIDENT_AHEAD on: ... hash buffers placed".
   - **`MUD_STAGE_SHELF=1`** (S5, 30 s; `pool.rs`): empty staging blocks kept made and resident on a 128 MB shelf for the next taker. Removes most of the up-to-40 ms `MakeResident` calls; up to 128 MB more RAM. Look: hitches while streaming; log "empty blocks kept made MUD_STAGE_SHELF".
   - **`MUD_POOL_KEEP=1`** (R2, existing; `poolheap.rs` line split by kind): the alias pool's non-plain members (levels, slices, 3D, castable) keep their bytes where the same copy owned every block (~851k own-page takes discarded today). Lighting history kept (the irradiance cache's 69% zero light). Look: indirect light steadier/brighter in shade; corrupt blocks on targets (the risk). Log: `other_members_kept` near `other_members_own_pages`.
   - **`MUD_CLAMP_OTHER=1`** (S3, new `descriptor/host/clamp_other.rs`): a slot switched to a texture whose copy lacks the asked levels shows that copy clamped (blurrier for a moment) instead of gray, only when proven current. Look: fewer gray flashes on newly streamed textures. Log: "(MUD_CLAMP_OTHER), since the start: N shown at once ..."; if "not proven current" dominates, S6's fix is needed first.
   - **`MUD_PLACED_OTHERS=1`** (existing, now A/B-able): fixes "read too early" (bytes right in its tests); costs waits or card copies. The "read too early" counts don't drop (taken at recording); judge by "steps done on the card instead of waiting for flights".
   - S6 (no switch): a count by reason of slots whose copy nothing proved current (`soft::Unproven`); likely reason: memory outside the runtime's streamed-pages table. Proposed fix not built: a new switch (proposed name SHOW_KNOWN_WATCHED) (1-2 h + a run).
   - ⚠️ `descriptor/host.rs` is ~654 KB against the 640 KiB asset-policy limit: little room left.
   - **`MUD_PAGER_KEEP_MB=256`** (F2, `xmem/pager.rs`): freed arena pages stay committed (up to the cap) and are handed out again without VirtualAlloc; the GPU side told of unmap/remap exactly as before; no zeroing needed (the decompile's pool hand-out fills nothing). Most of the ~1,000 commits+decommits a second go; up to 256 MB more RAM. Look: hitches while streaming; gray or wrong textures (stale bytes, the risk). Log: PAGER line's commits/decommits drop, "warm pool (MUD_PAGER_KEEP_MB) a second: ...", broken invariants stay 0.
   - **`MUD_XASYNC_TIMER=1`** (F4, `xasync.rs`): delayed callbacks on one timer thread, pending operations on the pool. Read the always-on "XASYNC threads started a second" count first; under ~1 a second it doesn't matter.
   - **`MUD_INPUT_SLACK_DELTA=1`** (`lowlag/slack.rs`): the input hold grows where it doesn't cost the line (each growth judged by the idle time it causes, undone if it hurts), menus by the title's own work under 2 ms. Up to ~16-21 ms less input age in traffic. Look: input feels more direct, fps the same. Log: "MUD_INPUT_SLACK_DELTA, the last 5 s:", non-zero holds in traffic; with `MUD_LATENCY=1`, "the input read to the real frame" falls.
   - ✅ The latency measurement bug, fixed (always on, measurement only; `latency.rs`): presents the hook never saw left a FIFO 16 behind for good (frames paired 8 apart after drive E's hitch); now matched on the same thread. Check: with `MUD_LATENCY=1`, "the card done to the real frame handed to the system" stays a few ms after a hitch.
   - (`MUD_PAGER_KEEP_MB` zeroes each warm page when it is handed out again, as a fresh commit's are: no stale bytes, the user's ask; about the cost of the zero-fill faults it replaces.)
   - **`MUD_READBACK_AT_LOCK=1`** (`readbacks.rs`; needs `MUD_READBACK_EVENTS` on): the readback objects' copies (7,482 a 10 s, 162 MB) land at the title's next lock on them instead of on the relay; a copy a newer one covers before any lock never lands. ~0.1-0.4 ms a frame off the relay (fences told sooner). Look: exposure/auto-brightness as before (cutscenes not too dark), no stale HUD or ocean values. Log: the READBACKS line's "waiting for a lock (MUD_READBACK_AT_LOCK on) ...".
   - **`MUD_CENSUS_LEAN=1`** (`resource/census.rs`): the 10 s census skips what only the TEXTURES statistics line uses (the dedupe's work identical). Removes 28-52 ms of thread time every 10 s under each part's lock. Loses the TEXTURES statistics line. Log: "TEXTURES (MUD_CENSUS_LEAN): ...".
   - ✅ Always on: hot-thread info lines to debug (`shadow.rs` ~35/s, pipeline "first bind", texback); the shader translator's two switches cached per heap index (`emit/heap_first.rs`). The rest of the hot paths were already cached. The compare/hashing item: nothing left to save (0.15 ms); the copies' 4.3-4.6 ms is the write watch, which `MUD_QUICK_TAKES` addresses.
   - **`MUD_TABLE_READ_MEMO=1`** (`draw.rs`, `descriptor.rs`): tables made fresh or found made (~4,400 a frame) made readable through the list's existing entry memo (as direct entries already are). About −3 to −10 ms of translation thread time a frame (of 115-196). First a short run with `=check` (behaves as off, counts would-be skips that changed the list: must be 0). Log: the `MUD_THIN` line's "through the memo (MUD_TABLE_READ_MEMO ...)", total translation thread time.
   - **`MUD_PORT_CBV_COPIES=1`** (existing, never A/B'd alone): ~820 fewer fresh tables a frame, ~−8 to −20 ms of translation thread time: the biggest translation lever left. `MUD_TABLE_TEMPLATES` (off for an old workaround; its picture check is in plan-waste.md).
   - ✅ #25 crash guards, always on (log only at a device loss; new `host/loss.rs`): submissions in flight and each queue's last completed fence instead of "nothing of ours was running"; RT events in a ring of their own in the loss trail; the fault address looked up as a title address (reservations, VirtualQuery, title buffers/windows); heaps in the allocation record (diagnostics builds). **Diagnostics launches now use `MUD_D3D12_DRED=light` (breadcrumbs: the pass that faulted gets named)**; cost unmeasured (a few % of card in diagnostics only; `MUD_D3D12_DRED=faults` for the old way).
   - **`MUD_RT_WALKER_ROOTS=1`** (R3 probe, mine, diagnostics or release): per walker program every 5 s, whether the roots it walks are zeros; a WARN with the first 32 bytes if not.
   - **`MUD_RT_SKIP_WALKERS`** (existing; crash isolation only: probes and light may go stale or black; `MUD_AB=30,MUD_RT_SKIP_WALKERS`). Not for the all-on test.
   - **Frame generation savings** (each byte-identical in a card test of 7 scenes x 4 frames, three-frame on and off, unless said): **`MUD_FG_LEAN_VECTORS=1`** (FG1, ~69 → 34 reads a pixel, +0.5-1 fps), **`MUD_FG_SWAP_LAST=1`** (FG2, +0.2 fps), **`MUD_FG_LAST_HUDLESS=1`** (FG4, NOT bit-identical: never more than 1 of 255, ~1% of bytes in one scene; +0.25-0.5 fps; look at the first frames after pause, menus, alt-enter, fast turns), **`MUD_FG_FOLD_KEEP=1`** (FG5; only frames without a HUD-less picture once FG4 is on), **`MUD_FG_BATCH_BARRIERS=1`** (FG7), **`MUD_FG_RECORD_THREAD=1`** (FG8, `host/multi/later.rs`; 0 fps while the card is the limit, 0.2-0.4 ms off the line thread; look: pacing lane_late/left-out no worse, no hitches), **`MUD_FG_PASS_TIMES=1; MUD_SHADER_COSTS=1`** (per-pass card times in the recording's OURS line; measurement). All on: frames look the same (no ghosting, HUD and minimap still), real fps +1-2. Always on with every switch off: the passes' root signature binds 8 descriptors instead of 7 (null view for the unused output; all interp tests pass) — my all-off check confirms the look is unchanged.
   - 👀 Bug seen (not fixed): in the `vectors` shader `prm.z > 1.5` returns the edge-light map before `prm.z > 2.5`, so debug view 7 ("Sources") shows the light map. Debug only.
   - Async compute with five recording threads (no code; B3-2 gained ~1 ms of card standing, clean picture): first `MUD_RECORD_THREADS=5` against the defaults on a heavy walk (mine: frame mean, p99, "stood at nothing"); if five threads cost under ~1 ms, the user's drive with `MUD_RECORD_THREADS=5; MUD_COMPUTE_QUEUE=2` (watch: device removal, flicker; "waited for the compute queue, by why").
   - `MUD_FLIP_ON_CARD` (light/shadow flicker), `MUD_QUICK_TAKES`, the title's workers on E-cores (`MUD_TITLE_SLOW_CORES` 2 against 0), `MUD_WINDOW_KB=1024; MUD_WINDOW_UNION=1`, `MUD_RT_HELD_TRIM=1`, `MUD_REMAP_RANGE_LOCK=1`, `MUD_LEVEL_SWAP_HOLD=reads; MUD_LEVEL_SWAP_HOLD_MS=150`, the magenta drive (`MUD_STANDIN_MAGENTA=1`, Shift+F11 on a blue road, diagnostics build), `MUD_RAM_HEAPS=1` (mine), the segment heap (mine).
- ❌ **Async compute with eight recording threads: not buildable safely** (its helper stopped after the reverse engineering, 2026-12-12; details in plan-systems.md B3b "Step 1 result"): the "twelve" is the title's context index (a 16-bit mask at rva 0x75E_7EB8, an index 0-11 at `ctx+0x12190`, 473 instructions read it); every texture's state record is sized by it (`0x84 + subresources × 12 × 8`, its header's per-index stamps packed before fixed fields), with ~300 other 12-entry arrays; eight threads with async need 17 indexes, and past 12 the title writes outside every one of them. The only variant that fits (eight drawing threads, async on three) is unproven. Use five threads with async instead, if the A/B above pays.

## 👀 Look at later: frame generation's cost (the user, 2026-12-12: "it lowers real performance ... anything we can do ... without hurting how well it works and how good it looks?"; findings only)
- **Cost today (estimated, no FG-off run in the kept logs):** the card is the limit (the game's queue 91-95% busy), so FG's card time comes off real fps: our lane ~1.6-2.2 ms a real frame (measured, overlapped), the game-queue copies ~0.3-0.5 ms, the extra present ~0.1-0.2 ms: **~2-3 ms of a 25 ms frame, 5-12% of real fps** (40 with FG ≈ 42-45 without). CPU 0.3-0.4 ms (not the limit). Memory 0.6-1.1 GB. No serialization: the game's queue never waits for the lane. Nothing can move from 4K to 1440p without changing pixels (vecflow already 1080p; only `vectors` and `keep` are 4K, on 4K inputs).
- 👀 **First, measure (no code):** a release standing launch with `MUD_RT_HOST=1; MUD_FSR_FRAMEGEN=1; MUD_AB=20,MUD_FSR_FRAMEGEN` (+ `MUD_SHADER_COSTS=1; MUD_REC_AUTO=1` for the lane's and prepare pass's card times). Per-pass times need ring pairs around each pass (15-20 min).
- 👀 **FG1: skip unused work in the `vectors` shader** (`interp.rs` ~996-1145): the 3x3 HUD loop is read only where the UI does not cover exactly, the UI cover loop only in its branch, the static check's 10 samples only past its threshold, covered pixels return before motion sampling: ~69 → ~32 fetches a typical pixel. Bit-identical (prove with a card test comparing old and new output). +0.5 to +1 fps. 40-60 min.
- 👀 **FG2: swap last and before-last instead of copying** (a 4K F16 copy a frame): bit-identical. +0.2 fps. 20-30 min.
- 👀 FG3: without the FidelityFX swap chain (done 2026-12-12 with the two modes: FSR frame generation removed, the own pacer the only way, its switch gone): +0.15-0.3 fps; pacing to re-judge.
- 👀 FG4 (not bit-identical, lowest bit in some pixels): read the last frame from its RGBA8 HUD-less slot. +0.25-0.5 fps. 30 min.
- 👀 FG5: fold `keep` into `vectors` (identical, −0.03-0.06 ms, 45-60 min); FG6: present from the title's buffer (+0.15 fps, medium risk, 1.5-2.5 h); FG7: batch the lane's barriers (−0.02-0.05 ms); FG8: the lane's recording off the line thread (0 fps while the card is the limit).
- Identical items together: ~0.5-0.9 ms, **+1 to +1.5 fps (3-4%)**, a quarter to a third of FG's cost; the rest is the 4K composite and the motion search themselves.
- 🔨 **Built 2026-12-12 (no game run yet), each behind its own switch, all off by default:** FG1 `MUD_FG_LEAN_VECTORS`, FG2 `MUD_FG_SWAP_LAST`, FG4 `MUD_FG_LAST_HUDLESS` (not to the bit: at most one level, ~1 % of points in the darkened test scene), FG5 `MUD_FG_FOLD_KEEP`, FG7 `MUD_FG_BATCH_BARRIERS`, FG8 `MUD_FG_RECORD_THREAD`, per-pass card times `MUD_FG_PASS_TIMES` (with `MUD_SHADER_COSTS=1`, the OURS line). Card tests (`interp.rs`) render 7 scenes × 4 frames with and without the three frames, each switch off and on: FG1/2/5/7 and all together the same to the byte. 👀 Next: the user's test, all on together, then each alone.

## 👀 Look at later: input slack (#23) and the device-removed crash (#25) (log analysis, 2026-12-12)
- ❌ **`MUD_INPUT_SLACK` is not a default: it never ran in the world.** Drive E's A/B (`MUD_AB=30`): 22 holds in about 2,900 world frames with it on (all in the first 10 s). Its gate (`lowlag/slack.rs:173`, `EMPTY_TITLE_MS` 1.5 ms at `slack.rs:80`) needs the line idle under 1.5 ms, but in traffic the line was idle 2.0-4.8 ms a frame, so the hold never grew, while the title waited 20-23 ms at its presents. On and off phases differ only by drift (28.5 → 34.2 ms a frame over time). Its only holds were in the pause menu (12-13 ms frames; `MENUS_MS=8` misses a 12 ms menu).
  - 👀 Possible: up to about 18-21 ms less input age if the gate judges the change in idle time the hold causes rather than an absolute level (30-45 min, then a drive).
  - 👀 Measurement bug: after 89 latency records were dropped at drive E's 10:22:13 hitch, "card done → real frame handed over" jumped to a constant 185-300 ms (7-8 frames); likely a pairing offset in `latency.rs:120-135` (`KEPT=64`), not real lag. Drive E's latency numbers after 10:22:13 are unreliable (20-30 min to check).
- ⚠️ **Device-removed crash (play-1797080240, once in three launches):** a page fault at `0xa9928e000`, an address nothing knows: D3D12's own lists (alive and recently freed) and our record of every allocation (47,943 alive, 20,066 gone) are empty there. So most likely (~80%) a garbage or out-of-range GPU address, not a resource freed while in use. Most likely source (~50%): the ray tracing right after re-entering the world: a 1.3 GB rebuild (425 bottom levels, 848 top, 171 rehydrated, 8 compacted) 2 s before; the fault 4.2 GB past our newest buffer (an RT work buffer made 100 ms earlier); six title RT programs that walk structure memory now holding the host's structures (`rt/bind.rs:578-596`, the walker warning), among them `3592426e3e9142d8 CS_Primary_GatherVBuffer_WithFar` (the earlier "RT hang in 3592…" track). Places: `rt/sparse.rs:855` (structure chunks unmapped after 2 s idle; the gap before the crash was about 2 s), `rt/work.rs:510`, `rt/pool.rs:262`.
  - 👀 Guards to catch it next time (45-60 min): diagnostics launches with `MUD_D3D12_DRED=light` (names the list and command; this launch had none); look the fault address up as a title address too (`host.rs:7868`); fix the misleading "nothing of ours was running" text (`host.rs:1206-1221`: 9 submissions were in flight); RT events (builds, rehydrates, compactions, chunk unmaps) in the trail; heaps in our allocation record (`host.rs:2673-2681` keeps only resources).
  - 👀 A/B switch that skips the six walker programs while host RT is on, to see whether the crash goes away (20 min).

## 🏗️ Later
- Frame-gen input latency (the user's last item).
- Async compute with 8 threads (a game patch, several hours of my time, only if needed).
- RT structure memory (−0.6 to −1.2 GB VRAM).
- RAM heaps split.

## Outlook
- With the split, port 5 and async compute: about 40-44 fps average while driving, 1% lows near 30.
- 45 fps 1% lows: unlikely with an exact picture.
- Memory: RAM about 15-17 GB likely after the memory fixes; VRAM about 14 GB, with 12 GB hard.
