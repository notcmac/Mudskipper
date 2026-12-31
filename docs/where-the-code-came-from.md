# Where the code came from

The CMAC Engine (`nvidia/cmac`) started from LarpCity's cmac and has taken work from many community projects since. This page lists that work change by change: the project, the author, the source commit or pull request, the licence, what was taken, and the file or switch it became here. What was read and left is listed too, so that nobody has to look twice.

**This log runs to 22 December 2026.** Everything taken since then is in [CREDITS.md](../CREDITS.md) in the same detail: its sections dated 24 to 26 December, and [Parts taken for 3.0.0](../CREDITS.md#parts-taken-for-300--2026-12-30).

[CREDITS.md](../CREDITS.md) names every project in one table, and the repository's [LICENSE](../LICENSE) is the licence of the whole. Some places in the code carry the same source in a comment.

How to read it:

- Sections are in the order the work was done. "Taken" is in our code, "Already here" had reached us before or in another form, "Not taken" was read and left. A few sections have only some of these.
- `#1234` is a pull request or issue of the project the section or line names. Commit ids are that project's, not ours.
- "Ours" marks what was added or changed here on top of the taken work.
- Files without a folder are in the crate that holds them, mostly `nvidia/cmac/crates/cmac-gpu`, `cmac-shader`, `cmac-hle` or `cmac-core`. Paths and defaults are those of the day given; later sections change some of them. The current default of a switch is in [environment-variables.md](../nvidia/cmac/docs/environment-variables.md).
- "The title" is the game the engine runs.
- Where a project states no licence in the section, or an author is not named, the source at hand did not say. If you know better, or your work is here and not named rightly, please open an issue.

## LarpCity (cmac), the engine this one started from, at deb2a0d (2026-12-05)

Project: cmac, LarpCity's engine (CNF-Larp). Repository: `https://github.com/gamingwithhomie/larp.git`, commit `deb2a0d` (2026-12-05, "Merge pull request #185"). Licence: GPL-3.0-or-later, like Mudskipper.

### Taken

- The whole engine source, first from the older CNF-Larp source (CNF-Larp v2026.12.05), then moved the same day to commit `deb2a0d`. nvidia/cmac
- With that version came: the UI memory pool sized for a custom resolution (its issues #7 and #14), PlayStation prompts, mods, HDR, Streamline frame generation, NVAPI, mouse and keyboard play, and a stall guard for three refused lighting programs on NVIDIA (its v1.1.1).
- The launcher starts the engine the way LarpCity's own `launch.ps1` does. apps/mudskipper/src/launcher/cmac.rs
- Third-party crates pinned by its `Cargo.lock`, from crates.io: `iced-x86`, `tracy-client`, `tracy-client-sys`, `windows-targets` 0.53 with its stubs, `loom`, `generator`, `scoped-tls`, `rustversion`, `valuable`.
- Microsoft's Agility SDK runtime 1.620 (`D3D12Core.dll`, `d3d12SDKLayers.dll`): redistributable, placed beside the built program, not in the source. `SDL3.dll` came from cmac's own package.
- Ours: cmac's hand-written replacement for compute shader 191ecaed66eea3b1 is not used on NVIDIA cards, where the driver's compiler did not finish it; the translation is used. cmac-gpu/src/shader_replace.rs, `CMAC_NV_KEEP_REPLACEMENTS`
- Ours: adaptive triggers are on by default where a PlayStation pad is connected, and are sent through SDL. gameinput/playstation.rs, gameinput/sdl.rs, `CMAC_DS_TRIGGERS`

## Mudskipper and Darner parts put into the engine (2026-12-05 and 2026-12-06)

Projects: Mudskipper (GPL-3.0-or-later); the Darner tree; a Darner + cmac merge tree (`darner_cmac_merge`). The source of this record gives no repository, commit or licence for the last two here.

### Taken

- Mudskipper, `crates/mudskipper-gpu/src/nv/static_samplers.rs`, itself from the Darner tree: static samplers are made in one order every run, and a cached pipeline is used only where its samplers' places match. cmac-gpu/src/pipeline/static_samplers.rs, `CMAC_SAMPLER_ORDER`
- Darner (`apps/darner/src/play.rs`): making pipelines in a separate process before play. The launcher does the same with cmac's own preload mode (`CMAC_PRELOAD=1`). launcher/cmac.rs, `MUD_CMAC_PRELOAD`
- The Darner + cmac merge tree: its rule for which quad-mask pipeline variants are built at the menu (`GraphicsState::target_set`). pipeline/make.rs
- The Darner + cmac merge tree, `rt.rs`: the ray tracing on/off row. `CMAC_RT`
- Mudskipper: the Cheats tab, with the same game functions and byte checks. cmac-hle/src/title_cheats.rs
- Mudskipper: the look of the F1 menu and of the on-screen panels. cmac-gpu/src/overlay/glass.rs (this file was removed again on 2026-12-06)

### Not taken

- On the older CNF-Larp source only, not needed in the newer version: Mudskipper's audio (`audio.rs`, `apu.rs`, `dsp.rs`, `dsp/convolve.rs`, `xma.rs`) and its back buffer pool check (`crates/mudskipper-loader/src/resolution.rs`).
- Mudskipper's Lighting tab: its settings belong to Mudskipper's own renderer.

## Mudskipper tree "Mudskipper(1)" merged (2026-12-06)

Project: a second Mudskipper tree, received as the archive `Mudskipper(1).zip`. The source of this record names no author, repository or commit for it.

### Taken

- Where only that tree had changed an engine file, its version was taken.
- cmac's own text panels in Mudskipper's menu colours, with new `perfpage`, `pictures` and `script` modules. overlay.rs
- The translated F1 menu (`locales/*.json`) and the choice between the New and Classic menu styles. settings/menu.rs
- Launcher: `MUD_ENGINE` picks the engine on any card; sharpening, graphics preset, window and HDR are handed to the engine's settings files; `CMAC_SMALL_CARD`, here only with `MUD_CMAC_SMALL_CARD=1`.
- Engine switches: `CMAC_COMMIT_VALVE`, `CMAC_COMPILER_GUARD`, `CMAC_SKIP_EMPTY_LISTS`, `CMAC_DSP_STEREO`, `CMAC_CARD_BUFFERS`, `CMAC_DSTORAGE_WAKE`.

## LarpCity AMD line, release/amd-v1.3.1 (2026-12-10)

Project: LarpCity, branch `release/amd-v1.3.1`, read on 2026-12-10. Licence: GPL-3.0-or-later.

### Taken

- Anti-Lag 2: upstream's `cmac-gpu/src/antilag.rs` as it is. `CMAC_ANTILAG2`
- Upstream issues 353 and 430: no live quads, against device removals. cmac-shader, `CMAC_NO_LIVE_QUADS`
- Upstream issues 151 and 636: `CMAC_HEAP_FIRST_LANE`, a twin of Mudskipper's `MUD_HEAP_FIRST_LANE`. cmac-shader
- Upstream issue 1119: `CMAC_BVH_FENCES` (a twin of Mudskipper's `MUD_BVH_FENCES`) and `CMAC_COHERENT_VIEWS`. cmac-shader; `set_host_amd` is told by cmac-gpu/src/host.rs

### Not taken

- `CMAC_LOOP_EXIT` and `CMAC_JOIN_EDGES`: speed only; they reshape every program's control flow.
- `CMAC_EVEN_PACING`: off by default upstream, not specific to AMD.
- The second try with 32-lane forms (`translate_for_host`, `lower::with_forced_wave32`, `host_runs_wave64`, `CMAC_HOST_MAX_WAVE`, `CMAC_HOST_WAVE`), the compute-program retry without early-outs, and `CMAC_DEFER_DISCARDS`.

## LarpCity release/v1.3.1 (2026-12-10)

Project: larpcity/larp, branch `release/v1.3.1` (fetched 2026-12-10), the commits that are not on its `main`. Licence: GPL-3.0-or-later.

Most of this line had already come in with a sync on 2026-12-09. `fov.rs`, `screenfx.rs`, `sessionwatch.rs` and `residency.rs` are byte for byte the release's. `larp-hle/src/weather.rs` differs only in its credits: names were trimmed, so that no title's name is in this repository.

### Taken

- `b9dc437` (#4585): the crash entry `+0x2473e88` in the troubleshooting page; the code (alias pool at the most pages its count holds) was already here. apps/cmac/src/hooks.rs
- `c97c2fe`: no low `stream_budget` advised for 6 GB cards; the setup and troubleshooting pages.
- `5633e8b`: cmac's commit is RAM in use plus VRAM in use; FAQ and troubleshooting page.

### Already here

- `3c47b30` (#4650): alias pool heap at the render targets' priority. `CMAC_RESIDENCY_ALIAS_POOL`
- `5d4fcd9`: field of view rows. cmac-hle/src/fov.rs
- `2a22a4c`, `0ce1a25`, `ac0a31f`: film grain, lens flares, motion blur and vignette rows. The three HDR rows and `0ce1a25`'s HDR precedence rule are left out, as HDR was removed here.
- `58a568f`, `92add2a`, `7a487cf`: weather fix, as `58a568f` left it. cmac-hle/src/weather.rs, `CMAC_WEATHER_FIX`
- `5ec740d`, `203218d`, `e1f99ec`, `314dc6d`, `091ee39`, `4683f8d`, `4ab3303`, `cb7c026`.
- `3e29efd`: the session watch line. `a228b4f`: recommended settings, without its texture lines, third-party tool advice and first-start question.

### Not taken

- `2b07e5f`, `5ae2263`: OptiScaler and MFG Unlocker; those tools are not used or recommended here.
- `e142346`: the release line's radicle mirror workflow; CI only.

## LarpCity main, deb2a0d to d540178 (2026-12-10)

Project: larpcity/larp, `main` at `d540178` (fetched 2026-12-10), the 730 commits since `deb2a0d`. Licence: GPL-3.0-or-later. 460 of them were already here for 85 % or more of their lines; 202 were missing. The source names no authors for them.

### Taken

- Whole (43 commits: mostly crash and correctness fixes for descriptor slots, ray tracing barriers, shadow and streamed-buffer races, DirectStorage references, audio heap bounds, thread ending and storage free space), listed in the next four bullets.
- `c9aa30a`, `bf9ae05`, `a50d6a4`, `fcf0591`, `a57e501`, `e9ff69c`, `b0d219e` (#5499: streamed geometry committed whole in VRAM on cards of 14 GiB or more), `f22954e`, `d4592b3`, `e40a9eb`, `0435ab0`, `e221ce2`.
- `db1f46b`, `a16867f`, `323edde`, `45a1509`, `86ae459`, `14f5212`, `cdaa2a7`, `6b741ae`, `5ef4c22`, `d6fd79f`, `0f50bf7`, `54ffb81`.
- `63fe8f6`, `1795a0d`, `d7af456`, `40f252a`, `2fb9fe5`, `8c8b71e`, `35b8afa`, `b7a5de9`, `c7f224e`, `9c4b900`, `a7a68eb`, `d63d3e0`.
- `875b100`, `3fe1d51`, `7158a12`, `f2f86d2`, `7d8c67e`, `1af474e`, `06f513b`.
- #5264, `aa24b01`: a torn save manifest no longer displaces the last complete save. xgamesave.rs
- #4499, `8f49177`: commit headroom sampled on guarded pipeline completions. pipeline/make.rs
- #5548, `a0820f3`: crash report reads validated. crash.rs
- #5260, `f6ce6b9`: ray-traced local shadows take effect at the next start. cmac-game settings.rs
- #5152, `caa414f`: a blank start variable leaves the choice to the F10 menu. cmac-hle settings.rs
- #5348, `4daa5d7`: known cause and fix under documented crash addresses.
- #5559, `d540178`: `insertq` run natively where it first faults (Intel processors). `CMAC_PATCH_INSERTQ`; Mudskipper's twin is `MUD_PATCH_INSERTQ` (console_insn_insertq_thunk.rs). Ours: its thunk page stayed executable while a new thunk was written.
- #936, `60cf468`: small fed-heap writes joined before upload staging. `CMAC_HEAP_COALESCE`
- #5399, `0605797`: upload buffer retirement deduplicated, `slots_showing` batched. texevents.rs
- #5497, `6ba21c8`: read-only layer root SRVs marked `DATA_STATIC_WHILE_SET_AT_EXECUTE`. pipeline/host.rs
- #5401, `4f8d396`: AMD root signatures with constants first and unused stages denied, on AMD cards only. pipeline/host.rs, `CMAC_ROOT_CONSTANTS_FIRST`, `CMAC_ROOT_DENY_UNUSED`
- `ed3fa31`, `a8ad2c1`: third-party repack and download-client wording taken out of the FAQ, the troubleshooting page and the README.
- Ours: upstream's `CMAC_KEEP_WORLD_LOAD` (off upstream) is on here, and returns before its memory sample once past its 256 pipelines. pipeline/make.rs

### Not taken

- `tools/*` (measure, queue-report, pr-groups, frame-report) and CI.
- `ee741fe`, `0890fd3`: MFG Unlocker paths.

## LarpCity, button prompts and right-stick keys (2026-12-10)

Project: larpcity/larp, five commits and their prerequisites. Licence: GPL-3.0-or-later. The source names no authors. The prompt files (`cmac-game/src/prompts.rs`, `prompts/*.rs`, `cmac-formats/src/abc.rs`) are upstream's at 06fed83, apart from three clippy fixes.

### Taken

- 69cb4e3: prompts follow the last device used. `CMAC_PROMPTS`, `CMAC_CONTROLS`
- 30f036e: cached hint icon classes switch too.
- 478d13d: right-stick keys in F10 / F1 > Controls. mouse.rs
- b1e5ab9: multi-key layouts, with D-pad and stick groups as separate caps.
- 06fed83: vector mouse-button icons and directional mouse-move icons.
- e4ee60a: copied sprites get ids no character of the movie has.
- b020a17: a sprite copy reads a placement's character from its own body.
- 9c4b900: the movie parser's end-tag check, which came with the `main` fixes of the section before.

## Community forks of cmac, performance parts (2026-12-10)

Projects: a larpcity/larp pull request, DropItLikeItsHot and wizardslop, all GPL-3.0-or-later. For this set of ports, nothing comes from the VIctory line (VIctory, victory-fork, Darner, ReVIctory, VIda, VIctory-xmem, Boxon, JustCity) or code they wrote.

### Taken

- larpcity/larp PR #3906 (ZerefDragnee1l), branch `zeref/perf-streaming-dstorage-texevents-overlay-frame`, 6f93247b, open at the time: the frame wait timer, its `frame.rs` part only. cmac-gpu frame.rs; the switch `CMAC_FRAME_TIMER` is ours
- DropItLikeItsHot (RicerBoy, larp-dilih, GPL-3.0-or-later), d5e78d19, fbd2a3a4, 84779706, 46fd9740: the NVIDIA shader cache trimmer. cmac-gpu drivercache.rs, `CMAC_DRIVER_CACHE_TRIM`, `CMAC_DRIVER_CACHE_PRESSURE_MB`
- On that trimmer: it was written there by its author from its own memory runs (commit messages LD2/LD3, LM1, N12-long). Its CREDITS name no other source for it, and no VIctory-line fork that was looked at has such a file. Ours: it starts on NVIDIA cards only.
- wizardslop (wizard369op, CMACSLOP 0.5.0, GPL-3.0-or-later), ca05808: sends ahead of a graphics submission folded into its own call. cmac-gpu foldsends.rs, host.rs, cardzones.rs, `CMAC_FOLD_SENDS`
- On that part: it is wizardslop's own code. Its other ports in that commit (`hitch.rs`, `hoststall.rs`) say where they came from; this file names no source and carries its own measures. Ours: a loaded mip handle is marked sent only once its list is on the queue.

### Not taken

- PR #3906's `bcpack`, `dstorage`, `texevents`, overlay, `pager` and `mips` parts.
- DropItLikeItsHot's memory line (`CMAC_MEMORY_LINE`, `memline.rs`, off there).
- DropItLikeItsHot's quiet-time trims (`CMAC_DRIVER_CACHE_QUIET`, 1.3 RC4), written from the Atlas package's note C07; that package lists VIctory and Darner among its references.
- DropItLikeItsHot 816a9f34, 55b60caf, b0270d04: its thread set (`CMAC_RECORD_SIDE` priority, `CMAC_PRIORITY_BOOST=keep`, `CMAC_DENORMALS=flush`). Its source is "GIMZZY's LarpCity fork v3.0.0" (GPL-3.0-or-later).
- Reason for the thread set: DropItLikeItsHot's CREDITS say that fork has "parts from Darner" and that GIMZZY ported `CMAC_HEAPL_KEEP` from VIctory's `VICTORY_HEAPL_KEEP`. There is no repository link, and which of v3.0.0's parts are GIMZZY's own cannot be told.
- The denormal flush alone has a second, documented line: b0270d04, from CNF's cmac of 2026-12-07, from DelusionFix 1.5.2 (GPL-3.0-or-later). wizardslop ca05808 also flushes denormals on title threads (`placement.rs`).

## vodka, submission, threading and frame pacing, 0.3.0 to 0.5.1 (2026-12-10)

Project: vodka, repository skuza-oss/vodka, by skuza. Licence: GPL-3.0-or-later. Both trees start from upstream cnf src_3, ce75e9b.

### Taken

- vodka f57e5a4 (0.5.1), its port of larpcity/larp #5602: the fence wait's safety net wakes after 25 ms, not 1 ms. apps/cmac hooks.rs, `CMAC_FENCE_WAIT_MS`
- vodka f57e5a4 (0.5.1), after a6ec222: a 1.5 ms spin at the end of a paced frame wait. cmac-gpu frame.rs, `CMAC_FRAME_SPIN_US`
- vodka 7bb2154 (0.3.2, its Boxon/MiniXS #482 pack), a89d025 (after MiniXS #501), f57e5a4 (0.5.1): priority of the relay and lander threads by processor count. host.rs, `CMAC_MMCSS_RELAY`
- vodka 64253c8, its port of DropItLikeItsHot's (RicerBoy) `DILIH_CULL_FIRST`: pipelines of the title's culling chain are waited for in full. cmac-gpu cullfirst.rs, pipeline/make.rs, `CMAC_CULL_FIRST`
- vodka abd2817, 2d1dc51, 9ac7af7 (which made it opt-in): the driver's compiler threads run below normal priority during play. pipeline/make.rs, `CMAC_THROTTLE_NV_COMPILER`, `CMAC_NV_COMPILER_PRIO`
- vodka 64253c8, its port of GIMZZY's send-as-prepared, with 0208882 and 9ac7af7: a heavy submission is cut into groups, each sent once prepared. cmac-gpu host/sendprep.rs (vodka's file), `CMAC_SEND_AS_PREPARED`, `CMAC_SEND_AS_PREPARED_PARTS`, `CMAC_SEND_AS_PREPARED_MIN_WEIGHT`
- Ours on top of send-as-prepared: the call sweeps once before it takes the lock, and a submit guard is held across the groups.

### Already here

- vodka 0208882, f57e5a4, a6ec222: DirectStorage worker priority and its four priority classes. dstorage.rs
- vodka 0208882, f9be808: joined sends (`CMAC_COALESCE_SENDS`); `CMAC_FOLD_SENDS` does this here.
- vodka a89d025 (MiniXS #501): bounded watch backoff; our `watch.rs` has no such waits.

### Not taken

- vodka a6ec222 (its port of larpcity/larp #3863), 6d08b4d, 9ac7af7, 225e47f: deferred command lists. Taken later the same day, see round 2 below.
- vodka fb9c548, 6d08b4d: true async compute queue (`CMAC_ASYNC_COMPUTE`); its remapped layouts are not what D3D12 requires.
- vodka 7a943dd, a7bcea2, 94e8ede, 3898acf, 4880fc4: Sprint 4-8 list joining; our submission path differs too much.
- vodka 7bb2154 (Boxon and MiniXS #482): 64-way striped `watch.rs`, 4 KiB dirty tracking, 2 MiB `cold_skip` (`CMAC_DIRTY_4K`, `CMAC_COLD_SKIP`); a rewrite of the write-watch core.
- vodka a89d025: `NtQuery` overlay figures; outside this area.

## vodka, host, descriptor, heap-feed and upload paths (2026-12-10)

Project: vodka, repository skuza-oss/vodka. Licence: GPL-3.0-or-later. Named author of the commits, as recorded for this part: `skuza-oss`.

### Taken

- a6ec222: reads of 64 bytes or more use an AVX2 routine. cmac-gpu/src/safecopy.rs, `CMAC_SAFECOPY_AVX2`. Its `rep movsq` and `why != 4` changes were not taken.
- bcda79b, 9b6eecb (larpcity/larp #3635): a large detile is split into row bands on up to 4 threads; vodka's four tests came with it. cmac-formats/src/texture.rs, `CMAC_DETILE_THREADS`
- b199bad (#4037): the pipeline done signal is sent only when a thread waits. pipeline/make.rs, `CMAC_DONE_WAITERS`
- fb9c548: direct copies between alias textures. cmac-gpu/src/texture.rs, `CMAC_ALIAS_DIRECT`
- 682324b: up to 256 MB of arena pages stay committed. cmac-gpu/src/pager.rs, `CMAC_ARENA_KEEP`
- 43d60e8: a look at an unchanged, ready descriptor slot takes no lock. descriptor/host.rs, `CMAC_MAKE_FROM_FAST`
- 6ccc959, simple form: standing-table fast path. draw.rs, `CMAC_STANDING_FAST`
- 2d1dc51, narrower than vodka's: a cache of byte views. draw.rs, `CMAC_BYTE_VIEW_CACHE`
- 6ccc959: a cache of the last places used in `HostList::uses`. host.rs, `CMAC_USES_MRU`
- 0208882 (#4404, the map lookup): barriers of mip copies in a row go in one call. host.rs, `CMAC_MIPS_WAVES`
- 2d1dc51, 43d60e8: the bridged heap gap goes from 512 to 2048 bytes. heapfeed.rs, `CMAC_HEAP_GAP`

### Already here

- #3746: the pager refusal backoff.
- The minimal-span `SetRoot32BitConstants`, from upstream.
- a89d025: lock-free region lookups; ours has `RangeSet` and `RangeSnapshot`.

### Not taken

- #3859, bcda79b, 45c0aaf: the 8-shard fed heap and barrier-aware joining; our send path is different.
- abd2817: lock-free `resource::hosted`; tied to our placed-texture eviction.
- 468eb24: dynamic-slot bitset allocator; does not fit our `KeptSlots`.
- 45c0aaf: HostList dirty mask. 931cd1d: upload dedup, not compared.
- 0208882: early texture ahead and adaptive sendprep, outside this part.

## vodka, VRAM, texture and memory (2026-12-10)

Project: vodka, repository skuza-oss/vodka. Licence: GPL-3.0-or-later.

### Taken

- vodka's pager rework with its required-load and small-page fixes, and its tests adapted: the title's native streamed pool total is kept. pager.rs, `CMAC_STREAM_NATIVE_POOL`
- vodka's #764: a placed texture's views start at the first level whose bytes are mapped. texevents.rs, texlevels.rs, texture.rs, descriptor.rs, host.rs, `CMAC_FILLED_LEVELS`, `CMAC_DRAIN_REMAKE`
- vodka ed07de8: texture heaps separated by size. d3d12ma/shim.cpp, texheap.rs, cardmem.rs, `CMAC_TEX_POOLS`, `CMAC_TEX_BLOCK_MB`
- vodka 5120b1b, its #129: pipeline workers wait while commit headroom is low; it stands beside upstream #4499's guard. pipeline/make.rs, `CMAC_PIPELINE_COMMIT_WAIT`, `CMAC_PIPELINE_WORKERS`
- vodka's `drivercache.rs`: a cheaper walk of the driver cache, merged into our file from DropItLikeItsHot. drivercache.rs
- vodka 4880fc4: the idle spare heap of card buffers is released on a card under 10 GiB. heaps.rs, host.rs, `CMAC_SPARE_TRIM` (the switch is ours)

### Already here

- #2811 (USER_ZERO, emit/lower.rs); #2231 (dstorage's unrun reads); the two shader replacements shipped then.
- vodka 7405f43: the 4K UI pool; ours is a different design (hooks.rs `ui_pool_for_resolution`).
- Descriptor normalization, the ownerless cap, placed raw views and ownedslab. vodka's 0x887A0001 fix has nothing to fix here.

### Not taken

- vodka c446437: the live slab; taken later the same day, see round 2 below.
- Placeline (taken in round 2 below), `cold_skip`, sweep-free (the upstream sweep already runs without settling), cardwait (taken in round 2 below).
- vodka's alias pool residency, which cites #4650: ours keeps `CMAC_RESIDENCY_ALIAS_POOL` on.

## vodka, features and stability fixes (2026-12-10)

Project: vodka, a LarpCity fork, repository skuza-oss/vodka, by skuza. Licence: GPL-3.0-or-later. Where vodka names the original author, that name is given.

### Taken

- vodka 16cf2f1, c8f4ca2, which ported the strips from Darner (TrustNo1, v2026.12.04.01), which had them from VIda and ZiZc3's VI-Patch ("No Dark Edges"); gamingwithhomie/larp PR #591: rows for depth of field, dark screen edges and heat haze. `CMAC_DEPTH_OF_FIELD`, `CMAC_DARK_EDGES`, `CMAC_HEAT_HAZE`
- On those strips: cmac-shader `emit/postfx.rs` was taken whole, with its header scrubbed. shader_cache.rs, pipeline.rs
- vodka 16cf2f1, after Darner's vi_patch (ZiZc3's VI-Patch by way of VIda): the aim and speed vignette row. cmac-game hooks.rs, `CMAC_AIM_VIGNETTE`
- vodka 225e47f, after larpcity/larp #2563: draw distance, crowd and traffic rows. cmac-hle population.rs (whole), settings.rs, `CMAC_DRAW_SCALE`, `CMAC_CROWD_DENSITY`, `CMAC_TRAFFIC_DENSITY`. Class names in vodka's comments were replaced by plain words.
- vodka 968eb93, issue #144: a 20 FPS cap as one more `frame_rate` choice.
- vodka 5fc8088 by Dal Cerro Enzo (endcerro), vodka PR #46: Native / DLAA on Series S is answered as Quality, with a warning. dlss.rs
- vodka 968eb93, issue #122: every thread's stack at the first stall report. stall.rs, `CMAC_STALL_STACKS_FIRST`
- vodka f12cd37, issue #42: RT-HOST notes on stdout. cmac-shader emit/sites/plan.rs
- vodka f12cd37, issue #96: the display is kept awake. apps/cmac run.rs, `CMAC_KEEP_AWAKE`
- vodka f12cd37, issue #121, adapted: a destroyed window with no other window of the title's ends the process; the #1325 path (a new window takes the swap chain again) is kept. host.rs, `CMAC_EXIT_ON_LOST_WINDOW`

### Already here

- vodka c040410 / 0a58b07: Ultra Quality (0.77) told to NGX as MaxQuality.
- Motion blur as the title's own field.
- vodka b957aa7: the simple F9 overlay (`CMAC_PERF_OVERLAY=mini`), and controller prompts at start (XInput).
- vodka 2a14e27 (SixEyedVixen, PR #22): borderless letterboxing. planes.rs, `CMAC_STRETCH`

### Not taken

- vodka's composite vignette strip (our `vignette` row stays) and its hiding of Native in the menu on Series S.
- vodka 0e0b3ca, e414efc: VI-Ultrawide; needs `miniz_oxide` 0.8 and would clash with our own ultrawide output.
- vodka f12cd37 (#119), 570d8d6: crash classification and the 1455 banner, vodka's launcher code; see the launcher section below.
- vodka f12cd37's other parts: XeSS download, DLSS-G re-arm, BLAS fast trace, retired replacements, recording threads; other areas, or runtime downloads.

## vodka, audio (2026-12-10)

Project: vodka, repository skuza-oss/vodka. Licence: GPL-3.0-or-later. Also named in it: the Bandaid LarpCity fork, GIMZZY v3.0.0, LarpCity, MiniXS.

### Taken

- vodka 682324b, from the Bandaid LarpCity fork's Tier 1 CPU pack: libopus 1.5.2 and libdeflate 1.27, vendored. third-party/opus-1.5.2, third-party/libdeflate-1.27, crates cmac-opus and cmac-deflate, `CMAC_OPUS`, `CMAC_INFLATE`
- vodka 6afd6b4 (LarpCity #3858), priorities from 43d60e8 and f57e5a4 (v0.5.1): Opus decoding and DSP convolution on threads of their own. apu.rs, `CMAC_AUDIO_ASYNC`
- GIMZZY v3.0.0, by way of vodka b766927: decoders of deactivated streams are pooled per connection.
- vodka 6afd6b4 (LarpCity #3828): sequential XMA frame reads without a full scan. xma.rs `PacketCursor`, audio.rs. Ours: a frame's number is kept only when its start lies on the packet's chain of frames.
- GIMZZY v3.0.0 suite, by way of vodka b766927: decoder priority, decoding ahead, holding a dry voice, refilling an ended voice, pooled voice buffers. audio.rs, `CMAC_AUDIO_PRIORITY`, `CMAC_AUDIO_BUFFER_MS`, `CMAC_XMA_HOLD_MS`, `CMAC_XMA_REFILL`
- vodka b766927: denormals flushed on title and audio threads (`CMAC_DENORMALS`), and Windows' wake boosts kept (`CMAC_PRIORITY_BOOST`). placement.rs
- vodka a89d025 (MiniXS #501), f57e5a4 (v0.5.1): title thread priorities are capped on 12 logical processors or fewer. placement.rs, `CMAC_TITLE_PRIORITY_MAX`

### Already here

- XMA's two-level VLC and `quant_table()`.

### Not taken

- vodka's two XMA decoder workers: risky against our scheduler.
- vodka 682324b's `CMAC_ARENA_KEEP`: taken in the host section above.
- vodka's reset of the read bit on a used-up input.

## LarpCity main to 712074ef, and the rc.4 release lines (2026-12-10)

Project: larpcity/larp. Licence: GPL-3.0-or-later. `main` 712074ef (#5714); `release/v1.3.1` 68ab8ca4 (tag `v1.3.1-rc.4`); `release/amd-v1.3.1` 2554c234 (tag `v1.3.1-amd-rc.4`). The source names no authors for these.

rc.4 of both release lines is rc.3 plus a merge of dd35cab6, the forge's own `main`, whose pull requests were merged from e221ce2a and are not on GitHub's `main`.

### Taken

- From `main` (d540178..712074ef), in upstream's order, listed in the next four bullets.
- 3ca3bab3 #5567, 1a0ed804 #5573, f4980f31 #5577, d6fd6e06 #5575, 17ee07f4 #5576, eb95c2e6 #5581, d2341a22 #5584, fc8f8a8a #5586, bbebd794 #5591, 25008a4a #5594, c81c6710 #5598, 7f3ff913 #5609.
- dc607460 #5602, 644cb33b #5620, fa410e3f #5614, db509d57 #5616, e674cb49 #5617, ef2e77cc #5629, 09519351 #5627, 547da3b0 #5635, f72bad6b #5632, 1847d32a #5631, b99238c7 #5646, dced5865 #5648, 5493b08c #5645.
- e27c3b61 #5660, e0697ebf #5653, e5c495ea #5668, 13887255 #5666, 7605b88d #5664, 7b6c3f9f #5663, 721e0822 #5672, 278c8452 #5673, 86a3ea8b #5678, 01aa86c1 #5677, b5f7d571 #5676, bd3ab0cc #5679, 5b7bb08e #5681, a2d29812 #5682.
- dd542c0c #5684, 1414bcaf #5700, 5cd3b85d #5699, afb2f9bf #5688, a3a981f8 #5687, f5fb9e26 #5690, 313c3ae8 #5710, 30938fca #5712, 712074ef #5714, and the Turkish locale value fixes 2e896788, 2344b09d.
- From the forge (the rc.4 merge), in its order, listed in the next three bullets.
- #973 follow-up b173def0, #3321 9856407c, #3364 5dd352bb, #4189 98bdf099, #4568 6e88ba30, #1893 4c21c0d5, #3102 04fb26d6, #4570 25f0f250, #3563 140df598, #3655 6bd4a382, #3669 7a9368d0, #4079 dda1e352, #3436 2b0f1c53.
- #3260 70510846, #3261 14817cd6, #2998 622825dd, #3531 b01de859, #716 48b2e3d1, #3541 ffb86cd9, #4219 44bb96fb, #3298 ebb228fe, #2469 46829ac0, #3899 198904f5, #3169 6d4aaab8, #4042 c4c24f6d, #1117 13f3bf83.
- #2577 717046b8, #4257 19d72ecf, #3606 4e8b01cc, #2335 4bb32aac, #2668 d04b4b03, #3284 4400d6c3, #3279 18bd146e, #3198 a5583c05, #2815 26c09bd3, #3590 3d394c5c, #3619 dd35cab6.

Changes that were joined with our own code by hand:

- #5573: allocators, a thread-affine `home` beside our `CMAC_ALLOCATOR_TRIM`.
- #5616: insertq thunk, upstream's file whole; it replaces our own fix of the same fault.
- #5646: shadow and watch, upstream's scan without allocations beside ours.
- #5660: wheel radial panels, `CMAC_WHEEL_RADIAL_PANELS`; #3364's delivery uses the panels flag.
- #5653: `CMAC_ALIAS_SHARE`, upstream's switch words.
- #5673: graphics queue lock, with our send-ahead kept.
- #5690: streaming pressure. Upstream runs it always; here it is behind `CMAC_STREAM_PRESSURE` (off).
- #1893: keyboard driving applies live. #4570: Controls rows through the live store.
- #3563: the frame cap applies at once. #4079: LOD hold, with upstream's `LOD_KEY`.
- #2469: commit guard with upstream's page-file ceiling. #3169: small copies packed, AMD only, `CMAC_PACK_COPIES`.
- #1117: 3840x1200. #2577: 4x deadline. #2335: RT counts. #2668: cinematic bars. #3279: two start reasons, with upstream's translations.
- #3606: quoted folder variables, without `mods.rs` (MFG Unlocker).
- #3655, #3899, #1117, #3169, #3198, #2815, #3590, #3619: documentation; upstream's rows and lines added where the feature is here.
- `CMAC_FSR_FG_VERSION` is a new switch from this sync.

### Already here

- The forge's ziplogs and #973 commits.

### Not taken

- `release/arc-v1.3.1` (d9456f1c, Intel) and `release/linux-v1.3.1` (8e011c68): out of scope.
- bde23eb2, 24a9978e, 7b23e547: `docs/architecture.md`, not in this tree. a6673da4: `tools/`. ec73f635: OptiScaler/Arc advice. bcec2b08: a test of a crash table entry not here. 14bd1def: Linux RADV doc.
- #3907 cc19f6bd: `tools/frame-report`.
- #3574 7c9ff1ee, #4408 5cfdc250: F10 menu tab and highlight; not taken in this sync, as the code lives in `crates/mudskipper-menu` here.
- 68ab8ca4: HDR nits presets; HDR was removed here.
- The rc.4 merges' own resolutions: MFG Unlocker lines, the variable-warning value list, AMD `defer_compute`.
- The `it` and `ru` locales.

## vodka, ray tracing and replacement shaders (2026-12-10)

Project: vodka, repository skuza-oss/vodka, compared with its base (upstream 67a25de, vodka ce75e9b). Licence: GPL-3.0-or-later. "Antigravity" is the author vodka's history gives for its sprint commits, skuza-oss for the rest. Each changed shader file has a dated note naming its commits.

### Taken

- d582f18 (Antigravity), c446437 (skuza-oss): `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` on every `RayQuery` of the compute replacements that have one (48 files). shaders/replace
- d582f18, c446437: counters left out of the six RaytraceVBuffer replacements 08e50a38, 0fa0a1fc, 381ef164, 41d94341, 6d7fe774, 8e5d070d unless built with `CMAC_RT_COUNTS=1`. apps/cmac/build.rs
- In the same files: c446437's `view_shift` read once, and def3cc7 (Antigravity)'s table-list loads, `resolution_row` and lane counts by ballot.
- larpcity/larp #1418, by vodka ed07de8: purple outlines; NaN and empty-pixel guards in b96880482a17f632 and c4183d3cbee28e8e, and the colour LUT coordinate guard in 7c649c422f6208e4.
- def3cc7: later list-word loads and fewer tone curve loads in our pixel replacement 7c649c422f6208e4.
- Antigravity, 5ffa8f6, 7cc0980, ff9ebc0, 491d131: compute replacements 0908c3a85098c08c, 2dc364df5d3278b8, 34fb51b8a0312e82, 940c2635dc1312f4, a25ed0e3d4d521ba, eae3498e6553afa8, f0c91b4d2578f5bf. `CMAC_NATIVE_REPLACE`
- skuza-oss, efcd2ae: compute replacement b1317a69b11072be. `CMAC_NATIVE_REPLACE`
- Ours: these eight use `view_heap_layout.hlsli`, run on NVIDIA cards only, and the title's own program names in their headers were replaced by plain descriptions. cmac-gpu/src/shader_replace.rs

### Already here

- #3758: CFG simplification (upstream 3cc15173). opt.rs
- #4434: cold-compile dedup (upstream 1243a7b0). pipeline/make.rs
- vodka's `trace_shadow_rays.hlsli` change.

### Not taken

- ff9ebc0's rewrite of 7c649c422f6208e4: its results leave the translation's. c3f65a5eb6b8cbb3: nothing to take.
- 13 graphics-stage replacements, which vodka itself retires for lacking the #2811 USER_ZERO fix. Pixel: 64ea0f34, 6539386a, 43e24028, 43fc2af1, 456f02b5, 2d0cace6. Vertex: e732a8b4, 1d7b3021, 23f70fe3, 25ebc920, 72c739b6. Mesh: f841ad74, 5bd95fde.
- Eight of those 13 were in our releases 2.1.0 to 2.1.3 all the same, and were retired again on 2026-12-22 (`CMAC_STALE_ROW_FIXES`).
- Four foliage and ground-cover meshes vodka dropped in 0.4.9: adc5c689, 89a62261, a6a6702e, b7a81f5b. Also the includes `tiled_light_rect.hlsli`, `ped_mesh_common.hlsli`, `prop_foliage_gbuffer.hlsli`.
- d582f18: `precise` stripping, the only change of 6871d6e4, 926c46ba, a10179ab.
- #2806, vodka 6640001 ("from community cmac"), refined in efcd2ae: shadow-mask atlas layout in 96ccb14e, 0e64f14f, 002e93a6, 07c93bfb, dbdbf362, b1eb5db3, c0782359 and the writers e6ac855a4cddb16d, eb9a057a81d18c42. Taken in round 2 below.
- efcd2ae: the tile list of 191ecaed66eea3b1 as an unsigned view. Taken in round 2 below.
- vodka's shader passes `meshexact`, `interphigh`, `f16native`, OceanDrive's `fold_simple_diamonds`, 4-lane descriptor loads, the Sprint 1-8 / #3145 DXIL passes, and `narrow_raw_loads` with PR #142's RTX 50 fix (968eb93).
- `PREFER_FAST_TRACE` / `CMAC_RT_FAST_TRACE` with vodka's fix #66 (f12cd37). Taken in round 2 below.
- #4038: parallel shader indexing; this tree has upstream's streaming `shader_index`.

## vodka, launcher ideas (2026-12-10)

Project: vodka, repository skuza-oss/vodka, its Tauri launcher, by skuza. Licence: GPL-3.0-or-later. Ideas were ported into our own Win32 launcher (`apps/mudskipper`), not its code base.

### Taken

- dd127ce: updates from GitHub Releases, checked against `SHA256SUMS.txt`. launcher/update.rs, `MUD_UPDATE_TEST_BUILDS`
- 3de473b, 570d8d6: crash causes in plain words. launcher/crash.rs

### Not taken

- 72771cb: vodka's download mirror. Also its game-files check, its settings-for-VRAM preset, its AMD warning and its save import.
- 63c69fa, 570d8d6: the PC SETUP tab of `pcsetup.rs` and a first-start setup page; not in this set.

## vodka round 2, submission to the graphics card, to 0.5.2 (2026-12-10)

Project: vodka, repository skuza-oss/vodka, by skuza. Licence: GPL-3.0-or-later. Also larpcity/larp #3863.

### Taken

- larpcity/larp #3863 by Jonas G. Morsch, the lock per persistent table by happyrain01 (forge branch `JonasGMorsch/split/defer`, 679812f4 on 9b3d8db9): deferred command lists. cmac-gpu list/thin.rs, list/thin/adapt.rs, `CMAC_DEFER_LISTS`, `CMAC_THIN_THREADS`
- vodka (skuza), for the same: a6ec222 the port, 8d16ed3 per-thread stream pool, 2d1dc51 one lock a chunk, 225e47f the thread count, 9ac7af7 batch-stealing `thin::submitted`, 9ce1d88 (0.5.2) COM objects pinned until a recording is translated.
- How: a three-way merge of the upstream branch, then vodka's `thin.rs` taken whole. Off here; vodka turned it on in 6d08b4d. Ours: the F2 pictures key a copy by the list the submission will name. overlay/pictures.rs
- vodka b766927, its port of GIMZZY's card wait: long waits for the card are reported or bounded. cmac-gpu host/cardwait.rs, host.rs, `CMAC_CARD_WAIT`, `CMAC_CARD_WAIT_BOUND_S`. Ours: the bound counts the one-second waits, not the clock.
- vodka 7a943dd, with its test: an empty group of a submission takes the signal of the group before it. host.rs, `CMAC_REUSE_MARKS`
- Ours: a check that only counts what a true compute queue could not take. computecheck.rs, `CMAC_ASYNC_COMPUTE=report`

### Already here

- The rest of vodka 7a943dd's list skipping (`CMAC_SKIP_EMPTY_LISTS`, `CMAC_OPT_SKIP_UNTOUCHED_LISTS`).

### Not taken

- vodka b766927's `host/sweepfree.rs` (`CMAC_SWEEP`, `CMAC_BURY_LAG`): upstream's sweep already runs without settling the flights.
- vodka fb9c548, 6d08b4d: the true async compute queue; its layout and access tables do not match D3D12's own numbers.
- vodka a7bcea2, 94e8ede, 3898acf, 4880fc4: Sprint 5 to 8 list counts; not in this set.

## vodka round 2, ray tracing and replacement shaders, to 9ce1d88 (2026-12-10)

Project: vodka, repository skuza-oss/vodka, to `origin/main` 9ce1d88 (v0.5.2). Licence: GPL-3.0-or-later. Each piece was traced to where vodka took it from in larpcity/larp's pull-request branches.

### Taken

- #2806, vodka efcd2ae, which is larpcity/larp #3096 by eipastel (branch `eipastel/fix/2806-shadow-atlas-layout`): one byte layout for the local shadow atlas. emit/by_hash/code.rs, shader_replace.rs, apps/cmac/build.rs, `CMAC_SHADOW_ATLAS`; vodka's `tests/shadow_atlas.rs`, adapted
- That layout is in the replacements 96ccb14ef981fd85, 0e64f14fae060d04, 002e93a6cc2aa355, 07c93bfb77fecebb, dbdbf36298727135, b1eb5db361c10621, c07823591d4c66c0 and the translated writers e6ac855a4cddb16d, eb9a057a81d18c42.
- vodka b766927, with its fix #66 (f12cd37): top-level structures built for fast tracing. rt.rs, `CMAC_RT_FAST_TRACE`
- vodka c446437 "LiveSlab", which is larpcity/larp PR #1444 by eyyun, 48743bf4, with af7b7b75's 8 MiB cap: the table of live bottom levels goes once per change into a slab the card reads. rt.rs, `CMAC_RT_LIVE_SLAB`
- vodka efcd2ae; larpcity/larp's "bind the cascade tile list as R32_UINT", owsware 89c7a4bd: the tile list of 191ecaed66eea3b1 as an unsigned view. `CMAC_TILE_LIST_UINT`
- vodka 64253c8, its port of GIMZZY's `placeline` (GIMZZY's LarpCity fork v3.0.0), adapted: a buffer copy that fell back to PC memory is moved to the card once there is room. cardmem/placeline.rs, cardmem.rs, shadow.rs, askwhy.rs, host.rs, `CMAC_PLACE_MOVE` (off here, on in vodka)

### Already here

- vodka 9ce1d88 `compactable_after_build`, PR #154 by NAJEMWEHBE: it repairs vodka's own strip of `ALLOW_COMPACTION` (6640001); this tree never strips it.
- #2167: the sorted instance-table cursor, from upstream. Also from upstream: the zero-clone live table, build barrier batching, targeted UAV barriers, reads of title memory in place.
- GIMZZY's leak cures (vodka b766927): placed-description normalization, the ownerless cap, placed-twins tables behind diagnostics, striped made locks; here from upstream. Its `renderopt.rs` is opt-in in vodka; upstream's own forms are here (`CMAC_OPT_VIEW_MIRROR`, `CMAC_OPT_RELEASE_HELD`).

### Not taken

- vodka b766927 `descriptor/setnames.rs` (`CMAC_VIEW_SHAPES`), GIMZZY's: the placed-view shape ring; a new kind of record for our staging path.
- #3854 (Pyiner, branch `Pyiner/fix/linear-local-shadow-visibility`): linear visibility in the final shadow atlas; not in vodka, changes the translator.
- The same branch's lane pairs for the local shadow tile classifier 2620618869072a85 (fa3870da, `whole.rs`): not taken then, in since 2026-12-11.
- Known upstream about #2806: #3096 was never merged. A community build (tags `v1.3.0-hdr.*`, a112db84) backed it out for #3854, saying #3096 "lets shadows brighten and turn noisy with a still camera".
- vodka abd2817, 2d1dc51: the `bvh::arena_entry` cache and `copy_known` first; `host::read_to` already reads in place.
- vodka's 13 retired graphics-stage replacements, four dropped meshes and three includes, and its rewrite of 7c649c422f6208e4.

## vodka v0.5.1 to v0.5.2, and leftovers of earlier versions (2026-12-10)

vodka, skuza-oss/vodka, by skuza-oss, `v0.5.1..v0.5.2` (490597c and 9ce1d88), GPL-3.0-or-later. Each item was compared with our tree by content.

### Taken

- 490597c: the shader-replacement safeguard. A pipeline the host refuses because of a replacement shader is made once more from the translations. `cmac-gpu` `pipeline.rs`, `pipeline/host.rs`, `CMAC_REPLACE_FALLBACK`. Ours: the container is read back from the created-shaders file when it was already let go.
- 9ce1d88, vodka issue #145: explicit VSync, presents at interval 1 with no tearing flag. `cmac-gpu` `host.rs`, `slfg.rs`, `CMAC_VSYNC`. The present is made under the graphics queue's lock (upstream #5673).
- 9ce1d88, PR #151 (NAJEMWEHBE), vodka issue #88: a NaN, infinite or negative pre-exposure is given to DLSS as 1. `cmac-gpu` `dlss.rs`.
- 9ce1d88, PR #153 (NAJEMWEHBE), vodka issues #149 and #129: a bound on the pipeline blobs waiting to be written. `cmac-gpu` `pipeline/blobs.rs`, `pipeline/make.rs`, `CMAC_PIPELINE_BLOB_QUEUE_MB`.
- 9ce1d88, the other half of PR #153 (NAJEMWEHBE): one host device shared by the workers of `cmac translate --pipelines`. `apps/cmac` `translate.rs`, `cmac-gpu` `pipeline.rs`, `pipeline/make.rs`, `CMAC_TRANSLATE_ONE_HOST`.
- 9ce1d88 (`streamline.rs` `dlssg`): a DLSS-G frame count that is refused is asked again one lower. `cmac-gpu` `slfg.rs`, `CMAC_SL_STEP_DOWN`.
- 9ce1d88, PR #150 (NAJEMWEHBE), vodka issues #114 and #99: room kept for the upscaler on cards with a budget under 10 GiB. `cmac-gpu` `cardmem.rs`, `CMAC_UPSCALER_ROOM`; off by default here, always on in vodka.
- 5fc8088, vodka PR #46 (Dal Cerro Enzo, endcerro): the Native upscaler mode is not offered on a Series S. `cmac-hle` `settings/menu.rs`, `settings/look.rs`.
- 0e0b3ca and e414efc: ultrawide and any-resolution output. This is VI-Ultrawide v0.1.9 by outcome (github.com/outcome/VI-Ultrawide), which vodka built in. `crates/cmac-ultrawide`, `apps/cmac/src/ultrawide.rs`, `run.rs`, `CMAC_ULTRAWIDE`, `CMAC_ULTRAWIDE_HUD`, `CMAC_ULTRAWIDE_LOADING`.

### Already here

- PR #152 (particle light atlas, 2561af9577c47289): vodka puts back `precise` qualifiers that our tree never stripped.
- PR #151, the rest: depth bounds on the list's `ID3D12GraphicsCommandList7`, tag arrays on the stack, DLSS-G's most asked once.
- 9ce1d88, of its DLSS frame generation work: Reflex turned on with frame generation, `resizing()`, the shown count as DLSS-G reports it.

### Not taken

- 490597c, launcher half (list of shipped replacements, "remove foreign shaders" button): vodka's launcher code.
- 9ce1d88, COM use-after-free in `list/thin.rs`: it fixes vodka's deferred command lists, which our tree does not have.
- 9ce1d88, DLSS frame generation pacing (`dlssfg.rs`, `streamline.rs`): our DLSS frame generation runs through NGX with its own pacer.
- 9ce1d88, weather fix (`apps/cmac/src/weather.rs`): vodka's port of sov87/larp-weather-fix (LarpCity PR #3715, maxdoorman). Our `cmac-hle` `weather.rs` is upstream's 58a568f2, a later answer to the same pull requests; both hook the same function.
- PR #154: its ray tracing part (`compactable` kept across in-place updates) was handled with the ray tracing work; the rest is vodka's launcher and build script.
- PR #150, the Ray Reconstruction part (its descriptor ring): no counterpart here at the time.
- 43d60e8, alias pool without high priority under 10 GiB, which cites larpcity #4650: upstream's own fix for #4650 (1c20dc23) is the opposite and was measured; #3789's kernel trace shows the heap moved off the card.
- From VI-Ultrawide as vodka holds it: the `tiles` module (lighting past 4096 render pixels), the borderless watcher, `fov_scale`, `disable_upscaling`, the mod loader, the restore of a patched executable, the options file and config reads.
- Not ported in this round: DLSS Ray Reconstruction (`rr.rs`, `rr/`), XeSS upscaling and frame generation (`xess.rs`, `xefg.rs`), the sharpener choice (`upscaler_sharpener`), `CMAC_MODS_DIR`, `CMAC_DLSS_INT8`.

## vodka: host, descriptor, heap-feed and upload paths, with larpcity/larp #3859 (2026-12-10)

vodka, skuza-oss/vodka, by skuza-oss, GPL-3.0-or-later. Where vodka carries an upstream pull request, the work was taken from that request itself (larpcity/larp, GPL-3.0-or-later).

### Taken

- larpcity/larp #3859 (Jonas G. Morsch, branch `forge/JonasGMorsch/split/heapfeed`, head 022b33e5) with its review's two fixes a4e63ad3 (moistman7): heap writes announced through 8 shards. Merged against its base, upstream 9b3d8db9. vodka bcda79b carries the request without the two fixes. `cmac-gpu` `heapfeed.rs`, `CMAC_OPT_FEED_UNLOCKED`.
- vodka 45c0aaf and 82fd387: the shards' small writes and the barrier-aware coalescer, merged on top (base vodka bcda79b), then reworked. `cmac-gpu` `heapfeed.rs`, `CMAC_HEAP_SHARD_COALESCE`. Upstream's five tests and vodka's two came with it.
- Ours in that rework: a small write is numbered before its bytes are read, the feed keeps no small writes of its own while the shards are on, overlaps are found by sorting and bisection, and a shard keeps at most 8,192 small writes.
- vodka 468eb24 (`DynamicSlots`, `kept_dynamic`): dynamic descriptor slots tracked by a bitset. `cmac-gpu` `descriptor/host.rs`, `CMAC_DYNAMIC_BITSET`. Ours: the "keeps something" bit lives in `KeptSlots`, under the slot's own lock.
- vodka 2df037d: table layouts decoded in one pass. `cmac-gpu` `tablefill.rs`, `CMAC_TABLE_BULK`, with vodka's test.
- vodka 2d1dc51: `add` as an inlined check with a cold body. `cmac-gpu` `tablefill.rs`.
- vodka abd2817 (its lock-free `resource::hosted`), by another means: a read-write lock, so that threads reading a texture's host copy do not wait for one another. `cmac-gpu` `resource.rs`, `CMAC_HOSTED_SHARED`.
- vodka 8d16ed3 (tagged `SHAPE_INDEX`) and 43d60e8 (two-way `shape_number` list): placed views' shapes found by tag. `cmac-gpu` `descriptor.rs`, `CMAC_SHAPE_TAGS`.
- vodka c446437 (`RangeFilter`): a change passes over frame sets it cannot meet. `cmac-gpu` `descriptor/stage.rs`, `CMAC_FRAME_FILTER`, with vodka's three tests.
- vodka 45c0aaf (its `HostList` dirty mask), by another means: a list's reset passes over locks its recording never took. `cmac-gpu` `host.rs`, `CMAC_LIST_TOUCHED`.

### Already here

- vodka 931cd1d: upload deduplication, here from the upstream sync.
- vodka's `safecopy.rs`, `slotfree.rs`, `copystat.rs`: nothing ours lacks but the `rep movsq` left out earlier. Its `bufobj.rs`, `wcheap.rs` and `byteviews.rs` were never changed by vodka.
- v0.5.2's `depth_bounds` on the list's own `ID3D12GraphicsCommandList7`.

### Not taken

- vodka a7bcea2 (`staged_offset`): a later write grows a queued copy with no new number; with the shards it hardly runs.
- vodka 8d16ed3, the rest: the `compiler_fence` in `read_record` and the two 16-byte loads for a record.
- vodka 7bb2154 (`shadow/cold_skip.rs`, `CMAC_COLD_SKIP`): left to the port of the striped write watch, below.
- vodka abd2817 and 9ac7af7: the expanded standing-table form (`stage_lists`, `Lasts`, `own_table_cache`), not ported in this round.
- vodka 468eb24, the paged table of entries with a lock-free sweep, and efcd2ae, the shared map of kept views under read-write locks: not ported in this round.
- vodka c446437, its #1403: at most four idle arenas in `staging.rs`; ours lets idle arenas go after five seconds.
- Seen, not ported: vodka's recording flag as an atomic (`allocators.rs`), its ray reconstruction pool and `CMAC_MEM_LOG` (`hostmem.rs`). Not read: vodka's `host.rs` between 9ac7af7 and v0.5.1, and `descriptor/setnames.rs`.

## larp-amd, main 6b5c936, amd-4.6.1 (2026-12-10)

larp-amd, iceboerg00/larp-amd, `origin/main` 6b5c936 (amd-4.6.1, 2026-12-08), GPL-3.0-or-later, by larp-amd-fix and the authors of its pull requests. It is built on the gamingwithhomie fork (v1.0.10 to v1.1.12) with upstream pull requests picked in. Our tree was upstream main (712074ef) with upstream's own AMD line (`release/amd-v1.3.1` rc.4).

Read: README, CHANGELOG (to 4.3-test1), the release notes of 4.5, 4.5.1, 4.6 and 4.6.1, all 292 commits by subject, the newest 120 line by line, and the diffs that touch AMD cards, frame generation, memory, saves or input.

### Taken

- be97eb5 (larp-amd-fix), issue 698: tile mappings of streamed-geometry buffers go behind the copy queue's writes. `cmac-gpu` `sparse.rs`, `host.rs`, `CMAC_TILES_AFTER_COPIES`. Upstream's #2378, already here, ordered unmaps only.
- Pull request 727 (TibixDev), b53f699: the budget for small placed copies is reserved in one atomic step. `cmac-gpu` `cardmem.rs`, `CMAC_PLACE_RESERVE` (the switch is ours).
- Pull request 419 (DanOSG), 9c7e942, issue 348 and about 20 more: a descriptor joined after a per-lane skip stays per lane on AMD (seen in compute program c1eee35dbc50a9ef). It changes the form upstream's 4f38159 gives. `cmac-shader` `emit/lower.rs`, `cmac-gpu` `shader_cache.rs`, `CMAC_AMD_SPLIT_JOINS` (the switch is ours).
- 2d92bfd (larp-amd-fix), there from MrEikka/jaxe v2026.12.06.14 (GPL-3.0): the compare of card copies in an `ExecuteCommandLists` call of its own. `cmac-gpu` `host.rs`, `CMAC_COMPARE_OWN_CALL`; AMD only here, every card in the source.
- 39da78c and 9e3068f (larp-amd-fix), issues 13 and 80: on RX 6000, compute program 3e28ebd6128bd351 has its heap indices marked non-uniform, and the card's generation is read from its PCI device id. `cmac-shader` `emit/lower.rs`, `emit/shader.rs`, `cmac-gpu` `amdgen.rs`, `CMAC_HEAP_NONUNIFORM`, with larp-amd's tests.
- a8ec6b5 (larp-amd-fix): on RX 9000, mesh program 06a8af4c912176a2 is left out. `cmac-gpu` `pipeline/make.rs`, `host.rs`, `CMAC_AMD_LEAVE_OUT`, with larp-amd's default and test.
- Pull request 323 (PotatoOfDoom), 40a2ad9: a limit for archive reads at once. `cmac-hle` `modules/dstorage.rs`, `CMAC_DSTORAGE_FILE_READS`.
- Pull request 584 (Gabriel), fdfe2bd: faults of the driver's shader compiler are caught (`CMAC_COMPILER_GUARD` in the source). `cmac-gpu` `d3d12ma/seh_guard.c`, `pipeline/seh.rs`, `pipeline/blobs.rs`, `CMAC_COMPILER_SEH`.
- e1a7de8 and d4dbf22 (larp-amd-fix, there ported from MrEikka/jaxe), 53134c9 (Not4Eric), 4dad2cf (nomfpv, pull request 639): Intel XeSS frame generation. `cmac-gpu` `xefg.rs`, with hooks in `host.rs`, `dlssfg.rs`, `antilag.rs`, `overlay/perf.rs`; `CMAC_XESS_FG`, `CMAC_XESS_PATH`.
- About XeSS: nothing is fetched. The player supplies `libxess_fg.dll` and `libxell.dll` from Intel's XeSS SDK; the download in larp-amd's launcher is not ported.
- Pull request 384 (missionaryj), b4cab91: three swap-chain buffers, here only while frame generation is asked for. `cmac-gpu` `host.rs`, `CMAC_SWAP_BUFFERS`.
- 88c323f and 5c926aa (larp-amd-fix), issues 369, 389, 351 and 341: descriptor slots that show released textures are let go. `cmac-gpu` `descriptor.rs`, `descriptor/host.rs`, `resource.rs`, `CMAC_RELEASED_SLOTS`. Ours is narrower: only textures whose contents exist on the host alone.
- 730235c (larp-amd-fix, after oloStar1337's analysis), issue 376: small streamed categories keep their budget. `cmac-gpu` `pager.rs`, `CMAC_STREAM_SMALL_KEEP`.

### Already here

- 7a24699 (larp-amd-fix): larger UI memory pool on a Series S with ultrawide output; here in `apps/cmac/src/hooks.rs`.
- f3db608 (benni2250, pull request 172): native Hor+ ultrawide output; here as upstream's `ultrawide_output` and `hud_virtual.rs`.
- 126c170 (TibixDev, pull request 725; upstream 71db814): old saves kept when a blob cannot be read. `xgamesave.rs`.
- c7d9aa1 (TibixDev, pull request 726; upstream b3d429e): a descriptor reference retired before its slot is reused. `descriptor/host.rs`.
- 493d193 (gabrielcorreabsb), 719755d, ee36990, cf78829, bc065f6: Anti-Lag 2 in the menu, from upstream; larp-amd's F9 row for it is not here.
- f6954fc, 5d7f95f, b5dd532 (issue 247): heap indices read as one value for the wave on AMD (`CMAC_HEAP_FIRST_LANE`), from upstream's AMD line.
- 5d0aa7e, 1b44bb3, a36fdaf: killed pixels leave at the kill on AMD (`CMAC_NO_LIVE_QUADS`), from upstream's AMD line with upstream's default. larp-amd takes five programs only: 35dff73759428365, 43fc2af1f70920f1, 59b1ba494f18c894, b37565055f2f7d3b, c10e7d95d8266d2a.
- 19bb0d2, 29f5236 and others: BVH builder fences, coherent views, AMD root signatures, the glass prepass left out, the low-4-GiB cushion; from upstream.
- 45cc4f6: view heap at 1,000,000 views on AMD (`CMAC_VIEW_HEAP`); here by replacement shaders built for both heap sizes.
- 2d92bfd, second part: a sampler's record kept out of a heap of views. `descriptor/host.rs`.
- c2ccc10 (skid, upstream #1122): the stream budget lowered on cards under 10 GiB; here through upstream (`pager.rs`).
- 4ea01a7: `CMAC_KEEP_DRAWN`, here as upstream's `CMAC_KEEP_DRAWN_PIPELINES`.
- 798bcfd, f381bee and others: game TAA off under an upscaler, borderless fixes, rumble slots, audio fixes and more; from upstream or the gamingwithhomie fork, most of it here through upstream.

### Not taken

- a4d98c2 (fernandosutter, pull request 622), issues 569, 574 and others: a flicker fix for AMD's own frame generation swap chain, which is not here.
- 72e34e0, 2d8dbef, 7c64f48, 7fdb03c (larp-amd-fix, from cmac-linux): FSR frame generation through AMD's swap chain (`CMAC_FSR_FG_PROXY`, `CMAC_FSR_SWAPCHAIN_VERSION`); off by default there, and it replaces the swap chain and present path.
- b4cab91 (missionaryj, pull request 384), other half: only the pacer presents; our pacer is upstream's later one.
- 730235c, other half: a loan of up to 384 MiB while the title is paused; the pool is not lowered here (vodka's `CMAC_STREAM_NATIVE_POOL`).
- fdfe2bd, a part: `CMAC_LOG_PIPELINE_COMPILE`, a log line.
- 42f2cf5 (larp-amd-fix; issue 741, fix by wardpauwels): AZERTY key matching. The fault is in larp-amd's second keyboard path (`gameinput/mnk.rs`, Darner's, `CMAC_MNK`), which is not here.
- 5c1c78a (larp-amd-fix): "pictures shown" counts no longer wrap; that log line is not here.
- 4157f79, 0873478 (mishap): a device removal notes the stopped pixel program; no use while every program is taken.
- 76d0bb8: at most 8 pipeline workers on AMD; upstream's AMD line has the same cap.
- 8116a80, 3db0348 (laranjeirajulianoo, upstream pull request 2259): the copy into a readback block takes the subresource's own layout; upstream's work, not taken from here.
- 3408d50, 60657da: `CMAC_PIPELINE_HOLD=drawn`, `CMAC_PIPELINE_BACKGROUND_THREADS`; the start of our tree differs.
- 3be4257, 3682a94: shader cache keyed on the translator's code without comments; build machinery our key does not have.
- 877c2b3 (Sahil A Singh, pull request 235): HDR luminance of every display; HDR is removed here.
- 434ceb0: Linux and Wine only.
- 60d4cf6, bbf3ef4, 91a0ffe, e49298a: test switches (`CMAC_DUMP_PROGRAMS`, `CMAC_DUMP_WAVE`, `CMAC_MESH_COUNTS`, `CMAC_DEFER_DISCARDS`, `CMAC_DSP_GAIN`, `CMAC_DSP_CONVOLVE`), off by default there.
- The launcher, `options.ini`, settings button, export and import, and the XeSS download of the release packages: not in the repository's Rust code.

## LarpCity main, dd35cab6 to 0e2680dc, and release/v1.3.1 072601bb (2026-12-10)

larpcity/larp, GPL-3.0-or-later: GitHub `main` 3575cd33, the forge's `main` (git.larpcity.xyz) 0e2680dc, `release/v1.3.1` 072601bb. 79882ff8 (#5536) merged GitHub's `main` at 712074ef into the forge's. Sync merges passed through: d985b1fd, c9a42a01, bb22ce43, 6ed194f6. `release/amd-v1.3.1` stood at 2554c234. Newest tags: `v1.3.1-rc.4`, `v1.3.1-amd-rc.4`.

### Taken

- #4426, merge 659cc5b1, commits 332aebdd, a905289e, 8adb43f3, ac74f011, 63c9f683 (aptenstudio): sun shadow min/max mips no longer one texel off on NVIDIA, in program 52a86f2c41d1882b. `by_hash/rounded_point_samples.rs`.
- #4581, merge 491a9eb2, commits 11b82f72, 3d84911a, a02c3003 (aptenstudio): `monitorx`/`mwaitx` patched in place on processors without them. `cmac-loader` `console_insn.rs`, joined with #5616's `insertq` thunk as in d985b1fd. `CMAC_PATCH_WAITS`.
- #5457, merge 5616ce07, commits 91bd9f75 (xinsys), 905c8040, 321ac4f3, 5ea84561 (aptenstudio): ray-tracing replacement shaders with procedural primitives skipped, 16-bit types, `Load4` loops, and lane counters as an `rt-counts/` variant. It replaces vodka's build-time `CMAC_RT_COUNTS`; vodka's other changes in those shaders stay.
- #5460, merge 36a6c686, commits eba0bf25 (xinsys), c41a3b27, e5e38979, 236f4d10, 9c6f2613 (aptenstudio): the translator's mesh lowering, packed raw-view shifts, more DXIL clean-up passes, and the legacy multiply's zero on NVIDIA. `opt.rs`, `lower.rs`, `draw.rs`, `descriptor/host.rs`, `shader_replace.rs`.
- Ours in #5460: the byte-view cache (vodka 2d1dc51) keeps the packed word, and the standing-list fast path (vodka 6ccc959, `CMAC_STANDING_FAST`) is not taken where a replacement's list has a packed shift. `shift_of` as in upstream's merge c9a42a01.
- #2574, merge 7c4f39f2, db2c7a8f (Altroo): FAQ on NVIDIA's driver shader cache.
- #2633, merge 7b50a114, 68e98355, 6929f307 (Roget Benjamin): tests of the transient pool's page marks. `heap_events.rs`.
- #2670, merge 2bae08ac, ce0419e3 (Altroo): the map's drag check no longer overflows.
- #2911, merge fcd49b93, 9e856bac (Jordan): a global barrier to `ACCESS_COMMON` is rewritten.
- #3110, merge 9f54bd04, e72ed1fc (Josh Davey): test order only.
- #3695, merge 6a4fae5a, 2223b832, 4bd35803, 3066b597 (Assaf112): `media::local` and mixed-slash paths.
- #3263, merge acd1bb88, 8420fecf (Assaf112): tests of the loader's TLS register slots.
- #3271, merge f81a1697, 8006882e, 06c4828d (Assaf112): a loader call stub checks its inputs and target first.
- #3162, merge d32de20d, a54f688b (Assaf112): tests of the loader's relocation search. `relocate.rs`.
- #4169, merge 94468dce, 2e99de0e (LuCz): tightly packed linear texture slices copied in one pass.
- #4238, merge 43c6d159, ee63ec59 (amazedturnip): DIR64 relocation targets with checked arithmetic.
- #4283, merge c119cc1b, a17f1384 (jfm1894): a thread on an older frame takes none of a newer frame's pipeline wait budget.
- #3575, merge d9371287, a390a7a4 (mihalij): the log names the value an unmet present wait stood at.
- #4003, merge b9f9d8cd, d05cbb74 (Assaf112): a suspended thread's stack bounds are read safely.
- #4065, merge ce351af9, 08717e13 (cloph-dsp): the trigger hardware test runs in a process of its own.
- #4353, merge 33e9831b, 5fe3f14a, dd1abcda, ecb4426c (s3lverd, T3 Code server): the source-tree check follows a dangling link. Our rule in `policy.rs` stays.
- #4124, merge 9363614b, d368012f (bangforyourbuck-sudo): documentation, native ultrawide and VI-Ultrawide are not combined.
- #4275, merge b2711e1e, 41387cbd (amazedturnip): a prompt movie whose address span wraps is refused.
- #4303, merge 49f9c9e1, e5fe8367 (Altroo): an empty DRED report is named as such.
- #4356, merge 6b80e545, 0df30d47, e755cc2f (s3lverd, T3 Code server): the bcpack table reader returns an error where it panicked.
- #4428, merge fc110ca7, 441c81e7, 2e553bd5 (Altroo): diagnostic command notes skip constants the card owns.
- #4461, merge ffd25591, 803b5264 (Altroo): diagnostics for bytes left in loose windows.
- #2802, merge cf7b0760, e5881452, 47d22951, 55d28164 (Altroo): troubleshooting text on a title-image read.
- #4054, merge ae064f2e, c9c7801a, 9be57c6b (cloph-dsp): the sampler debug-layer test runs in a process of its own.
- #3130, merge 836b292c, 03ef5596 (liandraraiane): `CMAC_CARD_TIMES` logs the card clock's breakdown at info.
- #3235, merge a273b2bc, fea92809 (amazedturnip): a bcpack reference past the dictionary is refused.
- #4373, merge 3575cd33, f13fbbd0 (s3lverd): no DirectStorage scheduler where no worker started. `dstorage.rs`.
- #4380, merge e0ebbc41, 7bd9f525 (s3lverd): XMem's byte counters saturate.
- #4011, merge 9b517e6d, f93a07e9 (mynzjerko): a list keeps alive the depth twins and owned textures its legacy barriers name.
- #5193, merge 0e2680dc, 8f2fc939, e3bf5308 (RiceDee): Streamline DLSS frame generation is told where the picture is when it has bars.
- #4870, 072601bb (release/v1.3.1), dd88d30d (Altroo): `cmac recommend` shows the processor's model.
- #3574, 7c9ff1ee (Magn-coder): the shown tab is solid on a see-through menu. `crates/mudskipper-menu` `paint.rs`.
- #4408, 5cfdc250, b485fb52, 7096fbfc (Altroo): moving back up a menu list moves the highlight, not the list. `side.rs`, `paint.rs`, `cmac-hle` `settings/look.rs`.

### Not taken

- #4023, 36707622 (d2f9f347): overflowing `UNICODE_STRING` lengths in `host_name.rs`; that file was left as an earlier sync brought it.
- #4284, c19780ea: `tools/frame-report`.
- #3614, 3e59f26d: `options.ini` errors of upstream's packaged `.cmd` launcher; ours is another launcher.
- `release/arc-v1.3.1` and `release/linux-v1.3.1`: out of scope.
- Still only on `release/amd-v1.3.1` (2554c234): `CMAC_LOOP_EXIT`, `CMAC_JOIN_EDGES`, `translate_for_host`, the compute retry without early-outs, `CMAC_DEFER_DISCARDS`, `CMAC_EVEN_PACING`, the replacement 0aa7934094794dbf.

### Already here

- The sync merges' own resolutions (d985b1fd, c9a42a01, 6ed194f6) were compared: the same pairs were joined before (#5690/#3169/#5653, #2577, #4570). One gap was found, a844865c (#5524), taken in the next section.

## LarpCity commits that earlier syncs had passed over, deb2a0d to 0e2680dc (2026-12-10)

larpcity/larp, GPL-3.0-or-later. 753 commits were measured again by the lines they add. Where no author stands here, our notes named none.

### Taken

- #5197, cf400d3d: test that every settings field fits the title's block.
- #4516, 2afe538a: test, the XMA stereo fixture's two-bit trailer.
- #4355, 15e1720e: the shader cache syncs a written entry to disk and refuses an empty one. `cmac-pipeline` `cache.rs`.
- #4406, f69f15d4: the first apply logs the title's own value of every option. `cmac-hle` `settings.rs`.
- #5173, df136262: an export address at or past `SizeOfImage` is refused. `cmac-pe`.
- #5133, 9213ef43: test, a kill at any step of a save leaves the old container or the new one.
- #5386, 2533ecb4: the TLS directory is found in a section with `VirtualSize` 0. `cmac-pe`.
- #5393 (ruoye), 5253e0d9: the title's quality values 4 and 5 are named in the menu. Both `settings.rs`, nine `locales/*.json` with upstream's translations.
- #5524 (Vezlin1), a844865c: with the radial wheel open while driving, W and S no longer latch the triggers and LMB no longer fires RB. `mouse.rs`.
- #5572, bcec2b08: the link-limit test is skipped where the temp folder allows more links.

### Already here

- #5602, dc607460: the fence wait's 25 ms time-out, here as vodka's `CMAC_FENCE_WAIT_MS`.

### Not taken

- #5303, a115547a: wording of a log line; the variable parsing differs here.
- #4824, 06a065e5: F7 in diagnostics builds only.
- 65f63e3b, 524087cb (`CMAC_KEPT_MIPS_MB`) and e15cd818 (#1162): limits by the size of the card's or the PC's memory.
- ee741fe2, 0890fd30, 10a1313d, 7b14e1d9, d92ec636, dde8d86d (MFG Unlocker); 95974ea7 (the mods folder); d2f9f347, a7c84442, bf53ca5d (`CMAC_HOST_NAME`); 047666f8, e9eb3b7f (`ru`, `it`).
- #5374, 40578334: comments in `audio.rs`; our audio module is another one.

## LarpCity forge, pull requests open on 2026-12-10

larpcity/larp on git.larpcity.xyz, GPL-3.0-or-later. These were not merged upstream when they were taken.

### Taken

- #3431, `prikhi/title-two-samplers` (Pavan Rikhi), 4847d3c1, c8405084, 0d7d47f4, 253a2dd6, cd435d16, 7c7c932f: the title's two missing static samplers are listed. `pipeline/samplers.rs`, `CMAC_STATIC_SAMPLERS_ALL`.
- #3732, `ZerefDragnee1l/fix/texevents-read-late-byte-accounting` (ZerefDragnee1l), d23c56e4, f090aee3: a late texture read whose memory was released gives its bytes back. `texevents.rs`, `CMAC_LATE_READ_UNDO`, by hand, with its four tests.
- Issue #3919, `s3lverd/perf/heap-pass-burst` (s3lverd), 5086b3d0: longer change logs, so a burst does not force a pass over the whole heap. The sizes are the ones the issue's reporter played with. `CMAC_CHANGE_LOG_LONG`.
- Issue #2935, `TallTeezSteez/fix/ssr-prepass-wave-wide` (TallTeezSteez), 4579c98b, e9603856: two reflection pre-passes (7168dd781ca7efb9, d2b169b82f67ec5b) run wave-wide. `by_hash/whole.rs`, `CMAC_SSR_PREPASS_WAVE_WIDE`.
- `moistman7/fix/dlssg-jitter-pixels` (moistman7), f7829817, f586e590, f2034abf: DLSS frame generation is given the jitter in render pixels. `CMAC_DLSSG_JITTER_PIXELS`; off by default here, always on in the source.
- Issue #3322, `BeegSchmooze/fix/bink-skipped-loop-paced` (BeegSchmooze), 6668ffde: a skipped looping movie is paced at its own frame rate. `CMAC_BINK_SKIP_PACED`.

### Already here

- ZerefDragnee1l: #3906's frame timer, #3896's leaks and #2563's sliders.

### Not taken

- #4294, `brunofgmag/fix/heap-buffer-null-slot`: run only under Proton, cost not measured, on the lowering before #5460.
- #2340, `Vancete/feat/dittosr-fg-multiframe`: needs DittoSR's runtime, which we do not ship.
- #2289, `KleiinMoretti/feat/intel-console-insn`: rewrites the file #4581 had just changed.
- github-pr/5476 (xinsys, taken over by aptenstudio): barriers, uploads and RT builds, still changing upstream.
- github-pr/5477 (`CMAC_UNIFIED_ROOTS`): moves the static samplers' registers, which our tree orders itself.
- #3367, `zeref/fix-recset-16bit-overflow-guard` (from GIMZZY's V4): changes requested upstream, never run in the title.
- #3638, `byburak3525/fix/xasync-terminate-from-own-task`: no case in play is known.
- #5549, `switchboy/fix-2989-empty-take`: Wine/Proton only.
- #3756, `Altroo/perf/3741-fsr-dispatch-slots`: three small allocations a frame.
- #3557, `amazedturnip/cmac-ap/fix-xgamesave-blob-size-truncation`: save blobs over 4 GiB.
- #2022, `RussianSanta12/supersede/654` (`CMAC_SOUND_THREADS`): written into upstream's `audio.rs`; our audio module is another one.
- #3753, `Skid-ster/pr/heapfeed-coalesce` (on top of #936); `Arutemu2099/feat/avx2-bcpack` (beside the competing #1881); github-pr/5400: they need a port by hand.
- Also needing a port by hand: `Kisanae/perf/host-overlap-copy-before-texture` (#2253), `sagita88123/perf/gpu-keep-batch`, `molodayamama/perf/gpu-draw-submit-hotpath`, `RodriMora/perf/small-list-reap-offload`, `AidenCB/perf/translator-byte-identical`.
- ZerefDragnee1l's large pull requests #3945, #3908, #3906, #3896, #3728, #3667, #3462, #2886, #2883, #2604, #2563: several topics each; vodka carries much of that line.
- Read and left: github-pr/5449 (mesh shaders whose lanes never meet as one wave), `muffincobra/perf/table-list-carry`, `RomanFama592/fix/cube-grad-min-lod`, `larping-clanker/fix/release-card-wait-timeout`, `Yoshi-233/fix/playstation-slot-ownership`.
- Left, on the lowering before #5460 or still changing: ExzoTikStyle's open branches (shader clean-up passes, composite slot words, #1688, the scoped warm manifest).
- Not judged, no description: `rison1337/fix/texture-overlap-refresh`, `BrandonCasa/fix/sparse-geometry-queue-ordering`, `vsf16/mcp/sdl-hotplug-scan-v2`, `xmorvay/fix/native-render-dimensions`, `XG2020/fix/tiled-shadow-sync-602`.
- #5585: DLSS Ultra Quality as NGX value 4; no run behind it.

## MiniXS, main 8a58d63 and v2.1 c3edca5 (2026-12-10)

MiniXS, Androtim/MiniXS, by Androtim and its contributors, a cmac fork, GPL-3.0-or-later: `origin/main` 8a58d63 (its v2.1.0 plus #531) and branch `v2.1` c3edca5 (tag `v2.1.2-rc.7`). Its first engine, "MiniVI v1", was built on VIctory; with 5e66af0 it started again from cmac f782a04.

Read: its README, its NOTICE (its list of every source it ported), `docs/releases.md`, the 82 commits of its v2 line (5e66af0 to c3edca5) and its eight branches. Nearly all of v2 is ports of cmac pull requests and of other forks. Our tree stood on upstream `main` 712074ef.

### Taken

- #557 (Arthur), 60a9e38: a freed address that is no block of ours is left alone. `cmac-hle` `modules/xmem.rs`, `CMAC_XMEM_FREE_GUARD`, with its test.
- #501 (Androtim), b33d725: save steps are tried again on a sharing error. `cmac-hle` `modules/xgamesave.rs`, `CMAC_SAVE_RETRY`, with its three tests; upstream #5264's blob count stays.
- #553, 179d80e, from Praisser 03ad2d8: mimalloc gives memory back sooner. `apps/cmac` `main.rs`, `CMAC_MIMALLOC_TUNE`.
- #553, 179d80e, from Praisser 03ad2d8: the translations' host code is let go after the start. `cmac-gpu` `pipeline.rs`, `pipeline/host.rs`, `pipeline/make.rs`, `pipeline/created.rs`, `CMAC_SHED_DXIL`; off by default here, on in MiniXS.
- #552 (Arthur), ce56e2f: a title DLL whose file is missing is named in the log. `apps/cmac` `run.rs`.
- #577, f3e870a, from VictoryX-dev/Revive 2b176f0 and 4087b70 (Szabolcs05): D3D12 tight alignment for placed textures. `cmac-gpu` `d3d12ma/shim.cpp`, `texheap.rs`, `CMAC_TIGHT_ALIGNMENT`; off by default here, on in MiniXS.
- #501, b33d725: the storage workers' priority as a choice. `cmac-hle` `modules/dstorage.rs`, `CMAC_DSTORAGE_PRIORITY`. The default stays below normal; vodka took MiniXS's normal priority and went back in 0.5.1.
- #566 (Arthur), 398c650: a device-removal report names the lists still in the line. `cmac-gpu` `host.rs`, with its test.
- #545, 429399a: the alias pool is placed in the order that takes least heap. `cmac-gpu` `poolheap.rs`, `CMAC_ALIAS_PACK`.
- #587, c3edca5, from larpcity/larp PR #3931: the mouse wheel zooms a rifle's scope. `cmac-hle` `modules/gameinput/scopezoom.rs` (MiniXS's file whole, with its six tests), `mouse.rs`, `vehicle.rs`, `CMAC_SCOPE_WHEEL_ZOOM`.
- #587, c3edca5, after CaullenOmdahl/Boxon #222: an Xbox pad's trigger motors. `cmac-hle` `modules/gameinput.rs`, `gameinput/sdl.rs`, `CMAC_IMPULSE_TRIGGERS`.
- Ours: the write journal's pruning (LarpCity PR #3896) keeps entries it had no grounds to drop. `cmac-gpu` `watch.rs`.

### Already here

- #531 (Shashank Mahajan): the high-performance adapter for the VRAM estimate; the fix is in MiniXS's own `play.rs`, ours asks DXGI in `hwinfo.rs` and `adapter.rs`.
- #502: synchronous pipeline wait by default. MiniXS turned its async in-world compile (`CMAC_COMPILE_ASYNC`, from DropItLikeItsHot) off again; our tree never took it.
- #501, the 6-core scheduler: here in the later form of vodka 0.5.1 (f57e5a4).
- #501, from LarpCity #3033: fence references kept across held waits. `fence.rs`.
- From wizardslop, DropItLikeItsHot and cmac: fold sends, denormals, DXCache trim, cull first, filled levels, XMA work, AVX2 safecopy, fence wait, #4434, #5264, #5399, #5414, #5629, #5690, the weather fix, FOV rows.
- #479, from CNF-KittyGasm 8482ade: staged descriptor slots nulled before retirement. `descriptor/stage.rs`.
- #545, from CmacCeption 009337a: best-fit texture heap packing (`CMAC_TEXHEAP_FIT`). `d3d12ma/shim.cpp`.
- #587, six upstream fixes: #5664, #5663, #5681, #5676, #5712, #5710.
- #587: rebinding a key in the menu by pressing it. `mouse.rs`.
- #563 (Arthur): pad input keeps the display awake; covered by `CMAC_KEEP_AWAKE` (vodka f12cd37).
- #485 (Sott, a tester of MiniXS): the DXR `TMin` guards are here; the empty-mesh guard in the RT `vertex()` shader was left to the ray tracing work.
- Branch `feat/auto-cold-cache-warmup` (ba6a9d3): cache warm-up before play; our launcher does it.

### Not taken

- #500, #502, #527, #539: the "General Smart Memory Engine"; it lowers textures or budgets by card size. Its 32 MiB texture heaps on small cards are here from vodka (`CMAC_TEX_POOLS`).
- #501, #527, #539, from DropItLikeItsHot and wizardslop 48bbe9f: async pipeline scaling, `CMAC_PIPELINE_SKIP_MS`, `used-pipelines.txt`, `try_ready`; they rest on the async compile above.
- #527, from wizardslop ca05808, from vodka efcd2ae (`Early`, `EarlyTrack`, `Undrained`): mip textures made on their own thread; left to the work on vodka itself.
- #545: lazy depth twins; 240 lines on paths many threads run at once.
- #545, with gamingwithhomie/larp #4477 (ExzoTikStyle): skipping a set of the same render targets; our lists set them again after each split.
- #527, #545: heaps, shares and caps cut by card size.
- #545, from CmacCeption dc1fbbe: device-local RT counters; left to the ray tracing work.
- RT-off stand-in lighting (`ambient.rs`, `CMAC_AMBIENT*`, `CMAC_HW_RT`), from the VIctory line (Belobug, VIctory-xmem #186, ReVIctory 40b5f9c): too large to check.
- Intel XeSS frame generation as MiniXS holds it (from jaxe and larp-amd): not taken from here; see the larp-amd section.
- AMD fixes from larp-amd, CNF-KittyGasm and arthurvanl (`CMAC_TILES_AFTER_COPIES`, `CMAC_COPY_ENHANCED_BARRIER`, `CMAC_EMPTY_TLAS_FALLBACK`, RDNA 2 detection, RDNA 4 worker cap, FSR 3.1 default): left to the larp-amd port. `CMAC_COHERENT_VIEWS` was already here.
- #529: the stale cache pruner (`CMAC_CACHE_PRUNE`); it deletes cache files by age and size.
- `CMAC_DSTORAGE_HIT_DIRECT`, from DropItLikeItsHot: a disk cache of unpacked data of up to 8 GiB.
- #499, #553, #529, #580, from MiniXS and VIda-LARP: screenshots, mini HUD, doctor tags, launcher sync, `--res native`, `CMAC_SET_<KEY>`; features of MiniXS's own CLI and launcher.
- #587, from iceboerg00/larp-amd 42f2cf5: AZERTY and QWERTZ by physical key; see the larp-amd section.
- #587, after LarpCity #5690: the 6 GB streaming fix; it thins textures by distance. #5690 itself is here.
- #549 (Arthur): the C runtime linked into the executable; a build setting, not decided in this round.
- #555 (MFG unlocker wiring), `CMAC_LOAD_DLLS`, `CMAC_HOST_NAME`.
- Branch `exp/minixs-x-vodka` (83be6c9): vodka 0.4.15's replacement shaders and DXIL passes; taken from vodka itself where ported.
- Branches against the old VIctory-based engine: `feat/pool-sparse-compaction` (e3065e2), `fix/gpu-card-bump-pool-recycling` (b86ec6b, d31fa43), `perf/xmem-hot-chunk-pinning` (8ca08ab and two fixes); the structures they change do not exist in cmac.

## Striped write watch, from vodka, MiniXS and Boxon (2026-12-10)

vodka (skuza-oss/vodka, GPL-3.0-or-later) 7bb2154 and a89d025 (skuza): its port of MiniXS (Androtim/MiniXS, GPL-3.0-or-later) e7a8ae4 (#482) and b33d725 (#501, the bounded backoff) by Androtim, from CaullenOmdahl/Boxon 19db553.

### Taken

- vodka 7bb2154 and a89d025 (skuza), after Androtim, from CaullenOmdahl/Boxon 19db553: the write watch in 64 stripes, 4 KiB dirty tracking and the 2 MiB cold skip. `cmac-gpu` `watch/striped.rs`, `shadow.rs`, `CMAC_WATCH_STRIPED` (off), with `CMAC_DIRTY_4K`, `CMAC_LIGHT_REFRESH`, `CMAC_EPOCH_SHIFT`. vodka and MiniXS have it always on.
- `shadow/cold_skip.rs`: the same file in vodka and MiniXS, taken whole with its tests. `CMAC_COLD_SKIP`.
- vodka's version is the base because it stands on upstream #1587 (56e8ad00), as our tree does, and numbers each kernel call under its stripe lock.
- Carried over from our tree: the journal's pruning (LarpCity PR #3896), upstream #5414's check under Wine, upstream #5646's `writes_into` and `asked_any`, and the remap hooks.

### Not taken

- MiniXS's later changes to the file: 03446a0 (#512, a diagnostics lookup) and 179d80e (#553, upstream #5414, carried over from our tree instead).

## vodka v0.5.2: shader translator (2026-12-10, joined with LarpCity #5460 on 2026-12-11)

vodka, skuza-oss/vodka, tag `v0.5.2` (9ce1d88), GPL-3.0-or-later. Merged onto upstream's newer translator, larpcity/larp #5460 (GPL-3.0-or-later). The common ancestor of both trees is vodka ce75e9b ("base: upstream cnf src_3"), the same as upstream's first import 85b5b41a in every `cmac-shader` file but `by_hash/code.rs`.

### Taken

- 513dffb (Antigravity): rectangle lists as a four-vertex strip. `emit/rect.rs` is vodka's file, with its two tests. `CMAC_RECT_STRIP`.
- 15818ed (Antigravity): sampler waterfall collapse. `resource.rs`, bit 65536 of `CMAC_SHADER_OPT`, with vodka's test.
- 6d08b4d, after larpcity/larp #4038: parallel shader indexing. `cmac-gpu` `pipeline/created.rs`, `CMAC_SHADER_INDEX_THREADS`.
- efcd2ae (`pr3145_tests`): the optimiser's tests against an interpreter. `opt.rs`.
- efcd2ae, #3145: `dedup_barriers`, a repeated group barrier is left out. `opt.rs`, bit 131072 (`BARRIERS`).
- efcd2ae, #3145: select trees, `simplify_select_trees` and `narrow_guarded_selects`, code unchanged. Bit 262144 (`SELECTS`).
- c89b114 (Antigravity): guarded select elimination, `remove_guarded_selects`, code unchanged. Bit 2048 (`GUARDS`), with vodka's three tests.
- 513dffb, 175d868, 2a524c5, efcd2ae: raw loads joined and widened. `opt.rs`, `WIDE` (bit 4096) and `RAW_READS` (bit 1<<24), with vodka's eight tests. vodka's `coalesce_raw_loads` is `coalesce_wide_raw_loads` here.
- 968eb93, PR #142 (nuntax): `narrow_raw_loads`, which cuts a wide raw load down without moving its start. Bit 1<<25 (`NARROW`).
- 513dffb: descriptor expressions placed once, `place_descriptors`. Bit 1<<20 (`PLACE`).
- 6d08b4d (OceanDrive): four-lane table reads in the same pass. Bit 1<<23 (`FOUR_LANE`).
- 513dffb (Antigravity): loop-invariant code and sibling heap handles, `hoist_loop_invariant` and `hoist_heap_handles`. Bit 1<<21 (`HOIST`). Ours: stricter than vodka in three places.
- 6d08b4d, from OceanDrive 73a5cfdb78: small diamonds as selects, `fold_simple_diamonds`. Bit 1<<22 (`DIAMONDS`).
- b766927: the wave-wide retry as vodka has it. `emit/mod.rs`, `widen_tests.rs`, `CMAC_WIDEN_SEEDED` (the switch is ours). The seeding itself was here from upstream #1769.
- vodka's `by_hash.rs` as at v0.5.2: a switch for the classifiers' typed tile flags. `CMAC_CLASSIFIER_UINT`; the default here is upstream's (typed), not vodka's.
- b766927, from GIMZZY v3.0.0: `f16native`, the short 16-bit float narrowing. `emit/f16native.rs`, `lower.rs`, `CMAC_F16_NATIVE`, with vodka's tests.
- b766927, from GIMZZY v3.0.0: `meshexact`, exact mesh output counts. It was ported on 2026-12-10 and dropped on 2026-12-11, because upstream #5460's mesh count plan does the same and more.

### Already here

- b766927, after GIMZZY: `interphigh`. Upstream's `v_interp_p2_f16` already writes the right half and rounds once.
- d45aa95: `USER_ZERO`, from upstream #2811.
- #3436 (`structure.rs`), #3758 (`simplify_cfg`), #3883 (`retype_float_phis` and the bitcast helpers): upstream's forms are kept.

### Not taken

- #432, vodka's `LOOPS_OPEN` list and `ir::with_loops_open`: upstream 2fb7dd36 dropped that half ("leaving its cautious half out hung the card").
- vodka's `merge_linear_blocks`: our `simplify_cfg` already joins such blocks.
- 15818ed, 99b03b8, with the guards f9586a2 and c3fd1d4: `FAST_MUL_LEGACY` (256) and `FAST_FP` (512); not exact by design, off unless named.
- vodka's one-operation `legacyF32ToF16` path under `FAST_FP`, and `CMAC_INTERP_HIGH_HALF`.
- 15818ed and Antigravity's sprints 4 to 6 in `lower.rs`: max/min with a clamp, the uniform first-lane read of a native wave, native intrinsics; not ported in this round.
- 2bfa923 (`drop_unused_functions`): named as a later fix to take with the optimiser; not ported in this round.
- b766927, the rest: `tests/scalar_scc.rs` with `sign_set` in `lower.rs`, and the host's half of the mesh count report (GIMZZY's `meshreport`); not ported in this round.
- #2806, two `by_hash/code.rs` patches and `tests/shadow_atlas.rs`: left to the ray tracing work. The v0.5.2 note on one shared device belongs with vodka's PR #153, above.
- Seen upstream: c41a3b27 ("keep the integer f32-to-f16 conversion; drop native 16-bit") and eba0bf25 (xinsys), both part of #5460.

## vodka v0.5.2: shader translator, integer, load and peephole passes (2026-12-10)

vodka, skuza-oss/vodka, tag `v0.5.2`, `crates/cmac-shader/src/emit/bitcode/opt.rs`, GPL-3.0-or-later. Only what upstream's newer optimiser (larpcity/larp #5460) does not do itself was ported. Each pass came with vodka's tests.

### Taken

- def3cc7 (Antigravity): `simplify_integer` and `nonwrapping_max_sum`, unchanged; guards the bounds make needless are dropped. Bit 128 (`INT_RANGE`).
- efcd2ae, #3145 as vodka holds it: a raw load is reused from a dominating block (`memory_regions`), and reads of the host's own root tables count as values (`class`). Bit 8192 (`DOM_LOADS`).
- 250f2de, 2a524c5: shift-and-mask, lane-count and lane-read idioms as the host's own operations (`fold_idiom`, `uniform_inst`, `fixed_read`, `fixed_funcs`). Bit 1024 (`IDIOMS`).
- 15818ed, 99b03b8, 175d868, 250f2de, c3fd1d4: integer, call and float folds of vodka's `simplify`, here in `peephole`, and its `or_pairs`, `bool_not` and `fold_with_facts`. Bit 1<<19 (`PEEPHOLES`).
- 6afd6b4, 4cfce85: `heap_index_kinds`; a heap index used uniformly and one used non-uniformly are never joined, because that crashes AMD's compiler.
- Ours: `commute_call_operands` orders a commuting call's operands in place of vodka's `call_commutes`.

### Already here

- From upstream #5460, so not ported: division and remainder by a power of two, `xor` of an `xor`, `and`/`or` absorption, inverted select conditions, the UMin identities, the bitcast folds, and `learn`'s i1 select arm.

## vodka v0.5.2, shader translator, set B (2026-12-10)

Project: vodka (skuza-oss/vodka), as at v0.5.2 (9ce1d887). Licence: GPL-3.0-or-later. Upstream LarpCity's newer translator (#5460) was checked first; only what it lacks was taken.

### Taken

- vodka v0.5.2: wave-uniform reads folded and invariant wave waterfalls collapsed (`wave_uniform_set`, `fold_uniform_wave_reads`, `collapse_invariant_wave_waterfalls`), with vodka's seven tests. `emit/bitcode/opt.rs`, bit `WAVE_UNIFORM`.
- Ours: stricter rules on that pass for values made in loops, for the first-lane heap indices of the AMD host guard, for a waterfall that leaves to its own preheader, and for removed instructions.
- vodka v0.5.2: joins retyped to float and quad derivatives folded (`retype_float_joins`, `fold_quad_derivatives`, `quad_difference`), with vodka's tests. `opt.rs`, bit `IDIOMS`.
- Ours: an integer constant with a signalling NaN's bits keeps its join an integer, so one of vodka's tests runs that case as an integer.
- vodka v0.5.2: native operations for bit-field extracts, high dwords, 24-bit multiply-add and float class tests. `lower.rs`, bit `NATIVE_OPS` (vodka has these always on), with vodka's test and ours.
- vodka 15818ed: the stricter reading of alike values (`rule`, `alike_nowhere` and a test). `alike.rs`.
- vodka v0.5.2: the matcher for interval scan loops (`rewrite_interval_scan_loops`) and the wave-operations flag in `Shader::finish`, with two of vodka's tests. Bit `SCAN`.
- Ours: the rewrite behind that matcher, written so that every lane gets the same result as the old loop, and its tests.
- vodka v0.5.2: fast floating point and the plain legacy multiply (`strict_fp_insts`, `may_be_non_finite`, `contract_non_strict_fmad`, the short forms in `lower.rs`), with vodka's tests. Bits `FAST_FP` and `FAST_MUL_LEGACY`, off here (on in vodka), as neither is exact.
- Ours: clip and cull distance added to the strict outputs; vodka's comment names them and its list leaves them out.

### Not taken

- vodka's `MINMAX`: upstream LarpCity has it since #5460.

## vodka 15818ed ("S5") and a LarpCity branch row, shader translator (2026-12-11)

Projects: vodka (skuza-oss/vodka), GPL-3.0-or-later, 15818ed as at v0.5.2; LarpCity (larpcity/larp), GPL-3.0-or-later, branch `fix/linear-local-shadow-visibility`.

### Taken

- vodka 15818ed ("S5"): in a compute program whose console wave runs as one host wave, a first-lane read of an alike value is the lane's own value. `lower.rs`, `alike.rs`, bit `UNIFORM_FIRST`.
- Ours: the bit itself, the cache key for these programs (`by_hash::uniform_first_gate`), and the tests beside vodka's one.
- LarpCity branch `fix/linear-local-shadow-visibility` (Pyiner), fa3870da: the lane-pairs row for the local shadow tile classifier 2620618869072a85, with its comment. The branch says it clears the 16-pixel wall grid on an RTX 4090. `whole.rs`.

### Not taken

- #3854: its atlas change.

## CNF-Larp settings table, read by the launcher (2026-12-11)

Project: cmac's own `recommend` table (CNF-Larp). Licence: GPL-3.0-or-later. The table is built from the LarpCity community's settings-by-spec reports and cmac's own findings.

- The launcher's recommended settings do not copy the table: they run the built-in `cmac recommend --json`.
- Ours: the `--json` and `--now` flags. `apps/cmac/src/main.rs`, `apps/cmac/src/recommend.rs`.

## MiniXS v2.1.2-rc.8 and its AMD hang fixes, c3edca5 to bd01c3c (2026-12-11)

Project: MiniXS (Androtim/MiniXS), by Androtim and its contributors, branch `v2.1` at bd01c3c (tag `v2.1.2-rc.8`, #601); rc.7 (c3edca5) was taken before. Licence: GPL-3.0-or-later.

### Taken

- MiniXS #567 (Androtim), ccf6498: with ray tracing off, programs with ray queries are dropped on native Windows AMD instead of run on the empty top level. `cmac-gpu` `rt.rs`, `CMAC_EMPTY_TLAS_FALLBACK`.
- MiniXS #567, ccf6498, after larpcity/larp #2593: global enhanced barriers between copies on the copy queue only where allowed; off on AMD. `cmac-gpu` `host.rs`, `CMAC_COPY_ENHANCED_BARRIER`.
- MiniXS #482, e7a8ae4, and #490, c7ae275 (Androtim): at most 4 pipeline workers on an RX 9000 card under native Windows. `cmac-gpu` `pipeline/make.rs`, `CMAC_PRELOAD_RDNA4_CAP`.
- MiniXS #522 (Androtim), 81345dc: FSR frame generation pinned to FSR 3.1 on RDNA 4 when no version is asked. larp-amd pins 3.1 for the same kind of hang. `cmac-gpu` `fsrfg.rs`, `CMAC_FSR_FG_VERSION`.
- MiniXS #473 (Androtim), 0c335c9: a view-heap slot made null again also has its shift cleared. `cmac-gpu` `descriptor/host.rs`, `CMAC_UNMAKE_SHIFT_RESET`.
- MiniXS #446 (Androtim), 3112463, from larp-amd 05e4140; upstream's AMD release has the same (larpcity/larp 59e84336): a buffer view by element past the first 4 GiB is made null. `cmac-gpu` `byteviews.rs`, `CMAC_BIG_VIEW_NULL`.
- MiniXS rc.8, bd01c3c (MiniXS's own): the field-of-view hook returns early while it has nothing to do, and `set` takes the eased state's lock. `cmac-hle` `fov.rs`, `CMAC_FOV_FAST`.
- MiniXS's tests for these changes were taken where it had one.
- Ours: with both this RDNA 4 worker cap and vodka's compile RAM guard, both caps apply unless a number is asked. `pipeline/make.rs`.

### Already here

- RDNA 2 detection by PCI device id, from larp-amd. `amdgen.rs`
- MiniXS 8e223f7 (`RDNA4_SKIP`, the RX 9000 mesh program left out): here as `CMAC_AMD_LEAVE_OUT`, from larp-amd.
- The rest of MiniXS ccf6498 (order of ray-tracing reads and writes across queues, barriers before a structure copy): came with upstream #5484 and #5507.
- The lock-free `made_ready` look (vodka 43d60e8, `CMAC_MAKE_FROM_FAST`), the per-list byte-view cache (vodka 2d1dc51), the standing-table fast path (vodka 6ccc959, `CMAC_STANDING_FAST`) and the draw paths of vodka v0.5.0.
- Streamline's `BUFFER_BACKBUFFER` subrect (#5193) and the fence-wait detour's 25 ms (#5602, `CMAC_FENCE_WAIT_MS`).
- From upstream LarpCity, taken in its own section below: 1c319030 (#2268), c682b660 (#4409), 11d75f2a (#3372), 762f6076 (#2776). These follow 0e2680dc.
- From vodka v0.5.3 to v0.5.5, taken in its own section below: the raw-input mouse thread, `AtomicPair` and the dual-camera latch (79a6612). The cold-outlined `cardzones::times` (8c65543) was left to that pass too.

### Not taken

- MiniXS's launcher, command-line branding and README: out of scope.
- MiniXS's stream pool floor and card target margin by card tier (`pager.rs`, `cardmem.rs`): they set budgets by the card's size.
- MiniXS 4997a46: view heaps of 1,000,000, as upstream's AMD release has; the wide replacement variants answer its reason here.
- LarpCity #208: upstream's AMD release caps AMD at 8 pipeline workers; not taken for cards below RDNA 4.

## vodka v0.5.3 to v0.5.5 (2026-12-11)

Project: vodka (skuza-oss/vodka), by skuza-oss, `v0.5.2..v0.5.5`: cde79c7, 79a6612 (v0.5.3), 901ec6c (v0.5.4), 8c65543 (v0.5.5). Licence: GPL-3.0-or-later. Every item was compared by content.

### Taken

- vodka PR #196 (endcerro), vodka issue #207, 79a6612: the borderless window is no longer 1 px short. `cmac-gpu` `host.rs`, `CMAC_BORDERLESS_COMPOSED`.
- vodka issue #205, 901ec6c: DLSS-G's out-of-VRAM warning is read as a filled state. `cmac-gpu` `slfg.rs`.
- vodka issue #224, 79a6612: Reflex is paused while XeSS frame generation runs. `cmac-gpu` `reflex.rs`, `CMAC_REFLEX_WITH_XEFG`.
- vodka issue #223, 8c65543: the pipelines banner can be hidden. `cmac-gpu` `pipeline/make.rs`, `CMAC_HIDE_PIPELINE_BANNER`.
- vodka issue #239, 901ec6c: a guard on memory while pipelines are compiled. `pipeline/make.rs`; the switch `CMAC_COMPILE_RAM_GUARD` is ours.
- vodka PR #209 (Ioneelll), 79a6612: the wait for commit headroom ends with the bulk. `pipeline/make.rs`.
- vodka issue #185, 79a6612: DirectStorage workers at normal priority. `cmac-hle` `modules/dstorage.rs`, `CMAC_DSTORAGE_PRIORITY`.
- larpcity/larp #1816 (hasmangreg and ivorycrayon), by way of vodka 79a6612, vodka issue #215: a limit on how far members of the alias pool overlap. `cmac-gpu` `poolheap.rs`, `CMAC_ALIAS_OVERLAP_LIMIT`.
- vodka PR #178 (Jaerin), vodka issue #158, 79a6612: bottom levels larger than their range are built in a slab. `cmac-gpu` `rt.rs`; the switch `CMAC_BLAS_SLAB` is ours.
- SAS CNF CMAC LAUNCHER 1.4.2 (SASKOMANDO, GPL-3.0), 3c3ed03, via larpcity/larp #3362, by way of vodka 79a6612 (its issue #117): the camera's turn-rate limit is removed. `cmac-game` `hooks.rs`, `apps/cmac` `hooks.rs`, `CMAC_TURN_LIMIT`.
- vodka 79a6612: raw mouse input on its own thread. `cmac-hle` `modules/gameinput/mouse/raw_thread.rs`, `mouse.rs`, `CMAC_MOUSE_RAW_THREAD`.
- vodka 79a6612: `AtomicPair` and the same-tick latch for the direct camera. `cmac-hle` `mousehook.rs`.
- vodka 8c65543 (`LOOK_LOCKED_BY_BLOCK`): no mouse motion on the camera while the title has locked the look; fitted to our Darner look hook. `cmac-hle` `mousehook.rs`.
- vodka issue #231, after vodka PR #137 (megumiss), 8c65543: the language the title is told. `cmac-hle` `modules/kernel.rs`, `modules/xpackage.rs`, `CMAC_GAME_LANGUAGE`.
- vodka: its run-time switches are left out of the warm manifest's identity. `pipeline/manifest.rs`, `RUNTIME_ONLY_VODKA_ROUND3`.
- vodka #222 (isolated by Heyguys34), 8c65543 (v0.5.5): `narrow_guarded_selects` no longer rewrites through a dead select. `cmac-shader` `emit/bitcode/opt.rs`. vodka's test was taken with changed inputs; a second test is ours.

### Already here

- cde79c7, the mirror makeup (larpcity/larp #3260 + #3261).
- Upstream's #5461, #5464, #5466, #5470/#5122, #5473, #5488, #5490, #5504, #5507 and #5522, through the upstream and MiniXS rounds.
- The live F10 frame cap (upstream #3563, vodka #219).
- Startup worker scaling, the alias pool's residency priority, Streamline's status 39 and the keyboard and mouse prompts.
- The warm manifest is upstream's, a superset of vodka's.

### Not taken

- 79a6612: async-compute graphics-only states and the Async Compute Queue toggle; there is no host compute queue here.
- 79a6612, 8c65543: recovery of stuck frame generation and the two-frame `dlssg_rearm` split; our Streamline backend has no watchdog or re-arm.
- vodka PR #242 (Jaerin), 8c65543: the ray reconstruction moire fix; there is no such converter here.
- vodka #265, 8c65543: the XeSS frame generator setting fix; our choices differ.
- vodka PR #233 (SixEyedVixen), 8c65543: 16:10 presets and ultrawide changes; they rest on vodka's vendored ultrawide patcher, and ours is a different port of that mod.
- 8c65543: the control-enabled bit and the minigame right-stick list (`native_actions.rs`); no such module here.
- vodka #227, 8c65543: retired `.dxil` overrides; vodka's packaging.
- vodka's launcher and scripts (with the pagefile check of 901ec6c), native mod loading, MFG-Unlocker detection, OptiScaler, the winmm/dxgi proxies, `CMAC_HOST_NAME` and anything that downloads at run time: out of scope.

## LarpCity main, 0e2680dc to ddeceb8c and 4e2e51ad (2026-12-11)

Project: LarpCity (larpcity/larp), the forge's `main` ddeceb8c and GitHub's `main` 4e2e51ad (one commit more, #3522). Base: 0e2680dc with `release/v1.3.1` 072601bb (#4870). Licence: GPL-3.0-or-later. Merged three ways.

### Taken

Graphics card removal and hangs:

- #3372 (larping-clanker), merge 11d75f2a; c7b642a4, 96a02bf9, ce38c9cf, 2544e5b0: the wait for the card is made one second at a time and ends when the device is removed. `cmac-gpu` `host.rs`
- #5930 (Yahia Kemari), a06698e2, a rebuild of byburak3525's #3640: the dynamic descriptor ring finds a free run that lies across its search start. `descriptor/host.rs`
- #4123 (volkra), 98afe781, the fix of #3845: each thick 3D depth slab gets its whole mip chain.

Shader translator:

- #5912 (vanya890), ca056094: `readfirstlane` with no lane in EXEC.
- #2096 (egemego), ddeceb8c: wave32 `lane_uniform` tracks implicit destination VGPR reads; the DPP `row_mask` uses `console_lane`.
- #5918 (Yahia Kemari), 2d9f0628, a rebuild of #4915: an inline float of a 64-bit operand is read as a double.
- #2068 (YoshiNb), be8a6e74: operandless VOP1 and the VOP3 CMPX execution mask decoded.
- #5604 (jstBRA), ee93df2d: ballot extracts in conditional regions rewritten; `WAVE_READ_AT` wraps its lane.
- #2088 (YoshiNb), 59c31ead: decode slots set up only as control flow reaches them.
- #5601 (Christopher Pearce), 28560643: `CS_ShadowRenderTiledCascadesAlphaCB` keeps its whole-wave filter decision on NVIDIA. `by_hash.rs`
- #5603 (jstBRA), 9e7b1c3c: the structured `-O3` form of `191ecaed66eea3b1.compute.hlsl`.
- #5378 (dtoasted), 7aca5240: `cmac-shader`'s tests link on hosts that are not Windows.

Stability, memory and stutter in graphics:

- #1485 (eyyun), 17cbb1e7: global barriers deduplicated.
- #1025 (SteamEngineAmur), d6310f96: `Held::retain` and the finals' allocations.
- #2776 (Anon0ne), 717ed750, acb0cc33, 568f06e0: descriptor list words packed in command-list scratch.
- #3035 (Anon0ne), af15a7e6, 15b2254a: mip store trims once per title frame.
- #3328 (Assaf112), 70b35b72 to 4eab6e0c: write-combined demand tracking.
- #2676 (BeegSchmooze), 73e365cb to 36b2e01c: the memory account is logged when the card passes its budget. `hostmem.rs`
- #2268 (Kisanae), 2e5ab085, 3ddf94da, 9c8abfa4: the overlay's upload pool. `overlay.rs`
- #4974 (Saurabh Bhoir), bc1f1dbb: pages past the directory offsets left unmapped.
- #1998 (egemego), 5345a1c9: cached alias layouts checked against the resources. `texture.rs`
- #2004 (egemego), c5f9a1d1: meshlet decode bounds and NaN/Inf vertices before BLAS builds. `rt.rs`
- #4620 (cjt42554-crypto), f6c29944: pooled heap growth retried after a passing out-of-memory. `heaps.rs`
- #4927 (Saurabh Bhoir), de4ae5b4: the console prebuild call guarded.
- #2891 (0nezer0), f558d4a7: pending descriptor work recorded while table entries are rebuilt.
- #5409 (SnakeD), ce8bda10: a list's table constant fills checked at its close.
- #5119 (liam-mcelhaney122), 8e8c8aaf: buffer objects' uploaded copies in the layer's card heaps.
- #4448 (o w s), 13d9b4f1: the mip lock let go before upload memory is read.
- #1945 (KelboLive), 0427db34: the pipeline catalogs mapped, not copied. `pipeline/created.rs`, `CMAC_CATALOG_MMAP`
- #2993 (KelboLive), 77482fb1: the warm start says whether it reuses blobs. `make.rs`
- #5890, #5003, #5011 (Yahia Kemari, ec83def5; Saurabh Bhoir, f882d559, 443a1fa7): the warm manifest kept across input settings, `CMAC_DSP_REVERB`, `CMAC_SUBRENDER_WORKERS` and the input script's path. `manifest.rs`
- #4925 (Saurabh Bhoir), f331b99e: the `preload_threads` setting. `pipeline/make.rs`
- #5891 (Yahia Kemari), b63acff4: every thread's stack at the first stall report. `stall.rs`
- #5894 (Yahia Kemari), 512af788: compute roots of dropped indirect dispatches.
- #5120 (liam-mcelhaney122), cb8246a6: only presents the swap chain took are counted.
- #4909 (s3lverd), d471e943: the frame line's copy time in nanoseconds.
- #3000 (Juliano Laranjeira), f7a5e70d: GPU time by render phase under `CMAC_CARD_TIMES`. `cardzones.rs`
- #1812 (GreatJack12), aea0b5d9: streamed content given up is logged in every build.
- #4409 (chrisohearn), c682b660: frame generation's evicted kept inputs retired; Streamline's per-present line under Wine quieted. `slfg.rs`
- #4681 (Assaf112), c4e236a2: the radar viewport with screen-edge layout.
- #3004, #3010 (vanya890), 8bad4943, d166e2f1: fewer allocations.
- #3756 (Youness El Alami), d5d83e63: FSR dispatch slots on the stack.
- #5821 (lysergia25), 2e8eac1d: host tests skipped on a card the start refuses.
- #3165 (vanya890), c0938a20: physical RAM in the F9 panel.

System layer, loader and core:

- #2144 (Nicolas Ferreira), fdec0c3f, 0d90d285, 2139d1b3, d48bc818, b011e16a: memcheck, a checked reader of title memory for the input hooks.
- #2264 (Kisanae), e902f10e: AVX2+FMA in the partitioned convolution.
- #4887 (Pavan Rikhi), 6a0612c0: the host-abort line.
- #2314 (amazedturnip), dce9910b: the driver's shader heap size reported exactly.
- #4359 (s3lverd), 1670208a: title DLL import names kept inside the title folder.
- #2265, #3323, #5126 (turnip, d8d21dec, 7d241d31; liam-mcelhaney122, 58f9c9c6): crash and stub-page checks.
- #3303, #5847 (turnip, 67c88eae; RedactedMule, cdbdb3b8): `CMAC_LOG`/`RUST_LOG` parse warnings and trimming.
- #1274, #5876, #5848, #5856, #5853 (skid, eff554d7; vanya890, 5993224a; RedactedMule, f8e92431, ae120169, 7f7f6c68): padded and non-text switch values.
- #3335 (turnip), 0c18380f: the Agility SDK version.
- #3517, #5863, #5914 (turnip, ed1373a7; RedactedMule, 2e1e2055; Yahia Kemari, 9344c6e9): DirectStorage bounds.
- #3702, #4096, #3944, #4929, #3091 (Assaf112, 095bf0e5, 8adda889, 6d3cdb61; Saurabh Bhoir, 39ae98e6; vanya890, fda23670): XG and XMem bounds and buffers.
- #3639 (byburak3525), 0168450d: `..` on short virtual-drive paths.
- #3946, #5129, #4558, #3557 (Youness El Alami, 64c7f0d3; liam-mcelhaney122, 944f5b59; cjt42554-crypto, b86ec277; turnip, 3a8ea84f): saves and storage. `xgamesave.rs`
- #4970, #2205 (Saurabh Bhoir), 9f925240, 85cebaae: the relaunch handle and the `WM_CLOSE` target.
- #4222 (turnip), 7c263453: manifest TitleId parsing.
- #2232 (turnip), 2b09866f: PE entry point check.
- #3309 (turnip), 3370524b: nvprofile query failures.
- #2783 (scratchyone), 0a937028: the picture's window erased black.
- #4486 (Youness El Alami), ad3d6654: repeated spatial endpoint warnings counted.
- #2697 (Bryan Valverde), c726e095: the recording threads' TLS cache. `subrender.rs`
- #5875 (vanya890), 15cc1ce4: zip-logs takes the launcher's stderr file.
- #5854 (RedactedMule), 213cf2c0: `CMAC_TRACY_WAIT` checked.
- #3522 (turnip), 4e2e51ad, GitHub's `main` only: a process-unique temp name for `write_if_changed`.
- Tests: #5722 (Assaf112), f9373ede.
- Tests: #1829 (Daan), 3c89278c, 7fb6e54b, ea4fd37a: the switch registry.
- Tests: #3111 (turnip), d3df288f.
- Tests: #5855 (RedactedMule), 519e1a0b.

Input and the F10 menu:

- #2228 (Mike), 984f8ded. `gameinput.rs`
- #1262 (vanya890), f071be55: seat probe states logged. `vehicle.rs`
- #2702 (arthurbcanfild), 6f1211db: input script steps timed from when the title gets input.
- #2087 (YoshiNb), ab5927c5: PlayStation pads keep their rumble slots.
- #2258 (Saurabh Bhoir), 38636f3d: keyboard map routing and the Ctrl alias.
- #3562 (Samim D.), 3e9fdb0d: the still cursor hidden in controller play.
- #3189 (Jeff Mitchell), f4c3c8ab: the cursor clip put back.
- #4215 (Pedro Castro), bc1bccdb: the Default hint names the profile's key.
- #2756 (Jean-François Morin), 3363f3ad: the world map ring on ultrawide.
- #2149 (Nicolas), 013fcd68: action names for the logs.
- #2626 (Youness El Alami), 792dc65c: controls no longer revert after a rebind.
- #2535 (Andper), b31fd01d: extra bindings kept in backups.
- #3401 (turnip), ac7a3986: an invalid size variable no longer hides `CMAC_RESOLUTION`. `settings.rs`
- #3649 (Youness El Alami), 8351b169: session and total playtime. `settings/menu.rs`
- #5840, #5844, #5878 (RedactedMule, ad1d0288, 49351f92; vanya890, 8a363853): locale keys for a setting, the HUD placement choices and every start reason.
- #5869 (vanya890), d54186ec: vehicle bindings of older Classic profiles.
- #5872 (vanya890), dc522b9b: an explicit 4K kept by `recommend`.

Documents:

- #3608 (BeegSchmooze), ed8d2d65: the exit code of a hung `cmac.exe`.
- #4248 (Youness El Alami), d3079367: two signatures of one crash address.
- #5728 (Mert Bak), ca740a91: checking extracted archives; #5729 (Mert Bak), 067066f2: the loader's hint for the same.
- #4809, #4152 (bangforyourbuck-sudo), 690874fc, 8ed653cc: keys in the controls page.
- #3177 (Youness El Alami), d0508671: Steam Controller on Windows.
- #2574 (Youness El Alami), d62a65b6: NVIDIA driver cache sizing.
- #5730 (Mert Bak), d2df6634: the decoded cache's disk-space guard.
- #1988, #1852 (Tevan Carrell, 63fb3322; Pavan Rikhi, fe6457b6): the nested contributor guides.

The release merge:

- #5804 (lysergia25), e04f8f0a: merges `release/v1.3.1` into `main`; most of it was here already.

Where these met parts taken from other projects:

- #3372 stands beside vodka b766927's `CMAC_CARD_WAIT`, which keeps its report and watchdog.
- #5930's second search bound is used in vodka 468eb24's bitset search (`CMAC_DYNAMIC_BITSET`).
- #4620 is joined with vodka 4880fc4's `empty_since` mark.
- #1945's mapped catalog feeds the parallel hashing of vodka 6d08b4d; `read_complete` stays for MiniXS's reading back of one container (`CMAC_SHED_DXIL`).
- #5891 is joined with vodka's `CMAC_STALL_STACKS_FIRST`, and #1998 also covers vodka's direct alias plan.
- #5603 carries vodka efcd2ae's `CMAC_TILE_LIST_UINT` build.
- #3557 is joined with MiniXS's retries of passing file errors.
- Ours: #2535, #2626, #2676, #2993, #3000, #3401, #3649, #4925, #5601, #5844, #5848 and #5878 are fitted to this tree's own code; our test of #4570 now checks `selection`.

### Already here

- #5401, #3169 and #3541.

### Not taken

- Tools: #5290, #5307, #5842, #5837, #5845, #3829, #3037, #5870. CI: #5811, #5899.
- #5806: the Linux scripts, Nix flake and `docs/linux.md`. #5025: `SECURITY.md`. One guide file of #1852.
- #4478 of the release line: OptiScaler and MFG Unlocker use and detection, and the frame-generation count that rests on them. Out of scope.
- #2209: `winmm` classification for mods. #3360: shared mod folders on Proton. Out of scope.
- #5727 (the rc.3 `user.env` notes) and #4673 (a third-party launcher): documents for packages and tools not used here.
- The release line's HDR rows: this tree has its own HDR from Darner.
- The release line's texture-detail lines by card size and its first-start offer of recommended settings.
- #2220 (gaoxin), d85f89c8: the F9 panel's VRAM target; this tree's VRAM row is its own.
- Credit lines of the weather module that name the title were left out.

## LarpCity main, 4e2e51ad to e2123dc7 (2026-12-11)

Project: LarpCity (larpcity/larp), the forge's and GitHub's `main`, both at e2123dc7, 16 commits past 4e2e51ad. Licence: GPL-3.0-or-later. Merged three ways; #5929 was applied by hand. The source of this record names no authors for this range.

### Taken

- #1642, ebd92b72: a pipeline already dropped in this frame by the wait budget returns at once. `draw.rs`, `hudless.rs`, `list.rs`, `pipeline.rs`, `pipeline/make.rs`
- #3327, 1c272a7d: the manifest's `SizeMB` saturates instead of wrapping. `runtime.rs`
- #4276, 9ca2288e: a pad keeps the map cursor until the mouse is used on purpose. `mapmouse.rs`, `gameinput.rs`, `gameinput/mouse.rs`
- #5945, 99fc252f: bindings read by each control's key with its other spellings. `gameinput/mouse.rs`, `settings/share.rs`
- #5929, 5a5ff148: flipped comparisons are one value for `merge` and the dominated facts. `opt.rs`
- #4764, 79781057: the AVX2/BMI2 BCPack decoder. `bcpack.rs`, `bcpack/avx2.rs`, `bcpack/bc7_fast.rs`, `bcpack/reference.rs`
- #5956, 938a268f: an SSE2 path for the shadow copies' changed runs. `shadow.rs`
- #5948, e2123dc7: the view-heap probe logs its HRESULT.
- #3293, 316c125b: the preferred UI languages are asked again when the list grows between the two calls.
- #5925, fc99aeea: `cmac nv-profile` can isolate and cap NVIDIA's DXCache folder. `nvprofile.rs`
- #5952, 88c6e169: `cmac config` also shows the compiled pipeline folder.
- Ours: #4276's motion check also serves vodka's raw input thread; #4764's fast path keeps this tree's `CMAC_BC7_ROTATION_FIX`; #1642 is joined with this tree's wait rules; #5925's settings are on a line of their own.

### Not taken

- #2273: Unix data folder. #2608: CI. #5927: release process in the contributor guide.
- #3316: `winmm` mod host path; mods are not ported.
- #5864: cmac's own German catalogue; this tree uses the root catalogues, which have all its keys.

## MiniXS v2.1.3-rc.1, bd01c3c to c057e8c (2026-12-11)

Project: MiniXS (Androtim/MiniXS), by Androtim and its contributors, tag `v2.1.3-rc.1`, c057e8c (its #608; co-authored by CaullenOmdahl and ramon-victor). bd01c3c is also the tag `v2.1.2`. Licence: GPL-3.0-or-later.

### Taken

- MiniXS c057e8c, for its issue #607 (CaullenOmdahl): `CMAC_CORES=ccd0` takes one core complex where several are alike. `cmac-hle` `modules/placement.rs`
- MiniXS c057e8c: heavy background workers bound to the cores left over. `placement.rs`, `modules/dstorage.rs`, `cmac-gpu` `thread_hooks.rs`, `pipeline/blobs.rs`, `pipeline/make.rs`, `CMAC_CORES_BG` (off here, on in MiniXS).
- Ours: a pipeline worker kept for play moves to those cores only once the bulk is made.
- MiniXS c057e8c (`compute_shown_fg_fps`): the shown frame rate with any frame generation. `perfpage.rs`, `record.rs`, `specs.rs`, `overlay/perf.rs`
- MiniXS c057e8c: `CMAC_CORES` and `CMAC_CORES_BG` left out of the warm manifest's identity. `pipeline/manifest.rs`, `RUNTIME_ONLY_MINIXS_213`
- MiniXS's tests for `ccd0`, the background workers and the shown rate, adapted.

### Already here

- `CMAC_CORES=fast` on two alike complexes: here as upstream's `largest_cache_mask`.
- larpcity/larp #4927 (de4ae5b) and #5011 (443a1fa), which the MiniXS release also carries: left to the upstream merge.
- `CMAC_MOUSE_RAW_THREAD` as a run-time switch.

### Not taken

- MiniXS's `NOTICE` entry (#46) and README: its own credits; this section names the sources.
- MiniXS's cache pruner (`cacheprune.rs`) and separate catalog writer thread have no counterpart here to bind.

## vodka v0.5.5, speed differences (2026-12-11)

Project: vodka (skuza-oss/vodka), by skuza-oss, v0.5.5 (8c65543). Licence: GPL-3.0-or-later. Every speed-related difference was compared by content.

### Taken

- larpcity/larp #3863 (Jonas G. Morsch; happyrain01's lock per table), as vodka carries it (a6ec222, 8d16ed3, 2d1dc51, 225e47f, 9ac7af7, 9ce1d88's COM pins): deferred command lists, now on by default on NVIDIA as in vodka since 6d08b4d. `cmac-gpu` `list/thin.rs`, `CMAC_DEFER_LISTS`
- vodka a89d025, after MiniXS #501: a cap on pipeline workers during play. `pipeline/make.rs`, `CMAC_IN_WORLD_PIPELINE_WORKERS`
- Ours: held-back workers wait a tenth of a second at a time, and a pipeline queued in play wakes every worker.
- Ours: `CMAC_PIPELINE_BLOB_QUEUE_MB` (the bound from vodka 9ce1d88) no longer discards the warm manifest. `pipeline/manifest.rs`

### Already here

- Frame pacing, folded sends (vodka's `CMAC_COALESCE_SENDS`), the descriptor and memory paths, the translator's passes, the ray-tracing paths, the audio work and the subrender workers: the same as vodka's, or a superset.
- The driver profile (nvprofile) here is from Darner.

### Not taken

- fb9c548, with the fixes in 79a6612 for #206/#165/#220: the async compute queue (`CMAC_ASYNC_COMPUTE`). It needs state and barrier work that was not done in this round.
- bcda79b (larpcity/larp #4648): the load-time patch for processors without `CLZERO`.
- `FAST_FP` and `FAST_MUL_LEGACY` on by default: not exact. `CMAC_PLACE_MOVE` on by default: it stays off here.
- 6ac2444 (v0.2.1): geometry pipelines that are not waited for; it trades a hitch for missing geometry.
- List coalescing of sprints 5 to 8, the striped `watch.rs`, 4 KiB dirty tracking and `cold_skip`: each rewrites a core path.
- DLSS-G through Streamline with 2 back buffers (0.5.2): a different design from ours.

## vodka v0.5.5, MiniXS and larp-amd, picture quality (2026-12-11)

Projects: vodka (skuza-oss/vodka), `origin/main` 8c65543 = v0.5.5, GPL-3.0-or-later; MiniXS (Androtim/MiniXS), `v2.1` after c057e8c, `main`, `exp/minixs-x-vodka` 83be6c9 and other branches; larp-amd (iceboerg00/larp-amd); and the projects in `CREDITS.md`.

### Taken

- vodka accc12a (Antigravity): DLSS gets the title's reactive mask. `cmac-gpu` `dlss.rs`, `CMAC_DLSS_REACTIVE`
- vodka 69079db (skuza-oss): RCAS and CAS sharpening of DLSS's picture; the shader is AMD FidelityFX's RCAS and CAS as vodka wrote them, with vodka's test. `cmac-gpu` `sharpen.rs`, `CMAC_SHARPENER`
- Ours: that pass keeps our copy of the output and stands beside NVIDIA Image Scaling; the strength stays off by default (0.2 in vodka).
- vodka `mip_bias.rs` at v0.5.5, after its 7bb2154 for larpcity/larp #2018: `CMAC_MIP_BIAS=auto` and `auto-soft`. `cmac-gpu` `sampler.rs`, `dlss.rs`
- Ours: the bias acts only on anisotropic samplers with mips in descriptor heaps.

### Already here

- vodka's per-program rules, replacement shaders, DLSS creation flags, screen effects, draw distance and texture distance rows, from earlier vodka rounds. Darner's screen-effect strips came through vodka.
- `CMAC_SKIP_GAME_TAA`, as upstream has it.
- VI-Ultrawide is built in (v0.1.9).

### Not taken

- vodka's DLSS Ray Reconstruction (`rr.rs`, `rr/convert.rs`, `rr/gbuffer.rs`), with the moire fix 8c65543 / PR #242 (Jaerin): it reaches into the draw path and needs `nvngx_dlssd.dll`.
- vodka's DLSS preset `K`: `M`, LarpCity's default, is kept. vodka's `hdr` row: HDR output here is from Darner (`hdr.rs`).
- vodka's zero-copy sharpening target: it changes the DLSS call. vodka's XeSS upscaling (`xess.rs`): it needs a run-time download.
- MiniXS `exp/minixs-x-vodka` (83be6c9): vodka v0.4.15's engine on MiniXS v2.1; this tree has vodka's later work.
- larp-amd: AMD frame generation (FSR's swap chain, its flicker fix) and HDR luminance.
- VIctory and its forks (DexNom, Belobug, ZJOU, myokex): sources of Mudskipper's AMD engine, not LarpCity forks; their ambient light with ray tracing off overlaps Darner's lighting.
- larp-weather-fix: read beside upstream's weather fix, which this tree ships.

## LarpCity main, e2123dc7 to 96323425 (2026-12-11)

Project: LarpCity (larpcity/larp), the forge's `main` 96323425, 31 commits past e2123dc7. Licence: GPL-3.0-or-later. Merged three ways.

### Taken

- #2259 (Juliano Laranjeira), 2447376c: `copy_into_block` bracketed by a COPY_SOURCE barrier where needed (black phone photos on AMD). `barriers.rs`, `list.rs`, `resource.rs`, `host.rs`
- #3330 (Logan), 3bd694ac: a submission is split where a title texture's barrier ends its execution scope. `barriers.rs`, `host/scopes.rs`, `copyback.rs`, `barriers/scope_hardware_test.rs`
- #5951 (Yahia Kemari), 45c85098, with its test seam #5999 (Yahia Kemari), 0c006d34: the frame-generation size warning names a size that fits. `output_mode.rs`, `settings.rs`
- #4195 (Aimar), 54dff60f, its Windows part: Alt+Enter back from borderless keeps the window visible. `host.rs`
- #5997 (vanya890), 540346c1: `Kind::Card` pool tests serialised. `heaps.rs`, `shadow.rs`
- #4990 (Kevin Rojo), daf77783: `cmac tdr` shows and raises Windows' GPU timeout. `apps/cmac` `tdr_cmd.rs`, `tdr.rs`
- #6016 (vanya890, with christopear and RedactedMule), c2f2cc12: the pipelines banner counts loaded, skipped and new pipelines; upstream's words in the catalogues. `pipeline/make.rs`
- #5329 (Yaroslav Gontovoy), 94d17b14: idle LDS reads guarded in the static sphere emitter.
- #3641 (byburak3525), 51043419: `_g16` image address counts and `ds_wrap_rtn_b32` data operands decoded.
- #5437 (Imontlaji), 2de369b2: the console's pixel-shader waterfall loops kept on Windows AMD RDNA 1. `shader_cache.rs`, `CMAC_PS_KEEP_WATERFALL`
- #1837 (DanteP), ebee99cf: `s_add_i32`, `s_sub_i32` and `s_addk_i32` set SCC to their signed overflow. `emit/bitcode.rs`
- #4916 (s3lverd), 1b239079: an inline float of a 16-bit integer operand is read as its f32 bits.
- #4694 (cjt42554-crypto), 5f05d69b: guest MODE.IEEE writes honoured in `v_med3_f32`. `emit/lower.rs`
- #5980 (ExzoTikStyle, Kal0s-design), 5abd782a: no wave-wide widening around `s_barrier` in a group of several console waves. `emit/mod.rs`
- #4371 (s3lverd), 4c51d532: a panicking DirectStorage request fails instead of losing its worker. `dstorage.rs`
- #4358 (s3lverd), 6c5788a7: PE section raw ranges and export directories checked against their bounds.
- #6003 (mihalij), dc23d758, the fix of #5954: a raw mouse packet's two axes are added and taken as one word. `gameinput/mouse.rs`
- #6021 (mihalij), f4947489: seat and camera changes logged in a release `play.log`.
- #5444 (HolyRoses), abf69ac8: Nintendo prompt labels. `gameinput/sdl.rs`, `CMAC_PROMPTS`

Where these met parts taken from vodka:

- #3330's scopes also carry vodka 7a943dd's reused marks (`CMAC_REUSE_MARKS`). Ours: the cuts move with folded sends, and the switch `CMAC_SUBMIT_SCOPES`.
- #5980's `barrier_in_wide` takes the place of vodka b766927's; vodka's test of the switch off was changed to match.
- #6003's motion word also serves vodka's raw input thread, and #4694's float mode feeds vodka's `CMAC_F16_NATIVE` path.

### Not taken

- #5974 (ExzoTikStyle), 6827bce9: guarded uses by dominating branch facts. #5949 (ExzoTikStyle), 1d5d20da: invariant DXIL handle hoisting. Both are opt-in upstream, and their bits are in use here.
- #2530 (Kassadd), 2116141f: the pause menu's gamepad entry to upstream's settings; this tree's F1 menu is its own.
- #4195's Wine part and its live-window test.
- #2086 (YoshiNb), a1a377c3: the present log line's total interval, for upstream's `tools/frame-report`.
- Tools: #6017, #5992, #5991, #2838. Documents: #6032 (`SECURITY.md`), #6023 (README credit links).
- #2075: the Persian catalogue under `locales/`; this tree uses the root catalogues.

## AMD code kept in this tree (2026-12-11)

- The AMD code from upstream LarpCity (`cmac-gpu` `antilag.rs`, `amdgen.rs`) and the larp-amd changes named above stay in `nvidia/cmac`.
- `amd/cmac`, its port notes and the pack of cmac's official Windows AMD package were removed from the repository.

## LarpCity main, 96323425 to 53ce8118 (2026-12-11)

LarpCity (larpcity/larp), branch `main`, 12 commits past 96323425 up to 53ce8118, GPL-3.0-or-later. Each file was merged three ways; `safecopy.rs` was merged by hand. When they were taken, the items carried a comment naming LarpCity, the pull request, its commit and its author.

### Taken

- #4774 (shreezzz), 8c61cff6: short reads of the title's memory, up to 1 KiB, use a leaf SSE2 routine. Longer reads keep vodka's AVX2 routine (vodka a6ec222). `safecopy.rs`, `CMAC_SAFECOPY_SMALL` (our switch)
- #3782 (chefulano), 31931924: after DLSS frame generation fails with an invalid parameter, one warning names both DLSS files and their versions where they differ. `dlssfg.rs`
- #3313 (zorde23, with vanya890), 2566fff2: the achievement progress the title reports offline is kept in a file on the player's PC; nothing goes over the network. `achievements.rs`, `modules/xuser.rs`, `runtime.rs`, `CMAC_ACHIEVEMENTS` (our switch)
- #6039 (mihalij, with Pedro Castro), 0a0bc137: ABC int and uint pool entries are read as full 32-bit values. `abc.rs`
- #4550 (cjt42554-crypto), 3c5225dc: an inline ray's validity check compares its extents by their bits. `emit/rayquery.rs`
- #4524 (cjt42554-crypto), 571e4875: `CMAC_WARP=1` takes only a software adapter. `emit/host.rs` and shader tests
- #2922 (Arno DUBOIS), 53ce8118: the med3 clamp test of a NaN accepts either sign of zero. Test only, `buffer_tests.rs`
- #6036 (mihalij), ca83220c: the write-combined heap's tests check the exact final overlap. Test only
- #4948 (Saurabh Bhoir), ff15528a: the FAQ explains that the internet connection seen with frame generation on is NVIDIA Streamline's. `docs/faq.md`

### Not taken

- #1208 (skid, with vanya890), 16e7939b: starting profile for 16 GB RAM and 8 GB cards; it describes LarpCity's own automatic budgets and menus, and partly its Linux package.
- #6038 (vanya890), 82aecdd6: search order of `CMAC_CONTROLS_INI` in the docs; that row is not in our docs.
- #6048 (mihalij), 9dde1ded: `tools/frame-report` skips zero-length present samples; our tools folder differs.

## MiniXS, checked again (2026-12-11)

MiniXS (Androtim/MiniXS), `v2.1` at c057e8c (tag `v2.1.3-rc.1`) and `main` at 8a58d63 (merge base 9fb5c96), GPL-3.0-or-later. Nothing new was taken.

### Already here

- #531 (Shashank Mahajan), 8a58d63: a high-performance adapter for the start-up video memory estimate; our own card reading asks for that adapter first.
- #507 (Arthur), 92e2f33: docs on what `CMAC_SKIP_BINK` and `CMAC_SKIP_INTRO` skip; the same facts are here from LarpCity, in other words.
- rc.4 (b33d725, #501) and rc.5 (49aed73, #502): save retries and storage priority were taken earlier; the 6-core scheduler and the sync pipeline wait were already here.

### Not taken

- The "General Smart Memory Engine" of rc.4 and rc.5: it sets budgets by card size.

## vodka v0.6.0, memory, texture streaming and heaps, 8c65543 to 88d765f (2026-12-11)

vodka (skuza-oss/vodka, by skuza-oss), commits after 8c65543 (v0.5.5) up to `origin/main` 88d765f, GPL-3.0-or-later. Some parts are vodka's ports of LarpCity pull requests or adapted from OceanDrive, as named.

### Taken

- vodka ec760fe, its port of LarpCity #5692 (commit 15e0c686), without that pull request's chunk moves: ray tracing's fixed tiles live in small 4 MiB heaps of their own. `heaps.rs`, `CMAC_FIXED_TILE_HEAPS`
- vodka 505b2e6, adapted from OceanDrive 58d4718b8b: global barriers of one call with the same sync scopes are merged, and covered ones are dropped. `barriers.rs`, `CMAC_BARRIER_MERGE`
- Ours, on top of the barrier merge: a specific access never covers `COMMON`, and only an entry that is still kept may cover another.
- vodka 88d765f: a CPU fence wait no longer creates the D3D12 device. `host.rs`
- vodka 88d765f: larger heaps for streamed textures on a card with room. Adapted: vodka's smaller size for all other cards was not taken. `texheap.rs`, `CMAC_TEX_BLOCK_STREAMING`
- vodka a446760: `CMAC_D3D12_DRED=hw` turns on the runtime's device-removed data without our own notes of every command. `host.rs`

### Already here

- Mimalloc tuning, `CMAC_MIMALLOC_TUNE` (from MiniXS 179d80e / Praisser 03ad2d8).
- LarpCity #5399 (upstream 0605797f): `slots_showing_batch` and deduplicated retirement.
- LarpCity #5646 (upstream b99238c7): `asked_any`, `writes_into` and the lock-free `card_dirty` hints.
- DXIL shedding, `CMAC_SHED_DXIL` (MiniXS 179d80e); off here, on by default in vodka 0.6.0.
- LarpCity #5691: its streaming pressure and target margin.
- vodka's fix for a use after free on the copy queue: our code never had the skip that caused it.

### Not taken

- Sparse alias pool: LarpCity #5693 as vodka ec760fe ports it, with the fixes ab873b8 and a446760 (`CMAC_ALIAS_TILED`). Our `poolheap.rs` is laid out differently.
- Direct video memory writes: LarpCity #5707 as vodka 505b2e6 ports it, with the fixes of ddc2baa (`CMAC_HEAP_DIRECT`, `CMAC_OBJECT_DIRECT`). Off by default in vodka.
- "Host hots": vodka 505b2e6, from OceanDrive 58d4718b8b; vodka's a446760 put part of it back after a use after free on the copy queue.
- Scoped UAV barriers for ray tracing: vodka 505b2e6; the global barrier also orders the title's own shader writes.
- Streamed texture heap compaction: LarpCity #5691 as vodka 3fa131b ports it, with cab1ce0 and the cadence change of 88d765f. Too large a change against our reworked files.

## vodka's Frame Warp, NVIDIA Reflex 2 (2026-12-11)

vodka (skuza-oss/vodka, author skuza-oss), 3c70b8f, a1070b5, 09a4fe7, a207513 and parts of 360e65a, as of `origin/main` 88d765f, GPL-3.0-or-later. Read only; nothing was ported.

### Not taken

- Frame Warp: it needs NVIDIA's `nvngx_latewarp.dll`, which is not carried here and which vodka does not ship either. The earlier compute version that worked without it (3c70b8f) was removed by vodka itself in a207513.
- Credit, if it is ever ported: vodka (skuza-oss/vodka, GPL-3.0-or-later), author skuza-oss.

## vodka v0.6.0, submission, pipelines, ray tracing and picture fixes (2026-12-11)

vodka (skuza-oss/vodka), 8c65543 to `origin/main`, GPL-3.0-or-later. Parts from LarpCity, OceanDrive and recompdev/tequila are named at each item.

### Taken

- vodka c0014e1 (skuza-oss), LarpCity #5706: a worker thread sends the title's submissions, signals and waits in order. `submitahead.rs`, `queue.rs`, `fence.rs`, `CMAC_SUBMIT_AHEAD`
- vodka c0014e1; the shader is OceanDrive's (SpaYco and contributors, GPL-3.0): the volumetric froxel shader. `6697dff15287e544.compute.hlsl` and `volumetric_froxel_march.hlsli`, byte copies with a credit comment.
- vodka 682ed12 (skuza-oss), LarpCity #5479, with the bounded scratch pool of 88d765f: streamed block-compressed texture levels are detiled on the card. `detile_gpu.rs`, `mips.rs`, `host.rs`, `CMAC_GPU_DETILE`
- vodka f66e98a, vodka pull request #443 by rison1337: two shoreline targets with different layouts no longer partly share memory, which showed as a blue fringe at the water's edge. `poolheap.rs`, `CMAC_ALIAS_FLOAT_APART`
- vodka f66e98a: the fed heap's wait sleeps after its spins and yields. `heapfeed.rs`, `CMAC_FEED_WAIT_SLEEP`
- vodka f66e98a: release builds use fat link-time optimisation.
- vodka 2185717: a lock around the build of the replacement shaders. Written another way here, because vodka's `File::lock` needs a newer Rust version. `build.rs`
- vodka 360e65a (skuza-oss), adapting recompdev/tequila b1bafc74 (GPL-3.0): a log line that says where the time of a slow frame went. `host.rs`, `thin.rs`, `reflex.rs`, `frame.rs`, `heapfeed.rs`, `pipeline/make.rs`, `CMAC_HITCH_MS`
- vodka 360e65a, from tequila: the translator threads run at above-normal priority and opt out of power throttling. `list/thin.rs`, `CMAC_THIN_PRIORITY`, `CMAC_THIN_CORES`

### Already here

- vodka 05788f5 (LarpCity #2004, #5484, #5507): meshlet bounds checks, cleaning of NaN and infinite values in ray tracing geometry, deduplicated copy barriers and a cross-queue ordering test.

### Not taken

- vodka f66e98a, after Xmarc/recompdev: above-normal relay priority as the default. Ported, but not made the default; `CMAC_MMCSS_RELAY=0` gives it.
- vodka f66e98a: DLSS Super Resolution kept with Ray Reconstruction (no Ray Reconstruction here at that date), the backoff in `heapfeed/direct.rs`, and the tiled half of the shoreline fix (needs LarpCity #5693).
- vodka 7240810 and 3db3d95: preloading of the no-depth graphics pipelines and preloading before cutscenes; built on vodka's own pipeline tiers.
- vodka 360e65a, other parts: background workers on efficiency cores (`CMAC_BG_ECORES`), broader pipeline retention, `CMAC_PIPELINE_BANNER`, `CMAC_IN_WORLD_PIPELINE_WORKERS`, frame generation pause reasons, launcher and settings.

## LarpCity main, 53ce8118 to aad142541 (2026-12-12)

LarpCity (larpcity/larp), branch `main`, 53ce8118 to aad142541, 305 commits, GPL-3.0-or-later. Merged three ways, with every conflict read by hand. When it was taken, every code change carried a comment with the pull request, its author, the source commit and the date.

### Taken

Shader translator and shaders:

- #6196 (ExzoTikStyle, with vanya890; after #3913 by ZerefDragnee1l), 51ad22ead: an instruction's words and operands are kept inline and register reads are made once. `gfx10/fields.rs`, `gfx10/mod.rs`, `ir.rs`, `emit/lower.rs`, `emit/sites.rs`, `emit/sites/plan.rs`, `tests/perf_parity.rs` (six of its nine expected values are now ours)
- #4316 (ilovetoscam), f2cb0c1de: DXIL bitcode is written straight to bytes. `emit/bitcode.rs`
- #5017 (Aiden Cabrera), bc75693d3: only its test `fx_words_hashes_a_boxed_condition_set_as_its_slice`; the speedups were already here from vodka. `structure.rs`
- #5515 (Vezlin1), fd9ea6beb: a divide and remainder loop becomes a bit-exact two-step float split. `emit/lower.rs`
- #4501 (hol0slic3r), 729e24ee4: integer median bounds and extreme operands are folded. `emit/lower.rs`
- #3387 (Xyzstk), 55f2ee00e: a partial host wave in a group of mixed sizes gets the last thread range. `emit/lower.rs`, `emit/tail_tests.rs`
- #5970 (ExzoTikStyle), c50948c19: `SLOT_STRIDES` slot words are found through composite descriptors.
- #2095 (egemego), d09d7bbb7: corrections to bitwise abs/neg modifiers, `v_cvt_rpi_i32_f32`, `v_interp_*_f16` modifiers and `image_get_lod`. Ours: a redundant `| 0u32` was dropped in one test.
- #5272 (RedactedMule), f1187e4b1: SM 6.6 card tests are skipped cleanly without a capable device. Tests only
- #4871 (montesbelosent-cloud), 35746f066: seven hand-written ray-query replacements clamp a negative TMin (0273..., 0873..., 51ad..., a1b2..., afee..., b0f7..., e8c9...). None of the seven is credited to Darner. `shaders/replace`

GPU:

- #6127 (Jeff Mitchell), b6326a02c: with DLSS or FSR on, neither side of the render size passes 4096 pixels, the most the title's tiled lighting covers. `dlss.rs`, `CMAC_RENDER_LIT_CAP` (our switch)
- #6123 (Logan), 88394f664: the test `early_fence_wait_does_not_create_a_host` and a shared test helper; the fix itself was already here (vodka 88d765f). `host.rs`
- #3518 (Zeref), 013de34b6: the pointer and length of `GetCachedBlob` are checked before use. `pipeline/blobs.rs`
- #4133 (Zeref), da861bfdd: the null-fill block is sized to the fill, and the sampler heap keeps its linear fallbacks. `descriptor/host.rs`
- #6050 (vanya890), 7605b3868: a 1 MiB scratch chunk tier. `host.rs`
- #2214 (gaoxin), ee0010673: clustered copy planning checks and inserts an interval in one pass. `host.rs`
- #6116 (vanya890), 99f056396: a D3D12 host that cannot start says why. Our earlier note on #5437 stays beside it. `host.rs`, troubleshooting page
- #6111 (vanya890), 205df7dde: Streamline frame generation counts and logs why a frame is not given to it. `dlssfg.rs`
- #6107 (vanya890), 79ada1ffd: `GetFrameStatistics` answers "not available" instead of zeros. `frame.rs`
- #5850 (RedactedMule), b44b6c9ed: switches read by hand are trimmed. `bcpack.rs`, `cardmem.rs`, `descriptor/host.rs`, `finals.rs`, `heapfeed.rs`, `host.rs`, `memory.rs`, `mips.rs`, `passrec.rs`, `regions.rs`, `writers.rs`, `dstorage/store.rs` and others

System layer, loader, core and app:

- #4913 (s3lverd), 9670f4c6e: scheduled work runs only while its own call is still current. `xasync.rs`
- #4991 (startRED), 205179455: the console instruction handler asks `QueryWorkingSetEx` before `VirtualQuery`. `console_insn.rs`
- #6188 (ExzoTikStyle, with vanya890; after #1832 by smacket-dev), 83dd1af61: an unhandled crash writes a memory dump next to the crash log. `crash_dump.rs`, `crash.rs`, `CMAC_CRASH_DUMP`
- #6110 (vanya890), 08ecc8198: the crash report goes on when stderr cannot be written. `crash.rs`
- #2755 (Thiago Diogo), e59310e27: a console line that cannot be written no longer ends the game. `cmac_core::out`
- #3056 (vanya890), d05f66c16: DirectStorage's wait samples are a bounded reservoir.
- #2436 (couldbelightz-glitch), f2905a2a7: the haptics ring copies samples in contiguous runs.
- #2903 (HolyRoses), 96932eb17: the audio unit batches unchanged unity-pitch interpolation.
- #3827 (vanya890), 845a27ae0: repeated spatial-audio start lines are joined into one.
- #6130 (Jeff Mitchell), 6bf24d1fb: test only, runinfo lock.
- #4153 (GhostCode), 6cb922133: test only, range allocator contention; its casts were changed for our compiler.

### Already here

- #3326: late submissions split; vodka's `CMAC_SEND_AS_PREPARED`.
- #3635: detiling on four threads; vodka's detile threads.
- #3732: `texevents` late read reservation; ported earlier from its open pull request (`CMAC_LATE_READ_UNDO`).
- #6005: refused replacement pipelines are retried from the translation; vodka 490597c (`CMAC_REPLACE_FALLBACK`).
- #3958, #3586.

### Not taken

- #6202 (supersedes #3941): shader-cache metadata and background writes; it conflicts with the cache rules here from vodka (16cf2f1, c8f4ca2, after Darner's `shader_cache`) and MiniXS's DXIL shedding.
- #6204, #5655, #6151: they change behaviour under Wine or Proton only.
- #1879, #6214: safe mode and crash-loop recovery, built around the mods folder and MFG-Unlocker, which was never ported.
- #1446: a panel change that conflicts with our panels.
- #6182, #6145: tests only, on code that differs here.
- #3825, #3832: picture detail, not a fix of a visible bug.
- #6121, #5459: AMD only. #6120: not applicable here.
- #5857: the release line merged into main; AMD, Linux and Wine. Its Windows fixes are already here.
- #6007, #5996, #6148, #5647, #2243: CI, docs, tools, Linux and Wine.
- #5656, #2767, #4160, #6109, #3524, #3534, #6034, #6054, #6033, #2985, #1552, #3200, #6184, #2930, #4738: features.
- #2688: Italian locale. #2113: measurement only.

## vodka v0.6.0 to v0.6.3 (2026-12-12)

vodka (skuza-oss/vodka), after 88d765f (v0.6.0) up to tag `v0.6.3` (b419376), engine side only, GPL-3.0-or-later. Bare numbers here are vodka's own pull requests and issues unless LarpCity is named.

### Taken

- vodka a3afc7a (v0.6.1, by skuza-oss, its adaptation of iPixzl's texture streaming work, issue #680): threads share texture upload arenas, and the next one is made ahead. `texevents.rs`, `CMAC_UPLOAD_ARENA_SHARED`, `CMAC_UPLOAD_ARENA_AHEAD`
- vodka bc10254 (v0.6.2): recently decoded zlib storage blocks are kept in memory and reused. `dstorage/inflate_cache.rs` (vodka's file, comments ours), `dstorage.rs`, `CMAC_INFLATE_CACHE_MB`, `CMAC_INFLATE_STATS`
- vodka b419376 (v0.6.3, issues #756 and #781): the first menu takes input while pipelines are still being compiled at the start. `pipeline/make.rs`, `CMAC_STARTUP_INPUT` (our switch)
- Ours, on top of the startup input: a world load begun during the compile still keeps its second batch of pipelines.
- vodka a3afc7a (v0.6.1, issues #663 and #675): the froxel light-march replacement `6697dff15287e544.compute` (from vodka c0014e1, OceanDrive's shader) can be retired. Off here. Not Darner-credited code. `shader_replace.rs`, `CMAC_RETIRE_LOCAL_LIGHT_MARCH` (our switch)

### Already here

- vodka b419376 (issue #807): DLSS sizes aligned to 16-pixel tiles; `dlss.rs` always did this. vodka's DLAA at the exact output size was not taken, as it changes the picture.

### Not taken

- vodka b4006e4 (Joldibaev), #683, issue #674: mouse route for the van break-in; built on a list of actions that is not here. Our own mouse handling there is from vodka 8c65543.
- vodka f00a768 (Altroo), #690: shader discovery and skipped reads in the second pass; our `translate.rs` reads each file once.
- The rest of a3afc7a's iPixzl work: `CMAC_ASYNC_RESIDENT`, `CMAC_HEAP_GROW_ONE`, `CMAC_UPLOAD_HEAP_RETAIN`, `CMAC_MIPS_READ_POOL`, `CMAC_TEXTURE_ALLOC_INFO_CACHE`, `CMAC_TEXHEAP_FAST_SEARCH`.
- The rest of bc10254's streaming and binding work: LarpCity #4910 by s3lverd, #5400 by qwe4559999 and #5698 by MrHumanRebel; vodka #664, #682, #688 and others.
- vodka bc10254: the experimental Series S DLAA mode, and its input, vehicle, prompt and crash-report changes.
- vodka eb68b6c, b293c05, 2e252a4, 8ad015a, 1cc3973, f6e2b6c: launcher, updater, installer, packaging and CI.

### Credits

- vodka (skuza-oss/vodka, GPL-3.0-or-later): skuza-oss and skuzadev (releases v0.6.1 to v0.6.3), iPixzl (the texture streaming work vodka adapted in v0.6.1), rinsrevenge (pull request #905, next section).
- OceanDrive (SpaYco and contributors) for the froxel shader that the new switch can retire.

## vodka open pull requests, first pass (2026-12-12)

vodka (skuza-oss/vodka), open pull requests updated on 2026-12-11 or 2026-12-12, GPL-3.0-or-later. The numbers are vodka's.

### Taken

- #905 (rinsrevenge), bc3e152, issue #481: threads that make pipelines get an 8 MiB stack. Adapted to our existing switch. `pipeline/make.rs`, `pipeline.rs`, `list/thin.rs`, `translate.rs`, `CMAC_WORKER_STACK_MB`

### Already here

- #677 (arenas), #683 (van) and #690 (discovery): part of v0.6.1 to v0.6.3 and covered in the section above.
- The v0.6.2 credits list (#603 to #688 by Altroo, #664 by Anon0ne and the rest): covered in the section above.

### Not taken

- #857 (kstaff123): a panic while making a pipeline; taken in a later pass, below.
- #856 (kstaff123), issue #827: zlib blocks with a short checksum trailer; taken in a later pass, below.
- #804: heap submissions woken by the last writer; taken in a later pass, below.
- #909 (Altroo): pooled command list scratch buffers. #889, #844: deferred list chunk slots and command streams. #870: inline descriptor watch sets.
- #793: video memory headroom before streaming requests fail. #783: first pipeline use on shared shaders. #765: driver cache scan.
- #726, #725, #721: descriptor buckets, blend descriptions, retired staged descriptors. #692: heaps let go only at a reset.
- #695, #693: ray tracing scratch and probes. #670, #669: sparse heap index and recording priority.
- #919: a host memory floor for new card copies. #904, issue #502: indirect dispatches split in eight.
- #743 to #747, #649, #356: Linux and Wine only. #790: mod loading. #587: downloads at run time.
- #902, #893, #465, #404, #303, #312, #330, #331, #533: picture changes.

## MiniXS v2.1.3-rc.1 to v2.2.0-rc.2, and its open pull requests (2026-12-12)

MiniXS (Androtim/MiniXS, by Androtim and its contributors), after c057e8c (`v2.1.3-rc.1`): d690c55b (`v2.2.0-rc.1`, #633) and b42c54b2 (`v2.2.0-rc.2`, #637), GPL-3.0-or-later. When they were taken, the changes carried a comment naming MiniXS and the commit. Bare numbers are MiniXS's unless LarpCity is named.

- d690c55b is a squash of MiniXS's #562, #586, #600, #613, #619, #622, #623, #626, #627, #628, #629, of ports of LarpCity pull requests from the gamingwithhomie/larp collection, and of vodka v0.6.3.

### Taken

- #626 (PEVsufferer), d690c55b: the warm pipeline manifest is kept when controller, upscaler-version or texture-placement switches change. With MiniXS's test. `CMAC_FSR_VERSION` is also listed by LarpCity c092ebec8. `pipeline/manifest.rs`
- #562 (baron-of-binary), d690c55b (ef887978): a switch that keeps every shared-memory meeting of a split wave64 program. With MiniXS's two tests. `emit/lower.rs`, `lib.rs`, `CMAC_LDS_MEET_ALL`
- Note on #562: MiniXS's comment says "as the Darner translator does". It names another translator, not Darner's lighting; nothing credited to Darner is touched.

### Already here

- #627: the pipeline wait budget's newest frame (LarpCity a17f13845).
- #628, #629: a panicking storage request fails without losing its worker, and a queued read keeps its file open; LarpCity's versions are here.
- #600 (LarpCity #3260 and #3261): the mirror makeup fix. #622 (LarpCity #4990): the `tdr` command.
- LarpCity #5329, #3641, #5604, #4550, #4774, #2259, #4195, #4916, #5918, #5980, #1837: merged in LarpCity before 53ce8118.
- LarpCity #5890: the controls and prompts entries of the manifest list.

### Not taken

- Carried by MiniXS, but handled in the LarpCity section above: LarpCity #6007, #4871, #3518, #3586, #2903, #2095.
- 44b6a8dd (MiniXS #623/#631): the replacement of `0aa7934094794dbf` for RADV, a Linux AMD fix.
- vodka b4193766, carried in d690c55b: startup menu input and exact DLAA size; see the vodka section above.
- #637, b42c54b2: automatic stream budget for 8 GB cards; it lowers a budget by card size. Its two small guards belong to a window mode that is not here.
- #619: HDR interface plane and `CMAC_HDR_OVERLAY_NITS`, a picture change. #613: borderless windowed mode. #586: `CMAC_CAPTURE_NATIVE`, a capture tool.
- #562's other commit: `CMAC_SHADER_REPLACE` docs that describe an embedded replacement set. Also MiniXS's `NOTICE` and a build fix-up commit: its own credits and layout.
- #639 (Rodrigo), de42f0fe: `CMAC_INDIRECT_GUARD=1`; it turns on a general clamp that is not here.
- #635 (Gabriel Amarilha), fd6fa7bb: a per-list memo in `draw.rs`; a stale answer could show wrong textures.
- #636: CI.

## LarpCity open pull requests, first pass (2026-12-12)

LarpCity (larpcity/larp, git.larpcity.xyz), open pull requests updated between 2026-12-10 and 2026-12-12, compared with `main` aad142541, GPL-3.0-or-later.

### Taken

- #5124 (liam-mcelhaney122), `pr/host-oom-retry`: making or resetting a command allocator or list is tried again when memory runs out. Adapted to the per-thread pools of #5573. `host.rs`, `allocators.rs`, `shadow.rs`, `CMAC_OOM_RETRY`
- #4969 (owsware), `perf/mip-upload-wc`: a loaded texture level is read from its upload memory with AVX2 streaming loads. `mips.rs`, `CMAC_UPLOAD_READ_STREAM`
- #2839 (TreXito), `heap-pass-own-slots`: the heap pass no longer names the slots it rewrote itself for the next pass. `descriptor/host.rs`, `draw.rs`, `CMAC_HEAP_PASS_OWN_SLOTS`
- #2252 (Kisanae), `perf/draw-watch-buckets`: watched ranges are indexed in 1 MiB buckets. `draw.rs`, `CMAC_WATCH_BUCKETS`
- #5349 (vsf16; a draft upstream), `mcp/sdl-hotplug-scan-v2`: controllers are listed every 8 ms, not at every tick. `gameinput/sdl.rs`, `CMAC_SDL_PLUG_SCAN`
- #5404, half (snakeed, opened on GitHub and copied to the forge), `github-pr/5404`: copy staging buffers are placed in pooled heaps. `list.rs`, `CMAC_COPY_STAGING_PLACED`
- #3751 (Psy4Jok3r), `record-thread-priority`: an option raises the priority of the threads that record lists. Read in another file than in the source. `list.rs`, `host.rs`, `CMAC_OPT_RECORD_PRIORITY`

### Already here

- #4448 (companion of #4969): the read after the lock is let go.
- #2265: the crash reporter's module path clamp. #3522: the loader's per-process staging name.
- #2165: rectangle inputs by slot. #3100: the recycled draw states' cap. #3118: the frame-flip scratch. #3183, #3221, #3242: reserves and workers scaled by memory.
- #4910 (issue #3919): long change logs, `CMAC_CHANGE_LOG_LONG`. #4136: unchanged slots left in place.
- #2689, #3895: small streaming categories keep their budget, `CMAC_STREAM_SMALL_KEEP`, from larp-amd. #4772: the culling chain's pipelines, two thirds here.
- In LarpCity's `main` in some version while the pull request was still open: #1552, #1961, #2088, #2113, #2214, #2390, #2436, #2697, #2993, #3004, #3010, #3056, #3091, #3165, #3522, #3635, #3756, #3825, #3946, #4316, #4448, #4620, #4738, #4774, #4914, #4925, #4974, #4991, #5011, #5017, #5126.

### Not taken

- #4682 (h1ntdev): no pipeline retries after the device is lost; the run is over by then.
- #1586: recovery of pipeline workers from a translator panic; conflicts with our translator.
- #2514: pipeline lists kept on restart; the list is already saved regularly here.
- #3570: `Held::Run` batches joined; conflicts with vodka's submission code. #2694: mip-drop textures made off the submit thread; large.
- #5404's other half, `CMAC_FILES_BUFFERED`: it could change DirectStorage's own reads here.
- #5529, #2999, #754, #4595, #1953, #4574, #4174, #3630, #5100, #3830, #3634: heap, mip and video memory sizes, several by card size.
- #3236, #1902, #2478, #2606, #4212, #4230, #4234, #4237, #4241, #4176, #3726, #3043, #2416, #3072, #1733, #1209, #2009, #3987, #2131, #3170, #2699, #1641, #1611, #2253: allocations and locks on the recording and submit paths, where vodka's versions are used.
- #3740, #2673, #4154, #4597, #5350, #3295, #1844, #5055, #1308: when drawing waits for a pipeline, and worker counts; #5055 is for Intel Arc and #1308 is launcher scripts.
- #5362, #2905, #4038, #5103, #5346, #2056, #2115, #4657, #3868, #3530, #5003: pipeline lists, keys and warm starts; #5003 and #3530 are in LarpCity's `main` in their #5011 form.
- #3713, #2733, #4173, #2256: cores and thread priorities by processor shape.
- #1512, #3459, #3670, #5343, #3600, #5136, #3265, #3426, #3437, #3720, #1965, #772, #759: shader translator changes.
- #2546: DLSS preset E on Turing and Ampere, a picture change. #5165: faster F10 menu; our menus are our own. #4239: libdeflate everywhere, a new dependency.
- #5403: XXH3-128 cache keys. #3629: zlib results kept. #2420: depth UAV backing on first use. #2271: ray tracing hooks read in place. #3515: the mip tail's detile rewritten.
- #2112, #3569, #771: targeted barriers, which change GPU ordering. #4396: Intel processors only. #5006, #5007: drafts on texture heap placement and the reaper's priority.
- #1952: the drive table without a lock. #3349, #5242: AMD cards only. #2578, #2774: competing drafts for upload heaps made ahead, partly here.
- #3469: a draft on #3221; `CMAC_DSTORAGE_PRIORITY` is here from vodka. #5119: mostly in LarpCity's `main` already.
- #2995, #3087, #3109, #3829, #5293, #3504, #3631, #4028, #3430: tools, tests and measuring.

## Processor-side items, compared with LarpCity and vodka (2026-12-12)

Parts from LarpCity (larpcity/larp) and vodka (skuza-oss/vodka) that were already in the engine when a list of processor-side ideas was checked.

### Already here

- The GPU fence wait sleeps: LarpCity's native fence wait, with its timeout from vodka.
- LarpCity #5559: `insertq` is patched where it first faults.

## Kelvaroq main at 3c3cf77 (2026-12-12)

Kelvaroq (iamdarshg/kelvaroq, by iamdarshg), `main` at 3c3cf77, GPL-3.0. It is an engine of its own: numbered patches (`native/patches/0065` to `0099`) on a VIctory fork, with long measurement notes. Everything taken was read and adapted by hand.

### Taken

- 3c3cf77 (patch 0099) and df6c087, adapted: a new card copy asks only the card's room, not also the host memory floor; the floor's refusals are logged. `host.rs`, `shadow.rs`, `CMAC_CARD_ROOM_SPLIT`
- 8a9b17f, 3ae1677 (patch 0083), adapted: a large mapping that Windows will not commit whole is committed in pieces from 64 MiB down to 1 MiB. `xmem.rs`, `CMAC_COMMIT_PIECES`
- 88fe656 (patch 0085), adapted: the idle age of placed textures is also met in wall time. Kelvaroq uses 17 ms a frame, we use 25 ms. `resource.rs`, `CMAC_PLACED_AGE_IN_TIME`

### Already here

- The host memory floor (patches 0091/0099), which came through LarpCity e15cd818 (#1162) with our own adaptive default: `CMAC_HOST_RAM_FLOOR_MB`.
- What the commit-only gate (115c55c) was for: `CMAC_COMMIT_VALVE`.
- The pipeline list saved while running (e50996d, patch 0076); the warm-up stop (dfbf160, 0066) has no counterpart here.
- Community-fork fixes that Kelvaroq merged (8e61cf3, 69baeab): constant-buffer views capped at 64 KiB (0068), no blending into integer targets (0069/0080), BC7 rotation only in modes 4 and 5 (0070), compute pipelines waited for (0072), split-submission tables closed (0073).
- Trimming of the driver's shader-cache mapping, a memory map walk, and reporting of the host screen size.

### Not taken

- 7f87562: a finer window grid; our own measurement found that it copies more.
- 31448cd (0094/0097): the host screen size reported to the title; Kelvaroq measured no gain.
- A smaller texture budget, the pool commit cap (f157c93), the smaller console profile and lazy textures: measured by Kelvaroq as worse or as no gain.
- 0092/0093, 0084, 0079, 0081, 0086 to 0090 and the scripted-input switch: diagnostics.
- 0041: amplification-stage mesh launch, too large. 0074 (55a3c86): byte patches of the title's own code. 0067, 0065, 0098: mount containment and extra system libraries.
- Its launcher gates and watchdog notes.

### Read, not copied

- Measurement notes on loading stalls and memory gates: 1a13ce7, b922966, 67aa7ed, 34a2c42, 65ae93b, 115c55c, 0d897bd, 479708f, d7d054f, 70a7f37.
- Measurement notes on commit and address space: 4ac40ce, 30ba73c, f157c93, 05c08d6, 8153c19, 78e58ce.

## LarpCity open pull requests, second pass (2026-12-12)

LarpCity (larpcity/larp, git.larpcity.xyz), the open pull requests the first pass did not consider, compared with `main` 234903960, GPL-3.0.

### Taken

- #3700 (popgirl993), 1b7272e6: the texture heaps' allocator refuses a texture that does not fit without walking every free piece. It is VulkanMemoryAllocator's own fix to the same function (59734bb, its issue #343, MIT). `d3d12ma/D3D12MemAlloc.cpp` (vendored D3D12 Memory Allocator, change marked), `d3d12ma/shim.cpp`, `d3d12ma/test_shim.cpp`, `texheap.rs`, `CMAC_TLSF_FAST_FAIL` (our switch)
- #4950 (saurabhbhoir456; its #4513 item 10), 5e618172: a failed make of the texture heaps' allocator is tried again after one second. Adapted to vodka's pools and MiniXS's tight alignment. `texheap.rs`, `CMAC_TEXHEAP_RETRY`
- Ours, on #4950: the failure is dated when the make returns, as the last review on LarpCity's forge asked.
- #3288, part (AndyRCC), cfd3e7c4: higher residency priority for the heaps of render targets and of GPU-owned memory. `d3d12ma/shim.cpp`, `texheap.rs`, `ownedslab.rs`, `residency.rs`, `CMAC_RESIDENCY_PLACED_HEAPS`

### Already here

- #3732 (upload bytes restored), #3746 (pager back-off), #3896 (texture and journal leaks), #3859 (heap feed shards), #3863 (list calls translated by our threads), #4764 (AVX2/BMI2 BCPack decoder), #5461 (large mip detiling on the card).
- #2755 (console lines), #3549 (message without a D3D12 device), #3557 (oversized save blobs), #3684 (BinkWait pacing), #1832 (crash memory dump). About half of #5541 (`SUBMIT_AHEAD`) and of #3618.
- #3288's alias-pool part: `CMAC_RESIDENCY_ALIAS_POOL`.
- In LarpCity's `main` already: #1998, #2613, #3323, #3335, #3958, #4133, #4153, #2669.

### Not taken

- #4256: empty texture heaps stay mapped under a byte ceiling; large, and its evidence is from Proton only.
- #4942: retry of a failed descriptor heap make; blocked in review. #392: clamp of loose write-combined windows; its review found a race. #4097: acts only with an explicit `--stream-budget`.
- #3633, #3231, #3781, #2136, #2073: each sets or lowers a budget by card size.
- #4684: `MakeResident` on every card heap; its review found no matching `Evict`. #3638: `XTaskQueueTerminate(wait)`; its review found more deadlock paths. #2434: size overflow in the pager, for sizes the title does not ask for.
- #5405, #403: the last complete texture stays visible when an upload fails; large, with many conflicts. #2784: no fixed ceiling on kept mips; changes requested on the forge.
- #2203, #2634, #2640, #905, #5496, #4310, #4834, #5238, #3662, #4495, #4911, #5490, #3571, #3900, #4057, #1534, #4177, #2016, #1413, #4175: memory and heap management, large changes over files that differ here.
- #888, #1229, #1260, #1309, #1432, #1444, #1459, #1555, #1596, #1931, #1959, #1969, #2456, #2505, #2581, #2883, #2886, #3156, #3326, #3462, #3568: recording, submission and heap feed, where vodka's versions are used.
- The same group, continued: #3667, #3728, #3753, #3906, #3945, #3988, #5367, #5402, #5408, #5409, #5458, #5499, #5522, #5525, #5542, #5521, #2652, #5071, #4307, #4573, #4111.
- #666, #1881: BCPack decoders; the decoder of #4764 is here.
- #4297, #2014, #3792, #4020, #1558, #1971, #3369, #3611, #3140, #3157, #4555, #3969, #4130, #4132, #5174, #1446, #3142, #2018, #2910: frame generation and DLSS back ends.
- #710, #772, #1509, #1634, #1635, #1636, #1860, #1957, #1964, #1967, #2098, #2572, #2580, #2805, #2890, #3096, #3121, #3386, #3394, #3458, #3505, #3511, #3625, #3656: shader translator and replacement shaders.
- The same group, continued: #3765, #3785, #3813, #3854, #3887, #3908, #3913, #3941, #3991, #4114, #4123, #4294, #4534, #4536, #4566, #4793, #4796, #5255, #5294, #5305, #5368, #5441, #5510.
- #4703, #5549: Linux or Wine only. #1983, #3990, #4648, #4487, #3727: Intel or AMD only. #5407: the build profile.
- #1386, #1439, #2289, #3078, #3367, #4621, #3588: loader rewrites. #2458, #2791, #2818, #2819, #3123, #3828, #3858, #4649, #5130, #2997: audio.
- #994, #1871, #1879, #1999, #2134, #2220, #2563, #2604, #2658, #3274, #3362, #3524, #3731, #3890, #3891, #3892, #3932, #4160, #4567, #4571, #4686, #5021, #4980, #5480: menus, input and settings.
- #629, #664, #1724, #1789, #1812, #1946, #2079, #2669, #2671, #2930, #3061, #3224, #3377, #4093, #4485, #4822, #5085, #5508, #5528: tools, tests and diagnostics.

### Credits

- LarpCity (larpcity/larp, GPL-3.0): #3700 by popgirl993 (with VulkanMemoryAllocator's fix 59734bb, MIT), #4950 by saurabhbhoir456, #3288 by AndyRCC.

## vodka open pull requests, second pass (2026-12-12)

vodka (skuza-oss/vodka), open pull requests after v0.6.3 (b419376), GPL-3.0-or-later. Bare numbers are vodka's unless LarpCity is named.

### Taken

- #856 (kstaff123), 2b7b4d6, issue #827: zlib blocks cut inside their checksum trailer are accepted when their data is whole. It also mends the decoded block cache taken from vodka bc10254. `dstorage.rs`, `dstorage/inflate_cache.rs`, `CMAC_ZLIB_CUT_TRAILER` (our switch)
- #385 (0b59cf6 by rinsrevenge and ecda75f by Anon0ne), issue #267: a lost or closed window ends the title through its suspend. Its system-layer subprocess test was not taken. `host.rs`, `modules/d3d12x.rs`, `lifecycle.rs`, `CMAC_WINDOW_GONE_SUSPEND` (our switch)
- #857 (kstaff123), 22c4902: a panic while a pipeline is made counts as a pipeline not made, and the compile goes on. `pipeline/make.rs`, `CMAC_PIPELINE_CATCH_PANIC` (our switch)
- #402 (rinsrevenge), f918bed, issue #244: the second compile worker also waits when free memory is critically low. Its fit of the worker count at the start was not taken. `pipeline/make.rs`, `CMAC_COMPILE_RAM_CRITICAL` (our switch)
- #804 (Altroo), c616294: a waiting fed-heap submission is woken by its last writer. It builds on the wait taken from vodka f66e98a. `heapfeed.rs`, `CMAC_FEED_WAIT_WAKE` (our switch)

### Already here

- #930 (issue #279): audio mix unlocked without an output; from LarpCity #211. #919: host memory floor; LarpCity #1162.
- #405: high-performance adapter on PCs with two cards. #585: Blackwell `-Od` variant of `191ecaed66eea3b1`. #793: its texture heap block change.
- #905, #683, #690, #677: handled in the vodka sections above. #601 (KleynArt): indirect dispatch split from 2 to 4.

### Not taken

- #904 (rinsrevenge), issue #502: indirect dispatches split in eight; needed only at very large ultrawide sizes.
- #547 (x0sman), #793's DetailGuard, #826: they lower detail or budgets by card size. #516: `CMAC_KEPT_FLOOR_MB`, which would keep 8 GB cards over their target.
- #352 (CarpetHead, port of LarpCity #3662): upload memory made ahead; vodka's own answer (a3afc7a) was taken instead.
- #512, #513, #514 (MunchkinSlayer): byte patches of the title's job system.
- #909, #870, #889, #844 (Altroo): allocation work in hot paths, not merged in vodka.
- #530, #528 (aqu1nex): stability rollups that name no source but one LarpCity issue (#5210). LarpCity's #5124, #5404 and #4969, taken above, may cover some of it.
- #470: a new BCPack dependency. #412: diagnostics. #729: needs the tiled alias pool, which is not here.
- #636, #923, #617, #913: input, gyro and controller features. #628: launcher only.

## MiniXS branches, checked again (2026-12-12)

MiniXS (Androtim/MiniXS), `v2.2.0-rc.2` to `origin/main` (8a58d63b), `origin/v2.1` at b42c54b2, and four branches, GPL-3.0-or-later. Nothing was taken.

### Already here

- #531 and #507: see the MiniXS section of 2026-12-11.
- `feat/auto-cold-cache-warmup` (ba6a9d38): the launcher's preload passes do this here.
- `exp/minixs-x-vodka` (83be6c92), vodka v0.4.15's shaders and DXIL passes on MiniXS v2.1: vodka's later work is here.

### Not taken

- `feat/pool-sparse-compaction` (e3065e2a) and `fix/gpu-card-bump-pool-recycling` (d31fa431): written against VIctory's pools, which are not in this engine.
- From `exp/minixs-x-vodka`: the rectangle path without a geometry shader, scoped indirect barriers and `meshcounts`. Our rectangle strip is from vodka 513dffb (`CMAC_RECT_STRIP`).

### Read, not copied

- The README and CHANGELOG of vodka and the README, FAQ and troubleshooting pages of MiniXS, for what they say about cards with little memory.

## LarpCity main, aad142541 to 234903960 (2026-12-12)

LarpCity (larpcity/larp), branch main, aad142541..234903960, 95 commits, GPL-3.0-or-later.
Each taken commit was merged three-way into the CMAC Engine. When it was taken, each code change carried a comment with the pull request, its author, the source commit and the date.

### Taken

Shader translator and shader replacements:

- #6235 (ExzoTikStyle), 2fac2bf25: runs of float atomic min/max on one address become one compare-exchange loop. `emit/lower.rs` `float_atomic_run`, `emit/bitcode.rs`, `emit/buffer_tests.rs`.
- #6234 (ExzoTikStyle), e180dc90c: three shadow ray-query replacements share one inline ray-query walk.
  Files: `shaders/replace/1250dc0656b3c091`, `fb515ca95d694c18`, `ffd9788ba9fec033`, `apps/cmac/tests/shadow_queries/*.txt`, `apps/cmac/tests/shader_sources.rs`.
  Its third test is left out: it reads files that LarpCity's build script makes and ours does not. This is not one of Darner's files.
- #6012 (vanya890), 7dad045c8: the `v_mbcnt_lo` hardware check runs one lane, so it holds on every card. Test only, `emit/buffer_tests.rs`.
- #1586 (mihalij, with ExzoTikStyle and vanya890), cf0996a2b: a translator panic no longer ends a pipeline worker or leaves a waiter asleep.
  Files: `pipeline.rs` `catch_translation`, `pipeline/make.rs` `catch_make`, `cmac-shader/src/scope.rs`, `emit/lower.rs`, `ir.rs`, `structure.rs`. One line of its test is left out, as it needs the forced 32-lane mode of #5982.

Card memory, streaming and submission (`crates/cmac-gpu`):

- #6271 (aptenstudio, with yahiake, mihalij and others; issues #5320 and #6070), 3f516a155, first part: the heap of a replaced alias pool layout leaves the card with its last resource.
  Files: `poolheap.rs`, `descriptor.rs`, `descriptor/host.rs`, `host.rs`, `resource.rs`, `shadow.rs`. Switch `CMAC_POOL_LET_GO`. Adapted to this tree's kept slots and texture copies, and to vodka's lock-free draw look.
- #6271, 3f516a155, second part: pooled textures the title discards for its shaders are given zeros first, which ends green and red fringes on water. `barriers.rs`. Switch `CMAC_DISCARD_ZEROS`.
- #6200 (ExzoTikStyle, after MrHumanRebel's #5695), 7b84ad193: the fed graphics heap's copies are sent early from 512 KiB queued. `heapfeed.rs`, `host.rs`, `shadow.rs`. Switch `CMAC_HEAP_FEED_EARLY`.
  Adapted to this tree's sharded heap feed (LarpCity #3859 with vodka 45c0aaf).
- #6195 (ExzoTikStyle, supersedes #2886), fbb66d80a: the release reaper's admission is bounded, and releases go as one entry a batch. `host.rs` `ReleaseEntry`, `ReaperBatch`, `bury`. Inside `CMAC_OPT_RELEASE_HELD`.
- #6291 (ExzoTikStyle), 389ef4206: the idle-window sweep retires windows in batches of up to 16 MiB and asks for memory outside the table's lock. `shadow.rs`, `host.rs` `retire_release_many`.
  This tree's own waits are kept in the sweep's test, among them the one of open pull request #5124 (`CMAC_OOM_RETRY`).
- #6276 (Yahia Kemari), 134918fa5: GPU memory is let go after the locks that guard it, not under them. `ownedslab.rs` `Placing`, `mips.rs`.
- #6124 (Logan), 559c45bc4: a buffer shared by several bottom levels is counted once in the live ray-tracing parts. `rt.rs` `live_parts`. Vodka's read-lock fast path is kept.
- #3438 (BeegSchmooze, issue #3237), 0d8cd4eca: a kept view the title asks for again gets a second chance before it is dropped at the cap. `descriptor.rs` `entry_kept`, `asked_again`.
- #2416 (Artemiy, with vanya890), 62cdad99f: a bind keeps its pipeline and root signature under one lock, the set of objects sent is kept per thread, and the list7 cast is made once. `host.rs`, `draw.rs`, `list.rs`.
- #6286 (ExzoTikStyle, with vanya890, TankTopGorilla and mihalij; carries #6031 forward), c9d026b06: at a present only the presenting queue passes its unmet waits.
  Files: `queue.rs`, `fence.rs`, `host.rs`, `dlssfg.rs`, `list.rs`, `list/wait_tests.rs`. Switch `CMAC_PRESENT_RELEASE_SCOPED`.
- #3285 (Rudra), 512cfb7a6 and d063ce6aa: committed render targets placed in heaps of their own, an opt-in test. `placedrt.rs`, `resource.rs`, `poolheap.rs`, `host.rs`. Switch `CMAC_COMMITTED_RT_PLACED_TEST`.
- #6192 (mihalij), 47cffcc37: `CMAC_ALIAS_SHARE` keeps the warm pipeline manifest. `pipeline/manifest.rs`.

Loader and system calls:

- #4383 (s3lverd), b20145818: the loader's `layout()` reads are bounded by the image's size. `cmac-loader/src/relocate.rs`.
- #6248 (mihalij), 342140d27: the zero-format 1D tiling probe the title makes is answered. `cmac-hle/src/modules/xg.rs`.
- #6267 (Yahia Kemari), 3771517c8: a storage file's length is asked once and kept. `cmac-hle/src/modules/dstorage.rs` `File::len`. Vodka's per-open generation is kept.

Switches, as they were set when brought in:

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_POOL_LET_GO` | on (as LarpCity) | A replaced alias pool layout's heaps leave the card once no slot shows them (#6271). |
| `CMAC_DISCARD_ZEROS` | off (LarpCity: on) | Zeros for pooled textures the title discards for its shaders (#6271). It changes what the picture shows. |
| `CMAC_PRESENT_RELEASE_SCOPED` | on (as LarpCity) | A present forces only its own queue past unmet waits (#6286). |
| `CMAC_HEAP_FEED_EARLY` | off (LarpCity: on) | Fed heap copies sent early from 512 KiB queued (#6200). |
| `CMAC_COMMITTED_RT_PLACED_TEST` | off (as LarpCity) | Committed render targets placed in heaps of their own (#3285). |

### Already here

- #6004, 79a3a4670: record priority, here as `CMAC_OPT_RECORD_PRIORITY`.
- #5963 (Yahia Kemari, rebuild of #3746), 4b2816246: the scoped wake signals and the refusal backoff are here in vodka's version. The rest of it is not taken: it does not fit vodka's reserve-first hand-out.

### Not taken

- #4114 (Xyzstk and others), ba0bd057b: compute EXECZ scalar joins and group barriers. It refuses some programs translated before, and conflicts with this tree's translator.
- #5982, 960492f8d: a 3,351-line translator change. #5978, 36b33a353: loop-invariant motion, not on by default there. Both conflict with this tree's translator.
- #5928, 63302cab9: the warm manifest keyed by an explicit source list. This tree has many extra sources.
- #6236, 73487896b: menu input during warm-up. Conflicts with this tree's preparation flow.
- #6164, eab552ed5: program eae3498e6553afa8 is vodka's native 32-lane replacement here; the bug was in the translation under Proton.
- #6288, 97935c848: earlier checks of texture dimension and mip limits. Validation only.
- #5858, e9975a116 and #5852, d2713d0ab: how a few switches' values are read. No change at default settings.
- #5590, 9e562c072: lowering of two dot-product instructions that no known program here needs.
- #2027, 7553af899: library-loading hardening. It touches how the upscaler's libraries load.
- #6282, f0a37eae0: integrated graphics only.
- #6203, db0d228ac: an experimental record-set guard for one build of the title.
- #2960, 18f73e6b9: a test of code that differs here.
- #3784, 9791c96c0: needs the `fast-bcpack` crate.
- #6198, a6fb249f1: `cmac-hle` settings files and diagnostics.
- #3890, 16c3f3c7e: an input feature.
- #4255 (sgd5): a shader survey scanner.
- #1844, ee38f8817 and #4955, 49c242ad2: diagnostics only.
- #6190, 1ecdb2e36: Wine only.
- #3624, 13c765778: FSR frame generation proxy. NVIDIA keeps DLSS frame generation.
- Continuous integration, documentation, tools, Linux and launcher: #6100, #6277, #4959, #6245, #6253, #6042, #5073, #6108, #5446, #6027, #5593, #1589.

## vodka 0.7.2, promoted constant views: `CMAC_PROMOTE_BINDINGS` (2026-12-17)

vodka (skuza-oss/vodka), v0.7.2, made in one squashed commit, 60e4ffd (2026-12-14); read at v0.7.7 (6a4f304). GPL-3.0-or-later.
The feature was read there and written again for this tree's translator and layer. When it was taken, every code change carried a dated comment that named vodka and the release.

Credits: vodka's promoted bindings follow @frizzynero's Whiskey v0.1.1 (nerofrizzy/Whiskey). The isolation of the two sun-tile programs that must stay unpromoted is vodka 0.7.3's, found by @PandaChanMan.

### Taken

- vodka 0.7.2 (60e4ffd): a table's constant view at a fixed place is read through a root constant buffer view of the stage's own. `cmac-shader` `emit/lower/promote.rs`, `emit/lower.rs`.
  The plan is vodka's: the places read most first, at most 14 in a compute stage, 8 in a pixel stage and 3 in a vertex or mesh stage, within the stage's share of the root signature's 64 DWORDs.
  Never promoted: the sun-tile compute programs 2f03a2df10503cef and 9991e29feaa26e3e (vodka 0.7.3 and 0.7.6), and three GI programs whose spare constants this tree's replacements own.
- vodka 0.7.2 (60e4ffd): the layer's side, with vodka's "lean" stages for a pipeline past 64 DWORDs. `cmac-gpu` `pipeline/host.rs`, `draw/promoted.rs`, `shader_cache.rs`.
- Ours: the 64 KiB test on each place, and the cache-key marks below.

The cache key: code added for a later switch stands between the whole-line comments `// cmac-key:added-begin` and `// cmac-key:added-end`.
With no later switch on, a source is hashed without those lines, so the keys do not move. With one on, the whole code and the later switches' values are hashed too.
Existing lines of a keyed source are never changed for a later switch, only lines added. `cmac-shader` `lib.rs` (`later_sources()`, `LATER_SWITCHES`), `tests/key_baseline.rs`.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_PROMOTE_BINDINGS` | off (vodka: on) | Promoted constant views. On, every translation is made again under a key of its own. |
| `CMAC_PROMOTE_CBVS` | all (as vodka) | With the first: the stages it promotes in (`all`, `cs`, `ps`, hashes, `0`). |
| `CMAC_ROOT_BUDGET_GUARD` | on (as vodka) | With the first: a stage past its share of the root signature is lowered again with fewer. |

### Not taken

- vodka's promoted shader resource views, table views and samplers (`LARP_PROMOTE_SRVS`, `_TABLE_SRVS`, `_TABLE_UAVS`, `_SAMPLERS`). Some of them came with the later sections.
- The `.cbvs`, `.srvs`, `.tsrvs` and `.tuavs` sidecars of vodka's replacement shaders (see the next section).
- vodka's per-list cache of scratch copies by address, with its 0.7.3, 0.7.4 and 0.7.6 fixes (see the section on kept answers).
- vodka 0.7.7's one-stage-at-a-time lean fallback (#2810): here every promoted stage of such a pipeline goes unpromoted together.

## vodka 0.7.2 to 0.7.7, table views in the layer and promoted replacements: `CMAC_PROMOTE_REPLACED` (2026-12-18)

vodka (skuza-oss/vodka), 0.7.2 to 0.7.7, read at 6a4f304. GPL-3.0-or-later. vodka's promoted bindings follow @frizzynero's Whiskey v0.1.1 (nerofrizzy/Whiskey).

### Taken

- vodka's "tier 3": a texture or buffer view of a table bound as a root descriptor table of one view. `pipeline/host.rs`, `draw/promoted.rs` `bind_promoted_tables`, `cmac_shader::emit::Promoted`.
  Where it differs: vodka makes a slot for each promoted view at the bind and builds no list for it. Here the entry stays in the stage's list, and the bind reads the list's word.
- vodka's promoted forms of its own replacement shaders. `shader_replace.rs`; the declaration is one `.promoted` file where vodka has four sidecars.
- Three sources as vodka 0.7.7 ships them, in `nvidia/cmac/shaders/promoted/`: the temporal GI pass 34fb51b8a0312e82, the probe pass 2dc364df5d3278b8 and the translucent probe pass 940c2635dc1312f4.
  One change: vodka's root shader resource views for raw buffers are views of tables here.
- f0c91b4d2578f5bf, taken later the same day: `shaders/promoted/f0c91b4d2578f5bf.compute.hlsl` and `.promoted`, vodka 0.7.7's source and its four sidecars.
  It is Antigravity's replacement of 5ffa8f6 with vodka 0.7.2's direct bindings. Its three root raw buffers are views of tables here.

`CMAC_PROMOTE_REPLACED` (off): a compute replacement with a promoted form runs it. It does not depend on `CMAC_PROMOTE_BINDINGS`. A form is refused, and the replacement runs as it is, unless every register it binds is declared with its kind.

### Not taken

- vodka's root shader resource views, bundles of several promoted views behind one table, and promoted samplers. Some of them came with the later sections.

## vodka 0.7.2 to 0.7.7, kept answers for constant views, and `CMAC_PROMOTE_CBV_ROWS` (2026-12-18)

vodka (skuza-oss/vodka), 0.7.2 to 0.7.7, read at 6a4f304. GPL-3.0-or-later. vodka's promoted bindings follow @frizzynero's Whiskey v0.1.1 (nerofrizzy/Whiskey).

### Taken

- vodka's cache of a list's promoted constant views by address (`cbv_gpu_cache`, `prepare_cbv_cache`, `cached_cbv` in `larp-gpu`'s `draw.rs`), with what its 0.7.3, 0.7.4 and 0.7.6 settled about it. `draw/promoted.rs` `Kept`. Part of `CMAC_PROMOTE_BINDINGS`.
  Not kept, as in vodka since its fixes: what is read or copied on the card in the list's order, and a piece's system copy read at the bind.
- Ours: `CMAC_PROMOTE_CBV_ROWS`, not in vodka, which copies a view's bytes to scratch memory when they do not lie on 256 bytes.

`CMAC_PROMOTE_CBV_ROWS` (off, with `CMAC_PROMOTE_BINDINGS`): every load from a promoted constant view adds the rows of 16 bytes the host gives for it (user data of the kind `USER_PROMOTED_ROWS`).
Bytes of the fed heap on 16 bytes are then bound where they lie, at the 256 bytes below them, where the view still ends within 64 KiB and within the buffer. Other bytes are bound as before with rows 0.

### Not taken

- vodka's opt-in reuse across writes on the card (`LARP_CBV_SCRATCH_REUSE`).
- vodka's cache of a whole stage's promoted arguments (`LARP_PROMOTED_STAGE_CACHE`).

## vodka 0.7.2, table views in the translator: `CMAC_PROMOTE_TABLE_SRVS` (2026-12-18)

vodka (skuza-oss/vodka), 0.7.2 as read at 0.7.7 (6a4f304). GPL-3.0-or-later. vodka's promoted bindings follow @frizzynero's Whiskey v0.1.1 (nerofrizzy/Whiskey).

### Taken

- vodka's third tier of promoted bindings, the table views (`LARP_PROMOTE_TABLE_SRVS`, `plan_promoted_table_srvs`, `table_srv_candidates`, `promoted_table_srv_info`, `table_srv_handle`).
  Textures and typed buffers at fixed places of tables are read by register. `emit/lower/promote.rs` `plan_promoted_tables`, `emit/shader.rs`, `pipeline/host.rs`, `draw/promoted.rs`.

`CMAC_PROMOTE_TABLE_SRVS` (off; vodka: on), with `CMAC_PROMOTE_BINDINGS`. Where it differs from vodka:

- No raw buffers: a raw view of a table here is often bytes named by their place in the fed heap's view, with no view of their own.
- The table's list stays, so a use that cannot be read by register reads the view through the list and does not rule the place out for others.

### Not taken

- Joined tables (`LARP_JOINED_TABLES`), table samplers (`LARP_PROMOTE_SAMPLERS`), and unordered-access views from the translator.

## vodka 0.7.7, half conversion, strict set and legacy product: `CMAC_F16_HOST` (2026-12-18)

vodka (skuza-oss/vodka), 99b03b8 and v0.7.7. GPL-3.0-or-later.

### Taken

- vodka 99b03b8, the half part of its `FAST_FP`: 16-bit results are narrowed by the host's `legacyF32ToF16`, and a half widened straight after is the f32 it was narrowed from. `emit/mod.rs`, `emit/lower.rs` `f16_bits`, `emit/bitcode/opt.rs`. Switch `CMAC_F16_HOST`.
- vodka v0.7.7, `strict_fp_insts` / `strict_fp_cone` (the split adapted there from Arkenoz's vodka PR #1141, 1dad346e): the cones of the strict outputs and of the NaN and infinity tests are walked before the local guards are set. `emit/bitcode.rs` `Module::strict_fp_split`.
- vodka v0.7.7, the one-compare form of `legacy_mul`. `emit/lower.rs`, with `FAST_MUL_LEGACY`.

`CMAC_F16_HOST` (off): not exact. The host rounds as it likes (toward zero on NVIDIA and WARP), a NaN's sign and payload are the host's, and a value not narrowed between two operations keeps more bits and stays finite past 65504. vodka has no switch for this part alone.
`FAST_FP` and `FAST_MUL_LEGACY` are off unless `CMAC_SHADER_OPT` names them (vodka: on for every card but Radeons outside its list).

### Not taken

- vodka's later `may_be_non_finite` (functions proven finite by bounds): ours counts each as possibly not finite, which keeps more operations strict.

## vodka 0.7.7, class-cone product and bundled table views: `CMAC_CLASS_CONE_MUL`, `CMAC_PROMOTE_ROOM`, `CMAC_PROMOTE_BUNDLE` (2026-12-18)

vodka (skuza-oss/vodka), v0.7.7. GPL-3.0-or-later. Only the source was read.
vodka's promoted bindings and their bundles came after @frizzynero's Whiskey v0.1.1; its strict set after Arkenoz's vodka PR #1141.

### Taken

- `relax_class_products` (vodka's `CLASS_CONE_MUL`): in a program that tests a float class, a legacy product no such test can see is the plain product. `emit/lower.rs`, `emit/bitcode.rs`, `emit/bitcode/opt.rs`. Switch `CMAC_CLASS_CONE_MUL`.
- Bundles (`BundlePlan`, `promoted_bundle_slot`, `finish_bundle`, `FlatBundleCache`, `bundle_run`, `copy_bundle`): the views past a stage's DWORDs share one root descriptor table. Switch `CMAC_PROMOTE_BUNDLE`.
  Files: `emit/lower/promote.rs`, `pipeline/host.rs` `PromotedBundle`, `draw/promoted.rs` `bind_promoted_bundle`, `descriptor/host.rs` `copy_views`.
- Ours: `CMAC_PROMOTE_ROOM`, a second lowering with the room counted from what the first one declared, and `CMAC_PROMOTE_BUNDLE_FRESH`, a check that keeps no run.

| Switch | Default | What it does |
| --- | --- | --- |
| `CMAC_CLASS_CONE_MUL` | on (acts only with `FAST_MUL_LEGACY` in `CMAC_SHADER_OPT`) | A legacy product no float-class test can see is the host's plain product. Not exact, as `FAST_MUL_LEGACY`. |
| `CMAC_PROMOTE_ROOM` | off | A stage whose planners left views out by their estimate is lowered again with its measured room. |
| `CMAC_PROMOTE_BUNDLE` | off | The views past a stage's DWORDs share one root descriptor table, filled by copies at the bind. A trial only, see below. |
| `CMAC_PROMOTE_BUNDLE_FRESH` | off | Check for the bundle: no run of copied views is kept. |

### Not taken

- vodka's `BundleRecordCache` (`LARP_BUNDLE_RECORD_CACHE`), sub-ranges and runs of whole tables (`LARP_BUNDLE_SUBRANGES`, `LARP_BUNDLE_RUNS`).

### The condition for offering `CMAC_PROMOTE_BUNDLE`

`CMAC_PROMOTE_BUNDLE` is not to be offered to players, nor set in a build that ships, as it is.

- The bind fills a bundle's run with `CopyDescriptorsSimple`, whose source slots are in the shader-visible view heap (`descriptor/host.rs` `HostHeap::copy_views`).
- D3D12 lets such descriptors be written, not read. The debug layer has a message for it (`D3D12_MESSAGE_ID_COPY_DESCRIPTORS_WRITE_ONLY_DESCRIPTOR`), and a driver is free to fail on such a copy.
- The form that may be offered is vodka's: a second view heap that is not shader-visible (its `shadow`), written beside every staged, single and null slot a list can name, with `copy_views` reading its sources from that heap.
- With the switch unset none of this code runs: no translation carries a bundled view, no run is cut and nothing is copied.

## The processor's side of the table views: `CMAC_STANDING_FAST_BYTES`, `CMAC_PROMOTE_KEEP_PAST_CHANGES` (2026-12-18)

Ours, on top of work taken from vodka.

- `CMAC_STANDING_FAST_BYTES` (off) widens the standing-list fast path (`CMAC_STANDING_FAST`, vodka 6ccc959): it is refused only where the stage reads an entry it takes as a slot and the list names by its bytes' place. `draw.rs`.
- `CMAC_PROMOTE_KEEP_PAST_CHANGES` (off): kept answers of promoted constant views are dropped only where their bytes meet a changed span. All are still dropped past 32 changes between two binds, or where the log no longer has them. `draw/promoted.rs`.
- Not taken: vodka's own answer to the same cost, its `PromotedStageCache` (`LARP_PROMOTED_STAGE_CACHE`).

## vodka 0.7.7, promoted root shader resource views: `CMAC_PROMOTE_ROOT_SRVS` (2026-12-18)

vodka (skuza-oss/vodka), v0.7.7. GPL-3.0-or-later. After @frizzynero's Whiskey v0.1.1.

### Taken

- vodka's promoted root shader resource views (`LARP_PROMOTE_SRVS`, `promoted_srv_reg`, `USER_PROMOTED_SRV_SHIFTS` with the packing of `LARP_PACKED_SHIFTS`, `promoted_srv_gpu`), narrower than vodka's on purpose.
  Files: `emit/lower/promote.rs`, `emit/lower.rs` `smem`, `emit/mod.rs`, `pipeline/host.rs`, `draw/promoted.rs` `bind_promoted_srvs`, `shader_cache.rs`.
- Ours: `CMAC_LAST_PIPELINE=<file>` (off), a diagnostic. Each recording thread notes in that file the pipeline it is about to set; a line that still reads `SETTING` after an abort names the pipeline.
  The line also says whether the pipeline was ever set before and the root signature and pipeline around it. `draw.rs` `last_set`.

`CMAC_PROMOTE_ROOT_SRVS` (off; vodka: on), with `CMAC_PROMOTE_BINDINGS`:

- Only reads at offsets fixed in the code: a root view has no end, and so the host knows the last byte read. vodka also takes reads at computed offsets and vector loads.
- A raw root view takes two DWORDs and a table view one, so raw views get only what table views leave.
- Where the host copy ends before the code's reads, the root view is a buffer of zeros. No read leaves a host buffer.

### Not taken

- vodka's promoted stage cache (`PromotedStageCache`, `LARP_PROMOTED_STAGE_CACHE`): read against this tree. Its safety rests on counters (`PromotedStageEpoch`) that this tree has only in part, and a wrong replay would be a stale address with no error.
- vodka's `PlaceSlab` and `BundleRecordCache`: read, not taken.

## Kept answers past writes: `CMAC_PROMOTE_KEEP_PAST_WRITES`, `CMAC_PROMOTE_TIMES` (2026-12-18)

Ours, on top of the list's kept answers for promoted constant views (after vodka's `cbv_gpu_cache`).

- `CMAC_PROMOTE_KEEP_PAST_WRITES` (off): a kept answer in the fed heap is not dropped by a bind that may write buffers, as its address is the same for the run. Answers copied to scratch memory are dropped as before. `draw/promoted.rs`.
- `CMAC_PROMOTE_TIMES` (off): times one bind in 256 and logs the averages.
- vodka revalidates scratch copies behind `LARP_CBV_SCRATCH_REUSE`, off by default there; not taken.

## vodka pull requests #3894 and #3920, stale user-data reads on NVIDIA: `CMAC_STALE_ROW_FIXES` (2026-12-18, widened 2026-12-22)

vodka (skuza-oss/vodka), two open pull requests, read at their heads. GPL-3.0-or-later. Nothing of theirs was built or run.

The fault: on NVIDIA drivers a read of a stage's user data at a row the code names can return a stale value in the stages of a graphics pipeline.
The translation adds a dword the host keeps at 0 (`USER_ZERO`) to the row, so the driver cannot know the row when it compiles. LarpCity #2811 found it.

### Taken

- #3894 (subbon, after shiroaki193's #3213), head 5493e68: promoted constant views read at a named row add the host's zero. `emit/lower/promote.rs` `promoted_zero`, `promoted_past`. Part of `CMAC_PROMOTE_BINDINGS`; with `CMAC_PROMOTE_CBV_ROWS` on nothing changes.
- #3920 (Franco Soto Alva), head 48c7a1b: the quad mask stage reads its mask at a row with the host's zero (`emit/mod.rs` `quad_mask_ps_zeroed`), and the replacement of pixel program c3f65a5eb6b8cbb3 no longer reads at a named row.
- vodka #109, f12cd37 (black objects that get worse over a session): vodka retires the hand-written graphics programs that read `ud[2]` and `ud[3]` at the named row, and so does this tree. `shader_replace.rs` `RETIRED`.
  Among them: 43e24028, 43fc2af1, 64ea0f34, 6539386a, 456f02b5, 2d0cace6 (pixel); f841ad74, 5bd95fde (mesh).
- After vodka c29e142: a constant view's scratch memory and card copy are zeroed to the next 256 bytes.
- After vodka's `promoted_srv_gpu_with`: a raw root view shorter than the code's reads is copied with zeros after it. `draw/promoted.rs` `short_srv`.
- vodka 0.7.7's translator (`larp-shader` `lower.rs` `cbv_row_unknown`): the title's own root constant buffer gets the zero as a promoted one does. This change is this tree's, not vodka's.

`CMAC_STALE_ROW_FIXES` (off from 2026-12-18, on since 2026-12-22 unless `0`, `off`, `false` or `no`):

- `RETIRED` names 17 graphics replacements that are off on any host. On an NVIDIA host every other graphics replacement is off too but two (`KEPT_ON_NVIDIA`): 7c649c422f6208e4, the final full-screen pass, and c3f65a5eb6b8cbb3.
- Those two run there in a second build that reads the row at 2 plus the host's zero (`user-zero/`, compiled with `CMAC_USER_ZERO`), refused where the translation's zero is not at user-data dword 10.
- The direct tile vertex program is left out on NVIDIA as well.

## vodka 0.7.7, a persistent table's records read into a snapshot: `CMAC_STAND_SNAPSHOT` (2026-12-18)

vodka (skuza-oss/vodka), v0.7.7, `crates/larp-gpu/src/draw.rs`. GPL-3.0-or-later. Read from source and ported by hand.

### Taken

- vodka's `fn stand` and `TableSnapshot::capture`: the table's records and its write count are read under the rewrite lock, and the lock is let go before the work. `draw.rs` `stand_snapshot`, `StandSnap`; `descriptor.rs`.

### Already here

- larpcity/larp #3863 (happyrain01, Jonas G. Morsch): the lock itself, here since 2026-12-10.

`CMAC_STAND_SNAPSHOT` (off): the words a list gets are those of the same records; only where the lock ends differs. vodka's capture is narrower for a standing list: it also leaves out entries whose work cannot be owed.

## A slow draw or dispatch said with its time by part: `CMAC_DISPATCH_TIMES` (2026-12-18)

Ours, no upstream code. Off. `1` logs every call over 5 ms, another number over that many milliseconds, with the time of each part. At most 4,000 lines a run. Host only. `draw.rs`.

## DropItLikeItsHot v1.5-playtest-rc3, mesh programs folded to 32 threads: `CMAC_MESH_FOLD` (2026-12-18)

DropItLikeItsHot, v1.5-playtest-rc3, GPL-3.0-or-later (`LARP_MESH_FOLD`, `crates/larp-shader/src/emit/bitcode/opt/mesh_fold.rs`).
It ported the fold from larp-more-better v0.4.1 (github.com/larp-more-better/larp-more-better, GPL-3.0-or-later): `W14-MESH-WORKGROUP-FOLD` and `LARP_E3_MESH_FOLD_DYN`, of the LarpCeption authors' "Epoch-3" line.
Read from DropItLikeItsHot's source at that tag and written by hand onto this tree's helpers. Nothing was built from either project.

### Taken

- The checks (`Module::fold_scan`), the loop (`Module::fold_loop`) and the trip count, as upstream has them. `mesh_fold.rs`.
- Ours: the counts. Upstream's counts come from vodka's `LARP_MESH_EXACT`. This tree's count plan is LarpCity #5460 (`lower.rs` `emit_mesh_alloc`), so the fold makes the counts once before the loop as thread 0 does (`Module::fold_at_thread0`).
  Programs that need this, which upstream's fold would refuse: 89a62261, df4b2c77, adc5c689, ff2afa5e, 903776ba, f4fa58d1, fe660f2d, 9b330a4c.

### Not taken

- Upstream's `v2` form and its move of shared reads before the loop (`mesh_fold/hoist.rs`).

`CMAC_MESH_FOLD` (off): on a host of 32-lane waves, a triangle mesh program of 64, 96 or 128 threads whose lanes never interact is declared with 32 threads and loops over its body. `say` is on as `1` is, and writes a line a program.

- Checked for every program, else it is left as it was: the thread count, triangles, no group memory but the count plan's, no other store, atomic or barrier, no quad operation, no wave operation but `waveReadLaneFirst`, exactly one count call.
- Assumed, as upstream assumes it: the host puts threads `32k .. 32k + 31` of a group in one wave in that order, and a group of 32 threads is one wave of 32.

## A compute program's light role found where its pipeline is made: `CMAC_LIGHT_ROLE_AT_MAKE` (2026-12-18)

Ours. The role is read from the program's container while the container is still held, not at the first dispatch. The answer is the same. Host only. `pipeline/host.rs` `build_as`.

## vodka 0.7.7, the heap pass read side by side (2026-12-18)

vodka (skuza-oss/vodka), tag v0.7.7: `crates/larp-gpu/src/draw.rs` `heap_buffers`, `run_heap_pass`, `HeapPassGate`; `descriptor/host.rs`; `host.rs`. GPL-3.0-or-later. Read only, nothing ported.

### Already here

- larpcity/larp #2839, as `CMAC_HEAP_PASS_OWN_SLOTS` (off): a pass does not name its own slots for the next pass. vodka always does this (`queue_buffer_change` skips `By::HeapPass`), credited there to iceboerg00/larp-amd 9fc9808c.

### Not taken

- vodka's gate (`HeapPassGate::turn`, `LARP_HEAP_PASS_DEFER_WAIT`), its batched refresh (`HostList::defer_refresh_batch`, `DeferredRefreshBatch`), its lock-free change set and its retried copy lookup (`UploadUnavailable`).

From the same day: `CMAC_PSO_PREBIND`, from vodka v0.7.7's `LARP_PSO_PREBIND`, binds a new pipeline once on a list of its own before the title's lists use it. A trial.

## vodka 0.7.7, the replacements and the translator read against ours (2026-12-18)

vodka (skuza-oss/vodka), 0.7.7. GPL-3.0-or-later. Built from its source and compared; read only, except f0c91b4d2578f5bf (see `CMAC_PROMOTE_REPLACED` above).

- Of 92 compute replacements both carry, none is byte-identical: vodka's are compiled against its own heap layout constants, ours against `view_heap_layout.hlsli`. None can be taken as compiled.
- vodka's pass bits 1 to 16384 are all in this tree under vodka's numbers.
- The names `LARP_GUARD_SELECTS` and `LARP_SMEM_VEC`, first noted here as vodka's, are DropItLikeItsHot's (`LARP_LMB_GUARD_SELECTS`, `LARP_SMEM_VEC`). vodka 0.7.7 has neither.

### Not taken

- 0aa7934094794dbf: a replacement for a stale read under VKD3D on RADV, from iws322112 by way of lucasreis1. No use on this host.
- 6f225b641c5b0708: the tiled local-lights form of the volumetric march, added 2026-12-16.
- vodka's `.interface` for e4a9f58e3acfcf7b, which lets it run that replacement without translating the program.
- Six pixel sources vodka still carries but does not build, as they are in its `retired_shaders.rs`: 2d0cace6, 43e24028, 43fc2af1, 456f02b5, 64ea0f34, 6539386a.
- vodka a7bcea2: work of a title list with barriers or state alone is recorded on the tail of the list before (`flush_prelude`). Read, not ported.

## vodka 0.7.7's translator as a second translator: `CMAC_SHADER_TRANSLATOR=vodka077` (2026-12-18)

vodka (skuza-oss/vodka), v0.7.7, commit 6a4f304a73eb96a7ba3504a956ec93f4d6527614. GPL-3.0-or-later.

### Taken

- `crates/larp-shader`, every file as it is upstream, into `nvidia/cmac/crates/larp-shader`. Its authors and the contributors its own comments name keep their credit there. No file of it is edited.
- The layout of that translator's stages, as vodka's layer has it (`larp-gpu` `pipeline/host.rs` at the same commit). `pipeline/host.rs`, `draw.rs`, `draw/promoted.rs`, `pipeline/host/linked.rs`.
- Ours: the adaptation. `cmac-gpu/src/vodka077.rs`, `shader_cache.rs`, `pipeline/manifest.rs`, `apps/cmac/src/translate.rs`. The workspace gives this tree's tracing crate the name the sources use (`larp-tracy`).

### Not taken

- Its `translation/` folder: five tables of digests that only shorten vodka's own cache keys.

`CMAC_SHADER_TRANSLATOR=vodka077` (off unless set, NVIDIA cards alone; first named `CMAC_TRANSLATOR`):

- A program the replacement folder has code for keeps this tree's translation.
- The translations have entry names and keys of their own. Its `LARP_*` switches keep their names, and each moves this tree's key in this mode.
- `promoted_cbv_shift` is off, the promoted ranges stay volatile, `link_pixel` runs with the pixel program's screen effects left out, and a pipeline past its root room goes unpromoted as a whole.
- vodka numbers raw root views from `t128` and this tree's translator from `t160`; the cache reads each entry by the translator that made it.
- Not in effect for the programs it translates: `CMAC_MESH_FOLD`, `CMAC_STALE_ROW_FIXES`, `CMAC_PROMOTE_CBV_ROWS`, `_ROOM`, `_BUNDLE`, `_ROOT_SRVS`, `CMAC_LEGACY_MUL`, `CMAC_CLASS_CONE_MUL`, `CMAC_F16_HOST`. As brought in on 2026-12-18.

## vodka 0.7.7, data called static while set: `CMAC_STATIC_RANGES` (2026-12-18)

vodka (skuza-oss/vodka), 0.7.7, 6a4f304, `larp-gpu` `pipeline/host.rs` and `draw.rs`. GPL-3.0-or-later.

### Taken

- vodka's root signatures say of data a stage only reads that it is static while set at execute, "unlocking scalar/uniform constant-cache loads on NVIDIA Ampere" in its own words. `pipeline/host.rs` `Stage::static_params`, `draw.rs` `DATA_WRITES`, `Sent`.

`CMAC_STATIC_RANGES` (off unless `1`):

- Under vodka's conditions and none looser: the table lists' range, every root constant view, and the title's root views and raw root views where no stage of the pipeline stores to buffer memory.
- Stricter than vodka in two places: ray tracing's structure views and the promoted views' tables stay volatile.
- A static argument is sent again once the list may have written buffer memory since, as vodka does.

## Measurement switches: `CMAC_TICK_HITCH_MS`, `CMAC_TICK_HITCH_STACKS`, `CMAC_CARD_TIMES_FILE` (2026-12-18)

Ours, measurement only, off unless set.

- `CMAC_TICK_HITCH_MS=<n>`: with no game tick for n ms, what each of the layer's threads waits for is logged. `CMAC_TICK_HITCH_STACKS=<n>` prints every thread's stack at the first n of them. `thinhitch.rs`.
- `CMAC_CARD_TIMES_FILE=<path>`: with `CMAC_CARD_TIMES`, every kind of the card's work goes into that file, one line a kind. `cardzones.rs`.

## vodka, DLSS 5's eight controls and two fixes (2026-12-22)

vodka (skuza-oss/vodka), commits 10616aa, e061d58, 92f2070 and ac7cda8. The source states no licence in this section; the other vodka sections give GPL-3.0-or-later.

### Taken

- vodka #2531 (amazedturnip), 10616aa, with e061d58: passes 1x to 3x, style, strength, detail, local tone, skin detail, auto mask and model preset, all changed while playing. `dlss/nr.rs` (vodka's file at e061d58 with ours kept), `nr/shader.hlsl`, `cmac-game` `settings.rs`.
  vodka counts a pass by its video memory advisor, which CMAC does not have; its figures stand in `nr.rs` `neural_pass_mib`. A card of 8 GB or less stays at 1x.
  With DLSS 5 on, the style is Natural unless chosen otherwise, vodka's default. It was the fixed Standard before.
- vodka #4710 (rdj415), 92f2070: the folders above the model are opened shared for reading and writing, so a file in them can be replaced while DLSS 5 runs (vodka's #4700). The model file stays shared for reading only. `nr/runtime.rs`.
- vodka #3219 (mfolofy), ac7cda8: on an RTX 50 card with NVIDIA's signed model in place, an NGX that says nothing about the feature no longer means a refusal; the model is started directly (`Route::SignedDirect`), as openNR's is. `runtime/direct.rs`.
  An NGX that answers is believed as before.

### Not taken

- vodka's advisor accounting of stacked passes: no advisor here.
- 9bb1350: RTX PRO 5000 named.
- 2d9c4a5: card memory kept back for stacked NGX and frame generation.
- 635b010: timing readbacks pooled.
- 3bfdc0f: wording of diagnostics.
- ce38f2d: a yellow-cast slider.
- 15449c1: needs a `Card::Ada` this tree does not have.
- 07f9db8: Ray Reconstruction's.

## LARP More Better v0.8.1's translator as a third translator: `CMAC_SHADER_TRANSLATOR=lmb081` (2026-12-22)

LARP More Better (LMB), v0.8.1, commit 82a3657. GPL-3.0-or-later.

### Taken

- LMB's `crates/larp-shader` whole, passes, tables and tests, into `crates/lmb-shader`. Changed there: its switches are `CMAC_LMB_*` in place of `LARP_*`; the shift in a raw view's slot word is read from bits 28 to 31, where this layer packs it (LMB: from bit 27).
  The fixtures of its tests are read from a folder (`CMAC_LMB_FIXTURES`), as this repository keeps no compiled shaders.
- Ours: the layer's side. `cmac-gpu/src/lmb081.rs`, `lmb081/tests.rs`, `pipeline.rs`, `pipeline/make.rs`, `pipeline/host.rs`, `queue.rs`, `draw.rs`, `draw/promoted.rs`.

`CMAC_SHADER_TRANSLATOR=lmb081` (off unless chosen, NVIDIA cards alone):

- Programs with a replacement shader, and those with a screen effect left out, keep this tree's translation.
- A program LMB's translator does not translate, or whose mesh stage is over the host's output limit, takes vodka 0.7.7's.
- A first stage and a pixel stage whose interfaces do not agree in 16 and 32-bit elements are both made again in the plain form.
- A list bound as a constant buffer starts at a multiple of 256 bytes, in such a run alone.
- The new translations and their pipelines are entries of their own, so going back finds the old ones whole.

## Not from another project: found by studying the title's program (2026-12-11 and 2026-12-12)

- `CMAC_CLEAR_NATIVE` and `CMAC_CLWB_SKIP` are our own code. What they do was found by reading a decompiled copy of the title's program, which is not in the repository.

## Mudskipper's first engine (retired on 2026-12-22)

Until 2.1 Mudskipper had an engine of its own, first for every card and later for AMD cards. It is no longer in the repository; its history is. These projects were read up to 2026-11-25, and each commit that took something names its source.

- fxceless/victory-fork: the base. Later taken from it: the texture read-back (f5c03f3b, with work by Geckomacabre), small buffers on the card (c36971b2), hashes over a buffer's own bytes.
- Marvisak/VIctory: nearest normalized codes, d16 views, shader model flags.
- DexNom/VIctory: thread counts of ray dispatches, cube gradients, joined sparse ranges.
- Belobug/VIctory-Belobug-AMD, with work by romainhedouin: pipeline workers for screen passes, the idea of the ambient stand-in, pipeline and constant buffer bookkeeping.
- FQY55kai/ZJOU-VICTORY: render targets not set again.

The other projects that engine built on are in [CREDITS.md](../CREDITS.md).
