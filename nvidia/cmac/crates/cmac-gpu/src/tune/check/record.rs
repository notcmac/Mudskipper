//! B3's recorder core (the learning plan's §5 B3, design-b3 §2.2 and §4.3): what one shadow check
//! records into a list, with no `HostList` and no `State`, so the hardware test drives it as the
//! game does.
//!
//! The order is V-then-O: save every output into the arena's `Pre` region, run the variant, copy
//! its outputs to `B`, restore them from `Pre`, run the game's own dispatch (the caller, between
//! [`Shadow::before`] and [`Shadow::after`]), copy to `A`, then compare `A` with `B` word by word
//! on the card. The frame goes on with the bytes the original wrote.
//!
//! Everything goes through buffers: a texture subresource is copied into a placed footprint of
//! the arena and back. The compare reads raw words (no typed loads), so `-0`/`+0`, NaN payloads
//! and denormals all count; it reads only the bytes of each row (a footprint's row padding is
//! never written by a copy, so it would hold the last check's bytes), with the last word of a row
//! masked to the row's bytes.
//!
//! Rules (review B §4.6): copies and dispatches go through the raw list the caller hands in
//! (`list.list.quiet()` in the game, never the `Rec` deref, which flushes held barriers as
//! work); the [`Waits`] the caller hands in bracket each batch of copies (`barriers::wait_alone`
//! in the game, so held title barriers are recorded first); and the core records its own global
//! barriers after each batch too, so nothing it does leans on a wait the engine may hold back.
//! The draw form (design-px §4, `super::draws`) reuses this core: an output is a buffer range or
//! texture subresources in a layout; a render target's `RENDER_TARGET` layout goes through the
//! same brackets (`barriers::around` leaves it with the render-target sync), and the variant's
//! faults go to the graphics root's parameter ([`Faults::graphics`]). The steps' copies are the
//! same; between the variant's draw and the copies the global barriers wait for everything.
//!
//! Cache: NONE. Not in the translator; it moves no key.

use smallvec::SmallVec;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{Interface, s};

use super::Unchecked;
use crate::barriers::{
    self, ACCESS_COMMON, ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_UNORDERED_ACCESS, Global, SYNC_ALL, SYNC_ALL_SHADING,
    SYNC_COPY,
};

/// The most outputs one check copies (a dispatch with more is refused as too big).
pub(crate) const MOST_OUTS: usize = 8;
/// Checks the result ring holds at once (one in flight in v1; the rest let a lost one age out).
pub(crate) const RING_CHECKS: u32 = 8;
/// One output's result: differing words, `!first` (0: none), the XOR of the differing bits, seq.
const SLOT_BYTES: u64 = 16;
const RING_BYTES: u64 = RING_CHECKS as u64 * MOST_OUTS as u64 * SLOT_BYTES;
/// A placed footprint's alignment (`D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`), used for every piece.
const ALIGN: u64 = 512;
/// What a buffer output's range is widened to (copies are free to align; it covers the 16-byte
/// bias of a raw root view).
pub(crate) const BUFFER_ALIGN: u64 = 256;
/// The compare's threads a group, and the most groups one compare dispatch runs.
const THREADS: u64 = 256;
const MOST_GROUPS: u64 = 1024;

/// One output of the dispatch under check: what the variant and the original may write.
#[derive(Clone, Debug)]
pub(crate) enum Out {
    /// `len` bytes of `buffer` from `offset` (a title buffer's host copy). `root`: reached through a
    /// root view (bound to the end of the title's buffer), else through a table entry: event 878
    /// splits `TooBig` by it.
    /// `readback`: the title's CPU reads it (risk-2; false unless `CMAC_AMD_READBACK_WRITERS`).
    Buffer { buffer: ID3D12Resource, offset: u64, len: u64, root: bool, readback: bool },
    /// Subresources `subs` of a host texture, in enhanced-barrier layout `layout` now.
    /// `readback` as for a buffer.
    Texture { texture: ID3D12Resource, subs: SmallVec<[u32; 4]>, layout: u32, readback: bool },
}

impl Out {
    pub(crate) fn is_buffer(&self) -> bool {
        matches!(self, Out::Buffer { .. })
    }

    /// Whether the title's CPU reads it (risk-2).
    pub(crate) fn is_readback(&self) -> bool {
        matches!(self, Out::Buffer { readback: true, .. } | Out::Texture { readback: true, .. })
    }
}

/// A byte range of one buffer, before [`joined`]: `key` names the buffer, `size` its width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) key: usize,
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) size: u64,
    pub(crate) root: bool,
    /// Of a readback object's copy (risk-2): joined ranges keep it.
    pub(crate) readback: bool,
}

/// Buffer ranges widened to [`BUFFER_ALIGN`] bounds (never past the buffer's end) and joined
/// where two of the same buffer meet or touch. A range is never split. Sorted by buffer, start.
pub(crate) fn joined(mut ranges: Vec<Range>) -> Vec<Range> {
    for r in &mut ranges {
        r.start -= r.start % BUFFER_ALIGN;
        r.end = r.end.div_ceil(BUFFER_ALIGN).saturating_mul(BUFFER_ALIGN).min(r.size).max(r.start);
    }
    ranges.sort_by_key(|r| (r.key, r.start, r.end));
    let mut out: Vec<Range> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if last.key == r.key && r.start <= last.end => {
                last.end = last.end.max(r.end);
                last.root |= r.root;
                last.readback |= r.readback;
            }
            _ => out.push(r),
        }
    }
    out
}

/// One contiguous piece of an output in an arena region: a buffer range, or one texture
/// subresource as a placed footprint.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Piece {
    /// Its output's index.
    pub(crate) out: u8,
    /// The texture subresource (0 for a buffer).
    pub(crate) sub: u32,
    /// Byte offset in each region (`Pre`, `B`, `A` share the layout).
    pub(crate) at: u64,
    /// The texture's footprint, its `Offset` relative to the region; none for a buffer.
    pub(crate) footprint: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    /// Rows (all depth slices), the bytes of each that a copy writes, and the pitch between rows.
    pub(crate) rows: u32,
    pub(crate) row_bytes: u64,
    pub(crate) pitch: u64,
    /// The rows of one depth slice (to tell y from z).
    pub(crate) slice_rows: u32,
    /// The output's compared words before this piece (the first differing word's index counts
    /// over the output's pieces in order).
    pub(crate) first_word: u64,
}

impl Piece {
    /// Words compared per row (the last masked to the row's bytes).
    pub(crate) fn row_words(&self) -> u64 {
        self.row_bytes.div_ceil(4)
    }

    /// Words compared in all.
    pub(crate) fn words(&self) -> u64 {
        self.row_words() * u64::from(self.rows)
    }

    /// The mask of a row's last word: the bytes the row has of it.
    pub(crate) fn tail_mask(&self) -> u32 {
        match self.row_bytes % 4 {
            0 => u32::MAX,
            n => (1u32 << (8 * n)) - 1,
        }
    }
}

/// How a check's outputs lie in each arena region.
#[derive(Clone, Debug, Default)]
pub(crate) struct Plan {
    pub(crate) pieces: Vec<Piece>,
    /// One region's bytes in use.
    pub(crate) bytes: u64,
    /// How many outputs.
    pub(crate) outs: u8,
}

/// The arena layout of `outs`, or why not: more than [`MOST_OUTS`], a multisampled texture, no
/// footprint, or more than `budget` bytes (`TooBigRoot` when the largest output is a root
/// view's, else `TooBigTable`).
pub(crate) fn plan(device: &ID3D12Device, outs: &[Out], budget: u64) -> Result<Plan, Unchecked> {
    let mut plan = Plan { outs: outs.len().min(255) as u8, ..Plan::default() };
    if outs.len() > MOST_OUTS {
        return Err(Unchecked::TooBigTable);
    }
    let mut cursor = 0u64;
    let mut largest = (0u64, false);
    for (i, out) in outs.iter().enumerate() {
        let start = cursor;
        let mut first_word = 0u64;
        match out {
            Out::Buffer { len, root, .. } => {
                let at = cursor.next_multiple_of(ALIGN);
                let piece =
                    Piece { out: i as u8, sub: 0, at, footprint: None, rows: 1, row_bytes: *len, pitch: *len, slice_rows: 1, first_word };
                cursor = at + len;
                plan.pieces.push(piece);
                if *len > largest.0 {
                    largest = (*len, *root);
                }
            }
            Out::Texture { texture, subs, .. } => {
                // SAFETY: a live resource.
                let desc = unsafe { texture.GetDesc() };
                if desc.SampleDesc.Count > 1 {
                    return Err(Unchecked::Other);
                }
                for &sub in subs {
                    let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                    let (mut rows, mut row_bytes, mut total) = (0u32, 0u64, 0u64);
                    // SAFETY: outputs for one subresource of a live description.
                    unsafe {
                        device.GetCopyableFootprints(&desc, sub, 1, 0, Some(&mut fp), Some(&mut rows), Some(&mut row_bytes), Some(&mut total))
                    };
                    if total == 0 || total == u64::MAX || rows == 0 {
                        return Err(Unchecked::Other);
                    }
                    let at = cursor.next_multiple_of(ALIGN);
                    fp.Offset = at;
                    let depth = fp.Footprint.Depth.max(1);
                    let piece = Piece {
                        out: i as u8,
                        sub,
                        at,
                        footprint: Some(fp),
                        rows: rows * depth,
                        row_bytes,
                        pitch: u64::from(fp.Footprint.RowPitch),
                        slice_rows: rows,
                        first_word,
                    };
                    first_word += piece.words();
                    cursor = at + total;
                    plan.pieces.push(piece);
                }
                if cursor - start > largest.0 {
                    largest = (cursor - start, false);
                }
            }
        }
    }
    plan.bytes = cursor;
    if cursor > budget {
        return Err(if largest.1 { Unchecked::TooBigRoot } else { Unchecked::TooBigTable });
    }
    Ok(plan)
}

/// Where a differing word lies: its output, subresource and texel (textures), or its byte in the
/// buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct Spot {
    pub(crate) out: u8,
    pub(crate) sub: u32,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) z: u32,
    /// The byte in the buffer (from the output's first byte), or in the row of a texture.
    pub(crate) byte: u64,
}

impl Spot {
    /// Packed for the black box: output (8 bits), subresource (8), x and y (24 each); a buffer's
    /// byte offset after its output's 8 bits.
    pub(crate) fn packed(&self, buffer: bool) -> u64 {
        if buffer {
            u64::from(self.out) | self.byte << 8
        } else {
            u64::from(self.out) | u64::from(self.sub & 0xFF) << 8 | u64::from(self.x & 0xFF_FFFF) << 16 | u64::from(self.y & 0xFF_FFFF) << 40
        }
    }
}

/// The place of word `word` (counted over output `out`'s pieces in order) on the CPU.
pub(crate) fn locate(plan: &Plan, out: u8, word: u64) -> Option<Spot> {
    let piece = plan.pieces.iter().find(|p| p.out == out && word >= p.first_word && word < p.first_word + p.words())?;
    let w = word - piece.first_word;
    let (row, col) = (w / piece.row_words(), w % piece.row_words());
    let byte = col * 4;
    let Some(fp) = piece.footprint else {
        return Some(Spot { out, sub: 0, byte: w * 4, ..Spot::default() });
    };
    let width = u64::from(fp.Footprint.Width.max(1));
    let texel = (piece.row_bytes / width).max(1);
    let row = row as u32;
    Some(Spot {
        out,
        sub: piece.sub,
        x: (byte / texel) as u32,
        y: row % piece.slice_rows.max(1),
        z: row / piece.slice_rows.max(1),
        byte,
    })
}

/// A default-heap buffer of the layer's own (zeroed at creation, as committed resources are).
pub(crate) fn buffer(device: &ID3D12Device, bytes: u64, heap: D3D12_HEAP_TYPE, unordered: bool) -> windows::core::Result<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if unordered { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let props = D3D12_HEAP_PROPERTIES { Type: heap, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
    let state = if heap == D3D12_HEAP_TYPE_READBACK { D3D12_RESOURCE_STATE_COPY_DEST } else { D3D12_RESOURCE_STATE_COMMON };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: the descriptions and the out pointer live through the call.
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)? };
    made.ok_or_else(windows::core::Error::empty)
}

/// The three regions of the arena.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Region {
    /// The outputs before the variant ran.
    Pre = 0,
    /// The variant's outputs.
    B = 1,
    /// The original's outputs.
    A = 2,
}

/// One default-heap buffer of three regions of `budget` bytes each: made at a session's first
/// check, released when it ends. Nothing is made outside a tuning session.
pub(crate) struct Arena {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) budget: u64,
    gpu: u64,
}

impl Arena {
    pub(crate) fn new(device: &ID3D12Device, budget: u64) -> windows::core::Result<Self> {
        let budget = budget.next_multiple_of(ALIGN);
        let buffer = buffer(device, 3 * budget, D3D12_HEAP_TYPE_DEFAULT, true)?;
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        Ok(Arena { buffer, budget, gpu })
    }

    /// The byte offset of region `r` in the buffer.
    pub(crate) fn base(&self, r: Region) -> u64 {
        r as u64 * self.budget
    }

    /// The card address of byte `at` of region `r`.
    pub(crate) fn gpu(&self, r: Region, at: u64) -> u64 {
        self.gpu + self.base(r) + at
    }
}

/// The compare's results: [`RING_CHECKS`] × [`MOST_OUTS`] slots of 16 bytes on the card, the
/// read-back copy (mapped once) and a buffer of zeros to clear a check's slots from.
pub(crate) struct Ring {
    pub(crate) result: ID3D12Resource,
    pub(crate) readback: ID3D12Resource,
    zeros: ID3D12Resource,
    /// The read-back buffer's mapped bytes (an address: kept across threads).
    mapped: usize,
}

// SAFETY: the mapped pointer is read with volatile loads only; the resources are free-threaded.
unsafe impl Send for Ring {}
// SAFETY: as above.
unsafe impl Sync for Ring {}

impl Ring {
    pub(crate) fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let result = buffer(device, RING_BYTES, D3D12_HEAP_TYPE_DEFAULT, true)?;
        let readback = buffer(device, RING_BYTES, D3D12_HEAP_TYPE_READBACK, false)?;
        let zeros = buffer(device, RING_BYTES, D3D12_HEAP_TYPE_DEFAULT, false)?;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: a read-back buffer, mapped whole for the ring's life.
        unsafe { readback.Map(0, None, Some(&mut mapped))? };
        Ok(Ring { result, readback, zeros, mapped: mapped as usize })
    }

    /// The first slot of check `check` (its outputs' slots follow).
    pub(crate) fn first_slot(check: u32) -> u32 {
        (check % RING_CHECKS) * MOST_OUTS as u32
    }

    /// Slot `slot` as the last read-back copy left it: `[differing, !first, xor, seq]`. Its seq is
    /// read before and after the rest. Only read once the list that copied it is done (its
    /// fence reached, `super::poll`): D3D12 promises no order within a copy before its fence, and
    /// the seq check alone cannot tell a seq that landed before the other words.
    pub(crate) fn read(&self, slot: u32) -> Option<[u32; 4]> {
        if u64::from(slot) * SLOT_BYTES >= RING_BYTES || self.mapped == 0 {
            return None;
        }
        let at = (self.mapped as *const u32).wrapping_add(slot as usize * 4);
        // SAFETY: inside the mapped read-back buffer; volatile, as the card writes it.
        unsafe {
            let seq = at.add(3).read_volatile();
            let words = [at.read_volatile(), at.add(1).read_volatile(), at.add(2).read_volatile(), seq];
            (at.add(3).read_volatile() == seq).then_some(words)
        }
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`.
        unsafe { self.readback.Unmap(0, None) };
    }
}

/// The compare: one FXC `cs_5_1` program (no shipped DXIL, no run-time DXC), with constants b0
/// (8 words), root SRVs t0 (`A`) and t1 (`B`) and the root UAV u0 (the result slots).
pub(crate) struct ComparePass {
    pub(crate) root: ID3D12RootSignature,
    pub(crate) pso: ID3D12PipelineState,
}

/// Each thread walks words `i` of one piece (`row_words` a row, rows `pitch_words` apart); a
/// differing word adds to the slot's count, its index (counted over the output) is kept as
/// `!first` by `InterlockedMax` (so the least wins; 0 means none), and the differing bits are
/// XOR-ed in. Thread 0 of group 0 writes the seq, so the slot tells which check it holds.
const COMPARE: &str = "
cbuffer C : register(b0) { uint words; uint slot; uint seq; uint groups; uint row_words; uint pitch_words; uint base; uint tail_mask; };
ByteAddressBuffer A : register(t0);
ByteAddressBuffer B : register(t1);
RWByteAddressBuffer R : register(u0);
[numthreads(256, 1, 1)]
void main(uint3 g : SV_GroupID, uint3 t : SV_GroupThreadID) {
    uint diff = 0; uint first = 0; uint x = 0;
    for (uint i = g.x * 256 + t.x; i < words; i += groups * 256) {
        uint row = i / row_words;
        uint col = i - row * row_words;
        uint at = 4 * (row * pitch_words + col);
        uint mask = col == row_words - 1 ? tail_mask : 0xFFFFFFFFu;
        uint a = A.Load(at) & mask;
        uint b = B.Load(at) & mask;
        if (a != b) { diff++; first = max(first, 0xFFFFFFFFu - (base + i)); x ^= a ^ b; }
    }
    uint o = slot * 16;
    if (diff != 0) {
        uint ignored;
        R.InterlockedAdd(o + 0, diff, ignored);
        R.InterlockedMax(o + 4, first, ignored);
        R.InterlockedXor(o + 8, x, ignored);
    }
    if (g.x == 0 && t.x == 0) { R.Store(o + 12, seq); }
}
";

impl ComparePass {
    pub(crate) fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let params = [
            crate::host::root_param_constants(0, 8),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ];
        let root = crate::host::root_signature_from_params(device, &params)?;
        let code = crate::host::compile(COMPARE, s!("main"), s!("cs_5_1"))?;
        // SAFETY: the description and the compiled bytes live through the call.
        let pso = unsafe {
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })?
        };
        Ok(ComparePass { root, pso })
    }
}

/// The waits around each batch of copies: `barriers::wait_alone` on the `HostList` in the game
/// (held title barriers recorded first), plain global barriers in the hardware test.
pub(crate) trait Waits {
    /// Everything recorded before is done, and visible to the copies that follow.
    fn before_copy(&self, buffers_only: bool);
    /// The copies are done before anything that follows.
    fn after_copy(&self, buffers_only: bool);
}

/// [`Waits`] as plain global barriers on a list of the layer's own.
#[cfg_attr(not(test), allow(dead_code))] // (Its callers are tests; wave 3.)
pub(crate) struct PlainWaits<'a>(pub(crate) &'a ID3D12GraphicsCommandList7);

impl Waits for PlainWaits<'_> {
    fn before_copy(&self, _: bool) {
        global(self.0, BEFORE_COPY);
    }
    fn after_copy(&self, _: bool) {
        global(self.0, AFTER_COPY);
    }
}

/// Anything before, then copies.
#[cfg_attr(not(test), allow(dead_code))] // (Its callers are tests; wave 3.)
const BEFORE_COPY: Global = Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] };
/// Copies, then anything.
const AFTER_COPY: Global = Global { sync: [SYNC_COPY, SYNC_ALL], access: [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_COMMON] };
/// A copy's read, then a copy's write of the same bytes (capture `B`, then restore).
const COPY_BETWEEN: Global = Global { sync: [SYNC_COPY, SYNC_COPY], access: [ACCESS_COPY_SOURCE, ACCESS_COPY_DEST] };
/// The compare's writes, then the read-back copy.
const COMPARE_TO_COPY: Global = Global { sync: [SYNC_ALL_SHADING, SYNC_COPY], access: [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE] };

/// One global barrier on `list7`.
pub(crate) fn global(list7: &ID3D12GraphicsCommandList7, g: Global) {
    let barriers = [g];
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: barriers.as_ptr().cast() },
    };
    // SAFETY: an open list; `Global` has `D3D12_GLOBAL_BARRIER`'s layout and outlives the call.
    unsafe { list7.Barrier(&[group]) };
}

/// What a step recorded: copies and bytes copied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Moved {
    pub(crate) copies: u32,
    pub(crate) bytes: u64,
}

impl std::ops::AddAssign for Moved {
    fn add_assign(&mut self, o: Moved) {
        self.copies += o.copies;
        self.bytes += o.bytes;
    }
}

/// The layer's faults buffer (`SLOT_FAULTS`, review B §4.1): allowed and not compared. The
/// original's marks go to the engine's buffer as in any frame; the variant's never do: its run
/// gets the session's scratch one, `param` set to `scratch` around it, then back to `real` for
/// the original.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Faults {
    pub(crate) param: u32,
    pub(crate) scratch: u64,
    pub(crate) real: u64,
    /// A draw's (the graphics root's parameter, §5b B3g), else a dispatch's.
    pub(crate) graphics: bool,
}

impl Faults {
    /// Points the faults parameter at `address` on `list`.
    ///
    /// # Safety
    /// An open list with the pipeline's root signature bound on the stated bind point.
    unsafe fn set(&self, list: &ID3D12GraphicsCommandList, address: u64) {
        // SAFETY: as the caller promised.
        unsafe {
            if self.graphics {
                list.SetGraphicsRootUnorderedAccessView(self.param, address);
            } else {
                list.SetComputeRootUnorderedAccessView(self.param, address);
            }
        }
    }
}

/// One shadow check's recording.
pub(crate) struct Shadow<'a> {
    /// The raw list (`quiet()` in the game).
    pub(crate) list: &'a ID3D12GraphicsCommandList,
    pub(crate) outs: &'a [Out],
    pub(crate) plan: &'a Plan,
    pub(crate) arena: &'a Arena,
    pub(crate) ring: &'a Ring,
    /// Its ring index ([`Ring::first_slot`]) and seq.
    pub(crate) check: u32,
    pub(crate) seq: u32,
}

impl Shadow<'_> {
    fn list7(&self) -> Option<ID3D12GraphicsCommandList7> {
        self.list.cast::<ID3D12GraphicsCommandList7>().ok()
    }

    fn buffers_only(&self) -> bool {
        self.outs.iter().all(Out::is_buffer)
    }

    /// The texture barriers that take every output subresource to `access` (a copy's) and back.
    fn brackets(&self, access: u32) -> (Vec<barriers::Texture>, Vec<barriers::Texture>) {
        let mut there = Vec::new();
        let mut back = Vec::new();
        for out in self.outs {
            if let Out::Texture { texture, subs, layout, .. } = out {
                if barriers::holds(*layout, access) {
                    continue;
                }
                for &sub in subs {
                    let [to, from] = barriers::around(texture, [sub, 0, 0, 0, 0, 0], *layout, access);
                    there.push(to);
                    back.push(from);
                }
            }
        }
        (there, back)
    }

    /// Copies every output into region `r`.
    unsafe fn copy_out(&self, r: Region) -> Moved {
        let mut moved = Moved::default();
        for piece in &self.plan.pieces {
            let out = &self.outs[usize::from(piece.out)];
            let to = self.arena.base(r) + piece.at;
            // SAFETY: an open list; live resources; the ranges are the plan's.
            unsafe {
                match (out, piece.footprint) {
                    (Out::Buffer { buffer, offset, len, .. }, _) => {
                        self.list.CopyBufferRegion(&self.arena.buffer, to, buffer, *offset, *len);
                        moved.bytes += len;
                    }
                    (Out::Texture { texture, .. }, Some(mut fp)) => {
                        fp.Offset = to;
                        let dst = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&self.arena.buffer),
                            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
                        };
                        let src = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(texture),
                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: piece.sub },
                        };
                        self.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                        moved.bytes += piece.pitch * u64::from(piece.rows);
                    }
                    (Out::Texture { .. }, None) => continue,
                }
            }
            moved.copies += 1;
        }
        moved
    }

    /// Copies region `Pre` back into every output.
    unsafe fn copy_in(&self) -> Moved {
        let mut moved = Moved::default();
        for piece in &self.plan.pieces {
            let out = &self.outs[usize::from(piece.out)];
            let from = self.arena.base(Region::Pre) + piece.at;
            // SAFETY: an open list; live resources; the ranges are the plan's.
            unsafe {
                match (out, piece.footprint) {
                    (Out::Buffer { buffer, offset, len, .. }, _) => {
                        self.list.CopyBufferRegion(buffer, *offset, &self.arena.buffer, from, *len);
                        moved.bytes += len;
                    }
                    (Out::Texture { texture, .. }, Some(mut fp)) => {
                        fp.Offset = from;
                        let dst = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(texture),
                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: piece.sub },
                        };
                        let src = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&self.arena.buffer),
                            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
                        };
                        self.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                        moved.bytes += piece.pitch * u64::from(piece.rows);
                    }
                    (Out::Texture { .. }, None) => continue,
                }
            }
            moved.copies += 1;
        }
        moved
    }

    /// Steps 1-5 of design-b3 §2.2: save the outputs, run `variant` (`run` records the same
    /// dispatch the original makes, with the bound root arguments, which survive
    /// `SetPipelineState` while the root signature is the same object), capture `B`, restore.
    /// Leaves `original` set, for the caller's own dispatch. `faults`: a scratch faults buffer for
    /// the variant's run.
    ///
    /// # Safety
    /// An open list with `original`'s root signature and arguments bound; `variant` has the same
    /// root signature object; the outputs are live and in their stated layouts.
    pub(crate) unsafe fn before(
        &self,
        waits: &dyn Waits,
        variant: &ID3D12PipelineState,
        original: &ID3D12PipelineState,
        faults: Option<Faults>,
        run: &mut dyn FnMut(),
    ) -> Moved {
        let Some(list7) = self.list7() else { return Moved::default() };
        let only = self.buffers_only();
        let mut moved = Moved::default();
        let (to_src, from_src) = self.brackets(ACCESS_COPY_SOURCE);
        let (to_dst, from_dst) = self.brackets(ACCESS_COPY_DEST);
        // SAFETY: as the caller promised.
        unsafe {
            // 1-2: save.
            waits.before_copy(only);
            barriers::record_textures(self.list, &to_src);
            moved += self.copy_out(Region::Pre);
            barriers::record_textures(self.list, &from_src);
            waits.after_copy(only);
            global(&list7, AFTER_COPY);
            // 3: the variant.
            self.list.SetPipelineState(variant);
            if let Some(f) = faults {
                f.set(self.list, f.scratch);
            }
            run();
            if let Some(f) = faults {
                f.set(self.list, f.real);
            }
            // 4: capture B.
            waits.before_copy(only);
            barriers::record_textures(self.list, &to_src);
            moved += self.copy_out(Region::B);
            barriers::record_textures(self.list, &from_src);
            global(&list7, COPY_BETWEEN);
            // 5: restore.
            barriers::record_textures(self.list, &to_dst);
            moved += self.copy_in();
            barriers::record_textures(self.list, &from_dst);
            waits.after_copy(only);
            global(&list7, AFTER_COPY);
            self.list.SetPipelineState(original);
        }
        moved
    }

    /// Steps 7-8: capture `A`, clear the check's result slots, compare `A` with `B` per piece,
    /// and copy the slots to the read-back ring. The compare sets its own root signature and
    /// pipeline: the caller binds everything again after it (`State::after_foreign`).
    ///
    /// # Safety
    /// [`Shadow::before`] was recorded on this list, then the original's dispatch.
    pub(crate) unsafe fn after(&self, waits: &dyn Waits, compare: &ComparePass) -> Moved {
        let Some(list7) = self.list7() else { return Moved::default() };
        let only = self.buffers_only();
        let mut moved = Moved::default();
        let (to_src, from_src) = self.brackets(ACCESS_COPY_SOURCE);
        let first = u64::from(Ring::first_slot(self.check));
        let slots = u64::from(self.plan.outs.max(1));
        // SAFETY: as the caller promised; live resources of the session.
        unsafe {
            waits.before_copy(only);
            barriers::record_textures(self.list, &to_src);
            moved += self.copy_out(Region::A);
            barriers::record_textures(self.list, &from_src);
            self.list.CopyBufferRegion(&self.ring.result, first * SLOT_BYTES, &self.ring.zeros, first * SLOT_BYTES, slots * SLOT_BYTES);
            waits.after_copy(only);
            global(&list7, AFTER_COPY);
            self.list.SetComputeRootSignature(&compare.root);
            self.list.SetPipelineState(&compare.pso);
            let result = self.ring.result.GetGPUVirtualAddress();
            for piece in &self.plan.pieces {
                let words = piece.words();
                if words == 0 {
                    continue;
                }
                let groups = words.div_ceil(THREADS).clamp(1, MOST_GROUPS);
                let constants = [
                    words as u32,
                    first as u32 + u32::from(piece.out),
                    self.seq,
                    groups as u32,
                    piece.row_words() as u32,
                    (piece.pitch / 4).max(piece.row_words()) as u32,
                    piece.first_word as u32,
                    piece.tail_mask(),
                ];
                self.list.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
                self.list.SetComputeRootShaderResourceView(1, self.arena.gpu(Region::A, piece.at));
                self.list.SetComputeRootShaderResourceView(2, self.arena.gpu(Region::B, piece.at));
                self.list.SetComputeRootUnorderedAccessView(3, result);
                self.list.Dispatch(groups as u32, 1, 1);
            }
            global(&list7, COMPARE_TO_COPY);
            self.list.CopyBufferRegion(&self.ring.readback, first * SLOT_BYTES, &self.ring.result, first * SLOT_BYTES, slots * SLOT_BYTES);
            global(&list7, AFTER_COPY);
        }
        moved.copies += 2;
        moved
    }
}

/// One output's result as the ring holds it, for check seq `seq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutResult {
    pub(crate) differing: u32,
    /// The first differing word (counted over the output's pieces), if any.
    pub(crate) first: Option<u64>,
    pub(crate) xor: u32,
}

/// The results of check `check` with seq `seq` and `outs` outputs, once every slot holds them.
pub(crate) fn results(ring: &Ring, check: u32, seq: u32, outs: u8) -> Option<SmallVec<[OutResult; MOST_OUTS]>> {
    let first = Ring::first_slot(check);
    let mut got = SmallVec::new();
    for o in 0..u32::from(outs.max(1)) {
        let [differing, inv, xor, s] = ring.read(first + o)?;
        if s != seq {
            return None;
        }
        got.push(slot_result(differing, inv, xor));
    }
    Some(got)
}

/// A slot's words as a result: `!first` 0 is none.
pub(crate) fn slot_result(differing: u32, inv: u32, xor: u32) -> OutResult {
    OutResult { differing, first: (differing != 0 && inv != 0).then(|| u64::from(u32::MAX - inv)), xor }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(key: usize, start: u64, end: u64, size: u64, root: bool) -> Range {
        Range { key, start, end, size, root, readback: false }
    }

    /// Design-b3 §11, test 5: widened to 256, joined where they meet, never split.
    #[test]
    fn buffer_outputs_are_widened_to_256_and_joined_never_split() {
        // Widened both ways; the end held at the buffer's end.
        assert_eq!(joined(vec![r(1, 300, 310, 4096, false)]), vec![r(1, 256, 512, 4096, false)]);
        assert_eq!(joined(vec![r(1, 4000, 4090, 4090, true)]), vec![r(1, 3840, 4090, 4090, true)]);
        // Two that meet after widening are one; the root flag is kept.
        assert_eq!(joined(vec![r(1, 0, 100, 4096, false), r(1, 400, 600, 4096, true)]), vec![r(1, 0, 768, 4096, true)]);
        // Two of different buffers, or apart, stay two; one inside another adds nothing.
        assert_eq!(
            joined(vec![r(2, 0, 10, 4096, false), r(1, 2048, 2050, 4096, false), r(1, 0, 10, 4096, false), r(1, 2049, 2049, 4096, false)]),
            vec![r(1, 0, 256, 4096, false), r(1, 2048, 2304, 4096, false), r(2, 0, 256, 4096, false)]
        );
        // A long range is never split.
        assert_eq!(joined(vec![r(3, 0, 1 << 30, 1 << 31, false)]), vec![r(3, 0, 1 << 30, 1 << 31, false)]);
    }

    #[test]
    fn a_rows_last_word_is_masked_to_its_bytes() {
        let p = |row_bytes| Piece { out: 0, sub: 0, at: 0, footprint: None, rows: 3, row_bytes, pitch: 256, slice_rows: 3, first_word: 0 };
        assert_eq!((p(8).row_words(), p(8).tail_mask(), p(8).words()), (2, u32::MAX, 6));
        assert_eq!((p(5).row_words(), p(5).tail_mask()), (2, 0xFF));
        assert_eq!(p(7).tail_mask(), 0xFF_FFFF);
    }

    #[test]
    fn the_first_differing_word_maps_back_to_its_place() {
        let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        fp.Footprint.Width = 16;
        fp.Footprint.Height = 10;
        fp.Footprint.Depth = 1;
        fp.Footprint.RowPitch = 256;
        // A buffer of 4096 bytes, then a 16×10 texture of 16-byte texels (row 256 bytes, 64 words).
        let plan = Plan {
            pieces: vec![
                Piece { out: 0, sub: 0, at: 0, footprint: None, rows: 1, row_bytes: 4096, pitch: 4096, slice_rows: 1, first_word: 0 },
                Piece { out: 1, sub: 1, at: 4096, footprint: Some(fp), rows: 10, row_bytes: 256, pitch: 256, slice_rows: 10, first_word: 0 },
            ],
            bytes: 4096 + 2560,
            outs: 2,
        };
        assert_eq!(locate(&plan, 0, 777), Some(Spot { out: 0, byte: 777 * 4, ..Spot::default() }));
        // Texel (5, 9): row 9, word 5 * 4.
        let s = locate(&plan, 1, 9 * 64 + 20).unwrap();
        assert_eq!((s.out, s.sub, s.x, s.y, s.z), (1, 1, 5, 9, 0));
        assert_eq!(locate(&plan, 1, 10 * 64), None);
        assert_eq!(Spot { out: 1, sub: 2, x: 5, y: 9, ..Spot::default() }.packed(false), 1 | 2 << 8 | 5 << 16 | 9 << 40);
        assert_eq!(Spot { out: 3, byte: 0x100, ..Spot::default() }.packed(true), 3 | 0x100 << 8);
    }

    /// §5b (B3g): a render target's layout holds no copy access, so the brackets take it to
    /// the copy layouts and back around each batch; a common layout needs none.
    #[test]
    fn a_render_target_is_bracketed_for_its_copies() {
        const RENDER_TARGET: u32 = 2;
        assert!(!barriers::holds(RENDER_TARGET, ACCESS_COPY_SOURCE) && !barriers::holds(RENDER_TARGET, ACCESS_COPY_DEST));
        assert!(barriers::holds(0, ACCESS_COPY_SOURCE) && barriers::holds(0, ACCESS_COPY_DEST));
    }

    #[test]
    fn a_slot_of_zeros_is_no_difference() {
        assert_eq!(slot_result(0, 0, 0), OutResult { differing: 0, first: None, xor: 0 });
        assert_eq!(slot_result(1, u32::MAX - 777, 1).first, Some(777));
        assert_eq!(slot_result(1, u32::MAX, 1).first, Some(0));
        assert_eq!(Ring::first_slot(9), MOST_OUTS as u32);
    }
}
