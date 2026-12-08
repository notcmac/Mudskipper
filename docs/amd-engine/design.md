# The new AMD engine (`crates/mudskipper-amd`)

Plan: `amd-engine-rebuild-plan.pdf`, kept outside the repository (approved 2026-12-08; its folder path was taken out on 2026-12-08 because it named the game).
Targets: 45 fps floor at 1440p render (frame generation off), no frame over 33 ms,
video memory under 90% and flat, the game's intended picture with no placeholder or
borrowed texture ever shown, zero crashes.

## Where it plugs in

The title reaches a graphics engine only through `d3d12_xs.dll`'s six exports
(`crates/mudskipper-hle/src/modules/d3d12x.rs`). Everything after device creation is
the title calling through the vtables of objects the engine hands out. So:

- `mudskipper-hle`'s `d3d12x::module()` binds the exports to `mudskipper_amd` when
  `MUD_AMD_ENGINE=new`, else to `mudskipper_gpu` as before.
- The launcher passes `MUD_AMD_ENGINE` through its settings (its job environment
  drops `MUD_*` from the shell).
- `mudskipper-amd` does not depend on `mudskipper-hle` (no back edge); the game side
  hands it its allocator, page mapper and failure handler at device creation, as for
  the old engine.
- Until the new engine takes the game side's memory events (stage 3), those still go
  to `mudskipper-gpu`, which does nothing with them while its device is never made.

## Layers

1. **Title interface (`abi/`)**: the console's object layouts, vtable slot numbers,
   the list's put-pointer fields, the frame-pacing slots, root signature
   serialization. These are a specification found by experiment against the title,
   not engine design, so they are carried over from `mudskipper-gpu` as they are
   (slot maps, `#[repr(C)]` layouts) and checked by tests. Re-deriving them is risk
   with no gain.
2. **Engine (new)**: everything that turns the title's calls into work on the card:
   lists, memory, descriptor slots, textures, targets, pipelines, sync, present.
3. **Host (`host/`)**: the D3D12 device, queues, fences, swap chain, device-removed
   data (DRED) and failure reporting.
4. **Watch (`watch/`)**: always-on measurement: a frame-time and card-time log every
   run, and a counter for every fidelity rule. Gates read these, not impressions.

## Rules every stage keeps

- Never show anything in a slot but the game's own texture (no stand-ins). A slot
  keeps its old picture until the new texture's upload has run on the card and every
  list sent before it has finished; a slot is emptied only when nothing in flight
  reads it; every create remakes its slot.
- Never drop a draw. A missing pipeline is waited for (budgeted) or made ahead.
- Every copy fenced; nothing read back that a later write can change.
- A device removal stops with a named cause (DRED breadcrumbs and page fault data);
  there is no silent recovery.
- Every speedup behind its own `MUD_*` switch, measured on and off.
- Shader translator changes: one at a time, each with the user's go-ahead.

## Measurement without recordings

- `watch/frames`: every run writes `frames-<pid>.log` beside the play log: per frame
  its time, the card's time, our submitting time; per second the summary. It goes into
  the bug report. Cost target: under 1% of a frame.
- `watch/faults`: counters, one per rule above (slot shown before its upload landed,
  draw dropped, read of unmapped memory, video memory over its line, device error).
  Written each second; a gate needs every one at zero.
- From stage 8: switches flipped on and off in 20-30 s halves within one run and both
  halves logged, so one drive measures several changes.
- Tests on this PC without the game: each part tested with made-up work on the card.

### Confidence ladder (the user's rule, 2026-12-08)

All four are used together. Every decision (a gate, a switch kept or dropped) is
taken on the lowest rung that gives high confidence, and climbs only when it does not:

1. **My tests on this PC** (no game): enough for correctness of a part on its own.
2. **The engine's own log and fault counters** from any normal play the user sends:
   enough when the numbers are clear (a counter at 0 over 5+ minutes; a frame-time
   difference larger than three times the run's own second-to-second spread).
3. **In-run A/B halves** of a switch in one drive: used when rung 2 is unclear (the
   difference is within the noise, or the two runs played different places).
4. **One dedicated recording or screenshot from the user**: only when rungs 1-3 still
   leave it unclear, or for a picture fault the counters do not see. At most one per
   decision.

Low confidence means: fewer than 3 minutes of play, a difference inside the spread,
counters that disagree with what the user saw, or a result that contradicts an
earlier measured one. Each report says which rung decided it and why.

## Stages

0 measure (done) · 1 skeleton · 2 lists · 3 memory · 4 slots · 5 textures · 6 targets ·
7 pipelines · 8 speed · 8b shader speed · 9 extras · 10 soak · 11 switch over.
Each ends at a gate in the plan.

### Frame generation in stage 9 (changed 2026-12-08, the user's call)

No FSR frame generation in the new engine: no FFX frame-generation swap chain, no FSR
interpolation fallback, no `amd_fidelityfx_framegeneration_dx12.dll`. Stage 9 ports our
own motion-vector frame generation (MVFG) from the old engine instead:

- From `mudskipper-gpu/src/interp.rs` (the motion-vector path, `generate`, the motion and
  depth stash at the upscaler's prepare, the keep pass) plus the path, stencil-class and
  reactive-mask work in stash `c2cba45` (feature/framegen-path-stencil-masks, 2026-12-07,
  applied by SHA, never popped).
- Not ported: the "Playstation Window" block-matching search (`MUD_FRAMEGEN_MOTION`).
- What FFX's swap chain did for it, the new engine does itself: a plain DXGI flip swap chain,
  our own present thread that shows the in-between frame then the held real frame, frame
  pacing to the display, and the overlay drawn on both frames.
- Still one F1 entry ("In-between frames"); its own `MUD_*` switch; floor of 45 counted with
  it off, as before. The FSR upscaler stays (MVFG reads the motion vectors and depth it is
  given).

## Stage 2 design: lists, queues, fences, pacing, present

Specs (read from the old engine's source, slot by slot): `abi-device.md`,
`abi-list.md`, `abi-queue.md` in this folder. The new code keeps their observable
contract (slots, layouts, return values, memory the title reads) and none of the old
internals.

### Recording: a tape on the title's thread

- Every list method the title calls appends one small fixed-size record to the list's
  **tape** (a `Vec<u64>` arena owned by the list); pointers the title passes (viewports,
  barriers, root constants, copy locations) are copied into the tape, since the title's
  memory is only valid during the call. No host call, no lock, no allocation in the
  steady state (the tape's buffer is kept across Reset).
- The list object is the console's layout: header, `kind` at +0x10, put pointer and
  limits at +0x18..+0x3F kept at zero so every inline command reaches the table,
  0x960 bytes the title may write, then our fields. Older and newer tables
  (`newer_slot`: +2 from slot 59; 142/146/148 newer only).
- Close seals the tape; the list can be submitted any number of times until Reset.

### Submission: workers turn tapes into host lists

- `ExecuteCommandLists[X]` never waits for the card and never translates on the
  title's thread: it puts the sealed tapes on the queue's **timeline** (below) and
  returns.
- A pool of translation workers (one per 2 cores, at least 2, at most 6) turns each
  tape into a host command list with its own host allocator, in parallel; the
  timeline's submit thread sends them to the host queue in the title's order. A tape
  that refers to something not ready yet (a pipeline still compiling) is waited for on
  the worker, never dropped (`Fault::DrawDropped` counts any that would be).
- Memory waits inside a list (`WaitValue32/64`) cut the tape there: the part before
  goes out, the part after is held on the timeline until the value is met.

### The timeline: one per title queue

Each title queue owns an ordered list of entries: `Lists(tapes)`, `Signal(fence,
value)`, `Wait(fence, value)`, `MemoryWait(address, compare)`, `MemoryWrite`,
`PageMappings`. One submit thread per title queue walks it in order:

- `Lists`: waits for the workers' host lists, submits them to its host queue.
- `Signal`: signals the host queue's own host fence with the next point `N` and hands
  `(N, title fence, value)` to the **landing thread**.
- `Wait(fence, value)`: met already → nothing; the host point that will meet it is
  known → a host `Wait` on that point (the card orders it; the thread goes on); else
  the thread holds here until a `Signal` that meets it is placed on any timeline or
  the CPU signals it. Present forces everything still held (counted; it would be a
  title deadlock on the console too, so the count should stay at 0).
- The landing thread waits on all host fences (one event per host queue) and
  publishes title fence values and bottom-of-pipe writes **only after the card ran
  the work**, in submission order, then fires the title's events. The title spins on
  fence memory, so this thread is what keeps its frame loop moving.

### Fences

`{header, value u64 at +0x10 (atomic), flags, events}`; the GPU address the title is
given (slot 12) is the value's own address. `GetCompletedValue` reads it;
`SetEventOnCompletion` registers with the landing thread (null event: blocks until
published); CPU `Signal` publishes at once and releases any timeline held on it.

### Frame pacing

Exactly the old clock (`abi-queue.md` section 5), as a pure state machine with an
injected time (`frame.rs`), tested without the card.

### Present

PresentX forces anything held, then the queue's timeline gets a `Present` entry: the
submit thread copies plane 0 (and composites plane 1 over it when present) into the
swap chain made on the title's window (flip discard, 2 buffers, `Present(0, 0)`), so
the title's thread never waits for the card. At most one present in flight
(`MUD_SUBMIT_FRAMES`, default 1).

### What the menus need from later stages (brought forward, minimal)

Stage 2's gate (menus and loading screen correct, no device removal) needs basic
resources, descriptor slots, textures and pipelines. They are built here in their
final shape but with only the simplest policy (upload on first use, no streaming
budget, no alias pool); stages 3-7 add the policies without changing the interfaces.

### Stage 2 tests on this PC (no game)

Frame clock (all its rules); fence publish order; a timeline with a wait before its
signal on another queue (holds, then runs); a held wait forced at present (counted);
a tape recorded, translated on a worker and run on the card (a clear, a copy, read
back); list layout offsets; both table layouts.

### Stage 2 decisions taken while building (2026-12-08)

- **Descriptor records are this engine's own, 32 bytes, written whole**
  (`src/descriptor/mod.rs`): tag `aVIE`, kind, then a constant buffer's
  address and size, a placed view's address and interned shape, or a view
  table entry and its generation. Samplers: 16 bytes, an interned sampler id
  and its check word. Because the whole slot is written, a slot's bytes are its
  identity: the host mirror keys what it made by them. The old 12-byte records
  left 20 bytes of whatever was there, so equal views could differ in bytes.
- **Identical views share one table entry** (interned by resource and
  description), so the table grows with distinct views, not with writes; a
  released resource bumps its entries' generations.
- **Host heaps mirror title slots 1:1** (the translator's contract: a table's
  root dword is its title byte offset). The view heap size, null slot and raw
  twins are fixed once in `pipeline::shaders::settle` before any translation.
- **Change detection, first version:** device calls mark slots
  (`descriptor::host::written`); raw stores by the title's frame allocator are
  found at draw time by comparing a table's slots with what was last mirrored.
  The heap-wide pass for index-picked slots comes with the texture work.
- **Host pipelines are made ahead** by two below-normal-priority threads when
  the title creates them (`MUD_PIPELINES_EARLY`, on), or by the first draw
  that needs one, whichever comes first; the other waits for that one.
- **The shader cache folder is shared with the old engine.** Entries are keyed
  by the translator's settings, so each engine is only served what fits it.

## Stage 3 decisions taken while building (2026-12-08)

- **Memory events reach both engines** through one hle wrapper
  (`mudskipper-hle/src/engine_memory.rs`): remapping, remapped, unmapping,
  freed, written and kernel writes. The new engine acts only when it is the
  chosen engine. A remap takes a write lock; every read of title memory holds
  the read side, so no read sees a half-changed mapping.
- **Forgotten ranges** (unmapped or freed memory) are kept as a disjoint map of
  page ranges, newest wins, so a later ask for those pages always counts as
  changed and is read again.
- **Card sides for buffers (`MUD_CARD_BUFFERS`, on).** A host copy of a title
  buffer above a size floor gets a DEFAULT-heap twin, within a budget set by
  card memory (20 GiB and up: 64 KiB floor, 8 GiB budget; 12-20 GiB: 4 MiB and
  2 GiB; smaller: 16 MiB and 512 MiB). Changed ranges are copied up in a
  prelude list before the work; ranges the card may have written are copied
  back in a list sent right after it, through pooled read-back buffers.
- **Write-back is three-way.** A word goes back to title memory only if the
  card changed it and the title's word still equals the snapshot taken before
  the work, so a title write in between always wins.
- **Textures the card writes** (copy, resolve and clear destinations) are never
  uploaded again from title memory. A texture whose memory is partly unmapped
  is put off, never uploaded with zeros over its picture.
- **Prelude lists take their queue's list type**, and state changes are masked
  to what that list type allows (compute lists drop pixel, target and depth
  states; copy lists keep only copy states).
- **Dynamic view slots** are a ring of 2^18 slots after the title's own, with
  their holds cleared when the ring wraps.
- **Growth check:** copy windows idle for 900 presents are let go (checked every
  60 presents), and the per-second ENGINE line reports copy memory, card
  sides, forgotten ranges, put-off uploads and card/PC memory use, so a
  20-minute run shows any growth without extra tools.

## Stage 4 decisions taken while building (2026-12-08)

- **Constant views not on 256 bytes get an aligned block (`MUD_CBV_BLOCKS`,
  on)** instead of the planned per-draw table remake. Each such slot points
  at a 256-byte-aligned block of upload memory (nine sizes, 256 B to 64 KiB,
  cut from 4 MiB chunks), filled from the host copy for each list that reads
  the slot when it is sent. Tables stay as the title wrote them, so
  index-picked reads of the slot work too, and no dynamic slots are spent
  per draw.
- **Delayed free (`MUD_SLOT_LINGER`, on).** What a slot showed before it was
  made again lingers for 3 presents, the dynamic ring's holds linger when it
  wraps, and every list holds each texture its slots show (not only those it
  moves between states).
- **Remake on change (`MUD_SLOT_RECHECK`, on).** Making or releasing a
  resource, freeing memory, or letting a copy go marks a change; at the next
  present the epoch moves on, and each slot is checked once at its next read:
  if its record now names another copy or texture (made since, released,
  moved), it is made again from the same record. At most one check per slot
  per frame.
- **A record of zeros is made once**, not at every read.
- **Slot fault counters now count:** "shown before upload" when a texture
  that was never uploaded is asked for while its memory is partly unmapped,
  and "emptied while read" when the dynamic ring comes round within 3
  presents of its last round. The ENGINE line adds slots made again and
  constant blocks (count and MiB).

## Stage 5 decisions taken while building (2026-12-08)

- **Uploads start at the first level a view shows (`MUD_TEXTURE_LEVELS`, on).**
  The title holds a texture's levels from the one it views down; the memory of
  the larger ones is the next texture's, or nothing. An upload reads only
  `bytes_from(first)` (the mip tail counts as one block) and copies only those
  levels. The host copy keeps every level (no smaller copy from a base
  level, unlike the old engine); the budget below keeps memory in check.
- **Mid-stream memory uploads what is there.** When part of a texture's
  memory is unmapped, the largest level whose bytes are all mapped goes up and
  the rest keep what they show; never zeros over a picture. Retried once a
  frame while a picture is shown.
- **Slots hold the old picture at less detail.** Each host texture records
  the first level the card holds the title's picture from. A read view of a
  texture the title fills shows no larger level than that (MostDetailedMip
  raised, MipLevels cut to match); when the larger levels come up the
  slot's check (stage 4) makes it again. So a level change shows lower
  detail for a frame, not gray, black or another texture.
- **Event-driven change checks.** Watched memory is still asked by page;
  memory nothing watches is read and hashed at most once a frame per texture
  (`MUD_TEXTURE_CHECK_ONCE`, on), not at every submission.
- **Texture blocks (`MUD_TEXTURE_BLOCKS`, on).** Textures the title fills, up
  to 8 MiB, are placed in 32 MiB heaps (fullest block first, 4 KiB alignment
  where the card allows, one empty block made ahead); first use gets an
  aliasing barrier. Bigger ones get their own allocation.
- **Budget (`MUD_TEXTURE_BUDGET`, on).** Every 30 presents: over 85 % of the
  card budget, title-filled textures nothing but their owner holds and
  unasked for 120 presents go, least recently asked first, down to 80 %.
  The next use makes them anew. Textures the card wrote never go.
- **Copies read the title's picture (`MUD_COPY_UPLOADS`, on).** A copy or
  resolve source the title filled is uploaded first, and a destination's
  first card write starts from the title's picture.
- **Not done in stage 5:** the kept cache (re-using a released texture's
  card copy when the same bytes come back) and staging reuse (each upload
  still makes its own upload buffer); both are speed work for stage 8.
- The ENGINE line adds views held on fewer levels, texture blocks (count,
  MiB, pieces) and textures let go for room.

## Stage 6 decisions taken while building (2026-12-08)

- **Depth twins (`MUD_DEPTH_TWINS`, on; the old engine's switch, same
  meaning).** The host refuses depth targets that are also unordered-access,
  so the unordered flag is dropped from the depth texture and a colour twin
  of the same size and typeless format (32- and 16-bit depth) takes the
  unordered writes. Each depth texture records which side is newer; work
  that uses one side after the other was written copies the newer whole
  (direct lists only: depth states are the direct queue's; a missed copy on
  another queue is counted). Depth with stencil (24-bit planes) has no colour
  twin: its unordered views are null and counted as dropped work.
- **Views over target memory (`MUD_TARGET_ALIASES`, on).** A view placed at
  the start of a render target's, depth texture's or unordered texture's
  memory, of the same size, shows the target itself when its format is of
  the target's family; when only the element size matches (light packed as
  R9G9B9E5 in R32_UINT targets), a texture of the view's format gets the
  target's texels copied in through a pooled scratch buffer, once per list
  between the title's barriers. Placed unordered views over targets write the
  target (or its twin). Other mismatches are counted.
- **Alias pool moved to stage 8.** The title packs its render targets onto
  shared physical pages through the runtime's page record, which the new
  engine does not receive yet; mirroring title heaps alone would not reach
  them. It saves memory only (the old engine measured 1,072 MiB to 387 MiB)
  and needs aliasing barriers and discards from the title's UNDEFINED
  layouts to be safe, so it is built with the speed work.
- The ENGINE line adds depth twin copies (and those not made off the direct
  queue), views over targets (and those not matched), and target copies.

## Stage 7 decisions taken while building (2026-12-08)

- **Only pipelines earlier runs drew with are made at creation.** The title
  creates some 84,000 pipelines while loading and draws with a few thousand.
  The stage 0-6 engine queued every one to two background threads; the old
  engine found that making all of them in the running title ended it inside
  AMD's compiler. Now the drawn book (`pipelines-amd/drawn.txt`,
  `MUD_PIPELINE_DRAWN`, on) lists the title pipelines draws and dispatches
  used, keyed at creation by their shaders' hashes and graphics state; those
  go to the workers, the rest are made by the first draw. `MUD_EARLY_ALL=1`
  (the old engine's switch) still queues every one.
- **Workers: `MUD_PIPELINE_WORKERS`** (the old engine's switch, same meaning;
  the launcher asks 4 on small cards), else two thirds of the logical
  processors, 2 to 16, below normal priority.
- **One file per host pipeline (`MUD_PIPELINE_FILES`, on), never a mapped
  library.** Each compiled form (`GetCachedBlob`) is written by a writer
  thread to `pipelines-amd/blobs/<hash>.bin` (temporary file renamed over),
  named by a hash of the root signature's bytes, every shader's code and the
  graphics state, and handed back as `CachedPSO` (or a stream's cached
  subobject) the next time. The old engine's mapped library read as zeros
  after a save, and AMD's driver, handed a pipeline of zeros, removed the
  device.
- **AMD guard on those files.** A file carries the card's vendor and device
  ids, the driver's user-mode version, its length and a BLAKE3 of its bytes;
  any mismatch deletes it before the driver sees it. A file the driver
  refuses anyway is deleted and the pipeline compiled and written again.
  Checked on this PC's card by a test: a compiled form kept this way is
  accepted by the driver.
- **Draws never drop for a pipeline being made: they wait** (as before, the
  first maker makes it, the other waits). Waits are counted with their time,
  before and after "warm": nothing from the book left to make and none asked
  for in the last 300 presents. The gate reads the waits after warm.
- The ENGINE line adds the pipeline part: workers, booked and made early,
  warm, compiled and from files (count, mean and longest ms), files refused
  by the driver and by the guard, written, and draws that waited before and
  after warm.
- Not done here: the old engine's `mudskipper warm` (making every booked
  pipeline in child processes ahead of a run) reads the old engine's book;
  whether the new engine gets one is for stage 8 or 9, after a run shows
  how long first-run compiles take.

## Stage 8 decisions taken while building, part 1 (2026-12-08)

- **Card time measured (`MUD_CARD_STAMPS`, on).** Each graphics and compute
  submission is bracketed by timestamps (small lists, made at a slot's first
  use, ring of 4,096 per queue), split after the lists our steps add first:
  card time on our uploads and on the title's lists, per queue. The frame
  log's per-frame card time (0 until now) is the graphics queue's busy time.
  Copy queues are not stamped.
- **CPU time per part:** recording (all workers summed), the steps before
  sending (refreshes, uploads) and the submit threads' whole work; the
  frame's submit time is the latter. A `PARTS` line each second gives every
  part in ms a frame.
- **In-run A/B phases (`MUD_AB=<seconds>,<switch>[,..]`)** with the old
  engine's format and meaning: switch number n is on in phases whose number
  has bit n; a line per phase (its first second left out). Only switches
  read through `watch::ab::flip` at use time can change; `MUD_STAGING_RING`
  is the first.
- **Staging reuse (`MUD_STAGING_RING`, on).** Texture uploads take room in
  32 MiB upload buffers mapped once (up to 16), freed for reuse once every
  list that read them ran; bigger uploads, or with all 16 busy, make their
  own as before. The submit thread's buffer for title bytes is kept between
  uploads (up to 64 MiB) instead of a zeroed allocation each.
- **Kept cache: measured before it is built (`MUD_KEPT_ESTIMATE`, on,
  measuring only).** Each upload's content (description, first level, bytes)
  is hashed; a new texture whose first upload matches one of the last 8,192
  released is counted with its bytes on the ENGINE line ("a kept cache would
  have saved"). If that is small, the cache is not built and the estimate
  goes (it costs a hash per upload).
- **Alias pool moved to stage 10.** It saves card memory only (the old
  engine's `poolheap.rs`, 1,072 to 387 MiB) and needs the runtime's page
  record and aliasing barriers from the title's UNDEFINED layouts; stage 10
  is the memory stage.
- Still to do in stage 8, from the user's runs: which part costs most
  (PARTS line), then speedups one at a time, each measured with `MUD_AB`.

## The first run in the game (2026-12-08)

- The first run of the new engine (earlier "runs" had been the old engine:
  the launcher's Extra box was empty) ended 1.3 s in: the runtime removed
  the device for an invalid call. `MUD_D3D12_DEBUG=1` (the old engine's
  switch, now also the new engine's; turned on at the process's start, as
  turned on later it resets the devices the process already has) named
  it: a buffer view placed in title memory ran 236 KiB past the end of the
  4 MiB window copy it was made on.
- Fixed: a placed buffer view gets a window as long as its range (up to
  256 MiB, taking the shorter one's place), and every buffer view is
  checked against its copy's real bounds; one that does not fit is null
  and counted ("buffer views past their copy" on the ENGINE line).

### No picture on the second run (2026-12-08)

The start-up crash fix held: the new engine ran ~40 s at 45-52 fps but showed nothing. Card time was 0.3 ms a frame, so the game drew very little. The debug layer named 277+ draws whose pipeline says R8G8B8A8_UNORM into an R8G8B8A8_UNORM_SRGB target. That makes colours wrong, not black, so it is noted, not fixed. The frame log now has a PRESENT line each second: presents shown with the picture, black with no plane, black with a picture we hold no copy of, the last picture size and format, and five read-back pixels every 30 pictures. One run says whether the picture is missing or drawn black.

Third run: 968 presents, every one with the title picture (two 3840x2160 R8G8B8A8_UNORM textures in turn), every sampled pixel 00000000, alpha included: nothing ever wrote them. Every mismatched draw went into one sRGB target. First guess: the title draws into an sRGB texture and presents a linear texture placed on the same memory. A switch to share one card texture between textures on the same memory was tried on the fourth run and removed: nothing shared, and the card did write the picture (bound as a target) every frame, yet every sampled pixel stayed 0. The PRESENT line now counts what goes into the pictures each second: draws, dropped draws, clears (with the last colour), copies, and unordered-view uses. The debug layer now logs the first 20 of each kind of message, then a count at every power of two, instead of stopping after 2000 in all. Before, ~1000 harmless clear warnings used up that 2000-message limit.

### The cause of the black picture (2026-12-08)

Each frame the title draws a full-screen rectangle into its picture. The vertex shader reads that rectangle through a raw buffer view the title places at an address (format 39, R32_TYPELESS). buffer_view took only formats 0 and 1 for raw views, so every raw view the title made became a null view. The shader read zeros, the rectangle collapsed to a point, and no pixel was shaded (pipeline statistics: 2 primitives after clipping, 0 pixel shader runs). Raw views now take 0, 1 or 39 and are made as R32_TYPELESS. The diagnostics added while tracing it (PRESENT line, picture draw state, statistics query, slot explanations) were stripped once a run showed a picture.

### The third run: picture shown, three faults (2026-12-08)

- **Washed out.** The title's pictures are sRGB-family textures it writes through linear (UNORM) targets and pipelines. Our copies were made sRGB, so each write was encoded twice. Render targets of the sRGB families are now made typeless (`MUD_SRGB_TARGET_VIEWS`, on), and views with no format of their own take the title's texture format.
- **Loading screens slowing to a stop.** Textures in memory the kernel does not watch (page pool and physical-page views) were read and hashed again every frame: 26 GB asked across 53,676 textures. They are now checked again only after a remap or free, or at most every 16 presents within 256 MiB a present (`MUD_TEXTURE_RECHECK`, on).
- **Glitches and the card filling (20,288 of 20,388 MiB).** Textures placed by address were kept per address and description. The title's streaming reuses its pools without freeing them, so each new texture over old memory added one and none went: 45,856 pieces, 12 GB of blocks. A placed texture made over memory an older one of another shape covers now lets the older go (`MUD_PLACED_REPLACE`, on); the same shape in another format is an alias and stays. With the card full, uploads were put off and textures shown before their upload, which is the likely source of the glitches.

### The fourth run: the old engine's memory rules, upgraded (2026-12-08)

Replacing placed textures worked (45,792 replaced), but the card still filled and frames took up to 2.8 s of CPU before sending. The old engine's memory system (spec-memory.md 3.3, 5.2, 5.4) is not one mirror of title memory either: it keeps a copy per texture, and holds it in check with lifetimes by card completion, an idle sweep before each submission, and rare re-reads of memory the kernel does not watch. Ported, with changes:

- **Lifetimes by the card (`MUD_LINGER_BY_CARD`, on).** What the title lets go goes on every queue's line as a keep entry and is freed once the card ran everything queued before it. This is exact, where the old engine waited a lag of 64 submissions, and the new engine waited 3 presents (seconds in a loading screen).
- **The sweep before submissions.** Idle textures go by 2 s and 2 presents unasked, not 120 presents. The sweep runs every 250 ms before a submission, and before every submission once memory is past the old engine's admit line (93 %).
- **Settling (`MUD_TEXTURE_SETTLE`, on).** The title streams a texture in over many page-mapping calls; each made us read, hash and upload the whole texture again. A texture already up now waits until no remap touched its memory for 100 ms (1 s after its last upload at most). The old engine's read-only guards on physical-page views are not ported: the re-check limit (`MUD_TEXTURE_RECHECK`) covers what they did for memory that is not being remapped.

### The fifth run: stale slots, and uploads without a limit (2026-12-08)

The run crashed in the world at 1 min 54 s (the title's own crash report, no exception named; PC memory 91 % used) after a stuttering loading screen. Card memory reached 107 %: 68,659 placed textures were replaced, but blocks still held 50,508 pieces against 21,000 placed textures. Slots the title never read again kept the replaced textures; on the console a stale slot is only a pointer.

- **Slots let go (`MUD_SLOT_RELEASE`, on).** A replaced or freed placed texture is marked retired. The sweep gives every slot that still shows one a null view of its kind and lets the texture go once the card ran the work queued. A slot read again is made anew from its record.
- **An upload limit (`MUD_UPLOAD_MS`, 12).** Every texture a submission named went up before it was sent: 99,000 textures (9 GB) in the loading screen, frames up to 4 s of CPU. Upload work is now limited to 12 ms a present (the first upload, and textures a card copy reads, always go). A texture never uploaded that waits is filled with zeros from a buffer nobody writes, so it shows nothing rather than the texels its block memory held before (likely the loading-screen garbage).

### The sixth run: card memory in hand, a freeze at world entry (2026-12-08)

Card memory stayed at 76 % at most (61,915 slots let go of retired textures). The loading screen still ran at 2 to 4 fps: the steps before sending took 200 to 270 ms a frame though uploads were limited to 12 ms. Each texture put off still asked the kernel about its pages first, and each zero fill was a command list of its own (54,000). Now a texture is put off before any look at memory, and a submission's zero fills share one list. The PARTS line shows the textures' share of the steps.

The process froze 1 min 36 s in: frames, the pager and DirectStorage logs all stopped at once, and Windows closed it as not responding. The earlier run ended at about the same point. Nothing logged names the cause, so `MUD_HANG_STACKS` (10 s, on) writes every thread's stack to the play log when presents stop.

### The seventh run: a lost translation job (2026-12-08)

The hang watch caught the freeze. Submit thread 0 waited in `Made::take` for a submission's command lists; the present thread waited behind it; and translation worker 1 of 6 was gone. The job it ran never handed over its results, so the submission waited forever and the title blocked on the present. No panic, exception or dump names why the worker ended.

- A translation job now runs under `catch_unwind`; a panic is logged and the worker carries on.
- Results a job never gave are handed over as failures when the job ends, however it ends, so no submission waits on them.
- A worker that ends logs it ("a translation worker ended"), with whether it was panicking.
- `Made::take` gives up after 10 s ("its lists did not come"), so a lost job costs that submission's work, not the process.

Loading speed is still open: in this run the steps before sending took up to 250 ms a frame at 3.5 fps, and textures were only 11 ms of it.
