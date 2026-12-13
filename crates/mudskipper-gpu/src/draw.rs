//! Draws on the host GPU (decision 0007, step 3). A list keeps the state
//! the title sets for its draws (pipeline, descriptor heaps, root
//! arguments, vertex and index buffers, targets); each draw then brings the
//! host list up to date: the host pipeline and our root signature, the
//! user data the translated shaders read, the host copies of the buffers
//! and descriptors they read, and the states of the textures involved.
//! State the host keeps across draws (viewports, scissors, blend factor,
//! stencil reference, topology, targets) is set on the host list as the
//! title sets it.

use std::sync::atomic::{AtomicU64, Ordering};

use mudskipper_shader::resource::RootIndexedView;
use mudskipper_shader::{ResourceType, RootType, UsedResource};

use crate::descriptor::View;
use crate::descriptor::host::Place;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::pipeline::host::HostPipeline;

/// The title-visible part of [`State`] (fps survey B1, `crate::list::split`).
pub(crate) mod title;

/// Late finds of the looks at textures picked by index, and the ring of
/// slots kept on being looked at (2026-12-13).
mod late_find;

/// Shader interface metadata shared by every pipeline variant and draw.
pub(crate) struct TablePlan {
    groups: Vec<TableGroup>,
    // Direct entries can interleave slots. Preserve their declaration order
    // when recording resource reads, writes, and transitions.
    direct: Vec<(usize, usize)>,
}

struct TableGroup {
    slot: u8,
    has_cbv: bool,
    has_uav: bool,
    max_dword: u32,
    entries: Vec<UsedResource>,
    indexed: Vec<RootIndexedView>,
    // Descriptor number -> first declaration, matching the bind-time search.
    by_descriptor: Vec<(u32, usize)>,
    /// The descriptors whose first declaration is a constant buffer, in
    /// order: what a table's shape leaves out ([`State::tables`], templates).
    cbvs: Vec<u32>,
}

impl TablePlan {
    pub(crate) fn new(used: &[UsedResource], indexed: &[RootIndexedView]) -> Self {
        let mut slots: Vec<_> = used
            .iter()
            .filter(|u| u.root == RootType::Table)
            .map(|u| u.slot)
            .collect();
        slots.sort_unstable();
        slots.dedup();
        let mut groups: Vec<_> = slots
            .iter()
            .map(|&slot| TableGroup {
                slot,
                has_cbv: false,
                has_uav: false,
                max_dword: 0,
                entries: Vec::new(),
                by_descriptor: Vec::new(),
                cbvs: Vec::new(),
                indexed: indexed.iter().filter(|v| v.table_slot == slot).copied().collect(),
            })
            .collect();
        let mut direct = Vec::new();
        for &u in used.iter().filter(|u| u.root == RootType::Table) {
            let i = slots
                .binary_search(&u.slot)
                .expect("table slot collected from these declarations");
            let group = &mut groups[i];
            group.has_cbv |= u.kind == ResourceType::Cbv;
            group.has_uav |= u.kind == ResourceType::Uav;
            group.max_dword = group.max_dword.max(u.table_offset_dwords);
            direct.push((i, group.entries.len()));
            group
                .by_descriptor
                .push((u.table_offset_dwords / 8, group.entries.len()));
            group.entries.push(u);
        }
        for group in &mut groups {
            group.by_descriptor.sort_unstable();
            group.by_descriptor.dedup_by_key(|item| item.0);
            group.cbvs = group
                .by_descriptor
                .iter()
                .filter(|&&(_, i)| group.entries[i].kind == ResourceType::Cbv)
                .map(|&(d, _)| d)
                .collect();
        }
        Self { groups, direct }
    }
}

impl TableGroup {
    fn entry(&self, descriptor: u32) -> Option<&UsedResource> {
        let i = self
            .by_descriptor
            .binary_search_by_key(&descriptor, |item| item.0)
            .ok()?;
        Some(&self.entries[self.by_descriptor[i].1])
    }

    fn needs_snapshot(&self, heap: &crate::descriptor::Heap, host_count: u32, table: u64) -> bool {
        let index_at = |dword: u32| {
            table
                .checked_add(u64::from(dword) * 4)
                .and_then(|end| heap.index(end))
        };
        match index_at(self.max_dword) {
            Some(i) => i >= host_count,
            None => self
                .entries
                .iter()
                .any(|u| index_at(u.table_offset_dwords).is_some_and(|i| i >= host_count)),
        }
    }
}

/// A root argument as the title set it.
#[derive(Debug, Clone, Default, PartialEq)]
enum Root {
    #[default]
    None,
    /// A descriptor table's first descriptor (an address in a heap).
    Table(u64),
    Constants(Vec<u32>),
    /// A root view's GPU address.
    View(u64),
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct VertexView {
    address: u64,
    size: u32,
    stride: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct IndexView {
    address: u64,
    size: u32,
    format: u32,
}

/// Host states of a depth target, and of a texture shaders read.
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;
const SHADER_RESOURCE: u32 = 0x40 | 0x80;

thread_local! {
    /// While a draw is prepared (`State::bind`, then its targets' states):
    /// the depth target the draw only tests (0: none, or one it writes),
    /// and whether a view its shaders read is of that same texture.
    static TESTED_DEPTH: std::cell::Cell<(usize, bool)> =
        const { std::cell::Cell::new((0, false)) };
    /// `MUD_DEPTH_READ_BOTH` as the last `State::bind` read it, so a
    /// draw's preparation and the views its shaders read go by the same.
    static READ_BOTH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// While a stage's tables are walked (`State::tables`): whether that
    /// stage's shader can store to buffers (`Translated::stores`).
    static STORES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// While `State::early_textures` runs the texture pass: the
    /// milliseconds and the bytes that run may take, in place of the
    /// pass's own per frame.
    static PASS_BUDGET: std::cell::Cell<Option<(u64, u64, bool)>> = const { std::cell::Cell::new(None) };
    /// While it does so before a bake draw whose textures are known: the
    /// slots the run is for (`crate::bake`).
    static PASS_SLOTS: std::cell::RefCell<Option<Vec<u32>>> = const { std::cell::RefCell::new(None) };
    /// While a piece of the pass beside the lists goes over the slots the
    /// title wrote just now, and nothing else: those slots
    /// (`MUD_WRITTEN_LAND_US`, [`aside_texture_pass`]).
    static WRITTEN_PIECE: std::cell::RefCell<Option<Vec<u32>>> = const { std::cell::RefCell::new(None) };
}

/// The milliseconds of every frame the pass that uploads textures picked
/// by index takes before a shader that picks by index has asked for it
/// (`MUD_EARLY_TEXTURES_MS`, 12; 0: never, as before), and the
/// milliseconds it may take just before a draw of the title's decoration
/// bake (`MUD_BAKE_TEXTURES_MS`, 1500; 0: nothing special).
///
/// The pass ran only from the first world frame on, where it met some
/// 24,000 slots at once and needed 60-80 frames for them. The title bakes
/// its characters' skin and decorations into textures of its own while it
/// loads, 159-1,165 frames before that (runs 156-174), with a pixel shader
/// that picks its sources by index: whatever was not on the card then was
/// baked as nothing, once, for the run. On the console a texture is there
/// when its bytes are.
fn early_budgets() -> (u64, u64) {
    static MS: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        let ms = |name: &str, default: u64| {
            std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(default)
        };
        (ms("MUD_EARLY_TEXTURES_MS", 12), ms("MUD_BAKE_TEXTURES_MS", 1500))
    })
}

/// Whether a draw of the title's bake finds the textures it picks by index
/// as title memory has them at that moment (`MUD_BAKE_EXACT=0`: as the
/// pass leaves them, as before). The pass looks at a slot whose memory was
/// written or mapped a frame or two later, by when the rest of it has
/// landed, and at one uploaded whole a few frames later again, for a title
/// that fills memory unnoticed: a bake in between took the bytes from before
/// (another texture's), and what it bakes stays: coloured specks all over
/// the waitress's face for the whole diner scene (run n01), none in other
/// runs. So the pass ahead of a bake takes those slots too, and its uploads
/// wait for title memory that is being remapped (`crate::texture` `BAKING`).
fn bake_exact() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_BAKE_EXACT").is_none_or(|v| v != "0"))
}

/// Whether a bake draw ever looks at what lists copied into title memory
/// (`crate::bake::picks`, asked only with a bake budget and
/// [`bake_exact`]). Both are read once, so false holds for the run.
pub(crate) fn bake_reads_copies() -> bool {
    early_budgets().1 > 0 && bake_exact()
}

/// Whether a texture found changed since its upload by a look is looked at
/// again in the next frame (`MUD_RECHECK_SOON=0`: after four, as
/// before).
fn recheck_soon() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_RECHECK_SOON").is_none_or(|v| v != "0"))
}

/// Frames ahead the pass before a bake takes slots from that are due only
/// then ([`bake_exact`]): those of notices (1 and 2), and the first looks
/// again ([`RECHECK_FRAMES`]), these at the frame's first bake alone (a
/// look reads 48 KiB, and a frame bakes up to sixteen times).
const BAKE_AHEAD: [u64; 2] = [12, 2];

/// What [`crate::descriptor::host::HostHeap::texture_news`] said when the
/// pass before a bake last served all there was, plus one (0: it did not):
/// until something is new, the next bakes of the frame need no pass.
static BAKE_SERVED: AtomicU64 = AtomicU64::new(0);

/// The pixel shaders of the title's decoration bake (the title:
/// `PS_BakeDecorations_*`), by the first 16 hex digits of their hash as the
/// frame listings print it. They draw into a 256x256 corner of 2048x2048
/// targets and name no texture in a table.
pub(crate) const BAKE_PIXEL_SHADERS: [&str; 4] =
    ["c0a7fe77b1862e10", "0d1575a396dfe513", "b7cfd8dda91ebb6b", "280967ad158cee0b"];

/// Further programs of the title's bakes, as foxhound knows them: three
/// pixel shaders of the decoration bake beside [`BAKE_PIXEL_SHADERS`], and
/// the two geometry stages every ped texture compositor and decoration bake
/// permutation shares (`vertex 089d6271be6650ef`, the full-screen triangle of
/// the ped baker; `mesh d4111a6e6ea49d91`, the decoration projection).
///
/// What they sample is not known from their code as the four's is
/// (`crate::bake`), so a draw of one gets the whole pass ahead of it, up to
/// the bake's budget: before that was told per draw, such passes stood
/// 10-150 ms in the list while driving (play-20261128-170540). So they are
/// bakes only with the F1 test switch on (`crate::live::BAKE_MORE`,
/// `MUD_BAKE_MORE=1`; off); their draws are counted either way
/// ([`BAKE_MORE_SO_FAR`]).
pub(crate) const BAKE_MORE_SHADERS: [&str; 5] =
    ["fa455c8a3c32577b", "d126bcae5d5d8d26", "fcee612943c008e0", "089d6271be6650ef", "d4111a6e6ea49d91"];

/// Since the start: draws of a pipeline that is a bake by
/// [`BAKE_MORE_SHADERS`] alone, and of them those that had the bake's pass
/// ahead (the switch on), with the microseconds those passes took.
static BAKE_MORE_SO_FAR: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// [`BAKE_MORE_SO_FAR`] as it stands (the recording takes it every second).
pub(crate) fn bake_more_so_far() -> [u64; 3] {
    BAKE_MORE_SO_FAR.each_ref().map(|a| a.load(Ordering::Relaxed))
}

/// Whether a draw with the title pipeline `pipeline` bound gets the pass of
/// its own ahead of a bake ([`State::early_textures`]): written-down lists
/// (`crate::list::thin`, `MUD_THIN_BAKE`) translate such draws at the
/// title's call. Known at the bind, before any host pipeline is made: by the
/// shaders' hashes, as `HostPipeline::is_bake` and `is_bake_more` are.
pub(crate) fn bake_pipeline(pipeline: This) -> bool {
    let more = crate::live::BAKE_MORE.get();
    early_budgets().1 > 0
        && crate::pipeline::shaders_any(pipeline, |s| {
            BAKE_PIXEL_SHADERS.contains(&s.hash.as_str()) || more && BAKE_MORE_SHADERS.contains(&s.hash.as_str())
        })
}

/// Since the start: early runs of the texture pass, and those of them
/// made for a bake draw.
pub(crate) static EARLY_TEXTURE_PASSES: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether a buffer range a shader names through an unordered access view
/// is given to shaders as written (snapshot before the submission, compare
/// and write back after) only if that shader's code can store to buffers.
/// The title binds buffers its shaders only read through such views, and
/// every range declared costs a snapshot and a compare of its bytes: 3.97
/// GB a frame in 31 submissions, 0.49 s of snapshots and 0.28 s of
/// comparing (run 28). On by default; `MUD_WRITE_SKIP=0` declares
/// every such range, as before.
fn write_skip() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_WRITE_SKIP").is_none_or(|v| v != "0"))
}

/// A run of indirect records clamped in one pass ([`windows`]): the host
/// copy they came from (its number), their kind and stride, the offset of
/// the first in that copy, how many, and the list's scratch buffer that
/// holds them clamped, record `i` at `i * step`.
#[derive(Clone)]
struct Window {
    copy: u64,
    kind: u32,
    stride: u32,
    /// How far apart the records are in the copy, and in the scratch
    /// buffer: what the title walks them by ([`windows`]).
    step: u32,
    base: u64,
    records: u32,
    scratch: ID3D12Resource,
}

/// The most records clamped in one pass ([`windows`]).
const WINDOW_MOST: u64 = 64;

/// Whether indirect draws that read record after record of one argument
/// buffer are clamped a window at a time (`MUD_INDIRECT_WINDOW=1`; off
/// by default).
///
/// The title issues its mesh draws one record per call, each from the next
/// slot of the same argument buffer: 3,460 a frame in gameplay, and before
/// each our clamp ran as a compute dispatch of its own between two waits,
/// so the card went from drawing to compute and back for every record. In
/// the timing run of the lit scene (run 79) a shadow draw of next to
/// nothing cost 14-16 microseconds, 4,126 records a frame.
///
/// With the switch, when a draw asks for a record a short step after the
/// one drawn before, the clamp takes that record and the ones that step
/// apart after it (16, then twice as many each time, [`WINDOW_MOST`] at
/// most, never past the buffer) into
/// the list's scratch buffer in one pass, and the draws that follow read
/// their record there with no pass of ours and no barrier (the scratch
/// buffer stays readable as arguments until the next clamp), until one of
/// these: a compute
/// dispatch, a direct draw, an indirect call with a count buffer or more
/// than one record, a draw whose shaders can store to buffers, a record
/// outside the window, another host list.
///
/// The step is the one the title is seen to take, not the stride its
/// command signature names: it draws one record a call, for which the
/// stride means nothing, and the title names 12 bytes (the three
/// words of a mesh dispatch) for records it keeps 32 bytes apart (2,173 of
/// a frame's 3,349 mesh records in run 87's listed frame; 283 are 16
/// apart, which ends a window). Walked by the named stride the window
/// never opened: run 87, with the switch, still clamped 5,068 records a
/// frame one at a time.
///
/// What it costs the guard against garbage records: nothing against a
/// hang (every record is bounded as before and charged to the list's
/// budget as before), but the budget is charged when a window is clamped,
/// so also for records of the window's tail that are never drawn. Those
/// hold garbage in this title (slots of all ones: run 93 spent lists'
/// budgets on them and emptied the draws after), so in a window a record
/// that asks for more than can run is left empty and charges nothing
/// (`crate::indirect::bound_ahead`); a tail record that looks real is
/// charged what it asks, a few thousand of 2^27. And arguments the title's CPU side changes are seen as
/// before, at the next submission.
fn windows() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_INDIRECT_WINDOW").is_some_and(|v| v == "1"))
}

/// Whether indirect executions of one record are clamped in batches
/// (`crate::indirect::batch`; `MUD_INDIRECT_BATCH=0`: each on its own,
/// or in windows ([`windows`])).
///
/// A frame of gameplay has 4,809 indirect executions (a capture: 3,523 mesh
/// draws, 948 dispatches, 338 draws), and with the windows still 2,355
/// clamps: each a dispatch between two full waits, with the scratch buffer
/// moved twice. The replayed frame's 84.6 ms are 75.3 ms with the clamps in
/// 133 passes, and 77.7 ms in the 980 of this.
///
/// A batch is opened by the first execution after a point where arguments
/// may have changed, and all executions up to the next such point read
/// theirs from it, each exactly the record it asks for (windows guess which
/// are next, and clamp what they do not know). Arguments in buffers change
/// by dispatches and by draws whose shaders store to buffers; those end the
/// batch, so the record an execution reads is clamped after all that was
/// recorded before it, and the pass waits for all of it, exactly as the
/// clamp of its own did. Between two executions of a batch is no wait of
/// ours: there is nothing between them to wait for but draws that store to
/// no buffer.
///
/// `MUD_INDIRECT_BATCH=2`: a dispatch does not end the batch before the
/// title waits for it (a barrier, or a pipeline sync) or draws: what a
/// dispatch writes is not there for a later command without a wait, and
/// dispatches the title runs side by side (its tile classes, up to 92 at a
/// time) are not held up by waits of ours. Off: whether the title has ways
/// to wait that do not pass through its lists' methods is not known.
fn batches() -> u8 {
    static ON: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("MUD_INDIRECT_BATCH").as_deref() {
        Ok("0") => 0,
        Ok("2") => 2,
        _ => 1,
    })
}

/// The records clamped by the pass opened last ([`batches`]).
struct Batch {
    table: crate::indirect::batch::Table,
    scratch: ID3D12Resource,
    /// Dispatches since, which may have written arguments
    /// (`MUD_INDIRECT_BATCH=2`).
    wrote: bool,
    /// Whether shaders' writes to one of the copies the pass reads go
    /// undeclared ([`argument_copies`]): no dispatch is known not to write
    /// them (`MUD_BATCH_PAST_WAITS`).
    unsure: bool,
}

/// Why a batch of clamps ended: a new list (or this one after a reset);
/// shaders that store to buffers (a draw's; any, without
/// `MUD_INDIRECT_BATCH=2`); a buffer copied to; the title waited (or
/// drew) after dispatches that may have written arguments; the batch's
/// table full, or an execution's arguments in a copy it has no room for.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum BatchEnd {
    #[default]
    List,
    Stores,
    Copy,
    Wait,
    Full,
}

/// [`BatchEnd`]s there are.
pub(crate) const BATCH_ENDS: usize = 5;

/// Clamp passes opened since the last line, by why the batch before ended
/// ([`BatchEnd`]), and of them, those recorded without the full wait
/// ([`skip_wait`]).
static BATCH_PASSES: [AtomicU64; BATCH_ENDS + 1] = [const { AtomicU64::new(0) }; BATCH_ENDS + 1];

/// What [`batch_passes_line`] took last, per frame, for the overlay.
static BATCH_PASSES_SHOWN: std::sync::Mutex<[f64; BATCH_ENDS + 1]> = std::sync::Mutex::new([0.0; BATCH_ENDS + 1]);

/// For the frame line: [`BATCH_PASSES`] per frame (kept for the overlay,
/// [`batch_passes_shown`]).
pub(crate) fn batch_passes_line(frames: f64) -> [f64; BATCH_ENDS + 1] {
    let now = BATCH_PASSES.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames.max(1e-9));
    *BATCH_PASSES_SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = now;
    now
}

/// [`BATCH_PASSES_SHOWN`].
pub(crate) fn batch_passes_shown() -> [f64; BATCH_ENDS + 1] {
    *BATCH_PASSES_SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// So far, not emptied at the frame-rate line (for the recording,
/// `crate::overlay::record`): the clamp passes opened, by why the batch
/// before ended ([`BatchEnd`]'s places), those without the full wait, and
/// of those that ended [`BatchEnd::Full`]: the table had no room (6), the
/// pass did not read the record's copy (7), another reason (8)
/// (`crate::indirect::batch::Table::why_full`); and the dispatches the open
/// batch stayed open past (9, [`State::dispatch_wrote`]).
static CLAMPS_SO_FAR: [AtomicU64; BATCH_ENDS + 5] = [const { AtomicU64::new(0) }; BATCH_ENDS + 5];

/// [`CLAMPS_SO_FAR`].
pub(crate) fn clamps_so_far() -> [u64; BATCH_ENDS + 5] {
    CLAMPS_SO_FAR.each_ref().map(|c| c.load(Ordering::Relaxed))
}

/// Whether [`State::heap_buffers`] keeps its answer for a list
/// (`MUD_FAST_HEAP_TABLES=1`; off unless set since the 2026-12-06 evening
/// merge, plan rule 1: on by default only after an A/B on an AMD and an
/// NVIDIA card, and Mudskipper(1) had it on with none on record).
fn fast_heap_tables() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let on = std::env::var_os("MUD_FAST_HEAP_TABLES").is_none_or(|v| v != "0");
        if on {
            tracing::info!("the heap's buffer table kept per list (MUD_FAST_HEAP_TABLES)");
        }
        on
    })
}

// (2026-12-06 evening merge: this doc comment was under `fast_heap_tables`,
// which Mudskipper(1) had put between it and its function.)
/// Whether a clamp pass leaves out its full wait when the batch before
/// ended only because its table was full or had no room for a copy, and
/// nothing stored to a buffer or copied to one since the last pass, whose
/// full wait waited for all that came before it
/// (`MUD_CLAMP_SKIP_WAIT`, on; `0`: each pass waits, as before). The
/// wait drains the card of all the work before it; the pass still moves
/// its records' place and orders its own reads after that move.
fn skip_wait() -> bool {
    crate::toggled!("MUD_CLAMP_SKIP_WAIT")
}

/// Whether only dispatches whose shaders can store to buffer memory
/// (`HostPipeline::any_stores`, as draws already go by) may have written
/// arguments, for the batches of clamps (`MUD_BATCH_BUFFER_STORES`, on;
/// `0`: every dispatch, as before). Arguments are buffers'; a program that
/// stores only to textures (image stores, most post passes) cannot reach
/// them. 2026-11-30 in a busy street: 116 of 230 clamp passes a frame opened
/// after the title waited behind dispatches, each a pass and a full wait on
/// the card.
fn batch_buffer_stores() -> bool {
    crate::toggled!("MUD_BATCH_BUFFER_STORES")
}

/// Whether a dispatch counts as one that may have written arguments
/// ([`batch_buffer_stores`]).
fn dispatch_may_write_arguments(buffer_stores_only: bool, any_stores: bool) -> bool {
    !buffer_stores_only || any_stores
}

/// Whether a new clamp pass needs its full wait: unless [`skip_wait`] and
/// the batch before ended by being full, with nothing stored or copied
/// since the last pass.
fn pass_waits(skip: bool, ended: BatchEnd, stored_since_pass: bool) -> bool {
    !(skip && ended == BatchEnd::Full && !stored_since_pass)
}

/// The host copies arguments were read from last: what a batch opens with,
/// as the executions after the first may read theirs from another one.
static ARGUMENT_COPIES: std::sync::Mutex<Vec<std::sync::Weak<crate::shadow::Shadow>>> = std::sync::Mutex::new(Vec::new());

/// [`ARGUMENT_COPIES`] that live, and `first` put in front of them; and
/// whether shaders' writes to one of those a pass opened with them reads
/// (`first` and the first others) go undeclared
/// (`crate::shadow::Shadow::writes_untold`).
fn argument_copies(first: &std::sync::Arc<crate::shadow::Shadow>) -> (Vec<(u64, ID3D12Resource)>, bool) {
    let sources = crate::indirect::batch::Shape::current().sources;
    let mut copies = ARGUMENT_COPIES.lock().unwrap_or_else(|e| e.into_inner());
    let live: Vec<_> = copies.iter().filter_map(std::sync::Weak::upgrade).filter(|s| s.id() != first.id()).collect();
    *copies = std::iter::once(first).chain(&live).take(sources).map(std::sync::Arc::downgrade).collect();
    let untold = first.writes_untold() || live.iter().take(sources.saturating_sub(1)).any(|s| s.writes_untold());
    (live.iter().map(|s| (s.id(), s.buffer.clone())).collect(), untold)
}

/// Whether an open batch of clamps stays open past a dispatch that can store
/// to buffers ([`State::dispatch_wrote`]): only with the switch `on`, the
/// batches of `MUD_INDIRECT_BATCH=2` (which end at the title's waits,
/// not at each dispatch), the batch's copies all telling of shaders' writes
/// (not `unsure`), the dispatch storing nothing untold, and no shader of
/// the list declared to write one of the batch's copies.
fn stays_open(on: bool, batches: u8, unsure: bool, untold: impl FnOnce() -> bool, wrote_source: impl FnOnce() -> bool) -> bool {
    on && batches == 2 && !unsure && !untold() && !wrote_source()
}

/// Whether a pipeline's shaders may store to buffers in ways a list's
/// declared writes do not tell: by address, or through a view they pick
/// (or not known yet whether they do).
fn stores_untold(p: &HostPipeline) -> bool {
    p.stages.iter().any(|s| {
        let t = s.translated();
        t.stores_by_address || (t.stores && !crate::picked::surely_not(&t.picks))
    })
}

/// What one title list has set, and what its host list was last given.
#[derive(Default)]
pub(crate) struct State {
    pipeline: usize,
    /// View heap, sampler heap.
    heaps: [usize; 2],
    graphics: Vec<Root>,
    compute: Vec<Root>,
    /// The engine's size of each root view (graphics, compute) by slot, 0
    /// for none (`crate::rootsize`, `MUD_ROOT_SIZES`).
    root_sizes: [Vec<u64>; 2],
    vertex: [VertexView; 32],
    index: IndexView,
    /// Bound render target and depth resources, for their host states.
    targets: Vec<usize>,
    depth: usize,
    /// The host state the bound depth view needs ([`depth_state`]).
    depth_state: u32,
    /// The title's primitive topology (the host's may differ).
    topology: u32,
    /// What the title set that goes straight onto the host list, kept for
    /// the host list that continues this one after a cut ([`State::replay`]):
    /// whether a topology was set, the render target and depth handles, the
    /// viewports, the scissors, the blend factor and the stencil reference.
    topology_set: bool,
    target_handles: Vec<u64>,
    depth_handle: u64,
    targets_set: bool,
    /// The render target views and the depth view the host list has, once
    /// it has any ([`State::set_targets`]): per view the host texture (0:
    /// a null view) and what its descriptor says.
    host_targets: Option<(Few<TargetKey, 8>, Option<TargetKey>)>,
    /// Render targets set on the host list since the last draw, for the
    /// changes counted by family of pass (`crate::host::costs::note_bind`).
    targets_changed: bool,
    viewports: Vec<D3D12_VIEWPORT>,
    scissors: Vec<RECT>,
    blend: Option<[f32; 4]>,
    stencil: Option<u32>,
    depth_bounds: Option<[f32; 2]>,
    /// Fixed-function state last sent to the host list (`bind_cache`).
    host_topology: Option<u32>,
    host_viewports_set: bool,
    host_scissors_set: bool,
    host_blend_set: bool,
    host_stencil_set: bool,
    host_depth_bounds_set: bool,
    /// The indirect records clamped last, if later draws may still read
    /// them ([`windows`]).
    window: Option<Window>,
    /// The records clamped in a batch, if later executions may still read
    /// them ([`batches`]).
    batch: Option<Batch>,
    /// Why the last batch ended ([`BatchEnd`]), and whether shaders may have
    /// stored to buffers, or a buffer been copied to, since the last clamp
    /// pass's full wait ([`State::batched`]).
    batch_end: BatchEnd,
    stored_since_pass: bool,
    /// The user data bound last, of the last stage that has some (for the
    /// report of a removed device, `crate::host::indirects`).
    #[cfg(feature = "diagnostics")]
    user: Vec<u32>,
    /// The tables the last bind made afresh for a program the stand-in for
    /// the indirect light follows (`crate::ambient`): root parameter, bytes
    /// into the view heap.
    ambient_tables: Vec<(u8, u32)>,
    /// The same for a watched program (`crate::watchdraw`).
    #[cfg(feature = "diagnostics")]
    watch_tables: Vec<(u8, u32)>,
    /// What the host list has: pipeline, root signature, heaps.
    host_pipeline: usize,
    /// Graphics, compute.
    host_roots: [usize; 2],
    host_heaps: [usize; 2],
    host_heaps_set: bool,
    /// Tables made afresh in this list: (table, slot count, contents) â†’ first
    /// dynamic slot.
    fresh_tables: std::collections::HashMap<(u64, u32, u64), FreshTable, std::hash::BuildHasherDefault<crate::host::AddressHash>>,
    /// Which of the parts the list is cut into at its waits
    /// ([`State::replay`]) records now.
    part: u32,
    /// The dynamic slots the list holds: title heap, first, count; given
    /// back when the list has run, is reset or released.
    dynamic: Vec<(usize, u32, u32)>,
    /// Root SRVs bound as one-view tables in this list: (title heap, title
    /// address; 0 for none) â†’ dynamic slot, and the host copy the slot
    /// shows: later draws of the list bring that one up to date, whatever
    /// copy the address would find by then (`shadow.rs` `tails`).
    root_srv_slots: std::collections::HashMap<(usize, u64), RootSlot, std::hash::BuildHasherDefault<crate::host::AddressHash>>,
    /// Root UAVs bound as one-view tables in this list, likewise.
    root_uav_slots: std::collections::HashMap<(usize, u64), RootSlot, std::hash::BuildHasherDefault<crate::host::AddressHash>>,
    /// The list ran and its dynamic slots were given back.
    tables_gone: bool,
    /// This recording, for [`crate::descriptor::host::HostHeap::make_listed`]
    /// (0: it has none yet).
    recording: u64,
    /// [`State::bind`] binds again from the start, after a pass of ours
    /// recorded in the middle of it took the title's state.
    rebinding: bool,
    /// The table entries [`readable`] went through in this list
    /// ([`State::entry_readable`], [`memo_on`]).
    entries_ready: EntriesReady,
    /// The vertex buffers the host list was given last: the input slots the
    /// pipeline read, the title's views in them, and when.
    host_vertex: Option<(u32, [VertexView; 32], MemoStamp)>,
    /// The index buffer the host list was given last, and when.
    host_index: Option<(IndexView, MemoStamp)>,
    /// Root views [`root_view`] brought up to date in this list: title
    /// address, whether a shader resource view, when, the host address and
    /// the bytes.
    /// (Last, the engine's size it was brought up to date for, 0 for none.)
    root_views: Vec<(u64, bool, MemoStamp, u64, u64, u64)>,
    /// [`State::heap_buffers`]' last answer (`MUD_FAST_HEAP_TABLES`): the
    /// host list, the heaps, the list's epoch, the address (0: none).
    heap_table: (usize, [usize; 2], u64, u64),
    /// What the host list holds in each root parameter of our root
    /// signatures, graphics and compute ([`HostArgs`]).
    host_args: [HostArgs; 2],
    /// The resources its fresh tables show (`crate::descriptor::host::Held`).
    held: crate::descriptor::host::Held,
    /// Its dynamic slots made so: made null before they are given back.
    nulled: Vec<(usize, u32, u32)>,
    /// Tables made afresh in it, found made already, made from a template
    /// (`crate::descriptor::host::Template`), and tables with constant
    /// buffers that kept the title's slots (renderer port 5).
    table_counts: [u64; 4],
    /// Tables made afresh with no template, by why ([`TEMPLATE_WHY`]).
    template_why: [u64; 6],
    /// The slots of the table being made afresh, for its template
    /// ([`State::tables`]; kept for its room).
    template_places: Vec<crate::descriptor::host::Place>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.let_go_held();
    }
}

impl State {
    /// Before its dynamic slots are given back: those its tables made so are
    /// made null, and what they showed is let go once the submissions
    /// running now have finished (`crate::descriptor::host::Held`).
    ///
    /// Then its dynamic slots are given back. With slots to make null, all
    /// of it goes to `mudskipper-later` in that order (nulls, slots given back,
    /// what they showed retired): on the landing thread it was a fifth of
    /// that thread's time, and without the nulls a slot given back showed
    /// freed memory to a shader that picks a slot by a wrong index (the
    /// device loss of session n02, `HostHeap::constant_at`).
    fn let_go_held(&mut self) {
        crate::descriptor::host::list_views_done(self.recording);
        let started = std::time::Instant::now();
        let had = !self.nulled.is_empty() || !self.held.is_empty();
        let nulled = std::mem::take(&mut self.nulled);
        let dynamic = std::mem::take(&mut self.dynamic);
        let held = std::mem::take(&mut self.held);
        if nulled.is_empty() {
            for (heap, first, n) in dynamic {
                crate::descriptor::release_dynamic(heap, first, n);
            }
            if !held.is_empty() {
                crate::host::retire(held);
            }
        } else {
            struct Sent(crate::descriptor::host::Held);
            // SAFETY: D3D12 objects are free-threaded; each is let go once.
            unsafe impl Send for Sent {}
            let held = Sent(held);
            crate::host::later(move || {
                let held = held;
                for (heap, first, n) in nulled {
                    crate::descriptor::null_dynamic(heap, first, n);
                }
                for (heap, first, n) in dynamic {
                    crate::descriptor::release_dynamic(heap, first, n);
                }
                if !held.0.is_empty() {
                    crate::host::retire(held.0);
                }
            });
        }
        if had {
            LET_GO_MICROS.fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        let counts = std::mem::take(&mut self.table_counts);
        for (total, n) in TEMPLATE_WHY.iter().zip(std::mem::take(&mut self.template_why)) {
            if n > 0 {
                total.fetch_add(n, Ordering::Relaxed);
            }
        }
        for (total, c) in TABLE_COUNTS.iter().zip(counts).filter(|&(_, c)| c > 0) {
            total.fetch_add(c, Ordering::Relaxed);
        }
    }
}

/// Tables made afresh, found made already in their list, made from a
/// template, and with constant buffers kept direct (renderer port 5), since
/// the last line ([`State::let_go_held`], [`memo_line`]).
static TABLE_COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Tables made afresh without a template since the last line, by why: no
/// shape (no constant buffers, too long, or off), no template of the shape
/// in the list yet, one that did not fit, made but not every slot could be
/// in one, made but the records changed or a constant-buffer slot was not
/// one, and refused by the views (shape new, area full, a view missing).
static TEMPLATE_WHY: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Microseconds spent making lists' slots null and letting go of what they
/// held, since the last line ([`State::let_go_held`]).
static LET_GO_MICROS: AtomicU64 = AtomicU64::new(0);

impl State {
    /// The list's submission has run (submissions are waited for): the
    /// dynamic slots its tables were made in are given back, not kept
    /// until the title resets the list. A frame of the opening cutscene
    /// asks for 12,500 tables; held until the resets they ran the 131,072
    /// slots out, and up to 4,900 draws a frame went without their tables.
    /// shortcut: a list the title runs a second time without a reset then
    /// reads slots others may have taken (logged once).
    /// The list ran (its flight landed, `MUD_MEMO_AT_LANDING`): its map of
    /// table entries gone through goes now (its room kept for the next list,
    /// [`ROOMS`]), not at its reset after the bury lag. Bookkeeping of the
    /// CPU's only: nothing on the card names it.
    pub(crate) fn memo_done(&mut self) {
        drop(std::mem::take(&mut self.entries_ready));
    }

    pub(crate) fn tables_done(&mut self) {
        if self.tables_gone && self.dynamic.is_empty() {
            return;
        }
        if self.tables_gone {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("a list ran again after its descriptor tables were given back"));
        }
        self.let_go_held();
        // (Freed on `mudskipper-later`: a frame's tables freed one by one were a
        // tenth of the landing thread's time.)
        let room = self.fresh_tables.len();
        let tables = std::mem::replace(
            &mut self.fresh_tables,
            std::collections::HashMap::with_capacity_and_hasher(room, Default::default()),
        );
        crate::host::later(move || drop(tables));
        self.recording = 0;
        self.root_srv_slots.clear();
        self.root_uav_slots.clear();
        self.entries_ready.clear();
        self.root_views.clear();
        self.tables_gone = true;
    }
}

/// An experiment on the title's scissor rectangles (`MUD_SCISSOR_TEST=full`):
/// they are all widened to the whole target. The title's room at
/// the start of the prologue lost its walls in five runs of seven, and in
/// those runs the player's body and the world outside were cut by one
/// rectangle around the window (run 85, frame 2046): one run with this on
/// says whether the walls are drawn and cut away by such a rectangle, or
/// not drawn at all. Off by default: a rectangle the title sets is part of
/// its picture.
fn scissor_test() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_SCISSOR_TEST").as_deref() == Ok("full"))
}

/// An experiment on mesh draws (`MUD_MESH_TEST`): 1 for `skip` (none
/// is issued), 2 for `scissor` (each runs its shaders but rasterises one
/// pixel), 0 otherwise. It tells a card hung by a mesh shader from one hung
/// by what the shader's triangles cover.
fn mesh_test() -> u8 {
    static ON: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("MUD_MESH_TEST").as_deref() {
        Ok("skip") => 1,
        Ok("scissor") => 2,
        _ => 0,
    })
}

/// `MUD_MESH_TEST=keep:<hex digits>[:<hex digits>]`: only the mesh
/// draws whose mesh shader's hash ends in one of the first digits (and
/// whose digit before it is one of the second, if given) are issued: a
/// search for the shaders that stop the card.
fn mesh_kept(pipeline: usize) -> bool {
    static KEEP: std::sync::OnceLock<Option<(String, String)>> = std::sync::OnceLock::new();
    let Some((last, before)) = KEEP.get_or_init(|| {
        let value = std::env::var("MUD_MESH_TEST").ok()?;
        let mut parts = value.strip_prefix("keep:")?.split(':');
        Some((parts.next()?.to_owned(), parts.next().unwrap_or("").to_owned()))
    }) else {
        return true;
    };
    let Some(p) = crate::pipeline::host_pipeline(pipeline as This) else {
        return true;
    };
    let Some(at) = p.name.find("mesh ") else {
        return true;
    };
    let hash = p.name[at + 5..].as_bytes();
    if hash.len() < 16 {
        return true;
    }
    last.as_bytes().contains(&hash[15]) && (before.is_empty() || before.as_bytes().contains(&hash[14]))
}

/// Draws recorded on the host GPU since the last frame line.
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// Draws run on the host so far.
pub(crate) fn drawn() -> u64 {
    DRAWN.load(Ordering::Relaxed)
}

/// The draws traced since the last present (diagnostics builds, with
/// debug logging for this module): logged when the frame comes out black.
#[cfg(feature = "diagnostics")]
static FRAME: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The draws traced since the last call.
#[cfg(feature = "diagnostics")]
pub(crate) fn take_frame() -> Vec<String> {
    std::mem::take(&mut *FRAME.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The draws dropped since [`take_dropped`].
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn dropped_now() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}

/// Draws, mesh dispatches and dispatches recorded but not run on the host
/// (no host pipeline) since the last call.
pub(crate) fn take_dropped() -> u64 {
    DROPPED.swap(0, Ordering::Relaxed)
}

/// Why a draw or dispatch was not run on the host ([`SKIPPED_WHY`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    /// A stage of the ray-tracing structure builder, which is off
    /// (`MUD_BVH_BUILDER`): on purpose.
    Builder,
    /// Its host pipeline is still being made.
    Making,
    /// Its host pipeline will never be made (a shader did not translate,
    /// or the host refused it).
    Refused,
    /// What it reads could not be bound or prepared.
    Unbound,
    /// Anything else (rectangles that cannot be drawn so, pipelines left
    /// out on purpose in diagnostics builds).
    Other,
}

/// [`Skip`]s there are.
pub(crate) const SKIPS: usize = 5;

/// Draws, mesh dispatches, dispatches and indirect executions not run on
/// the host since the start, by [`Skip`] (for the overlay: what pops in or
/// is missing, and why).
pub(crate) static SKIPPED_WHY: [AtomicU64; SKIPS] = [const { AtomicU64::new(0) }; SKIPS];

fn skipped_for(why: Skip) {
    SKIPPED_WHY[why as usize].fetch_add(1, Ordering::Relaxed);
}

/// Why a draw of title pipeline `pipeline` was not run: `left_out`
/// (diagnostics builds: on purpose), without a host pipeline (`found`
/// none), or as what it reads could not be bound.
fn skip_of(left_out: bool, found: bool, pipeline: usize) -> Skip {
    if left_out {
        Skip::Other
    } else if found {
        Skip::Unbound
    } else if crate::pipeline::host_refused(pipeline as This) {
        Skip::Refused
    } else {
        Skip::Making
    }
}


/// A root SRV's dynamic slot in a list, and the host copy it shows.
type RootSlot = (u32, Option<std::sync::Arc<crate::shadow::Shadow>>);

/// Buffer views of the heap whose slot showed another host buffer than
/// the copy the pass brought up to date for them, since the start
/// (diagnostics; for the memory line). It stays 0 while the pass and the
/// slots agree; with `MUD_VIEW_EXTENT=0` it counts the views that were
/// read stale.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_VIEWS_ELSEWHERE: AtomicU64 = AtomicU64::new(0);
/// Passes over the view heap's buffer views for shaders that pick them by
/// index ([`State::heap_buffers`]), and the microseconds they took.
pub(crate) static HEAP_BUFFER_PASSES: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_BUFFER_MICROS: AtomicU64 = AtomicU64::new(0);
/// Of the passes, nanoseconds since the last frame line: looking at slots,
/// the spans and refreshes of their copies, the texture side.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_SPLIT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Passes after which every buffer slot of the heap was looked at again.
const HEAP_ROUND: u64 = 16;

/// Whether the slots looked at again for no write are a part of them at
/// every pass, each slot at every sixteenth (`MUD_HEAP_SPREAD=0`: all of
/// them at every sixteenth pass, as before).
///
/// All at once was some 115 ms on a thread that records the frame, every
/// sixteenth frame (72,000 slots; run record-1: 11 ms a pass in the lines
/// without such a pass, 22 in those of ten frames with one). A slot is
/// looked at as often as before.
fn heap_spread() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_HEAP_SPREAD").is_none_or(|v| v != "0"))
}

/// The host copy and range the buffer view of each of a heap's slots reads
/// ([`State::heap_buffers`]), by slot, stored in a compact dense array with an
/// O(1) slot-to-index table so full-heap sweeps scan only active slots
/// sequentially (~2 MB) instead of taking tens of thousands of random cache
/// misses across a million-slot sparse array.
struct HeapRanges<T> {
    dense: Vec<(u32, T, u64, u64)>,
    pos: Vec<u32>,
}

impl<T> Default for HeapRanges<T> {
    fn default() -> Self {
        Self { dense: Vec::new(), pos: Vec::new() }
    }
}

/// Whether the heap buffer pass runs once a frame for each view heap a list
/// binds, not once for all of them, and a list holds each heap's table of
/// strides by its own key (`MUD_SWEEP_PER_HEAP=1`, from codec-d/cool_fox
/// c64fc9b4; off by default).
fn sweep_per_heap() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_SWEEP_PER_HEAP").is_some_and(|v| v == "1"))
}

/// What the heap buffer pass keeps of a view heap, on the heap
/// ([`crate::descriptor::host::HostHeap`]), so that a heap made where one was
/// let go starts afresh (codec-d/cool_fox c64fc9b4).
#[derive(Default)]
pub(crate) struct BufferSweep {
    passes: u64,
    ranges: HeapRanges<std::sync::Arc<crate::shadow::Shadow>>,
    // Last refresh frame and covered interval for throttled, unwatched copies.
    unwatched: std::collections::HashMap<u64, (u64, u64, u64)>,
}

impl<T> HeapRanges<T> {
    const ABSENT: u32 = u32::MAX;

    #[inline]
    fn has(&self, slot: u32) -> bool {
        self.pos.get(slot as usize).is_some_and(|&p| p != Self::ABSENT)
    }

    fn clear(&mut self) {
        for &(slot, _, _, _) in &self.dense {
            self.pos[slot as usize] = Self::ABSENT;
        }
        self.dense.clear();
    }

    fn set(&mut self, slot: u32, range: Option<(T, u64, u64)>) {
        let idx = slot as usize;
        match range {
            None => {
                let Some(&p) = self.pos.get(idx) else {
                    return;
                };
                if p == Self::ABSENT {
                    return;
                }
                let p = p as usize;
                self.pos[idx] = Self::ABSENT;
                let last = self.dense.len() - 1;
                self.dense.swap_remove(p);
                if p != last {
                    let moved_slot = self.dense[p].0 as usize;
                    self.pos[moved_slot] = p as u32;
                }
            }
            Some((value, from, to)) => {
                if idx >= self.pos.len() {
                    self.pos.resize(idx + 1, Self::ABSENT);
                }
                let p = self.pos[idx];
                if p != Self::ABSENT {
                    self.dense[p as usize] = (slot, value, from, to);
                } else {
                    let next = self.dense.len() as u32;
                    self.dense.push((slot, value, from, to));
                    self.pos[idx] = next;
                }
            }
        }
    }

    /// Forgets the slots of one of `parts` parts
    /// (`HostHeap::buffer_slots_of`).
    fn forget_part(&mut self, part: u32, parts: u32) {
        if parts == 0 {
            return;
        }
        let target = part % parts;
        let mut i = 0;
        while i < self.dense.len() {
            let slot = self.dense[i].0;
            if slot % parts == target {
                self.pos[slot as usize] = Self::ABSENT;
                let last = self.dense.len() - 1;
                self.dense.swap_remove(i);
                if i != last {
                    let moved_slot = self.dense[i].0 as usize;
                    self.pos[moved_slot] = i as u32;
                }
            } else {
                i += 1;
            }
        }
    }

    fn ranges(&self) -> impl Iterator<Item = (&T, u64, u64)> {
        self.dense.iter().map(|(_, value, from, to)| (value, *from, *to))
    }
}

#[cfg(test)]
mod heap_range_tests {
    use super::{HEAP_ROUND, HeapRanges};

    /// Round by round every slot is looked at again once, whatever was
    /// written between, and what a slot holds is what was found last.
    #[test]
    fn every_slot_is_looked_at_again_in_a_round() {
        const SLOTS: u32 = 1000;
        let mut ranges = HeapRanges::default();
        ranges.set(7, None);
        assert_eq!(ranges.ranges().count(), 0);
        assert!(!ranges.has(7));
        for slot in (0..SLOTS).step_by(3) {
            ranges.set(slot, Some(((), 0, 1)));
            assert!(ranges.has(slot));
        }
        let parts = HEAP_ROUND as u32;
        for pass in 1..=HEAP_ROUND {
            let part = (pass % HEAP_ROUND) as u32;
            ranges.forget_part(part, parts);
            for slot in (0..SLOTS).step_by(3).filter(|slot| slot % parts == part) {
                assert!(!ranges.has(slot), "slot {slot} not forgotten");
                ranges.set(slot, Some(((), pass, pass)));
            }
            assert_eq!(ranges.ranges().count(), SLOTS.div_ceil(3) as usize);
        }
        assert!(ranges.ranges().all(|r| r.1 != 0), "a slot not looked at in a round");
        ranges.set(3, None);
        assert!(!ranges.has(3));
        assert_eq!(ranges.ranges().count(), SLOTS.div_ceil(3) as usize - 1);
        // Non-divisor part count exercises general modulo removal too.
        ranges.forget_part(2, 5);
        for slot in (0..SLOTS).step_by(3) {
            let expected = slot != 3 && slot % 5 != 2;
            assert_eq!(ranges.has(slot), expected, "slot {slot}");
        }
        ranges.clear();
        assert_eq!(ranges.ranges().count(), 0);
    }

    /// The spans of 4,400 copies from the ranges of 72,000 slots, as a pass
    /// makes them, by slot and from the table they were in. Run with
    /// `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn spans_of_a_pass() {
        use std::collections::HashMap;
        use std::sync::Arc;
        let copies: Vec<Arc<u64>> = (0..4400).map(Arc::new).collect();
        let (mut table, mut slots) = (HashMap::new(), HeapRanges::default());
        for slot in 0..72_000u32 {
            let copy = &copies[slot as usize * 7919 % 4400];
            table.insert(slot, (copy.clone(), u64::from(slot), u64::from(slot) + 64));
            slots.set(slot, Some((copy.clone(), u64::from(slot), u64::from(slot) + 64)));
        }
        fn join<S: std::hash::BuildHasher + Default>(ranges: &mut dyn Iterator<Item = (&Arc<u64>, u64, u64)>) -> usize {
            let mut spans: HashMap<usize, (&Arc<u64>, u64, u64), S> = HashMap::default();
            for (copy, from, to) in ranges {
                let span = spans.entry(Arc::as_ptr(copy) as usize).or_insert((copy, from, to));
                span.1 = span.1.min(from);
                span.2 = span.2.max(to);
            }
            spans.len()
        }
        let best = |f: &mut dyn FnMut() -> usize| {
            (0..30)
                .map(|_| {
                    let t = std::time::Instant::now();
                    assert_eq!(f(), 4400);
                    t.elapsed().as_secs_f64() * 1e3
                })
                .fold(f64::MAX, f64::min)
        };
        println!(
            "{:.2} ms from the table, {:.2} ms by slot",
            best(&mut || join::<std::hash::RandomState>(&mut table.values().map(|(c, a, b)| (c, *a, *b)))),
            best(&mut || join::<std::hash::BuildHasherDefault<crate::host::AddressHash>>(&mut slots.ranges())),
        );
    }
}

/// Textures brought up to date for shaders that pick them by index
/// ([`State::heap_textures`]), the bytes of their memory, and the slots
/// still waiting.
pub(crate) static HEAP_TEXTURES: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_TEXTURE_BYTES: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_TEXTURES_WAITING: AtomicU64 = AtomicU64::new(0);
/// Passes that made no texture because the card had no room
/// (`crate::resource::room`), for the memory line.
pub(crate) static HEAP_TEXTURES_FULL: AtomicU64 = AtomicU64::new(0);

/// Frames after a whole upload of a texture picked by index at which its
/// memory is looked at again, each counted from the look before.
const RECHECK_FRAMES: [u64; 5] = [4, 12, 40, 120, 400];

/// Looks at uploaded textures picked by index that found the memory as it
/// was, and that found it changed (uploaded again), since the start.
pub(crate) static HEAP_TEXTURES_RECHECKED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether the textures picked by index that were uploaded whole are asked
/// of the write journal (`crate::watch`) once a frame, and uploaded again
/// at once when a page of theirs was written after their upload read it
/// (`MUD_PICKED_JOURNAL=1`; off by default; with `MUD_AB` naming it in
/// diagnostics builds, on and off phase by phase).
///
/// The title writes some such textures in place with its processor, and
/// nothing tells this pass: no notice of the runtime's table of streamed
/// pages, no write of shaders, no other view of their pages. Only the looks
/// at their bytes found them ([`RECHECK_FRAMES`]): 202 in two minutes of
/// play on 2026-12-09, 4 frames after the write in the middle, 18 for one in
/// ten, 576 at the most (and never past the last look). The journal knows of
/// every written page by its next asking. The looks stay as they are, for
/// what the journal cannot answer.
pub(crate) fn picked_journal() -> bool {
    #[cfg(windows)]
    {
        static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_PICKED_JOURNAL")) {
            return crate::ab::on(bit);
        }
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_PICKED_JOURNAL"))
}

/// Whether the pass beside the lists shows a slot at once whose texture's
/// copy holds what its memory holds, filled by a list's upload that has run
/// on the card already, rather than hand it back to the lists to be shown
/// after one of theirs (`MUD_SAME_RAN_AT_ONCE=1`; off by default; with
/// `MUD_AB` naming it in diagnostics builds, on and off phase by phase).
///
/// Such a slot was handed back whenever its texture was made in the last
/// second and its bytes came by a list, in case that list had not run: the
/// slot showed the stand-in until a list took it on and the one after had
/// run, a frame or two. Of the slots the title wrote whose texture waited
/// (`MUD_WRITTEN_LAND_US`), most that missed their submission were handed
/// back to the lists (2026-12-09: 190-245 slots a frame handed back against
/// 36-78 given to the uploads ahead). Shown at once from a copy whose upload
/// has run, as one made from a copy uploaded ahead is; a texture made while
/// lists sent before may still read the slot waits for those as before
/// (`MUD_SHOW_NEW_LATER`).
/// On by default since 2026-12-09 (`=0` off): measured while driving at
/// native 1440p (31 paired 3 s phases), gray slots sent to the card fell
/// from 99.5 to 46.6 a submission, slots that missed their submission from
/// 60 to 40 a frame, and the frame was 0.6 ms quicker (median).
pub(crate) fn same_ran_at_once() -> bool {
    #[cfg(windows)]
    {
        static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_SAME_RAN_AT_ONCE")) {
            return crate::ab::on(bit);
        }
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_SAME_RAN_AT_ONCE").is_none_or(|v| v != "0"))
}

/// Slots [`same_ran_at_once`] showed at once rather than handing them back to
/// the lists, since the start.
pub(crate) static SAME_RAN_SHOWN: AtomicU64 = AtomicU64::new(0);

/// What wrote title memory, as far as the look that finds a texture picked
/// by index changed asks ([`title_written_by`]; diagnostics builds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TitleWrite {
    /// One of the title's copies, done by us at its submission
    /// (`crate::host`, a deferred copy).
    Copy = 0,
    /// A read back: texels a list copied out, put into the title's buffer
    /// once it had run.
    ReadBack,
    /// A texture shaders wrote that the title reads, put into its memory
    /// (`crate::texback`).
    TextureBack,
    /// Shader writes of a submission copied back into title memory (the
    /// ranges declared to them: what differs is written).
    CopyBack,
    /// A file or DirectStorage read by the runtime.
    KernelRead,
    /// A notice that reaches this pass (`crate::descriptor::host::remapped`,
    /// `page_written`).
    Notice,
}

/// How many [`TitleWrite`]s there are, and what they are called.
#[cfg(feature = "diagnostics")]
pub(crate) const TITLE_WRITES: usize = 6;
#[cfg(feature = "diagnostics")]
pub(crate) const TITLE_WRITE_NAMES: [&str; TITLE_WRITES] =
    ["title copy at submission", "read back", "texture back", "shader writes copied back", "file or DirectStorage read", "notice to the pass"];

/// The unit [`title_written_by`] keeps: 256 KiB of title memory.
#[cfg(feature = "diagnostics")]
const TITLE_WRITE_SHIFT: usize = 18;

/// By unit of title memory, the frame each [`TitleWrite`] last wrote there (0:
/// never). Bounded: cleared past a million units.
#[cfg(feature = "diagnostics")]
static TITLE_WRITTEN: std::sync::Mutex<Option<std::collections::HashMap<usize, [u64; TITLE_WRITES]>>> =
    std::sync::Mutex::new(None);

/// Title memory `[at, at + len)` was written by `by` in this frame: kept for
/// the look that finds a texture picked by index changed since its upload,
/// to name what wrote it (diagnostics builds; nothing in others).
pub(crate) fn title_written_by(by: TitleWrite, at: usize, len: usize) {
    // (`MUD_UNWRITTEN_HOLD`: written. Not a notice, which may be of a
    // mapping, and reads land through `crate::landref::landed`. Atomics
    // alone: called with the runtime's locks held.)
    if !matches!(by, TitleWrite::Notice | TitleWrite::KernelRead) {
        crate::landref::wrote(at as u64, len as u64);
    }
    // (2026-12-13: what wrote it, for the late finds, always; with
    // `MUD_TEX_CLEANER` our copies and backs mark the textures there. Reads
    // are told by `title_memory_read_into` and its kin. Atomics alone without
    // the switch.)
    match by {
        TitleWrite::Copy | TitleWrite::CopyBack => crate::texclean::wrote(crate::texclean::Writer::Copy, at, len),
        TitleWrite::ReadBack | TitleWrite::TextureBack => crate::texclean::wrote(crate::texclean::Writer::Back, at, len),
        TitleWrite::Notice => crate::texclean::note(crate::texclean::Writer::Notice, at, len),
        TitleWrite::KernelRead => {}
    }
    #[cfg(feature = "diagnostics")]
    {
        if len == 0 {
            return;
        }
        // (`MUD_VOLUME_WRITERS`: its own lock, which calls nothing.)
        crate::volwrite::wrote(by as u8, at as u64, len as u64, TITLE_WRITE_NAMES[by as usize], 0, 0);
        let frame = crate::frame::current().max(1);
        let mut map = TITLE_WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
        let map = map.get_or_insert_with(Default::default);
        if map.len() > 1 << 20 {
            map.clear();
        }
        // (Saturated: a range told up to the end of the address space.)
        let (first, last) = (at >> TITLE_WRITE_SHIFT, at.saturating_add(len - 1) >> TITLE_WRITE_SHIFT);
        // (At most 4 GiB of a range: what lies past is not asked about.)
        for unit in first..=last.min(first + 16_383) {
            map.entry(unit).or_default()[by as usize] = frame;
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = (by, at, len);
}

/// The runtime read a file or DirectStorage request into title memory
/// `[at, at + len)`: for the look that names what wrote a stale texture
/// ([`title_written_by`], diagnostics builds), and with `MUD_LAND_REFRESH`
/// the textures there are made right at once (`crate::landref`).
pub fn title_memory_read_into(at: usize, len: usize) {
    title_written_by(TitleWrite::KernelRead, at, len);
    // (`MUD_LAND_REFRESH`: the textures there right at once.)
    crate::landref::landed(at, len);
    // (A file read: told as it begins; its bytes are there at
    // `title_memory_read_done`. `crate::texclean`.)
    crate::texclean::note(crate::texclean::Writer::File, at, len);
}

/// As [`title_memory_read_into`], of a DirectStorage read whose bytes are
/// there: with `MUD_TEX_CLEANER` the textures picked by index there are
/// marked (2026-12-13, `crate::texclean`).
pub fn title_memory_ds_read_into(at: usize, len: usize) {
    title_written_by(TitleWrite::KernelRead, at, len);
    crate::landref::landed(at, len);
    crate::texclean::wrote(crate::texclean::Writer::Ds, at, len);
}

/// The latest frame each [`TitleWrite`] wrote `[at, at + len)` (0: none known).
#[cfg(feature = "diagnostics")]
pub(crate) fn title_written_since(at: usize, len: usize) -> [u64; TITLE_WRITES] {
    let map = TITLE_WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(map) = map.as_ref() else {
        return [0; TITLE_WRITES];
    };
    let (first, last) = (at >> TITLE_WRITE_SHIFT, at.saturating_add(len.max(1) - 1) >> TITLE_WRITE_SHIFT);
    let mut latest = [0; TITLE_WRITES];
    for unit in first..=last.min(first + 16_383) {
        if let Some(frames) = map.get(&unit) {
            for (l, &f) in latest.iter_mut().zip(frames) {
                *l = (*l).max(f);
            }
        }
    }
    latest
}

/// Since the start, of the textures picked by index a look found changed
/// since their upload (diagnostics builds), at `TITLE_WRITES +`:
/// - `0..`: by each [`TitleWrite`] that wrote their memory since the upload
///   (one may count under several); 0: by none of them;
/// - 1: their slot's span bit not set;
/// - 2: of those the warning names (the first 200, then every 1,000th),
///   memory the write journal cannot answer for;
/// - 3: the spans not naming their slot there (no notice reaches it);
/// - 4: their slot a table's lately (notices pass it by without
///   [`notice_reach`]);
/// - 5: of those named, the journal saw pages of it written since the
///   upload (the title's own processor writes: nothing tells the pass).
#[cfg(feature = "diagnostics")]
pub(crate) static LOOK_SOURCES: [AtomicU64; TITLE_WRITES + 6] = [const { AtomicU64::new(0) }; TITLE_WRITES + 6];

/// Whether our own writes into title memory once a list has run, which tell
/// nothing to the texture pass, make the textures picked by index there due
/// again (`MUD_OWN_WRITES_DUE=1`; off by default; with `MUD_AB` naming it in
/// diagnostics builds, on and off phase by phase): read backs and textures
/// shaders wrote that the title reads. They are written under our own
/// write guard, so neither the write journal nor a notice told the pass,
/// and only the looks at the textures' bytes found them (2026-12-09: about
/// 50 in three seconds standing still, 11-12 frames late in the mean, 1,544
/// at the most).
pub(crate) fn own_writes_due() -> bool {
    #[cfg(windows)]
    {
        static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_OWN_WRITES_DUE")) {
            return crate::ab::on(bit);
        }
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_OWN_WRITES_DUE"))
}

/// We wrote title memory `[at, at + len)` once a list had run (`by`: a read
/// back or a texture back): noted for the look ([`title_written_by`]), and
/// with [`own_writes_due`] the textures picked by index there are due again.
pub(crate) fn own_write_landed(by: TitleWrite, at: usize, len: usize) {
    title_written_by(by, at, len);
    if len != 0 && own_writes_due() {
        OWN_WRITES_TOLD.fetch_add(1, Ordering::Relaxed);
        crate::descriptor::host::remapped(at, len);
    }
}

/// Writes [`own_write_landed`] told the pass of, since the start.
pub(crate) static OWN_WRITES_TOLD: AtomicU64 = AtomicU64::new(0);

/// Whether notices of title memory written behind the guards' back
/// (`crate::descriptor::host::remapped`, `page_written`) reach every slot of
/// a texture picked by index there, and at once (`MUD_NOTICE_REACH=1`; off
/// by default; with `MUD_AB` naming it in diagnostics builds, on and off
/// phase by phase):
/// - a slot in the queue of textures picked by index is made due although
///   a table read it in the last 240 frames (such slots were passed by);
/// - due in the pass that takes the notice, not in the next frame's;
/// - a slot whose texture the pass uploaded whole is put in the spans
///   notices are mapped to slots by, where its view was written while a
///   table read the slot and left out of them then;
/// - a file read that was done within its call tells the pass once more
///   when its bytes are there ([`title_memory_read_done`]; the notice
///   before it came before them).
///
/// 2026-12-09 (diagnostics build, standing still, two minutes): of 202
/// textures picked by index a look found changed, typically 4 frames after
/// their upload, 128 had had a notice (73 with a file or DirectStorage read)
/// 3 frames before and their slot's span bit set, and 73 were out of the
/// spans, nothing noted.
pub(crate) fn notice_reach() -> bool {
    #[cfg(windows)]
    {
        static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_NOTICE_REACH")) {
            return crate::ab::on(bit);
        }
    }
    // On by default since 2026-12-09 (`=0` off): standing still at native
    // 1440p (30 paired 3 s phases) the textures picked by index that a look
    // found changed fell from 168 to 36, median 13 to 4 frames late, at
    // +0.05 ms a frame.
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_NOTICE_REACH").is_none_or(|v| v != "0"))
}

/// A file read into title memory `[at, at + len)` was done within its call:
/// its bytes are there. With [`notice_reach`] the textures picked by index
/// there are told so (the notice before the read came before its bytes, and
/// a pass that took it in between uploaded what was there then).
pub fn title_memory_read_done(at: usize, len: usize) {
    // (`MUD_TEX_CLEANER`: the textures picked by index there marked.)
    crate::texclean::wrote(crate::texclean::Writer::File, at, len);
    if len != 0 && notice_reach() {
        crate::descriptor::host::remapped(at, len);
    }
}

/// Diagnostics builds: the asking numbered before the pass read each slot's
/// texture for its last whole upload (by host heap and slot), for the look
/// that finds it changed to ask the journal what was written since.
#[cfg(feature = "diagnostics")]
static UPLOAD_ASKED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(usize, u32), u64>>> =
    std::sync::LazyLock::new(Default::default);

/// Slot `index` of `host` was uploaded whole after the asking `asked`
/// (diagnostics: [`UPLOAD_ASKED`]); with [`notice_reach`] it is put in the
/// spans notices reach (`HostHeap::texture_slot_span`).
fn uploaded_whole(
    heap: &crate::descriptor::Heap,
    host: &crate::descriptor::host::HostHeap,
    index: u32,
    asked: u64,
    (at, len, print, frame): (u64, u64, u64, u64),
) {
    // (`MUD_TEX_CLEANER`: known to the cleaner, from `[at, at + len)` with
    // fingerprint `print` in `frame`, as the record the slot holds now.)
    if crate::texclean::on() {
        let record = crate::descriptor::host::HostHeap::texture_slot_record(heap, index);
        crate::texclean::uploaded(std::ptr::from_ref(host) as usize, index, record, at, len, print, frame);
    }
    #[cfg(feature = "diagnostics")]
    {
        let mut map = UPLOAD_ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= 1 << 18 {
            map.clear();
        }
        map.insert((std::ptr::from_ref(host) as usize, index), asked);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = asked;
    if notice_reach()
        && let Some(handle) = heap.handle(index)
    {
        host.texture_slot_span(index, handle);
    }
}

/// Diagnostics: of the pages of `[at, at + len)`, those the write journal
/// noted written after the asking before slot `index`'s last whole upload
/// (`None`: that asking is not known, or the journal does not answer for
/// the memory).
#[cfg(feature = "diagnostics")]
fn journal_written_since_upload(host: &crate::descriptor::host::HostHeap, index: u32, at: u64, len: u64) -> Option<usize> {
    let asked = *UPLOAD_ASKED.lock().unwrap_or_else(|e| e.into_inner()).get(&(std::ptr::from_ref(host) as usize, index))?;
    let (_, pages) = crate::watch::writes(at as usize, (at + len) as usize, true)?;
    Some(pages.iter().filter(|&&(_, written)| written > asked).count())
}

/// For a texture picked by index (slot `index` of `host`, memory `at`, `len`
/// bytes, uploaded in frame `uploaded`) a look found changed in `frame`:
/// what wrote its memory since the upload, as frames ago each (`None`:
/// nothing noted since), and whether a notice reaches its slot; counted in
/// [`LOOK_SOURCES`].
#[cfg(feature = "diagnostics")]
fn look_sources(
    host: &crate::descriptor::host::HostHeap,
    index: u32,
    at: u64,
    len: u64,
    uploaded: u64,
    frame: u64,
) -> ([Option<u64>; TITLE_WRITES], bool) {
    let latest = title_written_since(at as usize, len as usize);
    let since = latest.map(|f| (f != 0 && f >= uploaded).then(|| frame.saturating_sub(f)));
    for (n, ago) in LOOK_SOURCES.iter().zip(&since) {
        if ago.is_some() {
            n.fetch_add(1, Ordering::Relaxed);
        }
    }
    if since.iter().all(Option::is_none) {
        LOOK_SOURCES[TITLE_WRITES].fetch_add(1, Ordering::Relaxed);
    }
    let spanned = host.texture_slot_spanned(index);
    if !spanned {
        LOOK_SOURCES[TITLE_WRITES + 1].fetch_add(1, Ordering::Relaxed);
    }
    if !host.texture_slot_in_spans(index, at, len) {
        LOOK_SOURCES[TITLE_WRITES + 3].fetch_add(1, Ordering::Relaxed);
    }
    if host.texture_slot_tabled_lately(index) {
        LOOK_SOURCES[TITLE_WRITES + 4].fetch_add(1, Ordering::Relaxed);
    }
    (since, spanned)
}

/// A texture picked by index uploaded whole and watched in the write journal
/// ([`picked_journal`]): the record its slot held then, its memory (address,
/// bytes), the asking numbered before its upload read that memory (or before
/// a look found it the same since), the fingerprint of that memory then
/// (`crate::texture::fingerprint`), the frame of the upload, and the frame
/// it is asked about next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Picked {
    key: u64,
    at: u64,
    len: u64,
    asked: u64,
    print: u64,
    uploaded: u64,
    next: u64,
}

/// The textures [`picked_journal`] watches, by host heap (its address) and
/// slot.
static PICKED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(usize, u32), Picked>>> =
    std::sync::LazyLock::new(Default::default);

/// The most textures watched so: past it, a new one is left to the looks.
const PICKED_MOST: usize = 1 << 15;

/// Slots whose texture the journal found written at least once (by host heap
/// and slot): asked about every frame from then on, the others every
/// [`picked_every`] frames. At most [`PICKED_MOST`].
static PICKED_HOT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<(usize, u32)>>> =
    std::sync::LazyLock::new(Default::default);

/// Slots the journal found written and made due again, for the count of
/// what the pass then found: other bytes (uploaded again), or the same.
static PICKED_MARKED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<(usize, u32)>>> =
    std::sync::LazyLock::new(Default::default);

/// Every how many frames a watched texture the journal has not found
/// written yet is asked about (`MUD_PICKED_JOURNAL_EVERY`, 16; 1: every
/// frame). Each frame asked about all of them, 13,859 textures on average
/// while driving on 2026-12-09: 10.9 ms a frame of the thread beside the
/// lists, and the frame 0.6 ms longer. Those found written once are asked
/// about every frame (`PICKED_HOT`).
fn picked_every() -> u64 {
    static EVERY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *EVERY.get_or_init(|| {
        std::env::var("MUD_PICKED_JOURNAL_EVERY").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(16u64).clamp(1, 1024)
    })
}

/// The most textures asked about in a frame (`MUD_PICKED_JOURNAL_MOST`,
/// 2,048): those found written before first, then those due the longest;
/// the rest wait for the next frame.
fn picked_most() -> usize {
    static MOST: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        std::env::var("MUD_PICKED_JOURNAL_MOST").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2048usize).max(1)
    })
}

/// Textures whose memory lies closer than this are asked of the kernel
/// together, in one asking over both and what lies between; farther ones
/// each alone (`MUD_PICKED_JOURNAL_GAP_KB`, 1,024). An asking costs a call
/// and a look at every page it spans: fewer, wider askings or more, tighter
/// ones. (The journal's own askings join ranges 8 MiB apart, and what they
/// hold up meanwhile is held for all of it.)
fn picked_gap() -> usize {
    static GAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *GAP.get_or_init(|| {
        std::env::var("MUD_PICKED_JOURNAL_GAP_KB").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1024).min(64 << 10) << 10
    })
}

/// A texture of at most this many bytes has a fingerprint of all of it
/// (`crate::texture::fingerprint`): the same fingerprint, the same bytes.
const PICKED_WHOLE_PRINT: u64 = 48 << 10;

/// Since the start ([`picked_journal`]):
/// - 0-2: textures picked by index found written since their upload by the
///   journal and due again, with the frames after their upload in all and
///   the most;
/// - 3-5: the same of those found changed by a look at their bytes
///   ([`RECHECK_FRAMES`]);
/// - 6-9: frames the journal was asked, textures asked about, microseconds
///   in all, and of them asking the kernel;
/// - 10: textures the journal's quick bound said nothing of (no walk);
/// - 11: found written but holding the same bytes by their whole
///   fingerprint (no upload: written, not changed);
/// - 12, 13: of those due again, the pass then found other bytes (uploaded
///   again), or the same;
/// - 14: askings of the kernel;
/// - 15: textures the journal could not answer for (memory it does not
///   watch): never found written by it;
/// - 16: bytes of the memory of those due again by the journal (0), what
///   the pass reads and uploads again for it (2026-12-13, for its cost).
pub(crate) static PICKED_FOUND: [AtomicU64; 17] = [const { AtomicU64::new(0) }; 17];

/// A texture picked by index was found changed `frames` after its upload,
/// by a look at its bytes or by the journal.
fn picked_found(by_look: bool, frames: u64) {
    let at = if by_look { 3 } else { 0 };
    PICKED_FOUND[at].fetch_add(1, Ordering::Relaxed);
    PICKED_FOUND[at + 1].fetch_add(frames, Ordering::Relaxed);
    PICKED_FOUND[at + 2].fetch_max(frames, Ordering::Relaxed);
}

/// The pass came to slot `index` of host heap `own` and found its bytes the
/// same as its copy's (`same`) or not: counted if the journal made it due
/// ([`PICKED_FOUND`] 12, 13).
fn picked_judged(own: usize, index: u32, same: bool) {
    let marked = {
        let mut marked = PICKED_MARKED.lock().unwrap_or_else(|e| e.into_inner());
        !marked.is_empty() && marked.remove(&(own, index))
    };
    if marked {
        PICKED_FOUND[if same { 13 } else { 12 }].fetch_add(1, Ordering::Relaxed);
    }
}

/// Slot `index` of `host` (title heap `heap`) was uploaded whole in `frame`
/// from memory `at` (address, bytes) with fingerprint `print`, read after
/// the asking `asked`: watched in the journal from now on
/// ([`picked_journal`]); asked about next frame if it was found written
/// before, else within [`picked_every`] frames (spread by the slot, so that
/// as many are asked about each frame).
#[allow(clippy::too_many_arguments)]
fn picked_watch(
    heap: &crate::descriptor::Heap,
    host: &crate::descriptor::host::HostHeap,
    index: u32,
    at: (u64, u64),
    asked: u64,
    print: u64,
    frame: u64,
) {
    let Some(key) = heap.handle(index).map(crate::descriptor::host::record_of).filter(|&key| key != 0) else {
        return;
    };
    let own = (std::ptr::from_ref(host) as usize, index);
    let hot = PICKED_HOT.lock().unwrap_or_else(|e| e.into_inner()).contains(&own);
    let next = frame + 1 + if hot { 0 } else { u64::from(index) % picked_every() };
    let mut picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
    if picked.len() >= PICKED_MOST && !picked.contains_key(&own) {
        return;
    }
    picked.insert(own, Picked { key, at: at.0, len: at.1, asked, print, uploaded: frame, next });
}

/// Byte ranges `(start, end)` joined where they lie closer than `gap`: what
/// one asking of the kernel each takes.
fn picked_clusters(mut ranges: Vec<(usize, usize)>, gap: usize) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut clusters: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match clusters.last_mut() {
            Some(last) if start <= last.1.saturating_add(gap) => last.1 = last.1.max(end),
            _ => clusters.push((start, end)),
        }
    }
    clusters
}

/// Of `watched` (slot, what was noted of it), those the journal says were
/// written after the asking noted of them. The kernel is asked once for each
/// cluster of their memory ([`picked_gap`]: not over the wide gaps the
/// journal's own askings join), as the workers ahead of the lane ask; then
/// each is answered from the journal: by the bound of its newest note where
/// that says nothing was written (`crate::watch::nothing_new_quick`), else
/// by its pages' notes. View memory, which the kernel cannot watch, is
/// guarded, so that what the title writes there counts too. (Clusters by
/// [`picked_gap`].)
fn picked_written(watched: &[(u32, Picked)]) -> Vec<(u32, Picked)> {
    let asking = std::time::Instant::now();
    let clusters = picked_clusters(watched.iter().map(|(_, p)| (p.at as usize, (p.at + p.len) as usize)).collect(), picked_gap());
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut covered = Vec::new();
    for &cluster in &clusters {
        covered.extend(crate::watch::ask_early_ranges(&[cluster], &stop).covered);
    }
    let covered = crate::watch::merge_page_ranges(covered);
    PICKED_FOUND[9].fetch_add(asking.elapsed().as_micros() as u64, Ordering::Relaxed);
    PICKED_FOUND[14].fetch_add(clusters.len() as u64, Ordering::Relaxed);
    let (mut quick, mut blind) = (0, 0);
    let written = crate::watch::with_local_ahead(&covered, || {
        watched
            .iter()
            .filter(|(_, p)| {
                let (start, end) = (p.at as usize, (p.at + p.len) as usize);
                if crate::watch::nothing_new_quick(start, end, p.asked) == Some(true) {
                    quick += 1;
                    return false;
                }
                match crate::watch::writes(start, end, true) {
                    Some((_, pages)) => pages.iter().any(|&(_, written)| written > p.asked),
                    None => {
                        blind += 1;
                        false
                    }
                }
            })
            .copied()
            .collect()
    });
    PICKED_FOUND[10].fetch_add(quick, Ordering::Relaxed);
    PICKED_FOUND[15].fetch_add(blind, Ordering::Relaxed);
    written
}

/// Once a frame, at the first piece of a pass over the textures picked by
/// index ([`picked_journal`]): of the textures watched, those due to be
/// asked about this frame ([`picked_every`], [`picked_most`]) are asked of
/// the journal. One written since holding the same bytes by its whole
/// fingerprint is watched on from now; one written otherwise is due again
/// now in the pass's queue and leaves the watch until its next upload. Both
/// are asked about every frame from then on. Those whose slot holds another
/// record by now leave the watch.
fn picked_journal_look(heap: &crate::descriptor::Heap, host: &crate::descriptor::host::HostHeap, frame: u64) {
    static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
    if FRAME.swap(frame, Ordering::Relaxed) == frame {
        return;
    }
    let began = std::time::Instant::now();
    let own = std::ptr::from_ref(host) as usize;
    let due: Vec<(u32, Picked)> = {
        let picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
        let hot = PICKED_HOT.lock().unwrap_or_else(|e| e.into_inner());
        let mut due: Vec<(bool, u32, Picked)> = picked
            .iter()
            .filter(|&(&(of, _), p)| of == own && p.next <= frame)
            .map(|(&(_, index), &p)| (hot.contains(&(own, index)), index, p))
            .collect();
        // (The hot first, then those due the longest.)
        due.sort_unstable_by_key(|&(hot, _, p)| (!hot, p.next));
        due.truncate(picked_most());
        due.into_iter().map(|(_, index, p)| (index, p)).collect()
    };
    if due.is_empty() {
        return;
    }
    let (live, gone): (Vec<_>, Vec<_>) =
        due.into_iter().partition(|&(index, p)| heap.handle(index).map(crate::descriptor::host::record_of) == Some(p.key));
    let written = if live.is_empty() { Vec::new() } else { picked_written(&live) };
    // Written: the same bytes where the fingerprint holds all of them (asked
    // from a new asking on), else due again.
    let mut same: Vec<(u32, Picked, u64)> = Vec::new();
    let mut changed: Vec<(u32, Picked)> = Vec::new();
    for (index, p) in written {
        if p.len <= PICKED_WHOLE_PRINT {
            let asked = crate::watch::next_asking();
            if crate::texture::fingerprint(p.at, p.len) == p.print {
                same.push((index, p, asked));
                continue;
            }
        }
        changed.push((index, p));
    }
    for &(index, p) in &changed {
        host.texture_slot_changed(index, frame);
        picked_found(false, frame.saturating_sub(p.uploaded));
        PICKED_FOUND[16].fetch_add(p.len, Ordering::Relaxed);
    }
    if !same.is_empty() || !changed.is_empty() {
        let mut hot = PICKED_HOT.lock().unwrap_or_else(|e| e.into_inner());
        if hot.len() >= PICKED_MOST {
            hot.clear();
        }
        hot.extend(same.iter().map(|&(index, ..)| (own, index)).chain(changed.iter().map(|&(index, _)| (own, index))));
    }
    if !changed.is_empty() {
        let mut marked = PICKED_MARKED.lock().unwrap_or_else(|e| e.into_inner());
        if marked.len() >= PICKED_MOST {
            marked.clear();
        }
        marked.extend(changed.iter().map(|&(index, _)| (own, index)));
    }
    {
        let every = picked_every();
        // (Locked in this order wherever both are.)
        let mut picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
        let hot = PICKED_HOT.lock().unwrap_or_else(|e| e.into_inner());
        // (Each only if not watched anew meanwhile.)
        for &(index, p) in gone.iter().chain(&changed) {
            if picked.get(&(own, index)) == Some(&p) {
                picked.remove(&(own, index));
            }
        }
        for &(index, p, asked) in &same {
            if let Some(w) = picked.get_mut(&(own, index)).filter(|w| **w == p) {
                (w.asked, w.next) = (asked, frame + 1);
            }
        }
        let written: std::collections::HashSet<u32> =
            same.iter().map(|&(index, ..)| index).chain(changed.iter().map(|&(index, _)| index)).collect();
        for &(index, p) in &live {
            if written.contains(&index) {
                continue;
            }
            if let Some(w) = picked.get_mut(&(own, index)).filter(|w| **w == p) {
                w.next = frame + if hot.contains(&(own, index)) { 1 } else { every };
            }
        }
    }
    PICKED_FOUND[6].fetch_add(1, Ordering::Relaxed);
    PICKED_FOUND[7].fetch_add(live.len() as u64, Ordering::Relaxed);
    PICKED_FOUND[11].fetch_add(same.len() as u64, Ordering::Relaxed);
    PICKED_FOUND[8].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
}

/// For the frame-rate line: what [`picked_journal`] found and cost since the
/// line before, against the looks at the textures' bytes.
pub(crate) fn picked_log(frames: f64) {
    const N: usize = 17;
    // (2026-12-13: the slots kept past the schedule and the late finds, every
    // ten seconds at most.)
    late_find::ten_second_line();
    // (And what wrote the late ones' memory; the cleaner's work,
    // `MUD_TEX_CLEANER`.)
    crate::texclean::ten_second_line();
    static BEFORE: std::sync::Mutex<[u64; N]> = std::sync::Mutex::new([0; N]);
    // (The seconds since the line before, for the journal's cost a second.)
    static AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let seconds = AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(std::time::Instant::now())
        .map_or(1.0, |at| at.elapsed().as_secs_f64())
        .max(1e-3);
    let now = PICKED_FOUND.each_ref().map(|n| n.load(Ordering::Relaxed));
    let was = std::mem::replace(&mut *BEFORE.lock().unwrap_or_else(|e| e.into_inner()), now);
    let d: [u64; N] = std::array::from_fn(|i| now[i].saturating_sub(was[i]));
    // (Diagnostics builds: what wrote the textures the looks found changed.)
    #[cfg(feature = "diagnostics")]
    {
        const S: usize = TITLE_WRITES + 6;
        static BEFORE: std::sync::Mutex<[u64; S]> = std::sync::Mutex::new([0; S]);
        let now = LOOK_SOURCES.each_ref().map(|n| n.load(Ordering::Relaxed));
        let was = std::mem::replace(&mut *BEFORE.lock().unwrap_or_else(|e| e.into_inner()), now);
        let s: [u64; S] = std::array::from_fn(|i| now[i].saturating_sub(was[i]));
        if d[3] > 0 {
            let by: Vec<String> = s[..TITLE_WRITES].iter().zip(TITLE_WRITE_NAMES).map(|(n, name)| format!("{n} {name}")).collect();
            tracing::info!(
                "textures picked by index a look found changed: {}; what wrote their memory since their upload: {}, nothing noted {}; their \
                 slot's span bit not set {}, not named by the spans there {}, a table's lately {}; of those named, memory the write journal \
                 cannot answer for {}, pages the journal saw written since the upload {}; our own writes after a list had run told the pass \
                 since the start (MUD_OWN_WRITES_DUE={}): {}; slots put in the spans at their upload (MUD_NOTICE_REACH={}): {}",
                d[3],
                by.join(", "),
                s[TITLE_WRITES],
                s[TITLE_WRITES + 1],
                s[TITLE_WRITES + 3],
                s[TITLE_WRITES + 4],
                s[TITLE_WRITES + 2],
                s[TITLE_WRITES + 5],
                u8::from(own_writes_due()),
                OWN_WRITES_TOLD.load(Ordering::Relaxed),
                u8::from(notice_reach()),
                crate::descriptor::host::SPAN_PICKED.load(Ordering::Relaxed),
            );
        }
    }
    if d[0] + d[3] + d[6] + d[11] == 0 {
        return;
    }
    let mean = |n: u64, sum: u64| if n == 0 { 0.0 } else { sum as f64 / n as f64 };
    let frames = frames.max(1.0);
    tracing::info!(
        "textures picked by index found written since their upload (MUD_PICKED_JOURNAL={}, every {} frames, at most {} a frame, askings \
         joined {} KiB apart): by the \
         journal {} due again ({:.1} frames after the upload in the mean; since the start the most {}), of them {} uploaded with other \
         bytes and {} found the same bytes by the pass; {} more written with the same bytes by their whole fingerprint (no upload); by a \
         look at their bytes {} ({:.1}; the most {}); the journal asked about {:.0} textures a frame ({:.0} by the bound of their newest \
         note alone, {:.0} it could not answer for), {:.1} askings of the kernel, {:.0} µs a frame, {:.0} of them asking the kernel; \
         MUD_PICKED_JOURNAL cost: {:.0} µs a frame ({:.2} ms a second) asking, {:.1} textures made due again a second ({:.1} a second \
         uploaded again), {:.2} MB/s of their memory read again",
        u8::from(picked_journal()),
        picked_every(),
        picked_most(),
        picked_gap() >> 10,
        d[0],
        mean(d[0], d[1]),
        now[2],
        d[12],
        d[13],
        d[11],
        d[3],
        mean(d[3], d[4]),
        now[5],
        d[7] as f64 / frames,
        d[10] as f64 / frames,
        d[15] as f64 / frames,
        d[14] as f64 / frames,
        d[8] as f64 / frames,
        d[9] as f64 / frames,
        d[8] as f64 / frames,
        d[8] as f64 / 1000.0 / seconds,
        d[0] as f64 / seconds,
        d[12] as f64 / seconds,
        d[16] as f64 / 1e6 / seconds,
    );
}

/// Slots picked by index whose texture a look again found changed at least
/// once (by heap and slot), at most [`UNSTEADY_MOST`]: past the last of
/// [`RECHECK_FRAMES`] they go on being looked at every
/// `RECHECK_FRAMES[4]` frames (`MUD_RECHECK_ALWAYS`, on; `0`: done
/// after the last, as before). Of the 200 such findings of a run of eleven
/// minutes (play-20261127-125754), the textures were found changed 4 to
/// 600 frames after their upload: one the title fills again later than the
/// schedule looks showed what its memory held at the last look for good.
/// Once full, the least recently changed slot makes room for a new one
/// (`MUD_UNSTEADY_RING`, on since 2026-12-13; `0`: a new one refused, as
/// before: every drive filled it, so slots found changed later were never
/// kept), [`late_find::Unsteady`].
static UNSTEADY: std::sync::LazyLock<std::sync::Mutex<late_find::Unsteady>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(late_find::Unsteady::new(UNSTEADY_MOST, late_find::unsteady_ring())));

/// The most slots kept in [`UNSTEADY`]: each look reads 48 KiB, so at
/// most some 0.5 MB a frame.
const UNSTEADY_MOST: usize = 4096;

/// Since the start: slots kept in [`UNSTEADY`] (since 2026-12-13 those kept
/// now: with the ring they come and go), looks past the schedule, and
/// those of them that found the texture changed.
pub(crate) static UNSTEADY_LOOKS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn recheck_always() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_RECHECK_ALWAYS").is_none_or(|v| v != "0"))
}

/// Uploads of textures already on the card made while it had no room for
/// new ones, since the start.
pub(crate) static HEAP_TEXTURES_REUPLOADED_FULL: AtomicU64 = AtomicU64::new(0);

/// Whether a pass over the textures picked by index on a full card holds
/// back the slots that need a new host copy (`MUD_FULL_CARD_PASS=0`:
/// no, as before: they stay due, each pass looks at the same ones again
/// and stops at the 257th). Held back, such a slot is looked at again
/// after about four seconds or as soon as the card has room, and the pass
/// goes on to the slots behind it: the ones whose host copy exists and
/// only wants bringing up to date, and the ones whose memory went (letting
/// their host copies go is what makes room). What is uploaded while the
/// card has room is the same either way.
fn full_card_pass() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_FULL_CARD_PASS").is_none_or(|v| v != "0"))
}

/// Whether a texture that has its host copy is still brought up to date
/// while the card has no room for new ones (`MUD_REUPLOAD_WHEN_FULL=0`:
/// no).
fn reupload_when_full() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_REUPLOAD_WHEN_FULL").is_none_or(|v| v != "0"))
}

/// Whether a slot written with a view of a texture whose host copy exists
/// and holds what the view shows is made while the card has no room
/// (`MUD_FULL_KNOWN_COPY`, on; `0`: held back as one that needs a new
/// copy, as before). Held back, the slot stayed null (black) for as long
/// as the card had no room, although its texture was on the card already.
pub(crate) fn full_known_copy() -> bool {
    crate::toggled!("MUD_FULL_KNOWN_COPY")
}

/// Slots made while the card had no room because their texture's host copy
/// was there already ([`full_known_copy`]), since the start.
pub(crate) static HEAP_TEXTURES_FULL_KNOWN: AtomicU64 = AtomicU64::new(0);

/// The most bytes a new host copy may take to be made while the card has no
/// room ([`small_on_full_card`]; `MUD_FULL_SMALL_KB`, 1,024; 0: none, as
/// before).
fn full_small_bytes() -> u64 {
    static KB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *KB.get_or_init(|| {
        std::env::var("MUD_FULL_SMALL_KB").ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(1024, |kb| kb.min(16 << 10))
    }) << 10
}

/// [`full_small_bytes`] in KiB, for the log.
pub(crate) fn full_small_kb() -> u64 {
    full_small_bytes() >> 10
}

/// What one pass may make of [`small_on_full_card`] copies in all.
const FULL_SMALL_A_PASS: u64 = 64 << 20;

/// Whether the texture of `view` (a slot's, the card has no room for new
/// copies) is made all the same, and the bytes its copy takes: a texture the
/// title fills whose copy, at the levels the card's pressure leaves it now
/// (`resource::over_cap`: 256 texels a side from the line new textures stop
/// at), takes at most [`full_small_bytes`]; while what is in use is under
/// the budget itself (`memory`), and this pass made under
/// [`FULL_SMALL_A_PASS`] of them (`spent`).
///
/// Held back, the slot showed nothing (black) or another texture for the
/// seconds the card stayed full: play-20261128-011753 stood at 98 % of its
/// budget with 1,344,000 askings answered "no room". A 256 by 256 BC7
/// texture with its levels is 87 KB. The title writes the texture's view
/// again as it streams levels in, and once the card has room
/// ([`regrow_small`]) the copy is made again with them.
fn small_on_full_card(view: &View, memory: Option<[u64; 4]>, spent: u64) -> Option<u64> {
    let most = full_small_bytes();
    let [budget, used, ..] = memory?;
    if most == 0 || spent >= FULL_SMALL_A_PASS {
        return None;
    }
    let bytes = match view {
        View::Placed(false, resource, desc) if resource[0] != 1 => {
            crate::resource::copy_bytes_now(resource, crate::resource::first_mip(desc))?
        }
        View::Shader(object, _) if crate::resource::title_fills(*object as This) => {
            crate::resource::title_texture_bytes(*object as This)
        }
        _ => return None,
    };
    if bytes == 0 || bytes > most {
        return None;
    }
    // (Over the budget none, as before; `MUD_VRAM_TIERS`, 2026-12-13: but
    // where the holes of the blocks take it, no new memory, rather than a
    // slot held back with nothing to show.)
    if used >= budget {
        if crate::vram_tiers::holes_free() < bytes {
            return None;
        }
        crate::vram_tiers::small_in_holes();
    }
    Some(bytes)
}

#[cfg(test)]
mod regrow_tests {
    use super::regrow_count;

    const MB: u64 = 1 << 20;

    #[test]
    fn the_small_ones_take_back_half_the_room_latest_first() {
        // 300 textures of 400 KB whole: 256 at most, here 117 MB of them.
        let made: Vec<(u64, u64)> = (0..300).map(|i| (i, 400 << 10)).collect();
        assert_eq!(regrow_count(&made, 2_000 * MB), 256);
        // 590 MB left (85 to 90 % of 11,817 MB): 256 of them, 100 MB.
        assert_eq!(regrow_count(&made, 590 * MB), 256);
        // 40 MB left: 20 MB of them, 51.
        assert_eq!(regrow_count(&made, 40 * MB), 51);
        // No room, or one too large for half of it: none.
        assert_eq!(regrow_count(&made, 0), 0);
        assert_eq!(regrow_count(&[(0, 64 * MB)], 100 * MB), 0);
        assert_eq!(regrow_count(&[], 100 * MB), 0);
    }
}

/// Whether a texture made small on a full card ([`small_on_full_card`])
/// asks the next sweep to let go of as much of copies nothing holds and
/// nothing used for half a second as its levels would take
/// (`crate::vram::want_room`, as a texture held back does;
/// `MUD_SMALL_ASKS_ROOM`, on; `0`: it waits for the line's own drain).
///
/// A texture made small is one a slot shows now; the copies the sweep lets
/// go for it are ones nothing showed for half a second. In
/// play-20261128-105108-fast-softpages 11,337 textures were made small in
/// the 32 seconds after the budget fell, and the sweep let go for textures
/// held back 10 times in four minutes (459 MB): a small copy asked nothing,
/// so its levels waited until the card was back under the policy's line
/// ([`regrow_small`]), while the line's drain let go of 3.8 GB of idle
/// copies by its own order in those seconds.
fn small_asks_room() -> bool {
    crate::toggled!("MUD_SMALL_ASKS_ROOM")
}

/// The bytes a slot's texture the card had no room for would take
/// (`crate::vram::want_room`): its title memory from the level it is viewed
/// from, an estimate of its copy.
fn wanted_bytes(view: &View) -> u64 {
    match view {
        View::Placed(false, resource, desc) if resource[0] != 1 => {
            crate::resource::placed_bytes_from(resource, crate::resource::first_mip(desc)).unwrap_or(0)
        }
        View::Shader(object, _) => crate::resource::title_texture_bytes(*object as This),
        _ => 0,
    }
}

/// Since the start: copies made small on a full card ([`small_on_full_card`])
/// and their bytes; their memory made due again once the card had room
/// ([`regrow_small`]).
pub(crate) static HEAP_TEXTURES_SMALL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title memory (start, bytes) of the placed textures made small on a
/// full card, for [`regrow_small`].
static SMALL_MADE: std::sync::Mutex<Vec<(u64, u64)>> = std::sync::Mutex::new(Vec::new());

/// Notes placed texture memory `at` of `len` bytes made small.
fn note_small(at: u64, len: u64) {
    let mut made = SMALL_MADE.lock().unwrap_or_else(|e| e.into_inner());
    if made.len() < 1 << 16 {
        made.push((at, len));
    }
}

/// The card has room: as many of the textures made small on a full card as
/// half the room left takes ([`regrow_count`], `MUD_REGROW_BY_ROOM`;
/// with `0`, 256 of them while under the policy's line) are due again from
/// the next frame,
/// as memory the runtime mapped under them would make them
/// (`descriptor::host::remapped`); the pass then makes their copy again with
/// the levels their view shows, and the slot shows the small one until that
/// one is uploaded (`resource::want_level`).
fn regrow_small(memory: Option<[u64; 4]>) {
    let Some([budget, used, ..]) = memory else { return };
    // (`MUD_VRAM_TIERS`, 2026-12-13: at a pace by tier, 256/128/64 MB/s,
    // 32 in emergency, the latest made first, `crate::vram_tiers::regrow_fit`;
    // in the fast drive of 2026-12-13 33,807 textures made small regrew in
    // about 5 s as soon as holes appeared, and ours went over the budget
    // again. Into the holes too where the room line has none left.)
    let due: Vec<(u64, u64)> = if regrow_by_room() {
        let room = crate::resource::room_left(memory).max(crate::vram_tiers::holes_free());
        let mut made = SMALL_MADE.lock().unwrap_or_else(|e| e.into_inner());
        let n = crate::vram_tiers::regrow_fit(&made, regrow_count(&made, room));
        let keep = made.len() - n;
        made.split_off(keep)
    } else {
        let line = crate::vram::on().then(crate::vram::target_percent).unwrap_or(85);
        if budget == 0 || u128::from(used) * 100 >= u128::from(budget) * u128::from(line) {
            return;
        }
        let mut made = SMALL_MADE.lock().unwrap_or_else(|e| e.into_inner());
        let n = crate::vram_tiers::regrow_fit(&made, made.len().min(256));
        let keep = made.len() - n;
        made.split_off(keep)
    };
    HEAP_TEXTURES_SMALL[2].fetch_add(due.len() as u64, Ordering::Relaxed);
    for (at, len) in due {
        crate::descriptor::host::remapped(at as usize, len as usize);
    }
}

/// Whether [`regrow_small`] gives the textures made small their levels by
/// the room new textures have (`MUD_REGROW_BY_ROOM`, on; `0`: only
/// under the policy's line, 256 at a time, as before): [`regrow_count`].
///
/// The sweep holds what is in use at the policy's line (85 %), and new
/// textures are made up to the room's (90 %): in
/// play-20261128-105108-fast-softpages the card stood at 85 to 88 % for
/// minutes, so the small ones got their levels only in the moments the
/// card dipped under 85 %, while new textures were made whole beside them.
fn regrow_by_room() -> bool {
    crate::toggled!("MUD_REGROW_BY_ROOM")
}

/// How many of the textures made small (`made`: title memory start and
/// bytes from the level viewed, the latest last) are due again now with
/// `room` bytes left before new textures stop (`resource::room_left`): the
/// latest first, at most 256, whose whole bytes come to at most half of
/// that room. The other half is left to new textures, so the levels of
/// those made small do not fill the card back to the line where textures
/// are made small again.
fn regrow_count(made: &[(u64, u64)], room: u64) -> usize {
    let mut taken = 0u64;
    made.iter()
        .rev()
        .take(256)
        .take_while(|&&(_, len)| {
            taken = taken.saturating_add(len);
            taken <= room / 2
        })
        .count()
}

/// How long a texture only some of whose levels' memory is mapped is waited
/// for, in milliseconds, before what is there is uploaded with zeros for the
/// rest (`MUD_WHOLE_LEVELS_MS`, 500; 0: uploaded at once, as before).
///
/// The title views a texture from a level only once that level's batch is
/// done, and maps a level's pages before it reads into them; when it lets a
/// level go it rewrites the view first and takes the pages out after (its
/// streamer, image +0x121c70 and +0x43c4850, docs/detail-in-place.md). So a
/// view of levels not all mapped is a moment in between: the next look finds
/// them, or another view. Uploaded with what was there, the level not there
/// was zeros, the first level the view shows: a texture went black for the
/// look or two until its pages came (700 such uploads in the four minutes of
/// play-20261128-164643-fast-softpages). Until then the slot shows what it
/// showed, or the stand-in.
pub(crate) fn whole_levels_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("MUD_WHOLE_LEVELS_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(500u64).min(10_000)
    })
}

/// Whether a look that found `mapped` of a texture's `len` bytes waits for
/// the rest ([`whole_levels_ms`]): the slot waits since `since` (ms), the
/// look is at `now`.
fn waits_whole(mapped: u64, len: u64, since: u64, now: u64, most: u64) -> bool {
    mapped < len && now.saturating_sub(since) < most
}

/// Looks that waited so, since the start.
pub(crate) static WHOLE_WAITS: AtomicU64 = AtomicU64::new(0);

/// Whether a texture picked by index whose view's levels are not all mapped
/// yet is shown at once from the first level that is, with the smaller ones
/// (`MUD_LEVELS_FIRST`, on by default, `0`: off; with `MUD_AB` naming it, on and
/// off phase by phase), instead of waiting up to [`whole_levels_ms`] for the
/// rest with the gray stand-in in its slot.
///
/// The title maps a texture's smaller levels first (they lie nearest its
/// start, `Layout::bytes_from`), so a view whose largest levels are not
/// there yet has its smaller ones. In the user's drive of 2026-12-10
/// (recording 045501) 307,000 looks waited so, the slots that waited for
/// memory took 240 ms to show on the mean (half under 166 ms), and "waits
/// for its levels" was the third cause of slots that did not show their
/// texture in time (69,000). Here such a texture's host copy is made from
/// that level on ([`level_floor`], `crate::resource`'s copies begin there),
/// its slot shows those levels (the host view leaves out levels its copy
/// has not: `descriptor::host::from_base`), and it is looked at again soon;
/// when more of its levels are there, or all, the copy is made again with
/// them as for a view of a sharper level (`resource::want_level`), its slot
/// showing the smaller ones until that upload has run. Nothing it shows is
/// another texture's or zeros: the picture comes sharp a moment later, as
/// it does when the title itself streams the levels in.
///
/// On by default since 2026-12-10 (`MUD_LEVELS_FIRST=0`: as before): in the
/// user's drive of that day (release, RT on, `MUD_AB=20` with
/// `MUD_TWIN_ASIDE`, recording 055514, world frames) the slots that fell back
/// as they waited for their levels went from 8.8-9.9 a frame to 2.0-2.6, the
/// written slots shown in time from 36-40 to 49-56 (those that fell back from
/// 45-49 to 29-31), black slots from 10-11 to 6.4-7.6, and the hitches from
/// 88 to 28 per 1,000 frames (66 to 34 with the twin aside); about 1,000
/// textures in ten seconds were shown 1.7 levels short, nearly all given
/// their levels within seconds.
fn levels_first() -> bool {
    crate::toggled!("MUD_LEVELS_FIRST")
}

/// Whether a texture picked by index that has a host copy already, and whose
/// view's levels are still not all mapped once [`whole_levels_ms`] is over,
/// is made again from the first level that is all there (as [`levels_first`]
/// makes a new one, `resource::want_fewer` replacing the copy) instead of
/// uploaded in part, which wrote zeros into the levels not there: black in
/// its largest levels, the ones seen up close, until a look found the rest
/// (`MUD_PARTLY_REMAKE`, on; `0`: uploaded in part, as before; A/B-able).
/// With no level all there it is not uploaded, and its slot shows what it
/// shows until more is mapped. Either way no zero the title did not write is
/// shown: the copy's levels are read from mapped memory alone.
///
/// In the user's drive of 2026-12-10 (recording 062456) 114,818 uploads of
/// textures not all mapped were made, of which about 107,000 were
/// [`levels_first`]'s (only mapped bytes) and about 7,400 such partial
/// uploads of textures with a copy; the user saw objects black in part and
/// road segments black.
fn partly_remake() -> bool {
    crate::toggled!("MUD_PARTLY_REMAKE")
}

/// Since the last line: textures with a host copy made again from their
/// first level all there, not uploaded as none was, and uploaded from their
/// floor with their copy as it was ([`partly_remake`]).
static PARTLY_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether the texture placed at `address` (`resource`'s words) has a host
/// copy.
fn has_copy(resource: &[u32; 14], address: u64) -> bool {
    crate::resource::texture_at(address, resource).and_then(crate::resource::made_copy).is_some()
}

/// [`levels_first`]: by texture (`This` as usize), the level its host copy
/// begins at at least for now, and when that was set (ms).
static FLOORS: std::sync::Mutex<Option<std::collections::HashMap<usize, (u32, u64)>>> = std::sync::Mutex::new(None);
/// How many there are in [`FLOORS`] (a look without its lock).
static FLOORED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Since the last line: textures shown from a later level, shown from a
/// sharper one as more came, given all their levels; the levels left out,
/// summed.
static FLOOR_COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// How long a floor lasts after the pass last looked at its texture, in
/// milliseconds: a texture whose slot went on to show another, and is not
/// looked at here again, is not held at its smaller levels for good; one
/// still partly there is looked at again every few frames
/// ([`partly_look_frames`]).
const FLOOR_MS: u64 = 2_000;

/// The level at least from which `texture`'s host copy is made
/// ([`levels_first`]; 0: none), for `crate::resource`'s copies.
pub(crate) fn level_floor(texture: usize) -> u32 {
    if FLOORED.load(Ordering::Relaxed) == 0 {
        return 0;
    }
    let floors = FLOORS.lock().unwrap_or_else(|e| e.into_inner());
    match floors.as_ref().and_then(|f| f.get(&texture)) {
        Some(&(level, at)) if crate::host::now_ms().saturating_sub(at) < FLOOR_MS => level,
        _ => 0,
    }
}

/// How many textures have a floor now.
fn levels_floored() -> usize {
    FLOORED.load(Ordering::Relaxed)
}

/// [`levels_first`] for the texture placed at `address` (`resource`'s words),
/// viewed from level `first`, `len` bytes of title memory of which not all
/// are mapped: whether it is shown now from a later level, the first whose
/// memory (with the smaller levels') is all there. Only for a texture with
/// no host copy yet, or one made so before (a copy of the levels the view
/// asks for stays, and the slot waits as before; `existing`: one with such a
/// copy too, for [`partly_remake`]).
fn floor_at(resource: &[u32; 14], address: u64, first: u32, len: u64, existing: bool) -> bool {
    let Some(texture) = crate::resource::texture_at(address, resource) else {
        return false;
    };
    let key = texture as usize;
    let before = level_floor(key);
    if !existing && before == 0 && crate::resource::made_copy(texture).is_some() {
        return false;
    }
    let Some(level) = floor_level(first, len, |level| {
        let base = crate::resource::placed_base(resource, level);
        let need = crate::resource::placed_bytes_from(resource, base)?;
        Some((base, need, crate::texture::mapped_bytes(address as *const u8, need as usize) >= need))
    }) else {
        return false;
    };
    let now = crate::host::now_ms();
    // (Not raised again: what its copy holds stays shown. Looked at again,
    // its floor lasts.)
    let level = if before != 0 { level.min(before) } else { level };
    {
        let mut floors = FLOORS.lock().unwrap_or_else(|e| e.into_inner());
        let floors = floors.get_or_insert_with(Default::default);
        // (Those not looked at for a while go: [`FLOOR_MS`].)
        if floors.len() >= 4096 {
            floors.retain(|_, &mut (_, at)| now.saturating_sub(at) < FLOOR_MS);
        }
        floors.insert(key, (level, now));
        FLOORED.store(floors.len(), Ordering::Relaxed);
    }
    if before != 0 && level == before {
        return true;
    }
    FLOOR_COUNTS[if before == 0 { 0 } else { 1 }].fetch_add(1, Ordering::Relaxed);
    FLOOR_COUNTS[3].fetch_add(u64::from(level - first), Ordering::Relaxed);
    floors_said(now);
    true
}

/// The first level after `first` whose host copy (`look`: the level it
/// begins at, the bytes of title memory it reads, whether they are all
/// mapped) reads fewer than the view's `len` bytes, all mapped; `None` if
/// there is none.
fn floor_level(first: u32, len: u64, look: impl Fn(u32) -> Option<(u32, u64, bool)>) -> Option<u32> {
    for level in first + 1..16 {
        let (base, need, mapped) = look(level)?;
        if base <= first {
            continue;
        }
        if need >= len {
            return None;
        }
        if mapped {
            return Some(level);
        }
    }
    None
}

/// All the levels of the texture placed at `address` (`resource`'s words)
/// are there: its floor goes ([`levels_first`]), and the view's levels are
/// wanted again (`resource::want_level`, from the slot's view).
fn lift_floor(resource: &[u32; 14], address: u64) {
    let Some(texture) = crate::resource::texture_at(address, resource) else {
        return;
    };
    let mut floors = FLOORS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(floors) = floors.as_mut()
        && floors.remove(&(texture as usize)).is_some()
    {
        FLOORED.store(floors.len(), Ordering::Relaxed);
        FLOOR_COUNTS[2].fetch_add(1, Ordering::Relaxed);
    }
}

/// [`FLOOR_COUNTS`] said every ten seconds or so.
fn floors_said(now: u64) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let was = SAID.load(Ordering::Relaxed);
    if now.saturating_sub(was) < 10_000 || SAID.compare_exchange(was, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let [shown, sharper, whole, skipped] = FLOOR_COUNTS.each_ref().map(|n| n.swap(0, Ordering::Relaxed));
    let [remade, waited, as_was] = PARTLY_COUNTS.each_ref().map(|n| n.swap(0, Ordering::Relaxed));
    tracing::info!(
        "textures shown from their smaller levels while the larger were not there (MUD_LEVELS_FIRST), over the last seconds: {shown} shown so \
         ({:.1} levels left out on the mean), {sharper} shown sharper as more came, {whole} given all their levels; {} waiting for theirs now; \
         of textures with a host copy that would have been uploaded in part, with zeros (MUD_PARTLY_REMAKE): {remade} made again from their \
         first level all there, {as_was} uploaded from it with their copy as it was, {waited} left as they showed (no level all there)",
        skipped as f64 / (shown + sharper).max(1) as f64,
        levels_floored()
    );
}

/// The most frames between looks at a texture picked by index that was
/// uploaded with only part of its memory there (`MUD_PARTLY_LOOK_FRAMES`,
/// 4; `0`: as long as a slot whose memory is away, up to about a second,
/// as before). Such a texture shows its small levels, blurred, until a look
/// finds the rest and uploads it again; the looks backed off 1, 2, 4 ...
/// frames to the second, and most memory that arrives is found by a look,
/// not told of. A look is a lookup in the runtime's record of its views;
/// on any card.
pub(crate) fn partly_look_frames() -> u64 {
    static FRAMES: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *FRAMES.get_or_init(|| {
        std::env::var("MUD_PARTLY_LOOK_FRAMES").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(4u64).min(256)
    })
}

#[cfg(test)]
mod picked_journal_tests {
    use super::{Picked, picked_clusters, picked_written};

    /// Ranges closer than the gap are asked together, farther ones apart.
    #[test]
    fn close_textures_are_asked_together() {
        let ranges = vec![(5_000, 6_000), (0, 1_000), (1_500, 2_000), (20_000, 21_000)];
        assert_eq!(picked_clusters(ranges, 1_000), vec![(0, 2_000), (5_000, 6_000), (20_000, 21_000)]);
        assert_eq!(picked_clusters(vec![(0, 10), (5, 8)], 0), vec![(0, 10)], "one inside another");
        assert!(picked_clusters(Vec::new(), 1).is_empty());
    }

    /// A texture picked by index is told written by the journal when a page
    /// of its memory was written after the asking numbered before its upload
    /// read it; not when nothing was, nor for a write beside its memory.
    #[cfg(windows)]
    #[test]
    fn the_journal_tells_a_texture_written_after_its_upload() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const MEM_WRITE_WATCH: u32 = 0x20_0000;
        const PAGE: usize = crate::watch::PAGE;
        // SAFETY: a fresh reservation of our own.
        let at = unsafe { VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) } as usize;
        assert!(at != 0);
        let write = |offset: usize| {
            // SAFETY: inside the reservation above.
            unsafe { ((at + offset) as *mut u8).write_volatile(9) };
        };
        // Written before the upload: not after it.
        write(10);
        let _ = crate::watch::writes(at, at + 4 * PAGE, true);
        let picked =
            Picked { key: 1, at: at as u64, len: 2 * PAGE as u64, asked: crate::watch::next_asking(), print: 0, uploaded: 3, next: 4 };
        assert!(picked_written(&[(5, picked)]).is_empty(), "nothing written since the upload");
        write(PAGE + 100);
        assert_eq!(picked_written(&[(5, picked)]), vec![(5, picked)], "a page of its memory written since");
        // Watched anew after the next upload: a write beside its memory is
        // not its.
        let again = Picked { asked: crate::watch::next_asking(), ..picked };
        write(3 * PAGE);
        assert!(picked_written(&[(5, again)]).is_empty(), "written beside it");
        // SAFETY: ours, and nothing uses it any more.
        unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) };
    }
}

#[cfg(test)]
mod whole_levels_tests {
    use super::waits_whole;

    #[test]
    fn a_texture_not_all_mapped_is_waited_for_half_a_second() {
        let (mapped, len) = (64 << 10, 1 << 20);
        assert!(waits_whole(mapped, len, 1_000, 1_000, 500));
        assert!(waits_whole(mapped, len, 1_000, 1_499, 500));
        // Long enough: what is there.
        assert!(!waits_whole(mapped, len, 1_000, 1_500, 500));
        // All there; and the switch off.
        assert!(!waits_whole(len, len, 1_000, 1_000, 500));
        assert!(!waits_whole(mapped, len, 1_000, 1_000, 0));
    }
}

/// Whether textures picked by index are looked at again after their upload
/// (`MUD_HEAP_RECHECK=0`: no).
fn heap_recheck() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_HEAP_RECHECK").is_none_or(|v| v != "0"))
}
/// Times a placed texture's slot was passed over because its memory is not
/// mapped.
pub(crate) static HEAP_TEXTURES_SAME: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_TEXTURES_AWAY: AtomicU64 = AtomicU64::new(0);
/// Slots the pass found up to date already: their texture is uploaded by
/// the draws that read it through a table (it has a staging buffer).
pub(crate) static HEAP_TEXTURES_TABLED: AtomicU64 = AtomicU64::new(0);
/// The queue of textures picked by index at the last pass
/// (`TextureQueue::census`): slots in it, due, waiting for their memory,
/// uploaded in part, and the frames the oldest due one has waited.
pub(crate) static HEAP_TEXTURES_QUEUE: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Since the start: looks at a slot uploaded in part that found no more of
/// its memory mapped; uploads of textures not all mapped; and of those,
/// the ones whose first page was not there (asked by the first page alone,
/// as before, they counted as not there at all).
pub(crate) static HEAP_TEXTURES_PARTLY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Since the last frame line: nanoseconds of the texture pass over the
/// heap's views on the thread beside the lists, on the lists' threads (the
/// whole pass: switched off, or for the decoration bake), and of that on
/// the lists' threads the slots handed back to them.
pub(crate) static TEXTURE_PASS_NS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Since the last frame line: slots whose texture the texture pass gave to
/// the uploads ahead (`crate::texture::ahead`), and slots the pass beside
/// the lists handed back to them.
pub(crate) static AHEAD_SLOTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static HANDED_BACK: AtomicU64 = AtomicU64::new(0);
/// Since the last frame line: buffer slots of the heap the pass over its
/// buffer views looked at, and of them those written since the pass before.
pub(crate) static HEAP_BUFFER_LOOKED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What [`State::texture_pass`] is to do.
#[derive(Clone, Copy, Debug)]
enum How {
    /// The whole pass, its uploads recorded into the list.
    Whole,
    /// A piece of it on the thread beside the lists, with no list: until
    /// `until`, within the pass's time counted from `began`; the queue's
    /// own steps at the `first` piece.
    Aside { first: bool, began: std::time::Instant, until: std::time::Instant },
    /// The slots the pass beside the lists handed back, until `until`, their
    /// uploads recorded into the list.
    Handed { until: std::time::Instant },
}

/// How [`State::texture_pass`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// All it was given was served.
    Done,
    /// Its bytes or time were spent, or what it needs is refused now.
    Budget,
    /// Its piece's time was over, or a list wants the pass.
    Piece,
}

/// Whether the texture pass over the heap's views runs beside the lists
/// (`crate::host::aside::textures_switch`): with the uploads ahead and the
/// slots shown after their upload (asked each time: the first may change
/// with `MUD_AB`).
pub(crate) fn textures_aside() -> bool {
    if !crate::host::aside::textures_switch() {
        return false;
    }
    let can = crate::texture::ahead::on() && crate::descriptor::host::show_after();
    static TOLD: std::sync::Once = std::sync::Once::new();
    TOLD.call_once(|| {
        if can {
            tracing::info!(
                "textures picked by index are made and uploaded by a thread beside the lists (MUD_HEAP_TEXTURES_ASIDE=0: by the lists' threads)"
            );
        } else {
            tracing::info!(
                "textures picked by index are made by the lists' threads: the thread beside them (MUD_HEAP_TEXTURES_ASIDE) needs MUD_UPLOAD_AHEAD=1 and MUD_SHOW_AFTER=1"
            );
        }
    });
    can
}

/// Milliseconds of the slots handed back that a list takes on
/// (`MUD_HEAP_TEXTURES_HANDED_MS`, 2), and four times that for all the
/// lists of a frame.
fn handed_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("MUD_HEAP_TEXTURES_HANDED_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2)
    })
}

/// Milliseconds of a piece of the texture pass beside the lists
/// (`MUD_HEAP_TEXTURES_PIECE_MS`, 32): the heap is held for that long,
/// and a list that runs the pass itself waits at most that.
fn piece_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("MUD_HEAP_TEXTURES_PIECE_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(32).max(1)
    })
}

/// The texture pass over the view heap at `at` on the thread beside the
/// lists (`crate::host::aside::texture_pass`): piece by piece, each with
/// the heap held, until the pass's bytes or time are spent or all that was
/// due is served. A list that runs the pass itself has it between pieces.
/// With `MUD_WRITTEN_LAND_US` each piece begins with one over the slots the
/// title wrote since the last ([`crate::texture::ahead::written_for_pass`]),
/// which the next submission waits for, and a piece ends when more come.
pub(crate) fn aside_texture_pass(at: usize) {
    use crate::host::aside::{TEXTURE_PASS, TEXTURE_PASS_WANTED};
    let began = std::time::Instant::now();
    let piece = std::time::Duration::from_millis(piece_ms());
    let mut first = true;
    loop {
        // (Bounded: two seconds of lists that run the pass themselves.)
        let mut waited = 0;
        while TEXTURE_PASS_WANTED.load(Ordering::SeqCst) > 0 && waited < 2000 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            waited += 1;
        }
        let end = {
            let _held = TEXTURE_PASS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((ticket, slots)) = crate::texture::ahead::written_for_pass() {
                let started = std::time::Instant::now();
                let how = How::Aside { first, began, until: started + piece };
                crate::descriptor::with_heap(at, |heap| {
                    let host = heap.host()?;
                    let own = std::ptr::from_ref(host) as usize;
                    let mine = slots.iter().filter(|&&(of, _)| of == own).map(|&(_, index)| index).collect();
                    WRITTEN_PIECE.set(Some(mine));
                    let end = State::texture_pass(None, heap, host, how);
                    WRITTEN_PIECE.set(None);
                    Some(end)
                });
                TEXTURE_PASS_NS[0].fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
                first = false;
                crate::texture::ahead::written_served(ticket);
            }
            let started = std::time::Instant::now();
            let how = How::Aside { first, began, until: started + piece };
            let end = crate::descriptor::with_heap(at, |heap| {
                heap.host().map(|host| State::texture_pass(None, heap, host, how))
            })
            .flatten();
            TEXTURE_PASS_NS[0].fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
            end
        };
        first = false;
        if end != Some(End::Piece) {
            break;
        }
    }
}

/// Some of the slots the texture pass beside the lists handed back to them
/// ([`crate::host::aside::Handed`]), their uploads recorded into `list`:
/// for at most `ms` milliseconds, and four times [`handed_ms`] for all the
/// lists of a frame.
fn handed_textures(list: &HostList, heap: &crate::descriptor::Heap, host: &crate::descriptor::host::HostHeap, ms: u64) {
    if ms == 0 || host.handed.lock().unwrap_or_else(|e| e.into_inner()).len() == 0 {
        return;
    }
    static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
    static SPENT_US: AtomicU64 = AtomicU64::new(0);
    let frame = crate::frame::current();
    if FRAME.load(Ordering::Relaxed) != frame && FRAME.swap(frame, Ordering::Relaxed) != frame {
        SPENT_US.store(0, Ordering::Relaxed);
    }
    let left = (4 * handed_ms() * 1000).saturating_sub(SPENT_US.load(Ordering::Relaxed));
    if left == 0 {
        return;
    }
    let began = std::time::Instant::now();
    let until = began + std::time::Duration::from_micros(left.min(ms * 1000));
    let _stage = crate::timeline::span("the heap pass: textures handed back");
    State::texture_pass(Some(list), heap, host, How::Handed { until });
    let took = began.elapsed();
    SPENT_US.fetch_add(took.as_micros() as u64, Ordering::Relaxed);
    TEXTURE_PASS_NS[2].fetch_add(took.as_nanos() as u64, Ordering::Relaxed);
}

static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Since the last [`nothing_behind_line`], buffers a draw or dispatch reads
/// that have no host copy of their bytes, by kind: vertex buffers given a
/// null view (its vertices read zeros: the draw runs and shows nothing, an
/// object missing that is not among the draws dropped), and root views
/// (constant buffers and buffers the title set by address) left as they
/// were (what the command before bound there, or nothing); with the first
/// programs that did, how often and the last title address.
static LEFT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static LEFT_PROGRAMS: [std::sync::Mutex<Vec<(String, u64, u64)>>; 2] =
    [const { std::sync::Mutex::new(Vec::new()) }; 2];
/// Programs kept by name in [`LEFT_PROGRAMS`] between two lines, by kind.
const LEFT_NAMES: usize = 8;

/// A command of `p` read a buffer of kind `kind` (0 vertex, 1 root view) at
/// title `address` with no host copy behind it.
fn left_without_copy(kind: usize, p: &crate::pipeline::host::HostPipeline, address: u64) {
    LEFT[kind].fetch_add(1, Ordering::Relaxed);
    let mut programs = LEFT_PROGRAMS[kind].lock().unwrap_or_else(|e| e.into_inner());
    if let Some(found) = programs.iter_mut().find(|(name, ..)| *name == p.name) {
        found.1 += 1;
        found.2 = address;
    } else if programs.len() < LEFT_NAMES {
        programs.push((p.name.clone(), 1, address));
    }
}

/// [`left_without_copy`] of a vertex buffer.
fn vertex_left_null(p: &crate::pipeline::host::HostPipeline, address: u64) {
    left_without_copy(0, p, address);
}

/// [`left_without_copy`] of a root view.
fn root_left(p: &crate::pipeline::host::HostPipeline, address: u64) {
    left_without_copy(1, p, address);
}

/// The host line's words on draws that ran with nothing behind a buffer
/// they read, since the last call: vertex buffers left null (no host copy)
/// by program, and constant buffer slots left null as their host copy was
/// not on 256 bytes (`crate::descriptor::host`). Logged only when there
/// were some (the invisible pole of the user's drive, 2026-12-10: no draw
/// but the builder's was dropped there).
pub(crate) fn nothing_behind_line(frames: f64) {
    let [vertex, root] = [0, 1].map(|k| LEFT[k].swap(0, Ordering::Relaxed));
    let constants = crate::descriptor::host::take_constants_unaligned();
    if vertex == 0 && root == 0 && constants == 0 {
        return;
    }
    let programs = |kind: usize| {
        let p: Vec<String> = std::mem::take(&mut *LEFT_PROGRAMS[kind].lock().unwrap_or_else(|e| e.into_inner()))
            .into_iter()
            .map(|(name, n, at)| format!("{name} {n} (last at {at:#x})"))
            .collect();
        if p.is_empty() { "none".to_owned() } else { p.join(", ") }
    };
    let frames = frames.max(1.0);
    tracing::warn!(
        "draws with nothing behind what they read: {:.1} vertex buffers a frame left null with no host copy of their bytes \
         ({vertex} in all; by program: {}); {:.1} root views a frame left as they were with no host copy ({root} in all; \
         by program: {}); {constants} constant buffer slots left null, their host copy not on 256 bytes (their raw twins made \
         all the same with MUD_CONSTANT_TWINS)",
        vertex as f64 / frames,
        programs(0),
        root as f64 / frames,
        programs(1),
    );
}

/// The depth pyramid's texture, as the frame recording found it last.
#[cfg(feature = "diagnostics")]
static PYRAMID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Marks the last traced draw as not run on the host.
#[cfg(feature = "diagnostics")]
fn dropped(pipeline: usize) {
    crate::pipeline::note_drop(pipeline as This);
    if let Some(last) = FRAME.lock().unwrap_or_else(|e| e.into_inner()).last_mut() {
        last.push_str(" DROPPED");
    }
}

/// Dispatches run on the host so far.
static DISPATCHED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn dispatched() -> u64 {
    DISPATCHED.load(Ordering::Relaxed)
}

/// What a render target or depth view of the host is made from: the host
/// texture, and [`crate::descriptor::RtvRecord::key`].
type TargetKey = (usize, (usize, [u32; 7]));

/// The host address of a root view: its buffer's host copy, or for a
/// constant buffer not 256-byte aligned there (the console needs 16) a
/// copy in upload memory.
/// shortcut: a root view has no size; constant buffers are taken as 64 KiB
/// (cut at their buffer's end), other views as all that is left of their
/// buffer. (They were taken as 1 MiB: 1,452 of the 2,021 mesh vertex
/// streams of a cutscene frame reach further, and what lay past the first
/// megabyte was never brought up to date - meshes without bodies, exploded
/// triangles. `MUD_ROOT_VIEW_MB` sets a limit again.)
/// With the host address, the bytes brought up to date in the buffer's
/// copy, or 0 for a copy in upload memory.
/// A shader resource view bound with the engine's `size` (not 0) is
/// brought up to date for that many bytes (`crate::rootsize`).
fn root_view(list: &HostList, address: u64, srv: bool, size: u64) -> Option<(u64, u64)> {
    static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let limit = *LIMIT.get_or_init(|| {
        std::env::var("MUD_ROOT_VIEW_MB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(u64::MAX, |mb| mb << 20)
    });
    let shadow = crate::shadow::find(address, 1)?;
    let left = shadow.left(address);
    let len = if srv { crate::rootsize::span(size, left).min(limit) } else { left.min(1 << 16) };
    let gpu = shadow.gpu(address);
    if srv || gpu % 256 == 0 {
        shadow.refresh(list, address, len);
        #[cfg(feature = "diagnostics")]
        crate::book::root(gpu, len);
        return Some((gpu, len));
    }
    list.fill_scratch(address as *const u8, len).map(|gpu| (gpu, 0))
}

macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

fn set(roots: &mut Vec<Root>, slot: u32, root: Root) {
    let slot = slot as usize;
    if roots.len() <= slot {
        roots.resize(slot + 1, Root::None);
    }
    roots[slot] = root;
}

/// Whether the buffer views of the title's largest view heap are made ready
/// while it loads, before the first list that picks from the heap
/// (`MUD_HEAP_PREWARM`, on by default since 2026-12-10; `0`: off; run 1 of
/// 2026-12-10 14:29: the world entry frame's heap pass 292 ms against 1,009
/// without): [`heap_buffer_pass`] on a thread of
/// its own every 30 frames until then, its refreshes left to the first real
/// pass. The first real pass then looks at the slots written since, not at
/// all of them with every view and host copy made anew. The same views and
/// copies, made earlier.
///
/// At world entry (play-1796907766, 13:03:29.5) that first pass took 1,009 ms
/// over 89,153 slots inside the world's first frame.
fn heap_prewarm() -> bool {
    crate::toggled!("MUD_HEAP_PREWARM")
}

/// A real heap pass ran ([`State::heap_buffers_found`]): no more prewarming.
static HEAP_PASSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// When the first real heap pass ran (ms; 0: not yet): the world's first
/// frame, the title's loading screens behind it ([`world_begun`]).
static WORLD_AT: AtomicU64 = AtomicU64::new(0);

/// When the world began (`crate::host::now_ms`), if it has: the first list
/// that picked buffers from the title's largest view heap (its first real
/// heap pass; the loading screens pick none). For what is made ready while
/// the title loads (`crate::shadow`'s `MUD_WORLD_READY_MB`).
pub(crate) fn world_begun() -> Option<u64> {
    match WORLD_AT.load(Ordering::Relaxed) {
        0 => None,
        at => Some(at),
    }
}

/// A prewarming pass is under way ([`heap_prewarm_tick`]).
static PREWARMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Since the start ([`heap_prewarm`]): prewarming passes, their slots looked
/// at and microseconds.
static PREWARMED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A frame began (`crate::frame`): every 30th, before any list picked from
/// the heap, a prewarming pass on a thread of its own ([`heap_prewarm`]).
#[cfg(windows)]
pub(crate) fn heap_prewarm_tick(frame: u64) {
    use std::sync::atomic::Ordering::{AcqRel, Acquire, Release};
    if !frame.is_multiple_of(30) || HEAP_PASSED.load(Acquire) || !heap_prewarm() || PREWARMING.swap(true, AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("mudskipper-heap-prewarm".into()).spawn(|| {
        let started = std::time::Instant::now();
        let looked = crate::descriptor::with_view_heap_of(|heap, host| {
            // (Nothing much there yet, or the world has begun: left to it.)
            if HEAP_PASSED.load(Acquire) || host.buffer_slots().len() < 1024 {
                return 0;
            }
            let before = HEAP_BUFFER_LOOKED[0].load(Ordering::Relaxed);
            drop(heap_buffer_pass(heap, host, crate::frame::current()));
            HEAP_BUFFER_LOOKED[0].load(Ordering::Relaxed).saturating_sub(before)
        })
        .unwrap_or(0);
        if looked > 0 {
            let us = started.elapsed().as_micros() as u64;
            let n = PREWARMED[0].fetch_add(1, Ordering::Relaxed) + 1;
            PREWARMED[1].fetch_add(looked, Ordering::Relaxed);
            PREWARMED[2].fetch_add(us, Ordering::Relaxed);
            tracing::info!(
                pass = n,
                slots = looked,
                ms = us / 1000,
                "buffer views of the heap made ready before the world, while the title loads (MUD_HEAP_PREWARM)"
            );
        }
        PREWARMING.store(false, Release);
    });
    if spawned.is_err() {
        PREWARMING.store(false, Release);
    }
}

/// The pass over the buffer views of `heap` that shaders pick by index
/// ([`State::heap_buffers`]): their host slots are made, and the host copies
/// they show are to be refreshed.
fn heap_buffer_pass(heap: &crate::descriptor::Heap, host: &crate::descriptor::host::HostHeap, frame: u64) -> Vec<crate::host::aside::Refresh> {
    let started = std::time::Instant::now();
    // Per host heap: the host copy and range each slot's buffer view
    // reads, kept from pass to pass. Only the slots written since the
    // last pass are looked at again (83,000 slots a pass otherwise, 0.1 s
    // at best); all of them every 16 passes, because a view of a
    // released resource goes stale without a write, and a slot written
    // before its memory had a host copy is only made then.
    let mut kept = host.buffer_sweep.lock().unwrap_or_else(|e| e.into_inner());
    let BufferSweep { passes, ranges, unwatched } = &mut *kept;
    let changed = host.buffer_changes();
    HEAP_BUFFER_LOOKED[1].fetch_add(changed.len() as u64, Ordering::Relaxed);
    let all = *passes == 0 || (*passes % HEAP_ROUND == 0 && !heap_spread());
    let slots = if all {
        ranges.clear();
        host.buffer_slots()
    } else if heap_spread() {
        // The written ones, and this pass's part of the others.
        let (part, parts) = ((*passes % HEAP_ROUND) as u32, HEAP_ROUND as u32);
        ranges.forget_part(part, parts);
        let mut slots = host.buffer_slots_of::<{ HEAP_ROUND as u32 }>(part);
        slots.extend(changed);
        slots
    } else {
        changed
    };
    HEAP_BUFFER_LOOKED[0].fetch_add(slots.len() as u64, Ordering::Relaxed);
    *passes += 1;
    // Whether the device was there before the pass: a view that removes
    // it is named below.
    static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let alive = !GONE.load(Ordering::Relaxed) && crate::descriptor::host::device_removed().is_none();
    let mut unordered = Vec::new();
    /// The title's heap, for the threads that look.
    struct Shared<'a>(&'a crate::descriptor::Heap);
    // SAFETY: a heap is free-threaded (its methods are called by any thread of
    // the title's), and it lives until all of them have looked.
    unsafe impl Sync for Shared<'_> {}
    impl Shared<'_> {
        fn handle(&self, index: u32) -> Option<u64> {
            self.0.handle(index)
        }
    }
    let heap = Shared(heap);
    // What a slot of the title's shows: its copy and range, and whether it is
    // an unordered view.
    let look = |index: u32| {
        // A draw's table's: the draw brings what it reads up to date.
        if host.copied_tabled(index, frame) {
            return None;
        }
        let view = host.mirror(index, heap.handle(index)?, true)?;
        // The copy the slot shows (`buffer_copy`), not the one the
        // view's range alone would find.
        let (shadow, address, len) = crate::descriptor::host::buffer_copy(&view)?;
        #[cfg(feature = "diagnostics")]
        if host.shows(index, &shadow.buffer) == Some(false) {
            HEAP_VIEWS_ELSEWHERE.fetch_add(1, Ordering::Relaxed);
        }
        let written = crate::picked::on() && view_kind(&view) == Some(ResourceType::Uav);
        Some(((shadow, address, address + len), written))
    };
    // Some slots at a time, on several threads. Skip pushing no-op `None`
    // updates for slots not currently present in `ranges` (most draw-table
    // slots), avoiding tens of thousands of wasted writes on the aside thread.
    const AT_A_TIME: usize = 256;
    let parts: Vec<&[u32]> = slots.chunks(AT_A_TIME).collect();
    let found: Vec<std::sync::OnceLock<Vec<_>>> = parts.iter().map(|_| Default::default()).collect();
    {
        let ranges_ref: &HeapRanges<_> = ranges;
        crate::land::each_view(false, parts.len(), &|n| {
            let mut looked = Vec::new();
            crate::shadow::with_held_scope(|| {
                for &index in parts[n] {
                    let res = look(index);
                    if res.is_some() || ranges_ref.has(index) {
                        looked.push((index, res));
                    }
                }
            });
            let _ = found[n].set(looked);
        });
    }
    // Check once per pass instead of once per 256-slot chunk (saves ~530
    // `GetDeviceRemovedReason` COM calls per frame).
    if alive
        && let Some(why) = crate::descriptor::host::device_removed()
        && !GONE.swap(true, Ordering::Relaxed)
    {
        let last: Vec<String> = slots
            .iter()
            .rev()
            .take(AT_A_TIME)
            .filter_map(|&i| crate::descriptor::view(heap.handle(i)?).map(|v| format!("{i}: {v:?}")))
            .map(|s| s.chars().take(200).collect())
            .collect();
        tracing::error!(why, "the host device went while buffer views of the heap were made; perhaps one of: {last:#?}");
        crate::host::log_removal_context();
    }
    for (index, shows) in found.into_iter().filter_map(std::sync::OnceLock::into_inner).flatten() {
        let range = shows.map(|(range, written)| {
            if written {
                unordered.push(range.clone());
            }
            range
        });
        ranges.set(index, range);
    }
    if crate::picked::on() {
        crate::picked::shown(unordered, all);
    }
    #[cfg(feature = "diagnostics")]
    let looked = std::time::Instant::now();
    // Per host copy, the span its picked views cover (borrow `&Arc<Shadow>`
    // from `ranges` and keep a 1-entry cache for adjacent slots sharing a copy
    // to skip redundant hash lookups).
    let mut spans: crate::host::ByCopy<(&std::sync::Arc<crate::shadow::Shadow>, u64, u64)> = Default::default();
    let mut views = 0u32;
    let mut last: Option<(usize, &std::sync::Arc<crate::shadow::Shadow>, u64, u64)> = None;
    for (shadow, from, to) in ranges.ranges() {
        views += 1;
        let key = std::sync::Arc::as_ptr(shadow) as usize;
        if let Some((lk, _, lf, lt)) = &mut last
            && *lk == key
        {
            *lf = (*lf).min(from);
            *lt = (*lt).max(to);
            continue;
        }
        if let Some((lk, ls, lf, lt)) = last.replace((key, shadow, from, to)) {
            let span = spans.entry(lk).or_insert((ls, lf, lt));
            span.1 = span.1.min(lf);
            span.2 = span.2.max(lt);
        }
    }
    if let Some((lk, ls, lf, lt)) = last {
        let span = spans.entry(lk).or_insert((ls, lf, lt));
        span.1 = span.1.min(lf);
        span.2 = span.2.max(lt);
    }
    let bytes: u64 = spans.values().map(|s| s.2 - s.1).sum();
    // Memory that is not write-watched is copied whole by every refresh.
    // It was once refreshed only every 120 frames (unmapped pages read
    // one by one cost 14 GB a frame in run 11, before they were
    // remembered): streamed geometry then drew from stale buffers, and
    // the garbage ended runs (the card stopped answering 14-90 frames
    // into the opening cutscene; with every frame it ran on). The pass
    // costs some 30 ms a frame this way.
    static EVERY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let every = *EVERY.get_or_init(|| {
        std::env::var("MUD_UNWATCHED_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
    });
    let mut found = Vec::with_capacity(spans.len());
    let mut next_unwatched = std::collections::HashMap::new();
    for &(shadow, from, to) in spans.values() {
        if every > 1 && shadow.unwatched() {
            let id = shadow.id();
            if let Some(&(last, low, high)) = unwatched.get(&id)
                && frame >= last && frame - last < every && low <= from && to <= high
            {
                next_unwatched.insert(id, (last, low, high));
                continue;
            }
            next_unwatched.insert(id, (frame, from, to));
        }
        found.push((shadow.clone(), from, to.min(from + shadow.left(from))));
    }
    let copies = spans.len();
    drop(spans);
    *unwatched = next_unwatched;
    drop(kept);
    #[cfg(feature = "diagnostics")]
    let refreshed = std::time::Instant::now();
    crate::watch::look_at_holes();
    #[cfg(feature = "diagnostics")]
    for (sum, time) in HEAP_SPLIT.iter().zip([looked - started, refreshed - looked]) {
        sum.fetch_add(time.as_nanos() as u64, Ordering::Relaxed);
    }
    static LOGGED: AtomicU64 = AtomicU64::new(0);
    // The first pass and every growth of the set by half.
    let seen = LOGGED.load(Ordering::Relaxed);
    if u64::from(views) > seen + seen / 2 {
        LOGGED.store(u64::from(views), Ordering::Relaxed);
        tracing::info!(
            slots = slots.len(),
            views,
            copies,
            mb = bytes >> 20,
            ms = started.elapsed().as_millis(),
            "buffer views of the heap made ready for shaders that pick them by index"
        );
    }
    found
}

impl State {
    pub(crate) fn reset(&mut self, pipeline: This) {
        // The table entries gone through keep their room (`MUD_MEMO_ROOM`,
        // on; `0`: begun empty): begun empty with each recording, the map
        // grew again draw by draw, each growth rehashing it (2 % of the
        // translating threads' time in a profile while driving).
        let mut entries = std::mem::take(&mut self.entries_ready);
        *self = State::default();
        // (The map holds as much as it did until this reset anyway.)
        if crate::toggled!("MUD_MEMO_ROOM") && entries.0.capacity() <= EntriesReady::ROOM {
            entries.clear();
            self.entries_ready = entries;
        }
        self.pipeline = pipeline as usize;
    }

    /// The title's topology; console-only ones become host lists (see
    /// [`crate::primitive`]).
    pub(crate) fn set_topology(&mut self, list: &HostList, topology: u32) {
        self.topology = topology;
        self.topology_set = true;
        let host = match topology {
            RECTANGLES => 4,
            TRIANGLE_FAN | LINE_LOOP | QUADS | QUAD_STRIP => {
                once!(topology, "console topology drawn as a triangle list");
                4
            }
            t => t,
        };
        if bind_cache() && self.host_topology == Some(host) {
            return;
        }
        self.host_topology = Some(host);
        // SAFETY: an open list.
        unsafe {
            list.list
                .quiet()
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(host as i32))
        };
    }

    pub(crate) fn set_pipeline(&mut self, pipeline: This) {
        self.pipeline = pipeline as usize;
    }

    /// A host compute library bound its own pipeline, root signature and heaps.
    pub(crate) fn external_compute(&mut self) {
        self.host_pipeline = 0;
        self.host_roots = [0; 2];
        self.host_heaps = [usize::MAX; 2];
        self.host_heaps_set = false;
        // (Forgotten with the root signatures anyway, when `bind` sets ours
        // again: said here too, for whoever reads this first.)
        self.host_args = Default::default();
    }

    pub(crate) fn set_heaps(&mut self, heaps: &[This]) {
        self.heaps = [0; 2];
        for &h in heaps {
            if !h.is_null() {
                let samplers = crate::descriptor::heap(h).samplers();
                self.heaps[usize::from(samplers)] = h as usize;
            }
        }
    }

    fn roots(&mut self, compute: bool) -> &mut Vec<Root> {
        if compute {
            &mut self.compute
        } else {
            &mut self.graphics
        }
    }

    pub(crate) fn set_table(&mut self, compute: bool, slot: u32, handle: u64) {
        set(self.roots(compute), slot, Root::Table(handle));
    }

    pub(crate) fn set_view(&mut self, compute: bool, slot: u32, address: u64) {
        let size = crate::rootsize::bound(compute, address);
        let sizes = &mut self.root_sizes[usize::from(compute)];
        let at = slot as usize;
        if size != 0 || at < sizes.len() {
            if sizes.len() <= at {
                sizes.resize(at + 1, 0);
            }
            sizes[at] = size;
        }
        set(self.roots(compute), slot, Root::View(address));
    }

    /// The engine's size of the root view in `slot` (`crate::rootsize`), 0
    /// for none.
    fn root_size(&self, compute: bool, slot: u8) -> u64 {
        self.root_sizes[usize::from(compute)].get(usize::from(slot)).copied().unwrap_or(0)
    }

    pub(crate) fn set_constants(&mut self, compute: bool, slot: u32, values: &[u32], offset: u32) {
        let roots = self.roots(compute);
        let s = slot as usize;
        if !matches!(roots.get(s), Some(Root::Constants(_))) {
            set(roots, slot, Root::Constants(Vec::new()));
        }
        if let Root::Constants(c) = &mut roots[s] {
            let end = offset as usize + values.len();
            if c.len() < end {
                c.resize(end, 0);
            }
            c[offset as usize..end].copy_from_slice(values);
        }
    }

    pub(crate) fn set_vertex_buffers(&mut self, start: u32, views: &[VertexView]) {
        for (i, v) in views.iter().enumerate() {
            if let Some(slot) = self.vertex.get_mut(start as usize + i) {
                *slot = *v;
            }
        }
    }

    pub(crate) fn clear_vertex_buffers(&mut self, start: u32, count: u32) {
        for slot in self.vertex.iter_mut().skip(start as usize).take(count as usize) {
            *slot = VertexView::default();
        }
    }

    pub(crate) fn set_index_buffer(&mut self, view: Option<&IndexView>) {
        self.index = view.copied().unwrap_or_default();
    }

    /// Render targets and depth, set on the host list at once, unless it has
    /// the same ones already: the title sets the same targets again and
    /// again, each time a host view per target and a call of the driver
    /// (25,662 times in a frame of another fork). `MUD_BIND_CACHE=0`
    /// sets them every time.
    pub(crate) fn set_targets(&mut self, list: &HostList, handles: &[u64], depth: u64) {
        let Some(host) = crate::host::host() else {
            return;
        };
        self.target_handles.clear();
        self.target_handles.extend_from_slice(handles);
        self.depth_handle = depth;
        self.targets_set = true;
        self.targets.clear();
        let mut views = Few::<Option<(Option<&'static ID3D12Resource>, Option<D3D12_RENDER_TARGET_VIEW_DESC>)>, 8>::default();
        let mut keys = Few::<TargetKey, 8>::default();
        for &h in handles {
            let Some(record) = crate::descriptor::rtv_record(h) else {
                once!(
                    handle = format_args!("{h:#x}"),
                    "render target without a recorded view"
                );
                continue;
            };
            let Some(texture) = crate::resource::host_resource(record.resource) else {
                // A typed null view (or a target without a host copy) still
                // takes its slot: left out, the next live target would move
                // into it and the pixel shader's outputs reach the wrong
                // targets.
                // shortcut: a view without a description or a format has no
                // null view to stand for it and is left out, as before.
                let null = record
                    .desc()
                    .filter(|d| d.Format.0 != 0 && d.ViewDimension.0 != 0);
                if let Some(desc) = null {
                    views.push(Some((None, Some(desc))));
                    keys.push((0, record.key()));
                }
                continue;
            };
            self.targets.push(record.resource as usize);
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            views.push(Some((Some(texture), record.desc())));
            keys.push((texture.as_raw() as usize, record.key()));
        }
        self.depth = 0;
        self.depth_state = DEPTH_WRITE;
        let dsv = crate::descriptor::dsv_record(depth).and_then(|record| {
            let texture = crate::resource::host_resource(record.resource)?;
            self.depth = record.resource as usize;
            // (`MUD_AUTO_STEER`: the main depth target is the most bound.)
            crate::steer::depth_bound(self.depth);
            self.depth_state = depth_state(texture, record.depth_desc().as_ref());
            if crate::resource::depth_and_unordered(record.resource) {
                crate::resource::DEPTH_UNORDERED[1].fetch_add(1, Ordering::Relaxed);
            }
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            Some((texture, record))
        });
        let now = (keys, dsv.as_ref().map(|(texture, record)| (texture.as_raw() as usize, record.key())));
        if bind_cache() && self.host_targets.as_ref() == Some(&now) {
            return;
        }
        self.host_targets = Some(now);
        let mut rtvs = Few::<D3D12_CPU_DESCRIPTOR_HANDLE, 8>::default();
        for (texture, desc) in views.iter().flatten() {
            rtvs.push(host.rtv(*texture, desc.as_ref()));
        }
        let dsv = dsv.map(|(texture, record)| host.dsv(texture, record.depth_desc().as_ref()));
        self.targets_changed = true;
        // SAFETY: an open list; the views were just made.
        unsafe {
            list.list.quiet().OMSetRenderTargets(
                rtvs.len() as u32,
                (!rtvs.is_empty()).then_some(rtvs.as_ptr()),
                false,
                dsv.as_ref().map(std::ptr::from_ref),
            )
        };
    }

    /// Viewports, scissors, the blend factor and the stencil reference: set
    /// on the host list at once, and kept for [`State::replay`].
    pub(crate) fn set_viewports(&mut self, list: &HostList, viewports: &[D3D12_VIEWPORT]) {
        #[cfg(feature = "diagnostics")]
        if let Some(v) = viewports.first() {
            crate::host::spans::viewport(v.Width as u32, v.Height as u32);
        }
        if bind_cache() && self.host_viewports_set && same_viewports(&self.viewports, viewports) {
            return;
        }
        self.viewports.clear();
        self.viewports.extend_from_slice(viewports);
        self.host_viewports_set = true;
        crate::draw::viewports(list, viewports);
    }

    pub(crate) fn set_scissors(&mut self, list: &HostList, rects: &[RECT]) {
        if bind_cache()
            && self.host_scissors_set
            && (if scissor_test() { self.scissors.len() == rects.len() } else { self.scissors.as_slice() == rects })
        {
            if scissor_test() {
                self.scissors.clear();
                self.scissors.extend_from_slice(rects);
            }
            return;
        }
        self.scissors.clear();
        self.scissors.extend_from_slice(rects);
        self.host_scissors_set = true;
        if scissor_test() {
            // The experiment: every rectangle the title sets is widened to
            // the largest target there is, so nothing is cut by one. What
            // the listing shows (`op_text`) stays the title's own.
            let full = RECT {
                left: 0,
                top: 0,
                right: 16384,
                bottom: 16384,
            };
            crate::draw::scissors(list, &vec![full; rects.len()]);
            return;
        }
        crate::draw::scissors(list, rects);
    }

    pub(crate) fn set_blend_factor(&mut self, list: &HostList, factor: Option<&[f32; 4]>) {
        let next = factor.copied();
        if bind_cache() && self.host_blend_set && same_blend(self.blend, next) {
            return;
        }
        self.blend = next;
        self.host_blend_set = true;
        crate::draw::blend_factor(list, factor);
    }

    pub(crate) fn set_stencil_ref(&mut self, list: &HostList, reference: u32) {
        if bind_cache() && self.host_stencil_set && self.stencil == Some(reference) {
            return;
        }
        self.stencil = Some(reference);
        self.host_stencil_set = true;
        crate::draw::stencil_ref(list, reference);
    }

    pub(crate) fn set_depth_bounds(&mut self, list: &HostList, min: f32, max: f32) {
        let next = [min, max];
        if bind_cache() && self.host_depth_bounds_set && same_bounds(self.depth_bounds, next) {
            return;
        }
        self.depth_bounds = Some(next);
        self.host_depth_bounds_set = true;
        crate::draw::depth_bounds(list, min, max);
    }

    /// `list` is a new host list that continues the title's list (it was
    /// cut at a wait for a memory value, `crate::list::cut`): a new host
    /// list has nothing set, so what the title set so far is set again.
    /// The pipeline, the root signatures and the heaps are set by the next
    /// draw or dispatch (`bind`, which is told here that the host list has
    /// none); root arguments, vertex and index buffers by the next draw that
    /// reads them, as what the host list was given is forgotten here
    /// ([`memo_on`]). The dynamic descriptor slots and the tables made in
    /// them stay: the parts before the cut have not run yet, and they are
    /// given back when the title's list is reset.
    /// shortcut: the render target views are made again from the handles'
    /// descriptors as they are now, not as they were when the title set
    /// the targets (a descriptor rewritten in between names another view).
    pub(crate) fn replay(&mut self, list: &HostList) {
        self.part = self.part.wrapping_add(1);
        self.host_pipeline = 0;
        self.host_roots = [0; 2];
        self.host_heaps = [0; 2];
        self.host_heaps_set = false;
        // A new host list has no buffers and no root arguments, and nothing
        // brought up to date in it (its epoch is another anyway).
        self.host_vertex = None;
        self.host_index = None;
        self.host_args = Default::default();
        self.entries_ready.clear();
        self.root_views.clear();
        self.host_topology = None;
        self.host_viewports_set = false;
        self.host_scissors_set = false;
        self.host_blend_set = false;
        self.host_stencil_set = false;
        self.host_depth_bounds_set = false;
        if self.topology_set {
            self.set_topology(list, self.topology);
        }
        self.host_targets = None;
        if self.targets_set {
            let handles = std::mem::take(&mut self.target_handles);
            self.set_targets(list, &handles, self.depth_handle);
        }
        if !self.viewports.is_empty() {
            self.host_viewports_set = true;
            crate::draw::viewports(list, &self.viewports);
        }
        if !self.scissors.is_empty() {
            let rects = std::mem::take(&mut self.scissors);
            self.set_scissors(list, &rects);
        }
        if let Some(factor) = self.blend {
            self.host_blend_set = true;
            crate::draw::blend_factor(list, Some(&factor));
        }
        if let Some(reference) = self.stencil {
            self.host_stencil_set = true;
            crate::draw::stencil_ref(list, reference);
        }
        if let Some([min, max]) = self.depth_bounds {
            self.host_depth_bounds_set = true;
            crate::draw::depth_bounds(list, min, max);
        }
    }

    /// The user-data value of a root argument, as translated shaders read
    /// it: a table's byte offset in its heap, a constant's value.
    fn user_value(&self, compute: bool, slot: u8, root: RootType, dword: u32) -> u32 {
        match (self.roots_ref(compute).get(usize::from(slot)), root) {
            (Some(Root::Table(handle)), RootType::Table) => match self.heap_of(*handle) {
                Some(heap) => (handle - heap.start) as u32,
                None => {
                    once!(
                        handle = format_args!("{handle:#x}"),
                        "descriptor table outside the bound heaps"
                    );
                    0
                }
            },
            (Some(Root::Constants(c)), RootType::Constants) => {
                c.get(dword as usize).copied().unwrap_or(0)
            }
            // The host's own ([`Self::host_word`]): no root argument.
            (_, RootType::Other(_)) => 0,
            _ => {
                once!(
                    slot,
                    ?root,
                    "a shader reads a root argument the title did not set"
                );
                0
            }
        }
    }

    /// A user-data dword the host computes for a translated shader
    /// (`mudskipper_shader::emit::USER_MEMORY_BASE`, `USER_VIEW_ADDRESS`).
    fn host_word(
        &self,
        compute: bool,
        kind: u32,
        slot: u8,
        dword: u32,
        memory: Option<&crate::memory::Ready>,
    ) -> u32 {
        use mudskipper_shader::emit::{USER_MEMORY_BASE, USER_ROOT_ADDRESS, USER_VIEW_ADDRESS, USER_VIEW_BIAS};
        if kind == USER_MEMORY_BASE {
            return memory.map_or(0, |m| m.base);
        }
        // All of every group, unless the dispatch says otherwise. (A split
        // mesh program's mark says nothing to it: `dispatch_mesh`.)
        if kind == mudskipper_shader::emit::USER_DISPATCH_THREADS_X || kind == mudskipper_shader::emit::USER_MESH_SPLIT {
            return 0;
        }
        if kind == USER_ROOT_ADDRESS || kind == USER_ROOT_ADDRESS + 1 {
            return match self.roots_ref(compute).get(usize::from(slot)) {
                Some(&Root::View(address)) if kind == USER_ROOT_ADDRESS => address as u32,
                Some(&Root::View(address)) => (address >> 32) as u32,
                _ => 0,
            };
        }
        if kind == USER_VIEW_BIAS {
            // The view begins on 16 bytes of the copy the address finds
            // (`root_uav`, `root_srv_table`).
            // shortcut: found again here, not taken from the list's slot.
            return match self.roots_ref(compute).get(usize::from(slot)) {
                Some(&Root::View(address)) => crate::shadow::find(address, 1)
                    .map_or(0, |s| (s.offset(address) & 15) as u32),
                _ => 0,
            };
        }
        // Host ray tracing's (`crate::rt::contract`): a replacement does not
        // read them. (Phase 6 binds the structure view's root SRV from the
        // place the dword names, `crate::rt::contract::StagePlan`.)
        if crate::rt::contract::is_ours(kind) {
            return 0;
        }
        if kind != USER_VIEW_ADDRESS && kind != USER_VIEW_ADDRESS + 1 {
            once!(kind, "a shader reads a host value this build does not know");
            return 0;
        }
        let address = self.view_address(compute, slot, dword);
        if address == 0 {
            // The first few say what lies there instead.
            static SAID: AtomicU64 = AtomicU64::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
                let view = match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
                    _ => None,
                };
                tracing::warn!(slot, dword, ?view, "a shader takes the address of a buffer view that is not there: it reads 0");
            }
        }
        if kind == USER_VIEW_ADDRESS {
            address as u32
        } else {
            (address >> 32) as u32
        }
    }

    /// The title address the view at dword `dword` of the table in root
    /// slot `slot` starts at, 0 without one.
    fn view_address(&self, compute: bool, slot: u8, dword: u32) -> u64 {
        match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4)
                .and_then(|view| crate::descriptor::host::view_address(&view))
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// For a shader that reads title memory by address
    /// ([`crate::memory`]): its directory, fault notes and view slots,
    /// with the pages made ready of the root views the list has set and of
    /// the views whose addresses it takes (`t`: the ray-tracing structures
    /// it walks).
    fn memory_ready(
        &self,
        list: &HostList,
        t: &crate::pipeline::Translated,
        compute: bool,
        use_: crate::memory::Use,
    ) -> Option<crate::memory::Ready> {
        let heap = match self.heaps[0] {
            0 => None,
            h => crate::descriptor::heap(h as This).host(),
        }?;
        let (mut addresses, mut constants) = (Vec::new(), Vec::new());
        // (What it may write: its root views of unordered access.)
        let written: Vec<u64> = t
            .used
            .iter()
            .filter(|u| u.kind == ResourceType::Uav && u.root == RootType::Descriptor)
            .filter_map(|u| match self.roots_ref(compute).get(usize::from(u.slot)) {
                Some(&Root::View(address)) => Some(address),
                _ => None,
            })
            .collect();
        for root in self.roots_ref(compute) {
            match root {
                // (Of a program that only walks structures, the structures'
                // views below: its root views are constants and tables.)
                Root::View(address) if use_ != crate::memory::Use::Reads => addresses.push(*address),
                Root::Constants(values) => constants.extend_from_slice(values),
                _ => {}
            }
        }
        for u in &t.host.user_data {
            if u.root == RootType::Other(mudskipper_shader::emit::USER_VIEW_ADDRESS) {
                addresses.push(self.view_address(compute, u.slot, u.dword));
            }
        }
        crate::memory::ready(list, heap, &addresses, &written, &constants, use_, t.threads)
    }

    /// `MUD_RT_WALKER_ROOTS` (`crate::rt::bind::probe_roots`): what a
    /// walker named `program` reads first, from the root constants and view
    /// addresses [`Self::memory_ready`] makes ready for a program that reads.
    fn probe_walker_roots(&self, t: &crate::pipeline::Translated, compute: bool, program: &str) {
        let constants: Vec<u32> = self
            .roots_ref(compute)
            .iter()
            .filter_map(|root| match root {
                Root::Constants(values) => Some(values.iter().copied()),
                _ => None,
            })
            .flatten()
            .collect();
        let addresses: Vec<u64> = t
            .host
            .user_data
            .iter()
            .filter(|u| u.root == RootType::Other(mudskipper_shader::emit::USER_VIEW_ADDRESS))
            .map(|u| self.view_address(compute, u.slot, u.dword))
            .collect();
        crate::rt::bind::probe_roots(program, &constants, &addresses);
    }

    /// The bound heap holding `handle`.
    fn heap_of(&self, handle: u64) -> Option<&'static crate::descriptor::Heap> {
        self.heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| h.index(handle).is_some())
    }

    /// Diagnostics (`MUD_WATCH_DRAW`, `crate::watchdraw`): what a draw
    /// or dispatch of a watched program binds, noted with its list, to be
    /// compared with title memory once the submission's refreshes are done:
    /// the views its tables hold (buffer ranges, constant buffers, the
    /// memory of placed textures), its root views, and the vertex and index
    /// buffers of a draw, and the views it picks from a table by a root
    /// constant. Unordered views count as any other: their ranges are
    /// compared beside what the card wrote (`crate::watchdraw`'s
    /// `look_written`). Views a shader picks from the heap by an index it
    /// computes are not known here.
    /// With `watched` false, for the stale check alone
    /// (`MUD_STALE_DRAW`, `crate::watchdraw::stale_bound`): the buffer
    /// ranges only, not the texture slots and memory.
    #[cfg(feature = "diagnostics")]
    fn watch_bound(&self, list: &HostList, p: &HostPipeline, compute: bool, indexed: bool, watched: bool) {
        use crate::watchdraw::{Read, What};
        let copy = |address: u64, len: u64, what: What| -> Option<Read> {
            let shadow = crate::shadow::find(address, len.max(1))?;
            let len = len.min(shadow.left(address));
            Some(if shadow.in_place() {
                Read::InPlace(address as usize, len as usize, what)
            } else {
                Read::Copy(shadow, address as usize, len as usize, what)
            })
        };
        let mut reads = Vec::new();
        let roots = self.roots_ref(compute);
        // A watched program's table views carry where it takes them, for
        // `MUD_WATCH_MOTION`.
        let program = if watched { crate::watchdraw::program_index(p.name.as_str()) } else { 0 };
        for (number, stage) in p.stages.iter().enumerate() {
            let t = stage.translated();
            for group in &t.tables.groups {
                let Some(&Root::Table(table)) = roots.get(usize::from(group.slot)) else {
                    continue;
                };
                for u in &group.entries {
                    let handle = table + u64::from(u.table_offset_dwords) * 4;
                    let Some(view) = crate::descriptor::view(handle) else {
                        continue;
                    };
                    let entry = (number as u8, group.slot, u.table_offset_dwords);
                    let what_of = |view: &View| {
                        let what = What::of_view(view);
                        if watched { what.at(entry, program) } else { what }
                    };
                    // A texture's slot: what the host slot shows against the
                    // title's record, now and at the submission.
                    if watched
                        && crate::descriptor::host::is_texture_view(&view)
                        && let Some(heap) = self.heap_of(handle)
                        && let (Some(host), Some(index)) = (heap.host(), heap.index(handle))
                        && index < host.count()
                    {
                        // The slot the card reads: in the table made afresh
                        // for the draw (its bytes into the heap, as
                        // `ambient_tables` has them), else the title's.
                        let made = self.watch_tables.iter().find(|m| m.0 == group.slot).map(|m| m.1).filter(|&m| m != u32::MAX);
                        let read_at = made.map_or(index, |start| (start + u.table_offset_dwords * 4) / 32);
                        let (shown, fresh) = host.watch_bytes(read_at, handle);
                        reads.push(Read::Slot(crate::watchdraw::Slot {
                            heap: std::ptr::from_ref(heap) as usize,
                            index,
                            handle,
                            entry,
                            at_draw: host.watch_slot(index, handle),
                            read_at,
                            fresh: made.is_some(),
                            class_at_draw: crate::watchdraw::classify(&shown, fresh.as_deref()),
                        }));
                    }
                    match &view {
                        View::Constant(address, size) => reads.extend(copy(*address, u64::from(*size), what_of(&view))),
                        View::Sampler(_) | View::ConsoleSampler(_) => {}
                        _ => {
                            if let Some(View::Placed(false, resource, desc)) = crate::descriptor::host::placed_texture(&view) {
                                if !watched {
                                    continue;
                                }
                                let address = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                                let first = crate::resource::first_mip(&desc);
                                if let Some(len) = crate::resource::placed_bytes_from(&resource, first) {
                                    reads.push(Read::Texture(address as usize, len as usize));
                                }
                            } else if let Some(read) = crate::descriptor::host::buffer_copy_with(&view, |shadow, address, len| {
                                if shadow.in_place() {
                                    Read::InPlace(address as usize, len as usize, what_of(&view))
                                } else {
                                    Read::Copy(shadow.clone(), address as usize, len as usize, what_of(&view))
                                }
                            }) {
                                reads.push(read);
                            }
                        }
                    }
                }
                // Views the shader picks from the table by a root constant
                // (`State::tables`' `selected`) that its entries do not name:
                // their buffer ranges too, taken at the descriptor's dword.
                for index in &group.indexed {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    let k = index.byte_offset.wrapping_add(constant << index.shift) / 32;
                    if group.entry(k).is_some() {
                        continue;
                    }
                    let Some(view) = crate::descriptor::view(table + u64::from(k) * 32) else {
                        continue;
                    };
                    let what = What::of_view(&view);
                    let what = if watched { what.at((number as u8, group.slot, k * 8), program) } else { what };
                    if !matches!(view, View::Constant(..) | View::Sampler(_) | View::ConsoleSampler(_))
                        && let Some(read) = crate::descriptor::host::buffer_copy_with(&view, |shadow, address, len| {
                            if shadow.in_place() {
                                Read::InPlace(address as usize, len as usize, what)
                            } else {
                                Read::Copy(shadow.clone(), address as usize, len as usize, what)
                            }
                        })
                    {
                        reads.push(read);
                    }
                }
            }
        }
        for root in roots {
            if let Root::View(address) = *root
                && address != 0
            {
                reads.extend(copy(address, 1 << 16, What::of("root view")));
            }
        }
        if !compute {
            for s in 0..32 {
                let v = self.vertex[s];
                if p.slots & 1 << s != 0 && v.address != 0 && v.size != 0 {
                    let what = What { kind: "vertex buffer", slot: s as u32, stride: v.stride, ..What::default() };
                    reads.extend(copy(v.address, u64::from(v.size), what));
                }
            }
            if indexed && self.index.address != 0 && self.index.size != 0 {
                let what = What { kind: "index buffer", format: self.index.format, ..What::default() };
                reads.extend(copy(self.index.address, u64::from(self.index.size), what));
            }
        }
        if crate::watchdraw::stale_level() > 0 {
            crate::watchdraw::stale_bound(list, &reads, self.pipeline);
        }
        if watched {
            crate::watchdraw::bound(list, reads, p.name.as_str());
        }
    }

    /// Whether [`State::watch_bound`] is wanted for a draw of `p`: a watched
    /// program's, or any with the stale check (`MUD_STALE_DRAW`). Which.
    #[cfg(feature = "diagnostics")]
    fn watching(p: &HostPipeline) -> Option<bool> {
        let watched = p.any_watched;
        (watched || crate::watchdraw::stale_level() > 0).then_some(watched)
    }

    /// As [`State::prepare_with`], resolving the bound pipeline first.
    fn prepare_with(&mut self, list: &HostList, p: &HostPipeline, indexed: bool, mesh: bool) -> bool {
        // (`MUD_FG_TARGET_PROBE`: the draws into the picture, in order.)
        crate::framegen::target_probe(p, self.targets.first().copied().unwrap_or(0));
        if p.compute || p.mesh != mesh {
            once!(mesh, "a draw or mesh dispatch with another kind of pipeline");
            return false;
        }
        // NVIDIA only (`MUD_NV_LEAVE_OUT`, `crate::nv::leave_out`); and a
        // program walking structures with no replacement, skipped and
        // counted (`crate::rt::bind::skipped`).
        if crate::nv::leave_out::left_out(p) || crate::amdgen::left_out(p) || crate::rt::bind::skipped(p) {
            return false;
        }
        if p.rects && self.topology != RECTANGLES {
            // Its geometry stage would turn each triangle into a rectangle.
            once!("a rectangle pipeline drawn with another topology");
        }
        if !self.bind(list, p, false) {
            return false;
        }
        let mut parts = crate::list::thin::Parts::start();
        #[cfg(feature = "diagnostics")]
        if let Some(watched) = Self::watching(p) {
            self.watch_bound(list, p, false, indexed, watched);
        }
        let l = &list.list;
        // Vertex buffers the input layout reads: unless the host list was
        // given these same ones last, with nothing changed since that the
        // copies found and brought up to date for them depend on
        // ([`memo_on`]).
        let now = MemoStamp::now(list);
        let same = |(slots, vertex, stamp): &(u32, [VertexView; 32], MemoStamp)| {
            *slots == p.slots && *stamp == now && (0..32).all(|s| p.slots & 1 << s == 0 || vertex[s] == self.vertex[s])
        };
        if memo_on() && self.host_vertex.as_ref().is_some_and(same) {
            memo_count(Memo::Vertex, true);
        } else {
            let mut views = [D3D12_VERTEX_BUFFER_VIEW::default(); 32];
            let mut count = 0;
            for (slot, (view, &v)) in views.iter_mut().zip(&self.vertex).enumerate() {
                if p.slots & 1 << slot == 0 {
                    continue;
                }
                count = slot + 1;
                if v.address == 0 || v.size == 0 {
                    continue;
                }
                let Some(shadow) = crate::shadow::find_any(v.address, u64::from(v.size)) else {
                    // (A null view: its vertices read zeros, and the draw
                    // shows nothing. Counted, `nothing_behind_line`.)
                    vertex_left_null(p, v.address);
                    continue;
                };
                shadow.refresh(list, v.address, u64::from(v.size));
                *view = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: shadow.gpu(v.address),
                    SizeInBytes: v.size.min(u32::try_from(shadow.left(v.address)).unwrap_or(u32::MAX)),
                    StrideInBytes: v.stride,
                };
            }
            // SAFETY: an open list; the views name live host buffers.
            unsafe {
                if count > 0 {
                    l.quiet().IASetVertexBuffers(0, Some(&views[..count]));
                }
            }
            self.host_vertex = Some((p.slots, self.vertex, MemoStamp { epoch: list.epoch(), ..now }));
            memo_count(Memo::Vertex, false);
        }
        if indexed {
            let v = self.index;
            if memo_on() && self.host_index == Some((v, now)) {
                memo_count(Memo::Index, true);
            } else {
                let Some(shadow) = crate::shadow::find_any(v.address, u64::from(v.size)) else {
                    return false;
                };
                shadow.refresh(list, v.address, u64::from(v.size));
                let view = D3D12_INDEX_BUFFER_VIEW {
                    BufferLocation: shadow.gpu(v.address),
                    SizeInBytes: v.size.min(u32::try_from(shadow.left(v.address)).unwrap_or(u32::MAX)),
                    Format: DXGI_FORMAT(v.format as i32),
                };
                // SAFETY: an open list; the view names a live host buffer.
                unsafe { l.quiet().IASetIndexBuffer(Some(&view)) };
                self.host_index = Some((v, MemoStamp { epoch: list.epoch(), ..now }));
                memo_count(Memo::Index, false);
            }
        }
        const RENDER_TARGET: u32 = 0x4;
        for &t in &self.targets {
            crate::list::ensure_state(list, t as This, RENDER_TARGET);
        }
        if self.depth != 0 {
            // A view that writes neither plane keeps the texture readable:
            // the depth read state, together with the shader read states
            // if this draw's shaders read the same texture (the write state
            // put it out of the state those views need, and a move to it
            // and back for every such draw). With `MUD_DEPTH_READ_BOTH`
            // so does a pipeline that writes neither depth nor stencil
            // (`State::bind`), and the texture takes both read states
            // whether or not this draw's shaders read it, as shaders then
            // read depth textures (`readable`): the draws that only test it
            // and the passes that read it between two that write it leave
            // it in one state.
            let (tested, read) = TESTED_DEPTH.get();
            let both = READ_BOTH.get();
            let only = self.depth_state == DEPTH_READ || (both && tested == self.depth);
            // A depth texture shaders also write: what they wrote, first
            // (with `both`, a draw that only tests it does not write it).
            list.twin_use(self.depth as This, false, !(both && only));
            let state = depth_target_state(only, read && tested == self.depth, both);
            crate::list::ensure_state(list, self.depth as This, state);
        }
        parts.mark(crate::list::thin::Part::Inputs);
        true
    }

    /// A descriptor a shader reads through a table: its host slot made if
    /// it changed, constant data copied, textures made readable.
    /// What draws and dispatches share: heaps, our root signature, the
    /// pipeline, and per stage the user data, root views and the
    /// descriptors its tables hold.
    /// False if the draw or dispatch must not run: a root SRV it reads
    /// could not be given a view.
    pub(crate) fn bind(&mut self, list: &HostList, p: &HostPipeline, compute: bool) -> bool {
        use crate::list::thin::Part;
        // (`MUD_THIN_PROFILE=1`: where the time goes.)
        let mut parts = crate::list::thin::Parts::start();
        #[cfg(feature = "diagnostics")]
        self.watch_tables.clear();
        // (`MUD_DUMP_TARGETS`: the program whose views are made next, as
        // the writer of the textures they write.)
        #[cfg(feature = "diagnostics")]
        crate::capture::writer_is(|| crate::host::costs::name_of(p));
        // (`MUD_DEFAULT_READERS`: the program whose views are read next.)
        #[cfg(feature = "diagnostics")]
        crate::slotwatch::program_is(|| crate::host::costs::name_of(p));
        // (`MUD_FG_SHADOW_MASK`: whether the views made next are the sun
        // shadow mask's writer's; nothing without the switch.)
        crate::fgshadow::binding(p);
        // (`MUD_FRAMEGEN_UI_LAYER`: whether it is the title's UI composite,
        // whose texture read next is its UI layer.)
        crate::framegen::ui_binding(p);
        // (`MUD_FG_PROGRAM_PROBE`: the textures a named program uses.)
        crate::framegen::probe_binding(p);
        // (`MUD_FRAMEGEN_STENCIL_LOG`: which stencil bits it writes.)
        if p.stencil_writes != 0 && crate::framegen::stencil_log_on() {
            crate::framegen::stencil_noted(p, self.stencil);
        }
        // A pass of ours since the last draw (a depth plane drawn for a
        // copy's use): the title's targets, viewports and the rest again.
        if list.take_title_state_lost() {
            self.replay(list);
        }
        let l = &list.list;
        // Textures picked by index, before anything asks for them.
        self.early_textures(list, p, compute);
        if crate::host::walls_trace() {
            self.walls_census(p, compute);
        }
        parts.mark(Part::EarlyTextures);
        // A list without a view heap: one of the title's for the views the
        // host itself puts into heap slots.
        if self.heaps[0] == 0
            && p.needs_view_heap
            && let Some(heap) = crate::descriptor::lent_heap()
        {
            once!("a dispatch without a view heap that needs one gets the title's");
            self.heaps[0] = heap;
        }
        // Heaps first: a root signature with directly indexed heaps must be
        // set after them, with both a view heap and a sampler heap bound.
        // (`MUD_FALLBACK_HEAPS=1`, codec-d/cool_fox 641835a4: a host
        // heap of one slot for one the title did not set; else only those it
        // set, as before.)
        let fallback = crate::host::fallback_heaps();
        // (What is set here, counted by family of pass while the card is
        // measured: `crate::host::costs::note_bind`.)
        let (mut heaps_set, mut root_set, mut pipeline_set) = (false, false, false);
        if (fallback && !self.host_heaps_set) || self.host_heaps != self.heaps {
            let mut view_heap: Option<ID3D12DescriptorHeap> = None;
            let mut sampler_heap: Option<ID3D12DescriptorHeap> = None;
            for &h in &self.heaps {
                if h == 0 {
                    continue;
                }
                let title_heap = crate::descriptor::heap(h as This);
                if let Some(host_heap) = title_heap.host() {
                    if title_heap.samplers() {
                        sampler_heap = Some(host_heap.heap.clone());
                    } else {
                        view_heap = Some(host_heap.heap.clone());
                    }
                }
            }
            if fallback && view_heap.is_none() {
                view_heap = crate::host::host().and_then(|h| h.fallback_view_heap().cloned());
            }
            if fallback && sampler_heap.is_none() {
                sampler_heap = crate::host::host().and_then(|h| h.fallback_sampler_heap().cloned());
            }
            let mut heaps: Vec<Option<ID3D12DescriptorHeap>> = Vec::with_capacity(2);
            if let Some(h) = view_heap {
                list.keep(&h);
                heaps.push(Some(h));
            }
            if let Some(h) = sampler_heap {
                list.keep(&h);
                heaps.push(Some(h));
            }
            if !heaps.is_empty() {
                // SAFETY: an open list and shader-visible heaps.
                unsafe { l.quiet().SetDescriptorHeaps(&heaps) };
                heaps_set = true;
            }
            self.host_heaps = self.heaps;
            self.host_heaps_set = true;
            self.host_roots = [0; 2];
        }
        // The depth target a draw only tests ([`only_tests`]), for the views
        // of it that the draw's shaders read (`readable`) and for its state
        // (`State::prepare_with`); the switch read once for both.
        let both = crate::live::DEPTH_READ_BOTH.get();
        READ_BOTH.set(both);
        let tested = if only_tests(compute, self.depth_state, both, p.writes_depth) {
            self.depth
        } else {
            0
        };
        TESTED_DEPTH.set((tested, false));
        let root = p.root.as_raw() as usize;
        if self.host_roots[usize::from(compute)] != root {
            // SAFETY: an open list and a live root signature.
            unsafe {
                if compute {
                    l.quiet().SetComputeRootSignature(&p.root);
                } else {
                    l.quiet().SetGraphicsRootSignature(&p.root);
                }
            }
            self.host_roots[usize::from(compute)] = root;
            // A root signature set leaves no root argument set.
            self.host_args[usize::from(compute)].clear();
            root_set = true;
        }
        // By host object: a title pipeline released and another made at its
        // address is another host pipeline (the list keeps the old one).
        if self.host_pipeline != p.pso.as_raw() as usize {
            // SAFETY: an open list and a live pipeline.
            unsafe { l.quiet().SetPipelineState(&p.pso) };
            self.host_pipeline = p.pso.as_raw() as usize;
            // The title may release the pipeline before it submits the list.
            list.bind_pipeline(&p.name, &p.pso, &p.root);
            pipeline_set = true;
        }
        if crate::host::costs::on() {
            // (A bind again after our pass took the state is no command of
            // its own; targets count for draws.)
            let targets = !compute && std::mem::take(&mut self.targets_changed);
            crate::host::costs::note_bind(p, [!self.rebinding, pipeline_set, root_set, heaps_set, targets]);
        }
        parts.mark(Part::Heaps);
        for stage in &p.stages {
            let t = stage.translated();
            STORES.set(t.stores);
            if t.stores && crate::picked::on() && crate::picked::picks(&stage.shader, &t.picks) {
                crate::picked::runs_in(list);
            }
            // (Host ray tracing: whether the tables are a replaced stage's,
            // for the count of where its constants lie.)
            crate::rt::bind::rt_tables(stage.rt.as_ref().is_some_and(|plan| plan.replaced));
            // (Diagnostics, `MUD_BLANK_READS=1`: the program whose table
            // entries are read next.)
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::blank_reads_on() || crate::volwrite::on() || crate::poolread::on() {
                crate::descriptor::host::reading_program(&stage.shader.hash);
            }
            // (Diagnostics, `MUD_ENTRY_WATCH`: the program whose entries are
            // watched.)
            #[cfg(feature = "diagnostics")]
            crate::capture::entry_program(&stage.shader.hash, || stage.shader.program_name(), stage.shader.container());
            let made = self.tables(list, &t.tables, compute);
            crate::rt::bind::rt_tables(false);
            crate::rt::bind::rt_tables_done(list, t.rt.as_ref());
            STORES.set(true);
            parts.mark(Part::Tables);
            // A depth plane this draw reads was drawn just now
            // (`HostList::twin_use`): our pass took the pipeline, root
            // signature, targets and the rest that were set above. The
            // title's again, and bound from the start (the plane is up to
            // date then, and nothing draws it again).
            if list.take_title_state_lost() && !self.rebinding {
                self.replay(list);
                self.rebinding = true;
                let bound = self.bind(list, p, compute);
                self.rebinding = false;
                return bound;
            }
            if made.iter().any(|m| m.1 == u32::MAX) {
                once!("a draw whose descriptor table found no free slots is dropped");
                return false;
            }
            if stage.shader.ambient.is_some() || stage.shader.probe.is_some() {
                self.ambient_tables.clear();
                self.ambient_tables.extend(made.iter().copied());
            }
            #[cfg(feature = "diagnostics")]
            if stage.shader.watched {
                self.watch_tables.retain(|w| !made.iter().any(|m| m.0 == w.0));
                self.watch_tables.extend(made.iter().copied());
            }
            // What the shader stores through root views and raw addresses is
            // copied back into title memory afterwards.
            let writes = (t.stores || !write_skip())
                && !crate::pipeline::builder_quarantined(self.pipeline as This);
            // Title memory by address: what the shader finds it by.
            let memory = if t.host.root_srvs.contains(&mudskipper_shader::emit::SLOT_MEMORY) {
                // Host ray tracing: a program not replaced that reads title
                // memory by address walks structure memory that holds the
                // host's structures, not the console's (named once; dropped
                // with `MUD_RT_SKIP_WALKERS`).
                // (`MUD_RT_WALKER_ROOTS`: what its walk reads first, probed
                // once its pages are made ready below.)
                let mut probe_roots = false;
                if crate::rt::host() && !stage.rt.as_ref().is_some_and(|plan| plan.replaced) {
                    crate::rt::bind::walker(&stage.shader.hash, &stage.shader.program_name());
                    if crate::rt::bind::skip_walkers() {
                        return false;
                    }
                    probe_roots = crate::rt::bind::walker_roots_on();
                }
                // Only through a store by address: what it stores through
                // views is declared with them.
                let use_ = if crate::pipeline::is_builder(self.pipeline as This) || writes && t.stores_by_address {
                    crate::memory::Use::Builds { back: writes }
                } else {
                    crate::memory::Use::Reads
                };
                let Some(ready) = self.memory_ready(list, t, compute, use_) else {
                    once!("a shader that reads title memory by address without a view heap to hold its views: the draw is dropped");
                    return false;
                };
                if probe_roots {
                    self.probe_walker_roots(t, compute, &format!("{} {}", stage.shader.hash, stage.shader.program_name()));
                }
                Some(ready)
            } else {
                None
            };
            parts.mark(Part::Memory);
            if let Some((param, dwords)) = stage.user_data {
                // (A root signature holds 64 dwords.)
                let mut room = [0u32; 64];
                let mut more = Vec::new();
                let values: &mut [u32] = match room.get_mut(..dwords as usize) {
                    Some(values) => values,
                    None => {
                        more.resize(dwords as usize, 0);
                        &mut more
                    }
                };
                for u in &t.host.user_data {
                    if let RootType::Other(kind) = u.root {
                        values[u.index as usize] =
                            self.host_word(compute, kind, u.slot, u.dword, memory.as_ref());
                        continue;
                    }
                    let fresh = made
                        .iter()
                        .find(|m| m.0 == u.slot && u.root == RootType::Table);
                    values[u.index as usize] = match fresh {
                        Some(&(_, offset)) => offset,
                        None => self.user_value(compute, u.slot, u.root, u.dword),
                    };
                }
                #[cfg(feature = "diagnostics")]
                {
                    self.user.clear();
                    self.user.extend_from_slice(values);
                }
                // (Unless the host list holds these values there already.)
                if !self.host_args[usize::from(compute)].holds(param, HostArg::Constants(values)) {
                    // SAFETY: an open list; `values` covers the parameter.
                    unsafe {
                        if compute {
                            l.quiet().SetComputeRoot32BitConstants(param, dwords, values.as_ptr().cast(), 0);
                        } else {
                            l.quiet().SetGraphicsRoot32BitConstants(param, dwords, values.as_ptr().cast(), 0);
                        }
                    }
                }
            }
            parts.mark(Part::UserData);
            // (Host ray tracing's own root views, `stage.rt`, are not in
            // these lists: they are bound after them.)
            for (views, srv) in [(&stage.root_cbvs, false), (&stage.root_srvs, true)] {
                for &(slot, param) in views {
                    if srv && slot == mudskipper_shader::emit::SLOT_MEMORY {
                        // Ours: the directory of title memory by address.
                        // (It lives as long as the process and the list
                        // holds it.)
                        if let Some(m) = &memory {
                            self.set_root_view(list, compute, param, RootKind::Srv, m.directory);
                        }
                        continue;
                    }
                    if srv && slot == mudskipper_shader::emit::SLOT_STRIDES {
                        // Ours, not the title's: the shader picks buffers
                        // from the view heap by an index it computes.
                        match self.heap_buffers(list) {
                            // (The table lives as long as the heap the list
                            // holds.)
                            Some(gpu) => self.set_root_view(list, compute, param, RootKind::Srv, gpu),
                            None => once!("a shader picks buffers from a view heap that is not set"),
                        }
                        continue;
                    }
                    let tabled = srv && crate::pipeline::host::bounded_root_srvs();
                    let Some(&Root::View(address)) = self.roots_ref(compute).get(usize::from(slot))
                    else {
                        once!(slot, "a shader reads a root view the title did not set");
                        // A table left unset is undefined: a null view.
                        if tabled && !self.root_srv_table(list, (None, 0), param, compute, false) {
                            return false;
                        }
                        continue;
                    };
                    // The shader adds the bytes a raw view begins early by.
                    let biased = srv
                        && t.host.user_data.iter().any(|u| {
                            u.slot == slot
                                && u.root == RootType::Other(mudskipper_shader::emit::USER_VIEW_BIAS)
                        });
                    let size = if srv { self.root_size(compute, slot) } else { 0 };
                    if tabled {
                        if !self.root_srv_table(list, (Some(address), size), param, compute, biased) {
                            return false;
                        }
                        continue;
                    }
                    let Some(mut gpu) = self.root_view_ready(list, address, srv, size) else {
                        // (Left as it was: what the draw before bound
                        // there, or nothing. Counted, `nothing_behind_line`.)
                        root_left(p, address);
                        continue;
                    };
                    if biased {
                        gpu -= u64::from(self.host_word(
                            compute,
                            mudskipper_shader::emit::USER_VIEW_BIAS,
                            slot,
                            0,
                            None,
                        ));
                    }
                    // (The address is in live memory.)
                    self.set_root_view(list, compute, param, if srv { RootKind::Srv } else { RootKind::Cbv }, gpu);
                }
            }
            for &(slot, param) in &stage.root_uavs {
                // Ours: where programs note the watched heap indices they
                // make views from (`MUD_INDEX_PROBE`, `crate::indexprobe`).
                if slot == mudskipper_shader::emit::SLOT_PROBE {
                    // (Without the buffer the draw is skipped: a root view
                    // left unset would be written through.)
                    let Some(gpu) = crate::indexprobe::buffer(&stage.shader.hash, || stage.shader.program_name()) else {
                        return false;
                    };
                    self.set_root_view(list, compute, param, RootKind::Uav, gpu);
                    continue;
                }
                if slot == mudskipper_shader::emit::SLOT_FAULTS {
                    // Ours: where shaders note the pages they found empty.
                    // (The buffer lives as long as the process and the list
                    // holds it.)
                    if let Some(m) = &memory {
                        self.set_root_view(list, compute, param, RootKind::Uav, m.faults);
                    }
                    continue;
                }
                let address = match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::View(address)) => Some(address),
                    _ => {
                        once!(slot, "a shader writes through a root view the title did not set");
                        None
                    }
                };
                if !self.root_uav(list, address, param, compute, writes) {
                    return false;
                }
            }
            // Host ray tracing (`MUD_RT_HOST=1`): a replaced stage's own root
            // views, the structures its views name and what it reads beside
            // them (`crate::rt::bind::stage`); the draw is skipped and counted
            // where they cannot be given. (No plan with it off.)
            if let Some(plan) = stage.rt.as_ref().filter(|plan| plan.replaced) {
                let heap = self
                    .heaps
                    .iter()
                    .filter(|&&h| h != 0)
                    .map(|&h| crate::descriptor::heap(h as This))
                    .find(|h| !h.samplers())
                    .and_then(|h| h.host());
                let view = |slot: u8, dword: u32| self.view_address(compute, slot, dword);
                let Some(views) = crate::rt::bind::stage(list, plan, &stage.shader.hash, heap, &view) else {
                    return false;
                };
                // (`MUD_RT_HEAP_FRESH`: the heap's buffers brought up to
                // date on this list too, not only on the frame's first.)
                if crate::rt::bind::heap_fresh() {
                    self.heap_pass_for_rt(list);
                }
                for (param, uav, gpu) in views {
                    // (The list holds what each names until it is reset.)
                    self.set_root_view(list, compute, param, if uav { RootKind::Uav } else { RootKind::Srv }, gpu);
                }
            }
            parts.mark(Part::RootViews);
        }
        // Depth textures it writes through unordered access: their colour
        // twins hold what they lack from here on.
        list.twins_written();
        true
    }

    /// Binds a root UAV: a raw unordered access view of the title buffer's
    /// host copy from `address` on, as a one-view table (a null view
    /// without an address, without a host copy shaders can write, or at an
    /// address not on 16 bytes), or as a root descriptor with
    /// `MUD_ROOT_SRV_DIRECT=1` (the dispatch is dropped then if there
    /// is nothing to bind). With `writes`, what the shader stored is copied
    /// back into title memory when the list has run. False if the draw
    /// must be dropped.
    /// shortcut: a root view has no size: the view, the refresh and the
    /// copy back cover all that is left of the title's buffer
    /// (`MUD_ROOT_UAV_MB` sets a limit for all three).
    fn root_uav(
        &mut self,
        list: &HostList,
        address: Option<u64>,
        param: u32,
        compute: bool,
        writes: bool,
    ) -> bool {
        const UNORDERED: i32 = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
        static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let limit = *LIMIT.get_or_init(|| {
            std::env::var("MUD_ROOT_UAV_MB")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .map_or(u64::MAX, |mb| mb << 20)
        });
        let find = |a: u64| {
            let s = crate::shadow::find(a, 1)?;
            // SAFETY: a live buffer.
            let flags = unsafe { s.buffer.GetDesc() }.Flags;
            if flags.0 & UNORDERED == 0 {
                once!("a root UAV of a buffer whose host copy shaders cannot write");
                return None;
            }
            Some(s)
        };
        let ready = |a: u64, s: &std::sync::Arc<crate::shadow::Shadow>| {
            let len = s.left(a).min(limit);
            s.refresh(list, a, len);
            #[cfg(feature = "diagnostics")]
            crate::volwrite::root_uav(a, len, writes);
            if writes {
                #[cfg(feature = "diagnostics")]
                crate::host::wide_write(a, len, self.pipeline);
                s.gpu_writes(list, a, len);
            }
        };
        if !crate::pipeline::host::bounded_root_srvs() {
            let Some((a, s)) = address.and_then(|a| Some((a, find(a)?))) else {
                once!("a root UAV with nothing to bind: the draw is dropped");
                return false;
            };
            ready(a, &s);
            // From the 16 bytes below: the shader adds the rest.
            let gpu = s.gpu(a) - (s.offset(a) & 15);
            // (The address is in a live buffer.)
            self.set_root_view(list, compute, param, RootKind::Uav, gpu);
            return true;
        }
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("a root UAV without a bound view heap: the draw is dropped");
            return false;
        };
        let key = (std::ptr::from_ref(heap) as usize, address.unwrap_or(0));
        let (index, shadow) = match self.root_uav_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| find(a).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    return false;
                };
                self.dynamic.push((key.0, index, 1));
                if let Some((a, s)) = &shadow {
                    let offset = s.offset(*a);
                    // Raw views start on 16 bytes: from the 16 bytes
                    // below, and the shader adds the rest to its offsets
                    // (`mudskipper_shader::emit::USER_VIEW_BIAS`). (An address
                    // not on 16 bytes got a null view at first: the
                    // builder's counters are at such addresses.)
                    let bias = offset & 15;
                    host.raw_uav_at(index, &s.buffer, offset - bias, s.left(*a).min(limit) + bias);
                }
                if shadow.is_none() {
                    host.null_raw_uav_at(index);
                }
                self.root_uav_slots
                    .insert(key, (index, shadow.as_ref().map(|(_, s)| s.clone())));
                (index, shadow)
            }
        };
        if let Some((a, s)) = &shadow {
            ready(*a, s);
        }
        let handle = host.gpu_handle(index);
        // (The slot is in the bound view heap.)
        self.set_root_view(list, compute, param, RootKind::Table, handle.ptr);
        true
    }

    /// Binds a root SRV as a one-view table
    /// ([`crate::pipeline::host::bounded_root_srvs`]): a raw view of the
    /// title buffer's host copy from `address` to the copy's end, or a null
    /// view (no address, no host copy, or an address not on 16 bytes). One
    /// dynamic slot per address per list, given back with the list's
    /// others. False if no slot could be had or no view heap is bound.
    fn root_srv_table(
        &mut self,
        list: &HostList,
        (address, size): (Option<u64>, u64),
        param: u32,
        compute: bool,
        biased: bool,
    ) -> bool {
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("a root SRV without a bound view heap: the draw is dropped");
            return false;
        };
        // A view that begins early is another view than one that does not
        // (title addresses stay below bit 63).
        let key = (
            std::ptr::from_ref(heap) as usize,
            address.unwrap_or(0) | u64::from(biased) << 63,
        );
        let (index, shadow) = match self.root_srv_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| crate::shadow::find(a, 1).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    return false;
                };
                self.dynamic.push((key.0, index, 1));
                self.root_srv_slots
                    .insert(key, (index, shadow.as_ref().map(|(_, s)| s.clone())));
                match &shadow {
                    Some((a, s)) => {
                        let offset = s.offset(*a);
                        if biased {
                            // From the 16 bytes below; the shader adds the
                            // rest (`mudskipper_shader::emit::USER_VIEW_BIAS`).
                            let bias = offset & 15;
                            host.raw_at(index, &s.buffer, offset - bias, s.left(*a) + bias);
                        } else if offset.is_multiple_of(16) {
                            host.raw_at(index, &s.buffer, offset, s.left(*a));
                        } else {
                            // Raw views start on 16 bytes; one from the
                            // aligned start would shift every read.
                            once!(
                                address = format_args!("{a:#x}"),
                                "a root SRV not on 16 bytes reads zeros"
                            );
                            host.null_raw_at(index);
                        }
                    }
                    None => host.null_raw_at(index),
                }
                (index, shadow)
            }
        };
        // As for root descriptors (`root_view`): all that is left of the
        // buffer is brought up to date. The first 1 MiB only left what lay
        // past it stale (most mesh vertex streams reach further).
        // (With the engine's size, that many bytes: `crate::rootsize`.)
        if let Some((a, s)) = &shadow {
            s.refresh(list, *a, crate::rootsize::span(size, s.left(*a)));
        }
        let handle = host.gpu_handle(index);
        // (The slot is in the bound view heap.)
        self.set_root_view(list, compute, param, RootKind::Table, handle.ptr);
        true
    }

    /// For a shader that picks buffers from the view heap by an index it
    /// computes (SM 6.6 dynamic resources): the GPU address of the heap's
    /// table of element strides, with every buffer view of the heap given
    /// its host slot and its memory brought up to date when `list` is
    /// submitted. Tables tell us which views a draw reads; nothing tells
    /// us which of the heap's a computed index names, so all of them are
    /// made ready, once per list.
    /// shortcut: the buffers are read, not written: what such a shader
    /// writes through a picked unordered access view stays in the host
    /// copy. A list refreshes them where it first runs such a shader;
    /// title writes recorded later in the same list are not seen.
    ///
    /// With `MUD_FAST_HEAP_TABLES=1` (larp's `LARP_FAST_HEAP_TABLES`, on
    /// there; engine exchange §3.5) the answer is kept for the list, the
    /// heaps and the list's epoch (which a reset and every change to what
    /// draws depend on moves), and given again with no lookup of the heap
    /// and no question to the list.
    fn heap_buffers(&mut self, list: &HostList) -> Option<u64> {
        let fast = fast_heap_tables();
        if fast {
            let (id, heaps, epoch, read) = self.heap_table;
            if read != 0 && id == list.id() && heaps == self.heaps && epoch == list.epoch() {
                return Some(read);
            }
        }
        let read = self.heap_buffers_found(list)?;
        if fast {
            self.heap_table = (list.id(), self.heaps, list.epoch(), read);
        }
        Some(read)
    }

    /// Host ray tracing's replaced stages read the title's buffers through
    /// views they pick from the heap (records, per-instance data, the
    /// bodies' UV buffers), which the heap pass brings up to date once a
    /// frame, on the frame's first list that picks ([`State::heap_buffers`]:
    /// "what the title writes into such buffers between lists of one frame
    /// is seen a frame late"). With `MUD_RT_HEAP_FRESH` (a test,
    /// 2026-12-10): the pass is made again on each list that runs a
    /// replaced stage, once a list, so what the title wrote this frame
    /// before that list's submission is there, as the instances its top
    /// levels are built from are (the title writes its instance list in
    /// another order every frame, run of 12:43).
    fn heap_pass_for_rt(&self, list: &HostList) {
        const ONCE: usize = usize::MAX - 0x5f;
        let Some(heap) = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())
        else {
            return;
        };
        let Some(host) = heap.host() else { return };
        if !list.first_use(ONCE) {
            return;
        }
        crate::rt::bind::heap_fresh_made();
        let frame = crate::frame::current();
        if crate::host::aside::on() {
            let at = std::ptr::from_ref(heap) as usize;
            list.refreshes_coming(at, move || {
                crate::descriptor::with_heap(at, |heap| heap.host().map(|h| heap_buffer_pass(heap, h, frame)))
                    .flatten()
                    .unwrap_or_default()
            });
        } else {
            for (shadow, from, to) in heap_buffer_pass(heap, host, frame) {
                shadow.refresh(list, from, to - from);
            }
        }
    }

    /// [`State::heap_buffers`] looked up.
    fn heap_buffers_found(&self, list: &HostList) -> Option<u64> {
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        let host = heap.host()?;
        let gpu = host.strides_gpu()?;
        // Where shaders read it: the table, or its twin in the card's memory
        // (`MUD_STRIDES_ON_CARD`); the table's own address stays the
        // heap's key below.
        let read = host.strides_read_gpu().unwrap_or(gpu);
        // One key per list, as textures have: no title resource is there.
        // (`MUD_SWEEP_PER_HEAP=1`, codec-d/cool_fox c64fc9b4: one per
        // heap's table of strides, whose GPU address is aligned; tagged so it
        // is not a title resource's.)
        const ONCE: usize = usize::MAX - 0x5e;
        let per_heap = sweep_per_heap();
        if !list.first_use(if per_heap { gpu as usize | 1 } else { ONCE }) {
            return Some(read);
        }
        // The refreshes of the pass go to the first such list submitted in a
        // frame, whichever began it.
        if !per_heap && crate::host::aside::on() && crate::host::aside::sweep_first() {
            list.picks_from(std::ptr::from_ref(heap) as usize);
        }
        // The list may outlive the title's heap object, which owns the table.
        if let Some(buffer) = host.strides_buffer() {
            list.keep(buffer);
        }
        if let Some(buffer) = host.strides_card_buffer() {
            list.keep(buffer);
        }
        // With the texture pass beside the lists: a few of the slots it handed
        // back, in each list that comes here.
        let textures_aside = textures_aside();
        if textures_aside {
            handed_textures(list, heap, host, handed_ms());
        }
        // The pass itself once per frame: per list it ran up to 51 times a
        // frame over 81,000 views and 4,100 host copies, 18 s of every
        // frame (2026-11-24, run 11).
        // shortcut: what the title writes into such buffers between lists
        // of one frame is seen a frame late.
        static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
        let frame = crate::frame::current();
        let last = if per_heap { &host.buffer_frame } else { &FRAME };
        if last.swap(frame, Ordering::Relaxed) == frame {
            return Some(read);
        }
        // (No prewarming from now on: [`heap_prewarm`].)
        HEAP_PASSED.store(true, Ordering::Release);
        // (The world's first frame: [`world_begun`].)
        let _ = WORLD_AT.compare_exchange(0, crate::host::now_ms().max(1), Ordering::Relaxed, Ordering::Relaxed);
        let started = std::time::Instant::now();
        let mut stage = crate::timeline::span("the heap pass: begun, or done here");
        if crate::host::aside::on() {
            let at = std::ptr::from_ref(heap) as usize;
            list.refreshes_coming(at, move || {
                crate::descriptor::with_heap(at, |heap| {
                    // The list retains the original stride buffer. A newly
                    // allocated heap at the same CPU address has another one.
                    heap.host()
                        .filter(|h| !per_heap || h.strides_gpu() == Some(gpu))
                        .map(|h| heap_buffer_pass(heap, h, frame))
                })
                    .flatten()
                    .unwrap_or_default()
            });
        } else {
            for (shadow, from, to) in heap_buffer_pass(heap, host, frame) {
                shadow.refresh(list, from, to - from);
            }
        }
        #[cfg(feature = "diagnostics")]
        let refreshed = std::time::Instant::now();
        stage.next("the heap pass: textures");
        // Beside the lists: asked for, and this list goes on.
        if !(textures_aside && crate::host::aside::texture_pass(std::ptr::from_ref(heap) as usize)) {
            self.heap_textures(list, heap, host);
        }
        stage.end();
        #[cfg(feature = "diagnostics")]
        HEAP_SPLIT[2].fetch_add(refreshed.elapsed().as_nanos() as u64, Ordering::Relaxed);
        HEAP_BUFFER_PASSES.fetch_add(1, Ordering::Relaxed);
        HEAP_BUFFER_MICROS.fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        Some(read)
    }

    /// Runs the pass that uploads textures picked by index
    /// ([`State::heap_textures`]) where nothing has asked for it yet
    /// ([`early_budgets`]): once a frame for a few milliseconds, at the
    /// frame's first draw with a view heap set, and with a larger budget
    /// of its own before every draw whose pixel shader is one of the
    /// title's bake programs. The uploads are recorded into `list` ahead
    /// of the draw being bound, as the world's pass records them.
    fn early_textures(&self, list: &HostList, p: &HostPipeline, compute: bool) {
        let (early_ms, bake_ms) = early_budgets();
        if compute || (early_ms == 0 && bake_ms == 0) {
            return;
        }
        // (A bake by `BAKE_MORE_SHADERS` alone: counted, and a bake with the
        // F1 test switch on.)
        let more = p.is_bake_more && !p.is_bake;
        let more_on = more && crate::live::BAKE_MORE.get();
        if more {
            BAKE_MORE_SO_FAR[0].fetch_add(1, Ordering::Relaxed);
        }
        let bake = bake_ms > 0 && (p.is_bake || more_on);
        static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
        // The milliseconds this frame's bake draws have taken so far: a
        // frame has several, and together they get `bake_ms`.
        static BAKED_MS: AtomicU64 = AtomicU64::new(0);
        let frame = crate::frame::current();
        // Looked at before it is written: every graphics draw of all the
        // list threads passes here, and a swap writes the line each time.
        let first = FRAME.load(Ordering::Relaxed) != frame && FRAME.swap(frame, Ordering::Relaxed) != frame;
        if first {
            BAKED_MS.store(0, Ordering::Relaxed);
        }
        let left = bake_ms.saturating_sub(BAKED_MS.load(Ordering::Relaxed));
        let budget = if bake && left > 0 {
            // What a bake may read must be there now: up to 2 GiB.
            (left, 2 << 30)
        } else if first && early_ms > 0 {
            (early_ms, 64 << 20)
        } else {
            return;
        };
        let Some(heap) = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())
        else {
            return;
        };
        let Some(host) = heap.host() else {
            return;
        };
        let bake = bake && left > 0;
        let aside = textures_aside();
        // What it samples, if that can be told. (The frame's first draw stands
        // for the whole pass of the frame: with no thread beside the lists to
        // ask for it, this one does it.)
        let picks = match bake && bake_exact() && (aside || !first) {
            true => self.bake_picks(p, host.count()),
            false => crate::bake::Picks::All,
        };
        let alone = matches!(picks, crate::bake::Picks::These(..));
        if bake && !alone && !first && bake_exact() {
            let (writes, noted) = host.texture_news();
            if !noted && BAKE_SERVED.load(Ordering::Relaxed) == writes + 1 {
                return;
            }
        }
        let n = EARLY_TEXTURE_PASSES[usize::from(bake)].fetch_add(1, Ordering::Relaxed) + 1;
        if bake && n.is_power_of_two() {
            let [slots, due, ..] = HEAP_TEXTURES_QUEUE.each_ref().map(|c| c.load(Ordering::Relaxed));
            tracing::info!(
                frame,
                bakes = n,
                queued_at_the_last_pass = slots,
                due_at_the_last_pass = due,
                uploaded_so_far = HEAP_TEXTURES.load(Ordering::Relaxed),
                "a draw of the title's decoration bake: textures picked by index are uploaded first (MUD_BAKE_TEXTURES_MS=0: not)"
            );
        }
        let began = std::time::Instant::now();
        if aside && !bake {
            // The frame's first draw: the pass beside the lists is asked for
            // (no list waits for it), and this list takes on a few of the
            // slots it handed back.
            handed_textures(list, heap, host, early_ms.min(handed_ms()));
            if crate::host::aside::texture_pass(std::ptr::from_ref(heap) as usize) {
                return;
            }
        }
        // A bake samples what it picks now: the pass beside the lists ends
        // its piece and waits until this one is done, the uploads ahead on
        // their way land (within the bake's time) and their slots show them,
        // and this pass serves the rest, its uploads in this list.
        let held = (aside && bake).then(|| {
            let held = crate::host::aside::texture_pass_here();
            let until = began + std::time::Duration::from_millis(budget.0);
            let landed = crate::texture::ahead::wait_idle(until);
            host.texture_slots_flip();
            if !landed {
                once!("a draw of the title's decoration bake went on before every upload ahead had landed");
            }
            held
        });
        // (What the waiting took is the bake's too.)
        let budget = if aside && bake {
            (budget.0.saturating_sub(began.elapsed().as_millis() as u64).max(1), budget.1)
        } else {
            budget
        };
        let read = match picks {
            crate::bake::Picks::These(slots, read) => {
                PASS_SLOTS.set(Some(slots));
                Some(read)
            }
            crate::bake::Picks::Watch(read) => Some(read),
            crate::bake::Picks::All => None,
        };
        if let Some(read) = read {
            list.defer_host(move || crate::bake::submitted(&read));
        }
        PASS_BUDGET.set(Some((budget.0, budget.1, bake)));
        crate::texture::BAKING.set(bake && bake_exact());
        self.heap_textures(list, heap, host);
        crate::texture::BAKING.set(false);
        PASS_BUDGET.set(None);
        PASS_SLOTS.set(None);
        if bake {
            BAKED_MS.fetch_add(began.elapsed().as_millis() as u64, Ordering::Relaxed);
            crate::bake::took(alone, began.elapsed());
            if more_on {
                BAKE_MORE_SO_FAR[1].fetch_add(1, Ordering::Relaxed);
                BAKE_MORE_SO_FAR[2].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
            }
        }
        drop(held);
        if alone && first {
            crate::host::aside::texture_pass(std::ptr::from_ref(heap) as usize);
        }
    }

    /// The slots a draw of the decoration bake samples, of a heap of `count`
    /// (`crate::bake`): from the constant buffer and the decorations its pixel
    /// shader reads through tables.
    fn bake_picks(&self, p: &HostPipeline, count: u32) -> crate::bake::Picks {
        let range = |t: &crate::pipeline::Translated, kind: ResourceType, stride: u32| {
            let mut of = t.used.iter().filter(|u| u.kind == kind && u.root == RootType::Table && u.stride == stride);
            let u = of.next().filter(|_| of.next().is_none())?;
            let Some(Root::Table(table)) = self.roots_ref(false).get(usize::from(u.slot)) else {
                return None;
            };
            match crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4)? {
                View::Constant(address, size) if kind == ResourceType::Cbv => Some((address, u64::from(size))),
                view if kind == ResourceType::Srv => crate::descriptor::host::buffer_range(&view),
                _ => None,
            }
        };
        let stage = p.stages.iter().find(|s| BAKE_PIXEL_SHADERS.contains(&s.shader.hash.as_str()));
        let of = stage.map(|stage| {
            let t = stage.translated();
            (range(t, ResourceType::Cbv, 0), range(t, ResourceType::Srv, crate::bake::RECORD))
        });
        let (constants, records) = of.unwrap_or_default();
        crate::bake::picks(constants, records, count)
    }

    /// The queue's side of the card accounting line
    /// (`crate::resource::card_accounting`, which says what the line
    /// holds): the slots that are due, by what their texture has on the
    /// card. Off unless `MUD_CARD_ACCOUNTING=1`; then at the first pass
    /// that finds the card without room, and every five seconds after it.
    /// Nothing is made, uploaded or counted as used here. For 18,000 due
    /// slots: 18,000 looks at a title slot and at the texture it views, a
    /// lock each, some milliseconds of the thread that records the frame.
    fn card_accounting(
        heap: &crate::descriptor::Heap,
        host: &crate::descriptor::host::HostHeap,
        frame: u64,
        room: bool,
    ) {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ON.get_or_init(|| std::env::var_os("MUD_CARD_ACCOUNTING").is_some_and(|v| v == "1")) {
            return;
        }
        // When the next line is due (0: none yet, the card has had room).
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let now = crate::host::now_ms().max(1);
        let next = NEXT.load(Ordering::Relaxed);
        // (With levels on demand the card may never be without room: the
        // lines then start with the first texture made that way.)
        let by_level = crate::tiles::STATS[4].load(Ordering::Relaxed) > 0;
        let due_now = if next == 0 { !room || by_level } else { now >= next };
        if !due_now || NEXT.compare_exchange(next, now + 5000, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return;
        }
        // Due slots; of them uploaded before; of them viewing nothing the
        // title fills; and the textures (each once) whose host copy is
        // alive, with their bytes on the card.
        let mut due = [0u64; 5];
        // Textures (each once) that never had a host copy, and ones whose
        // host copy was let go: where their memory is, and its bytes.
        let (mut never, mut gone) = (Vec::new(), Vec::new());
        let mut seen = std::collections::BTreeSet::new();
        for (index, uploaded) in host.texture_slots_all_due(frame) {
            due[0] += 1;
            due[1] += u64::from(uploaded);
            let state = match heap.handle(index).and_then(crate::descriptor::view) {
                Some(View::Placed(false, resource, desc)) if resource[0] != 1 => {
                    let address = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                    match crate::resource::placed_known(address, &resource) {
                        Some(texture) => crate::resource::copy_state(texture),
                        // No title texture was made for it: the pass never
                        // got as far as making one.
                        None => Some((0, crate::resource::placed_bytes(&resource).unwrap_or(0), address)),
                    }
                }
                Some(View::Shader(object, _)) if crate::resource::title_fills(object as This) => {
                    crate::resource::copy_state(object as This)
                }
                _ => None,
            };
            let Some((state, bytes, memory)) = state else {
                due[2] += 1;
                continue;
            };
            if !seen.insert(memory) {
                continue;
            }
            match state {
                2 => {
                    due[3] += 1;
                    due[4] += bytes;
                }
                1 => gone.push((memory, bytes)),
                _ => never.push((memory, bytes)),
            }
        }
        crate::resource::card_accounting(room, due, never, gone);
    }

    /// The texture side of [`State::heap_buffers`]: textures the title fills
    /// itself (streamed pages, layout-library copies) whose views sit in the
    /// view heap are created (placed textures have no host texture until
    /// something reads them) and uploaded, as a table read would do, for
    /// shaders that pick them by a computed index. Within a budget of bytes
    /// per frame and in all; the rest waits for later lists and frames.
    /// The most recently written slots first (`TextureQueue::due`); slots
    /// draws read through tables are not in the queue.
    /// shortcut: uploaded once, and again only when the title rewrites the
    /// slot. A placed texture not all mapped yet is uploaded with what is
    /// there and looked at again (1, 2, 4, ... frames later, at most about
    /// a second): uploaded again when more of it is mapped. Pages mapped
    /// in place of others, and contents changed with no descriptor write,
    /// are missed (hook the page-mapping events for those).
    /// `MUD_HEAP_TEXTURES=0` turns it off.
    /// The whole pass, here and now, its uploads recorded into `list`.
    fn heap_textures(
        &self,
        list: &HostList,
        heap: &crate::descriptor::Heap,
        host: &crate::descriptor::host::HostHeap,
    ) {
        let began = std::time::Instant::now();
        Self::texture_pass(Some(list), heap, host, How::Whole);
        TEXTURE_PASS_NS[1].fetch_add(began.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }

    /// [`State::heap_textures`], as `how` says: the whole pass with a list;
    /// a piece of it on the thread beside the lists, without one (slots
    /// that need a list are handed back to the lists, `HostHeap::handed`);
    /// or the slots handed back, with a list.
    fn texture_pass(
        list: Option<&HostList>,
        heap: &crate::descriptor::Heap,
        host: &crate::descriptor::host::HostHeap,
        how: How,
    ) -> End {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ON.get_or_init(|| std::env::var_os("MUD_HEAP_TEXTURES").is_none_or(|v| v != "0")) {
            return End::Done;
        }
        // (A slot it holds back is due from the next frame again, not to each
        // piece: `MUD_SHOW_FILLED_ONLY`.)
        let _in_pass = crate::descriptor::host::InPass::mark();
        // (The queue's own steps once a pass: not again for each piece of
        // one beside the lists, nor for the slots handed back.)
        let first_piece = match how {
            How::Whole => true,
            How::Aside { first, .. } => first,
            How::Handed { .. } => false,
        };
        let aside = matches!(how, How::Aside { .. });
        let handed_back = matches!(how, How::Handed { .. });
        let memory = crate::host::host().and_then(|h| h.video_memory());
        // The bytes a frame ([`stage_mb`]: 96 MiB, `auto` by the card's
        // memory, or as many as asked).
        let (asked, asked_explicit) = stage_mb();
        let per_frame = match asked {
            Some(mb) => mb << 20,
            None => {
                let base = staging_budget_per_frame(memory.map(|[budget, ..]| budget));
                // (`MUD_RESIDENCY=1` with 32 GiB of RAM or less: 128 MiB.)
                if crate::residency::limited_host_ram() { base.min(128 << 20) } else { base }
            }
        };
        static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
        static SPENT: AtomicU64 = AtomicU64::new(0);
        let frame = crate::frame::current();
        if FRAME.swap(frame, Ordering::Relaxed) != frame {
            SPENT.store(0, Ordering::Relaxed);
        }
        // No more of them are made while the card has no room
        // (`resource::room`): by what is alive now, not by what was ever
        // staged (4 GB in all, after which later textures stayed empty for
        // the run). The ones nothing names any more are let go, which
        // makes room again: so the slots are still looked at (the pass
        // returned here, and a slot whose texture had been streamed out
        // kept its host copy for as long as the card was full).
        let mut room = crate::resource::room(memory);
        // Bytes uploaded by this pass since the card was last asked
        // whether it has room: asked again every 32 MiB (a pass may upload
        // 192 MB and more, and one asking a pass let the queue run some
        // 400 MB past its line while the world loaded: run 193).
        let mut since_asked = 0u64;
        if !room {
            HEAP_TEXTURES_FULL.fetch_add(1, Ordering::Relaxed);
            once!("textures picked by index: the card has no room for more; they wait");
        }
        let mut refused = 0;
        // Bytes of copies made small on a full card by this pass.
        let mut small_spent = 0u64;
        if first_piece {
            // Room again: the slots held back while the card was full are due
            // now (`full_card_pass`), and the textures made small then are
            // made again with their levels (`regrow_small`).
            if room {
                host.texture_slots_room(frame);
                regrow_small(memory);
            }
            // Slots whose texture's memory the runtime mapped, unmapped or
            // wrote since the last pass are due again.
            host.texture_slots_remapped(frame);
            // And those whose memory a write or the cleaner's hashing found
            // changed (`MUD_TEX_CLEANER`, 2026-12-13): their look due now.
            if crate::texclean::on() {
                host.texture_slots_cleaned(heap, frame, (RECHECK_FRAMES.len() - 1) as u8);
            }
            // And those whose memory the title wrote since their upload, as
            // the write journal tells (`MUD_PICKED_JOURNAL`).
            if picked_journal() {
                picked_journal_look(heap, host, frame);
            }
            host.texture_slots_short(frame);
            // The slots of textures whose first level with memory (levels on
            // demand), or whose host copy for one with more levels, changed since
            // the last pass are made again from it; those whose new view's upload
            // has run are made from that.
            host.texture_views_remade();
            host.texture_slots_flip();
            // And with room, the textures whose upload left a held level
            // without the card's memory are uploaded again.
            if room {
                host.texture_slots_waiting(frame);
            }
        }
        let baking = crate::texture::BAKING.get();
        // A bake whose textures are known: those of them that are due, or
        // would be looked at within the frames a bake looks ahead.
        let picked = if baking { PASS_SLOTS.take() } else { None };
        let of_a_bake = picked.is_some();
        // A piece beside the lists over the slots the title wrote just now
        // (`MUD_WRITTEN_LAND_US`): those alone, due now.
        let written = if aside { WRITTEN_PIECE.take() } else { None };
        let of_written = written.is_some();
        // (Of such a piece, what it found of each slot, for the count of
        // those that did not show their texture in time.)
        use crate::texture::ahead::Why;
        let own = std::ptr::from_ref(host) as usize;
        let found = |index: u32, why: Why| {
            if of_written {
                crate::texture::ahead::written_why(own, index, Some(why));
            }
        };
        // Slots handed back to the lists by the pass beside them, each with
        // what that pass found of it (`HostHeap::handed`).
        let mut handed: Vec<(u32, crate::host::aside::HandedSlot)> = Vec::new();
        let (mut due, on_time) = if let Some(slots) = picked {
            (host.texture_slots_due_of(&slots, frame + BAKE_AHEAD[0]), 0)
        } else if let Some(slots) = written {
            use crate::texture::ahead::written_why;
            let mut due = host.texture_slots_due_of(&slots, frame);
            // (As below: not those handed back to the lists.)
            let mut with_lists = std::collections::HashSet::new();
            {
                let handed = host.handed.lock().unwrap_or_else(|e| e.into_inner());
                if handed.len() > 0 {
                    due.retain(|&(index, write)| {
                        let mine = !handed.holds(index, write);
                        if !mine {
                            with_lists.insert(index);
                        }
                        mine
                    });
                }
            }
            // What was found of each before is forgotten; those not due are
            // so, those handed back already are the lists'.
            let due_now: std::collections::HashSet<u32> = due.iter().map(|&(index, _)| index).collect();
            for &index in &slots {
                let why = if due_now.contains(&index) {
                    None
                } else if with_lists.contains(&index) {
                    Some(Why::Handed)
                } else {
                    Some(Why::NotDue)
                };
                written_why(own, index, why);
            }
            // (`MUD_WRITTEN_SMALL_FIRST`: the most slots in the piece's time.)
            if written_small_first() {
                smallest_first(&mut due, |index| match heap.handle(index).and_then(crate::descriptor::view) {
                    Some(View::Placed(false, resource, desc)) => {
                        let bytes = crate::resource::placed_bytes_from(&resource, crate::resource::first_mip(&desc))?;
                        Some((bytes, u64::from(desc[10]) | u64::from(desc[11]) << 32))
                    }
                    _ => None,
                });
            }
            // (`MUD_REWRITES_FIRST`: those gray where a texture was first.)
            if rewrites_first() {
                host.rewrites_first(&mut due);
            }
            (due, 0)
        } else if let How::Handed { .. } = how {
            handed = host.handed.lock().unwrap_or_else(|e| e.into_inner()).take(256);
            // (Served since by another pass, or written again: what the
            // queue holds now is the pass's.)
            let (now, gone): (Vec<_>, Vec<_>) =
                handed.into_iter().partition(|&(index, slot)| host.texture_slot_due_as(index, slot.write, frame));
            handed = now;
            host.handed.lock().unwrap_or_else(|e| e.into_inner()).release(&gone);
            let due: Vec<(u32, u64)> = handed.iter().map(|&(index, slot)| (index, slot.write)).collect();
            (due, HEAP_TEXTURES_QUEUE[1].load(Ordering::Relaxed) as usize)
        } else {
            let (mut due, census) = host.texture_slots_due(frame, if baking { 1 << 16 } else { 4096 });
            // (Those that are due later after all that are due.)
            let on_time = due.len();
            if aside {
                // Not those handed back to the lists and waiting there.
                let handed = host.handed.lock().unwrap_or_else(|e| e.into_inner());
                if handed.len() > 0 {
                    due.retain(|&(index, write)| !handed.holds(index, write));
                }
            }
            HEAP_TEXTURES_WAITING.store(census[0], Ordering::Relaxed);
            for (count, now) in HEAP_TEXTURES_QUEUE.iter().zip(census) {
                count.store(now, Ordering::Relaxed);
            }
            (due, on_time)
        };
        if baking && !of_a_bake && !of_written {
            let known: std::collections::HashSet<u32> = due.iter().map(|&(index, _)| index).collect();
            static AHEAD: AtomicU64 = AtomicU64::new(u64::MAX);
            let again = AHEAD.swap(frame, Ordering::Relaxed) == frame;
            let (ahead, _) = host.texture_slots_due(frame + BAKE_AHEAD[usize::from(again)], 1 << 16);
            due.extend(ahead.into_iter().filter(|(index, _)| !known.contains(index)));
        }
        // Where the card's memory is, and what the due slots would need
        // (`MUD_CARD_ACCOUNTING=1`; a line when the card first has no
        // room, and every five seconds after it).
        if first_piece {
            Self::card_accounting(heap, host, frame, room);
        }
        // The frames in about four seconds, between 16 and 256: how long a
        // slot with nothing to upload waits at most for its next look. In
        // frames alone it was 120: four minutes at the opening cutscene's
        // half a frame per second, while the title streams by the clock.
        // (About a second before the runtime told of the memory it maps:
        // the looks are now only for what that does not tell.)
        static PASSED: AtomicU64 = AtomicU64::new(0);
        // (What the last pass found, for the pieces of a pass after its first
        // and the slots handed back: their `took` would be a piece's.)
        static MOST: AtomicU64 = AtomicU64::new(16);
        let now = crate::host::now_ms();
        let most = if first_piece {
            let took = now.saturating_sub(PASSED.swap(now, Ordering::Relaxed)).max(1);
            // (`took` is since the last pass, of any heap and list: several a
            // frame, so this was often 256 frames, 13-18 s at 14-20 frames a
            // second; `MUD_TEXTURE_LOOK_MS` counts by the frame's time.)
            let most = match look_ms() {
                Some(ms) => (ms / frame_ms(frame, now)).clamp(1, 256),
                None => (4000 / took).clamp(16, 256),
            };
            MOST.store(most, Ordering::Relaxed);
            most
        } else {
            MOST.load(Ordering::Relaxed)
        };
        // What a table entry of a texture a shader samples says.
        let sampled = UsedResource {
            kind: ResourceType::Srv,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 8,
            user_data: 0,
            slot: 0,
        };
        // Also within a time per pass: the pass runs on a thread that
        // records the frame, and making and staging 192 MB of textures took
        // 1.6-2.2 s of each of the world's first twenty frames (run 20).
        // The rest waits for the next frames, as it does past the bytes.
        // ([`stage_ms`].)
        let span = std::time::Duration::from_millis(stage_ms());
        // A backlog (a scene's first minutes: 22,000 slots due, 2-3 minutes of black
        // surfaces at 192 MB a frame) gets three times the bytes and the time until it
        // drains, with [`stage_catchup`] (off by default since 2026-12-10).
        let (per_frame, span) = if stage_catchup() && on_time >= 1024 { (per_frame * 3, span * 3) } else { (per_frame, span) };
        // (`MUD_STAGE_ADAPT`: more of both while a backlog stands and the
        // frames hold their pace, less while a burst lengthens them; not on
        // top of the catch-up's three times.)
        let (per_frame, span) = if stage_adapt() && !(stage_catchup() && on_time >= 1024) {
            let (fast, slow) = pace(frame, now);
            let (us, bytes, stage) = adapt_stage(span.as_micros() as u64, per_frame, on_time, fast, slow, of_written);
            if first_piece {
                stage_chosen(stage, us);
            }
            (bytes, std::time::Duration::from_micros(us))
        } else {
            (per_frame, span)
        };
        // A run made early (`State::early_textures`) has a budget of its
        // own: its bytes on top of what the frame has spent so far.
        // (Not `most`: that is the longest wait between looks, used below.)
        let (span, bytes_at_most) = match PASS_BUDGET.get() {
            Some((ms, bytes, _)) => {
                (std::time::Duration::from_millis(ms), SPENT.load(Ordering::Relaxed).saturating_add(bytes))
            }
            None => (span, per_frame),
        };
        // (`MUD_RESIDENCY=1`, codec-d/cool_fox: the frame's ceiling while
        // the system is short of memory, after the catch-up and early budgets;
        // not for a bake, which samples its textures at once.)
        let required = PASS_BUDGET.get().is_some_and(|(_, _, bake)| bake);
        let bytes_at_most = if required || asked_explicit {
            bytes_at_most
        } else {
            crate::residency::prefetch_limit(
                bytes_at_most,
                crate::residency::pressured(),
                crate::residency::critical_commit(),
                crate::residency::limited_host_ram(),
                crate::texture::live_staging_bytes(),
            )
        };
        // A pass beside the lists counts its time from its first piece, and
        // ends a piece at its end (or when a list wants to run the pass
        // itself); the slots handed back have a time of their own.
        let (began, until) = match how {
            How::Whole => (std::time::Instant::now(), None),
            How::Aside { began, until, .. } => (began, Some(until)),
            How::Handed { until } => (std::time::Instant::now(), Some(until)),
        };
        if !handed_back {
            BAKE_SERVED.store(0, Ordering::Relaxed);
        }
        let mut served = true;
        let mut end = End::Done;
        // Where in `due` the pass is, for the slots handed back it did not
        // get to.
        let mut reached = 0usize;
        // (`MUD_WRITTEN_LAND_US`: a piece beside the lists ends when the title
        // has written slots since, which a submission waits for: the next
        // piece goes over them first. After a millisecond of this one at
        // least, which sorted the queue; with `MUD_WRITTEN_YIELD` after one
        // slot, [`written_yields`].)
        let piece_began = std::time::Instant::now();
        // (`MUD_PICKED_JOURNAL`: a slot uploaded whole is watched in the
        // write journal from the asking numbered before its memory is read.)
        let journal = picked_journal();
        // (`MUD_TEXTURE_TIERS`: background work within a cap of its own a
        // frame.)
        let tiers = texture_tiers();
        // (`MUD_WRITTEN_SPAN_MS`: the piece over slots just written has a time
        // of its own, from its start.)
        let written_span = (of_written && written_span_ms() > 0).then(|| std::time::Duration::from_millis(written_span_ms()));
        let over_time = || match written_span {
            Some(own) => piece_began.elapsed() > own,
            None => began.elapsed() > span,
        };
        // (Of such a piece, its slots in order: those it did not reach are
        // told why, `Why::Spent` or `Why::NotReached`.)
        let order: Vec<u32> = if of_written { due.iter().map(|&(index, _)| index).collect() } else { Vec::new() };
        for (index, write) in due {
            reached += 1;
            // (Diagnostics builds too: the look that finds it changed asks
            // the journal what was written since.)
            let asked_before = if journal || cfg!(feature = "diagnostics") { crate::watch::next_asking() } else { 0 };
            if SPENT.load(Ordering::Relaxed) >= bytes_at_most || over_time() {
                served = false;
                end = End::Budget;
                break;
            }
            if until.is_some_and(|until| std::time::Instant::now() >= until)
                || (aside && crate::host::aside::TEXTURE_PASS_WANTED.load(Ordering::Relaxed) > 0)
                || (aside
                    && !of_written
                    && crate::texture::ahead::written_waits()
                    && written_yields(reached, piece_began.elapsed()))
            {
                served = false;
                end = End::Piece;
                break;
            }
            let handed_slot = handed.get(reached - 1).map(|&(_, slot)| slot);
            // (What is found of it below says more; reached, it is no longer
            // "not reached".)
            found(index, Why::Other);
            // A slot that needs a list, on the thread beside the lists: left to
            // them, the queue as it is ([`crate::host::aside::Handed`]).
            let hand_back = |same: bool, soon: bool| {
                found(index, Why::Handed);
                HANDED_BACK.fetch_add(1, Ordering::Relaxed);
                host.handed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .hand(index, crate::host::aside::HandedSlot { write, same, soon });
            };
            // A placed texture whose memory is not mapped (not streamed in
            // yet, or streamed out again: the heap keeps tens of thousands
            // of such views) gets no host texture; looked at again soon (a
            // title writes a texture's view before its pages are mapped,
            // and the pass runs early in a frame). One of which some is
            // mapped (a texture streaming in: its smaller mips lie at the
            // start of its memory and arrive first) is uploaded with what
            // is there, and again when more is. (It was uploaded again
            // every 120 frames, changed or not; and asked by its first
            // page alone, one whose first page is the one missing counted
            // as not there.)
            // A slot uploaded whole is looked at again a few times
            // (`RECHECK_FRAMES`): the title writes a texture's view, and
            // may fill the texture's memory itself only afterwards, with
            // no descriptor write and nothing from the runtime to tell of
            // it. The host copy then kept what the memory held at the
            // first look for the rest of the run. The look reads 48 KiB;
            // only a changed texture is uploaded again.
            // `MUD_HEAP_RECHECK=0`: uploaded once, as before.
            // One found changed by such a look is looked at in the next frame
            // again: the textures left that change unnoticed are ones the
            // title paints all the time through another view of their pages
            // (all their blocks are shown at other addresses too), and each
            // was shown four frames late, over and over.
            let mut again_in = RECHECK_FRAMES[0];
            // (A slot handed back was looked at by the pass that handed it:
            // found changed, if it was one to look at again.)
            if handed_slot.is_some_and(|slot| slot.soon) {
                again_in = 1;
            }
            if handed_slot.is_none()
                && let Some((at, len, print, looks, uploaded)) = host.texture_slot_checked(index)
            {
                let key = (std::ptr::from_ref(host) as usize, index);
                let unsteady = || {
                    recheck_always() && UNSTEADY.lock().unwrap_or_else(|e| e.into_inner()).contains(&key)
                };
                let past = usize::from(looks) + 1 >= RECHECK_FRAMES.len();
                if past {
                    UNSTEADY_LOOKS[1].fetch_add(1, Ordering::Relaxed);
                }
                if crate::texture::fingerprint(at, len) == print {
                    HEAP_TEXTURES_RECHECKED[0].fetch_add(1, Ordering::Relaxed);
                    match RECHECK_FRAMES.get(usize::from(looks) + 1) {
                        Some(wait) => {
                            host.texture_slot_recheck(index, write, frame + wait, (at, len), print, looks + 1, uploaded)
                        }
                        // One found changed before: looked at again at the
                        // last step, for as long as it stays in the queue.
                        None if unsteady() => {
                            let wait = RECHECK_FRAMES[RECHECK_FRAMES.len() - 1];
                            host.texture_slot_recheck(index, write, frame + wait, (at, len), print, looks, uploaded)
                        }
                        None => host.texture_slot_done(index, write, None),
                    }
                    continue;
                }
                if past {
                    UNSTEADY_LOOKS[2].fetch_add(1, Ordering::Relaxed);
                }
                // (`MUD_ZERO_UPLOADS`: of those uploaded from zeros.)
                zero_changed(key);
                let kept = recheck_always() && {
                    let mut set = UNSTEADY.lock().unwrap_or_else(|e| e.into_inner());
                    let kept = set.changed(key);
                    UNSTEADY_LOOKS[0].store(set.len() as u64, Ordering::Relaxed);
                    kept
                };
                if recheck_soon() {
                    again_in = 1;
                }
                picked_found(true, frame.saturating_sub(uploaded));
                // (`MUD_TEX_CLEANER`: an offence for the cleaner's order, and
                // whether one of its marks made this look.)
                let found_by = crate::texclean::found_changed(key, frame);
                // (2026-12-13: each one found 56 or more frames after its
                // upload, or past the schedule, with its texture's shape:
                // a placed texture's, or a texture object's.)
                // (A look a mark of the cleaner made: said apart, `MARKED FIND`.)
                if found_by.is_some() || late_find::late(looks, frame.saturating_sub(uploaded)).is_some() {
                    let (view, object) = match heap.handle(index).and_then(crate::descriptor::view) {
                        Some(View::Placed(false, resource, _)) => (Some(resource), None),
                        Some(View::Shader(object, _)) => {
                            (None, crate::resource::texture_memory(object as This).map(|(_, d)| d.shape()))
                        }
                        _ => (None, None),
                    };
                    let what = late_find::What { view, object, kept, found_by };
                    late_find::found_changed(index, at, len, looks, frame.saturating_sub(uploaded), &what);
                }
                // What wrote its memory since the upload, of what is noted
                // (diagnostics builds).
                #[cfg(feature = "diagnostics")]
                let (written_by, spanned) = look_sources(host, index, at, len, uploaded, frame);
                let n = HEAP_TEXTURES_RECHECKED[1].fetch_add(1, Ordering::Relaxed);
                if n < 200 || n.is_multiple_of(1000) {
                    // (Diagnostics builds: what wrote it, as frames ago since
                    // the upload; whether a notice reaches its slot; whether
                    // the write journal answers for its memory.)
                    #[cfg(feature = "diagnostics")]
                    {
                        let answers = crate::watch::writes(at as usize, (at + len) as usize, true).is_some();
                        if !answers {
                            LOOK_SOURCES[TITLE_WRITES + 2].fetch_add(1, Ordering::Relaxed);
                        }
                        // Pages the journal saw written since the upload (the
                        // title's own processor writes, which nothing else
                        // tells this pass of).
                        let journal_pages = journal_written_since_upload(host, index, at, len);
                        if journal_pages.is_some_and(|n| n > 0) {
                            LOOK_SOURCES[TITLE_WRITES + 5].fetch_add(1, Ordering::Relaxed);
                        }
                        let named: Vec<String> = written_by
                            .iter()
                            .zip(TITLE_WRITE_NAMES)
                            .filter_map(|(ago, name)| ago.map(|ago| format!("{name} {ago} frames ago")))
                            .collect();
                        tracing::warn!(
                            slot = index,
                            address = format_args!("{at:#x}"),
                            written_since_upload = if named.is_empty() { "nothing noted".to_owned() } else { named.join(", ") },
                            notices_reach_slot = spanned,
                            in_spans = host.texture_slot_in_spans(index, at, len),
                            tabled_lately = host.texture_slot_tabled_lately(index),
                            journal_answers = answers,
                            journal_pages_written_since_upload = ?journal_pages,
                            frames_after_upload = frame.saturating_sub(uploaded),
                            "what wrote a texture picked by index that a look found changed"
                        );
                    }
                    // Whether its pages are the title's at other addresses
                    // too: what is written there is told of there alone.
                    let elsewhere = crate::inplace::shown_elsewhere(at as usize & !0xffff, (at + len) as usize);
                    let first = heap.handle(index).and_then(crate::descriptor::view).map_or(0, |view| match view {
                        View::Placed(false, _, desc) => crate::resource::first_mip(&desc),
                        _ => 0,
                    });
                    // Of its pages, those the runtime's table of streamed pages
                    // shows (MUD_SOFT_PAGES), and how long ago one of them
                    // was last changed there (each change tells this pass).
                    let (table_pages, stamped) = crate::soft::texture_pages(at as usize, len as usize);
                    // Whether the card's shader writes landed in its memory,
                    // and how many frames ago (the runtime gives no notice
                    // of those to this pass).
                    let landed = crate::land::landed_since(at as usize, len as usize);
                    tracing::warn!(
                        shader_writes_landed_frames_ago = ?landed.map(|f| frame.saturating_sub(f)),
                        first_level = first,
                        blocks_shown_elsewhere = elsewhere.len(),
                        table_pages,
                        table_changed_frames_ago = ?stamped.map(|at| frame.saturating_sub(at)),
                        slot = index,
                        address = format_args!("{at:#x}"),
                        bytes = len,
                        frames_after_upload = frame.saturating_sub(uploaded),
                        looks,
                        changed = n + 1,
                        "a texture picked by index was found changed since its upload by a look at its bytes (told by a notice if table_changed_frames_ago is \
                         that small; gone if none of its pages is there): looked at and uploaded again"
                    );
                }
            }
            let mut partly = None;
            let mut there = None;
            if let Some(View::Placed(false, resource, desc)) = heap.handle(index).and_then(crate::descriptor::view) {
                let address = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                let first = crate::resource::first_mip(&desc);
                let len = crate::resource::placed_bytes_from(&resource, first).unwrap_or(1);
                let mapped = crate::texture::mapped_bytes(address as *const u8, len as usize);
                if mapped == 0 {
                    found(index, Why::Away);
                    HEAP_TEXTURES_AWAY.fetch_add(1, Ordering::Relaxed);
                    // (Away as it lies where a texture the host renders to
                    // does, its pages kept reserved?)
                    crate::descriptor::host::target_overlap_at("away", address, len, (resource[8], resource[4], resource[6]));
                    // Streamed out: what the slot showed is let go.
                    host.texture_slot_gone(index);
                    // (`MUD_TEX_CLEANER`: nothing to hash; known again once
                    // uploaded whole.)
                    crate::texclean::forget_slot(own, index);
                    host.texture_slot_later(index, write, frame, most);
                    continue;
                }
                host.texture_slot_here(index);
                there = Some(mapped);
                // Not read while bytes come into it ([`crate::soft::coming_waits`]).
                if crate::soft::coming_waits() && !baking && crate::soft::coming(address as usize, (address + len) as usize) {
                    let since = host.texture_slot_since(index).map_or(0, |(since, ..)| since);
                    if waits_whole(0, len, since, crate::host::now_ms(), 500) {
                        found(index, Why::Partly);
                        crate::soft::COMING_READ[1].fetch_add(1, Ordering::Relaxed);
                        host.texture_slot_later(index, write, frame, 4);
                        continue;
                    }
                }
                // (`MUD_LEVELS_FIRST`: all its levels there now, the copy of
                // the smaller ones alone is made again with them.)
                if mapped >= len && levels_floored() > 0 {
                    lift_floor(&resource, address);
                }
                if mapped < len {
                    // Shown now from the first level that is all there, the
                    // smaller ones; the larger come as their memory does
                    // ([`levels_first`]). Else not shown before all its
                    // levels are there ([`whole_levels_ms`]).
                    let floored = !baking && levels_first() && floor_at(&resource, address, first, len, false);
                    let since = host.texture_slot_since(index).map_or(0, |(since, ..)| since);
                    if !floored && !baking && waits_whole(mapped, len, since, crate::host::now_ms(), whole_levels_ms()) {
                        found(index, Why::Whole);
                        WHOLE_WAITS.fetch_add(1, Ordering::Relaxed);
                        // (Soon again, whatever the looks before.)
                        host.texture_slot_later(index, write, frame, 4);
                        continue;
                    }
                    // A texture with a host copy already ([`partly_remake`]):
                    // not uploaded in part, which wrote zeros into its levels
                    // not there; made again from the first level all there,
                    // or, with none, left as it shows until more is there.
                    let mut remade = false;
                    if !floored && !baking && partly_remake() && has_copy(&resource, address) {
                        if !floor_at(&resource, address, first, len, true) {
                            PARTLY_COUNTS[1].fetch_add(1, Ordering::Relaxed);
                            found(index, Why::Whole);
                            host.texture_slot_later(index, write, frame, 4);
                            continue;
                        }
                        remade = crate::resource::texture_at(address, &resource).is_some_and(crate::resource::want_fewer);
                        PARTLY_COUNTS[if remade { 0 } else { 2 }].fetch_add(1, Ordering::Relaxed);
                    }
                    if !remade && mapped <= host.texture_slot_mapped(index) {
                        found(index, Why::Partly);
                        HEAP_TEXTURES_PARTLY[0].fetch_add(1, Ordering::Relaxed);
                        // Uploaded in part, it shows its small levels: blurred
                        // until the next look finds the rest ([`partly_look_frames`]).
                        let most = match partly_look_frames() {
                            0 => most,
                            frames => most.min(frames),
                        };
                        host.texture_slot_later(index, write, frame, most);
                        continue;
                    }
                    if !crate::texture::committed(address as *const u8, 1) {
                        HEAP_TEXTURES_PARTLY[2].fetch_add(1, Ordering::Relaxed);
                    }
                    partly = Some(mapped);
                }
            }
            // A texture object the host renders to or writes holds the
            // host's own contents: nothing to bring up to date, and this
            // pass is no use of it (its host copy is made when something
            // uses it, and its slots then: `descriptor::make_waiting`).
            if let Some(View::Shader(object, _)) = heap.handle(index).and_then(crate::descriptor::view)
                && crate::resource::buffer_bytes(object as This).is_none()
                && !crate::resource::title_fills(object as This)
            {
                host.texture_slot_done(index, write, None);
                continue;
            }
            // From here on a host texture is made: not without room. The
            // slot stays due.
            // Not so a slot already made from this very view: its host
            // texture exists, and uploading it again takes none of the
            // card's memory. It was refused all the same, so a texture the
            // title filled after its first upload kept its empty host copy
            // from the moment the card reached the line, which is the first
            // world frame in eight launches of nine: the same slots were
            // found changed again at every pass and never uploaded (run
            // 179: 33,000 such findings), and the main character's face
            // had its colour only in the launches that entered the world
            // under the line. `MUD_REUPLOAD_WHEN_FULL=0`: refused, as
            // before.
            //
            // (Nor a slot that holds no texture any more: the title writes
            // its draws' tables by copying records, which are looked at only
            // some frames later, so a slot here may hold a buffer's view by
            // now. With room it leaves the queue below; without, each such
            // slot was held back and counted as a texture the card had no
            // room for, a pass ending at the 1,025th: 65,424 of the 66,878
            // in play-20261128-164643-fast-softpages. `MUD_FULL_KNOWN_COPY`
            // undoes this too.)
            let holds_texture = !full_known_copy()
                || heap
                    .handle(index)
                    .and_then(crate::descriptor::view)
                    .is_none_or(|view| crate::descriptor::host::is_texture_view(&view));
            if !room && holds_texture {
                let has_its_texture = reupload_when_full()
                    && heap.handle(index).is_some_and(|handle| host.texture_slot_made_from(index, handle));
                // Nor one whose new view is of a texture with a host copy
                // that holds what it shows (another slot's, or one the slot
                // showed by another view): making the slot takes none of the
                // card's memory either (`MUD_FULL_KNOWN_COPY=0`: held
                // back as a new one).
                let has_its_texture = has_its_texture
                    || (full_known_copy()
                        && heap.handle(index).and_then(crate::descriptor::view).is_some_and(|view| match view {
                            View::Placed(false, resource, desc) if resource[0] != 1 => {
                                let address = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                                crate::resource::placed_known(address, &resource).is_some_and(|texture| {
                                    crate::resource::copy_covers(texture, crate::resource::first_mip(&desc))
                                })
                            }
                            _ => false,
                        })
                        && {
                            HEAP_TEXTURES_FULL_KNOWN.fetch_add(1, Ordering::Relaxed);
                            true
                        });
                // Nor one the title fills that is small made now, at the
                // levels the card's pressure leaves it (`small_on_full_card`):
                // the right texture at a few levels, not black, nor another.
                let small = !has_its_texture
                    && heap.handle(index).and_then(crate::descriptor::view).is_some_and(|view| {
                        let Some(bytes) = small_on_full_card(&view, memory, small_spent) else {
                            return false;
                        };
                        small_spent += bytes;
                        HEAP_TEXTURES_SMALL[0].fetch_add(1, Ordering::Relaxed);
                        HEAP_TEXTURES_SMALL[1].fetch_add(bytes, Ordering::Relaxed);
                        // Its levels ask the next sweep for room, as a
                        // texture held back does ([`small_asks_room`]).
                        if small_asks_room() {
                            crate::vram::want_room(wanted_bytes(&view).saturating_sub(bytes));
                        }
                        if let View::Placed(false, resource, desc) = &view {
                            let at = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                            let first = crate::resource::first_mip(desc);
                            note_small(at, crate::resource::placed_bytes_from(resource, first).unwrap_or(1));
                        }
                        true
                    });
                if !has_its_texture && !small {
                    found(index, Why::NoRoom);
                    refused += 1;
                    // What it would take is let go of the copies nothing
                    // holds, the least lately used first, at the next
                    // submission (`crate::vram::want_room`); and the slot
                    // shows no other texture meanwhile (the stand-in).
                    if let Some(handle) = heap.handle(index) {
                        if let Some(view) = crate::descriptor::view(handle) {
                            crate::vram::want_room(wanted_bytes(&view));
                        }
                        host.texture_slot_unkeep(index, handle);
                    }
                    if full_card_pass() {
                        // Held back for the frames of about four seconds
                        // (`most`), or until the card has room; the pass
                        // goes on, within a count that bounds one pass.
                        host.texture_slot_held(index, write, frame + most);
                        // (`served` stays as it was: what a bake skips.)
                        if refused > 1024 {
                            end = End::Budget;
                            break;
                        }
                    } else if refused > 256 {
                        end = End::Budget;
                        break;
                    }
                    continue;
                }
                let n = if small { 0 } else { HEAP_TEXTURES_REUPLOADED_FULL.fetch_add(1, Ordering::Relaxed) + 1 };
                if n == 1 || (n > 0 && n.is_multiple_of(500)) {
                    tracing::info!(
                        so_far = n,
                        slot = index,
                        "a texture already on the card is brought up to date although the card has no room for new ones"
                    );
                }
            }
            // (`MUD_RESIDENCY=1`: no new host texture or staging while
            // commit is short; after the unmapped slots above were let go.)
            if !crate::residency::admit_texture_pass(required) {
                served = false;
                end = End::Budget;
                break;
            }
            // A slot that shows the texture by an earlier view of it (one
            // from another level) goes on doing so until the upload of what
            // the new one shows has run.
            let shows_other = !baking
                && crate::resource::held_only()
                && heap.handle(index).is_some_and(|handle| host.texture_slot_shows_other(index, handle));
            // A slot that shows nothing of it yet, or something else, shows it
            // when the upload has run too.
            let late = !shows_other
                && !baking
                && crate::descriptor::host::show_after()
                && heap.handle(index).is_some_and(|handle| !host.texture_slot_made_from(index, handle));
            let view = heap.handle(index).and_then(|handle| {
                if shows_other || late { crate::descriptor::view(handle) } else { host.mirror(index, handle, true) }
            });
            let at_once = || {
                if late && let Some(handle) = heap.handle(index) {
                    let _ = host.mirror(index, handle, true);
                }
            };
            let placed = view.as_ref().and_then(crate::descriptor::host::placed_texture);
            let resource = match placed.as_ref().or(view.as_ref()) {
                Some(&View::Shader(resource, _)) => resource as This,
                _ => {
                    at_once();
                    host.texture_slot_done(index, write, None);
                    continue;
                }
            };
            let texture = crate::resource::host_resource(resource);
            let title_fills = texture.is_some_and(crate::texture::title_written);
            if !title_fills {
                at_once();
                // a render target, a depth or unordered access texture: the host's own
                host.texture_slot_done(index, write, None);
                continue;
            }
            // A texture that has a staging buffer now is one draws read
            // through a table: they upload it, and check it at every
            // submission that samples it.
            let tabled = crate::texture::is_staged(resource);
            // Background work past its cap this frame ([`texture_tiers`]):
            // left due as it is, for a later frame, before its bytes are
            // read for the look below.
            let background = tiers && background_slot(host, index, frame, of_written, handed_back);
            if background && !background_room(frame) {
                UPLOAD_COSTS[10].fetch_add(1, Ordering::Relaxed);
                continue;
            }
            // The host copy holds these very bytes: nothing to upload.
            let first = match (&placed, &view) {
                (Some(_), Some(View::Placed(_, _, desc))) => crate::resource::first_mip(desc),
                _ => 0,
            };
            // (A slot handed back as one to upload is not read through
            // again here: the pass that handed it back found it changed.)
            let same = !tabled
                && handed_slot.is_none_or(|slot| slot.same)
                && crate::texture::unchanged(resource, first);
            // (`MUD_PICKED_JOURNAL`: what the journal made due, written
            // with other bytes or the same.)
            if journal {
                picked_judged(own, index, same);
            }
            if same {
                // Its bytes are in, or on the way there in a list before:
                // shown after a list of ours, which the pass beside the lists
                // has not.
                let after_list =
                    late && texture.is_some_and(crate::pool::fresh) && !crate::texture::ahead::there(resource);
                // (Its list's upload has run: there already,
                // `MUD_SAME_RAN_AT_ONCE`.)
                let after_list = after_list
                    && !(list.is_none()
                        && same_ran_at_once()
                        && crate::resource::made_copy(resource).is_some_and(|copy| copy.fill_ran())
                        && {
                            SAME_RAN_SHOWN.fetch_add(1, Ordering::Relaxed);
                            true
                        });
                if after_list && list.is_none() {
                    hand_back(true, again_in == 1);
                    found(index, Why::HandedSame);
                    continue;
                }
                HEAP_TEXTURES_SAME.fetch_add(1, Ordering::Relaxed);
                if shows_other && let Some(handle) = heap.handle(index) {
                    let _ = host.mirror(index, handle, true);
                }
                if after_list {
                    if let Some(handle) = heap.handle(index)
                        && let Some(list) = list
                    {
                        host.texture_slot_show_after(list, index, handle);
                    }
                } else {
                    // (Made now, unless lists sent before may still read
                    // the slot: `MUD_SHOW_NEW_LATER`.)
                    found(index, Why::Lists);
                    at_once();
                }
                let again = partly.map(|mapped| (frame + 1, mapped));
                let memory = if again.is_none() && heap_recheck() { crate::texture::title_span(resource, first) } else { None };
                match memory {
                    Some((at, len)) => {
                        let print = crate::texture::fingerprint(at, len);
                        host.texture_slot_recheck(index, write, frame + again_in, (at, len), print, 0, frame);
                        if journal {
                            picked_watch(heap, host, index, (at, len), asked_before, print, frame);
                        }
                        uploaded_whole(heap, host, index, asked_before, (at, len, print, frame));
                    }
                    None => {
                        host.texture_slot_done(index, write, again);
                        // (`MUD_TEX_CLEANER`: not whole, not the cleaner's.)
                        crate::texclean::forget_slot(own, index);
                    }
                }
                continue;
            }
            // A file or DirectStorage read on its way into its memory: not
            // uploaded before it lands, the slot showing what it showed; the
            // landing makes it due at once (`MUD_LAND_REFRESH`,
            // `crate::landref`).
            if !tabled
                && crate::landref::on()
                && crate::texture::title_span(resource, first).is_some_and(|(at, len)| crate::landref::in_flight(at, len))
            {
                crate::landref::held();
                #[cfg(feature = "diagnostics")]
                if let Some((at, _)) = crate::texture::title_span(resource, first) {
                    crate::volwrite::held(at, 0);
                }
                found(index, Why::Whole);
                host.texture_slot_later(index, write, frame, 1);
                continue;
            }
            // Memory nothing has written yet that reads as zeros: not
            // uploaded until a write reaches it, within 2 s
            // (`MUD_UNWRITTEN_HOLD`, `crate::landref::unwritten`).
            if !tabled
                && crate::landref::unwritten_hold()
                && let Some((at, len)) = crate::texture::title_span(resource, first)
                && crate::landref::unwritten(at, len)
            {
                #[cfg(feature = "diagnostics")]
                crate::volwrite::held(at, 1);
                found(index, Why::Whole);
                host.texture_slot_later(index, write, frame, 1);
                continue;
            }
            // Memory that reads as zeros where an upload would read it: not
            // filled yet, as a rule (`MUD_ZERO_UPLOADS`: counted;
            // `MUD_ZERO_WAITS`: not uploaded until it is, within a second).
            if !tabled && (zero_uploads_on() || zero_waits()) {
                let key = (std::ptr::from_ref(host) as usize, index);
                // (Or its largest level alone: a sharper level streamed in
                // before its bytes, `zero_largest`.)
                let zero = crate::texture::title_span(resource, first).and_then(|(at, len)| {
                    if zero_sample(at, len) {
                        Some((at, len, false))
                    } else {
                        zero_largest(at, len).then_some((at, len, true))
                    }
                });
                match zero {
                    Some((at, len, largest)) => {
                        if zero_waits() && zero_held(key) {
                            found(index, Why::Whole);
                            host.texture_slot_later(index, write, frame, 1);
                            continue;
                        }
                        zero_upload(key, at, len, largest, view.as_ref());
                    }
                    None => zero_gone(key),
                }
            }
            // The first upload of a texture no list has used: on a queue of
            // its own, and the slot shows it as soon as that has run.
            let to_ahead = late && !tabled && texture.is_some_and(crate::pool::fresh);
            // On the thread beside the lists, what the copy queue turns down
            // for the bytes on their way, or for commit, is not handed back
            // (the lists would make it): it waits for room, within this
            // piece, or stays due for the next.
            if aside && to_ahead {
                if !crate::residency::allow_staging_growth(false) {
                    served = false;
                    end = End::Budget;
                    break;
                }
                let wait_until = until.unwrap_or_else(std::time::Instant::now).min(began + span);
                if crate::texture::ahead::busy() && !crate::texture::ahead::wait_room(wait_until) {
                    served = false;
                    end = End::Piece;
                    break;
                }
                let _ = crate::residency::take_staging_deferred();
            }
            let ahead = if to_ahead {
                crate::texture::ahead::take(resource, first, there.filter(|_| partly.is_none()).unwrap_or(u64::MAX))
            } else {
                None
            };
            if let Some(ahead) = &ahead {
                use crate::texture::ahead::Taken;
                found(index, Why::Ahead);
                let (Taken::New(job) | Taken::Known(job)) = ahead;
                if let Some(handle) = heap.handle(index) {
                    host.texture_slot_show_ahead(job, index, handle);
                    AHEAD_SLOTS.fetch_add(1, Ordering::Relaxed);
                }
                if let Taken::New(job) = ahead {
                    crate::texture::ahead::send(job);
                }
            }
            let late = late && ahead.is_none();
            if ahead.is_none() {
                let Some(list) = list else {
                    // Beside the lists: a staging buffer refused or put off
                    // leaves the slot due, as below; else it is the lists'.
                    if crate::residency::take_staging_deferred() || crate::residency::upload_refused() {
                        served = false;
                        end = End::Budget;
                        break;
                    }
                    hand_back(false, again_in == 1);
                    // (A texture a list used already, or one the copy queue
                    // turned down.)
                    found(index, if to_ahead { Why::Handed } else { Why::HandedOld });
                    continue;
                };
                if let Some(view) = &view {
                    // (What was found mapped of it a moment ago is not asked
                    // again, unless the host copy may need more.)
                    crate::texture::PICKING.set(Some(there.filter(|_| partly.is_none()).unwrap_or(u64::MAX)));
                    let _ = crate::residency::take_staging_deferred();
                    readable(list, sampled.kind, view);
                    crate::texture::PICKING.set(None);
                }
            }
            // A staging buffer refused or put off (`crate::residency`) leaves
            // the slot due: marking it served would lose its only retry.
            if ahead.is_none()
                && (crate::residency::take_staging_deferred() || crate::residency::upload_refused())
            {
                served = false;
                end = End::Budget;
                break;
            }
            if let Some((since, waited, away, looked)) = host.texture_slot_since(index) {
                use crate::texlate::{Kind, note};
                note(if waited { Kind::Waited } else { Kind::Ready }, since);
                note(Kind::Noticed, away);
                if looked {
                    note(Kind::Looked, away);
                }
            }
            // (Without a list here only an upload ahead, which shows the slot
            // itself: neither of these.)
            if shows_other
                && let Some(handle) = heap.handle(index)
                && let Some(list) = list
            {
                host.texture_slot_flip(list, index, handle);
            }
            if late
                && let Some(handle) = heap.handle(index)
                && let Some(list) = list
            {
                host.texture_slot_show_after(list, index, handle);
            }
            #[cfg(feature = "diagnostics")]
            if crate::book::on()
                && let Some(texture) = texture.filter(|t| crate::pool::fresh(t))
                && let Some(list) = list
            {
                use windows::core::Interface;
                let raw = texture.as_raw() as usize;
                let asked = crate::host::submissions();
                list.defer_host(move || {
                    let (started, finished) = crate::host::submissions();
                    crate::book::note(raw, || {
                        format!(
                            "; upload for slot {index} recorded at submissions {asked:?}, sent as submission {started} (finished {finished}) at {:.3} s",
                            crate::host::now_ms() as f64 / 1e3
                        )
                    });
                });
            }
            // A texture view the host refuses removes the device: name it.
            static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !GONE.load(Ordering::Relaxed)
                && let Some(why) = crate::descriptor::host::device_removed()
            {
                GONE.store(true, Ordering::Relaxed);
                let text: String = format!("{view:?}").chars().take(300).collect();
                tracing::error!(why, slot = index, "the host device went while textures picked by index were made ready; last: {text}");
                crate::host::log_removal_context();
                return End::Done;
            }
            let (bytes, whole) = crate::texture::staged(resource, there.is_none()).unwrap_or((0, true));
            // Not all of it there: looked at again next frame, and from
            // then on as a slot with nothing new (a placed texture: until
            // more of it is mapped; a texture object at an address the
            // title mapped: again in 120 frames, as before).
            let again = match partly {
                Some(mapped) => Some((frame + 1, mapped)),
                None => (!whole).then_some((frame + 120, 0)),
            };
            if again.is_some() {
                HEAP_TEXTURES_PARTLY[1].fetch_add(1, Ordering::Relaxed);
            }
            if tabled {
                // Nothing was staged here, so nothing is counted or spent,
                // and the staging buffer stays: taking it away made the
                // next draw that reads the texture through a table stage,
                // detile and upload all of it once more.
                HEAP_TEXTURES_TABLED.fetch_add(1, Ordering::Relaxed);
                host.texture_slot_done(index, write, again);
                continue;
            }
            // Uploaded: the list holds the staging buffer until it has run;
            // a table read, or the next look at a texture not all mapped
            // yet, makes it anew. (Kept for those until now: every partly
            // streamed texture of the heap held a staging buffer of its full
            // size for good.)
            let memory = if again.is_none() && heap_recheck() {
                crate::texture::staged_memory(resource)
            } else {
                None
            };
            crate::texture::unstage(resource);
            SPENT.fetch_add(bytes, Ordering::Relaxed);
            if background {
                background_spent(frame, bytes);
            }
            since_asked += bytes;
            if room && since_asked >= 32 << 20 {
                since_asked = 0;
                room = crate::resource::room(crate::host::host().and_then(|h| h.video_memory()));
            }
            HEAP_TEXTURE_BYTES.fetch_add(bytes, Ordering::Relaxed);
            HEAP_TEXTURES.fetch_add(1, Ordering::Relaxed);
            match memory {
                // Whole and uploaded: looked at again (see above).
                Some((at, len)) => {
                    let print = crate::texture::fingerprint(at, len);
                    host.texture_slot_recheck(index, write, frame + again_in, (at, len), print, 0, frame);
                    if journal {
                        picked_watch(heap, host, index, (at, len), asked_before, print, frame);
                    }
                    uploaded_whole(heap, host, index, asked_before, (at, len, print, frame));
                }
                None => {
                    host.texture_slot_done(index, write, again);
                    // (`MUD_TEX_CLEANER`: not whole, not the cleaner's.)
                    crate::texclean::forget_slot(own, index);
                }
            }
        }
        if baking && served && !of_a_bake && !of_written {
            BAKE_SERVED.store(host.texture_news().0 + 1, Ordering::Relaxed);
        }
        // The slots just written this piece did not get to (the one it broke
        // at among them): why, for the frame's count.
        if of_written && end != End::Done {
            let why = if end == End::Budget { Why::Spent } else { Why::NotReached };
            crate::texture::ahead::written_why_unset(own, order.get(reached.saturating_sub(1)..).unwrap_or_default(), why);
        }
        // The slots handed back this list did not get to: the next list's.
        if handed_back {
            // (Every break says why in `end`.)
            let upto = if end == End::Done { handed.len() } else { reached.saturating_sub(1) };
            let mut back = host.handed.lock().unwrap_or_else(|e| e.into_inner());
            back.release(&handed[..upto]);
            back.put_back(&handed[upto..]);
        }
        end
    }

    /// For the frame listing, after a dropped dispatch's line: its group
    /// counts and the compute root arguments it was recorded with (root
    /// constants as hex dwords, root views with the title buffer they
    /// point into). A program that does not translate has no bindings to
    /// list; these say which memory it would have read and written (the
    /// ray-tracing structure builder passes its buffers this way).
    #[cfg(feature = "diagnostics")]
    fn list_dropped_roots(&self, groups: [u32; 3]) {
        crate::capture::op(0, || {
            use std::fmt::Write;
            let [x, y, z] = groups;
            let mut text = format!("  its roots ({x}x{y}x{z}):");
            for (slot, root) in self.compute.iter().enumerate() {
                match root {
                    Root::None => {}
                    Root::Table(a) => {
                        let _ = write!(text, " {slot}=table {a:#x}");
                    }
                    Root::Constants(v) => {
                        let _ = write!(text, " {slot}=constants {:x?}", &v[..v.len().min(48)]);
                    }
                    Root::View(a) => {
                        let _ = write!(text, " {slot}=view {a:#x}");
                        match crate::shadow::extent(*a) {
                            Some((start, len)) => {
                                let _ = write!(text, " in buffer {start:#x}+{len:#x}");
                            }
                            None => text.push_str(" in no buffer"),
                        }
                    }
                }
            }
            text
        });
    }

    /// Runs a dispatch on the host.
    pub(crate) fn dispatch(&mut self, list: &HostList, x: u32, y: u32, z: u32, flags: u32) {
        // It may write the arguments a window holds clamped.
        self.window = None;
        #[cfg(feature = "diagnostics")]
        if crate::pipeline::is_skipped(self.pipeline as This) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            skipped_for(Skip::Other);
            crate::pipeline::note_drop(self.pipeline as This);
            return;
        }
        // The ray-tracing structure builder's stages run all or none.
        if crate::pipeline::is_builder(self.pipeline as This) && !crate::pipeline::builder_runs() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            skipped_for(Skip::Builder);
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_why("a stage of the ray-tracing structure builder, which is off".to_owned());
                self.list_dropped_roots([x, y, z]);
            }
            return;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            once!(
                pipeline = format_args!("{:#x}", self.pipeline),
                "a dispatch without a host pipeline dropped"
            );
            DROPPED.fetch_add(1, Ordering::Relaxed);
            skipped_for(skip_of(false, false, self.pipeline));
            crate::indirect::in_place::writer_dropped();
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_drop(self.pipeline as This);
                self.list_dropped_roots([x, y, z]);
            }
            return;
        };
        if !p.compute {
            once!("a dispatch with a graphics pipeline");
            return;
        }
        // Left out on purpose (`MUD_LEAVE_OUT`; the screen probes'
        // front end while ours is in place, `crate::ambient::front`; a
        // program walking structures with no replacement,
        // `crate::rt::bind::skipped`).
        if crate::host::costs::left_out(p)
            || crate::ambient::front::left_out(p)
            || crate::nv::leave_out::left_out(p)
            || crate::amdgen::left_out(p)
            || crate::rt::bind::skipped(p)
        {
            skipped_for(Skip::Other);
            return;
        }
        if !self.bind(list, p, true) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            skipped_for(Skip::Unbound);
            crate::indirect::in_place::writer_dropped();
            // A stage of the structure builder that cannot be bound is a
            // dropped stage: the others stop too.
            if crate::pipeline::is_builder(self.pipeline as This) {
                crate::pipeline::builder_rests("one of its dispatches could not be bound");
            }
            return;
        }
        #[cfg(feature = "diagnostics")]
        if let Some(watched) = Self::watching(p) {
            self.watch_bound(list, p, true, false, watched);
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| self.op_text(format!("dispatch {x}x{y}x{z}"), true));
        #[cfg(feature = "diagnostics")]
        if crate::flashrec::recording()
            && let Some(name) = p.stages.iter().find_map(|s| crate::flashrec::culls(s.shader.hash.as_str()))
        {
            crate::flashrec::in_list(list.list.as_raw() as usize, || self.culling_text(name, [x, y, z]));
            self.culling_watched(list, name);
            if crate::flashrec::keeps_pyramid() && matches!(name, "tree" | "prop") {
                Self::keep_levels(list);
            }
        }
        #[cfg(feature = "diagnostics")]
        if crate::pipeline::is_builder(self.pipeline as This) {
            crate::capture::op(list as *const _ as usize, || format!("builder {}", p.name));
            self.list_dropped_roots([x, y, z]);
        }
        // Counted in threads: whole groups of them, and the program is told
        // how many of the last one run, where it asks (its `bind` set that to
        // all of them).
        let size = (flags & THREAD_DIMENSIONS != 0 && thread_dimensions())
            .then(|| p.stages.first().and_then(|s| s.translated().threads))
            .flatten();
        let threads = [x, y, z];
        let [x, y, z] = size.map_or(threads, |size| dispatch_groups(threads, size));
        if size.is_some() {
            if !crate::pipeline::is_builder(self.pipeline as This) {
                once!(pipeline = p.name, "a dispatch counted in threads that is not the structure builder's");
            }
            if let Some((param, word)) = compute_word(p, mudskipper_shader::emit::USER_DISPATCH_THREADS_X) {
                // SAFETY: an open list; the root signature has the word.
                unsafe { list.list.quiet().SetComputeRoot32BitConstant(param, threads[0], word) };
                // The parameter no longer holds what `bind` gave it.
                self.host_args[1].forget(param);
            }
        }
        #[cfg(feature = "diagnostics")]
        let rt = self.rt_begin(list, p);
        if crate::reads::looking() {
            self.reads_seen(p, true);
        }
        // (`MUD_GI_BARRIERS`, a test: full waits around the GI chain's.)
        crate::gibarrier::around(list, p, false);
        let cost = list.cost_begin(p);
        // SAFETY: an open list with everything set.
        unsafe { list.list.Dispatch(x, y, z) };
        list.cost_end(cost);
        crate::gibarrier::around(list, p, true);
        self.flash_direct(p, x.saturating_mul(y).saturating_mul(z), 0);
        #[cfg(feature = "diagnostics")]
        list.rt_end(rt);
        if dispatch_may_write_arguments(batch_buffer_stores(), p.any_stores) {
            self.dispatch_wrote(list, p);
        }
        #[cfg(feature = "diagnostics")]
        if crate::flashrec::keeps_pyramid()
            && p.stages.iter().any(|s| crate::flashrec::culls(s.shader.hash.as_str()) == Some("pyramid"))
        {
            self.keep_pyramid(list);
        }
        DISPATCHED.fetch_add(1, Ordering::Relaxed);
        if let Some(role) = p.stages.first().and_then(|s| s.shader.ambient)
            && crate::ambient::on()
            && self.ambient(list, p, role, [x, y, z])
        {
            self.host_pipeline = 0;
            self.host_roots[1] = 0;
        }
        if p.stages.first().is_some_and(|s| s.shader.probe.is_some()) {
            self.light_probe(list, p, true);
        }
    }

    /// With `MUD_RT_STAMPS`, a timestamp ahead of a dispatch of `p` if
    /// it is a stage of the structure builder or reads title memory by
    /// address (`crate::host::rtstamps`); the place for the one behind it.
    #[cfg(feature = "diagnostics")]
    fn rt_begin(&self, list: &HostList, p: &HostPipeline) -> Option<u32> {
        use crate::host::rtstamps::{Kind, name_of, on};
        if !on() || !p.compute {
            return None;
        }
        let stage = p.stages.first()?;
        let builder = crate::pipeline::is_builder(self.pipeline as This);
        if !builder && !stage.translated().host.root_srvs.contains(&mudskipper_shader::emit::SLOT_MEMORY) {
            return None;
        }
        let kind = if builder { Kind::Builder } else { Kind::Traces };
        let name = name_of(p.pso.as_raw() as usize, || match stage.shader.program_name() {
            n if n == "unnamed" => p.name.clone(),
            n => n,
        });
        list.rt_begin(kind, name)
    }

    /// The stand-in for the indirect light after a dispatch of `p`
    /// (`crate::ambient`). Whether it recorded anything.
    ///
    /// On an AMD card (`MUD_AMD_LARP_LIGHT`, on by default), larp's interior light
    /// (`crate::nv::darner_light::after_amd`) follows ours: ours leaves the
    /// diffuse light, the air and the see-through volume to it and has read
    /// the title's resolve first. On any other card, or with
    /// `MUD_AMD_LARP_LIGHT=0`, this is one load more than before.
    fn ambient(&self, list: &HostList, p: &HostPipeline, role: crate::ambient::Role, groups: [u32; 3]) -> bool {
        let ours = self.ambient_own(list, p, role, groups);
        if !crate::nv::darner_light::amd_larp() {
            return ours;
        }
        let Some(t) = p.stages.first().map(|s| s.translated()) else {
            return ours;
        };
        let entry = |kind: ResourceType, at: (u8, u32)| self.table_view(t, true, kind, at);
        crate::nv::darner_light::after_amd(list, role, entry) || ours
    }

    /// This tree's own stand-in after a dispatch of `p` ([`Self::ambient`]).
    fn ambient_own(&self, list: &HostList, p: &HostPipeline, role: crate::ambient::Role, groups: [u32; 3]) -> bool {
        use crate::ambient::{
            AIR, ALPHA, DEPTH, LASER_LIST, LASER_MASK, LASER_OUT, LIGHT, LIGHT_CB, LIGHT_COLORS, LIGHT_LIST,
            PARTICLE_COUNTS, PARTICLE_EMITTERS, PARTICLE_STATE, RADIANCE, RAW_LIGHT, RAW_LIGHT_CB, RAYMISS_DEPTH,
            RAYMISS_META, RAYMISS_OUT, Role, SECONDARY_F32, SECONDARY_U32, SKY_PROBE, VIEW_LIGHTS, VIEW_RAYMISS,
            VIEW_RESOLVE, VIEW_SECONDARY, Views,
        };
        let Some(t) = p.stages.first().map(|s| s.translated()) else {
            return false;
        };
        let entry = |kind: ResourceType, at: (u8, u32)| self.table_view(t, true, kind, at);
        // NVIDIA only (`MUD_NV_LIGHTING=darner`): Darner's lighting follows
        // these programs instead of ours (`crate::nv::darner_light`).
        if crate::nv::darner_light::on()
            && let Some(recorded) = crate::nv::darner_light::after(list, role, entry)
        {
            return recorded;
        }
        let handle = |kind: ResourceType, at: (u8, u32)| self.table_handle(t, true, kind, at);
        match role {
            Role::RayMiss => {
                let probe = entry(ResourceType::Srv, SKY_PROBE)
                    .filter(|(p, _)| {
                        p.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && p.Format.0 == 67 && p.DepthOrArraySize == 6
                    })
                    .map(|(_, h)| h);
                let raymiss_views = (
                    entry(ResourceType::Uav, RAYMISS_OUT)
                        .filter(|(d, _)| d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.Format.0 == 26),
                    entry(ResourceType::Srv, RAYMISS_DEPTH)
                        .filter(|(d, _)| d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.Format.0 == 41),
                    entry(ResourceType::Srv, RAYMISS_META)
                        .filter(|(d, _)| d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.Format.0 == 42),
                    handle(ResourceType::Srv, VIEW_RAYMISS),
                );
                if let (Some((out_d, out_h)), Some((dep_d, dep_h)), Some((meta_d, meta_h)), Some(view_h)) = raymiss_views
                    && (out_d.Width, out_d.Height) == (dep_d.Width, dep_d.Height)
                    && (out_d.Width, out_d.Height) == (meta_d.Width, meta_d.Height)
                {
                    let camera = crate::live::AMBIENT_CAMERA
                        .get()
                        .then(|| self.table_camera(t, VIEW_RAYMISS))
                        .flatten();
                    return crate::ambient::after(list, role, &Views {
                        image: out_h,
                        depth: dep_h,
                        aux0: Some(meta_h),
                        aux1: Some(view_h),
                        format: out_d.Format.0 as u32,
                        size: [out_d.Width as u32, out_d.Height],
                        slices: 1,
                        probe,
                        camera,
                        up: None,
                    });
                }
                let Some(probe) = probe else {
                    once!("no sky probe after CS_RayMiss: another table");
                    return false;
                };
                return crate::ambient::after(list, role, &Views {
                    image: probe,
                    depth: probe,
                    aux0: None,
                    aux1: None,
                    format: 0,
                    size: [0, 0],
                    slices: 6,
                    probe: Some(probe),
                    camera: None,
                    up: None,
                });
            }
            Role::Secondary => {
                let Some((seen, depth)) = entry(ResourceType::Srv, DEPTH) else {
                    once!("no depth for secondary view stand-in: another table");
                    return false;
                };
                let target = entry(ResourceType::Uav, SECONDARY_U32)
                    .filter(|(of, _)| {
                        of.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                            && of.Format.0 == 42
                            && (of.Width, of.Height) == (seen.Width, seen.Height)
                    })
                    .or_else(|| {
                        entry(ResourceType::Uav, SECONDARY_F32).filter(|(of, _)| {
                            of.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                                && matches!(of.Format.0, 26 | 10)
                                && (of.Width, of.Height) == (seen.Width, seen.Height)
                        })
                    });
                let Some((of, image)) = target else {
                    once!("no output image for secondary view stand-in");
                    return false;
                };
                let camera = crate::live::AMBIENT_CAMERA
                    .get()
                    .then(|| self.table_camera(t, VIEW_SECONDARY))
                    .flatten();
                return crate::ambient::after(list, role, &Views {
                    image,
                    depth,
                    aux0: None,
                    aux1: None,
                    format: of.Format.0 as u32,
                    size: [of.Width as u32, of.Height],
                    slices: 1,
                    probe: None,
                    camera,
                    up: None,
                });
            }
            Role::Lights => {
                let (Some(list_h), Some(colors_h), Some(view_h)) = (
                    handle(ResourceType::Srv, LIGHT_LIST),
                    handle(ResourceType::Srv, LIGHT_COLORS),
                    handle(ResourceType::Srv, VIEW_LIGHTS),
                ) else {
                    once!("no local light buffers after CS_ShadowTileBalanceRTCost");
                    return false;
                };
                return crate::ambient::after(list, role, &Views {
                    image: list_h,
                    depth: list_h,
                    aux0: Some(colors_h),
                    aux1: Some(view_h),
                    format: 0,
                    size: [384, 1],
                    slices: 1,
                    probe: None,
                    camera: None,
                    up: None,
                });
            }
            Role::Laser => {
                let (Some(list_h), Some(mask_h), Some(out_h)) = (
                    handle(ResourceType::Srv, LASER_LIST),
                    handle(ResourceType::Srv, LASER_MASK),
                    handle(ResourceType::Uav, LASER_OUT),
                ) else {
                    once!("no laser buffers after CS_LaserLightShadowRaytracing");
                    return false;
                };
                return crate::ambient::after(list, role, &Views {
                    image: out_h,
                    depth: list_h,
                    aux0: Some(mask_h),
                    aux1: None,
                    format: 0,
                    size: [384, 1],
                    slices: 1,
                    probe: None,
                    camera: None,
                    up: None,
                });
            }
            Role::Particle => {
                let (Some(counts_h), Some(emitters_h), Some(state_h)) = (
                    handle(ResourceType::Srv, PARTICLE_COUNTS),
                    handle(ResourceType::Srv, PARTICLE_EMITTERS),
                    handle(ResourceType::Uav, PARTICLE_STATE),
                ) else {
                    once!("no particle buffers after CS_CollisionRaytraced");
                    return false;
                };
                let emitter_idx = match self.roots_ref(true).get(2) {
                    Some(Root::Constants(c)) => c.first().copied().unwrap_or(0),
                    _ => 0,
                };
                return crate::ambient::after(list, role, &Views {
                    image: state_h,
                    depth: counts_h,
                    aux0: Some(emitters_h),
                    aux1: None,
                    format: 0,
                    size: [groups[0], emitter_idx],
                    slices: 1,
                    probe: None,
                    camera: None,
                    up: None,
                });
            }
            _ => {}
        }
        let image = match role {
            Role::Resolve { cb: false } => entry(ResourceType::Uav, LIGHT),
            Role::Resolve { cb: true } => entry(ResourceType::Uav, LIGHT_CB),
            Role::Radiance => entry(ResourceType::Uav, RADIANCE),
            Role::Air => entry(ResourceType::Uav, AIR),
            Role::Alpha => entry(ResourceType::Uav, ALPHA),
            Role::Reflect(kind) => kind.slots.iter().find_map(|&at| entry(ResourceType::Uav, at)),
            Role::RayMiss | Role::Secondary | Role::Lights | Role::Laser | Role::Particle => unreachable!(),
        };
        let depth = match role {
            Role::Resolve { .. } => entry(ResourceType::Srv, DEPTH),
            Role::Reflect(kind) => entry(ResourceType::Srv, kind.depth),
            Role::Radiance | Role::Air | Role::Alpha => image,
            Role::RayMiss | Role::Secondary | Role::Lights | Role::Laser | Role::Particle => unreachable!(),
        };
        let (Some((of, image)), Some((seen, depth))) = (image, depth) else {
            once!(?role, "no stand-in for the indirect light: other tables");
            return false;
        };
        // (R32_UINT holding R9G9B9E5; R11G11B10_FLOAT.)
        let format = if matches!(role, Role::Resolve { .. } | Role::Reflect(_)) { 42 } else { 26 };
        let volume = of.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
        if of.Format.0 != format
            || (seen.Width, seen.Height) != (of.Width, of.Height)
            || volume != matches!(role, Role::Air | Role::Alpha)
        {
            once!(?role, format = of.Format.0, "no stand-in for the indirect light: another image");
            return false;
        }
        let view_bytes = role
            .view_slot()
            .filter(|_| crate::live::AMBIENT_CAMERA.get())
            .and_then(|at| self.table_view_bytes(t, at));
        let camera = view_bytes.as_ref().and_then(|b| crate::ambient::camera_from_view(b));
        // (The world's up, for the reflections the way below the horizon.)
        let up = view_bytes
            .as_ref()
            .filter(|_| matches!(role, Role::Reflect(_)))
            .and_then(|b| crate::ambient::up_from_view(b));
        if role.view_slot().is_some() && crate::live::AMBIENT_CAMERA.get() && camera.is_none() {
            once!(?role, "no camera constants for the stand-in: using fallback 0.1 m / 0.45");
        }
        let raw_light = match role {
            Role::Resolve { cb } => entry(ResourceType::Srv, if cb { RAW_LIGHT_CB } else { RAW_LIGHT })
                .filter(|(d, _)| {
                    d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                        && d.Format.0 == 67
                        && (d.Width, d.Height) == (of.Width, of.Height)
                })
                .map(|(_, h)| h),
            _ => None,
        };
        let view_buf = matches!(role, Role::Resolve { .. })
            .then(|| handle(ResourceType::Srv, VIEW_RESOLVE))
            .flatten();
        crate::ambient::after(list, role, &Views {
            image,
            depth,
            aux0: raw_light,
            aux1: view_buf,
            format: of.Format.0 as u32,
            size: [of.Width as u32, of.Height],
            slices: u32::from(of.DepthOrArraySize),
            probe: None,
            camera,
            up,
        })
    }

    /// Reads `[near, tan_y]` from the title's 288-byte view constants buffer
    /// SRV at `(slot, offset)` of the bound compute table.
    fn table_camera(&self, t: &crate::pipeline::Translated, at: (u8, u32)) -> Option<[f32; 2]> {
        crate::ambient::camera_from_view(&self.table_view_bytes(t, at)?)
    }

    /// The first 60 bytes of the title's 288-byte view constants buffer SRV
    /// at `(slot, offset)` of the bound compute table.
    fn table_view_bytes(&self, t: &crate::pipeline::Translated, (slot, offset): (u8, u32)) -> Option<[u8; 60]> {
        t.used.iter().find(|u| {
            u.kind == ResourceType::Srv
                && u.root == RootType::Table
                && (u.slot, u.table_offset_dwords) == (slot, offset)
        })?;
        let Some(Root::Table(table)) = self.roots_ref(true).get(usize::from(slot)) else {
            return None;
        };
        let view = crate::descriptor::view(table + u64::from(offset) * 4)?;
        let (address, len) = match &view {
            View::Constant(address, size) => (*address, u64::from(*size)),
            other => crate::descriptor::host::buffer_range(other)?,
        };
        if len < 60 {
            return None;
        }
        let mut bytes = [0u8; 60];
        if !crate::host::read_into(address as *const u8, &mut bytes) {
            return None;
        }
        Some(bytes)
    }

    /// The view a shader of the bound pipeline reads through a table, at
    /// (root parameter, dwords into the table): its texture's or buffer's
    /// description and its place in the bound view heap. Tables made afresh
    /// for the draw are found where they were made (`ambient_tables`).
    fn table_view(
        &self,
        t: &crate::pipeline::Translated,
        compute: bool,
        kind: ResourceType,
        (slot, offset): (u8, u32),
    ) -> Option<(D3D12_RESOURCE_DESC, D3D12_GPU_DESCRIPTOR_HANDLE)> {
        let heap = (self.heaps[0] != 0).then(|| crate::descriptor::heap(self.heaps[0] as This).host()).flatten()?;
        t.used.iter().find(|u| {
            u.kind == kind && u.root == RootType::Table && (u.slot, u.table_offset_dwords) == (slot, offset)
        })?;
        let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
            return None;
        };
        let resource = match crate::descriptor::view(table + u64::from(offset) * 4)? {
            View::Shader(r, _) | View::Unordered(r, ..) => r,
            _ => return None,
        };
        let start = match self.ambient_tables.iter().find(|m| m.0 == slot) {
            Some(m) => m.1,
            None => self.user_value(compute, slot, RootType::Table, 0),
        };
        let host = crate::resource::host_resource(resource as This)?;
        // SAFETY: a live resource.
        let desc = unsafe { host.GetDesc() };
        Some((desc, heap.gpu_handle((start + offset * 4) / 32)))
    }

    /// The place in the bound view heap of the view a shader of the bound
    /// pipeline reads through a table at (root parameter, dwords into the
    /// table), whatever it views (buffers too).
    fn table_handle(
        &self,
        t: &crate::pipeline::Translated,
        compute: bool,
        kind: ResourceType,
        (slot, offset): (u8, u32),
    ) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        let heap = (self.heaps[0] != 0).then(|| crate::descriptor::heap(self.heaps[0] as This).host()).flatten()?;
        t.used.iter().find(|u| {
            u.kind == kind && u.root == RootType::Table && (u.slot, u.table_offset_dwords) == (slot, offset)
        })?;
        let start = match self.ambient_tables.iter().find(|m| m.0 == slot) {
            Some(m) => m.1,
            None => self.user_value(compute, slot, RootType::Table, 0),
        };
        Some(heap.gpu_handle((start + offset * 4) / 32))
    }

    /// Who reads what (`crate::reads`, while it looks): the views the
    /// shaders of `p` read and write through tables, and a draw's targets.
    fn reads_seen(&self, p: &HostPipeline, compute: bool) {
        let watched = crate::reads::watched(p);
        let mut used = Vec::new();
        for stage in &p.stages {
            let t = stage.translated();
            for u in t.used.iter().filter(|u| u.root == RootType::Table && matches!(u.kind, ResourceType::Srv | ResourceType::Uav)) {
                let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                    continue;
                };
                let Some(view) = crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) else {
                    continue;
                };
                let Some(key) = crate::reads::key_of(&view) else {
                    continue;
                };
                let unordered = u.kind == ResourceType::Uav;
                let stores = if crate::reads::is_buffer(&view) { t.stores } else { t.image_stores };
                used.push(crate::reads::Used {
                    at: (u.slot, u.table_offset_dwords),
                    unordered,
                    write: unordered && stores,
                    key,
                    what: if watched { crate::reads::describe(&view) } else { String::new() },
                });
            }
        }
        if !compute {
            let targets = self.targets.iter().enumerate().map(|(i, &r)| (i as u32, r, true));
            let depth = (self.depth != 0).then_some((8, self.depth, p.writes_depth));
            for (place, r, write) in targets.chain(depth) {
                used.push(crate::reads::Used {
                    at: (crate::reads::TARGET, place),
                    unordered: false,
                    write,
                    key: crate::reads::key_of_resource(r),
                    what: if watched { crate::reads::describe_resource(r, None) } else { String::new() },
                });
            }
        }
        crate::reads::seen(p, used);
    }

    /// The light probe after a draw or dispatch (`crate::lightprobe`).
    fn light_probe(&mut self, list: &HostList, p: &HostPipeline, compute: bool) {
        use crate::lightprobe::{AVERAGE, BEFORE, LUX_IN, LUX_OUT, Role};
        let Some(stage) = p.stages.iter().find(|s| s.shader.probe.is_some()) else {
            return;
        };
        let t = stage.translated();
        let done = match (stage.shader.probe, compute) {
            (Some(Role::Exposure), false) => match (
                self.table_handle(t, false, ResourceType::Srv, AVERAGE),
                self.table_handle(t, false, ResourceType::Srv, BEFORE),
            ) {
                (Some(a), Some(b)) => crate::lightprobe::after_exposure(list, a, b),
                _ => {
                    once!("light probe: the exposure program's inputs are not where they were");
                    false
                }
            },
            (Some(Role::Lux), true) => match (
                self.table_handle(t, true, ResourceType::Srv, LUX_IN),
                self.table_handle(t, true, ResourceType::Uav, LUX_OUT),
            ) {
                (Some(a), Some(b)) => crate::lightprobe::after_lux(list, a, b),
                _ => {
                    once!("light probe: the lux program's views are not where they were");
                    false
                }
            },
            _ => false,
        };
        if done {
            self.host_pipeline = 0;
            self.host_roots[1] = 0;
        }
    }

    /// What a draw or dispatch runs, for the device-removed report
    /// (diagnostics): the pipeline, then per stage the user data it gets
    /// (with the view at that heap index, if one is), the host addresses
    /// of its root views and the views its tables name.
    #[cfg(feature = "diagnostics")]
    fn op_text(&self, kind: String, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return kind;
        };
        let mut text = format!("{kind} {}", p.name);
        // What it draws into (a dispatch writes through its views below).
        if !compute {
            let described = |t: usize| {
                crate::resource::host_made(t as This).map(|r| {
                    // SAFETY: a live resource.
                    let d = unsafe { r.GetDesc() };
                    format!("{t:#x} {}x{} f{}", d.Width, d.Height, d.Format.0)
                })
            };
            let targets: Vec<String> = self.targets.iter().filter_map(|&t| described(t)).collect();
            let _ = write!(text, " targets {targets:?} depth {:?} state [{}]", described(self.depth), p.state);
            // The title's scissor and viewport at this draw (the first of
            // each): the title draws what it sees through a
            // portal (a window, from inside a room) under the portal's
            // rectangle, and the listing did not say which draws those are.
            if let Some(r) = self.scissors.first() {
                let _ = write!(text, " scissor [{} {} {} {}]", r.left, r.top, r.right, r.bottom);
            }
            if let Some(v) = self.viewports.first() {
                let _ = write!(
                    text,
                    " viewport [{} {} {} {} depth {}..{}]",
                    v.TopLeftX, v.TopLeftY, v.Width, v.Height, v.MinDepth, v.MaxDepth
                );
            }
        }
        let views = (self.heaps[0] != 0)
            .then(|| crate::descriptor::heap(self.heaps[0] as This).host())
            .flatten();
        for stage in &p.stages {
            let t = stage.translated();
            let _ = write!(text, " | {}:", stage.shader.hash);
            for u in &t.host.user_data {
                let v = match u.root {
                    RootType::Other(kind) => self.host_word(compute, kind, u.slot, u.dword, None),
                    _ => self.user_value(compute, u.slot, u.root, u.dword),
                };
                let _ = write!(text, " u{}={v:#x}", u.index);
                let index = if u.root == RootType::Table { v / 32 } else { v };
                if let Some(slot) = views.and_then(|h| h.describe_slot(index)) {
                    let _ = write!(text, " [heap {index}: {slot}]");
                }
            }
            for &(slot, _) in stage.root_cbvs.iter().chain(&stage.root_srvs).chain(&stage.root_uavs) {
                if let Some(Root::View(address)) = self.roots_ref(compute).get(usize::from(slot)) {
                    let host = crate::shadow::find(*address, 1)
                        .map(|s| (s.gpu(*address), s.left(*address)));
                    let _ = write!(text, " root{slot}={address:#x} host {host:#x?}");
                }
            }
        }
        let _ = write!(text, " tables {:?}", self.reads(compute));
        if !compute && !list_slots().is_empty() {
            text.push_str(&self.slots_text());
        }
        text
    }

    /// For the frame listing, after a draw whose shader `MUD_LIST_SLOTS`
    /// names: the heap slots it will pick textures from by index, and what
    /// the title and the host hold there (one `~slot` line each), with the
    /// words they were read from (`~raw` lines, to decode offline what is
    /// not decoded here).
    ///
    /// Where the slots are, for the title's character shaders
    /// (`PS_DeferredPedTexturedNC`, from their native code): in the small
    /// buffers and constants of the draw's own table (every word of those
    /// that names a texture view gets a line); in the material record, at
    /// the byte offset the draw's constants (table 1, dword 56) hold at
    /// 0x1c, of the buffer at table 0, dword 160; and in the record at the
    /// byte offset the second root constant holds of the buffer at table 0,
    /// dword 688. A word that is a small number by chance and names a
    /// texture gets a line too.
    #[cfg(feature = "diagnostics")]
    fn slots_text(&self) -> String {
        use std::fmt::Write;
        const MATERIALS: u32 = 160;
        const GLOBAL: u32 = 688;
        const DRAW_CONSTANTS: u32 = 56;
        let wanted = list_slots();
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return String::new();
        };
        let Some(stage) = p.stages.iter().find(|s| wanted.iter().any(|w| s.shader.hash.starts_with(w.as_str())))
        else {
            return String::new();
        };
        let Some(heap) = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())
        else {
            return String::new();
        };
        let t = stage.translated();
        let mut text = String::new();
        let entry = |slot: u8, dwords: u32| -> Option<View> {
            let Some(Root::Table(table)) = self.roots_ref(false).get(usize::from(slot)) else {
                return None;
            };
            crate::descriptor::view(table + u64::from(dwords) * 4)
        };
        let mut material = None;
        for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler) {
            let label = format!("s{}+{}", u.slot, u.table_offset_dwords);
            let Some(view) = entry(u.slot, u.table_offset_dwords) else {
                let _ = write!(text, "\n    ~table {label} no view");
                continue;
            };
            let range = match &view {
                View::Constant(address, size) => Some((*address, u64::from(*size))),
                other => crate::descriptor::host::buffer_range(other),
            };
            match range {
                // A small buffer or constants: its words.
                Some((address, len)) if len <= 2048 => {
                    Self::slot_words(&mut text, heap, &label, address, len as usize);
                    if u.slot == 1 && u.table_offset_dwords == DRAW_CONSTANTS && len >= 0x20 {
                        let mut word = [0u8; 4];
                        if crate::host::read_into((address + 0x1c) as *const u8, &mut word) {
                            material = Some(u32::from_le_bytes(word));
                        }
                    }
                }
                Some(_) => {}
                // A texture read through the table: the title slot it sits in.
                None => {
                    let Some(Root::Table(table)) = self.roots_ref(false).get(usize::from(u.slot)) else {
                        continue;
                    };
                    match heap.index(table + u64::from(u.table_offset_dwords) * 4) {
                        Some(index) => text.push_str(&Self::slot_line(heap, &format!("table:{label}"), 0, index)),
                        None => {
                            let _ = write!(text, "\n    ~table {label} title=[{}]", view_state(Some(&view)));
                        }
                    }
                }
            }
        }
        let uses = |slot: u8, dwords: u32| {
            t.used.iter().any(|u| u.root == RootType::Table && u.slot == slot && u.table_offset_dwords == dwords)
        };
        if let Some(at) = material
            && uses(0, MATERIALS)
            && let Some((base, len)) = entry(0, MATERIALS).as_ref().and_then(crate::descriptor::host::buffer_range)
        {
            let at = u64::from(at);
            let _ = write!(text, "\n    ~material record at {at:#x} of the buffer at {base:#x} bytes {len}");
            if at + 64 <= len {
                Self::slot_words(&mut text, heap, "M", base + at, 64);
            }
            if at + 1936 + 512 <= len {
                Self::slot_words(&mut text, heap, "M+1936", base + at + 1936, 512);
            }
        }
        if uses(0, GLOBAL)
            && let Some(slot) = t.used.iter().find(|u| u.root == RootType::Constants).map(|u| u.slot)
            && let Some(Root::Constants(words)) = self.roots_ref(false).get(usize::from(slot))
            && let Some(&at) = words.get(1)
            && let Some((base, len)) = entry(0, GLOBAL).as_ref().and_then(crate::descriptor::host::buffer_range)
        {
            let at = u64::from(at);
            let _ = write!(text, "\n    ~root constants {words:08x?}: record at {at:#x} of the buffer at {base:#x} bytes {len}");
            if at + 64 <= len {
                Self::slot_words(&mut text, heap, "G", base + at, 64);
            }
        }
        text
    }

    /// Up to 512 bytes of title memory at `address` as hex words (a `~raw`
    /// line), and a `~slot` line for every word of them that names a
    /// texture view in `heap`.
    #[cfg(feature = "diagnostics")]
    fn slot_words(text: &mut String, heap: &crate::descriptor::Heap, label: &str, address: u64, len: usize) {
        use std::fmt::Write;
        let mut bytes = vec![0u8; len.min(512) & !3];
        if bytes.is_empty() || !crate::host::read_into(address as *const u8, &mut bytes) {
            let _ = write!(text, "\n    ~raw {label} at {address:#x} bytes {len}: unreadable");
            return;
        }
        let words: Vec<u32> =
            bytes.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let _ = write!(text, "\n    ~raw {label} at {address:#x} bytes {len}:");
        for w in &words {
            let _ = write!(text, " {w:08x}");
        }
        for (i, &index) in words.iter().enumerate() {
            let names = index != 0
                && heap
                    .handle(index)
                    .and_then(crate::descriptor::view)
                    .as_ref()
                    .is_some_and(crate::descriptor::host::is_texture_view);
            if names {
                text.push_str(&Self::slot_line(heap, label, i * 4, index));
            }
        }
    }

    /// One `~slot` line: where the slot number was read (`from`, byte
    /// `at`), what the title's heap holds in slot `index` with the state
    /// of that texture ([`view_state`]), what the host slot was made from,
    /// and what the queue of textures picked by index knows of it.
    #[cfg(feature = "diagnostics")]
    fn slot_line(heap: &crate::descriptor::Heap, from: &str, at: usize, index: u32) -> String {
        let title = heap.handle(index).and_then(crate::descriptor::view);
        let host: String = heap
            .host()
            .and_then(|h| h.describe_slot(index))
            .unwrap_or_else(|| "none".into())
            .chars()
            .take(90)
            .collect();
        let queue = match heap.host() {
            Some(h) => h.texture_slot_state(index, crate::frame::current()),
            None => "no host heap".into(),
        };
        format!(
            "\n    ~slot from={from}+{at:#x} slot={index} title=[{}] host=[{host}] queue=[{queue}]",
            view_state(title.as_ref())
        )
    }

    /// A mesh draw under `MUD_MESH_TEST=scissor` rasterises one pixel:
    /// the scissors before it (`on`), the title's after it.
    fn mesh_scissor(&self, list: &HostList, on: bool) {
        if mesh_test() != 2 {
            return;
        }
        if on {
            let one = RECT { left: 0, top: 0, right: 1, bottom: 1 };
            crate::draw::scissors(list, &vec![one; self.scissors.len().max(1)]);
        } else if !self.scissors.is_empty() {
            crate::draw::scissors(list, &self.scissors);
        }
    }

    /// Runs a mesh dispatch of `x` groups on the host (the title's mesh
    /// programs are one-dimensional).
    pub(crate) fn dispatch_mesh(&mut self, list: &HostList, x: u32) {
        self.window = None;
        #[cfg(feature = "diagnostics")]
        let skipped = crate::pipeline::is_skipped(self.pipeline as This);
        #[cfg(not(feature = "diagnostics"))]
        let skipped = false;
        let pipeline = (!skipped).then(|| crate::pipeline::host_pipeline(self.pipeline as This)).flatten();
        // A program that runs each console group as several host groups
        // (`mudskipper_shader::emit::USER_MESH_SPLIT`).
        let x = x.saturating_mul(pipeline.map_or(1, |p| p.mesh_split));
        #[cfg(feature = "diagnostics")]
        self.trace("mesh", x, 0);
        let ran = match pipeline {
            Some(p)
                if mesh_test() != 1
                    && mesh_kept(self.pipeline)
                    && self.prepare_with(list, p, false, true) =>
            {
                match list.list.list6() {
                    Some(l6) => {
                        #[cfg(feature = "diagnostics")]
                        list.note_op(|| self.op_text(format!("mesh {x}"), false));
                        self.mesh_scissor(list, true);
                        #[cfg(feature = "diagnostics")]
                        list.ran_indirect(p.pso.as_raw() as usize, &p.name, crate::host::indirects::DIRECT, x, &self.user);
                        // (The host takes 65,535 groups in a dimension: more is
                        // undefined there.)
                        if x > 65_535 {
                            once!(x, "a mesh dispatch of more groups than the host takes: cut");
                        }
                        if crate::reads::looking() {
                            self.reads_seen(p, false);
                        }
                        let cost = list.cost_begin(p);
                        // SAFETY: an open list with everything set.
                        unsafe { l6.DispatchMesh(x.min(65_535), 1, 1) };
                        list.cost_end(cost);
                        self.drew(list, Some(p));
                        self.mesh_scissor(list, false);
                        DRAWN.fetch_add(1, Ordering::Relaxed);
                        self.flash_direct(p, x, 0);
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        };
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            skipped_for(skip_of(skipped, pipeline.is_some(), self.pipeline));
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// For the frame recording: copies out the first level of what the pass
    /// that makes the depth pyramid wrote.
    #[cfg(feature = "diagnostics")]
    fn keep_pyramid(&self, list: &HostList) {
        use crate::descriptor::View;
        let Some(host) = crate::host::host() else { return };
        let tables = self.compute.iter().filter_map(|r| match r {
            Root::Table(at) if *at != 0 => Some(*at),
            _ => None,
        });
        let written = tables.flat_map(|at| (0..8).map(move |k| at + k * 32)).find_map(|at| {
            let mut there = [0u8; 32];
            if !crate::host::read_into(at as *const u8, &mut there) {
                return None;
            }
            match crate::descriptor::view(at)? {
                View::Unordered(resource, ..) if crate::resource::buffer_bytes(resource as This).is_none() => Some(resource as This),
                View::Placed(true, resource, desc) if resource[0] != 1 => {
                    crate::resource::texture_at(u64::from(desc[10]) | u64::from(desc[11]) << 32, &resource)
                }
                _ => None,
            }
        });
        let Some(resource) = written else { return };
        PYRAMID.store(resource as usize, Ordering::Relaxed);
        let Some(copy) = crate::resource::host_copy(resource) else { return };
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0;
        // SAFETY: a live texture; outputs for one subresource.
        unsafe {
            let desc = copy.texture.GetDesc();
            host.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
        }
        if total == 0 || total > 16 << 20 {
            return;
        }
        let Some(back) = host.read_back_pooled(total) else { return };
        let bring = |wanted: D3D12_RESOURCE_STATES| {
            if let Some((texture, before)) = list.transition(resource, wanted.0 as u32) {
                let barrier = crate::host::transition(texture, D3D12_RESOURCE_STATES(before as i32), wanted);
                // SAFETY: an open list, a live texture.
                unsafe { list.list.ResourceBarrier(&[barrier]) };
            }
        };
        bring(D3D12_RESOURCE_STATE_COPY_SOURCE);
        let buffer: &ID3D12Resource = &back;
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list, live resources.
        unsafe { list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        bring(D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let image = crate::flashrec::Image { what: "pyramid", back, levels: vec![footprint] };
        crate::flashrec::image(list.list.as_raw() as usize, image);
    }

    /// For the frame recording: copies out the pyramid's levels behind the
    /// first, as the first culling dispatch of a list finds them.
    #[cfg(feature = "diagnostics")]
    fn keep_levels(list: &HostList) {
        const LEVELS: usize = usize::MAX - 0x5d;
        let resource = PYRAMID.load(Ordering::Relaxed) as This;
        let Some(host) = crate::host::host() else { return };
        if resource.is_null() || !list.first_use(LEVELS) {
            return;
        }
        let Some(copy) = crate::resource::host_copy(resource) else { return };
        // SAFETY: a live texture.
        let desc = unsafe { copy.texture.GetDesc() };
        let levels = u32::from(desc.MipLevels).saturating_sub(1).min(12);
        if levels == 0 {
            return;
        }
        let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); levels as usize];
        let mut total = 0;
        // SAFETY: outputs for that many subresources.
        unsafe {
            host.device.GetCopyableFootprints(&desc, 1, levels, 0, Some(footprints.as_mut_ptr()), None, None, Some(&mut total));
        }
        if total == 0 || total > 16 << 20 {
            return;
        }
        let Some(back) = host.read_back_pooled(total) else { return };
        let bring = |wanted: u32| {
            let (texture, before) = list.transition(resource, wanted)?;
            let state = |s: u32| D3D12_RESOURCE_STATES(s as i32);
            // SAFETY: an open list, a live texture.
            unsafe { list.list.ResourceBarrier(&[crate::host::transition(texture, state(before), state(wanted))]) };
            Some(before)
        };
        // (Bound for the dispatch by now, in a state of its own, which it goes
        // back to; or not a texture of this list's yet, read through a slot:
        // it begins as what is copied here and goes on as what shaders read.)
        let shaders = (D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE).0 as u32;
        let before = bring(D3D12_RESOURCE_STATE_COPY_SOURCE.0 as u32).unwrap_or(shaders);
        let buffer: &ID3D12Resource = &back;
        for (i, footprint) in footprints.iter().enumerate() {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer the location never releases.
                pResource: unsafe { std::mem::transmute_copy(buffer) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 1 + i as u32 },
            };
            // SAFETY: an open list, live resources.
            unsafe { list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        }
        bring(before);
        let image = crate::flashrec::Image { what: "level", back, levels: footprints };
        crate::flashrec::image(list.list.as_raw() as usize, image);
    }

    /// For the frame recording: the buffers a culling dispatch is given.
    #[cfg(feature = "diagnostics")]
    fn culling_watched(&self, list: &HostList, name: &str) {
        if !matches!(name, "tree" | "prop" | "slod" | "pyramid" | "meshlet_args") {
            return;
        }
        let key = list.list.as_raw() as usize;
        for (slot, root) in self.compute.iter().enumerate() {
            match root {
                Root::Table(at) if *at != 0 => {
                    for k in 0..16 {
                        let mut there = [0u8; 32];
                        if !crate::host::read_into((at + k * 32) as *const u8, &mut there) {
                            break;
                        }
                        let Some(view) = crate::descriptor::view(at + k * 32) else { continue };
                        let range = match &view {
                            crate::descriptor::View::Constant(at, len) => Some((*at, u64::from(*len))),
                            view => crate::descriptor::host::buffer_range(view),
                        };
                        if let Some((at, len)) = range {
                            let kind = if matches!(view, crate::descriptor::View::Unordered(..) | crate::descriptor::View::Placed(true, ..)) { "w" } else { "" };
                            crate::flashrec::watch(key, format!("{name} {slot}.{k}{kind} of {len:#x}"), at, len);
                        }
                    }
                }
                Root::View(at) => crate::flashrec::watch(key, format!("{name} v{slot}"), *at, 256),
                _ => {}
            }
        }
    }

    /// For the frame recording: a dispatch of one of the title's culling
    /// programs, and what it is given, as the list is made.
    #[cfg(feature = "diagnostics")]
    fn culling_text(&self, name: &str, groups: [u32; 3]) -> String {
        use std::fmt::Write as _;
        let mut out = format!("cull {name} {}x{}x{}", groups[0], groups[1], groups[2]);
        for (slot, root) in self.compute.iter().enumerate() {
            let _ = match root {
                Root::None => Ok(()),
                Root::Table(at) => write!(out, " t{slot}={}", crate::flashrec::table(*at)),
                Root::Constants(words) => write!(out, " w{slot}={:x?}", &words[..words.len().min(12)]),
                Root::View(at) => write!(out, " v{slot}={}", crate::flashrec::constants(*at, 256)),
            };
            if let (Root::Table(at), "pyramid") = (root, name) {
                for k in 0..8 {
                    let shown = crate::descriptor::view_text(at + k * 32);
                    let _ = write!(out, " [{slot}.{k} {shown}]");
                }
            }
        }
        out
    }

    /// The walls trace (`crate::host::walls_trace`): one log line per
    /// frame with the draws of its main pass (four or more colour targets)
    /// by scissor rectangle, and how often each of the title's culling
    /// programs was dispatched. The title clips what it draws
    /// through a window or door to that opening's rectangle while it holds
    /// the camera to be in a room (run 182, frame 1529: 1,386 draws under
    /// `531 0 1789 1337`); in a launch without the room's walls the same
    /// shot has no such rectangle (run 187, frame 1414). The line shows
    /// the frame in which that changes.
    fn walls_census(&self, p: &HostPipeline, compute: bool) {
        const CULL: [(&str, &str); 9] = [
            ("55679a0547649d0b", "tree"),
            ("89d08e561897d4e5", "tree_imposter"),
            ("9209777e8face9dd", "grass"),
            ("17af15c4015cb4b6", "prop"),
            ("fdd56d97a806bcca", "prop_nocull"),
            ("42f717f1b4d18e94", "simple"),
            ("1c4b3c0547e3e6fa", "slod"),
            ("9146291b38ea9ce1", "meshlet_args"),
            ("42683eebec081520", "depth_pyramid_cpu_occlusion"),
        ];
        type Census = (u64, std::collections::BTreeMap<[i32; 4], u32>, [u32; 9]);
        static CENSUS: std::sync::Mutex<Census> =
            std::sync::Mutex::new((u64::MAX, std::collections::BTreeMap::new(), [0; 9]));
        let frame = crate::frame::current();
        let mut census = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
        if census.0 != frame {
            let draws: u32 = census.1.values().sum();
            if draws > 0 {
                let mut rects: Vec<([i32; 4], u32)> = census.1.iter().map(|(r, n)| (*r, *n)).collect();
                rects.sort_unstable_by_key(|r| std::cmp::Reverse(r.1));
                let scissors: Vec<String> = rects
                    .iter()
                    .take(5)
                    .map(|(r, n)| format!("{} {} {} {} x{n}", r[0], r[1], r[2], r[3]))
                    .collect();
                let counts = census.2;
                let culling: Vec<String> = CULL
                    .iter()
                    .zip(counts)
                    .filter(|(_, n)| *n > 0)
                    .map(|(c, n)| format!("{}={n}", c.1))
                    .collect();
                tracing::info!(
                    frame = census.0,
                    main_pass_draws = draws,
                    rectangles = rects.len(),
                    scissors = ?scissors,
                    culling = ?culling,
                    "walls trace: the frame's main pass by scissor rectangle, and its culling dispatches"
                );
            }
            census.0 = frame;
            census.1.clear();
            census.2 = [0; 9];
        }
        if compute {
            for (i, c) in CULL.iter().enumerate() {
                if p.stages.iter().any(|s| s.shader.hash.as_str() == c.0) {
                    census.2[i] += 1;
                }
            }
        } else if self.targets.iter().filter(|&&t| t != 0).count() >= 4 {
            let r = self.scissors.first().map_or([0; 4], |r| [r.left, r.top, r.right, r.bottom]);
            *census.1.entry(r).or_insert(0) += 1;
        }
    }

    fn roots_ref(&self, compute: bool) -> &Vec<Root> {
        if compute {
            &self.compute
        } else {
            &self.graphics
        }
    }

    /// `kept`: the entry's table keeps the title's slots though it holds
    /// constant buffers ([`State::constants_in_place`]): its constant buffers
    /// are in title memory in place, the card's to read where they are, with
    /// nothing to refresh (as for a fresh table's, `constant_raw_at`).
    fn table_entry(&mut self, list: &HostList, u: &UsedResource, compute: bool, kept: bool) {
        use crate::list::thin::Part;
        // (`MUD_THIN_PROFILE=1`: where the time goes.)
        let mut parts = crate::list::thin::Parts::start();
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
            return;
        };
        let handle = table + u64::from(u.table_offset_dwords) * 4;
        let Some(heap) = self.heap_of(handle) else {
            return;
        };
        let (Some(host), Some(index)) = (heap.host(), heap.index(handle)) else {
            return;
        };
        // SAFETY: a descriptor slot in title memory, as `mirror` reads it.
        let words = unsafe { (handle as *const [u32; 3]).read_unaligned() };
        parts.mark(Part::EntryFind);
        // A constant buffer of a table that keeps the title's slots, the slot
        // made from this very record already and its view there: `mirror`
        // would give that view at once and do nothing ([`cbv_quick`]).
        if kept && u.kind == ResourceType::Cbv {
            let same = host.made_from_live(index, words);
            cbv_kept(same);
            // (`MUD_PORT_CBV_COPIES`: a copy not in place is brought up to
            // date when the list is submitted, and kept until it has run.)
            if port_cbv_copies() {
                copy_read(list, handle);
            }
            if same && cbv_quick() {
                // (Its bytes not counted: the view is not looked at.)
                crate::port_cbv::in_place(0);
                host.slot_tabled(index);
                parts.mark(Part::EntryDone);
                return;
            }
        }
        // Made from this record already, as `mirror` would find first, and
        // gone through by this list with nothing changed since: nothing to
        // do but say so, without the view (`MUD_ENTRY_QUICK`, on; `0`:
        // the view made each time). Most entries of most draws (105,925 of
        // 185,417 a frame, play-1127-1026), each a view looked up and copied
        // for nothing (4 % of the translating threads' time).
        if !(kept && u.kind == ResourceType::Cbv)
            && memo_on()
            && crate::toggled!("MUD_ENTRY_QUICK")
            && host.made_from(index, words)
            && let Some(texture) = self.entry_done(list, u.kind, words)
        {
            if texture {
                host.texture_slot_tabled(index, true);
            } else {
                host.slot_tabled(index);
            }
            parts.mark(Part::EntryDone);
            return;
        }
        parts.mark(Part::EntryCheck);
        // The host slot is made every time (other threads make and unmake
        // slots too); only what `readable` does is remembered.
        // (`MUD_DRAW_READ_FIRST`: a texture slot made here is not put in the
        // queue of textures picked by index to be taken out below.)
        let view = if crate::descriptor::host::draw_read_first() {
            crate::descriptor::host::draw_reads(host, index, || host.mirror(index, handle, true))
        } else {
            host.mirror(index, handle, true)
        };
        parts.mark(Part::EntrySlot);
        if let Some(view) = view {
            if kept && u.kind == ResourceType::Cbv {
                crate::port_cbv::in_place(match view {
                    View::Constant(_, size) => size,
                    _ => 0,
                });
                host.slot_tabled(index);
                return;
            }
            self.entry_readable(list, u.kind, handle, words, &view);
            // (Diagnostics, `MUD_BLANK_READS=1`: a texture the draw reads
            // that shows the gray stand-in or nothing.)
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::blank_reads_on() && crate::descriptor::host::is_texture_view(&view) {
                // (Or a copy whose last upload read zeros: black too.)
                match host.slot_blank(index) {
                    Some(gray) => crate::descriptor::host::blank_read(&view, u8::from(gray)),
                    None if host.slot_shows_zero_copy(index) => crate::descriptor::host::blank_read(&view, 2),
                    None => {}
                }
            }
            // (Diagnostics, `MUD_VOLUME_WRITERS=1`: the memory an unordered
            // view bound here lets the shader write.)
            #[cfg(feature = "diagnostics")]
            if u.kind == ResourceType::Uav {
                crate::volwrite::table_uav(&view);
            }
            // Up to date by this draw: not the texture pass's to make.
            if crate::descriptor::host::is_texture_view(&view) {
                host.texture_slot_tabled(index, true);
            } else {
                host.slot_tabled(index);
            }
        }
        parts.mark(Part::EntryMade);
    }

    /// [`State::constants_in_place`] without port 5 (shaders read constant
    /// buffers through constant buffer views): every constant buffer the
    /// table names is in title memory in place and on 256 bytes, so the view
    /// `table_entry`'s mirror makes in the title's slot is the host's as
    /// well, read where the title wrote it when the list runs (the title's
    /// constant ring is written once per allocation, and a page is used
    /// again only after the card is past it). With the title's constant
    /// buffers put on 256 bytes (`MUD_TITLE_CBV_ALIGN`, the loader),
    /// most tables with constant buffers stay direct; without, the few on
    /// 256 bytes by chance do.
    fn constants_direct(&self, group: &TableGroup, compute: bool) -> Result<(), crate::port_cbv::Afresh> {
        use crate::port_cbv::Afresh;
        if !group.indexed.is_empty() {
            return Err(Afresh::Indexed);
        }
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(group.slot)) else {
            return Err(Afresh::Heap);
        };
        let Some(heap) = self.heap_of(table).filter(|h| !h.samplers()) else {
            return Err(Afresh::Heap);
        };
        let Some(host) = heap.host() else {
            return Err(Afresh::Heap);
        };
        for u in group.entries.iter().filter(|u| u.kind == ResourceType::Cbv) {
            let handle = table + u64::from(u.table_offset_dwords) * 4;
            let Some(index) = heap.index(handle).filter(|&i| i < host.count()) else {
                return Err(Afresh::Slot);
            };
            let Some(View::Constant(address, size)) = crate::descriptor::view(handle).filter(|v| matches!(v, View::Constant(_, size) if *size > 0)) else {
                return Err(Afresh::View);
            };
            // (The copy lent, `crate::shadow::find_with`.)
            let fits = crate::shadow::find_with(address, u64::from(size), |shadow| {
                if !shadow.in_place() {
                    Err(Afresh::NotInPlace)
                } else if !shadow.gpu(address).is_multiple_of(256) {
                    Err(Afresh::Unaligned)
                } else if !host.shows_or_unmade(index, handle, &shadow.buffer) {
                    Err(Afresh::Stale)
                } else {
                    Ok(())
                }
            });
            fits.unwrap_or(Err(Afresh::NotInPlace))?;
        }
        Ok(())
    }

    /// Whether a table holding constant buffers can keep the title's own
    /// slots, as tables without them do (renderer port 5,
    /// [`crate::port_cbv::tables_on`]): every constant buffer it names is in
    /// title memory in place, on 16 bytes, in a slot of the host's range that
    /// has a raw twin; and the shader picks none of its slots by index. Then
    /// the title slot's raw twin, made by `table_entry`'s mirror, shows the
    /// very bytes a fresh slot's would, and nothing is copied either way.
    /// Whatever else (another heap, a slot past the host's, a buffer copied as
    /// before, a title slot made earlier from the same record with another
    /// copy than the one found now): afresh, as before, and why.
    fn constants_in_place(&self, group: &TableGroup, compute: bool) -> Result<(), crate::port_cbv::Afresh> {
        use crate::port_cbv::Afresh;
        if !group.indexed.is_empty() {
            return Err(Afresh::Indexed);
        }
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(group.slot)) else {
            return Err(Afresh::Heap);
        };
        let Some(heap) = self.heap_of(table) else {
            return Err(Afresh::Heap);
        };
        if heap.samplers() {
            return Err(Afresh::Heap);
        }
        let Some(host) = heap.host() else {
            return Err(Afresh::Heap);
        };
        for u in group.entries.iter().filter(|u| u.kind == ResourceType::Cbv) {
            let handle = table + u64::from(u.table_offset_dwords) * 4;
            let Some(index) = heap.index(handle).filter(|&i| i < host.count() && host.has_twin(i)) else {
                return Err(Afresh::Slot);
            };
            let Some(View::Constant(address, size)) = crate::descriptor::view(handle).filter(|v| matches!(v, View::Constant(_, size) if *size > 0)) else {
                return Err(Afresh::View);
            };
            // (The copy lent, `crate::shadow::find_with`.)
            // (`MUD_PORT_CBV_COPIES`: or a copy not in place, a title buffer
            // object's or a window of title memory, which `table_entry` has
            // the list bring up to date.)
            let fits = crate::shadow::find_with(address, u64::from(size), |shadow| {
                // (`MUD_RT_CBV_COPY`: a replaced RT stage's constant buffer
                // in ported memory is copied at submission, as the tables
                // that do not keep their slots are, not read from the twin.)
                let rt_copy = crate::rt::bind::rt_cbv_copy() && shadow.in_place() && crate::port::holds(address, u64::from(size));
                if rt_copy || !shadow.in_place() && !port_cbv_copies() {
                    Err(Afresh::NotInPlace)
                } else if !crate::descriptor::host::constant_raw_fits(&shadow.buffer, shadow.gpu(address)) {
                    Err(Afresh::Unaligned)
                } else if !host.shows_or_unmade(index, handle, &shadow.buffer) {
                    Err(Afresh::Stale)
                } else {
                    if !shadow.in_place() {
                        CBV_COPIES[0].fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(())
                }
            });
            let fits = fits.unwrap_or(Err(Afresh::NotInPlace));
            crate::rt::bind::note_rt_constant(address, size, fits.is_ok());
            // (`MUD_CBV_AFRESH_WHY=1`: why, survey W3.)
            if matches!(fits, Err(Afresh::NotInPlace)) && crate::waste::afresh_why() {
                crate::waste::not_in_place(address, size);
            }
            fits?;
        }
        Ok(())
    }

    /// [`readable`] for the table entry at `handle`, which held `words`
    /// before its host slot was made from it, unless this list went through
    /// the same record for the same reader with nothing changed since
    /// ([`memo_on`]). A draw of the world names a dozen such entries, and
    /// the next draw the same ones: each a texture's host copy, its upload,
    /// its twin and its state looked up again, or a buffer's copy found and
    /// its range noted again, to find all of it as the last draw left it.
    ///
    /// What it went through is kept by the record words (another view
    /// written into the slot is another record), the kind the shader reads
    /// it as, whether the shader stores, and the depth target the draw only
    /// tests, which is all `readable` goes by besides the view; and with
    /// when ([`MemoStamp`]): the list's epoch after it (what it changed
    /// itself it need not do again; anything else that changes the list
    /// moves the epoch), the tables of copies and the moment before.
    /// Whether this list went through the record `words` at `handle` for
    /// the same reader with nothing changed since ([`State::entry_readable`]'s
    /// memo, counted as found): then whether its view is a texture's.
    fn entry_done(&mut self, list: &HostList, kind: ResourceType, words: [u32; 3]) -> Option<bool> {
        let tested = TESTED_DEPTH.get();
        let key = (words, kind, STORES.get(), tested.0);
        let &(stamp, depth, texture) = self.entries_ready.get(&key)?;
        let now = MemoStamp::now(list);
        if stamp != now {
            // (`MUD_THIN_PROFILE=1`: which part of the stamp moved, survey W11.)
            if crate::list::thin::profiling_on() {
                crate::waste::memo_stale(stamp.epoch != now.epoch, stamp.copies != now.copies, stamp.moment != now.moment);
            }
            return None;
        }
        if depth {
            TESTED_DEPTH.set((tested.0, true));
        }
        memo_count(Memo::Entry, true);
        Some(texture)
    }

    fn entry_readable(&mut self, list: &HostList, kind: ResourceType, handle: u64, words: [u32; 3], view: &View) {
        let found = self.entry_readable_memo(list, kind, handle, words, view);
        memo_count(Memo::Entry, found);
    }

    /// [`State::entry_readable`] uncounted: whether the memo found it done.
    fn entry_readable_memo(&mut self, list: &HostList, kind: ResourceType, handle: u64, words: [u32; 3], view: &View) -> bool {
        entry_readable_in(&mut self.entries_ready, list, kind, handle, words, view)
    }

    /// What a draw reads of the entry at `handle` of a table made afresh or
    /// found made in its list, made readable ([`table_readable_in`] with this
    /// list's memo; `MUD_TABLE_READ_MEMO`). `words`: the record `view` was
    /// taken from ([`crate::descriptor::view_of_record`]).
    fn table_readable(&mut self, list: &HostList, kind: ResourceType, handle: u64, words: [u32; 3], view: &View) {
        table_readable_in(&mut self.entries_ready, list, kind, handle, words, view);
    }

    /// [`root_view`], unless this list brought the same root view up to date
    /// with nothing changed since ([`memo_on`]): the copy found is the one
    /// found before, and its range is noted already. A copy in upload
    /// memory is made every time.
    fn root_view_ready(&mut self, list: &HostList, address: u64, srv: bool, size: u64) -> Option<u64> {
        let now = MemoStamp::now(list);
        let known = self.root_views.iter().position(|r| (r.0, r.1, r.5) == (address, srv, size));
        if memo_on()
            && let Some(&(_, _, stamp, gpu, _len, _)) = known.map(|at| &self.root_views[at])
            && stamp == now
        {
            #[cfg(feature = "diagnostics")]
            crate::book::root(gpu, _len);
            memo_count(Memo::RootView, true);
            return Some(gpu);
        }
        let found = root_view(list, address, srv, size);
        memo_count(Memo::RootView, false);
        let kept = found
            .filter(|&(_, len)| len != 0)
            .map(|(gpu, len)| (address, srv, MemoStamp { epoch: list.epoch(), ..now }, gpu, len, size));
        match (known, kept) {
            (Some(at), Some(kept)) => self.root_views[at] = kept,
            (Some(at), None) => {
                self.root_views.swap_remove(at);
            }
            (None, Some(kept)) => {
                // (A few a draw: the oldest go first.)
                if self.root_views.len() >= ROOT_VIEWS_KEPT {
                    self.root_views.remove(0);
                }
                self.root_views.push(kept);
            }
            (None, None) => {}
        }
        found.map(|(gpu, _)| gpu)
    }

    /// Sets root parameter `param` to the view or one-view table at `gpu`
    /// on the host list, unless it holds that already ([`HostArgs`]).
    fn set_root_view(&mut self, list: &HostList, compute: bool, param: u32, kind: RootKind, gpu: u64) {
        if self.host_args[usize::from(compute)].holds(param, HostArg::View(kind, gpu)) {
            return;
        }
        let l = list.list.quiet();
        let table = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu };
        // SAFETY: an open list; the callers say what lives at `gpu`.
        unsafe {
            match (compute, kind) {
                (false, RootKind::Cbv) => l.SetGraphicsRootConstantBufferView(param, gpu),
                (false, RootKind::Srv) => l.SetGraphicsRootShaderResourceView(param, gpu),
                (false, RootKind::Uav) => l.SetGraphicsRootUnorderedAccessView(param, gpu),
                (false, RootKind::Table) => l.SetGraphicsRootDescriptorTable(param, table),
                (true, RootKind::Cbv) => l.SetComputeRootConstantBufferView(param, gpu),
                (true, RootKind::Srv) => l.SetComputeRootShaderResourceView(param, gpu),
                (true, RootKind::Uav) => l.SetComputeRootUnorderedAccessView(param, gpu),
                (true, RootKind::Table) => l.SetComputeRootDescriptorTable(param, table),
            }
        }
    }

    /// The descriptors a shader reads through tables. Tables holding a
    /// constant buffer are made afresh for the draw in dynamic slots, with
    /// the constant data copied to upload memory when the list is
    /// submitted: the host wants constant buffers 256-byte aligned, the
    /// console only 16. Returns those tables' new byte offsets by root
    /// parameter; the other tables' slots are made from the title's.
    ///
    /// Within a list, the same table holding the same descriptors is made
    /// once: its constant data is copied at submission either way, and the
    /// big tables the world binds would otherwise take hundreds of slots per
    /// draw, wrapping the dynamic slots onto lists not yet submitted.
    pub(crate) fn tables(
        &mut self,
        list: &HostList,
        plan: &TablePlan,
        compute: bool,
    ) -> Few<(u8, u32), 16> {
        use crate::list::thin::Part;
        // (`MUD_THIN_PROFILE=1`: where the time goes.)
        let mut parts = crate::list::thin::Parts::start();
        // (Diagnostics, `MUD_ENTRY_WATCH`: what the watched entries show,
        // whichever way their tables are made below: tables made afresh do
        // not go entry by entry through `table_entry`, run CG1.)
        // (Diagnostics, `MUD_ENTRY_FIND`: every program's entries, and the
        // ones it picks by a root constant, that show the addresses asked.)
        #[cfg(feature = "diagnostics")]
        {
            let watched = crate::capture::entry_watched();
            let finding = crate::capture::entry_finding();
            if watched || finding {
                for group in &plan.groups {
                    let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(group.slot)) else { continue };
                    for u in &group.entries {
                        let handle = table + u64::from(u.table_offset_dwords) * 4;
                        let view = crate::descriptor::view(handle);
                        if watched {
                            let index = self.heap_of(handle).and_then(|h| h.index(handle)).unwrap_or(u32::MAX);
                            crate::capture::entry_seen(u.table_offset_dwords * 4, u.user_data, index, view.as_ref());
                        }
                        if finding {
                            crate::capture::entry_find(u.table_offset_dwords * 4, u.user_data, false, view.as_ref());
                        }
                    }
                    if finding {
                        let user_data = group.entries.first().map_or(group.slot, |u| u.user_data);
                        for index in &group.indexed {
                            let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                            let k = index.byte_offset.wrapping_add(constant << index.shift) / 32;
                            let handle = table + u64::from(k) * 32;
                            crate::capture::entry_find(k * 32, user_data, true, crate::descriptor::view(handle).as_ref());
                        }
                    }
                }
            }
        }
        let mut fresh = [0u64; 4];
        // Tables with constant buffers that keep the title's slots (port 5).
        let mut kept_mask = [0u64; 4];
        let selected_slot = |mask: &[u64; 4], slot: u8| mask[usize::from(slot / 64)] & (1u64 << (slot % 64)) != 0;
        let tables_on = crate::port_cbv::tables_on();
        for group in &plan.groups {
            let slot = group.slot;
            let in_place = if group.has_cbv && tables_on {
                Some(self.constants_in_place(group, compute))
            } else if group.has_cbv && cbv_direct() && !crate::port_cbv::on() {
                Some(self.constants_direct(group, compute))
            } else {
                None
            };
            let kept = in_place == Some(Ok(()));
            // (Afresh anyway: not looked at.)
            let past_host = !(group.has_cbv && !kept)
                && match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::Table(table)) => self.heap_of(table).is_some_and(|heap| {
                        heap.host()
                            .is_some_and(|host| group.needs_snapshot(heap, host.count(), table))
                    }),
                    _ => false,
                };
            let needs_snapshot = (group.has_cbv && !kept) || past_host;
            match in_place {
                Some(Ok(())) if !past_host => {
                    crate::port_cbv::table_direct();
                    self.table_counts[3] += 1;
                    kept_mask[usize::from(slot / 64)] |= 1u64 << (slot % 64);
                }
                Some(Ok(())) => crate::port_cbv::table_afresh(crate::port_cbv::Afresh::Span),
                Some(Err(why)) => crate::port_cbv::table_afresh(why),
                None => {}
            }
            if needs_snapshot {
                fresh[usize::from(slot / 64)] |= 1u64 << (slot % 64);
            }
        }
        for &(g, e) in &plan.direct {
            let group = &plan.groups[g];
            if !selected_slot(&fresh, group.slot) {
                self.table_entry(list, &group.entries[e], compute, selected_slot(&kept_mask, group.slot));
            }
        }
        let mut made = Few::default();
        parts.mark(Part::TablesDirect);
        for group in &plan.groups {
            let slot = group.slot;
            if !selected_slot(&fresh, slot) {
                continue;
            }
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
                continue;
            };
            let entries = &group.entries;
            let Some(heap) = self.heap_of(table) else {
                continue;
            };
            if heap.samplers() || (table - heap.start) % 32 != 0 {
                continue;
            }
            let Some(host) = heap.host() else {
                continue;
            };
            let mut selected: Vec<u32> = group
                .indexed
                .iter()
                .map(|index| {
                    let constant = self.user_value(
                        compute,
                        index.constant_slot,
                        RootType::Constants,
                        index.constant_dword,
                    );
                    // The shader adds i32 byte offsets and shifts by 5.
                    index.byte_offset.wrapping_add(constant << index.shift) / 32
                })
                .collect();
            selected.sort_unstable();
            selected.dedup();
            let n = (group.max_dword / 8).max(selected.last().copied().unwrap_or(0)) + 1;
            let last = table.checked_add(u64::from(n - 1) * 32);
            if n > crate::descriptor::host::DYNAMIC
                || last.and_then(|handle| heap.index(handle)).is_none()
            {
                once!(slot, n, "fresh descriptor table exceeds the available span");
                continue;
            }
            let list_views = crate::descriptor::host::list_views();
            let holds = crate::descriptor::host::list_holds();
            // A table of a shape made before in this list may be made from
            // its template (`crate::descriptor::host::Template`): with the
            // list's views kept and what they show held by the list.
            let templates = list_views
                && holds
                && !group.cbvs.is_empty()
                && n <= crate::descriptor::host::TEMPLATE_MOST
                && crate::descriptor::host::table_templates();
            // SAFETY: descriptor slots in title memory.
            let read = |at: u64| unsafe { (at as *const [u32; 3]).read_unaligned() };
            // The table and what its entries hold (record words); its shape.
            let (key, shape) = table_keys(table, n, templates.then_some(&group.cbvs[..]), read);
            // Who reads of it, and as what, as far as [`readable`] goes by it.
            let reader = (std::ptr::from_ref(plan) as usize, plan.direct.len(), STORES.get(), TESTED_DEPTH.get().0);
            let part = self.part;
            parts.mark(Part::TablesKeys);
            if let Some(known) = self.fresh_tables.get_mut(&key).filter(|known| known.part == part || !made_before_a_cut(crate::toggled!("MUD_CUT_TABLES"))) {
                let first = known.first;
                self.table_counts[1] += 1;
                // This reader had it brought up to date, and nothing in the
                // list changed since: nothing to do again.
                let once = ready_once() && selected.is_empty() && !group.has_uav;
                if once
                    && known.epoch == list.epoch()
                    && let Some((_, depth)) = known.ready.iter().find(|(r, _)| *r == reader)
                {
                    if *depth {
                        TESTED_DEPTH.set((reader.3, true));
                    }
                    made.push((slot, first * 32));
                    parts.mark(Part::TablesSkipped);
                    continue;
                }
                let depth_before = TESTED_DEPTH.get();
                TESTED_DEPTH.set((depth_before.0, false));
                // (`MUD_TABLE_READ_MEMO`: through the list's memo of entries;
                // the record read once, for its key and its view.)
                for u in entries.iter().filter(|u| u.kind != ResourceType::Cbv) {
                    let handle = table + u64::from(u.table_offset_dwords) * 4;
                    if let Some(words) = crate::descriptor::record_at(handle)
                        && let Some(view) = crate::descriptor::view_of_record(words)
                    {
                        self.table_readable(list, u.kind, handle, words, &view);
                    }
                }
                for k in selected {
                    if group.entry(k).is_some() {
                        continue;
                    }
                    let handle = table + u64::from(k) * 32;
                    if let Some(words) = crate::descriptor::record_at(handle)
                        && let Some(view) = crate::descriptor::view_of_record(words)
                        && let Some(kind) = view_kind(&view)
                    {
                        self.table_readable(list, kind, handle, words, &view);
                    }
                }
                let depth = TESTED_DEPTH.get().1;
                TESTED_DEPTH.set((depth_before.0, depth_before.1 || depth));
                if once && let Some(known) = self.fresh_tables.get_mut(&key) {
                    // (The epoch as it is now: what this changed itself it
                    // need not do again.)
                    let epoch = list.epoch();
                    if known.epoch != epoch {
                        known.epoch = epoch;
                        known.ready.clear();
                    }
                    if known.ready.len() < 16 {
                        known.ready.push((reader, depth));
                    }
                }
                made.push((slot, first * 32));
                parts.mark(Part::TablesChecked);
                continue;
            }
            if self.recording == 0 {
                static NEXT: AtomicU64 = AtomicU64::new(1);
                self.recording = NEXT.fetch_add(1, Ordering::Relaxed);
            }
            let recording = self.recording;
            // A template of this shape made in this list, if every slot of it
            // that is a constant buffer holds one now (made for this draw,
            // as afresh; the shape leaves out the records of those the
            // shader reads as constant buffers).
            let mut constants = Few::<(u32, u64, u32), 4>::default();
            let found = shape.and_then(|shape| host.template(recording, shape));
            let had = found.is_some();
            let template = found
                .filter(|t| t.cbvs[..] == group.cbvs[..] && t.places.len() == n as usize)
                .filter(|t| {
                    (0..n).zip(t.places.iter()).filter(|(_, p)| **p == Place::Constant).all(|(k, _)| {
                        match crate::descriptor::view(table + u64::from(k) * 32) {
                            Some(View::Constant(address, size)) => {
                                constants.push((k, address, size));
                                true
                            }
                            _ => false,
                        }
                    })
                });
            match (shape.is_some(), had, template.is_some()) {
                (false, ..) => self.template_why[0] += 1,
                (true, false, _) => self.template_why[1] += 1,
                (true, true, false) => self.template_why[2] += 1,
                _ => {}
            }
            let Some(first) = host.dynamic(n) else {
                // No room: the draw must not run with the title's own
                // offsets (slots never made for it); `bind` drops it.
                made.push((slot, u32::MAX));
                parts.mark(Part::TablesMade);
                continue;
            };
            self.fresh_tables.insert(key, FreshTable { first, epoch: 0, ready: Vec::new(), part });
            self.dynamic
                .push((std::ptr::from_ref(heap) as usize, first, n));
            if holds && crate::descriptor::host::null_released() {
                self.nulled.push((std::ptr::from_ref(heap) as usize, first, n));
            }
            // The title's own slots of this table: what the draw reads of
            // them it brings up to date here, in the dynamic slots.
            let title_first = heap.index(table).filter(|first| first + n <= host.count());
            // From the template: its descriptors copied whole, its constant
            // buffers made, and what the draw reads brought up to date as for
            // a table made afresh; its title slots noted a table's (the
            // template's table lay elsewhere in the title's heap).
            if let (Some(template), Some(shape)) = (&template, shape)
                && host.template_copy(recording, shape, template, first)
            {
                self.table_counts[2] += 1;
                for &(k, address, size) in constants.iter() {
                    fresh_constant(list, heap, host, first + k, address, size, holds.then_some(&mut self.held));
                }
                if let Some(title) = title_first {
                    for k in (0..n).filter(|&k| n <= 64 || group.entry(k).is_some()) {
                        host.slot_tabled(title + k);
                    }
                }
                for (k, place) in (0..n).zip(template.places.iter()) {
                    let Place::Listed(words) = *place else { continue };
                    match crate::descriptor::host::listed_known(recording, words) {
                        Some(listed) => listed_ready(list, host, group, &selected, title_first, table, recording, k, words, listed, &mut self.entries_ready),
                        // (Not there: brought up to date as a table found made.)
                        None => {
                            let kind = group.entry(k).map(|u| u.kind);
                            let handle = table + u64::from(k) * 32;
                            if let Some(view) = crate::descriptor::view(handle)
                                && let Some(kind) = kind.or_else(|| selected.binary_search(&k).ok().and_then(|_| view_kind(&view)))
                            {
                                let tested = TESTED_DEPTH.get();
                                TESTED_DEPTH.set((tested.0, false));
                                readable(list, kind, &view);
                                let depth = TESTED_DEPTH.get().1;
                                TESTED_DEPTH.set((tested.0, tested.1 || depth));
                            }
                        }
                    }
                }
                made.push((slot, first * 32));
                parts.mark(Part::TablesMade);
                continue;
            }
            self.table_counts[0] += 1;
            // They are such a table's, whatever they hold. (Of a big one,
            // which may lie over slots shaders pick by index, only the ones
            // the shader names.)
            if let Some(title) = title_first {
                for k in (0..n).filter(|&k| n <= 64 || group.entry(k).is_some()) {
                    host.slot_tabled(title + k);
                }
            }
            // What each slot is made of, for a template of the table while
            // all of them can be in one: views this list keeps, constant
            // buffers, and nothing where the shader names nothing.
            let mut places = std::mem::take(&mut self.template_places);
            places.clear();
            let mut whole = shape.is_some();
            // The whole range: a shader may index past the entries its
            // used-resource list names (descriptor arrays).
            for k in 0..n {
                let index = first + k;
                // A view this list has made before: its descriptor copied,
                // and nothing more if nothing changed in the list since.
                if list_views
                    && let Some(words) = crate::descriptor::record_at(table + u64::from(k) * 32)
                    && let Some(listed) = host.make_listed(recording, words, index, holds.then_some(&mut self.held))
                {
                    listed_ready(list, host, group, &selected, title_first, table, recording, k, words, listed, &mut self.entries_ready);
                    if whole {
                        places.push(Place::Listed(words));
                    }
                    continue;
                }
                let used = group.entry(k);
                // (The record read once: `crate::descriptor::view` of it, and
                // the memo's key with `MUD_TABLE_READ_MEMO`.)
                let words = crate::descriptor::record_at(table + u64::from(k) * 32);
                match words.and_then(crate::descriptor::view_of_record) {
                    Some(View::Constant(address, size)) => {
                        fresh_constant(list, heap, host, index, address, size, holds.then_some(&mut self.held));
                        if whole {
                            places.push(Place::Constant);
                        }
                    }
                    Some(view) => {
                        whole = false;
                        let made = host.make_at(index, &view);
                        let kind = used.map(|u| u.kind).or_else(|| {
                            selected.binary_search(&k).ok().and_then(|_| view_kind(&view))
                        });
                        // (Not made: counted for renderer port 5's line.)
                        if made != crate::descriptor::host::SlotMade::Made && crate::descriptor::host::is_texture_view(&view) {
                            crate::port_cbv::fresh_not_made(made, &view, kind.is_some());
                        }
                        if let Some(kind) = kind
                            && let Some(words) = words
                        {
                            self.table_readable(list, kind, table + u64::from(k) * 32, words, &view);
                        }
                        // The title's slot is a table's: out of the queue
                        // of textures picked by index if the draw read it
                        // (its texture is up to date now), and made in
                        // place as the texture pass would have made it,
                        // for a shader that picks it by index all the same.
                        if let Some(title) = title_first
                            && crate::descriptor::host::is_texture_view(&view)
                        {
                            host.texture_slot_tabled(title + k, kind.is_some());
                            if kind.is_some() {
                                host.mirror_after(list, title + k, table + u64::from(k) * 32);
                            }
                        }
                    }
                    None => {
                        host.make_null(index);
                        whole &= used.is_none();
                        if whole {
                            places.push(Place::Null);
                        }
                        if used.is_some() {
                            once!(slot, "a table entry without a view");
                        }
                    }
                }
            }
            // A template of it, if every slot can be in one, the shader's
            // constant buffers are constant buffers, and the records are
            // still those the table was keyed and made by (the title
            // rewrites records whenever it likes: a template of a record
            // rewritten meanwhile might show another view than its words).
            if shape.is_some() && !whole {
                self.template_why[3] += 1;
            }
            if whole
                && let Some(shape) = shape
                && places.len() == n as usize
                && group.cbvs.iter().all(|&k| places.get(k as usize) == Some(&Place::Constant))
                && table_keys(table, n, None, read).0 == key
                && (0..n).zip(&places).all(|(k, place)| match place {
                    Place::Listed(words) => crate::descriptor::record_at(table + u64::from(k) * 32) == Some(*words),
                    Place::Constant | Place::Null => true,
                })
            {
                if !host.template_make(recording, shape, &group.cbvs, &places) {
                    self.template_why[5] += 1;
                }
            } else if whole && shape.is_some() {
                self.template_why[4] += 1;
            }
            self.template_places = places;
            made.push((slot, first * 32));
            parts.mark(Part::TablesMade);
        }
        made
    }

    /// The first draws, at debug level: what they bind and read
    /// (diagnostics builds).
    #[cfg(feature = "diagnostics")]
    fn trace(&self, kind: &str, count: u32, first: u32) {
        static TRACED: AtomicU64 = AtomicU64::new(0);
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let listed = crate::capture::listed(crate::queue::presented() + 1);
        let logged = listed || TRACED.fetch_add(1, Ordering::Relaxed) < 64;
        let targets: Vec<String> = self
            .targets
            .iter()
            .filter_map(|&t| crate::resource::host_made(t as This))
            .map(|t| {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                format!("{}x{} f{}", d.Width, d.Height, d.Format.0)
            })
            .collect();
        let v = self.vertex[0];
        let line = format!(
            "{kind} {count} from {first} topology {} pipeline {:#x} targets {targets:?} vb {:#x}+{} stride {} reads {:?}",
            self.topology,
            self.pipeline,
            v.address,
            v.size,
            v.stride,
            self.reads(false)
        );
        if logged {
            tracing::debug!("draw {line}");
        }
        let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
        if frame.len() < 256 {
            frame.push(line);
        }
    }

    /// What a draw's shaders read, one line per used resource (diagnostics
    /// builds).
    #[cfg(feature = "diagnostics")]
    fn reads(&self, compute: bool) -> Vec<String> {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return vec!["no host pipeline".into()];
        };
        let mut out = Vec::new();
        for stage in &p.stages {
            let t = stage.translated();
            for u in &t.used {
                let what = match (u.root, self.roots_ref(compute).get(usize::from(u.slot))) {
                    (RootType::Table, Some(Root::Table(table))) => {
                        let handle = table + u64::from(u.table_offset_dwords) * 4;
                        describe(crate::descriptor::view(handle).as_ref())
                    }
                    (root, _) => format!("{root:?}"),
                };
                out.push(format!(
                    "{} {:?} s{}+{}: {what}",
                    stage.shader.hash, u.kind, u.slot, u.table_offset_dwords
                ));
            }
        }
        out
    }

    pub(crate) fn draw(
        &mut self,
        list: &HostList,
        vertices: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) {
        self.window = None;
        #[cfg(feature = "diagnostics")]
        self.trace("draw", vertices, first);
        #[cfg(feature = "diagnostics")]
        let skipped = crate::pipeline::is_skipped(self.pipeline as This);
        #[cfg(not(feature = "diagnostics"))]
        let skipped = false;
        let pipeline = (!skipped).then(|| crate::pipeline::host_pipeline(self.pipeline as This)).flatten();
        let ran = match pipeline {
            Some(p) if self.prepare_with(list, p, false, false) => {
                // A pipeline with the rectangle geometry stage draws the title's
                // vertices as they are; any other gets its rectangles expanded.
                let rects = self.topology == RECTANGLES && !p.rects;
                if !rects || self.rectangles(list, p, vertices, first) {
                    // Rectangles were expanded into their own vertex buffers.
                    let (count, from) = if rects {
                        (vertices / 3 * 6, 0)
                    } else {
                        (vertices, first)
                    };
                    #[cfg(feature = "diagnostics")]
                    list.note_op(|| self.op_text(format!("draw {count}x{instances}"), false));
                    // The title's UI composite is a triangle over the screen: frame
                    // generation's HUD-less picture is taken right before it.
                    if vertices == 3 && instances == 1 {
                        self.before_ui_composite(list, p);
                        // NVIDIA: the camera for DLSS frame generation, from
                        // the velocity pass (`crate::nv::fg_camera`).
                        if crate::nv::fg_camera::wanted()
                            && let Some(Root::Table(table)) = self.graphics.get(1)
                            && let Some(v) = self.viewports.first()
                        {
                            crate::nv::fg_camera::draw(p, *table, [v.Width, v.Height]);
                        }
                        // GDFG: the same camera for our own in-between frames
                        // (`crate::fgcamera`, `MUD_FRAMEGEN_CAMERA`).
                        if crate::live::FRAMEGEN.get()
                            && crate::fgcamera::on()
                            && let Some(Root::Table(table)) = self.graphics.get(1)
                            && let Some(v) = self.viewports.first()
                        {
                            crate::fgcamera::draw(p, *table, [v.Width, v.Height]);
                        }
                    }
                    if crate::reads::looking() {
                        self.reads_seen(p, false);
                    }
                    let cost = list.cost_begin(p);
                    // SAFETY: an open list with everything set.
                    unsafe {
                        list.list
                            .DrawInstanced(count, instances, from, first_instance)
                    };
                    list.cost_end(cost);
                    self.drew(list, Some(p));
                    DRAWN.fetch_add(1, Ordering::Relaxed);
                    self.flash_direct(p, count, instances);
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            skipped_for(skip_of(skipped, pipeline.is_some(), self.pipeline));
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// Before a draw of the title's UI composite (both its programs, its
    /// first target the presented picture's): frame generation takes the
    /// picture as it is, without the UI (`crate::framegen::capture_hudless`).
    fn before_ui_composite(&self, list: &HostList, p: &HostPipeline) {
        if !p.is_ui_composite {
            return;
        }
        let Some(&target) = self.targets.first() else { return };
        if let Some(texture) = crate::resource::host_resource(target as This) {
            crate::framegen::capture_hudless(list, target as This, texture);
        }
    }

    /// Binds vertex buffers holding the rectangles of vertices `first..first
    /// + count` as triangles, made when the list is submitted.
    fn rectangles(&mut self, list: &HostList, p: &HostPipeline, count: u32, first: u32) -> bool {
        // The host list's vertex buffers are these from here on, not the
        // ones `prepare_with` gave it.
        self.host_vertex = None;
        let rects = u64::from(count / 3);
        for slot in 0..32 {
            let elements: Vec<(u32, u32)> = p
                .inputs
                .iter()
                .filter(|e| e.slot == slot && !e.per_instance)
                .map(|e| (e.offset, e.format))
                .collect();
            if elements.is_empty() {
                continue;
            }
            let v = self.vertex[slot as usize];
            let stride = u64::from(v.stride);
            let from = v.address + u64::from(first) * stride;
            if v.address == 0
                || stride == 0
                || u64::from(first + count) * stride > u64::from(v.size)
                || crate::shadow::find(from, rects * 3 * stride).is_none()
            {
                once!(slot, "rectangle vertices outside their buffer");
                return false;
            }
            let Some((gpu, to)) = list.scratch(rects * 6 * stride) else {
                return false;
            };
            let (from, to, stride) = (from as usize, to as usize, stride as usize);
            let n = rects as usize;
            list.defer_host_read(from, n * 3 * stride, move || {
                // The vertices are read through the kernel, at submission; in
                // place only if that fails, with no change of mapping under
                // the read (see `crate::watch::title_memory_reading`): while
                // the world streams a change is under way most of the time,
                // and this is the thread that submits.
                let mut read = vec![0u8; n * 3 * stride];
                let held = (!crate::host::read_into(from as *const u8, &mut read))
                    .then(|| crate::watch::title_memory_reading_at(from, read.len()));
                // SAFETY: the vertices lie in a title buffer (checked when
                // recorded) and the scratch memory is the list's.
                let (src, dst) = unsafe {
                    (
                        if held.is_some() { std::slice::from_raw_parts(from as *const u8, n * 3 * stride) } else { &read[..] },
                        std::slice::from_raw_parts_mut(to as *mut u8, n * 6 * stride),
                    )
                };
                crate::primitive::expand_rects(src, dst, stride, &elements);
            });
            let view = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: gpu,
                SizeInBytes: (rects * 6 * stride as u64) as u32,
                StrideInBytes: v.stride,
            };
            // SAFETY: an open list; the view names live scratch memory.
            unsafe { list.list.quiet().IASetVertexBuffers(slot, Some(&[view])) };
        }
        true
    }

    pub(crate) fn draw_indexed(
        &mut self,
        list: &HostList,
        indices: u32,
        instances: u32,
        first: u32,
        base: i32,
        first_instance: u32,
    ) {
        self.window = None;
        #[cfg(feature = "diagnostics")]
        self.trace("indexed", indices, first);
        #[cfg(feature = "diagnostics")]
        let skipped = crate::pipeline::is_skipped(self.pipeline as This);
        #[cfg(not(feature = "diagnostics"))]
        let skipped = false;
        let pipeline = (!skipped).then(|| crate::pipeline::host_pipeline(self.pipeline as This)).flatten();
        // Indexed rectangles are drawn by the rectangle geometry stage
        // alone (nothing expands them on the CPU).
        let lost = self.topology == RECTANGLES && !pipeline.is_some_and(|p| p.rects);
        if lost {
            once!("indexed rectangles not drawn");
        }
        let ran = match pipeline {
            Some(p) if !lost && self.prepare_with(list, p, true, false) => {
                #[cfg(feature = "diagnostics")]
                list.note_op(|| self.op_text(format!("indexed {indices}x{instances}"), false));
                if crate::reads::looking() {
                    self.reads_seen(p, false);
                }
                let cost = list.cost_begin(p);
                // SAFETY: an open list with everything set.
                unsafe {
                    list.list
                        .DrawIndexedInstanced(indices, instances, first, base, first_instance)
                };
                list.cost_end(cost);
                self.drew(list, Some(p));
                DRAWN.fetch_add(1, Ordering::Relaxed);
                self.flash_direct(p, indices, instances);
                true
            }
            _ => false,
        };
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            skipped_for(if lost { Skip::Other } else { skip_of(skipped, pipeline.is_some(), self.pipeline) });
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }
}

impl State {
    /// A direct draw, mesh dispatch or dispatch (`instances` 0) was
    /// recorded, for the flash detector and the recording's read-back of
    /// what commands ran (`crate::flash`).
    fn flash_direct(&self, p: &HostPipeline, vertices: u32, instances: u32) {
        if crate::flash::noting() {
            crate::flash::direct(p, vertices, instances);
        }
    }

    /// Shaders that can write buffers were recorded: arguments may be others
    /// from here on.
    fn buffers_written(&mut self) {
        self.stored_since_pass = true;
        match &mut self.batch {
            Some(batch) if batches() == 2 => batch.wrote = true,
            Some(_) => self.end_batch(BatchEnd::Stores),
            None => {}
        }
    }

    /// A dispatch whose shaders can store to buffers was recorded. With
    /// `MUD_BATCH_PAST_WAITS` (live, off) the open batch stays as it is
    /// if it cannot have written the batch's arguments: every copy the
    /// batch's pass reads tells of shaders' writes, no shader of this list
    /// was declared to write one of them (the dispatch's own writes were
    /// declared when its views were bound, before it), and the dispatch
    /// stores neither by address nor through views it picks (or not known
    /// yet). Unsure, as [`State::buffers_written`].
    fn dispatch_wrote(&mut self, list: &HostList, p: &HostPipeline) {
        let on = crate::live::BATCH_PAST_WAITS.get();
        if let Some(b) = &self.batch
            && stays_open(
                on,
                batches(),
                b.unsure,
                // (Each asked only when the one before allows it.)
                || stores_untold(p),
                || list.wrote_any_copy(&b.table.source_ids().collect::<Vec<_>>()),
            )
        {
            self.stored_since_pass = true;
            CLAMPS_SO_FAR[BATCH_ENDS + 4].fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.buffers_written();
    }

    /// The open batch ends, for `why` ([`BatchEnd`]).
    fn end_batch(&mut self, why: BatchEnd) {
        if self.batch.take().is_some() {
            self.batch_end = why;
        }
    }

    /// A draw with the pipeline `p` was recorded (as [`State::buffers_written`]
    /// if its shaders can store to buffers).
    fn drew(&mut self, list: &HostList, p: Option<&HostPipeline>) {
        if p.is_none_or(|p| p.any_stores) {
            self.stored_since_pass = true;
            self.end_batch(BatchEnd::Stores);
        }
        if let Some(p) = p
            && p.has_probe
        {
            self.light_probe(list, p, false);
        }
    }

    /// A buffer was copied to: what was clamped of it ahead is clamped anew.
    pub(crate) fn copied(&mut self) {
        self.window = None;
        self.stored_since_pass = true;
        self.end_batch(BatchEnd::Copy);
    }

    /// The title waits for earlier work (a barrier or a pipeline sync).
    pub(crate) fn synced(&mut self) {
        if self.batch.as_ref().is_some_and(|b| b.wrote) {
            self.end_batch(BatchEnd::Wait);
        }
    }

    /// The title waits for earlier work without holding the prefetch parser
    /// (`crate::list::syncs::batch_pfp`): what was written since the batch's
    /// clamp pass is not the title's to read as arguments yet, so the batch
    /// stays open (counted when it would have ended).
    pub(crate) fn waited_without_parser(&mut self) {
        if self.batch.as_ref().is_some_and(|b| b.wrote) {
            crate::list::syncs::kept_open();
        }
    }

    /// Where the clamped record of `kind` at `arguments` of the copy `args`
    /// is, from the open batch or a new one ([`batches`]). `None` if it
    /// cannot be clamped in one.
    fn batched(
        &mut self,
        list: &HostList,
        args: &std::sync::Arc<crate::shadow::Shadow>,
        arguments: u64,
        kind: u32,
    ) -> Option<(ID3D12Resource, u64)> {
        const BATCH_USE: usize = usize::MAX - 0x78;
        const DISPATCH: u32 = 2;
        // Another host list, or this one after its reset ([`windows`]).
        if list.first_use(BATCH_USE) {
            self.batch = None;
            self.batch_end = BatchEnd::List;
            self.stored_since_pass = true;
        }
        // A draw after dispatches waits for them.
        if kind != DISPATCH {
            self.synced();
        }
        let (id, offset) = (args.id(), args.offset(arguments));
        if let Some(b) = &mut self.batch
            && let Some(at) = b.table.place(id, offset, kind)
        {
            return Some((b.scratch.clone(), at));
        }
        // (Why it was full, for the recording.)
        let full_why = self.batch.as_ref().map(|b| b.table.why_full(id));
        self.end_batch(BatchEnd::Full);
        let wait = pass_waits(skip_wait(), self.batch_end, self.stored_since_pass);
        let (recent, unsure) = argument_copies(args);
        let (mut table, scratch) = crate::indirect::open_batch(list, (id, &args.buffer), &recent, wait)?;
        BATCH_PASSES[self.batch_end as usize].fetch_add(1, Ordering::Relaxed);
        CLAMPS_SO_FAR[self.batch_end as usize].fetch_add(1, Ordering::Relaxed);
        if self.batch_end == BatchEnd::Full
            && let Some(why) = full_why
        {
            CLAMPS_SO_FAR[BATCH_ENDS + 1 + why.min(2)].fetch_add(1, Ordering::Relaxed);
        }
        if !wait {
            BATCH_PASSES[BATCH_ENDS].fetch_add(1, Ordering::Relaxed);
            CLAMPS_SO_FAR[BATCH_ENDS].fetch_add(1, Ordering::Relaxed);
        }
        // What was stored before is there for the pass (it waited, or the
        // pass before did).
        self.stored_since_pass = false;
        self.host_pipeline = 0;
        self.host_roots[1] = 0;
        let at = table.place(id, offset, kind)?;
        self.batch = Some(Batch { table, scratch: scratch.clone(), wrote: false, unsure });
        Some((scratch, at))
    }

    /// Indirect execution of a one-argument signature of `kind` (PC
    /// numbering: 0 draw, 1 indexed draw, 2 dispatch, 10 mesh dispatch) with
    /// records `stride` bytes apart at title address `arguments`, and the
    /// record count at `count` if the title gives one: the GPU reads them
    /// from the buffer's host copy, where earlier dispatches may have
    /// written them. False if it cannot run on the host.
    pub(crate) fn execute_indirect(
        &mut self,
        list: &HostList,
        (kind, stride, max): (u32, u32, u32),
        arguments: u64,
        count: Option<u64>,
    ) -> bool {
        use crate::list::thin::Part;
        // (`MUD_THIN_PROFILE=1`: where the time goes.)
        let mut parts = crate::list::thin::Parts::start();
        // Skip before the argument clamp can mutate the indirect buffer.
        #[cfg(feature = "diagnostics")]
        if crate::pipeline::is_skipped(self.pipeline as This) {
            crate::pipeline::note_drop(self.pipeline as This);
            return false;
        }
        if crate::pipeline::is_builder(self.pipeline as This) && !crate::pipeline::builder_runs() {
            skipped_for(Skip::Builder);
            return false;
        }
        const DRAW: u32 = 0;
        const INDEXED: u32 = 1;
        const DISPATCH: u32 = 2;
        const MESH: u32 = 10;
        #[cfg(feature = "diagnostics")]
        let why = |what: &str| {
            crate::flashrec::left_out(list.list.as_raw() as usize, || format!("indirect {kind}: {what}"));
            crate::pipeline::note_why(format!("indirect kind {kind}: {what}"));
        };
        #[cfg(not(feature = "diagnostics"))]
        let why = |_: &str| {};
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            skipped_for(skip_of(false, false, self.pipeline));
            if kind == DISPATCH {
                crate::indirect::in_place::writer_dropped();
            }
            #[cfg(feature = "diagnostics")]
            crate::flashrec::left_out(list.list.as_raw() as usize, || format!("indirect {kind}: no host pipeline"));
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return false;
        };
        // Indirect rectangles (the title's tiled lighting, 256
        // indirect draws a frame, makes their corners from the vertex
        // number) are completed by the pipeline's geometry stage: the
        // arguments stay the title's, three vertices a rectangle. They
        // cannot be expanded on the CPU, which does not know their count.
        // shortcut: in a pipeline without that stage, a rectangle with no
        // per-vertex inputs is drawn as its first triangle (three vertices,
        // half of it), and one with vertex buffers is not drawn.
        let made_rects = !p.rects
            && kind == DRAW
            && self.topology == RECTANGLES
            && !p.inputs.iter().any(|e| !e.per_instance);
        if made_rects {
            once!("indirect rectangles without vertex inputs drawn as their first triangle");
        }
        let matches_kind = match kind {
            DRAW | INDEXED => {
                (self.topology != RECTANGLES || made_rects || p.rects) && !p.compute && !p.mesh
            }
            MESH => !p.compute && p.mesh,
            DISPATCH => p.compute,
            _ => false,
        };
        if !matches_kind {
            why(&format!(
                "pipeline mismatch (compute {}, mesh {}, topology {})",
                p.compute, p.mesh, self.topology
            ));
            return false;
        }
        // Left out on purpose (`MUD_LEAVE_OUT`; the screen probes'
        // front end while ours is in place, `crate::ambient::front`; a
        // program walking structures with no replacement,
        // `crate::rt::bind::skipped`), before the clamp: not a drop.
        if kind == DISPATCH && (crate::host::costs::left_out(p) || crate::ambient::front::left_out(p))
            || crate::nv::leave_out::left_out(p)
            || crate::amdgen::left_out(p)
            || crate::rt::bind::skipped(p)
        {
            skipped_for(Skip::Other);
            return true;
        }
        let len = u64::from(stride) * u64::from(max.max(1));
        let Some(args) = crate::shadow::find_any(arguments, len) else {
            why("arguments outside title buffers");
            return false;
        };
        let counter = match count {
            Some(at) => match crate::shadow::find_any(at, 4) {
                Some(s) => Some((s, at)),
                None => {
                    why("count outside title buffers");
                    return false;
                }
            },
            None => None,
        };
        let Some(signature) = matches!(kind, DRAW | INDEXED | DISPATCH | MESH)
            .then(|| host_signature(kind, stride))
            .flatten()
        else {
            why("no host signature");
            return false;
        };
        if kind == MESH && (mesh_test() == 1 || !mesh_kept(self.pipeline)) {
            why("mesh draws are switched off (MUD_MESH_TEST=skip)");
            return false;
        }
        parts.mark(Part::Lookups);
        // A mesh program that runs each console group as several host
        // groups: its records' counts are multiplied in the clamp
        // (`crate::indirect::bound_split`), which the batches and windows do
        // not do, so it is clamped alone. (Before, such a program run
        // indirectly drew the first quarter of its console groups alone.)
        let split = if kind == MESH { p.mesh_split } else { 1 };
        if split > 1 {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::info!(
                    split,
                    "an indirect mesh execution of a program split over host groups: its group counts multiplied (MUD_MESH_SPLIT)"
                );
            });
        }
        // The title's record executed where it is, with no clamp
        // (`MUD_INDIRECT_CLAMP`, `crate::indirect::in_place`).
        let offset = args.offset(arguments);
        let in_place = crate::indirect::in_place::runs(
            kind,
            split,
            (offset, counter.as_ref().map(|(s, at)| s.offset(*at))),
        );
        let placed = in_place.then(|| {
            args.refresh(list, arguments, len);
            if let Some((s, at)) = &counter {
                s.refresh(list, *at, 4);
            }
            (args.buffer.clone(), offset)
        });
        // One record without a count: clamped in a batch (`batches`).
        let batch = if !in_place && split == 1 && batches() > 0 && max == 1 && count.is_none() {
            args.refresh(list, arguments, len);
            self.batched(list, &args, arguments, kind)
        } else {
            None
        };
        if batch.is_some() {
            self.window = None;
        }
        let from_batch = batch.is_some();
        // A window of records clamped in one pass (`windows`): for single
        // records without a count buffer, drawn by shaders that store to no
        // buffer. Anything else ends the window: it uses the scratch buffer
        // or may write the arguments.
        const WINDOW_USE: usize = usize::MAX - 0x77;
        let windowed = !in_place
            && windows()
            && split == 1
            && kind != DISPATCH
            && max == 1
            && count.is_none()
            && !p.any_stores;
        // Another host list (a new one after a cut, or this one after its
        // reset) has another scratch buffer, or this one's with old bytes.
        if !windowed || list.first_use(WINDOW_USE) {
            self.window = None;
        }
        let same = |w: &Window| w.copy == args.id() && w.kind == kind && w.stride == stride;
        let hit = self
            .window
            .as_ref()
            .filter(|w| same(w) && offset >= w.base)
            .filter(|w| (offset - w.base) % u64::from(w.step) == 0 && (offset - w.base) / u64::from(w.step) < u64::from(w.records))
            .map(|w| (w.scratch.clone(), offset - w.base));
        let (bounded, at) = match placed.or(batch).or(hit) {
            Some(hit) => hit,
            None => {
                // A record a short step after the last window's last one
                // (the same step as that window's, if it had one): the
                // title walks the buffer, so the ones that step apart
                // after it are clamped with it.
                let (step, records) = match &self.window {
                    Some(w) if windowed && same(w) => {
                        let last = w.base + u64::from(w.records - 1) * u64::from(w.step);
                        let step = offset.saturating_sub(last);
                        let walks = step >= u64::from(stride)
                            && step <= 256
                            && step % 4 == 0
                            && (w.records == 1 || step == u64::from(w.step));
                        if walks {
                            let fit = (args.left(arguments) / step).min(WINDOW_MOST) as u32;
                            (step as u32, (if w.records == 1 { 16 } else { w.records * 2 }).min(fit).max(1))
                        } else {
                            (stride, max)
                        }
                    }
                    _ => (stride, max),
                };
                args.refresh(list, arguments, len.max(u64::from(step) * u64::from(records)));
                if let Some((s, at)) = &counter {
                    s.refresh(list, *at, 4);
                }
                // Bounded first: the clamp binds a compute pipeline of its
                // own and copies clamped active records into a scratch
                // buffer at offset 0.
                let count_arg = counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at)));
                // More than the record asked for: a window clamped ahead,
                // whose unfilled slots must not spend the list's budget.
                let bounded = if windowed && records > 1 {
                    crate::indirect::bound_ahead(list, (&args.buffer, offset), (kind, step, records))
                } else {
                    crate::indirect::bound_split(list, (&args.buffer, offset), count_arg, (kind, step, records), split)
                };
                let Some(bounded) = bounded else {
                    self.window = None;
                    why("not bounded (no clamp, or arguments not 4-byte aligned)");
                    return false;
                };
                self.host_pipeline = 0;
                self.host_roots[1] = 0;
                self.window = windowed.then(|| Window {
                    copy: args.id(),
                    kind,
                    stride,
                    step,
                    base: offset,
                    records,
                    scratch: bounded.clone(),
                });
                (bounded, 0)
            }
        };
        parts.mark(Part::Clamp);
        let ran = match kind {
            DRAW | INDEXED => self.prepare_with(list, p, kind == INDEXED, false),
            MESH => self.prepare_with(list, p, false, true),
            DISPATCH => self.bind(list, p, true),
            _ => false,
        };
        parts.mark(Part::Prepare);
        if !ran {
            why("prepare failed");
            if kind == DISPATCH {
                crate::indirect::in_place::writer_dropped();
            }
            return false;
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            self.op_text(format!("indirect kind {kind} max {max} at {arguments:#x}"), kind == DISPATCH)
        });
        #[cfg(feature = "diagnostics")]
        list.ran_indirect(p.pso.as_raw() as usize, &p.name, kind, max, &self.user);
        #[cfg(feature = "diagnostics")]
        crate::flashrec::executed(
            list.list.as_raw() as usize,
            &p.name,
            crate::flashrec::Exec { pipeline: p.pso.as_raw() as usize, kind, stride, max, arguments },
        );
        if kind == MESH {
            self.mesh_scissor(list, true);
        }
        #[cfg(feature = "diagnostics")]
        let rt = if kind == DISPATCH { self.rt_begin(list, p) } else { None };
        if crate::reads::looking() {
            self.reads_seen(p, kind == DISPATCH);
        }
        // (`MUD_GI_BARRIERS`, a test: full waits around the GI chain's.)
        if kind == DISPATCH {
            crate::gibarrier::around(list, p, false);
        }
        let cost = list.cost_begin(p);
        // SAFETY: an open list with everything set; the scratch buffer and
        // host copies are kept alive by the list, and the signature is cached.
        unsafe {
            list.list.ExecuteIndirect(
                signature,
                max,
                &bounded,
                at,
                counter.as_ref().map(|(s, _)| &s.buffer),
                counter.as_ref().map_or(0, |(s, at)| s.offset(*at)),
            )
        };
        list.cost_end(cost);
        if kind == DISPATCH {
            crate::gibarrier::around(list, p, true);
        }
        #[cfg(feature = "diagnostics")]
        list.rt_end(rt);
        if kind == MESH {
            self.mesh_scissor(list, false);
        }
        parts.mark(Part::Record);
        // What the execution ran, read back once the list has run (from
        // our scratch buffer: not for records run in place).
        if crate::flash::noting() && !in_place {
            crate::flash::executed(list, p, (kind, stride, max), arguments, &args, (&bounded, at), from_batch);
        }
        if kind == DISPATCH {
            if dispatch_may_write_arguments(batch_buffer_stores(), p.any_stores) {
                self.dispatch_wrote(list, p);
            }
            // The reflections' resolve runs indirectly (`crate::ambient`).
            if let Some(role) = p.stages.first().and_then(|s| s.shader.ambient)
                && crate::ambient::on()
                && self.ambient(list, p, role, [0, 0, 0])
            {
                self.host_pipeline = 0;
                self.host_roots[1] = 0;
            }
        } else {
            self.drew(list, Some(p));
        }
        // The scratch buffer stays readable as arguments: the next draw of
        // the window reads it with no barrier, and the next clamp moves it
        // back (`crate::indirect`).
        if kind == DISPATCH {
            DISPATCHED.fetch_add(1, Ordering::Relaxed);
        } else {
            DRAWN.fetch_add(1, Ordering::Relaxed);
        }
        parts.mark(Part::After);
        true
    }
}

/// `DispatchX`: the counts are threads (the console's dispatch initiator bit
/// "use thread dimensions"; DexNom/VIctory bc3cd4b0). Taken for groups, a
/// rehydration stage of the structure builder ran up to 64 times its threads
/// and stored over the structures after its own (runs light-1 to light-9).
const THREAD_DIMENSIONS: u32 = 0x20;

/// `MUD_THREAD_DIMENSIONS=0`: such counts are taken for groups, as before.
fn thread_dimensions() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_THREAD_DIMENSIONS").is_none_or(|v| v != "0"))
}

/// The groups of `size` threads that hold `threads`.
fn dispatch_groups(threads: [u32; 3], size: [u32; 3]) -> [u32; 3] {
    std::array::from_fn(|i| threads[i].div_ceil(size[i]))
}

/// Where a compute pipeline's user data has a word the host computes: the
/// root parameter and the dword in it.
fn compute_word(p: &HostPipeline, kind: u32) -> Option<(u32, u32)> {
    let stage = p.stages.first().filter(|_| p.compute)?;
    let (param, _) = stage.user_data?;
    let word = stage.translated().host.user_data.iter().find(|u| u.root == RootType::Other(kind))?;
    Some((param, word.index))
}

#[cfg(test)]
mod thread_tests {
    use super::*;

    /// A clamp pass leaves out its full wait only after a batch that ended
    /// full with nothing stored or copied since the last pass, and only with
    /// the switch.
    /// A draw left out on purpose is "other"; one with a pipeline that
    /// could not bind is "unbound"; one without (a null pipeline is never
    /// refused) is waiting for it.
    #[test]
    fn a_skipped_draw_says_why() {
        assert_eq!(skip_of(true, false, 0), Skip::Other);
        assert_eq!(skip_of(false, true, 0), Skip::Unbound);
        assert_eq!(skip_of(false, false, 0), Skip::Making);
        assert_eq!(Skip::Other as usize + 1, SKIPS);
    }

    /// A dispatch that cannot store to buffers leaves the batch as it is,
    /// with the switch; any dispatch counts without it.
    #[test]
    fn only_dispatches_storing_to_buffers_may_write_arguments() {
        assert!(dispatch_may_write_arguments(true, true));
        assert!(!dispatch_may_write_arguments(true, false));
        assert!(dispatch_may_write_arguments(false, false));
        assert!(dispatch_may_write_arguments(false, true));
    }

    /// A batch stays open past a storing dispatch only when everything says
    /// the dispatch cannot have written its arguments, and the switch is on.
    #[test]
    fn a_batch_stays_open_only_when_its_arguments_cannot_have_been_written() {
        let no = || false;
        let yes = || true;
        assert!(stays_open(true, 2, false, no, no));
        // The switch off: as before.
        assert!(!stays_open(false, 2, false, no, no));
        // Batches that end at each dispatch anyway.
        assert!(!stays_open(true, 1, false, no, no));
        // A copy the pass reads whose writes go untold.
        assert!(!stays_open(true, 2, true, no, no));
        // The dispatch stores by address or through views it picks.
        assert!(!stays_open(true, 2, false, yes, no));
        // A shader of the list was declared to write one of its copies.
        assert!(!stays_open(true, 2, false, no, yes));
        // Off, nothing is asked of the list.
        assert!(!stays_open(false, 2, false, || panic!("asked"), || panic!("asked")));
    }

    #[test]
    fn a_clamp_pass_waits_unless_nothing_was_stored_since_the_last() {
        assert!(!pass_waits(true, BatchEnd::Full, false));
        assert!(pass_waits(true, BatchEnd::Full, true));
        for ended in [BatchEnd::List, BatchEnd::Stores, BatchEnd::Copy, BatchEnd::Wait] {
            assert!(pass_waits(true, ended, false), "{ended:?}");
        }
        assert!(pass_waits(false, BatchEnd::Full, false));
    }

    #[test]
    fn threads_are_counted_in_the_programs_groups() {
        assert_eq!(dispatch_groups([8847, 1, 1], [64, 1, 1]), [139, 1, 1]);
        assert_eq!(dispatch_groups([74, 1, 1], [64, 1, 1]), [2, 1, 1]);
        assert_eq!(dispatch_groups([32, 1, 1], [32, 1, 1]), [1, 1, 1]);
        assert_eq!(dispatch_groups([0, 12, 9], [64, 4, 4]), [0, 3, 3]);
    }
}

/// The host command signature for one argument of `kind` with records
/// `stride` bytes apart (no root arguments, so no root signature), made
/// once and cached per thread to avoid cross-thread mutex and COM refcount
/// contention on every indirect execution.
fn host_signature(kind: u32, stride: u32) -> Option<&'static ID3D12CommandSignature> {
    struct SyncSig(&'static ID3D12CommandSignature);
    // SAFETY: D3D12 command signatures are immutable, free-threaded COM objects
    // that live for the duration of the process once created.
    unsafe impl Send for SyncSig {}
    unsafe impl Sync for SyncSig {}

    thread_local! {
        static LOCAL: std::cell::RefCell<Vec<((u32, u32), &'static ID3D12CommandSignature)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    if let Some(sig) = LOCAL.with(|local| {
        local
            .borrow()
            .iter()
            .find(|(k, _)| *k == (kind, stride))
            .map(|&(_, s)| s)
    }) {
        return Some(sig);
    }
    static MADE: std::sync::Mutex<Vec<((u32, u32), SyncSig)>> = std::sync::Mutex::new(Vec::new());
    let sig = {
        let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, s)) = made.iter().find(|(k, _)| *k == (kind, stride)) {
            s.0
        } else {
            let argument = D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind as i32),
                ..Default::default()
            };
            let desc = D3D12_COMMAND_SIGNATURE_DESC {
                ByteStride: stride,
                NumArgumentDescs: 1,
                pArgumentDescs: &argument,
                NodeMask: 0,
            };
            let mut signature: Option<ID3D12CommandSignature> = None;
            // SAFETY: a description of one argument; no root arguments.
            let result = unsafe {
                crate::host::host()?.device.CreateCommandSignature(
                    &desc,
                    None::<&ID3D12RootSignature>,
                    &mut signature,
                )
            };
            if let Err(e) = result {
                once!(error = %e, kind, stride, "host command signature refused");
                return None;
            }
            let sig: &'static ID3D12CommandSignature = Box::leak(Box::new(signature?));
            made.push(((kind, stride), SyncSig(sig)));
            sig
        }
    };
    LOCAL.with(|local| local.borrow_mut().push(((kind, stride), sig)));
    Some(sig)
}

/// Gets what a shader reads or writes through a view ready: buffer data
/// copied, textures moved to the state they need.
pub(crate) fn view_kind(view: &View) -> Option<ResourceType> {
    match view {
        View::Shader(..) | View::Placed(false, ..) => Some(ResourceType::Srv),
        View::Unordered(..) | View::Placed(true, ..) => Some(ResourceType::Uav),
        _ => None,
    }
}

/// The host state a depth view needs of its texture: the read state if the
/// view writes no plane the format has (the title's read-only flags), else
/// the write state.
/// shortcut: whole textures have one state, so a view that writes one of
/// two planes counts as writing.
fn depth_state(texture: &ID3D12Resource, desc: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>) -> u32 {
    // D16_UNORM and D32_FLOAT: depth formats without a stencil plane.
    const ONE_PLANE: [i32; 2] = [55, 40];
    let Some(desc) = desc else {
        return DEPTH_WRITE;
    };
    let format = if desc.Format.0 == 0 {
        // SAFETY: a live texture; a view without a format has its own.
        unsafe { texture.GetDesc() }.Format.0
    } else {
        desc.Format.0
    };
    let mut needed = D3D12_DSV_FLAG_READ_ONLY_DEPTH.0;
    if !ONE_PLANE.contains(&format) {
        needed |= D3D12_DSV_FLAG_READ_ONLY_STENCIL.0;
    }
    if desc.Flags.0 & needed == needed {
        DEPTH_READ
    } else {
        DEPTH_WRITE
    }
}

/// Whether a draw (not a dispatch, `compute`) only tests its depth target:
/// its view writes neither plane (`view_state`, [`depth_state`]), or with
/// `both` (`MUD_DEPTH_READ_BOTH`) its pipeline writes neither depth nor
/// stencil (`writes`, `HostPipeline::writes_depth`). D3D12 allows the depth
/// read state with a view that could write when the pipeline does not.
fn only_tests(compute: bool, view_state: u32, both: bool, writes: bool) -> bool {
    !compute && (view_state == DEPTH_READ || (both && !writes))
}

/// The state of a draw's depth target: the write state, unless the draw
/// only tests it (`only`); then the depth read state, with the shader read
/// states if the draw's shaders read it too (`read`), or with `both`
/// (`MUD_DEPTH_READ_BOTH`) always, as shaders then read depth textures
/// (`readable`).
fn depth_target_state(only: bool, read: bool, both: bool) -> u32 {
    if !only {
        DEPTH_WRITE
    } else if read || both {
        DEPTH_READ | SHADER_RESOURCE
    } else {
        DEPTH_READ
    }
}

/// A few things, up to `N` of them without memory of the heap: what a draw's
/// tables are gone through with, some six lists a stage.
#[derive(Debug)]
pub(crate) struct Few<T, const N: usize> {
    few: [T; N],
    len: usize,
    /// All of them, if they are more.
    many: Vec<T>,
}

impl<T: Copy + Default, const N: usize> Default for Few<T, N> {
    fn default() -> Self {
        Few { few: [T::default(); N], len: 0, many: Vec::new() }
    }
}

impl<T: Copy, const N: usize> Few<T, N> {
    fn push(&mut self, what: T) {
        if self.many.is_empty() && self.len < N {
            self.few[self.len] = what;
            self.len += 1;
        } else {
            if self.many.is_empty() {
                self.many.extend_from_slice(&self.few);
            }
            self.many.push(what);
        }
    }
}

impl<T, const N: usize> std::ops::Deref for Few<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        if self.many.is_empty() { &self.few[..self.len] } else { &self.many }
    }
}

impl<T, const N: usize> std::ops::DerefMut for Few<T, N> {
    fn deref_mut(&mut self) -> &mut [T] {
        if self.many.is_empty() { &mut self.few[..self.len] } else { &mut self.many }
    }
}

impl<T: PartialEq, const N: usize> PartialEq for Few<T, N> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Eq, const N: usize> Eq for Few<T, N> {}

/// A table made afresh in dynamic slots, in a list ([`State::tables`]).
struct FreshTable {
    first: u32,
    /// The part of the list it was made in ([`State::part`]).
    part: u32,
    /// The list's epoch ([`HostList::epoch`]) at which all its entries that
    /// these readers (a stage's list of what it reads, whether it stores, the
    /// tested depth target) read were brought up to date, and whether that read the
    /// tested depth target.
    epoch: u64,
    ready: Vec<((usize, usize, bool, usize), bool)>,
}

/// Since the last frame-rate line: draws and dispatches whose table was made
/// in a part of their list ahead of a cut.
pub(crate) static CUT_TABLES: AtomicU64 = AtomicU64::new(0);

/// A draw's table was made by a part of its list ahead of a cut: whether it is
/// made again (`MUD_CUT_TABLES`, on; `0`: used as it is, as before).
///
/// A list is cut at its waits for memory values into host lists that are
/// submitted, land and are reset each on its own (`crate::list`). Their dynamic
/// slots are kept until the last has run, but the constant buffers those show
/// are in scratch memory of the host list that recorded them
/// ([`fresh_constant`]), which is another list's as soon as that one has run
/// and was reset: the pool gives the chunk given back last, so the next list
/// recorded takes it, and writes its own constants there when it is submitted.
/// A part behind the cut stands at its wait meanwhile, or is on the card: its
/// draws read that list's constants. With one frame at a time on the card
/// little is recorded between the two; with the next frame's lists recorded by
/// then it is a matter of which comes first. (In the frame of capture-2 no
/// table is read across a cut; [`CUT_TABLES`] counts them.)
fn made_before_a_cut(again: bool) -> bool {
    CUT_TABLES.fetch_add(1, Ordering::Relaxed);
    again
}

/// Whether a table a list reads again, with nothing changed in the list
/// since, is left as it is (`MUD_READY_ONCE=0`: every entry is gone
/// through again at every draw).
fn ready_once() -> bool {
    crate::toggled!("MUD_READY_ONCE")
}

/// Whether per-draw work a list did already, with nothing changed since that
/// it depends on, is left as it is (`MUD_DRAW_MEMO=0`: all of it done
/// at every draw, as before). The translating threads spent 5 to 6 Âµs a
/// call in busy scenes, 265 to 336 ms a frame between them, and most draws
/// of a list bind what the draw before bound:
/// - the table entries a shader reads, made readable ([`State::entry_readable`]);
/// - the vertex and index buffers: their copies found and their ranges
///   noted, and the host list given them ([`State::prepare_for`]);
/// - root views: their copies found and their ranges noted
///   ([`State::root_view_ready`]);
/// - root arguments set on the host list ([`HostArgs`]).
///
/// What a memo keeps is what the host list was given, or what the work
/// found, with what it went by; it is used only while all of that is the
/// same and, for work on copies and states, while the [`MemoStamp`] is.
/// What is remembered is noted with the switch off too, so that it can be
/// turned on while the title runs (`MUD_AB`).
fn memo_on() -> bool {
    crate::toggled!("MUD_DRAW_MEMO")
}

/// When a memo of [`memo_on`] was made: the list's epoch after the work
/// ([`HostList::epoch`]: anything that changes what bringing a draw's
/// textures and buffers up to date depends on moves it, the list's reset
/// and title memory it writes among them, and each list starts with an
/// epoch no other had), and before it, the count of changes to the tables
/// copies are found in ([`crate::shadow::copies_changed`]) and the moment
/// ([`crate::host::moment`], which the copies of memory outside buffers note
/// when they are asked for).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MemoStamp {
    epoch: u64,
    copies: u64,
    moment: u64,
}

impl MemoStamp {
    fn now(list: &HostList) -> Self {
        MemoStamp { epoch: list.epoch(), copies: crate::shadow::copies_changed(), moment: crate::host::moment() }
    }
}

/// Root views kept by a list ([`State::root_view_ready`]).
const ROOT_VIEWS_KEPT: usize = 16;

/// A table entry as [`readable`] goes by it: its record words (the first two
/// as one), the kind the shader reads it as, whether the shader stores, and
/// the depth target the draw only tests.
type EntryKey = (u64, u32, ResourceType, bool, usize);

/// The table entries [`readable`] went through in a list
/// ([`State::entry_readable`]): when, whether that read the tested depth
/// target, and whether the view was a texture's ([`State::entry_done`]).
#[derive(Default)]
struct EntriesReady(EntryMap);

impl EntriesReady {
    /// Entries kept; past that, all are let go and kept anew.
    ///
    /// Under half of [`EntriesReady::ROOM`]: the map then never grows past
    /// that room. Entries are taken out as well as put in, and a map whose
    /// free room the taken-out ones used up grows only if it is more than half
    /// full (else it is put in order where it is). With 16,384 it grew to
    /// 65,536 places (3.7 MB), was let go at the list's next reset as too big,
    /// and grew again from nothing: those growths' blocks, made under the
    /// process heap's lock, held it 2.2 s of 65 s of the threads' time in the
    /// profile of play-20261127-160853, while every allocation of every thread
    /// waited (`crate::bigalloc`).
    const MOST: usize = 14_000;
    /// The room of a map of 32,768 places, which holds [`EntriesReady::MOST`]
    /// entries: a map with no more room keeps it from list to list.
    const ROOM: usize = 28_672;

    fn key(([a, b, c], kind, stores, tested): ([u32; 3], ResourceType, bool, usize)) -> EntryKey {
        (u64::from(a) << 32 | u64::from(b), c, kind, stores, tested)
    }

    fn get(&self, key: &([u32; 3], ResourceType, bool, usize)) -> Option<&(MemoStamp, bool, bool)> {
        self.0.get(&Self::key(*key))
    }

    fn note(&mut self, key: ([u32; 3], ResourceType, bool, usize), done: (MemoStamp, bool, bool)) {
        let key = Self::key(key);
        if self.0.capacity() == 0
            && let Some(kept) = rooms().then(|| ROOMS.lock().unwrap_or_else(|e| e.into_inner()).pop()).flatten()
        {
            self.0 = kept;
            ROOM_COUNTS[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if self.0.len() >= Self::MOST && !self.0.contains_key(&key) {
            self.0.clear();
        }
        self.0.insert(key, done);
    }

    #[cfg(test)]
    fn remove(&mut self, key: &([u32; 3], ResourceType, bool, usize)) {
        self.0.remove(&Self::key(*key));
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

type EntryMap = std::collections::HashMap<EntryKey, (MemoStamp, bool, bool), std::hash::BuildHasherDefault<crate::host::AddressHash>>;

/// Maps of [`EntriesReady`] whose list went, kept for the next to need one
/// (`MUD_MEMO_ROOMS`, on; `0`: let go with their list, as before).
///
/// A list's state goes when its submission has run (`list::recycle`), and
/// its map with it: a block of up to 1.9 MB given back to the system, and
/// one made again by the next list, page by page (the bigger ones by
/// `VirtualAlloc`/`VirtualFree`, which wait for the process's address-space
/// lock beside the page copier's mappings: 1.2 s of 26 s in the freezes of
/// play-20261127-165235). Never on the streaming path of 11:55 (the table
/// of streamed pages off, `crate::soft::streaming_1155`), which had no such
/// keeping.
static ROOMS: std::sync::Mutex<Vec<EntryMap>> = std::sync::Mutex::new(Vec::new());
/// Maps kept at most.
const ROOMS_MOST: usize = 32;
/// Since the start: maps taken from [`ROOMS`], maps put there.
pub(crate) static ROOM_COUNTS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

fn rooms() -> bool {
    !crate::soft::streaming_1155() && crate::toggled!("MUD_MEMO_ROOMS")
}

impl Drop for EntriesReady {
    fn drop(&mut self) {
        let room = self.0.capacity();
        if room == 0 || room > Self::ROOM || !rooms() {
            return;
        }
        let mut map = std::mem::take(&mut self.0);
        map.clear();
        let mut kept = ROOMS.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() < ROOMS_MOST {
            kept.push(map);
            ROOM_COUNTS[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// What a root parameter is set to with a GPU address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootKind {
    Cbv,
    Srv,
    Uav,
    /// A descriptor table (a one-view one: `root_uav`, `root_srv_table`).
    Table,
}

/// A root argument to be set on the host list.
#[derive(Clone, Copy, Debug)]
enum HostArg<'a> {
    Constants(&'a [u32]),
    View(RootKind, u64),
}

/// What the host list holds in a root parameter, as far as it is known.
#[derive(Clone, Debug, Default, PartialEq)]
enum Held {
    #[default]
    Unknown,
    Constants(Vec<u32>),
    View(RootKind, u64),
}

/// What the host list holds in each root parameter of one of our root
/// signatures (graphics or compute), as [`State::bind`] set them: a draw
/// sets them all, and the next draw mostly the same values again (in
/// D3D12 a root argument stays set until the list sets that parameter or
/// another root signature). Forgotten whenever `bind` sets the root
/// signature: every other user of the list that sets one of its own, or
/// heaps, says so by forgetting the root signature the list has
/// (`host_roots`), and `bind` sets ours again; and by a parameter set
/// beside `bind` ([`State::dispatch`]'s count of threads), a new host list
/// ([`State::replay`]) and the title's reset of its list (a new `State`).
#[derive(Default)]
struct HostArgs(Vec<Held>);

impl HostArgs {
    /// Whether `param` holds `arg` already and the memos are on: then it
    /// need not be set. Else it is taken to hold `arg` from here on (the
    /// caller sets it).
    fn holds(&mut self, param: u32, arg: HostArg) -> bool {
        let at = param as usize;
        if self.0.len() <= at {
            self.0.resize_with(at + 1, Held::default);
        }
        let held = &mut self.0[at];
        let same = match (&*held, arg) {
            (Held::Constants(c), HostArg::Constants(v)) => c[..] == *v,
            (Held::View(kind, gpu), HostArg::View(k, g)) => (*kind, *gpu) == (k, g),
            _ => false,
        };
        if same && memo_on() {
            memo_count(Memo::RootArg, true);
            return true;
        }
        match (held, arg) {
            (Held::Constants(c), HostArg::Constants(v)) => {
                c.clear();
                c.extend_from_slice(v);
            }
            (held, HostArg::Constants(v)) => *held = Held::Constants(v.to_vec()),
            (held, HostArg::View(kind, gpu)) => *held = Held::View(kind, gpu),
        }
        memo_count(Memo::RootArg, false);
        false
    }

    /// `param` was set beside [`HostArgs::holds`].
    fn forget(&mut self, param: u32) {
        if let Some(held) = self.0.get_mut(param as usize) {
            *held = Held::Unknown;
        }
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

/// The memos of [`memo_on`], for their counts.
#[derive(Clone, Copy)]
enum Memo {
    Entry,
    Vertex,
    Index,
    RootView,
    RootArg,
}

const MEMOS: usize = 5;

/// What [`memo_line`] took last, per frame, for the overlay: per memo (as
/// [`Memo`]), the work found done already and all of it.
static MEMO_SHOWN: std::sync::Mutex<[(f64, f64); MEMOS]> = std::sync::Mutex::new([(0.0, 0.0); MEMOS]);

/// [`MEMO_SHOWN`].
pub(crate) fn memo_shown() -> [(f64, f64); MEMOS] {
    *MEMO_SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Per memo, since the last frame line: work found done already, and work
/// done.
static MEMO_COUNTS: [[AtomicU64; 2]; MEMOS] = [const { [const { AtomicU64::new(0) }; 2] }; MEMOS];

thread_local! {
    /// [`MEMO_COUNTS`] of this thread not added yet, and their sum: added
    /// now and then, not by every draw of twelve threads at once.
    /// (Counts of their own: the whole array taken out and put back was 1 %
    /// of the translating threads' time in a profile while driving.)
    static MEMO_HERE: [std::cell::Cell<u32>; 2 * MEMOS + 1] = const { [const { std::cell::Cell::new(0) }; 2 * MEMOS + 1] };
}

fn memo_count(memo: Memo, hit: bool) {
    MEMO_HERE.with(|here| {
        let one = &here[memo as usize * 2 + usize::from(!hit)];
        one.set(one.get() + 1);
        let all = &here[2 * MEMOS];
        all.set(all.get() + 1);
        if all.get() >= 4096 {
            for (i, n) in here[..2 * MEMOS].iter().enumerate() {
                MEMO_COUNTS[i / 2][i % 2].fetch_add(u64::from(n.take()), Ordering::Relaxed);
            }
            all.set(0);
        }
    });
}

/// For the frame line of the translating threads (`crate::list::thin`): per
/// frame, of each memo, the work found done already and all asked for.
pub(crate) fn memo_line(frames: f64) -> String {
    let names = ["table entries", "vertex buffers", "index buffers", "root views", "root arguments"];
    let mut shown = [(0.0, 0.0); MEMOS];
    let parts: Vec<String> = names
        .iter()
        .zip(&MEMO_COUNTS)
        .zip(&mut shown)
        .map(|((name, [hits, misses]), shown)| {
            let (hits, misses) = (hits.swap(0, Ordering::Relaxed) as f64, misses.swap(0, Ordering::Relaxed) as f64);
            *shown = (hits / frames, (hits + misses) / frames);
            format!("{name} {:.0} of {:.0}", hits / frames, (hits + misses) / frames)
        })
        .collect();
    *MEMO_SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = shown;
    let tables = TABLE_COUNTS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
    let mut line = format!(
        "{}{}; tables made afresh {:.0}, found made in their list {:.0}, from a template {:.0}, title slots copied from the mirror cache {:.0} (MUD_MIRROR_CACHE), with constant buffers kept direct at the title's slots {:.0} ({}) (none: no shape/none yet/not fitting/slot not keepable/records changed/refused {}; list views full {}) (MUD_TABLE_TEMPLATES: {}; lists holding what they show, MUD_LIST_HOLDS: {}; their slots made null and let go in {:.2} ms)",
        parts.join(", "),
        if memo_on() { "" } else { " (off: all done again)" },
        tables[0] as f64 / frames,
        tables[1] as f64 / frames,
        tables[2] as f64 / frames,
        crate::descriptor::host::mirror_hits() as f64 / frames,
        tables[3] as f64 / frames,
        if crate::port_cbv::tables_on() {
            "renderer port 5"
        } else if cbv_direct() {
            "in place on 256 bytes, MUD_CBV_DIRECT"
        } else {
            "off"
        },
        TEMPLATE_WHY.iter().map(|w| format!("{:.0}", w.swap(0, Ordering::Relaxed) as f64 / frames)).collect::<Vec<_>>().join("/"),
        crate::descriptor::host::views_full(),
        if crate::descriptor::host::table_templates() { "on" } else { "off" },
        if crate::descriptor::host::list_holds() { "on" } else { "off" },
        LET_GO_MICROS.swap(0, Ordering::Relaxed) as f64 / 1000.0 / frames
    );
    line.push_str(&table_read_line(frames));
    line
}

/// `MUD_TABLE_READ_MEMO=1` (off by default; A/B-able with `MUD_AB`,
/// `crate::ab`): what a draw reads of the entries of a table made afresh for
/// it, or found made in its list and gone through again, is made readable
/// through the list's memo of entries ([`State::entry_readable`]), as the
/// entries read straight from the title's slots are: [`readable`] is not
/// done again for a record this list made readable for the same reader with
/// nothing changed since ([`MemoStamp`]), and its slots are made as before.
/// Off: every such entry is made readable each time (the CPU sweep's C7,
/// 2026-12-12: those tables, 4,000-4,500 a frame, took 6-25 µs each).
/// `check`: as off, and counts where the memo would have left out a making
/// readable that changed the list ([`State::table_readable`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadMemo {
    Off,
    On,
    Check,
}

/// [`ReadMemo`] from `MUD_TABLE_READ_MEMO`'s value: `check`, else on as any
/// switch is (set, not `0`).
fn read_memo_mode(value: Option<&str>) -> ReadMemo {
    match value.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("check") => ReadMemo::Check,
        Some(v) if v != "0" => ReadMemo::On,
        _ => ReadMemo::Off,
    }
}

fn table_read_mode() -> ReadMemo {
    static MODE: std::sync::OnceLock<Result<ReadMemo, u32>> = std::sync::OnceLock::new();
    match MODE.get_or_init(|| match crate::ab::bit("MUD_TABLE_READ_MEMO") {
        Some(bit) => Err(bit),
        None => Ok(read_memo_mode(std::env::var("MUD_TABLE_READ_MEMO").ok().as_deref())),
    }) {
        Ok(mode) => *mode,
        Err(bit) if crate::ab::on(*bit) => ReadMemo::On,
        Err(_) => ReadMemo::Off,
    }
}

/// Since the last line: with [`ReadMemo::On`], entries of tables made afresh
/// or found made that the memo found done, and all it was asked; with
/// [`ReadMemo::Check`], those it would have found done, and of them those
/// whose making readable changed the list.
static TABLE_READS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

thread_local! {
    /// [`TABLE_READS`] of this thread not added yet (added every 1,024).
    static TABLE_READS_HERE: std::cell::Cell<[u32; 4]> = const { std::cell::Cell::new([0; 4]) };
}

/// Counts `[a, b]` into [`TABLE_READS`] at `at` and `at + 1`.
fn table_read_add(at: usize, [a, b]: [bool; 2]) {
    TABLE_READS_HERE.with(|here| {
        let mut n = here.get();
        n[at] += u32::from(a);
        n[at + 1] += u32::from(b);
        if n[1] + n[2] >= 1024 {
            for (total, n) in TABLE_READS.iter().zip(n) {
                total.fetch_add(u64::from(n), Ordering::Relaxed);
            }
            n = [0; 4];
        }
        here.set(n);
    });
}

fn table_read_count(found: bool) {
    table_read_add(0, [found, true]);
}

fn table_read_checked(changed: bool) {
    table_read_add(2, [true, changed]);
}

/// The end of [`memo_line`]: per frame, [`table_read_mode`]'s counts, and
/// the changes to the tables host copies are found in
/// ([`crate::shadow::copies_changed`]; each makes every list's memos stale).
fn table_read_line(frames: f64) -> String {
    static COPIES_BEFORE: AtomicU64 = AtomicU64::new(0);
    let copies = crate::shadow::copies_changed();
    let before = COPIES_BEFORE.swap(copies, Ordering::Relaxed);
    let changed = if before == 0 { 0 } else { copies.wrapping_sub(before) };
    let [found, all, would, differed] = TABLE_READS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
    let mode = table_read_mode();
    let counts = match mode {
        ReadMemo::Check => format!("would have found done {:.0}, of them changing the list when made readable {differed} (since the last line)", would as f64 / frames),
        _ => format!("found done {:.0} of {:.0}", found as f64 / frames, all as f64 / frames),
    };
    format!(
        "; entries of tables made afresh or found made, through the memo (MUD_TABLE_READ_MEMO: {}): {counts}; copies' tables changed {:.1}",
        match mode {
            ReadMemo::Off => "off",
            ReadMemo::On => "on",
            ReadMemo::Check => "check",
        },
        changed as f64 / frames
    )
}

/// A hash of records' words: 64 bits, two multiplications a record. (The
/// standard library's took 3 % of the recording threads' time.)
#[derive(Default)]
struct RecordHash(u64);

impl RecordHash {
    fn add(&mut self, [a, b, c]: [u32; 3]) {
        let fold = |x: u64, y: u64| {
            let p = u128::from(x) * u128::from(y);
            p as u64 ^ (p >> 64) as u64
        };
        let words = u64::from(a) << 32 | u64::from(b);
        let first = fold(self.0 ^ words ^ 0x2d35_8dcc_aa6c_78a5, 0x8bb8_4b93_962e_acc9 ^ u64::from(c));
        self.0 = fold(first ^ 0x4b33_a62e_d433_d4a3, 0x4d5a_2da5_1de1_aa47 ^ self.0.rotate_left(23)) ^ first;
    }
}

/// The key of the table of `n` slots at `table` ([`State::tables`]): its
/// address, its slot count and a hash of the records `read` finds in its
/// slots. With `cbvs` (the slots the shader reads as constant buffers, in
/// order), also its shape (`crate::descriptor::host::Shape`): the same but
/// for those slots, of which only the places count.
fn table_keys(table: u64, n: u32, cbvs: Option<&[u32]>, read: impl Fn(u64) -> [u32; 3]) -> ((u64, u32, u64), Option<(u64, u32, u64)>) {
    let mut whole = RecordHash::default();
    let mut shape = RecordHash::default();
    let mut next = cbvs.unwrap_or(&[]).iter().copied().peekable();
    for k in 0..n {
        let words = read(table + u64::from(k) * 32);
        whole.add(words);
        if cbvs.is_some() {
            if next.next_if_eq(&k).is_some() {
                // (Words no view's record has: the first of those is the tag.)
                shape.add([!crate::descriptor::VIEW_TAG, k, 0]);
            } else {
                shape.add(words);
            }
        }
    }
    // (The shape leaves the address out: the title writes the table of
    // each dispatch afresh at another place of its heap, so every shape was
    // new and no template was ever made.)
    ((table, n, whole.0), cbvs.map(|_| (0, n, shape.0)))
}

/// Makes dynamic slot `index` of `host` (behind the title's `heap`) the
/// constant buffer of `size` bytes at `address`, for this draw: title memory
/// in place where renderer port 5 reads it there, else its bytes copied at
/// submission ([`State::tables`]).
fn fresh_constant(
    list: &HostList,
    heap: &crate::descriptor::Heap,
    host: &crate::descriptor::host::HostHeap,
    index: u32,
    address: u64,
    size: u32,
    held: Option<&mut crate::descriptor::host::Held>,
) {
    // The title's graphics heap on a twin in the card's memory (NVIDIA,
    // `MUD_PORT_TWIN`): a constant buffer on 256 bytes there is read where
    // the title wrote it (`crate::port::twin::constants_at`).
    if let Some((buffer, gpu)) = crate::port::twin::constants_at(address, size) {
        host.constant_at(index, &buffer, gpu, size, held);
        return;
    }
    crate::port::twin::constants_filled(address);
    // Renderer port 5: title memory in place is the card's to read where it
    // is; nothing is copied.
    if crate::port_cbv::in_place_on() {
        // (The copy lent, `crate::shadow::find_with`.)
        let made = crate::shadow::find_with(address, u64::from(size), |shadow| {
            shadow.in_place().then(|| host.constant_raw_at(index, &shadow.buffer, shadow.gpu(address), size))
        });
        match made.flatten() {
            Some(true) => {
                crate::port_cbv::in_place(size);
                return;
            }
            Some(false) => crate::port_cbv::copied(false),
            None => crate::port_cbv::copied(true),
        }
    }
    let Some((buffer, gpu, to)) = list.scratch_held(u64::from(size)) else {
        host.make_null(index);
        return;
    };
    let slot = (std::ptr::from_ref(heap) as usize, index);
    list.defer_constants(to, address as *const u8, size as usize, slot);
    host.constant_at(index, &buffer, gpu, size, held);
}

/// [`State::entry_readable`] with the list's memo `ready`, uncounted: whether
/// the memo found the entry at `handle` (record `words`, its view `view`)
/// made readable for this reader with nothing changed since.
fn entry_readable_in(ready: &mut EntriesReady, list: &HostList, kind: ResourceType, handle: u64, words: [u32; 3], view: &View) -> bool {
    let tested = TESTED_DEPTH.get();
    let key = (words, kind, STORES.get(), tested.0);
    let now = MemoStamp::now(list);
    if memo_on()
        && let Some(&(stamp, depth, _)) = ready.get(&key)
        && stamp == now
    {
        if depth {
            TESTED_DEPTH.set((tested.0, true));
        }
        return true;
    }
    TESTED_DEPTH.set((tested.0, false));
    readable(list, kind, view);
    let depth = TESTED_DEPTH.get().1;
    TESTED_DEPTH.set((tested.0, tested.1 || depth));
    // SAFETY: as in `table_entry`.
    let after = unsafe { (handle as *const [u32; 3]).read_unaligned() };
    // A record the title rewrote meanwhile may not be the one the view
    // came from: not kept.
    if after == words {
        let texture = crate::descriptor::host::is_texture_view(view);
        ready.note(key, (MemoStamp { epoch: list.epoch(), ..now }, depth, texture));
    }
    false
}

/// What a draw reads of the entry at `handle` of a table made afresh or
/// found made in its list, made readable ([`State::table_readable`]): with
/// [`ReadMemo::On`] through the list's memo `ready` ([`entry_readable_in`],
/// as the direct entries are), else [`readable`] every time, as before.
/// [`ReadMemo::Check`]: as off, and where the memo would have found the
/// entry done, whether making it readable changed the list all the same
/// ([`HostList::epoch`] moved): a difference the memo would have made.
fn table_readable_in(ready: &mut EntriesReady, list: &HostList, kind: ResourceType, handle: u64, words: [u32; 3], view: &View) {
    match table_read_mode() {
        ReadMemo::On if memo_on() => {
            let found = entry_readable_in(ready, list, kind, handle, words, view);
            table_read_count(found);
        }
        ReadMemo::Check if memo_on() => {
            let key = (words, kind, STORES.get(), TESTED_DEPTH.get().0);
            let now = MemoStamp::now(list);
            let would = ready.get(&key).is_some_and(|&(stamp, ..)| stamp == now);
            let before = list.epoch();
            readable(list, kind, view);
            if would {
                table_read_checked(list.epoch() != before);
            }
        }
        _ => readable(list, kind, view),
    }
}

/// What the draw reads of slot `k` of a table made in dynamic slots, whose
/// record `words` names a view this list keeps (`listed`,
/// [`crate::descriptor::host::HostHeap::make_listed`]), brought up to date,
/// and nothing more if nothing changed in the list since; and the title's
/// slot of it a table's (`title_first`: the title's first slot of the table).
#[allow(clippy::too_many_arguments)]
fn listed_ready(
    list: &HostList,
    host: &crate::descriptor::host::HostHeap,
    group: &TableGroup,
    selected: &[u32],
    title_first: Option<u32>,
    table: u64,
    recording: u64,
    k: u32,
    words: [u32; 3],
    mut listed: crate::descriptor::host::Listed,
    ready: &mut EntriesReady,
) {
    let kind = group
        .entry(k)
        .map(|u| u.kind)
        .or_else(|| selected.binary_search(&k).ok().and(listed.kind));
    let was = (listed.ready, listed.tabled);
    if let Some(kind) = kind {
        let tested = TESTED_DEPTH.get();
        if kind == ResourceType::Srv && listed.ready.0 == list.epoch() && listed.ready.1 == tested.0 {
            if listed.ready.2 {
                TESTED_DEPTH.set((tested.0, true));
            }
        } else if let Some(view) = crate::descriptor::host::listed_view(recording, words) {
            TESTED_DEPTH.set((tested.0, false));
            // (`MUD_TABLE_READ_MEMO`: through the list's memo of entries.)
            table_readable_in(ready, list, kind, table + u64::from(k) * 32, words, &view);
            let depth = TESTED_DEPTH.get().1;
            TESTED_DEPTH.set((tested.0, tested.1 || depth));
            if kind == ResourceType::Srv {
                listed.ready = (list.epoch(), tested.0, depth);
            }
        }
    }
    if let Some(title) = title_first
        && listed.texture
        && listed.tabled != Some((title + k, kind.is_some()))
    {
        listed.tabled = Some((title + k, kind.is_some()));
        host.texture_slot_tabled(title + k, kind.is_some());
        if kind.is_some() {
            host.mirror_after(list, title + k, table + u64::from(k) * 32);
        }
    }
    if was != (listed.ready, listed.tabled) {
        crate::descriptor::host::note_listed(recording, words, listed);
    }
}

/// Diagnostics: `MUD_ALIAS_WATCH=<0xaddress|format[:dimension]>[,...]` (off
/// unless set): a view the title placed at one of those addresses, or in one
/// of those formats (the host's numbering; with a view dimension, of it
/// alone: `67:9` for cube views), read by a draw or dispatch is said, the
/// first time for each address, format and dimension (128 at the most): its words, and
/// what `crate::resource::alias_explain` finds of its texture (whether it is
/// placed, filled by the title, what texture the host writes in its memory,
/// what it is paired with). The env cube placed over the sky radiance
/// cache's texture stayed zeros with `MUD_ALIAS_WRITTEN` on (2026-12-11).
#[cfg(feature = "diagnostics")]
pub(crate) fn alias_watch(view: &View, seen: &'static str) {
    /// An address, or a format with a view dimension or any (`format:dimension`).
    enum Watch {
        Address(u64),
        Format(u32, Option<u32>),
    }
    static WATCH: std::sync::OnceLock<Vec<Watch>> = std::sync::OnceLock::new();
    let watch = WATCH.get_or_init(|| {
        std::env::var("MUD_ALIAS_WATCH")
            .unwrap_or_default()
            .split(',')
            .filter_map(|w| {
                let w = w.trim();
                if let Some(hex) = w.strip_prefix("0x") {
                    return u64::from_str_radix(hex, 16).ok().map(Watch::Address);
                }
                let (format, dimension) = w.split_once(':').map_or((w, None), |(f, d)| (f, Some(d)));
                let dimension = match dimension {
                    Some(d) => Some(d.parse().ok()?),
                    None => None,
                };
                format.parse().ok().map(|f| Watch::Format(f, dimension))
            })
            .collect()
    });
    if watch.is_empty() {
        return;
    }
    let View::Placed(false, resource, desc) = view else {
        return;
    };
    let address = u64::from(desc[10]) | u64::from(desc[11]) << 32;
    let wanted = |w: &Watch| match *w {
        Watch::Address(a) => a == address,
        Watch::Format(f, d) => f == desc[0] && d.is_none_or(|d| d == desc[1]),
    };
    if !watch.iter().any(wanted) {
        return;
    }
    // (Each address, format, view dimension and way seen once; 128 at the
    // most.)
    static SAID: std::sync::Mutex<std::collections::BTreeSet<(u64, u32, u32, &'static str)>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() >= 128 || !said.insert((address, desc[0], desc[1], seen)) {
            return;
        }
    }
    let explain = match crate::descriptor::host::placed_texture(view) {
        Some(View::Shader(r, _)) => crate::resource::alias_explain(r as This),
        _ => "no texture made for it".to_owned(),
    };
    tracing::warn!(
        address = format_args!("{address:#x}"),
        view_format = desc[0],
        view_dimension = desc[1],
        resource_words = ?resource,
        view_words = ?desc,
        seen,
        explain = explain.as_str(),
        "a placed view read by a draw or dispatch, and what its texture is paired with (MUD_ALIAS_WATCH)"
    );
}

fn readable(list: &HostList, kind: ResourceType, view: &View) {
    const UNORDERED_ACCESS: u32 = 0x8;
    #[cfg(feature = "diagnostics")]
    alias_watch(view, "a draw or dispatch reads it");
    // (`MUD_DEFAULT_READERS`: who reads the 1x1 defaults through tables.)
    #[cfg(feature = "diagnostics")]
    crate::slotwatch::default_reader(view);
    let placed = crate::descriptor::host::placed_texture(view);
    let view = placed.as_ref().unwrap_or(view);
    // Buffer views read title memory: their range is copied at submission;
    // what shaders write through unordered access goes back to it after.
    // (The copy lent where this thread holds it: a new reference to the same
    // few copies from every translating thread was one shared count.)
    let _ = crate::descriptor::host::buffer_copy_with(view, |shadow, address, len| {
        shadow.refresh(list, address, len);
        crate::rt::bind::note_rt_buffer(address, len, kind == ResourceType::Uav);
        // (Diagnostics, `MUD_DUMP_TARGETS`: who reads it as a buffer.)
        #[cfg(feature = "diagnostics")]
        if kind != ResourceType::Uav {
            crate::capture::note_buffer_reader(address, len);
        }
        if kind == ResourceType::Uav {
            // A shader that cannot store to buffers leaves the range as
            // the title has it: nothing to find afterwards.
            if STORES.get() || !write_skip() {
                #[cfg(feature = "diagnostics")]
                {
                    crate::host::wide_write(address, len, 0);
                    // (`MUD_DUMP_TARGETS`: buffers shaders write, as
                    // targets are.)
                    crate::capture::note_buffer(shadow, address, len);
                }
                shadow.gpu_writes(list, address, len);
            } else {
                #[cfg(feature = "diagnostics")]
                {
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOut, 1);
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOutBytes, len);
                }
            }
        }
    });
    match (view, kind) {
        (View::Shader(resource, _), ResourceType::Srv) => {
            // (`MUD_FRAMEGEN_UI_LAYER`: the UI composite's UI layer.)
            crate::framegen::ui_read(*resource as This);
            crate::framegen::probe_view(*resource as This, false);
            // (Diagnostics, `MUD_DUMP_TARGETS`: who reads it;
            // `MUD_POOL_READ_FIRST`: a pool texture read before a write.)
            #[cfg(feature = "diagnostics")]
            {
                crate::capture::note_reader(*resource as This);
                crate::poolread::read(*resource as This);
            }
            // A view the title placed, in another format, in the memory of
            // a texture the host writes: that texture's texels, copied on
            // the host (title memory does not have them).
            // (`MUD_FORMAT_VIEWS=1`: or its slots view that texture itself,
            // `crate::formatviews`, put in the read state below.)
            let cast = match view {
                View::Shader(_, desc) => crate::formatviews::read(*resource as This, desc.as_ref()),
                _ => None,
            };
            let aliased = cast.is_some_and(|(_, copy)| !copy)
                || crate::resource::alias_of(*resource as This)
                    .is_some_and(|source| crate::texture::alias(list, *resource as This, source));
            // (Its flags looked at under the resource's lock, without a new
            // reference to the copy.)
            if !aliased && crate::resource::host_copy_with(*resource as This, |t| t.flags() & 0x7 == 0) == Some(true) {
                // (A texture the title writes: no target, depth or unordered
                // access, `crate::texture::title_written`.)
                // Of a texture the title placed, the levels the view shows.
                let first = match (&placed, view) {
                    (Some(_), View::Shader(_, Some(desc))) => crate::resource::first_mip(desc),
                    _ => 0,
                };
                // (`MUD_THIN_PROFILE=1`: what the uploads cost.)
                let mut parts = crate::list::thin::Parts::start();
                crate::texture::upload_from(list, *resource as This, first);
                parts.mark(crate::list::thin::Part::Uploads);
            }
            // A depth texture shaders also write: what they wrote, first.
            list.twin_use(*resource as This, false, false);
            // The depth target the draw only tests is read in both ways at
            // once: both read states, which its preparation asks for too.
            // With `MUD_DEPTH_READ_BOTH` every depth texture is read so
            // (`State::prepare_with`); a texture that cannot be a depth
            // target takes only the shader read states
            // (`crate::host::legal_for`).
            let (tested, _) = TESTED_DEPTH.get();
            let state = if tested != 0 && tested == *resource {
                TESTED_DEPTH.set((tested, true));
                DEPTH_READ | SHADER_RESOURCE
            } else if READ_BOTH.get() {
                DEPTH_READ | SHADER_RESOURCE
            } else {
                SHADER_RESOURCE
            };
            crate::list::ensure_state(list, *resource as This, state);
            if let Some((source, _)) = cast {
                crate::list::ensure_state(list, source, SHADER_RESOURCE);
            }
            #[cfg(feature = "diagnostics")]
            if tracing::enabled!(tracing::Level::DEBUG)
                && let Some(t) = crate::resource::host_resource(*resource as This)
            {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                if d.Flags.0 & 7 == 0 {
                    tracing::debug!(
                        resource = format_args!("{resource:#x}"),
                        ?d,
                        "a shader reads a texture the title fills"
                    );
                }
            }
        }
        (View::Unordered(resource, _, _), ResourceType::Uav) => {
            #[cfg(feature = "diagnostics")]
            {
                crate::capture::note_target(*resource as This);
                crate::capture::note_writer(*resource as This);
            }
            // (`MUD_FG_SHADOW_MASK`: the sun shadow mask, found as its
            // writer binds it; nothing without the switch.)
            crate::fgshadow::uav_texture(*resource as This);
            crate::framegen::probe_view(*resource as This, true);
            // Some compute-written textures are also read by the title CPU.
            list.texture_written(*resource as This);
            // Unordered access to a depth texture is its colour twin's.
            if !list.twin_use(*resource as This, true, true) {
                crate::list::ensure_state(list, *resource as This, UNORDERED_ACCESS);
            }
        }
        _ => {}
    }
}

/// The pixel shaders whose draws get their slots listed
/// ([`State::slots_text`]): `MUD_LIST_SLOTS`, hash prefixes separated
/// by commas. None by default.
#[cfg(feature = "diagnostics")]
fn list_slots() -> &'static [String] {
    static LIST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        std::env::var("MUD_LIST_SLOTS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    })
}

/// A fingerprint of the 4 KiB of title memory at `at` (FNV-1a, 64 bits; of
/// 4 KiB of zeros it is always the same value, which `slots.py` knows), or
/// "unreadable".
#[cfg(feature = "diagnostics")]
fn print_4k(at: u64) -> String {
    let mut bytes = [0u8; 4096];
    if at == 0 || !crate::host::read_into(at as *const u8, &mut bytes) {
        return "unreadable".into();
    }
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for b in bytes {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The `bytes` of title memory at `at`: how many are mapped, and the
/// fingerprints of the first and the last 4 KiB (a texture's smallest
/// levels lie first, its largest last).
#[cfg(feature = "diagnostics")]
fn memory_state(at: u64, bytes: u64) -> String {
    let mapped = crate::texture::mapped_bytes(at as *const u8, bytes as usize);
    let last = at + bytes.saturating_sub(4096);
    format!("memory={at:#x} mapped={mapped}/{bytes} first4k={} last4k={}", print_4k(at), print_4k(last))
}

/// Title texture `this` for the frame listing: its size, whether it has a
/// host copy (not made here), its staging buffer's state, whether the host
/// copied into it, and its memory ([`memory_state`]).
#[cfg(feature = "diagnostics")]
fn texture_state(this: This) -> String {
    let Some((at, desc)) = crate::resource::texture_memory(this) else {
        return "not a texture".into();
    };
    // SAFETY: 56 bytes in the description's layout.
    let words = unsafe { std::ptr::from_ref(&desc).cast::<[u32; 14]>().read_unaligned() };
    let bytes = crate::resource::placed_bytes(&words).unwrap_or(0);
    let staged = match crate::texture::staged_state(this) {
        Some((uploaded, dirty)) => format!("staged=yes uploaded={uploaded} dirty={dirty}"),
        None => "staged=no".into(),
    };
    format!(
        "{}x{} f{} levels={} host_copy={} {staged} host_written={} title_fills={} {}",
        u64::from(words[4]) | u64::from(words[5]) << 32,
        words[6],
        words[8],
        words[7] >> 16,
        crate::resource::host_made(this).is_some(),
        crate::texture::host_wrote(this as usize),
        crate::resource::title_fills(this),
        memory_state(at as u64, bytes)
    )
}

/// A view of the title's heap for the frame listing: a texture with its
/// state ([`texture_state`]; a placed one that has no resource yet with
/// its memory alone), anything else in a few words.
#[cfg(feature = "diagnostics")]
fn view_state(view: Option<&View>) -> String {
    match view {
        None => "no view".into(),
        Some(View::Placed(false, r, d)) if r[0] != 1 => {
            let address = u64::from(d[10]) | u64::from(d[11]) << 32;
            let state = match crate::resource::texture_at_made(address, r) {
                Some(this) => texture_state(this),
                None => format!(
                    "{}x{} f{} levels={} resource=none {}",
                    u64::from(r[4]) | u64::from(r[5]) << 32,
                    r[6],
                    r[8],
                    r[7] >> 16,
                    memory_state(address, crate::resource::placed_bytes(r).unwrap_or(0))
                ),
            };
            // (Last, so that readers of the older lines still find
            // theirs: the level the view starts at, and how many it shows.)
            format!("placed texture view_format={} {state} view_levels={}+{}", d[0], d[4], d[5] as i32)
        }
        Some(View::Shader(r, d)) if crate::resource::texture_memory(*r as This).is_some() => {
            format!(
                "texture object {r:#x} view_format={} {} view_levels={}",
                d.as_ref().map_or(0, |d| d[0]),
                texture_state(*r as This),
                d.as_ref().map_or("all".to_owned(), |d| format!("{}+{}", d[4], d[5] as i32))
            )
        }
        Some(v) => format!("{v:?}").chars().take(80).collect(),
    }
}

/// A view in a few words (diagnostics builds).
#[cfg(feature = "diagnostics")]
fn describe(view: Option<&View>) -> String {
    let texture = |r: This| {
        crate::resource::host_made(r).map(|t| {
            // SAFETY: a live resource.
            let d = unsafe { t.GetDesc() };
            format!("{}x{} f{} flags {:#x} of {r:?}", d.Width, d.Height, d.Format.0, d.Flags.0)
        })
    };
    match view {
        None => "no view".into(),
        Some(v @ View::Shader(r, _)) => texture(*r as This)
            .unwrap_or_else(|| format!("buffer {:?}", crate::descriptor::host::buffer_range(v))),
        Some(v @ View::Unordered(r, ..)) => match texture(*r as This) {
            Some(t) => format!("uav texture {t}"),
            None => format!(
                "uav resource {r:#x} buffer {:?}",
                crate::descriptor::host::buffer_range(v)
            ),
        },
        Some(View::Placed(u, r, d)) => format!(
            "placed uav={u} dim {} {}x{} f{} layout {:#x} at {:#x}",
            r[0],
            u64::from(r[4]) | u64::from(r[5]) << 32,
            r[6],
            r[8],
            r[11],
            u64::from(d[10]) | u64::from(d[11]) << 32
        ),
        // The first four values, as a colour rectangle's constants are.
        Some(View::Constant(address, size))
            if *size >= 16 && crate::texture::committed(*address as *const u8, 16) =>
        {
            // SAFETY: 16 committed bytes of title memory.
            let v = unsafe { (*address as *const [f32; 4]).read_unaligned() };
            format!("Constant({address:#x}, {size}) {v:?}")
        }
        Some(v) => format!("{v:?}").chars().take(60).collect(),
    }
}

/// The console's own primitive topologies.
const TRIANGLE_FAN: u32 = 6;
const RECTANGLES: u32 = 17;
const LINE_LOOP: u32 = 18;
const QUADS: u32 = 19;
const QUAD_STRIP: u32 = 20;

/// Whether redundant host state-setting calls (targets, topology, viewports,
/// scissors, blend factor, stencil ref, depth bounds) are skipped when the
/// host list already holds the same state (`MUD_BIND_CACHE=0`: set every
/// time).
fn bind_cache() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| std::env::var("MUD_BIND_CACHE").map_or(true, |v| v != "0"))
}

fn same_viewport(a: &D3D12_VIEWPORT, b: &D3D12_VIEWPORT) -> bool {
    a.TopLeftX.to_bits() == b.TopLeftX.to_bits()
        && a.TopLeftY.to_bits() == b.TopLeftY.to_bits()
        && a.Width.to_bits() == b.Width.to_bits()
        && a.Height.to_bits() == b.Height.to_bits()
        && a.MinDepth.to_bits() == b.MinDepth.to_bits()
        && a.MaxDepth.to_bits() == b.MaxDepth.to_bits()
}

fn same_viewports(a: &[D3D12_VIEWPORT], b: &[D3D12_VIEWPORT]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_viewport(x, y))
}

fn same_blend(a: Option<[f32; 4]>, b: Option<[f32; 4]>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.map(f32::to_bits) == y.map(f32::to_bits),
        (None, None) => true,
        _ => false,
    }
}

fn same_bounds(a: Option<[f32; 2]>, b: [f32; 2]) -> bool {
    a.is_some_and(|x| x.map(f32::to_bits) == b.map(f32::to_bits))
}

/// Fixed-function state, straight onto the host list.
pub(crate) fn viewports(list: &HostList, viewports: &[D3D12_VIEWPORT]) {
    // SAFETY: an open list.
    unsafe { list.list.quiet().RSSetViewports(viewports) };
}

pub(crate) fn scissors(list: &HostList, rects: &[RECT]) {
    // SAFETY: an open list.
    unsafe { list.list.quiet().RSSetScissorRects(rects) };
}

pub(crate) fn blend_factor(list: &HostList, factor: Option<&[f32; 4]>) {
    // SAFETY: an open list.
    unsafe { list.list.quiet().OMSetBlendFactor(factor) };
}

pub(crate) fn stencil_ref(list: &HostList, reference: u32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || format!("STENCIL REF {reference:#x}"));
    // SAFETY: an open list.
    unsafe { list.list.quiet().OMSetStencilRef(reference) };
}

pub(crate) fn depth_bounds(list: &HostList, min: f32, max: f32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || {
        format!("DEPTH BOUNDS {min}..{max}")
    });
    if crate::host::host().is_some_and(|h| h.depth_bounds())
        && let Some(l1) = list.list.list1_quiet()
    {
        // SAFETY: an open list on a device that supports depth bounds.
        unsafe { l1.OMSetDepthBounds(min, max) };
    }
}

/// The longest wait, in milliseconds, between two looks at a texture slot
/// whose memory is not there yet (`MUD_TEXTURE_LOOK_MS`; unset:
/// [`LOOK_CAP_MS`], or with `MUD_TEXTURE_LOOK_CAP=0` about four seconds
/// counted in passes, as before). The looks back off 1, 2, 4, ... frames up
/// to it. Measured (run light-22, `crate::texlate`): from the last look
/// that found a slot's memory away to its upload, half under 0.5 s but nine
/// in ten under 32 s: the memory had come long before.
fn look_ms() -> Option<u64> {
    static MS: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let asked = *MS.get_or_init(|| {
        let ms = std::env::var("MUD_TEXTURE_LOOK_MS").ok()?.trim().parse::<u64>().ok().filter(|&ms| ms > 0)?;
        tracing::info!(ms, "texture slots waiting for their memory are looked at at least this often (MUD_TEXTURE_LOOK_MS)");
        Some(ms)
    });
    // (Asked each pass: an A/B run turns the switch on and off.)
    asked.or_else(|| {
        if !crate::toggled!("MUD_TEXTURE_LOOK_CAP") {
            return None;
        }
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!(
                ms = LOOK_CAP_MS,
                "texture slots waiting for their memory are looked at at least this often (MUD_TEXTURE_LOOK_CAP; 0: up to 256 frames apart, as before)"
            )
        });
        Some(LOOK_CAP_MS)
    })
}

/// [`look_ms`] by default (`MUD_TEXTURE_LOOK_CAP`, on unless 0).
/// "Four seconds counted in passes" was 256 frames: the pass runs several
/// times a frame, so the time since the last one is a few milliseconds.
/// That is 8.5 s at the world's 30 frames a second and 17-21 s at its 12-15
/// (play-20261127-013509: "the last look that found the memory away to the
/// upload" a mean of 2.6 s, nine in ten under 8 s; waited for memory, a
/// mean of 6.7 s, where DirectStorage's requests take 4 ms and their status
/// entries are written 5 ms after they are enqueued, stream-20261126-224848).
/// Most slots that waited are found by such a look, not woken by news of
/// their memory (31,000 slots made due by mapped ranges for 108,000 that
/// waited). A look at a slot whose memory is away is a lookup in the
/// runtime's record of its views and costs no bytes: the world's 10,000-15,000
/// such slots are some 1,000 looks a frame at 15 frames a second, where
/// the pass found 1,000-13,000 away every five seconds (and spent 1-3 ms
/// a frame on its uploads); "passed over unmapped" in the frame line counts
/// them.
const LOOK_CAP_MS: u64 = 1000;

/// The milliseconds of a frame lately (a mean over the last frames), from
/// the pass's frame number and clock.
fn frame_ms(frame: u64, now: u64) -> u64 {
    use std::sync::Mutex;
    static LAST: Mutex<(u64, u64, f64)> = Mutex::new((0, 0, 50.0));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (was_frame, was_ms, mean) = *last;
    if frame > was_frame {
        if was_frame != 0 {
            let each = now.saturating_sub(was_ms) as f64 / (frame - was_frame) as f64;
            last.2 = mean * 0.9 + each.clamp(1.0, 2000.0) * 0.1;
        }
        last.0 = frame;
        last.1 = now;
    }
    (last.2 as u64).max(1)
}

/// The texture pass's bytes a frame by default ([`stage_mb`]).
const STAGE_MB_DEFAULT: u64 = 96;

/// The bytes of textures the pass over the heap's views stages a frame
/// (`MUD_TEXTURE_STAGE_MB`): 96 MiB whatever the card's memory, since
/// 2026-12-10; `auto`: by the card's memory as before
/// ([`staging_budget_per_frame`]: 384 MiB on a 24 GB card); a number: that
/// many MiB. With the pass's time a frame ([`stage_ms`]) and catch-up
/// ([`stage_catchup`]) at their new defaults, measured standing still at
/// native 1440p, three minutes each (recordings 001858 and 002322 of
/// 2026-12-10): 44 hitches against 83, median 47.2 fps against 44.8, the
/// worst second 40.1 fps against 0.8 (a stall), the median of the "1% low
/// over 10 s" windows 35 fps against 29, and no slot the title wrote fell
/// back for it (0 of 1,986 against 0 of 1,902). Returns the MiB (`None`:
/// `auto`) and whether a number was asked for (only then is the system's
/// memory pressure left out, `crate::residency::prefetch_limit`).
fn stage_mb() -> (Option<u64>, bool) {
    static MB: std::sync::OnceLock<(Option<u64>, bool)> = std::sync::OnceLock::new();
    *MB.get_or_init(|| match std::env::var("MUD_TEXTURE_STAGE_MB").ok().as_deref().map(str::trim) {
        Some("auto") => (None, false),
        Some(v) => match v.parse::<u64>() {
            Ok(mb) => (Some(mb), true),
            Err(_) => (Some(STAGE_MB_DEFAULT), false),
        },
        None => (Some(STAGE_MB_DEFAULT), false),
    })
}

/// The longest a pass over the heap's views stages textures, from its first
/// piece, in milliseconds (`MUD_TEXTURE_STAGE_MS`): 4 since 2026-12-10, 250
/// before. Measured with [`stage_mb`]'s new default: see there.
fn stage_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| std::env::var("MUD_TEXTURE_STAGE_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(4))
}

/// Whether the piece over the slots the title just wrote
/// (`MUD_WRITTEN_LAND_US`) takes them smallest texture first, the slots of
/// one texture together (`MUD_WRITTEN_SMALL_FIRST=1`; off by default; A/B-able
/// with `MUD_AB`). In slot order a few large textures took the piece's time
/// and bytes, and the rest fell back to the stand-in: in the frames of a
/// burst (release runs of 2026-12-10, after the first minute: 1.4-2.2 % of
/// frames, 870-1,130 gray slots a submission) 150-218 written slots a frame
/// fell back, 60 % of them "not reached". Smallest first shows the most
/// slots in the same time.
fn written_small_first() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_WRITTEN_SMALL_FIRST") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_WRITTEN_SMALL_FIRST"))
}

/// Whether uploads of textures picked by index whose memory reads as zeros
/// where the upload would read it are counted, and how many of them a later
/// look found changed (`MUD_ZERO_UPLOADS=1`; off). Zeros are black for the
/// block-compressed formats: a texture uploaded before the title filled its
/// memory shows black until a look at it again (4, 12, 40 frames on) finds
/// it changed. In the user's drives of 2026-12-10 (Test 27, launch 3) 2,001
/// and 8,001 textures were found changed since their upload, most of them 1
/// to 4 or 13 to 40 frames after it, while cars turned black and back.
fn zero_uploads_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_ZERO_UPLOADS"))
}

/// Whether such a texture is not uploaded while its memory reads as zeros:
/// looked at again the next frame, its slot showing what it showed (its
/// copy's last bytes, or the stand-in for a copy never written), for up to
/// [`ZERO_WAIT_MS`], then uploaded as it is, a texture that is black after
/// all (`MUD_ZERO_WAITS=1`; off by default; A/B-able).
fn zero_waits() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_ZERO_WAITS") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_ZERO_WAITS"))
}

/// How long [`zero_waits`] holds an upload of zeros back, in milliseconds.
const ZERO_WAIT_MS: u64 = 1_000;

/// Since the start: uploads of textures picked by index from memory that read
/// as zeros; of them, found changed by a later look; uploads held back by
/// [`zero_waits`]; and those uploaded after [`ZERO_WAIT_MS`] all the same.
static ZERO_UPLOADS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The slots (heap, slot) uploaded from zeros, until a look finds them
/// changed or the next upload reads other bytes ([`zero_uploads_on`]).
static ZERO_SLOTS: std::sync::Mutex<Option<std::collections::HashSet<(usize, u32)>>> = std::sync::Mutex::new(None);

/// The slots whose upload [`zero_waits`] holds back, and since when (ms).
static ZERO_HELD: std::sync::Mutex<Option<std::collections::HashMap<(usize, u32), u64>>> = std::sync::Mutex::new(None);

/// Whether the largest level of a texture uploaded from `len` bytes of title
/// memory at `at` reads as zeros ([`zero_sample`] of the last half): the
/// console keeps a slice's levels smallest first and the largest last, so
/// the last half lies in it. A sharper level streamed in whose bytes have not
/// landed yet shows black over all it covers, as the near cars' parts did
/// (2026-12-11); the smaller levels are there.
pub(crate) fn zero_largest(at: u64, len: u64) -> bool {
    len >= 8 << 10 && zero_sample(at + len / 2, len / 2)
}

/// Diagnostics: the latest frame a file or DirectStorage read landed in
/// title memory `[at, at + len)` (0: none noted; by 256 KiB, as
/// [`title_written_by`] keeps them).
#[cfg(feature = "diagnostics")]
pub(crate) fn kernel_read_frame(at: usize, len: usize) -> u64 {
    title_written_since(at, len)[TitleWrite::KernelRead as usize]
}

/// Whether `len` bytes of title memory at `at` read as zeros: eight pieces of
/// 512 bytes spread over them, the first and the last among them, of those
/// that could be read whole (a piece not there is not counted); false if
/// none could be.
pub(crate) fn zero_sample(at: u64, len: u64) -> bool {
    const PIECE: u64 = 512;
    const PIECES: u64 = 8;
    if len == 0 {
        return false;
    }
    let mut piece = [0u8; PIECE as usize];
    let mut read = 0;
    for i in 0..PIECES {
        let from = if len <= PIECE { 0 } else { (len - PIECE) * i / (PIECES - 1) };
        let n = PIECE.min(len) as usize;
        if crate::host::read_there((at + from) as *const u8, &mut piece[..n]) < n {
            continue;
        }
        if piece[..n].iter().any(|&b| b != 0) {
            return false;
        }
        read += 1;
    }
    read > 0
}

/// [`zero_waits`]: whether the upload of slot `key`, whose memory reads as
/// zeros, waits still (since when it first did, within [`ZERO_WAIT_MS`]).
fn zero_held(key: (usize, u32)) -> bool {
    let now = crate::host::now_ms();
    let mut held = ZERO_HELD.lock().unwrap_or_else(|e| e.into_inner());
    let map = held.get_or_insert_with(Default::default);
    let since = *map.entry(key).or_insert(now);
    if now.saturating_sub(since) < ZERO_WAIT_MS {
        ZERO_UPLOADS[2].fetch_add(1, Ordering::Relaxed);
        drop(held);
        zero_said();
        return true;
    }
    map.remove(&key);
    ZERO_UPLOADS[3].fetch_add(1, Ordering::Relaxed);
    false
}

/// Slot `key`'s memory reads as other bytes than zeros now: no longer held
/// back, nor one uploaded from zeros.
fn zero_gone(key: (usize, u32)) {
    let mut held = ZERO_HELD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = held.as_mut().filter(|m| !m.is_empty()) {
        map.remove(&key);
    }
}

/// Slot `key` is uploaded from `len` bytes at `at` that read as zeros
/// ([`zero_uploads_on`]): counted and noted, the first 16 said with what
/// `view` is.
fn zero_upload(key: (usize, u32), at: u64, len: u64, largest: bool, view: Option<&View>) {
    let n = ZERO_UPLOADS[0].fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut slots = ZERO_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        let set = slots.get_or_insert_with(Default::default);
        if set.len() < 1 << 16 {
            set.insert(key);
        }
    }
    // (16 in every ten seconds, not 16 for the run: a cold start's loading
    // took them all before; with the frame, to be matched with a Shift+F11
    // recording's, F11 alone until 2026-12-11.)
    static WINDOW: AtomicU64 = AtomicU64::new(u64::MAX);
    static IN_WINDOW: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms() / 10_000;
    let was = WINDOW.load(Ordering::Relaxed);
    if now != was && WINDOW.compare_exchange(was, now, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        IN_WINDOW.store(0, Ordering::Relaxed);
    }
    if IN_WINDOW.fetch_add(1, Ordering::Relaxed) < 16 {
        let (format, width, height) = match view {
            Some(View::Placed(false, resource, desc)) => (desc[0], resource[4], resource[6]),
            Some(View::Shader(_, Some(desc))) => (desc[0], 0, 0),
            _ => (0, 0, 0),
        };
        tracing::warn!(
            n,
            frame = crate::frame::current(),
            slot = key.1,
            address = format_args!("{at:#x}"),
            bytes = len,
            format,
            width,
            height,
            largest_level_only = largest,
            held = zero_waits(),
            "a texture picked by index is uploaded from memory that reads as zeros: black until a look finds it filled (MUD_ZERO_UPLOADS)"
        );
    }
    zero_said();
}

/// A look found slot `key` changed since its upload: counted if that upload
/// read zeros ([`zero_upload`]).
fn zero_changed(key: (usize, u32)) {
    let mut slots = ZERO_SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    if slots.as_mut().is_some_and(|set| set.remove(&key)) {
        ZERO_UPLOADS[1].fetch_add(1, Ordering::Relaxed);
    }
}

/// [`ZERO_UPLOADS`] said every ten seconds or so.
fn zero_said() {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = SAID.load(Ordering::Relaxed);
    if now.saturating_sub(was) < 10_000 || SAID.compare_exchange(was, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let [zeros, changed, held, given] = ZERO_UPLOADS.each_ref().map(|n| n.load(Ordering::Relaxed));
    tracing::info!(
        "textures picked by index whose memory read as zeros where their upload reads it, since the start (MUD_ZERO_UPLOADS): {zeros} \
         uploaded so, {changed} of them found changed by a look later (black until then); held back while it reads so \
         (MUD_ZERO_WAITS={}): {held} looks, {given} uploaded after {ZERO_WAIT_MS} ms all the same",
        u8::from(zero_waits())
    );
}

/// Whether a draw's constant buffer entry of a table that keeps the title's
/// slots ([`State::constants_in_place`]) is passed by as done when the slot
/// was made from that very record already and its view is there, as every
/// other entry is (`MUD_ENTRY_QUICK`), instead of asking `mirror`, which then
/// gives the view at once and does nothing (`MUD_CBV_QUICK`, on; `0`: asked,
/// as before; A/B-able). Its bytes are not counted for the port's line then.
///
/// In the scripted drive of 2026-12-10 12:19 (run C, `MUD_THIN_PROFILE=1`) the
/// tables took 115 ms a frame of the translating threads' 180, making the
/// host slots of the entries read directly 52 ms (68,006 a frame, 0.77 us
/// each); about 27,000 a frame were such constant buffers, every one of them
/// through `mirror` whatever it held.
fn cbv_quick() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_CBV_QUICK") {
        return on;
    }
    crate::toggled!("MUD_CBV_QUICK")
}

/// Whether a draw's table holding constant buffers keeps the title's slots
/// (renderer port 5) when a constant buffer's copy is not in place (a title
/// buffer object's copy, or a window of title memory; no copy is made for it),
/// as when all are in place (`MUD_PORT_CBV_COPIES=1`; off by default;
/// A/B-able): the slot's raw twin shows that copy
/// ([`State::constants_in_place`]: it fits a raw view, and the slot shows it
/// or is not made yet), and the list brings the constant buffer's range of it
/// up to date when it is submitted and keeps it until it has run, as a buffer
/// view's range read from a copy is ([`copy_read`]). The bytes the shader
/// reads are then those a table made afresh copies.
///
/// About 4,000-4,500 such tables a frame were made afresh (22-40 ms of the
/// translating threads a frame), 1,850-2,020 of them as a constant buffer had
/// a title buffer object's copy that is not in place (`MUD_CBV_AFRESH_WHY`,
/// 2026-12-10). With those alone (run 2 of 2026-12-10 14:33, scripted walk,
/// 30-second phases): 2,733 tables a frame made afresh against 3,553 in the
/// phases without it at about the same draws a frame. Windows too since:
/// the rest with "no copy" of their own were about 30 addresses a frame, all
/// in windows refreshed at each submission anyway.
fn port_cbv_copies() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_PORT_CBV_COPIES") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_PORT_CBV_COPIES"))
}

/// Since the last line ([`port_cbv_copies`]): constant buffers of tables kept
/// that had a copy not in place, and constant buffer ranges of such copies a
/// list was to bring up to date.
static CBV_COPIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`port_cbv_copies`]: the constant buffer the record at `handle` views, if
/// its copy is not in place: brought up to date when `list` is submitted and
/// kept until it has run (`crate::shadow::Shadow::refresh`, as `readable`
/// does for a buffer view's range).
fn copy_read(list: &HostList, handle: u64) {
    let Some(View::Constant(address, size)) = crate::descriptor::view(handle) else {
        return;
    };
    if size == 0 {
        return;
    }
    let read = crate::shadow::find_with(address, u64::from(size), |shadow| {
        if shadow.in_place() {
            return false;
        }
        shadow.refresh(list, address, u64::from(size));
        true
    });
    if read == Some(true) {
        CBV_COPIES[1].fetch_add(1, Ordering::Relaxed);
    }
}

/// Since the last line: constant buffer entries of tables kept in place whose
/// slot was made from another record (made now), and from the same one
/// ([`cbv_quick`]).
static CBV_KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// One such entry ([`CBV_KEPT`]; `same`: of the same record): counted on the
/// thread, and into [`CBV_KEPT`] every 1,024 (some 27,000 a frame, from every
/// translating thread).
fn cbv_kept(same: bool) {
    thread_local! {
        static HERE: std::cell::Cell<[u64; 2]> = const { std::cell::Cell::new([0; 2]) };
    }
    let mut here = HERE.get();
    here[usize::from(same)] += 1;
    if here[0] + here[1] >= 1024 {
        CBV_KEPT[0].fetch_add(here[0], Ordering::Relaxed);
        CBV_KEPT[1].fetch_add(here[1], Ordering::Relaxed);
        here = [0; 2];
        cbv_kept_said();
    }
    HERE.set(here);
}

/// [`CBV_KEPT`] said every ten seconds or so.
fn cbv_kept_said() {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = SAID.load(Ordering::Relaxed);
    if now.saturating_sub(was) < 10_000 || SAID.compare_exchange(was, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let [made, same] = CBV_KEPT.each_ref().map(|n| n.swap(0, Ordering::Relaxed));
    let [kept, read] = CBV_COPIES.each_ref().map(|n| n.swap(0, Ordering::Relaxed));
    tracing::info!(
        "constant buffer entries of draws' tables kept in place, over the last seconds: {made} made from another record (made now), \
         {same} made from the same one already, passed by as done (MUD_CBV_QUICK={}); of tables' constant buffers whose copy is not \
         in place, {kept} let their table keep the title's slots and {read} ranges of them brought up to date by their list \
         (MUD_PORT_CBV_COPIES={})",
        u8::from(cbv_quick()),
        u8::from(port_cbv_copies())
    );
}

/// Whether the piece over the slots the title just wrote (`MUD_WRITTEN_LAND_US`)
/// takes first those that show the gray stand-in after a texture, the title's
/// rewrites of a slot that showed one (a white flash there until it is made),
/// then the others (pop-in), each in the order they had
/// (`MUD_REWRITES_FIRST`, on by default since 2026-12-12, `0` off;
/// A/B-able: the texture sweep found it never tried while gray stand-ins
/// after a texture ran about 160 a second driving): the same bytes and time
/// a frame, only their order. In the user's drive of 2026-12-10 11:00 (Test
/// 16b) 132,787 written slots fell back to the stand-in as the frame's bytes
/// or time were spent, and while driving 12.4 slots a frame went gray where a
/// texture was (11.3 of them written), 21.2 where nothing was.
pub(crate) fn rewrites_first() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_REWRITES_FIRST") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // (off by default again since 2026-12-12 evening (the user: only what they tested and approved stays on); `1` on.)
    *ON.get_or_init(|| crate::switch::on("MUD_REWRITES_FIRST"))
}

/// The time the piece over the slots just written has of its own, counted
/// from its start, in milliseconds (`MUD_WRITTEN_SPAN_MS`; unset 3 since
/// 2026-12-12: "the frame's bytes or time spent" was the largest reason
/// written slots missed their submission, 80,368 of 167,859 in
/// play-1797088305, gray where a texture was; its A/B showed no fps cost,
/// 46.7-47.6 in all four combinations; 0: off, it shares [`stage_ms`]
/// counted from the pass's first piece, as before;
/// with `MUD_AB` naming it in diagnostics builds, 3 ms in its phase). Pieces
/// of the pass before it spent the 4 ms, and a burst's written slots found
/// none left. The frame's bytes ([`stage_mb`]) bound it as before.
fn written_span_ms() -> u64 {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_WRITTEN_SPAN_MS") {
        return if on { 3 } else { 0 };
    }
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| written_span_of(std::env::var("MUD_WRITTEN_SPAN_MS").ok().as_deref()))
}

/// [`written_span_ms`] for the variable's text: unset or not a number 0
/// (off by default again since 2026-12-12 evening (the user: only what they tested and approved stays on); a number of ms on), else the number. Pure.
fn written_span_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// Whether a piece of the pass that is not over slots just written yields
/// to a ticket of such slots ([`crate::texture::ahead::written_waits`]) as
/// soon as it has gone over one slot (`MUD_WRITTEN_YIELD=1`; off by default;
/// A/B-able with `MUD_AB`), not after a millisecond of it. In the release
/// runs of 2026-12-10 about 5 written slots a frame (20-25 % of those that
/// fell back in a burst) waited out the submission's wait ("wait over")
/// while such a piece went on.
fn written_yield() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_WRITTEN_YIELD") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_WRITTEN_YIELD"))
}

/// Whether the piece, at its `reached`-th slot (counted from 1, the one about
/// to be gone over) after `elapsed`, ends for a ticket of slots just written:
/// [`written_yield`] once one slot is done (each piece moves on by one at
/// least), else after a millisecond.
fn written_yields(reached: usize, elapsed: std::time::Duration) -> bool {
    yields_now(written_yield(), reached, elapsed)
}

/// [`written_yields`]'s rule, `at_once` for [`written_yield`].
fn yields_now(at_once: bool, reached: usize, elapsed: std::time::Duration) -> bool {
    if at_once { reached > 1 } else { elapsed >= std::time::Duration::from_millis(1) }
}

/// [`written_small_first`]'s order of the slots `due`: by the bytes of the
/// texture each shows from its first level (what the pass stages), then by
/// its address, so that slots of one texture come together; slots of no
/// placed texture first, as they are cheap to look at. Stable.
fn smallest_first(due: &mut [(u32, u64)], size_of: impl Fn(u32) -> Option<(u64, u64)>) {
    due.sort_by_cached_key(|&(index, _)| size_of(index).unwrap_or((0, 0)));
}

/// Whether a backlog of 1,024 or more slots due gets three times the bytes
/// and the time of [`stage_mb`] and [`stage_ms`] (`MUD_TEXTURE_CATCHUP=1`;
/// off by default since 2026-12-10, on before: a burst of 400 MB and more
/// staged in one frame set the hitches; measured with [`stage_mb`]'s new
/// default, see there).
fn stage_catchup() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_CATCHUP").is_some_and(|v| v == "1"))
}

/// Whether the texture pass's time and bytes a frame follow the backlog and
/// the frames' pace (`MUD_STAGE_ADAPT`, on by default, `0`: off; with `MUD_AB`
/// naming it, on and off phase by phase): [`adapt_stage`].
///
/// In the user's drives of 2026-12-10 (release, RT on; recordings 044703 and
/// 045501) the pass's time, not its bytes, held the uploads back: 6-7 MB a
/// frame against the 96 allowed, never 90 in a frame, and the slots the
/// title wrote that fell back "as the frame's bytes or time were spent" 13-16
/// a frame; with a backlog of 1,000 slots and more (90 seconds of 290, up to
/// 9,459-21,941 due) the pass did 136-146 textures a frame whether the
/// slowest list took under 40 ms or over 100 (not the translation), and in
/// two thirds of those frames the card and the submitting thread both left
/// 5 ms of the frame idle. The 4 ms of [`stage_ms`] (250 before, which let a
/// burst of 400 MB and more set the hitches) is right for a frame a burst
/// would lengthen, short for one with a backlog and a steady pace.
///
/// On by default since 2026-12-10 (`MUD_STAGE_ADAPT=0`: as before): in the
/// user's drive of that day (release, RT on, `MUD_AB=20` with
/// `MUD_TEXTURE_TIERS`, recording 065004, world frames) it alone gave the
/// best backlog's tail (textures due p90 1,126 against 4,946 with neither),
/// the fewest slots gray where a texture was (19.9 a frame against 24.9),
/// the written slots that fell back for the frame's time from 20.0 a frame
/// to 9.9, and 37.5 fps median against 34.0; with the tiers too it was no
/// better.
fn stage_adapt() -> bool {
    crate::toggled!("MUD_STAGE_ADAPT")
}

/// The frames' pace as the texture pass sees it, in milliseconds: the mean
/// of the last few frames (fast) and of the last seconds (slow); 0 before
/// there are two frames.
fn pace(frame: u64, now: u64) -> (f64, f64) {
    use std::sync::Mutex;
    // Frame number and clock last seen; the fast and the slow means.
    static LAST: Mutex<(u64, u64, f64, f64)> = Mutex::new((0, 0, 0.0, 0.0));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (was_frame, was_ms, fast, slow) = *last;
    if frame > was_frame {
        if was_frame != 0 {
            let each = (now.saturating_sub(was_ms) as f64 / (frame - was_frame) as f64).clamp(1.0, 2000.0);
            (last.2, last.3) = if fast == 0.0 { (each, each) } else { (fast * 0.7 + each * 0.3, slow * 0.98 + each * 0.02) };
        }
        (last.0, last.1) = (frame, now);
    }
    (last.2, last.3)
}

/// What [`adapt_stage`] chose for a pass.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    /// As set ([`stage_ms`], [`stage_mb`]).
    AsSet = 0,
    /// More: a backlog, and frames that hold their pace.
    Generous = 1,
    /// Less: frames getting longer (a burst would hitch).
    Tight = 2,
}

/// The texture pass's time (µs) and bytes a frame with [`stage_adapt`], from
/// those set (`span_us`, `bytes`), for a pass with `backlog` slots due on
/// time, in frames of `fast` and `slow` mean milliseconds ([`pace`]);
/// `written`: a piece over slots the title just wrote.
///
/// - **Tight** while the last frames run a quarter longer than those of the
///   last seconds: half of each, but for the slots just written, which keep
///   what is set (what the frame draws now; the rest waits).
/// - **Generous** with 512 slots due or more while the frames hold their
///   pace (the last no longer than those of the last seconds and a twentieth):
///   one and a half times as much at 512, twice at 1,024, three times from
///   2,048 on (12 ms and 288 MB at the defaults, under the 250 ms and 384 MB
///   before 2026-12-10).
/// - As set otherwise.
fn adapt_stage(span_us: u64, bytes: u64, backlog: usize, fast: f64, slow: f64, written: bool) -> (u64, u64, Stage) {
    let known = fast > 0.0 && slow > 0.0;
    if known && fast > slow * 1.25 {
        if written {
            return (span_us, bytes, Stage::AsSet);
        }
        return (span_us / 2, bytes / 2, Stage::Tight);
    }
    if backlog >= 512 && (!known || fast <= slow * 1.05) {
        // In quarters: 6 at 512, 8 at 1,024, 12 from 2,048 on.
        let quarters = 4 + 4 * backlog.min(2048) as u64 / 1024;
        return (span_us * quarters / 4, bytes * quarters / 4, Stage::Generous);
    }
    (span_us, bytes, Stage::AsSet)
}

/// [`adapt_stage`]'s last choice for a pass (a [`Stage`]), which scales the
/// background's bytes with [`texture_tiers`] ([`background_bytes`]).
static STAGE_NOW: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Since the last line: passes as set, generous, tight; the generous ones'
/// microseconds of time a frame, summed.
static STAGES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A pass's first piece chose `stage` and `us` of time: counted, and said
/// every ten seconds or so.
fn stage_chosen(stage: Stage, us: u64) {
    STAGE_NOW.store(stage as u8, Ordering::Relaxed);
    STAGES[stage as usize].fetch_add(1, Ordering::Relaxed);
    if stage == Stage::Generous {
        STAGES[3].fetch_add(us, Ordering::Relaxed);
    }
    static SAID: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = SAID.load(Ordering::Relaxed);
    if now.saturating_sub(was) < 10_000 || SAID.compare_exchange(was, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let [set, generous, tight, us] = STAGES.each_ref().map(|n| n.swap(0, Ordering::Relaxed));
    tracing::info!(
        "texture pass budget (MUD_STAGE_ADAPT) over the last seconds: passes as set {set}, generous {generous} (a mean {:.1} ms of time), tight {tight}",
        us as f64 / 1e3 / generous.max(1) as f64
    );
}

/// The bytes a frame background work may stage with [`texture_tiers`]:
/// [`background_mb`], and with [`stage_adapt`] twice as many while the pass
/// is generous and half while it is tight.
fn background_bytes() -> u64 {
    let bytes = background_mb() << 20;
    if !stage_adapt() {
        return bytes;
    }
    match STAGE_NOW.load(Ordering::Relaxed) {
        1 => bytes * 2,
        2 => bytes / 2,
        _ => bytes,
    }
}

/// Since the start, for the recording's frame and hitch lines (always
/// counted; `crate::overlay::record`):
/// - 0: microseconds the submitting thread spent bringing textures up to
///   date at submission (reading and detiling what lists upload,
///   `crate::host` `refresh_textures`; wall time, helpers included);
/// - 1-3: microseconds of `MakeResident` on new memory (`crate::host`
///   `resident`) on the threads that record lists, on the submitting
///   thread and its helpers, on other threads;
/// - 4-6: how many such calls, by the same threads;
/// - 7: bytes of texture uploads recorded into lists (the graphics queue);
/// - 8: bytes uploaded on the copy queue ahead of the lists
///   (`crate::texture::ahead`);
/// - 9, 10: with [`texture_tiers`], bytes the pass staged for background
///   work, and slots of it put off to a later frame for its cap.
pub(crate) static UPLOAD_COSTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

/// Whether the texture pass's bytes a frame come in two tiers
/// (`MUD_TEXTURE_TIERS=1`; off by default; with `MUD_AB` naming it in
/// diagnostics builds, on and off phase by phase): slots the title wrote, or
/// a notice of their memory made due, in this frame or the one before, and
/// those handed back to a list that needs them, take the whole budget
/// ([`stage_mb`]); the rest (textures written longer ago and still waiting,
/// their prefetch; uploads again after a look found them changed; looks
/// again) take at most [`background_mb`] a frame of it, and the rest of
/// those wait for later frames. A burst of a new area's textures is then
/// spread over frames without holding back what the frame is drawing.
pub(crate) fn texture_tiers() -> bool {
    #[cfg(windows)]
    {
        static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_TEXTURE_TIERS")) {
            return crate::ab::on(bit);
        }
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_TEXTURE_TIERS"))
}

/// The bytes a frame background work may stage with [`texture_tiers`]
/// (`MUD_TEXTURE_BACKGROUND_MB`, 48).
fn background_mb() -> u64 {
    static MB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MB.get_or_init(|| std::env::var("MUD_TEXTURE_BACKGROUND_MB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(48))
}

/// [`texture_tiers`]: the frame and the bytes background work staged in it.
static BACKGROUND: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether slot `index` is background work for [`texture_tiers`] in a pass
/// at `frame`: not one of a piece over the slots just written, nor handed
/// back to a list, nor written (or noticed) in this frame or the one before.
fn background_slot(host: &crate::descriptor::host::HostHeap, index: u32, frame: u64, of_written: bool, handed_back: bool) -> bool {
    !of_written && !handed_back && host.texture_slot_written_in(index).is_none_or(|written| written.saturating_add(1) < frame)
}

/// Whether background work may stage more in `frame` ([`background_mb`]).
fn background_room(frame: u64) -> bool {
    BACKGROUND[0].load(Ordering::Relaxed) != frame || BACKGROUND[1].load(Ordering::Relaxed) < background_bytes()
}

/// Background work staged `bytes` in `frame`.
fn background_spent(frame: u64, bytes: u64) {
    if BACKGROUND[0].swap(frame, Ordering::Relaxed) == frame {
        BACKGROUND[1].fetch_add(bytes, Ordering::Relaxed);
    } else {
        BACKGROUND[1].store(bytes, Ordering::Relaxed);
    }
    UPLOAD_COSTS[9].fetch_add(bytes, Ordering::Relaxed);
}

/// What kind of thread this is, for [`UPLOAD_COSTS`]: 0 one that records
/// lists (ours that translate them, or the title's own), 1 the submitting
/// thread or one working for it, 2 any other (the texture pass, uploads
/// ahead, ...).
fn thread_kind() -> usize {
    if crate::list::thin::translating() {
        return 0;
    }
    match std::thread::current().name() {
        // (The title's threads have no name of ours.)
        None => 0,
        Some(name) if name.starts_with("mudskipper-list") => 0,
        Some(name)
            if ["mudskipper-submit", "mudskipper-send", "mudskipper-late-wait", "mudskipper-relay", "mudskipper-prep", "mudskipper-wide"]
                .iter()
                .any(|stem| name.starts_with(stem)) =>
        {
            1
        }
        Some(_) => 2,
    }
}

/// `MakeResident` on new memory took `us` microseconds on this thread
/// ([`UPLOAD_COSTS`]).
pub(crate) fn note_resident(us: u64) {
    let kind = thread_kind();
    UPLOAD_COSTS[1 + kind].fetch_add(us, Ordering::Relaxed);
    UPLOAD_COSTS[4 + kind].fetch_add(1, Ordering::Relaxed);
    // (Of the list threads, the title's own: its time in our calls. A
    // frame of 651 ms with its present 580 ms late had 446.6 ms of
    // MakeResident on list threads and 2.3 ms of counted calls, 2026-12-10.)
    if kind == 0 && !crate::list::thin::translating() && std::thread::current().name().is_none() {
        crate::titlecalls::add(crate::titlecalls::Call::Resident, std::time::Duration::from_micros(us));
    }
}

/// Texture uploads of `bytes` were recorded into a list (`graphics`) or sent
/// on the copy queue ahead ([`UPLOAD_COSTS`]).
pub(crate) fn note_upload_bytes(graphics: bool, bytes: u64) {
    if bytes != 0 {
        UPLOAD_COSTS[if graphics { 7 } else { 8 }].fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Times the textures brought up to date at submission until dropped
/// ([`UPLOAD_COSTS`] 0).
pub(crate) struct RefreshTimed(std::time::Instant);

impl RefreshTimed {
    pub(crate) fn start() -> RefreshTimed {
        RefreshTimed(std::time::Instant::now())
    }
}

impl Drop for RefreshTimed {
    fn drop(&mut self) {
        UPLOAD_COSTS[0].fetch_add(self.0.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

/// Per-frame texture staging byte budget scaled from the adapter's local VRAM
/// budget (`None` keeps the 192 MiB baseline). A 12 GB card's budget (about
/// 10.5-11 GiB) takes 256 MiB since 2026-12-06 (plan-hardware-unlocks step
/// 3.3, by estimate: the backlog drains sooner); 8 GB cards keep 192. Since
/// 2026-12-10 only with `MUD_TEXTURE_STAGE_MB=auto` ([`stage_mb`]).
fn staging_budget_per_frame(vram_budget: Option<u64>) -> u64 {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    match vram_budget {
        Some(budget) if budget <= 6 * GIB => 96 * MIB,
        Some(budget) if budget >= 20 * GIB => 384 * MIB,
        Some(budget) if budget > 10 * GIB => 256 * MIB,
        _ => 192 * MIB,
    }
}

#[cfg(test)]
mod tests {
    use super::{staging_budget_per_frame, written_span_of, zero_sample};

    /// The written piece's own time (`MUD_WRITTEN_SPAN_MS`): off unless set
    /// (2026-12-12 evening).
    #[test]
    fn the_written_piece_has_no_time_of_its_own_unless_set() {
        assert_eq!(written_span_of(None), 0);
        assert_eq!(written_span_of(Some("x")), 0);
        assert_eq!(written_span_of(Some(" 0 ")), 0);
        assert_eq!(written_span_of(Some("5")), 5);
    }

    /// The written piece's order (`MUD_WRITTEN_SMALL_FIRST`): slots of no
    /// placed texture first, then by bytes, a texture's slots together, the
    /// order kept among equals.
    #[test]
    fn written_slots_go_smallest_texture_first() {
        let sizes = |index: u32| match index {
            1 => Some((4 << 20, 0x9000)),
            2 => Some((4096, 0x2000)),
            3 => None,
            4 => Some((4 << 20, 0x8000)),
            5 => Some((4096, 0x2000)),
            _ => Some((65536, 0x5000)),
        };
        let mut due: Vec<(u32, u64)> = [1, 2, 3, 4, 5, 6].iter().map(|&i| (i, 0)).collect();
        super::smallest_first(&mut due, sizes);
        assert_eq!(due.iter().map(|&(i, _)| i).collect::<Vec<_>>(), [3, 2, 5, 6, 4, 1]);
    }

    /// `MUD_LEVELS_FIRST`: the first level after the view's whose copy reads
    /// fewer bytes than the view, all of them mapped (the smaller levels lie
    /// nearest the start); none when no copy would begin later, none of them
    /// is all there, or the bytes are not known.
    #[test]
    fn a_texture_shows_from_its_first_level_all_there() {
        // Each level a quarter of the one before: level n reads 4^(8-n) KiB.
        let look = |mapped: u64| {
            move |level: u32| {
                let need = 4u64.pow(8 - level.min(8)) << 10;
                Some((level, need, need <= mapped))
            }
        };
        let len = 4u64.pow(8) << 10;
        assert_eq!(super::floor_level(0, len, look(70 << 10)), Some(5));
        assert_eq!(super::floor_level(0, len, look(4 << 10)), Some(7));
        assert_eq!(super::floor_level(2, 4u64.pow(6) << 10, look(300 << 10)), Some(4));
        assert_eq!(super::floor_level(0, len, look(0)), None);
        // A copy that would begin no later than the view's level.
        assert_eq!(super::floor_level(3, len, |_| Some((3, 1, true))), None);
        // As many bytes as the view: nothing smaller to show.
        assert_eq!(super::floor_level(0, 100, |_| Some((1, 100, true))), None);
        assert_eq!(super::floor_level(0, len, |_| None), None);
    }

    /// `MUD_ZERO_UPLOADS`: memory reads as zeros where every piece looked at
    /// is zero, the first and the last among them; one byte in a piece is
    /// enough to say it is filled; nothing readable is not zeros.
    #[test]
    fn memory_of_zeros_is_told_from_a_filled_one() {
        let mut memory = vec![0u8; 64 << 10];
        let at = memory.as_ptr() as u64;
        let len = memory.len() as u64;
        assert!(zero_sample(at, len));
        assert!(zero_sample(at, 100), "smaller than a piece");
        // The last piece is looked at.
        *memory.last_mut().unwrap() = 1;
        assert!(!zero_sample(memory.as_ptr() as u64, len));
        memory.fill(0);
        memory[0] = 7;
        assert!(!zero_sample(memory.as_ptr() as u64, len), "the first");
        assert!(!zero_sample(at, 0), "nothing to read");
    }

    /// `MUD_STAGE_ADAPT`: the pass's time and bytes as set with little due,
    /// more with a backlog while the frames hold their pace (by the
    /// backlog, at most three times), half while a burst lengthens them but
    /// for the slots just written.
    #[test]
    fn the_pass_budget_follows_the_backlog_and_the_pace() {
        use super::{Stage, adapt_stage};
        assert_eq!(adapt_stage(4000, 96, 100, 30.0, 30.0, false), (4000, 96, Stage::AsSet));
        assert_eq!(adapt_stage(4000, 96, 512, 30.0, 30.0, false), (6000, 144, Stage::Generous));
        assert_eq!(adapt_stage(4000, 96, 1024, 30.0, 29.0, false), (8000, 192, Stage::Generous));
        assert_eq!(adapt_stage(4000, 96, 9000, 30.0, 30.0, false), (12000, 288, Stage::Generous));
        // Before the pace is known, a backlog is enough.
        assert_eq!(adapt_stage(4000, 96, 2048, 0.0, 0.0, false).2, Stage::Generous);
        // Frames a tenth longer than those of the last seconds: as set.
        assert_eq!(adapt_stage(4000, 96, 9000, 33.0, 30.0, false).2, Stage::AsSet);
        assert_eq!(adapt_stage(4000, 96, 9000, 40.0, 30.0, false), (2000, 48, Stage::Tight));
        assert_eq!(adapt_stage(4000, 96, 9000, 40.0, 30.0, true), (4000, 96, Stage::AsSet));
    }

    /// A piece yields to slots just written after a millisecond of it,
    /// whatever it has done; with `MUD_WRITTEN_YIELD` once it has done one
    /// slot, however soon.
    #[test]
    fn a_piece_yields_to_written_slots() {
        use std::time::Duration;
        assert!(!super::yields_now(false, 5, Duration::from_micros(900)));
        assert!(super::yields_now(false, 1, Duration::from_millis(1)));
        assert!(!super::yields_now(true, 1, Duration::from_millis(5)), "one slot at least");
        assert!(super::yields_now(true, 2, Duration::ZERO));
    }

    /// Off, a draw's depth target goes as before: the write state unless
    /// its view is read-only. On, a pipeline that writes neither depth nor
    /// stencil only tests too, and the target takes both read states, as
    /// shaders then read depth textures; a colour texture asked for both
    /// takes the shader read states alone.
    #[test]
    fn a_draw_that_only_tests_depth_keeps_it_readable() {
        use super::{DEPTH_READ, DEPTH_WRITE, SHADER_RESOURCE, depth_target_state, only_tests};
        // Off: the view decides.
        assert!(!only_tests(false, DEPTH_WRITE, false, false));
        assert!(only_tests(false, DEPTH_READ, false, true));
        assert!(!only_tests(true, DEPTH_READ, false, false), "a dispatch has no depth target");
        assert_eq!(depth_target_state(false, false, false), DEPTH_WRITE);
        assert_eq!(depth_target_state(true, false, false), DEPTH_READ);
        assert_eq!(depth_target_state(true, true, false), DEPTH_READ | SHADER_RESOURCE);
        // On: the pipeline too.
        assert!(only_tests(false, DEPTH_WRITE, true, false));
        assert!(!only_tests(false, DEPTH_WRITE, true, true), "a pipeline that writes depth");
        assert!(!only_tests(true, DEPTH_WRITE, true, false));
        assert_eq!(depth_target_state(true, false, true), DEPTH_READ | SHADER_RESOURCE);
        assert_eq!(depth_target_state(false, true, true), DEPTH_WRITE);
        // Flags: 0x1 render target, 0x2 depth target, 0x8 no shader reads.
        let both = DEPTH_READ | SHADER_RESOURCE;
        assert_eq!(crate::host::legal_for(0x1, both), SHADER_RESOURCE);
        assert_eq!(crate::host::legal_for(0x2, both), both);
        assert_eq!(crate::host::legal_for(0x2 | 0x8, both), DEPTH_READ);
    }

    /// A table differing from another only in the slots the shader reads as
    /// constant buffers has another key and the same shape; one differing
    /// anywhere else another shape too. A plan's constant buffers are the
    /// descriptors first declared so.
    #[test]
    fn a_table_differing_in_its_constant_buffers_has_the_same_shape() {
        use super::{ResourceType, RootType, TablePlan, UsedResource, table_keys};
        let used = |kind, dword| UsedResource {
            kind,
            root: RootType::Table,
            table_offset_dwords: dword,
            lower_bound: 0,
            stride: 0,
            dwords: 8,
            user_data: 0,
            slot: 3,
        };
        let plan = TablePlan::new(
            &[
                used(ResourceType::Srv, 0),
                used(ResourceType::Cbv, 16),
                used(ResourceType::Srv, 8),
                // (Its first declaration is a view's.)
                used(ResourceType::Srv, 24),
                used(ResourceType::Cbv, 24),
                used(ResourceType::Cbv, 40),
            ],
            &[],
        );
        let cbvs = plan.groups[0].cbvs.clone();
        assert_eq!(cbvs, [2, 5]);

        let table = 0x1000;
        let records = |changed: Option<(u32, u32)>| {
            move |at: u64| {
                let k = ((at - table) / 32) as u32;
                let word = match changed {
                    Some((slot, word)) if slot == k => word,
                    _ => 100 + k,
                };
                [crate::descriptor::VIEW_TAG, word, 1]
            }
        };
        let keys = |changed| table_keys(table, 6, Some(&cbvs), records(changed));
        let (key, shape) = keys(None);
        assert_eq!(table_keys(table, 6, None, records(None)), (key, None));
        // The address is not part of a shape: the same table written at
        // another place of the heap is the same shape.
        assert_eq!(shape.map(|s| (s.0, s.1)), Some((0, 6)));
        let moved = 0x8000u64;
        let at_moved = move |at: u64| [crate::descriptor::VIEW_TAG, 100 + ((at - moved) / 32) as u32, 1];
        assert_eq!(table_keys(moved, 6, Some(&cbvs), at_moved).1, shape);
        for cbv in [2, 5] {
            let (other, same) = keys(Some((cbv, 7)));
            assert_ne!(other, key);
            assert_eq!(same, shape);
        }
        for view in [0, 1, 3, 4] {
            let (other, another) = keys(Some((view, 7)));
            assert_ne!(other, key);
            assert_ne!(another, shape);
        }
        // Another count is another shape.
        assert_ne!(table_keys(table, 7, Some(&cbvs), records(None)).1, shape);
    }

    #[test]
    fn staging_budget_scales_with_vram_budget() {
        const GIB: u64 = 1 << 30;
        const MIB: u64 = 1 << 20;
        assert_eq!(staging_budget_per_frame(None), 192 * MIB);
        assert_eq!(staging_budget_per_frame(Some(4 * GIB)), 96 * MIB);
        assert_eq!(staging_budget_per_frame(Some(6 * GIB)), 96 * MIB);
        assert_eq!(staging_budget_per_frame(Some(8 * GIB)), 192 * MIB);
        assert_eq!(staging_budget_per_frame(Some(10 * GIB)), 192 * MIB);
        assert_eq!(staging_budget_per_frame(Some(11 * GIB)), 256 * MIB);
        assert_eq!(staging_budget_per_frame(Some(12 * GIB)), 256 * MIB);
        assert_eq!(staging_budget_per_frame(Some(13 * GIB)), 256 * MIB);
        assert_eq!(staging_budget_per_frame(Some(14 * GIB)), 256 * MIB);
        assert_eq!(staging_budget_per_frame(Some(16 * GIB)), 256 * MIB);
        assert_eq!(staging_budget_per_frame(Some(20 * GIB)), 384 * MIB);
        assert_eq!(staging_budget_per_frame(Some(24 * GIB)), 384 * MIB);
        assert_eq!(staging_budget_per_frame(Some(32 * GIB)), 384 * MIB);
    }
}

#[cfg(test)]
mod record_hash_tests {
    use super::{Few, RecordHash};

    #[test]
    fn a_few_things_are_kept_in_order_however_many() {
        for n in 0..10u32 {
            let mut few: Few<u32, 4> = Few::default();
            (0..n).for_each(|i| few.push(n - i));
            assert_eq!(few.to_vec(), (0..n).map(|i| n - i).collect::<Vec<_>>());
            few.sort_unstable();
            assert_eq!(few.to_vec(), (1..=n).collect::<Vec<_>>());
        }
    }

    #[test]
    fn records_that_differ_hash_apart() {
        let of = |records: &[[u32; 3]]| {
            let mut h = RecordHash::default();
            records.iter().for_each(|r| h.add(*r));
            h.0
        };
        let mut seen = std::collections::HashSet::new();
        // One record, one word or two of it different; runs of zeros; order.
        for a in 0..64u32 {
            for b in 0..64u32 {
                for c in [0, 1, 0x8000_0000, u32::MAX] {
                    assert!(seen.insert(of(&[[a, b, c]])));
                    assert!(seen.insert(of(&[[1, 2, 3], [a, b, c]])));
                    assert!(seen.insert(of(&[[a, b, c], [1, 2, 3], [0, 0, 0]])));
                }
            }
        }
        assert!(seen.insert(of(&[])));
        // (One record of zeros is among the above.)
        let zeros: Vec<u64> = (2..100).map(|n| of(&vec![[0; 3]; n])).collect();
        assert!(zeros.iter().all(|h| seen.insert(*h)));
    }
}

#[cfg(test)]
mod memo_tests {
    use super::{EntriesReady, HostArg, HostArgs, MEMO_COUNTS, Memo, MemoStamp, RootKind, memo_count, memo_on};
    use mudskipper_shader::ResourceType;

    /// A root argument is set again only when it is another, or once what
    /// the host list holds there is no longer known.
    #[test]
    fn a_root_argument_is_set_again_only_when_it_changed() {
        // (`MUD_DRAW_MEMO=0` sets every one.)
        let on = memo_on();
        let mut args = HostArgs::default();
        assert!(!args.holds(3, HostArg::Constants(&[1, 2, 3])), "nothing known at first");
        assert_eq!(args.holds(3, HostArg::Constants(&[1, 2, 3])), on);
        assert!(!args.holds(3, HostArg::Constants(&[1, 2, 4])), "another value");
        assert!(!args.holds(3, HostArg::Constants(&[1, 2])), "fewer values");
        assert_eq!(args.holds(3, HostArg::Constants(&[1, 2])), on);
        // Parameters apart, and views by kind and address.
        assert!(!args.holds(0, HostArg::View(RootKind::Srv, 0x1000)));
        assert_eq!(args.holds(0, HostArg::View(RootKind::Srv, 0x1000)), on);
        assert!(!args.holds(0, HostArg::View(RootKind::Cbv, 0x1000)), "another kind");
        assert!(!args.holds(0, HostArg::View(RootKind::Cbv, 0x1100)), "another address");
        assert!(!args.holds(0, HostArg::Constants(&[0x1100])), "constants where a view was");
        assert_eq!(args.holds(3, HostArg::Constants(&[1, 2])), on, "left as it was");
        // Set beside it; a root signature set.
        args.forget(3);
        assert!(!args.holds(3, HostArg::Constants(&[1, 2])));
        args.forget(40);
        args.clear();
        assert!(!args.holds(0, HostArg::Constants(&[0x1100])));
        assert!(!args.holds(3, HostArg::Constants(&[1, 2])));
    }

    /// Table entries are told apart by every word of their record, the kind
    /// they are read as, whether the shader stores and the tested depth
    /// target; and kept no further than a bound.
    #[test]
    fn table_entries_are_kept_by_all_they_are_read_by() {
        let stamp = MemoStamp { epoch: 7, copies: 3, moment: 1 };
        let mut ready = EntriesReady::default();
        let key = ([5u32, 6, 7], ResourceType::Srv, true, 0usize);
        ready.note(key, (stamp, true, false));
        assert_eq!(ready.get(&key), Some(&(stamp, true, false)));
        for other in [
            ([6, 5, 7], ResourceType::Srv, true, 0),
            ([5, 6, 8], ResourceType::Srv, true, 0),
            ([5, 6, 7], ResourceType::Uav, true, 0),
            ([5, 6, 7], ResourceType::Srv, false, 0),
            ([5, 6, 7], ResourceType::Srv, true, 9),
        ] {
            assert_eq!(ready.get(&other), None, "{other:?}");
        }
        ready.remove(&key);
        assert_eq!(ready.get(&key), None);
        for rec in 0..EntriesReady::MOST as u32 {
            ready.note(([1, rec, 3], ResourceType::Srv, true, 0), (stamp, false, true));
        }
        assert_eq!(ready.0.len(), EntriesReady::MOST);
        // One known is noted again in place; a new one past the bound lets
        // the others go.
        ready.note(([1, 0, 3], ResourceType::Srv, true, 0), (stamp, true, true));
        assert_eq!(ready.0.len(), EntriesReady::MOST);
        ready.note(key, (stamp, false, true));
        assert_eq!(ready.0.len(), 1);
        assert_eq!(ready.get(&key), Some(&(stamp, false, true)));
    }

    /// Entries put in and taken out over and over never grow the map past
    /// the room it keeps from list to list.
    #[test]
    fn table_entries_coming_and_going_keep_the_room() {
        let stamp = MemoStamp { epoch: 1, copies: 0, moment: 0 };
        let mut ready = EntriesReady::default();
        let key = |n: u32| ([1, n, 3], ResourceType::Srv, false, 0);
        // Nearly full, then a new entry in and an old one out, over and
        // over: what is taken out leaves its place unusable until the map is
        // put in order.
        let full = EntriesReady::MOST as u32 - 1;
        for n in 0..400_000u32 {
            ready.note(key(n), (stamp, false, false));
            if n >= full {
                ready.remove(&key(n - full));
            }
            assert!(ready.0.capacity() <= EntriesReady::ROOM, "{} at {n}", ready.0.capacity());
        }
    }

    /// A list's map of table entries is kept when its list goes, empty, and
    /// the next list's first entry takes one kept. (None are kept on the
    /// streaming path of 11:55: `MUD_SOFT_PAGES=1` runs this.)
    #[test]
    fn maps_of_lists_gone_are_taken_by_the_next() {
        use std::sync::atomic::Ordering::Relaxed;
        if !super::rooms() {
            return;
        }
        let stamp = MemoStamp { epoch: 1, copies: 0, moment: 0 };
        let mut ready = EntriesReady::default();
        for n in 0..1000u32 {
            ready.note(([1, n, 3], ResourceType::Srv, false, 0), (stamp, false, false));
        }
        let kept = super::ROOM_COUNTS[1].load(Relaxed);
        drop(ready);
        assert!(super::ROOM_COUNTS[1].load(Relaxed) > kept || super::ROOMS.lock().unwrap().len() >= super::ROOMS_MOST);
        let taken = super::ROOM_COUNTS[0].load(Relaxed);
        let mut next = EntriesReady::default();
        next.note(([1, 0, 3], ResourceType::Srv, false, 0), (stamp, false, false));
        assert_eq!(next.0.len(), 1, "taken empty");
        assert!(super::ROOM_COUNTS[0].load(Relaxed) > taken || next.0.capacity() > 0);
    }

    /// A thread's counts reach the frame line once there are enough of them.
    #[test]
    fn counts_are_added_now_and_then() {
        use std::sync::atomic::Ordering::Relaxed;
        let before = MEMO_COUNTS[Memo::Index as usize][1].load(Relaxed);
        std::thread::spawn(|| (0..4096).for_each(|_| memo_count(Memo::Index, false))).join().expect("counted");
        // (Other tests count too, and the frame line takes them.)
        let after = MEMO_COUNTS[Memo::Index as usize][1].load(Relaxed);
        assert!(after >= before + 4096, "{before} {after}");
    }

    /// Fixed-function state comparisons are bit-exact (distinguishing -0.0 and
    /// NaN patterns) and `Few` compares inline and spilled storage alike.
    #[test]
    fn fixed_state_comparisons_are_bit_exact() {
        use super::{D3D12_VIEWPORT, Few, same_blend, same_bounds, same_viewports};
        let vp = |x: f32| D3D12_VIEWPORT {
            TopLeftX: x,
            TopLeftY: 0.0,
            Width: 1920.0,
            Height: 1080.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        assert!(same_viewports(&[vp(0.0)], &[vp(0.0)]));
        assert!(!same_viewports(&[vp(0.0)], &[vp(-0.0)]));
        assert!(!same_viewports(&[vp(0.0)], &[vp(1.0)]));
        assert!(same_blend(Some([1.0, 0.0, 0.5, 1.0]), Some([1.0, 0.0, 0.5, 1.0])));
        assert!(!same_blend(Some([0.0; 4]), Some([-0.0, 0.0, 0.0, 0.0])));
        assert!(!same_blend(Some([0.0; 4]), None));
        assert!(same_blend(None, None));
        assert!(same_bounds(Some([0.0, 1.0]), [0.0, 1.0]));
        assert!(!same_bounds(Some([0.0, 1.0]), [-0.0, 1.0]));
        assert!(!same_bounds(None, [0.0, 1.0]));

        let mut a = Few::<u32, 2>::default();
        let mut b = Few::<u32, 2>::default();
        assert_eq!(a, b);
        for v in [10, 20, 30] {
            a.push(v);
            b.push(v);
        }
        assert_eq!(a, b);
        b.push(40);
        assert_ne!(a, b);
    }

    /// `host_signature` returns the same cached static signature across threads.
    #[test]
    fn host_signature_is_cached_across_threads() {
        use super::host_signature;
        let Some(first) = host_signature(2, 12) else {
            return;
        };
        let second = host_signature(2, 12).expect("cached locally");
        assert!(std::ptr::eq(first, second));
        let other = std::thread::spawn(|| host_signature(2, 12).map(|s| s as *const _ as usize))
            .join()
            .expect("thread");
        assert_eq!(other, Some(first as *const _ as usize));
    }

    /// `MUD_TABLE_READ_MEMO`: off unless set, `check` its own mode, on for
    /// any other value but `0`.
    #[test]
    fn the_table_read_memo_is_off_unless_set() {
        use super::{ReadMemo, read_memo_mode};
        assert_eq!(read_memo_mode(None), ReadMemo::Off);
        assert_eq!(read_memo_mode(Some("0")), ReadMemo::Off);
        assert_eq!(read_memo_mode(Some(" 0 ")), ReadMemo::Off);
        assert_eq!(read_memo_mode(Some("1")), ReadMemo::On);
        assert_eq!(read_memo_mode(Some("check")), ReadMemo::Check);
        assert_eq!(read_memo_mode(Some("Check")), ReadMemo::Check);
    }

    /// Its counts reach the frame line once a thread has 1,024 of a kind.
    #[test]
    fn table_read_counts_are_added_now_and_then() {
        use super::{TABLE_READS, table_read_checked, table_read_count};
        use std::sync::atomic::Ordering::Relaxed;
        let before = TABLE_READS.each_ref().map(|c| c.load(Relaxed));
        std::thread::spawn(|| {
            (0..1024).for_each(|n| table_read_count(n % 4 == 0));
            (0..1024).for_each(|n| table_read_checked(n == 0));
        })
        .join()
        .expect("counted");
        let after = TABLE_READS.each_ref().map(|c| c.load(Relaxed));
        // (The frame line may take them meanwhile: at least, or nothing.)
        assert!(after[1] >= before[1] + 1024 || after[1] < before[1], "{before:?} {after:?}");
        assert!(after[2] >= before[2] + 1024 || after[2] < before[2], "{before:?} {after:?}");
    }
}

/// Whether tables whose constant buffers are all in place on 256 bytes keep
/// the title's slots without port 5 ([`State::constants_direct`],
/// `MUD_CBV_DIRECT`).
fn cbv_direct() -> bool {
    crate::toggled!("MUD_CBV_DIRECT")
}
