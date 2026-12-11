# Switch parity matrix

Written by `cargo xtask switches --parity` from source (the master plan's S0.3); do not edit by hand.
Classes beyond `twin`, the launcher's and the diagnostic words are kept in `docs/parity-classes.txt`.

1385 rows: twin 133, counterpart 56, hardware-only 70, engine-specific 945, diagnostic 180, unclassified 0.

| Mudskipper | Larp | Class |
|---|---|---|
| `MUD_A` | `LARP_A` | twin |
| `MUD_AB` | - | diagnostic |
| - | `LARP_ADS_SENS` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_AFTERMATH` | `LARP_AFTERMATH` | twin |
| `MUD_AFTERMATH_PATH` | `LARP_AFTERMATH_PATH` | twin |
| `MUD_AGILITY` | `LARP_AGILITY` | twin |
| - | `LARP_AIM_VIGNETTE` | engine-specific: off patches the title's aim and speed vignette guards (larp-game hooks.rs, vodka); larp only (2026-12-10) |
| `MUD_ALIAS_COPY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_ALIAS_DIRECT` | engine-specific: larp copies same-family alias textures in one CopyResource (larp-gpu texture.rs, vodka); larp only (2026-12-10) |
| `MUD_ALIAS_FOLD` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ALIAS_GROUP` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ALIAS_OUTSIDE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_ALIAS_OVERLAP_LIMIT` | engine-specific: alias-pool overlaps bounded to each pair's common console bytes, on with an NVIDIA card (larp-gpu poolheap.rs, vodka 79a6612 |
| - | `LARP_ALIAS_PACK` | engine-specific: larp's alias pool tries 7 placement orders and keeps the one that takes least heap, on unless 0 (larp-gpu poolheap.rs, MiniXS 429399a); larp only |
| - | `LARP_ALIAS_POOL_DUMP` | diagnostic |
| `MUD_ALIAS_PRECISE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ALIAS_RESERVE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-hle/src/modules/xmem/aliasreserve.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ALIAS_SHARE` | `LARP_ALIAS_SHARE` | twin |
| `MUD_ALIAS_WAIT_OVER` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ALIAS_YIELD` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ALLOCATOR_TRIM` | `LARP_ALLOCATOR_TRIM` | twin |
| `MUD_ALLOCATOR_TRIM_S` | `LARP_ALLOCATOR_TRIM_S` | twin |
| - | `LARP_ALLOW_NO_RT` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_ALPHA_TO_COVERAGE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ALT_ENTER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/window_mode.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/ambient.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_AIR` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_ALPHA` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_CAMERA` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_FLASH_GUARD` | - | hardware-only: the lighting stand-in's fix for the AMD engine only (the user's word, 2026-12-07); larp, NVIDIA's engine, has no such stand-in: the one-frame white flash guard |
| `MUD_AMBIENT_FLOOR` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_FLOOR_BRIGHT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_FLOOR_KEEP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_FLOOR_SHAPED` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_AMBIENT_GATHER_SPLIT` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_AMBIENT_INDOOR_MOST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_KEYS` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_AMBIENT_LIGHTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_LOCAL_GATE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_READOUT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_RT_HOLD` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_AMBIENT_SECONDARY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_SETTLE` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_AMBIENT_SHADE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_SHADE_INDOORS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_SHADE_OUTDOORS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_SKY_MEMORY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_AMBIENT_STEADY` | - | hardware-only: the lighting stand-in's fix for the AMD engine only (the user's word, 2026-12-07); larp, NVIDIA's engine, has no such stand-in: lights pulsing with movement |
| `MUD_AMD_ENGINE` | - | engine-specific: chooses the new AMD engine (crates/mudskipper-amd, 2026-12-08 rebuild) in the game side's d3d12x module; Larp has no such engine choice |
| `MUD_AMD_GEN_BY_ID` | - | hardware-only: an AMD card's generation by its PCI device id for Mudskipper's RX 6000 workarounds (larp-amd 9e3068f, |
| - | `LARP_AMD_GLASS_PREPASS` | counterpart: MUD_AMD_GLASS_PREPASS_SKIP (the plan's H3; Mudskipper's compiler guard catches the crash without it; checked 2026-12-06) |
| `MUD_AMD_GLASS_PREPASS_SKIP` | - | counterpart: LARP_AMD_GLASS_PREPASS (larp leaves the same program out on AMD by default, =1 makes it; here off unless set, the plan's H3 name; checked 2026-12-06) |
| `MUD_AMD_HYBRID_CORES` | `LARP_AMD_HYBRID_CORES` | twin |
| `MUD_AMD_LARP_LIGHT` | - | counterpart: LARP_LIGHT_AMBIENT (larp's light estimate for ray tracing off, larp-gpu light.rs, run on an AMD card in the AMD engine through nv/darner_light, which it was taken from; the lighting stand-in's change for the AMD engine only, on by default there, the user's word, 2026-12-07) |
| `MUD_AMD_LEAVE_OUT` | `LARP_AMD_LEAVE_OUT` | twin |
| - | `LARP_AMD_SPLIT_JOINS` | hardware-only: a descriptor joined after a per-lane skip stays per lane, on with an AMD card (larp-shader emit/lower.rs, larp-amd 4.6; the RX 9000 crash while shaders are built); AMD cards only |
| `MUD_ANISO` | `LARP_ANISO` | twin |
| `MUD_ANTILAG` | - | counterpart: LARP_ANTILAG2, the same AMD Anti-Lag 2 in larp where it plays on an AMD card (the launcher's Engine choice; larp-gpu antilag.rs from upstream larp's AMD releases, 2026-12-10); LARP_REFLEX is NVIDIA's latency reduction, and Reflex for Mudskipper is U8 (S5, checked 2026-12-06) |
| - | `LARP_ANTILAG2` | counterpart: MUD_ANTILAG, the same AMD Anti-Lag 2 in Mudskipper's engine (larp-gpu antilag.rs from upstream larp's AMD releases, release/amd-v1.3.1; larp plays on an AMD card by the launcher's Engine choice, 2026-12-10) |
| `MUD_APU_SRC` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/apu.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_ARENA_KEEP` | engine-specific: up to this many MB of larp's streamed-memory arena pages stay committed when given back, 256 by default (larp-gpu pager.rs, vodka 682324b); Mudskipper has no such arena (2026-12-10) |
| `MUD_ASK_EARLY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ASK_NEAR` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ASK_NORESET` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ASK_ONCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ASK_SPREAD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_ASK_WHY` | diagnostic |
| `MUD_ASYNC_ALIAS` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_ASYNC_COMPUTE` | diagnostic: only `report` acts: counts what the title's compute lists hold that a true compute queue could not run (larp-gpu computecheck.rs); vodka's async compute queue itself is not ported |
| `MUD_ASYNC_SUBMIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs, crates/mudskipper-gpu/src/queue/behind.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_AUDIO_ASYNC` | engine-specific: larp runs Opus decoding and DSP convolution on its own audio threads (larp-hle apu.rs, dsp.rs, vodka, larpcity |
| - | `LARP_AUDIO_BUFFER_MS` | engine-specific: how far ahead larp's XMA decoder decodes, 60 ms by default (larp-hle audio.rs, vodka from GIMZZY); larp only (2026-12-10) |
| `MUD_AUDIO_CAPTURE` | - | diagnostic |
| `MUD_AUDIO_CAPTURE_OF` | - | diagnostic |
| - | `LARP_AUDIO_LOCK` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_AUDIO_PRIORITY` | engine-specific: larp's XMA decoder thread runs time-critical in MMCSS Pro Audio (larp-hle audio.rs, vodka from GIMZZY); larp only (2026-12-10) |
| `MUD_B` | `LARP_B` | twin |
| `MUD_BAKE_EXACT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BAKE_MORE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BAKE_PICKS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/bake.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BAKE_TEXTURES_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BARRIER_TEST` | - | diagnostic |
| `MUD_BATCH_BUFFER_STORES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BATCH_PAST_WAITS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BATCH_PFP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list/syncs.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BC7_ROTATION_ANY_MODE` | - | engine-specific: read in Mudskipper's file formats (crates/mudskipper-formats/src/bcpack.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_BC7_ROTATION_FIX` | engine-specific: read in larp (nvidia/larp/crates/larp-formats/src/bcpack.rs, nvidia/larp/crates/larp-hle/src/modules/dstorage/store.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BCPACK_CASES` | `LARP_BCPACK_CASES` | twin |
| - | `LARP_BCPACK_OLD_BC7` | engine-specific: read in larp (nvidia/larp/crates/larp-formats/src/bcpack.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BCPACK_SAMPLES` | - | diagnostic |
| `MUD_BCPACK_TABLES` | `LARP_BCPACK_TABLES` | twin |
| `MUD_BENCH_CS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BENCH_FILE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs, crates/mudskipper-hle/src/modules/dstorage.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BENCH_HOLES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/refresh_tests.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BENCH_N` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BENCH_S` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BENCH_SIZES` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_BENCH_THREADS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BENCH_WARP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BIG_DIRECT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/bigalloc.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BIG_KEEP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/bigalloc.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_BIG_VIEW_NULL` | engine-specific: a buffer view by element ending past 4 GiB is made null, on unless 0 (larp-gpu byteviews.rs, MiniXS 3112463, larp-amd 05e4140, larpcity/larp 59e84336, 2026-12-11); larp only |
| `MUD_BIND_CACHE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_BINK_SKIP_PACED` | engine-specific: with LARP_SKIP_BINK=all, a skipped looping movie's waits are answered at its own frame rate, on unless 0 (larp-hle, larpcity forge BeegSchmooze 6668ffde, issue |
| `MUD_BINK_SOUND_LOG` | - | diagnostic |
| - | `LARP_BLAS_SLAB` | engine-specific: an oversized bottom-level structure goes into a slab instead of being refused, on unless 0 (larp-gpu rt.rs, vodka 79a6612 |
| - | `LARP_BLOB_STATIC_SAMPLERS` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/pipeline/static_samplers.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BLOCK_WAY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BOOK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/book.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BORDERLESS` | - | counterpart: LARP_DISPLAY_MODE (the same choice under another name, the shared menu's start rows; 2026-12-07, S0.3b) |
| - | `LARP_BORDERLESS_COMPOSED` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_BORDERLESS_EXACT` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_BUILD` | diagnostic |
| `MUD_BURY_LAG` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BVH_BOUNDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BVH_BUILDER` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, apps/mudskipper/src/launcher/window.rs and 6 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BVH_FENCES` | `LARP_BVH_FENCES` | twin |
| `MUD_BVH_PAGE_REUSE` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BVH_PROBE` | - | diagnostic |
| `MUD_BVH_QUARANTINE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BVH_SIZES_WAIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/memory.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_BVH_TRACE` | - | diagnostic |
| - | `LARP_BYTE_VIEWS` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/byteviews.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_BYTE_VIEW_CACHE` | engine-specific: larp reuses byte-view single slots under a narrower test than vodka's (larp-gpu host.rs, vodka); larp only (2026-12-10) |
| `MUD_CACHE_CORES` | `LARP_CACHE_CORES` | twin |
| `MUD_CACHE_DIR` | `LARP_CACHE_DIR` | twin |
| `MUD_CAPTURE` | `LARP_CAPTURE` | twin |
| `MUD_CAPTURE_FRAMES` | `LARP_CAPTURE_FRAMES` | twin |
| `MUD_CAPTURE_WORLD` | `LARP_CAPTURE_WORLD` | twin |
| `MUD_CAPTURE_WORLD_ALSO` | - | diagnostic |
| - | `LARP_CAPTURE_WORLD_EVERY` | diagnostic |
| `MUD_CARD_ACCOUNTING` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_ALL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/upcheck.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_AWAKE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/awake.rs, crates/mudskipper-gpu/src/live.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_BUFFERS` | `LARP_CARD_BUFFERS` | twin |
| - | `LARP_CARD_BUFFERS_LEAST_KB` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_BUFFERS_MB` | `LARP_CARD_BUFFERS_MB` | twin |
| `MUD_CARD_BUFFERS_MID_KB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_BUFFERS_MIN_KB` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/maker.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_BUFFERS_MIN_KB_AT_MOST` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_BUFFERS_MIN_MB` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_HASH_LEN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_PROBES` | - | diagnostic |
| `MUD_CARD_REFRESH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_REHASH_RUNS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_RESULTS_HALVES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_ROOM_FOR_BUFFERS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_ROOM_FOR_TARGETS_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_SETTINGS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/maker.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_SPANS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/spans.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CARD_STAMPS` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) brackets each graphics and compute submission with card timestamps for the frame log's card time and PARTS line, on by default (2026-12-08 rebuild, stage 8) |
| `MUD_CARD_STEPS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host/card_steps.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_CARD_TIMES` | counterpart: MUD_FRAME_WAITS (its frame waits; its card-zone times have no Mudskipper twin yet; R2-B1, checked 2026-12-06) |
| - | `LARP_CARD_WAIT` | diagnostic: reports, or as a watchdog bounds, a long wait for the card, off by default (larp-gpu host/cardwait.rs, vodka b766927) |
| - | `LARP_CARD_WAIT_BOUND_S` | diagnostic: the seconds after which LARP_CARD_WAIT's watchdog ends the run, 30 by default (larp-gpu host/cardwait.rs, vodka b766927) |
| `MUD_CARD_WINDOWS_MB` | `LARP_CARD_WINDOWS_MB` | twin |
| - | `LARP_CATALOG_MMAP` | engine-specific: the pipeline catalogs read through a file mapping instead of copied, on unless 0 (larp-gpu pipeline/created.rs, upstream larp |
| `MUD_CBV_BLOCKS` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) gives constant views not on 256 bytes an aligned block filled per list, on by default (2026-12-08 rebuild, stage 4); the old engine and Larp remake tables per draw |
| `MUD_CBV_DIRECT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_CHANGE_LOG_LONG` | diagnostic |
| `MUD_CHEATS` | `LARP_CHEATS` | twin |
| `MUD_CHEATS_ON_UPDATE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/title_cheats.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CLAMP_SCAN` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/indirect/batch.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CLAMP_SKIP_WAIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CLAMP_TABLES_ON_CARD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_CLASSIFIER_UINT` | engine-specific: the shadow classifiers' tile flags are typed as unsigned, on unless 0 or off (0 gives vodka's form; larp-shader, vodka round 2, 2026-12-10); larp's translator only |
| `MUD_CLZERO_ASK` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/console_insn.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_COHERENT_VIEWS` | engine-specific: read in larp's shader translator (nvidia/larp/crates/larp-shader/src/emit/lower.rs, from upstream larp's AMD releases, release/amd-v1.3.1, 2026-12-10): on an AMD card a compute program that hands data between its threads through views across group barriers gets globally coherent views (a WGP's two CUs have separate caches; upstream issue 1119); Mudskipper has no switch for it |
| - | `LARP_COLD_SKIP` | engine-specific: with LARP_WATCH_STRIPED, refreshes pass over 2 MiB chunks with no write, on unless 0, alt alternates (larp-gpu shadow/cold_skip.rs, MiniXS 179d80e); larp only |
| `MUD_COMING_AT_SUBMIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_COMING_WAITS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/soft.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_COMMIT` | engine-specific: larp's build stamp of its source revision (apps/larp build.rs); Mudskipper's launcher stamps its own build (2026-12-09) |
| `MUD_COMMITTED_QUERY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_COMMIT_BUILT` | engine-specific: larp's build stamp of the revision it was built from (apps/larp build.rs; 2026-12-09) |
| `MUD_COMMIT_FLOOR_MB` | `LARP_COMMIT_FLOOR_MB` | twin |
| `MUD_COMMIT_LOW_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/commit.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_COMMIT_VALVE` | `LARP_COMMIT_VALVE` | twin |
| - | `LARP_COMPARE_OWN_CALL` | hardware-only: the compare of card copies goes in its own ExecuteCommandLists call, on with an AMD card (larp-gpu host.rs, larp-amd; RX 6000 device loss after loading); AMD cards only |
| `MUD_COMPILER_GUARD` | `LARP_COMPILER_GUARD` | twin |
| - | `LARP_COMPILER_GUARD_S` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/pipeline/guard.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_COMPILER_SEH` | hardware-only: a fault of the driver's shader compiler in a pipeline creation is caught and that pipeline left out, on with an AMD card (larp-gpu pipeline/seh.rs, larp-amd); AMD cards only |
| - | `LARP_COMPILE_RAM_GUARD` | engine-specific: larp's pipeline workers at most 8 on a PC of 24 to 32 GB and held while free RAM is low, on with an NVIDIA card (larp-gpu pipeline/make.rs, vodka 901ec6c |
| `MUD_COMPUTE_QUEUE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/cq.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CONFIG` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/launcher.rs, apps/mudskipper/tests/translate_host_wave.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CONSOLE_DXC` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/diff_tests.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CONTROLS` | `LARP_CONTROLS` | twin |
| - | `LARP_CONTROLS_INI` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/gameinput/mouse.rs, nvidia/larp/crates/larp-hle/src/settings/extra.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_COPIES_IN_PLACE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/place.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_COPY_ASK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_COPY_BATCH` | - | counterpart: LARP_OPT_COPY_BATCH (host/copy_batch.rs is after larp's; S5, checked 2026-12-06) |
| `MUD_COPY_BESIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/titlewrite.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_COPY_ENHANCED_BARRIER` | hardware-only: overlapping copy-queue runs go in one list with global enhanced barriers, off with an AMD card (larp-gpu host.rs, MiniXS ccf6498, larpcity/larp |
| `MUD_COPY_IN_ORDER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_COPY_MEMO` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_COPY_MODE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/copystat.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_COPY_OVER_TITLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_COPY_UPLOADS` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) uploads copy sources and first-written copy destinations from title memory, on by default (2026-12-08 rebuild, stage 5) |
| - | `LARP_CORES` | counterpart: MUD_TITLE_FREE and MUD_FAST_CORES, where the title's and the engine's threads run (S5, checked 2026-12-06) (word ccd0 larp only, MiniXS c057e8c, 2026-12-11) |
| - | `LARP_CORESX` | diagnostic: a sample name in the warm manifest's test (a name longer than LARP_CORES still counts), no switch (larp-gpu pipeline/manifest.rs, MiniXS c057e8c, 2026-12-11); tests only |
| - | `LARP_CORES_BG` | engine-specific: larp's heavy background workers (pipeline workers kept for play once the bulk is made, the blob writer, DirectStorage) on the cores left over from the title's, off unless 1 (larp-hle placement.rs, MiniXS c057e8c |
| `MUD_COUNTED_LOOPS` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CRASH_SAVE` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/run.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_CROWD_DENSITY` | engine-specific: scales the title's pedestrian population through detoured getters (larp-hle population.rs, vodka); larp only (2026-12-10) |
| `MUD_CS_DERIVATIVES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CUBE_ARRAYS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/cube.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_CULL_FIRST` | engine-specific: larp waits in full for the title's culling pipelines (vodka 64253c8, from DropItLikeItsHot); larp's pipeline maker only (2026-12-10) |
| `MUD_CUT_READS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/early.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CUT_TABLES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CUT_WAITS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_CUT_WRITES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_CVV` | hardware-only: NVAPI CPU-visible VRAM on NVIDIA cards (plan V-3: hidden on the other card maker; checked 2026-12-07) |
| `MUD_D3D12_ADAPTER` | `LARP_D3D12_ADAPTER` | twin |
| `MUD_D3D12_BACKGROUND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_D3D12_DEBUG` | `LARP_D3D12_DEBUG` | twin |
| `MUD_D3D12_DRED` | `LARP_D3D12_DRED` | twin |
| `MUD_D3D12_GBV` | `LARP_D3D12_GBV` | twin |
| `MUD_D3D12_WARP` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/tests/warm_bad.rs, crates/mudskipper-gpu/src/host.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DARK_EDGES` | engine-specific: off strips the dark screen-edge gradient in larp's translated shaders (larp-shader emit/postfx.rs, vodka); larp only (2026-12-10) |
| `MUD_DARK_TITLE` | `LARP_DARK_TITLE` | twin |
| `MUD_DATA_DIR` | `LARP_DATA_DIR` | twin |
| `MUD_DATA_LAND_US` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/texture/ahead.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DECLARE_ONCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DEFAULT_STANDIN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DEFER_LISTS` | engine-specific: title list calls are written down and translated on larp's own threads, off by default (larp-gpu list/thin.rs, larpcity |
| - | `LARP_DEFLATE_SRC` | diagnostic: a build-script path to libdeflate's sources for larp-deflate, the vendored copy by default (crates/larp-deflate build.rs, 2026-12-10) |
| - | `LARP_DENORMALS` | engine-specific: larp flushes denormals (FTZ+DAZ) on title and audio threads, keep to turn it off (larp-hle placement.rs, vodka from DropItLikeItsHot and GIMZZY); larp only (2026-12-10) |
| - | `LARP_DEPTH_OF_FIELD` | engine-specific: off strips depth of field in larp's translated shaders (larp-shader emit/postfx.rs, vodka); larp only, Mudskipper's shader path not compared yet (2026-12-10) |
| `MUD_DEPTH_READ_BOTH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DEPTH_TWINS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DESCRIPTOR_STRIPES` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_DESC_WHY` | - | diagnostic |
| - | `LARP_DETILE_THREADS` | engine-specific: larp detiles large mips in row bands on helper threads (larp-formats texture.rs, vodka, larpcity |
| `MUD_DIFF_ONLY` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/diff_tests.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DIRECT_WRITES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DIRTY_4K` | engine-specific: with LARP_WATCH_STRIPED, writes are noted by 4 KiB page, on unless 0 (larp-gpu watch/striped.rs, MiniXS 179d80e); larp only |
| `MUD_DISPLAY_MODE` | `LARP_DISPLAY_MODE` | twin |
| `MUD_DISPLAY_PROFILE_TEST_IMAGE` | - | diagnostic |
| - | `LARP_DITTOSR_PATH` | engine-specific: larp's own (stretch to window, texture detail, DittoSR); nothing to port (plan V-3, checked 2026-12-07) |
| - | `LARP_DLC` | diagnostic: a sample name in the switch registry test, no switch (larp-core tests/switch_registry.rs, upstream larp |
| `MUD_DLSS` | - | hardware-only: NVIDIA's path only (read in apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/modules/dlss.rs; by rule, 2026-12-07, S0.3b) |
| - | `LARP_DLSSG_JITTER_PIXELS` | hardware-only: DLSS frame generation through larp's own backend is given the upscaler's jitter in render pixels, off by default (larp-gpu slfg.rs, larpcity forge moistman7 f7829817); NVIDIA only |
| `MUD_DLSS_DIR` | - | hardware-only: NVIDIA's path only (read in apps/mudskipper/src/launcher.rs, apps/mudskipper/src/launcher/larp.rs and 2 more; by rule, 2026-12-07, S0.3b) |
| - | `LARP_DLSS_JITTER` | hardware-only: NVIDIA's DLSS and Streamline, on larp only (plan V-3: hidden on the other card maker; checked 2026-12-07) |
| `MUD_DLSS_JITTER_FLIP` | - | hardware-only: NVIDIA's path only (read in crates/mudskipper-hle/src/modules/dlss.rs; by rule, 2026-12-07, S0.3b) |
| - | `LARP_DLSS_LOG` | diagnostic |
| `MUD_DLSS_PACK` | - | hardware-only: NVIDIA's path only (read in apps/mudskipper/build.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_DLSS_PACK_DIR` | - | hardware-only: NVIDIA's path only (read in apps/mudskipper/build.rs; by rule, 2026-12-07, S0.3b) |
| - | `LARP_DLSS_PATH` | hardware-only: NVIDIA's DLSS and Streamline, on larp only (plan V-3: hidden on the other card maker; checked 2026-12-07) |
| - | `LARP_DLSS_PRESET` | hardware-only: NVIDIA's DLSS and Streamline, on larp only (plan V-3: hidden on the other card maker; checked 2026-12-07) |
| - | `LARP_DONE_WAITERS` | engine-specific: larp's pipeline-done lock is taken only when a thread waits (larp-gpu pipeline/make.rs, vodka abd2817); larp only (2026-12-10) |
| - | `LARP_DRAIN_REMAKE` | engine-specific: larp's texture drain remakes views instead of mirroring them (larp-gpu host.rs, vodka); larp only (2026-12-10) |
| `MUD_DRAW_MEMO` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DRAW_SCALE` | engine-specific: scales the title's object and grass detail distance at its settings apply (larp-game settings.rs, vodka); larp only (2026-12-10) |
| `MUD_DRAW_STATS` | - | diagnostic |
| `MUD_DRIVER_CACHE_CHECK` | - | counterpart: the same switch, read by the launcher for larp (launcher/larp.rs Mark::blobs_lost; S1.3b) |
| - | `LARP_DRIVER_CACHE_PRESSURE_MB` | engine-specific: with LARP_DRIVER_CACHE_TRIM, larp takes the driver cache views out again while the PC has less memory available than this (larp-gpu drivercache.rs, from DropItLikeItsHot 84779706), 0 never by default; NVIDIA only (2026-12-10) |
| - | `LARP_DRIVER_CACHE_TRIM` | engine-specific: larp takes NVIDIA's mapped shader cache files (DXCache) out of its working set once per view (larp-gpu drivercache.rs, from DropItLikeItsHot 46fd9740), seconds between looks, 60 by default, 0 off; NVIDIA only, the AMD engine left alone (2026-12-10) |
| `MUD_DSP_CONVOLUTION` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/dsp.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DSP_IR_S` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/dsp.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DSP_REVERB` | engine-specific: bypasses larp's own CPU convolution reverb (its DSP module, larp main |
| - | `LARP_DSP_STEREO` | counterpart: Mudskipper's own convolver, always on there; larp's stereo streams go through a copy of it (S5, checked 2026-12-06) |
| - | `LARP_DSTORAGE_CACHE_CHECK` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/dstorage/store.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DSTORAGE_CACHE_GB` | counterpart: MUD_DSTORAGE_STORE_GB, the store's cap; Mudskipper's store opens only with MUD_DSTORAGE_STORE=1 (S5, checked 2026-12-06) |
| - | `LARP_DSTORAGE_FILE_READS` | engine-specific: a limit for archive reads at once, off by default (larp-hle dstorage.rs, larp-amd; slow disks); larp only |
| `MUD_DSTORAGE_HALF` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/dstorage.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DSTORAGE_IO` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/dstorage.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DSTORAGE_LOG` | - | diagnostic |
| `MUD_DSTORAGE_ORDER` | `LARP_DSTORAGE_ORDER` | twin |
| `MUD_DSTORAGE_PRIORITY` | `LARP_DSTORAGE_PRIORITY` | twin |
| `MUD_DSTORAGE_RETRIES` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/dstorage.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DSTORAGE_STAGING_MB` | `LARP_DSTORAGE_STAGING_MB` | twin |
| `MUD_DSTORAGE_STORE` | - | counterpart: larp's decoded-result store, always open there (its cap LARP_DSTORAGE_CACHE_GB); Mudskipper's is ported from it (S5, checked 2026-12-06) |
| `MUD_DSTORAGE_STORE_CHECK` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/dstorage/store.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DSTORAGE_STORE_GB` | - | counterpart: LARP_DSTORAGE_CACHE_GB, the store's cap (S5, checked 2026-12-06) |
| `MUD_DSTORAGE_TRACE` | - | diagnostic |
| `MUD_DSTORAGE_WAKE` | `LARP_DSTORAGE_WAKE` | twin |
| `MUD_DSTORAGE_WORKERS` | `LARP_DSTORAGE_WORKERS` | twin |
| - | `LARP_DS_HAPTICS` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_DS_LIGHTBAR` | `LARP_DS_LIGHTBAR` | twin |
| - | `LARP_DS_TOUCHPAD` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_DS_TRIGGERS` | `LARP_DS_TRIGGERS` | twin |
| `MUD_DS_TRIGGER_RUMBLE` | `LARP_DS_TRIGGER_RUMBLE` | twin |
| - | `LARP_DS_TRIGGER_STRENGTH` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_DUALSENSE` | `LARP_DUALSENSE` | twin |
| `MUD_DUMP` | `LARP_DUMP` | twin |
| `MUD_DUMP_CHILD` | `LARP_DUMP_CHILD` | twin |
| - | `LARP_DUMP_DRAW_BYTES` | diagnostic |
| `MUD_DUMP_MATCH` | - | diagnostic |
| `MUD_DUMP_TARGETS` | `LARP_DUMP_TARGETS` | twin |
| `MUD_DWORD_VIEWS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs, crates/mudskipper-gpu/src/maker.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_DXC_JOBS` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_DXIL` | `LARP_DXIL` | twin |
| - | `LARP_DYNAMIC_BITSET` | engine-specific: larp's dynamic descriptor slots searched 64 at a step, on unless 0 (larp-gpu descriptor/host.rs, vodka 468eb24); larp only |
| `MUD_DYNAMIC_CHUNKS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DYNAMIC_LANES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_DYNAMIC_SLOTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EARLY_ALL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/library.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EARLY_DEPTH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/shader.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EARLY_READS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/early.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EARLY_TEXTURES_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EFFICIENCY_MODE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/runtime.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EMIT_DUMP` | `LARP_EMIT_DUMP` | twin |
| - | `LARP_EMPTY_TLAS_FALLBACK` | hardware-only: with ray tracing off, ray-query programs are dropped instead of run over the empty top level on native Windows AMD, bound elsewhere (larp-gpu rt.rs, MiniXS ccf6498; 0x887A0006 on Windows AMD drivers, 2026-12-11); AMD cards only |
| `MUD_ENGINE` | - | counterpart: the launcher (both engines) |
| `MUD_ENTRY_QUICK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_EPOCH_SHIFT` | engine-specific: with LARP_WATCH_STRIPED, the striped journals' epoch size, 16 by default (larp-gpu watch/striped.rs, MiniXS 179d80e); larp only |
| `MUD_EVICT_FOR_ROOM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EXACT_BACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_EXIT_CHILD` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/threads.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_EXIT_ON_LOST_WINDOW` | engine-specific: larp exits when the title's window is destroyed and none comes back in 5 s (apps/larp hooks.rs, vodka |
| - | `LARP_EXPERIMENTAL_VIRTUAL_HUD` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_EXPOSURE` | `LARP_EXPOSURE` | twin |
| `MUD_F16_MODE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_F16_NATIVE` | engine-specific: the short 16-bit float narrowing, live by default (larp-shader emit/f16native.rs, vodka b766927 after GIMZZY, 2026-12-10); larp's translator only |
| `MUD_F16_NEAREST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_F32_DENORM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FAIL_DUMP` | - | diagnostic |
| `MUD_FALLBACK_HEAPS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FAST_CORES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/cores.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FAST_HEAP_TABLES` | `LARP_FAST_HEAP_TABLES` | twin |
| `MUD_FAULTS_QUIET` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/memory.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FAULTS_RENEW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/memory.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FAULT_BOOK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/faultbook.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FAULT_BOOK_AT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/faultbook.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FAULT_NOTES_LATE` | - | diagnostic |
| - | `LARP_FENCE_WAIT_MS` | engine-specific: the safety-net timeout of larp's fence-wait detour, 25 ms by default (larpcity/larp |
| `MUD_FETCH_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/torn.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FFX_SCALE` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/resolution.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FG_BACKEND` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/slfg.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FG_HUDLESS` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/hudless.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FG_MIDFRAME` | engine-specific: larp's 2x frame generation pacing, on under Wine and off on Windows by default (larp-gpu dlssfg.rs, upstream larp |
| `MUD_FG_OWN_PACER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/framegen.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FG_PACE_MADE` | `LARP_FG_PACE_MADE` | twin |
| `MUD_FG_SKIP_PREPARE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/framegen.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FIDELITYFX_DIR` | - | engine-specific: read in Mudskipper (apps/mudskipper/src/launcher.rs, crates/mudskipper-core/src/config.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FILLED_LEVELS` | engine-specific: larp starts a placed texture's views at the first level with bytes (larp-gpu texlevels.rs, vodka |
| `MUD_FILL_CLOSE` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/live.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FILL_CLOSE_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/fillclose.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FILL_TITLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FINALS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/finals.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FINALS_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/finals.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FIRSTLANE_OWN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/valu.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FIRST_HALF` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FIRST_PERSON` | `LARP_FIRST_PERSON` | twin |
| `MUD_FIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/fit.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FIT_CARD_AMOUNTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/fit.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FIT_RAM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/fit.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FLASH_DROP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/flash.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FLASH_NAMES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/flash.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FLASH_WATCH` | - | diagnostic |
| - | `LARP_FLIGHT_MOUSE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_FOLD_DUMP` | - | diagnostic |
| - | `LARP_FOLD_SENDS` | engine-specific: larp's own lists sent ahead of a graphics submission go in the title's ExecuteCommandLists call instead of one call each (larp-gpu foldsends.rs and host.rs, from wizardslop ca05808), on unless 0; larp's host submission only, Mudskipper's not compared yet (2026-12-10) |
| - | `LARP_FOO` | diagnostic: a sample name in the switch registry test, no switch (larp-core tests/switch_registry.rs, upstream larp |
| - | `LARP_FOO_BAR` | diagnostic: a sample name in the switch registry test, no switch (larp-core tests/switch_registry.rs, upstream larp |
| `MUD_FORMAT_VIEWS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/formatviews.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FOUND_HELD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FOUND_SCOPED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FOV_FAST` | engine-specific: the field-of-view hook returns at once while no FOV value is set, on with an NVIDIA card (larp-hle fov.rs, MiniXS bd01c3c, 2026-12-11); larp only |
| `MUD_FPS_COUNTER` | `LARP_FPS_COUNTER` | twin |
| `MUD_FRAMEGEN_DEBUG` | - | diagnostic |
| `MUD_FRAMEGEN_DEPTH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_EDGE_LIGHT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_EDGE_MOTION` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_GAME_MOTION` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_HUDLESS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/framegen.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_HUD_FIRST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/hudfirst.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_MOTION` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/live.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_PICTURE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_SAME_MOTION` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_TIMES` | - | diagnostic |
| `MUD_FRAMEGEN_VECTORS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_VERSION` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/framegen.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAMEGEN_VIEW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FRAME_FILTER` | engine-specific: a change passes over frame sets its range cannot meet, on unless 0 (larp-gpu descriptor/stage.rs, vodka c446437); larp only |
| - | `LARP_FRAME_GENERATION` | engine-specific: read in larp (apps/mudskipper/src/launcher/larp.rs, apps/mudskipper/src/launcher/window.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FRAME_GENERATOR` | engine-specific: read in larp (apps/mudskipper/src/launcher/larp.rs, nvidia/larp/crates/larp-game/src/settings.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FRAME_INTERVAL_MS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, apps/mudskipper/src/launcher/window.rs and 5 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FRAME_RATE` | engine-specific: read in larp (apps/mudskipper/src/launcher/larp.rs, apps/mudskipper/src/launcher/window.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FRAME_SPIN_US` | engine-specific: the spin at the end of LARP_FRAME_TIMER's paced wait, 1500 us by default (vodka a6ec222, f57e5a4); larp's frame clock only (2026-12-10) |
| - | `LARP_FRAME_TIMER` | engine-specific: larp's frame clock waits on a high-resolution waitable timer with a 450 us spin at its end (larp-gpu frame.rs, from larpcity/larp PR 3906 commit 6f93247b, its frame.rs part), on unless 0; larp only for now, Mudskipper's twin frame clock (mudskipper-gpu frame.rs) still sleeps until the A/B (2026-12-10) |
| `MUD_FRAME_WAITS` | - | counterpart: LARP_CARD_TIMES (the frame-waits part of it, larp-gpu framewaits.rs, ported 2026-12-06 for R2-B1; Mudskipper has no card-zone times) |
| `MUD_FSR_4K` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/fsr_4k.rs, apps/mudskipper/src/launcher/choices.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FSR_AUTO_EXPOSURE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_FSR_FG_VERSION` | hardware-only: picks the FSR frame generation provider version larp loads, newest with fallback by default (upstream larp |
| `MUD_FSR_FRAMEGEN` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, apps/mudskipper/src/launcher/window.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FSR_PATH` | engine-specific: read in larp's GPU host (apps/mudskipper/src/launcher/larp.rs, nvidia/larp/crates/larp-gpu/src/ffx.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_FSR_PRE_EXPOSURE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_FSR_TEST_PRESET` | - | diagnostic |
| `MUD_FSR_VERSION` | `LARP_FSR_VERSION` | twin |
| `MUD_FULL_CARD_PASS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FULL_KNOWN_COPY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FULL_SMALL_KB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_FULL_STANDIN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GAME_DIR` | `LARP_GAME_DIR` | twin |
| - | `LARP_GAME_LANGUAGE` | engine-specific: the language larp tells the game, Windows' own when unset (larp-hle kernel.rs, xpackage.rs, vodka 8c65543 |
| `MUD_GAP_PROBE` | - | diagnostic |
| `MUD_GLASS_SSR` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/glass_ssr.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GPU_LOAD_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GPU_ONLY` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GPU_TIMING` | `LARP_GPU_TIMING` | twin |
| - | `LARP_GRAPHICS_PRESET` | counterpart: the launcher's tier presets, MUD_TITLE_QUALITY on Mudskipper (larp-game settings.rs PRESET_KEYS names them; checked 2026-12-07) |
| `MUD_GROUP_FENCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/shader_cache.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GROUP_SYNC` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GUARD_ASK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GUARD_HOLES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_GUARD_HOT` | `LARP_GUARD_HOT` | twin |
| `MUD_GUARD_REST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HANG_DUMP` | `LARP_HANG_DUMP` | twin |
| `MUD_HANG_STACKS` | - | engine-specific: with the new AMD engine (crates/mudskipper-hle), every thread's stack goes to the play log when no present came for this many seconds (10; 0 off), on by default (2026-12-08, two runs froze at world entry with nothing logged) |
| - | `LARP_HAPTICS_GAIN_DB` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_HAPTICS_LOG` | diagnostic |
| `MUD_HDR` | `LARP_HDR` | twin |
| `MUD_HDR_MAX_NITS` | `LARP_HDR_MAX_NITS` | twin |
| `MUD_HDR_PAPER_WHITE` | `LARP_HDR_PAPER_WHITE` | twin |
| - | `LARP_HEAP_CHECK` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/heapfeed.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_HEAP_COALESCE` | engine-specific: larp upstream's own rollback switch for its coalescing of small fed-heap writes before upload staging (larp-gpu heapfeed.rs, upstream 936, taken 2026-12-10); Mudskipper's fed heap (MUD_HEAP_FEED) stages no such small writes |
| `MUD_HEAP_FEED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/heapfeed.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_FEED_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/heapfeed.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_FIRST_LANE` | `LARP_HEAP_FIRST_LANE` | twin |
| `MUD_HEAP_FIRST_LANE_PIXEL` | - | hardware-only: MUD_HEAP_FIRST_LANE kept to pixel programs on RX 6000 (larp-amd 5d7f95f); larp's twin LARP_HEAP_FIRST_LANE (from upstream larp's AMD releases, 2026-12-10) only ever takes pixel programs, so larp needs no such switch |
| - | `LARP_HEAP_GAP` | engine-specific: the gap in bytes larp bridges between small fed-heap writes, 2048 by default as vodka (larp-gpu heapfeed.rs); Mudskipper's fed heap stages no such writes (2026-12-10) |
| `MUD_HEAP_NONUNIFORM` | `LARP_HEAP_NONUNIFORM` | twin |
| `MUD_HEAP_PASS_ASIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/aside.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_RECHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_HEAP_SHARD_COALESCE` | engine-specific: a submission coalesces the shards' small fed-heap writes into few copies, on unless 0 (larp-gpu heapfeed.rs, vodka 45c0aaf); larp only |
| `MUD_HEAP_SPREAD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_SYNC` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs, crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_SYNC_ASIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_SYNC_EARLY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_TEXTURES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_TEXTURES_ASIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/aside.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_TEXTURES_HANDED_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HEAP_TEXTURES_PIECE_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_HEAT_HAZE` | engine-specific: off strips heat haze in larp's translated shaders (larp-shader emit/postfx.rs, vodka); larp only (2026-12-10) |
| `MUD_HELD_LEVELS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HELPER_OWN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_HIDE_PIPELINE_BANNER` | engine-specific: larp's "compiling pipelines" banner hidden, off unless 1 (larp-gpu pipeline/make.rs, vodka 8c65543 |
| - | `LARP_HOSTED_SHARED` | engine-specific: a texture's host copy is looked at under a shared lock, on unless 0 (larp-gpu resource.rs, after vodka abd2817); larp only |
| - | `LARP_HOST_FLOAT` | hardware-only: NVIDIA shader float fast paths (FMax/FMin, med3, legacy_mul; larp main |
| `MUD_HOST_LOCK_CHILD` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_HOST_MAX_WAVE` | `LARP_HOST_MAX_WAVE` | twin |
| - | `LARP_HOST_NAME` | engine-specific: never ported (the plan's stop list; checked 2026-12-07) |
| - | `LARP_HOST_NVIDIA` | engine-specific: an override for larp's offline `larp translate` command only (apps/larp translate.rs; 2026-12-09) |
| - | `LARP_HOST_RAM_FLOOR_MB` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_HOST_RDNA` | - | hardware-only: AMD cards only (read in apps/mudskipper/src/translate.rs, crates/mudskipper-gpu/src/maker.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_HOST_WAVE` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/main.rs, apps/mudskipper/src/translate/host_wave.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_HUD_PLACEMENT` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_HUD_SCALE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_IDLE_BY_COMMIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_IMAGE_WATCH` | - | diagnostic |
| - | `LARP_IME_DETACH` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_IMPULSE_TRIGGERS` | engine-specific: an Xbox pad's trigger motors are driven through SDL, on unless 0 (larp-hle gameinput/sdl.rs, MiniXS c3edca5 after Boxon |
| `MUD_INDIRECT_BATCH` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/draw.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_BATCH_WIDE` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/indirect/batch.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_CARD_BUDGET` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_CLAMP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect/in_place.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_REST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_WIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs, crates/mudskipper-gpu/src/indirect/in_place.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_WIDE_INTEL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_WIDE_NVIDIA` | - | hardware-only: NVIDIA's path only (read in crates/mudskipper-gpu/src/indirect.rs, crates/mudskipper-gpu/src/maker.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_INDIRECT_WINDOW` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/draw.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_INFLATE` | engine-specific: larp inflates zlib streams with vendored libdeflate 1.27, zlib to go back to zlib-rs (larp-hle dstorage.rs, vodka); larp only (2026-12-10) |
| `MUD_INPLACE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/inplace.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INPLACE_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/inplace.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_INPLACE_PROBE` | - | diagnostic |
| `MUD_INPLACE_PROBE_MB` | - | diagnostic |
| `MUD_INPLACE_TELL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/inplace.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_INPUT_SCRIPT` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/gameinput/script.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_INPUT_SCRIPT_2` | diagnostic: a made-up variable of a larp-gpu manifest test (pipeline/manifest.rs; 2026-12-09) |
| `MUD_ISA_ALL` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/isa_tests.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ISA_ONLY` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/isa_tests.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_JOIN_BARRIERS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host/rec.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_JOIN_BARRIERS_MORE` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host/rec.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_JOIN_BORROW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_JOIN_CLAMP_BARRIERS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/indirect/batch.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_JOIN_COPIES` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_JOIN_LISTS` | - | diagnostic |
| `MUD_JOIN_PARTS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host/joints.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_JOIN_SEND` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KBM_AIRCRAFT_KINDS` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KBM_BICYCLE_KINDS` | `LARP_KBM_BICYCLE_KINDS` | twin |
| `MUD_KBM_CONTEXT` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KBM_PC` | - | engine-specific: read in Mudskipper (crates/mudskipper-core/src/names.rs, crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KBM_PEDAL_MS` | `LARP_KBM_PEDAL_MS` | twin |
| - | `LARP_KBM_SITUATIONS` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/gameinput/situations.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KBM_STEER_MS` | `LARP_KBM_STEER_MS` | twin |
| `MUD_KBM_TAPS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-hle/src/modules/gameinput/taps.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_KEEP_AWAKE` | engine-specific: keeps the display and system awake while larp runs the title (apps/larp run.rs, vodka |
| - | `LARP_KEEP_DRAWN_PIPELINES` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_KEEP_FREED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_KEEP_GRAPHICS_PIPELINES` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_KEEP_LENT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_LEVELS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_MOVED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_MOVED_CHECKED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_MOVED_HELD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_OTHER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_OTHER_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_KEEP_PIPELINES` | counterpart: none needed; Mudskipper never lets a made pipeline go (S2.5, docs/pipelines.md; checked 2026-12-06; larp keeps them all by default only with 64 GB of memory since 2026-12-08) |
| `MUD_KEEP_SHOWN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_SHOWN_FULL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_SIZED_CHECKED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_SNAPSHOTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_SNAPSHOTS_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEEP_VIEWS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_KEEP_WORLD_LOAD` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_KEPT` | diagnostic: a sample name in the switch registry test, no switch (larp-core tests/switch_registry.rs, upstream larp |
| - | `LARP_KEPT_CHECK` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/mips.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEPT_ESTIMATE` | - | diagnostic |
| - | `LARP_KEPT_MIPS_CEILING` | hardware-only: larp's own store of unused mip levels (larp-gpu mips.rs); Mudskipper keeps none (larp upstream |
| - | `LARP_KEPT_MIPS_MB` | hardware-only: larp's own store of unused mip levels (larp-gpu mips.rs); Mudskipper keeps none, so there is nothing to bound (larp upstream |
| - | `LARP_KEYBOARD_DRIVING` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/gameinput/mouse.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KEYS` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_KNOWN_HOLES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_ANYTIME` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_BESIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_ECHO` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_HELPER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_SKIP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_TAKEN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_TELL_FIRST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAND_THREADS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LANE_CORE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/cores.rs, crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LANE_PRIORITY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/cores.rs, crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LANGUAGE` | `LARP_LANGUAGE` | twin |
| `MUD_LARP_AMD_DIR` | - | engine-specific: build switch naming the AMD larp package folder, read in apps/mudskipper/build.rs (2026-12-11) |
| `MUD_LARP_AMD_EXE` | - | counterpart: the launcher (both engines) |
| `MUD_LARP_AMD_OFFICIAL` | - | engine-specific: build switch packing larp AMD's own larp.exe in place of our build, read in apps/mudskipper/build.rs (2026-12-11) |
| `MUD_LARP_AMD_PACK` | - | engine-specific: build switch for the AMD larp pack, read in apps/mudskipper/build.rs; the engines have no switch of that name (2026-12-11) |
| `MUD_LARP_EXE` | - | counterpart: the launcher (both engines) |
| `MUD_LARP_PACK` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/build.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LARP_PRELOAD` | - | counterpart: the launcher (both engines) |
| `MUD_LARP_SMALL_CARD` | - | counterpart: the launcher (both engines) |
| `MUD_LARP_STREAM_BUDGET` | - | counterpart: the launcher (both engines) |
| `MUD_LASER_DEPTH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LATER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LATE_COUNTS` | - | diagnostic |
| `MUD_LATE_NOTES_FIX` | - | diagnostic |
| - | `LARP_LATE_READ_UNDO` | engine-specific: a late texture read's upload bytes are uncounted when its memory is released meanwhile, on unless 0 (larp-gpu, larpcity |
| `MUD_LATE_WAIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LATE_WAITS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/frame.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LATE_WAIT_LISTS` | - | diagnostic |
| `MUD_LATE_WAIT_WRITES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAUNCHER_SET` | - | engine-specific: the Mudskipper launcher's list of the settings it chose, read by Mudskipper's F1 menu; larp's menu needs none (2026-12-07) |
| `MUD_LAUNCHER_SHOTS` | - | counterpart: the launcher (both engines) |
| `MUD_LAZY_COMPARE_MB` | - | diagnostic |
| `MUD_LAZY_PRELUDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LAZY_TEXTURES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LDS_BOUNDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/shader_cache.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LDS_FIRST_INIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/shader_cache.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LDS_FLAGS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LDS_FRONT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LEAVE_OUT` | `LARP_LEAVE_OUT` | twin |
| `MUD_LEGACY_MUL` | `LARP_LEGACY_MUL` | twin |
| `MUD_LEGACY_PROOFS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LEGACY_RANGES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LENT_HEAP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LETTERBOX_WINDOW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/letterbox.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LEVELS_MIDWAY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LEVELS_MIN_KB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/tiles.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LEVELS_ON_DEMAND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/tiles.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LIBRARY_HANDLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/library.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LIBRARY_LOCK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/library.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LIBRARY_MAP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/library.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LIBRARY_SAVE_IDLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LIBRARY_STORE_LATER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/library.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LIBRARY_TRIM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/library.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_AIR` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_ALPHA` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_ASIDE` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_CHROMA_SCRUB` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_HOLD` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_ONCE` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_RT` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_SHADE` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LIGHT_AMBIENT_SPECULAR` | counterpart: MUD_REFLECT_STANDIN: with ray tracing off, reflections take the stand-in's light along the reflected direction instead of the sky's (light.rs; the plan's Appendix C, item C4, checked 2026-12-07) |
| - | `LARP_LIGHT_AMBIENT_SPECULAR_BOUND` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/light.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LIGHT_PROBE` | - | diagnostic |
| `MUD_LIGHT_PROBE_LUX` | - | diagnostic |
| - | `LARP_LIGHT_PROBE_NEUTRAL` | diagnostic |
| `MUD_LIGHT_REFRESH` | `LARP_LIGHT_REFRESH` | twin |
| `MUD_LINGER_BY_CARD` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) keeps what the title let go until every queue ran the work on its line, not for 3 presents, on by default (2026-12-08, replaced textures piled up in a loading screen at 0.4 fps) |
| - | `LARP_LIST_BENCH_DIR` | diagnostic |
| - | `LARP_LIST_BENCH_MODE` | diagnostic |
| `MUD_LIST_HOLDS` | - | diagnostic |
| `MUD_LIST_OTHER` | - | diagnostic |
| `MUD_LIST_POOL` | - | diagnostic |
| `MUD_LIST_PRIORITY` | - | diagnostic |
| `MUD_LIST_REUSE` | - | counterpart: LARP_OPT_LIST_REUSE (host.rs reset_again names it; S5, checked 2026-12-06) |
| `MUD_LIST_SLOTS` | - | diagnostic |
| - | `LARP_LIST_TOUCHED` | engine-specific: a list's reset empties only the locks its recording took, on unless 0 (larp-gpu host.rs, after vodka 45c0aaf); larp only |
| `MUD_LIST_VIEWS` | - | diagnostic |
| `MUD_LIST_VIEWS_OWNED` | - | diagnostic |
| `MUD_LIVE_UPSCALER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/upscale_live.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LMB_MELEE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_LOD_SCALE` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/lod_scale.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_LOG` | `LARP_LOG` | twin |
| `MUD_LOG_FILE` | `LARP_LOG_FILE` | twin |
| `MUD_LONGEST_FIRST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_LOOP_REPORT` | diagnostic |
| `MUD_LOW4G_CUSHION` | - | engine-specific: address space below 4 GiB kept for the title's 32-bit reservations in Mudskipper's xmem before the host device is made, AMD cards by default (larp-amd 29f5236); larp's own xmem has its own handling (2026-12-07) |
| `MUD_MADE_PADDED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_MAKE_FROM_FAST` | engine-specific: a draw's look at a made descriptor slot takes no stripe lock (larp-gpu descriptor/host.rs, vodka); larp only (2026-12-10) |
| `MUD_MAPPED_BY_PAGE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MAPPED_BY_VIEWS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MAPPED_CACHE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MAP_DRAG_INVERT` | `LARP_MAP_DRAG_INVERT` | twin |
| `MUD_MAP_DRAG_SENS` | `LARP_MAP_DRAG_SENS` | twin |
| `MUD_MAP_LEAN` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MAP_MOUSE` | `LARP_MAP_MOUSE` | twin |
| `MUD_MAP_RUNS` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MAP_SAME` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MAP_THREADS` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MAP_WHEEL_INVERT` | `LARP_MAP_WHEEL_INVERT` | twin |
| `MUD_MEMORY_CARD_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MEMORY_CARD_SHARE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MEMORY_CATEGORIES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/copystat.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MEMORY_DUMP` | - | diagnostic |
| `MUD_MEMORY_EVERY_MS` | `LARP_MEMORY_EVERY_MS` | twin |
| `MUD_MEMORY_MAP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/copystat.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_MEMORY_ORPHANS` | diagnostic |
| `MUD_MEMORY_SWEEP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/memory.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MEMO_ROOM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MEMO_ROOMS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MENU` | - | counterpart: larp's F1 menu has been the shared menu since UI-1 (its painter and rows are mudskipper-menu's); Mudskipper's is on it by default since 2026-12-07 (one menu for both engines, the user's word), MUD_MENU=old brings back the egui menu (plan UI-5) |
| `MUD_MENU_LARGE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MENU_LAUNCHER_FREE` | - | engine-specific: the shared menu's rows the Mudskipper launcher chose stay free in Mudskipper's menu; larp's launcher and menu hold no rows by their start settings (2026-12-07) |
| `MUD_MENU_SHOT` | - | diagnostic: a test writes the shared menu's picture, as larp's LARP_MENU_SHOT (2026-12-07) |
| - | `LARP_MENU_VARS` | counterpart: Mudskipper's menu shows the variable names with its Advanced details row (kept in overlay.txt as menu_advanced; 2026-12-07, plan UI-7) |
| `MUD_MESH_COUNTS_AT_END` | - | diagnostic |
| `MUD_MESH_COUNTS_SHARED` | - | diagnostic |
| - | `LARP_MESH_EDGE_FLAGS` | engine-specific: read in larp's shader translator (nvidia/larp/crates/larp-shader/src/emit/mod.rs, nvidia/larp/crates/larp-shader/src/lib.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MESH_LDS_WHOLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MESH_ONE_DIM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/indirect.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MESH_OUTPUT_STRICT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MESH_QUAD_OPS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/maker.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MESH_REAL_COUNTS` | - | diagnostic |
| `MUD_MESH_RECORD_FIX` | - | diagnostic |
| `MUD_MESH_SPLIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/shader_cache.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MESH_TEST` | - | diagnostic |
| - | `LARP_METER_TEST_ALONE` | diagnostic |
| - | `LARP_METER_TEST_UNCREATED_CHILD` | diagnostic |
| `MUD_METER_THREAD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_MFG_UNLOCKER` | hardware-only: the RTX 30/40 multi-frame-generation unlocker; never ported (plan rule 7, V-3; checked 2026-12-07) |
| - | `LARP_MFG_UNLOCKER_DLL` | hardware-only: the RTX 30/40 multi-frame-generation unlocker; never ported (plan rule 7, V-3; checked 2026-12-07) |
| - | `LARP_MIMALLOC_TUNE` | engine-specific: larp's mimalloc gives freed pages back sooner and commits on demand, on unless 0 (apps/larp main.rs, MiniXS 179d80e); larp's allocator only |
| - | `LARP_MIPS_WAVES` | engine-specific: larp's mips_send batches the barriers of a run of copies (larp-gpu texture.rs, vodka); larp only (2026-12-10) |
| `MUD_MIP_BIAS` | `LARP_MIP_BIAS` | twin |
| `MUD_MIRROR_CACHE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_MMCSS_RELAY` | engine-specific: larp's relay and lander threads raised by processor count (vodka 7bb2154, a89d025, f57e5a4); Mudskipper has no such threads (2026-12-10) |
| - | `LARP_MOUSE_CAMERA` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/mousehook.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_MOUSE_CAMERA_SENS` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/mousehook.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MOUSE_CLICK_LOCK` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MOUSE_CURVE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MOUSE_DEADZONE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MOUSE_DEVICE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MOUSE_INVERT_Y` | `LARP_MOUSE_INVERT_Y` | twin |
| `MUD_MOUSE_RAW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-hle/src/mousehook.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_MOUSE_RAW_THREAD` | engine-specific: raw mouse input read on a thread of its own, on with an NVIDIA card (larp-hle gameinput/mouse.rs, vodka 79a6612, 2026-12-11); larp only |
| `MUD_MOUSE_SENS` | `LARP_MOUSE_SENS` | twin |
| `MUD_MOUSE_SMOOTH` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MOVED_LEVELS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_MOVE_CACHED_TWINS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_MVFG_OFF` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/mvfg.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_NAME_OBJECTS` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_NATIVE_OUTPUT` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_NATIVE_REPLACE` | hardware-only: vodka's eight own compute replacements, on NVIDIA cards only (larp-gpu shader_replace.rs, vodka 5ffa8f6 and others, 2026-12-10) |
| - | `LARP_NATIVE_SIZE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_NEUTRAL_KINDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_NONCOHERENT_NO_BACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/nv/noncoherent.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_NONE_SUCH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ab.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_NOTE_BUFFERS` | diagnostic |
| `MUD_NO_ADVISOR` | `LARP_NO_ADVISOR` | twin |
| `MUD_NO_AUTO_CENTER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_NO_LIVE_QUADS` | engine-specific: read in larp's shader translator (nvidia/larp/crates/larp-shader/src/emit/mod.rs, from upstream larp's AMD releases, release/amd-v1.3.1, 2026-12-10): on an AMD card under Windows a pixel program's killed lanes leave at the kill (device removals 0x887A0006, upstream issues 353 and 430); Mudskipper's translator has no such form of a kill |
| - | `LARP_NO_MODS` | engine-specific: read in larp (nvidia/larp/apps/larp/src/mods.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_NO_TEARING` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_NULL_COPY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_NULL_RELEASED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_NVIDIA_SHADOW_REPLACE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_NV_COMPILER_PRIO` | hardware-only: the priority LARP_THROTTLE_NV_COMPILER uses (vodka 9ac7af7); NVIDIA cards only (2026-12-10) |
| `MUD_NV_DARNER_AMBIENT` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_AIR` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_ALPHA` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_ASIDE` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_CHROMA_SCRUB` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_HOLD` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_ONCE` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_RT` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_SHADE` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_SPECULAR` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_AMBIENT_SPECULAR_BOUND` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DARNER_PROBE_NEUTRAL` | - | diagnostic |
| `MUD_NV_DLSSG` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DLSSG_MVEC` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_DLSS_LOG` | - | diagnostic |
| `MUD_NV_DLSS_PRESET` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_ENGINE` | - | counterpart: the launcher (both engines) |
| `MUD_NV_FAST` | - | counterpart: the launcher (both engines) |
| `MUD_NV_LAZY_COMPARE_MB` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_LAZY_HOT` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_LAZY_SWEEP` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_LEAVE_OUT` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_LIBRARY_STATIC_SAMPLERS` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_LIGHTING` | - | hardware-only: NVIDIA's path only (read in crates/mudskipper-gpu/src/maker.rs, crates/mudskipper-gpu/src/nv/darner_light/mod.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_NV_NAN_SCRUB` | - | hardware-only: NVIDIA's path only (read in crates/mudskipper-shader/src/emit/nv_nan_scrub.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_NV_NGX` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_NONCOHERENT_NO_BACK` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_RDNA_FLOAT` | - | hardware-only: NVIDIA's path only (read in crates/mudskipper-shader/src/emit/lower.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_NV_SAMPLER_ORDER` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_SHADOW_LIFT` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_WC_NO_BACK` | - | hardware-only: NVIDIA's path only (read in crates/mudskipper-gpu/src/maker.rs, crates/mudskipper-gpu/src/nv/wc_no_back.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_NV_WC_NO_BACK_MIN_BYTES` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_NV_WC_NO_BACK_MIN_KB` | - | hardware-only: Mudskipper's NVIDIA path, read only in mudskipper-gpu nv\ (an NVIDIA card plays larp unless MUD_NV_ENGINE=mudskipper; S0.3, checked 2026-12-06) |
| `MUD_ONE_CCD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/cores.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ONE_PAD` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/gameinput.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_ONE_QUEUE` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/queues.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_OPEN_ONE_VIEW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_OPT_COPY_BATCH` | counterpart: MUD_COPY_BATCH (S5, checked 2026-12-06) |
| - | `LARP_OPT_FEED_UNLOCKED` | engine-specific: title threads announce fed-heap writes through 8 shards, on unless 0 (larp-gpu heapfeed.rs, larpcity |
| - | `LARP_OPT_FENCE_WAIT` | engine-specific: larp's native wait for the title's fences (apps/larp hooks.rs, perf_flags.rs), from larp main; NVIDIA only, AMD engine left alone (2026-12-09) |
| - | `LARP_OPT_LIST_REUSE` | counterpart: MUD_LIST_REUSE (S5, checked 2026-12-06) |
| - | `LARP_OPT_RELEASE_HELD` | counterpart: MUD_RELEASE_NO_WAIT (S5, checked 2026-12-06) |
| - | `LARP_OPT_SKIP_UNTOUCHED_LISTS` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_OPT_VIEW_MIRROR` | counterpart: MUD_VIEW_MIRROR (S5, checked 2026-12-06) |
| - | `LARP_OPUS` | engine-specific: larp decodes Opus with vendored libopus 1.5.2, pure to go back to opus-pure (larp-hle apu.rs, vodka); larp only (2026-12-10) |
| - | `LARP_OPUS_SRC` | diagnostic: a build-script path to libopus' sources for larp-opus, the vendored copy by default (crates/larp-opus build.rs, 2026-12-10) |
| `MUD_OUR_LIGHT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient/gi.rs, crates/mudskipper-gpu/src/live.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_OUR_LIGHT_EVERY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient/front.rs, crates/mudskipper-gpu/src/live.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_OUR_LIGHT_FAST_TRACE` | - | diagnostic |
| `MUD_OUR_LIGHT_FLOOR` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_OUR_LIGHT_GLOW_CAP` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_OUR_LIGHT_SKY` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_OUR_LIGHT_SOFT_GLOW` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_OUR_LIGHT_THICK_FAR` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_OUR_LIGHT_TURN` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_OUR_LIGHT_WIDE_NORMALS` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_OUTPUT` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, apps/mudskipper/src/launcher/window.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_OVERLAY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_OVERLAY_SCALE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_OVERLAY_SHOTS` | - | diagnostic |
| - | `LARP_OWNERLESS_VIEWS` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PACK_COPIES` | hardware-only: larp packs small host copies four to a heap on an AMD card under a 10 GB budget (larp-gpu copyheaps.rs, upstream larp |
| - | `LARP_PAD_EFFECTS_LOG` | diagnostic |
| `MUD_PAD_SECONDS` | `LARP_PAD_SECONDS` | twin |
| `MUD_PAGER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/cardcache.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PAGER_CARD_CACHE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/cardcache.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PAGE_PARTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PAGE_WRITES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PAIRS` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/translate.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PANEL` | - | counterpart: LARP_PERF_OVERLAY, the performance panel shown from the start (both menus have the start row since UI-7, 2026-12-07) |
| - | `LARP_PANEL_COLOR` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PANEL_CORNER` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PANEL_OPACITY` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PANEL_PICTURES` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PANEL_SCALE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PANEL_SMALL_DETAIL` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_PARTICLE_DEPTH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PARTLY_LOOK_FRAMES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PATCH_CLZERO` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/console_insn.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PATCH_INSERTQ` | `LARP_PATCH_INSERTQ` | twin |
| `MUD_PATCH_WAITS` | `LARP_PATCH_WAITS` | twin |
| `MUD_PC_CHECKS` | - | counterpart: the launcher (both engines) |
| `MUD_PC_DXC` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/host.rs, crates/mudskipper-shader/src/emit/diff_tests.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PERF_OVERLAY` | counterpart: MUD_PANEL, the performance panel shown from the start (larp F9, Mudskipper F3; both menus have the start row since UI-7, 2026-12-07) |
| `MUD_PICKED_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/picked.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PICKED_WRITES` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PIPELINES_EARLY` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) makes host pipelines ahead of first draw on two background threads, on by default (2026-12-08 rebuild); Larp makes its pipelines its own way |
| `MUD_PIPELINE_BLOBS` | `LARP_PIPELINE_BLOBS` | twin |
| - | `LARP_PIPELINE_BLOBS_MEMORY_MB` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PIPELINE_BLOB_QUEUE_MB` | engine-specific: the bound on pipeline blobs waiting for larp's writer thread, 256 by default (larp-gpu pipeline/blobs.rs, vodka PR 153); larp only |
| `MUD_PIPELINE_BOOK` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/pipeline/known.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PIPELINE_CACHED_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/library.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PIPELINE_CACHE_DIR` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_PIPELINE_COMMIT_WAIT` | engine-specific: larp's pipeline workers past two wait while Windows commit headroom is low (larp-gpu pipeline/make.rs, vodka 5120b1b, |
| `MUD_PIPELINE_CRASHED_NO_WAIT` | - | counterpart: larp's `make` (larp-gpu pipeline/make.rs) tests the crashed-or-hung list first and is run on the title's thread when no worker has the pipeline, so a listed one is left out at once there by default (Round 5 R5-1.5, 2026-12-07) |
| `MUD_PIPELINE_DRAWN` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) keeps a book of the title pipelines draws used (pipelines-amd/drawn.txt) and makes those at creation the next run, on by default (2026-12-08 rebuild, stage 7); the old engine's early list is its own |
| `MUD_PIPELINE_FILES` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) keeps each host pipeline's compiled form in a file of its own, checked against the card and driver before use, on by default (2026-12-08 rebuild, stage 7); the old engine has its library and MUD_PIPELINE_BLOBS |
| - | `LARP_PIPELINE_HOLD_PRIORITY` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_PIPELINE_LOWEST` | `LARP_PIPELINE_LOWEST` | twin |
| `MUD_PIPELINE_MAKE_HERE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PIPELINE_NO_DROP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PIPELINE_SLOW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PIPELINE_WAIT_MOST_S` | `LARP_PIPELINE_WAIT_MOST_S` | twin |
| `MUD_PIPELINE_WAIT_MS` | `LARP_PIPELINE_WAIT_MS` | twin |
| `MUD_PIPELINE_WAIT_SHARED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PIPELINE_WORKERS` | `LARP_PIPELINE_WORKERS` | twin |
| - | `LARP_PIX` | diagnostic |
| - | `LARP_PIX_MARKERS` | diagnostic |
| `MUD_PLACED_FILLER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_IN_PLACE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/place.rs, crates/mudskipper-gpu/src/host/upcheck.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_ORDER` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host/card_steps.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_OTHERS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/place.rs, crates/mudskipper-gpu/src/host/upcheck.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_QUICK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_READERS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/place.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_REPLACE` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) lets a texture placed in title memory go when one of another shape is made over that memory (streaming reuses its pools without freeing), on by default (2026-12-08, the loading screen filled the card with 53,676 textures) |
| `MUD_PLACED_SHARDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_STEPS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/place.rs, crates/mudskipper-gpu/src/host/upcheck.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLACED_THROUGH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/place.rs, crates/mudskipper-gpu/src/host/upcheck.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PLACE_MOVE` | engine-specific: moves mirrored title buffers that fell back to system memory into card memory when there is room, off by default (larp-gpu cardmem/placeline.rs, GIMZZY by way of vodka 64253c8); larp only |
| - | `LARP_PLACE_RESERVE` | engine-specific: the small placed copies' budget is reserved in one atomic step, on unless 0 (larp-gpu cardmem.rs, larp-amd pull request 727); larp only |
| `MUD_PLANES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/compose.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLANE_NOW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLAN_AHEAD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PLAY_COMPILE` | `LARP_PLAY_COMPILE` | twin |
| `MUD_POKE` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/run.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_POOL_BLOCK_MB` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/pool.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_POOL_EVACUATE` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_POOL_FULLEST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pool.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_POOL_REPACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_POOL_RIPENER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pool.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_POOL_SMALL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pool.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_POP_ALL` | `LARP_POP_ALL` | twin |
| `MUD_POP_FOLDER` | `LARP_POP_FOLDER` | twin |
| `MUD_POP_WATCH` | `LARP_POP_WATCH` | twin |
| `MUD_PORT_CBV` | - | engine-specific: read in Mudskipper's shader translator (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-shader/src/emit/shader.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_CBV_PLACE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port_cbv.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_CBV_TABLES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port_cbv.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_CONSTANTS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/maker.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_DESCRIPTORS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/port_descriptors.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_DESCRIPTORS_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port_descriptors.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_DESCRIPTORS_EVERY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port_descriptors.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_GUARD` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_GUARD_PLAN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_JOURNAL` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/port_journal.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/maker.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_AT_SUBMIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_BACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_EXACT_WORDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_FILLS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_PARTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_PREFIX_COPIED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_PRIVATE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PORT_TWIN_WHOLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/port/twin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PRECISE_BARRIERS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/list/groups.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PRELOAD` | engine-specific: read in larp (apps/mudskipper/src/launcher/larp.rs, nvidia/larp/apps/larp/src/run.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PRELOADX` | diagnostic |
| `MUD_PRELOAD_ALL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PRELOAD_CPU` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PRELOAD_FLUSH_S` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PRELOAD_RDNA4_CAP` | hardware-only: at most 4 pipeline workers on an RX 9000 card under native Windows unless set (larp-gpu pipeline/make.rs, MiniXS e7a8ae4, c7ae275; amdxc64 compiler crashes, 2026-12-11); AMD cards only |
| - | `LARP_PRELOAD_THREADS` | engine-specific: read in larp's GPU host (apps/mudskipper/src/launcher/larp.rs, nvidia/larp/crates/larp-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PRELUDE_FOLD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PRELUDE_POOL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/preludes.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PREPLAY_SYSTEM` | - | counterpart: the launcher (both engines) |
| `MUD_PRESENT_ALONE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_PRIORITY_BOOST` | engine-specific: Windows' wake boosts stay on when the title turns them off (larp-hle placement.rs, vodka); larp only (2026-12-10) |
| `MUD_PROBE` | - | diagnostic |
| `MUD_PROCESS_PRIORITY` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/runtime.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_PROFILE` | - | diagnostic |
| `MUD_PROMPTS` | `LARP_PROMPTS` | twin |
| - | `LARP_QUAD_PREWARM` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_QUAD_VARIANT_WAIT` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_QUERY_EARLY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_QUEUE_SUSPEND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_QUEUE_WAIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_QUICK_CLEAN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_QUICK_FIND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_QUICK_MIRROR` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_QUIET_COUNTERS` | - | counterpart: larp counts the title's draws and dispatches only in diagnostics builds (larp-gpu list.rs count_draw; A7f, checked 2026-12-06) |
| `MUD_RAIN_FOG_FIX` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/rainrange.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RAM_NOTE` | - | diagnostic |
| `MUD_RAM_TIER` | - | counterpart: the launcher (both engines) |
| `MUD_RAW_VIEWS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RDNA_FLOAT` | - | hardware-only: AMD cards only (read in crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-shader/src/emit/mod.rs; by rule, 2026-12-07, S0.3b) |
| `MUD_READBACK_EVENTS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_READS_WATCH` | - | diagnostic |
| `MUD_READY_ONCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_READ_BACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_READ_BACK_POOL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_READ_BACK_WORK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REC` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/flashrec.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RECENT_FIND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RECHECK_ALWAYS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RECHECK_SOON` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RECORD` | `LARP_RECORD` | twin |
| `MUD_RECORD_ALWAYS` | - | diagnostic |
| `MUD_RECORD_AT` | - | diagnostic |
| - | `LARP_RECORD_BACKLOG_MB` | diagnostic |
| - | `LARP_RECORD_CHUNK_MB` | diagnostic |
| - | `LARP_RECORD_CONSTANTS` | diagnostic |
| - | `LARP_RECORD_COPIES` | diagnostic |
| - | `LARP_RECORD_CROP` | diagnostic |
| - | `LARP_RECORD_DEPTH` | diagnostic |
| - | `LARP_RECORD_FIRST` | diagnostic |
| - | `LARP_RECORD_FLASH` | diagnostic |
| `MUD_RECORD_FRAMES` | - | diagnostic |
| - | `LARP_RECORD_POOL_MB` | diagnostic |
| - | `LARP_RECORD_RING_MB` | diagnostic |
| `MUD_RECORD_TAILS` | - | diagnostic |
| `MUD_RECORD_THREADS` | - | counterpart: LARP_SUBRENDER_WORKERS, more recording threads than the title's build has (S5, checked 2026-12-06) |
| - | `LARP_RECORD_TOGGLE_GB` | diagnostic |
| - | `LARP_RECT_STRIP` | engine-specific: rectangle lists drawn as a geometry shader strip, on unless 0 (larp-shader emit/rect.rs, vodka 513dffb, 2026-12-10); larp's translator only |
| `MUD_REC_AUTO` | - | diagnostic |
| `MUD_REC_FOLDER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/flashrec.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REC_GB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/flashrec.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REC_HZB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/flashrec.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REC_PICTURES` | `LARP_REC_PICTURES` | twin |
| `MUD_REC_PICTURES_BETWEEN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/pictures.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REC_PICTURES_EVERY` | `LARP_REC_PICTURES_EVERY` | twin |
| `MUD_REC_PICTURES_EXPOSURE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/pictures.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REC_PICTURES_GB` | `LARP_REC_PICTURES_GB` | twin |
| `MUD_REC_WIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/flashrec.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_BELOW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_GLASS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_INDOOR_SKY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_RAYMISS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_RAYMISS_ROOM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_ROOM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_SKYLIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_SSR_ONLY` | - | engine-specific: Mudskipper's own ray tracing (the AMD engine) leaves its reflections' trace out in the translation (crates/mudskipper-shader/src/emit/mod.rs); larp traces reflections with its own RT on NVIDIA (2026-12-07) |
| `MUD_REFLECT_STANDIN` | - | counterpart: LARP_LIGHT_AMBIENT_SPECULAR: with ray tracing off, each reflected pixel is bounded by the estimate's light from the reflected direction (ambient.rs; the plan's Appendix C, item C4, checked 2026-12-07) |
| `MUD_REFLECT_STANDIN_LEAST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_STANDIN_MOST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_WATER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ambient.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFLECT_WATER_EDGES` | - | hardware-only: the lighting stand-in's fix for the AMD engine only (the user's word, 2026-12-07); larp, NVIDIA's engine, has no such stand-in: water reflections' edges at night (rainbow shimmer) |
| `MUD_REFLEX` | `LARP_REFLEX` | twin |
| - | `LARP_REFLEX_SLEEP` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_REFLEX_WITH_XEFG` | hardware-only: NVIDIA Reflex stays on while Intel XeSS frame generation runs, off unless 1 (larp-gpu reflex.rs, vodka 79a6612 |
| `MUD_REFRESH_AHEAD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFRESH_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REFRESH_FRONT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REF_PS` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REF_VS` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REGROW_BY_ROOM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RELAUNCHED_FROM` | `LARP_RELAUNCHED_FROM` | twin |
| `MUD_RELAY` | - | engine-specific: read in Mudskipper (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-core/src/names.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RELAY_COPY` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_RELEASED_SLOTS` | engine-specific: descriptor slots that still show a released render target are made null after 2 s, on unless 0 (larp-gpu descriptor.rs, larp-amd pull request 726); larp only |
| `MUD_RELEASE_NO_WAIT` | - | counterpart: LARP_OPT_RELEASE_HELD (queue.rs release_held_quick names it; S5, checked 2026-12-06) |
| `MUD_RENDER_SCALE` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/resolution.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REORDERED_GUARDS` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_REPLACE_FALLBACK` | engine-specific: a pipeline refused with a replacement shader in it is made once more from the translation, on unless 0 (larp-gpu pipeline/host.rs, vodka 490597c); larp only |
| `MUD_REPLAY_GBV` | - | diagnostic |
| `MUD_REPLAY_MERGE_QUIET` | - | diagnostic |
| `MUD_REPLAY_MOVED_TWINS` | - | diagnostic |
| `MUD_REPLAY_PEEK` | - | diagnostic |
| `MUD_REPLAY_RAW_VIEWS` | - | diagnostic |
| `MUD_REPLAY_TWIN_SLOT` | - | diagnostic |
| `MUD_RESERVE_MB` | - | engine-specific: read in Mudskipper (crates/mudskipper-core/src/last_words.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RESIDENCY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/residency.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_RESIDENCY_ALIAS_POOL` | engine-specific: residency priority of larp's alias pool heap (larp-gpu residency.rs, the release candidate); NVIDIA only, AMD engine left alone (2026-12-09) |
| `MUD_RESIDENCY_LIMITED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/residency.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_RESIDENCY_PRIORITY` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_RESOLUTION` | engine-specific: read in larp (apps/mudskipper/src/launcher/larp.rs, apps/mudskipper/src/launcher/window.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_RESOLUTION_ANY` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/settings.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RETRANSLATE_KEPT` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/replay.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_REUPLOAD_WHEN_FULL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_REUSE_MARKS` | engine-specific: a submission group with no list left takes the fence mark before it, on unless 0 (larp-gpu host.rs, vodka 7a943dd); larp only |
| `MUD_RIPE_BLOCKS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pool.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ROOM_HOLES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_ROOT_CONSTANTS_FIRST` | engine-specific: larp upstream's own A/B switch for its AMD root signatures, every stage's user-data constants ahead of the root views (larp-gpu pipeline/host.rs, upstream 5401, taken 2026-12-10); on AMD cards only, and Mudskipper's AMD engine builds its root signatures its own way |
| - | `LARP_ROOT_DENY_UNUSED` | engine-specific: larp upstream's own A/B switch for its AMD root signatures, root access denied to the graphics stages a pipeline does not run (larp-gpu pipeline/host.rs, upstream 5401, taken 2026-12-10); on AMD cards only, and Mudskipper's AMD engine builds its root signatures its own way |
| `MUD_ROOT_SIZES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/rootsize.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ROOT_SRV_DIRECT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ROOT_UAV_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ROOT_VIEW_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_RT` | engine-specific: read in larp (apps/mudskipper/src/launcher/larp.rs, apps/mudskipper/src/launcher/window.rs and 3 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RT_BOOK_TESTS` | - | diagnostic |
| - | `LARP_RT_COUNTS` | diagnostic: a build-time variable of larp's build script that keeps the RaytraceVBuffer counters in its replacements (apps/larp build.rs, vodka d582f18, 2026-12-10) |
| - | `LARP_RT_FAST_TRACE` | engine-specific: larp builds top-level ray-tracing structures for fast tracing, top levels only by default (larp-gpu rt.rs, vodka with its fix 66, f12cd37); larp only |
| `MUD_RT_HOST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/rt/bind/tests.rs and 4 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RT_KNOWN_DIR` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/rt/titles.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RT_LIFT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/rt/lift.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_RT_LIVE_SLAB` | engine-specific: larp keeps the live bottom-level table in a slab the card reads, on unless 0 (larp-gpu rt.rs, larpcity |
| `MUD_RT_POSITIONS_MB` | `LARP_RT_POSITIONS_MB` | twin |
| `MUD_RT_REPLACE_BUILT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/rt/contract/tests.rs, crates/mudskipper-gpu/src/rt/replace.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RT_REPLACE_DIR` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/build.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RT_REPLACE_OTHERS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/rt/replace.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RT_REPLACE_SKIP` | - | test switch: names replacements of host ray tracing to leave out; larp has no such switch (host ray tracing on AMD only, 2026-12-07) |
| `MUD_RT_STAMPS` | - | diagnostic |
| `MUD_RT_STRUCTURE_MARK` | - | counterpart: larp-amd's SHIFT_STRUCTURE (commit 67fafdb), which larp-amd writes with no switch; larp in this tree has neither (host ray tracing on AMD only, 2026-12-07) |
| `MUD_RT_WALK_OFF` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_RT_WHOLE` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/sparse.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_RUN_GUARD` | `LARP_RUN_GUARD` | twin |
| - | `LARP_SAFECOPY_AVX2` | engine-specific: larp reads title memory in place of 64 bytes or more with a 128-byte AVX2 routine (larp-gpu safecopy.rs, vodka); larp's safe copy only (2026-12-10) |
| `MUD_SAFE_COPY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/safecopy.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SAME_CHECKED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SAME_RECORDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/titlewrite.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SAMPLER_ORDER` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/pipeline/static_samplers.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SAVE_BACKUP` | - | counterpart: the launcher (both engines) |
| `MUD_SAVE_CHILD` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xgamesave.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SAVE_OP` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xgamesave.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SAVE_RETRY` | engine-specific: a save's folder steps are retried on a sharing or lock error, on unless 0 (larp-hle xgamesave.rs, MiniXS b33d725); larp's save code only |
| `MUD_SAVE_STOP` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xgamesave.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SCISSOR_TEST` | - | diagnostic |
| - | `LARP_SCOPE_WHEEL_ZOOM` | engine-specific: the mouse wheel zooms a scoped rifle on foot, on unless 0 (also scroll_scope_zoom in controls.ini; larp-hle gameinput/scopezoom.rs, MiniXS c3edca5 from larpcity |
| `MUD_SCRATCH_POOL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SCREEN_WAIT_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SDL_PATH` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/gameinput/sdl.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SECTION_WINDOW` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SEND_AS_PREPARED` | engine-specific: larp sends a heavy title submission in groups as each is prepared (vodka 64253c8 by GIMZZY, 0208882, 9ac7af7), on unless 0; larp's host submission only (2026-12-10) |
| - | `LARP_SEND_AS_PREPARED_MIN_WEIGHT` | engine-specific: the weight below which LARP_SEND_AS_PREPARED leaves a call whole (vodka 9ac7af7); larp only (2026-12-10) |
| - | `LARP_SEND_AS_PREPARED_PARTS` | engine-specific: the most groups LARP_SEND_AS_PREPARED cuts a call into (vodka 9ac7af7); larp only (2026-12-10) |
| `MUD_SEND_BAR` | `LARP_SEND_BAR` | twin |
| `MUD_SEND_CHANGED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/refresh_tests.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SEND_OWN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/send.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SEND_PAIRS` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/cardsend.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SEND_STAGE` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host/send_stage.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SESSION_WATCH` | diagnostic: a once-a-minute line in larp's play.log with the frame rate and memory by pool (larp main; 2026-12-09) |
| `MUD_SETTINGS_STORE` | `LARP_SETTINGS_STORE` | twin |
| `MUD_SHADER_CENSUS` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/translate.rs, crates/mudskipper-shader/src/emit/bitcode/census.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SHADER_COSTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SHADER_FRESH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SHADER_INDEX_THREADS` | engine-specific: threads that hash the shader containers at the start, by default the logical processors up to 8 (larp-gpu pipeline/created.rs, vodka 6d08b4d after larpcity |
| `MUD_SHADER_KEY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SHADER_LOOP_LIMIT` | `LARP_SHADER_LOOP_LIMIT` | twin |
| - | `LARP_SHADER_NAMES` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/cardzones.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SHADER_OPT` | `LARP_SHADER_OPT` | twin |
| - | `LARP_SHADER_REPLACE` | engine-specific: read in larp's GPU host (apps/mudskipper/src/launcher/larp.rs, nvidia/larp/crates/larp-gpu/src/shader_replace.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SHADER_SAVE` | `LARP_SHADER_SAVE` | twin |
| `MUD_SHADER_SOURCE_HASH` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SHADER_SWITCHES` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/by_hash.rs, crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SHADOW_ATLAS` | engine-specific: the layout of larp's ray-traced local shadow atlas, packed by default, console for the old one (larp-gpu shader_replace.rs and seven replacement shaders, larpcity |
| - | `LARP_SHADOW_ATLAS_PACKED` | diagnostic: a build define of larp's replacement shaders for LARP_SHADOW_ATLAS, not an environment switch (apps/larp build.rs) |
| - | `LARP_SHAPE_TAGS` | engine-specific: placed views' shapes found by a hash tag, on unless 0 (larp-gpu descriptor.rs, vodka 8d16ed3, 43d60e8); larp only |
| `MUD_SHARING_AIM` | - | counterpart: the launcher (both engines) |
| `MUD_SHARPEN` | - | counterpart: LARP_SHARPENING (Mudskipper's is ported from larp's sharpen.rs; checked 2026-12-07) |
| - | `LARP_SHARPENING` | counterpart: MUD_SHARPEN (Mudskipper's is ported from larp's sharpen.rs; checked 2026-12-07) |
| - | `LARP_SHED_DXIL` | engine-specific: translations' host code is let go after the start and read back from the shader cache, off by default (larp-gpu pipeline.rs, MiniXS 179d80e); larp only |
| `MUD_SHOWN_STANDIN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SHOW_AFTER` | - | diagnostic |
| - | `LARP_SHOW_CURSOR` | engine-specific: the Windows cursor hidden over the game in front (larp-hle gameinput/mouse.rs, 2026-12-08, the user's word); NVIDIA only: the AMD engine is being rebuilt by another developer and is left alone (the user's word, 2026-12-08) |
| `MUD_SHOW_KNOWN` | - | diagnostic |
| `MUD_SHOW_NEW_LATER` | - | diagnostic |
| - | `LARP_SIM_STEP` | counterpart: MUD_FRAME_INTERVAL_MS (Mudskipper patches the same read of the title, its timers' shortest step, as part of it: mudskipper-loader frame_rate.rs Kind::SimRate; larp's uncapped left the step at 1/30 s, the game ran fast above 30 frames a second, the user's word 2026-12-08) |
| `MUD_SIZE_FROM_TABLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/shader.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SKIP_BINK` | `LARP_SKIP_BINK` | twin |
| `MUD_SKIP_BINK_FIRST` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/bink.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SKIP_BINK_S` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/bink.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SKIP_BINK_WIDTH` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/bink.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SKIP_CPU_CHECK` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/run.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SKIP_EMPTY_LISTS` | `LARP_SKIP_EMPTY_LISTS` | twin |
| - | `LARP_SKIP_GAME_TAA` | hardware-only: sets a field of the title's settings that only larp writes; Mudskipper gets the title's fields in the plan's UI-6 (larp upstream b76c36ced, 2026-12-07) |
| `MUD_SKIP_INTRO` | `LARP_SKIP_INTRO` | twin |
| `MUD_SKIP_PIPELINES` | `LARP_SKIP_PIPELINES` | twin |
| - | `LARP_SLFG_NO_CAMERA` | hardware-only: gives Streamline's DLSS frame generation no camera data, for testing (larp-gpu dlssfg.rs); NVIDIA only (2026-12-09) |
| `MUD_SLOT_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/book.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SLOT_HOLD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/slotfree.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SLOT_HOLDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SLOT_LINGER` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) keeps what a remade slot showed until lists in flight ran and lists hold every texture their slots show, on by default (2026-12-08 rebuild, stage 4); Larp holds resources its own way |
| `MUD_SLOT_RECHECK` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) checks made slots again once a frame when resources or memory change, on by default (2026-12-08 rebuild, stage 4); Larp mirrors slots its own way |
| `MUD_SLOT_RELEASE` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) gives slots that show a retired placed texture a null view and lets the texture go once the card ran the work queued, on by default (2026-12-08, stale slots held 29,000 textures and filled the card) |
| - | `LARP_SL_BUFFERS` | hardware-only: NVIDIA's DLSS and Streamline, on larp only (plan V-3: hidden on the other card maker; checked 2026-12-07) |
| - | `LARP_SL_STEP_DOWN` | hardware-only: larp's opt-in Streamline backend keeps a DLSS frame generation count it stepped down to (larp-gpu slfg.rs, vodka 9ce1d88); NVIDIA only |
| `MUD_SMALL_ASKS_ROOM` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SMALL_CARD` | engine-specific: read in larp's GPU host (apps/mudskipper/src/launcher/larp.rs, nvidia/larp/crates/larp-gpu/src/smallcard.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SMALL_CPU` | `LARP_SMALL_CPU` | twin |
| `MUD_SNAPSHOT_POOL` | - | diagnostic |
| `MUD_SNAP_PIECES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_AHEAD` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem/soft.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_BITS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/soft.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_EVERY_TIME` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/soft.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_GUARD_FREE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_GUARD_QUICK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_KNOWN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_PAGES` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, apps/mudskipper/src/launcher/window.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_QUIET` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_QUIET_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_TITLE_MAPS` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/modules/xmem/soft.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_TOLD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/soft.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SOFT_WRITE_PAGES` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/modules/xmem/soft.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SPANS_QUICK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SPARE_TRIM` | engine-specific: larp releases its idle spare card buffer heap on cards under 10 GiB (larp-gpu heaps.rs, vodka 4880fc4); larp only (2026-12-10) |
| `MUD_SPLIT_WAITS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SRGB_TARGET_VIEWS` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) makes targets of the sRGB families typeless so each target view writes in its own format, and views with no format use the title texture format, on by default (2026-12-08, the washed-out picture) |
| - | `LARP_SSR_PREPASS_WAVE_WIDE` | engine-specific: the screen-space reflections' two ray pre-passes run wave-wide on 32-lane cards, on unless 0 (larp-shader by_hash/whole.rs, larpcity forge TallTeezSteez 4579c98b, issue |
| `MUD_STACKS` | `LARP_STACKS` | twin |
| - | `LARP_STACKS_AT_KILL` | diagnostic |
| `MUD_STAGE_POOL_MB` | - | engine-specific: larp has no pool of staging blocks to cap (its uploads go through D3D12MA); SmokinDoinkV1's stage pool, plan C12, off until measured (2026-12-07) |
| `MUD_STAGING_RING` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) takes texture upload room from 32 MiB upload buffers used again, on by default (2026-12-08 rebuild, stage 8); the old engine's uploads are its own |
| `MUD_STALE_DRAW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watchdraw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STALE_DRAW_KB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watchdraw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STALE_TEXTURES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_STALL_S` | counterpart: MUD_HANG_DUMP (itself twinned with LARP_HANG_DUMP): no frame begun for 20 s by default, larp says what its threads wait for, Mudskipper writes a hang dump of every thread (R2-B1, checked 2026-12-06) |
| - | `LARP_STALL_STACKS_FIRST` | diagnostic: larp's stall report gives thread stacks at its first report (larp-gpu stall.rs, vodka |
| - | `LARP_STANDING_FAST` | engine-specific: a standing table list that owes nothing is placed without rework (larp-gpu host.rs, vodka); larp only (2026-12-10) |
| `MUD_STANDIN_LAND_US` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/texture/ahead.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STANDIN_OPAQUE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STANDIN_PICTURES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STARTUP_CARD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STARTUP_CARD_UNTIL_SHADERS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/panel.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_STATIC_SAMPLERS_ALL` | hardware-only: the title's two static samplers upstream's fixed order lacked are appended, so their pipelines keep one name between runs (larp-gpu pipeline/samplers.rs, larpcity |
| - | `LARP_STICK_DRAG_RANGE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_STORE_BESIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/titlewrite.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STREAMED_FINAL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/streamed.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_STREAMED_FINAL_CHECK` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/finals.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_STREAMLINE_DIR` | hardware-only: NVIDIA's DLSS and Streamline, on larp only (plan V-3: hidden on the other card maker; checked 2026-12-07) |
| - | `LARP_STREAMLINE_LOG` | diagnostic |
| - | `LARP_STREAMLINE_VERIFY` | diagnostic |
| - | `LARP_STREAM_NATIVE_POOL` | engine-specific: larp keeps the title's native stream pool and lowers only its category budgets (larp-gpu pager.rs, vodka); larp's pager only (2026-12-10) |
| `MUD_STREAM_NOTICE` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_STREAM_PRESSURE` | engine-specific: upstream larp |
| `MUD_STREAM_PRIORITY` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/xmem.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_STREAM_SMALL_KEEP` | engine-specific: streaming categories of 32 MiB or less keep their budget where a stream budget is lowered, on unless 0 (larp-gpu pager.rs, larp-amd; the blue map on 8 GB cards); larp only |
| - | `LARP_STRETCH` | engine-specific: larp's own (stretch to window, texture detail, DittoSR); nothing to port (plan V-3, checked 2026-12-07) |
| `MUD_STRICT_JOINS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_STRIDES_ON_CARD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs, crates/mudskipper-gpu/src/live.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SUBMIT_DEPTH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue/behind.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SUBMIT_FRAMES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/queue/behind.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SUBMIT_PREP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/prep.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SUBMIT_PREP_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/prep.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SUBMIT_PREP_THREADS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/prep.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SUBRENDER_WORKERS` | counterpart: MUD_RECORD_THREADS (S5, checked 2026-12-06) |
| - | `LARP_SWAP_BUFFERS` | engine-specific: larp's swap-chain buffer count, 3 while frame generation is asked for, else 2 (larp-gpu host.rs, larp-amd pull request 384); larp only |
| `MUD_SWEEP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SWEEP_ASIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SWEEP_BEHIND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SWEEP_FIRST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/aside.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SWEEP_LATER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SWEEP_PER_HEAP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SWEEP_SETTLE_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/ui.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SWITCH_TEST_EXPECT` | diagnostic |
| - | `LARP_SWITCH_TEST_EXPECT_DRED` | diagnostic |
| - | `LARP_SWITCH_TEST_EXPECT_NAMES` | diagnostic: a name only the switch warning tests read (larp-gpu host.rs, upstream larp |
| - | `LARP_SWITCH_TEST_WARN_CASE` | diagnostic: a name only the switch warning tests read (larp-gpu host.rs, upstream larp |
| `MUD_SYNC_CACHE_ONLY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list/syncs.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SYNC_FINE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SYNC_IN_JOB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_SYNC_IN_PLACE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_SYNTHETIC_CATALOG_MMAP` | diagnostic: a test-only name the mapped catalog test reads (larp-gpu pipeline/created.rs, upstream larp |
| `MUD_TABLED_TEXTURES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TABLE_BULK` | engine-specific: a table layout's entries decoded in one pass, on unless 0 (larp-gpu tablefill.rs, vodka 2df037d, 2d1dc51); larp only |
| `MUD_TABLE_FILL` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TABLE_PARTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TABLE_SIZES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TABLE_TEMPLATES` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TAKE_PARTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TARGETS_ROOM_SETTLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TARGET_ALIASES` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) shows views placed in a target's memory from the target (same family) or a per-list copy (same element size), on by default (2026-12-08 rebuild, stage 6); the old engine's aliases are always on |
| `MUD_TARGET_BARRIERS` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/list/groups.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TEST` | diagnostic |
| - | `LARP_TEST_663_UPSCALER_SCALE` | diagnostic |
| - | `LARP_TEST_CAMERA_FRAME_RATE` | diagnostic: a made-up variable of a larp-hle settings test (settings.rs; 2026-12-09) |
| `MUD_TEST_CONTAINERS` | - | engine-specific: Mudskipper's stand-in for the traced light (its Lighting tab); larp uses the card's ray tracing, so there is nothing to port (plan V-3, checked 2026-12-07: read only in the stand-in's code) |
| `MUD_TEST_D3D_DEBUG` | - | diagnostic |
| `MUD_TEST_DEBUG_LAYER` | - | diagnostic |
| - | `LARP_TEST_DEBUG_LAYER_CHILD` | diagnostic |
| - | `LARP_TEST_DS_TRIGGERS_CHILD` | diagnostic: a name only larp's tests read (a child process of the PlayStation trigger test) |
| - | `LARP_TEST_F10_CONTROLS_CHILD` | diagnostic: the F10 unit tests set it to the parent test process (larp-hle settings/look.rs, upstream larp |
| - | `LARP_TEST_GBV` | diagnostic |
| - | `LARP_TEST_HEATHAZE_DIR` | diagnostic: a folder of an ignored larp-shader test of the heat haze strip (emit/postfx.rs, 2026-12-10) |
| `MUD_TEST_KEYS` | - | engine-specific: the `[` key that saves frame generation's debug views is Mudskipper's only; larp has no such views, and its `]` timed test is behind LARP_TIMED_TEST (2026-12-07, plan UI-9) |
| `MUD_TEST_OPS` | - | diagnostic |
| - | `LARP_TEST_RESET_CAMERA_EXPECTED` | diagnostic: a made-up variable of a larp-hle mouse test (gameinput/mouse.rs, upstream larp, 2026-12-10) |
| `MUD_TEST_ROUNDS` | - | diagnostic |
| - | `LARP_TEST_SAMPLER_LAYER_CHILD` | diagnostic: a name only larp's tests read (a child process of the sampler layer test) |
| `MUD_TEST_TITLES` | - | diagnostic |
| - | `LARP_TEST_VODKA_AIM` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_CROWD` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_DOF` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_DRAW` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_DRAW_LOW` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_EDGES` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_HAZE` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_RATE` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| - | `LARP_TEST_VODKA_TRAFFIC` | diagnostic: a made-up variable of a larp-hle settings test of the vodka rows (settings.rs, 2026-12-10) |
| `MUD_TEXBACK_ASIDE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texback.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXBACK_NOWAIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texback.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXBACK_TILE_FIRST` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texback.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURES_AT_ONCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURES_LAND_US` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture/ahead.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TEXTURE_AT_CACHE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_TEXTURE_AWAY_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_BACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texback.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_BLOCKS` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) cuts title-filled textures from 32 MiB blocks, on by default (2026-12-08 rebuild, stage 5); the old engine's pool is its own |
| `MUD_TEXTURE_BUDGET` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) lets idle title-filled textures go over 85 % of the card budget, on by default (2026-12-08 rebuild, stage 5); the old engine's VRAM policy is its own |
| `MUD_TEXTURE_BUDGET_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_CATCHUP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_CHECK_ONCE` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) reads and hashes unwatched texture memory at most once a frame per texture, on by default (2026-12-08 rebuild, stage 5) |
| `MUD_TEXTURE_COPY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TEXTURE_DETAIL` | engine-specific: larp's own (stretch to window, texture detail, DittoSR); nothing to port (plan V-3, checked 2026-12-07) |
| `MUD_TEXTURE_DISTANCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texdistance.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_FILL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_FILL_WAIT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_GUARD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_HOT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/live.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_KEEP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs, crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_LEVELS` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) uploads title textures from the first level a view shows and holds slots on the levels the card has, on by default (2026-12-08 rebuild, stage 5); the old engine's held levels work differently |
| `MUD_TEXTURE_LOOK_CAP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_LOOK_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_MAX` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_NO_WAIT` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_ONCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_POOL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pool.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_READBACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/texread.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_RECHECK` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) checks textures in memory the kernel does not watch again after a remap or free, else at most every 16 presents within 256 MiB a present, on by default (2026-12-08, the loading-screen slowdown) |
| `MUD_TEXTURE_ROOM_PERCENT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_SAME` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texture.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_SETTLE` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) reads a texture in memory still being remapped again once no remap touched it for 100 ms (1 s after its last upload at most), on by default (2026-12-08, 16 GB re-read in a loading screen) |
| `MUD_TEXTURE_SHARDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_STAGE_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_STAGE_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_STORE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texstore.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TEXTURE_SWEEP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TEX_BLOCK_MB` | engine-specific: overrides LARP_TEX_POOLS' largest heap size (larp-gpu texheap.rs, vodka); larp only (2026-12-10) |
| - | `LARP_TEX_POOLS` | engine-specific: size-segregated D3D12MA pools for larp's textures (larp-gpu texheap.rs, vodka ed07de8); larp only (2026-12-10) |
| `MUD_THIN` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/list/thin.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_THIN_BAKE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list/thin.rs, crates/mudskipper-gpu/src/live.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_THIN_PROFILE` | - | diagnostic |
| `MUD_THIN_THREADS` | `LARP_THIN_THREADS` | twin |
| `MUD_THIN_URGENT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list/thin.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_THREAD_DIMENSIONS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_THROTTLE_NV_COMPILER` | hardware-only: lowers D3D12's and NVIDIA's compiler threads once the title plays, off by default (vodka abd2817, 2d1dc51, 9ac7af7); NVIDIA cards only (2026-12-10) |
| - | `LARP_TIGHT_ALIGNMENT` | engine-specific: placed textures that are not targets use D3D12 tight alignment where the runtime has it, off by default (larp-gpu texheap.rs, MiniXS f3e870a); larp only |
| - | `LARP_TILES_AFTER_COPIES` | engine-specific: streamed-geometry tile mappings wait for the copy queue's writes, on unless 0 (larp-gpu sparse.rs, larp-amd 4.6.1's tile-mapping race); larp only |
| `MUD_TILES_TEST_CARD` | - | diagnostic |
| - | `LARP_TILE_LIST_UINT` | engine-specific: the cascade shadows' tile list read as an unsigned view, on unless 0 (larp-gpu shader_replace.rs, vodka efcd2ae); larp only |
| - | `LARP_TIMED_TEST` | diagnostic |
| `MUD_TIMELINE` | - | diagnostic |
| `MUD_TIMELINE_AT` | - | diagnostic |
| `MUD_TIMELINE_FRAMES` | - | diagnostic |
| `MUD_TIMER_LOG` | - | diagnostic |
| `MUD_TITLE_CBV_ALIGN` | `LARP_TITLE_CBV_ALIGN` | twin |
| `MUD_TITLE_FPS` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/run.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_FREE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/cores.rs, crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TITLE_MEMORY` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_TITLE_POLL_MID` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/title_pump.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_PRIORITIES` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/modules/kernel.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TITLE_PRIORITY_MAX` | engine-specific: caps the title's thread priorities on 12 or fewer logical processors, keeping its time-critical mixer (larp-hle placement.rs, vodka a89d025, f57e5a4, MiniXS |
| `MUD_TITLE_PUMP_POLL` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/title_pump.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_PUMP_PRISTINE` | - | engine-specific: the stream pump's check of what its calls of ours call sees past Mudskipper's own pager jump (mudskipper-loader stream_pump.rs); larp patches no level pump (its stream_limits.rs only caps the ring and pool) (Round 5 R5-1.1, 2026-12-07) |
| `MUD_TITLE_PUMP_RETIRE` | - | engine-specific: read in Mudskipper's loader (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-loader/src/stream_pump.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_PUMP_WAIT_US` | - | engine-specific: read in Mudskipper's system layer (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-hle/src/title_pump.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_PUMP_WHY` | - | diagnostic |
| `MUD_TITLE_QUALITY` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, apps/mudskipper/src/launcher/window.rs and 2 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_QUEUE_HOOK` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/queue_hook.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_RING_PAGES` | `LARP_TITLE_RING_PAGES` | twin |
| `MUD_TITLE_SETTINGS_EDIT` | - | engine-specific: read in Mudskipper's loader (crates/mudskipper-loader/src/settings_hook.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_SETTINGS_FALLBACK` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/title_settings.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TITLE_SETTINGS_PROBE` | - | diagnostic |
| `MUD_TITLE_SLOW_CORES` | `LARP_TITLE_SLOW_CORES` | twin |
| `MUD_TITLE_STREAM_PROBE` | - | diagnostic |
| `MUD_TITLE_STREAM_RING` | `LARP_TITLE_STREAM_RING` | twin |
| `MUD_TITLE_SUBMIT_MERGE` | `LARP_TITLE_SUBMIT_MERGE` | twin |
| `MUD_TITLE_TEX_JOB_CAPS` | `LARP_TITLE_TEX_JOB_CAPS` | twin |
| `MUD_TITLE_TEX_POOL_MB` | `LARP_TITLE_TEX_POOL_MB` | twin |
| - | `LARP_TITLE_WATCHDOG` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_TRACK_GUARDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/shader_cache.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TRACY_FINE` | diagnostic |
| - | `LARP_TRACY_WAIT` | diagnostic |
| - | `LARP_TRAFFIC_DENSITY` | engine-specific: scales the title's vehicle population through detoured getters (larp-hle population.rs, vodka); larp only (2026-12-10) |
| `MUD_TRAIL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TRAINER` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TRANSITION_LOOK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TRANSLATE_ONE_HOST` | diagnostic: larp's offline translate --pipelines shares one device across its workers (apps/larp translate.rs, vodka PR 153) |
| `MUD_TRANSLATE_ONLY` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/translate.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TRANSLATOR` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_TRAP_LOG` | - | diagnostic |
| `MUD_TRIM_IDLE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_TURN_LIMIT` | engine-specific: 1 keeps the title's camera turn-rate limit, which larp removes by default on an NVIDIA card (larp-game hooks.rs, vodka 79a6612 |
| `MUD_TYPED_SRGB_VIEWS` | - | counterpart: larp's castable formats (larp-gpu descriptor/host.rs fits takes the texture's casts), which give sRGB/linear views the same way; SmokinDoinkV1's typed sRGB views, plan C12, off until measured (2026-12-07) |
| - | `LARP_ULTRAWIDE` | engine-specific: writes VI-Ultrawide's edits before the title starts, off by default (crates/larp-ultrawide and apps/larp ultrawide.rs, VI-Ultrawide by outcome by way of vodka); larp only |
| - | `LARP_ULTRAWIDE_HUD` | engine-specific: the HUD and menu size with LARP_ULTRAWIDE, 0.8 to 2 (apps/larp ultrawide.rs); larp only |
| - | `LARP_ULTRAWIDE_LOADING` | engine-specific: fill zooms loading art with LARP_ULTRAWIDE as the title does, fit by default (apps/larp ultrawide.rs); larp only |
| `MUD_UNDER_FUSED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UNDER_THREADS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UNDER_WIDE` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UNDER_WORDS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/send.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_UNMAKE_SHIFT_RESET` | engine-specific: a view-heap slot made null again has its shift cleared, on unless 0 (larp-gpu descriptor/host.rs, MiniXS 0c335c9, 2026-12-11); larp only |
| `MUD_UNORDERED_NOW_KB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UNWATCHED_FRAMES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UNWIND_CHECKS` | - | diagnostic |
| `MUD_UPCOPY_CHECK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/upcheck.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UPDATE_TEST_BUILDS` | - | counterpart: the launcher (both engines) |
| `MUD_UPLOAD_AHEAD` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UPLOAD_LOW` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/upload.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UPLOAD_MS` | - | engine-specific: the new AMD engine (crates/mudskipper-amd) spends at most this many ms of texture upload work per present (12; 0 no limit), never-uploaded textures put off showing zeros, on by default (2026-12-08, loading-screen frames up to 4 s) |
| `MUD_UPSCALER` | `LARP_UPSCALER` | twin |
| - | `LARP_UPSCALER_ROOM` | engine-specific: with frame generation on, fewer title-memory copies placed on a card under 10 GiB, off by default (larp-gpu cardmem.rs, vodka PR 150; off here by the user's rule that nothing is budgeted by card size) |
| - | `LARP_UPSCALER_SCALE` | engine-specific: read in larp (apps/mudskipper/src/launcher/larp.rs, apps/mudskipper/src/launcher/window.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UP_QUEUE` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/host/upq.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_UP_QUEUE_KEEP_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host/upq.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_USES_MRU` | engine-specific: an 8-entry cache in larp's HostList::uses (larp-gpu host.rs, vodka); larp only (2026-12-10) |
| - | `LARP_VEHICLE_AUTO_CENTER` | engine-specific: read in larp's system layer (nvidia/larp/crates/larp-hle/src/modules/gameinput/mouse.rs, nvidia/larp/crates/larp-hle/src/settings/extra.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEWED_QUICK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/texlate.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEWS_RESTART` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEW_BYTES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEW_COPY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEW_EXTENT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEW_FILLER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEW_GUARD` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/watch.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEW_INLINE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VIEW_LIMIT` | `LARP_VIEW_LIMIT` | twin |
| `MUD_VIEW_MIRROR` | - | counterpart: LARP_OPT_VIEW_MIRROR (descriptor/host/view_mirror.rs is after larp's; S5, checked 2026-12-06) |
| `MUD_VIEW_THREADS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/land.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_VOICE_LOG` | diagnostic |
| `MUD_VRAM_GAP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_LEDGER` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/ledger.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_OTHERS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/others.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_POLICY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_PRIORITY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_RESERVE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_TARGET_PERCENT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_TITLE_CENSUS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/resource.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_VRAM_TITLE_FREES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/vram.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_VSYNC` | engine-specific: larp presents at interval 1 with no tearing flag, off by default (larp-gpu host.rs, vodka 9ce1d88); Mudskipper's present path has its own |
| `MUD_WAITING_AGAIN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAITING_AGAIN_TARGETS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAITING_AGAIN_WRITES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAIT_ASK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAIT_FORCE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/queue.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAIT_MASK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAIT_RESIDENT` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WAIT_SPIN_US` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_WAIT_STANDIN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/descriptor/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WALK_KEY` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| - | `LARP_WALK_SCALE` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_WALLS_TRACE` | - | diagnostic |
| `MUD_WARM_BAD` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/tests/warm_bad.rs, crates/mudskipper-gpu/src/pipeline/known.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WARM_FAULTS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/pipeline/known.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WARM_MANIFEST` | engine-specific: larp upstream's own (the R5-3 merge, v1.2.4 and main to f541e3e, 2026-12-07); Mudskipper has no such part yet, a twin only after the A/B on an NVIDIA card |
| `MUD_WARM_PROCESSES` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/warm.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WARM_RETRIES` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/warm.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WARM_SECONDS` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/translate.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WARM_SKIP_RT` | `LARP_WARM_SKIP_RT` | twin |
| `MUD_WARM_STDERR` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/warm.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WARM_TRUST_OLD` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/src/warm.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WARP` | `LARP_WARP` | twin |
| `MUD_WATCH` | - | diagnostic |
| `MUD_WATCHDOG_FEED` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WATCH_DRAW` | - | diagnostic |
| `MUD_WATCH_FLAP` | - | diagnostic |
| `MUD_WATCH_MOTION` | - | diagnostic |
| - | `LARP_WATCH_PICKS` | diagnostic |
| - | `LARP_WATCH_STRIPED` | engine-specific: the 64-way striped write watch, off by default (larp-gpu watch/striped.rs, MiniXS 179d80e); larp only |
| `MUD_WAVE_DEEP_SKIPS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAVE_DUMP` | - | diagnostic |
| `MUD_WAVE_FOLDED` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs, crates/mudskipper-shader/src/fold.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAVE_FOLDED_FIRST` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAVE_FOLDED_ONLY` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAVE_FOLDED_SKIP` | - | engine-specific: read in Mudskipper's shader translator (crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAVE_LOCAL` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/mod.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAVE_OWN_BITS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs, crates/mudskipper-shader/src/emit/lower.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WAVE_WHY` | - | diagnostic |
| `MUD_WAVE_WIDE` | - | engine-specific: read in Mudskipper's runner (apps/mudskipper/tests/warm_bad.rs, crates/mudskipper-gpu/src/shader_cache.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WCHEAP_FINAL_CHECK` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/finals.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WC_DEMAND` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-hle/src/modules/xmem/wcdemand.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WC_NO_BACK` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/nv/wc_no_back.rs, crates/mudskipper-gpu/src/overlay/record.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WEATHER_FIX` | engine-specific: larp's weather fix row of its release candidate (larp-hle weather.rs); NVIDIA only, AMD engine left alone (2026-12-09) |
| - | `LARP_WHEEL_RADIAL_PANELS` | engine-specific: the mouse wheel steps the title's radial panels in larp, off by default (upstream larp |
| - | `LARP_WHEEL_SCROLL_INVERT` | counterpart: MUD_MAP_WHEEL_INVERT (the same choice under another name, the shared menu's start rows; 2026-12-07, S0.3b) |
| `MUD_WHOLE_LEVELS_MS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WIDEN_SEEDED` | engine-specific: vodka's seeded wave-wide retry with the barrier refusal, on unless 0 or off (larp-shader, vodka b766927, 2026-12-10); larp's translator only |
| `MUD_WIDE_BACK` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WIDE_FILLS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WIDE_MERGE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WIDE_REFRESH` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WIDE_SPIN` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WIDE_SPINNERS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WIDE_TEXTURES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/host.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WIDE_THREADS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOWS_BAR_MB` | `LARP_WINDOWS_BAR_MB` | twin |
| `MUD_WINDOWS_OWN` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOWS_ROOM_PERCENT` | - | engine-specific: read in Mudskipper's GPU host (apps/mudskipper/src/launcher/choices.rs, crates/mudskipper-gpu/src/overlay/record.rs and 1 more), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOW_BUDGET_MB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOW_IDLE_S` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOW_KB` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOW_MAX` | - | engine-specific: read in Mudskipper's system layer (crates/mudskipper-hle/src/modules/lifecycle.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOW_REUSE` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WINDOW_TAILS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shadow.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WINE_NO_SPARSE` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/sparse.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WORKER_STACK_MB` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/pipeline/make.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WORKING_SET_MB` | `LARP_WORKING_SET_MB` | twin |
| `MUD_WRITE32_TIMESTAMPS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/list.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_WRITERS` | engine-specific: read in larp's GPU host (nvidia/larp/crates/larp-gpu/src/writers.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WRITE_SITES` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/titlewrite.rs, crates/mudskipper-loader/src/write_sites.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_WRITE_SKIP` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/draw.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| - | `LARP_X` | diagnostic |
| - | `LARP_X1` | diagnostic |
| - | `LARP_XESS_FG` | engine-specific: Intel XeSS frame generation from files the player supplies, off by default (larp-gpu xefg.rs, larp-amd 4.6.1); larp only |
| - | `LARP_XESS_PATH` | engine-specific: the folder with Intel's XeSS files for LARP_XESS_FG; nothing is downloaded (larp-gpu xefg.rs, larp-amd); larp only |
| `MUD_XMA_CARRY` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/overlay/record.rs, crates/mudskipper-hle/src/modules/audio.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_XMA_DUMP` | `LARP_XMA_DUMP` | twin |
| - | `LARP_XMA_HOLD_MS` | engine-specific: how long larp keeps a dry XMA voice warm, 50 ms by default (larp-hle audio.rs, vodka from GIMZZY); larp only (2026-12-10) |
| `MUD_XMA_PRIORITY` | `LARP_XMA_PRIORITY` | twin |
| `MUD_XMA_REFERENCE` | `LARP_XMA_REFERENCE` | twin |
| `MUD_XMA_REFILL` | `LARP_XMA_REFILL` | twin |
| `MUD_XMA_STREAMS` | `LARP_XMA_STREAMS` | twin |
| - | `LARP_XMEM_FREE_GUARD` | engine-specific: a free of an address that cannot be one of larp's blocks is left alone, on unless 0 (larp-hle xmem.rs, MiniXS 60a9e38); larp's xmem only |
| `MUD_ZERO_MIP_LOADS` | - | engine-specific: read in Mudskipper's GPU host (crates/mudskipper-gpu/src/shader_cache.rs), and the other engine has no switch of that name (by rule, 2026-12-07, S0.3b) |
| `MUD_ZLIB_SAMPLES` | - | diagnostic |
