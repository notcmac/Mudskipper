# Memory plan: no collapses, VRAM ≤ 12 GB, RAM ≤ 20 GB (2026-12-13)

The user's targets (2026-12-13): **VRAM at or under 12 GB and RAM at or under 20 GB at all
times**, including fast driving in traffic, with no loss of visual fidelity and no new visual
bugs. The user suspected "we don't empty out the VRAM and/or RAM frequently enough".

The plan rests on three read-only investigations of the session logs (49 play logs plus the
saved drives D, E, F, A2), with the fast drive of 15:38-15:41 today (play-1797176300) as the
main case.

## Status 2026-12-13 evening

The user's fast drive with the memory set (play-1797187682): no collapse, 45 fps on average,
no errors. The user: "its really good now", then "lets make what we have right now default".
On by default since then (each still turns off with `0` or `off`; the numbers with `0` or
their old value):

- A1: `MUD_TEX_FOLLOW_TITLE`, `MUD_TEX_FOLLOW_LEVELS`, `MUD_TEX_FAMILY_SHARE`,
  `MUD_DEDUPE_EVERY_MS` (2000 when unset), `MUD_RT_WORK_REUSE`, `MUD_RT_HELD_TRIM`,
  `MUD_LAZY_TWINS`, `MUD_WINDOWS_FOLLOW_TITLE`, `MUD_HASH_POOL`, `MUD_ALLOCATOR_TRIM`,
  `MUD_REC_PICTURES_GB` (1 when unset; `4` was the old value).
- B1 `MUD_TEX_FREE_REPLACED`, B3 `MUD_POOL_HOLES`, B4 `MUD_RAM_AIM_MB` (19000 when unset
  since the 20:43 drive below; 17000 before).

From the stutter review, after the user's stutter drive ("yea i tested and its really good";
the user: make them default):

- `MUD_HEAP_PRIORITY` (residency priorities by tier on our heaps).
- `MUD_DSTORAGE_LIGHT_SUBMIT` (the game's DirectStorage submit wakes one worker, no
  allocation for a batch).
- `MUD_INFLATE_CACHE_MB` (384 when unset: decoded zlib reads kept in RAM, none kept over the
  RAM aim).
- `MUD_DENORMALS` (flush-to-zero and denormals-are-zero on the game's threads).
- Paced block release (no switch): empty blocks go back to the system at most 2 every
  100 ms, let go on a thread of their own, never under a pool's lock.
- `MUD_VRAM_OTHERS` is **off** by default (a micro hitch every 5 s: +4.6 ms on each sample's
  frame); `1` turns it on.

From stutter round 2, after the user's drive of 20:43-20:46 with both set (0 errors; RAM
16.7 GB; the user: "yes make them defaults"):

- `MUD_STAGE_BURST`: on by default since 2026-12-13 (the user's drive 20:43: staging made by
  takers 1 block in 3 ms vs 94 ms, longest 47 ms, in the drive before; the user: make them
  defaults).
- `MUD_RAM_AIM_MB`: 19000 by default since 2026-12-13 (17000 put the staging in hold mode
  and starved the inflate cache in the 20:02 drive; RAM 16.7 GB at 19000; the user's target
  is ≤20 GB).

Not default:

- **B2 `MUD_VRAM_TIERS` stays off.** Its drives showed three bugs: black buildings, a
  purple roof, and the whole screen flashing. Its latest source fix builds and passes the
  workspace's unit tests, but has not been tested in a drive.
- `MUD_VRAM_BUDGET_CAP_MB` (the fake budget for test runs) stays unset; `MUD_VRAM_STEPS`
  (a diagnosis) stays off.
- `MUD_WINDOWS_PC_READY` (stutter round 2) stays off: it never triggered in the 20:43 drive,
  so there is no evidence for it yet.

## 1. What happens in a collapse (the fast drive, 15:40-15:41)

| time | ours / budget (GB) | texture copies (holes) | title's texture pool | RT | fps |
|---|---|---|---|---|---|
| 15:40:29 | 14.7 / 23.7 | 4.2 (0.2) | 3.6 | 1.3 | 47 |
| 15:40:44 | the budget flips 23.7 ↔ 21.2 about 12 times in 2 s (other programs: desktop, Discord, browser) | | | | |
| 15:40:50 | 17.2 / 21.2 | 5.7 (0.0) | 3.3 | 1.7 | 46 |
| 15:41:10 | 21.0 / 21.6 | 8.9 (0.1) | 3.3 | 2.1 | 35 |
| 15:41:20 | 21.6 / 21.6 | 6.1 (2.3) | 3.3 | 2.8 | 19 of 23 looks over the budget |
| 15:41:21-26 | | 2.8 (4.9) | 3.0 | 1.5 | **6-10 fps, 150 ms a frame on the card** |

The chain, in order:

1. **Our texture copies grow 2.4-2.9× the title's own pool.** The title streams about
   250-300 MB/s of textures while driving fast. Its pool stays at 3.3-3.7 GB; ours went
   4.2 → 8.9 GB in 30 s. What filled it (census 15:41:12): stale copies the title had already
   given to another texture (1.8 GB), more than one copy at one address (2.0 GB, overlapping),
   levels the title no longer views (1.3 GB).
2. **Release is by age, not by event.** Dead copies go only after 10 s unused (over the line)
   or 30 s (the 12 GB aim, which also switches itself off when the real line drains). Dead
   memory ≈ stream rate × delay = 250 MB/s × 10-30 s = 2.5-7.5 GB. The "follow the title"
   switches that free a copy at the unmap exist but are off.
3. **No headroom.** New textures are admitted up to 93% of the budget as last read
   (22.1 GB of 23.7). Windows then cuts the budget to 21.2 GB in one step when another
   program takes card memory.
4. **Releases that give nothing back.** Copies let go inside 32 MB blocks that stay leave
   holes (up to 4.9 GB). The system's count does not fall; the repack is too slow.
5. **The reaction overshoots.** 33,807 textures made small for lack of room regrow at full
   size in about 5 s as soon as holes appear. RT build memory spikes +1.5 GB at the same time.
6. **Over the budget, Windows pages our memory on every submission** (60-114 ms waits on the
   submission lock in drive E, 150 ms a frame on the card here). Getting just under the
   budget does not recover: demoted memory is not promoted back for 20 s or more (drive E).

**The user's suspicion is right for texture copies, windows and RT build memory.** It is not
right for the steady owners (alias pool, buffers, swap chain), which have nothing left to
empty. Releasing dead copies sooner costs almost nothing: in the fast drive only 6-47 MB/s
was asked for again.

RAM did not collapse in any log. Its peaks are 17.7-18.7 GB (Task Manager's number), and
4 GB more while F2 pictures record. The 30-39 GB "commit" in the F1 panel is mostly the card's
memory, which the AMD driver charges to our process: it is not RAM.

## 2. Where the memory should go

### VRAM (steady, in traffic, 4K output, RT on)

| Owner | Now steady | Burst peak | **Target** | Lever |
|---|---|---|---|---|
| Texture copies (blocks) | 4.8-5.1 | 8.7-9.2 | **4.0** (≤1.15× the title's pool, holes ≤0.3) | steps A1, B1, B3 |
| Windows the CPU writes on the card | 2.9-3.1 | 3.6 | **1.4** | A1, B2 |
| RT structures and build work | 1.1-1.35 | 2.8-3.6 | **1.0** (burst ≤1.3) | A1 |
| Targets and depth with their own memory | 1.3 | 1.3 | **1.0** | A1, C2 |
| Alias pool | 0.96 | 1.0 | 0.96 | — |
| Buffers' card sides | 1.21 | 1.21 | 1.2 | — |
| Textures shaders write | 0.28 | | 0.28 | — |
| Hash buffers | 0.18 | | 0.05 | A1 |
| Swap chain and upscaler | 0.34 | | 0.34 | — |
| 32-bit twin, descriptor heaps, rings | 0.42 | | 0.40 | — |
| Unknown (driver, pipelines, command memory) | 1.0 | 1.9 | **1.0** (to be named) | A1 (`MUD_VRAM_STEPS`) |
| **Total** | **14.5-15.3** | **20.8-21.6** | **≈11.6** | |

The ≈11.6 GB target leaves only ≈0.4 GB for bursts, so the hard control in B2 is what keeps
12 GB *at all times*; the other steps lower the baseline it works from.

### RAM (measured as "commit less the card's", shown beside Task Manager's number)

| Owner | Now steady | Now peak | **Target steady** | **Target peak** |
|---|---|---|---|---|
| Title (pager arena and its heaps; not cut) | 6.2-6.6 | 7.9 | 6.5 | 7.5 |
| Images | 0.55 | 0.6 | 0.55 | 0.6 |
| mimalloc | 1.9-2.0 | 2.1 | 1.5 | 1.8 |
| Rust big blocks | 1.45-1.5 | 1.53 | 1.2 | 1.4 |
| D3D12 upload (staging, scratch) | 0.44 | 0.95 | 0.4 | 0.6 |
| Copies' CPU sides and windows | 0.9 | 1.8 | 0.8 | 1.1 |
| Read-back and other | 0.1 | 0.15 | 0.1 | 0.15 |
| Unknown (driver, command memory, heaps, stacks) | 4.5-4.9 | 6.5 | 4.5 | 5.0 |
| F2 pictures (while recording) | 0-4.1 | 4.1 | ≤1.0 | 1.0 |
| **Total** | **16.0-16.9** | **18.7 (+4 recording)** | **≈16.5** | **≈18.5-19** |

## 3. The plan

Times are Claude's wall-clock time. Each step ends with tests, clippy and the asset policy;
user drives are separate (about 3-5 min each, the same fast route with Discord and a browser
open, since other programs' card memory is what triggers the budget cut).

### Phase A: switches that already exist (no code)

**A1. One "memory set" drive.** Everything already built and off by default:

| Switch | What it does | Expected |
|---|---|---|
| `MUD_TEX_FOLLOW_TITLE=1`, `MUD_TEX_FOLLOW_LEVELS=1` | free a copy 2 frames after the title unmaps it; cut levels it dropped | −2.5 to −4.5 GB at burst peaks |
| `MUD_TEX_FAMILY_SHARE=1`, `MUD_DEDUPE_EVERY_MS=2000` | share format twins; find stale copies every 2 s instead of 10 s | included above (twins ≈0.46 GB) |
| `MUD_RT_WORK_REUSE=1`, `MUD_RT_HELD_TRIM=1` | reuse RT build memory on its list; trim dropped structures | −0.9 to −1.4 GB of spike |
| `MUD_LAZY_TWINS=1` | make shadow-map colour twins only when needed | −0.2 to −0.3 GB |
| `MUD_WINDOWS_FOLLOW_TITLE=1` | let go of windows over memory already copied as textures | −1.0 to −1.7 GB |
| `MUD_HASH_POOL=1` | smaller hash buffers | −0.15 GB |
| `MUD_ALLOCATOR_TRIM=1` | remake idle command allocators | −0.2 to −0.6 GB RAM |
| `MUD_VRAM_STEPS=1` | name the unknown 1-1.9 GB | (diagnosis) |
| `MUD_REC_PICTURES_GB=1` | F2 pictures keep 1 GB, not 4 | −3 GB RAM while recording |

The user turned the texture set off earlier for "no fps gain". Its gain is memory: the
user's own comparison was 15.6 GB with it against 19.9 GB without. The green/blue ground
seen at the time came from the other switches in that batch, not these.

Pass: the fast drive stays under the budget at every look, texture copies ≤1.7× the title's
pool, no fps under 15. Look for: stale or wrong textures (the risk is a page a texture shares
with its neighbour; `_LEVELS` fixed that on foot, traffic is unconfirmed).

What passes becomes the default after the user's OK. Claude time: 15 min to set up, 30 min to
read the log. User: one drive.

### Phase B: code, in order of effect

**B1. Free stale copies at the moment they are replaced** (≈2 h).
When a new texture is made at an address that already has a copy, the older copy that no
slot or list holds goes after about 4 frames unused, instead of waiting for the 10 s census
plus 2 s. It uses a lookup by address at creation, far cheaper than running the 21-109 ms
census more often. Expected: dead copies about 0.15 GB instead of up to 4.7 GB. No visual
risk: these copies can no longer be drawn.

**B2. A hard 12 GB control with tiers** (≈2-3 h, plus the fake cap below).
The line is `min(12 GB, the lowest budget in the last 60 s − max(1.5 GB, budget/12))`, so a
budget cut by another program never catches us at 93%. Tiers:

| Tier | VRAM | What runs |
|---|---|---|
| Green | under 10.5 GB | today's rules plus B1 |
| Warn | 10.5-11.25 | sweep every 500 ms; unheld copies unused 5 s go; windows idle 10 s; our buffers trimmed after 2 s |
| Reclaim | 11.25-11.75 | sweep every 250 ms; 2 s idle; least-recently-used copies only up to the overshoot, capped 512 MB/s; fast repack |
| Emergency | over 11.75 | also copies only slots hold that have been unused 30 s or more (re-pointed; a gray stand-in may show for one frame if drawn again) |

- No new 32 MB block past the line: new textures go into holes first, then are made at the
  levels that fit (the title's own lower levels, for a few seconds), never a lower setting.
- Regrowing small textures is limited to about 256 MB/s and only below the warn line (this
  removes the 33,807-texture spike).
- Recovery rule: when the card's frame time jumps over 3× its median near the line, drain to
  the line − 3 GB so Windows promotes our memory back (drive E shows just under is not enough).
- A growth predictor starts the reaction early when our use rises faster than 100 MB/s toward
  the line.
- This replaces today's squeeze (`MUD_VRAM_SQUEEZE`), keeping what worked (it prevented the
  A2 collapse) and dropping what didn't (releasing still-hot copies, which caused re-uploads).
- New test tool `MUD_VRAM_BUDGET_CAP_MB` (≈30 min): a fake budget, so Claude can reproduce a
  collapse in standing runs without a user drive.

**B3. Holes: give memory back for real** (≈3-4 h).
Place streamed copies made in the same second in the same blocks (they die together), or use
8-16 MB blocks for streamed textures; scale the repack with the tier (up to 8 blocks per
250 ms in Reclaim); prefer releases that empty a whole block. Expected: holes ≤0.4 GB instead
of up to 4.9 GB. No visual change; it costs some card copy bandwidth.

**B4. A RAM aim** (≈1.5-2.5 h).
New `MUD_RAM_AIM_MB` (17000; 19000 by default since the 20:43 drive, see the status above), measured as commit less the card's. Today every RAM policy keys
off *free PC memory* (12 GB free = keep everything), which never engages on a 64 GB PC, so the
caches never empty. Above the aim: idle limits 10 s / 2 s, windows kept to their budget, the
staging cap made hard (it refuses nothing today; peaks 800 MB against 288), staging kept for
refreshes dropped (kept 5 min today), kept big blocks emptied, mimalloc collected. Expected:
−1 to −2 GB at bursts. Before coding, a no-code trial: `MUD_RAM_IDLE_S=30;
MUD_WINDOW_BUDGET_MB=1024; MUD_WINDOWS_PC_MB=1536; MUD_STAGE_POOL_MB=64`.

**B5. Show the right numbers** (≈30 min).
The F1 panel shows "Commit", which includes the card's memory (29-39 GB), so it looks like
RAM is far over. Show "RAM" (Task Manager's number) and "RAM without the card's" instead, and
the VRAM tier from B2.

### Phase C: after B, if the targets aren't met yet

- **C1. mimalloc's share:** two runs on one route, one with `MUD_MIMALLOC=0`. If it costs
  about 1 GB, purge faster and collect when translation threads go idle (≈1 h).
- **C2. Shadow-map depth copies:** free own-memory depth textures when the title reuses their
  memory (≈1-2 h, −0.2 to −0.3 GB).
- **C3. Windows to PC memory in Reclaim only** (`MUD_WINDOWS_AIM_LINE`): it cost about 3 ms
  of card time a frame before, so only as a last tier, with a frame-time check.
- **C4. Our own cold-memory residency** (`Evict` / `SetResidencyPriority`): the collapse study
  ranks it high, the VRAM study advises against it (anything a shader can reach through the
  bindless slots must stay resident or the device is lost). Only if B1-B3 leave collapses.
  About 1-1.5 days.
- **C5. RAM safety net** `MUD_WORKING_SET_MB=20480`, only once real use is ≤18 GB.

### Not doing (measured to be worse, or a fidelity loss)

- Smaller texture levels or a smaller title streaming budget (fidelity rule).
- `MUD_WINDOW_KB=1024` with `MUD_WINDOW_UNION` (more memory, run 19).
- `MUD_TEX_RAM_RELEASE` (3 MB saved; 5,888 of 5,948 pages filled again).
- A shorter window quarantine (0-16 MB waiting; it guards against device loss).
- Just shortening the idle timers everywhere: releases more but makes holes, and hot copies
  get re-uploaded (the old squeeze's 25 s slowdown).

## 4. Order and time

| Step | Claude time | Waits on the user |
|---|---|---|
| A1 memory set (+ B5 numbers in the same build) | ≈15 min set-up + 10 min log read (B5 ≈15 min) | 1 fast drive |
| B1 stale copies at replacement | ≈20-30 min | — |
| B2 12 GB tiers + fake budget cap | ≈40-55 min | — (fake cap runs are Claude's own) |
| B3 holes and placement | ≈40-55 min | 1 fast drive after B1-B3 |
| B4 RAM aim | ≈25-35 min | (same drive) |
| C items as needed | ≈20-60 min | 1 drive |
| **Total** | **≈2-2.5 h wall clock** (helpers in parallel; re-estimated 2026-12-13 from measured durations) | **2-3 drives** |

## 5. How each drive is judged

- `video memory policy (MUD_VRAM_POLICY)`: "in the last N looks: 0 over the budget".
- `VRAM by owner (MUD_VRAM_LEDGER)`: total ≤12 GB at every look; blocks, holes, RT, windows.
- `texture copies against the title's page map`: "times the pool's use" ≤1.7 (target 1.15).
- `textures the card had no room for`: few made small, no regrow spikes; "made again" under
  50 MB/s.
- The RAM census: "private commit less the card's" and the private working set ≤20 GB
  (target ≤19 at peak).
- The fps line's "on the GPU" ms; no fps under 15 with more than 2,000 draws.
- Pictures every second reviewed for stale, gray or blurry textures (fidelity check).
