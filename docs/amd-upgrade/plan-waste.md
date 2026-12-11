# Wasted time to recover, with the same picture (survey of 2026-12-10)

A survey of time the engine spends on our threads and on the card that can be recovered without changing the picture. Nothing here lowers what is drawn: each item does the same work for less, does it off the critical path, or stops waiting for nothing.

Times are Claude's working time. A build and test round is about 10-15 minutes.

Items owned by other agents are marked; they are listed here so the whole picture is in one place.

## Where the time goes now

Three runs from 2026-12-10:

| Run | What it is | Frame | Card | Card busy | Limit |
|---|---|---|---|---|---|
| play-1796906983 (recording 12:49:44) | Standing, RT on, measuring on | 17.4 ms | 17.3 ms | 98-100% | The card |
| play-1796908235 (recording 13:10:38) | Heavy scene, 9,000-11,800 draws | 31-34 ms | 24-26 ms | 68-78% | Our CPU side |
| play-1796905111 (run C) | Walk, `MUD_THIN_PROFILE=1` | 21-24 ms | 20 ms | 85-91% | Both |

- **Standing, the card is the limit.** Only card time moves the median there.
- **In heavy scenes and drives, the CPU side is the limit.** The card waits on the heaviest list's translation, and on the submitting thread.
- **The 1% lows come from the heaviest list**, one list of 5,000-9,000 calls translated in one stretch on one thread.

The heaviest list's time, from the per-second MUD_THIN lines (world seconds only: over 20,000 calls a frame):

| Run | Seconds | Heaviest list (mean) | Running | Waiting for locks | Off the processor otherwise | Of running, on the slow cores |
|---|---|---|---|---|---|---|
| Standing (906983) | 241 | 14.0 ms | 9.6 | 2.7 | 1.8 | 32% |
| Heavy part (908235) | 37 | 18.0 ms | 10.4 | 3.3 | 4.4 | 38% |
| Drive (903342) | 316 | 23.8 ms | 17.0 | 2.3 | 4.4 | 38% |
| Frame gen test 3 (901414) | 253 | 20.5 ms | 15.0 | 2.7 | 2.8 | 38% |

The lock waits come in spikes, and those spikes set the hitches (item W1).

Where translation time goes (run C, `MUD_THIN_PROFILE=1`, a mean over 200 world seconds; 180 ms of thread time a frame with the profile, about 100 ms without):

| Stage | ms a frame | Count | Each |
|---|---|---|---|
| Descriptor tables, all | 112.5 | 13,308 tables | 8.46 µs |
| Of them: direct entries | 85.9 | 13,308 tables | 6.45 µs |
| Of those: host slot made (`HostHeap::mirror`) | 50.7 | 69,758 entries | 0.73 µs |
| Of that: views created | 21.0 | 59,458 | 0.35 µs |
| Of those: made readable | 11.8 | 50,041 | 0.24 µs |
| Tables built afresh | 15.3 | 628 | 24.5 µs |
| Tables found made, entries checked | 7.9 | 1,284 | 6.1 µs |
| Root views | 6.3 | 13,307 | 0.48 µs |

`EXECUTE_INDIRECT` is 108.6 ms (6,193 calls at 17.5 µs), and 16.1 µs of each is its draw state. The descriptor tables are 62% of all translation.

## The list, most gain first

| # | What | Gain | On the critical path | Risk | Claude time |
|---|---|---|---|---|---|
| W1 | Slot locks held for 7-21 ms by another thread | Heaviest list −5 to −20 ms in 12-24% of seconds | Yes (hitches, 1% lows) | Low-medium | 2-2.5 h |
| W2 | The heaviest list off the processor and on the slow cores | Heaviest list −2 to −5 ms | Yes (heavy scenes) | Medium (A/B decides) | 1 h |
| W3 | Constant-buffer tables still made afresh | 20-40 ms of thread time a frame; heaviest list −1 to −3 ms | Partly | Medium | 2-3.5 h |
| W4 | A draw's texture slot goes into the texture queue and straight out | 1-2 ms of thread time; heaviest list −0.1 to −0.2 ms | Partly | Low | Built |
| W5 | Descriptors the draws make, created with the D3D call each time | Measured: −1.2 ms of thread time, slowest list −1.1 ms | Partly | Medium (textures) | Built, on |
| W6 | `MUD_PRELUDE_FOLD` still off | Card −0.3 to −0.6 ms | Yes when standing | Low | 15 min, plus a run |
| W7 | Window refreshes cost 8-10 µs each (memory agent) | 5-10 ms of thread time; submitting thread −1 to −3 ms | Yes in heavy scenes | Medium | 1-2 h |
| W8 | Write-watch askings on and for the submitting thread (memory agent) | Submitting thread −1 to −3 ms | Yes in heavy scenes | Medium | 1.5-2 h |
| W9 | The card's gaps before "changed bytes sent up" (memory agent, being measured) | Card −0.4 to −0.6 ms | Yes when standing | Medium | – |
| W10 | Small per-call costs | 1-5 ms of thread time | Rarely | Low | 1 h |
| W11 | Memos made stale list-wide | ≤10 ms of thread time | Partly | Medium-high | 2-3 h |

**Built 2026-12-10 (all off by default; `crates/mudskipper-gpu/src/waste.rs` holds the diagnostics):**
- `MUD_SLOT_HOLDER=1` (W1): holds of a slot's lock of 1 ms or more. It says where the lock was taken (`#[track_caller]` on `Made::lock`), the thread, and the longest step under it (`making`'s path, note_buffer, known_now, the kept view, show_new_later, copy_now, rt slot_made, a flip's mapped_bytes or copy_now). Holds of 4 ms or more are said one by one; a summary comes every 10 s.
- `MUD_CBV_AFRESH_WHY=1` (W3): why a table's constant buffer is "not in place", from copies made already. The first 32 of each why are said with address, size and copy range; a summary comes every 10 s.
- With `MUD_THIN_PROFILE=1` (W5): the views the mirror makes, per frame by kind and how (copied from the cache, made into it, no cache for the kind).
- `MUD_DRAW_READ_FIRST` (W4, A/B-able).
- `MUD_URGENT_FAST` (W2, A/B-able): while a translator works on a submitted list, the fast cores at "highest", then back.

What the CPU items together are worth in the heavy scene: the heaviest list from 19-29 ms to about 12-17 ms, so the CPU-bound frames (31-34 ms) come down towards the card's 24-26 ms, and the lock-spike hitches go. Standing, W6 (and W9) are the only card items here; the rest of the card is the game's shaders (see "Parked").

## W1. Slot locks held for 7-21 ms by another thread

**Evidence.**
- Every second's MUD_THIN line gives the heaviest list's "ms waiting for locks" and the longest "slot lock wait" (`descriptor/host.rs` `Made::lock`, the lock a slot is made under). The two match: the list's lock wait is one slot-lock wait.

| Run (world seconds) | Seconds with the heaviest list waiting > 5 ms | Heaviest list in those seconds | In the other seconds |
|---|---|---|---|
| Standing (906983) | 57 of 241 | 17.3 ms (8.1 of it waiting) | 13.0 ms |
| Heavy part (908235) | 9 of 37 | 22.7 ms (12.9 waiting) | 16.5 ms |
| Drive (903342) | 39 of 316 | 33.6 ms (11.8 waiting) | 22.4 ms |
| Frame gen test 3 (901414) | 46 of 253 | 24.4 ms (9.4 waiting) | 19.6 ms |

Single waits reach 13-21 ms (slot lock, longest a second: 21.5 ms at 12:51:12, 13.1 ms at 13:11:53).

- It is old: run 02:56 (play-1796871107) had 106 such seconds of 278, and every run since has some. It is not one of today's switches.
- On the translating threads a slot is held for about a microsecond: they make no textures there ("textures made 0.0" on them). So the holder is a thread beside the lists. These take the same locks: the texture pass (`texture_slots_flip`, `texture_views_remade`, `unpin_old`, at "normal" priority), and the threads that make slots from the heaps' records (`mirror` with `for_draw` false: heap-sync, views, aside, send).
- What those do under the lock can be slow:
  - `known_now` reads up to 64 KB of the texture's title memory (`known_by_bytes`). A page the system trimmed is a hard fault.
  - `keep_safely` and `keep_sized` compare levels' bytes.
  - `copy_now` and `make_pinned` look up copies.
  - A flip shown late asks `mapped_bytes`. It is mostly cached; uncached, it is a system call that takes the address space's lock, which the title's page-mapping calls hold for long stretches (50,494 mapping calls in one hitch, MV0).
  - A thread at "normal" priority taken off the processor while it holds the lock holds it for a scheduler slice (about 15 ms).

**Plan.**
1. A holder record (`MUD_SLOT_HOLDER=1`, diagnostics, off). Per lock, a side word gets the holder's thread number, its path (`making`'s name, and a step tag at `known_now`, `keep_*`, `copy_now`, `mapped_bytes`, `make`) and when it took the lock. A translating thread that waits over 2 ms then writes once who held it, where, and for how long. One run settles it. 30 min, plus a build round.
2. The fix, by what the run shows:
   - **Slow work done before the lock.** Its result is checked again under the lock: the record and `made` must be unchanged, else it is redone.
   - **Or the threads beside the lists only try the lock.** A slot that is held is put back in their queue for their next round, so only translating threads ever wait on a slot, and only for each other (a microsecond).
   - Behind a new switch (not built yet; its name is chosen when it is), A/B-able. 1.5-2 h with its tests.

**R-W1 (play-1796911031, 2026-12-10 13:57-14:00, `MUD_SLOT_HOLDER=1`), what it found:**
- Every long hold is the slot mirror's own lock (descriptor/host.rs `mirror`, the one `held` takes).
- **Translating threads hold it 4-44 ms**, with the longest step inside the view's making (`make_twinned`). Examples: list-13 43.9 ms at about 13:58:15, when the heaviest list waited 38.3 ms (slot-lock wait 41.5 ms); list-7 12.2 ms; list-11 14.5 ms. A few such holds per thread every 10 s.
- The title's own threads (mirroring as they write descriptors) hold it 1-4 ms at varying steps (note_buffer, copy_now, known_now, the kept view), like a thread taken off the processor.
- At the world's load (13:57:53-54), 20 or more threads at once held slots 4-35 ms each in the making, one lock behind another.
- Ring slots are each one draw's, so a waiter mostly wants another slot that hashes to the same lock. With 4,096 locks, a translator that makes about 2,000 slots in 40 ms meets one held lock about 40% of the time.

**Fix, in two steps:**
1. **Built, and on by default since 2026-12-10 after R-W1b: `MUD_MADE_LOCK_BITS=16`.** 65,536 locks, 8 MB a view heap; exact; set at launch (`12` as before). A sixteenth of the meetings. `MUD_SLOT_HOLDER` now also counts waits for the same slot against waits for another slot under the same lock, to confirm.
2. Steps inside the making are now tagged (the constant buffer's copy, the texture's host copy, the texture's view, unordered, placed), to find what holds a translator 4-44 ms. Then that work is moved out of the lock.

**R-W1b (play-1796912972, release, `MUD_MADE_LOCK_BITS=16`), against R-W1 (world seconds):**

| | R-W1 | R-W1b |
|---|---|---|
| Slot-lock waits on translating threads | about 73 a frame, 1.2 ms | about 6.5 a frame, 0.1 ms |
| Heaviest list's lock wait (mean) | 1.89 ms | 0.33 ms |
| Seconds with a lock wait over 5 ms | 14 of 146 | 3 of 147 |

- R-W1 had `MUD_THIN_PROFILE` on, so its list times are not compared; its lock rows are.
- Waits across all threads, by what the holder made: the same slot 47,708, another slot under the same lock 54,914.
- The holds left are nearly all in the making of placed texture views, inside `placed_texture` (the texture's resource found and its level asked for):
  - views threads: 189 holds, up to 64 ms;
  - translating threads: 137, up to 25 ms;
  - heap-prewarm: 52, up to 65 ms.
- They wait for the texture's own lock while another thread makes or remakes its copy.

**Fix built: `MUD_SLOT_PREPARE`** (off, A/B-able). Before the slot's lock, a texture view's texture work is done:
- **for a draw,** what it does under the lock next anyway: `placed_texture`, then `host_resource`;
- **for other threads,** a look at a made copy only (`texture_at_made`, `made_copy`), which waits for the texture's lock and makes nothing.

The slot is made as before. `placed_texture` has finer tags now.

**Measured (the user's Test 24 drive A/B and the lead's walks, 2026-12-10):**
- `MUD_SLOT_PREPARE`: no gain (the frame +0.3 ± 0.35 ms, the slowest list +1.5 ms). Stays off.
- `MUD_URGENT_FAST` (W2): a small loss in walks (+0.5-0.7 ms a frame); the submitting thread loses more than the translator gains. Stays off.
- `MUD_MADE_LOCK_BITS=16`: lock waits −90%. On by default.

**Gain.** The heaviest list loses its lock spikes: 5-20 ms in 12-24% of seconds. Fewer lists reach the line late, and the hitch tail shrinks. Standing, the median does not move (the card limits).

**Exactness.** The same slots made from the same records. Only who waits, and when, changes.

## W2. The heaviest list off the processor and on the slow cores

**Evidence.**
- The heaviest list is off the processor 1.8-4.4 ms on average for reasons other than locks: preempted or waiting untimed.
- Of the time it runs, 32-38% is on the slow cores.
- The title's eight job workers run at "highest" on processors 0-13 (the fast cores, `cores.rs`). A translator runs at "normal", and `MUD_URGENT_RAISE` lifts it one step ("above normal") only while it translates a list the title has submitted.
- The urgent raise gave about 3%.

**Plan.** `MUD_URGENT_FAST`, A/B-able. While a translator works on a submitted list, it is told the fast cores only (`SetThreadSelectedCpuSets`, as `fast_of`) and "highest", and goes back after. That is two system calls a stretch, about 10-30 a frame.
- Optional: lists the title submitted late last frame (the same title list, by its call count) count as urgent from their first call.
- Core plans 1 and 2 lost because they moved our threads to the slow cores. This moves one urgent thread the other way.

**Gain.** 2-5 ms off the heaviest list in heavy scenes, if the title's workers do not slow by as much. The A/B decides. 45-60 min, plus an A/B run.

## W3. Constant-buffer tables still made afresh

**Evidence.**
- Port 5 keeps most tables with constant buffers on the title's slots. The rest are made afresh: in the heavy scene 3,870 a frame against 27,611 kept, of which 3,748 are "not in place"; standing, 2,275 (465 built, 1,809 found made in their list).
- A built table costs 24.5 µs, a found one 6.1 µs (run C).
- That is about 22 ms of thread time a frame standing, and an estimated 35-40 ms in the heavy scene.
- Yet the same lines say constant buffers "copied as before: 0 not in place". The "not in place" of tables is probably not the constants' memory itself. In `State::constants_in_place`, `shadow::find_with` returning nothing also counts as "not in place": a view running past its copy, two copies, or a copy not found by that lookup.

**Plan.**
1. `MUD_CBV_AFRESH_WHY=1` (diagnostics) splits "not in place" into: no copy found, a copy not in place, and the view crossing a copy's end. For the first 32 of each it writes the address, size and copy range. 20-30 min.
2. Then the matching fix: find the copy as `make_twinned` does, or let a view that crosses into the next copy of the same placed region count. 1.5-3 h.

**Gain.** Up to 20-40 ms of thread time a frame in heavy scenes. The heaviest list gains 1-3 ms if its draws use such tables.

**Exactness.** Port 5's raw twin reads the same bytes in place.

**R-W1 found (2,600-4,000 a frame, standing and walking):**
- **About 60%: "its copy is not in place".** The copy holds exactly the constant buffer's range (for example 0xdc2fbeb80+0xd60 for a 3,424-byte view), so these are the title's small buffer objects with host copies.
- **About 40%: "no copy holds its start"** among the buffer objects' copies. These are probably windows outside buffer objects.
- **None runs past its copy's end.**
- **Where they are:** all at 0xd6_xxxx_xxxx-0xdc_xxxx_xxxx. That is title memory outside the 174 MB graphics heap at 0x5830_0000, the only region port 1 has in place.

**So this is not a translator fix.** The fix is to bring that memory in place too (port 1 and `crate::inplace`: the memory agent's), or to make the afresh tables cheaper. `MUD_TABLE_TEMPLATES` is set to 0 by the launcher, and the reason should be checked before touching it.

## W4. A draw's texture slot goes into the texture queue and straight out

**Evidence (code).** For a texture entry it reads, `State::table_entry` calls `HostHeap::mirror(…, for_draw = true)`, which goes through:
- `note_buffer`, then `queue_texture`. The slot's "read by a table this frame" stamp is not set yet, so `TextureQueue::written` runs: a shard lock, three `BTreeMap` looks and an insert, `now_ms`, a counter shared by every thread (`next_write`), and a `Queued` bit.
- Then `texture_slot_tabled(index, true)` sets the stamp and takes the slot out again: the lock again, a remove, and the bit.

A ring slot's first read of a frame takes this round trip. The existing counter ("slots taken out as read through a table", host.rs's queue line) gives its size: about 3,700-3,800 a frame, standing (906983) and in the heavy scene (908235). That is fewer than first thought.

**Built (2026-12-10): `MUD_DRAW_READ_FIRST`**, off, A/B-able. While a draw's `table_entry` mirrors its entry (`draw_reads`), that slot's write in `queue_texture` takes the way of a slot read this frame: out of the queue if it was in, else nothing. The stamp still comes from `texture_slot_tabled` after, as before. Its test checks that the queue ends the same.

**Gain.** About 1-2 ms of thread time a frame, 0.1-0.2 ms of the heaviest list. Small; an A/B decides.

**Exactness.** The slot ends out of the queue, stamped read, as now.

## W5. Descriptors the draws make, created with the D3D call each time

**Evidence.**
- 59,458 slots a frame are made from a new record (the title rebuilds its per-draw tables in ring slots every frame). Each costs `make_twinned` at 0.35 µs, and the mirror's bookkeeping about 0.43 µs more (run C).
- The thread's cache of made views (`MUD_MIRROR_CACHE`) copies a made descriptor instead (29,138 a frame standing). But it serves only buffer views: `made_view_with` sends constant buffers (port 5's raw twins) and every texture view to `make_twinned`.

**Plan.**
1. Count the views made by kind (texture view, unordered view, constant twin, buffer). 20 min.
2. Extend the cache:
   - First to constant twins, keyed as buffers are (the record and `shadow::copies_stamp` of its range). 1 h.
   - Then to texture views, keyed by the record, the texture's host copy (pointer and serial) and `first_shown`. Never for a pinned copy (`own_copy`) or a `formatviews` view. 2-3 h.

**Gain.** 8-15 ms of thread time a frame, and 0.5-1 ms of the heaviest list. The same descriptor bytes, copied.

**R-W1, views made by the mirror per frame** (standing → walking):

| Kind | Made | Cache |
|---|---|---|
| Constant buffers | 11,300 → 15-19,000 | None |
| Textures | 5,700 → 5-6,000 | None |
| Unordered textures | 3,800 → 3-3,800 | None |
| Buffers | 37,700 → 50-59,000 | 71-77% copied from it |

- **Constant buffers:** the title's per-draw constants, each record used about once, so a cache would rarely hit.
- **Textures and unordered textures:** about 9,000-9,500 a frame, of records that repeat.
- **Re-sized:** about 2-4 ms of thread time a frame. Lower priority than W1-W3; done after them.

**Built (2026-12-10): `MUD_MIRROR_CACHE_MORE`** (on by default since the walk A/B below; A/B-able).
- **What it caches:** the thread's view cache now also serves:
  - textures' shader views on the translating threads (placed textures resolved as `make_twinned` resolves them);
  - constant buffers' views, kept like buffers' (`copies_stamp`).
- **Exactness:** a texture's view is copied only while its host copy, serial, base and prefilled levels and first shown level are those it was made at (`texture_stamp`, with a unit test). The cache keeps no texture of its own; the slot keeps the copy's. The host copy is still asked for on every copy, as making the view asks for it.
- **Not served:** structure views, `formatviews` views, pinned copies.
- **Left out on a copy:** two diagnostics, `MUD_UNFILLED_CHECK` and the overlap sample.
- **A/B:** with `MUD_DRAW_READ_FIRST` (`MUD_AB=20,MUD_MIRROR_CACHE_MORE,MUD_DRAW_READ_FIRST`). With `MUD_THIN_PROFILE=1`, the views-by-kind line gives the hits per kind.

**Measured** (the lead's walk, play-1796920551 and recording 16:35:53, release, 317-323 world seconds, 4-5 phases each). Scene held level by draws (abfit.py, abfit2.py, w5threads.py in the scratchpad); ± is one standard error:

| | `MUD_MIRROR_CACHE_MORE` | `MUD_DRAW_READ_FIRST` |
|---|---|---|
| Translating threads' time a frame | −1.21 ± 0.51 ms | −0.51 ± 0.51 ms |
| Slowest list (winsorized) | −1.08 ± 0.37 ms (−0.88 ± 0.34 from the log) | +0.15 ± 0.37 ms |
| The line stood at lists being translated | −0.26 ± 0.02 ms a frame | −0.11 ± 0.02 |
| Frame | −0.16 ± 0.05 ms (per frame); −0.11 ± 0.14 (per second) | −0.18 ± 0.05 (per frame), but its card time −0.37 ± 0.04 points to the scene rather than the switch |

- **`MUD_MIRROR_CACHE_MORE`:** a gain on everything it should move. On by default since 2026-12-10 (`0` turns it off).
- **`MUD_DRAW_READ_FIRST`:** within the noise on its own measures (thread time, slowest list). Left off.

**Hit rates, with it on** (play-1796924160, `MUD_THIN_PROFILE=1`, per frame):

| Kind | Made | Copied from the cache | Not cached |
|---|---|---|---|
| Constant buffers | 16,000-20,000 | 78% | 240-320 |
| Textures | 4,400-5,000 | 60% | 1,400-1,700 (on threads other than the translating ones, where the texture cache does not serve) |
| Unordered textures | 2,600-2,800 | none (no cache for them) | all |
| Buffers | 53,000-64,000 | 69-72% | |

- **Left:** the unordered texture views, and the textures on the other threads. Together about 0.5-0.8 ms of thread time a frame, little on the critical path.

## W6. `MUD_PRELUDE_FOLD` still off

**Evidence.**
- Standing (12:49), the card spends 0.47 ms a frame in gaps before our 85 state lists ahead of the game's lists.
- C2 (RT on): the frame's mean went from 23.45 to 21.10 ms, and the card from 23.6 to 23.0 ms.
- The morning A/B: standing 43.0 fps against 42.1, the card 23.0 against 23.6 ms.
- The first A/B (diagnostics build, RT off, 2026-12-09) showed +0.30 ms. That needs the repeat below.
- It waits on its picture check (log, "A/B correction").

**Plan.** One standing run with pictures, then on by default if the picture is the same.

**Gain.** Card −0.3 to −0.6 ms a frame standing, which is the frame there.

**Exactness.** A wrong guess costs a state change, never a wrong picture (`host/lean.rs`). 15 min after the run.

## W7. Window refreshes cost 8-10 µs each (memory agent: shadow.rs, watch.rs)

**Evidence.**
- The heavy scene's frame lines show the refreshes' threads spending 9-15 ms a frame on 1,340-1,570 windows, for 1-6 MB: 8-10 µs a window, against about 4.6 µs for a buffer. The submitting thread's "of them refreshes" is 3-5.5 ms.
- Each `Shadow::update_free` asks the write journal (`watch::writes`) for its own range.
- With 15-30 ms of "line worked" a frame there, the submitting thread is near the limit.

**Plan.** One journal asking per submission for all windows (the spans `MUD_ASK_ONCE` gathers already), then refresh only the windows it names. Skip windows `nothing_new` can tell without asking.

**Gain.** 5-10 ms of thread time a frame, and 1-3 ms of the submitting thread in heavy scenes.

## W8. Write-watch askings on and for the submitting thread (memory agent and port 1)

**Evidence.**
- The submitting thread's "write-watch asking" is 1.7-2.2 ms a frame standing, and 2-4.5 ms in the heavy scene.
- The twin's syncs spend 2.37-2.62 ms a frame asking the write watch about the 174 MB region (7.8 syncs).
- The submitting thread waits for the twin's copier 1.55-1.64 ms a frame (port::twin line).

**Plan.** For the descriptor heap's part of the twin, take the written 64 KiB blocks from port 2's patched stores (69,356 slots told a frame), and ask the kernel only for the rest. Start the twin's sync for the next submission while this one prepares.

**Gain.** 1-3 ms of the submitting thread a frame in heavy scenes. 1.5-2 h.

## W9. The card's gaps before "changed bytes sent up" (memory agent, being measured)

**Evidence.**
- Standing: 0.77 ms a frame over 3. 0.58 ms of it comes even when the copy's call was queued before the list ahead ended, so it is the card's change into the copy, not lateness.

**Ideas for that agent.**
- Fewer, larger sends, one a submission rather than per part.
- Or, where the twin's block is not read by a list in the air, the CPU writes it directly (resizable BAR is there).

## W10. Small per-call costs (translation)

| Call | Each | A frame | Note |
|---|---|---|---|
| `HEAPS` | 10.9 µs | 206 calls, 2.3 ms | Look for per-call work that can be per list |
| `COPY_TEXTURE` | 300 µs | 6 calls, 1.8 ms | On a translating thread; in the heaviest list it adds 0.3 ms each. Find what takes 300 µs |
| `BARRIER_GROUPS` | 3.9 µs | 784 calls, 3.0 ms | Precise barrier planning |
| `CLOSE` + `RESET` | 6.7 µs | 205 lists, 1.4 ms | |

1 h for the first two together.

## W11. Memos made stale list-wide

**Evidence.**
- 3,671 list changes a frame (run C) each make every memo of that list stale (`HostList::changed_something` moves one epoch per list).
- About 10,000 entries a frame are gone through again for records that did not change (69,758 not done, against 59,458 new records).

**Plan.** Epochs per texture copy in the list, kept with the memo, so a change to one texture spares the entries of the others.

**Gain.** At most about 10 ms of thread time. Medium-high risk (`readable` depends on more than the one texture: depth tested, stores). Last.

**Measured, and dropped** (the lead's walk with `MUD_THIN_PROFILE=1`, play-1796924160, 150 s, the stale-memo counter in `State::entry_done`). Entries found stale per frame, by what moved in their stamp:

| What moved | Entries a frame |
|---|---|
| The list's epoch | 1,800-2,100 |
| The copies' tables | 150-280 |
| The moment | about 30 |
| More than one | 30-56 |

- That is about 2,100-2,400 a frame, against the estimate of 10,000. The rest of the 82,000 entries a frame not found done are new records, which no memo can serve.
- Worth about 0.8 ms of thread time a frame in all. Scoping the copies' count would save about 0.1 ms; per-texture epochs at most 0.7 ms, at medium-high risk.
- **Not built.**

## The card's side (survey of 2026-12-10, evening)

Driving is card-bound (card 92-94% busy at 24-25 ms a frame), so this part is about what of the card's frame is ours.

Data: play-1796925011 and recording 17:50:14 (release 17:27, standing, RT on, `MUD_SHADER_COSTS=1`, about 6,000 draws). The card is 22.5 ms a frame; the game's commands are 17.3 ms of it. The 12:49 standing run (card 17.3 ms, a lighter scene) is given for comparison.

| # | What | Card ms a frame (17:50 / 12:49) | Exact? | Whose | Claude time |
|---|---|---|---|---|---|
| C1 | Gaps before the game's lists (168 lists, 86 with barriers alone) | 1.83 / 1.34 | Only by fewer lists | Structural | – |
| C2 | After the game's global barriers (594) | 1.57 gaps, of which 1.49 right after (+0.46 cold starts) / 0.59 | Already exactly what the game asked | The game's | – |
| C3 | Before "changed bytes sent up" (3 a frame, 10.4 MB a frame of the heap's twin) | 0.84 / 0.77, of which 0.60 comes even when queued in time | Yes: fewer bytes, or no drain before the copy | Memory agent (port/twin.rs, in progress) | – |
| C4 | Before our state lists ahead of the game's (preludes, 101) | 0.62 / 0.47 | Yes (`MUD_PRELUDE_FOLD`, built, off) | Ours | A/B and picture check only |
| C5 | Our closing work at lists' ends (168) | 0.38 / 0.06 | Mostly needed | Ours | 1-2 h to trim |
| C6 | Host RT: top levels built about 5 times a frame, never updated (220-225 a second, "+0 updated"); bottom levels | 0.22 + 0.07 | Yes: a refit of an unchanged instance layout traces the same | RT agent | 1-2 h |
| C7 | Measuring only (`MUD_SHADER_COSTS`): list-end timestamp gaps 0.34, the per-command timestamps about 0.4 | about 0.7 | Not in play | – | – |
| C8 | Small: our uploads ahead of lists 0.10 (101), our state changes inside lists 0.10 (102), copies 0.05 | 0.25 | – | – | – |

**What each comes to:**
- **C1:** each list change costs the card about 11 µs. Folding the barrier-only lists into our state lists was measured as a loss (1.4 ms), and merging lists is not possible (34 of 225 pairs are recorded back to back).
- **C3:** the copy into the 174 MB twin of the title's graphics heap has to wait for every list before it, which read the twin. The card stands about 0.2 ms each time, plus the copy itself. Double-buffering the twin would cost 174 MB of VRAM; sending fewer bytes (pages rather than 64 KiB blocks) is the other lever. For the memory agent, who is working in twin.rs now.
- **C4:** measured in C2 (RT on) as card 23.6 → 23.0 ms and frame mean 23.45 → 21.10 ms; the morning A/B said 42.1 → 43.0 fps standing; the first diagnostics-build A/B said +0.30 ms. It still waits on a clean A/B with the scene held level (abfit.py) and a picture check. **This is the best exact card item, and it is built.**
- **C5:** depends on the scene: 0.06 ms in the 12:49 scene, 0.23-0.38 ms in the 11:31, 12:12 and 17:50 scenes. There it holds, a frame:
  - 2 copies of a depth texture's twin into it;
  - 1 copy into a twin;
  - 2 stencil-plane passes for the depth textures the title writes through unordered access (the host's "depth twins" line);
  - the read-backs.
  That is the price of the title writing depth textures as unordered access, which D3D12 does not allow. Trimming it, for example a plane pass only where the plane was written, needs the twin path read closely; it carries visual risk.
- **C6:** `ALLOW_UPDATE` and an update in place when only the instances' transforms moved. For the RT agent.

**Not ours:** the 86-90 depth-write ↔ shader-read changes a frame in these scenes ("STATES") are the game's own use of depth targets, sampled after they are drawn. D3D12 needs a state change there where the console needs none.

**Next:**
1. C4's A/B: `MUD_AB=20,MUD_PRELUDE_FOLD`, standing and a walk, `MUD_SHADER_COSTS=1`, with F2 pictures (no code needed).

**C4 measured, a loss** (play-1796926031 and recording 18:07:14, release 17:27, standing 200 s, `MUD_SHADER_COSTS=1`, 6 phases each). The phases' BETWEEN and OURS lines (between_ab.py in the scratchpad):

| | Off | On |
|---|---|---|
| State lists ahead of the game's lists | 97.0 a frame, gaps 0.71 ms | **95.7, 0.73 ms** |
| Our closing work at lists' ends | 0.53 ms | **0.78 ms** |
| Ours timed | 1.12 ms | 1.32 ms |

- The fold all but never leaves a state list out: nearly every one carries texture uploads too (about 100 "uploads and copies ahead of a list" a frame).
- What it adds, the moves at the lists' ends, is all cost: about +0.25 ms of card.
- With the scene held level (abfit with the game field allowed): frame +1.48 ± 0.84 ms a second (mostly the card idle, +1.07 ± 0.92); per frame −0.06 ± 0.14; card +0.16 ± 0.09.
- **Stays off.** A fold that could help would first have to carry the uploads elsewhere.
2. C6 to the RT agent; C3 to the memory agent.
3. C5 only if C4 is settled and the drive still needs card time.

## `MUD_TABLE_TEMPLATES`: the check, prepared (2026-12-10)

**What it does** (`descriptor/host.rs` `table_templates`, `draw.rs` `State::tables`). A table with constant buffers made afresh for a draw is normally made slot by slot: about 24.5 µs a table, 465-1,290 a frame. With templates, a list that has made a table of the same shape twice keeps its descriptors whole, and makes the next such table with two ranged copies; only its constant buffers are made for the draw.
- The shape is the table's records with the constant-buffer slots left out.
- A template is made only when every slot is a listed view, a constant or null, and the records still are those the table was keyed by.

**Why it is off.** The launcher's base set and `scripts/play.ps1` (line 222) say: "A workaround, not a fix: trees and props vanish for a frame in some sessions, and a run without table templates showed none of it. Not shown to be the cause: runs with them showed none either."
- That workaround dates from the first commit (2026-12-06).
- One cause of the vanishing was found and fixed since: the culling read the scene buffers' old data while what used them read the new (`host/aside.rs`, `MUD_SWEEP_FIRST`).
- docs/reference.md still lists the vanishing as not settled.
- `flash.rs` (`MUD_FLASH_WATCH`) was built to catch it: it flags a frame where a pipeline's indirect work drops below 60% of both neighbours'.

**Gain.** About 10-25 ms of the translating threads' time a frame (the tables built afresh), more in heavy scenes. No card time, so little reaches the card-bound drive.

**What to look at in the pictures**, every frame and not one a second, since the fault lasts one frame:
- trees, bushes, grass and fences: whole groups gone for one frame and back;
- props (signs, poles, bins, parked cars) missing for one frame;
- a surface with another texture for one frame (a template showing a stale view);
- the frames on either side of each phase change, compared on against off.

**The runs** (`MUD_AB` overrides the launcher's `MUD_TABLE_TEMPLATES=0` phase by phase):
1. **Objective, release, timing too:** usual Extra + `MUD_AB=20,MUD_TABLE_TEMPLATES`. Standing 60 s, then the walk.
   - **Read:** the THIN line's "from a template N" (must be non-zero in the on phases); with abfit, the slowest list, the submitting thread's stand at lists, and the frame.
2. **Pictures, diagnostics build:** `test-run.ps1 -Move -Flash 40 -FlashAt 170` (that is, `MUD_REC_FLASH_AT=170,40`) with Extra `MUD_AB=10,MUD_TABLE_TEMPLATES; MUD_FLASH_WATCH=1`, along a road with trees.
   - The 40 s holds about two phases on and two off. Every frame goes into the flip book (claude-tools/flipbook.py), and each frame is viewed.
   - The phase of each frame comes from the F2 recording's frame lines.
   - `MUD_FLASH_WATCH` flags frames where culled work dropped. Its `[veg]` flags are matched to phases by frame number; on should flag no more than off.
   - Delete the pictures after review.

**Keep it** only if run 1 shows the time and run 2 shows no frame on which something vanishes or changes that does not on the off phases.

## Measuring

- `MUD_SHADER_COSTS` was on in the standing timing runs. It costs about 0.4 ms of card a frame (gpu-plan 0.2), plus 0.21 ms of gaps before 150 list-end timestamp copies.
- Standing without it, the card is about 16.7-16.9 ms. This is not a cost in play, but every A/B must hold it the same.

## Parked or ruled out (not to redo)

- **Parked: the game's shaders.** 13.8-15.3 ms of the card, at 1.4-1.7× the console's instructions: the largest card lever, but the translator work is paused.
- **Ruled out, measured:**
  - `MUD_FOLD_BARRIER_LISTS`: 1.4 ms slower.
  - Narrowing barriers: ours already wait for exactly what the game asked.
  - Core plans 1 and 2: lost.
  - Merging list pairs: 34 of 225.
  - `MUD_MAP_QUICK`, `MUD_STRIDES_ON_CARD`, `MUD_DEPTH_READ_BOTH`.
  - The fold-back of lists: removed.
- **Owned by other agents:**
  - Texture slots and upload paths: the hitch agent.
  - RT builds (0.46 ms a frame) and passes: the RT agent.
  - `pool.rs`, `shadow.rs`, windows and residency: the memory agent (W7-W9 are given to it).
  - DirectStorage queue lock: the title's threads waited 5.4 of 15 ms on it in one streaming burst (12:50:08); for the hitch agent.

## Runs proposed (for the lead; no build until builds are allowed)

1. **R-W1, diagnostics build**: `MUD_SLOT_HOLDER=1; MUD_THIN_PROFILE=1; MUD_CBV_AFRESH_WHY=1`, plus the counters of W4 and W5. Standing 60 s, then the heavy scene (or a scripted walk) 60 s. Answers W1, W3, W4 and W5's sizes in one launch.
2. **R-W2, release**: `MUD_AB=20,MUD_URGENT_FAST`, heavy scene or `test-run.ps1 -Move`, 3 min. Read the heaviest list's running, off-processor and slow-core shares, and the frame's p90 and 1% low, per phase.
3. **R-W6, release**: `MUD_AB=20,MUD_PRELUDE_FOLD`, standing 3 min with F2 pictures (`MUD_REC_AUTO=1`, `MUD_REC_PICTURES=1`), `MUD_SHADER_COSTS` the same in both phases.

New switches need their line in `docs/parity-classes.txt` (`cargo xtask switches --parity`).

## Order

1. W6: no code; a run.
2. R-W1: one diagnostics build.
3. W1, W4 and W2 (cheap, on the critical path).
4. W3 and W5 by what R-W1 shows.
5. W10 and W11 last.
6. W7-W9 with the memory agent.
