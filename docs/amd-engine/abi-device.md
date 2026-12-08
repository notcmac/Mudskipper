# Title interface spec: device and device children

The build spec for the new engine's `abi/` layer (`crates/mudskipper-amd`). It writes
down, slot by slot, what the old engine (`crates/mudskipper-gpu`) implements for the
D3D12.X objects the title calls through vtables: the **device** and the objects it
makes (**resource**, **heap**, **descriptor heap**, **pipeline**, **root signature**,
**query heap**, **command signature**), plus the creation entry points the device
table points at in other files (queue, allocator, list, fence, frame pacing).

Everything here was read from source only (old engine at the state of 2026-12-08). Line
numbers are `crates/mudskipper-gpu/src/<file>:<line>` of the function definition.
Quotes in "Old comment" cells are the old code's own words, shortened. Where the old
code says something was inferred from the title's calls, that is the "found by
experiment" evidence; anything this document adds on top is marked **[spec note]**.

Command list and command queue *tables* are out of scope (separate spec); only their
creation and the layout facts the device side decides are given here.

---

## 0. Conventions every object shares

### 0.1 Calling convention

- All methods are `extern "system"` (Win64: RCX, RDX, R8, R9, then stack). `this` is
  the first argument **except** for the three device methods that return a struct
  through a hidden pointer (0xc8, 0xd0, 0x360), whose old declarations put the hidden
  pointer **first and `this` second**, and return the hidden pointer (see 1.4).
- `HRESULT` is `i32`. Values used: `S_OK 0`, `S_FALSE 1`, `E_NOTIMPL 0x80004001`,
  `E_NOINTERFACE 0x80004002`, `E_POINTER 0x80004003`, `E_INVALIDARG 0x80070057`,
  `E_OUTOFMEMORY 0x8007000E`, `DXGI NOT_FOUND 0x887A0002`, `MORE_DATA 0x887A0003`,
  `D3D unsupported feature level 0x887A0004` (`object.rs:10-21`, `device.rs:20`).
- `Iid` is 16 bytes in GUID memory order (`object.rs:23-32`).

### 0.2 Object header (every object) — `object.rs:42-48`

```c
struct Object {            // 16 bytes, at offset 0 of every object
    void **functions;      // +0x00  vtable
    uint32_t bits;         // +0x08  "Device index (bits 0-2) and bookkeeping bits; all zero"
    uint32_t refs;         // +0x0C  reference count (atomic)
};
```

Object-specific fields start at **+0x10**. Fields the title's inlined code reads there
(the only offsets the title is known to touch directly):

| Object | Offset | Field | Rule | Source |
|---|---|---|---|---|
| Device | +0x18 | `out_of_line[0]` (u32, byte 0 tested) | must be **non-zero**: "calls the title would otherwise inline come to the table" | `device.rs:103-112`, test `device.rs:497-499` |
| Device | +0x10 | `null_constant_buffer` u64 | "GPU address of a null constant buffer; none yet" (0) | `device.rs:106-107` |
| Device | size | `0x58` total | `assert!(size_of::<Device>() == 0x58)` | `device.rs:112` |
| Pipeline | +0x10 | `packet: [u32; 8]` (32 bytes) | stays zero: "titles only copy it inline, which our null command-list limits keep from running" | `pipeline.rs:15-17`, `596-612` (`offset_of!(Pipeline, packet) == 0x10`) |
| Queue | +0x10 | `kind` u32 (list type) | "The title reads the list type right after the header" | `queue.rs:34-45` (`offset_of!(Queue, kind) == 0x10`) |
| List | +0x10 / +0x18 | `kind`; `put: [u64; 5]` (put pointer, plain/draw/API/unbiased-API limits) | all zero "so every inline check fails"; `pipeline_shadow` ends at +0x560; newer titles write +0x544..+0x564 and test +0x548, so 1 KiB `newer` reserve follows | `list.rs:101-149` |
| Fence | GPU VA | `value` u64 | the address `GetGPUVirtualAddress` (fence 0x60) returns must hold the live value: "Titles also read it straight from memory" | `fence.rs:31-40`, `159-162`, test `208-211` |

### 0.3 Shared slots (IUnknown, ID3D12Object, ID3D12DeviceChild)

Every table is built as `d3d12_object(missing_table::<KIND, N>())` and then filled
(`object.rs:217-222`, `360-380`):

| Slot | Off | Method | Old function | Signature | Behaviour |
|---|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | per kind (`*_query`) | `HRESULT (This, const Iid*, This* out)` | `out` null → `E_POINTER`. Known iid (kind's list, or IUnknown) → AddRef, `*out = this`, `S_OK`. Unknown → `*out = NULL`, `E_NOINTERFACE`, logged. Null iid tolerated (→ `E_NOINTERFACE`). `object.rs:83-111` |
| 1 | 0x08 | AddRef | `object::add_ref` `object.rs:69` | `u32 (This)` | atomic +1, returns new count |
| 2 | 0x10 | Release | static objects: `object::release` `object.rs:74` (saturates at 0, never frees); boxed objects: `release_boxed::<T>` `object.rs:134` | `u32 (This)` | returns remaining count; at 0 the object's private data is removed, then it is dropped |
| 3 | 0x18 | GetPrivateData | `get_private_data` `object.rs:165` | `HRESULT (This, const Iid*, u32* size, void* data)` | not found → `*size=0`, `NOT_FOUND`; `data` null → size only, `S_OK`; too small → `*size=len`, `MORE_DATA` |
| 4 | 0x20 | SetPrivateData | `set_private_data` `object.rs:194` | `HRESULT (This, const Iid*, u32 size, const void* data)` | null data removes the entry |
| 5 | 0x28 | SetPrivateDataInterface | **missing** | — | logs, `E_NOTIMPL` |
| 6 | 0x30 | SetName | `set_name` `object.rs:225` | `HRESULT (This, const u16* name)` | name to the log, `S_OK` |
| 7 | 0x38 | GetDevice (device children) | `object::parent_device` `object.rs:240` | `HRESULT (This, const Iid*, This* out)` | answers with the device for any device iid (see 1.1), else `E_NOINTERFACE` |

**Missing slots** (`object.rs:303-313`): every unfilled slot points at a stub that logs
the object kind, the slot byte offset and the caller's module offset once, and returns
`E_NOTIMPL` in RAX. "Wrong for a slot that returns a value instead of an HRESULT."
Tables are deliberately longer than the known interface (device 160, list 160, queue
44, others 24/32) "so that a method a newer title adds logs instead of jumping into
whatever follows the table".

**Creation helper `hand_out`** (`object.rs:116-131`), used by every `Create*` below:
iid not in the kind's list → `*out = NULL`, `E_NOINTERFACE` (object dropped);
`out == NULL` → `S_FALSE` ("Asked only whether creation would succeed", object
dropped); else refcount 1, `*out = object`, `S_OK`. Argument validation in each
`Create*` happens **before** this (query heap test: a null description with null `out`
gives `E_INVALIDARG`, not `S_FALSE`, `query.rs:87-97`).

### 0.4 Interface ids

| Kind | IIDs answered (plus IUnknown `00000000-0000-0000-c000-000000000046`) | Source |
|---|---|---|
| Pageable/DeviceChild/Object (every child) | `63ee58fb-1268-4835-86da-f008ce62f0d6`, `905db94b-a00c-4140-9df5-2b64ca9ea357`, `c4fec28f-7966-4e95-9f94-f431cb56c3b8` | `resource.rs:20-39` |
| Device | `189819f1-1db6-4b57-be54-1821339b85f7` (ID3D12Device, also exported as data `IID_ID3D12Device`) and levels Device1..8 + Device11: `77acce80-638e-4e65-8895-c1f23386863e`, `30baa41e-b15b-475c-a0bb-1af5c5b64328`, `81dadc15-2bad-4392-93c5-101345c4aa98`, `e865df17-a9ee-46f9-a463-3098315aa2e5`, `8b4f173b-2fea-4b80-8f58-4307191ab95d`, `c70b221b-40e4-4a17-89af-025a0727a6dc`, `5c014b53-68a1-4b9b-8bd1-dd6046b9358b`, `728f1fa2-ea11-4a9f-9b52-9b42a484d5c9`, `5405c344-d457-444e-b4dd-2366e45aee39` (Device11) | `device.rs:24-89` |
| DXGI device (from device QI) | `54ec77fa-1377-44e6-8c32-88fd5f44c84c`, `77db970f-6276-48ba-ba28-070143b4392c`, `05008617-fbfd-4051-a790-144884b4f6a9` | `dxgi.rs:12-31` |
| Heap | `6b3b2502-6e51-45b3-90ee-9884265e8df3` + pageable | `resource.rs:40-50` |
| Resource | `696442be-a72e-4059-bc79-5b5c98040fad` + pageable | `resource.rs:51-61` |
| Descriptor heap | `8efb471d-616c-4f49-90f7-127bb763fa51` + pageable | `descriptor.rs:16-26` |
| Pipeline state | `765a30f3-f624-4c6f-a828-ace948622445` + pageable | `pipeline.rs:27-37` |
| Query heap | `0d9658ae-ed45-469e-a61d-970ec583cab4` + pageable | `query.rs:8-18` |
| Command signature | `c36a797c-ec80-4f0a-8985-a7b2475082d1` + pageable | `signature.rs:10-20` |
| Fence | `0a753dcf-c4d8-4b91-adf6-be5a60d95a76`, Fence1 `433685fe-e22b-4ca0-a8db-b5b4f4dd0e4a` + pageable | `fence.rs:12-29` |
| Queue | `0ec870a6-5d7e-4c22-8cfc-5baae07616ed` + pageable | `queue.rs:13-23` |
| Allocator | `6102dee4-af59-4b09-b999-b44d73f09b24` + pageable | `list.rs:26-36` |
| List | 8 list iids (List..List6; the console's own List5/List6 `8754318e…`, `55050859…`, `c3827890…`) + two pageable | `list.rs:38-93` |
| Root signature | see `crates/mudskipper-amd/src/root.rs` (already copied) | |

---

## 1. DEVICE

### 1.1 Creation and module exports

Exports bound by `mudskipper-hle/src/modules/d3d12x.rs` (old: `:139-165`, new:
`:177-193`): `D3D12ConfigureVirtualMemoryX`, `D3D12XboxCreateDevice`,
`D3D12SerializeRootSignature`, `D3D12SerializeVersionedRootSignature`,
`D3D12CreateRootSignatureDeserializer`, data export `IID_ID3D12Device`.

**Before** device creation the game side registers (`d3d12x.rs:14-27`):
`resource::use_allocator(XMemAlloc, XMemFree)`, `use_page_mapper(map_alias)`,
`use_many_page_mapper(map_aliases_later)`, and the host-failure handler. The allocator
types are `extern "system" fn(usize size, u64 attributes) -> *mut void` and
`extern "system" fn(*mut void, u64 attributes)` (`resource.rs:962-973`). Old comment:
"Committed resources get their memory from the title's general allocator, as on the
console, where titles hook it to place graphics memory themselves (the title places its
back buffers in a block of its own and checks they fill it)."

#### `D3D12XboxCreateDevice` — `device.rs:128` `create`

```c
HRESULT create(const void* adapter, const uint32_t* parameters, const Iid* iid, Device** out);
```

| | |
|---|---|
| Title passes | `adapter` (ignored), `parameters` (first u32 = interface version; the rest "ring and scratch sizes, features to leave out" ignored), the device iid (the title uses **ID3D12Device11**), out. |
| Checks | `parameters` or `iid` null → `E_INVALIDARG`. Version ≠ `0x00020004` only warns ("Both Minecraft (March 2022) and the title (April 2026) pass it"). iid not a device iid → `E_NOINTERFACE`. `out` null → `S_FALSE`. |
| Returns | the one static device (`static DEVICE`, "One device per process, as on the console"), AddRef'd, `S_OK`. |
| Side effect | iid == Device11 sets the process-wide **NEWER** flag (1.5). |

#### `D3D12ConfigureVirtualMemoryX` — `device.rs:200` `configure_virtual_memory`

```c
struct VirtualMemory {          // 0x20 bytes, assert device.rs:195
    uint32_t flags;             // +0x00 in
    uint32_t page_table_pages;  // +0x04 in  "GPU page table size in 4 MiB pages"
    uint32_t preserved_bytes;   // +0x08 in  "kept across title processes for the frame buffer"
    /* pad 4 */
    uint64_t lowest;            // +0x10 out
    uint64_t highest;           // +0x18 out
};
HRESULT configure_virtual_memory(VirtualMemory* config);
```

Called "before any graphics allocation". Null → `E_INVALIDARG`. Writes
`lowest/highest` = the process's min/max application address (`GetSystemInfo`):
"the range out is all of user space, since GPU addresses are CPU addresses".

### 1.2 GPU VA == CPU VA and memory origin rules (all kinds)

- Every GPU virtual address handed to the title (resource `GetGPUVirtualAddress`,
  descriptor heap GPU start, fence GPU address) **is the CPU address** of that memory.
  The title writes/reads it with the CPU and also passes it back as a GPU address.
- Committed resources: memory **must come from the registered title allocator**
  (XMemAlloc) with the attribute word below, zeroed, and go back through XMemFree with
  the same attributes (`resource.rs:1019-1080`). Only if no allocator was registered does
  the old code use its own `alloc_zeroed`.
- Heaps (`CreateHeap`) and non-placed descriptor heaps: old code uses **its own**
  zeroed allocation (`Memory::new`, `resource.rs:1049`), not XMemAlloc.
- Placed descriptor heaps and `0x428` resources and `0x230/0x238` placed views: the
  memory is the **title's own** (frame allocator, its own mapping).
- Diagnostics warn when a GPU address is above 40 bits: "The console's GPU addresses fit
  in 40 bits; its ray-tracing builder refuses others" (`resource.rs:4940-4953`). Placed
  view records also assume addresses below 1 TiB (`descriptor.rs:1231-1233`).
  **[spec note]** keep all title-visible graphics memory below 2^40.

Allocation attribute word for committed resources (`resource.rs:1004-1017`, marked
"shortcut: the console runtime's own choice of page size and memory type is not known;
this is the plausible one"):

```
attributes = (128 << 16)                       // graphics allocator id
           | pages << 14                       // 2 = 2 MiB pages if size >= 2 MiB, else 1 = 64 KiB
           | log2(alignment) << 24             // bits 24-28
           | memory << 29                      // 1 (write-combined) for heap kind 1 DEFAULT, else 3 (cacheable)
```

### 1.3 Device object table — `device.rs:424` `FUNCTIONS: Table<160>`

Layout comment (`device.rs:419-423`): "IUnknown 3, object methods 4, device methods 76
(0x18-0x290), then the methods ID3D12Device1 to ID3D12Device8 add, in order: 3, 1, 3,
6, 9, 1, 2, 9 (0x298-0x3a0, the console's own among them), then those of ID3D12Device9
to ID3D12Device11, whose console layout is unknown." So slots 7-43 are PC
`ID3D12Device` order, 44-82 are console additions to the base device, 83-116 the
Device1-8 groups (Device1 83-85, Device2 86, Device3 87-89, Device4 90-95, Device5
96-104, Device6 105, Device7 106-107, Device8 108-116), 117+ Device9-11.
**[spec note]** Console Device5 and Device8 groups are 9 methods each, against 8 and 5
on PC, so PC names past slot 96 are not reliable; names below are given only where the
old code or the PC order fixes them.

**Filled: 54 of 160.** Rows in slot order.

| Slot | Off | Method (PC / console name) | Old function, file:line | Signature (as old code declares) | Title passes / what is returned / side effects / quirks |
|---|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | `device::query_interface` `device.rs:172` | `HRESULT (This, const Iid*, This*)` | Device iids (base + 9 levels) → the device. **DXGI device iids → the DXGI device object** (`dxgi::device()`, separate static object whose own QI returns the D3D device for device iids, `dxgi.rs:102-107`). Else `E_NOINTERFACE`. **[spec note]** the new crate's QI (`mudskipper-amd/src/device.rs:154`) does not answer the DXGI iids yet. |
| 1 | 0x08 | AddRef | `object::add_ref` `object.rs:69` | `u32 (This)` | static device |
| 2 | 0x10 | Release | `object::release` `object.rs:74` | `u32 (This)` | never frees |
| 3 | 0x18 | GetPrivateData | `object.rs:165` | 0.3 | |
| 4 | 0x20 | SetPrivateData | `object.rs:194` | 0.3 | |
| 5 | 0x28 | SetPrivateDataInterface | **missing** | | |
| 6 | 0x30 | SetName | `object.rs:225` | 0.3 | |
| 7 | 0x38 | GetNodeCount | `device::node_count` `device.rs:232` | `u32 (This)` | returns 1 |
| 8 | 0x40 | CreateCommandQueue | `queue::create` `queue.rs:581` | `HRESULT (This, const QueueDesc*, const Iid*, This* out)` | 1.6.1 |
| 9 | 0x48 | CreateCommandAllocator | `list::create_allocator` `list.rs:689` | `HRESULT (This, u32 kind, const Iid*, This* out)` | 1.6.2 |
| 10 | 0x50 | CreateGraphicsPipelineState | `pipeline::create_graphics` `pipeline.rs:886` | `HRESULT (This, const GraphicsHead*, const Iid*, This* out)` | section 5 |
| 11 | 0x58 | CreateComputePipelineState | `pipeline::create_compute` `pipeline.rs:908` | `HRESULT (This, const ComputeHead*, const Iid*, This* out)` | section 5 |
| 12 | 0x60 | CreateCommandList | `list::create_list` `list.rs:703` | `HRESULT (This, u32 nodes, u32 kind, This allocator, This pipeline, const Iid*, This* out)` | 1.6.3 |
| 13 | 0x68 | CheckFeatureSupport | `device::check_feature_support` `device.rs:265` | `HRESULT (This, u32 feature, void* data, u32 size)` | 1.4.1 |
| 14 | 0x70 | CreateDescriptorHeap | `descriptor::create_heap` `descriptor.rs:2289` | `HRESULT (This, const HeapDesc*, const Iid*, This* out)` | section 4 |
| 15 | 0x78 | GetDescriptorHandleIncrementSize | `descriptor::increment_size` `descriptor.rs:1026` | `u32 (This, u32 kind)` | 32 / 16 / 128 / 128 / 16 for types 0-4; other → 0 |
| 16 | 0x80 | CreateRootSignature | `root::create` `root.rs:221` | `HRESULT (This, u32 nodes, const u8* blob, usize size, const Iid*, This* out)` | blob null or size 0 → `E_INVALIDARG`; blob copied. Section 6 |
| 17 | 0x88 | CreateConstantBufferView | `descriptor::create_cbv` `descriptor.rs:2126` | `void (This, const u32 desc[4], u64 handle)` | section 4.4 |
| 18 | 0x90 | CreateShaderResourceView | `descriptor::create_srv` `descriptor.rs:2134` | `void (This, This resource, const u32 desc[10], u64 handle)` | |
| 19 | 0x98 | CreateUnorderedAccessView | `descriptor::create_uav` `descriptor.rs:2144` | `void (This, This resource, This counter, const u32 desc[10], u64 handle)` | |
| 20 | 0xa0 | CreateRenderTargetView | `descriptor::create_rtv` `descriptor.rs:1097` | `void (This, This resource, const u32 desc[6], u64 handle)` | |
| 21 | 0xa8 | CreateDepthStencilView | `descriptor::create_dsv` `descriptor.rs:1119` | `void (This, This resource, const u32 desc[6], u64 handle)` | |
| 22 | 0xb0 | CreateSampler | `descriptor::create_sampler` `descriptor.rs:2181` | `void (This, const u32 desc[13], u64 handle)` | |
| 23 | 0xb8 | CopyDescriptors | `descriptor::copy` `descriptor.rs:2221` | `void (This, u32 dst_ranges, const u64* dst_starts, const u32* dst_sizes, u32 src_ranges, const u64* src_starts, const u32* src_sizes, u32 kind)` | 4.6 |
| 24 | 0xc0 | CopyDescriptorsSimple | `descriptor::copy_simple` `descriptor.rs:2195` | `void (This, u32 count, u64 dst, u64 src, u32 kind)` | 4.6 |
| 25 | 0xc8 | GetResourceAllocationInfo | `resource::allocation_info` `resource.rs:849` | `AllocationInfo* (AllocationInfo* out, This, u32 visible, u32 count, const ResourceDesc* descs)` — **hidden return pointer first** | 2.3 |
| 26 | 0xd0 | GetCustomHeapProperties | `resource::custom_heap_properties` `resource.rs:4907` | `HeapProperties* (HeapProperties* out, This, u32 nodes, u32 kind)` — **hidden return first** | 2.3 |
| 27 | 0xd8 | CreateCommittedResource | `resource::create_committed` `resource.rs:4408` | `HRESULT (This, const HeapProperties*, u32 heap_flags, const ResourceDesc*, u32 state, const void* clear, const Iid*, This* out)` | 2.4 |
| 28 | 0xe0 | CreateHeap | `resource::create_heap` `resource.rs:1089` | `HRESULT (This, const HeapDesc*, const Iid*, This* out)` | 3.2 |
| 29 | 0xe8 | CreatePlacedResource | `resource::create_placed` `resource.rs:4818` | `HRESULT (This, This heap, u64 offset, const ResourceDesc*, u32 state, const void* clear, const Iid*, This* out)` | 2.4 |
| 30 | 0xf0 | CreateReservedResource | **missing** | | the device test calls 0xf0 to prove a missing slot returns `E_NOTIMPL` (`device.rs:505-506`) |
| 31-35 | 0xf8-0x118 | CreateSharedHandle, OpenSharedHandle, OpenSharedHandleByName, MakeResident, Evict | **missing** | | |
| 36 | 0x120 | CreateFence | `fence::create` `fence.rs:47` | `HRESULT (This, u64 initial, u32 flags, const Iid*, This* out)` | 1.6.4 |
| 37 | 0x128 | GetDeviceRemovedReason | `device::removed_reason` `device.rs:408` | `HRESULT (This)` | host device's removed reason, else `S_OK`. Old comment: "the default answer, E_NOTIMPL, reads as a lost device" (VIctory 13185f5) — **must not be left missing**. |
| 38 | 0x130 | GetCopyableFootprints | `resource::copyable_footprints` `resource.rs:792` | `void (This, const ResourceDesc*, u32 first, u32 count, u64 base, PlacedFootprint* layouts, u32* rows, u64* row_sizes, u64* total)` | 2.3 |
| 39 | 0x138 | CreateQueryHeap | `query::create` `query.rs:35` | `HRESULT (This, const QueryDesc*, const Iid*, This* out)` | section 7 |
| 40 | 0x140 | SetStablePowerState | **missing** | | |
| 41 | 0x148 | CreateCommandSignature | `signature::create` `signature.rs:39` | `HRESULT (This, const SignatureDesc*, This root, const Iid*, This* out)` | section 8 |
| 42-43 | 0x150-0x158 | GetResourceTiling, GetAdapterLuid | **missing** | | |
| 44-47 | 0x160-0x178 | console | **missing** | | |
| 48 | 0x180 | CreateCommandQueueX | `queue::create_x` `queue.rs:619` | `HRESULT (This, const QueueDescX*, const Iid*, This* out)` | 1.6.1 |
| 49-54 | 0x188-0x1b0 | console | **missing** | | |
| 55 | 0x1b8 | console: derive a graphics pipeline variant from a base | **missing** | | Old comment (`device.rs:354-356`): the 0x1c8 background job "derives them from a base through 0x1b8, not implemented either". |
| 56 | 0x1c0 | console | **missing** | | |
| 57 | 0x1c8 | console: precompiled graphics pipeline | `device::unknown_pipeline::<0x1c8>` `device.rs:363` | `HRESULT (This, const u8* desc, const Iid*, This* out)` | 1.4.2. Writes `*out = NULL`, returns `E_NOTIMPL`. |
| 58-60 | 0x1d0-0x1e0 | console | **missing** | | |
| 61 | 0x1e8 | CreateSamplerX | `descriptor::create_sampler_x` `descriptor.rs:2188` | `void (This, const u32 desc[27], u64 handle)` | 4.4 |
| 62 | 0x1f0 | CreateComputePipelineStateX | `pipeline::create_compute_x` `pipeline.rs:931` | `HRESULT (This, const ComputeHead*, u32 extension_count, const u8* extensions, const Iid*, This* out)` | "the extensions (console shader settings) are ignored" |
| 63-66 | 0x1f8-0x210 | console | **missing** | | |
| 67 | 0x218 | console: precompiled compute pipeline (`vic_CreatePrecompiledComputePso`, title+0x2480050) | `device::unknown_pipeline::<0x218>` `device.rs:363` | `HRESULT (This, const u8* desc, const Iid*, This* out)` | 1.4.2 |
| 68 | 0x220 | console | **missing** | | |
| 69 | 0x228 | console: debug error filter | `object::ignore` `object.rs:349` | `HRESULT ()` (arguments ignored) | `S_OK` |
| 70 | 0x230 | console: SRV of title-placed memory | `descriptor::create_placed_srv` `descriptor.rs:2158` | `void (This, const u32 resource_desc[14], const u32 view_desc[16], u64 handle)` | 4.4, 4.5 |
| 71 | 0x238 | console: UAV of title-placed memory | `descriptor::create_placed_uav` `descriptor.rs:2169` | same | |
| 72 | 0x240 | console | **missing** | | |
| 73 | 0x248 | CreateCommandListX | `list::create_list_x` `list.rs:726` | `HRESULT (This, const ListDesc*, This allocator, This pipeline, const Iid*, This* out)` | 1.6.3 |
| 74 | 0x250 | console: register page pool | `resource::register_page_pool` `resource.rs:4482` | `HRESULT (This, u64 address, u32 pages, usize* handle_out)` | 2.5 |
| 75 | 0x258 | console: unregister page pool | `resource::unregister_page_pool` `resource.rs:4500` | `HRESULT (This, usize handle)` | 2.5 |
| 76 | 0x260 | CreateCommittedResourceX | `resource::create_committed` `resource.rs:4408` (same fn as 0xd8) | as 0xd8 | Old comment: "its description is PC's plus DCC options, which we have no use for (the AMD upscaler's, on Series S)". Only the leading 56-byte PC description is read. |
| 77 | 0x268 | console | **missing** | | |
| 78 | 0x270 | frame interval | `frame::set_interval` `frame.rs:74` | `HRESULT (This, This output, u32 length_us, u32 period, u32 flags)` | 1.4.3 |
| 79 | 0x278 | schedule frame event | `frame::schedule` `frame.rs:148` | `HRESULT (This, u32 kind, u32 offset, const u8* list, u32 flags)` | `S_OK`, nothing else |
| 80 | 0x280 | wait for frame event | `frame::wait` `frame.rs:207` | `HRESULT (This, u32 kind, u32 timeout_ms, const u8* list, u32 flags, u64* token)` | 1.4.3 |
| 81 | 0x288 | frame statistics | `frame::statistics` `frame.rs:416` | `HRESULT (This, u64 token, u32 kinds, u32* count, u8* out)` | writes `*count = 0`, `S_OK` |
| 82 | 0x290 | console (last base-device slot) | **missing** | | |
| 83-85 | 0x298-0x2a8 | Device1 (PC: CreatePipelineLibrary, SetEventOnMultipleFenceCompletion, SetResidencyPriority) | **missing** | | |
| 86 | 0x2b0 | Device2 CreatePipelineState (stream) | `pipeline::create_stream` `pipeline.rs:989` | `HRESULT (This, const StreamDesc*, const Iid*, This* out)` | section 5.3 |
| 87-107 | 0x2b8-0x358 | Device3..Device7 groups | **missing** | | test: a Device8-range slot (0x3a0) returns `E_NOTIMPL` without crashing (`device.rs:517-519`) |
| 108 | 0x360 | Device8 GetResourceAllocationInfo2 | `resource::allocation_info2` `resource.rs:886` | `AllocationInfo* (AllocationInfo* out, This, u32 visible, u32 count, const ResourceDesc1* descs, AllocationInfo1* each)` — **hidden return first** | 2.3 |
| 109-126 | 0x368-0x3f0 | rest of Device8, Device9.. | **missing** | | |
| 127 | 0x3f8 | CreateCommittedResource3 (enhanced barriers) | `resource::create_committed3` `resource.rs:4455` | `HRESULT (This, const HeapProperties*, u32 heap_flags, const ResourceDesc* /*desc1*/, u32 initial_layout, const void* clear, This protected_session, u32 castable_count, const u32* castable, const Iid*, This* out)` | "inferred from the title's calls (title+0x193e1b4: its back buffers, heap flag 'allow display')". Layout ignored; created as 0xd8 with state COMMON (0). |
| 128-132 | 0x400-0x420 | | **missing** | | |
| 133 | 0x428 | resource at a title address (`CreatePlacedResourceX` with enhanced barriers) | `resource::create_at_address` `resource.rs:4517` | `HRESULT (This, u64 address, const ResourceDesc* /*desc1*/, u32 layout, const void* clear, const Iid*, This* out)` | 2.4 |
| 134-159 | 0x430-0x4f8 | | **missing** (padding slots) | | |

Missing (log + `E_NOTIMPL`), complete list: 5, 30-35, 40, 42-47, 49-56, 58-60, 63-66,
68, 72, 77, 82-85, 87-107, 109-126, 128-132, 134-159. Of these the old code knows the
title calls **0x1b8** (from its own 0x1c8 path). 0x1c8 and 0x218 are "filled" but
deliberately fail.

### 1.4 Device method details

#### 1.4.1 CheckFeatureSupport (0x68) — `device.rs:236-347`

`size` must equal the expected size exactly and `data` non-null, else `E_INVALIDARG`.
Unknown feature → warn, `E_NOTIMPL`.

| Feature | Size | In | Out |
|---|---|---|---|
| 0 options | 64 (`[u32;16]`) | — | `[1, 1, 2, 3, 3, 1, 1, 1, 3, 40, 0, 0, 0, 0, 1, 2]` = doubles, OM logic ops, min precision 16-bit, tiled tier 3, binding tier 3, PS stencil ref, typed UAV loads, ROVs, conservative raster tier 3, 40 VA bits per resource, 64 KB standard swizzle 0, **console-only field (index 11) 0**, cross-node 0, cross-adapter row-major 0, VP/RT index from any stage 1, resource heap tier 2. "The console's layout has one field more than PC's (index 11)." |
| 1 architecture | 16 (`[u32;4]`) | `[0]` node | node ≠ 0 → `E_INVALIDARG`; `[1..4] = [0 tile-based, 1 UMA, 1 cache-coherent UMA]` |
| 2 feature levels | 24 | `{u32 count; pad; const u32* requested; u32 highest; pad}` | highest requested ≤ `0xc200` (12_2); requested null → `E_INVALIDARG`; none supported → `0x887A0004`. Test: size 0x18 ok, 0x10 rejected. |
| 3 format support | 12 (`[u32;3]`) | `[0]` format | `[1] = 0x7fffffff`, `[2] = 0xffff` ("shortcut: every use of every format") |
| 4 multisample quality | 16 (`[u32;4]`) | format, sample count, flags | `[3]` = 1 if count ∈ {1,2,4,8} else 0 |

#### 1.4.2 Precompiled pipelines 0x1c8 / 0x218 — `device.rs:349-404`

Old comment (abridged): the title calls both "(title+0x2477578 and title+0x24800d5) as
(this, description, interface id, out), asks for ID3D12PipelineState, and on success
keeps the object out names and draws with it. They make pipelines from the title's own
cache of precompiled ones … On failure the title makes the same pipeline the ordinary
way (0x1f0, create_compute_x; 0x2b0, create_stream): nothing goes undrawn, each shader
costs one failed call." Description: "its first [word] is the root signature; the rest
are the cache's serialized pipeline data". Required behaviour: **write `*out = NULL`
and return a failure** ("Answering S_OK here without making the pipeline would hand the
title whatever its stack held as an object").

#### 1.4.3 Frame pacing (0x270-0x288) — `frame.rs`

- `set_interval(this, output, length_us, period, flags)`: `length_us == 0` means 1/60 s.
  "The period is how many intervals a frame may take to reach the display (pipeline
  depth), not part of the rate." Restarts a tick clock; `S_OK`.
- `wait(this, kind, timeout_ms, list, flags, token*)`: event kinds 0 = origin (starts
  frames, makes tokens), 1 vblank, 2 flip; blocks until the next tick or the time-out.
  Returns `S_OK` at a tick, **`S_FALSE` (1) on time-out**. For kind 0, if `S_OK` or
  `flags & 2` (TOKEN_ON_TIMEOUT), writes `*token = frame number` (consecutive frames,
  not ticks). Other kinds leave the token. "The title polls the origin with 'token on
  time-out' (starting its next frame at once) and is paced by a blocking wait for the
  flip before each present." "Each event kind happens once per tick, so two waits for
  the same kind never end on the same tick." A blocking wait for an event that already
  passed ends at once (`MUD_LATE_WAITS=1` restores sleeping).
- `schedule`: `S_OK`, events are at every tick ("shortcut: event offsets are ignored").
- `statistics`: `*count = 0`, `S_OK`.

### 1.5 Newer (ID3D12Device11) differences — `device.rs:153-169`

- Trigger: the creation iid is Device11 (`5405c344-…`). "the creation interface is the
  only sign of the newer layouts we have (the title, April 2026, versus Minecraft, March
  2022)". The interface version stays `0x00020004`.
- The **device table is the same**; slots 127 (0x3f8) and 133 (0x428) are the
  Device9-11 additions the title calls.
- **Queues** (`queue.rs:1488-1543`): "two more methods before Signal, which moved from
  0x70 to 0x80: every slot from 0x70 on is two later"; the newer slots 14/15 (0x70,
  0x78) are InsertGpuMarker / InsertTimingMarker. Newer layout per the GDK gen9 header:
  38 slots. Inferred from the title: Signal 0x80 `(fence, value)`, timestamp frequency
  0x90, suspend/resume 0xb8/0xc0, PresentX 0x100, frame-token submission 0x118
  `(count, lists, token, flags)`.
- **Lists** (`list.rs:2965-3007`): every slot from 59 (0x1d8) on is two later
  (ExecuteIndirect 0x1d8 → 0x1e8); newer-only methods at 142 (0x470, `(u64)`, ignored),
  146 (0x490, enhanced barrier groups `(group count, groups)`, 16-byte groups
  `(type, count, barriers)`, 40-byte buffer barriers), 148 (0x4a0, `allocate_upload`).
  The list object reserves `newer: [u32; 256]` after +0x560.

### 1.6 Creation entry points living in other files

#### 1.6.1 Queues (0x40, 0x180)

```c
struct QueueDesc  { u32 kind; i32 priority; u32 flags; u32 nodes; };          // 16, queue.rs:25-32
struct QueueDescX { u32 kind; u32 flags; u32 engine_or_pipe; u32 queue; };   // 16, queue.rs:606-615
```

`create` (`queue.rs:581`): null desc → `E_INVALIDARG`; object table = newer or older
queue table by the NEWER flag; `kind` stored at +0x10. `create_x` (`queue.rs:619`):
"The host picks engines itself, so the queue is created as on PC" — maps to
`{kind, 0, flags, 1}`.

#### 1.6.2 Command allocator (0x48) — `list.rs:689`

`(this, u32 kind, iid, out)`; object `{Object, u32 kind}`; table
`list.rs:1864`: 0 QI, 2 Release, 3/4/6 object, 7 GetDevice, 8 (0x40) Reset, 9 (0x48)
"allocation callback" → `ignore` (`S_OK`).

#### 1.6.3 Command lists (0x60, 0x248)

```c
struct ListDesc { u32 kind; u32 flags; u32 nodes; u32 barrier_batch; };  // 16, list.rs:715-724
```

`create_list(this, nodes, kind, allocator, pipeline, iid, out)` and
`create_list_x(this, desc, allocator, pipeline, iid, out)` → `new_list`
(`list.rs:744`): `allocator` null → `E_INVALIDARG`; "Lists start open, as in D3D12";
`pipeline` (may be null) is the initial pipeline. Table chosen by the NEWER flag. Object
layout in 0.2.

#### 1.6.4 Fence (0x120) — `fence.rs:47`

`(this, u64 initial, u32 flags, iid, out)`. Object `{Object, u64 value (atomic), u32
flags, waiters}`; the value's address is the fence's GPU VA (fence slot 12, 0x60) and
must stay current. Fence table (`fence.rs:166`): 8 0x40 GetCompletedValue, 9 0x48
SetEventOnCompletion (null event = block; old code returns `E_NOTIMPL` if not reached),
10 0x50 Signal, 11 0x58 GetCreationFlags (Fence1), 12 0x60 console GPU address.

---

## 2. RESOURCE

### 2.1 Structs the title reads/writes directly

```c
struct HeapProperties {          // 20 bytes  assert resource.rs:128
    u32 kind;                    // 1 DEFAULT, 2 UPLOAD, 3 READBACK, 4 CUSTOM
    u32 cpu_pages;               // CPU page property
    u32 pool;                    // memory pool
    u32 creation_nodes;
    u32 visible_nodes;
};

struct HeapDesc {                // 48 bytes  assert resource.rs:129
    u64 size;                    // +0x00
    HeapProperties properties;   // +0x08
    /* pad 4 */                  // +0x1C
    u64 alignment;               // +0x20
    u32 flags;                   // +0x28
    /* pad 4 */
};

struct ResourceDesc {            // 56 bytes = 14 words  assert resource.rs:130
    u32 dimension;               // +0x00 w0   1 buffer, 2 tex1D, 3 tex2D, 4 tex3D
    /* pad 4 */                  // +0x04 w1   "filler": the title leaves stack garbage here
    u64 alignment;               // +0x08 w2-3
    u64 width;                   // +0x10 w4-5
    u32 height;                  // +0x18 w6
    u16 depth_or_array_size;     // +0x1C w7 lo
    u16 mip_levels;              // +0x1E w7 hi (0 = full chain)
    u32 format;                  // +0x20 w8   DXGI numbering + console formats
    u32 sample_count;            // +0x24 w9
    u32 sample_quality;          // +0x28 w10
    u32 layout;                  // +0x2C w11  see 2.2
    u32 flags;                   // +0x30 w12  1 render target, 2 depth, 4 unordered access, ...
    /* pad 4 */                  // +0x34 w13  "filler"
};

struct ResourceDesc1 {           // 72 bytes  assert resource.rs:874
    ResourceDesc desc;
    u32 mip_region[3];           // sampler feedback mip region (unused)
    /* pad 4 */
};

struct AllocationInfo  { u64 size; u64 alignment; };               // 16
struct AllocationInfo1 { u64 offset; u64 alignment; u64 size; };   // 24 (resource.rs:877-882)

struct PlacedFootprint {         // 32 bytes  assert resource.rs:725
    u64 offset;
    u32 format, width, height, depth, row_pitch;
    /* pad 4 */
};
```

Clear value (`clear`, nullable): read as 5 words "the format, then color or depth and
stencil" (`resource.rs:4308-4310`).

Console formats beyond PC's (`resource.rs:135-153`): 116/117 10-bit float color, 118-120
16-bit depth + 8-bit stencil (two planes, 3 bytes/texel; host stand-ins 118→45, 119→46,
120→47, `resource.rs:251-260`), 189 signed 10-bit color, 190 two 4-bit channels, 191 24/8
color.

### 2.2 Sizes and layouts (what the title relies on) — `resource.rs:155-249`

Old comment: "The title keeps these sizes in its texture tables, and its streaming
asserts when they disagree with the streamed layout." So `GetResourceAllocationInfo` and
committed/placed sizes **must equal the console layout** (`mudskipper_formats::texture`,
the same as `mudskipper-hle`'s `xg`).

`layout` field: `0x100 | swizzle mode` explicit; `1` linear; `0` the library's pick;
`2` "64 KiB undefined swizzle: a reserved (tiled) resource, whose default mode is 64 KiB
display". Library pick for 0: 1D → linear; depth flag → `SW_64KB_Z_X`; render-target
flag → `SW_64KB_R_X`; otherwise `SW_4KB_S`.

`footprint(desc)`:
- Textures with a console layout: `size = layout.size` rounded up to
  `alignment = max(desc.alignment, layout.alignment)` ("4 KiB for 4 KiB modes, where PC
  says 64 KiB"); non-power-of-two alignment → none. Test: 512×512 BC7, 10 mips →
  `{0x56000, 0x1000}` "as on the console".
- Buffers: `size = width` rounded to 64 KiB, `alignment = max(desc.alignment, 64 KiB)`.
- Textures without a known layout: every mip × slices × samples packed, rounded to 64
  KiB; alignment ≥ 64 KiB (4 MiB if multisampled).
- Size 0 or an unknown format (1-bit, video) → none → callers return `E_INVALIDARG` /
  `u64::MAX`.

### 2.3 Device size queries

- **0xc8 `allocation_info(out, this, visible, count, descs)`** (`resource.rs:849`):
  places `descs` one after another (each at its own alignment), total alignment = max
  (starting 64 KiB); writes `*out = {size, alignment}` and returns `out`. Any unknown
  desc → `{u64::MAX, 0}`. Null `descs` → `{0, 64 KiB}`.
- **0x360 `allocation_info2(out, this, visible, count, descs1, each)`**
  (`resource.rs:886`): the same over `ResourceDesc1`, also writing `each[i] = {offset,
  alignment, size}` (unknown → `{MAX, 0, MAX}` and stop).
- **0xd0 `custom_heap_properties(out, this, nodes, kind)`** (`resource.rs:4907`): writes
  `{kind 4 CUSTOM, cpu_pages, pool, nodes, nodes}` with `nodes = max(nodes, 1)`;
  kind 1 → cpu_pages 1 (not available), pool 1 (L0); kind 2/3 → cpu_pages 3 (write-back),
  pool 1; else 0/0. Test: `(out, device, 1, 2)` → `(4, 3, 1, 1, 1)`, return == out.
- **0x130 `copyable_footprints(...)`** (`resource.rs:792`): PC upload rules, not the
  console layout. Each subresource at a 512-byte boundary from `base`; row pitch 256-
  aligned; depth formats (19-22, 44-47) split into plane 0 as R32_TYPELESS (39) and
  plane 1 as R8_TYPELESS (60), 512-aligned pitch; buffers one subresource `{0, fmt 0,
  width, 1, 1, pitch}`. Each of `layouts/rows/row_sizes` may be null. Unknown
  subresource → `{offset MAX, 0…}`, rows `u32::MAX`, row size `u64::MAX`, and `*total =
  u64::MAX`; else `*total = end - base`.

**[spec note] ABI risk.** PC D3D12 under MSVC C++ passes the hidden return pointer
*after* `this`. The old code declares `(out, this, …)` for 0xc8, 0xd0 and 0x360 and the
old tests only check that order. Since the old engine runs the title, the order is
presumably right for these calls, but a new implementation should confirm it from a
call trace before relying on it. Conversely the getters on child objects (resource
0x50, heap 0x40, descriptor heap 0x40) are declared `(this, out)` returning nothing;
**[spec note]** returning `out` in RAX as well costs nothing and is safe either way.

### 2.4 Resource creation

All three hand out the same `Resource` object (`resource.rs:1157-1169`: `Object`, then
`desc`, `heap` properties, `heap_flags`, backing); fields past the header are engine
private (no title read is known).

- **0xd8 / 0x260 `create_committed(this, heap*, heap_flags, desc*, state, clear, iid,
  out)`** (`resource.rs:4408`): either description null → `E_INVALIDARG`; no footprint →
  `E_INVALIDARG`; memory from XMemAlloc with the 1.2 attributes, zeroed
  (allocator null result → `E_OUTOFMEMORY`). `state` is the initial host state.
- **0x3f8 `create_committed3`** (`resource.rs:4455`): forwards to `create_committed`
  with state 0 (COMMON); desc1 read as its leading 56 bytes; layout, protected session,
  castable formats ignored. Used for the back buffers.
- **0xe8 `create_placed(this, heap, offset, desc*, state, clear, iid, out)`**
  (`resource.rs:4818`): desc or heap null → `E_INVALIDARG`; requires
  `offset % footprint.alignment == 0` and `offset + size <= heap.size`, else
  `E_INVALIDARG` (warned "placed resource does not fit"). Takes a reference on the heap
  (released when the resource dies). Heap properties/flags come from the heap.
  Memory = heap memory + offset.
- **0x428 `create_at_address(this, address, desc1*, layout, clear, iid, out)`**
  (`resource.rs:4517`): desc null or `address == 0` → `E_INVALIDARG`. "GPU addresses are
  CPU addresses, so the resource is a view of that memory." Heap properties
  `{1, 0, 0, 1, 1}`, flags 0, state COMMON. Release never frees the memory (test:
  "The title's memory is still there after the release"). Test calls it with
  `layout = u32::MAX`.

Title-relied side effects (from the old comments):
- "The title may release a resource whose commands it recorded but not yet submitted
  (console memory outlives the object; a host texture must outlive the lists that name
  it)" (`resource.rs:1171-1176`). The engine must keep its host copy alive until those
  lists are done.
- Release of a resource makes every descriptor that names it stale (4.3) instead of
  pointing at whatever is created next at the same address.
- Textures the title placed itself and views without a resource object (device 0x230,
  "the title's streamed and interface textures"): the old engine creates an internal
  resource per (address, description) on first draw, ignoring description words 1 and 13
  ("the filler of its layout … the title leaves there what its stack held",
  `resource.rs:4754-4767`).

### 2.5 Page pools (0x250 / 0x258) — `resource.rs:4472-4508`

"64 KiB pages the title maps into tiled resources by page index". Register: `out` null,
`pages == 0` or `address` not 64 KiB-aligned → `E_INVALIDARG`; else stores `(address,
pages)` and writes `*out = index + 1` (a non-zero handle). Unregister: unknown or
already-removed handle → `E_INVALIDARG`; else `S_OK`. Page-mapping copies themselves are
queue methods using the registered page mapper.

### 2.6 Resource object table — `resource.rs:4986` `RESOURCE_FUNCTIONS: Table<32>`

"IUnknown 3, object 4, device child 1, resource 10 (7 as on PC, then 3 console ones)."
**Filled: 12 of 32.**

| Slot | Off | Method | Old function, file:line | Signature | Behaviour |
|---|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | `resource_query` `resource.rs:4866` | 0.3 | resource iid + pageable |
| 1 | 0x08 | AddRef | `object::add_ref` | | |
| 2 | 0x10 | Release | `resource_release` `resource.rs:4874` | `u32 (This)` | frees at 0; committed memory back to XMemFree; placed releases its heap ref; address-backed frees nothing |
| 3, 4, 6 | 0x18, 0x20, 0x30 | private data, name | `object.rs` | 0.3 | |
| 5 | 0x28 | SetPrivateDataInterface | **missing** | | |
| 7 | 0x38 | GetDevice | `object::parent_device` | 0.3 | |
| 8 | 0x40 | Map | `map` `resource.rs:4879` | `HRESULT (This, u32 sub, const void* read_range, u8** out)` | "Memory is always mapped (subresources are not told apart yet); a null out only asks for residency." `*out` = the resource's memory address (== its GPU VA); `S_OK`. (An optional read-back path exists behind `MUD_TEXTURE_READBACK`.) |
| 9 | 0x48 | Unmap | `unmap` `resource.rs:4895` | `void (This, u32 sub, const void* written_range)` | nothing |
| 10 | 0x50 | GetDesc | `resource_desc` `resource.rs:4896` | `void (This, ResourceDesc* out)` | writes the 56-byte description as created |
| 11 | 0x58 | GetGPUVirtualAddress | `gpu_address` `resource.rs:4937` | `u64 (This)` | the memory's CPU address (buffers and textures alike); test: equals the 0x428 address |
| 12 | 0x60 | WriteToSubresource | **missing** | | |
| 13 | 0x68 | ReadFromSubresource | **missing** | | |
| 14 | 0x70 | GetHeapProperties | `heap_properties` `resource.rs:4956` | `HRESULT (This, HeapProperties* props, u32* flags)` | either may be null; writes stored properties and heap flags; `S_OK` |
| 15-17 | 0x78-0x88 | 3 console methods | **missing** | | |
| 18-31 | 0x90-0xf8 | padding | **missing** | | |

---

## 3. HEAP

### 3.1 Object

`struct Heap { Object; HeapDesc desc; Memory memory; }` (`resource.rs:1082-1087`).

### 3.2 CreateHeap (device 0xe0) — `resource.rs:1089`

`(this, const HeapDesc*, iid, out)`: null → `E_INVALIDARG`; `alignment` non-zero and not
a power of two → `E_INVALIDARG` (test `resource.rs:5367-5377`); memory = zeroed, size
`desc.size` (0 → `E_INVALIDARG`), alignment `max(desc.alignment, 64 KiB)`, from the
engine's own allocator (not XMemAlloc). Placed resources live inside it.

### 3.3 Heap object table — `resource.rs:4975` `HEAP_FUNCTIONS: Table<24>`

"IUnknown 3, object 4, device child 1, heap 1." **Filled: 8 of 24.**

| Slot | Off | Method | Old function | Signature | Behaviour |
|---|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | `heap_query` `resource.rs:1124` | 0.3 | heap iid + pageable |
| 1 | 0x08 | AddRef | `object::add_ref` | | |
| 2 | 0x10 | Release | `heap_release` `resource.rs:1127` | `u32 (This)` | frees memory at 0 (placed resources hold references) |
| 3, 4, 6 | | private data, name | 0.3 | | |
| 5 | 0x28 | | **missing** | | |
| 7 | 0x38 | GetDevice | `object::parent_device` | 0.3 | |
| 8 | 0x40 | GetDesc | `heap_desc` `resource.rs:1130` | `void (This, HeapDesc* out)` | writes the 48-byte description as passed |
| 9-23 | 0x48-0xb8 | | **missing** | | |

---

## 4. DESCRIPTOR HEAP and descriptor records

### 4.1 Description and placement trailer — `descriptor.rs:28-46`

```c
struct DescriptorHeapDesc {   // 16 bytes
    u32 kind;    // 0 CBV/SRV/UAV, 1 sampler, 2 RTV, 3 DSV, 4 console "unbounded samplers" (GDK gen9)
    u32 count;
    u32 flags;   // bit 0 shader visible
    u32 nodes;
};
struct Placement {            // immediately after the 16-byte desc (newer titles)
    u64 address;              // title memory for the descriptors, or 0 = heap allocates
    u64 size;                 // bytes
};
```

Old comment: "Newer titles (the title) pass the description followed by memory of their
own for the descriptors: an address and its size in bytes, or a null address to have the
heap allocate (inferred from the title's call sites; older titles pass the plain
description)." Recognition rule (`descriptor.rs:2308-2315`, marked shortcut): the
trailer is always read; it is a placement **iff `address != 0 && size == increment(kind)
* max(count,1)`**.

### 4.2 Strides (GetDescriptorHandleIncrementSize, 0x78) — `descriptor.rs:1016-1028`

| kind | stride | note |
|---|---|---|
| 0 views | **32** | "the size of RDNA 2's image … descriptors, so a title that copies descriptors itself moves whole ones" |
| 1 samplers | **16** | RDNA 2 sampler size |
| 2 RTV | 128 | "ours alone; 128 bytes leaves room for whatever stride a title assumes" |
| 3 DSV | 128 | |
| 4 unbounded samplers | 16 | "kept as a plain sampler heap" (kind rewritten to 1 at creation) |
| other | 0 | |

**[spec note]** 32/16 are load-bearing: the title copies view records into its own
placed heap with 32-byte stores (4.7); the record layout must fit in one stride.

### 4.3 CreateDescriptorHeap (device 0x70) — `descriptor.rs:2289`

- Null desc → `E_INVALIDARG`. Kind 4 → stored as kind 1 (so **GetDesc reports 1**).
  Unknown kind → `E_INVALIDARG`.
- Placed: start = `placement.address` (title memory; overflow check only). Not placed:
  engine-allocated, zeroed, 64-byte aligned, `stride * max(count,1)` bytes.
- **CPU start == GPU start == the address** (`start`, `descriptor.rs:2372-2375`).
  Handles are plain addresses: `start + index * stride`.
- Shader-visible (flag bit 0) view/sampler heaps are registered for mirroring; placed
  shader-visible ones are also write-watched (and adopted by renderer port #2), because
  "Some titles copy descriptor records into it as bytes, without a descriptor API call".

### 4.4 Records the engine writes (the "descriptor" bytes the title sees and copies)

The title never writes hardware descriptors; every record in a heap was written by a
device `Create*` call (and then possibly copied by the title as raw bytes). The engine
owns the record format. The old formats:

**View / sampler record** (CBV, SRV, UAV, sampler, SamplerX, placed SRV/UAV)
(`descriptor.rs:1880-1889`, `1216-1234`): 12 bytes written unaligned at the handle; the
rest of the 32-byte (or 16-byte) slot is **left as it was**.

```c
struct ViewRecord {        // first 12 bytes of a 32-byte view slot or 16-byte sampler slot
    u32 tag;               // 'vVIE' = 0x45495676 (bytes 'v','V','I','E')
    u32 i;                 // low word of the payload
    u32 generation;        // bits 30-31: kind; bits 0-29: high payload bits
};
```

Kinds (top two bits of `generation`):
- **0 — table entry**: `i` = index into the engine's view table, low 30 bits = that
  entry's generation (≥ 1). Used for views of resource objects (SRV/UAV with resource,
  counter), samplers, and anything that does not fit below. Releasing a resource bumps
  the generation of every entry naming it, so stale records resolve to nothing.
- **1 — CONSTANT (CBV named whole)**: 62-bit payload = `size_code << 47 | address`
  (address < 2^47). `size_code` (15 bits): `size` if `size < 16 KiB`; else
  `0x4000 | size >> 8` when `size % 256 == 0 && size >> 8 < 0x4000`. Otherwise a table
  entry. Reason: "The title writes some 14,000 constant buffer views a frame, each at the
  address its constants have that frame: 2,450,139 entries after four minutes … 1,047
  MB" (`descriptor.rs:1181-1190`).
- **2 — PLACED (view of title-placed memory named whole)**: payload = `shape << 40 |
  address` (address < 2^40, 22-bit shape number: the description without the address,
  interned). Past 2^22 shapes → table entry.

Payload words: `i = payload as u32`, `generation = kind << 30 | (payload >> 32)`.
This encoding is an old-engine internal choice, not a title contract; the contract is
only "self-describing within the slot stride, survives byte copies, goes stale when the
resource is released".

**RTV / DSV record** (`descriptor.rs:1030-1131`), 40 bytes in a 128-byte slot:

```c
struct RtvRecord {          // size_of <= 112 asserted (descriptor.rs:1041)
    u32 tag;                // 'vRTV' = 0x56545276, or 'vDSV' = 0x56534476 for depth views
    u32 described;          // 1 if the title passed a description
    Resource* resource;     // +0x08
    u32 desc[6];            // +0x10  the 24-byte D3D12_RENDER_TARGET_VIEW_DESC / _DEPTH_STENCIL_VIEW_DESC
};
```

Handle 0 is ignored. Without a description the view is of the whole resource (2D view
in the resource's format; RTV dimension 4, DSV dimension 3).

### 4.5 View description layouts the old code decodes (title → engine)

| Call | Bytes read | Layout |
|---|---|---|
| CBV 0x88 | 16 (`[u32;4]`) | `D3D12_CONSTANT_BUFFER_VIEW_DESC`: `[lo, hi]` GPU address, `[2]` size, `[3]` pad. Null desc → nothing written. |
| SRV 0x90 | 40 (`[u32;10]`), nullable | PC `D3D12_SHADER_RESOURCE_VIEW_DESC`: w0 format, w1 dimension, w2 component mapping, w3 pad, union from w4. Null = resource's default view (dimension from resource: 1D 2 / 1D-array 3 / 2D 4 / 2D-array 5 / 2DMS 6 / 2DMS-array 7 / 3D 8, `resource.rs:4226-4240`). |
| UAV 0x98 | 40 (`[u32;10]`), nullable, + counter resource | PC `D3D12_UNORDERED_ACCESS_VIEW_DESC`: w0 format, w1 dimension, union from w2 (buffer: first element w2-3, elements w4, stride w5, counter offset w6-7, flags w8). |
| RTV 0xa0 / DSV 0xa8 | 24 (`[u32;6]`), nullable | PC layouts (host reads them as such; format remapped through `pc_format`/`target_format`) |
| Sampler 0xb0 | 52 (`[u32;13]`) | PC `D3D12_SAMPLER_DESC` (filter, address U/V/W, bias f32, max aniso, compare, border f32×4, min LOD, max LOD) |
| SamplerX 0x1e8 | 108 (`[u32;27]`) | console sampler (`sampler.rs:113-133`): w0 flags, w1 mag filter, w2 min filter (0 point, 1 bilinear, 2 aniso point, 3 aniso bilinear), w3 mip filter (0 none, 1 point, 2 linear), w4 depth filter, w5 filter mode (0 plain, 1 min, 2 max), w6-8 address U/V/W (1-5 PC; 6 half border, 7 mirror-once-border, 8 mirror-once-half-border), w9 min LOD f32, w10 max LOD f32, w11 LOD bias f32, w12 secondary bias, w13 max anisotropy, w14 aniso bias, w15 aniso threshold, w16 comparison func (PC numbering), w17-20 border color f32×4, w21-26 tuning words. Without a mip filter the console clamps to min LOD (host max LOD = min LOD). |
| Placed SRV/UAV 0x230/0x238 | resource desc 56 (`[u32;14]`, 2.1 word map) + view desc 64 (`[u32;16]`) | view: w0-9 the PC SRV (or UAV) description, **w10-11 the memory address**, w12-15 "the console's image format, memory type and tuning words, an unordered view's counter", which nothing reads. Either pointer null → nothing written. |

Quirks found by experiment:
- Descriptions are built on the title's stack: unused words (resource-desc words 1 and
  13, the view's pad word and union words its dimension does not use, w12-15) hold
  garbage. Keying on them made "1.6 million [shapes] after 3.5 minutes … 8.8 GB after 22
  minutes" (`descriptor.rs:1309-1360`, the per-dimension list of meaningful words is
  there). **Normalize before interning.**
- Placed SRV with **address 0**: "A shader view of a streamed texture made before the
  texture has memory … null until the title writes the slot again when its levels stream
  in" (`descriptor/host.rs:7533-7545`).
- Views of textures written once at texture creation and copied into tables later; slots
  rewritten every frame (`descriptor.rs:1606-1634`).

### 4.6 Copies (0xb8, 0xc0)

- `copy_simple(this, count, dst, src, kind)`: `count * stride(kind)` raw bytes from
  `src` to `dst` (both non-zero; overlap allowed, memmove), unknown kind → nothing; then
  each destination slot is re-mirrored.
- `copy(...)`: null start arrays → nothing; null size array means 1 per range; gathers
  source ranges and scatters into destination ranges in order via `copy_simple`.

### 4.7 Title-side raw writes the engine must notice (`port_descriptors.rs:6-36`)

"its placed shader-visible view heap is the memory of its frame allocator (image
+0x4d9f400), which hands out the draws' and dispatches' descriptor tables and much else
(constants, list nodes). The tables are filled one 32-byte record at a time by six stores
in two functions (+0x4d9efd0, +0x4eec8e0)". The old engine finds those writes with a
write watch over the placed heap's pages (or, with `MUD_PORT_DESCRIPTORS=1`, patched
stores that mark slots). Records that do not carry the view tag are the allocator's
other data, not descriptors.

### 4.8 Descriptor heap object table — `descriptor.rs:2378` `FUNCTIONS: Table<24>`

"IUnknown 3, object 4, device child 1, heap 3." **Filled: 10 of 24.**

| Slot | Off | Method | Old function | Signature | Behaviour |
|---|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | `query` `descriptor.rs:2359` | 0.3 | |
| 1 | 0x08 | AddRef | `object::add_ref` | | |
| 2 | 0x10 | Release | `release` `descriptor.rs:2363` | `u32 (This)` | frees engine memory; placed memory stays the title's |
| 3, 4, 6 | | private data, name | 0.3 | | |
| 5 | 0x28 | | **missing** | | |
| 7 | 0x38 | GetDevice | `object::parent_device` | | |
| 8 | 0x40 | GetDesc | `desc` `descriptor.rs:2366` | `void (This, DescriptorHeapDesc* out)` | 16 bytes (kind 4 reported as 1) |
| 9 | 0x48 | GetCPUDescriptorHandleForHeapStart | `start` `descriptor.rs:2373` | `u64 (This)` (returned in RAX) | the start address |
| 10 | 0x50 | GetGPUDescriptorHandleForHeapStart | `start` (same fn) | `u64 (This)` | the same address |
| 11-23 | 0x58-0xb8 | | **missing** | | |

---

## 5. PIPELINE

### 5.1 Descriptions — `pipeline.rs:39-56`, `944-948`

```c
struct Bytecode    { const u8* code; usize size; };                  // 16
struct GraphicsHead { RootSignature* root; Bytecode stages[5]; /* ...rest of PC desc, not read */ };
    // stages: vertex, pixel, domain, hull, geometry  (PC D3D12_GRAPHICS_PIPELINE_STATE_DESC order)
struct ComputeHead  { RootSignature* root; Bytecode stage; /* NodeMask, CachedPSO, Flags: not read */ };
struct StreamDesc   { usize size; const u8* stream; };               // PC D3D12_PIPELINE_STATE_STREAM_DESC
```

The old code does **not** use the `root` pointer (host root signatures come from the
shader translation). Stages with null code or size 0 are skipped. Shader containers are
copied (the title's memory is only valid during the call) and shared by BLAKE3 hash.

### 5.2 Creation entry points

| Device slot | Function | Notes |
|---|---|---|
| 0x50 | `create_graphics` `pipeline.rs:886` | null → `E_INVALIDARG`; no graphics state is taken ("tessellation stages and the plain graphics description keep their containers only") |
| 0x58 | `create_compute` `pipeline.rs:908` | |
| 0x1f0 | `create_compute_x(this, desc, ext_count, ext, iid, out)` `pipeline.rs:931` | extensions ignored |
| 0x2b0 | `create_stream` `pipeline.rs:989` | 5.3 |
| 0x1c8 / 0x218 | precompiled; deliberately fail (1.4.2) | |

Host pipelines are made lazily or by a background worker: "The title creates some
60,000 pipelines in its first 20 seconds and draws with a few dozen" (`pipeline.rs:6-9`).

### 5.3 Stream parsing — `pipeline.rs:942-1036`, `pipeline/host.rs:181-261`

Walk from offset 0 while `at + 8 <= size`: read `u32 kind` at `at`; size from the table
below (type included, padded to 8); unknown kind → warn "pipeline subobject of unknown
size; the rest is ignored" and stop (the pipeline is still created from what was read).
Data is at `+4`, or at `+8` for subobjects holding pointers.

| kind | size | meaning | read |
|---|---|---|---|
| 0 | 16 | root signature (ptr at +8) | not read |
| 1 / 2 / 3 / 4 / 5 / 6 | 24 | VS / PS / DS / HS / GS / CS (Bytecode at +8) | container copied |
| 23 / 24 | 24 | **amplification / mesh — console numbers** (PC: 24/25) | container copied |
| 7 | 40 | stream output | — |
| 8 | 336 | blend (`D3D12_BLEND_DESC` at +4) | yes |
| 9 | 8 | sample mask (u32) | yes |
| 10 | 48 | rasterizer (`D3D12_RASTERIZER_DESC`) | yes |
| 11 | 56 | depth stencil (`D3D12_DEPTH_STENCIL_DESC`) | yes |
| 12 | 24 | input layout (`D3D12_INPUT_LAYOUT_DESC` at +8; elements and names copied, formats via `pc_format`) | yes |
| 13 | 8 | IB strip cut (i32) | yes |
| 14 | 8 | primitive topology type (i32) | yes |
| 15 | 40 | RT formats (`D3D12_RT_FORMAT_ARRAY`, formats via `pc_format` then `target_format`) | yes |
| 16 | 8 | DSV format (via `pc_format`) | yes |
| 17 | 16 | sample desc (`DXGI_SAMPLE_DESC`) | yes |
| 18 / 20 | 8 | node mask / flags | — |
| 19 | 24 | cached PSO | — |
| 21 | 64 | depth stencil 1 (`D3D12_DEPTH_STENCIL_DESC1`: depth bounds) | yes |
| 22 | 32 | view instancing | — |
| 25 | 40 | console: pixel shader options | skipped |
| 26 | 32 | console: depth stencil options ("back face stencil masks and references, not taken yet") | skipped |
| 27 | 64 | console: graphics shader limits | skipped |
| 28 | 16 | console: tessellation parameters | skipped |
| 29 | 32 | console: compute shader limits | skipped |
| 100-102 | unknown | depth stencil 2, rasterizer 1, rasterizer 2 — "have no sizes in the header" | parsing stops |

Console types 25-29 are "sized from the GDK's gen9 header, data at +4". The title's
own stream (title+0x86f090, test `pipeline.rs:1206-1258`) is 0x2b0 bytes: root at 0x0,
five shader slots at 0x10/0x28/0x40/0x58/0x70 (first is **mesh, kind 24**), blend 0x88,
sample mask 0x1d8, rasterizer 0x1e0, depth-stencil1 0x210, sample desc 0x250, input
layout 0x260, topology 0x278, RT formats 0x280, DSV format 0x2a8.

Defaults for subobjects not in the stream are D3D12's (`pipeline/host.rs:38-92`).
Format quirks: integer render targets get blending turned off for the host ("The console
ignores blending there, and titles leave it on"); stand-in render-target formats 86→28,
115→28, 67→10 when the host GPU refuses them (`resource.rs:262-316`).

### 5.4 Pipeline object — `pipeline.rs:596-612`

`struct Pipeline { Object; u32 packet[8] /* +0x10, zero */; ...engine private... }`.

### 5.5 Pipeline object table — `pipeline.rs:1047` `FUNCTIONS: Table<24>`

"IUnknown 3, object 4, device child 1, pipeline 3." **Filled: 7 of 24.**

| Slot | Off | Method | Old function | Behaviour |
|---|---|---|---|---|
| 0 | 0x00 | QueryInterface | `query` `pipeline.rs:1038` | |
| 1 | 0x08 | AddRef | `object::add_ref` | |
| 2 | 0x10 | Release | `release` `pipeline.rs:1042` | frees at 0 (host pipeline is shared and outlives it) |
| 3, 4, 6 | | private data, name | 0.3 | |
| 5 | 0x28 | | **missing** | |
| 7 | 0x38 | GetDevice | `object::parent_device` | |
| 8 | 0x40 | GetCachedBlob | **missing** | |
| 9, 10 | 0x48, 0x50 | 2 console pipeline methods | **missing** | |
| 11-23 | | | **missing** | |

---

## 6. ROOT SIGNATURE

Already copied to `crates/mudskipper-amd/src/root.rs` (serialization, deserializer,
object). Device entry 0x80 `root::create(this, u32 nodes, const u8* blob, usize size,
iid, out)` (`root.rs:221` old): blob null or size 0 → `E_INVALIDARG`; blob copied.
Object `{Object, Vec<u8> blob}`; table (`root.rs:251`, 24 slots, **7 filled**): 0 QI,
1 AddRef, 2 Release, 3/4/6 object, 7 GetDevice.

---

## 7. QUERY HEAP

```c
struct QueryDesc { u32 kind; u32 count; u32 nodes; };   // 12 bytes, query.rs:20-26
                                                        // kind 0 occlusion, 1 timestamp, ...
```

Device 0x138 `query::create(this, const QueryDesc*, iid, out)` (`query.rs:35`): null →
`E_INVALIDARG` (checked before the `out`-null probe). Object `{Object, QueryDesc}`; no
memory of its own (query results are a list method's business). Table (`query.rs:66`,
24 slots, "IUnknown 3, object 4, device child 1"), **7 filled**: 0 QI (`query.rs:53`),
1 AddRef, 2 Release (`query.rs:61`), 3/4/6 object, 7 GetDevice; 5 and 8-23 missing.
Tests check: every iid hands out the same object; unknown iid → null + `E_NOINTERFACE`;
null `out` → `E_POINTER`; refcounts 1 + 4 queries + 1 = 6, releasing down to 0.

---

## 8. COMMAND SIGNATURE

```c
struct SignatureDesc {            // 24 bytes, signature.rs:22-29 (PC D3D12_COMMAND_SIGNATURE_DESC)
    u32 stride;                   // +0x00 bytes per indirect record
    u32 count;                    // +0x04
    const u32 (*arguments)[4];    // +0x08 each: type, then up to three u32 fields (16 bytes, PC D3D12_INDIRECT_ARGUMENT_DESC)
    u32 nodes;                    // +0x10
};
```

Device 0x148 `signature::create(this, const SignatureDesc*, RootSignature* root, iid,
out)` (`signature.rs:39`): null desc → `E_INVALIDARG`; `count > 0` with null arguments →
`E_INVALIDARG`; `count == 0` reads nothing. **Arguments are copied**: "A title reuses
the memory its description lived in, while ExecuteIndirect reads the layout long after
creation." Root signature ignored. Table (`signature.rs:88`, 24 slots), **7 filled**:
0 QI (`signature.rs:79`), 1 AddRef, 2 Release (`signature.rs:83`), 3/4/6 object,
7 GetDevice; 5 and 8-23 missing.

---

## 9. Summary of size asserts and fixed offsets to carry over as tests

| Item | Value | Old assert / test |
|---|---|---|
| `Object` header | 16 bytes; fields start +0x10 | `object.rs:42-48` |
| `Device` | 0x58; byte at +0x18 non-zero | `device.rs:112`, test `device.rs:497-499` |
| `VirtualMemory` | 0x20 | `device.rs:195` |
| feature levels query | 0x18 | test `device.rs:601-602` |
| `HeapProperties` / `HeapDesc` / `ResourceDesc` | 20 / 48 / 56 | `resource.rs:128-130` |
| `ResourceDesc1` | 72 | `resource.rs:874` |
| `PlacedFootprint` | 32 | `resource.rs:725` |
| `AllocationInfo` / `AllocationInfo1` | 16 / 24 | (layout) |
| descriptor strides | 32, 16, 128, 128, 16 | `descriptor.rs:1018-1020` |
| `RtvRecord` | ≤ 112 (40 used) | `descriptor.rs:1041` |
| view record | 12 bytes at slot start, tag `vVIE` | `descriptor.rs:1886` |
| `Pipeline.packet` | +0x10, 32 bytes zero | `pipeline.rs:612` |
| `Queue.kind` | +0x10 | `queue.rs:45` |
| `List.put` / end of `pipeline_shadow` | +0x18 / +0x560 | `list.rs:148-149` |
| title pipeline stream | 0x2b0 bytes, offsets in 5.3 | test `pipeline.rs:1206-1258` |
| CheckFeatureSupport sizes | 64 / 16 / 24 / 12 / 16 | `device.rs:276-282` |
| BC7 512² 10 mips footprint | `{0x56000, 0x1000}` | test `resource.rs:5453-5458` |

Filled-slot counts: device 54/160, resource 12/32, heap 8/24, descriptor heap 10/24,
pipeline 7/24, root signature 7/24, query heap 7/24, command signature 7/24.
