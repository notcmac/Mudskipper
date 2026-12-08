# Spec: translator output → host binding (root signature, PSO, per-draw bindings)

Status: build spec for `crates/mudskipper-amd` stage 7 (pipelines) and the draw/dispatch
paths of stages 2-6. Read from the old engine's source on 2026-12-08; nothing was run.
The translator (`crates/mudskipper-shader`) is reused unchanged, so everything in §1-§4
is a **fixed contract**: the DXIL it emits reads exactly these registers, spaces and
values. Everything marked *policy* is the old engine's choice and may be redone.

Path shorthands: `S/` = `crates/mudskipper-shader/src/`, `G/` = `crates/mudskipper-gpu/src/`.
Line numbers are those of 2026-12-08.

---

## 0. The contract at a glance

| What the shader reads | Register / space | Host must bind |
|---|---|---|
| User data (one block per stage) | `b0, space0` (`USER_DATA_SPACE`) | 32-bit root constants, `user_data_dwords()` dwords, stage visibility |
| Immediate samplers | `s<n>, space0` (`SAMPLER_SPACE`), n = position in `static_samplers` | static samplers, stage visibility |
| Root CBV of title root param `i` | `b<i>, space1` (`ROOT_CBV_SPACE`) | root CBV (GPU VA, 256-aligned) |
| Root SRV of title root param `i` (raw) | `t<i>, space1` | root SRV **or** one-view SRV table (policy) |
| Root UAV of title root param `i` (raw) | `u<i>, space1` | root UAV **or** one-view UAV table (policy) |
| Strides/addresses/sizes table | `t255, space1` (`SLOT_STRIDES`) | root SRV (raw), host-owned buffer |
| Title-memory directory | `t254, space1` (`SLOT_MEMORY`) | root SRV, host-owned |
| Fault notes | `u253, space1` (`SLOT_FAULTS`) | root UAV, host-owned |
| RT structures (lifted only) | `t248..t251, space1` (`SLOT_RTAS`) | host RT only; AMD RT is being removed |
| Every table / heap descriptor | `ResourceDescriptorHeap[i]`, `SamplerDescriptorHeap[i]` | `CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED \| SAMPLER_HEAP_DIRECTLY_INDEXED`, heaps set before the root signature |

Constants: `S/emit/shader.rs:8-149`; `SLOT_RTAS`/`USER_RT_STRUCTURE`: `S/emit/sites.rs:317-332`.

---

## 1. User data

### 1.1 Types

`S/emit/mod.rs:549-598`:

```rust
pub struct HostShader { stage, dxil, user_data: Vec<UserData>, samplers: Vec<[u32;4]>,
    static_samplers: Vec<StaticSampler>, root_cbvs: Vec<u8>, root_srvs: Vec<u8>,
    root_uavs: Vec<u8>, root_indexed_views: Vec<RootIndexedView> }
pub struct UserData { index: u32, slot: u8, root: RootType, dword: u32 }
```

- `index`: dword in the `b0` buffer. Comes from the console user-SGPR layout:
  `index = rp.user_data + dword - user_first()` (`S/emit/lower.rs:4186-4203`), where
  `user_first()` is 0, or **16 for a program with a spilled user-data table** (the RT
  structure builder) - "The host's root signature has 64 dwords: a builder stage with
  constants up to index 45 ... would not fit with 16 dwords nothing reads in front"
  (`lower.rs:4206-4218`). Host-computed words (`Other`) get indices after the layout's
  own (`lower.rs:4223-4251`).
- `slot`: the **title's root parameter index** (title root signature).
- `dword`: dword within that root parameter (for `Other`: kind-specific, below).
- `user_data_dwords()` = `(max index + 1)` rounded up to 4; 0 = no `b0` at all
  (`mod.rs:576-584`). "The root constants of each stage must cover
  `HostShader::user_data_dwords`" (`mod.rs:60-61`).

`RootType` (`S/native.rs:545-572`): `Constants` (raw 0), `Descriptor` (1, 64-bit root
view address), `Table` (3, "32-bit heap address of a descriptor table range"),
`ImmediateSampler` (4), `ResourceHeap` (5), `SamplerHeap` (6), `Other(n)`.

Only `Constants`, `Table` and `Other(_)` appear in `user_data`: heap bases read as the
constant 0 and a shader reading a root view's address as data is refused
(`lower.rs:4188-4192`: `ResourceHeap | SamplerHeap => 0`, `_ => Missing("a root descriptor")`).

### 1.2 Every kind of dword and its value

| `root` | value the host writes at `values[index]` | old code |
|---|---|---|
| `Constants` | title root-constant dword `dword` of root param `slot` (0 if unset) | `G/draw.rs:2304-2306` |
| `Table` | **byte offset of the table's first descriptor in its title heap**: `handle - heap.start`, where `handle` is the GPU handle the title set for root param `slot` and `heap` is whichever bound title heap contains it; 0 + warn if none. Replaced by `first*32` when the table was copied to dynamic slots (§3.4) | `draw.rs:2294-2303`, `2922-2928` |
| `Other(0x100)` `USER_MEMORY_BASE` | view-heap slot of the memory copies' raw-UAV run (title memory by address) | `draw.rs:2331-2333` |
| `Other(0x101)` `USER_VIEW_ADDRESS` / `0x102` (=+1) | lo / hi 32 bits of the title address where the buffer view at **dword `dword` of the table in root param `slot`** starts (`table + dword*4`); 0 + warn if none | `draw.rs:2362-2394`, `G/descriptor/host.rs:6408-6416` |
| `Other(0x103)` `USER_VIEW_BIAS` | `offset(address) & 15`: bytes the raw view bound for root view `slot` begins **before** the title address. "Asked for every root UAV" | `draw.rs:2346-2355`, `shader.rs:121-128` |
| `Other(0x104)` `USER_ROOT_ADDRESS` / `0x105` | lo / hi of the title address in root view `slot` | `draw.rs:2339-2345` |
| `Other(0x106)` `USER_DISPATCH_THREADS_X` | 0 at bind ("all of every group"); overwritten at a `DispatchX` counted in threads with the title's thread count X (§6.1). `dword` = group width | `draw.rs:2334-2338`, `4547-4562` |
| `Other(0x107)` `USER_MESH_SPLIT` | always 0; `dword` (4) = host groups per console group: the host multiplies the mesh group count by it | `shader.rs:143-149`, `G/pipeline/host.rs:757-761` |
| `Other(0x110..0x113)` `USER_RT_STRUCTURE+k` | 0 ("the host sets the dword to 0"); names the table slot/dword of RT structure k | `sites.rs:328-332`, `draw.rs:2359-2361` |
| any other `Other` | 0, warn once ("a host value this build does not know") | `draw.rs:2362-2365` |

Note: the `Table` value is title-heap bytes; the shader adds its own in-code offset and
`4*first`, then shifts: `>> 5` for views, `>> 4` for samplers (`S/emit/lower.rs:10603`,
`10643`). So title view slots must be 32 bytes and sampler slots 16 bytes
(`G/descriptor.rs:4-7`: "views 32 bytes and samplers 16, the size of RDNA 2's image and
sampler descriptors").

### 1.3 How the old engine fills `b0` at a draw (`G/draw.rs:2905-2946`)

Per stage with `user_data = Some((param, dwords))`:

1. `values = [0u32; dwords]` (stack array of 64, heap beyond).
2. For each `u` in `t.host.user_data`: `Other(kind)` → `host_word(...)`; `Table` whose
   slot was remade in dynamic slots this draw → `first*32`; else `user_value(...)`.
3. `Set{Graphics,Compute}Root32BitConstants(param, dwords, values, 0)`, skipped when the
   host list already holds identical values for that param (`HostArgs` memo).
4. Dwords not listed stay 0.

Title root state kept per list: `Root::{None, Table(u64 handle), Constants(Vec<u32>),
View(u64 address)}` separately for graphics and compute (`draw.rs:126-136`,
`2008-2052`). `SetGraphicsRoot32BitConstants(slot, n, values, offset)` merges into the
slot's vector (`draw.rs:2039-2052`).

---

## 2. Host root signature per pipeline

Built in `HostPipeline::make` (`G/pipeline/host.rs:590-739`), one per title pipeline,
serialized with version 1.1 (`host.rs:1363-1402`).

### 2.1 Stage order and visibility

`host.rs:553-565`: compute → `[(CS, ALL)]`; graphics → `[(MS, MESH) | (VS, VERTEX)]`,
then `(PS, PIXEL)` if present, then `(GS, GEOMETRY)` if present. Mesh+GS refused;
hull/domain/amplification refused ("only vertex, mesh, geometry, pixel and compute
stages are translated", `host.rs:534-552`). No PS is legal (PS bytecode left empty).

### 2.2 Parameters, in this order, per stage

For each stage k in the order above (`host.rs:600-739`):

1. If `dwords = user_data_dwords() > 0`: `32BIT_CONSTANTS { ShaderRegister 0,
   RegisterSpace USER_DATA_SPACE (0), Num32BitValues dwords }`, visibility = stage's.
2. For `root_cbvs`, then `root_srvs`, then `root_uavs`, each slot in the order the vec
   gives:
   - **ours** (`SLOT_STRIDES`, `SLOT_MEMORY` as SRV; `SLOT_FAULTS` as UAV) and every
     CBV: root descriptor `{ ShaderRegister slot, RegisterSpace 1, Flags DATA_VOLATILE }`.
   - title SRV / UAV with `bounded_root_srvs()` (default; `MUD_ROOT_SRV_DIRECT=1` turns
     it off): a **descriptor table of one range**, `NumDescriptors 1, BaseShaderRegister
     slot, RegisterSpace 1, Flags DESCRIPTORS_VOLATILE | DATA_VOLATILE, offset 0`.
     Reason (`host.rs:363-372`): "a mesh shader's vertex fetch has no record limit, and a
     read past the copy reaches whatever the host placed after it (memory it has freed:
     the device is removed, upstream PR #493)".
   - else root descriptor of that type, `DATA_VOLATILE`.
3. Host-RT extras (`rt::contract`, `rt::lift`): skip for the new AMD engine (AMD RT
   removal, see open questions).
4. Static samplers: for n, s in `static_samplers`: `ShaderRegister n, RegisterSpace 0`,
   visibility = stage's; filter `s.filter_for_host(OPTIONS19.AnisoFilterWithPointMipSupported)`
   then `sampler::sharpen().apply(...)` (§7, Q-sampler); address/bias/aniso/compare/
   border/min/max LOD from the struct.

Parameters are **not deduplicated across stages**: VS and PS each reading title root CBV
3 get two `b3, space1` parameters with VERTEX and PIXEL visibility. (The shader crate's
test harness `S/emit/host.rs:280-386` dedups with visibility ALL; the engine does not.)

Recorded per stage (`Stage`, `host.rs:374-394`): `user_data: Option<(param, dwords)>`,
`root_cbvs/root_srvs/root_uavs: Vec<(title slot, our param)>`.

### 2.3 Flags

`host.rs:1319-1324`, `1369-1383`: graphics → `ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT |
CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED | SAMPLER_HEAP_DIRECTLY_INDEXED`; compute → the two
heap flags only. No DENY_* flags. "Windows 10's in-box runtime stops at shader model
6.5 and refuses the directly indexed heap flags with 'Unsupported bit-flag set', so
every host pipeline is refused there" (`host.rs:1337-1343`): check at device creation.

Size: D3D12's 64-dword limit applies (constants 1 dword each, root descriptor 2, table
1). The old engine just lets serialization fail ("host root signature refused",
`host.rs:779-786`) for normal programs.

### 2.4 Caching (policy)

- Containers deduped by BLAKE3 of the bytes; translation once per container
  (`OnceLock`), via the disk cache keyed by `translation_fingerprint()`
  (`G/pipeline.rs:94-163`, `306-317`; `S/emit/mod.rs:491-518`).
- One root signature + PSO per **title pipeline object**, made by worker threads on
  first use (or early at creation), stored in the title pipeline's `Pending`
  (`G/pipeline/make.rs:52-70`, `G/pipeline.rs:846-883`). No separate root-signature
  cache; the PSO library name includes the serialized root blob (`host.rs:803`, `879`).
- `Translated` adds what the host reads besides `HostShader`
  (`G/pipeline.rs:166-188`, `322-356`): `threads` (compute group size from
  `StageIo::Cs`), `used: Vec<UsedResource>` (console used-resource list), `tables:
  TablePlan`, `stores`, `stores_by_address`, `image_stores`.
- Translator host settings **must be set before the first translation** (they are part
  of the translation and the cache key): `set_host_max_wave`, `set_host_rdna`,
  `set_host_no_byte_views` (`G/host.rs:1426-1450`), `set_view_heap_limit`,
  `set_raw_views` (`G/descriptor/host.rs:2952-2988`, called from `translate` at
  `G/pipeline.rs:309`): "a shader keeps the limit it was translated with, and the title
  makes 25 pipelines (their shaders translated at once) before it makes its view heap".

---

## 3. Descriptor tables → host heap indices

### 3.1 The 1:1 mirror

`G/descriptor/host.rs:1-6`: "Translated shaders index the heaps directly at the title's
descriptor positions, so each host heap keeps the title heap's order: slot `i` is made
from what the title wrote at slot `i`". Title heap: `index(handle) = (handle - start) /
step` with step 32 (views) or 16 (samplers), `index < count` (`G/descriptor.rs:106-119`).
Only shader-visible view/sampler heaps get a host heap; made lazily on first use with
pending writes replayed (`descriptor.rs:79-104`).

Old record format (policy, new engine may differ): a title view slot holds a 12-byte
record `[VIEW_TAG "vVIE", i, generation]` naming an entry in a global view table, or a
whole constant/placed view (`descriptor.rs:1170-1239`). The host slot is (re)made when a
draw's table entry finds the record changed (`HostHeap::mirror`, `host.rs:5871-5919`).

### 3.2 Host view heap layout (`G/descriptor/host.rs:2915-3131`)

| Range | Content |
|---|---|
| `[0, count)` | title slots 1:1 (`count` = title count, fitted if needed) |
| `[count, count+dynamic)` | dynamic slots (tables made afresh, root-view tables, memory run) |
| ... up to `null` | null |
| `null = view_heap_limit()` | **the null slot every clamped index reads** |
| `[RAW_TWINS + i]` (= `2^21 + i`) | raw twin of title/dynamic slot `i` (raw views on) |

- Size: probe once; with raw twins (default, `MUD_RAW_VIEWS`) heap = `2*2^21` and null
  slot = `2^21-1`; else `UNCAPPED_VIEWS = 2^21` (AMD) or `PORTABLE_VIEWS = 1_000_000`
  (NVIDIA cap) (`host.rs:2917-2988`, `3109`).
- Dynamic: `DYNAMIC = 2^18`, up to 4x where room (`MUD_DYNAMIC_SLOTS`) (`host.rs:2990-3038`).
  "2^16 ran out in the world"; "2^18 ran out in the title's bigger places ... up to 3,285
  of them refused".
- **Every slot starts null** (`host.rs:3266-3273`): "A slot never written is undefined:
  shaders reading one ... read a wild address." Twin range starts as null *buffer* views
  (`host.rs:3295-3308`).
- Sampler heap: always 2,048 slots, title samplers fitted to `min(count, 2047)`, slot
  2047 a permanent null point sampler "so `umin(index, 2047)` in `mudskipper-shader`
  never reads past smaller title sampler heaps" (`host.rs:3074-3099`).

### 3.3 What the shader does with the index (fixed)

`S/emit/shader.rs:599-662` (`heap_handle_at`):
- view index: `umin(index, VIEW_LIMIT)` unless the index is already bounded (a raw twin);
- sampler index: `umin(index, 2047)`;
- RDNA2 only: non-uniform-unmarked index → `WaveReadLaneFirst` first (pixel programs by
  default; §7);
- then `createHandleFromHeap(index, sampler, nonuniform)`.

Raw twin (`S/emit/lower.rs:10195-10232`): for a buffer read as raw bytes or as a picked
constant buffer (DXIL kinds 11/13) that was picked from the heap (`ResourceHeap`) or read
raw through a table: `index = umin(index, RAW_VIEWS-1) | RAW_VIEWS`. Reason
(`shader.rs:218-229`): "On AMD a raw load through a view that is not raw (typed,
structured, a constant buffer's) has no end: it reads whatever lies there, up to 4 GiB
on, and loses the device".

Heap-view *kind* the host must put at the index (`S/emit/mod.rs:43-56`): raw
(`R32_TYPELESS`+RAW flag) for dword loads/stores/atomics/unindexed typed-format loads;
structured with the used-resource stride when indexed; typed RGBA32 float for
`buffer_load/store_format`; texture atomics R32_UINT (32-bit) / R32G32_UINT (64-bit);
"must ... start at the console descriptor's base address ... whatever kind the title's
view description says". The old engine makes structured views raw whenever the bytes
start on 16 and are whole dwords, because "a raw read through a structured view gives
zeros on NVIDIA" (`G/descriptor/host.rs:6589-6611`, `6777-6798`), and makes the twin a
raw window starting `& !15` (`host.rs:6722-6746`).

### 3.4 Per-draw table handling (`G/draw.rs:5924-6284`, `5628-5688`)

`TablePlan` (`draw.rs:29-124`) groups the stage's `used` entries with `root == Table` by
title slot; descriptor number in the table = `table_offset_dwords / 8` (32-byte views).
Per group:

1. **Direct (default)**: the title's own slots are used; user data = title byte offset.
   For each used entry, `handle = table + table_offset_dwords*4`, host slot
   `heap.index(handle)` is mirrored and its resource made readable (states, uploads)
   (`table_entry`, `draw.rs:5628-5688`).
2. **Afresh in dynamic slots** when the table holds a CBV (unless every CBV in it is in
   title memory in place and 256-aligned, `MUD_CBV_DIRECT` on by default,
   `draw.rs:5690-5737`), or its range runs past the host's title slots
   (`needs_snapshot`, `draw.rs:110-123`). Then:
   - `n = max(max_dword/8, highest root-indexed descriptor) + 1`: "The whole range: a
     shader may index past the entries its used-resource list names (descriptor
     arrays)" (`draw.rs:6014`, `6196-6198`); refused if `n > DYNAMIC` or past the heap.
   - `first = host.dynamic(n)`; each slot k made from title slot `table + k*32`: a CBV →
     its bytes copied at submission into 256-aligned upload memory and a CBV made there
     (`fresh_constant`, `draw.rs:7703-7743`); another view → made as in the mirror; none
     → null.
   - user data for that slot = **`first * 32`** (host index × 32, so `>>5` gives `first`).
   - Out of dynamic slots → the draw is dropped (`made.push((slot, u32::MAX))`,
     `draw.rs:2870-2873`).
   - Memoized per list by (table address, n, hash of the records) (`draw.rs:6040-6093`).
   - Sampler tables and tables not on 32 bytes are never remade (`draw.rs:5992`).
3. **`root_indexed_views`** (`S/resource.rs:128-137`): `{table_slot, constant_slot,
   constant_dword, byte_offset, shift}` = a heap descriptor whose byte address is
   `table + byte_offset + (rootconst[constant_slot][constant_dword] << shift)`. The host
   evaluates `(byte_offset + (c << shift)) / 32` to include those descriptors in a
   remade table's range and make them readable (`draw.rs:5998-6014`). A group with any
   indexed view never stays direct for CBVs (`draw.rs:5702-5703`).

Heap binding order (`draw.rs:2757-2805`): "Heaps first: a root signature with directly
indexed heaps must be set after them, with both a view heap and a sampler heap bound."
A compute dispatch with no view heap that needs one (root SRV/UAV tables) gets a lent
title heap (`draw.rs:2748-2756`). Setting heaps forgets the root signature; setting a
root signature forgets all root arguments (`draw.rs:2804`, `2829`).

---

## 4. Root views: title address → host GPU address

The title sets root views by **address only (no size)**. Title memory is mirrored by
host buffers ("shadows"); `shadow.gpu(a)`, `shadow.offset(a)`, `shadow.left(a)` give the
host VA, the offset in the host buffer and the bytes left to its end.

| Kind | Old binding | Rules |
|---|---|---|
| Root CBV (`b<i>,1`) | root descriptor (`draw.rs:3008`) | `len = min(left, 64 KiB)`; if `gpu % 256 == 0` bind it after refreshing `len`; **else copy `len` bytes to upload scratch** and bind that (`root_view`, `draw.rs:1695-1727`). "the console needs 16" |
| Root SRV (`t<i>,1`) | one-view table: dynamic slot with a **raw view from the address to the host copy's end** (`root_srv_table`, `draw.rs:3163-3237`) | address on 16 → raw view at offset; with `USER_VIEW_BIAS` asked → view from `offset & !15`, length `left + bias`; not on 16 and no bias → **null view** ("a root SRV not on 16 bytes reads zeros"); unset → null view. Refresh `rootsize::span(size, left)` |
| Root UAV (`u<i>,1`) | one-view table, raw UAV from `offset - (offset & 15)`, length `left + bias` (`root_uav`, `draw.rs:3061-3161`) | the host copy must have `ALLOW_UNORDERED_ACCESS` else null; with `writes`, the range is marked GPU-written for copy-back to title memory |
| Direct mode (`MUD_ROOT_SRV_DIRECT=1`) | root SRV at `gpu - bias`; root UAV at `gpu - (offset & 15)`; draw dropped if nothing to bind (`draw.rs:3107-3118`) | |
| `SLOT_STRIDES` | root SRV = the heap's strides buffer VA (`heap_buffers`, `draw.rs:3239-3290`) | and **every buffer view of the heap made ready once per list** ("nothing tells us which of the heap's a computed index names") |
| `SLOT_MEMORY` / `SLOT_FAULTS` | root SRV / UAV of `memory::ready` | only programs that read title memory by address (RT builder / BVH walkers) |

Dynamic slots for root-view tables: one per `(heap, address | biased<<63)` per list,
returned at list reset (`draw.rs:3187-3200`). Sizes: "a root view has no size; constant
buffers are taken as 64 KiB (cut at their buffer's end), other views as all that is left
of their buffer. (They were taken as 1 MiB: 1,452 of the 2,021 mesh vertex streams of a
cutscene frame reach further ...)" (`draw.rs:1698-1703`).

Strides buffer (`S/emit/shader.rs:16-52`, `G/descriptor/host.rs:3159-3173`): one upload
buffer per host view heap of `SLOT_STRIDES_BYTES` (2^21×4 + 2^21×8 + 2^21×4 = 32 MiB),
zeroed: dword `i` = element stride of the buffer view in slot `i` (bits 0-29) with
`VIEW_INTEGER` (bit 31) / `VIEW_SIGNED` (bit 30); at `VIEW_ADDRESSES` two dwords per slot =
the view's title address; at `VIEW_SIZES` one dword per slot = bytes the view spans
(dynamic slots too: "every buffer read through such a table had a size of 0 ... no
face's skin moved", `host.rs:5376-5409`). Indices clamp to `SLOT_STRIDES_COUNT = 2^21`.

---

## 5. Graphics: input assembly, pairing, PSO

### 5.1 Title pipeline creation (`G/pipeline.rs:886-1036`)

- Plain graphics desc: stages VS, PS, DS, HS, GS (no state kept → "graphics state not
  kept (plain description)", no host pipeline: `host.rs:855-857`).
- Plain compute desc and `CreateComputePipelineStateX` (extensions ignored).
- **Stream** (`create_stream`): subobjects `type u32`, data at +4 (+8 if it holds
  pointers), sizes from `subobject()` (`pipeline.rs:950-985`). Console numbering: AS 23,
  MS 24 (PC 24, 25); 25-29 console-only hints skipped; 100-102 unknown size → rest ignored.

### 5.2 Graphics state taken (`GraphicsState::read`, `G/pipeline/host.rs:181-261`)

Defaults = D3D12 defaults (`host.rs:38-92`, cull BACK, depth LESS on). Per type:
8 blend; 9 sample mask; 10 rasterizer; 11 depth-stencil; 21 depth-stencil1 (keeps
`DepthBoundsTestEnable`); 12 input layout (names copied; `Format = pc_format(fmt)`);
13 IB strip cut; 14 topology **type**; 15 RT formats (`target_format(pc_format(f))`);
16 DSV format (`pc_format`); 17 sample desc.

Format stand-ins (`G/resource.rs:251-316`): `pc_format`: 118→45, 119→46, 120→47 (console
16-bit depth+8 stencil → D24S8 family). `target_format`: B5G5R5A1 (86) and B4G4R4A4 (115)
→ R8G8B8A8_UNORM (28), R9G9B9E5 (67) → R16G16B16A16_FLOAT (10), **only where the host
refuses RT+typed UAV for the format** (checked once with `CheckFeatureSupport`).

### 5.3 PSO description (`host.rs:964-1043`)

- `VS = code(0)`, `PS` by PIXEL visibility, `GS` = title GS, else rect GS, else none.
- `BlendState = host_blend(blend, targets)`: **blend off on integer RT formats** (if one
  description for all targets, split into independent copies) - "vkd3d-proton refuses
  such a pipeline with `E_INVALIDARG` ... and its draws are lost" (`host.rs:94-167`).
  `MUD_ALPHA_TO_COVERAGE=0` diagnostic only.
- Rasterizer, depth, sample mask, strip cut, samples: title's.
- `InputLayout`: title's elements (formats `pc_format`ed).
- `PrimitiveTopologyType`: console `19` (rectangles) and `32` (quads) → TRIANGLE; else
  the title's (`host.rs:359-361`, `986-991`).
- `NumRenderTargets`, `RTVFormats`, `DSVFormat` as read.
- Depth bounds: if asked and the host supports it, made as a stream with
  `DEPTH_STENCIL1` (`host.rs:1170-1231`); if unsupported, off with a warning ("its draws
  pass at every depth").
- Mesh: stream form `ROOT, MS, PS, BLEND, SAMPLE_MASK, RASTERIZER, DEPTH(1), RT_FORMATS,
  DSV_FORMAT, SAMPLE_DESC, PRIMITIVE_TOPOLOGY=TRIANGLE` (`host.rs:1233-1308`). The
  topology subobject is required for the pipeline library to load it back (debug
  messages 972/970/1323). Requires mesh-shader + SM 6.6 support (`host.rs:566-568`).

### 5.4 Pairing

The title's own VS (or MS) is paired with its own PS; there is no stub pairing in the
engine. `stub_vs`/`stub_ps` (`S/emit/host.rs:680-772`) are **test-harness only** (a VS
that writes zeros + `SV_Position` for a PS/GS's inputs; a PS writing target 0). A
pipeline without PS gets no PS. The translated PS signature (`OSG1`) gives 32-bit
outputs; VS output/PS input signatures are the console container's, "so the input
layout and stage linking are the title's" (`S/emit/mod.rs:64-66`).

Geometry: the title GS (GS half of merged ES+GS; 195 `GS_VoxelizeGeneric`) runs between
the container's hardware-VS program and the PS; its root constants have GEOMETRY
visibility (`mod.rs:77-87`). Rectangle pipelines (topology type 19) get
`rect_list_gs(vs_dxil, ps_dxil)` which "binds nothing" (`mod.rs:88-93`); if the host
refuses the pipeline with it, retried without (`host.rs:1036-1043`). With a title GS and
rectangles: warning, no rect GS (`host.rs:954-956`).

Mesh: "The console numbers groups in x only: the draw path passes the title's count as
`DispatchMesh(x, 1, 1)`" (`mod.rs:72-74`). Amplification is not supported.

### 5.5 Vertex and index buffers (`G/draw.rs:2633-2693`)

- `VertexView {address, size, stride}`, `IndexView {address, size, format}` (title
  addresses), 32 vertex slots (`draw.rs:138-152`, `2054-2070`).
- `p.slots` = bitmask of `InputSlot`s in the layout (`host.rs:311-316`). For each used
  slot: skip if address/size 0 or no host copy; refresh `size` bytes; bind
  `{gpu(address), min(size, left), stride}`. One `IASetVertexBuffers(0, views[..last+1])`.
- Index: no host copy → **draw dropped**; else `{gpu, min(size,left), format}`.
- Appended element offsets: next multiple of `min(4, element size)` after the previous,
  "where D3D12 (and vkd3d) place it" (`host.rs:318-347`; needed only for CPU rect
  expansion).
- Most title VS/MS fetch vertices themselves through root SRVs ("Vertex fetch",
  `S/emit/mod.rs:33-42`): the bounded one-view table matters most here.

### 5.6 Topology set on the list (`draw.rs:1958-1981`, `8052-8057`)

`IASetPrimitiveTopology` numbers are PC `D3D_PRIMITIVE_TOPOLOGY` except console 17
(rectangle list) → 4 (triangle list); 6 (fan), 18 (line loop), 19 (quad list), 20 (quad
strip) → 4 with a once-warning and **no index conversion** (lossy). Note two numbering
spaces: pipeline topology *type* 19/32 vs list topology 17/6/18/19/20.

Rectangles:
- with rect GS: draw as given (3 vertices per rectangle, triangle list);
- without: direct draws expanded on the CPU into 6 vertices per rectangle in scratch
  vertex buffers (`v0,v1,v2, v0,v2, v0+v2-v1` per element; `draw.rs:6436-6496`,
  `G/primitive.rs:1-56`), `DrawInstanced(vertices/3*6, inst, 0, first_inst)`;
- indexed rectangles without rect GS: not drawn (`draw.rs:6515-6520`);
- indirect rectangles: rect GS only; without it and without vertex inputs → first
  triangle only, with vertex inputs → not drawn (`draw.rs:6747-6760`).

### 5.7 Targets and fixed-function state

`set_targets` (`draw.rs:2072-2151`): RTV from the recorded view; a target with no host
texture but a described view **keeps its slot with a typed null view** ("left out, the
next live target would move into it and the pixel shader's outputs reach the wrong
targets"). Viewports, scissors, blend factor, stencil ref, depth bounds set on the host
list when the title sets them (memoized), replayed on a new host list after a cut
(`draw.rs:2228-2288`).

---

## 6. Compute and indirect

### 6.1 Dispatch (`draw.rs:4459-4595`)

- Pipeline must be compute; `bind(list, p, compute=true)` (same as graphics minus IA/OM).
- Group size: `Translated::threads` = `StageIo::Cs.threads` (`numthreads`), kept from
  the console; wave size declared only for lane-layout-dependent programs
  (`S/emit/mod.rs:4-6`; host must support it).
- **THREAD_DIMENSIONS**: `DispatchX(x, y, z, flags)` with `flags & 0x20`
  (`draw.rs:7027-7031`) counts **threads**: host groups = `ceil(threads / numthreads)`
  per axis (`dispatch_groups`, `draw.rs:7039-7042`); then if the program has
  `USER_DISPATCH_THREADS_X`, `SetComputeRoot32BitConstant(param, threads.x, word.index)`
  and the memo for that param is forgotten (`draw.rs:4544-4562`, `7044-7051`). "Taken for
  groups, a rehydration stage of the structure builder ran up to 64 times its threads
  and stored over the structures after its own". `MUD_THREAD_DIMENSIONS=0` disables.
- Mesh (`draw.rs:5311-5365`): `x *= mesh_split`; `DispatchMesh(min(x, 65535), 1, 1)`
  ("The host takes 65,535 groups in a dimension: more is undefined there").

### 6.2 ExecuteIndirect

Title side (`G/list.rs:2280-2341`, `G/signature.rs`): the title's command signatures
"hold one argument each: draw (stride 16), indexed draw (20), dispatch (12), mesh dispatch
(12), and the console's single-pass dispatch, type 105 (stride 12: the three group
counts; its flags live in the signature, the title passes none), run as a plain dispatch".
Kinds: PC numbering 0 draw, 1 indexed, 2 dispatch, 10 mesh; 105 → 2. A signature with
more than one argument (root-argument changes) is dropped and logged. Argument and count
buffers must be title buffers (address = buffer base + offset).

Host side (`draw.rs:6699-7024`):
- Pipeline kind must match (draw/indexed: graphics non-mesh; mesh: mesh; dispatch:
  compute).
- Host command signature: one argument of `kind`, `ByteStride = title stride`, **no root
  signature**, cached by `(kind, stride)` process-wide (`draw.rs:7121-7181`).
- Arguments `stride * max(max,1)` bytes and the 4-byte count must be in host copies.
- **In place** (`MUD_INDIRECT_CLAMP` default `title`, `G/indirect/in_place.rs:1-76`):
  run on the title's record in its host copy unless a possible writer was dropped in the
  last 2 s; mesh records stay clamped unless `MUD_MESH_RECORD_FIX=1` (the terrain writes
  `(n,0,0)`); split mesh programs and (non-AMD) dispatches > 65,535 in x stay clamped;
  unaligned records stay clamped.
- **Clamp** (`G/indirect.rs:1-238`): our compute pass copies active records into a
  device-local scratch at offset 0 before execution; then the host pipeline/root
  signature memo is reset (the clamp bound its own) (`draw.rs:6925-6926`). Bounds:
  draws with count ≥ 2^23 → (0,0); instances ≤ 2^26/count; dispatch per axis ≤ 65,535
  (x ≤ 2^20 on AMD, `widest`, `indirect.rs:272-288`: 67,440 tiles at 1440p); total
  groups > 2^20 → 0; mesh `x > 65535` → 0, `x *= split`, `(n,0,0)` → `(n,1,1)`
  (`ONE_DIM`); per-list budget 2^27 (groups ×64, mesh groups ×128); words after the
  counts copied as is.
- Then `prepare_with` / `bind` as for a direct call and `ExecuteIndirect(sig, max,
  scratch_or_copy, at, count_buffer, count_offset)`.

---

## 7. Quirks found by experiment (keep them)

Binding / heap:
1. **Clamp every view index to a null slot at the heap's end** (translation-time
   constant). `G/descriptor/host.rs:2946-2951`: "one that does not (AMD RDNA3, RX 7900
   XT) took a page fault and removed the device on entering the world: a compute
   program read view slot 16,777,088 (0xffff80) of a heap of 1,507,328".
2. **Raw twins for picked/raw buffers**, null buffer views by default (§3.3).
3. **Every heap slot starts null** (§3.2).
4. **Buffer views the host would refuse are left null**: "It removes the device for one
   it does not ... the title's heap holds views past their memory's end, of no
   elements, of typeless formats without the raw flag, with strides the host has no
   structured buffers for" (`host.rs:6613-6648`; stride ≤ 2048 and multiple of 4; raw
   starts on 16 bytes; first+count within the buffer). Component mapping forced to
   default (`host.rs:6840-6843`).
5. **Structured → raw views** (NVIDIA zeros; §3.3).
6. **`VIEW_SIZES` for dynamic slots too** (ped skinning, §4).
7. **Root SRV/UAV as bounded one-view tables** (PR #493, §2.2).
8. **Root views need the bias** (`USER_VIEW_BIAS`): "the structure builder's counters
   sit at addresses ending in 4 and c" (`shader.rs:121-128`).
9. **CBVs need 256-byte host alignment; the console 16**: copy or remake (`draw.rs:5913-5918`).
10. **Whole table range remade** (descriptor arrays past the used entries).
11. **Root views refreshed to the buffer end** (1 MiB cut left meshes "without bodies,
    exploded triangles").
12. **Typed null RTVs keep their slot** (§5.7).
13. Heaps before root signature; both heaps bound with directly indexed flags.

Pipeline:
14. **Integer RTs: blend off** (§5.3).
15. **Mesh stream must name TRIANGLE topology** (library reload; §5.3).
16. **Rectangle GS** for topology type 19; quads/fans/loops lossy as triangle lists.
17. Depth bounds via stream `DEPTH_STENCIL1`; off with a warning if unsupported.
18. **Static sampler sharpening only on anisotropic samplers** (`G/sampler.rs:193-217`,
    `MUD_ANISO` default 16): "Bilinear and trilinear ones are left alone: the game also
    reads data through them at a level it names (a depth pyramid's ...)"; comparison/
    min/max samplers untouched. Same rule for heap samplers.
19. Aniso-point-mip filter `0x54` needs `OPTIONS19.AnisoFilterWithPointMipSupported`,
    else `| 1` (linear mip) (`S/emit/sampler.rs:37-47`).
20. Immediate sampler decode shortcut: custom border colour → transparent black
    (`sampler.rs:79-81`).
21. RT/UAV-incapable 16-bit formats and R9G9B9E5 stand-ins (§5.2).
22. RX 9000: `amdgen` leaves out one mesh program by device id (`MUD_AMD_LEAVE_OUT`)
    after every crash stopped at its `DispatchMesh` (`G/amdgen.rs:18-23`); nothing on RX
    7000.

Translator settings that are AMD guards (fixed at translation; the host only feeds the
facts):
23. `MUD_HEAP_FIRST_LANE` (RDNA2 by device id): `WaveReadLaneFirst` of unmarked heap
    indices in pixel programs; "AMD's Windows driver for RDNA 2 ... makes a wrong address
    from `createHandleFromHeap` when the index is loaded per lane inside a pixel
    program's divergent code" (`S/emit/heap_first.rs:1-20`, `58-64`). Off on 7900 XTX.
24. `MUD_HEAP_NONUNIFORM` list (RDNA2: program `3e28ebd6128bd351`) (`heap_first.rs:92-113`);
    "marking every index of non-pixel programs made amdxc64 crash on an RX 7800 XT".
25. `MUD_SIZE_FROM_TABLE` (default on): amdxc64 crashes compiling a heap-picked
    `ByteAddressBuffer` size query followed by a read at an offset from it
    (`S/emit/shader.rs:54-68`) - so the `VIEW_SIZES` table is mandatory.
26. `set_host_rdna` (AMD with wave 32..64) enables RDNA float lowering (`mod.rs:399-419`).

Dispatch / indirect:
27. **THREAD_DIMENSIONS** (§6.1).
28. **Indirect x up to 2^20 on AMD** (tile lists of 67,440 groups).
29. **Mesh `(n,0,0)` → `(n,1,1)`** ("black beaches") unless the translator patch is on.
30. **RT builder all-or-none** (`G/pipeline.rs:358-381`): a builder stage that runs on what
    a dropped stage never wrote "computes its store offsets from garbage" (run 98).

---

## 8. Checklist for the new engine

Device / translator setup
- [ ] Query wave lanes, AMD/RDNA, device id → call `set_host_max_wave`,
      `set_host_rdna`, `set_host_no_byte_views` (RDNA2 rule incl. `amdgen` id table).
- [ ] Probe view-heap size once (`2*2^21` with raw twins) → `set_raw_views(2^21)`,
      `set_view_heap_limit(2^21-1)` **before any translation**; include
      `translation_fingerprint()` in the shader cache key.
- [ ] Check runtime accepts the directly-indexed flags (Agility SDK), SM 6.6, mesh
      shaders, OPTIONS19, depth bounds.

Heaps
- [ ] Host view heap: title slots 1:1, dynamic run, null slot at `2^21-1`, raw twins at
      `2^21+i`, all null-filled at creation (twins as null buffer views).
- [ ] Host sampler heap: 2,048 slots, 2047 null point sampler.
- [ ] Per view heap: strides/addresses/sizes buffer (32 MiB, zeroed), kept up to date for
      title and dynamic slots.
- [ ] Buffer views: validate (`buffer_view_ok` rules), structured→raw where possible, raw
      twin from `start & !15`, default component mapping; textures as described.

Pipeline (per title pipeline)
- [ ] Stage order `[VS|MS, PS?, GS?]` / `[CS]`; refuse HS/DS/AS, MS+GS.
- [ ] Params per stage: root constants `b0,s0` (if `dwords>0`), then CBVs (root desc),
      SRVs, UAVs (one-view tables for title slots, root desc for 253/254/255), static
      samplers `s<n>,s0`; stage visibility; no cross-stage dedup; flags as §2.3.
- [ ] Graphics state from the stream with `pc_format`/`target_format`; integer-RT blend
      fix; topology type 19/32 → TRIANGLE; rect GS for 19; depth bounds stream; mesh
      stream with TRIANGLE.
- [ ] Keep `Translated.threads`, `used`, `TablePlan`, `mesh_split`, `slots`.

Per draw/dispatch (tape replay)
- [ ] Heaps → root signature → PSO (memoize each; root-sig change clears args).
- [ ] Tables: direct (title offset) or remade in dynamic slots (`first*32`) for CBV
      tables / past-host ranges / root-indexed ranges; CBVs to 256-aligned copies.
- [ ] Fill `b0` exactly per §1.2; one `Set*Root32BitConstants` per stage.
- [ ] Root CBV: 256-aligned host VA or 64 KiB copy; root SRV/UAV: raw one-view table
      with bias rules, null on unset/unaligned; `SLOT_STRIDES` → strides buffer.
- [ ] VB/IB from title addresses → host copies; slot mask from layout; IB missing → no draw
      (new engine: wait/flag, never silent).
- [ ] Topology mapping incl. rectangles; typed null RTVs.
- [ ] DispatchX THREAD_DIMENSIONS; mesh split and 65,535 cut.
- [ ] ExecuteIndirect: one-argument signatures, 105→2, host signature by (kind, stride),
      clamp or in-place per §6.2, reset pipeline/root memo after the clamp.

Tests on this PC (no game)
- [ ] Translate a small CS/VS/PS through `translate`, build the root signature by these
      rules, run with known root constants/tables and read back (the shader crate's
      `emit/host.rs` harness shows the shape).
- [ ] `user_value` table offset for view and sampler heaps; dynamic `first*32`.
- [ ] Clamp: index past heap reads the null slot (no device removal).

---

## 9. Open questions

1. **RT on AMD**: the AMD RT removal plan deletes host RT. Do we refuse (and how: wait
   forever is not allowed by "never drop a draw") programs whose `HostShader` has
   `SLOT_MEMORY`/`SLOT_FAULTS`/`USER_MEMORY_BASE`/`USER_RT_STRUCTURE` (the builder and
   BVH walkers), or port `memory.rs` (directory, arenas, faults) too? This decides
   whether `memory::ready` is in scope.
2. **"Never drop a draw" vs the old drops**: missing IB copy, out of dynamic slots,
   unbound root UAV in direct mode, indexed rectangles without GS, multi-argument
   indirect signatures, HS/DS/AS pipelines. Which become waits, which become counted
   faults?
3. **Descriptor record format**: keep the old 12-byte record in title slots (titles copy
   descriptors as bytes) or a new scheme? The table-key memo and `mirror` depend on it.
4. **CBV tables**: keep "remade per draw with copied constants" (≈23,000 CBVs/frame) as
   the baseline, or start from `MUD_CBV_DIRECT` + `MUD_TITLE_CBV_ALIGN` (title constants
   on 256)? `MUD_PORT_CBV` (raw constants) is a translator switch and changes the
   contract (CBVs read via raw twins/root SRVs).
5. **Root SRV size**: bring up to date to the buffer end (old default) or use the
   engine's size (`MUD_ROOT_SIZES`, off)? Affects upload cost of mesh streams.
6. **Indirect clamp default**: in place (`title`, unrecorded default; listed as a suspect)
   or clamp every record? The clamp pass costs ~2 ms/frame of full waits.
7. **Lossy topologies** (fan, line loop, quad list/strip as triangle list without index
   rewrite): seen in the title? If so, convert indices.
8. **Root signature size**: none of the title's non-builder programs is known to exceed
   64 dwords with per-stage (non-deduped) CBV params; should the new engine dedup
   identical title root views across stages with visibility ALL to save dwords?
9. **Root signature cache**: one per title pipeline (old) vs a cache keyed by the
   serialized blob (fewer objects; same driver dedup)?
10. **Sampler tables** never remade: a title sampler table past slot 2047 reads the null
    sampler. Is any title sampler heap larger than 2,047?
11. `rect_list_gs` refusal fallback and `GS + rectangles` warning: seen on AMD?
