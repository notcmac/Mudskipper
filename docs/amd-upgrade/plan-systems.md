# Systems review for speed: the frame's critical path and what to change (2026-12-10)

This review covers every system on the frame's path, from the title's command lists to the present, on the CPU and on the card. It looks for time to remove and for designs to change, with nothing taken out of the picture. It builds on `plan-waste.md` (W1-W11) and does not redo those items; where one of them is on the critical path, it is named here by its number.

Times are Claude's working time. A build and test round is about 10-15 minutes. Gains are per frame unless said otherwise. "Heavy" means 8,000-11,800 draws a frame.

**Owners.** Items in other agents' areas are marked, and nothing here edits their files:
- hitch agent: textures, descriptor slots, `draw.rs` texture paths;
- RT agent: `rt/`;
- memory agent: `pool.rs`, `shadow.rs`, windows, residency, `watch.rs`;
- waste agent: `waste.rs` and W1-W11.

## 1. Where the frame goes

### 1.1 The runs read

| Section | Recording / log | Draws a frame | Frame mean | p99 | Card | Card busy |
|---|---|---|---|---|---|---|
| Light standing (walk run 1, before the walk) | 142933 / 912972, +02:25-02:41 | 3,470 | 16.1 ms | 24.0 | 14.8 ms | 90-94% |
| Standing, 5,000 draws | 131038 / 908235, +00:52-01:17 | 5,160 | 21.7 | 35.6 | 17.3 | 78-83% |
| Heavy scene | 131038 / 908235, +01:18-01:26 | 10,480 | 31.9 | 52.9 | 24.2 | 68-78% |
| Heavy walk (walk run 1) | 142933 / 912972, +02:43-03:06 | 9,280 | 28.7 | 50.3 | 22.7 | 70-89% |
| Walk run 2 | 143345 / 913224, +02:00-05:00 | 7,830 | 24.1 | 50.5 | 20.7 | about 88% |
| Drive, RT off | 114904 / 903342 | 7,280 | 22.2 | 42.2 | 19.1 | about 87% |

All of them are RT on except the drive. No RT-on drive was taken apart here. The heavy walk (31-35 fps) matches the user's 25-35 fps driving, so it stands in for it.

### 1.2 The pipeline, as it runs today

1. **The title records.**
   - Its 8 job workers run on the E-cores (`MUD_TITLE_SLOW_CORES=2`).
   - Its main, render and submission threads keep processors 0-13, the P-cores they name.
   - Each list call only writes its arguments into a word stream (`list/thin.rs`, `MUD_THIN=1`).
2. **Translation.** 16 translator threads (`MUD_THIN_THREADS=auto`, no CPU set, so P- or E-cores) turn each stream into a host D3D12 list.
   - They start while the title records, 1,024 words at a time.
   - **One list is translated by one thread, in order.**
3. **The title submits.** About 9 submissions a frame go into the line (`queue/behind.rs`).
4. **The line.** One thread, `mudskipper-submit`, takes the submissions in order once their lists are translated. It joins them into 4-5 passes a frame.
   - For each pass it makes title memory and our copies agree: write-watch asking, refreshes, fills, the twin's sync, card copies, state preludes.
   - It then hands the lists to the send stage (`MUD_SEND_STAGE=1`), which calls ExecuteCommandLists.
5. **The card** runs the lists. The relay lands the finished flights and tells the title (fences, memory values).
6. **The present** is an entry in the same line. The title's present call returns once the present before it was shown (`MUD_SUBMIT_FRAMES=1`).

### 1.3 What the logs show

**F1. Heavy frames alternate long and short, and the long ones set the 1% lows.**
- In the heavy sections, frame times cross the mean in 88-89% of consecutive pairs:
  - 131038 heavy: mean 31.9 ms, sd 10.5; long frames (over 32 ms) average 41.7 ms, the rest 23.0;
  - 142933 heavy walk: mean 28.7, sd 9.8; long frames 39.5, the rest 22.1.
- The title's own present calls alternate the same way: "game's present +" 38-56 ms, then 19-25 ms.
- Draws translated in a long interval: 16,000-20,000. In a short one: 400-4,000. The per-second "draws 9-10k" is their mean.
- So p99 is 50-53 ms against a mean of 29-32 ms. The 1% low (19-21 fps) is the long frames, not the average.
- Two-frame sequence from the heavy walk, typical:

| Frame | Game present + | Draws | Line worked | Line stood at nothing | Line stood at untranslated lists | Line waited for the card |
|---|---|---|---|---|---|---|
| 45.4 ms | 37.6 | 19,471 | 23.0 | 6.5 | 8.8 | 0 |
| 23.9 ms | 23.1 | 543 | 22.8 | 0 | 0 | 3.8 |
| 44.2 ms | 53.0 | 16,916 | 14.4 | 13.7 | 10.0 | 0 |
| 29.0 ms | 23.3 | 3,288 | 21.2 | 1.0 | 3.6 | 6.5 |

- In the long interval, the line stands idle: the title has not submitted (5-20 ms), then the lists are not translated (2-13 ms).
- In the short interval, the line works flat out and waits for the card.

**F2. The card's idle time, by cause** ("the card's clock" line, averages over the section):

| Section | Card idle a frame | While the submitting thread was working | While the title had not submitted |
|---|---|---|---|
| Heavy (908235) | 7.2 ms | 4.6 | 2.6 |
| Heavy walk (912972) | 6.1 | 4.0 | 2.1 |
| Standing, 5,000 draws (908235) | 4.9 | 3.6 | 1.3 |
| Walk run 2 (913224) | 3.3 | 2.6 | 0.8 |
| Light standing (912972) | 1.2 | 1.0 | 0.2 |

Two-thirds of the card's idle time is the card having nothing queued while our one submitting thread prepares the next pass.

**F3. The line is a serial bottleneck.**

| Section | Line worked | Of the frame | Of it preparing | Write-watch | List steps (refreshes) | Card copies | Ready submissions wait for the line (M4), mean / p90 |
|---|---|---|---|---|---|---|---|
| Heavy | 22.4 ms | 70% | 13.1 | 2.9 | 9.0 (4.3) | 1.0 | 12.2 / 27.0 ms |
| Heavy walk | 16.1 | 56% | 13.9 | 2.8 | 9.5 (4.4) | 1.2 | 7.3-9.3 / 17.5-22.6 |
| Standing, 5,000 draws | 18.0 | 83% | 9.7 | 2.3 | 6.4 (3.0) | 0.9 | – |
| Drive, RT off | 15.2 | 69% | 13.2 | 2.6 | 9.2 (4.3) | 1.0 | – |

- About 9 of the 13-14 ms of preparing is the memory system's work: W7, W8 and W9 (memory agent).
- The rest of "line worked" is not split in release lines: choosing and joining (1.1-1.4 ms), waits for "lists in the air" (0.1-2.5 ms), and in the heavy run about 5 ms more (the present entry, sends, RT mappings). T0 (section 2) splits it.

**F4. The heaviest list is translated 2-3 times slower than the title records it.**

| Section | Translation thread time a frame | Longest list | Its calls / draws | Running | On E-cores | Lists late at submit | Latest |
|---|---|---|---|---|---|---|---|
| Heavy walk | 203 ms | 27.0 ms (p90 32.6) | 8,600 / 1,390 | 25.8 ms | 33% | 31 lists, 64.5 ms late in all | 18.1 ms |
| Heavy | 153 | 21.6 | 8,700 / 1,370 | 18.0 | 35% | 38 lists, 33.5 ms | 12.9 |
| Walk run 2 | 141 | 20.5 (p90 29.0) | 6,400 / 1,150 | 15.2 | 33% | 28 lists, 35.2 ms | 14.2 |
| Drive, RT off | 168 | 24.2 (p90 35.9) | 6,700 / 1,290 | 17.3 | 38% | 49 lists, 58.3 ms | 17.6 |

- The span from the list's first words translated to its end equals its translating time (20.6 against 20.5 ms). So the translator never waited for the title: translation is the slow stage.
- The title recorded the heaviest list in about 9-10 ms (span less lateness). We take 21-27 ms.
- The line stands at untranslated lists for 4.1 ms a frame in the heavy walk, and 8.8-13.2 ms in the long frames (F1).

**F5. In the bursts, the CPU is oversubscribed.**
- Our thread time in the heavy walk, per 29 ms frame: translation 203 ms, refresh threads 21 ms, line 16 ms, plus texture, relay, send, heap-sync and aside threads. That is more than 8 busy cores on average, and far more in the long interval, where 16,000-20,000 draws are translated.
- The P-cores (8, with 2 threads each) also carry the title's main, render and submission threads.
- The heaviest list's thread runs a third of the time on E-cores, and shares a P-core with a busy sibling the rest of the time.

**F6. The title's own threads stall in our code.**
- **RT builder calls** (`rt/builds.rs` `on_list`), per frame on the title's thread:
  - 2.0-2.2 ms recording builds;
  - 0.5-1.5 ms waiting for translation of its list so far (`thin::for_external`), the longest 1.2-5.0 ms.
- **Bake draws in order** (`MUD_THIN_BAKE=2`): the title waits 5-10 ms, once a second.
- **ExecuteCommandLists** takes up to about 2 ms on some frames (hand-over, readied, the twin sent up).
- In the long frames the line stands 5-20 ms "with nothing in the line". Whether the title is computing or waiting there is not in the release logs: T0.

**F7. The card, standing, with measuring on** (recording 113103, card 19.8 ms):
- the game's commands 15.3-16.5 ms;
- between lists 3.55 ms:
  - 1.74 ms before 166 game lists;
  - 0.51 ms before 98 state lists (W6);
  - 1.06 ms before 4 uploads of changed bytes (W9);
  - 0.24 ms is measuring only;
- after the game's barriers 1.1 ms;
- our own work 0.8 ms.

Of the 166 game lists, 85 hold nothing but barriers. Heavy scenes have no cost breakdown (measuring was off); the card there is 22.7-26 ms.

**F8. Pipelining depth matters a great deal.** Test 21 (recording 132052, `MUD_LATE_WAIT_LISTS=1; MUD_SUBMIT_FRAMES=0`, the game held in step with the card) ran 24 fps (about 4,900 draws a frame), where scenes of that size ran about 45. Our pipeline's latency is a throughput cost, not only a feel cost.

### 1.4 The critical path in a heavy frame

From F1-F4, a long frame runs like this:

1. The title records about 2 frames' worth of lists.
2. The translators fall behind on the 1-3 longest lists.
3. The line idles, waiting first for the title, then for translation.
4. The line then works through a backlog serially.
5. Meanwhile the card idles 4-5 ms a frame behind the line.

What decides the long interval's own length (the title's work, or the title waiting on our completion signals) is the one open question. T0 answers it.

## 2. The plan, ranked

### Quick wins: measurements and switch tests (no code, or under an hour)

| # | What | Evidence | Expected gain | Picture risk | Claude time |
|---|---|---|---|---|---|
| T0 | **Capture the critical path** (diagnostics timeline, `MUD_TIMELINE` with `MUD_FRAME_WAITS=1`) in the heavy walk | The release logs cannot say what the title does in the 5-20 ms the line stands "with nothing" (F1, F6). The timeline's report gives "the chain each present came out of", per thread. | None by itself. It decides between "the title is the limit" (do Q3, Q4, B3 first) and "our latency is the limit" (do Q1, M1, B1, B2 first). | None | 45-60 min: one diagnostics build round, reading the chains |
| Q1 | **Test R2, `MUD_SUBMIT_PREP`** (built in `host/prep.rs`, never run on this PC: no log has it) | It does a submission's planning, write-watch asking and early copies on prep workers as soon as the submission is submitted and translated. Ready submissions now wait 7-12 ms for the line (F3); that wait becomes prep time. | Line −3 to −6 ms a frame in heavy scenes. Card idle behind the line −2 to −3 ms. Frame −1.5 to −3 ms heavy, −1 standing at 5,000 draws. | Medium: a missed write means stale bytes. The `check` mode counts differences first. The title writes bytes already-submitted lists read 3-9 ms before our turn (B2), so the early copies are exact only where the check finds no difference. Now the fps agent's. | 15 min a run. 10 min to make it A/B-able in release: its `ab::pick` is diagnostics-only. Allow 1-2 h if the check mode shows rot against newer features (port twin, `MUD_JOIN_WIDE`, card side blocks). |
| Q2 | **`MUD_LANE_CORE=1`**: the submitting thread alone on a P-core | The line is 56-83% busy (F3). On a P-core shared with a busy sibling it runs about 30-40% slower. | Line −10 to −25%: −2 to −4 ms a frame of line time; card idle −1 to −2 ms in heavy scenes. Loses 2 logical processors for others; the A/B decides. | None | 15 min (plus 10 min to make it A/B-able in release, as Q1) |
| Q3 | **The title's cores again** (`MUD_TITLE_SLOW_CORES` 2, the default, against 1 and 0), heavy walk | Chosen 2026-11-30, before thin translation, the line, port 5 and the rest. F1 and F6 suggest the title's own threads may be the limit in the long frames. | −3 to +3 ms; unknown. Worth it only if T0 shows the title's threads on the critical path. | None | 20 min, two runs: it is set at thread creation, so it cannot be A/B'd in one launch |
| Q4 | **RT builds into the stream in heavy scenes** (`MUD_RT_BUILDS_IN_STREAM`, built) — **RT agent** | 2.0-2.2 ms a frame of builds, plus 0.5-1.5 ms of waiting for translation, on the title's thread at its builder calls (F6). B1 measured it standing only, card-bound: no gain. | Title thread −2.5 to −3.5 ms a frame. Frame −1 to −3 ms in heavy scenes if T0 shows the title limiting. | Low (RT agent's checks) | 15 min |
| Q5 | **`MUD_LATE_WAIT_LISTS=512`** (256 now) and, separately, **`MUD_SUBMIT_FRAMES=2`** | About 255-290 host lists a frame (198 game lists plus 57-86 state lists), so the 256 cap binds within about one frame: the line waits "lists in the air" 2.5 ms a frame in the heavy scene. F1's beat may come from the one-present slack. | 0 to −1.5 ms in the heaviest frames; possibly evener frames. Adds latency (up to a frame), and more descriptor slots and upload memory held: watch "tables asked, N refused". | Low | 15 min each |
| Q6 | **A bake's wait made shorter**: the lists a bake draw waits for (`thin::Front::bound`, `MUD_THIN_BAKE=2`) moved to the urgent queue (`hurry`) | The title waits 5-10 ms once a second (F6). A once-a-second stall of that size lands in the 1% lows. | One frame a second 5-8 ms shorter: +0-2 fps on the 1% low. | None: the same order, only who translates first | 30-45 min plus a run |

### Medium items (1-4 h each)

**M1. Even presentation.** The 1% lows are F1's long frames.
- Pace the shows to a smoothed interval. Never hold the line: the pacing goes on the send stage, behind the present's copy (`host/send_stage.rs`).
- Reuse the frame-generation pacer's ready-first logic (`framegen.rs`) for the frame-generation-off path.
- Gain: in heavy scenes p99 from about 50-53 ms to an estimated 36-40, so the 1% low from 19-21 fps to about 25-28. The mean moves by under 0.5 ms. Motion becomes smoother.
- Cost: up to about 10 ms more latency on the short frames. Anti-Lag 2 stays on.
- Picture risk: none.
- Claude time: 2-3 h, plus a run and the user's feel test.
- Do it after T0: if the beat comes from our own line (`MUD_SUBMIT_FRAMES`, Q5), fixing the cause is better than pacing over it.

**M1 as built (2026-12-10): `MUD_PRESENT_PACE`, `host/pace.rs`, off by default, A/B-able.** The design changed from the outline above, after reading the present path.
- **Why it cannot go on the send stage.** The swap chain lives on the one drawing queue. A D3D12 Present is a queue operation, so a Present called later goes behind whatever was sent meanwhile: the next frame's lists, which delays the flip by their run. Holding the queue itself stalls the card. True display pacing without either needs a present queue of its own:
  - every write to the back buffer moves to it;
  - fences between it and the drawing queue keep the title's picture safe until it is copied.
  That is 1-2 days of work with a risk of tearing; not built.
- **What was built instead.**
  - The Present waits on the line's thread, but only while nothing stands in the line behind it. It ends the moment a submission, signal, wait or present of the title's arrives, so no work of the title's waits for it. After a short frame the line mostly stands idle anyway (F1).
  - It waits only when the frame before is on the card already; otherwise the card decides when this one shows.
  - Hold: to 0.9 of the average interval between shown frames, at most 0.4 of it and 12 ms.
- **What it measures.** A thread of its own times when each frame was shown: the copy run on the card and the Present made, whichever is later.
  - The log gives these intervals by phase every 5 s (mean, percentiles, sd, 1% low), beside the Present calls' intervals.
  - The recording's frame lines time only the Present calls. Those are paced by construction, so the honest test is the shown intervals, the mean frame time (throughput) and the user's eyes.
- **Run.** `-Move -Seconds 300 -Extra "MUD_AB=20,MUD_PRESENT_PACE"`. Compare paced and unpaced phases:
  - the shown intervals' 99th percentile and sd;
  - the frame mean (it must not rise);
  - "cut short" and "not on the card yet" counts, which show how often the rules kept it from waiting.
  - `MUD_PRESENT_PACE=watch` alone measures whether shown frames alternate as much as the Present calls do.
- **Test 25, the user's drive** (play-1796922293, `MUD_AB=20,MUD_ASK_VIEWS_ONCE,MUD_PRESENT_PACE`, world 17:06-17:12):
  - **No frame was held.** 6,446 of the 6,544 paced frames came early enough to be held, but the line always had work queued behind the present. One frame found the frame before not yet on the card.
  - **Shown on the card:** paced phases mean 27.5 ms, p99 42.2, sd 4.4; unpaced 28.5 ms, p99 43.9, sd 4.6. The difference is the scene.
  - **The shown p99 is about 2 ms below the Present calls' p99,** so the display varies about as much as the frame lines say.
  - **No long-short beat while driving:** sd 4-5 ms, against 10 in the heavy walk. The card (92% busy) sets the rhythm there.
  - **So M1 stays off by default.** It costs nothing while driving but does nothing either. `watch` remains for measuring display-side lows. Pacing a card-set rhythm would mean holding queued work, which costs frames. The lows while driving have to come from card time (B3, B4), B1 and the hitches.
- **Tests:** 8 unit tests in `host/pace.rs`. The switch, the average, the hold and its caps, and the holds ending at once on line work are tested directly. A simulated 45/22 ms beat becomes about 30/37 with the same mean (sd 11.5 → under 4.6), and even frames are never held.

**M2. Present off the line** (perf-plan 5.5, `PRESENT_ON_SEND`, never built).
- The present entry runs on the line: the overlay, the present's copy list, `send_stage::drain()` and `Present` itself. Each present waits for the send stage to empty.
- The heavy run's line has about 5 ms a frame not split in release lines (F3).
- Gain: up to −2 to −4 ms of line work a frame; T0 measures it first.
- Risk: medium-high (order against the relay and the send stage); the order-model tests catch most of it.
- Claude time: 2-4 h.

**M3. One whole P-core for the urgent translator.** This extends W2 (waste agent: `MUD_URGENT_FAST`; coordinate).
- The thread translating a submitted list gets a CPU set of one logical processor per P-core, so its HT sibling stays free.
- Lower-priority translators are steered to E-cores while an urgent list runs.
- The heaviest list today: a third on E-cores, the rest mostly sharing a P-core (F4, F5).
- Gain: heaviest list −3 to −6 ms beyond W2. Line stall at untranslated lists −1 to −2 ms a frame in heavy scenes.
- Risk: none to the picture. Core plans 1 and 2 lost because they moved our threads off the P-cores; this moves one thread onto a whole one.
- Claude time: 1-1.5 h, after W2's A/B.

**M4. Descriptor slots made ahead of the translator** — **hitch agent's area** (descriptor slots); proposed to them, not built here.
- For lists over a few thousand calls, a helper walks the stream one chunk ahead of the translator. It makes the slots the next draws' tables will read with `HostHeap::mirror(…, for_draw = false)`, as heap-sync and heap-prewarm do already.
- The translator then finds them made.
- Slot making is about 27% of translation (run C profile: 48 of 180 ms), and the same share of the heaviest list.
- Gain: heaviest list −20 to −30%, so −5 to −8 ms in the heavy walk.
- Risk: medium. A helper holding a slot's lock when the translator needs that slot reopens W1's waits; R-W1b counted 47,708 same-slot waits.
- Claude time: 4-6 h.

### Bigger redesigns (a day or more)

**B1. One title list translated by several threads at once.** **In progress by the fps agent (2026-12-10), in stages:**
- **Stage 0** (`MUD_THIN_SPLIT=verify`). A light pass on a thread of its own feeds the 19 set operations through the same `State` setters, on a shadow back list. It snapshots the title-visible `State` at split points: the first TARGETS, SET_PIPELINE or BARRIER after N calls. Each snapshot is compared, field by field, with the real translator's.
- **Stage 1.** The segments become extra title lists in the same submission, translated in parallel. Bake lists are never split, nor anything after a HOST_CALL.
- **Its estimate:** 13-17 h in all. Expected while driving: frame −1 to −3 ms, p99 −5 to −10 ms. That is more cautious than the outline below.

The outline as first written:
- **Why.** F4: the heaviest list is translated 2-3 times slower than it is recorded, on one thread, and finishes 13-18 ms after its submission. No amount of per-call trimming (W3, W5, W10) closes a 2-3× gap.
- **Design.** Most of the pieces exist already.
  - A title list can already be several host lists: `list.rs` `cut` splits a list at its waits into `earlier` parts. `draw::State::replay` puts "what the title set so far" on a fresh host list.
  - For a list over N calls (say 3,000), the stream is cut into segments at the title's own barrier points.
  - A light pass runs ahead over the set calls only: pipeline, root signature, tables, constants, views, targets, viewports, buffers. It gives each segment's starting `State` in about 0.5-1 ms for 9,000 calls.
  - Each segment is translated on its own thread into its own host list, with `replay` at its start.
  - At submission the segments go in order, each with its prelude for texture states, as consecutive title lists already do (`list.prelude`, `HostList::goes`).
  - Lists with a host call (RT builder, FidelityFX) or bakes in order are not cut at or after that call.
- **Gain.**
  - The heaviest list's lateness at submission goes from 13-18 ms to about 2-4.
  - The line stands at untranslated lists 3-5 ms a frame less in the heavy walk, and 8-12 ms less in the long frames.
  - Frame −2 to −5 ms in heavy scenes; p99 −8 to −12 ms.
  - The card pays about 10 more list boundaries and preludes a frame: +0.1-0.3 ms.
- **Picture risk.** Medium-high, but checkable:
  - The same commands must come out. A unit test compares a whole translation with a cut one, command by command, on captured streams (`mudskipper replay` has the captures).
  - Behind a switch, A/B-able.
  - Watch the per-list memos (`MUD_DRAW_MEMO` hits fall per segment, costing thread time not latency) and the precise barriers' "writes before" at a segment's start.
- **Claude time.** 12-20 h: design 2 h; the light pass and `State` start 4-6 h; the segment scheduling in `thin.rs` 3-4 h; submission and preludes 2-3 h; tests and A/B 2-4 h. Touches `list/thin.rs`, `list.rs` and `draw.rs`'s `State` (not its texture paths).

**B2. A line in two stages** (with the memory agent; Q1 first). **Revised 2026-12-10 after the fps agent's byte test.**
- **The finding.** The title writes bytes that lists it has already submitted read, 3-9 ms before our line's turn for them.
  - So reading title memory at the title's submit, or anywhere before the line's turn, is not exact.
  - That rules out the first design: memory work for passes k+1 … k+n on helpers while pass k is sent.
  - The same holds for any early copy of title memory, including the copy half of R2 (Q1): its `check` mode is what shows whether its floors catch these writes.
- **What can still overlap,** because it does not read title memory:
  - planning;
  - list folds;
  - joining;
  - preparing card-side lists and uploads of bytes already read at the turn;
  - the send.
- **What stays at the line's turn:**
  - the write-watch asking;
  - the refreshes;
  - the twin's sync;
  - snapshots.
  These can only be made cheaper (W7-W9), or done by more threads at the turn (a wider fork at the turn), not earlier.
- **Gain, revised:** card idle behind the line −1 to −2 ms a frame in heavy scenes (was −3 to −3.5). Frame −1 to −2 ms. The rest depends on W7-W9.
- **Risk:** medium.
- **Claude time:** 1 day, shared with the memory agent.

**B3. Overlapping the title's compute with its drawing on the card.** Studied 2026-12-10; no code yet. Test 25 showed that driving is card-set (card 92-100% busy), so this moved up.

*Why the title's async compute is off today.*
- `MUD_RECORD_THREADS=auto` (Fast set) patches the title from five to eight recording threads (`apps/mudskipper/src/subrender.rs`, ported from cmac). The same patch sets the title's `g_rdev_async_compute_enabled` to 0.
- The reason, from its own notes: each recording thread would get a second context for async compute, and the title has twelve "track slots" for its contexts. That is the queue-slot pointers in every texture's state record, plus a byte-wide slot mask. Five threads plus the render thread, two contexts each, are eleven; eight threads would need eighteen.
- So async compute on means five recording threads, unless the title's slot mask and state records are patched further. That is deep reverse engineering: 1-3 days, high risk, and only worth it if B3 pays.

*What the title does with it on.*
- Run play-1796307421 (2026-12-03, before the thread patch), with `MUD_CARD_SPANS`: the title's compute queue carried 4.7-6.7 ms (mostly 4.8-5.4) of 35-37 ms of card work a frame. That is about 13-15%.
- The shaders were slower then. Scaled to today's card (17-20 ms standing, 23-26 ms heavy), that suggests about 2.5-3.5 ms standing and 3-4 ms heavy of the title's compute would go to its async queue. Measure it in run B3-0 rather than trust the scaling.
- The hooks for it are already in place: `cctx_kick_async_q` in `heap_events.rs`, and the async table fill in `tablefill.rs`.

*What `MUD_COMPUTE_QUEUE` does today* (`crates/mudskipper-gpu/src/host/cq.rs`, built for the combined GPU plan's system 3; never measured in the world: the 2026-12-03 runs with it never reached the world).
- The title's compute lists become host compute lists after a trial. Their first 3 recordings run on the drawing queue. A list that touched a depth texture stays a drawing list, and one that touches one later is cut there and continues as a drawing list.
- **Stage 1** (`=1`): the drawing queue waits behind every stretch of compute lists. The order and the picture are exactly as today. This checks the compute lists and the hand-offs.
- **Stage 2** (`=2`): a compute stretch still waits for all earlier drawing work. The drawing queue waits for the compute queue only where something ties them:
  - a texture both use;
  - one of our copies in the card's memory both use (changed bytes sent up, the compare);
  - a title wait met by work still on the card;
  - what our card steps read;
  - a list behind compute lists in the same submission;
  - everything, with `MUD_UPCOPY_CHECK` or `MUD_UP_QUEUE` on (both off in the Fast set).
- The host fence is signalled on a third "join" queue that waits for both, so everything that waits on that fence still means "all submitted work ran". The recording counts the drawing queue's waits by why, and the stretches that ran beside compute without a wait.
- Resource states: compute lists read shader resources as non-pixel ones (`compute_state`). Precise barriers inside compute lists fall back to full drains, which stall only the compute queue.
- Our own work stays on the drawing queue and is ordered against the compute queue through the ties above:
  - state preludes;
  - card steps;
  - the twin's sync and snapshot list;
  - RT structure mappings (sent ahead of the lists that build);
  - relay fetches (`cq::fetch`).
- `MUD_SHADER_COSTS` and `MUD_CARD_SPANS` make the drawing queue wait. Do not time the overlap with either on.

*The gain, estimated* (recording 113103, standing, `MUD_SHADER_COSTS=1`):
- The game's commands are 14.8-15.4 ms (draws 1.7, mesh 3.6-3.9, compute 9.5-9.8).
- The drawing queue also stands in bubbles async work can fill:
  - 3.55 ms between lists;
  - 1.1 ms after the game's barriers (554 global barriers, 0.69 ms of gaps);
  - cold starts.
- The largest compute programs are the lighting families: indirect light 2.42 ms, final gather 1.25, reflections 1.11, RaytracingResolve 0.87, TAA 0.37. Their likely partners are the shadow and G-buffer mesh passes (mesh 3.7 ms, raster- and depth-heavy).
- If 40-70% of the async work hides:
  - standing −1 to −1.8 ms of card;
  - heavy and driving −1.2 to −2.5 ms.
  The cross-queue waits (two fences per stretch, about 20-50 µs each) take back 0.2-1 ms.
- Net, honestly: −0.5 to −2 ms of card while driving, possibly nothing. Five recording threads instead of eight costs CPU time, which matters only where the CPU sets the frame. Driving is card-set, so likely little.

*Risk.* High.
- Cross-queue synchronization bugs show as device removal (a wait that never ends) or as flicker (a missing tie). The code has not run in the world since it was written, and much has changed since: port twin, the relay, the send stage, joined parts, host RT, `MUD_HOME_GPU`.
- Every run needs pictures, a flip-book look, and the recording's "waited for the compute queue, by why" counts.

*Runs proposed.* Release; each a launch of its own, since neither switch changes mid-launch. All standing at the opening spot, 150 s, with `MUD_REC_AUTO=1; MUD_REC_PICTURES=1`. Compare the same world window (seconds 20-80 of the world).
1. **Baseline:** today's defaults (eight threads, async off).
2. **B3-0, async on, no overlap:** `MUD_RECORD_THREADS=5; MUD_CARD_SPANS=1`.
   - The title's compute-queue share today ("card by queue").
   - What five threads cost.
   - Whether the picture with the title's async compute on is right (it was the default before 2026-12-06).
3. **B3-1, stage 1:** `MUD_RECORD_THREADS=5; MUD_COMPUTE_QUEUE=1`.
   - The compute lists and the hand-offs on today's code.
   - The same picture is expected.
   - Watch for device removal and for "compute lists cut / kept off for depth".
4. **B3-2, stage 2:** `MUD_RECORD_THREADS=5; MUD_COMPUTE_QUEUE=2`, standing, then `-Move -Seconds 240`.
   - Card time and fps against B3-0 at the same windows.
   - "Waited for the compute queue, by why", and the stretches beside compute without a wait.
   - Pictures and flip book, for flicker.
5. If B3-2 gains 1 ms or more with a clean picture: a drive A/B by launches (B3-2 against the baseline) for the user's eyes and the 1% lows.

*Results of the four launches* (2026-12-10, release 18:48 with the F5 defaults, standing 150 s, RT on, `MUD_FSR_4K=quality` for pictures): baseline play-1796929649, B3-0 play-1796929894, B3-1 play-1796930138, B3-2 play-1796930374.
- **No device loss, no new warnings.** Warning kinds and counts are the same as the baseline's. The pictures' bursts show no flicker: standing frames change by 0.2-0.5 a pixel, and B3-2's burst, taken while walking into shade, changes smoothly. The pictures were deleted after the look.
- **The title's async queue (B3-0, card by queue):** 2.0-2.2 ms of 18.3-20.6 ms of card work a frame, about 11%.
- **Stage 1:** 12-13 stretches a frame. **Stage 2:** 12-14 stretches and 17-25 lists. No list was cut or kept off for depth.
- **What tied the queues in stage 2:** the drawing queue waited for the compute queue 7.2-8.9 times a frame, nearly all of them "a game wait met on the card" (the title's own fence waits between its queues). Drawing went beside compute 3.1-3.7 times a frame.
- **Card and frame at the same spot** (4,800-5,600 draws a frame, medians of world seconds):

| Run | Draws | Card | Frame | fps |
|---|---|---|---|---|
| Baseline | 5,150 | 18.9 ms | 19.5 ms | 51.3 |
| B3-0 | 5,108 | 19.6 ms | 19.9 ms | 50.2 |
| B3-2 | 5,365 | 17.7 ms | 18.5 ms | 54.2 |

  - World seconds 60-100 give the same picture: baseline frame 19.5 ms (p99 29.1), B3-2 18.5 ms (p99 28.1) with 4% more draws.
  - B3-1 stood in another scene (4,400 draws) and cannot be compared.
  - At over 7,000 draws, B3-0 and B3-2 are equal (19.5 ms card). That bin's scenes differ.
- **The cost:** with the title's async compute on, the title makes 35-37 submissions a frame instead of 8.7. The submitting thread works 16.5 ms a frame against 13.4 ms, about +3 ms. That counts where the CPU sets the frame (the heavy walk), not where the card does (driving).
- **Verdict:** worth pursuing.
  - Standing, the card is about 1.2 ms faster than the baseline and the frame about 1 ms faster (+5% fps), with a clean picture.
  - Next: a drive A/B by launches, B3-2 against the baseline, for the user's eyes and the 1% lows.
  - Then, if it holds, cut the line cost. Let the line prepare the title's compute-queue submissions together with the drawing queue's, so each pass's fixed work (write-watch asking, the twin's sync) is paid once. That work is the fps agent's (`queue/behind.rs` joins). Without it, a CPU-set walk may lose what the card gains.

**B3b. Async compute with eight recording threads** (planning only, 2026-12-10).

*How the limit works today.* `apps/mudskipper/src/subrender.rs` (from cmac) and `mudskipper_game::subrender` hold these facts:
- **The context slot mask.** Each recording thread's drawing context takes a "queue slot" (stored at `ctx+0x12300`) from a byte mask. The title sets the mask with `mov byte [mask], 0x1F` at rva 0x247_0CE4; by the instruction's displacement, the mask itself lies near rva 0x75D_DB7C. A context without a slot indexes with −1.
  - The patch sets the mask to `(1 << threads) − 1`: 0xFF for eight threads, every bit of the byte.
- **Texture state records.** Every texture's record has two pointers per queue slot for five slots: `first_use_rec` at +0 and `worker_xrec` at +0x28. The title's six instructions that index them are replaced. Slots 5 and up go to a side table keyed by the record's address (`track_cell`), which today holds slots 5-7 only (`((slot − 5) × 2 + kind).min(5)`).
- **The async queue object** ends with an event per slot (six in the build). The patch already makes it longer and adds events for the added index bytes.
- **The note's "twelve track slots for all its contexts"** (the render thread's plus five threads' two each, eleven). Its structure is not named in our tables. Finding it is the first piece of work.

*What eight threads plus async compute would take.*
1. **Reverse engineering, 4-8 h.** Disassemble the slot allocator: the readers of the byte mask, and where the render thread's and the async contexts' slots come from. Find the twelve-entry structure and every array indexed by queue slot (`cmp reg, 0xB/0xC` bounds, `[base + slot*8]` uses). There is no disassembler on this PC: about 30 min to set up capstone in an isolated `uv` environment over the title's executable.
2. **Patches, 4-6 h.**
   - Replace the byte mask's allocation with a wider one (a detour of the allocator), or give the async contexts slots from a range of our own.
   - Widen `track_cell` to every slot used (sixteen to eighteen).
   - Move the twelve-entry structure with `move_data_if`, as the other per-thread tables are moved, with room for the added slots.
   - Size the async queue's events for every slot.
   - Re-enable the title's switch.
3. **Tests and runs, 1-2 h plus 2-3 launches with pictures.**

*Total:* about 1.5-2.5 days of Claude time.

*Risk:* high, and on the title's side. A slot two contexts share, or one an array lacks, corrupts the title's own texture state tracking, from which it makes its barriers. That shows as flicker, wrong pictures or hangs, and our translation can't catch it.

*Worth it only if eight threads still pay.*
- The eight-thread figures date from before thin translation and most of today's CPU work: 35.4 against 33.7 fps, 1% low 24.8 against 22.2.
- Cheap check first: a CPU-set heavy walk by launches, `MUD_RECORD_THREADS=5` against the default, async compute off in both: `-Move -Seconds 240 -Extra "MUD_RECORD_THREADS=5"` against the defaults.
  - Compare heavy-walk frame mean and p99, and the line's "stood at nothing" (the title not submitted).
- If five threads cost under about 1 ms there, async compute with five threads is the answer and B3b is not needed.

*Claude time.*
- Reading the four runs: 45-60 min.
- Fixing what stage 1 or 2 shows on today's code: 2-6 h, likely in `cq.rs` ties and `list.rs` cuts.
- Async compute with eight threads (title patching): 1-3 days, only if B3-2 pays and the thread loss matters.

*Step 1 result (2026-12-12): not built; unsafe as a title patch.* Found with the decompile and a disassembly of the build (rvas from image base 0x1_4000_0000):
- **There are three slot spaces, not one.**
  - Drawing contexts: the byte mask at 0x75D_DB7C (0x1F, set at 0x247_0CE4; taken at 0x583_645C, given back at 0x248_3ABF). Slot `31 − lzcnt(bit)`, 0-4, an int at `ctx+0x12300`. The render thread's context has −1.
  - Async compute contexts: their own byte mask at 0x75E_7C15 (0x3F, set at 0x247_1140; taken in 0x1C2_B790, given back at 0x247_53CB). The id is `12 − (lzcnt(bit) − 24)`, so 5-10, a byte at `ctx+0x12300`. It is the fence id's top byte and indexes the async queue object (0x75E_7088): six 0x210 rings in a 0xC60 block, with base 5 at +0x20 and count 6 at +0x24, made in 0x247_A670. It also indexes `DAT_1475df050[11]`, the queue table at 0x689_29D0 ([11]) and the arrays at 0x75E_72A0 and 0x75E_7300 ([11] each). Two fence functions (0x4DA_D000, 0x4FB_0A50) hard-code ids 5-10: `lea ecx,[rax-0xb]; cmp ecx,-7`.
  - **The "twelve": the context index.** A u16 mask at 0x75E_7EB8 (0xFFF, set at 0x247_116E; taken in 0x5EB_21B0, given back in 0x247_51C0) gives every context (render, each drawing context and each compute context) an index 0-11 at `ctx+0x12190`. 473 instructions load it.
- **Why it can't be widened safely.** Every texture's state record is sized by this index: `0x84 + subresources × 12 × 8` (0x48_D845). It is addressed as `+0x84 + (index × count + sub) × 8`. Its fixed 0x80-byte header holds a u32 stamp per index at +0x50..+0x80, followed by the count and size at +0x80/+0x82, so the stamps can't grow in place. Besides the records, about 300 of the 473 loads index other arrays of 12, heap and static (`[reg+idx*8]` 210, `[reg+idx*4]` 96). Another 139 could not be followed automatically.
- **The count.** The title uses 1 + 5 + 5 = 11 of the 12 indexes. Eight threads with async compute need 1 + 8 + 8 = 17. When the mask is empty, the index comes out −1, and the title then writes outside every per-index array.
- **What 17 would take.** A wider index allocator, the record size, a side table for the header stamps, and finding and moving or growing every per-index array. Compute ids 5-12 would also need eight rings, both range checks, and the 11-entry id arrays. That is the original cmac table scan again (hundreds of sites), with corruption of the title's own barrier state as the failure mode. That is not a conservative patch.
- **The one variant that stays within 12:** eight drawing threads, but async contexts on only three of them (1 + 8 + 3). It would need three more things:
  - a patch to the worker loop in 0x43C_38A0, which today drops to the thread count where the first compute context fails;
  - per-thread gating of "use async for this pass" (0x522_DDA0 reads only the global flag);
  - proof that no structure is indexed by both the drawing slots 5-7 (which the thread patch gives) and compute ids 5-7, since both live at `ctx+0x12300`.
  With no index to spare, it is unproven, and it is not built.
- **Next:** the cheap check above (five threads against eight, async off). Use async compute with five threads (`MUD_RECORD_THREADS=5; MUD_COMPUTE_QUEUE=2`) if the walk loses under about 1 ms.

**B4. The game's shaders: the largest card lever** (parked translator work; listed because 45 fps 1% lows need it, section 4).
- The game's commands are 15.3 ms standing and an estimated 19-21 ms in heavy scenes.
- Against the console: 1.4-1.7× the instructions; vector ALU 1.8×, scalar 3×, branches and waits 5×. The legacy-multiply zero tests are the largest single part.
- Gain: bringing that toward 1.2× saves an estimated 3-5 ms in heavy scenes, more than every other card item together.
- Claude time: days, uncertain. Each change needs a full re-translation and a picture check.

**B5. Long term: buffers read by address instead of per-draw views.**
- Port 5 already reads constant buffers raw. RT's replacements already read title memory by address on the card.
- Extending that to typed and structured buffer reads would end most per-draw buffer view making: 37,700-59,000 a frame, of which 23-29% are made fresh.
- It needs the translator to decode buffer descriptors in the shader, and the memory system's coherence for by-address reads.
- Gain: −15 to −25% of translation thread time, and less contention (F5).
- Risk: high; weeks of work.
- Not now. It is noted so B1 and B2 do not block it.

### Items of other agents that sit on the critical path

| Item | Owner | Why it matters here |
|---|---|---|
| W1 (`MUD_SLOT_PREPARE`) | waste | The heaviest list's lock spikes: its tail, and so the 1% lows |
| W2 (`MUD_URGENT_FAST`) | waste | Base for M3 |
| W3, W5 | waste | Per-draw cost of the heaviest list, and the oversubscription of F5 |
| W6 (`MUD_PRELUDE_FOLD`) | waste | Card −0.3 to −0.6 ms (F7) |
| W7, W8 | memory | 2.6-2.9 ms of write-watch and 4.3 ms of refreshes on the line each heavy frame (F3) |
| W9 | memory | 1.06 ms of card gaps before uploads (F7) |
| Twin sync at the title's ExecuteCommandLists | memory | Title thread up to about 2 ms (F6) |
| Q4 | RT | Title thread −2.5 to −3.5 ms |
| M4 | hitch | See M4 |

## 3. Order

**Revised 2026-12-10 after Test 25** (driving is card-set):
- B3's runs come next (B3-0 to B3-2).
- B1 is in progress (fps agent). M1 is done and stays off.
- T0 waits: it matters for the CPU-set walk, not for driving.

The order as first written:

1. **T0**: one diagnostics build and one run. It sorts everything below.
2. **Q1, Q2, Q5**: switch tests. Q4 goes to the RT agent.
3. If the title is the limit in the long frames: **Q3**, then **Q4**'s result, then **B3**.
4. If our latency is the limit: **B1** (the heaviest list), then **B2** with the memory agent.
5. **M1** once the beat's cause is known (after T0 and Q5).
6. **M3** after W2's A/B. **M2** if T0 shows the present entry costing over 1 ms a frame.
7. **B4** when the translator work resumes. **B5** stays a direction.

Claude time for the CPU side (T0, Q1-Q6, M1-M3, B1, B2): about 3-5 days of work, plus about 10 runs. The runs are the user's or the lead's time.

## 4. What would it take to reach 45 fps 1% lows while driving

45 fps 1% lows means 99% of frames at 22.2 ms or less, with frame generation off.

Today, in the heavy walk, which matches the user's driving:
- frame mean 28.7-31.9 ms;
- p99 50-53 ms;
- the card 22.7-24.2 ms, card busy 70-89%.

**The CPU side.**
- With the CPU path fully hidden behind the card (B1, B2/Q1, Q2/M3, W1-W5, W7-W8), the frame comes down to the card's time: about 23-24 ms mean in heavy scenes.
- With even pacing (M1), the long-short beat goes.
- That gives about 38-42 fps average while driving, with 1% lows of about 30-33. That is a real step from 25-35 and about 20.
- **Revised 2026-12-10.** Title memory cannot be read before the line's turn (B2), and the fps agent's B1 estimate is more cautious. The CPU side alone is more likely to give about 35-39 fps average and 1% lows of 27-31, unless W7-W9 make the work at the turn much cheaper.
- It is not 45.

**The card side.**
- For p99 at 22 ms, the card itself must average about 19-20 ms in the heaviest driving scenes: 3-6 ms less than today.
- The only lever of that size is the game's shaders (B4). Async compute (B3, unknown), W6 and W9 (about 1 ms together) and RT's 0.6 ms add up to perhaps 2-4 ms at best.

**Stability.** No hitches either: streaming, textures and the bake stall (hitch agent, Q6). One 50 ms frame a second costs the 1% low by itself.

**Honest assessment.**
- CPU work alone cannot reach 45 fps 1% lows while driving. It can reach roughly 35-42 average, with 1% lows of about 27-33 (revised range), in several days of Claude time.
- 45 needs, in addition, the shader translator's overhead cut (B4, parked) and probably async compute (B3).
- The goal is reachable only as a multi-week program. B4 is the uncertain part.

## 5. Runs proposed (for the lead: nothing here was run)

All of them use `claude-tools\test-run.ps1`, with the settings in `-Extra`.

1. **T0, the critical path (diagnostics build).**
   - `-Build diag -Move -Seconds 240 -Extra "MUD_TIMELINE=170+190+210,6,%LOCALAPPDATA%\mudskipper\logs\timeline-heavy.json; MUD_FRAME_WAITS=1"`
   - The times are seconds after the process starts. In walk run 1 the heavy stretch began about 130 s after the world; move them to the heavy stretch if the load is shorter or longer.
   - Read: per long frame, which thread's work or wait each present's chain ran through. In particular, what the title's render and submission threads do in the "nothing in the line" gaps.
2. **Q1, R2 in check mode.**
   - `-Move -Seconds 240 -Extra "MUD_SUBMIT_PREP=check"`
   - Read the R2 line's check differences: they should be 0.
   - Then, with the switch made A/B-able in release (10 min): `-Move -Seconds 300 -Extra "MUD_AB=20,MUD_SUBMIT_PREP"`
   - Read per phase, world seconds only: "line worked", "the card's clock", the M4 gap, frame mean and p99.
3. **Q2.** `-Move -Seconds 300 -Extra "MUD_AB=20,MUD_LANE_CORE"` (after the same 10 min change).
4. **Q3.** Two runs: `-Move -Seconds 240 -Extra "MUD_TITLE_SLOW_CORES=1"` and `-Extra "MUD_TITLE_SLOW_CORES=0"`, against the default.
5. **Q4** (RT agent). `-Move -Seconds 300 -Extra "MUD_AB=20,MUD_RT_BUILDS_IN_STREAM"`, if that switch is A/B-able; otherwise two runs.
6. **Q5.** `-Move -Seconds 240 -Extra "MUD_LATE_WAIT_LISTS=512"`, then `-Extra "MUD_SUBMIT_FRAMES=2"`.
   - Read: frame sd and the share of long frames (F1), "tables asked, N refused", the shown-after latency.

Every run reads the heavy stretch's frames separately from the standing ones: the walk's first 130 s are light and card-bound.

## 6. Frame-generation input latency (2026-12-11)

The user's last item: input to screen with FSR frame generation on (`MUD_FSR_FRAMEGEN=1`), lowered with no change to what is shown.

### 6.1 The path, as the code has it

1. The title's update thread runs its in-game tick and reads its input (`GetCurrentReading`). Anti-Lag 2 (on by default where the AMD driver has it) holds it just before the first read of a frame.
2. The render thread builds the frame. The submit thread begins it at our origin event (`crate::frame`) and presents.
3. The present waits in our line until the one before it is sent (`MUD_SUBMIT_FRAMES`, 1 by default).
4. Our line's thread copies the picture out and calls `Present(0, 0)` on FFX's swap chain. With `allow_async` off, FFX records the in-between frame inside that call.
5. FFX's own thread presents the in-between frame, then the real one, paced, on the real DXGI swap chain.

What the code showed before any run:
- Anti-Lag 2 stays on with frame generation, without the SDK's two frame-generation calls. Both references (larp-amd, ReVictory) turn Anti-Lag 2 off while frames are generated.
- The swap chain has 2 buffers, no waitable object and no largest latency set.

### 6.2 Built (all off by default)

| Switch | What |
|---|---|
| `MUD_LATENCY=1` | The measurement (`latency.rs`). A frame number from the title's tick (the hooks Reflex uses, placed for it too) through the origin, the title's present and our line to our `Present`. Then the card's end of the copy, and the real frame handed to DXGI: a hook on the swap chain class's `Present`/`Present1`, matched to ours, in-between frames first. A line every 5 s: median and 90% of the input read to the real frame handed over, and of each stretch. |
| `MUD_ANTILAG_FG_MARKS=1` | Anti-Lag 2's `MarkEndOfFrameRendering` before our `Present`, and `SetFrameGenFrameType` (generated or real) on the presenting thread before each DXGI present. These are the SDK's v2 data from `ffx_antilag2_dx12.h`. |
| `MUD_SUBMIT_FRAMES=0` | (Existing.) No present waits in our line. |
| `MUD_FRAME_LATENCY=1..3` | The swap chain with DXGI's frame latency waitable object and that largest latency, waited for (at most 100 ms) before each frame's first input read (`lowlag.rs`). |
| `MUD_INPUT_LATE=1` | Our own hold before the frame's first input read. It follows what the title's threads wait later in the frame (at the present for our line, and in the frame events' blocking waits). It grows by a quarter of what is over a 1.5 ms margin and falls fast below it. At most 4/5 of the frame time and 30 ms. |

### 6.3 Runs

L1-L4 are standing runs of 60 s with `MUD_FSR_4K=quality MUD_FSR_FRAMEGEN=1 MUD_LATENCY=1`:
- L1: nothing else.
- L2: `MUD_ANTILAG=0`.
- L3: `MUD_ANTILAG_FG_MARKS=1`.
- L4: `MUD_SUBMIT_FRAMES=0`.

L5 and L6 come after a release build with `lowlag.rs`:
- L5: `MUD_INPUT_LATE=1`.
- L6: `MUD_FRAME_LATENCY=1`.

Each is read against L1 for:
- the total's median and 90%;
- the real frames' spacing (it must not grow);
- the stretch that moved.

### 6.4 What L1-L4 showed (release 00:38)

- **L1 (default).** About 50 fps. Input to the first frame made with it: 52-53 ms; to the real frame, about half a frame more (about 62 ms).
  - The default 2× generation was our pacer's in-between frames (host/multi.rs) on FFX's swap chain, with FFX generating none. The 00:38 line counted that as "0 with a generated frame" and timed the in-between present. Fixed since: first frame and real frame are told apart.
  - The stretches: the title's threads 18.8 ms (input to origin) and 15.0 ms (origin to present), our line 17.7-18.2 ms, the card about 6 ms. The title waits about 0.4-0.8 ms at the present.
- **L2 (`MUD_ANTILAG=0`).** 51.6-52.9 ms at the same fps. Anti-Lag 2 holds only about 0.1-0.3 ms a frame here: neutral with frame generation.
- **L3 and L4 are void.** The desktop changed from 2560×1440 to 1920×1080 at 59 Hz between L2 and L3. Presents were then held to the refresh: 60 a second, so 30 real fps and about 30 ms more.
  - That led to `crate::uncapped`, on by default (the user's word): three buffers, and tearing allowed where DXGI allows it. `MUD_PRESENT_CAP=1` holds the presents again.

## Appendix: how the numbers were taken

- **Frame lines** of the recordings, averaged over the sections in 1.1 (frame, card, submit, line worked, stood at, preparing parts, shown after). Alternation: the share of consecutive frames on opposite sides of the section mean.
- **"The card's clock"** lines of the play logs (host.rs), averaged per section.
- **`MUD_THIN` lines** (list/thin.rs) for world seconds over 20,000 calls a frame: thread time, the longest list, running share, E-core share, lists late, latest.
- **The M4 gap** from host/prep.rs's line; "stood with nothing free to run" from queue/behind.rs's line.
- **Run C's profile** (play-1796905111, `MUD_THIN_PROFILE=1`) for the per-stage shares. Profiled times are inflated: 180 ms with the profile against about 100 without.
- **Card breakdown** from recording 113103 (`MUD_SHADER_COSTS=1`): PROGRAMS, OURS, BETWEEN and COLD lines.
- **Run 912972** had `MUD_SLOT_HOLDER=1` and `MUD_CBV_AFRESH_WHY=1` on. Its translation thread time may be slightly high.
