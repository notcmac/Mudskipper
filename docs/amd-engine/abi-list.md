# ABI spec: command list and command allocator (title-facing)

Build spec for the new engine (`crates/mudskipper-amd`). Everything here is
read from the old engine's source (`crates/mudskipper-gpu`), which holds the
slot numbers and layouts found by experiment. Paths below are relative to
`crates/mudskipper-gpu/src/`. "Old" = what the old engine does; the new engine
must reproduce the *observable* contract (slots, layouts, return values,
memory the title reads), not the old internals.

Conventions:

- `This` = pointer to our object; every method is `extern "system"` (Win64
  ABI), first argument `This`.
- Slot `n` is at byte offset `n*8` in the vtable.
- "Older layout" = 2020-era lists (Minecraft, March 2022). "Newer layout" =
  the device was created through `ID3D12Device11` (see section 2).
- Unknown/unfilled slots: the old engine fills every slot of a 160-slot table
  with a stub that logs once (with the caller's offset in its module) and
  returns `E_NOTIMPL` (`0x80004001`) (`object.rs:303`, `object.rs:360`). This
  matters: a stub in a slot that returns a pointer hands the title
  `0x80004001` as a pointer (the title's BVH builder once wrote through it
  before slot 148 was filled, `list.rs:1959-1963`). The new engine should keep
  a >= 160-slot table so a call past the known slots never jumps off the end.

---

## 1. Object header and the `List` struct (what inlined title code touches)

### 1.1 Common object header (`object.rs:42-48`)

```c
struct Object {            // 0x10 bytes
    void **vtable;         // +0x00
    uint32_t bits;         // +0x08  "Device index (bits 0-2) and bookkeeping bits; all zero"
    uint32_t refs;         // +0x0C  atomic refcount, starts 0; hand-out AddRefs to 1
};
```

### 1.2 Allocator (`list.rs:95-99`)

```c
struct Allocator {         // 0x18 bytes (0x14 used)
    Object   object;       // +0x00
    uint32_t kind;         // +0x10  D3D12_COMMAND_LIST_TYPE given at creation
};
```

### 1.3 Command list (`list.rs:101-139`), `#[repr(C)]`

Offsets are fixed by `const` asserts: `offset_of!(List, put) == 0x18`
(`list.rs:148`) and `offset_of!(List, pipeline_shadow) + 32 == 0x560`
(`list.rs:149`).

| Offset | Size | Field (old name) | Meaning / contract |
|---|---|---|---|
| 0x000 | 0x10 | `object` | header above; vtable at +0 selects the layout (4 tables, 2.3) |
| 0x010 | 4 | `kind` | list type (0 direct, 1 bundle, 2 compute, 3 copy); returned by `GetType` (slot 8). The queue's type is read by the title at queue+0x10 (`queue.rs:1581`); list's `kind` sits at the same place |
| 0x014 | 4 | (padding) | |
| 0x018 | 8 | `put[0]` | **put pointer** |
| 0x020 | 8 | `put[1]` | plain limit |
| 0x028 | 8 | `put[2]` | draw limit |
| 0x030 | 8 | `put[3]` | API limit |
| 0x038 | 8 | `put[4]` | unbiased API limit |
| 0x040 | 0x100 | `reserved: [u32; 64]` | zero |
| 0x140 | 0x200 | `graphics_root_headers: [u32; 128]` | "State the inline code keeps for building packets; unused by us" |
| 0x340 | 0x200 | `compute_root_headers: [u32; 128]` | same |
| 0x540 | 0x20 | `pipeline_shadow: [u32; 8]` | ends exactly at 0x560 |
| 0x560 | 0x400 | `newer: [u32; 256]` | pad for newer titles: the title's state flush (title+0x32786) "copies a pipeline's 32 bytes to +0x544..+0x564 and tests +0x548, so its layout runs past 0x560. Its size is unknown" |
| 0x960 | - | engine-private fields | `uploads`, `host`, `state`, `earlier`, `gate`, `thin`; never touched by the title |

**The put/limit contract (the single most important layout fact).** The
title's inlined code writes PM4 packets straight into the list while
`put < limit`, and calls the vtable method otherwise (`list.rs:3-6`). The old
engine keeps the put pointer and all four limits at **zero**, so every inline
check fails and *every command reaches the vtable as a call*. Test
`every_inline_command_falls_back_to_the_table` (`list.rs:3055`) asserts
`put(0x18) >= draw_limit(0x28) && put >= api_limit(0x30)`. The new engine
must allocate at least 0x960 zeroed, writable bytes for the title's part and
keep 0x18-0x3F at zero for the list's whole life (Reset must not change
them).

The title *writes* into 0x140-0x563 (root header shadows, pipeline shadow,
and past 0x560). Nothing of ours may live below 0x960.

### 1.4 Creation-time console description (`list.rs:715-724`)

```c
struct ListDesc {          // 16 bytes, passed to CreateCommandListX
    uint32_t kind;         // +0x0 D3D12_COMMAND_LIST_TYPE
    uint32_t flags;        // +0x4
    uint32_t nodes;        // +0x8 node mask
    uint32_t barrier_batch;// +0xC barrier batch size
};
```

---

## 2. Layout selection: older vs newer (+2 from slot 59)

- `device.rs:153-169`: when the title queries the device as
  `ID3D12Device11` (`LEVEL_IIDS[8]`), a global `NEWER` flag is set. "Its lists
  and queues then have the newer layouts (two more methods each)... although
  the interface version stays 2.4". Quirk recorded: "the creation interface
  is the only sign of the newer layouts we have (the title, April 2026,
  versus Minecraft, March 2022)".
- The flag is read when **each list is created** (`list.rs:770`), so the
  table is fixed per list.
- `newer_slot(slot) = slot >= 59 ? slot + 2 : slot` (`list.rs:2972-2974`).
  Comment (`list.rs:2965-2971`): "Newer titles' lists have two more methods
  in the console part of the base list, after the clears (0x198/0x1a0 as
  before) and before ExecuteIndirect, which moved from 0x1d8 to 0x1e8...
  (taken here as starting exactly at 0x1d8). Inferred from the title's call
  shapes: ExecuteIndirect 0x1e8, bottom-of-pipe writes 0x238/0x240, waits
  0x248/0x250, depth bounds 0x230, shading rate 0x3f0/0x400, syncs
  0x418/0x420, ResetX 0x458 (asserts on failure)."
  So in the newer layout slots 59 and 60 (0x1d8, 0x1e0) are two unknown new
  methods (unfilled: E_NOTIMPL stub).
- Newer-only methods (`NEWER_METHODS`, `list.rs:2983-2987`) are placed at
  absolute slots 142/146/148 and are **not** shifted again.
- Queue tables have their own, different shift (`queue.rs:1525`:
  `slot >= 14 ? slot + 2`), see section 7.

### 2.1 Table construction (`list.rs:2989-3017`)

`list_table(newer)`: start from 160 E_NOTIMPL stubs with AddRef (1) and the
default Release (2) (`object.rs:377-378`), add object methods 3/4/6
(`object.rs:217-222`), then every `(slot, fn)` of `METHODS` (52 entries) and
`MORE_METHODS` (9 entries) at `newer ? newer_slot(slot) : slot`, then (newer
only) the 3 `NEWER_METHODS` at their absolute slots.

### 2.2 Table counts

| Table | Static | Built by | Filled slots |
|---|---|---|---|
| older, executing | `LIST_FUNCTIONS` (`list.rs:3011`) | `list_table(false)` | 1 (AddRef) + 3 object + 61 = 65 |
| newer, executing | `NEWER_LIST_FUNCTIONS` (`list.rs:3012`) | `list_table(true)` | 65 + 3 = 68 |
| older, thin (`MUD_THIN=1`) | `THIN_FUNCTIONS` (`list.rs:3015`) | `thin::table(false)` (`list/thin.rs:1732`) | same 65 slots, 50 replaced by `MINE` |
| newer, thin | `NEWER_THIN_FUNCTIONS` (`list.rs:3017`) | `thin::table(true)` | same 68 slots, 50 + 2 replaced |

(The 61 METHODS+MORE_METHODS entries sit at 61 distinct slots; slot 2 among
them overrides the default Release, slot 1 AddRef comes from the stub table.)

### 2.3 Which table a list gets (`list.rs:766-779`)

```
(newer, thin) = (true,false) -> NEWER_LIST_FUNCTIONS
                (false,false)-> LIST_FUNCTIONS
                (true,true)  -> NEWER_THIN_FUNCTIONS
                (false,true) -> THIN_FUNCTIONS
```
`thin` = `thin::on()` = `MUD_THIN=1` && a host GPU exists && the submission
line is on (`list/thin.rs:45-53`). Off by default.

---

## 3. Master slot table (command list)

Columns: **Old** = slot / byte offset in the older layout; **New** = in the
newer layout; D3D12 name (PC name where the console keeps it; console names
from the old comments; *inferred* where the source gives no name); old
function and `file:line`; thin replacement (`list/thin.rs` line, "-" = same
function as the executing table).

Console base-list order (derived from the filled slots): the console moved
`BeginQuery/EndQuery/ResolveQueryData` (+ one more, slot 31) in front of
`SetDescriptorHeaps`, so from `SetDescriptorHeaps` (PC 28) to
`ClearRenderTargetView` (PC 48) every PC slot is +4; ExecuteIndirect is at
PC's 59. Header comment `list.rs:2893-2896`: "IUnknown 3, object 4, device
child 1, list 1, graphics list 96 (59 as on PC, then console ones), then
versions 1-6 (6 + 1 + 1 + 11 + 3 + 13): 140 slots."

| Old | Old off | New | New off | Method | Old fn (file:line) | Thin |
|---|---|---|---|---|---|---|
| 0 | 0x000 | 0 | 0x000 | QueryInterface | `list_query` list.rs:826 | - |
| 1 | 0x008 | 1 | 0x008 | AddRef | `object::add_ref` object.rs:69 | - |
| 2 | 0x010 | 2 | 0x010 | Release | `list_release` list.rs:829 | - |
| 3 | 0x018 | 3 | 0x018 | GetPrivateData | object.rs:165 | - |
| 4 | 0x020 | 4 | 0x020 | SetPrivateData | object.rs:194 | - |
| 5 | 0x028 | 5 | 0x028 | SetPrivateDataInterface | *unfilled* (E_NOTIMPL) | |
| 6 | 0x030 | 6 | 0x030 | SetName | `object::set_name` object.rs:225 | - |
| 7 | 0x038 | 7 | 0x038 | GetDevice | `object::parent_device` object.rs:240 | - |
| 8 | 0x040 | 8 | 0x040 | GetType | `list_type` list.rs:837 | - |
| 9 | 0x048 | 9 | 0x048 | Close | `close` list.rs:841 | `list_close` 1392 |
| 10 | 0x050 | 10 | 0x050 | Reset | `reset` list.rs:851 | `list_reset` 1402 |
| 11 | 0x058 | 11 | 0x058 | ClearState (*inferred*) | unfilled | |
| 12 | 0x060 | 12 | 0x060 | DrawInstanced | `state::draw` list.rs:2155 | plain `DRAW` 1154 |
| 13 | 0x068 | 13 | 0x068 | DrawIndexedInstanced | `state::draw_indexed` list.rs:2200 | `DRAW_INDEXED` 1155 |
| 14 | 0x070 | 14 | 0x070 | Dispatch | `state::dispatch` list.rs:2167 | `DISPATCH` 1156 |
| 15 | 0x078 | 15 | 0x078 | CopyBufferRegion | `copy_buffer_region` list.rs:1092 | `COPY_BUFFER` 1160 |
| 16 | 0x080 | 16 | 0x080 | CopyTextureRegion | `copy_texture_region` list.rs:1215 | `copy_texture_region` 1549 |
| 17 | 0x088 | 17 | 0x088 | CopyResource | `copy_resource` list.rs:1131 | `COPY_RESOURCE` 1161 |
| 18 | 0x090 | 18 | 0x090 | CopyTiles (*inferred*) | unfilled | |
| 19 | 0x098 | 19 | 0x098 | ResolveSubresource | `resolve` list.rs:1505 | `RESOLVE` 1164 |
| 20 | 0x0a0 | 20 | 0x0a0 | IASetPrimitiveTopology | `state::topology` list.rs:2041 | `TOPOLOGY` 1144 |
| 21 | 0x0a8 | 21 | 0x0a8 | RSSetViewports | `state::viewports` list.rs:2044 | `viewports` 1454 |
| 22 | 0x0b0 | 22 | 0x0b0 | RSSetScissorRects | `state::scissors` list.rs:2053 | `scissors` 1458 |
| 23 | 0x0b8 | 23 | 0x0b8 | OMSetBlendFactor | `state::blend_factor` list.rs:2056 | `blend_factor` 1462 |
| 24 | 0x0c0 | 24 | 0x0c0 | OMSetStencilRef | `state::stencil_ref` list.rs:2062 | `STENCIL_REF` 1145 |
| 25 | 0x0c8 | 25 | 0x0c8 | SetPipelineState | `set_pipeline` list.rs:1874 | `set_pipeline` 1396 |
| 26 | 0x0d0 | 26 | 0x0d0 | ResourceBarrier (legacy) | `barrier` list.rs:974 | `barrier` 1436 |
| 27 | 0x0d8 | 27 | 0x0d8 | ExecuteBundle (*inferred*) | unfilled | |
| 28 | 0x0e0 | 28 | 0x0e0 | BeginQuery | `query_mark` list.rs:1727 | - |
| 29 | 0x0e8 | 29 | 0x0e8 | EndQuery | `query_mark` list.rs:1727 | - |
| 30 | 0x0f0 | 30 | 0x0f0 | ResolveQueryData | `resolve_queries` list.rs:1752 | `RESOLVE_QUERIES` 1165 |
| 31 | 0x0f8 | 31 | 0x0f8 | SetPredication (*inferred*) | unfilled | |
| 32 | 0x100 | 32 | 0x100 | SetDescriptorHeaps | `state::heaps` list.rs:2068 | `heaps` 1466 |
| 33 | 0x108 | 33 | 0x108 | SetComputeRootSignature | `ignored_state` list.rs:1988 | - |
| 34 | 0x110 | 34 | 0x110 | SetGraphicsRootSignature | `ignored_state` | - |
| 35 | 0x118 | 35 | 0x118 | SetComputeRootDescriptorTable | `state::compute_table` list.rs:2071 | `COMPUTE_TABLE` 1147 |
| 36 | 0x120 | 36 | 0x120 | SetGraphicsRootDescriptorTable | `state::graphics_table` list.rs:2074 | `GRAPHICS_TABLE` 1148 |
| 37 | 0x128 | 37 | 0x128 | SetComputeRoot32BitConstant | `state::compute_constant` list.rs:2077 | `COMPUTE_CONSTANT` 1149 |
| 38 | 0x130 | 38 | 0x130 | SetGraphicsRoot32BitConstant | `state::graphics_constant` list.rs:2080 | `GRAPHICS_CONSTANT` 1150 |
| 39 | 0x138 | 39 | 0x138 | SetComputeRoot32BitConstants | `state::compute_constants` list.rs:2088 | `compute_constants` 1478 |
| 40 | 0x140 | 40 | 0x140 | SetGraphicsRoot32BitConstants | `state::graphics_constants` list.rs:2099 | `graphics_constants` 1481 |
| 41 | 0x148 | 41 | 0x148 | SetComputeRootConstantBufferView | `state::compute_view` list.rs:2111 | `COMPUTE_VIEW` 1151 |
| 42 | 0x150 | 42 | 0x150 | SetGraphicsRootConstantBufferView | `state::graphics_view` list.rs:2114 | `GRAPHICS_VIEW` 1152 |
| 43 | 0x158 | 43 | 0x158 | SetComputeRootShaderResourceView | `state::compute_view` | `COMPUTE_VIEW` |
| 44 | 0x160 | 44 | 0x160 | SetGraphicsRootShaderResourceView | `state::graphics_view` | `GRAPHICS_VIEW` |
| 45 | 0x168 | 45 | 0x168 | SetComputeRootUnorderedAccessView | `state::compute_view` | `COMPUTE_VIEW` |
| 46 | 0x170 | 46 | 0x170 | SetGraphicsRootUnorderedAccessView | `state::graphics_view` | `GRAPHICS_VIEW` |
| 47 | 0x178 | 47 | 0x178 | IASetIndexBuffer | `state::index_buffer` list.rs:2117 | `index_buffer` 1484 |
| 48 | 0x180 | 48 | 0x180 | IASetVertexBuffers | `state::vertex_buffers` list.rs:2121 | `vertex_buffers` 1488 |
| 49 | 0x188 | 49 | 0x188 | SOSetTargets (*inferred*) | unfilled | |
| 50 | 0x190 | 50 | 0x190 | OMSetRenderTargets | `state::targets` list.rs:2137 | `targets` 1496 |
| 51 | 0x198 | 51 | 0x198 | ClearDepthStencilView | `clear_dsv` list.rs:1632 | `clear_dsv` 1529 |
| 52 | 0x1a0 | 52 | 0x1a0 | ClearRenderTargetView | `clear_rtv` list.rs:1583 | `clear_rtv` 1517 |
| 53-58 | 0x1a8-0x1d0 | 53-58 | same | ClearUAV uint/float, DiscardResource, SetMarker, BeginEvent, EndEvent (*inferred* from PC order) | unfilled | |
| - | - | 59 | 0x1d8 | **new unknown method #1** (newer only) | unfilled | |
| - | - | 60 | 0x1e0 | **new unknown method #2** (newer only) | unfilled | |
| 59 | 0x1d8 | 61 | 0x1e8 | ExecuteIndirect | `execute_indirect` list.rs:2289 | `EXECUTE_INDIRECT` 1166 |
| 60 | 0x1e0 | 62 | 0x1f0 | CopyMemoryToMemoryX | `copy_memory` list.rs:1680 | `COPY_MEMORY` 1163 |
| 68 | 0x220 | 70 | 0x230 | OMSetDepthBounds (console base part) | `state::depth_bounds` list.rs:2065 | `DEPTH_BOUNDS` 1146 |
| 69 | 0x228 | 71 | 0x238 | bottom-of-pipe write, 32-bit | `write32` list.rs:2779 | `WRITE32` 1167 |
| 70 | 0x230 | 72 | 0x240 | bottom-of-pipe write, 64-bit | `write64` list.rs:2790 | `WRITE64` 1168 |
| 71 | 0x238 | 73 | 0x248 | wait for memory value, 32-bit | `wait_value` list.rs:2552 | `WAIT_VALUE` 1169 |
| 72 | 0x240 | 74 | 0x250 | wait for memory value, 64-bit | `wait_value64` list.rs:2579 | `WAIT_VALUE64` 1170 |
| 73 | 0x248 | 75 | 0x258 | pixel shader depth order hint | `ignored_state` | - |
| 78 | 0x270 | 80 | 0x280 | DispatchX | `dispatch_x` list.rs:1713 | `DISPATCH_X` 1157 |
| 83 | 0x298 | 85 | 0x2a8 | CopyTextureRegionX | `copy_texture_region_x` list.rs:1492 | `copy_texture_region_x` 1569 |
| 84 | 0x2a0 | 86 | 0x2b0 | CopyResourceX | `copy_resource_x` list.rs:1198 | `COPY_RESOURCE_X` 1162 |
| 98 | 0x310 | 100 | 0x320 | DispatchMeshX | `state::dispatch_mesh_x` list.rs:2185 | `DISPATCH_MESH_X` 1159 |
| 99 | 0x318 | 101 | 0x328 | DriverHintX | `driver_hint` list.rs:1706 | - |
| 124 | 0x3e0 | 126 | 0x3f0 | RSSetShadingRate (List5) | `shading_rate` list.rs:1999 | - |
| 126 | 0x3f0 | 128 | 0x400 | second shading-rate call (RSSetShadingRateImage, *inferred*) | **unfilled although the title calls it** (newer_slot comment "shading rate 0x3f0/0x400") | |
| 127 | 0x3f8 | 129 | 0x408 | DispatchMesh (List6) | `state::dispatch_mesh` list.rs:2174 | `DISPATCH_MESH` 1158 |
| 129 | 0x408 | 131 | 0x418 | SyncTopOfPipeX | `sync` list.rs:1890 | `SYNC` 1171 |
| 130 | 0x410 | 132 | 0x420 | SyncBottomOfPipeX | `sync` list.rs:1890 | `SYNC` 1171 |
| 137 | 0x448 | 139 | 0x458 | ResetX (title asserts on failure) | `reset_x` list.rs:1938 | `list_reset_x` 1411 |
| - | - | 142 | 0x470 | unknown `(u64)`, called from the title's state flush, result unused | `ignored_state` | - |
| - | - | 146 | 0x490 | Barrier (enhanced barrier groups, = PC `ID3D12GraphicsCommandList7::Barrier`) | `barrier_groups` list.rs:2590 | `barrier_groups` 1445 |
| - | - | 148 | 0x4a0 | AllocateFromCommandAllocatorX | `allocate_upload` list.rs:1966 | `allocate_upload` 1415 |

Count: 61 method entries in METHODS+MORE_METHODS (61 distinct slots, incl.
QueryInterface and Release), 3 newer-only, 3 object methods, AddRef. In the older layout
slots 142/146/148 are E_NOTIMPL stubs.

---

## 4. Per-method contract

"Record" = recorded into the host D3D12 list at its place in the stream (runs
when the list runs). "Deferred" = done on the CPU after the list has run.
"Immediate" = done at call time. In thin mode (section 6) everything except
Reset/Close/AllocateFromCommandAllocatorX is written to a stream at the call
and executed later, by worker threads, through the same executing functions.

### 4.1 IUnknown / object / device child

- **QueryInterface (0)** `HRESULT (This, const IID*, void** out)`. Answers
  `this` for IUnknown and the 10 list IIDs (`list.rs:42-93`):
  `ID3D12CommandList 7116d91c-...`, `ID3D12GraphicsCommandList 5b160d0f-...`,
  `List1 553103fb-...`, `List2 38c3e585-...`, `List3 6fda83a7-...`,
  `List4 8754318e-d3a9-4541-98cf-645b50dc4874`, console **List5
  `55050859-4024-474c-98cf-645b51dc4874`**, console **List6
  `c3827890-4024-474c-98cf-645b51dc4874`** ("the title asks for List6"),
  `ID3D12DeviceChild 905db94b-...`, `ID3D12Object c4fec28f-...` (note:
  `ID3D12Pageable` is *not* in the list set). AddRefs on success; else writes
  null and returns `E_NOINTERFACE` (null `out` -> `E_POINTER`)
  (`object.rs:83-102`).
- **AddRef (1)** returns new count. **Release (2)** `list_release`: decrements;
  at 0 removes private data, frees the box, and forgets the list's
  compute-queue trial (`cq::forget`). Returns remaining count.
- **Get/SetPrivateData (3/4)**: map keyed by (object address, GUID); null data
  removes; `NOT_FOUND 0x887A0002`, `MORE_DATA 0x887A0003` (`object.rs:165-213`).
- **SetName (6)**: logs, `S_OK`.
- **GetDevice (7)** `HRESULT (This, REFIID, void**)`: the one device object.
- **GetType (8)** `uint32_t (This)`: returns `List.kind` (+0x10).

### 4.2 Close (9) `HRESULT (This)` — list.rs:841

Old: if compute-queue routing marked this compute list (touched depth),
cut to a drawing list first (`drawing_next`); closes the host list. Always
`S_OK`. Thin: appends `CLOSE`, marks the front closed, hands the stream
over (`list/thin.rs:267-274`); further calls on the front are dropped until
Reset.

### 4.3 Reset (10) `HRESULT (This, ID3D12CommandAllocator*, ID3D12PipelineState* initial)` — list.rs:851

- Null allocator -> `E_INVALIDARG`; the allocator is otherwise ignored.
- Drops value-waits recorded and never submitted (`VALUE_WAITS` entries for
  this list), drops the list's upload blocks (`allocate_upload` memory), drops
  cut parts never submitted (`earlier`, `gate`).
- Host list: reset (or left as is if it was recycled and untouched,
  `MUD_LIST_REUSE`, see 5.4). Draw state reset with `initial` bound as the
  pipeline. `pipeline::bound(initial)`.
- Returns `S_OK`. The put/limit words stay zero.
- **ResetX (137 / newer 139)** `HRESULT (This, alloc, pipeline, uint32_t flags)`:
  same; "the flags only tune the console's command memory". The title
  **asserts on failure** (newer_slot comment), so never fail with a valid
  allocator.
- Thin: `list_reset` (`list/thin.rs:1402`) begins a new recording
  (`Front::begin`), abandoning an unsubmitted previous one; the first word of
  the stream is `RESET(pipeline)`.

### 4.4 Draws and dispatches (record)

| Slot | C signature |
|---|---|
| 12 | `void DrawInstanced(This, UINT vertices, UINT instances, UINT first_vertex, UINT first_instance)` |
| 13 | `void DrawIndexedInstanced(This, UINT indices, UINT instances, UINT first_index, INT base_vertex, UINT first_instance)` |
| 14 | `void Dispatch(This, UINT x, UINT y, UINT z)` |
| 78/80 | `void DispatchX(This, UINT x, UINT y, UINT z, UINT flags)` |
| 127/129 | `void DispatchMesh(This, UINT x, UINT y, UINT z)` |
| 98/100 | `void DispatchMeshX(This, UINT x, UINT64 flags, UINT64 indirect_args, UINT64 payload)` |

Quirks:
- **DispatchX flag `0x20` = THREAD_DIMENSIONS** (`draw.rs:7027-7031`): x/y/z
  are *threads*, not groups; groups = ceil(threads / group size), and the
  program is told the thread count (a user-data word). "Taken for groups, a
  rehydration stage of the structure builder ran up to 64 times its threads
  and stored over the structures after its own". Other flag bits ignored.
  (`MUD_THREAD_DIMENSIONS=0` reverts.)
- DispatchMesh: "the title's mesh programs take `x` groups only"; y*z != 1
  logged.
- DispatchMeshX: `indirect != 0` -> **dropped** ("make them ExecuteIndirect
  when the title uses them"); flags and payload ignored.
- Before a dispatch the compute-queue router may cut (`drawing_next`).
- Draws/dispatches are counted per frame only in a diagnostics build or with
  `MUD_QUIET_COUNTERS=0` (uncounted by default since 2026-12-10).

### 4.5 Copies

- **CopyBufferRegion (15)** `void (This, ID3D12Resource* dst, UINT64 dst_off, ID3D12Resource* src, UINT64 src_off, UINT64 len)`.
  Title buffers are host (CPU) memory in the old engine; range-checked
  (`buffer_range`, out of range -> warn, skip); copy placed on the card at its
  position if possible (`place_copy`), else **deferred** to after the list
  runs (`defer_copy`). Old note: "Buffer to buffer: both are host memory,
  copied at submission."
- **CopyResource (17)** `void (This, dst, src)`; **CopyResourceX (84/86)**
  `void (This, dst, src, UINT flags)` (flags ignored). Record. Textures:
  host CopyResource with COPY_DEST/COPY_SOURCE transitions. Quirks: two title
  textures over the same memory share one host texture -> the copy (and its
  two state changes) is skipped ("CopyResource with its destination in the
  COPY_SOURCE state", run 205); a stand-in-format target vs a title-format
  texture -> skipped; a source the title CPU-wrote is uploaded first. Buffers:
  `min(size)` bytes as a buffer copy.
- **CopyTextureRegion (16)** `void (This, const CopyLocation* dst, UINT x, UINT y, UINT z, const CopyLocation* src, const D3D12_BOX* box)`;
  **CopyTextureRegionX (83/85)** same + trailing `UINT flags` (ignored).
  `CopyLocation` = `D3D12_TEXTURE_COPY_LOCATION`, 48 bytes, asserted
  (`list.rs:1202-1210`, `list.rs:1406`):
  ```c
  struct CopyLocation {           // 48 bytes
      ID3D12Resource *resource;   // +0x00
      uint32_t kind;              // +0x08 0 = subresource index, 1 = placed footprint
      uint32_t pad;               // +0x0C
      union {                     // +0x10
          uint32_t subresource;   // kind 0 (old code reads footprint.offset as u32)
          struct PlacedFootprint {// kind 1, 32 bytes (resource.rs:688-697)
              uint64_t offset;    // +0x10
              uint32_t format, width, height, depth, row_pitch; // +0x18..+0x28
          } footprint;
      };
  };
  // D3D12_BOX: u32 left, top, front, right, bottom, back (24 bytes); may be null.
  ```
  Paths: buffer->texture (src kind 1): staged through an upload buffer filled
  at submission. Texture->texture: record. **Texture->buffer (read back)**
  (`read_back`, `list.rs:1430`): only texture subresource -> placed footprint
  at corner (0,0,0); copied into a pooled host read-back buffer, then
  **deferred** copy into the title buffer row by row after the list runs.
  "The title reads two tiny float targets back every frame (5x1 and 1x1
  RGBA32F, 80 and 16 bytes: run 90), and read a buffer nobody wrote." This is
  state the title polls. Also: first copy into a texture the title had not
  written on the host zero-fills the rest (`MUD_COPY_OVER_TITLE`, default 2)
  ("blocks of other textures' bytes ... over a character's face").
- **ResolveSubresource (19)** `void (This, dst, UINT dst_sub, src, UINT src_sub, DXGI_FORMAT format)`.
  Record. Quirk: "The console clips a larger source to the destination": if
  sizes differ, uses `ResolveSubresourceRegion` with rect min(w,h), AVERAGE.
  Stand-in targets resolve in the destination's own format.
- **CopyMemoryToMemoryX (60/62)** `void (This, UINT64 dst_va, UINT64 src_va, UINT64 size, UINT flags)`.
  GPU VAs are title memory (CPU addresses in the old engine). Placed on the
  card if possible, else **deferred** memcpy after the list runs (only if
  both ranges are committed). Zero address -> ignored. flags ignored.

### 4.6 Fixed-function state (record / kept in draw state)

| Slot | C signature | Notes |
|---|---|---|
| 20 | `void (This, UINT topology)` | D3D_PRIMITIVE_TOPOLOGY |
| 21 | `void (This, UINT count, const D3D12_VIEWPORT*)` | 24-byte viewports (6 floats); null/0 = none. Kept for replay after a cut |
| 22 | `void (This, UINT count, const RECT*)` | 16-byte rects |
| 23 | `void (This, const float[4])` | null allowed |
| 24 | `void (This, UINT ref)` | |
| 68/70 | `void (This, float min, float max)` | OMSetDepthBounds |
| 25 | `void (This, ID3D12PipelineState*)` | also `pipeline::bound` |
| 33, 34 | `void (This, ID3D12RootSignature*)` | **ignored**: "ours come with the pipeline" |
| 73/75 | `void (This, ...)` | pixel shader depth order hint, ignored |
| 124/126 | `void (This, UINT base_rate, const UINT combiners[2])` | RSSetShadingRate: **counted only** (rates 0x0,0x1,0x4,0x5,0x6,0x9,0xa, non-pass-through combiners); every draw full rate |
| 99/101 | `UINT64 (This, UINT64 feature, UINT64 value)` | DriverHintX: returns **0** |

### 4.7 Root arguments and bindings (kept in draw state, applied at draws)

| Slot | C signature |
|---|---|
| 32 | `void SetDescriptorHeaps(This, UINT count, ID3D12DescriptorHeap* const*)` |
| 35 / 36 | `void Set{Compute,Graphics}RootDescriptorTable(This, UINT root_index, UINT64 gpu_handle)` |
| 37 / 38 | `void Set{C,G}Root32BitConstant(This, UINT root_index, UINT value, UINT dest_offset)` |
| 39 / 40 | `void Set{C,G}Root32BitConstants(This, UINT root_index, UINT count, const UINT* values, UINT dest_offset)` |
| 41/43/45 | `void SetComputeRoot{CBV,SRV,UAV}(This, UINT root_index, UINT64 gpu_va)` (one fn for all three) |
| 42/44/46 | `void SetGraphicsRoot{CBV,SRV,UAV}(This, UINT root_index, UINT64 gpu_va)` |
| 47 | `void IASetIndexBuffer(This, const IndexView*)` — `{u64 address; u32 size; u32 format}` 16 bytes (`draw.rs:148`); null = unbind |
| 48 | `void IASetVertexBuffers(This, UINT start, UINT count, const VertexView*)` — `{u64 address; u32 size; u32 stride}` 16 bytes (`draw.rs:140`); **null views = clear `count` slots from `start`** |
| 50 | `void OMSetRenderTargets(This, UINT count, const UINT64* rtv_handles, BOOL single_range, const UINT64* dsv_handle)` |

OMSetRenderTargets quirk (`list.rs:2135-2154`): with `single_range`, handle i
= `handles[0] + 128*i` — the console's **RTV descriptor size is 128 bytes**.
Null `dsv_handle` = no depth. Handles are CPU addresses of descriptor records
in the title's heaps; thin mode copies the records at call time because "slots
may be written again right after" (`list/thin.rs:1378-1390`), max 8 RTs.

The root header shadows at List+0x140/+0x340 are the title's own; the engine
does not read them.

### 4.8 Clears (record)

- **ClearDepthStencilView (51)** `void (This, UINT64 dsv_handle, UINT flags, float depth, UINT8 stencil, UINT rect_count, const RECT*)`;
  flags 1 depth, 2 stencil (masked `& 3`). Transitions to DEPTH_WRITE.
- **ClearRenderTargetView (52)** `void (This, UINT64 rtv_handle, const float color[4], UINT rect_count, const RECT*)`.
  Transitions to RENDER_TARGET. Null color -> ignored.
- Unknown handle (no descriptor record) -> silently ignored.

### 4.9 ResourceBarrier, legacy (26) `UINT (This, UINT count, const Barrier*)` — list.rs:974

**Returns a `UINT`** — "Returns the console's barrier 'actions' (none)":
always **0**. `Barrier` = `D3D12_RESOURCE_BARRIER`, 32 bytes (asserted,
`list.rs:894-905`):
```c
struct Barrier {            // 32 bytes
    uint32_t type;          // +0x00  0 transition, 1 aliasing, 2 UAV
    uint32_t flags;         // +0x04  1 = BEGIN_ONLY (split first half: skipped), 2 = END_ONLY
    void    *first;         // +0x08  transition/UAV: resource; aliasing: before
    uint64_t second;        // +0x10  transition: subresource (low 32) | StateBefore (high 32); aliasing: after
    uint64_t last;          // +0x18  transition: StateAfter (low 32)
};
```
Old behaviour: transitions are re-derived from the host list's own tracked
state ("whole resources ... subresources are not told apart"); aliasing maps
to host resources; UAV on a depth texture goes to its colour twin. Any barrier
naming a title *buffer* adds a global UAV barrier. Closes the indirect-argument
clamp batch (`state.synced`).

### 4.10 Barrier groups, enhanced (newer slot 146, 0x490) `void (This, UINT group_count, const Group*)` — list.rs:2590

Layout = PC `ID3D12GraphicsCommandList7::Barrier`, value for value
(`list/groups.rs:1-16`, `:151-196`):
```c
struct Group  { uint32_t type /*0 global,1 texture,2 buffer*/; uint32_t count; const void *barriers; }; // 16 B
struct Scopes { uint32_t sync_before, sync_after, access_before, access_after; };                      // 16 B = global barrier
struct TextureBarrier { Scopes s; uint32_t layout_before, layout_after; ID3D12Resource *res;           // 64 B
                        uint32_t first_mip, mips, first_slice, slices, first_plane, planes; uint32_t flags; };
struct BufferBarrier  { Scopes s; ID3D12Resource *res; uint64_t offset; uint64_t size; };              // 40 B
```
Title builds buffer barriers at title+0x95e0 (offset 0, size `u64::MAX`),
texture at +0x99f0, global at +0x36550 (merged when consecutive). At most 256
groups / 1024 barriers per kind per call; reader caps at 16384.
Old default (`MUD_PRECISE_BARRIERS` off): every call with count > 0 = one
global UAV barrier ("a full drain ... some 750 a frame"). With the switch:
nothing / one enhanced global barrier / per-texture UAV barriers / drain
(`precise`, `list.rs:2687`). Layout changes are never applied (the host tracks
states with legacy transitions). Also feeds `MUD_ALIAS_SHARE` pool textures.

### 4.11 Pipeline syncs (129/130 -> 131/132) `void (This, UINT flags, UINT control, UINT64 address, UINT64 size)` — list.rs:1890

Both slots (top / bottom of pipe) share one function. Flags =
`D3D12XBOX_SYNC_FLAGS` (`list/syncs.rs`): cache bits `0xdfbf`, `PFP_SYNC_ME
0x40`, `IDLE 0x80000000`; control parser bits `0xA1000000`. Title's logged
shapes: `0x100000`, `0x700000` (partial flushes -> **full UAV barrier**),
`0xc280`, `0xc380` (cache only -> **nothing**), `0xc3c0` (cache + PFP_SYNC_ME
-> no wait but closes the indirect-argument clamp batch). `address/size`
unused.

### 4.12 Queries

- **BeginQuery/EndQuery (28/29)** `void (This, ID3D12QueryHeap*, UINT type, UINT index)`: counted only.
- **ResolveQueryData (30)** `void (This, ID3D12QueryHeap*, UINT type, UINT first, UINT count, ID3D12Resource* dst, UINT64 dst_offset)`.
  No query runs; plausible answers are written to the title's buffer at
  `dst_offset + i*stride` (`first` not used for placement):

  | type | stride | value written |
  |---|---|---|
  | 0 occlusion | 8 | `1<<20` ("a million samples passed") |
  | 1 binary occlusion | 8 | 1 |
  | 2 timestamp | 8 | GPU timestamp (100 MHz ticks since process start) when the list has run |
  | 3 pipeline statistics | 88 | zeros |
  | other | 16 | zeros |

  Non-timestamp answers are written **immediately at record time AND again
  (deferred) after the list runs** (`MUD_QUERY_EARLY`, on): "a title that
  reads its results a frame or two later (light coronas and glows faded by how
  much of them passed the depth test) can read the slot before the card
  behind it has got there". Bounds-checked with overflow check (test
  `resolve_queries_rejects_overflowing_offset`). **Title-polled state.**

### 4.13 ExecuteIndirect (59 -> 61) `void (This, ID3D12CommandSignature*, UINT max_count, ID3D12Resource* args, UINT64 args_offset, ID3D12Resource* count_buf, UINT64 count_offset)` — list.rs:2289

"The title's signatures (title+0x2479466) hold one argument each: draw
(stride 16), indexed draw (20), dispatch (12), mesh dispatch (12), and the
console's single-pass dispatch, type 105 (stride 12: the three group counts;
its flags live in the signature, the title passes none), run as a plain
dispatch." Recorded through host ExecuteIndirect with argument clamping.
Signatures that change root arguments are dropped (logged once per
signature). Count buffer may be null.

### 4.14 Bottom-of-pipe writes (69/70 -> 71/72) — list.rs:2779-2796

```c
void WriteBop32(This, UINT64 address, UINT32 value, UINT flush, UINT flags);
void WriteBop64(This, UINT64 address, UINT64 value, UINT flush, UINT flags);
```
`flags` = `D3D12XBOX_WRITE_VALUE_BOP_FLAGS`: **1 = write GPU timestamp
instead of value, 2 = write system timestamp (QPC)**, else the value; same in
both widths (32-bit keeps the low half; `MUD_WRITE32_TIMESTAMPS`, on).
`flush` ignored. **Deferred**: the store happens when the list has run ("done
when the list has run, as the GPU would"); null address ignored; with no host
GPU, written immediately. **Title-polled state**: these are the values other
queues' waits (4.15) and the title's CPU wait for ("the compute list that
builds the depth pyramid waits for one"). Option `MUD_CUT_WRITES=1` (off) cuts
the host list right after each such write so it lands at its true position.

### 4.15 Waits for memory values (71/72 -> 73/74) — list.rs:2552-2581

```c
void WaitValue32(This, UINT64 address, UINT comparison, UINT32 reference, UINT32 mask, UINT flags);
void WaitValue64(This, UINT64 address, UINT comparison, UINT64 reference);  // a 4th flags arg, if passed, is not read
```
Semantics: commands after the wait run once `(*address [& mask]) OP
reference` holds. Comparison codes = D3D12_COMPARISON_FUNC: 1 never, 2 less,
3 equal, 4 less-equal, 5 greater, 6 not-equal, 7 greater-equal, anything else
(8) always; value is the memory side (`ValueWait::holds_for`, list.rs:2440).
Quirks: **mask 0 is taken as all 32 bits** ("a caller built against a
layout without the mask would pass its flags (usually 0) there");
unmapped memory or address 0 counts as met. This is how the title orders work
between its five queues ("the compute queue's lighting passes wait for a value
the graphics queue's depth pass writes at the bottom of the pipe; run at once,
they read a cleared depth buffer and nothing was lit").
Old implementation (default `MUD_CUT_WAITS` on): the host list is **cut** at
the wait (`cut`, list.rs:363): recording so far closed into a `Part`, a fresh
host list continues with draw state replayed; a wait before any work joins
the `gate` of the current part. Off: the wait is stored in global
`VALUE_WAITS` and holds the whole list at submission.

### 4.16 AllocateFromCommandAllocatorX (newer slot 148, 0x4a0) `void* (This, UINT32 size, UINT32 alignment)` — list.rs:1966

Returns memory "the list owns until it is reset, which the CPU writes and the
GPU reads at the same address; null on failure. The title's BVH builder puts
its instance descriptions there". Both args 32-bit: "the upper halves of
their registers are not the caller's to set, so they are not read" (tested
with garbage upper halves). Alignment = max(alignment, 16), must be a power of
two else null. **Immediate**; the pointer must be (a) CPU-writable now, (b)
GPU-readable at the same VA, (c) alive until the list's submission has run
(old: the block moves with the detached host list and is freed at recycle;
dropped at Reset if never submitted). Thin: same, block handed through the
`UPLOAD` op; returns null if the recording is closed.

### 4.17 Newer slot 142 (0x470) `void (This, UINT64)` — ignored

"called from the title's state flush with its result unused. shortcut: 0x470's
purpose is unknown".

---

## 5. Lifetime

### 5.1 Creation (device slots, `device.rs:429-463`)

- `CreateCommandAllocator` device slot 9 (0x48): `HRESULT (This dev, UINT type, REFIID, void** out)` -> `create_allocator` list.rs:689.
- `CreateCommandList` device slot 12 (0x60): `HRESULT (dev, UINT node_mask, UINT type, ID3D12CommandAllocator*, ID3D12PipelineState* initial, REFIID, void** out)` -> `create_list` list.rs:703.
- `CreateCommandListX` device slot 73 (0x248): `HRESULT (dev, const ListDesc*, alloc, initial, REFIID, void**)` -> `create_list_x` list.rs:726; null desc -> `E_INVALIDARG`.
- Both -> `new_list` (list.rs:744): null allocator -> `E_INVALIDARG`. **Lists
  start open** ("as in D3D12"), with `initial` bound as if after a reset. The
  table is chosen (2.3), a host list is created and opened. `hand_out`
  (object.rs:116): unknown IID -> `E_NOINTERFACE`; **null `out` -> `S_FALSE`**
  ("asked only whether creation would succeed"); else refcount 1, `S_OK`.

### 5.2 Recording

The title records from one thread per list at a time. Every inline command
falls back to a vtable call (1.3). Old engine executes each call against the
host list immediately (records); deferred CPU work (BOP writes, query answers,
buffer copies, read-back copies, CopyMemory) is queued on the host list.

### 5.3 Close -> submission (queue, `queue.rs`)

- Queue `ExecuteCommandLists` slot 10 (0x50) in both queue layouts:
  `void (This q, UINT count, ID3D12CommandList* const* lists)` (`queue.rs:658`).
- `ExecuteCommandListsX` slot 33 (0x108), newer 35 (0x118):
  `void (q, UINT count, lists, UINT64 frame_token, UINT flags)` -> same as
  plain ("frames are paced elsewhere").
- On submit the host side is **detached** from the title list (`detach`,
  list.rs:645; `detach_parts`, list.rs:480): host list, upload blocks and draw
  state move into a `Detached` owned by the queue; the title list gets a fresh
  *closed* host list, because the title may Reset and re-record before the
  GPU has run it. Lists cut at waits submit part by part: the queue stands at
  each part's waits, then runs it (`submit_cut`, queue.rs:133). A list named
  twice in one submission runs again only if it has one part.
- After the GPU work completes: BOP writes/deferred copies are applied,
  descriptor-table slots released, and host lists recycled into an idle pool
  (512 lists / 256 MiB, `IDLE_MOST`, list.rs:262; `MUD_LIST_POOL`).

### 5.4 Reset / reuse

Reset requires the previous submission to be done from the title's point of
view only; the old engine never waits in Reset because detaching already
separated the running copy. `MUD_LIST_REUSE` (list.rs:298): a recycled host
list untouched since is not reset again. Note the doc comment says "off
unless set" but the code is **on unless `=0`** (changed 2026-12-07, line 301).

### 5.5 Release

Refcount to 0 frees the struct (title memory part included). Recording
abandoned if unsubmitted (thin).

---

## 6. Thin mode (`MUD_THIN=1`, list/thin.rs) — record-only front

Why (`list/thin.rs:4-19`): "the title makes 45,000 to 60,000 list calls a
frame. Each was translated inside the call, 3.5 us of it, 160 to 190 ms of
processor time a frame on the title's five recording threads". In thin mode
the title's list has **no host list**; each call appends `op | len<<16` and
its argument words (plus copies of pointed-to data) to a `u64` stream
(`Front::put`/`put_with`). Every 1024 words the stream goes to translator
threads (`MUD_THIN_THREADS`, default 8) that replay it, in order, through the
executing functions on a private "back" list.

- `MINE` (`list/thin.rs:1747-1798`) replaces 50 slots (all record calls,
  Close, Reset, ResetX); newer adds 146/148. Not replaced (run as executing,
  which are no-ops or immediate without a host list): QueryInterface,
  AddRef, Release, object methods, GetType, Begin/EndQuery (28/29),
  root-signature setters (33/34), 73, DriverHintX (99), RSSetShadingRate
  (124), newer 142.
- What is copied at call time (D3D12 "reads at the call"): viewports,
  scissors, blend factor, heaps array, constants, index/vertex views, RTV/DSV
  **records** (not handles), clear colour and rects, copy locations and box,
  legacy barriers, barrier groups (only with `MUD_PRECISE_BARRIERS` or
  `MUD_ALIAS_SHARE`; otherwise only the count is kept and the translator
  drains). What is read later (must stay valid until the list runs, as on
  console): descriptor heaps' contents, root constants in memory, upload
  memory, indirect arguments, objects.
- Dropped at call: `ClearRTV` with null handle/colour, `ClearDSV` with null
  handle, `CopyTextureRegion` with a null location.
- Submission (`thin::submitted`, list/thin.rs:963) closes each front, marks it
  submitted and enqueues it urgently; the submission line (`queue/behind.rs`)
  waits for translation before giving the back lists to the card.
- Bake pipelines (`MUD_THIN_BAKE`, default 2): from a bake-pipeline bind on,
  calls are translated at the call, after all earlier handed-over streams.

---

## 7. Command allocator

Table `ALLOCATOR_FUNCTIONS: Table<24>` (`list.rs:1863-1872`), comment
"IUnknown 3, object 4, device child 1, allocator 2". Same slots in both
layouts (no newer shift).

| Slot | Off | Method | Old fn | Contract |
|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | `allocator_query` list.rs:814 | IUnknown, `ID3D12CommandAllocator 6102dee4-af59-4b09-b999-b44d73f09b24`, Pageable `63ee58fb-...`, DeviceChild, Object |
| 1 | 0x08 | AddRef | object.rs:69 | |
| 2 | 0x10 | Release | `allocator_release` list.rs:818 | frees at 0 |
| 3/4 | 0x18/0x20 | Get/SetPrivateData | object.rs | |
| 5 | 0x28 | SetPrivateDataInterface | unfilled | E_NOTIMPL |
| 6 | 0x30 | SetName | object.rs:225 | |
| 7 | 0x38 | GetDevice | object.rs:240 | |
| 8 | 0x40 | Reset `HRESULT (This)` | `allocator_reset` list.rs:822 | `S_OK`, no-op: "Nothing is recorded, so there is nothing to free" |
| 9 | 0x48 | console allocation callback | `object::ignore` object.rs:349 | any args, `S_OK` |
| 10-23 | | | unfilled | E_NOTIMPL |

Semantics: the allocator owns no memory in the old engine; command memory and
`AllocateFromCommandAllocatorX` memory belong to the *list* (and travel with
its submission). The allocator is only checked for non-null at list creation
and Reset. `kind` is stored (+0x10) but not validated against the list's.

---

## 8. State the title depends on (summary)

| Source | What the title reads back | When it must be there |
|---|---|---|
| List +0x18..+0x3F | zeros (put/limits) | always |
| List +0x140..+0x963 | its own writes preserved | always |
| GetType | creation type | always |
| ResourceBarrier return | 0 | at call |
| DriverHintX return | 0 | at call |
| AllocateFromCommandAllocatorX | valid CPU/GPU pointer | at call, until submission ran |
| BOP writes 32/64 | value or timestamp at address | after the list (part) ran; other queues' waits and CPU polls use them |
| ResolveQueryData | answers in buffer | non-timestamp: at record time and after run; timestamps after run |
| CopyTextureRegion tex->buffer | read-back bytes in title buffer | after the list ran |
| Waits | ordering across queues | at submission |
| ResetX | must succeed (title asserts) | at call |

---

## 9. Gaps and oddities recorded in the old source

- Newer slots 59/60 (0x1d8/0x1e0): unknown methods, unfilled.
- Old slot 126 / newer 128 (0x400): a second shading-rate call the title makes
  (named in the newer_slot comment), unfilled -> E_NOTIMPL stub.
- Newer 142 (0x470): purpose unknown, ignored.
- Indirect mesh dispatches (DispatchMeshX with `indirect != 0`) dropped.
- ExecuteIndirect signatures that change root arguments dropped.
- Queries never measured; occlusion always "visible".
- Legacy transitions ignore subresources; split-barrier first halves skipped.
- Layout of the newer pad past 0x560 is unknown (0x400 bytes reserved).
- `NEWER` detection relies only on the device being created as
  `ID3D12Device11`.
- `MUD_LIST_REUSE` comment/code mismatch (5.4).
