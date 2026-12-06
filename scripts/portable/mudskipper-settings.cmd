@echo off
rem The settings scripts\play.ps1 plays with by default (-Fast -Stream; keep in step with
rem it); mudskipper-play.cmd adds what -SoftPages does unless given the word nosoftpages.
rem Called by mudskipper-play.cmd and mudskipper-shaders.cmd; not meant to be run alone.

rem Where the game is: the folder these files are in.
set "MUD_GAME_DIR=%~dp0."

rem The folder holding AMD's amd_fidelityfx_upscaler_dx12.dll (FidelityFX SDK,
rem Kits\FidelityFX\signedbin), for "mudskipper-play.cmd fsr3": a "fidelityfx"
rem folder next to these files if there is one; or name yours here, e.g.
rem   set "MUD_FIDELITYFX_DIR=C:\mudskipper-data\fidelityfx-2.4.0"
rem (else [paths].fidelityfx_dir in a mudskipper.toml next to these files).
rem For "mudskipper-play.cmd fsr3 framegen" the same folder also holds
rem amd_fidelityfx_framegeneration_dx12.dll from the same SDK release.
if not defined MUD_FIDELITYFX_DIR if exist "%~dp0fidelityfx\amd_fidelityfx_upscaler_dx12.dll" set "MUD_FIDELITYFX_DIR=%~dp0fidelityfx"

rem Base settings.
set MUD_TEXTURE_NO_WAIT=1
set MUD_RELAY=2
set MUD_WIDE_BACK=1
set MUD_CARD_REHASH_RUNS=1
set MUD_JOIN_COPIES=1
set MUD_INDIRECT_WINDOW=1
set MUD_RELAY_COPY=1
set MUD_CARD_STEPS=2
set MUD_INDIRECT_BATCH=2
set MUD_MAP_THREADS=1
set MUD_TITLE_PRIORITIES=0
rem Keep-awake off (2026-12-02: no gain on an RX 7900 XTX); set MUD_CARD_AWAKE=1 turns it on.
set MUD_SHOW_AFTER=1
rem A workaround for trees vanishing for a frame (scripts/play.ps1 says more).
set MUD_TABLE_TEMPLATES=0
rem The lighting stand-in off (0.8 turns it on, as it was before 2026-11-30).
set MUD_AMBIENT=1.0
set MUD_AMBIENT_FLOOR=0.2
rem The title's own 30 fps cap (0 uncaps, 16.667 for 60).
set MUD_FRAME_INTERVAL_MS=33.333

rem The newer, faster ways (what -Safe leaves out).
set MUD_THIN=1
set MUD_JOIN_PARTS=8
set MUD_UPLOAD_AHEAD=1

rem -Fast.
set MUD_PORT_GUARD=1
set MUD_PORT_JOURNAL=1
set MUD_PORT_DESCRIPTORS=1
set MUD_PORT_CONSTANTS=1
set MUD_CARD_BUFFERS_MIN_MB=1
rem The upload queue off (2026-11-30, RX 7900 XTX: the drawing queue stood at its wait).
set MUD_UP_QUEUE=0
set MUD_JOIN_BARRIERS=1
set MUD_WIDE_SPIN=200
set MUD_THIN_THREADS=16
set MUD_PLACED_ORDER=1
set MUD_GPU_ONLY=1
set MUD_ASYNC_ALIAS=1
set MUD_PIPELINE_WAIT_MS=50
set MUD_PIPELINE_BOOK=1
set MUD_DSTORAGE_PRIORITY=below
set MUD_PICKED_WRITES=2
set MUD_PRECISE_BARRIERS=1
set MUD_TITLE_CBV_ALIGN=256
set MUD_TITLE_RING_PAGES=64
set MUD_TITLE_PUMP_RETIRE=1
set MUD_TITLE_PUMP_POLL=1
set MUD_TITLE_PUMP_WAIT_US=1500
set MUD_TITLE_POLL_MID=1
rem The end of each submission on a thread of its own.
set MUD_SEND_STAGE=1
set MUD_TITLE_SUBMIT_MERGE=1
rem Barriers joined (2026-11-30, RX 7900 XTX: about 30 fps before, 30-40 with them).
set MUD_JOIN_BARRIERS_MORE=1
set MUD_JOIN_CLAMP_BARRIERS=1
set MUD_TARGET_BARRIERS=1
rem Mesh shaders given the game's own counts (2026-11-30, RX 7900 XTX: steadier, 26 to 29 fps).
set MUD_MESH_REAL_COUNTS=1
rem (MUD_INDIRECT_BATCH_WIDE, MUD_CLAMP_SCAN and MUD_JOIN_SEND: only with the
rem software page table, "mudskipper-play.cmd softpages", which sets them.)
set "MUD_INDIRECT_BATCH_WIDE="
set "MUD_CLAMP_SCAN="
set "MUD_JOIN_SEND="
rem Device-removed data kept to the faulting address (diagnostics builds).
set MUD_D3D12_DRED=faults

rem -SlowCores: the game's worker threads on the E-cores of an Intel processor with P- and
rem E-cores (nothing changes on one with a single kind); set it empty to leave them be.
set MUD_TITLE_SLOW_CORES=2

rem -MediumGraphics: the game's own graphics levels at medium where the console has them
rem higher (F1 can change them while playing); set it empty for the console's levels.
set MUD_TITLE_QUALITY=directionalShadowQuality=1,localShadowQuality=1,hairQuality=1,mirrorQuality=1,tessellation=1,textureQuality=1,volumetricsQuality=1,waterQuality=1,decalQuality=1,particleLightingQuality=1,waterLightingQuality=1,waterSimulationQuality=1

rem -Stream.
set MUD_TITLE_STREAM_RING=32
set MUD_TITLE_TEX_JOB_CAPS=2

rem The streaming path of 2026-11-27 11:55 (docs/streaming-paths.md): the software
rem page table off. "mudskipper-play.cmd softpages" (scripts\play.ps1 -SoftPages) turns the
rem table on, with the five switches it is played with.
set "MUD_SOFT_PAGES="
set "MUD_SOFT_TITLE_MAPS="
set "MUD_SOFT_WRITE_PAGES="
