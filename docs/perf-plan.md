# Performance plan: a stable 35–40 fps on the RX 7900 XTX

Written 2026-12-01 from five in-game recordings (`%LOCALAPPDATA%\mudskipper\recordings`), the F1 card-cost panel, and a read of the code. File references are relative to `crates/mudskipper-gpu/src/` unless they name another crate.

Every number below is marked by where it comes from:
- **[rec]** measured in our recordings this week;
- **[note]** quoted from older measurements in code comments or `docs/card-time.md` / `docs/findings.md`;
- **[unknown]** not measured yet.

---

## 1. Goal and budgets

| Target | Frame time | Status |
|---|---|---|
| Solid 40 fps (stretch) | **25.0 ms** every frame | far |
| Solid 35 fps (accepted) | **28.6 ms** every frame | far |
| Stability | no frame over 1.6× the typical, no periodic stutter | stutter fix built, not yet confirmed |

"Solid" means the 1% low, not the average, meets the target.

### Where we are [rec]

| Measure | Value |
|---|---|
| Mean frame | 34.6–40.5 ms (24.7–28.9 fps) |
| 1% low | 13.8–16 fps |
| Graphics card busy | 99–100% of the time, 37–41 ms a frame |
| Of that, the game's own commands (timed) | 28.6–32.2 ms |
| Of that, everything else | ~8.5 ms (ours, the game's untimed copies and clears, idle-with-work-queued) |
| Our line's thread (`queue/behind.rs`) | ~30 ms a frame: ~17 ms submitting, ~8 ms waiting for the card, ~5 ms untimed |
| A present's wait in our line | ~22 ms after the game asks |
| Doubled frames | every ~30 frames, ~1 a second (cause found, fix built: §4) |

**The card is the limit.** To reach 28.6 ms it must lose about 10 ms per frame, and about 14 ms for 25 ms, with margin for heavy scenes (45–60 ms today). Once the card is faster, the CPU path is next: our line does ~22 ms of real work per frame, so it must also come down to stay under 25 ms.

### Budget per part (what "done" looks like)

| Part | Now | For 35 fps | For 40 fps |
|---|---|---|---|
| Card: the game's commands | 29–32 ms | ≤ 22 ms | ≤ 19 ms |
| Card: everything else | ~8.5 ms | ≤ 5 ms | ≤ 4 ms |
| Line thread: work per frame (no waits) | ~22 ms | ≤ 22 ms | ≤ 18 ms |
| Heavy-scene peaks | 45–60 ms | ≤ 28.6 ms | ≤ 25 ms |

---

## 2. Ground rules (so nothing breaks)

1. **Every change is behind a `MUD_*` switch.** "Off" must be exactly the old behaviour, so any regression can be ruled in or out by flipping one switch. A default only flips after a recording confirms it. Switches this plan proposes are written without their prefix (`CARD_SYNC_AHEAD`, not yet a `MUD_` switch) until the code reads them: the repository's switch test fails on a document naming a `MUD_` switch nothing reads.
2. **One change, or one tightly related group, per build.** Then a recording. Two changes in one build make a result impossible to attribute.
3. **Every build passes the full gate:** clippy (default and all features), all tests (default and diagnostics), release build. New logic gets unit tests that pin down its rules: the results-area halves have three, for example.
4. **Pure logic is pulled out of the D3D12 code** (like `ResultsArea` in `host.rs`) so it can be tested without a graphics card.
5. **Shader translator changes change the shader cache key.** The first start after one re-translates every shader, which means a long load once. These are batched together where possible, and the plan says when a build does this.
6. **Changes that affect the picture get a visual check** on a fixed list of scenes:
   - the blue-bottomed bridge;
   - faces close up;
   - an interior;
   - cars in daylight;
   - foliage;
   - shadows at sunset;
   - water.

   You take F1 screenshots with the switch on and off; if anything differs, the switch stays off until it's understood.
7. **Rewrites are allowed when a fix needs one.** A rewrite goes in as a second path beside the old one, behind a switch. The old path is deleted only after the new one has been the default for several recordings without problems.
8. **Live switches where possible** (`live.rs` entries in the F1 menu), so on/off can be compared inside one recording. The recording writes a SETTING line at the moment of the switch.

---

## 3. The measure loop

### Recording procedure (same every time)

So that recordings can be compared with each other, use one fixed route:
1. Before starting: F1 → Performance → "SHADER COSTS ON THE CARD" → **MEASURE**. It costs a little card time but it's needed for per-pass numbers.
2. **F2** to start.
3. **30 s standing still outdoors** in a busy spot (baseline). F4 when done.
4. **60 s driving the same loop of streets**. F4 when done.
5. **30 s walking indoors**. F4 when done.
6. Anything that stutters: F4 right after it.
7. **F2** to stop.

### What I read in every recording

1. Summary: mean, 1% and 0.1% lows, share of frames slower than 35 and 40 fps (§5, step 0.2).
2. Header: the active cap, upscaler profile and switches (§5, step 0.1), so I'm never guessing what the run used.
3. Doubled and HITCH frames: their present times, the line's waits, the card waits by reason.
4. Card time: the game's commands by kind and family; our own work by category (§6, Phase 2).
5. Per segment (between F4 marks): standing, driving and indoors separately, since each stresses something different.

---

## 4. Phase 1: Stability — remove the periodic stall (fix built, needs a recording)

**Cause [rec].** Every ~30 frames our submitting thread waited ~21 ms "for the card: lists in the air" instead of the usual ~8 ms. That made one present late, followed by two frames shown close together.

**Where.** The result area for the compare of our copies in the card's memory is a 1 MB buffer: `CardWork::differs`, `RESULTS` in `host.rs`. It filled ~4,400 dwords a frame, and started over only when no plan at all was out, which never happens while the card is busy. At half full, `card_results_low()` called a full settle: wait for everything on the card.

**Fix built (21:51).**
- `ResultsArea` in `host.rs`: two halves taken in turn. A full half hands over to the other, whose plans were done long ago, so nothing is waited for.
- Switch: `MUD_CARD_RESULTS_HALVES` (on); `0` restores the single area exactly.
- Three unit tests.

**Recording check.**
- Doubled frames (draws ≥ 1.6× the median, next frame < 0.6×) should drop from ~1 a second to almost none.
- On those frames, "waited for the card: lists in the air" should no longer jump to ~21 ms.
- The 1% low should rise.

**If doubled frames remain,** the next suspects, in order:
1. **"Title memory read" waits [rec]:** 4–12 ms, in 31–42% of frames. The game reads memory a flight in the air writes, so we wait for that flight (`relay_wait(WHY_READ)`, `host.rs` around 6787-6803).
2. **The 256-lists cap counts lists until they are *landed*, not just run** (`host.rs` ~6145-6153 vs ~4413). The relay's landing time is added to every "lists in the air" wait.

Both are covered in Phase 5.

---

## 5. Phase 0: Make every recording self-describing (small; next build)

Done first because every later phase depends on reading the recordings correctly.

### 0.1 Header: what the run used

In `overlay/record.rs` `start()`, write after the existing "Settings changed" line:
- **Frame cap:** `live::FRAME_INTERVAL_SET` and `FRAME_INTERVAL_MS`. Our launcher defaults to **33.333 ms (a 30 fps cap)**; 40 fps needs 25.000 or 0.
- **Picture:** upscaler and profile (`overlay::upscaler()`), output size, frame generation on or off.
- **Title quality** (`MUD_TITLE_QUALITY` as applied).
- **Switches that change performance**, as set:
  - `MUD_MESH_REAL_COUNTS`, `MUD_MESH_SPLIT`
  - `MUD_PRECISE_BARRIERS`, `MUD_TARGET_BARRIERS`, `MUD_JOIN_BARRIERS(_MORE)`, `MUD_JOIN_CLAMP_BARRIERS`
  - `MUD_INDIRECT_BATCH(_WIDE)`, `MUD_CLAMP_SCAN`
  - `MUD_AMBIENT`, `MUD_CARD_AWAKE`, `MUD_CARD_RESULTS_HALVES`
  - `MUD_RELAY`, `MUD_RELAY_COPY`, `MUD_UP_QUEUE`, `MUD_SEND_STAGE`, `MUD_THIN(_THREADS)`, `MUD_JOIN_PARTS`, `MUD_LATE_WAIT_LISTS`, `MUD_SUBMIT_PREP`
  - `MUD_LEGACY_MUL`, `MUD_CARD_ALL`
- **Shader costs measuring:** on or off at the start. It's already marked per second.

Read through one list of names, so adding a switch to the header is one line.

**Test:** the header text for a fixed set of values.

### 0.2 Summary against the targets

Add to `summary()`:
- "Slower than 40 fps (25.0 ms): X% · slower than 35 fps (28.6 ms): Y%".
- "Doubled frames: N", using the same rule as my analysis script, kept in the recorder: draws ≥ 1.6× the median of the 10 before, and the next frame < 0.6×.
- Per segment between F4 marks: frames, mean, 1% low, and the share slower than 35 and 40 fps.

**Tests:** summary lines for fixed frame lists, extending the existing summary test.

### 0.3 Give the two waits that share "lists in the air" their own names

`WHY_MOST` today covers both:
- the 256-lists cap (`relay_wait` until fewer than 256);
- the results-area full settle (`card_results_low`).

Add a reason for the second. `LATE_STATS` has its later places in use, so the WHY places get their own array, `LATE_COUNTS`, and `LATE_STATS` keeps only the totals; the `WHY_*` numbers stay.

Update:
- the frame-rate log line;
- `WAITS_SO_FAR` and `waits_so_far()`;
- the recorder's `WAITED_FOR` labels.

**Test:** the recorder's label list and the per-frame text.

### 0.4 Time the untimed ~5 ms of the line

`behind.rs` `step()` gets a running total (`SO_FAR`, as for "worked"). It covers:
- unfolding and detaching lists (587-626);
- the take-along / `joinable` loop (894-975);
- the `met()` checks, which can settle on `WHY_VALUE` outside `go()`.

`go()` gets totals for its parts before and after the submission lock:
- `take_given` / `take_coming`;
- `card_steps::cut_for`;
- the present's panel drawing and DXGI `Present`.

The recorder adds a "line parts" section, listing only non-zero parts.

### 0.5 Release-build totals for the submit phases

The submit phases have timers (`SPLIT[..]`) only in diagnostics builds and only per second. Add running totals for the large ones, as with `WAITS_SO_FAR`:
- refreshes;
- the write-watch ask;
- `run_deferred` copies and fills;
- snapshots;
- `card_before`, including its `send_stage::drain()`;
- the preludes.

The cost is one `Instant::now()` per phase per submission.

### 0.6 Frame cap from the F1 menu (no rebuild needed to test)

If our launcher set `MUD_FRAME_INTERVAL_MS` at start, the F1 "Frame interval" entry can raise the cap to 25 ms (40 fps) during play (`live.rs` "Frame rate cap"). Without it set at launch, only slowing down works.

The header (0.1) will show which case a run is in. A 30 fps cap would by itself make 35–40 impossible; the recordings do show stretches above 30, so it may not be what's holding us now **[unknown]**.

**One build for all of Phase 0. Recording check:** the header lists everything; the summary has the 35/40 lines and doubled-frame count; the frame lines show the new parts and reasons.

---

## 6. Phase 2: Time our own work on the card (instrumentation)

**Why.** The ~8.5 ms "not the game's commands" is a mix. Before cutting, each part needs a number. It contains:

| What | Timed now? | Earlier figures |
|---|---|---|
| Card-copy sync: uploads of changed game memory, then hashing (`host.rs` `card_before` ~5339-5522), its own list on the drawing queue | no | "5.4 ms of the card's 30 (342 copies)" [note: `host/send.rs:128-133`]; "269 copies, 76.6 MB, ~5 ms" [note: `host/upq.rs:7-9`] |
| Compare passes (`host.rs` ~5588-5633) | no | 0.58–0.65 ms [note: card-time.md] |
| Fetch of flagged pieces back to PC memory (`relay_card_back` ~5864-5899; on its own copy queue with `MUD_RELAY_COPY=1`) | no | "~630 pieces, 40 MB a frame" [note] |
| Indirect-argument clamps (`indirect.rs:505-602`, `indirect/batch.rs:564+`), each with a full UAV wait | no | 0.66–1.26 ms passes, 2.0 ms with waits [note] |
| Barriers we insert or translate (`list.rs`, `list/groups.rs`, `host/rec.rs`, `host/place.rs` waits around in-place copies) | no | 1.58–2.19 ms (2,500+ calls) [note] |
| Stand-in lighting and mirror passes (`ambient.rs:3450` `after`) | no | 0.6–0.9 ms [note: play.ps1] |
| Texture uploads and in-list copies (`texture.rs` `PreludeUpload`, `alias`, `zeros`; `texback.rs`) | no | [unknown] |
| Depth twins and plane passes (`host.rs` ~2033, ~2131) | no | [unknown] |
| Present copy + overlay (`host.rs` ~11948-12185) | no | 4K copy, small |
| FSR upscale (`mudskipper-hle/src/modules/fidelityfx.rs:800-891`, via `external::record`) | no | [unknown] |
| `MUD_CARD_AWAKE` keep-busy dispatch (~2 ms, own compute queue, `host/awake.rs`) | no | ~2 ms of occupancy |
| The game's own copies, clears and resolves (`list.rs:948-1482`), counted as "ours" today | no | 1.16 ms copies + ~0.8 ms clears [note] |
| Idle with work queued (fence clock vs real busy) | partly (`MUD_CARD_SPANS`) | [unknown] |

### 2.1 Stamps around our work inside the game's lists

Extend `host/costs.rs`:
- `Kind` / `Mark` gain `Own(category)` and `TitleOther` (the game's copies/clears/resolves). Add `own_begin` / `own_end` beside `cost_begin` / `cost_end`.
- Wrap:
  - clamps (`indirect.rs` 587-601, `indirect/batch.rs` 589-606, `host.rs` ~8853 / ~8883);
  - ambient (`ambient.rs` 3590-3929);
  - twins (`host.rs` ~8135 / ~8153);
  - in-list uploads and copies (`texture.rs` ~344 / ~1259, `host/place.rs` 463-488, `texback.rs` 260);
  - the FSR dispatch (`external.rs` 79-81);
  - barrier flushes (`Rec::flush` and the direct `ResourceBarrier` paths);
  - the game's copies/clears/resolves as `TitleOther`.
- **Raise the per-list limit.** Today it is 2,048 pairs, and commands past that are "untimed" (`PAIRS`, `costs.rs:26`); the busiest pass has 1,400–2,200 commands. Make the query heap grow per list, up to 8,192 pairs.

### 2.2 Stamps on our own lists

Begin/end timestamps:
- card-copy sync list, with one more between its uploads and its hashing so the two are separate;
- compare list;
- fetch lists;
- card-steps list (`host/card_steps.rs` ~957);
- preludes (`host.rs` ~8423 / ~8439);
- present list, with stamps between copy, overlay and frame-generation copies.

Use a ring of query slots like `host/spans.rs`. Read them when the plan or flight is done (`card_done`, `flight_let_go`).

### 2.3 Copy-queue stamps

The relay's fetch, upload-ahead and up-queue run on copy queues. Use `D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP` where `CopyQueueTimestampQueriesSupported` is true, reported apart, since it overlaps the drawing queue.

### 2.4 Showing it

- F1 card-cost panel: an "OUR WORK" section by category.
- Recorder: per-second "ours" line, plus means in the summary.
- **Check:** the categories plus the game's commands should add up to the card's busy time within ~1 ms. If not, the gap is idle-with-work-queued, which `MUD_CARD_SPANS=1` measures.

**All of this only while measuring is on** (same switch as shader costs). Off, nothing is recorded.

**Tests:** category sums from fixed stamp pairs, the query heap growing, and the panel text.

**Recording check:** the new section's numbers. They decide the order of Phase 3.

---

## 7. Phase 3: Cut our own card work (target: ~8.5 → ≤ 4–5 ms)

The final order follows Phase 2's numbers. Listed here biggest-expected first.

### 3.1 Card-copy sync off the drawing queue (expected largest)

**Today.** Changed ranges of game memory go up over PCIe to our card copies in a list on the **drawing queue**, ahead of the submission's lists (`card_before`; `host/send.rs` 285-348: one `CopyBufferRegion` per run over 256 B, a scatter dispatch for smaller runs). Then the touched 64 KiB pieces are hashed. While the PCIe copy runs, the drawing queue does nothing else.

**Existing option.** `MUD_UP_QUEUE=1` (`host/upq.rs:219`) moves the PCIe part to a copy queue with a queue-side wait; our launcher sets it to 0. First step: read why in `upq.rs` and the history notes, then A/B it in two recordings.

**Rewrite, if needed: "uploads ahead on the copy queue."**
1. The upload of submission N is recorded and sent on the copy queue as soon as `card_dirty` knows the ranges, before the drawing queue reaches N's lists.
2. The drawing queue waits on the copy queue's fence only right before N's first list that reads those copies (a queue `Wait`, not a CPU wait).
3. The hash passes stay on the drawing queue, or move to an async compute queue with the same fence rule.
4. Staging memory comes from `send::Memory` as now and is released at `card_done`.

| | |
|---|---|
| **Switch** | `CARD_SYNC_AHEAD` (off until confirmed) |
| **Rule that must hold** | The card copy is never read before its upload is done, and never overwritten while a flight that reads the old bytes is in the air. The existing `_flight_guards` / `acquire_flight` already guard the second; the new fence guards the first. |
| **Tests** | Order rules in a pure model: submission, upload, wait, read, as in `ResultsArea`. |
| **Visual check** | The full list: wrong order shows as flicker or stale geometry. In a diagnostics build, `MUD_UPCOPY_CHECK` checks what went up. |
| **Recording check** | "Card-copy sync" category drops on the drawing queue; card busy drops by about that much. |

**Reduce bytes too.**
- Measure bytes and runs per frame (`shadow::CARD_STATS`, now printed only every 5 s, goes into the recorder).
- Check whether the same ranges are sent every frame without change: a write-watch false positive. If so, compare against the last sent bytes before sending.

### 3.2 Fewer full-card waits (barriers and clamps)

> **Measured 2026-12-02 (builds N and O):** our state changes of the title's textures run at ~770 a frame (UAV → read 244, read → UAV 91, depth write ↔ read 87 + 84, copy destination → read 84, render target → read 45).
> - With barrier groups told, the gaps inside lists are: the game's barriers 1.13 ms, ours alone 0.59 ms.
> - Most of our changes are what D3D12's states require, and the game's groups are already precise (`PRECISE_BARRIERS`, `TARGET_BARRIERS`), depth writes apart. Merging ours into the game's sync points would need a guess at each texture's next use, for at most ~0.6 ms: not done.
> - Build O times instead the card's time **between lists** (the BETWEEN line's second part): the ~2.7 ms a frame outside lists, and how many list boundaries make it. The suspicion is the ~29 parts the title's memory-value waits cut a frame into, each a full stop of the card.


**Confirm the barrier set is on.** `MUD_PRECISE_BARRIERS`, `MUD_TARGET_BARRIERS`, `MUD_JOIN_BARRIERS(_MORE)`, `MUD_JOIN_CLAMP_BARRIERS`: the header (0.1) shows it. Off, there are ~750 full drains a frame; on, ~120 [note].

**Then cut the remaining full drains, one source at a time, each behind its own switch:**

| # | Change | Where | Switch | Risk |
|---|---|---|---|---|
| a | A game barrier naming one buffer becomes a barrier for that buffer instead of a global UAV wait | `list.rs:837-843` | `BUFFER_BARRIERS` | medium: an aliasing write elsewhere must still be covered |
| b | In-place copies of game buffers: 2–4 global `wait_for_all` per copy become barriers on source and destination only | `host/place.rs` 346, 431-532 | `PLACE_TARGETED` | medium |
| c | Clamp passes: the null-UAV barrier before each pass waits only for the argument buffers it reads (or none, when nothing earlier in the batch wrote arguments) | `indirect.rs` 575-601, `indirect/batch.rs` | `CLAMP_NARROW` | medium |
| d | Fewer clamp passes: a batch ends after any draw whose shaders "store" (`draw.rs:6229-6233`), and `stores()` counts `s_setpc` / `s_swappc` as a store (`pipeline.rs:417-444`). Count it separately, and end batches only on stores to argument buffers. Split mesh draws carry their split factor so they batch too (`draw.rs:6417-6433`). | as listed | `BATCH_ON_ARG_STORES`, `BATCH_SPLIT` | medium |
| e | Try the existing `MUD_CLAMP_SCAN=1` + `MUD_INDIRECT_BATCH_WIDE=1` (1.26 ms on replay [note]) | existing | existing | low |

**Recording check:** "barriers" and "clamps" categories; the per-second batch-pass counts by reason.

### 3.3 Stand-in lighting and mirror passes (0.6–0.9 ms)

- `ambient.rs:3336`: every pass is followed by a global UAV barrier (a full drain). Replace these with barriers on the resources the next pass reads (`AMBIENT_NARROW`).
- Merge passes that read and write different targets into one dispatch where possible.
- Outdoors: confirm the existing fast paths (`gs_mglobal_open`, `view_open`) skip the full-resolution passes when nothing would change.
- **Visual check:** interiors, the bridge, faces.

### 3.4 The keep-busy dispatch

`MUD_CARD_AWAKE=1` (our launcher) runs a ~2 ms dispatch continuously on its own compute queue to keep the card's clocks up. On a card that's busy 99% of the time it may only take time from the game. **One A/B recording** (0 vs 1; it is not live, so two runs on the same route). Keep whichever is faster.

> **Live since build N (2026-12-02):** F1 → Frame pacing → *Keep the card awake*, starting as the launcher gives it. One recording settles it: on, then off, then on, each stretch compared. While it runs the card line reads 100 % busy whatever the card does; off, the card's own idle time between submissions shows. Build M's BETWEEN line put 1.8 ms a frame inside lists (1.23 ms of it our 390 state changes) and ~2.7 ms between lists, part of which may be idle time the keep-awake job hides. Build N also splits our state changes by the states they go between (the STATES line), for the cut that follows.

### 3.5 Compare and fetch

- With the halves fix, the compare no longer forces waits. It still reads ~32 MB of "looked" ranges a frame with `MUD_PICKED_WRITES=2` (`picked.rs:73`).
- Measure (Phase 2). If large, compare only ranges a shader actually bound for writing this submission, not every declared range.

### 3.6 The game's own copies and clears

> **Measured first, build M (2026-12-02):** the recording's new BETWEEN line (every costs window, card measuring on) gives the card's time between timed commands inside a list, by what the list recorded there:
> - copies (and resolves);
> - clears;
> - the game's barriers;
> - state changes of ours;
> - nothing recorded.
> Each timed pair's first stamp is written once all before it in the list is done, so the gap is exactly that work (`host/costs.rs` `gap_kind`; `list.rs` `note_between` at the calls). What the line does not cover lies between lists. Cut whichever is largest.


Once timed separately (2.1 `TitleOther`), check:
- copies that go through a buffer (`texture::alias`, two copies per subresource) instead of directly;
- depth "twins" copied every use (`host.rs` ~2131, `MUD_PLANE_NOW`).

Each fix gets its own switch.

---

## 8. Phase 4: The game's translated shaders (target: 29–32 → ≤ 19–22 ms)

This is the largest block and the slowest to verify, because each change re-translates the shaders (one long load), and the picture must be checked.

**Tools:**
- the F1 card-cost panel and recording (per program);
- `MUD_MESH_TEST=scissor` (mesh cost without pixels);
- the replay tool (`mudskipper replay … --retranslate <dir>` then `--shaders <dir>`, `--timing detailed --top 40`), for A/B of translator switches on a captured frame without playing;
- `MUD_SHADER_CENSUS` for instruction counts by kind.

**Already confirmed [rec]:** "Mesh real counts: 300 own · 0 maxima", so `MUD_MESH_REAL_COUNTS` is on. That was the biggest measured win (26 → 29 fps [note]).

**Already tried on this card, worth ~nothing [note: findings.md]:** forced wave sizes, fast reciprocal, `v_mad` as FMA, four-dword scalar loads (`SHADER_OPT=127`). Not redone.

### 4.1 Shader reads that cross PCIe (likely large for compute)

**Today.**
- Game buffers under 64 KiB stay in PC memory (`shadow.rs:246-266`).
- The **slot-strides table** (32 MiB; `SLOT_STRIDES` / view addresses / sizes) is an upload-heap buffer in PC memory, read by every heap-picked buffer access in every shader (`descriptor/host.rs:2992-3004`; `mudskipper-shader/src/emit/lower.rs` 9724-9780, 8201-8264).
- Batch job tables are upload memory too (`indirect/batch.rs:5-8`).
- Reads from PC memory are 20–30× slower for latency-bound shaders [note: card-time.md]. CS_ScreenProbes_ActivateRays (1.28 ms in one dispatch, ~30 buffers, data-driven loops) is the kind of program this hurts.

**Step 1.** A/B `MUD_CARD_ALL=1` (existing: small buffers to the card too). Two recordings, same route.

> **Settled 2026-12-02, no test needed.** On this card every title buffer already has a copy in the card's memory: on a budget of 20 GiB or more the least size for one is 64 KiB (`shadow.rs` `card_min_bytes`), and every copy is a multiple of 64 KiB. `CARD_ALL` only gives a buffer the card turned down a second side in the PC's memory: order, not speed. Step 2 (the strides table on the card, build F) measured no gain (recording 034518, card 34.2 against 34.4 ms). 4.1 is done.

**Step 2, rewrite: the strides table on the card.**
- Keep the CPU copy as now. On each change, upload the changed ranges into a default-heap copy before the next submission that reads it: same ordering rule as 3.1.
- Simpler alternative where supported: a `D3D12_HEAP_TYPE_GPU_UPLOAD` heap (needs Resizable BAR; check `D3D12_FEATURE_DATA_D3D12_OPTIONS16.GPUUploadHeapSupported`). The CPU writes straight into card memory, no extra copy.
- Switch: `STRIDES_ON_CARD`.
- **Rule that must hold:** a shader never reads a stride the CPU changed after the submission that relies on it. Today's write order already guarantees it for the upload heap; the default-heap copy must be written before the submission's lists on the same queue.
- **Tests:** dirty-range tracking of the table (pure).
- **Recording check:** compute time by program, especially world compute and meshlet culling. Picture check: everything that picks from the heap, which is most things.

### 4.2 Group barriers that fence all of memory

`lower.rs` 7340-7360: in any program that writes a UAV, every `s_barrier` becomes group sync **plus a device-wide memory fence**. Most console `s_barrier`s only need group scope.

**Change.** Use the group-scope fence (mode 1|4|8) when the program's UAV writes before the barrier can only be read after it by the same group:
- the address is derived only from the group id and lane, with no cross-group indexing;
- otherwise keep device scope.

An analysis pass in the emitter decides per barrier.

| | |
|---|---|
| **Switch** | `GROUP_FENCE` (`device` = today, `auto`) |
| **Cache key** | part of it; one re-translation |
| **Tests** | emitter unit tests: a program reading another group's write keeps device scope; a pure per-group one gets group scope |
| **Who it helps** | barrier-heavy scans and culling: CS_GenerateShaderBinOffsets (1.0 ms / 7), CS_DistanceWindowEmissivesCulling (1.3 ms / 23) |

> **Built 2026-12-02 as build L** (`MUD_GROUP_FENCE`, `auto` by default, `device` as before; `TRANSLATOR_VERSION` 11). The rule is simpler than an address analysis, and sound:
> - The translator makes the console's cache invalidations (`buffer_gl0_inv`, `buffer_gl1_inv`) no-ops. A program with no atomic on memory, no scalar store, no global data share and no such invalidation has no way for one group to know what another did while both run.
> - So after a barrier it can rely on its own group's writes alone, which is all the console's barrier gives. Such programs get the group-scope fence (1|4|8). Every other program keeps 1|2|8.
> - Tests: `lower::tests::group_barriers_fence_the_group_unless_groups_can_talk` (the rule) and `valu_tests::a_group_sees_its_own_writes_past_a_group_scope_fence` (on the card: both fences, with and without an atomic).
> - **Recording 043721:** no clear gain. Per dispatch, compute cost 1.00 and mesh 1.03 of the median of nine recordings. The run was slower overall because the scene was heavier (another time of day: the lighting families 0.5–0.9 ms more; more people and props). The targeted shaders moved inside their usual spread between runs. The user chose no same-route A/B, so it stays on (sound rule, tests pass, nothing measured against it); the targeted programs (`CS_GenerateShaderBinOffsets`, the batch culls) are watched in later recordings, and `MUD_GROUP_FENCE=device` turns it off.

### 4.3 Split mesh programs (4× vertex work)

- Programs whose outputs exceed 32 KiB run as four host groups, each doing all 128 lanes' vertex work (`lower.rs` 606-624, 5838-5855). They never get real counts (6088-6090), and each draw gets its own clamp pass and full drain.
- **Step 1:** A/B `MUD_MESH_SPLIT=0` (existing). The AMD driver accepts the over-cap outputs [note], but this is off-spec, so it stays a switch, never a silent default.
- **Settled 2026-12-02, no test needed:** in recording 041925 the split mesh programs take 0.00–0.04 ms a frame. Not worth a re-translation.
- **Step 2, rewrite:** split by *output range*, so each host group computes only the vertices its quarter exports. That needs a per-vertex dependency check in the emitter (the vertex work for lane i only feeds output i), and falls back to today's split otherwise. Real counts for split programs follow from it.
- **Check:** "×4" programs and `split_ms` in the cost panel; peds and spatter visually.

### 4.4 Implicit-LOD samples in compute read mip 0

- `lower.rs` 10804-10875: 1,842 sample sites (material resolves, deferred apply) sample the finest mip, plus bias. That means more bandwidth, and it isn't what the console does.
- Switch exists: `MUD_CS_DERIVATIVES=1`. Replay A/B first, then a recording; picture check on textures at distance.

### 4.5 Cross-lane and indexing emulation

- DPP, swizzle and permlane outside wave sections become `WaveReadLaneAt` with computed lanes, and permlane adds a ballot (`emit/valu.rs` 64-191, 965-1039; `lower.rs` 6904-6987).
- `v_movrels` / `v_movreld` become select chains over the whole VGPR file (`valu.rs` 319-364).
- **Change:** map fixed patterns to quad ops (`QuadReadAcrossX/Y/Diagonal`) and `lane ^ k` swaps; `movrel` to a real indexable array (`alloca`).
- First: census which top programs use them (`MUD_SHADER_CENSUS`); only do this if the top programs are affected.
- Emitter tests exist for correctness (`permlane_tests.rs`); add the new patterns there.

### 4.6 Smaller translator items (only if the census shows them in hot programs)

- LDS byte writes as two atomics; float min/max as compare-exchange loops (`lower.rs` 7035-7196). Use sign-split integer atomics, keeping NaN and −0 rules.
- Mesh f16 outputs widened to f32 (`lower.rs` 11866-11880), which doubles attribute traffic. Keep f16 where the pixel shader reads f16.
- Legacy multiplies: `MUD_LEGACY_MUL=data` measured −1.46 ms [note]. The risk is NaN where the console gives 0, so it's a picture check, not a default.

### 4.7 Checking a translator change

1. Replay A/B on a captured frame (no game run needed).
2. Then one recording with the switch on.
3. Picture check on the scene list.
4. Default flips only after both.

---

## 9. Phase 5: The CPU path for 25 ms frames

Becomes the limit once the card is under ~25 ms. Phase 0.4 and 0.5 give the numbers first.

### 5.1 Lists in the air counted until landed

`lists` drops only when `relay_land` finishes (`host.rs` ~6145-6153), not when the card has run them (~4413), so every "lists in the air" wait includes landing time.

**Change:** count run-but-not-landed lists apart. Wait on run lists for the 256 cap, and keep a second, higher cap on landed-pending for the resources they hold: descriptor slots, upload memory ("tables asked, N refused").

| | |
|---|---|
| **Switch** | `LATE_COUNT_RUN` |
| **Tests** | counting model |
| **Recording check** | "lists in the air" wait per frame drops |

### 5.2 Refresh fork-joins (older note: ~11 ms a frame in ~30 flushes)

- Measure with 0.5's totals.
- Try `MUD_WIDE_THREADS` 6 → 10/12 (the i9 has 24 cores / 32 threads; check the line, send and relay threads stay on P-cores, `cores.rs`).
- Split long spans into sub-ranges so a flush isn't bounded by its longest refresh (`host.rs` ~10479-10545, ~10660-10731). This is a rewrite of the span planner, behind `REFRESH_SPLIT`.

### 5.3 Prepare in the gap

`MUD_SUBMIT_PREP=full` (R2, existing, off) moves folds, the write-watch ask and early copies into the ~22 ms a submission waits in our line.
- Test it in two recordings, with `MUD_SUBMIT_PREP_CHECK=1` in the first. The check mode verifies the prepared work matches.
- Risk: medium (new code). Watch the R2 line for "copied vs held".

### 5.4 Fewer passes per frame

- Each pass pays the ask, a refresh fork-join, the card sync and compare lists, and a send job. Older runs: 17.6 passes for 38 submissions [note].
- Try `MUD_JOIN_PARTS` 8 → 16 and `MUD_JOIN_LISTS` 48 → 96.
- Make `joinable`'s `declared_writes(&ahead)` incremental instead of re-walking every joined part (`host.rs` ~3983, O(parts²)).
- Precompute per-list summaries (`blocked_by`, `declared_writes`, `early::reads_any`) on the translator threads when a list closes, instead of walking steps on the line (`card_steps.rs` 784, 591; `host.rs` 3593, 4843; `early.rs` 246-263).

### 5.5 Waits on the line that belong elsewhere

These are line waits that release builds don't currently show:
- `send_stage::drain()` in `card_before` whenever a card copy is dirty (`host.rs` ~5396);
- the drain in `execute_owns` (~6458);
- DXGI `Present` and the HUD on the line.

**Rewrite:**
- the sync list becomes the first list of the send job;
- the present (copy list, `Present`, meter) moves to the send thread, keeping order with `QUEUE_ORDER` and the relay's merge order (`host.rs` 3229-3235, `host/send_stage.rs` 24-31).

| | |
|---|---|
| **Switch** | `PRESENT_ON_SEND` |
| **Risk** | medium-high (ordering) |
| **Tests** | the order model |
| **Recording check** | "shown after" and line work per frame drop |

### 5.6 Latency (no CPU saving, better feel)

Once frames are faster, try:
- `MUD_SUBMIT_FRAMES=0`;
- a waitable swap chain with `SetMaximumFrameLatency(2)` (`host.rs` ~12239-12251);
- a lower `MUD_LATE_WAIT_LISTS`.

Measured by "shown after" in the frame lines.

---

## 10. Phase 6: Picture levers (your call, only if still short)

These trade picture for frame rate. Nothing here is changed without you choosing it.

| Lever | Switch | Known effect | Visual cost | Notes |
|---|---|---|---|---|
| Title quality preset | `MUD_TITLE_QUALITY` (F1 live) | Medium: 33 → 33–40 fps on a 7900 XTX [note] | lower shadow/volumetric/water detail | Each setting can be measured live in one recording via SETTING lines |
| Sun shadow size | `directionalShadowQuality` | 1 = 1280 px (smallest), 0 = 1536 (console), 2 = 2048, 3 = 4096 | shadow sharpness | not ordered by cost |
| FSR profile | `MUD_FSR_4K` | Performance (1080p → 4K) is already the lowest at 4K output | — | |
| Output 1440p | `MUD_OUTPUT=2560x1440` | everything after the upscale at 1440p; FSR renders 720p–1080p | softer, stretched to 4K | not with borderless (shown small with black borders) |
| Frame generation | `MUD_FSR_FRAMEGEN` | doubles *shown* frames, not real; ~1 frame more latency | ghosts at low fps | costs card time; real fps drops while the card is the limit |
| Ray tracing | `-RayTracing` | halves the frame rate | — | keep off |

---

## 11. Order of builds and what each recording must show

| Build | Contains | Re-translates shaders? | The recording must show |
|---|---|---|---|
| **A** (built 21:51) | Phase 1 halves fix | no | doubled frames ~gone, 1% low up |
| **B** | Phase 0 (header, targets, wait names, line parts, submit totals) | no | full header; 35/40 lines; new parts in frame lines |
| **C** | Phase 2 card-time categories | no | "our work" by category, summing to busy |
| **D…** | Phase 3 cuts, one per build, biggest first (from C) | no | that category down, card busy down |
| **A/B runs** (no build) | `MUD_CARD_AWAKE` 0/1, `MUD_UP_QUEUE` 0/1, `MUD_CARD_ALL` 0/1, `MUD_CLAMP_SCAN` + `BATCH_WIDE`, `MUD_MESH_SPLIT` 0/1 | `MESH_SPLIT` yes | per-switch effect on the same route |
| **E…** | Phase 4 translator changes, batched | yes (one long load each) | per-program time down; picture unchanged |
| **F…** | Phase 5 CPU path | no | line work per frame ≤ 18 ms; "shown after" down |
| — | Phase 6 only if still short, your choice | some | — |

**Expected landing, honestly.** Phases 1–3 should make the frame rate stable and take back roughly 4–6 ms of card time. Whether that reaches 35 fps depends on Phase 4: the game's own shaders are ~75% of the card's time, and a single sound speed-up of 20–30% there takes the most work and the most care. 40 fps solid most likely needs Phases 3, 4 and 5 all to land.

---

## 11a. Where the plan ended (2026-12-02, closing check)

The closing recording is 052744 (build P part 1: every change of the plan in, card measuring on, video apps closed, the page file enlarged).

### Results

The first five recordings of the plan (2026-12-01 20:19–21:32) against the last four (2026-12-02 04:51–05:27):

| | Start | End |
|---|---|---|
| Average fps | 24.7–28.9 | 29.6–32.8 |
| 1% low | 13.8–16.0 | 24.3–25.4 |
| 0.1% low | 11.7–13.9 | 16.6–22.5 |
| Hitches per minute | 21–38 | 0.3–3.3 |
| Heavy scenes (6,000–12,000 draws): fps | 23.3–27.4 | 28.5–29.8 |
| Heavy scenes: card ms a frame | 36.4–43.6 | 34.0–35.3 |

**Stability goal met; the frame rate goal not.**
- In heavy scenes, the share of frames slower than 35 fps is still 68–89 %.
- At its best the run holds 32–33 fps on average.

### What did it

**Stability (the code):**
- the compare results area in halves (build A, `MUD_CARD_RESULTS_HALVES`): the full wait every ~30 frames gone;
- the sweep's slow parts beside the line, the commit valve among them (builds C, D, `MUD_SWEEP_LATER`).

**The machine:**
- **The page file.** A fixed page file of 32–64 GB on a PC with 64 GB of RAM. The system-managed one was 7.9 GB, and commit stood at 2–8 GiB left.
  - With it: 33–38 GiB left and the valve never engaged.
  - The "read ahead elsewhere" waits, 3–10 ms a frame in every earlier run, went to 0.
  - The run that alternated full and empty frames (034518, valve engaged all 123 s) never recurred.
- **Discord's video and a video in Edge closed while playing.** With them open (runs 021641, 023708) our own passes took 2.5× longer and the run fell to 16–18 fps; closed, the same build ran 32 fps (024408).

**Neutral on the card, kept for correctness:**
- foxhound's ports: builds G, H, I, K (J's further bake shaders stay off);
- build L's group-scope fences.

**Measured and set aside:**
- keep-awake (no difference; off by default since 2026-12-02);
- the lookup table on the card (no gain);
- argument clamp batches kept open (no gain);
- `CARD_ALL` (moot on this card);
- split mesh programs (0.00–0.04 ms);
- merging our state changes (~0.6 ms at most, by guessing);
- dropping our state lists ahead of the game's (~0.3–0.7 ms; build P part 1).

### Where the card's time goes now (recording 052744, per frame)

The card is busy about 31.5 ms a frame:

| Part | ms a frame |
|---|---|
| The game's shaders | 23.9 (mesh ~11, compute ~12.5, draws ~2.5) |
| Our timed work | ~3.2 (argument clamps 0.9, FidelityFX 0.7, the memory system's compare/hash/send-back 0.8, stand-in lighting 0.4) |
| Gaps inside lists | ~2.0 (the game's barriers 1.1, our state changes 0.6, clears and copies 0.13) |
| Between lists | ~3.5 |

Between lists, by what follows each gap:

| Before | ms a frame | Gaps a frame | Each |
|---|---|---|---|
| The game's ~89 lists | 0.8 | ~89 | 9 µs |
| Our ~73 state lists | 1.2 | ~73 | 16 µs |
| **Our ~31 other lists** (the memory system's) | **1.45** | **~31** | **47 µs** |

Our submitting thread works ~20–23 ms a frame, below the card's ~31: the card is the limit. Card busy reads 99.9 % with keep-awake off.

### For the next plan

1. **The memory system's send-back on the card.**
   - Its lists stand behind 47 µs gaps (the card most likely idle while the CPU reads one step's results and sends the next): ~1.45 ms of gaps plus ~0.8 ms of their own work.
   - Fewer such lists, or the round trip on the card, or the work on a queue of its own.
2. **Native 16-bit types in the translator.**
   - The DXIL writer has no 16-bit float type, so every console half-precision value and packed 16-bit operation runs as 32-bit. The game's shaders are ~24 ms of the frame.
   - Packed half math runs at twice the rate on RDNA3; mesh outputs could stay 16-bit too.
   - A large change to the emitter, behind a switch, with a full re-translation.
3. **The CPU side**, for when the card gets under ~23 ms (40 fps):
   - the memory system's write-watch questions (3–4.6 ms a frame on the submitting thread);
   - its refreshes (2–7 ms) and card-memory copies (1.5–4 ms): writes straight into the card's memory, which the CPU can write (resizable BAR is there).
4. **Settings remain the quickest lever.** The title's Medium preset and 1080p upscaled to 4K were chosen for speed; anything that costs card time moves away from 35 fps.

## 12. Risks and how each is caught

| Risk | Caught by |
|---|---|
| Wrong order between uploads and reads (3.1, 4.1, 5.5) | pure order-model tests; `MUD_UPCOPY_CHECK` in diagnostics; visual check (flicker, stale geometry) |
| A barrier made too narrow (3.2, 3.3, 4.2) | emitter/unit tests on the scope rule; visual check; switch off restores the old barrier |
| Missing geometry from mesh changes (4.3) | `MUD_MESH_TEST`, the cost panel's counts, visual check on peds and foliage |
| NaN or Inf differences (4.6 legacy multiplies) | visual check on emissives and sky; default stays exact |
| Memory budget (4.1 small buffers on the card) | VRAM line in every second's record (12.2–14.4 GiB of 23.2 today [rec]) |
| A change that helps one scene and hurts another | the fixed route with F4 segments: each segment compared separately |
| Measuring changes the result | shader-cost measuring is noted in every recording; checks are always on/off on the same route |
