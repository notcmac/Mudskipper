# Build spec: descriptors, host side (old engine as reference)

Scope: how `crates/mudskipper-gpu` turns the title's descriptor records into host D3D12
descriptors, and what the new engine (`crates/mudskipper-amd`) must do the same, better,
or not at all. The title-facing ABI (heap object, strides 32/16/128/128, `vVIE`/`vRTV`/
`vDSV` record formats, placement trailer, view-description layouts, copies, title raw
stores) is in `abi-device.md` section 4 and is **not repeated here**.

Paths below are relative to `crates/mudskipper-gpu/src/` unless noted. `host.rs` alone
means `descriptor/host.rs` (11,087 lines); the device-level `host.rs` is written
`../host.rs`. Quotes are short and verbatim from comments.

Notation: "title slot i" = descriptor `i` of a title heap (address `start + i*stride`);
"host slot i" = descriptor `i` of the host shader-visible heap behind it.

---

## 1. Title records → host descriptors: heaps, sizes, index mapping

### 1.1 One host shader-visible heap per title shader-visible heap

- Only title heaps with `flags & 1` (shader visible) and kind 0 (views) or 1 (samplers;
  kind 4 rewritten to 1) get a host heap (`descriptor.rs:83-103` `Heap::host`). RTV/DSV
  and non-visible heaps never do; their records are read back only when a command names
  the handle (section 4) or when copied into a visible heap.
- The host heap is **made late**, on first use, not at `CreateDescriptorHeap`:
  "a host view heap the size of the title's costs over 100 MB of commit, which its boot
  needs for its page pool" (`descriptor.rs:78-80`). Writes before then are queued as
  slot indices in `Heap::pending` and replayed under the same lock before the `OnceLock`
  is published (`descriptor.rs:90-101`).
- Every visible title heap is registered in `SHADER_HEAPS` (start, end, heap ptr) under an
  `RwLock` (`descriptor.rs:132`); placed visible heaps also get a 64 KiB-page write watch
  (`crate::watch::track(start, size, true)`, `descriptor.rs:2338-2341`) and, with
  `MUD_PORT_DESCRIPTORS=1`, store-marking (section 2.4).
- "Lent heap": a list that binds no title view heap but whose shaders index the heap
  gets the title's **largest** view heap (`descriptor.rs:868-883`, `MUD_LENT_HEAP`, on).

### 1.2 Sizes (view heaps)

Decided once by `probe_view_limit` (`host.rs:2952-2999`), **before the first shader is
translated**, because translated shaders bake in the clamp: "the title makes 25
pipelines (their shaders translated at once) before it makes its view heap".

| constant | value | meaning (`host.rs`) |
|---|---|---|
| `PORTABLE_VIEWS` | 1,000,000 | tier 1/2 limit; NVIDIA caps here (`:2917`) |
| `UNCAPPED_VIEWS` | 2^21 = 2,097,152 | every view heap on hosts that take more (AMD) (`:2923`) |
| `RAW_TWINS` | 2^21 | raw twin of slot `i` lives at `2^21 + i` (`:2927`) |
| `DYNAMIC` | 2^18 = 262,144 | per-draw table slots after the title's (`:3001`) |

Probe order: try a heap of `2*RAW_TWINS` (4,194,304) → raw twins on
(`set_raw_views(2^21)`), null slot = `2^21 - 1`; else try `2^21` → null slot `2^21-1`;
else 1,000,000 → null slot 999,999. Then `set_view_heap_limit(views - 1)` (`:2973-2997`).

Heap layout (`HostHeap::new`, `host.rs:3055-3170`):

```
[0, count)                         title slots, 1:1 mirror (count = title heap count, or fewer if capped)
[count, count + dynamic)           dynamic slots (fresh per-draw tables)
[count + dynamic, null]            null descriptors; slot `null` is the clamp target
[2^21, 2^21 + count + dynamic)     raw twins (only with raw twins on)
```

- Title heap in the retail game: "a little over 1,000,000 views" (`host.rs:2919`).
  Highest title slot seen in use: ~720,000 (`host.rs:2994`), 475,711 on a later walk
  (`host.rs:3026`). There is no remapping: "descriptors past the host's limit are left out
  … They read the null slot instead" (`host.rs:3101-3104`).
- Dynamic count on uncapped hosts: `(null - count).min(MUD_DYNAMIC_SLOTS or 4*DYNAMIC)
  .max(DYNAMIC)` (`dynamic_slots`, `host.rs:3013-3020`): 2^18 ran out at 27-35k
  tables/frame ("up to 3,285 of them refused"). Capped hosts get 393,216
  (`capped_dynamic_slots`, `host.rs:3035-3038`).
- **Every slot starts null** (`fill_null`, `host.rs:3280-3325`): "A slot never written is
  undefined: shaders reading one … read a wild address." Done by making one null in a
  CPU-only 64K block, doubling it with `CopyDescriptorsSimple`, then copying the block over
  the heap. Twins region gets null **raw buffer** views, the rest null 2D SRVs.
- Side buffers per view heap: the `SLOT_STRIDES` table (upload buffer of
  `SLOT_STRIDES_BYTES` = per slot: stride/kind dword, title address (2 dwords), byte size;
  `mudskipper-shader/src/emit/shader.rs:26-52`), optionally mirrored in card memory
  (`MUD_STRIDES_ON_CARD`). Shaders that pick buffers by computed index read the element
  stride from it, because "The console's descriptor holds that stride … the program's code
  does not say it" (`emit/shader.rs:19-24`).

### 1.3 Sampler heaps

Always 2,048 host slots; title slots `min(count, 2047)`; **slot 2047 is a permanent null
point/clamp sampler**, so the translator's `umin(index, 2047)` never reads past a smaller
title heap (`host.rs:3081-3093`, `null_sampler` `host.rs:3334-3348`). No dynamic slots, no
twins, no write watch in practice (placed sampler heaps would be watched, none seen).

### 1.4 Title slot address → host index

- Title handle = address; host index = `(handle - title_start) / stride`, bounds
  `< desc.count` (`Heap::index`, `descriptor.rs:114-119`). Slots with
  `index >= host.count()` are dropped with a one-time warning (`host.rs:5876-5890`).
- Root descriptor table (title GPU handle = an address in a title heap): host GPU handle
  = `host.gpu_handle((table - heap.start) / 32)` (`draw.rs:4954`, `:4975`); a table not
  on a 32-byte record boundary is not made afresh (`draw.rs:5991`).
- Translated shaders index `ResourceDescriptorHeap[]` with the title's own slot numbers
  ("Translated shaders index the heaps directly at the title's descriptor positions, so
  each host heap keeps the title heap's order", `host.rs:1-6`), **clamped** with
  `umin(i, null_slot)` from `VIEW_LIMIT` (`emit/shader.rs:202-216`). Why: "NVIDIA hung on a
  view index past the heap; … AMD RDNA3, RX 7900 XT took a page fault and removed the
  device … read view slot 16,777,088 (0xffff80) of a heap of 1,507,328" (`host.rs:2943-2950`).
- Raw twins: "On AMD a raw load through a view that is not raw (typed, structured, a
  constant buffer's) has no end: it reads whatever lies there, up to 4 GiB on, and loses
  the device … a texture's descriptor read as a buffer's is a wild address"
  (`emit/shader.rs:221-231`). Twin `i` = raw view of the same bytes for buffer views,
  a CBV again for CBVs, null raw view otherwise.

### 1.5 Null descriptors

| case | null made (`host.rs`) |
|---|---|
| no view / unknown kind | `null_view`: R8G8B8A8_UNORM 2D, 1 mip (`:8234-8258`) |
| buffer SRV (resource is buffer or desc dim 1, placed buffer) | `null_buffer_view`: R32_TYPELESS raw, 1 element (`:8175-8200`) — "a null 2D view where the shader expects a buffer is a mismatch the hardware does not survive in general" (`:8044-8047`) |
| texture SRV with a description | `null_like`: the title's dimension, 1 mip/slice, RGBA8 (`:8205-8232`) |
| UAV | R32_UINT buffer or `null_uav_desc(dimension)` of the title's dimension; 2D vs 3D mismatch was a GBV error ("the world's wind field … 2026-11-24", `:8082-8121`) |
| CBV | `CreateConstantBufferView(BufferLocation 0)` (`:8066-8070`) |
| sampler | point/clamp, MaxAnisotropy 1, NEVER (`:3334-3348`) |

The two common nulls are made once in a CPU-only heap and **copied** (`MUD_NULL_COPY`,
`:8123-8172`): "11,000 slots a frame went null on the heap-view threads alone".

---

## 2. Learning slot contents, and when host slots are (re)written

### 2.1 Device calls (Create*View, CopyDescriptors*)

- `record(handle, view)` writes the 12-byte `vVIE` record, then `mirror(handle)`
  (`descriptor.rs:1880-1890`). `mirror` finds the visible heap by range, computes the
  index, marks port-2, and calls `HostHeap::mirror(index, handle, for_draw=false)` (or
  queues the index if the host heap is not made yet) (`descriptor.rs:138-165`).
- Copies: bytes are moved by `titlewrite::put` (memmove), then **each destination slot is
  re-mirrored** (`copy_simple`, `descriptor.rs:2195-2216`).
- `HostHeap::mirror` (`host.rs:5875-6142`) is the one place a title slot is (re)made:
  1. Quick path: per-slot `quick` key (= `generation<<32 | i`) equal and record still live
     → return (no lock). "15 % of a recording thread's time in the opening, profile cpu-1"
     (`:5904-5907`, `MUD_QUICK_MIRROR`).
  2. Take the slot's stripe lock (`Made`, 16,384 padded locks, `host.rs:100-152`).
  3. Record not a live view → if it showed something, `make_null` and clear; done.
  4. Key changed → decide **now / later / keep old / stand-in** (2.3) and make it through a
     per-thread **staging slot** copied in (2.6).

### 2.2 Raw title writes: write watch and the heap sync pass

The title's placed visible view heap **is its frame allocator**; per-draw tables are
built there by raw 32-byte stores (abi-device 4.7). The old engine finds them in
`sync_heaps` (`descriptor.rs:405-674`), before every submission:

- "Upstream VIctory 86a5ed6 … counts 1,300 to 14,400 such slots a frame … without it those
  host slots stayed null, or went on showing what they showed before" (`descriptor.rs:398-403`).
- Take the watch's changed 64 KiB pages (`written.take`), split per page, and on worker
  threads compare each 32-byte record with a private copy of what was last seen
  (`Copied::changes[_in_place]`, `host.rs:7803-7890`); only changed records go on.
- Changed record triage (`descriptor.rs:530-570`):
  - slot read through a draw's table in the last `COPIED_FRAMES`=8 frames → **left to the
    draw** (`copied_tabled`, `host.rs:5842-5851`): the draw makes what it reads;
  - CONSTANT/PLACED record (buffer or placed texture) → **waits** `COPIED_GRACE`=4 frames
    for a draw (`copied_wait`/`copied_before`, `host.rs:5853-5872`, `:2186-2190`), then
    mirrored as index-picked;
  - not a view and slot shows none → skipped ("32,000 of 41,000 a frame on the water");
  - else mirrored.
- Runs on its own thread `mudskipper-heap-sync` (`MUD_HEAP_SYNC_ASIDE`, `descriptor.rs:178-293`)
  plus early rounds every 4 ms while submissions come (`MUD_HEAP_SYNC_EARLY`); a
  submission waits for "its" round (`SyncedHeaps::drop`, `descriptor.rs:380-398`).
- Switches: `MUD_HEAP_SYNC=0` off, `=all` mirror every new record immediately (old way).

### 2.3 Buffer and texture views: made lazily, not at write

A write of a slot does **not** always make its host descriptor (`host.rs:5944-5953`):

- **Buffer views** (CBV, buffer SRV/UAV, placed buffer: `View::is_buffer`,
  `descriptor.rs:1159-1170`) get a host slot only when something reads them: a draw via a
  table (`mirror(.., for_draw=true)`, `draw.rs:1798`, `:4168`, `:5668`) or the buffer
  pass for shaders that pick buffers from the whole heap (`buffer_slots`, `host.rs:5103`;
  triggered by a shader having the `SLOT_STRIDES` root SRV). The host copy of the buffer
  memory (`crate::shadow`) is only fresh at draw time, so making the view earlier is
  pointless.
- **Texture objects without a host copy** (`resource::host_waits`) leave the slot waiting
  (`WAITING`, `descriptor.rs:1605-1616`): the title writes each texture's views when it
  creates the texture, so "making those host slots would make every host copy at once".
  Made when the texture gets its copy (`texture_made` → `make_waiting_of`, run by the
  submitting thread before the list runs, `descriptor.rs:1743-1878`), or when the same slot
  is written again in a later frame (`MUD_WAITING_AGAIN`, on: "the glass showed the
  stand-in (dull grey discs over the lamps) every other frame", `descriptor.rs:1617-1634`),
  or >64 slots wait (`wait_for`, `:1757-1831`). Targets/UAV-written textures are **not**
  made early (`MUD_WAITING_AGAIN_TARGETS`/`_WRITES` off: +1.7-2.6 GB of empty copies).
- **Placed textures** (`View::Placed`, non-buffer): resolved through
  `resource::texture_at(address, desc)` to a texture object made for that memory, then
  shown as an SRV of it (`placed_texture`, `host.rs:8010-8025`). They wait unless
  `known_now` says the host copy already holds what title memory holds
  (`MUD_SHOW_KNOWN`, `host.rs:6144-6161`). Index-picked texture slots are brought up to
  date by the **texture pass** from a per-heap queue (`TextureShards`,
  `texture_slots_due`, `host.rs:3679`), which de-prioritises slots tables read
  (`TABLED_FRAMES`=240, `TABLED_GRACE`=8, `host.rs:2175-2190`).
- Placed **UAVs of textures are not mirrored** (null; "writes through it are lost",
  `host.rs:7536-7568`). Placed SRV with address 0 = null until rewritten (`:7546-7556`).

### 2.4 `MUD_PORT_DESCRIPTORS` (renderer port #2), off by default

`port_descriptors.rs:1-36`: the title's six record stores (+0x4d9efd0, +0x4eec8e0) are
patched by the loader to set a byte per slot and per 128-slot chunk in `MARKS`
(`:117-135`); `sync_heaps` takes marked runs instead of changed pages
(`descriptor.rs:459-476`). Fallback: a few watched pages a frame are still read whole and
unmarked changes are counted (`missed`). Replaced "~290 pages, ~600,000 slots, 15-16 ms a
frame of the heap-sync thread, 5-7 of it asking the watch" (`port_descriptors.rs:14-16`).
`MUD_TABLE_FILL=1` marks whole tables from the title's layout (`table_slots`, `:46-74`).
Only the first placed visible view heap is adopted (`adopt_now`, `:163-170`).
Its stated hole: a slot overwritten with non-view data and no mark "keeps showing its old
view on the host until the fallback looks at its page" (`:31-34`).

### 2.5 Generations, staleness, delayed free

- Table-entry records carry a generation; `forget(resource)` (title Release) bumps every
  entry naming the resource and publishes 0 for lock-free readers
  (`descriptor.rs:1892-1932`, `view_at` `:1934-1966`, `GENERATIONS_SEEN` `:1987-2036`).
  A stale record resolves to `None` → the host slot is made null on its next mirror.
  Constant/placed records name address+size/shape whole and never go stale.
- Each host slot **holds a reference** to the host resource it views (`kept`,
  lock-free `AtomicPtr` per slot, `host.rs:200-213`); replacing it **retires** the old
  one (`keep`, `host.rs:5478-5500`) via `../host.rs:890 retire_resource`, which drops it
  only after every submission started by then has finished (+ `bury_lag`, "about two
  frames"). Reason: "shaders index heaps directly, so a slot the title has not rewritten
  since it released the resource may still be read, and a freed host resource read there
  is a GPU page fault".
- **Host descriptors are overwritten in place while lists in flight may read them.**
  There is no per-frame heap versioning: the console does the same (the title's allocator
  recycles table slots "two frames later", `descriptor.rs:1623`). Protections kept:
  - **staged copy** (`MUD_VIEW_COPY`, `staged`, `host.rs:6240-6330`): build each descriptor
    in a per-thread CPU-only heap and `CopyDescriptorsSimple` it in: "an RX 7900 XTX saw a
    texture of no size in 4 % of its reads of slots whose views a thread made over and over
    (the driver clears the descriptor and fills it step by step), and none in 8,500
    million with the same descriptors copied, three times as fast"; "three device losses
    of 2026-11-25 … were reads of memory no view names".
  - **show new later** (`MUD_SHOW_NEW_LATER`, on, `host.rs:426-445`, use `:6015-6078`): a
    slot that would show a host texture created after submissions still in flight began
    keeps its old picture (or the stand-in) and flips (`FLIPS`, `texture_slots_flip`) when
    those have finished. Cause: device losses "were all page faults at the first byte of a
    texture in a block made that millisecond, its slot changed "at once" while lists sent
    before read that slot by index".
  - **dynamic slots** are owned by a list until it is reset; before reuse they are nulled
    (`MUD_NULL_RELEASED`, `host.rs:10137-10147`; `null_range` `:10199-10234`): "Without it a
    slot given back shows what its list held, freed later, to a shader that picks a slot by
    a wrong index (session n02)". Lists hold the resources their fresh tables show
    (`MUD_LIST_HOLDS`, `Held`, `host.rs:10126-10136`).
  - CBVs in dynamic slots hold their scratch buffer too ("session n02 lost the device to a
    page fault in the memory of three freed ones", `host.rs:5643-5649`).

### 2.6 "Slot keeps old picture" rules (texture streaming)

When a texture slot is rewritten and the new view must wait (`later`), the slot may keep
showing what it showed (`host.rs:5954-6013`), classified by `Kin`
(`host.rs:7644-7706`): `Same` (another view of the same placed texture: kept always,
`MUD_KEEP_VIEWS`), `Moved` (same description, other address: kept if sampled bytes match,
`MUD_KEEP_MOVED`, `SafeKeep` watches the old copy), `Sized` (same format/shape, other size:
kept by `keeps_shown` or byte-checked with `MUD_KEEP_SIZED_CHECKED`), `Other` (same
dimension, other texture: `MUD_KEEP_OTHER`, off, max 1,000 ms), `None`. Otherwise the slot
gets the **gray stand-in** (`neutral_for`, 1x1 0x80 gray, alpha 1 with
`MUD_STANDIN_OPAQUE`; per dimension with `MUD_NEUTRAL_KINDS`) or a **null view**
(zeros) for data formats (`gray_fits`, `host.rs:771-801`: float/16-bit-unorm 1-2 channel,
depth, SNORM stay null; integer formats null). Stand-in only for textures the title fills
(`waits_gray`, `host.rs:741-751`), not for targets ("passes that read their own last
picture (exposure, history, depth) start from that").

Levels on demand: a texture shown from its first level with memory
(`resource::first_shown` → `tiles::show_from`), host copies of levels from `base` only
(`from_base`), prefilled stores (`show_prefilled`) (`host.rs:7380-7413`, `:7580-7630`): "a
level without memory reads zeros: a black texture".

---

## 3. Host SRV/UAV/CBV/sampler from console descriptions

Entry: `make_twinned(view, at, twin)` (`host.rs:7275-7578`).

### 3.1 SRV of a resource object (`View::Shader`)

1. RT structure view → host TLAS or empty (`rt::bind::structure_view`).
2. `MUD_FORMAT_VIEWS` R9G9B9E5 light texture special case (`formatviews`).
3. Texture with host copy (`resource::host_copy`): `srv_desc(words)` = the 40-byte PC
   layout with **only word 0 remapped by `pc_format`** (`host.rs:6335-6344`), then `fits`
   (`host.rs:7035-7096`):
   - refused if the host copy denies SRV or is a typed depth format (`DEPTH_FORMATS`
     `[(20,19),(40,39),(45,44),(55,53)]`, `resource.rs:666`: depth textures read by shaders
     are created typeless);
   - typeless host copy: view format must be given, else refused;
   - view format whose `target_format` stand-in is the copy's format → use the copy's format;
   - other family → refused ("view format of another family");
   - otherwise the view is **forced to the copy's own format**, except sRGB/linear twins with
     `MUD_TYPED_SRGB_VIEWS=1` (off) on cards with `CastingFullyTypedFormatSupported`.
   - first-level/base/prefilled adjustments (2.6). Null desc = resource default view.
4. Buffer object: `buffer_srv(data, len, desc, at, twin)` (`host.rs:6748-6880`) on the host
   copy found by `shadow::find_with`: `FirstElement` moved by the copy's offset; structured
   views turned raw where the window allows (`raw_window`); raw views starting off 16 bytes
   become structured stride-4 (`MUD_DWORD_VIEWS`); `buffer_view_ok` refuses what the host
   would reject ("left null"); **component mapping forced to default** ("The console has no
   component mapping"); twin = raw R32_TYPELESS of the same bytes.
5. Anything else → `None` → null of the right kind (section 1.5) or stand-in.

### 3.2 UAV

Texture: `host_resource`; **depth textures get their colour twin** (`twin_resource`, or
`twin_plane_resource` for the depth plane of a depth-stencil texture) and `twin_uav` maps
the view (R16_UNORM / R32_FLOAT, stencil plane R8_UINT) (`host.rs:7461-7487`,
`resource.rs:417-443`, twin creation `resource.rs:540-605`: 16-bit console D/S 118-120 →
R16 typeless 53, else R32 typeless 39). `fits(.., unordered=true)` maps sRGB view formats to
linear (`SRGB = [(29,28),(91,87),(93,88)]`, `resource.rs:648`) — host copies of sRGB UAV
textures are created typeless (`resource.rs:3915-3919`). Counter resource is ignored.
Buffer: `buffer_uav` like 3.1(4). "what shaders write stays in the host copy; title memory
… does not see it" (`host.rs:6880-6882`).

### 3.3 CBV

`shadow::find_with(address, size)` → host copy; GPU address must be 256-aligned (else null,
once-logged); size → `constant_bytes` = `min(size, 64 KiB)` rounded up to 256 ("The host
removes the device for a larger view, and the title's heap holds such sizes in slots it does
not use", `host.rs:7192-7199`). Twin = the same CBV. Port 5 (`MUD_PORT_CBV`, off): raw twin.

### 3.4 Placed views (0x230/0x238)

`View::Placed(unordered, resource_desc[14], view_desc[16])`; address = `desc[10] |
desc[11]<<32` (`host.rs:7524-7575`):
- texture (`resource[0] != 1`), SRV → `placed_texture` → SRV of `texture_at(address, desc)`
  (identity = address + resource words 0, 2..12; words 1 and 13 are filler,
  `same_placed_texture` `host.rs:7996-8007`);
- texture UAV → **null, not mirrored** (shortcut; logged);
- buffer: width = `resource[4] | resource[5]<<32`; len 0 → null ("#70: such views were in
  flight at device removals"); else `buffer_srv`/`buffer_uav` with `desc[..10]`.
- Shapes are interned after normalising stack garbage (abi-device 4.5).

### 3.5 Formats

- `pc_format` (`resource.rs:253-260`): **118→45, 119→46, 120→47** (console 16-bit depth +
  8-bit stencil, 3 bytes/texel, stand-ins are the 24/8 formats). Applied to view words 0 and
  to resource creation.
- `target_format` (`resource.rs:276-326`): stand-ins **only where the host refuses
  RENDER_TARGET + TYPED_UAV**, probed once: 86 (B5G5R5A1) → 28, 115 (B4G4R4A4) → 28,
  67 (R9G9B9E5) → 10 (RGBA16F). Applied to resources with target/UAV flags
  (`resource.rs:3905-3908`), and to RTV/DSV formats.
- Console-only 116/117 (10-bit float colour), 189 (signed 10-bit), 190 (two 4-bit
  channels), 191 (24/8 colour): sized in `element` (`resource.rs:135-152`) but **no host
  mapping anywhere** in the old engine (grep finds none) — such textures/views fail host
  creation and read null. See open questions.
- Typeless families: `family` (`resource.rs:612-645`); 87→90, 88→92 special-cased.

### 3.6 Samplers

PC `CreateSampler` (13 words) → host desc as is, then `sharpen().desc` (`host.rs:7495-7505`).
Console `CreateSamplerX` (27 words) → `sampler::console` (`sampler.rs:120-135`) →
`Fields::host` (`sampler.rs:30-82`):

| host field | rule |
|---|---|
| filter | aniso if `mag>=2 \|\| min>=2` → `0x55` (ANISOTROPIC, linear mip even if console mip is point/none); else `linear(min)<<4 \| linear(mag)<<2 \| (mip==2)`, `linear(f) = f==1\|\|f==3` |
| reduction (bits 7-8) | mode 1 → MINIMUM (2), mode 2 → MAXIMUM (3), else COMPARISON (1) iff compare ∈ 2..=7 (LESS..GREATER_EQUAL, incl. NOT_EQUAL); NEVER/ALWAYS/0 → plain |
| address U/V/W | 1-5 as is; 7, 8 → MIRROR_ONCE; 6 (half border) and anything else → CLAMP (`sampler.rs:88-96`) |
| MipLODBias | w11, NaN→0, clamp [-16, 15.99] (secondary bias w12 ignored) |
| MaxAnisotropy | aniso ? `w13.clamp(1,16)` : 1 (w14 bias, w15 threshold ignored) |
| ComparisonFunc | w16 if comparison, else NEVER |
| BorderColor | w17-20 as floats |
| MinLOD | w9, NaN→0, ±inf → ±FLT_MAX |
| MaxLOD | **mip none (w3==0) → MinLOD** ("Without a mip filter the console clamps sampling to `min_lod`"); else `max(w10 (NaN→MinLOD), MinLOD)` |

`Sharpen` (`sampler.rs:137-219`): `MUD_ANISO` default **16** (`0`/`off` = game's), raises
`MaxAnisotropy` to ≥16 **only on samplers whose filter has the 0x40 anisotropic bit and no
reduction bits**; `MUD_MIP_BIAS` (-2..2, default 0) adds bias on the same samplers when
`MaxLOD > MinLOD`. Reason (doc + memory note): bilinear/trilinear samplers also read data at
a named level ("a depth pyramid's, for what hides what"); sharpening them "left things unseen
or seen through". Same rule applies to the translator's static samplers (root signatures).
Kind 4 "unbounded samplers" heap: plain sampler heap; border-colour table not modelled.

---

## 4. RTV / DSV

- Records are 40 bytes in a 128-byte slot: tag, described flag, resource pointer, 6 desc
  words (abi-device 4.4). No host descriptor is made at Create*View
  (`descriptor.rs:1097-1129`).
- At `OMSetRenderTargets` (`draw.rs:2077-2160`), `ClearRenderTargetView`
  (`list.rs:1585-1625`), `ClearDepthStencilView` (`list.rs:1630-1675`): read the record,
  `host_resource(record.resource)`, and make a fresh host RTV/DSV in a **ring of 1,024 CPU
  descriptors** per kind (`../host.rs:40`, `rtv`/`dsv` `../host.rs:7680-7712`; "valid until
  it is recorded").
- Desc (`RtvRecord::host_desc`, `descriptor.rs:1072-1093`): described → the title's 6
  words; not described → `[view_format(resource)?, 2D (RTV 4 / DSV 3), 0…]` (a typeless
  host copy needs the format spelled out; `view_format` `resource.rs:653-663`). Word 0 always
  → `target_format(pc_format(w0))`.
- Null RTV: a record whose resource has no host copy but a described format/dimension
  becomes a typed null RTV in its slot index ("left out, the next live target would move into
  it", `draw.rs:2097-2109`); undescribed → dropped (shortcut).
- Depth: the DSV is of the **depth texture itself** (typeless host copy with typed DSV
  format). If the title also writes it as UAV, the colour twin is synced first
  (`twin_use`, `list.rs:1660`); depth planes are drawn back from their twin by a pass
  (`HostList::pass_plane`, `resource.rs:368-377`). DSV read-only flags from the desc pick
  `depth_state`.
- Bind cache: targets re-set only when (host texture, record key) changes
  (`MUD_BIND_CACHE`, `draw.rs:2129-2133`; "25,662 times in a frame of another fork").

---

## 5. Per-frame costs and optimisations kept

Measured costs that shaped the design (all old-engine numbers, AMD unless said):

| cost found | fix kept (default on unless noted) | ref |
|---|---|---|
| view table grew 11,000 entries/s, 1,047 MB after 4 min (14,000 CBVs/frame at new addresses) | CBV and placed views named whole in the record (`MUD_VIEW_INLINE`) | `descriptor.rs:1176-1191` |
| placed shapes keyed on stack garbage: 1.6 M shapes, 8.8 GB after 22 min | normalise meaningful words before interning | `descriptor.rs:1304-1365` |
| heap sync 13 ms/frame on the submitting thread (230 pages, 470k slots) | own thread + early rounds (`MUD_HEAP_SYNC_ASIDE`, `_EARLY`=4 ms) | `descriptor.rs:170-200` |
| copy-then-compare passes 13.3 ms of 6 threads | compare in place, 32 B at a time (`MUD_SYNC_IN_PLACE`): pass 12.7 vs 15.7 ms | `descriptor.rs:680-700` |
| 60k-210k table records/frame mirrored at 0.9+1.4 µs = 120-600 ms/frame | records of draws' tables left to the draws (`copied_waits`) | `host.rs:5823-5838` |
| empty→empty rewrites (32k of 41k/frame) | `shows_none` skip | `descriptor.rs:555-562` |
| per-slot mirror lookups behind one lock (15 %) | `quick` key, lock-free | `host.rs:5900-5912` |
| one heap lock = half of translator time | 16,384 padded stripe locks (`Made`) | `host.rs:94-152` |
| `placed` spans lock: 4 of 16 ms | `MUD_SPANS_QUICK` (13.2→11.7 ms) | `host.rs:296-312` |
| slot bitsets under a lock: 5 ms | atomic bitsets (`Slots`) | `host.rs:18-90` |
| kept-resource lock 10 % | lock-free `AtomicPtr` per slot | `host.rs:200-213` |
| 11,000 null views/frame through the driver | copied nulls (`MUD_NULL_COPY`) | `host.rs:8117-8172` |
| buffer views re-made per draw (1/7 of translator time) | per-thread made-view cache (`MUD_MIRROR_CACHE`, 32,768 views, 240 frames) | `host.rs:10838-11060` |
| refcount churn on the same few buffers (3 %, 1/5) | `MUD_KEEP_LENT`, `MUD_LIST_HOLDS` | `host.rs:10916-10935`, `:10126` |
| 17,000 tables/frame differing in one CBV (2/3 of `tables` time) | table templates copied in 2 ranged copies (`MUD_TABLE_TEMPLATES`) | `host.rs:10343-10368` |
| dynamic slot search under one lock: 0.33 ms per refused table, 1.0 s in one frame | `too_long` short-circuit; per-lane cursors (`MUD_DYNAMIC_LANES`) and 1,024-slot chunks (`MUD_DYNAMIC_CHUNKS`) | `host.rs:228-240`, `:3351-3380` |
| watch page walk ~290 pages / 600k slots, 15-16 ms | port #2 store marks (`MUD_PORT_DESCRIPTORS=1`, **off**) | `port_descriptors.rs:14-21` |
| stride-table writes over PCIe | `MUD_VIEW_MIRROR=1` (larp's, **off**) | `host/view_mirror.rs:1-28` |
| 100 MB commit at boot | host heap made on first use | `descriptor.rs:78-80` |

What mattered most (by the numbers above): leaving table records to the draws
(hundreds of ms), the inline record encoding (memory), moving the sync pass off the
submit thread, and lock removal in `mirror`. The rest are 1-5 % items. Note the whole
"watch + compare + mirror" pipeline exists only because records are opaque handles that
must be re-resolved on the host; that is the design point to revisit (section 6).

### 5.1 Fidelity bugs and their causes

| symptom | traced to | ref |
|---|---|---|
| gray flat road patches / flicker for a frame or seconds | stand-in shown while a rewritten slot's new texture uploads ("190,053 stand-ins … roads flickered gray"); fixed partly by keep-moved and `MUD_STANDIN_LAND_US`; memory note: road flashes = mip transitions | `host.rs:1455-1462`, `texture/ahead.rs:200-206` |
| one-frame pink / purple / noisy / glowing **green** tiles, black skid marks, pink guard rail | a slot kept showing **another texture of the same description** (streamed into that slot) unchecked | `host.rs:1484-1500` |
| gray roads with black spots, invisible poles, ghosting shadows | the byte-checked keeps (`MUD_KEEP_MOVED_CHECKED`/`_SIZED_CHECKED`) refusing → stand-in (black for data formats) for the whole wait; both left off | `host.rs:1491-1494`, `:5975-5985`, `live.rs:1483` |
| trees/leaves gone for a frame | 50 %-alpha stand-in failing alpha test → opaque stand-in | `host.rs:569-582` |
| **black** textures / alpha 0 | null views where a texture waits or its memory went away (400-1,255 slots at a time; 3,378 nulled), levels without memory read zeros, cube/3D waiting read black | `host.rs:721-726`, `:7388`, `:700-706` |
| car lamp glass gray / missing every other frame | slot alternately rewritten with an un-made texture and a null; fixed by `MUD_WAITING_AGAIN` | `descriptor.rs:1623-1633` |
| **magenta** blocks (AMD) | not a descriptor bug: the probes' memory holds garbage where the title's RT rays find nothing (builder off); masked in `ambient.rs` | `ambient.rs:1-9`, `:1029-1036` |
| one-frame **white** flash (AMD, 2026-12-07) | non-finite / >8x light written by the ambient raise; `MUD_AMBIENT_FLASH_GUARD` | `ambient.rs:564-568`, `:1830-1836` |
| green/magenta fringes, banded skies (NVIDIA) | static sampler order: colour-grading 3D LUT read through a sampler that came back unfiltered | `nv/static_samplers.rs:10-20` |
| objects see-through / things unseen | `MUD_ANISO`/`MIP_BIAS` applied to bilinear/trilinear data samplers | `sampler.rs:137-160` |
| characters drawn as shards, dropped draws | dynamic slots exhausted → tables refused | `host.rs:3022-3033` |
| device lost (page faults) | slot index past heap; torn in-place descriptor writes; new texture shown to in-flight lists; freed buffers seen through reused dynamic slots; oversize CBV; empty placed buffers | sections 1.4, 2.5, 3.3, 3.4 |

---

## 6. Checklist for the new engine

Heaps and indices
- [ ] One host CBV/SRV/UAV heap of `2^22` (twins) or `2^21` descriptors; decide the size and
      the clamp **before the first shader translation**; feed the null slot to the translator.
- [ ] Mirror title slots 1:1 at the title's indices; null slot at the end; whole heap
      pre-filled with nulls by block copies; twins region pre-filled with null raw views.
- [ ] Sampler heap 2,048 with slot 2047 a null point sampler; translator clamps to 2047.
- [ ] Root table: host GPU handle = `host_start + (table - title_start)/32 * inc`.
- [ ] Make the host heap lazily (first bind / first shader), replaying queued writes.
- [ ] Reserve dynamic slots (≥ 2^18, 4x on AMD) for per-draw fresh tables; per-thread
      chunked allocation; null before reuse; lists hold what they show.

Learning slot contents
- [ ] Mirror on every Create*View and after every CopyDescriptors* destination slot.
- [ ] Find raw title stores into the placed visible view heap: page write watch at minimum;
      plan for store marks (port #2) as the cheap path; compare against last-seen records.
- [ ] Records that are not `vVIE` in the frame-allocator heap are allocator data: never
      treat as descriptors, but a slot that showed a view and now holds non-view data
      must become null (or be proven unread).
- [ ] Don't make host views for table records at sync time; let the draw make what its
      table reads (grace 4-8 frames for index-picked slots).

Making descriptors
- [ ] Build every descriptor in a per-thread CPU-only heap and `CopyDescriptorsSimple` it in
      (no in-place `Create*View` into the visible heap).
- [ ] Every slot holds a reference to its host resource; retire replaced ones until
      in-flight submissions finish.
- [ ] Don't show a texture created after in-flight submissions began until they finish.
- [ ] Null descriptors of the right kind and dimension (table in 1.5).
- [ ] Formats: 118-120 → 45-47; target stand-ins only on refusal (86/115 → 28, 67 → 10);
      typeless depth host copies; sRGB UAV textures typeless with linear UAVs; view format
      forced to the copy's family member; default component mapping for buffers.
- [ ] CBV: 256-aligned host address, size min(64 KiB) rounded to 256.
- [ ] Placed: SRV of a texture object for the address; buffer views on the host copy with
      offset rebased; len 0 / address 0 → null.
- [ ] Raw twins for every buffer view (AMD raw-load-through-typed-view hazard).
- [ ] SLOT_STRIDES table (stride/kind, title address, size per slot) kept in step.
- [ ] Samplers per the table in 3.6, plus `MUD_ANISO` 16 on anisotropic-only samplers
      (heap and static samplers alike).
- [ ] Depth UAVs → colour twin (and plane twin for D/S); RTV/DSV made at bind from the
      record into a CPU ring, format `target_format(pc_format(w0))`, typed null RTVs keep
      their slot.

Fidelity
- [ ] A streamed-texture slot rewrite must never show another texture's bytes; decide the
      keep/stand-in policy up front with byte identity, and prefer keeping the **same
      texture's** previous mips over gray (road flashes).
- [ ] Stand-in only for colour pictures the title fills; zeros for data/targets.

## 7. Open questions

1. **Record format.** Keep `vVIE` + engine-side tables (opaque, needs host re-resolution and
   a sync pass), or write a self-describing record (e.g. host CPU descriptor handle /
   resource id + generation in the 32 bytes) so a raw copy can be mirrored with a plain
   `CopyDescriptorsSimple` from a CPU staging heap keyed by record? The second removes most
   of section 5's cost but still needs to know *which* slots changed.
2. **Change detection.** Write watch (64 KiB, ~15 ms walks) vs store patches (port #2, off by
   default, unproven fallback) vs proving that only draws' tables read raw-written slots
   (then mirror at draw time only, no sync pass). Which does the new engine commit to?
3. **Console-only formats 116, 117, 189, 190, 191** have no host mapping in the old engine.
   Does the title view any of them (needs a trace), and what stand-ins (e.g. 116/117 →
   R11G11B10_FLOAT 26 or RGBA16F; 190 → R8_UNORM + swizzle; 191 → R8G8B8A8)?
4. **Placed texture UAVs** are null in the old engine ("writes through it are lost"). How many
   does the title make, and which passes lose output?
5. **SamplerX words.** Is w13 a raw anisotropy count (old code clamps 1..16) or a log2 enum?
   Aniso + point mip is mapped to 0x55 (linear mip); use 0x54 where
   `AnisoFilterWithPointMipSupported`? Half-border (6) → CLAMP loses the half-texel border;
   secondary bias (w12), aniso bias/threshold (w14-15) and tuning words are ignored.
6. **Kind-4 "unbounded samplers"** border-colour table: not modelled; does the title use
   non-standard border colours there?
7. **Heap size** vs title count: the retail title heap is >1,000,000 but slots past ~720k were
   never seen. Is 2^21 + twins (4,194,304 × 32 B = 128 MB of card memory) acceptable on
   10-12 GB cards, or should twins move to a separate heap / root SRV path?
8. **RTV ring of 1,024** shared by all recording threads: wrap-around while another thread
   is between `rtv()` and `OMSetRenderTargets` is theoretically possible; size it per thread.
9. **Show-new-later vs. latency**: flipping only after in-flight lists finish delays new
   textures by ~1-2 frames (stand-in or old picture meanwhile). Is a fence-free alternative
   (never free/move host memory a slot can still name; generation-checked residency)
   possible so slots can update at once?
