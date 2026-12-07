# GPU plan: less card time a frame, same picture

Written 2026-12-02 after the frame generation work, at the user's request: find out why the graphics card runs at 100 %, and plan how to bring its time per frame down **without losing any visual fidelity**. Nothing here is built yet.

The figures come from the recorder (runs of 2026-12-02 03:05–08:27, the card measured in most of them), from the code, and from docs/card-time.md and docs/perf-plan.md, which this plan follows on from.

## 1. Why the card reads 100 %

- **The frame rate is uncapped.** The recordings run with `MUD_FRAME_INTERVAL_MS=0`.
- **Our side prepares a frame in 14–20 ms; the card needs 31–37 ms.** So there is always another frame waiting for the card, and it never goes idle.
- **That is normal for a game limited by its graphics card.** Any such game shows 99–100 %.
- **Two ways the number goes down:**
  - Less card work per frame. Uncapped, this gives more fps while the card stays at 100 %.
  - A frame cap. The card then rests between frames: same fps, lower usage.
- **This plan does the first.** With a 30 fps cap the same savings show up as lower usage instead.
- **"Busy" also counts waiting.** The card counts as busy while work is queued, even when it is only waiting at a barrier or between two lists. Part of the 100 % is such waiting (section 2), and that waiting is the easiest part to cut.

## 2. Where the card's time goes

Per frame, closing recording 052744 (heavy city scenes, FSR 1080p → 4K, card measured):

| Part | ms a frame | What it is |
|---|---:|---|
| **The game's own shaders** | **23.9** | mesh draws ~11, compute ~12.5, other draws ~2.5 |
| ↳ of them, the ray-traced lighting chain | ~5.9 | screen probes, final gather, raymarched lights. Every ray misses without ray tracing, but this chain's results *are* the lighting |
| **Our own work** | **3.3** | argument clamps 1.04 (190 passes) · FidelityFX 0.76 · memory compare after the lists 0.50 · stand-in lighting 0.42 · changed bytes sent up 0.28 · texture uploads 0.22 · hashing 0.04 |
| **Waiting inside lists** | **1.8** | the game's barriers 1.02 (571) · our state changes 0.55 (213 calls, ~866 changes) · clears 0.11 |
| **Waiting between lists** | **3.7** | before the game's lists 0.89 (93 gaps) · before our state lists ahead of them 1.20 (76) · before our memory-system lists 1.62 (31) |
| **Card busy** | **31.5** | 100 % |

In every recording of the day, the card's time minus the game's own shaders is **7.0–9.3 ms**: about a quarter of the frame is not the game's drawing. That is the first target.

The game's own 23.9 ms is the bigger pool. A native PC version of these shaders on this card would likely need much less (inferred: perhaps half). The rest is what the translation from console code adds. That is the second target, and the harder one.

What the code shows (three read-through passes of 2026-12-02):

- **Every mesh draw of the game is its own one-record indirect call** (`draw.rs` 320–330, 6687–6694; one per title call, as the title issues them).
  - Each draw costs at least about 1 µs on the card, whatever it draws: shadow draws 0.7–1.3 µs, the main G-buffer program 1.1 µs, across 9,000+ draws a frame.
  - Halving the render resolution barely changed the mesh time (16.0 against 16.5 ms, 2026-12-02).
  - So part of the mesh time is likely a fixed cost per call on the card's command processor, not shading.
- **The translator has no native 16-bit math** (`mudskipper-shader/src/emit/bitcode.rs` 29–36, layout `f16:32` at 648). Every half-precision instruction of the console runs as 32-bit with conversions around it:
  - a scalar f16 operation is about 9–12 DXIL operations (`valu.rs` 1481–1693);
  - a packed `v_pk_*` operation is about 20 (`valu.rs` 1981–2091);
  - d16 texture results, f16 interpolants and mesh outputs go through conversions too. Mesh f16 outputs are widened to 32-bit, doubling attribute data (`lower.rs` 12151–12165).
- **Our memory system's lists leave the card idle.**
  - The list that sends changed bytes up is recorded on the submitting thread after it drains the send stage, then sent in its own call (`host.rs` 5517–5646).
  - Inferred: most of the 1.62 ms of gaps sits before those ~9 lists a frame.
- **The state lists ahead of the game's lists (76 a frame) exist because a texture's real state is only known at submission** (`host.rs` 8376–8590). The game's list is already closed by then.

## 3. Ground rules (as for every plan so far)

- **One switch per change.** `off` is the old behaviour. Live in F1 where the change allows; one behaviour change per build where possible.
- **The picture stays the same.**
  - Changes on our side must give the same frames.
  - Translator changes must give the same values, with one exception: native 16-bit can change the last bit of some half-precision results, towards the console's own rounding (today's are sometimes a step low).
  - Anything that would change the picture is listed in section 8 and left out.
- **Translator changes re-translate every shader (one long load), and the shader cache keys on them.** They are grouped so that there are as few re-translations as possible.
- **Each build is checked with a recording.** The recorder already gives everything below per frame. Same route, card measuring on, video apps closed.
- **Proposed switch names below are working names**, without the `MUD_` prefix until the code reads them.

## 4. Step 0: measure what decides the order (small build, no picture change)

| # | Measure | How | Decides |
|---|---|---|---|
| 0.1 | **Cost of one call on the card:** direct `DispatchMesh` vs a one-record `ExecuteIndirect` vs one `ExecuteIndirect` of N records; with 16- and 64-dword root constants changed between calls; with and without pipeline changes | extend the card bench `indirect.rs` `bare_command_cost` (4178). Run by me with the game closed; no game data involved | whether B1 is worth building, and in which form |
| 0.2 | **What measuring costs.** Card ms with shader costs on and off in one run (F1 toggle) | recorder: a SETTING line marks the switch | how to read every later recording |
| 0.3 | **Our memory-system lists split by kind:** compare, sync (sent up + hashed); the first list of each `ExecuteCommandLists` tagged | `costs.rs` 143, 617–620; the BETWEEN line | where the 1.62 + 1.20 ms of gaps sit (A1, A3) |
| 0.4 | **How often consecutive mesh draws could be one call:** same pipeline, same root constants, the next record of the same buffer | count in `draw.rs` at the one-record path; a recorder line | how much B1 can merge |
| 0.5 | **Whether the game asks for coarser shading.** Its shading-rate calls are ignored today (`list.rs` 2664) | count calls and the rates asked for; a recorder line | C1 |
| 0.6 | **Translator census of the costliest programs:** f16 and packed operations, legacy-product tests, quad/DPP emulation, `v_movrels` chains, LDS bounds checks, loop counters | the census exists (`bitcode/census.rs`) but only the `translate` command reads it; add its counts for the programs the cost panel already ranks | the order of B2–B5 |

One recording with this build, on the usual route.

### Step 0 as built (G0)

- **0.1, run on the 7900 XTX** (`indirect/call_cost.rs`, the ignored test `mesh_call_cost`: 10,000 one-triangle mesh draws, µs a draw):

  | How the draw is called | µs |
  |---|---:|
  | direct `DispatchMesh` | 0.05 |
  | one-record `ExecuteIndirect` (as the game's mesh draws are run today) | 0.31 |
  | one `ExecuteIndirect` of all records | 0.17 |
  | one `ExecuteIndirect` of all records, each setting 16 root constants | 0.55 |
  | one-record, 16 / 48 root constants changed between draws | 0.26–0.36 / 0.22–0.25 |
  | direct, another pipeline every draw | 0.12–0.16 |
  | one-record, another pipeline every draw | 0.30–0.41 |
  | direct / one-record, a timestamp before and after every draw | 0.11 / 0.27 |

  - Changed root constants cost nothing measurable, so re-sending the whole block (`draw.rs`) is not worth changing.
  - Merging only pays where consecutive draws share their root constants: records that carry constants are slower than single calls. With ~20 % of draws keeping their constants, the most B1 could save is about 0.25 ms a frame. **B1 is set aside**, and 0.4 is not needed.
  - Direct draws would be far cheaper, but the game's mesh counts are written by the card, so they need the indirect call.
  - The timestamps of measuring add about 0.06 µs a draw; 0.2 gives the whole cost.
- **0.2:** turning the card-cost panel's Measure on or off writes `SETTING Measuring the card: off -> on` in the recording.
- **0.3:** the BETWEEN line now splits the gaps before our memory system's lists into: before the changed bytes sent up, before the hashing, before the compare after the lists.
- **0.5:** the second's line gives the game's shading-rate calls a frame by the rate asked, and those asking for a rate from the primitives or an image. They are counted, not applied.
- **0.6:** a MIX line after PROGRAMS gives, for the 12 costliest programs, their console instructions by class: 16-bit, packed 16-bit, cross-lane, sub-dword, register-indexed, transcendental, legacy products, LDS, image, buffer, scalar.
  - It is read from the console code (`host/mix.rs`), not from the translator's census. The translator's source is the shader cache's key, so nothing is translated again.
- **Also:** a MISSING line names any list method the game calls that we lack.

### What the G0 recording showed (2026-12-02 10:11, 74 s, frame generation off)

- **0.2, measuring's own cost: not settled.**
  - Measure went on at 11.5 s and off at 43.8 s, and was not turned on again.
  - The scenes on either side differ, and no step shows at either switch beyond the scenes' own swing (about 1 ms).
  - Toggle it on and off again in one scene in a later recording.
- **0.3, gaps between lists:** 5.9–6.3 ms a frame over about 195 gaps (three windows of 46–47 frames).

  | Gap before | ms a frame | Gaps | Each |
  |---|---:|---:|---:|
  | the game's lists | 0.86–0.89 | 90 | ~10 µs |
  | our state lists ahead of them | 1.36–1.58 | 74 | ~20 µs |
  | **our changed bytes sent up** (the sync list, a call of its own) | **1.75–2.06** | 8 | **~250 µs** |
  | our hashing (same list) | 0.01 | 8 | ~1 µs |
  | **our compare after the lists** (in the submission's call) | **1.73–1.90** | 14 | **~130 µs** |

  - The sync list's gaps are 25 times a game list's: that is A1's target.
  - The compare's gaps are inside the submission's call, so they are not a call's cost. What comes before the compare is the next thing to look at (A6).
- **0.5, shading rates:** 45–50 calls a frame, every one asking for full rate (1x1), none with a combiner. The game never asks for coarser shading, so **C1 has nothing to honour and is set aside.**
- **0.6, what the costliest programs are made of:**
  - **Legacy products: 8–18.5 %** of the instructions of the hot mesh programs and of CS_Gather_Classified_18 / CS_DistanceWindowEmissivesCulling. This is the largest class that translation makes dearer.
  - 16-bit: 1–3 %, packed 16-bit: 0–3.6 %.
  - Cross-lane: 5.3 % (CS_Tree_BatchCull) and 10.9 % (CS_GenerateShaderBinOffsets), under 2 % elsewhere.
  - Register-indexed: none.
  - So **B3 (legacy-product tests) comes first among the translator changes, then B4**. B2 (native 16-bit) moves last: little of the hot code is 16-bit. B6's `v_movrels` part is dropped.
- **Also seen:** every other frame, our submitting thread waited 27–30 ms for the card before a read of title memory ("title memory read, read by a read ahead elsewhere"). The frames alternate about 60 ms and 26 ms, with about 20,000 and 1,000 draws. A wait like that leaves the card's queue empty until the next submission is ready. It is not in this plan yet; it is worth a look once A1's recording is in.

## 5. Phase A: our own work and waits (7–9 ms → target 4–5 ms)

### A1. The memory system's sync list joins the submission's first call (built: G1)

**Before G1:**
- `card_before` records the "sent up + hashed" list on the submitting thread, after `send_stage::drain()`, and sends it with its own `ExecuteCommandLists` (`host.rs` 5517–5646).
- The card finishes the previous submission, then waits for the CPU to record and send this list.

**Change (`SYNC_IN_JOB`):**
- Put the sync list at the front of the job's own lists (`Job.lists`, shifting `firsts` and the cuts), so it goes in the same call as the submission it serves.
- Drop the drain where it is only there for the separate call.

**Rules that must hold:**
- The order of the sync list against the job's lists stays the same.
- The relay fetch on the drawing queue (`host.rs` 6026–6028, `QUEUE_ORDER` 5468–5654) still sees its copies done.

**Expected:** 0.3–1.2 ms, depending on 0.3. **Risk:** medium (ordering), covered by `MUD_UPCOPY_CHECK` in a diagnostics build and by a pure order-model test, as the results halves had.

**As built (G1):** `host/sync_job.rs`. The F1 switch is RUNTIME → FRAME PACING → "Memory copies in the game's call"; at launch, `MUD_SYNC_IN_JOB=0` turns it off. **On by default since the measurement below (the user's choice, 2026-12-02);** off is the old behaviour. It is live.
- The sync list goes first among the submission's own lists, in their first part, and is sent with them (by the send stage when that is on). `card_before` no longer waits for the send stage.
- A call's end used to hand the title's lists the card copies' buffers in the common state, with the copies done and seen. The list now does that itself: it ends with one barrier that returns every buffer it touched to the common state. The hashes it writes stay for the compare at the submission's end, which waits for all shader writes first.
- **Relay:** a fetch of pieces on the drawing queue says which sends it ran behind. A send whose list is still waiting with its submission is not one of them until that is on the queue. The fetch over the copy queue (`MUD_RELAY_COPY=1`, as launched) is unchanged: it counts only flights that have landed, and their sends ran before them.
- Not with `MUD_UP_QUEUE` or the diagnostics' upload check: those keep the old path.
- **Tests:** pure order-model tests, plus the host and shadow tests run with the switch on.
- **What to look for in a recording with it on:** the gap before "our changed bytes sent up" falls from ~250 µs each; "card copies: hashed" grows a little (it now includes the closing barrier); the frame rate.

**Measured (recording 2026-12-02 10:51, 4 minutes, one area, switch off → on → off → on, Measure on in all four):**

| Phase | Seconds | Between lists, ms a frame | Before the game's lists | Before our state lists | Before changed bytes sent up | Before the compare |
|---|---:|---:|---:|---:|---:|---:|
| off | 72 | 3.19 | 0.82 | 1.06 | 0.34 (43 µs each) | 0.96 |
| **on** | 50 | **2.72** | 0.68 | 0.81 | 0.35 (45 µs each) | 0.87 |
| off | 25 | 3.11 | 0.81 | 1.03 | 0.33 (41 µs each) | 0.94 |
| **on** | 28 | **2.82** | 0.66 | 0.84 | 0.32 (40 µs each) | 0.99 |
| **on** | 22 | **2.46** | 0.60 | 0.76 | 0.29 (45 µs each) | 0.81 |

- **On, the card waits 0.3–0.45 ms a frame less between lists,** every time it was turned on. One call less per sync list (8 a frame) means 8 fewer gaps between calls: the gaps before our state lists and the game's lists shrink, not the one before the sync list itself.
- In this area the sync list's own gap was only ~43 µs each. The ~250 µs each of the 10:11 recording came in a heavier scene with the 27–30 ms waits for title memory, which A1 does not touch.
- The frame rate moved with the scene (31.0–33.7 fps, 5,800–7,600 draws), more than 0.4 ms can show. At ~31 ms a frame, 0.4 ms is about 0.4 fps.
- No marks, 6 hitches in 4 minutes, nothing reported wrong on screen.
- **0.2, what measuring costs:** with the switch on, Measure off for 27 s vs on for the next 22 s at nearly the same draws (6,000 vs 6,080): 33.7 vs 33.1 fps, the card 29.7 vs 30.1 ms. So measuring costs about 0.4 ms a frame, as the bench's 0.06 µs a draw suggested.

### A2. Fewer, larger submissions (launch switches only, no build)

**As built (G4):** the three switches are F1 switches now (Frame pacing: "Parts joined", "Lists joined", "Join past other queues' writes (test)"), read at each part, so one recording can try them all. A submission holding parts taken together is always brought up to date in front (`host::refresh_front`), whatever the count is when it is sent.

- `MUD_JOIN_SEND=1` and `MUD_JOIN_PARTS=8` are already in the user's launch.
- Try `MUD_JOIN_BORROW=1`, `MUD_JOIN_PARTS=16`, `MUD_JOIN_LISTS=96` in one run each. Every merge saves a Signal, a call boundary, and a sync and compare list.
- **Expected:** 0.1–0.5 ms. **Risk:** low (existing switches).

### A3. The state lists ahead of the game's lists (1.20 ms of gaps, 76 a frame)

- **Option 1 (smaller):** skip the prelude list when the only work in it is a state change the previous list could already have ended in.
  - This needs the previous list's last use of each texture, which is known at its close.
  - Count how often that holds first (0.3).
- **Option 2 (larger):** keep each game list open until submission, and record its prelude at the end of the list before it.
  - This moves the D3D12 `Close` from `HostList::close` to submission (`host.rs` 7875–7922).
  - Its close-time work (twins, `textures_back`, the cost resolve) and the thread that does it change.
- **Expected:** 0.3–0.7 ms (perf-plan.md's estimate). **Risk:** option 1 low, option 2 high. Switch: `PRELUDE_FOLD`.

**As built (G4, option 1, `MUD_PRELUDE_FOLD`, F1 "Fold state lists (test)", off by default; `host/lean.rs`):**
- G3b measured the most it can save: ~71 state lists a frame, ~4 µs each, 0.28 ms.
- The next list is not known at a list's close (lists are recorded on many threads and ordered at submission), so the move is guessed: each texture keeps the last move a state list made of it (from, to). A list that leaves the texture in `from` makes the move at its end, and the host's record of its state says so.
- If the next list wants it there, its state list has nothing to do for it and, with nothing else to do, is not made. If not, that state list moves it on as it would have: the states are right either way, only a move is spent. A guess that would have been wrong is let go.
- The second lines of a recording count the state lists a frame and the textures moved at a list's end.
- Tests: `host::lean::tests`.
- **Measured (recording 2026-12-02 19:05, the `]` timed test): no gain, stays off.** On, 466 textures a frame were moved at lists' ends, yet our state lists went from 70.5 to 74.2 a frame: the guess (the next list wants what the last prelude moved to) is mostly wrong, as the next list to run is not the one that last used the texture. The card's time a frame +0.2 ms against the stretches around it.

### A4. Depth targets that the game also reads (built: G2)

The STATES line: ~142 changes a frame from depth write to shader read, and ~140 back.

**Change (`DEPTH_READ_BOTH`):**
- Where a draw reads its own depth target and does not write depth, use the combined read state (`DEPTH_READ` plus shader resource) and a read-only depth view.
- The target then never leaves its read-only state between such draws, and on this card no decompression is asked for.

**Rule:** only draws whose depth writes are off; any depth write goes back to write first.

**Expected:** 0.1–0.4 ms (part of the 0.55 ms of our state changes, plus fewer preludes). **Risk:** medium. Visual check on anything that tests and samples depth: soft particles, water edges, decals.

**What the code already did:** a draw whose depth *view* is read-only already took `DEPTH_READ`, with the shader read states when its shaders read the same texture. The ~110 changes a frame each way (recording of 2026-12-02 10:51) come from draws whose view could write while their pipeline does not.

**As built (G2):** the F1 switch is RUNTIME → FRAME PACING → "Depth kept readable (test)"; at launch, `MUD_DEPTH_READ_BOTH=1`. Off by default; off is the old behaviour. It is live.
- Each host pipeline says whether its draws can change their depth target (`HostPipeline::writes_depth`, from `pipeline::host::changes_depth`): depth tested with writes on, or stencil on with bits to write and an operation other than keep on either face.
- On, a draw whose pipeline writes neither only tests its target. The target takes `DEPTH_READ` with the shader read states, whether or not the draw samples it. D3D12 allows the depth read state with a view that could write, as long as the pipeline's writes are off.
- On, shaders read every depth texture in that same combined state, and colour textures still take the shader read states alone (`host::legal_for`). The draws that only test and the passes that read the texture between two writes then leave it in one state.
- On, a draw that only tests no longer marks a depth texture's colour twin as behind, so no copy to the twin follows it.
- The switch is read once a draw, in `State::bind`. The draw's target state and the views its shaders read go by the same value.
- **Tests:** `draw::tests::a_draw_that_only_tests_depth_keeps_it_readable` and `pipeline::host::tests::only_depth_or_stencil_writes_change_the_depth_target`.
- **What to look for in a recording, switching it on mid-run:**
  - The STATES line: "depth write → any shader read" and "any shader read → depth write" fall; "depth write → depth read" and "depth read → depth write" take part of their place.
  - The BETWEEN line's inside-lists time and the frame rate.
  - Soft particles, water edges, decals and shadows look the same with it on and off.

**Measured (recording of 2026-12-02 11:19, 2:12, card measured, the switch off, on, off, on).** The scene changed once, at 1:06, while the switch was on: about 8,000 draws a frame before, about 2,700 after. The table compares within each scene.

| Scene | Switch | s | fps | Card ms | Inside lists ms | Our state changes |
|---|---|---:|---:|---:|---:|---|
| 1 (~8,000 draws) | off | 38 | 31.7 | 31.6 | 1.86 | 0.52 ms in 191 calls; ~820 changes a frame, 115–117 each way between depth write and shader read |
| 1 | on | 26 | 31.6 | 31.7 | 1.85 | 0.51 ms in 72 calls; ~575 changes, none between depth write and shader read |
| 2 (~2,700 draws) | on | 9 | 46.0 | 21.7 | 1.76 | ~560 changes |
| 2 | off | 28 | 46.1 | 21.8 | 1.75 | 0.50 ms in 184 calls; ~775 changes, 108–115 each way |
| 2 | on | 26 | 46.1 | 21.7 | 1.75 | 0.51 ms in 75 calls; ~560 changes |

- **It does what it was built for:** the changes between depth write and shader read stop entirely, and our state-change calls inside lists fall from ~190 to ~73 a frame.
- **It saves no time on this card:** the time in our state changes stays at 0.50–0.52 ms, and the frame rate and card time do not move. The removed changes were nearly free; that time sits in the ~73 calls left.
- Nothing wrong was reported on screen.
- **Left off by default:** no gain, and a behaviour change. The code stays, behind its switch.

### A5. Smaller items (only if 0.2 / 0.3 show them): set aside in G2

- **Stand-in lighting:** every pass is followed by a global unordered-access barrier (`ambient.rs`). Narrow them to the resources the next pass reads (≤ 0.1 ms).
- **Clamp passes:** 17.5 passes a frame take a full wait for "a copy the pass does not read". Leave that wait out (≤ 0.1 ms).
- **Split mesh programs** would get their own clamp each, but none showed in the cost panel: nothing to do.

**Why both were set aside (G2):**
- **Clamp passes.** The recording of 2026-12-02 10:51 had 17.0 passes a frame after "a copy the pass does not read". `MUD_CLAMP_SKIP_WAIT` (on) already leaves the full wait out of 8.6 of them, the ones with nothing stored or copied since the pass before. Leaving it out of the other ~8.4 means proving that what was stored since did not reach the copies the new pass reads. That is the same proof `MUD_BATCH_PAST_WAITS` makes for the 73 passes a frame that follow the game's waits, and that switch was measured at no gain (2026-12-02). Not built.
- **Stand-in lighting barriers.** 0.40–0.42 ms for all 12 passes, barriers included. On this card a barrier narrowed to named resources still waits for the same work before it, so no measurable gain is expected. Not built.

### A6. The gap before the compare after the lists (step 0 built: G3)

**What the recordings show:** 0.81–1.10 ms a frame, 12–14 gaps of 60–83 µs each: one gap before each submission's compare. It is the largest gap between lists. A gap before one of the game's lists is 7–8 µs. A1 did not change it: 68–77 µs with `MUD_SYNC_IN_JOB` off and on (recording of 2026-12-02 10:51).

**What the code shows:**
- The compare's list (`Host::card_before`) starts with its timestamp, then one barrier for all shader writes, then its passes. The barrier comes after the timestamp, so the gap is not the compare waiting for itself.
- It follows the submission's last game list directly in the same call; no joint list stands between them (`host/joints.rs` puts them only between parts).
- Only the game's draws and dispatches and our own timed work have timestamps. A gap between lists runs from the last of those in one list to the first in the next.
- So the gap holds:
  - whatever the game recorded after its last draw or dispatch, untimed (copies, clears, barriers);
  - our closing work on that list (`HostList::close`: twins brought up to date, texture read-backs, buffers back to the common state);
  - the timestamps' resolve, while measuring;
  - the change of list itself.
- The recordings cannot tell these apart.

**Step 0 as built (G3):** measurement only, while the card is measured (PERFORMANCE → MEASURE). No change with it off.
- A timed pair around our closing work in every host list (`costs::LIST_END`): the OURS line shows it as "a list's end: our closing work".
- The card's time from a list's last timed command to that pair goes to the BETWEEN line apart, as "at a list's end, …", by what the game recorded there (copies, clears, its barriers, state changes of ours, nothing).
- A list's span now ends with our closing work. From G3 on, the gaps between lists hold only what comes after it: the resolve and the change of list. So they are smaller than in earlier recordings; compare only like with like.
- Test: `host::costs::tests::a_lists_end_is_summed_apart`.

**What G3 showed (recording of 2026-12-02 11:33, 1 min, about 6,000 draws a frame, 34–35 fps):**
- **Before the compare:** 0.57–0.68 ms a frame, 13–14 gaps of 41–48 µs (0.81–1.10 ms before). So about 25 µs of each gap was a list's end, and the larger part is not.
- **At a list's end, after the game's barriers:** 0.08 ms a frame (39). After copies: nothing. With nothing recorded: 0.00 ms (48). The game's last commands are not the cause.
- **Our closing work:** 0.46–0.48 ms a frame over ~225 list ends, about 2 µs each. That is about what a pair of timestamps costs, so the work itself is small.
- **Now that every host list has a span,** there are ~225 gaps before the game's lists, 6.8 µs each (1.51–1.55 ms a frame).
- Our state lists use the same kind of list as the compare and the ring's timestamps, and wait only ~4 µs. So the compare's own list is not the cause; what is left is at the very end of the list before it, past our closing work: the copy of the list's timestamps (only while measuring) and the change of list.

**Second split (G3b, measuring only):** an empty pair of the ring's at each host list's very end, after the copy of its timestamps (`costs::LIST_STAMPS_OUT`, `HostList::costs_closed`).
- The BETWEEN line then shows "before a list's very end (its timestamps copied out)": the copy, which measuring alone does.
- The gaps before the lists after it are then the change of list alone.
- The ring has 16,384 pairs now (4,096 before) for the ~225 more a frame.

**What G3b showed (recording of 2026-12-02 11:45, 1 min, looking forward, ~34 fps):**

| Before | ms a frame | Gaps | Each |
|---|---:|---:|---:|
| our compare after the lists | 0.59–0.70 | 14 | **~45 µs** |
| a list's very end (its timestamps copied out) | 0.31 | ~226 | ~1.4 µs |
| the game's lists | 1.51–1.54 | ~226 | ~6.7 µs |
| our state lists ahead of them | 0.28 | ~71 | ~4 µs |
| our changed bytes sent up (first in a call) | 0.13–0.15 | 8 | ~17 µs |

- **Ruled out:**
  - the game's last commands (0.07 ms a frame);
  - our closing work (~2 µs a list, about the timestamps' own cost);
  - the copy of the timestamps (~1.4 µs a list, measuring only);
  - a call between them: the compare is always in the same `ExecuteCommandLists` as the last game list (`Host::submit`).
- **What is left is the change into the compare's list itself:** ~45 µs, where a change into a game list takes ~7 µs and into one of our state lists ~4 µs.
  - Our state lists are the same kind of list as the compare, from the same pool, with the same ring timestamp first.
  - The compare differs in what follows its first stamp: one barrier for all shader writes, then compute work.
  - Why the change costs more there is not known from the timestamps. It is the driver's or the card's handling, not a command of ours that the timestamps can see.
- **A finding beside A6:** with every host list now timed at its end, a frame has **~225 host lists of the game's, not ~88**. The others have no draw or dispatch, so they had no timestamps before. At ~6.7 µs a change, the changes before the game's lists come to **~1.5 ms a frame**, more than twice the compare's gap. What those lists hold (copies, clears, barriers, nothing) is the next thing to find; lists with nothing in them need not be sent at all.

**Draw-less lists as built (G4, `MUD_SKIP_EMPTY_LISTS`, F1 "Leave out empty lists", on by default; `host/lean.rs`, `host/rec.rs`):**
- The list wrapper (`Rec`) notes whether anything but state was recorded since the list was opened: every use through `Deref` (draws, dispatches, copies, clears, queries, interfaces cast from it), barriers, mesh draws. The state the draws set through `Rec::quiet` does not count.
- A list closed with nothing but state, which leaves every texture in the state it starts with, is left out of its submission's call. Its state list ahead of it still goes. It is still reset and kept as one that ran.
- A part whose lists were all left out joins the next; a call never goes with no list.
- One fix on the way: the indirect light's readout copy (`ambient::readout_copy`, diagnostics) was recorded through `quiet()`, ahead of a barrier held before it; it goes through `Deref` now.
- The second lines of a recording count the game's lists a frame and those left out.
- Tests: `host::rec::tests::a_list_of_state_alone_may_be_left_out`, `host::lean::tests`, `overlay::record::tests::the_lists_left_out_are_counted_a_frame`.
- **Measured (recording 2026-12-02 19:05, the `]` timed test): kept on.** 50 of the 225 lists a frame were left out (the other draw-less ones hold copies, clears or barriers). Turned off, the frame took 0.5 ms longer and the card 0.4 ms longer than in the stretches around it; our closing work at lists' ends fell from 227 to 173 a frame (0.45 → 0.38 ms).
- **A2 measured there too:** Lists joined 96 (with Parts joined 8 or 16) made the frame 0.7 ms longer (the card idle 10% instead of 7–8%); Join past other queues' writes changed nothing. 8 parts and 48 lists stay.
- **B3–B6 measured there too: no change that can be told from the scene's.** The programs that run once a frame over the whole screen: the composite 460 µs against 461 in G3, the probes' rays +4%, the final gather family −0.24 ms and the indirect light family +0.21 ms. The scene had 3–4 times the vehicles and people of G3's recording, which explains its 32 ms of card a frame (G3's: 29). Kept: exact, and the picture showed no difference.
- **Found there:** with the card at 32 ms a frame the shown frames pair up: one of ~48 ms holding two of the game's frames' draws, then one of ~21 ms with none (43% of frames; 147 doubled frames in 5:20, G3's recording 3 a minute). The game asks to present evenly (~34.5 ms apart); we show them alternately ~35 and ~22 ms after. The submitting thread waits ~21 ms for the card at a title memory read in the long frames (6–10 ms in G3). The 1% low is 19 fps against a 28.5 fps mean, and the card is idle 7–8% of the time.

### G5: reads elsewhere done on the card (`MUD_CARD_REFRESH`, F1 "Reads elsewhere on the card", on by default since 2026-12-06, `0` turns it off; `host/card_steps.rs`, `host/early.rs`)

**The wait.** The frame lines name it: "title memory read (read by a read ahead elsewhere)", `early::read_elsewhere`.
- The game copies a block of constants at its place in a list (`host/place.rs`). Title memory takes the copy only when its flight lands, since flights in the air may write its source (the 174 MB heap the skinning passes declare whole).
- A draw of the next submission reads the same bytes through another host copy (another buffer over the same memory). Its refresh would read title memory, where the copy is not yet, so the submitting thread waits for that flight: the last one in the air, so for everything the card had.
- With the card then empty the copy is taken at once in the next frame, so the wait comes every other frame. The card runs dry while the submission is prepared (7–8% of its time), and the frame behind the wait is shown late, the one after early.
- `card_steps` (steps done on the card in front of a submission's lists, `MUD_CARD_STEPS`) refused this case: "what flights put through one host copy is read through another".

**As built.** With the switch on, our list in front of the submission copies those bytes on the card, out of the host copy the flight wrote them through, into the host copy read. It does so as it does a title copy's destination: refreshed first, then declared written.
- The flight is ahead of it on the queue. The refresh of the submission's own list leaves declared bytes alone. The relay lands the bytes into title memory as the flight's own landing does: the same bytes.
- A later submission reading them again while the flights are in the air needs nothing: the last write of those bytes is our move into that host copy (`card_steps::moved_there`).
- Refused, so the old wait: a step of the submission writes the bytes, a step of ours reads them, flights write them through two host copies, or memory is not mapped.
- The recording's second lines count the reads done on the card a frame, their KB, and the submissions that waited instead.
- Tests: `host::card_steps::tests::a_move_holds_the_bytes_only_as_the_last_write`, `overlay::record::tests::the_reads_done_on_the_card_are_counted_a_frame`.
- **Expected:** if the wait goes, no more full drains every other frame. The frames stop pairing (the 1% low toward the mean), and up to the card's 7–8% idle comes back (~2 ms a frame, ~2 fps in that street). The `]` test turns it on three times for 30 s against the settings as at the press.
- **Measured (recording 2026-12-02 19:35, the `]` test; no picture differences seen): worse as built.** The spot was card-bound and even with it off: 32.3–33.0 ms, 0.1% of frames doubled, card 100% busy. The 8–11 ms waits every other frame there did not empty the card. On, ~0.3 reads a frame were done on the card and their wait was gone. But every third frame a fill of the next submission waited ~31 ms for everything ("read by a fill of upload memory"), so the frames paired (55, 12, 32 ms): 31–32% doubled, 1% low 16–18 fps, the mean 0.5–1.4 ms longer.
  - Why: those bytes were then written in the air through two host copies, the flight's and ours, and `holder` refuses that.
- **G5b:** `holder` takes the host copy of our move when that move is the last write of all of the bytes (the writers looked at oldest first). The move is exact and stands behind the flight it read from. Tested on the card: `a_copy_behind_a_flight_reads_what_the_flight_wrote` (relay and card steps on), with the planner's tests.
- **Measured G5b (recording 2026-12-02 19:51, the `]` test, a heavier spot; no picture differences seen): still worse.** Off: 40.8–42.1 ms, none doubled, card 100% busy, 1% low 22.7–23.6 fps. Every other frame there waited ~15 ms "read by a read ahead elsewhere" and the other ~10 ms for lists in the air, yet the card never emptied. On: the read-ahead wait was gone in every frame (~0.2 reads a frame done on the card, none waited for instead). But every fourth frame a fill waited 35–37 ms for everything ("read by a fill of upload memory"), and each such frame was one of the 496 doubled ones (72 ms, then 14 ms): 17–29% doubled, 1% low 13.0–13.7 fps, the mean 1.0–2.3 ms longer.
  - Why: G5b only helped when the fill read nothing but the moved bytes and the move was their last write. A fill wider than the move, or of bytes the next frame's copy wrote again through the flight's host copy, still saw two host copies.
- **G5c:** `holder` with `read`: a step that only reads the bytes (a fill, a copy's source, a move's source) passes over our moves among the writers. A move copies bytes another host copy holds at its place and leaves that one holding them, so what holds them without the moves holds them still. A copy's destination keeps every writer (the moved bytes would be left behind in the other host copy). With the switch off nothing changes: there are no moves. Test: `a_read_passes_over_moves_of_ours_and_a_write_does_not`.
  - **Expected:** on, no fill waits and no read-ahead waits, only the lists in the air. In a card-bound spot like 19:51 (card already 100% busy) the gain is the pairing gone (the 1% low back to ~23 fps), not more frames. Where the card was not full (the 48/21 ms street) up to its idle comes back.
  - **Recording 2026-12-02 20:40 (the `]` test, another spot; ~8.3k draws a frame against 19:51's ~11k): not a test of it.** The spot had no read-ahead waits even off, so nothing was moved (no reads elsewhere counted) and no fill waited. Off and on alike: 38.7–40.4 ms, card 100% busy, 1 doubled frame in 3:00, 1% low 24.0–24.9 fps, the line waiting only for lists in the air (~8–9 ms a frame). The on stretches were 0.2–1.0 ms longer, following the draws (the scene slowly grew heavier: 38.7, 39.0, 38.9, 39.6, 39.4, 40.4 ms); per draw, on and off were the same. With nothing to move, the switch costs the submitting thread ~0.2 ms (the look for reads elsewhere), which the card-bound frame does not see. Still to measure: a spot whose off stretches show "read by a read ahead elsewhere" (the 19:05, 19:35 and 19:51 ones did).
- **Measured G5c (2026-12-06, release of 08:18, FSR 3.1 Quality 2560×1440 to 4K, frame generation off, card measuring off, one spot: 6,000 against 6,058 draws a second; checklist test 20): better.** Off (recording 09:39:07, a fresh start, 49 s): 30.2 fps, 1% low 17.6, 0.1% low 16.6, 208 hitches, 106 doubled frames, card 90% busy, 16.1% of frames under 20 fps; 715 "read by a read ahead elsewhere" waits, mean 18.7 ms, max 26.0 ms. On (recording 09:35:56, switched on in F1, 39 s): 34.3 fps, 1% low 27.1, 0.1% low 23.5, 0 hitches, 4 doubled, card 100% busy; 0 read-ahead waits and 0 "fill of upload memory" waits (G5/G5b's failure did not return), about 1 read a frame moved on the card, none waited for instead. No picture problem, no F4 marks. At FSR Performance (1080p internal) the wait does not occur at all (recordings 08:38 and 08:58: 0 such waits). On by default since 2026-12-06.

**Where A6 stands:** at most ~0.6 ms a frame, of which the cause is not found. Finding it needs a probe (an empty list of ours between the last game list and the compare, to tell leaving the one from entering the other). Fixing it may need the compare recorded at the end of the last game list, a large change. Paused in favour of the lists without draws.

**The probe, built 2026-12-06 (`MUD_GAP_PROBE=1`, F1 Overlay, "Gap probe before the compare", live, off; recording checklist test 49):** while the card is measured (F1 Performance, MEASURE), an empty list of ours holding one pair of timestamps goes between a submission's last game list and the compare (`host/probes.rs`; the same list `MUD_CARD_PROBES=2` asks for at launch). With measuring off nothing changes. The result is on the recording's **BETWEEN** line: the gap before it is booked as "before the empty list before the compare (probe)" (leaving the game's last list; a kind of its own in `costs::LIST_KINDS`, before it booked with "our other lists"), and the gap after it stays "before our compare after the lists" (entering the compare). The list's own pair is on the **OURS** line as "an empty list before the compare (probe)". The copies back of readback objects (`MUD_READBACK_EVENTS`) go after the compare, so they do not come between.

**What the next step would have depended on:**
- **Mostly our closing work:** move it out of the tail, or do it only when a later list needs it. For example, bring a twin up to date where it is next read, not at every list's end.
- **Mostly the game's last commands:** look at what they are. Copies may be read-backs that the copy queue could do.
- **Mostly the change of list:** record the compare at the end of the submission's last game list instead of in a list of its own.

## 6. Phase B: the game's shaders (23.9 ms → target 2–5 ms less)

### B1. Fewer calls for the game's mesh draws: set aside after 0.1

0.1 measured a one-record call at 0.31 µs a draw, against 0.17 µs inside one call of all records and 0.55 µs when each record carries its root constants. Only draws that keep their constants could merge, so B1 saves about 0.25 ms at most. It is not built. What it would have been:


**If 0.1 shows** that a one-record `ExecuteIndirect` costs clearly more on the card than its share of an N-record call:
- Hold a one-record mesh execution in `Rec`, the way barriers are held (`host/rec.rs` 101–186).
- If the next one has the same pipeline and root arguments, and reads the next record of the same clamped scratch buffer, grow it to N records instead of issuing a second call.
- Flush on anything else.

**Rules:**
- Same draws, same order, same arguments.
- Flushed before any barrier, state change or other command.
- Each draw's cost timing (when measuring) becomes per call.

**Expected (after 0.1):** at most ~0.25 ms. **Risk:** medium. Not built.

Fewer constant bytes per draw is not worth doing either: 0.1 found no measurable cost in changed root constants.

### B2. Native 16-bit math in the translator (the largest translator change)

**What it needs:**
- a half type and f16 constants in the bitcode writer;
- `.f16` / `.i16` overloads of the DXIL operations (math, sample, load, input and output);
- the data layout `f16:16` / `i16:16`;
- 16-bit component types in the signatures (`container.rs`);
- the native low-precision shader flags;
- the device's `Native16BitShaderOpsSupported` checked at start (with a fallback to today's path).

**Set aside in G4:** the MIX line (0.6) found 16-bit math to be 1–3 % of the costliest programs, so the gain would be a small part of the 0.5–2 ms inferred here. It is also the largest translator change and the only one that is not exact (the last bit of some half results moves). Everything else went into G4 instead; B2 waits for a recording that shows more 16-bit work.

**Then, in order:**
1. scalar f16 math;
2. packed `v_pk_*` as two halves in one 32-bit register;
3. d16 sample and buffer results;
4. f16 interpolants;
5. mesh f16 outputs kept at 16 bits.

**Picture:** the same, apart from the last bit of some half results, which moves to the console's rounding. Checked on the card against today's results for every 16-bit operation, as the NORM change was (exhaustively where the input space allows).

**Expected:** 0.5–2 ms (inferred; 0.6 says how much of the costliest programs is 16-bit). **Risk:** medium-high; a large emitter change and one full re-translation. Switch: `NATIVE_16`, off until checked.

### B3–B5. Smaller exact translator changes, one re-translation together

| # | Change | Where | Expected |
|---|---|---|---|
| B3 | A range analysis that proves divisors and reciprocal square roots away from 0, removing more of the 531,000 legacy-product tests left with `LEGACY_MUL=data` | `bitcode/opt.rs` (`Module::nonfinite`) | ≤ 0.8 ms (the gap between `plain` and `data` in card-time.md) |
| B4 | Constant quad DPP and swizzle patterns in mesh programs as `QuadReadAcrossX/Y/Diagonal` instead of four lane reads and eight selects | `valu.rs` 163–164; `lower.rs` 6564–6584 | small, in the costliest group |
| B5 | The translator's own LDS dwords (mesh real counts, tickets) placed before the title's, so the LDS bounds checks and the extra group barrier go | `lower.rs` 6471–6476, 7220–7238 | small, all real-count mesh programs |
| B6 | A plain `v_cvt_pkrtz_f16_f32` on AMD (its conversion already rounds toward zero; needs an overflow test on the card). The `v_movrels` part is dropped: 0.6 found no register-indexed moves in the hot programs | `valu.rs` 846–854 | unknown |

**As built (G4, one re-translation):**
- **B3** (`MUD_LEGACY_RANGES`, on; with `MUD_LEGACY_MUL=data` only): `bitcode/opt/ranges.rs`, a range for each value (a span the card's rounding is allowed for) that proves divisions by values away from 0, logarithms and roots of positive values, saturated powers and the like finite; a legacy product keeps its zero test only where a factor may be infinite or not a number and the other may be 0. Checked against an evaluator on random programs and inputs (`ranges::tests`).
- **B4** (`MUD_MESH_QUAD_OPS`, on): constant DPP quad permutations and quad swizzles in mesh programs read across with `QuadReadAcrossX/Y/Diagonal`. Drawn on the card and WARP with the switch on and off (`quad_reads_in_mesh_programs_draw_as_before`).
- **B5** (`MUD_LDS_FRONT`, on): the real counts of a mesh program that keeps them in shared memory are 128 dwords in front of the program's own, so on a card of 64-lane waves its accesses past its end need no bounds check (`MUD_LDS_BOUNDS`). The extra group barrier stays: the counts are still written by one thread and read by another (`counts_in_front_of_shared_memory_draw_as_behind`).
- **B6** (`MUD_RDNA_FLOAT` bit 32, in the default set; `'31'`: as before): `v_cvt_pkrtz_f16_f32` is the host's conversion as it is; the card ISA tests' cases run it.
- Each changes the shader cache's key only when on, so with all off the translations of G3 are used.

Each is exact: same values, fewer instructions. Each is checked by the emitter tests and the card's ISA tests, and in a recording.

## 7. Phase C: measure first, then the user's call

- **C1. Coarser shading where the game asks for it. Set aside after 0.5:** the game asks only for full rate (1x1) in every call it makes.
  - If 0.5 had shown the game sets coarser rates (`RSSetShadingRate`; this card supports them), honouring them would cut pixel work where the console itself shades coarser.
  - The picture would then match the console's, not today's: today everything is shaded at full rate.
  - So it would be a switch, off by default, and only on the user's say.

## 8. Not in this plan (they change the picture)

- **Replacing the lighting chain** whose rays all miss (~5.9 ms; `ActivateRays`, `GenerateShaderBinOffsets`, final gather). Its results are the lighting.
- **Other picture changes:**
  - the game's settings, render resolution, FSR mode;
  - `MUD_AMBIENT=0`;
  - `MUD_LEGACY_MUL=plain`;
  - compute derivatives (closer to the console, but a change).
- **The memory compare and hash on another queue.** The next submission writes the same card copies, so the drawing queue would wait anyway (`host.rs` 5566–5639, 5747–5757).

## 9. Order of builds

| Build | Content | Re-translation | Check |
|---|---|---|---|
| G0 | Step 0 (0.2, 0.3, 0.5, 0.6 in the recorder; 0.1 bench run by me: done, B1 set aside) | no | one recording |
| G1 | A1 sync list in the job (built; F1 switch, on by default; measured: 0.3–0.45 ms a frame less between lists) | no | done (recording 2026-12-02 10:51) |
| — | A2 launch-switch runs (no build) | no | one recording each |
| G2 | A4 depth read state (built; F1 switch, off by default; measured: the depth changes stop, no time saved); A5 set aside (see A5) | no | done (recording 2026-12-02 11:19) |
| G3 | A6 step 0: a list's end timed apart (built, measuring only); G3b: the timestamps' copy at a list's very end timed apart (built) | no | done (recordings 2026-12-02 11:33 and 11:45): the compare's gap is the change into its list; ~225 game lists a frame, ~138 without draws |
| G4 | Everything left in one build, at the user's asking: draw-less lists left out (F1, on), A3 prelude fold (F1, off), A2's switches live (F1), B3 + B4 + B5 + B6 (launch switches, on) | **yes, once** | one recording: the F1 switches turned off and on in it (the `]` key runs it all, `overlay/script.rs`); the translator changes against the earlier recordings' PROGRAMS lines; picture check |
| — | B2 native 16-bit: set aside (0.6 found 1–3 % of the hot programs 16-bit; see B2) | | |
| G5 | Reads elsewhere done on the card (F1, on by default since 2026-12-06; G5c measured better, test 20), against G4's every-other-frame wait; G5b, G5c: what a fill reads, with our moves in the air | no | the `]` test: on three times against the settings as at the press; picture check |
| — | C1: set aside (0.5: the game asks only for full rate) | no | |

**What it could add up to:**
- Phase A: 1–3 ms. Phase B: 1–5 ms (B1 set aside after 0.1).
- From 31.5 ms (32 fps) in the usual heavy route, to about 26–29 ms (34–38 fps) with the frame generation off. With frame generation the shown rate doubles from there.
- These are estimates. Every step is measured before the next is chosen, and anything that measures as nothing is set aside, as in the last plan.

**The CPU side stays below the card.** Our submitting thread works 14–20 ms a frame, so it is not the limit until the card gets under ~23 ms. docs/perf-plan.md section 11a has the CPU items for then.
