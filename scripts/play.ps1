# Starts the title with the settings this fork is played with (docs/reference.md, "Script options";
# the long README moved there on 2026-12-08).
#   scripts\play.ps1 -Exe <path of your own copy's executable>
# The frame rate is capped at 30 (MUD_FRAME_INTERVAL_MS=33.333; 0 uncaps); intro movies play (MUD_SKIP_BINK=1 skips them).
# -Fast, -Stream, -SoftPages and -SlowCores (below) are on by default; -NoFast, -NoStream, -NoSoftPages and
# -NoSlowCores leave one out (-NoSoftPages: the streaming path of 2026-11-27 11:55), and -Safe leaves out all
# four unless named.
# -Safe         without the newer, faster ways (the first thing to try when something is wrong)
# -RayTracing   the title's own ray-traced indirect light: lit interiors, about a third slower
# -Fsr3         AMD's PC FidelityFX upscaler, FSR 3.1, in place of the title's console one (quality 2560x1440,
#               balanced 2258x1270 or performance 1920x1080 in, 3840x2160 out, the title's own output size):
#               the newest FSR 3.1.x amd_fidelityfx_upscaler_dx12.dll offers, even on a card with FSR 4. Upscaling
#               only (frame generation: -FrameGen). The DLL's folder: [paths].fidelityfx_dir in mudskipper.toml or
#               MUD_FIDELITYFX_DIR. The log names the version ("selected PC upscaler"), the sizes at the first
#               upscaling; the menu's Stats tab (F1) shows it under Upscaler.
# -Fsr4K        the same profiles; -FsrVersion 3 (the default: FSR 3.1) or 4 (FSR 4.1.2 where AMD's SDK offers it
#               for the card, FSR 3.1 otherwise). -Fsr3 <profile> is -Fsr4K <profile> -FsrVersion 3.
# -FrameGen     with -Fsr3/-Fsr4K: AMD's FSR frame generation, a frame made between each two of the title's
#               (MUD_FSR_FRAMEGEN=1; docs/reference.md, "AMD FSR upscaling"). Needs amd_fidelityfx_framegeneration_dx12.dll
#               next to the upscaler's DLL, from the same AMD FSR SDK 2.4.0 (Kits\FidelityFX\signedbin); without
#               it the log says which file to copy and the run upscales only. The menu's Game settings tab (F1)
#               turns generation on and off while playing. The title's HUD is kept out of interpolation (a copy of
#               the picture before its UI composite; -More @{MUD_FRAMEGEN_HUDLESS='0'} without it, the HUD then
#               smears over moving backgrounds); latency grows by about one frame. The overlay's FPS shows presented
#               frames and the title's ("real"). For an even picture cap the title at half the display's refresh:
#               -More @{MUD_FRAME_INTERVAL_MS='16.667'} on 120 Hz. Without -FrameGen, what the menu chose last.
# -Borderless   the window over the whole primary screen without a frame, the picture at its own size in the
#               middle, black around it where the screen is wider (3840x2160 on 5120x2160: 640 columns each side);
#               without it the window keeps the picture's 16:9 inside the work area (3754x2112 there), scaled.
# -Build        target\diag (the default, the build all measurements are of) or target\release
#               Light DRED is requested by default for diag and requires --features diagnostics.
# -Fast         the renderer patches and switches measured to save time but still off by default:
#               ports 1, 2, 6 and 7, card copies from 1 MiB, uploads on their own queue, barriers
#               joined, helpers that spin briefly, 12 list threads, a copy at its place in a list
#               no longer holding up a whole submission (MUD_PLACED_ORDER: the 17-44 ms stalls
#               while moving), the render-target pool left to the GPU (MUD_GPU_ONLY: no guards,
#               copies or landing for it), the title's streaming page-mapping copies done beside its
#               render thread (MUD_ASYNC_ALIAS), at most 50 ms a frame waited for new pipelines
#               (a draw whose pipeline is not made yet is left out for a frame or two instead; passes
#               over the screen still wait), DRED kept to the faulting address only, and buffers
#               shaders write through views they pick from the heap brought back to title memory
#               (MUD_PICKED_WRITES=2: the two smoothest runs of 2026-11-27, 34 ms busy median),
#               and the title's barrier groups as precise barriers (MUD_PRECISE_BARRIERS=1:
#               ~120 full GPU drains a frame instead of ~750; -More @{MUD_PRECISE_BARRIERS='0'}),
#               and the title's constant buffers patched onto 256 bytes with a ring twice as big
#               (MUD_TITLE_CBV_ALIGN=256, MUD_TITLE_RING_PAGES=64: tables with constant
#               buffers keep the title's slots, read in place; it ended the props popping in and
#               out, 2026-11-27), and the title's texture level pump retiring finished batches
#               before it issues more (MUD_TITLE_PUMP_RETIRE=1: a job list that touches pages
#               of the last batch no longer waits a second frame for the title to look at it; the
#               log's "title streaming" line every 5 s says how often the first list was held).
#               These are the streaming switches of the build of 2026-11-27 11:55 (c84dac9f), which
#               streamed well; with -SoftPages, -Fast also sets the three played with the software
#               page table (see -SoftPages).
#               Check the log once: "6 of 6 descriptor record stores" patched; if fewer, drop port 2
#               with -More @{MUD_PORT_DESCRIPTORS='0'}.
#               Left out on an NVIDIA RTX card, as the launcher leaves it out: there the title's graphics
#               memory is on a twin in the card's memory, which the Fast set tears (2026-12-05).
# -FastOnNvidia -Fast on an NVIDIA RTX card too (to look for which of its switches tears the twin).
# -Cbv         -Fast and port 5 as well (constant buffers read in place, and the tables that hold
#               them bound at the title's own slots instead of made afresh for every draw; needs
#               port 1, so implies -Fast). It changes every translated shader, so before the first
#               run with it (and after every build that changes the translator), in this order:
#                 scripts\play.ps1 -Cbv -Shaders      (translations with MUD_PORT_CBV=1)
#                 scripts\play.ps1 -Cbv -Warm         (their pipelines into the driver's cache)
#                 scripts\play.ps1 -Cbv -Log -Exe ... (the run)
#               Without the first two the run makes every pipeline again and draws little.
#               The log's "renderer port 5" line and the translating threads' line ("with constant
#               buffers kept direct at the title's slots" against "tables made afresh") tell how
#               many tables it keeps direct. -More @{MUD_PORT_CBV_TABLES='0'}: made afresh as
#               before (same translations: no new -Shaders/-Warm needed for that).
# -Stream       the title's streaming limits sized for the console raised (not measured yet, so not
#               in -Fast): a batch ring of 32 instead of 16 (MUD_TITLE_STREAM_RING=32: the 16 were
#               all in flight while moving, and the next batch waits for the oldest on the render
#               thread) and texture job lists twice as big (MUD_TITLE_TEX_JOB_CAPS=2: 2048 pages,
#               1024 changes, 256 new textures a frame; the 64 lists were used up while moving). The
#               log's "title streaming" line says "at most N in flight" and how many lists wait.
#               docs/title-patch-candidates.md has the evidence.
# -SoftPages    streaming through the software page table (MUD_SOFT_PAGES=1) and the page copier's
#               rework it builds on, instead of the streaming path of 2026-11-27 11:55 that runs by default
#               (docs/streaming-paths.md: the 11:55 build loaded textures fast and never froze; every
#               build from 16:22 on streamed badly with the table off). With -Fast (or -Cbv) it also
#               sets the switches played with the table: less of our own card time between the
#               title's work (docs/card-time.md, "What was changed"): argument clamps in wider batches
#               of one group each (MUD_INDIRECT_BATCH_WIDE=1, MUD_CLAMP_SCAN=1) and the parts
#               of a submission prepared together sent in one call with a full wait between them
#               (MUD_JOIN_SEND=1; the log's "parts of submissions sent in the call" line). The
#               log's first xmem line says which path runs.
#               And the title's own maps and its reads into the table
#               (MUD_SOFT_TITLE_MAPS=2, MUD_SOFT_WRITE_PAGES=1; docs/xbox-api-notes.md); each is
#               undone with -More, as -Fast's polls of the title's batch ring are
#               (MUD_TITLE_PUMP_POLL, MUD_TITLE_PUMP_WAIT_US, MUD_TITLE_POLL_MID):
#               -More @{MUD_SOFT_TITLE_MAPS='0'}
# -Memory       now the default (play-20261128-014526: 94 % of the budget down to 90 %), kept so
#               old command lines work; MUD_POOL_BLOCK_MB=64 and MUD_POOL_EVACUATE=0 undo it.
#               Sparse blocks whose textures a slot holds are also moved into fuller blocks from 80 %
#               of the budget (MUD_POOL_REPACK, on). Before: blocks of 32 MiB instead of 64 (a
#               texture that lives long holds half as much; the model in pool.rs gives 6 % less of the
#               card for the same textures) and, from 80 % of the budget up to the policy's line,
#               blocks under half full emptied of the textures nothing holds and nothing used for 5 s
#               (MUD_POOL_EVACUATE=1: they come back at their next use, in fuller blocks; with
#               both, 12 % less in the model, were nothing in those blocks held by a slot). The
#               log's "blocks of textures under half full" line every 5 s says how much of those
#               blocks nothing holds and how much was emptied; "video memory by what made it" says
#               where the rest of the card's memory goes.
# -Log        also write the log to %LOCALAPPDATA%\mudskipper\logs\play-<time>.log
#               (outside the repository, as logs hold game data)
# -StreamLog    also write the streaming log (every DirectStorage request with its times, and each
#               second what the title's page-mapping calls cost) to the same folder, stream-<time>.log
# -Warm        instead of playing, make ahead the host pipelines earlier runs drew with
#               ("mudskipper warm --used"), with the very settings the same switches play with, so the
#               driver's cache holds what the run will ask for. After every build, and before the
#               first run with -Cbv (run "mudskipper shaders" with MUD_PORT_CBV=1 before that).
#               -Exe is not needed with it.
# -WarmAll      as -Warm, for every pipeline the runs ever recorded (MUD_PIPELINE_BOOK=1), drawn
#               with or not: what new areas will ask for. Long the first time (an hour or so); it
#               goes on where it was stopped. Run it once more after updating to the warm that keeps
#               to 8 processes: earlier warms started 21, and AMD's driver keeps what only 10
#               processes of one executable compile at a time where the runs read it. What earlier
#               warms made is made again; most of it comes from the driver's cache in a few ms
#               (2,000 in 3 s), the rest is what the runs would have compiled.
#               Do not play while a warm runs: with 10 mudskipper.exe processes or more, the run
#               neither finds nor keeps what the driver compiled before.
# -Shaders      instead of playing, translate every shader into the cache ("mudskipper shaders") with
#               the very settings the same switches play with: needed before -Warm with -Cbv.
#               -Exe is not needed with it.
# -Jobs N       with -Warm/-WarmAll: N pipelines made at once (default: two thirds of the logical
#               cores), on threads of at most 8 processes (MUD_WARM_PROCESSES); with -Shaders:
#               N translating threads (default: every core). Run "mudskipper shaders" first after a
#               translator change, so the processes do not each translate the shaders they need.
# -More         other settings: -More @{MUD_PANEL='1'}
# -Console      series-x (the default) or series-s: the console model the title sees. It picks its
#               resolution and memory budgets by it.
# -Mudskipper  another mudskipper.exe to run with these same settings (an older build, to compare;
#               -Victory, its name until 2026-12-03, is taken too)
# Run it from a normal window, not as administrator: the driver then keeps its shader cache elsewhere.
param(
    [string]$Exe,
    [Alias('Victory')][string]$Mudskipper,
    [switch]$Safe,
    [switch]$RayTracing,
    [ValidateSet('quality', 'balanced', 'performance')][string]$Fsr4K,
    [ValidateSet('quality', 'balanced', 'performance')][string]$Fsr3,
    [ValidateSet('3', '3.1', '4')][string]$FsrVersion = '3',
    [switch]$FrameGen,
    [switch]$Borderless,
    [ValidateSet('series-x', 'series-s')][string]$Console,
    [ValidateSet('diag', 'release')][string]$Build = 'diag',
    [switch]$Fast,
    [switch]$NoFast,
    [switch]$FastOnNvidia,
    [switch]$Cbv,
    [switch]$Stream,
    [switch]$NoStream,
    [switch]$SoftPages,
    [switch]$NoSoftPages,
    [switch]$Memory,
    [switch]$GpuOpt,
    [switch]$SlowCores,
    [switch]$NoSlowCores,
    [switch]$MediumGraphics,
    [switch]$NoMediumGraphics,
    [switch]$LowGraphics,
    [switch]$HighGraphics,
    [switch]$Log,
    [switch]$StreamLog,
    [switch]$Warm,
    [switch]$WarmAll,
    [switch]$Shaders,
    [int]$Jobs = 0,
    [hashtable]$More = @{}
)
if ($WarmAll) { $Warm = $true }
# The user folder was %LOCALAPPDATA%\revictory until 2026-12-03: moved once, as mudskipper.exe does
# (where it cannot be moved yet, e.g. an older build still running from it, the old one is used).
$userDir = Join-Path $env:LOCALAPPDATA 'mudskipper'
$oldUserDir = Join-Path $env:LOCALAPPDATA 'revictory'
if (-not (Test-Path $userDir) -and (Test-Path $oldUserDir)) {
    try { Rename-Item $oldUserDir 'mudskipper' -ErrorAction Stop } catch { $userDir = $oldUserDir }
}
# Settings were VICTORY_* until 2026-12-03; where your files are, under the old names, still counts.
foreach ($n in 'CONFIG', 'GAME_DIR', 'CACHE_DIR', 'DATA_DIR', 'FIDELITYFX_DIR') {
    $old = [Environment]::GetEnvironmentVariable("VICTORY_$n")
    if ($old -and -not [Environment]::GetEnvironmentVariable("MUD_$n")) { Set-Item "Env:MUD_$n" $old }
}
# -Fast, -Stream and -SoftPages are the defaults (2026-11-28: every run is played with them), and
# -SlowCores (2026-11-30: 15 fps to 22-33 on an i9-14900KF; nothing changes on a Ryzen), and
# -MediumGraphics (2026-11-30, with the upload queue off: 33 to 33-40 fps on an RX 7900 XTX);
# -NoFast, -NoStream, -NoSoftPages, -NoSlowCores, -NoMediumGraphics leave one out, -Safe leaves out all
# five unless named.
if (-not $Safe) {
    if (-not $NoFast) { $Fast = $true }
    if (-not $NoStream) { $Stream = $true }
    if (-not $NoSoftPages) { $SoftPages = $true }
    if (-not $NoSlowCores) { $SlowCores = $true }
    if (-not $NoMediumGraphics) { $MediumGraphics = $true }
}
if ($NoFast) { $Fast = $false }
if ($NoStream) { $Stream = $false }
if ($NoSoftPages) { $SoftPages = $false }
if ($NoSlowCores) { $SlowCores = $false }
if ($NoMediumGraphics) { $MediumGraphics = $false }
# On an NVIDIA RTX card the Fast set is left out, as the launcher leaves it out: such a run has the title's graphics
# memory on a twin in the card's memory (mudskipper-gpu's maker::NVIDIA), and with the Fast set the twin's pictures
# were in shards on an RTX 5070 Ti; without it, whole (2026-12-05, runs twin-fast-a1 against twin-nofast,
# docs/nvidia-port-runlog.md). The card is the one of the most memory, as the launcher takes it (a processor's own
# graphics, 512 MB on a Ryzen 9800X3D, is not it). -FastOnNvidia keeps the set, to look for which of it tears.
$card = Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | Sort-Object { [uint64]$_.AdapterRAM } -Descending | Select-Object -First 1
$nvidiaRtx = $card -and $card.PNPDeviceID -match 'VEN_10DE' -and $card.Name -match 'RTX'
if ($Fast -and $nvidiaRtx -and -not $FastOnNvidia) {
    Write-Host "NVIDIA RTX card ($($card.Name.Trim())): the Fast set is left out (-FastOnNvidia keeps it)."
    $Fast = $false
}
if (-not $Warm -and -not $Shaders -and -not $Exe) { Write-Host "-Exe <path of your own copy's executable> is needed (or -Warm, -Shaders)."; exit 1 }
$settings = @{
    MUD_TEXTURE_NO_WAIT = '1'; MUD_RELAY = '2'; MUD_WIDE_BACK = '1'; MUD_CARD_REHASH_RUNS = '1'
    MUD_JOIN_COPIES = '1'; MUD_INDIRECT_WINDOW = '1'; MUD_RELAY_COPY = '1'; MUD_CARD_STEPS = '2'
    MUD_INDIRECT_BATCH = '2'; MUD_MAP_THREADS = '1'; MUD_TITLE_PRIORITIES = '0'
    # The lighting stand-in's estimate in full with a floor of 0.2 indoors (2026-11-30, RX 7900 XTX: interiors no
    # longer black; 0.6-0.9 ms a frame). -More @{MUD_AMBIENT='0'}: the game's own light alone.
    MUD_SHOW_AFTER = '1'; MUD_AMBIENT = '1.0'; MUD_AMBIENT_FLOOR = '0.2'
    # A workaround, not a fix: trees and props vanish for a frame in some sessions, and a run without table
    # templates (tables made slot by slot, as before them) showed none of it. Not shown to be the cause: runs
    # with them showed none either. Costs the translating threads time. -More @{MUD_TABLE_TEMPLATES='1'}: on.
    MUD_TABLE_TEMPLATES = '0'
    # Faster shader math and streamed textures kept decoded across runs, on every PC as in Mudskipper(1)
    # (out from the 2026-12-06 evening merge, back by the user's word, 2026-12-07: keep the previous build's switch settings).
    MUD_LEGACY_MUL = 'data'
    MUD_DSTORAGE_STORE = '1'
    # The title's own 30 fps cap, for steady pacing while the frame takes more than 33 ms at times.
    # -More @{MUD_FRAME_INTERVAL_MS='0'} uncaps it, '16.667' for 60 (also live in the menu).
    MUD_FRAME_INTERVAL_MS = '33.333'
}
# The cap the menu was set to last (F1; -More @{MUD_FRAME_INTERVAL_MS=...} wins over it).
$saved = Join-Path $userDir 'overlay.txt'
if (Test-Path $saved) {
    $cap = Select-String -Path $saved -Pattern '^\s*frame_interval_ms\s*=\s*([0-9.]+)\s*$' | Select-Object -Last 1
    if ($cap) { $settings.MUD_FRAME_INTERVAL_MS = $cap.Matches[0].Groups[1].Value }
}
if ($Build -eq 'diag') { $settings.MUD_D3D12_DRED = 'light' }
if ($Safe) {
    $settings.MUD_UNDER_WIDE = '0'; $settings.MUD_LAND_ECHO = '0'
} else {
    $settings.MUD_THIN = '1'; $settings.MUD_JOIN_PARTS = '8'; $settings.MUD_UPLOAD_AHEAD = '1'
}
if ($RayTracing) { $settings.MUD_RT_HOST = '1'; $settings.MUD_BVH_BUILDER = '1' }
if ($Fsr3) {
    if ($Fsr4K -and $Fsr4K -ne $Fsr3) { Write-Host "-Fsr3 ${Fsr3} and -Fsr4K ${Fsr4K}: give one profile."; exit 1 }
    $Fsr4K = $Fsr3; $FsrVersion = '3'
}
if ($Fsr4K) { $settings.MUD_FSR_4K = $Fsr4K.ToLowerInvariant(); $settings.MUD_FSR_VERSION = $FsrVersion }
if ($FrameGen) {
    if (-not $Fsr4K) { Write-Host "-FrameGen needs -Fsr3 or -Fsr4K: frame generation takes the PC upscaler's depth and motion vectors."; exit 1 }
    $settings.MUD_FSR_FRAMEGEN = '1'
}
if ($Borderless) { $settings.MUD_BORDERLESS = '1' }
if ($Fast -or $Cbv) {
    $settings.MUD_PORT_GUARD = '1'; $settings.MUD_PORT_JOURNAL = '1'
    $settings.MUD_PORT_DESCRIPTORS = '1'; $settings.MUD_PORT_CONSTANTS = '1'
    # The upload queue off (2026-11-30, RX 7900 XTX: the drawing queue stood 6-12 ms a frame at its wait).
    $settings.MUD_CARD_BUFFERS_MIN_MB = '1'; $settings.MUD_UP_QUEUE = '0'
    $settings.MUD_JOIN_BARRIERS = '1'; $settings.MUD_WIDE_SPIN = '200'
    $settings.MUD_THIN_THREADS = 'auto'; $settings.MUD_PLACED_ORDER = '1'
    $settings.MUD_GPU_ONLY = '1'; $settings.MUD_ASYNC_ALIAS = '1'
    $settings.MUD_PIPELINE_WAIT_MS = '50'; $settings.MUD_PIPELINE_BOOK = '1'
    $settings.MUD_DSTORAGE_PRIORITY = 'below'; $settings.MUD_PICKED_WRITES = '2'
    $settings.MUD_PRECISE_BARRIERS = '1'
    $settings.MUD_TITLE_CBV_ALIGN = '256'; $settings.MUD_TITLE_RING_PAGES = '64'
    # The title's graphics heap on a twin in the card's memory (2026-12-07, RX 7900 XTX: 40.0 against 36.5 fps, plan P0.2).
    if ($Fast) { $settings.MUD_PORT_TWIN = '1' }
    $settings.MUD_TITLE_PUMP_RETIRE = '1'
    # Its ring polled whether a list is issued or not, its lock tried for 1.5 ms at most, and once more a
    # frame on the main thread (play-20261128-212138 and 212351: no window with the queue stalled).
    $settings.MUD_TITLE_PUMP_POLL = '1'; $settings.MUD_TITLE_PUMP_WAIT_US = '1500'
    $settings.MUD_TITLE_POLL_MID = '1'
    # The end of each submission on a thread of its own (play-20261128-214826 against the A/B turns of
    # 213945 in the same place, standing: 32.1 against 30.8 fps uncapped, the submitting thread 28.0 against 30.0 ms).
    $settings.MUD_SEND_STAGE = '1'
    # The title's cache-flush list in the call of the lists around it (play-20261128-041402 against
    # 041610: 29.0 against 27.8 fps median, the submit thread 29-30 against 32-33 ms a frame).
    $settings.MUD_TITLE_SUBMIT_MERGE = '1'
    # Barriers joined (were -GpuOpt's; 2026-11-30 on an RX 7900 XTX with -SlowCores: about 30 fps
    # before, 30-40 with them).
    $settings.MUD_JOIN_BARRIERS_MORE = '1'; $settings.MUD_JOIN_CLAMP_BARRIERS = '1'
    # Mudskipper(1)'s four in -Fast again, and MUD_THIN_THREADS=auto above (out from the 2026-12-06 evening
    # merge, plan rule 1; back by the user's word, 2026-12-07: keep the previous build's switch settings). Measured on an RX 7900 XTX: docs\intake\mudskipper-zip.md.
    $settings.MUD_TABLE_FILL = '1'; $settings.MUD_READBACK_EVENTS = '1'
    $settings.MUD_FILL_CLOSE = '1'
    $settings.MUD_RECORD_THREADS = 'auto'
    $settings.MUD_TARGET_BARRIERS = '1'
    # Mesh shaders given the game's own counts (2026-11-30, RX 7900 XTX, FSR Balanced: 29 fps and a 36 ms 90th
    # percentile, steady, against 26 fps and 52 ms without). -More @{MUD_MESH_REAL_COUNTS='0'}: the maxima.
    $settings.MUD_MESH_REAL_COUNTS = '1'
    # (With -SoftPages only: they came with the builds whose streaming was reworked, after 11:55.)
    if ($SoftPages) { $settings.MUD_INDIRECT_BATCH_WIDE = '1'; $settings.MUD_CLAMP_SCAN = '1'; $settings.MUD_JOIN_SEND = '1' }
    # (A diagnostics build keeps its breadcrumbs with -Fast too, 2026-12-12: the device-removed crash came with
    # the faulting address alone. -More @{MUD_D3D12_DRED='faults'} goes back to it.)
}
if ($Cbv) { $settings.MUD_PORT_CBV = '1' }
if ($Stream) { $settings.MUD_TITLE_STREAM_RING = '32'; $settings.MUD_TITLE_TEX_JOB_CAPS = '2' }
# The streaming path: 11:55's unless -SoftPages (docs/streaming-paths.md).
if ($SoftPages) {
    $settings.MUD_SOFT_PAGES = '1'
    # The title's scattered maps without a system call in its call, pages mapped when touched, and
    # DirectStorage writing into the pages themselves (play-20261128-212351: the longest call 31 ms
    # against 266 with TITLE_MAPS=1).
    $settings.MUD_SOFT_TITLE_MAPS = '2'; $settings.MUD_SOFT_WRITE_PAGES = '1'
}
if ($Memory) { $settings.MUD_POOL_BLOCK_MB = '32'; $settings.MUD_POOL_EVACUATE = '1' }
if ($GpuOpt) {
    $settings.Remove('MUD_CARD_BUFFERS_MIN_MB')
    # At most 256 KiB: a 24 GB card's 64 KiB default stays.
    $settings.MUD_CARD_BUFFERS_MIN_KB_AT_MOST = '256'
}
# The game's threads on the E-cores of a processor with two kinds (its main, render and
# submission threads as it named them): the P-cores for the submitting thread and its helpers.
# Never on an AMD processor (as the launcher; mudskipper.exe refuses it there too), unless
# MUD_AMD_HYBRID_CORES=1: then mudskipper.exe uses them on an AMD processor with two kinds of
# cores (Zen 4c/5c laptop parts) and still leaves them off on one of one kind.
$cpu = Get-CimInstance Win32_Processor -ErrorAction SilentlyContinue | Select-Object -First 1
if ($cpu -and $cpu.Manufacturer -eq 'AuthenticAMD' -and $env:MUD_AMD_HYBRID_CORES -ne '1') {
    if ($SlowCores) { Write-Host "AMD processor ($($cpu.Name.Trim())): the game's threads stay off the E-cores." }
    $SlowCores = $false
}
if ($SlowCores) { $settings.MUD_TITLE_SLOW_CORES = '2' }
# The game's own graphics levels at medium where the console has them higher (F1 can change them while playing).
# -LowGraphics: those levels at their lowest (the sun's shadows at 1, its smallest);
# -HighGraphics: above the console's (3; volumetrics and water as the console has them), but the sun's and the local
# lights' shadows and the textures at the console's 2: at 3 they overfill the game's fixed 2.2 GB heap and the game
# stops itself within seconds (the launcher's High, apps\mudskipper\src\launcher\choices.rs, 2026-12-06).
if ($LowGraphics) {
    $settings.MUD_TITLE_QUALITY = 'directionalShadowQuality=1,localShadowQuality=0,hairQuality=0,mirrorQuality=0,tessellation=0,textureQuality=0,volumetricsQuality=0,waterQuality=0,decalQuality=0,particleLightingQuality=0,waterLightingQuality=0,waterSimulationQuality=0'
} elseif ($HighGraphics) {
    $settings.MUD_TITLE_QUALITY = 'directionalShadowQuality=2,localShadowQuality=2,hairQuality=3,mirrorQuality=3,tessellation=3,textureQuality=2,decalQuality=3,particleLightingQuality=3,waterLightingQuality=3,waterSimulationQuality=3'
} elseif ($MediumGraphics) {
    $settings.MUD_TITLE_QUALITY = 'directionalShadowQuality=1,localShadowQuality=1,hairQuality=1,mirrorQuality=1,tessellation=1,textureQuality=1,volumetricsQuality=1,waterQuality=1,decalQuality=1,particleLightingQuality=1,waterLightingQuality=1,waterSimulationQuality=1'
}
if ($Log) {
    $name = 'play-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + $(if ($Cbv) { '-cbv' } elseif ($Fast) { '-fast' } else { '' }) + $(if ($SoftPages) { '-softpages' } else { '' }) + '.log'
    $settings.MUD_LOG_FILE = Join-Path $userDir "logs\$name"
    Write-Host "Log: $($settings.MUD_LOG_FILE)"
}
if ($StreamLog) {
    $dir = Join-Path $userDir 'logs'
    New-Item -ItemType Directory -Force $dir | Out-Null
    $settings.MUD_DSTORAGE_LOG = Join-Path $dir ('stream-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '.log')
    Write-Host "Streaming log: $($settings.MUD_DSTORAGE_LOG)"
}
# (A name of before 2026-12-03, VICTORY_*, is taken as its MUD_* one.)
foreach ($k in $More.Keys) { $settings[($k -replace '^(?i)VICTORY_', 'MUD_')] = $More[$k] }

# (PowerShell names are not case-sensitive: $Mudskipper, the parameter, is
# this same variable, so the default is taken only when none was given.)
if (-not $Mudskipper) { $Mudskipper = Join-Path $PSScriptRoot "..\target\$Build\mudskipper.exe" }
$mudskipper = $Mudskipper
Write-Host "mudskipper.exe: $mudskipper"
if (-not (Test-Path $mudskipper)) { Write-Host "No $mudskipper. Build it first (README.md)."; exit 1 }
if (-not $Warm -and -not $Shaders -and -not (Test-Path $Exe)) { Write-Host "No $Exe."; exit 1 }
# (Other settings left over in this window go, under their old VICTORY_* names too; where your
# files are stays.)
$paths = 'CONFIG', 'GAME_DIR', 'CACHE_DIR', 'DATA_DIR', 'FIDELITYFX_DIR'
$inherited = @(Get-ChildItem Env:MUD_*, Env:VICTORY_* | Where-Object { ($_.Name -replace '^(?i)(MUD|VICTORY)_', '') -notin $paths })
foreach ($entry in $inherited) { Remove-Item "Env:$($entry.Name)" }
foreach ($k in $settings.Keys) { Set-Item "Env:$k" $settings[$k] }
# The FidelityFX DLLs (FSR 3.1 upscaler, frame generation): bin\fidelityfx-2.4.0
# in this repository when nothing else names their folder (MUD_FIDELITYFX_DIR,
# or mudskipper.toml's [paths].fidelityfx_dir, which this leaves alone).
$ffx = Join-Path $PSScriptRoot '..\bin\fidelityfx-2.4.0'
$config = if ($env:MUD_CONFIG) { $env:MUD_CONFIG } else { Join-Path $PSScriptRoot '..\mudskipper.toml' }
if (-not $env:MUD_CONFIG -and -not (Test-Path $config)) { $config = Join-Path $PSScriptRoot '..\victory.toml' }   # its old name
$ffxNamed = (Test-Path $config) -and (Select-String -Path $config -Pattern '^\s*fidelityfx_dir\s*=' -Quiet)
if (-not $env:MUD_FIDELITYFX_DIR -and -not $ffxNamed -and (Test-Path $ffx)) {
    $env:MUD_FIDELITYFX_DIR = (Resolve-Path $ffx).Path
}
$discarded = $inherited | Where-Object {
    $_.Name -notin $More.Keys -and -not $_.Value.Equals([Environment]::GetEnvironmentVariable($_.Name))
} | Sort-Object Name
if ($discarded) {
    Write-Host "Discarded inherited values for $($discarded.Name -join ', '). Use -More to pass them explicitly."
}
Push-Location (Join-Path $PSScriptRoot '..')   # mudskipper.toml is looked for here
try {
    $jobsArg = @(if ($Jobs -gt 0) { '--jobs', "$Jobs" })
    if ($Shaders) {
        & $mudskipper shaders @jobsArg
    } elseif ($WarmAll) {
        & $mudskipper warm @jobsArg
    } elseif ($Warm) {
        & $mudskipper warm --used @jobsArg
    } else {
        $Exe = (Resolve-Path $Exe).Path
        $consoleArg = @(if ($Console) { '--console', $Console })
        & $mudskipper run $Exe --execute @consoleArg
        # How the process ended, in the log too: an abort or failed allocation (0xC0000409), a stack
        # overflow (0xC00000FD), an access violation (0xC0000005), Ctrl+C or the console closed
        # (0xC000013A), the device lost (0x887A0005), ended from outside, e.g. Task Manager (1).
        $code = $LASTEXITCODE
        if ($null -ne $code) {
            $hex = '0x{0:X8}' -f $code
            $how = switch ($hex) {
                '0x00000000' { 'ended normally' }
                '0xC0000409' { 'a fast fail: an abort (Rust: a failed allocation or a panic while panicking), or the C runtime''s' }
                '0xC00000FD' { 'a stack overflow' }
                '0xC0000005' { 'an access violation' }
                '0xC000013A' { 'Ctrl+C or the console window closed' }
                '0x887A0005' { 'the host GPU device was lost' }
                '0x00000001' { 'ended from outside (Task Manager and the like) or an error' }
                default { 'see the log''s last lines' }
            }
            $line = "mudskipper.exe exited with $hex ($how); it was $mudskipper"
            Write-Host $line
            if ($Log) {
                $stamp = (Get-Date).ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss.ffffff'Z'")
                Add-Content -Path $settings.MUD_LOG_FILE -Value "$stamp  INFO play.ps1: $line" -Encoding utf8
            }
        }
    }
} finally {
    Pop-Location
    # The settings go with the run: left in the window, a later mudskipper.exe started by hand
    # (a warm) took MUD_LOG_FILE along and wrote over the run's log.
    foreach ($k in $settings.Keys) { Remove-Item "Env:$k" -ErrorAction SilentlyContinue }
}
