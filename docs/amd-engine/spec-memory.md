# Build spec: title memory to the card and back (the old engine, as implemented)

Source read: `crates/mudskipper-gpu/src` (the old engine), `crates/mudskipper-formats/src/texture.rs`,
`crates/mudskipper-hle/src/modules/xmem.rs`. Paths below are relative to `crates/mudskipper-gpu/src`
unless they name another crate. Line numbers are of the tree on 2026-12-08.

Already specified elsewhere and not repeated: GPU VA == CPU VA, XMemAlloc attributes, placed
resources, `0x428` at-address resources, console layouts and footprint sizes, page-pool
registration (`abi-device.md` 1.2 and 2).

Reading guide. The old engine is mostly switches layered on one core design. Section 0 is the
core; sections 1-5 the details by topic, each marking **[default]** what runs with no `MUD_*`
set and **[off]** what is behind a switch that is off by default. Section 6 quotes the
experiments. Section 7 is the checklist and the recommended first version.

---

## 0. The core design in one page

- **Title memory stays the truth.** The title's CPU reads and writes its own memory; every GPU
  address it hands us is a CPU address (`abi-device.md` 1.2). The host GPU never reads title
  memory directly in the default build (the in-place paths, 1.4, are off).
- **Buffers**: every title buffer (and every 4 MiB window of title memory used as GPU memory
  outside a buffer) gets a **persistent host copy** on first use: a host buffer of the same
  length (rounded to 64 KiB) in system memory, mapped write-back, UAV-capable
  (`shadow.rs:1-16`, `host.rs:12713-12790`). A title GPU address inside the buffer is the same
  offset in the copy (`Shadow::gpu`, `shadow.rs:4023`). Big buffers get a second side in VRAM
  (1.3).
- **Textures**: every title texture gets a **host texture** made lazily on first use
  (`resource.rs:1247-1262`, `hosted_with` `resource.rs:2112`). Textures the title fills are
  re-detiled from title memory into a staging buffer at **submission time** when their memory
  changed, and copied into the host texture by a **prelude** command list that runs right
  before the list that samples them (`texture.rs:1-16`, `host.rs:8329-8337`).
- **Render targets, depth, UAV textures** live on the host only; their title memory is never
  read or written (`fills`, `resource.rs:1996-2005`), except a few read-back cases (1.6, 2.9).
- **Everything the CPU does for a list happens at submission**, in the order the list recorded
  it: refreshes of buffer copies, the title's buffer-to-buffer copies (done by `memcpy` on
  title memory), fills of upload memory, texture refreshes (`Step`, `host.rs:3189-3214`;
  `run_deferred`, `host.rs:9190`). After the submission has run, what shaders wrote into buffer
  copies is merged back into title memory (`Shadow::copy_back`, `shadow.rs:4427`).
- **Change detection** is per 64 KiB page: the kernel's write watch on reservations made with
  `MEM_WRITE_WATCH` (xmem adds it, `xmem.rs:300-306`), and for physical-page views (sections,
  which cannot be watched) read-only guards plus a vectored exception handler (`watch.rs:1-27`).
  The runtime tells the engine about every map/unmap/free (`watch.rs:5355-5480`).
- **Lifetime**: lists hold every host object they name until reset; objects the title releases
  are retired until every submission that could name them has finished, plus a lag
  (`host.rs:876-925`).

---

## 1. Buffers

### 1.1 Registration and lookup

- Every buffer resource registers its span at creation: `crate::shadow::register(at,
  data, width)` (`resource.rs:4330-4334`); unregistered in `Drop` (`resource.rs:4398-4403`).
  Table: `BUFFERS: RwLock<BTreeMap<(start, resource), Entry>>` (`shadow.rs:6327`).
- The host copy is **not** made at creation but at first lookup: `shadow::find(address, len)`
  → `lookup_slow` (`shadow.rs:6946`): the registered buffer that holds `[address,
  address+len)`, else a **window** (below). The host buffer is built outside the map lock
  ("D3D12 resource creation and residency waits (0.5-2.2 ms) never stall all 12 concurrent
  command translator threads", `shadow.rs:7016-7020`).
- Size: `buf_len.next_multiple_of(1 << 16)` "so that views ending in the buffer's last 256
  bytes fit. Shaders write some buffers (unordered access), so not upload memory"
  (`shadow.rs:7022-7025`).
- Heap: `shared_buffer` = `CUSTOM`, `WRITE_BACK`, `POOL_L0`, `ALLOW_UNORDERED_ACCESS`, state
  `COMMON`, created `CREATE_NOT_RESIDENT` then `MakeResident` and a wait for the mapping
  (`host.rs:12713-12790`, `wait_resident` `host.rs:315`, 3.5).
- **Windows** (memory used as GPU memory outside any buffer object, e.g. "the title's interface
  vertices, from its own allocator"): copies of aligned 4 MiB windows (`WINDOW`,
  `shadow.rs:7085-7100`); `MUD_WINDOW_KB` a finer grid for asks with a length; asks without a
  length (root views) keep 4 MiB. Windows are let go when idle (`shadow.rs:3840-3854`, 5.3).
- How draws use it (`draw.rs`): vertex/index views, CBVs in tables, root CBV/SRV/UAV, buffer
  SRV/UAV in tables, indirect arguments all call `shadow.refresh(list, addr, len)`
  (`draw.rs:1721, 2658, 2682, 3100, 3231, 3340, 6840-6907, 7808`).
  - Root views have no size: "constant buffers are taken as 64 KiB (cut at their buffer's
    end), other views as all that is left of their buffer. (They were taken as 1 MiB: 1,452 of
    the 2,021 mesh vertex streams of a cutscene frame reach further ... meshes without bodies,
    exploded triangles.)" (`root_view`, `draw.rs:1694-1727`).
  - A root CBV whose host address is not 256-aligned ("the console needs 16") is copied into
    list upload memory instead (`fill_scratch`, `draw.rs:1726`, `host.rs:8720`).
  - A root SRV not on 16 bytes "reads zeros" (`draw.rs:3218-3224`).
  - Root UAV of a copy that is not UAV-capable: "the draw is dropped" (`draw.rs:3081-3108`).
  - "shortcut: only the ranges draws are known to read are brought up to date ...; buffers read
    through directly indexed heaps keep what their first use copied" (`shadow.rs:13-16`).

### 1.2 Upload timing (title → host copy)

- Recording only notes: `Shadow::refresh` → `list.defer_refresh` pushes `Step::Refresh(copy,
  addr, len)` once per range per list "until a title copy intervenes" (`host.rs:8755-8771`,
  dedupe set `Deferred::refreshed`).
- At **submission** (`run_deferred`, `host.rs:9190-9400`), steps run in recorded order:
  - `Copy(dst, src, len)`: the title's `CopyBufferRegion` between title buffers is a CPU
    `memcpy` on **title memory** at submission (`list.rs:1074-1092` "Buffer to buffer: both are
    host memory, copied at submission"; `host.rs:9230-9262`), then `watch::wrote` so later
    refreshes see it. Refreshes queued before it are flushed first (`batch.fill()`).
  - `Refresh`: gathered into a batch and copied (pages written since the copy last took them).
  - `Run`/`Host`: engine work that may write title memory (queue writes etc.).
  - `GpuWrite`: snapshot before the shaders run (1.5).
  - `Texture`: texture staging refresh (2.4).
- Copy granularity: 64 KiB pages (`watch::PAGE`, `watch.rs:34`), refined to the 4 KiB parts the
  kernel names (`MUD_PAGE_PARTS`, default on: "29 MB a frame written so were most of 114 MB
  copied", `watch.rs:43-55`).
- Refresh correctness rule (`Shadow::copied` per page = the write-watch asking after which it
  was copied, `shadow.rs:41-44`): a page is re-copied when the journal says it was written by an
  asking newer than the copy's. Journal: one global sequence of "askings"; asking the kernel
  clears its dirty bits, so what one copy asks is kept for overlapping copies (`watch.rs:1-7`).
- With `wcheap`/`finals` [off], buffers the GPU has alone are not refreshed at all
  (`Shadow::refresh` `shadow.rs:4112-4124`).

### 1.3 "Graphics heap in card memory"

Three variants were built. Only the first is default.

1. **Card buffers [default, `MUD_CARD_BUFFERS`]** (`shadow.rs:194-224`): a title buffer of at
   least the card limit gets two sides: shaders read a VRAM buffer; the CPU side
   (`Card::staging`) takes title memory as before, and changed ranges are copied up "before each
   submission (`Host::card_before`)". GPU writes are found on the card by a compute compare
   against a VRAM "before" copy, per 64 KiB piece, and only differing pieces are fetched and
   merged. Reason: "the BVH skinning list went from 50.5 to 4.5 ms on the card"; "a skinning
   dispatch of ONE group of 32 threads took 1.8 ms on the card (run 70): the time of some 170
   loads one after the other". Limits by budget (`default_card_limits_mb`, `shadow.rs:239-260`):
   ≤12 GiB budget 16 MiB..512 MiB; 12-20 GiB 4 MiB..2 GiB; ≥20 GiB (7900 XTX) 64 KiB..8 GiB
   ("the game ran steadier with 8 GiB of copies from 64 KiB up").
2. **Port 1 in place [off, `MUD_PORT_CONSTANTS=1`]** (`port.rs:1-50`): the title's 32-bit
   graphics heap (one `XMemVirtualAlloc`, 185 MB at 0x34310000 "in every run so far", the 174 MB
   buffer at 0x34e10000 with the constant ring and skinning output) is mapped once more at an
   address of ours and opened with `OpenExistingHeapFromAddress1`; title buffers become buffers
   placed in that heap. "Nothing is tracked, sent up, fetched back or compared for it."
   "An RX 7900 XTX takes that well" (`port/twin.rs:7`).
3. **Port twin [off on AMD; NVIDIA default]** (`port/twin.rs:1-60`): the heap's twin in
   `HEAP_TYPE_GPU_UPLOAD` (ReBAR). Synced up by exact 4 KiB write-watch pages, back by a copy
   queue and word merge. Required xmem to make the heap private watched memory
   (`private_heap_wanted`, `xmem.rs:96-148`). Many shard faults on the way (6.2).

### 1.4 `OpenExistingHeapFromAddress` (`inplace.rs`) [off, `MUD_INPLACE`]

Measured rules (`inplace.rs:9-35`, quoted where load-bearing):
- `OpenExistingHeapFromAddress` takes only the base of a whole `VirtualAlloc` allocation;
  "every page must be committed and have one protection. Opening locks every page into the PC's
  memory at once (256 MiB never touched: 70 ms and 256 MB of working set)."
- `OpenExistingHeapFromAddress1` (Device13) takes any committed part, and a committed view of a
  section.
- `OpenExistingHeapFromFileMapping` takes `SEC_COMMIT` sections, refuses `SEC_RESERVE` ("how
  xmem makes the title's page pool today"); opening locks nothing.
- The heap is CUSTOM write-back L0; "A buffer in it must have ALLOW_CROSS_ADAPTER ... A texture
  must be row-major with one level. **Tile mappings into such a heap are refused and REMOVE THE
  DEVICE: never call them.**"
- "While a heap opened from an address stands, the title cannot decommit, release or protect
  the pages in it (`VirtualFree` and `VirtualProtect` fail with error 87), nor unmap a view in
  it." Hence port 1 opens **its own second view** of the section (`port.rs:37-42`).
- Level 1: windows outside buffers in private committed memory; level 2: title buffers too.
  Shader writes "declared as for a copy" (`tells`) so flights still order CPU readers.

### 1.5 GPU-written buffers back to title memory [default]

- Declared ranges: any UAV/root UAV/stream-out etc. calls `Shadow::gpu_writes`
  (`shadow.rs:4297`) → `Step::GpuWrite`, declared once per list per range (`host.rs:8773-8790`).
- At submission, after the range's refresh, `Shadow::writing` (`shadow.rs:4332`) takes a
  **snapshot** of the parts not already declared (pooled memory: "fresh snapshots cost ~2.3
  million page faults per world frame").
- After the submission ran, `copy_back` (`shadow.rs:4417-4500`): compare copy vs snapshot per
  64 KiB piece, read title memory only where the GPU wrote, and **write only the dwords that
  differ** (`put_changed`). Reason, verbatim: "the title's threads write the same buffers while
  the GPU runs (its command memory shares the big GPU heap with what shaders write), and putting
  back the copy's older bytes there broke the title's own records (a fence list read as -1,
  title+0x4e9b54a)."
- Card-side copies: compare on the card (1.3). In-place and `gpu_only`: nothing goes back.
- Our write-back shows as a title write at the next refresh ("some dozens of MB a frame",
  `shadow.rs:4489-4494`).
- Readback rings [off, `MUD_READBACK_EVENTS`] (`readbacks.rs:1-25`): rings the title reads 2-3
  frames later through a read lock; per-object read-back buffers landed after the submission.
- Barriers on buffers: the host has no resource to name, so "a barrier on one waits for every
  shader write before it": a global UAV barrier (`list.rs:986-995`).

### 1.6 Queue-side memory writes

Bottom-of-pipe writes (`WriteBufferImmediate`, fence-style writes) are stored into title memory
"once the list has run" (`defer_write`, `host.rs:8807`). Texture → buffer copies are read back
via a host read-back buffer and written into title memory with the title's pitch after the list
ran (`defer_read_back`, `host.rs:8799-8803`).

---

## 2. Textures

### 2.1 Host description from the console description

`host_desc` (`resource.rs:3886-3925`):
- `layout = 0`, `alignment = 0`, flags masked to PC's `0xf`.
- Depth + UAV: UAV dropped ("PC refuses depth targets that are also unordered-access ... the
  title's shadow maps ask for it"); a colour **twin** takes the UAV writes (2.8).
- `pc_format` (`resource.rs:253-262`): console 16-bit depth-stencil 118→45, 119→46, 120→47.
- `target_format` (`resource.rs:276-319`): for RT/UAV textures, 86 (B5G5R5A1) and 115 (B4G4R4A4)
  → 28 (RGBA8), 67 (R9G9B9E5) → 10 (RGBA16F), **only if the host refuses** RT+typed-UAV for the
  format (`CheckFeatureSupport`). "copies between such a target and a texture the title fills
  itself in the 16-bit format are skipped (`stands_in`)."
- Depth formats read by shaders become typeless: `DEPTH_FORMATS` 20→19, 40→39, 45→44, 55→53
  (`resource.rs:665`); views name the typed format (`view_format`, `resource.rs:653`).
- sRGB + UAV → typeless family ("The host has no sRGB unordered access"); `SRGB` pairs 29/28,
  91/87, 93/88.
- Clear value: 5 words, format mapped the same way (`resource.rs:3973-3982`).

Creation (`host_texture_as`, `resource.rs:3962-4133`), first match wins:
1. Alias pool heap [off, `MUD_ALIAS_SHARE`] (4.3).
2. Title-filled, 1 sample, no clear value, non-XOR layout: a piece of a 32 MiB **block**
   (placed resource in a big heap; `pool.rs:1-20`): "On an RX 7900 XTX an allocation takes about
   310 microseconds whatever its size ... a texture cut from a block 6".
3. Castable formats [off, `MUD_FORMAT_VIEWS`].
4. `CreateCommittedResource(DEFAULT, CREATE_NOT_RESIDENT, legal_for(flags, texture_state(state)))`,
   then `MakeResident` and wait for the mapping (3.5). RT/DS/UAV textures get the highest
   eviction priority (`vram::keep_first`).
Refused → `Hosted::refused` set, never retried (`resource.rs:2232-2235`).

Initial state = title's initial state through `texture_state` (`host.rs:33-36`: PC bits only,
console bits ≥25 and console PRESENT 0x10_0000 stripped, buffer-only bits 0x1|0x2|0x100|0x200
removed) and `legal_for` (4.1).

### 2.2 Console layout and detiling (`mudskipper-formats/src/texture.rs`)

- `texture_layout(desc)` (`resource.rs:158-196`) maps the `layout` field: 0 → library pick (1D
  linear; depth `SW_64KB_Z_X`; RT `SW_64KB_R_X`; else `SW_4KB_S`), 1 linear, 2 `SW_64KB_D`
  ("64 KiB undefined swizzle: a reserved (tiled) resource"), `0x100|mode` explicit
  (`layout_mode`, formats `texture.rs:44-46`, bank rotation bits 12-15 ignored).
- Modes known (`Swizzle::block_log2`, formats `texture.rs:68-76`): LINEAR 0; 256B_S/D 1,2;
  4KB_S/D 5,6; 64KB_S/D 9,10; 64KB_S_T/D_T 17,18; 4KB_S/D/R_X 21-23; 64KB_Z/S/D/R_X 24-27.
- **Addressable** (detile/tile work): linear and the non-XOR modes 1,2,5,6,9,10 only. XOR modes
  (`xor()` = mode ≥ 16, formats `texture.rs:92-94`) and MSAA: sizes only. "shortcut: no
  addressing for the XOR modes (`_X`, `_T`) and MSAA; they need the GPU's pipe and bank
  configuration (Series X and S differ). Titles use them for render targets and depth, which
  the host renders" (formats `texture.rs:540-547`).
- Upload of a title-filled texture in an XOR mode: **not done**, warned once "texture contents in
  an XOR mode not uploaded"; no console layout: "texture contents without a console layout not
  uploaded" (`texture.rs:2674-2684`).
- API: `Layout::detile(tiled, mip, slice, linear, row_pitch, depth_pitch)` (formats
  `texture.rs:642-653`), reverse `tile` (655). `tiled` is the whole texture (`Layout::size`) or
  `bytes_from(mip)`. 3D: one call per mip with `slice 0` covering every depth slice.
- `Texture::new` (formats `texture.rs:895-946`): planes = depth then stencil (8-bit, its own
  layout, offset aligned). "shortcut: no compression metadata planes (HTILE, CMASK, FMASK, DCC)
  ... so those are smaller here than on the console".
- Memory order inside one slice: "smallest first: the mip tail ... at offset 0, mip 0 last"
  (formats `texture.rs:5-8`). `bytes_from(first)` = bytes the mips from `first` down take from
  the start (formats `texture.rs:612-636`); the title packs the next texture right after the
  small mips it holds (2.5).
- Element table (formats `texture.rs:833-848`, engine `element` `resource.rs:140`): 118-120 are
  2-byte depth + stencil plane (engine counts 3 bytes/texel for sizes without a layout).
- Only **plane 0** is uploaded; depth/stencil planes of title-filled textures are not
  (`texture.rs:13-16`).

### 2.3 When a host texture is made

- Lazy [default, `MUD_LAZY_TEXTURES`]: "the title had created 3,871 textures (9.2 GB on the
  host) before its world's first frame, of which a frame's lists name some hundreds (run 23), on
  a card with 12 GB" (`resource.rs:1247-1255`).
- Made by `hosted_with(this, make=true)` from: a draw's table view, a copy/clear/barrier naming
  it, the texture pass for indexed slots, or a descriptor write for small UAV-only textures:
  `made_with_view` (`resource.rs:2023-2062`, `MUD_UNORDERED_NOW_KB` 1024): "The terrain's
  virtual texture ... page table (256x256 R16_UINT, six levels) ... Its slot waited for a whole
  run and read as nothing, so every lookup gave page 0: one tile of the atlas repeated over the
  ground next to water."
- After a host copy is made, descriptor slots written with its views while it had none are made
  before the next submission (`descriptor::texture_made`, `resource.rs:2275`).
- **Placed textures / views without a resource** (device 0x230): `texture_at(address, desc)`
  (`resource.rs:4713-4816`) makes an internal resource per `(address, 14 desc words with words 1
  and 13 zeroed)`, kept for the run in 32 shards. "two views of one texture that differed only in
  them each got a resource and a host copy of their own, on a card that fills at world entry".

### 2.4 Uploads (title-filled textures) [default]

Trigger: per list, per texture, per first level shown: `texture::upload_from(list, resource,
first)` (`texture.rs:997-1077`), called when a draw's SRV of a title-filled texture is bound
(`draw.rs:7840-7853`), by copies whose source/destination is a title texture (`list.rs:1159,
1327, 1363, 1463`), and by the indexed-texture pass (2.6). Skipped if the host ever wrote the
texture (2.9).

Staging (`staging`, `texture.rs:2659-2775`): one per texture (keyed by resource; reused while
`first` and the host copy's `serial` match). Footprints from host
`GetCopyableFootprints` over the host copy's subresources from `first`; staging memory is a
piece of a 64 MiB staging block (`pool::staging`) or an upload buffer.

At submission (`Step::Texture` → `Batch::refresh_textures` → `Staging::refresh`):
- **Change test** (`refresh_timed`, `texture.rs:1612-1800`):
  - write-watched memory: ask `watch::writes(start, end)`; nothing written since `last.asked` →
    no work. Else read the bytes (`copy_mapped` "Read through the copy, which stands unmapped
    pages"), hash (`digest`, a 128-bit non-crypto hash, `texture.rs:946-990`: a crypto one "took
    0.27 ms a megabyte, four times the detiling"), detile.
  - view memory (sections): read-only guards; plus a full hash every 8th frame per texture
    (staggered by address), and every check for 64 frames while "hot" (`HOT_FRAMES`,
    `texture.rs:245-261`). Before guards: "229 MB and 51 ms a frame in a gameplay view where two
    textures change (run 58)".
- **Detile** (`detile`/`detile_levels`, `texture.rs:1901-1966`): per footprint, `Layout::detile`
  into the mapped staging rows; levels not held by the title are written as zeros. "The last
  row of the last subresource is not padded to its pitch ... to the end of the buffer at most,
  where a block of the pool goes on with another texture's."
- **Claim** (`finish_refresh`, `texture.rs:1108-1160`; `claim_upload` 1079): upload iff never
  uploaded or detiled since the last upload; "zero frames of latency when title memory changes
  (including 3-buffer Bink video rings)" (`texture.rs:1066-1071`).
- **Record** (`PreludeUpload::record`, `texture.rs:1189-1252`): in the list's **prelude**,
  texture moved to `COPY_DEST`, one `CopyTextureRegion` per subresource from the staging
  footprint, then to the state the list starts with (`prelude`, `host.rs:8329-8440`).
  First upload into a block piece gets an aliasing barrier first (`host.rs:8395-8410`).
- Staging and host copy are held by the list until it is reset.

### 2.5 Mip/level-set changes ("held levels") [default, `MUD_HELD_LEVELS`]

- The title streams levels smallest-first and views a texture from the first level it holds;
  "the memory of the larger ones is the next texture's, or nothing" (`resource.rs:1282-1291`).
- `first_mip(view)` reads a Texture2D SRV's MostDetailedMip (`resource.rs:1301-1307`);
  `read_from` (`resource.rs:1312`) rounds to the mip tail.
- A placed 2D texture's host copy begins at `base = base_level(desc, first)` (host level 0 =
  title level `base`; `HostTexture::base`), created from `desc.from_level(base)`.
- When a view asks a lower level than the copy has: `want_level` (`resource.rs:1702-1741`)
  takes the old copy out (kept in `REPLACED` for 1 s / 4 frames, `resource.rs:3293-3303`); the
  next use makes a larger copy; "the slots that show the old one go on showing it until that is
  done". `MUD_KEEP_LEVELS`: levels both have are copied card-to-card from the old copy
  (`card_offer`, `texture.rs:169`).
- Pressure cap (`over_cap`, `resource.rs:1340-1365`): largest side 1024 by default, 512 from the
  policy line, 256 from the room line ("Keeps 16 GB cards from filling VRAM").
- Waiting for a level to be fully mapped before upload: `MUD_WHOLE_LEVELS_MS` 500
  (`draw.rs:1440-1458`), see 6.3.
- Levels on demand [off, `MUD_LEVELS_ON_DEMAND`] (`tiles.rs:1-40`): reserved resources, tiles
  given per held level in a submission-time step.

### 2.6 Textures picked by index (bindless view heap)

`State::heap_textures` / `texture_pass` (`draw.rs:3598-3700`): views sitting in the
shader-visible heap whose textures no table names are made and uploaded by a pass, "within a
budget of bytes per frame and in all"; most recently written slots first; re-looked at when
"the runtime mapped, unmapped or wrote" their memory (`texture_slots_remapped`). While the card
has no room (`resource::room`, 5.2) no new copies are made, except small ones
(`small_on_full_card`, ≤1 MiB, `draw.rs:1257-1300`). Slot semantics (stand-ins, keeping the
old texture) belong to the descriptor spec; see 6.3 for the faults.

### 2.7 Render targets, depth, UAV textures

- `fills(desc) = buffer==false && flags & 0x7 == 0` (`resource.rs:1996-2005`). Others: "any
  other texture's contents exist on the host alone": never uploaded, never let go while idle
  (only title-filled copies are swept).
- Tracked by address in `TARGETS_AT` (`resource.rs:1899`, inserted `resource.rs:4320-4326`)
  for aliasing lookups (4.2) and the alias pool.
- Never cleared to the title's memory content; the host texture starts with whatever the
  allocation holds (committed resources: zero; block pieces: "what the piece held before
  shows in no texel" only because every subresource is uploaded first; targets are not in
  blocks).
- Copy **into** a title-filled texture (`CopyTextureRegion`/resolve): the texture is marked
  `host_written` (`texture.rs:801-830`); "shortcut: a texture the host copied into keeps the
  host's contents even if the title later writes its memory too" (`texture.rs:1000-1003`). Before
  the copy, the destination is first uploaded from title memory, or zeroed if no list used it
  (`MUD_COPY_OVER_TITLE`, `list.rs:1340-1365`): "the atlas the title copies its baked decorations
  into, a 2048x2048 BC3 texture of which a bake writes 256x256 at most, was drawn over a
  character's face with other textures' bytes wherever nothing was baked".

### 2.8 Depth twins [default, `MUD_DEPTH_TWINS`]

`Twin` (`resource.rs:362-381`, `twin_texture` 457): for depth textures with UAV, a colour texture
of the same size in the typeless family (R16/R32) that shaders write; one side is copied into
the other "when a side is used after the other was written" (`HostList::twin_use`; copies in the
prelude). Depth+stencil formats get an R8 twin for the stencil plane (copied through a buffer)
and an R16/R32 twin for the depth plane, "drawn into the plane by a pass of ours" because "No
host colour format holds the bits of a 24-bit depth plane". Use: "the title's tiled lighting
writes each pixel's material class into the depth plane and masks into the stencil plane, then
draws each class with the depth test equal". UAV barriers on the depth texture go to the twin
(`list.rs:946-958`). "shortcut: whole textures are copied, not the mips and slices written."

### 2.9 GPU-written textures the CPU reads

- `texback` [default, kinds list] (`texback.rs:1-60`): for textures of kinds
  `256x256f41,256x256f16,64x64f16,128x128f36`, a list whose shaders write one copies it to a
  read-back buffer when it closes and the texels are **tiled** into title memory after it ran.
  "The title's ocean ... its CPU code samples both, which is what boats float on ... and boats
  sank."
- `texread` [off, `MUD_TEXTURE_READBACK`] (`host/texread.rs:1-40`): read `Map` of a GPU-written
  texture answered with a per-texture read-back buffer filled at list close (exposure targets,
  trail maps).

### 2.10 Views placed in the memory of a host-written texture ("aliases") [default]

`alias_of` (`resource.rs:1903-1990`): a placed view whose memory is a target's: "the title packs
light as R9G9B9E5 into R32_UINT textures with compute shaders ... and samples them through
R9G9B9E5 views placed at the textures' addresses ... everything read through such a view was
black." Same size/levels/layers and same element width → `texture::alias` copies the target's
texels into the view's host texture on the card, per list (`texture.rs:344`). Otherwise warned.

---

## 3. Streaming

### 3.1 The runtime side (`mudskipper-hle` `xmem.rs`)

- Reservations made by the engine-constrained path get `MEM_WRITE_WATCH` (`xmem.rs:300-306`);
  placeholders (the 64 KiB page pool) cannot be watched: "their physical-page views are copied
  whole" (i.e. guarded, 3.3).
- `XMemAllocatePhysicalPages` makes a section; `XMemMapPhysicalPages[Scatter]` maps views
  (`xmem.rs:1544-1735`), each change wrapped in `title_memory_remapping()` and announced with
  `title_memory_unmapping` / `title_memory_remapped` / `title_memory_view` (`xmem.rs:2879-2920,
  3023-3055, 3200-3212, 3344-3373`).
- `title_memory_gpu_only` for the render-target aliasing pool (recognised by protection, kind,
  flags) (`xmem.rs:376-386`); `title_memory_write_combined`; `wcheap` heap.
- Frees: `title_virtual_free` → `title_memory_freed` (`xmem.rs:3485-3512`).

### 3.2 CopyPageMappings

- Queue method `copy_page_mappings(count, batches, pool, pool_pages, flags)`
  (`queue.rs:1412-1480`). Per range: kind 0 maps `count` pool pages at `at`; kind 1 maps one
  pool page `count` times; kind 2 unmaps; kind 3 skips; else fail. Calls the game side's page
  mapper → `xmem::map_alias(to, from, len)` / `map_aliases` (`xmem.rs:1735-1825`): the physical
  pages shown at the pool address are **mapped on the CPU** at `to` (page by page, under the
  remapping lock).
- Timing quirk, verbatim (`queue.rs:1427-1432`): "On the console the copy is on the queue's
  timeline, after a flush of the pipeline: what was submitted before it sees the mappings of
  before. Here what our thread has not prepared yet of those submissions would read the new
  ones". `MUD_COPY_IN_ORDER=1` [off] prepares earlier submissions first. `MUD_ASYNC_ALIAS=1`
  [off] maps on a thread of ours: "each call took about 2 ms ... 0.7 s of every second of play
  on average, up to 2 s, and the frame waited for it" (`xmem.rs:1827-1840`).
- `title_memory_streamed(at, len)` (`watch.rs:2594-2603`) only marks the blocks as streamed for
  counting (guard classes); the effect on copies comes from `title_memory_remapped`.
- Soft pages [off, `MUD_SOFT_PAGES`] (`soft.rs:1-20`): the runtime keeps a software page table
  instead of mapping, and engine reads go through it. Default is the "streaming path of
  2026-11-27 11:55" (`soft.rs:55-63`).

### 3.3 How stale host copies are detected

- **Write watch** (private reservations): `GetWriteWatch` with reset per range; one journal
  numbered by "asking"; 4 KiB parts kept (`watch.rs:1-60`).
- **Guards** (section views): "a copy leaves each 64 KiB block it took read-only, and our
  vectored handler takes the first write to it: it notes the block as written and gives the
  write access back" (`watch.rs:9-14`). Aliased physical pages: "a block is clean ... only while
  every view of its page is read-only ... a write through any of them faults, opens them all"
  (`watch.rs:17-22`). Pages shown in more than `MANY_VIEWS` places are exempt.
- **Remap events**: `title_memory_remapped` treats the range as written, reopens protection
  ("Forgetting such a block and leaving it read-only would make the title's next write to it an
  access violation nobody takes", `watch.rs:5398-5413`); `title_memory_unmapping` drops guards
  and "clean" bits (`watch.rs:5420-5449`); `title_memory_freed` forgets everything noted for the
  range, so it is not "taken for true of the next memory at the address" (`watch.rs:5451`).
- **Our own writes** (copy-backs, CPU-done copies, queue writes) are noted via
  `watch::wrote`/`note_our_write` so other copies of the same bytes re-copy.
- **Kernel writes** into title memory (DirectStorage reads landing in pages): `tell_written` →
  `title_memory_landed` / `kernel_will_write` / `title_memory_written(at, len, pages=true)`
  (`xmem.rs:1266-1295`, `watch.rs:5059-5093`), which also tells the descriptor layer "A placed
  texture there changed with no descriptor written".
- **Reading during a remap**: `title_memory_reading()` read-locks against `remapping()`
  (`watch.rs:5374-5395`). Texture refresh that meets a remap reads what is mapped and zero-fills
  the rest (`Staging::fill`, `texture.rs:1840-1876`), see 6.3.
- **Texture content identity**: besides page dirtiness, a 128-bit digest of what was read
  (`Holds`, `resource.rs:1238-1241`); slots may show a copy "at once" only if `there_now`
  (`resource.rs:1623-1663`): copy covers the levels, its upload has run (`after <=
  submissions().1`), and memory unchanged since `read_at` per the stamp table.

---

## 4. States and aliasing on the host

### 4.1 State tracking

- Each host texture keeps its **real state** (`HostTexture::state`, atomic). Each list keeps
  `states: map<copy, (first_state, current_state, Arc<copy>)>` (`transition_held`,
  `host.rs:8053-8075`). "The list's first use of a texture records nothing: its prelude brings
  the texture there at submission" (`host.rs:8014-8016`). At submission the prelude transitions
  real → list's first state, and the real state becomes the list's last (`host.rs:8329-8337`).
  This is what makes lists recorded in any order on many threads correct.
- Title barriers (`list.rs:974-1020`, `host_barrier` 910): transitions use the tracked
  before-state, not the title's ("The title's barriers name console states (looser than the
  host's), so we transition from this one", `resource.rs:1170-1172`); "shortcut: whole
  resources ... subresources are not told apart". Split-barrier BEGIN halves dropped. Aliasing
  barriers mapped to host resources. UAV barriers on depth go to the twin. Any barrier on a
  buffer → global UAV barrier.
- Engine-made transitions before use: `ensure_state` (`list.rs:1037-1055`).
- `texture_state` / `pc_state` (`host.rs:20-36`): console PRESENT is 0x10_0000 where PC's is 0;
  bits from 25 up are console compression hints; buffer-only bits removed for textures.
- `legal_for(flags, state)` (`host.rs:12607-12622`): RT flag absent → no RENDER_TARGET (0x4); UAV
  flag absent → no UNORDERED_ACCESS (0x8); DS flag absent → no DEPTH_WRITE/READ (0x10|0x20);
  DENY_SHADER_RESOURCE set → no shader-resource bits (0x40|0x80). "the console lets the title
  name states its own resources allow (unordered access on a depth target, whose host copy
  cannot have both)".
- Compute queue lists clamp states via `for_queue` (`host::cq`).
- Buffers: host copies stay in COMMON ("buffers move out of it implicitly", `host.rs:12710`).

### 4.2 Aliasing (title memory shared by several resources)

- Placed views over a target's memory: copy target → view texture per list (2.10).
- Placed views over memory the host **copied into**: warned "HERO LEAD ... it is filled from
  title memory, which the copy never reached" (`texture.rs:838-880`); not solved.
- Block pieces reused: aliasing barrier before first upload (2.4); a piece "is used again only
  two seconds later" (`pool.rs:13-18`).
- Several title textures at one address (`TARGETS_AT` keeps the last made at an address).

### 4.3 Alias pool sharing [off, `MUD_ALIAS_SHARE`] (`poolheap.rs:1-45`)

The title's render-target pool packs targets onto shared physical pages; host copies each with
own memory: "larp measured 1,072 MiB for 530 resources of one run, 387 MiB packed". With the
switch: one heap laid out from the runtime's page record; the title's enhanced barriers from
UNDEFINED become an aliasing barrier plus `DiscardResource` (in a direct list). Memory notes say
the user wants it on all cards; still off by default here.

---

## 5. Budgets, eviction, growth

### 5.1 What the system gives

- `Host::video_memory()` = `[local budget, local usage, non-local budget, non-local usage]`
  (`host.rs:12627-12680`); local budget capped by `fit::card_budget` ("At most 5 GB of an 8 GB
  card's own"). Budget changes ≥256 MB are logged: "It fell from 11,242 MB to some 10,300 MB with
  the first world frame in runs 179 to 185".
- "The budget is not the card: Windows gives the process what other programs ... leave, and
  changes it while the title runs: 15,419 MB at the start ... 11,300 to 11,600 MB a few minutes
  on. What is in use past it the system moves to the PC's memory ... the frame doubles"
  (`vram.rs:5-11`).

### 5.2 Policy [default, `MUD_VRAM_POLICY`, `MUD_VRAM_GAP`] (`vram.rs:20-40`, `lines_for`)

- Two lines: sweep drains to 85 %, new textures stop at 93 % (with the gap; 90/90 without).
  "257,313 copies were let go, 112,771 of them made again (9.4 GB)" with both at 90.
- `room(memory)` (`resource.rs:2376-2410`): always yes below `texture_floor_bytes` = min(2 GiB,
  budget/4) of title-filled copies; then used < admit line, counting kept room for card buffers
  and first-frame render targets; holes of sparse blocks count as free below 95 %
  (`policy_free`, `resource.rs:2441-2470`: without it "black roads ... flat palm trees: from
  slot written to shown went from a mean of 0.6 s to 17.5 s").
- Eviction (`resource::let_go_idle`, `resource.rs:3265-3330`, before each submission, on the
  submitting thread): only title-filled copies, held by nothing but the resource (no list, no
  descriptor slot), idle for `IDLE_MS` and 4 frames; over the line by `drain_order` (whole blocks
  first, least recently used). "The next use makes the host copy anew and uploads the title's
  memory again." Staging buffers swept likewise (`texture::let_go_idle`, `texture.rs:765`).
  Windows of buffers (`shadow::let_go_idle`, `shadow.rs:3854`).
- RT/DS/UAV textures: `keep_first` residency priority (`vram.rs:37-38`).
- Texture blocks: 32 MiB (`pool.rs:28-50`): "blocks of 64 MiB held 1,564 MB of holes in 3,968
  MB"; pieces cut from the fullest block; 12 blocks made ahead and "ripe" (6.4).
- Residency/commit: `residency.rs` stops the texture pass on `E_OUTOFMEMORY`; staging growth
  limited when host RAM ≤32 GiB.

### 5.3 Known growth and leaks, with their fixes

- Windows never freed: "648 windows (2.8 GB) when the cutscene began, 974 (4.3 GB) eight minutes
  later (run 24)" → idle sweep (`shadow.rs:3840-3853`); finer window grid
  ("803 windows held 3.3 GB ... all that was ever asked for in them lay within 1.6 GB",
  `shadow.rs:7102-7112`).
- Eager host textures → lazy (2.3). Filler words → one resource per texture (2.3).
- Staging "4 GB in all, after which later textures stayed empty for the run" → room by what is
  alive (`draw.rs:3655-3662`).
- Block holes → 32 MiB blocks, fullest-first, evacuation (5.2).
- Render-target copies "grew from 2,319 MB at the world's first frame to 3,075 MB 150 s later in
  run 197 and never shrank" (`resource.rs:3556-3559`, diagnostics census only): **unfixed**.
- Snapshots: pooled memory (1.5).

### 5.4 Lifetimes (linger on release)

- Lists hold host copies, staging, uploads, pipelines, heaps until reset (`Deferred::kept`,
  `host.rs:3225-3230`); "Before lists held their textures, this freed a texture that lists not
  yet run still named (a GPU page fault)" (`resource.rs:4372-4380`).
- `retire(obj)` (`host.rs:876-888`): kept until submissions started **plus those the title has
  queued** have finished, plus `bury_lag` = 64 submissions (16 on limited RAM) (`host.rs:912-925`):
  "the device losses of the night of 2026-11-25 were page faults in memory nothing of ours named
  any more, at no command in particular."
- `keep_freed` (`host.rs:498-517`): empty blocks below 85 %, windows and staging for 5 minutes
  with RAM free, 1 GiB scratch: "A shader that reads past a view (a raw load through a typed,
  structured or constant buffer view has no end on AMD ...) ... where memory was given back it is
  a page fault, and the device is lost."
- Release of a texture retires its host copy and twin; descriptors naming it go stale
  (`resource.rs:4346-4405`).

---

## 6. Quirks found by experiment, and causes of past visual faults

### 6.1 Memory semantics the title relies on

1. Partial write-back only (1.5): "a fence list read as -1, title+0x4e9b54a".
2. The title releases resources before submitting lists that name them (5.4).
3. Description filler words 1 and 13 are stack garbage (2.3).
4. The title packs the next texture where a texture's large mips would be (2.5); "of two
   recorded world frames the levels some slot shows are 1.2 and 1.6 GB of the 6.3 and 6.7 GB of
   such host copies, and most of what was found 'changed' and uploaded again was other textures'
   bytes" (`resource.rs:1284-1290`).
5. One physical page at several addresses; writes through one, GPU reads at another (3.3).
6. The title's CPU reads GPU-written textures (ocean, exposure, trails) and buffers (readback
   rings 2-3 frames later, no fence) (1.5, 2.9).
7. Shaders read past views (raw loads have no end on AMD) → never free memory early (5.4).
8. Root views carry no size; mesh streams exceed 1 MiB (1.1).
9. CopyPageMappings is on the console's queue timeline; here it is immediate (3.2).

### 6.2 Buffer faults

- Characters/vehicles/roads "in shards" with the twin heap synced by 64 KiB blocks: whole blocks
  sent the CPU's stale bytes over skinned vertices; byte-compare missed rewrites of equal values
  (`port/twin.rs:24-46`). Fixed only with exact 4 KiB kernel pages on private memory. Lesson:
  any CPU→GPU sync of memory the GPU also writes must be exact-written-bytes, never
  "whole page" and never "compare with last sent".
- "meshes without bodies, exploded triangles": root views cut at 1 MiB (1.1).

### 6.3 Texture faults (black, grey, garbage, flicker, flashes)

- **Black from zeros of a partly mapped texture**: refresh during a remap filled missing pages
  with zeros: "of 16,135 textures a recorded frame's slots show, 2,382 had zeros in the first
  level shown; 137 of that frame's 787 repeated uploads put zeros over a filled level"
  (`texture.rs:552-566`). "road decals turned black for one frame, the way a block of zeros reads
  in BC1 (opaque black; in BC3 and BC7 it is see-through)" (`texture.rs:582-595`). Fix: wait for
  the remap (`MUD_TEXTURE_FILL_WAIT`), and wait up to 500 ms for all of a level's pages
  (`whole_levels_ms`: "700 such uploads in the four minutes").
- **Flicker of video frames**: textures written through another view (guard blind), hashed only
  every 8th frame: "the boot logo video and the loading animation flickered between old and new
  pictures" (`texture.rs:249-258`). Fix: "hot" textures hashed every check.
- **Black/grey while the upload is in flight**: slots shown before their upload ran; first
  uploads on the frame that needs them "was black or grey in that frame, and in the next"
  (`texture/ahead.rs:1-8`). Grey stand-in on roads "is the lighter, flatter patch that flashes";
  null view on data textures "heights, blend masks and normals read as zeros, the black road
  patches that came and went" (`texture/ahead.rs:185-205`). Mitigation: wait up to 3 ms per frame
  for uploads in flight.
- **Wrong texture shown**: keeping a slot on "a texture of the same description" while the new
  one waited: "roads with other roads' surfaces"; "tiles of pink, purple, noisy colour or glowing
  green on the road, black skid marks, a pink guard rail, each for one frame"
  (`descriptor/host.rs:1255-1262, 1489-1500`). With byte checks on: "gray roads with black spots,
  invisible objects and ghosting shadows".
- **Black from no room**: "slots null (black roads) and textures streamed in at small levels kept
  them (flat palm trees)" (`resource.rs:2449-2462`); "Held back, the slot stayed null (black) for
  as long as the card had no room, although its texture was on the card already"
  (`draw.rs:1245-1248`).
- **Garbage from block pieces**: a copy into a texture whose host copy is a block piece and was
  never uploaded: "drawn over a character's face with other textures' bytes"; a bake reading
  index-picked textures before their upload: "coloured specks all over the waitress's face for
  the whole diner scene (run n01)" (`list.rs:1340-1348`, `draw.rs:200-213`).
- **Black from host-only contents**: R9G9B9E5 views over R32_UINT targets (2.10); sky light cache
  "wrote all zeros from a first stage that held light (run 88)".
- **Repeated atlas tile**: indexed page table never made (2.3).
- Indexed textures backlog: "22,000 slots due, 2-3 minutes of black" at a scene's start
  (`draw.rs:3807`), "some forty seconds of a world without its textures" before block pieces
  (`pool.rs:6-10`).

### 6.4 Device losses tied to memory

- Freed memory read by in-flight lists (5.4, `bury_lag`).
- New memory not yet mapped in the card's address space: "only lists sent after it wait for it.
  Lists sent before run on, and read our descriptor heaps as they are: a slot that shows a texture
  in a new block is a page fault for them until the block is mapped" (`host.rs:300-319`): fix is
  `CREATE_NOT_RESIDENT` + `MakeResident` + wait, and ripe blocks; still "Every device loss with
  the pool in the report ... was a page fault at the first byte of a texture made that very
  millisecond, its title slot changed 'at once' while lists sent before it read that slot by
  index" (`pool.rs:1021-1028`) → slots changed only after earlier submissions finished
  (`show_new_later`).
- Tile mappings into an opened existing heap remove the device (1.4).
- "one such pass [compare/hash] over memory shared with the PC removed the device on another
  tree" (`port.rs:34-36`).

---

## 7. For the new engine

### 7.1 Checklist (each item a testable rule)

Buffers
- [ ] B1 Every title GPU address resolves to (host buffer, offset) via a span table of title
  buffers (registered at create, removed at release) plus windows for loose memory.
- [ ] B2 Host copies are UAV-capable and not UPLOAD heaps (shaders write them).
- [ ] B3 Before a submission runs, every range its lists read holds the title's bytes as of the
  submission, in **recorded order** with the lists' CPU-side work (title buffer copies, queue
  writes).
- [ ] B4 Title `CopyBufferRegion` between title buffers keeps title memory correct (old: CPU memcpy
  at submit) and later refreshes see the result.
- [ ] B5 What shaders wrote reaches title memory after the submission ran, **only the bytes the GPU
  changed** (dword granularity), never older copy bytes.
- [ ] B6 Root views sized to the end of their buffer (CBV 64 KiB); CBV address alignment 16 handled.
- [ ] B7 A barrier naming a buffer → UAV barrier (or proper buffer barrier on the host copy).
- [ ] B8 Readback paths: queue bottom-of-pipe writes and texture→buffer copies land in title memory
  after the list ran.

Textures
- [ ] T1 Host description: formats 118-120, stand-ins for 86/115/67 if refused, depth typeless,
  sRGB+UAV typeless, depth+UAV → twin; clear value mapped likewise.
- [ ] T2 Detiling with `mudskipper_formats::texture::Layout::detile` per subresource into
  `GetCopyableFootprints` rows; mip tail handling via `read_from`; zeros for levels not held.
- [ ] T3 XOR-mode or MSAA title-filled textures: detect and count (old: not uploaded).
- [ ] T4 Uploads run on the card **before** the list that samples them, after title memory was read
  at submission (no frame of latency).
- [ ] T5 Changed content is re-uploaded (write watch / guards / hash), including writes through
  other views and kernel (DirectStorage) writes.
- [ ] T6 A slot never shows a texture before its upload has run and every list sent before the slot
  change has finished (design.md rule; 6.3, 6.4).
- [ ] T7 Placed views: one resource per (address, desc without words 1 and 13).
- [ ] T8 Level-set changes from the view's MostDetailedMip handled without reading other textures'
  bytes.
- [ ] T9 Host-written (copy/resolve destination) textures stop being refreshed from title memory;
  destination initialised from title memory before the first host write.
- [ ] T10 Views over host-written targets' memory read the target's texels.
- [ ] T11 GPU-written textures the CPU reads (ocean kinds, Map reads) land in title memory.

Streaming and memory
- [ ] S1 CopyPageMappings kinds 0-3 through the page mapper; mark the range changed.
- [ ] S2 Remap/unmap/free events invalidate everything noted for the range; reads of title memory
  hold the reading lock; partial reads never become uploads of zeros over good data.
- [ ] S3 Every host object a list names is held until the list's submission finished; released
  objects retired behind every submitted and queued submission (+ lag).
- [ ] S4 New memory resident and mapped before any in-flight list can reach it through a slot.
- [ ] S5 Video memory under 90 % of the current budget (design.md target): lazy creation,
  idle eviction of title-filled copies only, re-upload on next use.
- [ ] S6 Per-list state tracking with a prelude; `legal_for` masks; console state bits stripped.

### 7.2 Recommended minimal correct first version (menus correct, then fast)

Correct before fast; each simplification below is safe, just slower, and each has a later
speedup in brackets.

1. **Buffers: copy whole ranges at submission, no write watch.** Span table of title buffers from
   `create_*`; windows of 4 MiB for loose memory. Host copy: CUSTOM write-back L0 buffer, UAV
   allowed, created resident before first use. At `ExecuteCommandLists`, on the submit thread,
   walk each list's tape in order: for each read range `memcpy` title → host copy (dedupe per
   range per submission), do title buffer copies as CPU memcpy on title memory in the same
   order. Menus touch few MB; whole-range copies are fine. [Later: write watch per 64 KiB page,
   4 KiB parts; card buffers in VRAM for the big heap.]
2. **GPU writes: snapshot + dword diff + write-back after the fence.** Snapshot declared UAV
   ranges right after their refresh; after the submission's fence, write back only dwords where
   host copy != snapshot. [Later: compare on the card.]
3. **Textures: lazy host copy, upload by content hash.** Make the host texture at the first list
   that names it (committed, DEFAULT heap, resident + waited). At submission, for every
   title-filled texture the submission samples: read its title memory (under
   `title_memory_reading`), digest; if the digest differs from the last upload's, detile all
   subresources (non-XOR; count XOR) into a fresh upload buffer and record copies in a prelude
   list submitted just before. Ignore held levels at first only if the view's first level is 0;
   otherwise create the host copy from `base_level` as the old code does (reading larger levels
   reads another texture's bytes — needed for correctness, not speed). [Later: write watch and
   guards instead of hashing; blocks; staging reuse; level cache.]
4. **Targets/depth/UAV**: host-only, committed, `legal_for` initial state; depth+UAV twin only
   when a depth texture with UAV flag appears (count until then). No eviction.
5. **States**: per-copy real state + per-list first/last states + prelude transitions. Title
   barriers transition from the tracked state; buffer barriers → global UAV barrier.
6. **Page mappings**: call the mapper at call time (as old), then treat the range as written
   (re-hash next use). Keep `MUD_COPY_IN_ORDER`-like ordering available as a switch from day one,
   since console semantics are queue-ordered.
7. **Lifetimes**: lists hold everything; release → retire behind started + queued submissions
   with a lag (start at 64, measure); never reuse freed VRAM in the first version.
8. **Budget**: none beyond lazy creation for menus; add the idle sweep of title-filled copies
   before world entry (the 9.2 GB pre-world texture set).
9. **Measurement from day one** (design.md watch layer): counters for uploads, zero-filled reads,
   XOR textures skipped, bytes refreshed, bytes written back, slots shown before upload landed.

### 7.3 Open questions

1. Are any **title-filled** textures in XOR modes (17/18, 21-27)? Old engine skips them with one
   warning (`texture.rs:2682`); the frequency is not recorded. If any, the XOR addressing for
   the console's pipe/bank configuration is needed.
2. Should the new engine use **port 1 in place** (`OpenExistingHeapFromAddress1` on our own
   section view) for the 185 MB graphics heap on AMD from the start? Old notes say the 7900 XTX
   "takes that well", but it was never default; its CPU-side readers assume no in-flight GPU
   writes (`port.rs:44-50`).
3. CopyPageMappings ordering: immediate (old default) vs on the queue timeline. Which faults did
   immediate mapping cause? `MUD_COPY_IN_ORDER` is "a diagnostic"; no run result recorded here.
4. Root view sizes: `crate::rootsize` gives sizes for some; is "to end of buffer" acceptable for
   copy cost on the 174 MB heap, or must sizes come from shader reflection?
5. Indexed (bindless) textures: the old engine discovers them by a heap pass with budgets and
   stand-ins, which design.md forbids. What upload trigger guarantees "never a stand-in" without
   uploading every slot in the heap? (Descriptor spec.)
6. Compression metadata planes are not in the console sizes (`Texture` shortcut): does the title
   size any pool from console sizes of targets (risk of overlap in the alias pool)?
7. Render-target copy growth (5.3) is unexplained: aliased targets with own memory each? (Alias
   pool sharing would answer it.)
8. `texback` kinds are a hard-coded list by size/format; a general rule (CPU read of GPU-written
   texture memory) is not known.
9. Placed views over host-copied memory ("HERO LEAD", `texture.rs:874`): how often, and should
   they alias the host texture like 2.10?
10. Stand-in formats 86/115/67 on AMD: does the 7900 XTX accept RT+typed UAV natively (then no
    stand-in)? The old code decides at run time; record the answer.
11. ABI of the `out`-first device size queries (`abi-device.md` 2.3 note) affects
    `GetResourceAllocationInfo` used by streaming asserts.
