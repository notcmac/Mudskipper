# Title interface spec: command queue, fence, frame pacing, DXGI, present

Build spec for `crates/mudskipper-amd`. Everything here was read from the old engine
(`crates/mudskipper-gpu`, plus the game-side glue in `crates/mudskipper-hle` and
`crates/mudskipper-loader` where the old engine depends on it) on 2026-12-08. Slot numbers
and layouts were found by experiment against the title and are carried over as they are
(design.md, layer 1). File:line references are to the old sources at that date.

Conventions:

- "slot" is the vtable index; "offset" is the byte offset in the vtable (slot * 8).
- All methods are `extern "system"` (Win64 ABI); `This` is a pointer to the object.
- GPU virtual addresses are CPU addresses in this process (the console's unified memory
  is emulated by the runtime; `D3D12ConfigureVirtualMemoryX` reports all of user space,
  `device.rs:200`).
- "Old:" marks what the old engine does; "Required:" marks what the title depends on;
  "Open:" marks something the old code does not settle.
- `MUD_*` switches named below are the old engine's; their defaults are stated because the
  default path is what the title was measured against.

---

## 1. Common object header and conventions

### 1.1 Object header (`object.rs:42`)

Every console graphics object the title receives starts with:

| Offset | Type | Field | Notes |
|---|---|---|---|
| 0x00 | `*const *const ()` | vtable | |
| 0x08 | `u32` | `bits` | "Device index (bits 0-2) and bookkeeping bits; all zero." Must be 0. |
| 0x0c | `u32` | refcount | atomic |

Object-specific fields follow at 0x10 (the title reads some of them directly, see each
object).

### 1.2 Shared slots

| Slot | Off | Name | Old fn | Behaviour |
|---|---|---|---|---|
| 0 | 0x00 | QueryInterface(iid, out) | per object | `IUnknown` (`00000000-0000-0000-c000-000000000046`) and the object's own IIDs answer `this` + AddRef; else `*out = null`, `E_NOINTERFACE` (0x80004002). `out == null` → `E_POINTER`. |
| 1 | 0x08 | AddRef | `object::add_ref` `object.rs:69` | returns new count |
| 2 | 0x10 | Release | per object (`release_boxed`, `object.rs:134`) | last release frees; static objects (device, DXGI objects) never free and saturate at 0 |
| 3 | 0x18 | GetPrivateData(guid, *size, data) | `object.rs:165` | D3D12 objects only (`d3d12_object`, `object.rs:217`). Not found: `*size=0`, `0x887A0002`. `data==null`: size only. Too small: `0x887A0003` (MORE_DATA), size set. |
| 4 | 0x20 | SetPrivateData(guid, size, data) | `object.rs:194` | `data==null` removes. |
| 5 | 0x28 | SetPrivateDataInterface | missing | E_NOTIMPL |
| 6 | 0x30 | SetName(wchar*) | `object.rs:225` | logs, S_OK |
| 7 | 0x38 | GetDevice(iid, out) | `object::parent_device` `object.rs:240` | device children only; answers the single device for any device IID |

Unfilled slots (`missing_table`, `object.rs:360`): every table is longer than the known
interface; an unfilled slot logs once (object kind, byte offset, caller's `+offset` in its
module) and returns `E_NOTIMPL` (0x80004001). Quirk: "Wrong for a slot that returns a value
instead of an HRESULT." The new engine must keep oversized tables with logging stubs so a
method a newer title adds is reported instead of jumping past the table.

Creation through `hand_out` (`object.rs:116`): IID not known → `E_NOINTERFACE`, `*out=null`;
known IID with `out == null` → `S_FALSE` ("asked only whether creation would succeed").

Device-child IIDs every child also answers (`resource.rs:20`): ID3D12Pageable
`63ee58fb-1268-4835-86da-f008ce62f0d6`, ID3D12DeviceChild
`905db94b-a00c-4140-9df5-2b64ca9ea357`, ID3D12Object `c4fec28f-7966-4e95-9f94-f431cb56c3b8`.

### 1.3 The two layouts ("newer" titles)

`device.rs:153-169`: when the title creates the device as `ID3D12Device11`
(`5405c344-d457-444e-b4dd-2366e45aee39`) a global flag `NEWER` is set. Lists and queues created
afterwards use the newer layouts; the interface version passed to device creation stays 2.4
(`0x00020004`). Quote: "the creation interface is the only sign of the newer layouts we have
(the title, April 2026, versus Minecraft, March 2022)". The title uses the newer layout.

- Queue: `newer_slot(s) = s >= 14 ? s + 2 : s` (`queue.rs:1525`); slots 14/15 become two
  profiler markers.
- List (for reference, section 6): `s >= 59 ? s + 2 : s` (`list.rs:2972`).

### 1.4 Relevant device slots

Device object (`device.rs:104`, size 0x58, one static instance): header, `u64
null_constant_buffer` at 0x10 (0), `[u32;16] out_of_line` at 0x18 with byte 0x18 = 1 ("calls
the title would otherwise inline come to the table"; the title tests byte 0x18 before inlining).

| Slot | Off | Name | Old fn |
|---|---|---|---|
| 8 | 0x40 | CreateCommandQueue(desc*, iid, out) | `queue::create` `queue.rs:581` |
| 36 | 0x120 | CreateFence(initial u64, flags u32, iid, out) | `fence::create` `fence.rs:47` |
| 48 | 0x180 | CreateCommandQueueX(descX*, iid, out) | `queue::create_x` `queue.rs:619` |
| 74 | 0x250 | RegisterPagePoolX(address u64, pages u32, *handle usize) | `resource.rs:4482` |
| 75 | 0x258 | UnregisterPagePoolX(handle) | `resource.rs:4500` |
| 78 | 0x270 | SetFrameIntervalX | `frame::set_interval` `frame.rs:74` |
| 79 | 0x278 | ScheduleFrameEventX | `frame::schedule` `frame.rs:148` |
| 80 | 0x280 | WaitFrameEventX | `frame::wait` `frame.rs:207` |
| 81 | 0x288 | GetFrameStatisticsX (name inferred) | `frame::statistics` `frame.rs:416` |

Device QueryInterface (`device.rs:172`) answers the device for `ID3D12Device`
(`189819f1-1db6-4b57-be54-1821339b85f7`) and `ID3D12Device1..8, 11` (`device.rs:34`), and the
DXGI device object for the DXGI device IIDs (section 4).

---

## 2. Command queue

### 2.1 Creation and object layout

`QueueDesc` (PC, `queue.rs:27`), 16 bytes: `{ u32 type @0; i32 priority @4; u32 flags @8;
u32 node_mask @0xc }`.

`QueueDescX` (console, `queue.rs:610`), 16 bytes: `{ u32 type @0; u32 flags @4; u32
engine_or_pipe @8; u32 queue @0xc }`. The title's compute queue: `{COMPUTE=2, 0, pipe 1,
queue 0}` (test `queue.rs:1600`). Old: converted to `QueueDesc{type, 0, flags, 1}` — "The host
picks engines itself". The title has five queues (comment `list.rs:2394`).

Both: `desc == null` → `E_INVALIDARG`. IIDs (`queue.rs:13`): ID3D12CommandQueue
`0ec870a6-5d7e-4c22-8cfc-5baae07616ed` plus the three device-child IIDs. Table chosen at
creation by `device::newer()`.

Queue object (`queue.rs:36`):

| Offset | Field | Required |
|---|---|---|
| 0x00 | header | yes |
| 0x10 | `u32 type` (D3D12_COMMAND_LIST_TYPE) | yes: "The title reads the list type right after the header." (assert `queue.rs:45`, test reads +0x10) |
| 0x14.. | engine-private (old: copy of desc, held-work mutex) | no |

### 2.2 Slot table (`queue.rs:1493-1550`)

`QUEUE_SLOTS = 44` (`queue.rs:1547`): "Longer than the 38 slots of the newest layout, so that a
method past it logs instead of jumping past the table." Unlisted slots are logging
`E_NOTIMPL` stubs (slot 1 AddRef, 3/4/6 private data/name are filled by
`d3d12_object`).

Doc comment (`queue.rs:1488`): "IUnknown 3, object 4, device child 1, queue 28 (12 as on PC,
then console ones). The GDK's gen9 header has the newer layout: 38 slots, the last two (live
debugging, WaitX) only there." Newer layout (`queue.rs:1518`): "Inferred from the title's
calls: Signal 0x80 `(fence, value)`, timestamp frequency 0x90 (title+0x24841a6), suspend and
resume 0xb8/0xc0, PresentX 0x100, the frame-token submission 0x118 `(count, lists, token,
flags)` (title+0x24821dd)."

| Old slot / off | Newer slot / off | Name | Old fn (queue.rs) | C signature (as declared) |
|---|---|---|---|---|
| 0 / 0x00 | same | QueryInterface | `query` :639 | `HRESULT (This, const IID*, This* out)` |
| 1 / 0x08 | same | AddRef | `object::add_ref` | `u32 (This)` |
| 2 / 0x10 | same | Release | `release` :647 | `u32 (This)` |
| 3 / 0x18 | same | GetPrivateData | object.rs | see 1.2 |
| 4 / 0x20 | same | SetPrivateData | object.rs | |
| 6 / 0x30 | same | SetName | object.rs | |
| 7 / 0x38 | same | GetDevice | `object::parent_device` | `HRESULT (This, const IID*, This* out)` |
| 8, 9 | same | UpdateTileMappings, CopyTileMappings | missing | (E_NOTIMPL) |
| 10 / 0x50 | same | ExecuteCommandLists | `execute` :658 | `void (This, u32 count, This const* lists)` |
| 11 / 0x58 | same | SetMarker | `marker` :824 | `void (This)` (args ignored) |
| 12 / 0x60 | same | BeginEvent | `marker` | |
| 13 / 0x68 | same | EndEvent | `marker` | |
| — | 14 / 0x70 | InsertGpuMarker (newer only) | `marker` | `void (This)` |
| — | 15 / 0x78 | InsertTimingMarker (newer only) | `marker` | |
| 14 / 0x70 | 16 / 0x80 | Signal | `signal` :888 | `HRESULT (This, This fence, u64 value)` |
| 15 / 0x78 | 17 / 0x88 | Wait | `wait` :923 | `HRESULT (This, This fence, u64 value)` |
| 16 / 0x80 | 18 / 0x90 | GetTimestampFrequency | `timestamp_frequency` :981 | `HRESULT (This, u64* out)` |
| 17 / 0x88 | 19 / 0x98 | GetClockCalibration | `clock_calibration` :828 | `HRESULT (This, u64* gpu, u64* cpu)` |
| 18-20 | 20-22 | (PC GetDesc and console slots) | missing | |
| 21 / 0xa8 | 23 / 0xb8 | SuspendX | `suspend_x` :844 | `HRESULT (This, u32 flags)` |
| 22 / 0xb0 | 24 / 0xc0 | ResumeX | `resume_x` :854 | `HRESULT (This)` |
| 23 / 0xb8 | 25 / 0xc8 | SignalX (with flush) | `signal_x` :877 | `HRESULT (This, This fence, u64 value, u32 flush)` |
| 24 / 0xc0 | 26 / 0xd0 | invalidate graphics TLB | `nothing` :887 | `void (This)` |
| 25 / 0xc8 | 27 / 0xd8 | KickoffX | `nothing` | `void (This)` |
| 26 / 0xd0 | 28 / 0xe0 | GetDesc | `desc` :1481 | `void (This, QueueDesc* out)` (writes the PC desc; null tolerated) |
| 27, 28 | 29, 30 | — | missing | |
| 29 / 0xe8 | 31 / 0xf8 | CopyPageMappingsBatchX | `copy_page_mappings` :1412 | `HRESULT (This, u32 count, const PageBatch* batches, u64 pool, u32 pool_pages, u32 flags)` |
| 30 / 0xf0 | 32 / 0x100 | PresentX | `present` :1095 | `HRESULT (This, u32 planes, const Plane* plane_parameters, const u8* parameters)` |
| 31 | 33 | — | missing | |
| 32 / 0x100 | 34 / 0x110 | Signal with top/bottom sync settings | `signal2_x` :814 | `HRESULT (This, This fence, u64 value, const u8* bottom, const u8* top)` |
| 33 / 0x108 | 35 / 0x118 | ExecuteCommandListsX (frame token) | `execute_x` :809 | `void (This, u32 count, This const* lists, u64 token, u32 flags)` |
| 34 | 36 | — | missing | |
| 35 / 0x118 | 37 / 0x128 | WaitX | `wait_x` :882 | `HRESULT (This, This fence, u64 value, const u8* sync)` |
| 36-43 | 38-43 | — | missing (padding) | |

Note: old slot 35 is filled in the old table too, but the doc comment says WaitX exists only in
the newer layout; in the old layout it is harmless. Unit tests pinning the newer layout:
`queue.rs:1616-1639` (0x80 signal, 0x100 present, 0x118 ExecuteX, 0xb8/0xc0 suspend/resume,
0xc8 SignalX, 0xd8 KickoffX, 0xe0 GetDesc, 0x98 clock calibration, 0x128 WaitX, 0x70 marker).

### 2.3 Per-method semantics

**ExecuteCommandLists (10 / 0x50)** — `execute`, `queue.rs:658`.
- `lists == null` → return. Lists are the title's command list objects; the engine finds each
  list's host side (`list::host_list`).
- Required ordering: a submission runs after everything given earlier to the same queue
  (submissions, Waits, Signals) in call order; it may not run before a preceding `Wait`'s fence
  value is reached, and parts of it may not run before the list-level memory waits recorded in
  them are met (section 2.5).
- Old default path (`MUD_QUEUE_WAIT`, `MUD_SPLIT_WAITS`, `MUD_CUT_WAITS` all on by default):
  `submit_cut` (`queue.rs:133`). Lists are cut at their memory waits. If the queue holds nothing,
  lists before the first list containing a wait go to the card at once (with the relay, the
  default: `host.execute_late`, not waited for); the rest goes into the queue's held line part by
  part: `Held::Value(wait)...` then `Held::Run(lists, order)`. Then `release_held_quick()`.
- Quote on why per-part holding matters (`queue.rs:97-107`): two lists "each waited for a write
  behind the other's wait and only the present moved them, in the wrong order." And
  (`queue.rs:78-88`): holding whole submissions made "the title reached its present only after
  waiting about 2.5 s, every frame". The new engine must order at the granularity of the wait
  inside a list, not of the submission.
- A list's host side is detached from the title's list when it is held or sent ahead: "the
  lists' host sides, taken from the title's lists (which it may reset meanwhile)"
  (`queue.rs:54`). Required: the title may Reset/reuse a list and its allocator right after
  ExecuteCommandLists returns and before the work has run.

**ExecuteCommandListsX (33/0x108, newer 35/0x118)** — `(count, lists, token, flags)`; old
ignores token and flags: "frames are paced elsewhere, so it runs as a plain one"
(`queue.rs:807`). The token is the frame token from `WaitFrameEventX` (section 3).

**Signal (14/0x70, newer 16/0x80)** — `signal`, `queue.rs:888`. `fence == null` →
`E_INVALIDARG`. Required: the fence takes `value` only after all work submitted earlier on this
queue has completed on the card. Old order of choices:
1. async-submit line on (`MUD_ASYNC_SUBMIT=1`, off by default) → `Job::Signal` behind the
   queue's entries (`behind.rs:1396`); if the queue has nothing in the line, behind flights in
   the air, else set now.
2. queue holds anything → `Held::Signal` at the end of its held line (`queue.rs:904`).
3. flights in the air (sent, not yet landed) → appended to the flight line (`host.rs:4403`,
   `late_signal`); set by the landing thread after the card ran them (`host.rs:6117`).
4. else `fence::signal` now: set value, fire events, `release_held(false)`.
Returns `S_OK`. Old quirk: the queue's Signal is not tied to the queue's own host queue: with
nothing in the air it is set immediately on the CPU.

**SignalX (23/0xb8, newer 25/0xc8)** `(fence, value, flush flags)` and **signal2_x
(32/0x100, newer 34/0x110)** `(fence, value, bottom*, top*)`: plain Signal ("our work is
coherent when it has run").

**Wait (15/0x78, newer 17/0x88)** — `wait`, `queue.rs:923`. `fence == null` →
`E_INVALIDARG`. Quote: "From here on the queue runs nothing it is given until `fence` reaches
`value`: how the console orders work between queues (the title's compute queue waits for the
depth the graphics queue draws)." Old: `behind = queue holds anything || completed(fence) <
value`; if behind, push `Held::Wait(fence, value)`, register the queue as waiting,
`release_held_quick()`. A wait for a reached value with nothing held is a no-op. Never blocks
the calling thread; returns `S_OK`. Required: GPU-side wait only — the title's thread must not
block here.

**WaitX (35/0x118, newer 37/0x128)** `(fence, value, sync*)`: plain Wait.

**GetTimestampFrequency** writes `100_000_000` (`TIMESTAMP_FREQUENCY`, `queue.rs:989`);
null → `E_INVALIDARG`.

**GetClockCalibration** `(gpu*, cpu*)`: gpu = GPU timestamp (100 MHz ticks since the first
timestamp of the process), cpu = `QueryPerformanceCounter`. Either null → `E_INVALIDARG`.
Quirk: with `MUD_GPU_LOAD_MS` set, a GPU timestamp written at an address with bit 3 set is
reduced by the load (`as_loaded`, `queue.rs:1057`) — meant for timestamp pairs, also hits this
out pointer.

**SuspendX / ResumeX**: log and `S_OK` (`MUD_QUEUE_SUSPEND=0` → `E_NOTIMPL`). Quote: "on the
console it drains the queue, saves the GPU's state and drops the frame schedule before the
title acknowledges a suspend... it used to fail with `E_NOTIMPL`, which the title may take as a
failed suspend".

**GetDesc**: writes the PC `QueueDesc` (for CreateCommandQueueX: `{type, 0, flags, 1}`).

**Markers, TLB invalidate, KickoffX**: no-ops ("Markers and events only matter to profilers";
"TLB invalidation and kickoff: nothing to do for work run on the host").

### 2.4 CopyPageMappingsBatchX (29/0xe8, newer 31/0xf8)

`copy_page_mappings`, `queue.rs:1412`. Title call site title+0xf2c470: "The title streams
textures into pool pages and maps them into its tiled heap this way ... ranges of one constant
page or of unmapped pages."

Structures (`queue.rs:1371-1390`), page size `PAGE = 64 KiB`:

```c
struct PageRange {          // 12 bytes
    u32 kind;               // 0: pool pages start.. (consecutive), 1: pool page `start` repeated,
                            // 2: unmapped, 3: left as is
    u32 start;              // first pool page index
    u32 count;              // pages in this run
};
struct PageBatch {          // 24 bytes (padding at 0x0c)
    u64 destination;        // @0x00 first destination GPU VA
    u32 count;              // @0x08 number of ranges
    const PageRange* ranges;// @0x10
};
```

Arguments: `(count, batches, pool, pool_pages, flags)`; `pool` is the pool's base address
(source of range page i = `pool + i * 64 KiB`), `pool_pages` its size in pages; `flags`
ignored.

Algorithm (old):
1. No page mapper installed → `E_INVALIDARG`. `batches == null && count > 0` → `E_INVALIDARG`.
2. For each batch (a null `ranges` is skipped): `at = destination`; for each range, `len =
   count * 64 KiB`:
   - kind 0, `start + count <= pool_pages`: map `(at, pool + start*PAGE, len)`.
   - kind 1, `start + 1 <= pool_pages`: for k in 0..count map `(at + k*PAGE, pool +
     start*PAGE, PAGE)`.
   - kind 2: map `(at, 0, len)` (from 0 = unmap).
   - kind 3: nothing.
   - otherwise (bad kind or out of pool): failure flag.
   - `at += len` in every case (also after a failure).
3. If the runtime installed a many-ranges mapper, all `(to, from, len)` triples are gathered in
   order and passed in one call; else each goes to the single mapper as it comes.
4. Any failure: one warning per process. Always returns `S_OK` otherwise.

Page mapper callbacks (installed by the game side at device creation,
`mudskipper-hle/src/modules/d3d12x.rs:21-23`; types `resource.rs:975-1002`):

```rust
type PageMapper     = fn(to: u64, from: u64, len: u64) -> bool;   // from == 0 unmaps
type ManyPageMapper = fn(ranges: &[(u64, u64, u64)]) -> bool;     // in order
```

Runtime implementations: `xmem::map_alias` (`xmem.rs:1735`): "Maps the physical pages shown at
`[from, from + len)` at `to` as well, in place of what `to` shows; `from` 0 unmaps ... Page by
page; false if a source page is not mapped physical memory." `xmem::map_aliases_later`
(`xmem.rs:2419`): with `MUD_SOFT_PAGES` it changes a table of streamed pages at once; with
`MUD_ASYNC_ALIAS=1` it is done by a thread after the call returns (each page's source is looked
up at call time). The mappers call back into the GPU engine (`title_memory_streamed(to, len)`,
`title_memory_remapping()` guard) so it knows its host copies of those pages are stale; the new
engine must offer equivalent hooks.

Ordering quirk (`queue.rs:1427`): "On the console the copy is on the queue's timeline, after a
flush of the pipeline: what was submitted before it sees the mappings of before. Here what our
thread has not prepared yet of those submissions would read the new ones." Old does the mapping
at call time, not on the queue's timeline; `MUD_COPY_IN_ORDER=1` (diagnostic, off) drains the
async line first. Doc header claim "Done at once: every earlier submission has run" held only
for the old synchronous design. Required by the console contract: mapping changes take effect
after the queue's earlier submissions (and before later ones). Open: whether the title relies on
this (old engine shipped without honouring it).

Device page pools (`resource.rs:4472-4508`): RegisterPagePoolX `(address, pages, *handle)`:
`out == null || pages == 0 || address % 64 KiB != 0` → `E_INVALIDARG`; handle = index + 1.
Unregister: unknown handle → `E_INVALIDARG`. The old CopyPageMappings does not look pools up.

### 2.5 Synchronization model the title depends on

**Producers of "done" information** (all must happen only after the card has really run the
work, never earlier — `host.rs:3345`: "What the title is told ... is told when the card has
really run the work, later than before and never earlier"):
1. Fence values (queue Signal; CPU Signal on the fence).
2. List bottom-of-pipe writes (list slots, section 6): 32/64-bit value, GPU timestamp or system
   timestamp written to a title address when the list has run.
3. Query resolves (not in scope here).

**Consumers**:
1. The title's CPU reads fence values directly from memory at the fence's GPU address (render
   thread spins with `Sleep(0)` on it, `framewaits.rs:21-23`) and also calls
   GetCompletedValue / SetEventOnCompletion.
2. Queue Wait (fence) — GPU-side.
3. List-level memory waits (32/64-bit compare at an address) — GPU-side; the title orders its
   queues mostly with these: "the compute queue's lighting passes wait for a value the graphics
   queue's depth pass writes at the bottom of the pipe; run at once, they read a cleared depth
   buffer and nothing was lit" (`list.rs:2463`). Compute lists of "433 commands with 13 waits";
   graphics lists "341 dispatches, wait, draws" (`queue.rs:104`).

**Old held-line algorithm** (`queue.rs:47-59, 306-505`). Each queue owns an ordered vector of
`Held`: `Wait(fence, value)`, `Value(ValueWait)`, `Run(lists, order)`, `Signal(fence, value)`. A
global `WAITING` list names queues with anything held. `release_held(all)` loops over waiting
queues, popping from the front while the head is free: `Wait` free when
`fence.completed >= value`, `Value` free when memory meets it (or, with flights in the air, a
flight's pending bottom-of-pipe write will meet it, `host.rs:4428`), `Run` / `Signal` always
free (they execute). It repeats until a full pass moves nothing. Called after every queue
Signal/fence Signal (`release_held(false)`), after every submission and queue Wait
(`release_held_quick`), by the landing/helper thread every time flights land
(`host.rs:4584, 4607`), and at every Present with `all = true`. One caller at a time
(`RELEASING` mutex); with `MUD_RELEASE_NO_WAIT` (on by default) a non-forced caller that finds
the mutex taken sets `RECHECK` and returns, and the holder loops once more.

**Wait not kept across frames**: at PresentX the old engine runs everything still held,
whatever its fence or value (`forces()`, `MUD_WAIT_FORCE=0` disables), logging "a queue still
held a submission at a present: its fence was not reached". Quote (`queue.rs:116`): "a wait is
not kept across frames ... a wait nothing ever meets then stops the title for good". The new
engine should keep this safety valve (and count it) unless measurement shows it is never hit.

**Flights ("late", default on via the relay, `host.rs:3309-3376`)**: submissions are sent to the
card without a CPU wait; a thread waits for the card and "lands" flights in send order, doing
their bottom-of-pipe writes and the fence signals queued behind them (`Late::Signal`), then runs
`release_held_quick`. So fence memory advances asynchronously without any title call — required,
since the title polls fence memory. Points where everything in the air must first be settled
(`host.rs:3327-3343`): a synchronous submission of ours, reading title memory a flight's shaders
may write, a memory wait no pending bottom-of-pipe write is known to satisfy, a blocking fence
wait without an event, all flights done.

**Async submit line** (`queue/behind.rs`, `MUD_ASYNC_SUBMIT=1` or `MUD_THIN=1`, off by default;
needs the relay with presents sent ahead and cut lists): one global line in title call order;
a thread of ours serves it, the oldest free entry first, per-queue order always kept. Bounds:
ExecuteCommandLists returns when at most `MUD_SUBMIT_DEPTH` (64, "about two frames") submissions
are in the line; PresentX returns when at most `MUD_SUBMIT_FRAMES` (1) presents are in the line.
Quote (`behind.rs:23-41`) — what the title may do between its submit call and our preparing:
reset/release lists and allocators; write upload memory/descriptors for later lists (lists
submitted "are the card's to read until a fence behind them is reached"); signal/wait/present
(in the line behind them); write a fence or a memory value by CPU (at once; "our thread looks at
what it stands at again (wake, and every millisecond)"); map pages (at once); ask for
something that must see earlier submissions done → drain first.

---

## 3. Fence

### 3.1 Layout and creation (`fence.rs:31-62`)

```c
struct Fence {
    Object header;      // 0x00
    u64    value;       // 0x10  atomic; GPU address == &value. "Titles also read it straight
                        //       from memory, at the fence's GPU address."
    u32    flags;       // 0x18  creation flags
    /* engine-private: waiters list (value, event) */
};
```

CreateFence `(initial, flags, iid, out)`. IIDs: ID3D12Fence `0a753dcf-c4d8-4b91-adf6-be5a60d95a76`,
ID3D12Fence1 `433685fe-e22b-4ca0-a8db-b5b4f4dd0e4a`, plus device-child IIDs. QI between them
returns the same object.

### 3.2 Slots (`fence.rs:164-177`, table of 24): "IUnknown 3, object 4, device child 1,
fence 3, fence 1 (2, a console one among them)."

| Slot | Off | Name | Old fn | Signature | Behaviour |
|---|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | `query` :74 | | |
| 2 | 0x10 | Release | `release` :82 | | frees at 0 |
| 3,4,6 | | private data, name | object.rs | | |
| 7 | 0x38 | GetDevice | parent_device | | |
| 8 | 0x40 | GetCompletedValue | `completed_called` :89 | `u64 (This)` | acquire load of `value` |
| 9 | 0x48 | SetEventOnCompletion | `set_event_on_completion` :95 | `HRESULT (This, u64 value, HANDLE event)` | see below |
| 10 | 0x50 | Signal (CPU) | `signal` :147 | `HRESULT (This, u64 value)` | `set(value)` then `release_held(false)`; S_OK |
| 11 | 0x58 | GetCreationFlags | `creation_flags` :156 | `u32 (This)` | |
| 12 | 0x60 | GPU address of the value (console) | `gpu_address` :160 | `u64 (This)` | returns `&fence.value` |

`set(value)` (`fence.rs:130`): under the waiters lock, release-store the value (it may go down:
it is a store, not a max), then `SetEvent` every waiter whose wanted value `<= value` and drop it.

SetEventOnCompletion: reached (`value_now >= value`) → `SetEvent(event)` if non-null, S_OK.
Not reached, non-null event → registered, S_OK. Not reached, null event (D3D12 "block until
reached"): old, with flights, drains the async line, settles everything in the air, then S_OK if
reached; otherwise logs "blocking fence wait not implemented" and returns `E_NOTIMPL`. Quote:
"nothing can reach it while no GPU work runs, so fail instead of hanging." Open: the new engine,
which runs work for real, should block until reached (D3D12 semantics); the old engine's answer
was tolerated by the title.

Required:
- `value` must live at a fixed, 8-byte-aligned, CPU-readable address for the fence's lifetime
  (the title caches the GPU address), updated with release ordering.
- A fence must reach a queue-signalled value only when all earlier work on that queue has run on
  the card; flights land in send order so a later value never shows before an earlier one.
- Lists' memory waits may name a fence's address (it is ordinary memory to them).

---

## 4. DXGI objects (`dxgi.rs`)

One static DXGI device, adapter, factory and output. Their tables are IUnknown + IDXGIObject
order: slots 3-5 (SetPrivateData, SetPrivateDataInterface, GetPrivateData) are unfilled
(E_NOTIMPL), slot 6 is GetParent. Unfilled slots log.

### 4.1 Reaching them

D3D12 device QI with a DXGI device IID → the DXGI device. DXGI device IIDs (`dxgi.rs:12`):
IDXGIDevice `54ec77fa-1377-44e6-8c32-88fd5f44c84c`, IDXGIDevice1
`77db970f-6276-48ba-ba28-070143b4392c`, IDXGIDevice2 `05008617-fbfd-4051-a790-144884b4f6a9`.
A newer one (`6007896c-...`) gets `E_NOINTERFACE`; Minecraft falls back (test `dxgi.rs:311`).
The DXGI device's QI also answers the D3D12 device IIDs with the D3D12 device.

### 4.2 Tables

| Object (table size) | Slot / off | Name | Old fn | Behaviour |
|---|---|---|---|---|
| DXGI device (32) | 0 | QI | `device_query` :102 | |
| | 6 / 0x30 | GetParent(iid, out) | `device_parent` :108 | adapter for adapter IIDs |
| | 7 / 0x38 | GetAdapter(out) | `device_adapter` :111 | adapter |
| Adapter (24) | 0 | QI | `adapter_query` :115 | IDXGIAdapter `2411e7e1-12ac-4ccf-bd14-9798e8534dc0`, Adapter1 `29038f61-3839-4626-91fd-086879011a05`, Adapter2 `0aa1ae0a-fa0e-4b84-8644-e05ff8e5acb5` |
| | 6 / 0x30 | GetParent | `adapter_parent` :118 | factory for factory IIDs |
| | 7 / 0x38 | EnumOutputs(index, out) | `adapter_outputs` :121 | index 0 → output; else `*out=null`, `0x887A0002` |
| | 8 / 0x40 | GetDesc(DXGI_ADAPTER_DESC*) | `adapter_description` :144 | see 4.3 |
| Factory (32) | 0 | QI | `factory_query` :171 | IDXGIFactory `7b7166ec-21c7-44ae-b21a-c9ae321ae369`, Factory1 `770aae78-f26f-4dba-a829-253c83d1b387`, Factory2 `50c83a1c-e072-4c48-87b0-3630fa36a6d0` |
| | 7 / 0x38 | EnumAdapters(index, out) | `factory_adapters` :174 | index 0 → adapter; else null + `0x887A0002` |
| | 12 / 0x60 | EnumAdapters1 | same | |
| Output (32) | 0 | QI | `output_query` :181 | IDXGIOutput `ae02eedb-c735-4690-8d52-5a8dc20213aa` |
| | 6 / 0x30 | GetParent | `output_parent` :184 | adapter |
| | 21 / 0xa8 | display mode list (console, "output 15 (12 as on PC, then 3 console ones)") | `modes` :255 | see 4.4 |

The output object is the one the title passes to `SetFrameIntervalX` (ignored).

### 4.3 Adapter description (`dxgi.rs:128-169`), 0x130 bytes, PC `DXGI_ADAPTER_DESC`

`name[128]` UTF-16 "Mudskipper console GPU"; vendor 0x1002 (AMD); device, subsystem, revision 0;
dedicated video memory / dedicated system / shared system = the console's title memory split
(`console.rs:22`): Series X `(10 GiB, 0, 3.5 GiB)`, Series S `(0, 0, 7776 MiB)`; LUID `{1, 0}`.
Quote: "the title sizes nothing from this figure (it goes by the device type)".
`out == null` → `E_INVALIDARG`.

### 4.4 Display modes (what the title asks for)

Signature: `HRESULT (This, u32 format, u32 flags, u32* count, Mode* out)`; format and flags
ignored.

```c
struct Mode {               // 32 bytes (console; PC DXGI_MODE_DESC is 28)
    u32 width, height;
    u32 refresh_numerator, refresh_denominator;
    u32 format;             // old: 0
    u32 scanline_order;     // old: 1 (progressive)
    u32 scaling;            // old: 0
    u32 flags;              // old: 0
};
```

`count == null` → `E_INVALIDARG`; `out == null` → `*count = 1`, S_OK; `*count < 1` →
`MORE_DATA` (0x887A0003); else one mode: `MUD_DISPLAY_MODE=WxH` (640..7680 x 360..4320) or
3840x2160, 60/1 Hz.

What the title does with it (`mudskipper-loader/src/frame_rate.rs:12-20`, title 1.0.2.1): the
display rate is 60, or 120 if the mode list has a 120 Hz mode (title+0x2481ca0); with its frame
rate setting (30 on Series X) it picks the interval from a table (`[16667, 16667, 33333, 50000,
66667]` at 60 Hz, `[8333, 8333, 16667, 25000, 33333]` at 120 Hz, index `min(display/rate, 4)`,
1 above the display's rate) and calls `SetFrameIntervalX` then `ScheduleFrameEventX`. "At 30 and
60 Hz: 33,333 us, the flat 33.3 ms of the menus and videos." The old engine reports only 60 Hz.

---

## 5. Frame pacing (device slots 0x270-0x288, `frame.rs`)

Module summary (`frame.rs:1-16`): "the title sets a frame interval and waits for each frame to
begin. Ours is a clock started by the first interval set, ticking once per interval; the token is
the frame number. Each event kind (origin, vblank, flip) happens once per tick, so two waits for
the same kind never end on the same tick: the title polls the origin with 'token on time-out'
(starting its next frame at once) and is paced by a blocking wait for the flip before each
present." Shortcut: "event offsets are ignored (every event is at the tick)".

### 5.1 Signatures

| Slot / off | Name | Signature (as declared) | Return |
|---|---|---|---|
| 78 / 0x270 | SetFrameIntervalX | `HRESULT (This, This output, u32 length_us, u32 period, u32 flags)` | S_OK |
| 79 / 0x278 | ScheduleFrameEventX | `HRESULT (This, u32 kind, u32 offset_us, const u8* list, u32 flags)` | S_OK, nothing done ("events are scheduled at every tick") |
| 80 / 0x280 | WaitFrameEventX | `HRESULT (This, u32 kind, u32 timeout_ms, const u8* list, u32 flags, u64* token)` | S_OK (event reached) or S_FALSE (1, timed out) |
| 81 / 0x288 | frame statistics | `HRESULT (This, u64 token, u32 kinds, u32* count, u8* out)` | writes `*count = 0` if non-null; S_OK |

Constants: event kind `ORIGIN = 0` (starts frames, makes tokens), 1 vblank, `FLIP = 2`; kinds
above 2 share the last per-kind slot. Wait flag `TOKEN_ON_TIMEOUT = 2`: "Make the frame's token
even if the wait times out (the title starts the frame early)". `period` = "how many intervals a
frame may take to reach the display (pipeline depth), not part of the rate" (ignored).

### 5.2 State

```
Clock { start: Instant, interval: Duration, first: u64 }  // CLOCK, frame.rs:57; None until first use
LAST[3]: u64       // per kind (origin, vblank, flip+): last tick a wait for it ended on
FRAME: u64         // frames begun = tokens handed out (consecutive)
TITLE_INTERVAL_US  // what the title set last (0 = none)
override           // live menu value (MUD_FRAME_INTERVAL_MS, 0..1000 ms; 0 = no waits)
```

Tick k (absolute) occurs at `start + (k - first) * interval`. "Ticks are absolute (start plus
whole intervals), so lateness never accumulates."

### 5.3 SetFrameIntervalX (`frame.rs:74`)

```
title = (length_us == 0) ? 16667 us : length_us
TITLE_INTERVAL_US = title
interval = override.unwrap_or(title)
restart(interval):  first = max(LAST[*]);  start = now;  CLOCK = {start, interval, first}
```

So the next tick after a set is `first + 1`, one interval from now. The menu's override change
(`interval_changed`, `frame.rs:121`) restarts the same way.

### 5.4 next_tick(kind) (`frame.rs:180`)

```
if CLOCK is None: CLOCK = {now, override.unwrap_or(16667 us), first: 0}
if interval == 0:  return (LAST[kind] + 1, 0)             // no waits at all
elapsed = now - start
tick = max(first + floor(elapsed / interval) + 1, LAST[kind] + 1)
wait = (tick - first) * interval - elapsed  (saturating at 0)
return (tick, wait)
```

### 5.5 WaitFrameEventX (`frame.rs:207`)

```
(tick, wait) = next_tick(kind)
limit = timeout_ms
// catch-up (unless MUD_LATE_WAITS=1): an event that already happened since the last wait
// for this kind ended ends a blocking wait at once, on the tick that passed
if limit >= wait && tick > LAST[kind] + 1:  tick -= 1;  wait = 0
if wait > limit:
    sleep(limit);  hr = S_FALSE                            // LAST not advanced
else:
    sleep(wait);   LAST[kind] = max(LAST[kind], tick);  hr = S_OK
if kind == ORIGIN && (hr == S_OK || flags & TOKEN_ON_TIMEOUT):
    FRAME += 1;  if token: *token = FRAME                  // "Tokens count frames, not ticks"
// other kinds: *token untouched ("Other events keep the token the title passes")
return hr
```

Quotes: catch-up — "sleeping on to the next one cost 17 ms of every 730 ms frame"; timeout —
"A frame begun on a time-out takes no tick: its flip still does." Also at the start of every
wait the old engine runs pending menu changes on the title's thread
(`overlay::feed::title_thread_point`). Sleeps are `std::thread::sleep` (OS timer granularity).

### 5.6 The title's frame loop (what blocks it)

From `frame.rs` header, the test `frame.rs:470-497`, and `framewaits.rs:11-27`:

1. Submit thread, per frame: `WaitFrameEventX(ORIGIN, timeout 0, TOKEN_ON_TIMEOUT, &token)`.
   With timeout 0 this practically always times out (S_FALSE) but still hands out the next
   token, so the frame starts at once. The token goes into `ExecuteCommandListsX` and the
   present planes.
2. Records/submits the frame (ExecuteCommandLists[X], Signal, Wait, CopyPageMappings...).
3. Before each present: `WaitFrameEventX(FLIP, long timeout (test: u32::MAX), 0, &token)` —
   the blocking wait that paces the loop: at most one flip per tick; returns immediately if a
   tick passed since the last flip wait.
4. `PresentX`.
5. Meanwhile: "its update thread waits for its render thread, which waits for its submit
   thread's present and for the card's fence to reach the frame before's value" — the render
   thread spins with `Sleep(0)` on the fence's memory. `Sleep(1)` loops where its pools run out
   (transient pages, command lists, job slots).
6. The title also has its own limiter on `QueryPerformanceCounter` and a simulation step of at
   least `1/rate` (`frame_rate.rs:21-33`); `MUD_FRAME_INTERVAL_MS` patches the rate the title
   uses (loader) so its limiter follows our clock.

Required for the loop to keep moving: origin polls must not block beyond `timeout_ms`; the flip
wait must end within one interval of the previous flip (or at once if late); PresentX must
return; the previous frame's fence value must reach fence memory without further title calls
(the landing thread); queue waits must not hold work forever (force at present).

---

## 6. List-side sync slots referenced above (for completeness)

Base layout slot / newer slot (`list.rs:2941-2944`, `newer_slot` `list.rs:2972`):

| Base | Newer | Name | Signature |
|---|---|---|---|
| 69 / 0x228 | 71 / 0x238 | WriteValueBottomOfPipe32 | `void (This, u64 address, u32 value, u32 flush, u32 flags)` |
| 70 / 0x230 | 72 / 0x240 | WriteValueBottomOfPipe64 | `void (This, u64 address, u64 value, u32 flush, u32 flags)` |
| 71 / 0x238 | 73 / 0x248 | WaitValue32 | `void (This, u64 address, u32 comparison, u32 reference, u32 mask, u32 flags)` |
| 72 / 0x240 | 74 / 0x250 | WaitValue64 | `void (This, u64 address, u32 comparison, u64 reference)` |

Bottom-of-pipe flags (`list.rs:2773`, gen9 `D3D12XBOX_WRITE_VALUE_BOP_FLAGS`): 1 → write the GPU
timestamp, 2 → the system timestamp (QPC), else the value; 32-bit form keeps the low half
(`MUD_WRITE32_TIMESTAMPS`, on). Written when the list has run (with `MUD_CUT_WRITES=1`, when
the card reached that point).

Wait compare (`list.rs:2440`): 1 never, 2 `<`, 3 `==`, 4 `<=`, 5 `>`, 6 `!=`, 7 `>=`, other →
met (value at address vs reference). 32-bit: `(value & mask)` vs `reference & 0xffffffff`; mask 0
is taken as all 32 bits ("a caller built against a layout without the mask would pass its flags
(usually 0) there"). Address 0 or unreadable memory counts as met. The value is read with a
kernel-checked read (`host::read_into`), never `VirtualQuery` ("one question took about 8 ms").

GPU timestamps: 100 MHz since process start. Quote (`queue.rs:1043`): "The title asks for four
GPU timestamps a frame, in pairs of 16 bytes, the start in the second eight and the end in the
first."

---

## 7. PresentX (queue slot 30 / 0xf0, newer 32 / 0x100)

### 7.1 Arguments (`queue.rs:744-764`)

`HRESULT PresentX(This queue, u32 planes, const Plane* plane_parameters, const u8* parameters)`

```c
struct Plane {                    // common prefix, 24 bytes
    u64          token;           // @0x00 frame token (from WaitFrameEventX origin)
    u32          count;           // @0x08 resources in this plane
    This const*  resources;       // @0x10 array of `count` title resource pointers
};
struct RetailPlane {              // 72 bytes: stride between planes in retail PresentX
    Plane        prefix;          // @0x00
    const void*  source_rects;    // @0x18
    const void*  destination;     // @0x20
    u32          color_space;     // @0x28
    u32          options[7];      // @0x2c .. 0x48
};
```

Quote: "Retail PresentX adds source-rectangle and destination pointers, a color space and seven
option words after the common prefix. Older callers pass only the prefix for single-plane
presents." So only the first plane's prefix is safe to read unconditionally; the second plane
(`planes > 1`) is read at `plane_parameters + 72` through a fault-safe read (`overlay_resource`,
`queue.rs:787`), and its first resource is accepted only if it is one of our resources (vtable
check, `resource::is_resource`).

- Plane 0: the scene; old shows `resources[0]` only. Old ignores token, rects, destination,
  colour space, options and the 4th argument `parameters` (layout unknown).
- Plane 1: the HUD/interface plane. "the Series S profile does; Series X presents one"
  (`compose.rs:68`). Composited over plane 0 when `MUD_PLANES` is on (default on), skipped if it
  is the same resource as plane 0.
- Returns `S_OK` always, including when nothing could be shown.

### 7.2 What Present does (old default path: relay on, async line off)

`present`, `queue.rs:1095`:

1. With flights: if presents are not sent ahead, settle → `release_held(false)` → settle; with
   presents sent ahead (default, `late_free_present`) only `release_held(false)`.
2. `release_held(forces())`: everything queues still hold runs now (section 2.5).
3. `FRAMES += 1` (title presents counter; separate from the pacing token counter).
4. Plane 0 resource → its host texture (made now if first use). Its tracked host state is
   swapped to COPY_SOURCE (0x800) and the previous state remembered (`host_transition`, returns
   the previous state only if it changed, else COPY_SOURCE is assumed). Same for the overlay.
5. `show_planes` → `Host::present_planes(texture, state, overlay, frame)` (`host.rs:12020`),
   wrapped in Reflex markers.
6. Tracked states set back to what they were.

With the async line on: the planes' host copies and the states their lists will leave them in
(`u32::MAX` = "the state it is in when its turn comes") go into the line as `Job::Present`; the
call returns once at most `MUD_SUBMIT_FRAMES` (1) presents are in the line (`behind.rs:1414`).

### 7.3 Host side (`host.rs:12020-12506`)

1. Format: two planes → swap chain `R8G8B8A8_UNORM`; else `swap_format(texture format)`
   (`host.rs:11487`): 27..32 → R8G8B8A8_UNORM, 87/90/91 → B8G8R8A8_UNORM, 23..25 →
   R10G10B10A2_UNORM, 9..14 → R16G16B16A16_FLOAT; other → "cannot present this format", nothing
   shown.
2. Presenter made lazily at the first present (`presenter`, `host.rs:12509`):
   - Window: `title_window()` (`host.rs:12577`): the first visible top-level window of this
     process (`EnumWindows` + `GetWindowThreadProcessId` + `IsWindowVisible`) — normally the
     title's own window. Otherwise `window(w, h)` (`host.rs:13154`): a thread
     "mudskipper-window" registers class "Mudskipper" (icon resource 1), creates
     `WS_OVERLAPPEDWINDOW | WS_VISIBLE` with a client area of the picture size
     (`AdjustWindowRect`), and pumps messages; window proc forwards overlay input first.
   - The title's window comes through the HLE `CreateWindowExW` (`lifecycle.rs:99`): a top-level
     window of at least 1280x720 is the picture window (`window_mode::picture_window`); it is
     shrunk to the work area keeping proportions (`MUD_WINDOW_MAX`), or made borderless over the
     primary screen (`MUD_BORDERLESS=1`); borderless can be toggled live (F1, Alt+Enter with
     `MUD_ALT_ENTER=1`, `window_mode.rs`).
   - Swap chain: `CreateDXGIFactory2(0)`; `DXGI_SWAP_CHAIN_DESC1 { Width, Height = picture size,
     Format, SampleDesc {1,0}, BufferUsage RENDER_TARGET_OUTPUT, BufferCount 2 (BUFFERS),
     SwapEffect FLIP_DISCARD, rest default (Scaling STRETCH, no flags) }`;
     `CreateSwapChainForHwnd(host graphics queue, hwnd)` → `IDXGISwapChain3`; or the FSR frame
     generation swap chain when that is on. Then `hdr::apply_swap_chain`.
3. Buffer size: picture size; borderless one-plane: the window's client size with the picture
   centred at its own size if it fits (`pillarbox`, `host.rs:11532`), else stretched;
   `MUD_LETTERBOX_WINDOW` keeps proportions with bars.
4. Size or format change: settle everything in the air, `ResizeBuffers(2, w, h, format, 0)`,
   re-apply colour space.
5. Copy list (one, or with presents sent ahead a ring of lists reused when the submission they
   last flew in has finished): back buffer = `GetCurrentBackBufferIndex`;
   - one plane: texture state → COPY_SOURCE, back PRESENT → COPY_DEST, `CopyResource` (or clear
     to black + `CopyTextureRegion` at the pillarbox offset);
   - two planes: both → PIXEL_SHADER_RESOURCE, back → RENDER_TARGET, full-screen triangle
     composite, then back → COPY_DEST. Shader (`compose.rs:30`): `out = saturate(o.rgb + s.rgb *
     (1 - saturate(o.a)))` (premultiplied "over", both planes sampled bilinear at the screen's
     uv, i.e. each scaled to the screen). HDR variant: scene PQ → nits, UI sRGB → BT.2020 nits at
     paper white, blend in light, → PQ. Plane views: `compose::view` (`compose.rs:256`).
   - optional exposure pass, our overlay panel drawn onto the back buffer, back → PRESENT,
     texture back to its state.
6. Submit the copy list (as a flight of its own when presents are sent ahead, else synchronous),
   then `swap_chain.Present(0, 0)`: sync interval 0, no flags — no vsync; pacing comes only from
   the frame clock (section 5). Occluded/failed presents are not counted as shown.

### 7.4 HDR and display inputs

- Title asks `XDisplayTryEnableHdrMode` (game-side HLE, `display.rs:67`; HDR provider object,
  vtable 0x20): `u32 (This, u32 preference, XDisplayHdrModeInfo* info)`; returns 1 (HDR10 on)
  and writes `info = { f32 min_nits, f32 max_nits, f32 max_full_frame_nits }`, or 2 (off, SDR).
- Answer: `hdr::for_title()` (`hdr.rs:182`): HDR only if `MUD_HDR` is on for this start
  (`live::HDR.start()`; the module header says on by default since 2026-12-07, the fn doc still
  says off — read the live switch's default when porting) and the
  Windows display the title's window is on reports `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`
  (`IDXGIOutput6::GetDesc1`). Luminance (`hdr.rs:120`): display's min if > 0 else 0.001; max if
  > 100 else 1000; full-frame if > 100 else max; `MUD_HDR_MAX_NITS` (200..10000) caps both.
- Swap chain colour space (`hdr.rs:223`): HDR10 (G2084/P2020) when the title was told HDR and the
  buffers are R10G10B10A2; else G22/P709. The plane's `color_space` field is not used.
- Every present calls `hdr::presented(format)` (`hdr.rs:163`): told HDR but not presenting 10-bit
  for 30 s → the title is told SDR from then on and a marker file remembers it for later starts of
  this build. Quote: "the HDR-made picture was shown as SDR, washed out."
- Display size reported to the title: section 4.4 (`MUD_DISPLAY_MODE`, default 3840x2160 60 Hz).

---

## 8. Checklist for the new engine

1. Object header and all slot tables above, both queue layouts selected by the device's creation
   IID, tables padded with logging stubs (queue 44, fence 24, DXGI 24/32, device 160).
2. Queue object: type at +0x10. Fence object: value at +0x10, GPU address = its address.
3. ExecuteCommandLists never blocks for the card; lists' host sides detached at submit.
4. Per-queue ordering of Execute / Signal / Wait in call order; Wait never blocks the caller;
   list memory waits honoured at their position inside a list (cut lists), across queues.
5. Fence values and bottom-of-pipe writes published only after the card ran the work, in
   submission order, by a thread of ours (no title call needed); events fired on publish.
6. Present: force anything still held (counted), copy/composite plane 0 (+ plane 1) to the swap
   chain made on the title's window, `Present(0,0)`, return S_OK quickly.
7. Frame clock exactly as section 5 (absolute ticks, per-kind LAST, catch-up, token on timeout,
   S_FALSE on timeout, interval 0 = no waits, override restart).
8. CopyPageMappingsBatchX through the runtime's mapper(s) with the exact range semantics; hooks
   for "title memory streamed/remapped" so host copies are refreshed; decide (Open) whether to
   order it on the queue timeline.
9. DXGI: single adapter/output, 60 Hz mode list (or 120 Hz deliberately), adapter memory split.
10. HDR: the `for_title` decision and the swap chain colour space rule.
