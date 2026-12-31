//! Draws on the host GPU (decision 0007, step 3). A list keeps the state
//! the title sets for its draws (pipeline, descriptor heaps, root
//! arguments, vertex and index buffers, targets); each draw then brings the
//! host list up to date: the host pipeline and our root signature, the
//! user data the translated shaders read, the host copies of the buffers
//! and descriptors they read, and the states of the textures involved.
//! State the host keeps across draws (viewports, scissors, blend factor,
//! stencil reference, topology, targets) is set on the host list as the
//! title sets it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use cmac_shader::{ResourceType, RootType, UsedResource};

use crate::askwhy::{Ask, Who};
use crate::descriptor::View;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::pipeline::host::{HostPipeline, QuadVariant};
use crate::tablefill::Described;

// 2026-12-15: isolate the optional one-walk sampler lookup from view-table binding.
mod samplers;
// 2026-12-15: send six existing descriptor words to two GI replacements.
mod gi;
mod hostviews;
mod replay;
// 2026-12-28: a stage's views bound from what the filling thread told of its tables, with no list.
mod direct;
// 2026-12-28: a stage's bind by what the list remembers of its last one.
mod keep;
pub(crate) use keep::let_go_spare as let_go_kept_binds;
// 2026-12-22: the table caches kept across changes of host copies, its sticky depth read
// and its fetch ahead.
mod stream;
// 2026-12-22: how many parts an indirect dispatch in parts needs.
mod split;
// 2026-12-22: a title recording that goes on in the host list of another (`crate::host`'s `carrying`).
mod segment;

/// A root argument as the title set it.
#[derive(Debug, Clone, Default)]
enum Root {
    #[default]
    None,
    /// A descriptor table's first descriptor (an address in a heap).
    Table(u64),
    Constants(Vec<u32>),
    // 2026-12-15. Keep length out of the four-word payload. Storing both fields would
    // grow every x64 slot from 24 to 32 bytes.
    Inline(u8, [u32; 3]),
    Four([u32; 4]),
    /// A root view's GPU address, and the size the engine's setter stored
    /// for it right before the bind (`crate::rootsize`; 0: none).
    View(u64, u64),
}

/// What a bind has worked out of a stage before its user data is written ([`State::user_word`]).
struct UserAsk<'a> {
    compute: bool,
    /// Where each table's list lies: (root parameter, offset).
    made: &'a [(u8, u32)],
    /// The stage reads its tables through lists.
    listed: bool,
    /// The shifts of its raw views, the rows of its constant views.
    shifts: u32,
    rows: [u32; PROMOTED_ROWS_WORDS],
    memory: Option<&'a crate::memory::Ready>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VertexView {
    address: u64,
    size: u32,
    stride: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct IndexView {
    address: u64,
    size: u32,
    format: u32,
}

/// What a depth view does with its texture ([`depth_state`]): writes it
/// or only tests it, as the legacy state of each
/// (`crate::host::HostList::uses`).
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;

thread_local! {
    /// While a stage's tables are walked (`State::bind`): whether that
    /// stage's shader can store to buffers (`Translated::stores`).
    static STORES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// And whether what runs for it may: it can, or a replacement runs in its
    /// place (`Translated::replaced`; `crate::same`, 2026-12-25).
    static WRITES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// The grid of pixels last read after a draw on this thread
    /// (`State::cells_after`): the host list, the target and the grid's
    /// first slot. The next draw there takes it as its "before".
    #[cfg(feature = "diagnostics")]
    static CELLS_READ: std::cell::Cell<(usize, usize, u64)> = const { std::cell::Cell::new((0, 0, 0)) };
    /// While a draw or dispatch is prepared (`State::bind`): the title
    /// textures its views move to unordered access, and those it reads
    /// through a view in another format that is a view of the texture
    /// itself (`crate::formatviews`).
    static CAST_USE: std::cell::RefCell<CastUse> = const {
        std::cell::RefCell::new(CastUse {
            written: Vec::new(),
            #[cfg(feature = "diagnostics")]
            read: Vec::new(),
            #[cfg(feature = "diagnostics")]
            both: false,
        })
    };
}

/// The pixel shaders of the title's decoration bake (the title:
/// `PS_BakeDecorations_*`), by the first 16 hex digits of their hash as the
/// frame listings print it. They draw into a 256x256 corner of 2048x2048
/// targets and name no texture in a table. Every form of them is known by its
/// name too (`crate::cullfirst::marks`): these six are the ones first met.
pub(crate) const BAKE_PIXEL_SHADERS: [&str; 12] = [
    // PS_BakeDecorations_*
    "c0a7fe77b1862e10",
    "0d1575a396dfe513",
    "b7cfd8dda91ebb6b",
    "280967ad158cee0b",
    // PS_DecorationBlend_* (one-time character decoration passes, #335)
    "fcee612943c008e0",
    "d126bcae5d5d8d26",
    // One-time env BRDF / area light / hair phase LUT integration (e4d137db, #335):
    // dropped once, these targets stay zeroed (black skin, crushed interiors).
    "a467d848ace5810d",
    "8992ac65c3b6b5eb",
    "f9b6e2728e0628b0",
    "1b86ffadd1d70850",
    "8919e24c5ce2816a",
    "2a0d503ba0532798",
];

// A buffer range a shader names through an unordered access view is given
// to shaders as written (snapshot before the submission, compare and write
// back after) only if that shader's code can store to buffers. The title
// binds buffers its shaders only read through such views, and every range
// declared costs a snapshot and a compare of its bytes: 3.97 GB a frame in
// 31 submissions, 0.49 s of snapshots and 0.28 s of comparing.

/// What the quad sample mask does to a draw ([`State::quad_class`]).
#[derive(Clone, Copy)]
enum Quad {
    /// Every pixel of the quad as the pipeline's own sample mask has it: drawn
    /// with the pipeline.
    Whole,
    /// Bit `(x & 1) | (y & 1) << 1` set: the pixel at window position (x, y)
    /// has a sample enabled; and whether a pixel has some of its samples but
    /// not all (drawn as if all were: the variant kills whole pixels).
    Pixels(u32, bool),
}

/// Outcome of [`State::prepare_for`] and [`State::execute_indirect`]: ready to
/// record, skipped because its quad sample mask enables no pixel (`MaskedOut`
/// returns without counting a drop or notifying occlusion queries), or dropped.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prepare {
    Ready,
    MaskedOut,
    Dropped,
}

/// Diagnostics: the quad sample mask's counts ([`quad_report`]).
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
enum QuadN {
    /// Per frame: masks set, of them not all enabled, of those put back by a
    /// pipeline set before a draw used them, and of those a draw used (of
    /// several set before one draw, the last).
    Set,
    SetOther,
    ResetUnused,
    UsedSets,
    /// Per frame: draws with a mask other than their pipeline's, by the
    /// pixels of the quad it enables (none: drawn for what their first stage
    /// stores), then 1 to 4.
    Pixels0,
    Pixels1,
    Pixels2,
    Pixels3,
    Pixels4,
    /// Per frame: of those, drawn with the variant, drawn whole, and with a
    /// pixel of only some of its samples; draws not recorded (no pixel).
    Variant,
    Whole,
    Partial,
    Skipped,
    /// Since the start: pixel programs' variants translated, of programs the
    /// console depth-tests before they run, of those storing through views;
    /// variant pipelines made, of them given a pixel stage.
    Translated,
    TranslatedFirst,
    TranslatedFirstStores,
    Made,
    MadeStage,
}

#[cfg(feature = "diagnostics")]
static QUAD: [AtomicU64; 18] = [const { AtomicU64::new(0) }; 18];

#[cfg(feature = "diagnostics")]
fn quad_count(n: impl Into<usize>, by: u64) {
    QUAD[n.into()].fetch_add(by, Ordering::Relaxed);
}

#[cfg(feature = "diagnostics")]
impl From<QuadN> for usize {
    fn from(n: QuadN) -> usize {
        n as usize
    }
}

/// Diagnostics: a pixel program's quad mask variant was translated; whether the
/// console depth-tests the program before it runs, and whether it stores.
#[cfg(feature = "diagnostics")]
pub(crate) fn quad_variant_translated(first: bool, stores: bool) {
    quad_count(QuadN::Translated, 1);
    if first {
        quad_count(QuadN::TranslatedFirst, 1);
        if stores {
            quad_count(QuadN::TranslatedFirstStores, 1);
        }
    }
}

/// Diagnostics: a quad mask variant pipeline was made; whether it was given a
/// pixel stage.
#[cfg(feature = "diagnostics")]
pub(crate) fn quad_variant_made(stage: bool) {
    quad_count(QuadN::Made, 1);
    if stage {
        quad_count(QuadN::MadeStage, 1);
    }
}

/// Diagnostics: each distinct quad sample mask value, the first time it is set
/// (at most 1,024 of them).
#[cfg(feature = "diagnostics")]
fn quad_value_seen(mask: u64) {
    static SEEN: std::sync::Mutex<Option<crate::host::FastSet<u64>>> = std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(Default::default);
    if seen.len() < 1024 && seen.insert(mask) {
        let fields = [0, 1, 2, 3].map(|i| format!("{:#06x}", (mask >> (16 * i)) & 0xffff));
        tracing::debug!(
            frame = crate::frame::current(),
            "quad sample mask: first set: {mask:#018x} (by pixel of the quad, x even y even, x odd y even, x even y \
             odd, x odd y odd: {})",
            fields.join(" ")
        );
    }
}

/// The quad sample mask lines (diagnostics), per frame and since the start.
#[cfg(feature = "diagnostics")]
fn quad_report(frames: f64) {
    use QuadN::*;
    let take = |n: QuadN| QUAD[n as usize].swap(0, Ordering::Relaxed) as f64 / frames;
    let [set, other, reset, used] = [Set, SetOther, ResetUnused, UsedSets].map(take);
    let [p0, p1, p2, p3, p4] = [Pixels0, Pixels1, Pixels2, Pixels3, Pixels4].map(take);
    let [variant, whole, partial, skipped] = [Variant, Whole, Partial, Skipped].map(take);
    let total = |n: QuadN| QUAD[n as usize].load(Ordering::Relaxed);
    tracing::debug!(
        "  quad sample mask, per frame: {set:.1} set ({other:.1} not all enabled, {used:.1} of those used by a draw, \
         {reset:.1} put back by a pipeline set before any draw used them); draws with a mask other than their \
         pipeline's: {:.1} by the pixels of the quad enabled: 1 {p1:.1}, 2 {p2:.1}, 3 {p3:.1}, 4 (fewer samples) \
         {p4:.1}, none {p0:.1} (drawn for their stores); {variant:.1} drawn with the variant, {whole:.1} drawn whole \
         (its variant not made yet, or none), {partial:.1} with a pixel of only some of its samples enabled (drawn as \
         all of them); {skipped:.1} draws not recorded (no pixel enabled); since the start: {} pixel programs' \
         variants translated ({} of programs the console depth-tests before they run, {} of those storing through \
         views, which the variant runs for pixels the depth test rejects), {} variant pipelines made ({} given a pixel \
         stage)",
        p0 + p1 + p2 + p3 + p4,
        total(Translated),
        total(TranslatedFirst),
        total(TranslatedFirstStores),
        total(Made),
        total(MadeStage),
    );
}

/// The indirect lines (diagnostics): root views inside list blocks, per
/// frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn window_report(frames: f64) {
    split_report(frames);
    quad_report(frames);
    let views = UPLOAD_VIEWS[0].swap(0, Ordering::Relaxed);
    let bytes = UPLOAD_VIEWS[1].swap(0, Ordering::Relaxed);
    if views > 0 {
        tracing::debug!(
            "  root views inside a block their list handed out (the list's allocation method): {:.1} a frame, {:.3} MB \
             a frame of blocks shown from the list's upload memory, no copy of title memory",
            views as f64 / frames,
            bytes as f64 / 1e6 / frames,
        );
    }
}

/// Diagnostics: an unordered access view a command binds, as
/// [`State::note_views`] tells them apart: title memory `[start, end)`, or a
/// texture by the title's resource (a placed one by its memory's address).
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewKey {
    Range(u64, u64),
    Texture(usize),
}

#[cfg(feature = "diagnostics")]
impl ViewKey {
    /// Whether the two name memory in common.
    fn meets(&self, other: &ViewKey) -> bool {
        match (self, other) {
            (ViewKey::Range(a, b), ViewKey::Range(c, d)) => a < d && c < b,
            (ViewKey::Texture(a), ViewKey::Texture(b)) => a == b,
            _ => false,
        }
    }
}

/// Diagnostics: a view bound in a host list: the title's barrier calls
/// ordering execute-indirect recorded into the list before its last bind,
/// and the barrier calls of any kind before its last bind by a command
/// that may store, if one did (`crate::barriers::epochs`).
#[cfg(feature = "diagnostics")]
struct Bound {
    key: ViewKey,
    ordering: u64,
    stored: Option<u64>,
}

/// Diagnostics: the unordered access views bound in one host list (its
/// number, [`HostList::id`]), whether an indirect execution of the title's
/// record was recorded into it, and the keys of the command in hand.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
struct Views {
    list: u64,
    bound: Vec<Bound>,
    indirect: bool,
    keys: Vec<ViewKey>,
}

#[cfg(feature = "diagnostics")]
impl crate::host::Reuse for Views {
    fn reuse(&mut self) {
        self.list = 0;
        self.bound.reuse();
        self.indirect = false;
        self.keys.reuse();
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires D3D12; two real shader-visible heaps, no title"]
fn every_rebound_stride_table_lives_until_the_list_is_released() {
    let list = crate::host::host().unwrap().new_list().unwrap();
    let heaps = [crate::descriptor::test_view_heap(), crate::descriptor::test_view_heap()];
    let mut state = Box::<State>::default();
    for heap in &heaps {
        state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
        let host = heap.host().unwrap();
        assert_eq!(state.heap_buffers(&list), host.strides_gpu());
    }
    for heap in &heaps {
        assert!(list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
    list.close();
    list.release();
    for heap in &heaps {
        assert!(!list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
    let host_pointers: Vec<usize> = heaps
        .iter()
        .map(|heap| std::ptr::from_ref(heap.host().unwrap()) as usize)
        .collect();
    {
        let mut guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = guard.get_or_insert_with(Default::default);
        for &at in &host_pointers {
            // `or_default` for `or_insert_with(Default::default)` (clippy's own fix, the same behaviour; 2026-12-08).
            picks.entry(at).or_default();
        }
    }
    drop(heaps);
    let guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
    for &at in &host_pointers {
        assert!(
            !guard.as_ref().is_some_and(|picks| picks.contains_key(&at)),
            "a destroyed heap's picks must go"
        );
    }
}

// Rebuilding shadow uses is still mandatory. Avoid re-emitting vertex slots the same
// recording already holds. A shorter prefix never proves a later slot valid.
#[derive(Default)]
struct VertexBindings {
    list: Option<u64>,
    views: Vec<D3D12_VERTEX_BUFFER_VIEW>,
}

impl VertexBindings {
    fn update(&mut self, list: u64, views: &[D3D12_VERTEX_BUFFER_VIEW]) -> Option<std::ops::Range<usize>> {
        if self.list != Some(list) {
            self.views.clear();
            self.list = Some(list);
        }
        let differs = |i: &usize| self.views.get(*i) != Some(&views[*i]);
        let first = (0..views.len()).find(differs)?;
        let last = (first..views.len()).rfind(differs)?;
        let changed = first..last + 1;
        if self.views.len() < views.len() {
            self.views.resize(views.len(), D3D12_VERTEX_BUFFER_VIEW::default());
        }
        self.views[changed.clone()].copy_from_slice(&views[changed.clone()]);
        Some(changed)
    }
}

#[test]
fn vertex_changes_follow_the_host_recording_and_known_prefix() {
    let v = |addr| D3D12_VERTEX_BUFFER_VIEW { BufferLocation: addr, SizeInBytes: 16, StrideInBytes: 8 };
    let mut b = VertexBindings::default();
    let mut a = [v(1), v(2), v(3), v(4)];
    assert_eq!(b.update(10, &a), Some(0..4));
    assert_eq!(b.update(10, &a[..1]), None);
    a[1] = v(5);
    assert_eq!(b.update(10, &a), Some(1..2));
    a[1].StrideInBytes = 4;
    a[3].SizeInBytes = 8;
    assert_eq!(b.update(10, &a), Some(1..4));
    assert_eq!(b.update(11, &a[..1]), Some(0..1));
    assert_eq!(b.update(11, &a), Some(1..4));
    b.list = None;
    assert_eq!(b.update(11, &a), Some(0..4));
    assert_eq!(b.update(11, &[]), None);
}

/// A dispatch the raw chain of Beer RR follows (`crate::rrraw`): the title's program, the frame it is of, and the
/// sibling that runs in its place (2026-12-22).
struct RawDispatch {
    program: u64,
    token: crate::rrraw::state::Token,
    boot: Option<crate::rrraw::state::BootFrame>,
    sibling: Option<&'static HostPipeline>,
}

/// What one title list has set, and what its host list was last given.
#[derive(Default)]
pub(crate) struct State {
    hud_radar_group: u8,
    /// 2026-12-17. Connect the selected GI bind on this recorder to its
    /// dispatch command. A refused bind must never appear as a dispatch.
    gi_bind: Option<(crate::shader_replace::Gi, bool)>,
    /// 2026-12-22, `CMAC_CLAMP_HOIST`: the argument clamp the next indirect dispatch of the same
    /// record may share; none with the switch at `0`. Any other bind drops it.
    clamp_run: Option<crate::indirect::hoist::ClampRun>,
    /// 2026-12-17. Allocate only on the opt-in A5 descriptor trial.
    staged_memo: Option<Box<StagedMemo>>,
    // 2026-12-17. Allocate transient table sets only on an eligible trial fill.
    transient: TransientTables,
    // 2026-12-17. Trial cache of completed, immutable table words.
    bundles: BundleWords,
    pipeline: usize,
    /// View heap, sampler heap.
    heaps: [usize; 2],
    graphics: Vec<Root>,
    compute: Vec<Root>,
    // 2026-12-15: storage only, never cache root bindings across resets.
    spare: ConstantPool,
    vertex: [VertexView; 32],
    /// 2026-12-22, another port No slot of `vertex` from this one on was set since the state was
    /// cleared.
    vertex_end: usize,
    index: IndexView,
    /// Bound render target and depth resources, for their host states.
    targets: Vec<usize>,
    depth: usize,
    /// The bound targets as one number, for the zones of the card's time
    /// (`crate::cardzones::mark`): another set, another zone.
    targets_key: u64,
    /// What the bound depth view needs of its texture ([`depth_state`]):
    /// `DEPTH_WRITE` or `DEPTH_READ`.
    depth_state: u32,
    /// The host list's last uses of its textures (`HostList::uses_key`)
    /// and the depth view's use when the targets were last noted as used:
    /// while both are the same they are not noted again
    /// ([`State::targets_used`]). Dropped whenever the targets are set.
    targets_noted: Option<((u64, u64), u32)>,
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
    /// The views those handles named when the title set the targets: what
    /// the host list is given when the targets are set on it again
    /// ([`State::set_again`]), whatever the title wrote into the
    /// descriptors since.
    target_views: Vec<crate::descriptor::RtvRecord>,
    depth_view: Option<crate::descriptor::RtvRecord>,
    viewports: Vec<D3D12_VIEWPORT>,
    scissors: Vec<RECT>,
    /// Reused output for the HUD's projected scissors; avoids one Vec allocation per draw.
    hud_scissors: Vec<RECT>,
    blend: Option<[f32; 4]>,
    stencil: Option<u32>,
    depth_bounds: Option<[f32; 2]>,
    /// The quad sample mask the title set since it last set a pipeline
    /// ([`State::set_quad_mask`]); none: the pipeline's own sample mask on all
    /// four pixels of the quad. A host list that continues this one after a
    /// cut needs nothing of it: every draw picks its pipeline and sets the
    /// mask's dword ([`State::quad_pipeline`]).
    quad_mask: Option<u64>,
    /// What the mask does to a draw with the host pipeline at this address
    /// ([`State::quad_class`]), until the title sets a mask or a pipeline.
    quad_classed: Option<(usize, Quad)>,
    /// The host list has empty scissor rectangles in place of the title's, for a draw whose
    /// quad mask variant is being made.
    quad_hidden: bool,
    /// The pixels of the quad the draw being bound enables, for its pixel
    /// stage's dword (`cmac_shader::emit::USER_QUAD_MASK`).
    quad_bits: u32,
    /// Diagnostics: a quad sample mask not all enabled was set and no draw has
    /// used it yet.
    #[cfg(feature = "diagnostics")]
    quad_unused: bool,
    /// Diagnostics: the unordered access views bound in the host list
    /// ([`State::note_views`]).
    #[cfg(feature = "diagnostics")]
    views: Views,
    /// What the host list has: pipeline, root signature, heaps.
    host_pipeline: usize,
    /// Graphics, compute.
    host_roots: [usize; 2],
    /// The root arguments the host list has under those root signatures.
    sent: Sent,
    host_heaps: [usize; 2],
    /// The host list ([`HostList::id`]) and the view heap's table (its GPU
    /// address) that [`State::heap_buffers`] and [`State::view_shifts`] last
    /// asked the list about: a bind of the same takes no lock of the list's.
    /// Cached `(list_id, heaps, gpu)` for `heap_buffers` ([0]) and `view_shifts` ([1]).
    heap_tables: [(u64, [usize; 2], u64); 2],
    /// The dynamic slots the list holds: title heap, first, count; given
    /// back when the list has run, is reset or released.
    dynamic: Vec<(usize, u32, u32)>,
    /// The host resources of the views made at single slots of the list's
    /// own that its tables' lists name (views not staged, unsigned twins):
    /// held until the list has run.
    held: Vec<HeldResource>,
    /// The state's place in the order of lists
    /// (`crate::descriptor::stage::Live`): live from its first bind of
    /// tables through lists until the list has run or is reset, so the
    /// staged slots its lists name stay what they show meanwhile, with
    /// nothing held for them.
    live: crate::descriptor::stage::Live,
    /// The staged slots the host list's tables named and made readable
    /// ([`Seen`]).
    seen: Seen,
    /// Root UAVs bound as one-view tables in this list: (title heap, title
    /// address; 0 for none, 0) → dynamic slot, and the host copy the slot
    /// shows: later draws of the list bring that one up to date, whatever
    /// copy the address would find by then (`shadow.rs` `tails`).
    root_uav_slots: crate::host::FastMap<(usize, u64, u64), RootSlot>,
    /// Graphics, compute: by root parameter, the view table the title bound
    /// there last, what describes it, and the list of a transient one
    /// ([`SlotTable`]).
    table_slots: [Vec<SlotTable>; 2],
    /// The lists of the title's persistent tables, by the table's index in
    /// its array (`crate::tablefill`): a persistent table is bound again
    /// at whatever slot with no fill, and its list stands while nothing
    /// wrote into it.
    persistent: crate::host::FastMap<u32, Box<Built>>,
    /// Recycled [`Built`] allocations for [`State::persistent`], capped so
    /// idle lists do not retain per-table scratch buffers indefinitely.
    // Boxed so each list keeps its address: lists are lent and put back by
    // their pointer (2026-12-07, for the code checker).
    #[allow(clippy::vec_box)]
    built_pool: Vec<Box<Built>>,
    /// What stands in a list's place while [`State::stand`] has it: a list
    /// is taken out and put back by its pointer, at every bind of a table.
    lent: Option<Box<Built>>,
    /// 2026-12-18. The records the bind of a persistent table works from once the table's
    /// rewrite lock is let go ([`StandSnap`]; nothing unless `CMAC_STAND_SNAPSHOT` is set).
    stand_snap: StandSnap,
    /// Single dynamic slots the list took and has not used yet, and the
    /// title heap they are of.
    singles: (usize, Vec<u32>),
    /// The raw view of each scratch chunk that holds lists, by the title
    /// heap and the chunk's buffer: its dynamic slot; under chunk 0, the
    /// slot that reads zeros for null constant views
    /// ([`State::null_constants`]).
    list_views: crate::host::FastMap<(usize, usize), u32>,
    /// Given up with the single slots (`CMAC_BYTE_VIEW_CACHE`) (2026-12-10).
    byte_views: crate::host::FastMap<(usize, [u64; 4], u8), (u32, ByteViewStamp)>,
    /// The stages' own lists of tables, given up with those slots (2026-12-22, `elide`).
    own_tables: elide::OwnTables,
    /// The pass over the view heap the list's close waits for (2026-12-22, `settle`).
    heap_pass_owed: u64,
    /// The list ran and its dynamic slots were given back.
    tables_gone: bool,
    /// The blocks the list handed out to the title (`list.rs`,
    /// `allocate_upload`) since its reset.
    upload_blocks: Vec<UploadBlock>,
    /// The host lists the recording was continued on (cuts at waits).
    part: u64,
    /// Vectors a bind fills and empties again ([`Scratch`]).
    scratch: Scratch,
    /// Host copies the list's draws found by address ([`Memo`]).
    memo: Memo,
    /// What the host list's vertex buffers and its index buffer were recorded
    /// from ([`InputKey`]); none: the next draw that reads them records them.
    input_vertex: Option<InputKey>,
    // 2026-12-15: only allocated by the vertex-difference trial.
    host_vertex: VertexBindings,
    input_index: Option<InputKey>,
    /// The host copies those recordings named (whether the index buffer's,
    /// the copy, the address and bytes asked): a draw that records nothing
    /// again still notes its use of each ([`crate::shadow::Shadow::used_by`]).
    input_copies: Vec<(bool, held::Held, u64, u64)>,
    /// What `crate::nativefind` counted at the addresses of the vertex copies among them, together,
    /// and at the index buffer's, before they were found (2026-12-28; [`State::inputs_stand`]).
    input_stamps: [u64; 2],
    /// Counted with `CMAC_CARD_TIMES` ([`State::count_stage`]): the stages bound last and the
    /// root arguments they had, as a hash.
    stage_last: [(usize, u64); 4],
    /// 2026-12-18. Where the list's promoted constant views read, by the bytes they name
    /// (`promoted::Kept`; nothing unless `CMAC_PROMOTE_BINDINGS` is set).
    promoted_kept: promoted::Kept,
    /// 2026-12-18. The runs of view slots the list filled for stages' bundles
    /// (`promoted::Bundles`; nothing unless `CMAC_PROMOTE_BUNDLE` is set).
    promoted_bundles: promoted::Bundles,
    /// 2026-12-22. The list's single slots by what they show on the host
    /// ([`hostviews`]; `CMAC_VIEW_CACHE_HOST_KEY`): given up with them.
    host_views: hostviews::HostViews,
    /// 2026-12-22. What stages' promoted views were bound at, by their records
    /// ([`replay`]; `CMAC_PROMOTED_CONTENT_REPLAY`): stands under `promoted_kept`.
    replay: replay::Replay,
    /// 2026-12-28. What the list remembers of the stages it bound ([`keep`]; none unless
    /// `CMAC_NATIVE_KEEP` is on, nor once the list closed): each stands under the list's part,
    /// number, serial and counts.
    kept_binds: Option<Box<keep::Memos>>,
    /// True only right after [`State::clear_for_recycle`], so [`State::reset`]
    /// on an untouched spare state can skip a redundant [`State::clear`].
    recycled_clean: bool,
    /// 2026-12-22. The fixed-function state a title recording before this one may have left on
    /// the host list both are in, until this one's first draw ([`State::settle_inherited`]).
    inherited: u8,
    /// 2026-12-25, `CMAC_CUT_DIAG` (G-K6, a measurement): the list's last indirect mesh execution,
    /// for the next one's adjacency and pipeline run (`crate::cutdiag::indirect`).
    cut_prev: crate::cutdiag::indirect::Prev,
    /// 2026-12-25, cut plan X9c (`CMAC_AMD_WINDOW_MASK_ONCE`): the indirect execution just recorded
    /// was a distant window draw, with the list's dispatches at its wait; its call marks the list
    /// when it is done ([`State::take_window_drawn`]).
    window_drawn: Option<u64>,
    /// 2026-12-26, the AMD speed plan's p08-s2 (`CMAC_AMD_W0_COUNTERS` on an AMD card, counts only):
    /// the last target set and pipeline set, for `crate::amd_speed::draw_indirect`. Read nowhere else.
    w0: crate::amd_speed::draw_indirect::Track,
    /// 2026-12-26, the AMD speed plan's p08-s4 (`CMAC_AMD_SKIP_SAME_TARGETS` on an AMD card): what the
    /// host list was given by the last target set, for `crate::amd_speed::draw_indirect::same_targets`.
    /// Untouched while the switch is off.
    same_targets: crate::amd_speed::draw_indirect::same_targets::Same,
    /// 2026-12-29, waste hunt 4 (`CMAC_AMD_CLAMP_AHEAD` on an AMD card): the title group of the last
    /// clamp and its clamps ahead, for `crate::amd_speed::draw_indirect::clamp_ahead`. Untouched while
    /// the switch is off.
    clamp_ahead: crate::amd_speed::draw_indirect::clamp_ahead::Ahead,
}

/// What a recording of the vertex buffers or the index buffer on a host list
/// rests on, beside the title's own set calls (which empty the note): the
/// list and its refreshes ([`HostList::refresh_key`]: another host list has
/// nothing set, and after the list's refreshes were emptied each copy is
/// asked again), the count of changes and the frame the host copies were
/// found at (as [`Memo`] keeps its answers; the count moves on past changes
/// that are not theirs, [`State::inputs_stand`]), and the pipeline's vertex
/// slots (0 for the index buffer).
type InputKey = ((u64, u64), u64, u64, u32);

/// The host resource of a view made at a single slot of a list's own
/// ([`State::held`]).
// (Held for the list's life: nothing reads it.)
struct HeldResource(#[allow(dead_code)] crate::descriptor::host::KeptResource);
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for HeldResource {}

/// The repeat check found a skipped push of `what` (at `at`, under the
/// note `note`) missing: counted, the first 16 said.
#[cfg(feature = "diagnostics")]
fn repeat_differs(what: &str, at: u64, note: u64) {
    use crate::descriptor::host::drawstat;
    drawstat::add(drawstat::REPEAT_DIFFERENT, 1);
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            note,
            "bind path check: {what} was skipped as a repeat but its list does not have it (the first 16 are said)"
        );
    }
}

/// Who asks the bind path for a host copy by address, for the counts
/// (`drawstat::FINDS` + this, but for the last).
#[derive(Clone, Copy)]
enum Asker {
    Vertex,
    Index,
    RootCbv,
    ViewBias,
    Constants,
    Indirect,
    /// A buffer view of a table, resolved by `buffer_copy` (one or two
    /// finds).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    TableView,
    /// Counted apart (`drawstat::FIND_ROOT_SRV`).
    RootSrv,
}

impl Asker {
    #[cfg(feature = "diagnostics")]
    fn words(self) -> &'static str {
        match self {
            Asker::Vertex => "a vertex buffer",
            Asker::Index => "an index buffer",
            Asker::RootCbv => "a root constant view",
            Asker::RootSrv => "a root shader resource view",
            Asker::ViewBias => "a root view's bias",
            Asker::Constants => "a table's constant view",
            Asker::Indirect => "indirect arguments or count",
            Asker::TableView => "a table's buffer view",
        }
    }
}

mod constants_once;
// A table's list placed as it is, a stage's own list found again (`CMAC_STAGE_ELIDE`,
// `CMAC_OWN_TABLE_CACHE`).
mod elide;
mod held;
// A list closes only once the frame's pass over the view heap is done (`CMAC_HEAP_PASS_SETTLE`).
mod settle;

/// Slots of a [`Memo`].
const MEMO_SLOTS: usize = 64;

/// The host copies `crate::shadow::find` gave a list's draws, by (address,
/// length), one per slot by a hash of the two (a later answer takes the
/// slot); bytes of the fed heap are answered ahead of it ([`Memo::find`]). An answer stands while no change was told
/// (`crate::descriptor::stage::seq`: every change of what `find` answers
/// for an address is told, `crate::shadow`), in the frame it was given in.
/// Emptied when the count moves or the frame changes (at the next ask), and
/// when the list's tables are done or its state cleared: it holds copies no
/// longer than the list's own refreshes do, and never keeps a window of
/// memory outside buffers from being let go once its list has run
/// (`crate::shadow::let_go_idle` lets one go only when nothing else holds
/// it).
#[derive(Default)]
struct Memo {
    /// Address, bytes, copy, and what `crate::nativefind` counted at the address (2026-12-28).
    slots: Vec<Option<(u64, u64, std::sync::Arc<crate::shadow::Shadow>, u64)>>,
    /// Slots that hold an answer.
    filled: usize,
    /// The count of changes and the frame the answers were given at.
    seq: u64,
    frame: u64,
    /// Whether answers outlive a change that is not at their address (`CMAC_NATIVE_FINDS`): else
    /// they go when `seq` does, and their stamps say nothing.
    near: bool,
    /// The scratch memory the list's draws were answered with for constant views filled from
    /// title memory (`constants_once`, 2026-12-22), by the list's own stamp.
    once: constants_once::Kept,
}

impl Memo {
    fn clear(&mut self) {
        self.once.clear();
        if self.filled > 0 {
            self.slots.iter_mut().for_each(|s| *s = None);
            self.filled = 0;
        }
    }

    /// The copy `crate::shadow::find(address, len)` gives now: kept, or
    /// found and kept.
    #[track_caller]
    fn find(&mut self, address: u64, len: u64, asker: Asker) -> Option<std::sync::Arc<crate::shadow::Shadow>> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        #[cfg(not(feature = "diagnostics"))]
        let _ = asker;
        // Bytes of the fed heap: its one copy, which every title buffer in
        // the heap answers with and no change replaces
        // (`crate::descriptor::host::fed_bytes`): no lookup, nothing kept.
        if let Some(fed) = crate::heapfeed::copy_holding(address, len) {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_FED, 1);
                let stamp = crate::descriptor::stage::buffer_seq();
                let fresh = crate::shadow::find(address, len);
                resolved_check::compare(
                    asker.words(),
                    "the fed heap",
                    address,
                    len,
                    stamp,
                    None,
                    Some((fed, address, len)),
                    fresh.as_ref().map(|f| (f, address, len)),
                );
            }
            return Some(fed.clone());
        }
        // (Before the find: a change it does not see moves the count after. 2026-12-22.)
        let seq = crate::descriptor::stage::buffer_seq();
        let frame = crate::frame::current();
        let near = crate::nativefind::on();
        if frame != self.frame || near != self.near || (seq != self.seq && !near) {
            self.clear();
            self.seq = seq;
            self.frame = frame;
            self.near = near;
        } else if seq != self.seq {
            // (2026-12-28: each answer says itself whether the change was at its address. The
            // scratch memory of the constants goes as it always did.)
            self.once.clear();
            self.seq = seq;
        }
        // (Before the find, as the count.)
        let stamp = if near { crate::nativefind::stamp(address) } else { 0 };
        if self.slots.is_empty() {
            self.slots.resize_with(MEMO_SLOTS, || None);
        }
        let h = (address ^ address >> 17 ^ len.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let i = (h >> 58) as usize % MEMO_SLOTS;
        if let Some((a, l, shadow, kept)) = &self.slots[i]
            && *a == address
            && *l == len
            && *kept == stamp
        {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_MEMO, 1);
                let fresh = crate::shadow::find(address, len);
                resolved_check::compare(
                    asker.words(),
                    "the draw state's memo",
                    address,
                    len,
                    self.seq,
                    None,
                    Some((shadow, address, len)),
                    fresh.as_ref().map(|f| (f, address, len)),
                );
            }
            shadow.used_again();
            return Some(shadow.clone());
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(
            match asker {
                Asker::RootSrv => drawstat::FIND_ROOT_SRV,
                asker => drawstat::FINDS + asker as usize,
            },
            1,
        );
        let found = crate::shadow::find(address, len);
        if let Some(shadow) = &found {
            if self.slots[i].is_none() {
                self.filled += 1;
            }
            self.slots[i] = Some((address, len, shadow.clone(), stamp));
        }
        found
    }
}

/// Diagnostics builds: every kept answer
/// used is compared with the one found now; differences counted, the first
/// few said.
#[cfg(feature = "diagnostics")]
mod resolved_check {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use crate::descriptor::host::drawstat;
    use crate::shadow::Shadow;

    /// A kept answer (`kept`: copy, address, bytes) against the one found
    /// now (`fresh`), for `asker`, kept by `cache` with the count of
    /// changes at `stamp`: a memo's (`range` none: any change since empties
    /// it), or a staged view's, the count up to which no change told met
    /// its `range`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compare(
        asker: &str,
        cache: &str,
        address: u64,
        len: u64,
        stamp: u64,
        range: Option<(u64, u64)>,
        kept: Option<(&Arc<Shadow>, u64, u64)>,
        fresh: Option<(&Arc<Shadow>, u64, u64)>,
    ) {
        drawstat::add(drawstat::CHECK_COMPARED, 1);
        let same = match (kept, fresh) {
            (Some(k), Some(f)) => Arc::ptr_eq(k.0, f.0) && k.1 == f.1 && k.2 == f.2,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        // A change told since the stamp that could account for it: the kept answer may be
        // one a change on another thread replaced meanwhile. None: a change of the answer
        // was not told (the premise of the kept answers).
        let now = if range.is_some() { crate::descriptor::stage::seq() } else { crate::descriptor::stage::buffer_seq() };
        let told = match range {
            Some(range) => crate::descriptor::stage::met_since(stamp, range),
            None => now != stamp,
        };
        drawstat::add(if told { drawstat::CHECK_DIFFERENT_TOLD } else { drawstat::CHECK_DIFFERENT }, 1);
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Relaxed) < 16 {
            let copy = |c: Option<(&Arc<Shadow>, u64, u64)>| match c {
                Some((s, a, l)) => {
                    let (start, bytes) = s.span();
                    format!("copy {} of {start:#x}+{bytes:#x} ({}), read {a:#x}+{l:#x}", s.id(), s.placement())
                }
                None => "none".into(),
            };
            tracing::warn!(
                address = format_args!("{address:#x}"),
                len,
                stamp,
                now,
                told,
                "bind path check: {cache} kept for {asker} another host copy than a find gives now: kept {}, found {} \
                 (the first 16 are said)",
                copy(kept),
                copy(fresh),
            );
        }
    }
}

/// The temporaries of a bind, kept with the list's state so that a bind
/// allocates none (a run's profile: heap allocation 6% of the recording
/// threads' samples). Each is emptied where it is filled; what one holds
/// between binds is never read.
#[derive(Default)]
struct Scratch {
    /// A stage's user-data dwords ([`State::bind`]).
    values: Vec<u32>,
    /// The tables' user-data dwords of a stage that reads its tables
    /// through lists, by root parameter ([`State::table_lists`]).
    made: Vec<(u8, u32)>,
    /// [`State::memory_ready`]: the root views' addresses and the root
    /// constants.
    addresses: Vec<u64>,
    constants: Vec<u32>,
    /// [`State::set_targets`]: the host's render target views.
    rtvs: Vec<D3D12_CPU_DESCRIPTOR_HANDLE>,
    /// [`State::table_lists`]: the words of the stage's own lists, where
    /// the stage reads each table's list, and the entries one table
    /// selects.
    words: Vec<u32>,
    starts: Vec<Placed>,
    selected: Vec<u32>,
    /// [`State::bind_direct`]: the root arguments it found, in the order they are set.
    direct: Vec<direct::Set>,
}

impl Scratch {
    fn clear(&mut self) {
        use crate::host::Reuse;
        let Scratch { values, made, addresses, constants, rtvs, words, starts, selected, direct } = self;
        direct.reuse();
        values.reuse();
        made.reuse();
        addresses.reuse();
        constants.reuse();
        rtvs.reuse();
        words.reuse();
        starts.reuse();
        selected.reuse();
    }
}

/// Memory the list handed out for the CPU to write and the GPU to read at
/// the same address, the list's until its reset: ours, from our heap, not
/// title memory. A root view bound inside it shows the block's bytes as
/// they are when the list is submitted, in the host list's upload memory;
/// no copy of title memory is made for it.
struct UploadBlock {
    start: u64,
    len: u64,
    /// The block's bytes in the host list's upload memory: the buffer, the
    /// offset there and the host GPU address. Made at the first bind, and
    /// again after a cut (the part before keeps its own memory).
    copy: Option<(ID3D12Resource, u64, u64)>,
}

/// Root views bound inside a list's upload block, and their bytes, since
/// the last report.
#[cfg(feature = "diagnostics")]
static UPLOAD_VIEWS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

impl Drop for State {
    fn drop(&mut self) {
        for &(heap, first, n) in &self.dynamic {
            crate::descriptor::release_dynamic(heap, first, n);
        }
    }
}

impl State {
    /// The list's submission has run (submissions are waited for): the
    /// dynamic slots its lists and root views took, and what those slots
    /// show, are given back, not kept until the title resets the list.
    /// shortcut: a list the title runs a second time without a reset then
    /// reads slots others may have taken (logged once).
    pub(crate) fn tables_done(&mut self) {
        self.mark_used();
        self.memo.clear();
        self.promoted_kept.clear();
        // (2026-12-18: its runs are of the dynamic slots given back below.)
        self.promoted_bundles.clear();
        // (2026-12-22: so are the slots it names.)
        self.host_views.clear();
        self.input_vertex = None;
        self.input_index = None;
        self.host_vertex.list = None;
        self.input_copies.clear();
        // The staged slots its lists named may be given back.
        self.live.end();
        // 2026-12-17. A replay must not reuse a released scratch view.
        self.bundles.0.clear();
        self.transient.clear();
        if self.tables_gone && self.dynamic.is_empty() {
            return;
        }
        if self.tables_gone {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("descriptor tables: a list ran again after they were given back"));
        }
        for (heap, first, n) in self.dynamic.drain(..) {
            crate::descriptor::release_dynamic(heap, first, n);
        }
        self.held.clear();
        self.root_uav_slots.clear();
        // The lists name the slots given back: built again at their next
        // bind (the tables stay described).
        self.table_slots.iter_mut().flatten().for_each(|s| s.built.reuse());
        for (_, mut b) in self.persistent.drain() {
            b.reuse();
            if self.built_pool.len() < BUILT_POOL_MOST {
                self.built_pool.push(b);
            }
        }
        crate::host::Reuse::reuse(&mut self.persistent);
        self.singles.1.clear();
        self.list_views.clear();
        self.byte_views.clear();
        self.own_tables.clear();
        self.tables_gone = true;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ByteViewStamp {
    part: u64,
    list: u64,
    live: u64,
    counts: Counts,
}

fn byte_view_cache() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("CMAC_BYTE_VIEW_CACHE")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
            .unwrap_or(true)
    })
}

fn standing_fast() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("CMAC_STANDING_FAST")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
            .unwrap_or(true)
    })
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: [`stand_snapshot`], whatever the environment says.
    static TEST_STAND_SNAPSHOT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// 2026-12-18. `CMAC_STAND_SNAPSHOT`. "No driver calls, staging, residency waits or scratch
/// uploads under the rewrite lock": without the switch [`State::stage_lists`] holds the lock
/// across [`State::stand`] and the views made after it, so a bind that makes views for a
/// table seen for the first time keeps the title's rewriting thread waiting, and that
/// thread, holding the locks of the translating threads it has passed already, keeps every
/// other draw of that table waiting.
///
/// What is read is the same: each record once, whole, under the lock, where without the
/// switch it is read (again at each use) under the lock. The list remembers the write count
/// read under the same hold as its records, as before, so a rewrite that lands after the
/// snapshot leaves this bind the list of the table before it and is found at the next bind.
fn stand_snapshot() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_STAND_SNAPSHOT.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = default_on("CMAC_STAND_SNAPSHOT");
        if on {
            tracing::info!(
                "draw: a persistent table's records are read into a snapshot and its rewrite lock let go before \
                 the bind's work (CMAC_STAND_SNAPSHOT, from vodka 0.7.7)"
            );
        }
        on
    })
}

/// 2026-12-18. One bind's records of a persistent table (`CMAC_STAND_SNAPSHOT`,
/// [`stand_snapshot`]), read under the table's rewrite lock: by the table's slot those of
/// its layout the bind may read, and those at the places the stage moves halves through.
/// A slot not taken at this bind holds an earlier bind's bytes and is never read
/// ([`StandSnap::at`] answers with the record's own handle for it, and says so once).
#[derive(Default)]
struct StandSnap {
    /// Whether this bind works from the snapshot.
    on: bool,
    records: Vec<[u64; 4]>,
    /// The slots taken at this bind, as bits.
    have: Vec<u64>,
    /// Beside each half place of the stage: its record, where the place is in the heap.
    halves: Vec<Option<[u64; 4]>>,
}

impl StandSnap {
    /// A bind without a snapshot: every record is read at its handle.
    fn none(&mut self) {
        self.on = false;
        self.halves.clear();
    }

    /// A bind with one, of a table of `count` slots: nothing taken yet.
    fn begin(&mut self, count: usize) {
        self.on = true;
        self.have.clear();
        self.have.resize(count.div_ceil(64), 0);
        if self.records.len() < count {
            self.records.resize(count, [0; 4]);
        }
        self.halves.clear();
    }

    /// Takes the record of slot `k`, at `handle` (none: a slot past the heap's end, which has
    /// no record and is never read).
    fn take(&mut self, k: u32, handle: Option<u64>) {
        let Some(bits) = self.have.get_mut(k as usize / 64) else { return };
        if *bits & 1 << (k % 64) == 0 {
            *bits |= 1 << (k % 64);
            self.records[k as usize] = handle.map_or([0; 4], record_whole);
        }
    }

    /// [`StandSnap::take`] of every `(slot, handle)` (handle 0: past the heap's end), their
    /// records read in batches of [`crate::descriptor::TABLE_BATCH`] with one fence each
    /// into room not zeroed first.
    fn take_all(&mut self, slots: impl Iterator<Item = (u32, u64)>) {
        use crate::descriptor::TABLE_BATCH;
        let mut ks = [0u32; TABLE_BATCH];
        let mut handles = [0u64; TABLE_BATCH];
        let mut n = 0;
        let flush = |this: &mut Self, ks: &[u32], handles: &[u64]| {
            let mut read = [const { std::mem::MaybeUninit::<[u64; 4]>::uninit() }; TABLE_BATCH];
            let read = &mut read[..handles.len()];
            crate::descriptor::read_records_handles_uninit(handles, read);
            for (&k, record) in ks.iter().zip(read.iter()) {
                // SAFETY: every element is written by the read.
                this.records[k as usize] = unsafe { record.assume_init() };
            }
        };
        for (k, handle) in slots {
            let Some(bits) = self.have.get_mut(k as usize / 64) else { continue };
            if *bits & 1 << (k % 64) != 0 {
                continue;
            }
            *bits |= 1 << (k % 64);
            (ks[n], handles[n]) = (k, handle);
            n += 1;
            if n == TABLE_BATCH {
                flush(self, &ks, &handles);
                n = 0;
            }
        }
        if n > 0 {
            flush(self, &ks[..n], &handles[..n]);
        }
    }

    /// Where the record of slot `k` is read: in the snapshot, marked so for the readers
    /// ([`SNAPPED`]); at `handle` without a snapshot.
    fn at(&self, k: u32, handle: u64) -> u64 {
        if !self.on {
            return handle;
        }
        if self.have.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0) {
            return snapped(&self.records[k as usize]);
        }
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(slot = k, "table lists: a record the snapshot did not take is read at its handle (CMAC_STAND_SNAPSHOT; said once)")
        });
        handle
    }

    /// The half places' records, with a snapshot.
    fn halves(&self) -> Option<&[Option<[u64; 4]>]> {
        self.on.then_some(&self.halves[..])
    }
}

#[test]
fn stand_snap_takes_all_in_batches_once_a_slot() {
    let data: Vec<[u64; 4]> = (0..70u64).map(|i| [i; 4]).collect();
    let mut snap = StandSnap::default();
    snap.begin(80);
    snap.records[5] = [7; 4];
    snap.take(5, None);
    let at = |k: u32| std::ptr::from_ref(&data[k as usize]) as u64;
    snap.take_all((0..70).map(|k| (k, if k == 9 { 0 } else { at(k) })).chain([(5, at(5)), (200, at(1))]));
    for k in 0..70u32 {
        let want = match k {
            5 => [0; 4],
            9 => [0; 4],
            _ => data[k as usize],
        };
        assert_eq!(snap.records[k as usize], want, "slot {k}");
        assert_ne!(snap.at(k, 1), 1);
    }
    assert_eq!(snap.at(75, 1), 1);
}

/// The 32 bytes of the record at `handle`, never parts of two writes
/// (`crate::descriptor::read_record`).
fn record_whole(handle: u64) -> [u64; 4] {
    let w = crate::descriptor::read_record::<8>(handle);
    std::array::from_fn(|n| u64::from(w[2 * n]) | u64::from(w[2 * n + 1]) << 32)
}

/// The mark of a handle that is no slot of the title's heap but a record of a
/// [`StandSnap`], read before: bit 63, which no address of the process has.
const SNAPPED: u64 = 1 << 63;

/// The handle the readers below take for a record read before.
fn snapped(record: &[u64; 4]) -> u64 {
    std::ptr::from_ref(record) as u64 | SNAPPED
}

/// `crate::descriptor::staged_record` of the record at `handle`, or of the record read
/// before that `handle` is the mark of ([`snapped`]).
fn staged_record_at(handle: u64) -> Option<crate::descriptor::Record> {
    if handle & SNAPPED != 0 {
        // SAFETY: a record of the bind's snapshot ([`snapped`]), which stands until the bind's end.
        return crate::descriptor::staged_record_in(unsafe { &*((handle ^ SNAPPED) as *const [u64; 4]) });
    }
    crate::descriptor::staged_record(handle)
}

/// `crate::descriptor::view` likewise.
fn view_recorded_at(handle: u64) -> Option<View> {
    if handle & SNAPPED != 0 {
        // SAFETY: as in [`staged_record_at`].
        return crate::descriptor::view_in(unsafe { &*((handle ^ SNAPPED) as *const [u64; 4]) });
    }
    crate::descriptor::view(handle)
}

/// The record's 32 bytes likewise (at a handle: as they lie, one plain read).
fn record_bytes_at(handle: u64) -> [u64; 4] {
    // SAFETY: an entry of a table in the view heap, 32 bytes, or a record of the bind's snapshot.
    unsafe { ((handle & !SNAPPED) as *const [u64; 4]).read_unaligned() }
}

// 2026-12-18. `CMAC_DISPATCH_TIMES`: the limit the switch names; a call's time is all in its
// parts, each part's at the mark that ends it; and a call inside a call being timed is not
// timed apart.
#[cfg(test)]
#[test]
fn a_timed_calls_parts_are_the_times_between_its_marks_and_add_up_to_it() {
    assert_eq!(slow::limit_of(None), 0);
    assert_eq!(slow::limit_of(Some("")), 0);
    assert_eq!(slow::limit_of(Some("0")), 0);
    assert_eq!(slow::limit_of(Some("on")), 0);
    assert_eq!(slow::limit_of(Some("1")), 5_000_000);
    assert_eq!(slow::limit_of(Some(" 20 ")), 20_000_000);
    // No call being timed: a mark is nothing.
    slow::mark(slow::MEMORY);
    let call = slow::begin_with("dispatch", 0, u64::MAX).expect("no call is being timed on this thread");
    assert!(slow::begin_with("draw", 0, u64::MAX).is_none(), "a call inside a call is the outer call's");
    slow::mark(slow::BEFORE);
    std::thread::sleep(std::time::Duration::from_millis(3));
    slow::mark(slow::MEMORY);
    slow::mark(slow::ROOTS);
    std::thread::sleep(std::time::Duration::from_millis(1));
    let (parts, whole) = slow::ended(call);
    assert!(parts[slow::MEMORY] >= 3_000_000, "{parts:?}");
    assert!(parts[slow::AFTER] >= 1_000_000, "{parts:?}");
    assert!(parts[slow::BEFORE] < parts[slow::MEMORY] && parts[slow::ROOTS] < parts[slow::MEMORY], "{parts:?}");
    assert_eq!(parts[slow::LISTS], 0);
    let sum: u64 = parts.iter().sum();
    assert!(sum <= whole && whole - sum < 1_000_000, "{sum} of {whole}");
    // The call ended: the next is timed, from nothing.
    let next = slow::begin_with("draw", 0, u64::MAX).expect("the call before ended");
    let (parts, _) = slow::ended(next);
    assert_eq!(parts[slow::MEMORY], 0);
}

// 2026-12-18. `CMAC_STAND_SNAPSHOT`: a bind's snapshot answers for the slots it took with the
// bytes they held when taken, whatever is written to the table after; for no other slot and at
// no later bind; and the readers find in it what they find at the record's handle.
#[cfg(test)]
#[test]
fn a_binds_snapshot_holds_the_records_it_took_and_no_others() {
    // (Read through its address alone, as a table's slot is.)
    #[repr(align(32))]
    #[derive(Clone, Copy)]
    struct Slot(#[allow(dead_code)] [u64; 4]);
    let first = [0x1111_2222_0000_0007, 0xaaaa_bbbb_0000_0003, 0x1111_2222_3333_4444, 0x5555_6666_7777_8888];
    let mut table = [Slot(first), Slot([9; 4]), Slot([8; 4])];
    let base = table.as_mut_ptr();
    let handle = |k: u32| base as u64 + u64::from(k) * 32;
    let mut snap = StandSnap::default();
    // No snapshot: every record at its handle.
    snap.none();
    assert_eq!(snap.at(0, handle(0)), handle(0));
    assert!(snap.halves().is_none());
    assert_eq!(record_bytes_at(handle(0)), first);
    // A bind's: slot 0 taken, slot 2 past the heap's end (no record, never read), slot 1 not.
    snap.begin(3);
    snap.take(0, Some(handle(0)));
    snap.take(2, None);
    snap.halves.push(Some(record_whole(handle(1))));
    snap.halves.push(None);
    let at = snap.at(0, handle(0));
    assert!(at & SNAPPED != 0 && at != handle(0));
    assert_eq!(record_bytes_at(at), first);
    assert_eq!(record_bytes_at(snap.at(2, handle(2))), [0; 4]);
    assert_eq!(snap.at(1, handle(1)), handle(1), "not taken: read at its handle");
    assert_eq!(snap.at(64, handle(1)), handle(1), "past the table");
    assert_eq!(snap.halves(), Some(&[Some([9; 4]), None][..]));
    // A write after the snapshot: the handle shows it, the snapshot does not; taking the slot
    // again at the same bind changes nothing.
    // SAFETY: the table above, of this test alone.
    unsafe { base.write(Slot([5; 4])) };
    assert_eq!(record_bytes_at(handle(0)), [5; 4]);
    snap.take(0, Some(handle(0)));
    assert_eq!(record_bytes_at(snap.at(0, handle(0))), first);
    // The readers: the same record in the snapshot as at a handle that holds those bytes.
    // SAFETY: as above.
    unsafe { base.add(1).write(Slot(first)) };
    let (snapped_record, at_handle) = (staged_record_at(snap.at(0, handle(0))), staged_record_at(handle(1)));
    assert_eq!(snapped_record.map(|r| (r.i, r.generation, r.carried)), at_handle.map(|r| (r.i, r.generation, r.carried)));
    assert_eq!(view_recorded_at(snap.at(0, handle(0))).is_some(), view_recorded_at(handle(1)).is_some());
    // The next bind: nothing of this one's.
    snap.begin(3);
    assert_eq!(snap.at(0, handle(0)), handle(0));
    assert!(snap.halves().is_some_and(<[_]>::is_empty));
    snap.none();
    assert!(!snap.on);
}

/// 2026-12-18. `CMAC_STANDING_FAST_BYTES` (off unless `1`): a standing list
/// with entries named by their bytes' place is placed as it is
/// ([`standing_fast`]) also for a stage whose program takes some entries as
/// slots alone, where the stage reads none of those entries by their bytes'
/// place. Without it such a stage takes the full bind's steps for every
/// table that has any entry so named, to make no view at the end of them:
/// what it is given is the same list either way. The stages with views bound
/// as tables of one view (`CMAC_PROMOTE_TABLE_SRVS`) are such stages.
fn standing_fast_bytes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_STANDING_FAST_BYTES").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("draw: a standing list is placed as it is where its stage reads no slot by bytes' place (CMAC_STANDING_FAST_BYTES)");
        }
        on
    })
}

/// Whether the stage of `plan` reads, of the entries `bytes` names by their
/// bytes' place, one its program takes as a slot alone: the entries
/// [`State::stage_lists`] makes views of its own for.
fn reads_a_slot_by_bytes(bytes: &[TableSlot], slot_bits: &[u64], every_slot: bool, reads: &Reads) -> bool {
    bytes.iter().any(|&k| {
        let slot = slot_bits.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0);
        (every_slot || slot) && reads.has(u32::from(k))
    })
}

// 2026-12-18. `CMAC_STANDING_FAST_BYTES`: a stage reads a slot by bytes' place only where
// an entry so named is one its program takes as a slot alone and one it reads.
#[cfg(test)]
#[test]
fn a_stage_reads_a_slot_by_bytes_only_at_an_entry_it_takes_as_a_slot_and_reads() {
    let named = [Some(ResourceType::Srv), None, Some(ResourceType::Srv), None, None];
    let reads = Reads { named: &named, bits: &[0b101], picks: &[4] };
    // Entry 2 is read and taken as a slot alone.
    assert!(reads_a_slot_by_bytes(&[2], &[0b100], false, &reads));
    // Entry 1 is taken as a slot alone but not read; entry 0 is read but not so taken.
    assert!(!reads_a_slot_by_bytes(&[0, 1], &[0b110], false, &reads));
    // A picked entry counts as read.
    assert!(reads_a_slot_by_bytes(&[4], &[0b1_0000], false, &reads));
    // Every entry taken as a slot alone: any read one.
    assert!(reads_a_slot_by_bytes(&[0], &[], true, &reads));
    assert!(!reads_a_slot_by_bytes(&[1, 3], &[], true, &reads));
    // No entry named by its bytes' place.
    assert!(!reads_a_slot_by_bytes(&[], &[u64::MAX], true, &reads));
    // An entry past the bits.
    assert!(!reads_a_slot_by_bytes(&[2], &[], false, &reads));
}

/// 2026-12-18. `CMAC_DISPATCH_TIMES` (off unless set; `1`: over 5 ms, another number: over that
/// many milliseconds): every draw, dispatch and indirect execution's preparation is timed on
/// its recording thread, by its parts, and one that took longer is said with its pipeline's
/// name (its shaders' hashes) and each part's time. Made after the rig's hitch reports named
/// single translated calls of 10 to 280 ms, nearly always a compute dispatch, with nothing to
/// say what in them took the time. Nothing is bound differently and no key changes; with the
/// switch set each call reads the clock some twenty times (a few milliseconds a frame over
/// the recording threads at 20,000 calls).
mod slow {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use std::time::Instant;

    /// From the call's start to its bind (its pipeline looked up, a draw's checks).
    pub(super) const BEFORE: usize = 0;
    /// The bind's own start: the list's state set again, the heaps and the root signature.
    pub(super) const HEAPS: usize = 1;
    /// `SetPipelineState` and the list's hold of the pipeline.
    pub(super) const PIPELINE: usize = 2;
    /// The stages' lists of their tables' views (`State::table_lists`) and sampler tables.
    pub(super) const LISTS: usize = 3;
    /// Title memory by address made ready (`State::memory_ready`, `crate::memory::ready`).
    pub(super) const MEMORY: usize = 4;
    /// The promoted bindings (tables of one view, the bundle, raw and constant views).
    pub(super) const PROMOTED: usize = 5;
    /// User data and the root arguments but those below.
    pub(super) const ROOTS: usize = 6;
    /// The pass over the view heap's buffer views (`State::heap_buffers`) and their shifts
    /// (`State::view_shifts`).
    pub(super) const HEAP_VIEWS: usize = 7;
    /// The root views a stage writes through (`State::root_uav`).
    pub(super) const ROOT_UAVS: usize = 8;
    /// A draw's vertex and index buffers and its targets (`State::input_buffers`,
    /// `State::targets_used`).
    pub(super) const INPUTS: usize = 9;
    /// After the bind up to and with the host call (a draw's expanded rectangles and its
    /// viewports with it).
    pub(super) const CALL: usize = 10;
    /// After the host call (the light stand-in, the scrub) and whatever no mark took.
    pub(super) const AFTER: usize = 11;
    pub(super) const PARTS: usize = 12;
    /// The lines said at most in a run.
    const MOST: u32 = 4000;

    thread_local! {
        /// The call being timed on this thread: when its last part ended.
        static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
        static NANOS: Cell<[u64; PARTS]> = const { Cell::new([0; PARTS]) };
    }

    /// The nanoseconds past which a call is said; 0 with the switch unset.
    pub(super) fn limit_of(value: Option<&str>) -> u64 {
        match value.map(str::trim).and_then(|v| v.parse::<u64>().ok()) {
            None | Some(0) => 0,
            Some(1) => 5_000_000,
            Some(ms) => ms.saturating_mul(1_000_000),
        }
    }

    fn limit() -> u64 {
        static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        *LIMIT.get_or_init(|| {
            let limit = limit_of(std::env::var("CMAC_DISPATCH_TIMES").ok().as_deref());
            if limit != 0 {
                tracing::info!(
                    over_ms = limit / 1_000_000,
                    "draw: every draw and dispatch is timed by its parts, and one that takes longer is said (CMAC_DISPATCH_TIMES)"
                );
            }
            limit
        })
    }

    /// A call being timed; said when dropped, if it took too long.
    pub(super) struct Call {
        kind: &'static str,
        pipeline: usize,
        began: Instant,
        limit: u64,
    }

    /// A draw or dispatch of the title pipeline `pipeline` begins: timed, with the switch
    /// set (and no call being timed on this thread already).
    #[inline]
    pub(super) fn begin(kind: &'static str, pipeline: usize) -> Option<Call> {
        match limit() {
            0 => None,
            limit => begin_with(kind, pipeline, limit),
        }
    }

    pub(super) fn begin_with(kind: &'static str, pipeline: usize, limit: u64) -> Option<Call> {
        if LAST.get().is_some() {
            return None;
        }
        let began = Instant::now();
        LAST.set(Some(began));
        NANOS.set([0; PARTS]);
        Some(Call { kind, pipeline, began, limit })
    }

    /// A part of the call being timed ends here: the time since the last mark is `part`'s.
    #[inline]
    pub(super) fn mark(part: usize) {
        if let Some(last) = LAST.get() {
            let now = Instant::now();
            let mut nanos = NANOS.get();
            nanos[part] += now.duration_since(last).as_nanos() as u64;
            NANOS.set(nanos);
            LAST.set(Some(now));
        }
    }

    /// The parts' times of the call just ended, and its whole time (for the tests).
    #[cfg(test)]
    pub(super) fn ended(call: Call) -> ([u64; PARTS], u64) {
        mark(AFTER);
        let whole = call.began.elapsed().as_nanos() as u64;
        std::mem::forget(call);
        LAST.set(None);
        (NANOS.get(), whole)
    }

    impl Drop for Call {
        fn drop(&mut self) {
            mark(AFTER);
            LAST.set(None);
            let whole = self.began.elapsed().as_nanos() as u64;
            if whole < self.limit {
                return;
            }
            static SAID: AtomicU32 = AtomicU32::new(0);
            let said = SAID.fetch_add(1, Relaxed);
            if said >= MOST {
                if said == MOST {
                    tracing::info!("slow call: {MOST} said, no more are (CMAC_DISPATCH_TIMES)");
                }
                return;
            }
            let ms = NANOS.get().map(|n| n as f64 / 1e6);
            let name = crate::pipeline::host_pipeline(self.pipeline as crate::object::This).map_or("", |p| &*p.name);
            tracing::info!(
                kind = self.kind,
                ms = format_args!("{:.2}", whole as f64 / 1e6),
                before = format_args!("{:.2}", ms[BEFORE]),
                heaps = format_args!("{:.2}", ms[HEAPS]),
                pipeline_set = format_args!("{:.2}", ms[PIPELINE]),
                lists = format_args!("{:.2}", ms[LISTS]),
                memory = format_args!("{:.2}", ms[MEMORY]),
                promoted = format_args!("{:.2}", ms[PROMOTED]),
                roots = format_args!("{:.2}", ms[ROOTS]),
                heap_views = format_args!("{:.2}", ms[HEAP_VIEWS]),
                root_uavs = format_args!("{:.2}", ms[ROOT_UAVS]),
                inputs = format_args!("{:.2}", ms[INPUTS]),
                call = format_args!("{:.2}", ms[CALL]),
                after = format_args!("{:.2}", ms[AFTER]),
                frame = crate::frame::current(),
                program = name,
                "slow call: a draw or dispatch took long on its recording thread, milliseconds by part (CMAC_DISPATCH_TIMES)"
            );
        }
    }
}

/// 2026-12-18. `CMAC_LAST_PIPELINE=<file>` (off unless set): each recording thread notes the
/// pipeline it is about to set, in a line of its own in that file, before the host call, and
/// marks the line once the call is back. Made after a run ended in an abort inside the
/// driver's `SetPipelineState` (a fast-fail: no handler of the process runs, and the dump
/// reader at hand shows no locals), with nothing in the log to say which pipeline it was.
///
/// The file is 64 lines of 256 bytes, mapped: a note is a copy into memory, with no call into
/// the system, and what was noted is the file's even when the process is ended at once. A
/// line reads `SETTING` (the call had not come back when the process ended: on the faulting
/// thread, that is the pipeline) or `set`, then the count of notes, the frame, the thread's
/// name, `compute` or `graphics`, and the pipeline's name (its shaders, as the reports of
/// slow submissions give them). Nothing is bound differently and no key changes.
mod last_set {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

    pub(super) const LINE: usize = 256;
    pub(super) const LINES: usize = 64;

    /// The file of `path` made anew, [`LINES`] lines of spaces, and mapped: the view.
    pub(super) fn map(path: &std::path::Path) -> Option<usize> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE};
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).ok()?;
        file.set_len((LINE * LINES) as u64).ok()?;
        // SAFETY: a section of a file of ours, of the length mapped; the view is written
        // whole here. The section and the view are kept for the run (the file's handle may
        // go: the section holds the file).
        unsafe {
            let section = CreateFileMappingW(file.as_raw_handle() as _, std::ptr::null(), PAGE_READWRITE, 0, 0, std::ptr::null());
            if section.is_null() {
                return None;
            }
            let view = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, LINE * LINES).Value.cast::<u8>();
            if view.is_null() {
                return None;
            }
            std::ptr::write_bytes(view, b' ', LINE * LINES);
            for k in 1..=LINES {
                view.add(k * LINE - 1).write(b'\n');
            }
            Some(view as usize)
        }
    }

    /// The view of the file `CMAC_LAST_PIPELINE` names; 0 with the switch unset or a file
    /// that could not be made.
    fn view() -> usize {
        static VIEW: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *VIEW.get_or_init(|| {
            let Some(path) = std::env::var_os("CMAC_LAST_PIPELINE").filter(|p| !p.is_empty()) else {
                return 0;
            };
            match map(std::path::Path::new(&path)) {
                Some(view) => {
                    tracing::info!("draw: each recording thread notes the pipeline it sets in a file, before the host call (CMAC_LAST_PIPELINE)");
                    view
                }
                None => {
                    tracing::warn!("draw: the file CMAC_LAST_PIPELINE names could not be made or mapped, nothing is noted");
                    0
                }
            }
        })
    }

    /// The calling thread is about to set the pipeline `name`: noted, with the switch set.
    /// What [`done`] takes once the host call is back.
    ///
    /// 2026-12-18, after two aborts of the driver inside this call (a compute pipeline both
    /// times): the line also says whether the state object `pso` is set for the first time
    /// on any list of this process (`first`; by address, so an object made where a released
    /// one was reads as set before), whether this bind had just set the root signature
    /// `root` (`root_set`), both addresses, and the state object the list had before
    /// (`before`, 0 for none since the list's start or since work of the layer's own).
    #[inline]
    pub(super) fn setting(compute: bool, name: &str, pso: usize, (root, root_set): (usize, bool), before: usize) -> Option<(usize, usize)> {
        use std::io::Write;
        match view() {
            0 => None,
            view => {
                let mut more = [0u8; 128];
                let mut at = std::io::Cursor::new(&mut more[..]);
                let _ = write!(
                    at,
                    " first={} root_set={} pso={pso:#x} root={root:#x} before={before:#x}",
                    u8::from(first_set(pso)),
                    u8::from(root_set)
                );
                let len = at.position() as usize;
                Some((view, note(view, compute, name, std::str::from_utf8(&more[..len]).unwrap_or(""))))
            }
        }
    }

    /// Whether `pso` is noted for the first time in this process.
    pub(super) fn first_set(pso: usize) -> bool {
        static SEEN: std::sync::Mutex<Option<std::collections::HashSet<usize>>> = std::sync::Mutex::new(None);
        SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(pso)
    }

    /// Writes the calling thread's line in `view`, `more` before the name; the line's number.
    #[inline(never)]
    pub(super) fn note(view: usize, compute: bool, name: &str, more: &str) -> usize {
        use std::io::Write;
        static THREADS: AtomicUsize = AtomicUsize::new(0);
        static NOTES: AtomicU64 = AtomicU64::new(0);
        thread_local! {
            static MINE: usize = THREADS.fetch_add(1, Relaxed) % LINES;
        }
        let line = MINE.with(|m| *m);
        let mut text = [b' '; LINE];
        let thread = std::thread::current();
        // (What does not fit is cut: the write stops at the line's end.)
        let _ = write!(
            &mut text[..LINE - 1],
            "SETTING n={} frame={} thread={} {}{} {}",
            NOTES.fetch_add(1, Relaxed) + 1,
            crate::frame::current(),
            thread.name().unwrap_or("?"),
            if compute { "compute" } else { "graphics" },
            more,
            name
        );
        for b in &mut text[..LINE - 1] {
            if *b < b' ' {
                *b = b' ';
            }
        }
        text[LINE - 1] = b'\n';
        // SAFETY: a line of the view, which lives for the run; a thread writes its own line
        // (past 64 threads two share one: bytes only, read by a person).
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), (view as *mut u8).add(line * LINE), LINE) };
        line
    }

    /// The host call noted by [`setting`] is back.
    #[inline]
    pub(super) fn done(noted: Option<(usize, usize)>) {
        if let Some((view, line)) = noted {
            // SAFETY: as in `note`.
            unsafe { std::ptr::copy_nonoverlapping(b"set    ".as_ptr(), (view as *mut u8).add(line * LINE), 7) };
        }
    }

    // A note is the thread's own line of the file, `SETTING` until the call is back; the
    // file is 64 whole lines of 256 bytes whatever is noted, a long name cut at its line.
    #[cfg(test)]
    #[test]
    fn a_pipeline_being_set_is_a_line_of_the_file_until_the_call_is_back() {
        let path = std::env::temp_dir().join(format!("cmac-last-pipeline-test-{}.txt", std::process::id()));
        let view = map(&path).expect("a mapped file");
        let line = note(view, true, "[\"0123456789abcdef\"]", "");
        let read = || std::fs::read(&path).expect("the file");
        let at = |bytes: &[u8]| String::from_utf8_lossy(&bytes[line * LINE..(line + 1) * LINE]).into_owned();
        let bytes = read();
        assert_eq!(bytes.len(), LINE * LINES);
        assert!(bytes.chunks(LINE).all(|l| l[LINE - 1] == b'\n' && !l[..LINE - 1].contains(&b'\n')));
        let text = at(&bytes);
        assert!(text.starts_with("SETTING n="), "{text}");
        assert!(text.contains(" compute [\"0123456789abcdef\"]"), "{text}");
        done(Some((view, line)));
        let text = at(&read());
        assert!(text.starts_with("set     n="), "{text}");
        // A name longer than the line is cut, the line's end kept.
        let long = "x".repeat(2 * LINE);
        assert_eq!(note(view, false, &long, ""), line);
        let bytes = read();
        assert_eq!(bytes.len(), LINE * LINES);
        assert_eq!(bytes[(line + 1) * LINE - 1], b'\n');
        assert!(at(&bytes).contains(" graphics xxxx"));
        // What a bind adds stands before the name; a state object is first once.
        assert_eq!(note(view, true, "[name]", " first=1 root_set=0"), line);
        assert!(at(&read()).contains(" compute first=1 root_set=0 [name]"));
        let pso = usize::MAX - std::process::id() as usize;
        assert!(first_set(pso) && !first_set(pso));
        let _ = std::fs::remove_file(&path);
    }
}

/// A table slot index. `tablefill::INDEX` is the complete index field in
/// an entry, so the byte-slot lists need no wider integer.
type TableSlot = u16;
const _: () = assert!(crate::tablefill::INDEX <= TableSlot::MAX as u32);

/// A view table's list of host view slots ([`State::table_lists`]): a word
/// per slot of the table, the slot its entry's record names
/// ([`State::list_entry`]) for an entry its layout names and the null slot
/// for one it does not (the title does not write such a slot: it holds the
/// page's earlier bytes). Built once at the first draw or dispatch
/// that reads the table, from its description (`crate::tablefill`): a
/// transient table is not written after its fill, so a later bind finds
/// the list where it lies and reads nothing of the table.
///
/// The list stands in the part of the title's list it was built in
/// ([`State::replay`]), in the host list it was built for (its words lie in
/// that list's scratch memory and name the slots it holds), while the state
/// is live as it was then ([`State::live`]: the staged slots it names stay
/// what they show), for the view heap it names slots
/// of, and for a persistent table while nothing wrote into the table
/// (`crate::tablefill::writes`); otherwise it is built again.
///
/// The list's words are the table's: every stage that reads the table reads
/// them (or its own copy of them with some entries replaced,
/// [`State::stage_lists`]). Making an entry's memory readable is the
/// reading stage's work, done for the entries that stage names or selects
/// and no others (a table holds views its stages do not all read, and a
/// view with no steady answer is made readable at every use); an entry
/// named by its bytes' place has the list's read of the fed heap noted at
/// the build, whoever reads it ([`bytes_word`]). So each entry keeps whether that work is
/// owed ([`OWED`]): not done yet, or done with no steady answer (`readable`:
/// unordered access through a copy whose writes do not stay, a view the
/// title placed, a depth texture, unordered access to a texture), and how
/// long the work done stands ([`Lasts`], at [`LASTS_SHIFT`]). A bind does
/// it for the owed entries its stage reads, through the entry's view with
/// nothing taken ([`State::read_entry`]), and reads nothing else; with no
/// entry owed (`owed`), it reads no entry at all. Which those are it finds
/// without a look at the table's other entries: the owed entries are bits
/// by slot (`owing`), and so are the entries a stage names
/// (`TablePlan::named_bits`).
///
/// What undoes that work is an event of the host list, told by the counts
/// the state keeps: the list's bits of buffer views or of texture views
/// emptied ([`Seen`]), after which the work of the entries that lasts
/// until then ([`Lasts::Counts`]) is owed again; a write lock on a buffer
/// object opened, after which the work of the entries of buffer objects'
/// copies is ([`Lasts::Opening`]); and a staged view's slot that may have
/// moved (`stage::moved`), after which the entries are taken again by the
/// function that built them. An entry whose copy's card buffer is the
/// layer's ([`Lasts::List`]) owes nothing more while the list stands: the
/// host list holds the copy, which is all it needs of it.
///
/// A transient table is filled anew for nearly every draw, and most of a
/// fill's records are those of the fill before at the same root slot (the
/// title's flush fills a table whole when one of its slots was bound). So
/// where the list of the fill before would stand but for the new fill, the
/// new list is built from it ([`State::stand`]): an entry whose record's
/// 32 bytes are the ones its word was found from keeps its word, its owed
/// work and how long that lasts, exactly as in a list that stands. The
/// others are found as a build finds them; so is a constant view whose
/// place holds bytes taken when it was made (a copy on the card, scratch
/// memory): only constants the card reads in place are carried, since a
/// fill is at another point of the list than the fill before. A single
/// slot of the list's own is taken again for the same record, as at a walk
/// again. A list no word of which changed keeps its place too.
#[derive(Default)]
struct Built {
    /// It holds a list.
    made: bool,
    /// Where it stands: the part of the title's list, the host list
    /// ([`HostList::id`]), the state's serial in the order of lists
    /// ([`State::live`]), the view heap (`heap_key`), the persistent
    /// table's writes (else 0).
    part: u64,
    list: u64,
    live: u64,
    heap: usize,
    writes: u64,
    /// The counts its entries' words and work stand under.
    counts: Counts,
    /// The table's size in slots.
    count: u32,
    /// The entries its layout names, each its index in the table, its class
    /// (`crate::tablefill::CLASS_SHIFT`), how long its work done stands
    /// ([`Lasts`], at [`LASTS_SHIFT`]), whether its work is owed again at
    /// its next use ([`OWED`]) and what its word is ([`Own`], at
    /// [`OWN_SHIFT`]).
    entries: Vec<u32>,
    /// How many of `entries` are [`OWED`], and which, a bit by the entry's
    /// slot of the table.
    owed: u32,
    owing: Vec<u64>,
    /// By slot of the table, its entry's place in `entries` plus one (0: the
    /// layout names none there).
    at: Vec<u16>,
    /// The list: a word per slot, at least one.
    words: Vec<u32>,
    /// The slots whose word names bytes of the fed heap by their place
    /// ([`bytes_word`]): a stage whose program takes one as a slot alone
    /// reads a view of them at it, in a list of its own
    /// ([`State::stage_lists`]).
    bytes: Vec<TableSlot>,
    /// Where its words lie: the scratch chunk (its buffer, as a number) and
    /// the byte offset there.
    chunk: usize,
    offset: u64,
    /// A transient table's, for a build from the list of the fill before
    /// at this root slot ([`State::stand`]): whether a list stood here when
    /// the fill now bound was bound ([`State::set_table`]), the layout the
    /// list was built from, and by entry the 32 bytes of the record its
    /// word was found from (none past the heap's end).
    prior: bool,
    layout: u64,
    records: Vec<Option<[u64; 4]>>,
    /// 2026-12-26 (`crate::tabletold`). What the thread that filled the table now bound here told of
    /// it: a line an entry in the layout's order (none: not told, the records are read), the count its
    /// slots stand under (`stage::moved`) and the table's size.
    told: Vec<crate::tabletold::Line>,
    told_under: (u64, u32),
    /// The list was made from those lines ([`State::stand_told`]): no record was read, and its
    /// entries are in the lines' order.
    from_told: bool,
    /// A build from the list before under another count asks each staged word again
    /// ([`carries_past_change`]). (A list taken again keeps the count of its build: the
    /// build after it asks once more than it must.)
    seq: u64,
    /// The entries and the bytes' slots of the list before, while a build
    /// reads them (kept for their room).
    before: Vec<u32>,
    before_bytes: Vec<TableSlot>,
    /// During the bind that built the list from the list before: the
    /// entries the build found anew, a bit by the entry's slot of the table
    /// (their work was done by the build; the carried ones' is owed work).
    found: Vec<u64>,
}

/// The counts a list's entries were walked under ([`Built`]):
/// `stage::moved`, and [`Seen`]'s of the bits of buffer views, of texture
/// views and of buffer objects' views emptied.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Counts {
    moved: u64,
    buffers: u64,
    textures: u64,
    objects: u64,
}

/// 2026-12-20.
pub(crate) fn default_on(name: &str) -> bool {
    std::env::var(name).map_or(true, |v| !matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false"))
}
// 2026-12-17, A5. This engine has no texture publication counter, so only ordinary buffer
// records can hit. Placed and mip records also need the carried words. Never cache
// misses, view owners, readability or raw byte offsets. The list still pays every read it
// owes.
//
// 2026-12-20.
const STAGED_MEMO_SETS: usize = 256;

#[derive(Clone, Copy, Default)]
struct StagedSlot {
    key: u64,
    /// The slot, and with [`Self::SHIFT_KNOWN`] its shift as a table's word carries it.
    slot: u32,
    epoch: u32,
}

impl StagedSlot {
    /// 2026-12-22 (`CMAC_STAGE_QUICK_META`). The bit no table word has: the two below it are the
    /// slot's shift. It ends with the way, as the slot does.
    const SHIFT_KNOWN: u32 = 1 << 30;

    #[inline]
    fn of(key: u64, quick: &crate::descriptor::stage::Quick, epoch: u32) -> Self {
        let slot = match quick.shift {
            Some(shift) => pack_shift_into_word(quick.index, u32::from(shift)) | Self::SHIFT_KNOWN,
            None => quick.index,
        };
        Self { key, slot, epoch }
    }

    #[inline]
    fn quick(self) -> crate::descriptor::stage::Quick {
        crate::descriptor::stage::Quick {
            index: self.slot & PACKED_SLOT_MASK,
            texture: false,
            carried: false,
            shift: (self.slot & Self::SHIFT_KNOWN != 0).then_some(((self.slot & PACKED_SHIFT_MASK) >> 28 << 2) as u8),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct StagedScope {
    heap: usize,
    list: u64,
    live: u64,
    counts: Counts,
    seq: u64,
}

struct StagedMemo {
    entries: [[StagedSlot; 2]; STAGED_MEMO_SETS],
    /// By set, the way looked up or written last.
    mru: [u64; STAGED_MEMO_SETS / 64],
    /// Ways of an epoch before this are dead; ways from it up to `epoch` were kept across
    /// a change of host copies alone and are asked again once (`stream.rs`). Equal to
    /// `epoch` where `CMAC_CARRY_STREAM_ISOLATE` kept none.
    first_valid: u32,
    epoch: u32,
    scope: StagedScope,
}

impl StagedMemo {
    fn enabled() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| {
            let on = default_on("CMAC_TRIAL_STAGED");
            if on {
                tracing::info!("NVIDIA staged buffer lookup trial enabled");
            }
            on
        })
    }

    fn new(scope: StagedScope) -> Self {
        Self {
            entries: [[StagedSlot::default(); 2]; STAGED_MEMO_SETS],
            mru: [0; STAGED_MEMO_SETS / 64],
            first_valid: 1,
            epoch: 1,
            scope,
        }
    }

    fn invalidate(&mut self) {
        self.advance(false);
    }

    #[inline(always)]
    fn mru_way(&self, set: usize) -> usize {
        ((self.mru[set >> 6] >> (set & 63)) & 1) as usize
    }

    #[inline(always)]
    fn set_mru(&mut self, set: usize, way: usize) {
        let bit = 1u64 << (set & 63);
        let word = &mut self.mru[set >> 6];
        *word = (*word & !bit) | if way == 1 { bit } else { 0 };
    }

    #[inline]
    fn sync(&mut self, scope: StagedScope) {
        self.sync_past_change(scope, stream::carry_stream_isolate());
    }

    #[inline]
    fn index(key: u64) -> usize {
        (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - STAGED_MEMO_SETS.ilog2())) as usize
    }

    #[inline]
    fn resolve(
        &mut self,
        record: &crate::descriptor::Record,
        moved: u64,
        lookup: impl FnOnce() -> Option<crate::descriptor::stage::Quick>,
    ) -> Option<crate::descriptor::stage::Quick> {
        // The high two bits encode the record kind (descriptor::KIND_SHIFT).
        // A move within this bind must also bypass the memo until re-sampled.
        if record.generation >> 30 != 0 || self.scope.counts.moved != moved {
            return lookup();
        }
        let key = (u64::from(record.generation) << 32) | u64::from(record.i);
        let set = Self::index(key);
        let epoch = self.epoch;
        let ways = &self.entries[set];
        if let Some(way) = (0..2).find(|&w| ways[w].epoch == epoch && ways[w].key == key) {
            let quick = ways[way].quick();
            self.set_mru(set, way);
            return Some(quick);
        }
        let first_valid = self.first_valid;
        if first_valid != epoch
            && let Some(way) = (0..2).find(|&w| ways[w].key == key && (first_valid..epoch).contains(&ways[w].epoch))
        {
            return self.asked_again(set, way, key, lookup());
        }
        let quick = lookup()?;
        if !quick.texture && !quick.carried && key != 0 {
            // An expired way first, else the one used least lately.
            let ways = &self.entries[set];
            let way = if ways[0].epoch < first_valid {
                0
            } else if ways[1].epoch < first_valid {
                1
            } else {
                self.mru_way(set) ^ 1
            };
            self.entries[set][way] = StagedSlot::of(key, &quick, epoch);
            self.set_mru(set, way);
        }
        Some(quick)
    }
}

// 2026-12-17. Repeated small transient fills can reuse list scratch even after another
// layout occupied the root slot. Bound both the sparse span and set count per command
// recorder. Only save ready, staged buffer slots. Constants, textures, byte views, nulls
// and any deferred work take the normal path.
#[derive(Clone, Copy, PartialEq, Eq)]
struct TransientKey {
    scope: StagedScope,
    part: u64,
    hash: u64,
    layout: u64,
    count: u32,
}

struct TransientWay {
    key: TransientKey,
    built: Built,
}

#[derive(Default)]
struct TransientSet {
    ways: [Option<Box<TransientWay>>; 2],
    recent: usize,
}

/// The largest table a transient fill is kept for (the trial's bound).
const TRANSIENT_MAX_SLOTS: usize = 256;

/// 2026-12-20. A transient list kept with no allocation of its own: only its entries'
/// words (the build starts every other word at the title's null and its place at 0), its
/// records and its owed bits, in arrays of one slab made at first use and kept across
/// list resets.
struct CompactStanding {
    key: Option<TransientKey>,
    list: u64,
    live: u64,
    heap: usize,
    counts: Counts,
    chunk: usize,
    offset: u64,
    len: u8,
    owing_len: u8,
    entries: [u32; crate::descriptor::TABLE_BATCH],
    records: [[u64; 4]; crate::descriptor::TABLE_BATCH],
    words: [u32; crate::descriptor::TABLE_BATCH],
    owing: [u64; TRANSIENT_MAX_SLOTS / 64],
}

impl Default for CompactStanding {
    fn default() -> Self {
        Self {
            key: None,
            list: 0,
            live: 0,
            heap: 0,
            counts: Counts::default(),
            chunk: 0,
            offset: 0,
            len: 0,
            owing_len: 0,
            entries: [0; crate::descriptor::TABLE_BATCH],
            records: [[0; 4]; crate::descriptor::TABLE_BATCH],
            words: [0; crate::descriptor::TABLE_BATCH],
            owing: [0; TRANSIENT_MAX_SLOTS / 64],
        }
    }
}

impl CompactStanding {
    /// Whether `b` can be kept so: its size in bounds, every word not an
    /// entry's the null and every place not an entry's 0, as a build
    /// leaves them, so [`CompactStanding::restore_into`] gives it back whole.
    fn fits(b: &Built, null: u32) -> bool {
        let count = b.count as usize;
        (1..=crate::descriptor::TABLE_BATCH).contains(&b.entries.len())
            && b.records.len() == b.entries.len()
            && count <= TRANSIENT_MAX_SLOTS
            && b.words.len() == count.max(1)
            && b.at.len() == b.words.len()
            && b.owing.len() <= TRANSIENT_MAX_SLOTS / 64
            && b.records.iter().all(Option::is_some)
            && b.at.iter().zip(&b.words).enumerate().all(|(k, (&at, &word))| {
                if at == 0 {
                    word == null
                } else {
                    b.entries.get(usize::from(at) - 1).is_some_and(|&e| (e & crate::tablefill::INDEX) as usize == k)
                }
            })
    }

    fn save(&mut self, key: TransientKey, b: &Built) {
        self.key = Some(key);
        (self.list, self.live, self.heap, self.counts) = (b.list, b.live, b.heap, b.counts);
        (self.chunk, self.offset) = (b.chunk, b.offset);
        let len = b.entries.len();
        self.len = len as u8;
        self.entries[..len].copy_from_slice(&b.entries);
        for (dst, r) in self.records.iter_mut().zip(&b.records) {
            *dst = r.unwrap_or_default();
        }
        for (word, &e) in self.words.iter_mut().zip(&b.entries) {
            *word = b.words[(e & crate::tablefill::INDEX) as usize];
        }
        self.owing_len = b.owing.len() as u8;
        self.owing[..b.owing.len()].copy_from_slice(&b.owing);
    }

    fn matches(&self, key: TransientKey, entries: &[u32], records: &[[u64; 4]]) -> bool {
        let len = usize::from(self.len);
        self.key == Some(key)
            && names_the_same(entries, &self.entries[..len], records.len())
            && self.records[..len] == *records
    }

    /// `b` as [`Built::copy_transient`] leaves it from the list kept here,
    /// in `b`'s own room.
    fn restore_into(&self, b: &mut Built, null: u32) {
        let Some(key) = self.key else { return };
        b.made = true;
        b.prior = false;
        b.found.clear();
        b.bytes.clear();
        b.owed = 0;
        (b.part, b.list, b.live, b.heap, b.writes) = (key.part, self.list, self.live, self.heap, 0);
        (b.counts, b.count, b.layout) = (self.counts, key.count, key.layout);
        (b.chunk, b.offset) = (self.chunk, self.offset);
        let len = usize::from(self.len);
        b.entries.clear();
        b.entries.extend_from_slice(&self.entries[..len]);
        b.records.clear();
        b.records.extend(self.records[..len].iter().copied().map(Some));
        b.owing.clear();
        b.owing.extend_from_slice(&self.owing[..usize::from(self.owing_len)]);
        let slots = (key.count as usize).max(1);
        b.words.clear();
        b.words.resize(slots, null);
        b.at.clear();
        b.at.resize(slots, 0);
        for (i, &e) in self.entries[..len].iter().enumerate() {
            let k = (e & crate::tablefill::INDEX) as usize;
            b.at[k] = i as u16 + 1;
            b.words[k] = self.words[i];
        }
    }
}

#[derive(Default)]
struct CompactSet {
    ways: [CompactStanding; 2],
    recent: usize,
}

enum TransientStorage {
    Compact(Vec<CompactSet>),
    Boxed(Vec<TransientSet>),
}

impl Default for TransientStorage {
    fn default() -> Self {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *ON.get_or_init(|| default_on("CMAC_COMPACT_TRANSIENT_CACHE")) {
            Self::Compact(Vec::new())
        } else {
            Self::Boxed(Vec::new())
        }
    }
}

/// A list found kept, to be copied into the bind's own.
enum TransientHit<'a> {
    Compact(&'a CompactStanding),
    Boxed(&'a Built),
}

impl TransientHit<'_> {
    fn restore_into(self, dst: &mut Built, null: u32) {
        match self {
            Self::Compact(kept) => kept.restore_into(dst, null),
            Self::Boxed(kept) => dst.copy_transient(kept),
        }
    }
}

#[derive(Default)]
struct TransientTables(TransientStorage);

impl TransientTables {
    const SETS: usize = 16;

    /// Forgets every list kept; the compact slab stays for the next.
    fn clear(&mut self) {
        match &mut self.0 {
            TransientStorage::Compact(sets) => {
                for set in sets {
                    for way in &mut set.ways {
                        way.key = None;
                    }
                }
            }
            TransientStorage::Boxed(sets) => sets.clear(),
        }
    }

    fn enabled() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| {
            // Diagnostics must run the complete per-entry validation.
            let on = !cfg!(feature = "diagnostics") && default_on("CMAC_TRIAL_TABLES");
            if on {
                tracing::info!("NVIDIA transient buffer table trial enabled");
            }
            on
        })
    }

    fn hash(layout: u64, count: u32, records: &[[u64; 4]]) -> u64 {
        let mut h = layout ^ u64::from(count);
        for &word in records.iter().flatten() {
            h = (h ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        h ^ (h >> 32)
    }

    fn lookup(&mut self, key: TransientKey, entries: &[u32], records: &[[u64; 4]]) -> Option<TransientHit<'_>> {
        let index = key.hash as usize & (Self::SETS - 1);
        let set = match &mut self.0 {
            TransientStorage::Boxed(sets) => sets.get_mut(index)?,
            TransientStorage::Compact(sets) => {
                let set = sets.get_mut(index)?;
                let i = [set.recent, set.recent ^ 1].into_iter().find(|&i| set.ways[i].matches(key, entries, records))?;
                set.recent = i;
                return Some(TransientHit::Compact(&set.ways[i]));
            }
        };
        for i in [set.recent, set.recent ^ 1] {
            let Some(way) = &set.ways[i] else { continue };
            let b = &way.built;
            // Never use a hash alone. Match the complete shape and every
            // byte, including the carried fields of the descriptor.
            if way.key == key && names_the_same(entries, &b.entries, records.len())
                && b.records.len() == records.len()
                && b.records.iter().zip(records).all(|(was, now)| was.as_ref() == Some(now))
            {
                set.recent = i;
                return Some(TransientHit::Boxed(b));
            }
        }
        None
    }

    fn remember(&mut self, key: TransientKey, built: &Built, null: u32) {
        let index = key.hash as usize & (Self::SETS - 1);
        let sets = match &mut self.0 {
            TransientStorage::Boxed(sets) => sets,
            TransientStorage::Compact(sets) => {
                if !CompactStanding::fits(built, null) {
                    return;
                }
                if sets.is_empty() {
                    sets.resize_with(Self::SETS, CompactSet::default);
                }
                let set = &mut sets[index];
                set.recent ^= 1;
                set.ways[set.recent].save(key, built);
                return;
            }
        };
        if sets.is_empty() {
            sets.resize_with(Self::SETS, TransientSet::default);
        }
        let set = &mut sets[index];
        set.recent ^= 1;
        let way = set.ways[set.recent].get_or_insert_with(|| Box::new(TransientWay { key, built: Built::default() }));
        way.key = key;
        way.built.copy_transient(built);
    }
}

impl Built {
    // 2026-12-17. A live list pins the slot but its current read/write
    // state, the entry class and the raw byte shift still need checking.
    fn transient_ready(&self, mut ready: impl FnMut(u32, u32) -> bool) -> bool {
        self.made && self.owed == 0 && self.bytes.is_empty() && self.layout != 0
            && self.records.len() == self.entries.len()
            && self.entries.iter().enumerate().all(|(i, &e)| {
                let k = (e & crate::tablefill::INDEX) as usize;
                e & OWED == 0 && Own::of(e) == Own::None
                    && self.at.get(k).copied() == Some(i as u16 + 1)
                    && self.records[i].is_some_and(|r| r != [0; 4])
                    && self.words.get(k).is_some_and(|&word| ready(e, word))
            })
    }

    // 2026-12-17. Preserve vector allocations, never carry bookkeeping
    // from a previous build across an exact hit.
    fn copy_transient(&mut self, src: &Self) {
        self.made = true;
        self.prior = false;
        self.found.clear();
        self.bytes.clear();
        self.owed = 0;
        (self.part, self.list, self.live, self.heap, self.writes) = (src.part, src.list, src.live, src.heap, 0);
        (self.counts, self.count, self.layout) = (src.counts, src.count, src.layout);
        (self.chunk, self.offset) = (src.chunk, src.offset);
        self.entries.clone_from(&src.entries);
        self.records.clone_from(&src.records);
        self.owing.clone_from(&src.owing);
        self.at.clone_from(&src.at);
        self.words.clone_from(&src.words);
    }
}

// 2026-12-17. A5. The descriptors are resolved and made readable first. Only the exact
// packed bytes written to a live, immutable scratch allocation can repeat.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct BundleKey {
    heap: usize,
    list: u64,
    live: u64,
    part: u64,
    hash: u64,
}

#[derive(Default)]
struct BundleCopy {
    key: BundleKey,
    chunk: usize,
    offset: u64,
    view: u32,
    len: usize,
    words: [u32; 32],
}

#[derive(Default)]
struct BundleWords(Vec<BundleCopy>);

impl BundleWords {
    const SETS: usize = 64;

    fn enabled() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| {
            let on = default_on("CMAC_TRIAL_BUNDLES");
            if on {
                tracing::info!("NVIDIA packed table scratch reuse trial enabled");
            }
            on
        })
    }

    #[inline]
    fn key(heap: usize, list: u64, live: u64, part: u64, words: &[u32]) -> Option<BundleKey> {
        if live == 0 || !(1..=32).contains(&words.len()) {
            return None;
        }
        let mut h = (heap as u64).rotate_left(21) ^ words.len() as u64;
        for &word in words {
            h = (h ^ u64::from(word)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        Some(BundleKey { heap, list, live, part, hash: h ^ (h >> 32) })
    }

    #[inline]
    fn lookup(&self, key: BundleKey, words: &[u32], view: impl FnOnce(usize) -> Option<u32>) -> Option<(usize, u64)> {
        let copy = self.0.get(key.hash as usize & (Self::SETS - 1))?;
        (copy.key == key && copy.len == words.len() && copy.words[..copy.len] == *words
            && view(copy.chunk) == Some(copy.view)).then_some((copy.chunk, copy.offset))
    }

    fn remember(&mut self, key: BundleKey, words: &[u32], chunk: usize, offset: u64, view: u32) {
        if self.0.is_empty() {
            self.0.resize_with(Self::SETS, BundleCopy::default);
        }
        let copy = &mut self.0[key.hash as usize & (Self::SETS - 1)];
        (copy.key, copy.chunk, copy.offset, copy.view, copy.len) = (key, chunk, offset, view, words.len());
        copy.words[..copy.len].copy_from_slice(words);
    }
}

/// The entries of a table a stage reads: those it names (`TablePlan::named`,
/// by entry, and as bits) and those a bind selects beside them (by a root
/// constant, or moved halves through), in order.
#[derive(Clone, Copy)]
struct Reads<'a> {
    named: &'a [Option<ResourceType>],
    bits: &'a [u64],
    picks: &'a [u32],
}

impl Reads<'_> {
    fn names(&self, k: u32) -> bool {
        self.named.get(k as usize).is_some_and(Option::is_some)
    }

    fn has(&self, k: u32) -> bool {
        self.names(k) || self.picks.binary_search(&k).is_ok()
    }
}

/// The view table a root parameter has, as the title last bound it there:
/// its address, what describes it, and its list if it is a transient table
/// (a persistent table's is the state's, [`State::persistent`]).
#[derive(Default)]
struct SlotTable {
    table: u64,
    described: Described,
    built: Box<Built>,
}

/// Max capacity kept per vector inside a [`Built`] across list resets.
const BUILT_KEEP_BYTES: usize = 4 << 10;
/// Max recycled [`Built`] boxes kept per idle [`State`].
const BUILT_POOL_MOST: usize = 8;

fn reuse_built_vec<T>(v: &mut Vec<T>) {
    if v.capacity().saturating_mul(std::mem::size_of::<T>()) > BUILT_KEEP_BYTES {
        *v = Vec::new();
    } else {
        v.clear();
    }
}

impl Built {
    /// Empties the built list and drops oversized per-vector capacities so
    /// idle command lists do not retain megabytes of descriptor-table scratch.
    fn reuse(&mut self) {
        self.made = false;
        self.prior = false;
        self.owed = 0;
        reuse_built_vec(&mut self.entries);
        reuse_built_vec(&mut self.owing);
        reuse_built_vec(&mut self.at);
        reuse_built_vec(&mut self.words);
        reuse_built_vec(&mut self.bytes);
        reuse_built_vec(&mut self.records);
        reuse_built_vec(&mut self.told);
        self.from_told = false;
        reuse_built_vec(&mut self.before);
        reuse_built_vec(&mut self.before_bytes);
        reuse_built_vec(&mut self.found);
    }
}

impl SlotTable {
    fn forget(&mut self) {
        self.table = 0;
        self.described = Described::None;
        self.built.reuse();
    }
}

/// What an entry's word in a list is, for a walk again of the list
/// ([`State::list_entry`]): a staged view's slot or the null slot, found
/// again at every walk; or the list's own, which stands: a single slot
/// with a view of the entry's record made in it, a single slot with the
/// null view made for a view staging refused, the place of a constant
/// view's constants or of a view's bytes ([`bytes_word`]).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Own {
    None = 0,
    View = 1,
    Refused = 2,
    Place = 3,
}

const OWN_SHIFT: u32 = 30;
/// In an entry of [`Built::entries`]: making its memory readable is owed at
/// its next read by a stage ([`Built`]).
const OWED: u32 = 1 << 29;
/// In an entry of [`Built::entries`]: where its [`Lasts`] is (two bits).
const LASTS_SHIFT: u32 = 27;

/// How long the work of making an entry's memory readable stands in its
/// list ([`Built`], [`Seen`]): until the list's bits of the view's kind are
/// emptied (a mirrored copy, a texture); until a write
/// lock on a buffer object opens (a buffer object's copy, whose read under
/// an open lock the list must note, `crate::bufobj::opened`); while the
/// list stands (a copy whose card buffer is the layer's, held by the list;
/// a constant view's place; the null slot).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Lasts {
    Counts = 0,
    Opening = 1,
    List = 2,
}

impl Lasts {
    fn of(entry: u32) -> Lasts {
        match entry >> LASTS_SHIFT & 3 {
            1 => Lasts::Opening,
            2 => Lasts::List,
            _ => Lasts::Counts,
        }
    }
}

impl Own {
    fn of(entry: u32) -> Own {
        match entry >> OWN_SHIFT {
            1 => Own::View,
            2 => Own::Refused,
            3 => Own::Place,
            _ => Own::None,
        }
    }
}

/// An entry of a list ([`State::list_entry`]): its word, whether its
/// memory's work is owed again at its next use, how long the work done
/// stands, and what the word is.
struct Entry {
    word: u32,
    owed: bool,
    lasts: Lasts,
    own: Own,
}

/// Where a table's list is, for [`State::built_mut`]: in the root slot,
/// or the state's for a persistent table.
#[derive(Clone, Copy)]
enum At {
    Slot(u8),
    Persistent(u32),
}

/// 2026-12-22. The words a table's list begins on in scratch memory: one, or the 64 of the
/// 256 bytes a root constant view must begin on, in a run whose stages may read a list so
/// (`CMAC_SHADER_TRANSLATOR=lmb081`, `Stage::flat_tables`): a list once made stands for every
/// stage that reads the table, so every list of such a run has to.
pub(crate) fn list_words_align() -> usize {
    if crate::lmb081::asked() { 64 } else { 1 }
}

/// Where the next of a stage's own lists begins in `words`, on [`list_words_align`]; the words
/// between are `null`.
pub(crate) fn own_list_start(words: &mut Vec<u32>, null: u32) -> usize {
    let start = words.len().next_multiple_of(list_words_align());
    words.resize(start, null);
    start
}

/// Where a stage's bind reads a table's list ([`State::table_lists`]): the
/// root parameter, the list's words (the table's, or the stage's own: the
/// table's with unsigned twins in place, or longer than the table), and
/// where they lie.
struct Placed {
    slot: u8,
    source: Source,
    len: usize,
    chunk: usize,
    offset: u64,
}

#[derive(Clone, Copy)]
enum Source {
    Table(At),
    /// From this word of `Scratch::words` on.
    Own(usize),
    /// The stage's own list of an earlier bind, whose words are kept at this place (`elide`, `CMAC_OWN_TABLE_CACHE`).
    Kept(usize),
}

/// Packed 2-bit raw-view shift (`shift >> 2` for shifts `4, 8, 12`) in bits
/// `28..29` of a non-`BYTES_IN_HEAP` `t252` (`SLOT_TABLES`) word. Bit 31
/// (`BYTES_IN_HEAP` / `CONSTANTS_IN_HEAP`) is unchanged; bit 30 is always 0.
const PACKED_SHIFT_MASK: u32 = 0x3000_0000;
/// Host descriptor slot mask for a non-`BYTES_IN_HEAP` `t252` word (bits `0..27`).
pub(crate) const PACKED_SLOT_MASK: u32 = 0x0FFF_FFFF;

#[inline]
fn pack_shift_into_word(word: u32, shift: u32) -> u32 {
    if word & cmac_shader::emit::BYTES_IN_HEAP != 0 {
        return word;
    }
    let slot = word & PACKED_SLOT_MASK;
    if shift != 0 && shift <= 12 && (shift & 3) == 0 {
        slot | ((shift >> 2) << 28)
    } else {
        slot
    }
}

#[inline]
fn pack_table_word(word: u32, host: &crate::descriptor::host::HostHeap) -> u32 {
    if word & cmac_shader::emit::BYTES_IN_HEAP != 0 {
        return word;
    }
    let slot = word & PACKED_SLOT_MASK;
    pack_shift_into_word(slot, host.shift_of(slot))
}

/// 2026-12-22. [`pack_table_word`] of a staged slot whose shift the look at its view's entry
/// gave (`crate::descriptor::stage`'s `quickmeta`); none: the host is asked.
#[inline]
fn pack_staged_word(slot: u32, shift: Option<u8>, host: &crate::descriptor::host::HostHeap) -> u32 {
    let Some(shift) = shift else { return pack_table_word(slot, host) };
    let word = pack_shift_into_word(slot, u32::from(shift));
    debug_assert_eq!(word, pack_table_word(slot, host), "a staged slot's shift is another than its entry's");
    word
}

#[inline]
fn table_word_slot(word: u32) -> u32 {
    debug_assert_eq!(word & cmac_shader::emit::BYTES_IN_HEAP, 0);
    word & PACKED_SLOT_MASK
}

#[inline]
fn has_packed_shift(words: &[u32]) -> bool {
    words.iter().any(|&w| (w & cmac_shader::emit::BYTES_IN_HEAP) == 0 && (w & PACKED_SHIFT_MASK) != 0)
}

#[inline]
fn strip_table_word_shift(word: u32) -> u32 {
    if word & cmac_shader::emit::BYTES_IN_HEAP == 0 {
        word & PACKED_SLOT_MASK
    } else {
        word
    }
}

#[inline]
fn strip_table_words_shifts(words: &mut [u32]) {
    for w in words {
        *w = strip_table_word_shift(*w);
    }
}

// 2026-12-18. The two bits lie where a stage of the translator made with packed shifts reads them:
// `(shift >> 2) & 3` at that bit of a word without `BYTES_IN_HEAP`. Here every table word carries
// them from its making ([`pack_table_word`]), the standing words too, so such a stage reads the
// lists as they are.
const _: () = assert!(PACKED_SHIFT_MASK == 3 << crate::vodka077::SHIFT_PACK_SHIFT);

/// Feed sets the bits for the stages that read them, in a list of their own; this one has them
/// in every word and clears them for the stages that do not, in a list of their own
/// ([`needs_stripped_copy`]).
#[inline]
pub(crate) fn takes_plain_words(t: &crate::pipeline::Translated) -> bool {
    t.replaced || crate::vodka077::plain_table_words(t)
}

/// Whether a stage that takes plain words (`plain`: [`takes_plain_words`]) must read a list of
/// its own in place of the table's `words`: where any of them has a shift packed into it. The
/// table's own words are never changed for it: other stages read the shifts there.
#[inline]
fn needs_stripped_copy(plain: bool, words: &[u32]) -> bool {
    plain && has_packed_shift(words)
}

/// The slot of a host sampler heap of `slots` slots at which a promoted sampler table of
/// `count` samplers starts (`State::promoted_sampler_table_gpu`): sampler `first` of the
/// title's table, which starts at slot `table` (0 with no table: the heap from `first` on),
/// and as far back from there as it must lie for all `count` to be inside the heap.
fn sampler_table_start(table: u32, first: u32, count: u8, slots: u32) -> u32 {
    table.saturating_add(first).min(slots.saturating_sub(u32::from(count)))
}

/// The staged slots (`crate::descriptor::stage::numbered`) a draw state's
/// tables named in its host list, a bit each: named (the state's lists
/// named the slot since it was made live, [`State::live`]), and made
/// readable with nothing left to do at a later use in the list
/// ([`Steady`]). A slot named is the same view, of the same copy, while the
/// state stays live, so the bits are emptied when it is made live again (a
/// new serial); the made-readable bits also at another host list (a
/// reset, a cut). Within the list: the bits of a copy whose card buffer is
/// the layer's (`owned_read`, `owned_write`) stand, as the list holds the
/// copy; those of a buffer object's copy (`object_read`) are emptied when
/// a write lock on an object has opened since (`crate::bufobj::opened`,
/// looked at before a bind's first entry); those of the other buffer
/// views when the list's refreshes are emptied (a title copy,
/// `HostList::refresh_key`); the textures' when a texture of the list goes
/// from another use to one that writes it (`HostList::texture_writes`).
#[derive(Default)]
struct Seen {
    /// The state's serial in the order of lists the bits stand under.
    live: u64,
    list: u64,
    refresh: u64,
    textures: u64,
    /// `crate::bufobj::opened` as last looked at.
    opened: u64,
    named: Bits,
    /// Buffer views ready for a read, for unordered access; texture views
    /// ready for a read.
    read: Bits,
    write: Bits,
    texture: Bits,
    /// Buffer views of a copy whose card buffer is the layer's, held by the
    /// list: ready for a read, for any use (the fed heap's, whose shader
    /// writes stay in it).
    owned_read: Bits,
    owned_write: Bits,
    /// Buffer views of a buffer object's copy ready for a read.
    object_read: Bits,
    /// How often the buffer views' bits (`read`, `write`), the texture
    /// views' (`texture`) and the buffer objects' (`object_read`) were
    /// emptied, each with `named` too: while one stands, every bit of its
    /// kind set since stays set ([`Counts`]).
    buffers_emptied: u64,
    textures_emptied: u64,
    objects_emptied: u64,
}

/// What a later use of a view made readable needs in the same list
/// (`readable`'s answer): nothing until the list's refreshes are emptied, for
/// a read ([`Steady::Read`]) or any use ([`Steady::Any`]: a view of
/// nothing); nothing while the
/// list stands, for a read or (`writes`: the fed heap's) any use
/// ([`Steady::Held`]: a copy whose card buffer is the layer's, which the
/// list holds); nothing until a write lock on a buffer object opens, for a
/// read ([`Steady::Object`]); nothing until a texture of the list is
/// written, for a read ([`Steady::Texture`]).
#[derive(Clone, Copy)]
enum Steady {
    Read,
    Any,
    Held { writes: bool },
    Object,
    Texture,
}

impl Steady {
    fn lasts(self) -> Lasts {
        match self {
            Steady::Read | Steady::Any | Steady::Texture => Lasts::Counts,
            Steady::Held { .. } => Lasts::List,
            Steady::Object => Lasts::Opening,
        }
    }
}

impl Seen {
    fn clear(&mut self) {
        (self.live, self.list, self.refresh, self.textures) = (0, 0, 0, 0);
        self.named.clear();
        self.empty_list_bits();
    }

    /// Every made-readable bit, at another host list or serial.
    fn empty_list_bits(&mut self) {
        self.read.clear();
        self.write.clear();
        self.texture.clear();
        self.owned_read.clear();
        self.owned_write.clear();
        self.object_read.clear();
        self.buffers_emptied += 1;
        self.textures_emptied += 1;
        self.objects_emptied += 1;
    }

    /// Before a bind of `list`'s tables, the state live with serial `live`.
    fn begin(&mut self, list: &HostList, live: u64) {
        if self.live != live {
            self.clear();
            self.live = live;
        }
        let id = list.id();
        if self.list != id {
            self.list = id;
            self.empty_list_bits();
            self.refresh = list.refresh_key().1;
            self.textures = list.texture_writes();
        }
    }

    /// Whether slot `n`'s view was made readable for a use of `kind` in
    /// `list`, with nothing left to do now, and how long that stands;
    /// `texture`: it views a texture.
    fn ready(&mut self, list: &HostList, n: usize, kind: ResourceType, texture: bool) -> Option<Lasts> {
        if texture {
            (kind == ResourceType::Srv && {
                self.textures_now(list);
                self.texture.test(n)
            })
            .then_some(Lasts::Counts)
        } else if kind == ResourceType::Uav {
            if self.owned_write.test(n) {
                return Some(Lasts::List);
            }
            self.refreshes_now(list);
            self.write.test(n).then_some(Lasts::Counts)
        } else {
            if self.owned_read.test(n) {
                return Some(Lasts::List);
            }
            if self.object_read.test(n) {
                return Some(Lasts::Opening);
            }
            self.refreshes_now(list);
            self.read.test(n).then_some(Lasts::Counts)
        }
    }

    /// Slot `n`'s view was made readable in `list`, `steady` so.
    fn made_ready(&mut self, list: &HostList, n: usize, steady: Steady) {
        match steady {
            Steady::Held { writes } => {
                self.owned_read.set(n);
                if writes {
                    self.owned_write.set(n);
                }
            }
            Steady::Object => self.object_read.set(n),
            Steady::Read | Steady::Any => {
                self.refreshes_now(list);
                self.read.set(n);
                if matches!(steady, Steady::Any) {
                    // (A view of nothing is a texture view to `quick` too.)
                    self.textures_now(list);
                    self.write.set(n);
                    self.texture.set(n);
                }
            }
            Steady::Texture => {
                self.textures_now(list);
                self.texture.set(n);
            }
        }
    }

    fn refreshes_now(&mut self, list: &HostList) {
        let epoch = list.refresh_key().1;
        if epoch != self.refresh {
            self.refresh = epoch;
            self.read.clear();
            self.write.clear();
            self.buffers_emptied += 1;
        }
    }

    fn textures_now(&mut self, list: &HostList) {
        let writes = list.texture_writes();
        if writes != self.textures {
            self.textures = writes;
            self.texture.clear();
            self.textures_emptied += 1;
        }
    }

    /// Before a bind's first entry (and only then: an ask of a buffer
    /// object's copy at that bind saw every lock this count includes).
    fn objects_now(&mut self) {
        let opened = crate::bufobj::opened();
        if opened != self.opened {
            self.opened = opened;
            self.object_read.clear();
            self.objects_emptied += 1;
        }
    }

    // 2026-12-17. Prove a ready buffer for every entry, even those this
    // stage does not read. A table hit may be shared by later stages.
    fn transient_buffers(&mut self, list: &HostList, host: &crate::descriptor::host::HostHeap, key: TransientKey, built: &Built) -> bool {
        self.transient_hit_buffers(list, host, key, &TransientHit::Boxed(built))
    }

    // 2026-12-20. A compact list was whole and owed nothing when kept
    // (only such are kept): its entries' buffers are proved again here.
    fn transient_hit_buffers(&mut self, list: &HostList, host: &crate::descriptor::host::HostHeap, key: TransientKey, hit: &TransientHit<'_>) -> bool {
        use crate::descriptor::stage;
        let mut ready = |e: u32, word: u32| {
            if word & cmac_shader::emit::BYTES_IN_HEAP != 0 || word == host.title_null() {
                return false;
            }
            let slot = table_word_slot(word);
            stage::numbered(slot).is_some_and(|n| {
                self.named.test(n) && self.ready(list, n, entry_kind(e), false) == Some(Lasts::of(e))
                    && pack_table_word(slot, host) == word
            })
        };
        let ready = match hit {
            TransientHit::Boxed(built) => built.transient_ready(ready),
            TransientHit::Compact(kept) => {
                let len = usize::from(kept.len);
                kept.entries[..len].iter().zip(&kept.words[..len]).all(|(&e, &word)| ready(e, word))
            }
        };
        ready && key.scope.counts.moved == stage::moved() && key.scope.seq == stage::seq()
    }
}

/// A staged entry of a list, for the report's counts (diagnostics builds):
/// its slot answered by the kept views' table, by the slot its record
/// carried, by the fallback (the binding thread's views of per-frame
/// memory, the views of placed memory kept by address), made now; the
/// list's first sight of the slot, a later one.
#[derive(Clone, Copy)]
enum Sight {
    Table,
    Carried,
    Fallback,
    Made,
    First,
    Repeat,
}

#[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
fn count_view(sight: Sight) {
    #[cfg(feature = "diagnostics")]
    crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::SIGHTS + sight as usize, 1);
}

/// Bits by number, grown as set; emptied by the words set since.
#[derive(Default)]
struct Bits {
    words: Vec<u64>,
    set: Vec<u32>,
}

impl Bits {
    fn test(&self, n: usize) -> bool {
        self.words.get(n / 64).is_some_and(|w| w & 1 << (n % 64) != 0)
    }

    fn set(&mut self, n: usize) {
        let at = n / 64;
        if at >= self.words.len() {
            self.words.resize(at + 1, 0);
        }
        if self.words[at] == 0 {
            self.set.push(at as u32);
        }
        self.words[at] |= 1 << (n % 64);
    }

    fn clear(&mut self) {
        for &at in &self.set {
            self.words[at as usize] = 0;
        }
        self.set.clear();
    }
}

/// Single dynamic slots a list takes at a time (`State::single`).
const SINGLES_AT_ONCE: u32 = 16;

/// The most entries a table's list has: a selected entry past it (an index
/// from a root constant) is not written.
const LIST_MOST: u32 = 1 << 14;

/// How many of the entries of `table`, a handle that lies in `heap`
/// ([`crate::descriptor::Heap::index`]), lie in the heap: the first so
/// many. Entry k, at `table` + 32·k, is at or past the heap's start as
/// `table` is, so it lies in the heap exactly when it is below the heap's
/// end ([`crate::descriptor::Heap::end`]): when k < ceil((end − table) / 32).
/// Found once for a table, so that no entry's test divides; past these, an
/// entry has no record (`State::list_entry` names the null slot).
fn entries_in(heap: &crate::descriptor::Heap, table: u64) -> u32 {
    u32::try_from(heap.end().saturating_sub(table).div_ceil(32)).unwrap_or(u32::MAX)
}

/// 2026-12-22. Root constant views whose bytes could not be had so far: each reads zeros.
static ROOT_CONSTANTS_MISSED: AtomicU64 = AtomicU64::new(0);

/// 2026-12-22. The list's scratch memory for constants of `len` bytes, as
/// [`HostList::scratch_view`] gives it, with the rest of the 256 bytes the last of them lie in
/// zeroed. The memory is used again list after list and not cleared, and a constant view bound
/// as a root view has no size: a program that reads past the end of the title's view, where the
/// console reads zeros, read what another object's constants had left there.
#[allow(clippy::type_complexity)]
fn constants_scratch(
    list: &HostList,
    len: u64,
) -> Option<(windows::core::InterfaceRef<'_, ID3D12Resource>, u64, u64, *mut u8)> {
    let (buffer, offset, gpu, to) = list.scratch_view(len)?;
    // SAFETY: `scratch_view` hands out whole 256 bytes, writable until the list's reset.
    unsafe { zero_past(to, len as usize) };
    Some((buffer, offset, gpu, to))
}

/// Zeroes what is left of the 256 bytes that the last of the `len` bytes at `to` lie in (all
/// 256 of a view of no bytes: `HostList::scratch_at` hands out 256 for it too).
///
/// # Safety
/// `to` must be writable for `len` bytes, at least one, rounded up to 256.
unsafe fn zero_past(to: *mut u8, len: usize) {
    let left = len.max(1).next_multiple_of(256) - len;
    // SAFETY: inside the bytes the caller vouches for.
    unsafe { std::ptr::write_bytes(to.add(len), 0, left) };
}

// 2026-12-22. Only the bytes past the view, up to the next 256, are zeroed.
#[cfg(test)]
#[test]
fn constants_scratch_zeroes_what_follows_the_view_and_nothing_else() {
    for len in [0usize, 1, 16, 230, 255, 256, 257, 340, 512, 513] {
        let room = len.max(1).next_multiple_of(256);
        let mut memory = vec![0xA5u8; room + 1];
        // SAFETY: `room` bytes and one more, which must stay.
        unsafe { zero_past(memory.as_mut_ptr(), len) };
        assert!(memory[..len].iter().all(|&b| b == 0xA5), "{len}: the view's own bytes");
        assert!(memory[len..room].iter().all(|&b| b == 0), "{len}: what follows it");
        assert_eq!(memory[room], 0xA5, "{len}: the next bytes handed out");
    }
}

/// A table's constant view of `size` bytes at `address` inside a piece
/// (`crate::pieces`), not on 256 bytes of its buffer: where no program was
/// declared to write the piece, its bytes are its system copy's, read into
/// the list's scratch memory now, and the view reads them there. A piece's
/// system copy is final while the piece lives (a placed buffer's from its
/// place to its release; a vertex copy is not filled again after a bind).
/// 2026-12-15: retain the card copy on a declared GPU write, missing
/// scratch, or a failed Rev 5 owner and bounds check.
fn piece_constants(list: &HostList, address: u64, size: u32) -> Option<Constants> {
    // Recheck a streamed source after scratch allocation can enter the driver.
    if crate::rev5::bindings() {
        return checked_piece_constants(list, address, u64::from(size)).map(|(view, _)| view);
    }
    let Some(from) = crate::pieces::readable_unwritten(address, u64::from(size), crate::pieces::Reader::Constants) else {
        crate::host::CARD_CONSTANTS[10].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let Some((buffer, offset, _, to)) = constants_scratch(list, u64::from(size)) else {
        crate::host::CARD_CONSTANTS[11].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    // SAFETY: `size` bytes of the list's scratch memory, which it holds
    // until its reset.
    let into = unsafe { std::slice::from_raw_parts_mut(to, size as usize) };
    if !crate::host::read_title(from as *const u8, into) {
        return None;
    }
    Some(Constants::At(buffer.to_owned(), offset))
}

/// A view is usable only if the original unwritten piece supplies every byte under its
/// mapping lease.
fn checked_piece_constants(list: &HostList, address: u64, len: u64) -> Option<(Constants, u64)> {
    let source = crate::pieces::ConstantRead::find(address, usize::try_from(len).ok()?)?;
    let Some((buffer, offset, gpu, to)) = constants_scratch(list, len) else {
        crate::host::CARD_CONSTANTS[11].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    // SAFETY: this list owns len freshly reserved writable bytes until reset.
    let into = unsafe { std::slice::from_raw_parts_mut(to, len as usize) };
    source.copy(into)?;
    Some((Constants::At(buffer.to_owned(), offset), gpu))
}

/// 2026-12-15: a deferred fill saves a raw pointer. A streamed owner may
/// have changed before submission. Report the first unavailable view of
/// each kind so an incomplete render cannot be scored as an improvement.
#[cold]
fn piece_view_missing(root: bool) {
    static TABLE: std::sync::Once = std::sync::Once::new();
    static ROOT: std::sync::Once = std::sync::Once::new();
    let first = if root { &ROOT } else { &TABLE };
    first.call_once(|| tracing::warn!(root, "rev5 piece constants unavailable, exclude this trial"));
}

/// Where a draw reads the constants of a table's constant view
/// ([`table_constants`]).
enum Constants {
    /// In the heap view (`HostHeap::heap_view`), at this offset in units of
    /// 16 bytes: the card reads the fed heap's bytes where they are.
    InHeap(u32),
    /// At this byte of a buffer of the host's, on 256 bytes with room for
    /// the view: a raw view is made of them at a slot of the list's own.
    At(ID3D12Resource, u64),
}

/// Where a table's constant view of `size` bytes at `address` reads its
/// constants for a draw of `list`: in the heap view of `host`, the title's
/// graphics heap fed in the card's memory; the copy on the card where
/// flights write them; the host copy of memory the GPU owns (inside a
/// piece, off 256 bytes: the list's scratch memory, filled now from the
/// piece's system copy); else the list's scratch memory, filled
/// when it is submitted (none without scratch memory).
fn table_constants(
    list: &HostList,
    // (2026-12-17: none for a promoted constant view, `promoted`: a root view of the bytes
    // cannot be the heap view, so it is never `Constants::InHeap`.)
    host: Option<&crate::descriptor::host::HostHeap>,
    memo: &mut Memo,
    address: u64,
    size: u32,
    // (2026-12-18: where given, told the host GPU address of the list's scratch memory when
    // the answer is that, filled from title memory when the list is submitted or closed:
    // the one answer off the fed heap a promoted view's bind keeps for the list.)
    filled: Option<&mut u64>,
) -> Option<Constants> {
    #[cfg(feature = "diagnostics")]
    use crate::descriptor::host::drawstat;
    // Fed in the card's memory (`crate::heapfeed`): read where it is, at its
    // offset in the heap view. Its bytes are complete before the list is
    // closed (announced before, and the list's submission goes behind their
    // copies). The ask for its refresh moves no bytes: the submission reads
    // it as the list's read of that memory.
    if crate::heapfeed::holds(address, u64::from(size))
        && let Some(shadow) = memo.find_held(address, u64::from(size), Asker::Constants)
        && shadow.fed()
    {
        if let Some(units) = host.and_then(|host| host.heap_view(address, size)) {
            shadow.refresh(list, address, u64::from(size), Ask::sized(Who::TableCbv, u64::from(size)));
            crate::host::CONSTANTS_IN_PLACE.add(1);
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::CONSTANTS_OFF_256, u64::from(!address.is_multiple_of(256)));
            return Some(Constants::InHeap(units));
        }
        // No heap view: on 256 bytes with the view's room, bound in the card
        // buffer where it is, as a root view is; else filled from title
        // memory below.
        if shadow.room(address) >= u64::from(size).next_multiple_of(256)
            && let Some(offset) = shadow.offset_in(address).filter(|at| at.is_multiple_of(256))
        {
            shadow.refresh(list, address, u64::from(size), Ask::sized(Who::TableCbv, u64::from(size)));
            return Some(Constants::At(shadow.buffer.clone(), offset));
        }
        // 2026-12-21. Bytes the card alone writes are not in title memory: they are copied on
        // the card. The fill below read whatever title memory still held there.
        if crate::heapfeed::touches_cards_own(address, u64::from(size)) {
            shadow.refresh(list, address, u64::from(size), Ask::sized(Who::TableCbv, u64::from(size)));
            if let Some((buffer, at)) = list.card_constants_at(&shadow, address, u64::from(size)) {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| {
                    tracing::info!("constants in the card's own part of the frame heaps, off 256 bytes: copied on the card")
                });
                return Some(Constants::At(buffer, at));
            }
            // 2026-12-22. No buffer for the copy: zeros, said once by the caller, and not the
            // fill below, whose title memory never had these bytes.
            return None;
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::CONSTANTS_NOT_VIEWED, 1);
    }
    // Memory whose bytes are in a buffer on the card (what flights' shaders
    // write, or memory the GPU owns): read there. On 256 bytes with the
    // view's room they are read where they are, as the console reads them
    // and as a root view is (`root_view`): the title's barriers order the
    // read behind the write. Elsewhere the bytes are copied on the card
    // into the list's constants buffer, a copy between two transitions
    // behind a wait for every earlier store; or, inside a piece no program
    // writes, read on the CPU from its system copy.
    let on_card = |shadow: &std::sync::Arc<crate::shadow::Shadow>, which: usize| {
        shadow.refresh(list, address, u64::from(size), Ask::sized(Who::TableCbv, u64::from(size)));
        let gpu = shadow.gpu(address);
        let reason = if !gpu.is_multiple_of(256) {
            if address.is_multiple_of(256) {
                crate::host::CARD_CONSTANTS[7].fetch_add(1, Ordering::Relaxed);
            }
            // Inside a piece: its system copy's bytes, read on the CPU with
            // no copy on the card where no program writes the piece
            // ([`piece_constants`]).
            if shadow.pieces_buffer() {
                crate::host::CARD_CONSTANTS[8].fetch_add(1, Ordering::Relaxed);
                if let Some(at) = piece_constants(list, address, size) {
                    crate::host::CARD_CONSTANTS[9].fetch_add(1, Ordering::Relaxed);
                    return Some(at);
                }
            }
            crate::host::CARD_CONSTANTS[which + 1].fetch_add(1, Ordering::Relaxed);
            "not on 256 bytes of the host buffer"
        } else if shadow.room(address) < u64::from(size).next_multiple_of(256) {
            crate::host::CARD_CONSTANTS[which + 2].fetch_add(1, Ordering::Relaxed);
            "no room for the view in the host buffer"
        } else if let Some(offset) = shadow.offset_in(address).filter(|at| at.is_multiple_of(256)) {
            crate::host::CARD_CONSTANTS[which].fetch_add(1, Ordering::Relaxed);
            return Some(Constants::At(shadow.buffer.clone(), offset));
        } else {
            "not on 256 bytes of the host buffer's own bytes"
        };
        // The first copies in each 64 KiB of title memory, named: what the
        // title keeps there says what would let the view be bound.
        static NAMED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
        let (start, len) = shadow.span();
        let mut named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        if named.len() < 32 && !named.contains(&(address >> 16)) {
            named.push(address >> 16);
            tracing::debug!(
                "constant view: copied on the card ({reason}): title {address:#x}, {size} bytes, {:#x} bytes into \
                 the copy of {start:#x}+{len:#x}",
                address - start,
            );
        }
        drop(named);
        list.card_constants_at(shadow, address, u64::from(size)).map(|(buffer, at)| Constants::At(buffer, at))
    };
    if crate::host::late()
        && crate::host::flights_write(address as usize, address as usize + size as usize)
        && let Some(shadow) = memo.find_held(address, u64::from(size), Asker::Constants)
        && !shadow.writes_stay()
        && crate::host::flights_write_only(&shadow, address as usize, address as usize + size as usize)
        && let Some(at) = on_card(&shadow, 0)
    {
        return Some(at);
    }
    if (crate::regions::owned(address as usize, size as usize) || crate::pieces::holds(address, u64::from(size)))
        && let Some(shadow) = memo.find_held(address, u64::from(size), Asker::Constants)
        && shadow.owned()
        && let Some(at) = on_card(&shadow, 3)
    {
        return Some(at);
    }
    // Reaching a deferred fill here could re-read a different piece at submission.
    if crate::rev5::bindings() && crate::pieces::holds(address, u64::from(size)) {
        piece_view_missing(false);
        return None;
    }
    if crate::regions::touches_owned(address as usize, size as usize) {
        crate::regions::refused(crate::regions::Refused::Constants, address as usize, size as usize);
    }
    // 2026-12-22 (`constants_once`, `CMAC_CONSTANTS_ONCE`): the list already fills scratch memory
    // from these bytes and recorded no write of title memory since.
    if let Some((buffer, offset, gpu)) = constants_once::kept(memo, list, address, size) {
        if let Some(filled) = filled {
            *filled = gpu;
        }
        return Some(Constants::At(buffer, offset));
    }
    let (buffer, offset, gpu, to) = constants_scratch(list, u64::from(size))?;
    list.defer_fill(to, address as *const u8, size as usize, crate::host::StepFrom::FillTable);
    #[cfg(feature = "diagnostics")]
    drawstat::add(drawstat::CONSTANTS_FILLED, 1);
    if let Some(filled) = filled {
        *filled = gpu;
    }
    constants_once::keep(memo, list, address, size, &buffer, offset, gpu);
    Some(Constants::At(buffer.to_owned(), offset))
}

/// Diagnostics: the hash of the program of `pipeline` translated as `t`.
#[cfg(feature = "diagnostics")]
fn program_of(pipeline: usize, t: &crate::pipeline::Translated) -> String {
    crate::pipeline::host_pipeline(pipeline as This)
        .and_then(|p| p.stages.iter().find(|s| std::ptr::eq(s.translated(), t)))
        .map_or_else(|| "?".to_owned(), |s| s.shader.hash.to_string())
}

/// Draws recorded on the host GPU since the last frame line.
static DRAWN: crate::lean::Tally = crate::lean::Tally::new();
/// The AMD-only `CMAC_AMD_COUNTER_SHARDS` shared counter for draws (sc-barriers-10): used only
/// while that switch is on (AMD card, asked); off it stays 0 and every draw goes to [`DRAWN`].
static DRAWN_SHARDED: AtomicU64 = AtomicU64::new(0);

/// One draw: to the AMD counter shards when that switch is on, else to the lean tally.
#[inline]
fn count_draw() {
    if crate::amd_speed::barrier_tally::shards::on() {
        crate::amd_speed::barrier_tally::shards::drawn(&DRAWN_SHARDED);
    } else {
        DRAWN.add(1);
    }
}

/// Draws run on the host so far.
pub(crate) fn drawn() -> u64 {
    DRAWN
        .sum()
        .wrapping_add(crate::amd_speed::barrier_tally::shards::read(&DRAWN_SHARDED, crate::amd_speed::barrier_tally::shards::DRAWN))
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

/// Draws, mesh dispatches and dispatches recorded but not run on the host
/// (no host pipeline) since the last call.
pub(crate) fn take_dropped() -> u64 {
    DROPPED.swap(0, Ordering::Relaxed)
}

/// Draws and dispatches dropped since the last [`take_dropped`].
pub(crate) fn dropped_now() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}
/// A root SRV's dynamic slot in a list, and the host copy it shows.
type RootSlot = (u32, Option<std::sync::Arc<crate::shadow::Shadow>>);

/// Buffer views of the heap whose slot showed another host buffer than
/// the copy the pass brought up to date for them, since the start
/// (diagnostics; for the memory line). It stays 0 while the pass and the
/// slots agree.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_VIEWS_ELSEWHERE: AtomicU64 = AtomicU64::new(0);
/// Draws that recorded their vertex buffers or index buffer on the host
/// list, and draws that found both as recorded ([`State::input_buffers`]).
#[cfg(feature = "diagnostics")]
static INPUT_SETS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The diagnostics report's line of [`INPUT_SETS`].
#[cfg(feature = "diagnostics")]
pub(crate) fn input_report(frames: f64) {
    let n = |k: usize| INPUT_SETS[k].swap(0, Ordering::Relaxed) as f64 / frames;
    tracing::debug!(
        "vertex and index buffers per frame: draws that recorded them on their host list {:.0}, draws that found them as \
         recorded {:.0}",
        n(0),
        n(1)
    );
}
/// Passes over the view heap's buffer views for shaders that pick them by
/// index ([`State::heap_buffers`]), and the microseconds they took.
pub(crate) static HEAP_BUFFER_PASSES: AtomicU64 = AtomicU64::new(0);
pub(crate) static HEAP_BUFFER_MICROS: AtomicU64 = AtomicU64::new(0);
/// Buffer views the pass looked at, and the host copies it refreshed.
pub(crate) static HEAP_PASS_VIEWS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Of the views looked at, by what named them: the slot was written; a
/// release ended its view; the host copies of its memory changed; a pass
/// over every slot (a heap's first, or after more releases or changes than
/// their logs keep); in a diagnostics build, the sweep's share
/// (`SWEEP_PASSES`).
pub(crate) static HEAP_PASS_WHY: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// What the sweep's looks found that none of the events had named
/// ([`Picks::unheard`]): a view that had ended; a view whose memory has no
/// copy any more; a copy where there was none; another copy; another range
/// of the same copy. While these stay 0 the events name every slot whose
/// answer changes, and the sweep finds nothing.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_SWEEP_FOUND: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Passes in which the sweep comes round to every buffer view of the heap
/// once.
#[cfg(feature = "diagnostics")]
const SWEEP_PASSES: usize = 16;

/// What the pass over the buffer views shaders pick by index
/// ([`State::heap_buffers`]) keeps of a title slot from pass to pass.
struct Picked<T = crate::shadow::Shadow> {
    /// The host copy the slot's view reads and the range `[from, to)` it
    /// reads there; none while its memory has no copy.
    copy: Option<(std::sync::Arc<T>, u64, u64)>,
    /// The title memory whose host copies decide `copy`
    /// (`descriptor::host::buffer_copy_watched`).
    watch: (u64, u64),
    /// The view table's entry the slot's record names, if it names one.
    entry: Option<u32>,
}

impl<T> Picked<T> {
    fn same(&self, other: &Self) -> bool {
        self.entry == other.entry
            && self.watch == other.watch
            && match (&self.copy, &other.copy) {
                (None, None) => true,
                (Some(a), Some(b)) => std::sync::Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1 && a.2 == b.2,
                _ => false,
            }
    }
}

/// The pass's slots of one host heap, with what names the ones to look at
/// again: a release by the entry of the view it ends, a change of host
/// copies by the memory it is told for.
struct Picks<T = crate::shadow::Shadow> {
    passes: u64,
    /// The counts of copy changes (`descriptor::stage::seq`) and of ended
    /// views (`descriptor::ended_count`) the last pass began at.
    seq: u64,
    ended: u64,
    /// Where the sweep's next share begins.
    #[cfg(feature = "diagnostics")]
    cursor: u32,
    slots: crate::host::FastMap<u32, Picked<T>>,
    /// (entry, slot) of the slots whose record names a table entry.
    by_entry: std::collections::BTreeSet<(u32, u32)>,
    /// The slots of each watched range.
    by_watch: crate::host::FastMap<(u64, u64), std::collections::BTreeSet<u32>>,
    /// Set once, when made.
    bucketed: bool,
    /// The keys of `by_watch` no longer than [WATCH_LARGE], by the 1 MiB buckets they meet.
    by_bucket: std::collections::BTreeMap<u64, crate::host::FastSet<(u64, u64)>>,
    /// The keys of `by_watch` longer than [WATCH_LARGE] (a handful, such as the graphics heap).
    large_watches: crate::host::FastSet<(u64, u64)>,
    /// Scratch for [Picks::slots_meeting]: the ranges already visited, kept between passes.
    seen_watches: crate::host::FastSet<(u64, u64)>,
    /// Per host copy that slots' views read (by the copy's address): what
    /// they read of it ([`Span`]). Kept as slots are taken and put: a pass
    /// refreshes each copy over the span its views cover, and working the
    /// spans out from every slot at every pass was most of the pass (some
    /// 80,000 slots for 6,400 copies, each hashed into a map made anew).
    spans: crate::host::FastMap<usize, Span<T>>,
    /// The slots whose view reads a copy.
    views: u32,
    /// Cached snapshot of `(shadow, min_from, max_to)` for every entry in
    /// `spans`. Adding/removing a copy or moving an outer endpoint clears
    /// the cache immediately. A pass already using the old slice owns its own reference.
    published: Option<std::sync::Arc<[(std::sync::Arc<T>, u64, u64)]>>,
}

impl<T> Default for Picks<T> {
    fn default() -> Self {
        Self {
            passes: 0,
            seq: 0,
            ended: 0,
            #[cfg(feature = "diagnostics")]
            cursor: 0,
            slots: Default::default(),
            by_entry: Default::default(),
            by_watch: Default::default(),
            bucketed: watch_buckets(),
            by_bucket: Default::default(),
            large_watches: Default::default(),
            seen_watches: Default::default(),
            spans: Default::default(),
            views: 0,
            published: None,
        }
    }
}

/// The views of [`Picks`]' slots that read one host copy: where they begin
/// and end in title memory, each with the number of views there. The span
/// they cover is from the lowest beginning to the highest end.
struct Span<T = crate::shadow::Shadow> {
    shadow: std::sync::Arc<T>,
    from: std::collections::BTreeMap<u64, u32>,
    to: std::collections::BTreeMap<u64, u32>,
    min_from: u64,
    max_to: u64,
}

/// Monotonic per-frame gate for [`State::heap_buffers`]: `0` means no pass has
/// been claimed yet and `frame + 1` stamps `frame`, so out-of-order recorder
/// arrivals (`11, 10, 11`) cannot regress the gate and re-admit a frame.
/// `saturating_add(1)` gives both `u64::MAX - 1` and `u64::MAX` the stamp
/// `u64::MAX`, which is admitted once.
///
/// The winning recorder claims `frame` atomically before acquiring
/// `WHOLE_PASS`, so same-frame sibling recording threads return immediately
/// instead of stalling on `WHOLE_PASS` while the pass sweeps descriptors and
/// queues refreshes on the winning list. `WHOLE_PASS` still serializes
/// overlapping passes from different frames, and `completed` lets a delayed
/// earlier frame skip if a newer frame already finished while it waited.
struct HeapPass<'a> {
    completed: &'a AtomicU64,
    stamp: u64,
    _lock: std::sync::MutexGuard<'a, ()>,
}

impl<'a> HeapPass<'a> {
    fn begin(
        claimed: &AtomicU64,
        completed: &'a AtomicU64,
        lock: &'a Mutex<()>,
        frame: u64,
    ) -> Option<Self> {
        let stamp = frame.saturating_add(1);
        if claimed.load(Ordering::Acquire) >= stamp {
            return None;
        }
        if claimed.fetch_max(stamp, Ordering::AcqRel) >= stamp {
            return None;
        }
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        // A strictly newer frame may have claimed and finished while we waited
        // for `lock`; skip the obsolete earlier frame rather than running it
        // after a newer pass.
        (completed.load(Ordering::Relaxed) < stamp).then_some(Self {
            completed,
            stamp,
            _lock: guard,
        })
    }

    fn finish(self) {
        self.completed.fetch_max(self.stamp, Ordering::Release);
    }
}

/// Per host view heap: what each slot's buffer view reads, kept from pass to
/// pass ([`Picks`]). A heap's entry is dropped with the heap
/// ([`forget_heap`]). Without that, entries for destroyed heaps outlive them
/// for the run, and a recycled `HostHeap` address would reuse stale passes,
/// slots, spans and copies — the stale state is the worse half of the bug.
static HEAP_PICKS: std::sync::Mutex<Option<std::collections::HashMap<usize, Picks>>> =
    std::sync::Mutex::new(None);

/// Drops the per-heap buffer-view cache when a title descriptor heap's
/// `HostHeap` is destroyed (`crate::descriptor::Heap::drop`).
pub(crate) fn forget_heap(host: &crate::descriptor::host::HostHeap) {
    forget_heap_at(std::ptr::from_ref(host) as usize);
}

/// [`forget_heap`] by the address `heap_buffers` keys `Picks` by.
fn forget_heap_at(host_ptr: usize) {
    // Take the entry out under the lock and drop it after: a large view
    // heap's `Picks` holds tens of thousands of entries and `Arc<Shadow>`s,
    // and every recording thread passes through this mutex.
    let gone = HEAP_PICKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|kept| kept.remove(&host_ptr));
    drop(gone);
}


/// Bucket granularity (1 MiB) and large-range threshold (4 MiB) for `Picks::by_bucket`.
const WATCH_BUCKET_SHIFT: u32 = 20;
const WATCH_LARGE: u64 = 4 << WATCH_BUCKET_SHIFT;

/// `CMAC_WATCH_BUCKETS`; the slots a pass looks at are the same either way (the source's test compares them with the linear
/// scan), only how they are found changes. Not tied to a card maker.
fn watch_buckets() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("CMAC_WATCH_BUCKETS")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"));
        if on {
            tracing::info!("draw: the heap pass finds changed watched ranges through 1 MiB buckets (CMAC_WATCH_BUCKETS)");
        }
        on
    })
}

impl<T> Picks<T> {
    fn index_watch(&mut self, watch: (u64, u64)) {
        let (start, end) = watch;
        if !self.bucketed || end <= start {
            return;
        }
        if end - start > WATCH_LARGE {
            self.large_watches.insert(watch);
        } else {
            let b0 = start >> WATCH_BUCKET_SHIFT;
            let b1 = (end - 1) >> WATCH_BUCKET_SHIFT;
            for b in b0..=b1 {
                self.by_bucket.entry(b).or_default().insert(watch);
            }
        }
    }

    fn unindex_watch(&mut self, watch: (u64, u64)) {
        let (start, end) = watch;
        if !self.bucketed || end <= start {
            return;
        }
        if end - start > WATCH_LARGE {
            self.large_watches.remove(&watch);
        } else {
            let b0 = start >> WATCH_BUCKET_SHIFT;
            let b1 = (end - 1) >> WATCH_BUCKET_SHIFT;
            for b in b0..=b1 {
                let empty = if let Some(set) = self.by_bucket.get_mut(&b) {
                    set.remove(&watch);
                    set.is_empty()
                } else {
                    false
                };
                if empty {
                    self.by_bucket.remove(&b);
                }
            }
        }
    }

    /// Appends every slot whose watched range meets any range in `changes` (which must be
    /// sorted and disjoint, as returned by [`joined`]), visiting each matching watched
    /// range at most once (matching the prior linear scan so `out` and `why[2]` are never
    /// inflated by multi-bucket or multi-change duplicates).
    fn slots_meeting(&mut self, changes: &[(u64, u64)], out: &mut Vec<u32>) {
        if !self.bucketed {
            for (watch, at) in &self.by_watch {
                if meets(changes, *watch) {
                    out.extend(at.iter().copied());
                }
            }
            return;
        }
        if changes.is_empty() || self.by_watch.is_empty() {
            return;
        }
        for &watch in &self.large_watches {
            if meets(changes, watch)
                && let Some(at) = self.by_watch.get(&watch)
            {
                out.extend(at.iter().copied());
            }
        }
        if self.by_bucket.is_empty() {
            return;
        }
        // Single-range, single-bucket fast path: `by_bucket[b0]` is a set and
        // is disjoint from `large_watches`, so every matching watch is already
        // visited at most once without touching `seen_watches`.
        if let &[(c_start, c_end)] = changes {
            if c_end <= c_start {
                return;
            }
            let b0 = c_start >> WATCH_BUCKET_SHIFT;
            let b1 = (c_end - 1) >> WATCH_BUCKET_SHIFT;
            if b0 == b1 {
                if let Some(set) = self.by_bucket.get(&b0) {
                    for &watch in set {
                        if watch.0 < c_end
                            && watch.1 > c_start
                            && let Some(at) = self.by_watch.get(&watch)
                        {
                            out.extend(at.iter().copied());
                        }
                    }
                }
                return;
            }
        }
        self.seen_watches.clear();
        for &(c_start, c_end) in changes {
            if c_end <= c_start {
                continue;
            }
            let b0 = c_start >> WATCH_BUCKET_SHIFT;
            let b1 = (c_end - 1) >> WATCH_BUCKET_SHIFT;
            for (_, set) in self.by_bucket.range(b0..=b1) {
                for &watch in set {
                    if watch.0 < c_end
                        && watch.1 > c_start
                        && self.seen_watches.insert(watch)
                        && let Some(at) = self.by_watch.get(&watch)
                    {
                        out.extend(at.iter().copied());
                    }
                }
            }
        }
    }
}
impl<T> Picks<T> {
    fn take(&mut self, slot: u32) -> Option<Picked<T>> {
        let was = self.slots.remove(&slot)?;
        if let Some(entry) = was.entry {
            self.by_entry.remove(&(entry, slot));
        }
        if let Some((shadow, from, to)) = &was.copy {
            let key = std::sync::Arc::as_ptr(shadow) as usize;
            if let Some(span) = self.spans.get_mut(&key) {
                let mut from_removed = false;
                if let Some(n) = span.from.get_mut(from) {
                    *n -= 1;
                    if *n == 0 {
                        span.from.remove(from);
                        from_removed = true;
                    }
                }
                let mut to_removed = false;
                if let Some(n) = span.to.get_mut(to) {
                    *n -= 1;
                    if *n == 0 {
                        span.to.remove(to);
                        to_removed = true;
                    }
                }
                if span.from.is_empty() {
                    self.spans.remove(&key);
                    self.published = None;
                } else {
                    if from_removed && *from == span.min_from {
                        span.min_from = *span.from.keys().next().unwrap();
                        self.published = None;
                    }
                    if to_removed && *to == span.max_to {
                        span.max_to = *span.to.keys().next_back().unwrap();
                        self.published = None;
                    }
                }
                self.views -= 1;
            }
        }
        if let Some(at) = self.by_watch.get_mut(&was.watch) {
            at.remove(&slot);
            if at.is_empty() {
                self.by_watch.remove(&was.watch);
                // The range's last slot: out of the bucket index too.
                self.unindex_watch(was.watch);
            }
        }
        Some(was)
    }

    fn put(&mut self, slot: u32, picked: Picked<T>) {
        if let Some(entry) = picked.entry {
            self.by_entry.insert((entry, slot));
        }
        if let Some((shadow, from, to)) = &picked.copy {
            let key = std::sync::Arc::as_ptr(shadow) as usize;
            if let Some(span) = self.spans.get_mut(&key) {
                *span.from.entry(*from).or_default() += 1;
                *span.to.entry(*to).or_default() += 1;
                if *from < span.min_from {
                    span.min_from = *from;
                    self.published = None;
                }
                if *to > span.max_to {
                    span.max_to = *to;
                    self.published = None;
                }
            } else {
                let mut from_map = std::collections::BTreeMap::new();
                from_map.insert(*from, 1);
                let mut to_map = std::collections::BTreeMap::new();
                to_map.insert(*to, 1);
                self.spans.insert(
                    key,
                    Span { shadow: shadow.clone(), from: from_map, to: to_map, min_from: *from, max_to: *to },
                );
                self.published = None;
            }
            self.views += 1;
        }
        // A range's first slot goes into the bucket index too.
        let at = self.by_watch.entry(picked.watch).or_default();
        let first = at.is_empty();
        at.insert(slot);
        if first {
            self.index_watch(picked.watch);
        }
        self.slots.insert(slot, picked);
    }

    /// Updates `slot` to `now`, skipping all index/span mutations when nothing
    /// changed.
    fn update(&mut self, slot: u32, now: Option<Picked<T>>) {
        match (self.slots.get(&slot), now.as_ref()) {
            (None, None) => return,
            (Some(was), Some(next)) if was.same(next) => return,
            _ => {}
        }
        self.take(slot);
        if let Some(now) = now {
            self.put(slot, now);
        }
    }

    /// Returns the cached snapshot of `(shadow, min_from, max_to)` for every
    /// copy in `spans`, rebuilding only when a span was added, removed, or
    /// changed its outer endpoints.
    fn published_spans(&mut self) -> std::sync::Arc<[(std::sync::Arc<T>, u64, u64)]> {
        let snapshot = self.published.get_or_insert_with(|| {
            let built: Vec<_> =
                self.spans.values().map(|span| (span.shadow.clone(), span.min_from, span.max_to)).collect();
            std::sync::Arc::from(built)
        });
        snapshot.clone()
    }

    /// What a look at a slot no event named found changed, as an index of
    /// [`HEAP_SWEEP_FOUND`]: `before` and `now` what was kept of the slot
    /// and what is, `alive` whether its record names a view now.
    #[cfg(feature = "diagnostics")]
    fn unheard(before: Option<&Picked<T>>, alive: bool, now: Option<&Picked<T>>) -> Option<usize> {
        let had = before.and_then(|p| p.copy.as_ref());
        let has = now.and_then(|p| p.copy.as_ref());
        match (had, has) {
            (_, None) if before.is_some() && !alive => Some(0),
            (Some(_), None) => Some(1),
            (None, Some(_)) => Some(2),
            (Some(a), Some(b)) if !std::sync::Arc::ptr_eq(&a.0, &b.0) => Some(3),
            (Some(a), Some(b)) if (a.1, a.2) != (b.1, b.2) => Some(4),
            _ => None,
        }
    }
}

/// `ranges` in order, those that meet joined.
fn joined(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut write = 0;
    for read in 0..ranges.len() {
        let (start, end) = ranges[read];
        if write > 0 && start <= ranges[write - 1].1 {
            ranges[write - 1].1 = ranges[write - 1].1.max(end);
        } else {
            ranges[write] = (start, end);
            write += 1;
        }
    }
    ranges.truncate(write);
    ranges
}

#[cfg(test)]
mod joined_in_place_tests {
    use super::joined;

    #[test]
    fn joins_overlapping_adjacent_and_nested_ranges_in_place() {
        let mut ranges = Vec::with_capacity(16);
        ranges.extend([
            (20, 30),
            (10, 20),
            (12, 15),
            (35, 40),
            (35, 38),
            (50, 60),
        ]);
        let capacity = ranges.capacity();

        let joined = joined(ranges);

        assert_eq!(joined, [(10, 30), (35, 40), (50, 60)]);
        assert_eq!(joined.capacity(), capacity);
    }

    #[test]
    fn joins_empty_ranges_without_allocating() {
        let ranges = Vec::new();
        let joined = joined(ranges);
        assert!(joined.is_empty());
    }
}

/// Whether one of the ranges of [`joined`] meets `[start, end)`.
fn meets(joined: &[(u64, u64)], (start, end): (u64, u64)) -> bool {
    // The first that ends past `start`: they are apart, so in order by
    // their ends too.
    let k = joined.partition_point(|r| r.1 <= start);
    joined.get(k).is_some_and(|r| r.0 < end)
}
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Marks the last traced draw as not run on the host.
#[cfg(feature = "diagnostics")]
fn dropped(pipeline: usize) {
    crate::pipeline::note_drop(pipeline as This);
    if let Some(last) = FRAME.lock().unwrap_or_else(|e| e.into_inner()).last_mut() {
        last.push_str(" DROPPED");
    }
}

/// Dispatches run on the host so far.
static DISPATCHED: crate::lean::Tally = crate::lean::Tally::new();
/// The AMD-only `CMAC_AMD_COUNTER_SHARDS` shared counter for dispatches (see [`DRAWN_SHARDED`]).
static DISPATCHED_SHARDED: AtomicU64 = AtomicU64::new(0);

/// One dispatch: to the AMD counter shards when that switch is on, else to the lean tally.
#[inline]
fn count_dispatch() {
    if crate::amd_speed::barrier_tally::shards::on() {
        crate::amd_speed::barrier_tally::shards::dispatched(&DISPATCHED_SHARDED);
    } else {
        DISPATCHED.add(1);
    }
}

pub(crate) fn dispatched() -> u64 {
    DISPATCHED.sum().wrapping_add(crate::amd_speed::barrier_tally::shards::read(
        &DISPATCHED_SHARDED,
        crate::amd_speed::barrier_tally::shards::DISPATCHED,
    ))
}

/// The host address of a root constant buffer view: its buffer's host
/// copy, or for a constant buffer not 256-byte aligned there (the console
/// needs 16) a copy in upload memory.
/// shortcut: a root view has no size; constant buffers are taken as 64 KiB
/// (cut at their buffer's end).
///
/// `size`: what the engine's setter stored for the view (0: nothing).
fn root_view(list: &HostList, memo: &mut Memo, address: u64, size: u64) -> Option<u64> {
    // A root view at a null address: a buffer of zeros, what a null view
    // reads, and no copy of the memory from 0 on.
    if crate::shadow::in_null_page(address) {
        return crate::shadow::zeros();
    }
    // 2026-12-15: missing piece storage must not leave the previous
    // root view bound. The ordinary null-view buffer holds a full 64 KiB.
    let Some(shadow) = memo.find_held(address, 1, Asker::RootCbv) else {
        if crate::rev5::bindings() && crate::pieces::holds(address, 1) {
            piece_view_missing(true);
            return crate::shadow::zeros();
        }
        return None;
    };
    let left = shadow.left(address);
    #[cfg(feature = "diagnostics")]
    crate::copystat::ROOT_WINDOW_REACH.note(shadow.window(), size, left);
    let len = left.min(1 << 16);
    let gpu = shadow.gpu(address);
    // Who asks: with the engine's size, it is what the reader may read.
    let ask = if size != 0 { Ask::sized(Who::RootCbv, size) } else { Ask::sizeless(Who::RootCbv) };
    if gpu % 256 == 0 {
        shadow.refresh(list, address, len, ask);
        return Some(gpu);
    }
    // Memory the GPU owns: from its host copy, on the card where the list
    // stands.
    if shadow.owned() {
        shadow.refresh(list, address, len, ask);
        if let Some(gpu) = list.card_constants(&shadow, address, len) {
            crate::host::CARD_CONSTANTS[6].fetch_add(1, Ordering::Relaxed);
            return Some(gpu);
        }
        crate::regions::refused(crate::regions::Refused::Constants, address as usize, len as usize);
    }
    // If the card copy has no room, try a complete owner-checked copy now.
    if crate::rev5::bindings() && crate::pieces::holds(address, len) {
        if let Some((_, gpu)) = checked_piece_constants(list, address, len) {
            return Some(gpu);
        }
        piece_view_missing(true);
        return crate::shadow::zeros();
    }
    let (_, _, gpu, to) = constants_scratch(list, len)?;
    list.defer_fill(to, address as *const u8, len as usize, crate::host::StepFrom::FillRoot);
    Some(gpu)
}

/// The user-data dword `USER_VIEW_BIAS` of the root view at `slot` of
/// `roots`: the bytes it begins past 16 in the host copy `find` gives for
/// its address (`State::root_uav`, `State::root_srv`), or in a block
/// of `blocks` the list handed out (on 16 bytes in title memory and in the
/// list's upload memory alike).
/// shortcut: found again here, not taken from the list's slot.
fn view_bias(
    roots: &[Root],
    blocks: &[UploadBlock],
    slot: u8,
    find: impl FnOnce(u64) -> Option<std::sync::Arc<crate::shadow::Shadow>>,
) -> u32 {
    let Some(&Root::View(address, _)) = roots.get(usize::from(slot)) else {
        return 0;
    };
    if blocks.iter().any(|b| b.start <= address && address - b.start < b.len) {
        return (address & 15) as u32;
    }
    find(address).map_or(0, |s| {
        // SAFETY: a live buffer.
        let base = unsafe { s.buffer.GetGPUVirtualAddress() };
        ((s.gpu(address) - base) & 15) as u32
    })
}

/// Brings a root shader resource view at `address` in `shadow` up to date
/// for a draw: with a `size` from the engine's setter (`crate::rootsize`)
/// that many bytes, copied whole at submission with nothing asked of the
/// guards (`Shadow::refresh_exact`); without one `len` bytes from there,
/// as root views always were. Counted either way (diagnostics).
fn refresh_root_srv(list: &HostList, shadow: &std::sync::Arc<crate::shadow::Shadow>, address: u64, size: u64, len: u64) {
    let left = shadow.left(address);
    if size != 0 {
        let len = size.min(left);
        #[cfg(feature = "diagnostics")]
        {
            crate::rootsize::used(false, address, size, len, left);
            crate::finals::view_bound(address as usize, len as usize);
        }
        shadow.refresh_exact(list, address, len, Ask::sized(Who::RootSrvSized, size));
        return;
    }
    #[cfg(feature = "diagnostics")]
    crate::rootsize::used(false, address, size, len, left);
    shadow.refresh(list, address, len, Ask::sizeless(Who::RootSrv));
}

/// Binds host address `gpu` as the root SRV at `param`, or with none the
/// buffer of zeros (`crate::shadow::zeros`): what a null view reads. False
/// if there is nothing to bind.
fn root_srv_at(sent: &mut Sent, list: &HostList, gpu: Option<u64>, param: u32, compute: bool) -> bool {
    let Some(gpu) = gpu.or_else(crate::shadow::zeros) else {
        return false;
    };
    // SAFETY: an open list; the address is in a buffer the list holds, or
    // in the buffer of zeros, which lives as long as the process.
    unsafe { sent.set(list, compute, param, Arg::Srv, gpu) };
    true
}

/// A kind of root argument a bind sends a host list ([`Sent`]).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Arg {
    Srv = 1,
    Cbv,
    Uav,
    Table,
    Constants,
}

impl Arg {
    /// 2026-12-18. The kind a [`Had`] holds as a number (none for 0, not known).
    fn of(kind: u8) -> Option<Arg> {
        [Arg::Srv, Arg::Cbv, Arg::Uav, Arg::Table, Arg::Constants].into_iter().find(|&a| a as u8 == kind)
    }
}

/// One root parameter's argument as the host list has it.
#[derive(Default)]
struct Had {
    /// 0 while not known, else the [`Arg`].
    kind: u8,
    /// A view's address or a table's handle.
    value: u64,
    /// A block of constants.
    words: Vec<u32>,
}

/// The root arguments the host list has, by bind point (graphics, compute)
/// and root parameter, as the binds sent them under the root signature set
/// there ([`State::host_roots`]): a bind sends an argument only if it is
/// another than the list has. A list keeps its root arguments from draw to
/// draw while the root signature stays, and vkd3d-proton does not compare
/// them: every set marks its parameter dirty, and the next draw sends the
/// driver what is dirty (the constants, the tables' offsets, the root
/// descriptors), equal or not.
///
/// Known from the root signature's set on ([`Sent::begin`]). Whatever else
/// sets root arguments on the list, a pass of the layer's, sets its own
/// root signature for them, after which the next bind sets the pipeline's
/// again (`State::host_compute_lost`, `State::set_again`). A dword written
/// alone into a block of constants leaves the block not known
/// ([`Sent::forget`]).
#[derive(Default)]
struct Sent {
    had: [Vec<Had>; 2],
    /// 2026-12-18, `CMAC_STATIC_RANGES`. By bind point, the parameters, a bit each, whose
    /// data the root signature calls static while set and which the list may have written
    /// since they were sent: each is sent again at its next set, the same argument or not.
    /// Nothing is ever marked with the switch off.
    stale: [u64; 2],
    /// By bind point, the count of the list's writes ([`data_writes`]) `stale` is as of.
    writes: [(u64, u64); 2],
    /// The parameters the bind under way has set or found set.
    visited: u64,
    /// 2026-12-25, `CMAC_CUT_DIAG` (G-K6, a measurement): by bind point, what was sent since it was
    /// last taken ([`Sent::changed`]): `crate::cutdiag::indirect`'s `CONSTANTS`, `VIEWS`, `TABLES`,
    /// `SIGNATURE` bits. A bit or'd in where an argument is sent; nothing else reads it.
    changed: [u8; 2],
}

impl Sent {
    /// A root signature was set at the bind point: none of its arguments is
    /// known.
    fn begin(&mut self, compute: bool) {
        self.changed[usize::from(compute)] |= crate::cutdiag::indirect::SIGNATURE;
        self.had[usize::from(compute)].iter_mut().for_each(|h| h.kind = 0);
        self.stale[usize::from(compute)] = 0;
    }

    /// 2026-12-18, `CMAC_STATIC_RANGES`. The list's writes are at `writes` now: if that is
    /// more than when the bind point was last told, its parameters `statics` are stale.
    fn written(&mut self, compute: bool, writes: (u64, u64), statics: u64) {
        let bp = usize::from(compute);
        if self.writes[bp] != writes {
            self.writes[bp] = writes;
            self.stale[bp] |= statics;
        }
    }

    /// Whether root parameter `param` was stale, which it is no longer; the bind has
    /// visited it.
    fn stale_taken(&mut self, compute: bool, param: u32) -> bool {
        let bit = 1u64.checked_shl(param).unwrap_or(0);
        self.visited |= bit;
        let stale = &mut self.stale[usize::from(compute)];
        let was = *stale & bit != 0;
        *stale &= !bit;
        was
    }

    /// 2026-12-18, `CMAC_STATIC_RANGES`. Sends again the arguments this bind set before a
    /// write a later stage of it recorded.
    ///
    /// # Safety
    /// As [`Sent::set`]'s, for every argument the bind set.
    unsafe fn again(&mut self, list: &HostList, compute: bool) {
        let bp = usize::from(compute);
        let mut pending = self.visited & self.stale[bp];
        while pending != 0 {
            let param = pending.trailing_zeros();
            pending &= pending - 1;
            let had = self.had[bp].get(param as usize).and_then(|h| Some((Arg::of(h.kind)?, h.value)));
            if let Some((kind, value)) = had
                && kind != Arg::Constants
            {
                // SAFETY: the caller's.
                unsafe { self.set(list, compute, param, kind, value) };
            }
        }
    }

    /// 2026-12-25, `CMAC_CUT_DIAG`: what was sent at the bind point since the last ask (bits of
    /// `crate::cutdiag::indirect`), taken.
    fn changed(&mut self, compute: bool) -> u8 {
        std::mem::take(&mut self.changed[usize::from(compute)])
    }

    /// 2026-12-26, the AMD speed plan's p08-s2 (`CMAC_AMD_W0_COUNTERS`, counts only): the constants
    /// the list has at `param` as last sent, if known.
    fn previous(&self, compute: bool, param: u32) -> Option<&[u32]> {
        let had = self.had[usize::from(compute)].get(param as usize)?;
        (had.kind == Arg::Constants as u8).then_some(had.words.as_slice())
    }

    fn forget(&mut self, compute: bool, param: u32) {
        if let Some(h) = self.had[usize::from(compute)].get_mut(param as usize) {
            h.kind = 0;
        }
    }

    fn at(&mut self, compute: bool, param: u32) -> &mut Had {
        let had = &mut self.had[usize::from(compute)];
        if had.len() <= param as usize {
            had.resize_with(param as usize + 1, Had::default);
        }
        &mut had[param as usize]
    }

    /// Sets the view at address `value`, or the table at handle `value`, at
    /// root parameter `param`, unless the list has it there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; the address is
    /// in memory that lives until the list has run, the handle in the bound
    /// heap.
    unsafe fn set(&mut self, list: &HostList, compute: bool, param: u32, kind: Arg, value: u64) {
        use crate::tablefill::{N, add};
        let table = kind == Arg::Table;
        // (2026-12-18, `CMAC_STATIC_RANGES`: one whose static data may have been written is sent again.)
        let stale = self.stale_taken(compute, param);
        let had = self.at(compute, param);
        if !stale && (had.kind, had.value) == (kind as u8, value) {
            add(if table { N::RootTablesSame } else { N::RootViewsSame }, 1);
            return;
        }
        (had.kind, had.value) = (kind as u8, value);
        add(if table { N::RootTables } else { N::RootViews }, 1);
        self.changed[usize::from(compute)] |= if table { crate::cutdiag::indirect::TABLES } else { crate::cutdiag::indirect::VIEWS };
        let l = &list.list;
        // SAFETY: the caller's.
        unsafe {
            match (kind, compute) {
                (Arg::Srv, false) => l.SetGraphicsRootShaderResourceView(param, value),
                (Arg::Srv, true) => l.SetComputeRootShaderResourceView(param, value),
                (Arg::Cbv, false) => l.SetGraphicsRootConstantBufferView(param, value),
                (Arg::Cbv, true) => l.SetComputeRootConstantBufferView(param, value),
                (Arg::Uav, false) => l.SetGraphicsRootUnorderedAccessView(param, value),
                (Arg::Uav, true) => l.SetComputeRootUnorderedAccessView(param, value),
                (Arg::Table, false) => l.SetGraphicsRootDescriptorTable(param, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value }),
                (Arg::Table, true) => l.SetComputeRootDescriptorTable(param, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value }),
                (Arg::Constants, _) => unreachable!("constants use Sent::constants"),
            }
        }
    }

    /// Update the same per-list state used by begin and forget, returning
    /// the word range the caller must write at this bind point.
    fn update_constants(&mut self, compute: bool, param: u32, values: &[u32]) -> std::ops::Range<usize> {
        let had = self.at(compute, param);
        let previous = (had.kind == Arg::Constants as u8).then_some(had.words.as_slice());
        let range = constant_span(previous, values);
        if range.is_empty() {
            return range;
        }
        had.kind = Arg::Constants as u8;
        let changed = &values[range.clone()];
        if had.words.len() == values.len() {
            had.words[range.clone()].copy_from_slice(changed);
        } else {
            had.words.clear();
            had.words.extend_from_slice(values);
        }
        range
    }

    /// Sets the constants `values`, the whole of root parameter `param`,
    /// unless the list has them there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; `values` covers
    /// the parameter.
    unsafe fn constants(&mut self, list: &HostList, compute: bool, param: u32, values: &[u32]) {
        use crate::tablefill::{N, add};
        let range = self.update_constants(compute, param, values);
        if range.is_empty() {
            add(N::RootConstantsSame, 1);
            return;
        }
        let changed = &values[range.clone()];
        add(N::RootConstants, 1);
        self.changed[usize::from(compute)] |= crate::cutdiag::indirect::CONSTANTS;
        let (l, count, offset) = (&list.list, changed.len() as u32, range.start as u32);
        // SAFETY: the caller covers the parameter. Words outside the span are
        // already set on this list for this signature and bind point.
        unsafe {
            if compute {
                l.SetComputeRoot32BitConstants(param, count, changed.as_ptr().cast(), offset);
            } else {
                l.SetGraphicsRoot32BitConstants(param, count, changed.as_ptr().cast(), offset);
            }
        }
    }
}

// D3D12 preserves untouched root constants. Keep one call even when
// unchanged words separate the first and last changed word.
fn constant_span(old: Option<&[u32]>, new: &[u32]) -> std::ops::Range<usize> {
    let Some(old) = old.filter(|v| v.len() == new.len()) else {
        return 0..new.len();
    };
    if old == new {
        return 0..0;
    }
    let first = old.iter().zip(new).position(|(a, b)| a != b).unwrap();
    let tail = old[first + 1..]
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    first..new.len() - tail
}
/// 2026-12-18, `CMAC_STATIC_RANGES`.
static DATA_WRITES: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

/// Something that may write buffer memory is recorded into `list` ([`DATA_WRITES`]).
pub(crate) fn data_written(list: &HostList) {
    // (`CMAC_CLAMP_HOIST` keeps a count of its own.)
    crate::indirect::hoist::wrote(list);
    if crate::pipeline::host::static_ranges() {
        DATA_WRITES[(list.id() % 64) as usize].fetch_add(1, Ordering::Relaxed);
    }
}

/// The list's number and its count of writes ([`DATA_WRITES`]): what [`Sent::written`] compares.
fn data_writes(list: &HostList) -> (u64, u64) {
    let id = list.id();
    (id, DATA_WRITES[(id % 64) as usize].load(Ordering::Relaxed))
}

#[cfg(test)]
mod static_data_tests {
    use super::Sent;

    #[test]
    fn a_static_argument_is_sent_again_after_a_write_and_only_then() {
        let mut sent = Sent::default();
        sent.written(false, (7, 0), 0b101);
        assert!(sent.stale_taken(false, 0) && sent.stale_taken(false, 2));
        // Nothing written since: none is stale, a static one or another.
        sent.written(false, (7, 0), 0b101);
        assert!(!sent.stale_taken(false, 0) && !sent.stale_taken(false, 1) && !sent.stale_taken(false, 2));
        // A write: the static ones, once each; the other bind point's are its own.
        sent.written(false, (7, 1), 0b101);
        assert!(!sent.stale_taken(true, 0));
        assert!(sent.stale_taken(false, 0) && !sent.stale_taken(false, 0));
        assert!(!sent.stale_taken(false, 1));
        assert_eq!(sent.visited & 0b111, 0b111);
        // A root signature set anew: all are sent then anyway.
        sent.begin(false);
        assert!(!sent.stale_taken(false, 2));
        // A parameter with no bit is never stale.
        sent.written(false, (8, 0), u64::MAX);
        assert!(!sent.stale_taken(false, 64));
    }
}

#[cfg(test)]
mod names_the_same_tests {
    use super::{OWED, names_the_same, sized_for};
    use crate::tablefill::{CBV, CLASS_SHIFT, SRV, UAV};

    fn entry(k: u32, class: u32) -> u32 {
        k | class << CLASS_SHIFT
    }

    #[test]
    fn the_same_entries_with_a_record_each_carry() {
        let now = [entry(0, SRV), entry(1, SRV), entry(4, UAV), entry(7, CBV)];
        // (The list before keeps its entries' other bits: they are not the shape.)
        let before =
            [entry(0, SRV) | OWED, entry(1, SRV), entry(4, UAV) | 1 << 30, entry(7, CBV)];
        assert!(names_the_same(&now, &before, 4));
        assert!(names_the_same(&[], &[], 0));
    }

    #[test]
    fn another_index_class_or_length_does_not_carry() {
        let now = [entry(0, SRV), entry(1, SRV)];
        assert!(!names_the_same(&now, &[entry(0, SRV), entry(2, SRV)], 2));
        assert!(!names_the_same(&now, &[entry(0, SRV), entry(1, UAV)], 2));
        assert!(!names_the_same(&now, &[entry(0, SRV)], 2));
    }

    /// Issue 3844: seven entries and seven before them, with six records,
    /// was built from the list before and wrote a seventh record.
    #[test]
    fn a_list_before_short_of_records_does_not_carry() {
        let now: Vec<u32> = (0..7).map(|k| entry(k, SRV)).collect();
        assert!(!names_the_same(&now, &now, 6));
        assert!(!names_the_same(&now, &now, 8));
        assert!(names_the_same(&now, &now, 7));
    }

    /// The words and the places are read and written by an entry's index
    /// in the same build: a list before whose sizes are not a whole build's
    /// for the table does not carry either.
    #[test]
    fn words_or_places_of_another_size_do_not_carry() {
        assert!(sized_for(7, 7, 7));
        assert!(sized_for(0, 1, 1));
        assert!(!sized_for(7, 6, 6));
        assert!(!sized_for(7, 8, 8));
        assert!(!sized_for(7, 7, 6));
        assert!(!sized_for(0, 0, 0));
    }

    /// 2026-12-22, as the tests of another port's `carry_after_streaming`: once a change
    /// of host copies was told, a list hands on a staged view's word only while the
    /// record still gives that very slot, and of its own only what stands.
    #[test]
    fn past_a_change_a_staged_word_carries_only_while_its_record_gives_it() {
        use super::{Own, carries_past_change};
        use crate::descriptor::stage;
        let range = (0xFFFF_8000_7EED_0000, 0xFFFF_8000_7EED_0040);
        let record = stage::indexed_test_record(0x3F_E5EE, 10, range);
        // Its entry gives slot 10: that word is handed on, with a packed
        // shift or without.
        assert!(carries_past_change(Own::None, &record, 10));
        assert!(carries_past_change(Own::None, &record, 10 | 2 << 28));
        // Not the word of another slot, nor a word for bytes that are no
        // view's record.
        assert!(!carries_past_change(Own::None, &record, 11));
        assert!(!carries_past_change(Own::None, &[0; 4], 10));
        // Not the slot a record carries of a set that ended. (No device
        // here, and with none no set's slot answers: this shows the asking,
        // not an owner cleared.)
        let (set, framed) = stage::framed_test_record((0x12_3456_0000, 0x12_3456_0040));
        drop(set);
        assert!(!carries_past_change(Own::None, &framed, 1));
        // The list's own: a place stands, and a refused view's null slot is
        // kept for the asking; a view in a single slot is made again.
        assert!(carries_past_change(Own::Place, &record, cmac_shader::emit::CONSTANTS_IN_HEAP | 3));
        assert!(carries_past_change(Own::Refused, &record, 77));
        assert!(!carries_past_change(Own::View, &record, 10));
        // The change meets the view: its entry answers no more, and the
        // word is found again.
        let moved = stage::moved();
        stage::changed(range.0, range.1);
        assert!(stage::moved() > moved);
        assert!(!carries_past_change(Own::None, &record, 10));
    }
}

#[cfg(test)]
mod constant_span_tests {
    use super::{State, constant_span};

    #[test]
    fn root_changes_and_list_reset_invalidate_cached_words() {
        let mut state = State::default();
        let a = [1, 2, 3, 4];
        let b = [1, 9, 3, 4];
        // Stand in only for the D3D12 call. Use the real signature cache,
        // invalidation operations and range selection on both bind points.
        state.bind_root_if_changed(false, 1, || {});
        state.bind_root_if_changed(true, 1, || {});
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
        assert_eq!(state.sent.update_constants(false, 1, &a), 0..4);
        assert_eq!(state.sent.update_constants(true, 0, &a), 0..4);
        state.bind_root_if_changed(false, 1, || panic!("same signature rebound"));
        assert_eq!(state.sent.update_constants(false, 0, &b), 1..2);
        assert_eq!(state.sent.update_constants(false, 0, &b), 0..0);

        // An isolated word write invalidates just its parameter.
        state.sent.forget(false, 0);
        assert_eq!(state.sent.update_constants(false, 0, &b), 0..4);
        assert_eq!(state.sent.update_constants(false, 1, &a), 0..0);

        // A graphics signature change leaves the compute arguments intact.
        state.bind_root_if_changed(false, 2, || {});
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
        assert_eq!(state.sent.update_constants(false, 1, &a), 0..4);
        assert_eq!(state.sent.update_constants(true, 0, &b), 1..2);
        state.host_compute_lost();
        state.bind_root_if_changed(true, 1, || {});
        assert_eq!(state.sent.update_constants(true, 0, &b), 0..4);
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..0);

        // Reset and reuse the same list, signatures and values.
        state.reset(std::ptr::null());
        state.bind_root_if_changed(false, 2, || {});
        state.bind_root_if_changed(true, 1, || {});
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
        assert_eq!(state.sent.update_constants(true, 0, &b), 0..4);
    }

    #[test]
    fn root_invalidation_and_constant_span() {
        let a = [1, 2, 3, 4, 5, 6];
        let b = [1, 7, 3, 8, 5, 6];
        assert_eq!(constant_span(None, &a), 0..6);
        assert_eq!(constant_span(Some(&a[..3]), &a), 0..6);
        assert_eq!(constant_span(Some(&a), &a), 0..0);
        assert_eq!(constant_span(Some(&a), &b), 1..4);
    }

    #[test]
    fn changing_constants_reconstruct_every_word() {
        let mut seed = 23u64;
        for len in 1..=64 {
            let mut old = vec![0; len];
            for i in 0..500 {
                let mut new = old.clone();
                for _ in 0..i % 9 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    new[(seed >> 32) as usize % len] = seed as u32;
                }
                let r = constant_span((i % 13 != 0).then_some(old.as_slice()), &new);
                if i % 13 == 0 {
                    assert_eq!(r, 0..len);
                }
                old[r.clone()].copy_from_slice(&new[r]);
                assert_eq!(old, new);
            }
        }
    }
}

macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

// 2026-12-17: a stage's promoted constant views at a bind. Declared here, below `once!`, which
// it uses.
pub(crate) mod promoted;
pub(crate) use promoted::PROMOTED_ROWS_WORDS;
// 2026-12-22: compute programs' inline table views.
mod inline_bind;
// 2026-12-23: the self-tuning shaders' exactness check, its outputs and halves (B3; `crate::tune::check`).
mod check;
/// np-n1risk risk-8: every pass injected into a title list, and what it restores (tests).
#[cfg(test)]
mod injected;
pub(crate) use check::CheckAsk;

/// The scratch (or vertex-range) size `rects * factor * stride`, refusing
/// overflow instead of wrapping: a wrapped size would hand the GPU a tiny
/// buffer for a huge draw.
fn rects_scratch_len(rects: u64, factor: u64, stride: u64) -> Option<u64> {
    rects.checked_mul(factor)?.checked_mul(stride)
}

/// Whether a list can be built from the list before it ([`State::stand`]):
/// the layout, read now, names the same entries in the same order (each
/// its index and class), and the list before holds a record for each. The
/// last is the list's own invariant, and a list that breaks it is built
/// whole: a build from it would read and write records it does not have.
fn names_the_same(entries: &[u32], before: &[u32], records: usize) -> bool {
    const SHAPE: u32 = crate::tablefill::INDEX | 3 << crate::tablefill::CLASS_SHIFT;
    entries.len() == before.len()
        && records == entries.len()
        && entries.iter().zip(before).all(|(e, old)| (e ^ old) & SHAPE == 0)
}

/// Whether the words of the list before, and the places of their entries,
/// are sized as a whole build sizes them for a table of `count` slots (a
/// word and a place for each slot, one of each for an empty table). A build
/// from the list before reads and writes both by an entry's index, so a
/// list whose sizes are others is built whole, as one short of records is.
fn sized_for(count: u32, words: usize, at: usize) -> bool {
    words == count.max(1) as usize && at == words
}

/// Whether a build from the list before ([`State::stand`]) may hand on that list's word
/// `word` for the record whose 32 bytes are `record`, an entry that is `own`, once a
/// change of host copies was told since the list's words were taken
/// (`crate::descriptor::stage::seq`).
///
/// `stage::moved` does not tell it all. A set of views of per-frame memory
/// that ended is no longer among the sets a change looks through, and a view
/// kept by address that was let go as idle is in no index: a change that
/// meets such a view's memory after that moves no count but `seq`, and the
/// word would go on naming the view of the copy before. So a staged view's
/// slot is handed on only while the record still gives that very slot with
/// no lookup (`stage::quick`). A slot no owner answers for any more, a view
/// found by the record's words alone and the null slot are found again, as a
/// whole build finds them.
///
/// Of the list's own: the place of bytes or of constants in the fed heap stands for the
/// run. A view made in a single slot is of the copy before: another is made. A single
/// slot with the null view of a view whose staging was refused shows no copy: the build
/// asks for that view again either way, and keeps the slot if it is refused again.
#[inline]
fn carries_past_change(own: Own, record: &[u64; 4], word: u32) -> bool {
    match own {
        // (A word of bytes' place is no slot: where two entries name one
        // index, the word there may be the other's.)
        Own::None => crate::descriptor::staged_record_in(record)
            .and_then(|r| crate::descriptor::stage::quick(&r))
            .is_some_and(|q| word & cmac_shader::emit::BYTES_IN_HEAP == 0 && q.index == table_word_slot(word)),
        Own::Place | Own::Refused => true,
        Own::View => false,
    }
}

/// Whether the vertex range `[first, first + count)` fits a buffer of `size`
/// bytes at `stride` bytes per vertex. The sum is taken in u64: added in u32,
/// `first + count` wraps, and a wrapped range would hand the GPU a tiny
/// vertex span for a huge draw.
fn vertices_fit(first: u32, count: u32, stride: u64, size: u64) -> bool {
    let last = u64::from(first) + u64::from(count);
    match last.checked_mul(stride) {
        Some(len) => len <= size,
        None => false,
    }
}

// Reuse up to eight common constant arrays in this state only. The next partial write
// must see zeroes in all unwritten positions, including across list resets.
type ConstantPool = Vec<Vec<u32>>;

fn park_constants(spare: &mut ConstantPool, root: Root) {
    if let Root::Constants(mut words) = root
        && spare.len() < 8 && (1..=64).contains(&words.capacity())
    {
        words.clear();
        spare.push(words);
    }
}

fn set(roots: &mut Vec<Root>, spare: &mut ConstantPool, slot: u32, root: Root) {
    let slot = slot as usize;
    if roots.len() <= slot {
        roots.resize(slot + 1, Root::None);
    }
    let old = std::mem::replace(&mut roots[slot], root);
    if matches!(old, Root::Constants(_)) && crate::rev5::bindings() {
        park_constants(spare, old);
    }
}

// 2026-12-15. Inline-to-pooled promotion keeps previous writes, including
// holes. A partial overwrite of an existing long array never shortens it.
fn update_constants(roots: &mut Vec<Root>, spare: &mut ConstantPool, slot: u32,
                    offset: usize, values: &[u32], inline: bool) {
    let i = slot as usize;
    let end = offset + values.len();
    if !matches!(roots.get(i), Some(Root::Constants(_))) {
        if inline && end <= 4 {
            match roots.get_mut(i) {
                Some(Root::Four(full)) => full[offset..end].copy_from_slice(values),
                Some(Root::Inline(n, short)) if end <= 3 => {
                    short[offset..end].copy_from_slice(values);
                    *n = (*n).max(end as u8);
                }
                _ if end == 4 => {
                    let mut full = [0; 4];
                    if let Some(Root::Inline(n, short)) = roots.get(i) {
                        full[..usize::from(*n)].copy_from_slice(&short[..usize::from(*n)]);
                    }
                    full[offset..end].copy_from_slice(values);
                    set(roots, spare, slot, Root::Four(full));
                }
                _ => {
                    let mut short = [0; 3];
                    short[offset..end].copy_from_slice(values);
                    set(roots, spare, slot, Root::Inline(end as u8, short));
                }
            }
            return;
        }
        let mut words = spare.pop().unwrap_or_default();
        match roots.get(i) {
            Some(Root::Inline(n, old)) => words.extend_from_slice(&old[..usize::from(*n)]),
            Some(Root::Four(old)) => words.extend_from_slice(old),
            _ => {}
        }
        set(roots, spare, slot, Root::Constants(words));
    }
    if let Root::Constants(words) = &mut roots[i] {
        if words.len() < end { words.resize(end, 0); }
        words[offset..end].copy_from_slice(values);
    }
}

#[test]
fn inline_roots_match_pooled_writes_and_keep_the_slot_size() {
    assert_eq!(std::mem::size_of::<Root>(), 24);
    for first in 0..=6 {
        for offset in 0..=6 {
            for len in 0..=6 {
                let mut roots = vec![Root::Table(42)];
                let mut spare = vec![Vec::with_capacity(16)];
                let mut expected = Vec::new();
                for (pos, src) in [(0, &[17; 6][..first]), (offset, &[31; 6][..len]), (1, &[19][..])] {
                    let end = pos + src.len();
                    expected.resize(expected.len().max(end), 0);
                    expected[pos..end].copy_from_slice(src);
                    update_constants(&mut roots, &mut spare, 0, pos, src, true);
                    let actual: &[u32] = match &roots[0] {
                        Root::Inline(n, a) => &a[..usize::from(*n)],
                        Root::Four(a) => a,
                        Root::Constants(a) => a,
                        _ => panic!("missing constants"),
                    };
                    assert_eq!(actual, expected);
                    assert_eq!(spare.len(), usize::from(expected.len() <= 4));
                }
            }
        }
    }
}

#[test]
fn recycled_constants_have_zero_gaps_and_bounded_capacity() {
    let mut spare = ConstantPool::new();
    for _ in 0..15 {
        park_constants(&mut spare, Root::Constants(vec![0xbeef; 12]));
    }
    assert_eq!(spare.len(), 8);
    let mut words = spare.pop().unwrap();
    words.resize(8, 0);
    words[7] = 9;
    assert_eq!(words, [0, 0, 0, 0, 0, 0, 0, 9]);
    park_constants(&mut spare, Root::Constants(vec![1; 65]));
    assert_eq!(spare.len(), 7);
}

impl State {
    fn bind_root_if_changed(&mut self, compute: bool, root: usize, set: impl FnOnce()) {
        if self.host_roots[usize::from(compute)] != root {
            set();
            self.host_roots[usize::from(compute)] = root;
            self.sent.begin(compute);
        }
    }

    /// The bind's heap rule: when the title's heaps are not the list's, `set` sets them, and both
    /// root signatures are forgotten (a heap change drops them and their arguments). (np-n1risk
    /// risk-8: named so `injected`'s tests run the same rule.)
    fn bind_heaps_if_changed(&mut self, set: impl FnOnce(&[usize; 2])) {
        if self.host_heaps != self.heaps {
            set(&self.heaps);
            self.host_heaps = self.heaps;
            self.host_roots = [0; 2];
        }
    }

    pub(crate) fn reset(&mut self, pipeline: This) {
        if !std::mem::take(&mut self.recycled_clean) {
            self.clear();
        }
        self.pipeline = pipeline as usize;
    }

    /// Marks this draw state dirty so the next [`Self::reset`] runs a full
    /// [`Self::clear`] instead of skipping it.
    #[inline]
    pub(crate) fn mark_used(&mut self) {
        self.recycled_clean = false;
    }

    /// Clears this state for `SPARE_STATES` reuse and marks it clean so an
    /// untouched [`Self::reset`] avoids a duplicate [`Self::clear`].
    pub(crate) fn clear_for_recycle(&mut self) {
        self.clear();
        self.recycled_clean = true;
    }

    /// What dropping it and taking `State::default()` did, keeping the
    /// containers' capacity (`crate::host::Reuse`): the dynamic slots given
    /// back first, as [`Drop`] does, then each field in the order of its
    /// declaration, the order they were dropped in (what the slots showed,
    /// `held`, the state's place in the order of lists and the root slots'
    /// copies, goes after the slots).
    pub(crate) fn clear(&mut self) {
        use crate::host::Reuse;
        self.give_back_kept();
        let State {
            hud_radar_group,
            gi_bind,
            clamp_run,
            staged_memo,
            transient,
            bundles,
            pipeline,
            heaps,
            graphics,
            compute,
            spare,
            vertex,
            vertex_end,
            index,
            targets,
            depth,
            targets_key,
            depth_state,
            targets_noted,
            topology,
            topology_set,
            target_handles,
            depth_handle,
            targets_set,
            target_views,
            depth_view,
            viewports,
            scissors,
            hud_scissors,
            blend,
            stencil,
            depth_bounds,
            quad_mask,
            quad_classed,
            quad_hidden,
            quad_bits,
            #[cfg(feature = "diagnostics")]
            quad_unused,
            #[cfg(feature = "diagnostics")]
            views,
            host_pipeline,
            host_roots,
            sent: _,
            host_heaps,
            heap_tables,
            dynamic,
            held,
            live,
            seen,
            root_uav_slots,
            table_slots,
            persistent,
            built_pool,
            lent,
            stand_snap: _,
            singles,
            list_views,
            byte_views,
            own_tables,
            heap_pass_owed,
            tables_gone,
            upload_blocks,
            part,
            scratch,
            memo,
            input_vertex,
            host_vertex,
            input_index,
            input_copies,
            // (Say nothing without the two notes above.)
            input_stamps: _,
            // (Counts only.)
            stage_last: _,
            promoted_kept,
            promoted_bundles,
            host_views,
            // (Names nothing of the list's: void once `promoted_kept` is cleared below.)
            replay: _,
            // (Given back above.)
            kept_binds: _,
            recycled_clean,
            inherited,
            cut_prev,
            window_drawn,
            w0,
            same_targets,
            clamp_ahead,
        } = self;
        for &(heap, first, n) in dynamic.iter() {
            crate::descriptor::release_dynamic(heap, first, n);
        }
        *hud_radar_group = 0;
        // 2026-12-17. Do not retain dispatch evidence across command lists.
        *gi_bind = None;
        *clamp_run = None;
        // 2026-12-17. Keep the allocation across reuse, discard the slots.
        if let Some(memo) = staged_memo {
            memo.invalidate();
        }
        // 2026-12-17. Release trial vectors when the list is recycled (the
        // compact slab is kept, its lists forgotten, 2026-12-20).
        transient.clear();
        bundles.0.clear();
        *pipeline = 0;
        *heaps = [0; 2];
        if crate::rev5::bindings() {
            for root in graphics.drain(..).chain(compute.drain(..)) {
                park_constants(spare, root);
            }
        }
        graphics.reuse();
        compute.reuse();
        vertex[..std::mem::take(vertex_end)].fill(VertexView::default());
        *index = IndexView::default();
        targets.reuse();
        *depth = 0;
        *targets_key = 0;
        *depth_state = 0;
        *targets_noted = None;
        *topology = 0;
        *topology_set = false;
        target_handles.reuse();
        *depth_handle = 0;
        *targets_set = false;
        target_views.reuse();
        *depth_view = None;
        viewports.reuse();
        scissors.reuse();
        hud_scissors.reuse();
        *blend = None;
        *stencil = None;
        *depth_bounds = None;
        *quad_mask = None;
        *quad_classed = None;
        *quad_hidden = false;
        *quad_bits = 0;
        #[cfg(feature = "diagnostics")]
        {
            *quad_unused = false;
        }
        #[cfg(feature = "diagnostics")]
        views.reuse();
        *host_pipeline = 0;
        *host_roots = [0; 2];
        *host_heaps = [0; 2];
        *heap_tables = [(0, [0; 2], 0); 2];
        dynamic.reuse();
        held.reuse();
        live.end();
        seen.clear();
        root_uav_slots.reuse();
        // (Kept with bounded vectors' room: a list reset forgets them.)
        table_slots.iter_mut().flatten().for_each(SlotTable::forget);
        for (_, mut b) in persistent.drain() {
            b.reuse();
            if built_pool.len() < BUILT_POOL_MOST {
                built_pool.push(b);
            }
        }
        persistent.reuse();
        if let Some(b) = lent.as_mut() {
            b.reuse();
        }
        singles.0 = 0;
        singles.1.reuse();
        list_views.reuse();
        byte_views.reuse();
        own_tables.clear();
        *heap_pass_owed = 0;
        *tables_gone = false;
        upload_blocks.reuse();
        *part = 0;
        scratch.clear();
        memo.clear();
        *input_vertex = None;
        host_vertex.list = None;
        *input_index = None;
        input_copies.reuse();
        promoted_kept.clear();
        promoted_bundles.clear();
        host_views.clear();
        *recycled_clean = false;
        *inherited = 0;
        *cut_prev = Default::default();
        *window_drawn = None;
        *w0 = Default::default();
        same_targets.clear();
        clamp_ahead.clear();
    }

    /// The list handed `[at, at + len)` out to the title (`list.rs`,
    /// `allocate_upload`).
    pub(crate) fn upload_block(&mut self, at: u64, len: u64) {
        if len > 0 {
            self.upload_blocks.push(UploadBlock { start: at, len, copy: None });
        }
    }

    /// Whether `address` lies in a block the list handed out.
    fn in_upload_block(&self, address: u64) -> bool {
        self.upload_blocks.iter().any(|b| b.start <= address && address - b.start < b.len)
    }

    /// For a root view at `address` inside a block the list handed out:
    /// the buffer of `list`'s upload memory that holds the block's bytes,
    /// the offset of `address` there, its host GPU address and the bytes
    /// of the block from there on. The bytes are filled when the list is
    /// submitted, once per block and host list.
    fn upload_view(&mut self, list: &HostList, address: u64) -> Option<(ID3D12Resource, u64, u64, u64)> {
        let block = self.upload_blocks.iter_mut().find(|b| b.start <= address && address - b.start < b.len)?;
        if block.copy.is_none() {
            let (buffer, offset, gpu, to) = constants_scratch(list, block.len)?;
            list.defer_fill(to, block.start as *const u8, block.len as usize, crate::host::StepFrom::FillUpload);
            block.copy = Some((buffer.to_owned(), offset, gpu));
        }
        let (buffer, offset, gpu) = block.copy.as_ref()?;
        let into = address - block.start;
        #[cfg(feature = "diagnostics")]
        {
            UPLOAD_VIEWS[0].fetch_add(1, Ordering::Relaxed);
            UPLOAD_VIEWS[1].fetch_add(block.len - into, Ordering::Relaxed);
        }
        Some((buffer.clone(), offset + into, gpu + into, block.len - into))
    }

    /// The title's topology; console-only ones become host lists (see
    /// [`crate::primitive`]).
    fn cache_topology(&mut self, topology: u32) -> bool {
        if self.topology_set && self.topology == topology {
            return false;
        }
        self.topology = topology;
        self.topology_set = true;
        true
    }

    pub(crate) fn set_topology(&mut self, list: &HostList, topology: u32) {
        if self.cache_topology(topology) {
            emit_topology(list, topology);
        }
    }

    pub(crate) fn set_pipeline(&mut self, pipeline: This) {
        self.pipeline = pipeline as usize;
        // A pipeline set puts its own sample mask back on the four pixels of
        // the quad.
        #[cfg(feature = "diagnostics")]
        if std::mem::take(&mut self.quad_unused) {
            quad_count(QuadN::ResetUnused, 1);
        }
        self.quad_mask = None;
        self.quad_classed = None;
    }

    /// The title's quad sample mask (slot 142, vt+0x470): sixteen bits of
    /// sample enables for each pixel of a 2 x 2 quad, from the low bits up the
    /// pixels at (x even, y even), (x odd, y even), (x even, y odd) and (x odd,
    /// y odd) of the window. In place of the pipeline's sample mask until the
    /// next pipeline set. (The order of the four is inferred from the
    /// hardware's layout of these masks, not read in code.)
    pub(crate) fn set_quad_mask(&mut self, mask: u64) {
        self.quad_mask = Some(mask);
        self.quad_classed = None;
        #[cfg(feature = "diagnostics")]
        {
            quad_count(QuadN::Set, 1);
            if mask != u64::MAX {
                quad_count(QuadN::SetOther, 1);
                self.quad_unused = true;
            }
            quad_value_seen(mask);
        }
    }

    /// What the quad sample mask does to a draw with `p`.
    fn quad_class(&mut self, p: &HostPipeline) -> Quad {
        let Some(mask) = self.quad_mask else {
            return Quad::Whole;
        };
        // The mask and the pipeline's samples and sample mask say it all: kept
        // until the title sets either.
        let key = std::ptr::from_ref(p) as usize;
        if let Some((k, class)) = self.quad_classed
            && k == key
        {
            return class;
        }
        let class = Self::quad_class_of(mask, p);
        self.quad_classed = Some((key, class));
        class
    }

    fn quad_class_of(mask: u64, p: &HostPipeline) -> Quad {
        // Only the target's samples count: bit 0 alone for one sample.
        let all = if p.samples >= 16 { 0xffff } else { (1u32 << p.samples) - 1 };
        let fields = [0, 1, 2, 3].map(|i| (mask >> (16 * i)) as u32 & all);
        if fields.iter().all(|&f| f == p.sample_mask & all) {
            return Quad::Whole;
        }
        let pixels = fields.iter().enumerate().fold(0, |b, (i, &f)| b | u32::from(f != 0) << i);
        Quad::Pixels(pixels, fields.iter().any(|&f| f != 0 && f != all))
    }

    /// Asks for the bound pipeline's quad mask variant: the variant, and where it stands for
    /// this draw. One made just after the ask is still pending to the draw that goes without
    /// it.
    fn ask_quad_variant<'p>(&self) -> (Option<&'p HostPipeline>, QuadVariant) {
        let this = self.pipeline as This;
        match crate::pipeline::quad_pipeline(this) {
            Some(v) => (Some(v), QuadVariant::Ready),
            None => match crate::pipeline::host::quad_variant(this) {
                QuadVariant::Unavailable => (None, QuadVariant::Unavailable),
                QuadVariant::Pending | QuadVariant::Ready => (None, QuadVariant::Pending),
            },
        }
    }

    /// The scissor rectangles the host list must be given before a draw whose pixels are to be
    /// hidden, or not: as many empty ones as the title set, or the title's again after a
    /// hidden draw. None if it has the right ones. The draw is recorded for what its first
    /// stage stores. A title that set no rectangles has none to put back: nothing is hidden.
    fn quad_scissors(&mut self, hidden: bool) -> Option<&[RECT]> {
        static EMPTY: [RECT; 16] = [RECT { left: 0, top: 0, right: 0, bottom: 0 }; 16];
        let hidden = hidden && !self.scissors.is_empty();
        if self.quad_hidden == hidden {
            return None;
        }
        self.quad_hidden = hidden;
        Some(if hidden { &EMPTY[..self.scissors.len().min(EMPTY.len())] } else { &self.scissors })
    }

    /// Whether a draw with resolved pipeline `p` has a quad sample mask that
    /// enables no pixel (or one, while the variant that leaves out the others is
    /// being made: [`hidden_while_pending`]) and a first stage that stores nothing (skipped without
    /// recording, dropping, or notifying occlusion queries).
    fn is_masked_out(&mut self, p: &HostPipeline) -> bool {
        if self.quad_mask.is_none() {
            return false;
        }
        let class = self.quad_class(p);
        let out = (matches!(class, Quad::Pixels(0, _)) || hidden_while_pending(class, || self.ask_quad_variant().1))
            && !p.stages.first().is_some_and(|s| s.translated().stores || s.translated().stores_images);
        #[cfg(feature = "diagnostics")]
        if out {
            quad_count(QuadN::Skipped, 1);
            self.quad_used();
        }
        out
    }

    /// Warm fast-path check for [`State::is_masked_out`] without blocking or
    /// queuing a cold pipeline. When `self.pipeline` is still cold, `prepare_for`
    /// and `execute_indirect` re-check `is_masked_out(p)` right after
    /// `host_pipeline` resolves it so masked-out draws never leak into
    /// `quad_pipeline` or draw whole pixels.
    fn masked_out(&mut self) -> bool {
        if self.quad_mask.is_none() {
            return false;
        }
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
            return false;
        };
        self.is_masked_out(p)
    }

    /// The host pipeline a draw with `p`, the bound pipeline's, runs with:
    /// its quad mask variant (`crate::pipeline::quad_pipeline`) when the quad
    /// sample mask leaves out pixels of the quad, with their bits for its
    /// pixel stage; `p` itself otherwise, and while the variant is being made
    /// or when it cannot be (drawn whole, as without the mask). And whether the
    /// draw's pixels are to be hidden ([`hidden_while_pending`]).
    fn quad_pipeline<'p>(&mut self, p: &'p HostPipeline) -> (&'p HostPipeline, bool) {
        #[cfg(feature = "diagnostics")]
        if self.quad_mask.is_some() {
            self.quad_used();
        }
        let class = self.quad_class(p);
        let Quad::Pixels(pixels, _partial) = class else {
            return (p, false);
        };
        // (2026-12-25, `CMAC_CUT_DIAG`, a measurement for G-P7-I2: by pixel program, how it is drawn.)
        let cut = crate::cutdiag::on().then(|| {
            let program = p.stages.last().and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()).unwrap_or(0);
            move |how: crate::cutdiag::quads::Drawn| crate::cutdiag::quads::drawn(program, pixels.count_ones(), how)
        });
        #[cfg(feature = "diagnostics")]
        {
            quad_count(QuadN::Pixels0 as usize + pixels.count_ones() as usize, 1);
            if _partial {
                quad_count(QuadN::Partial, 1);
            }
        }
        match self.ask_quad_variant() {
            // (the same geometry stage, or none, as the draw was checked for)
            (Some(v), _) if v.rects == p.rects && v.mesh == p.mesh => {
                #[cfg(feature = "diagnostics")]
                quad_count(QuadN::Variant, 1);
                if let Some(cut) = cut {
                    cut(crate::cutdiag::quads::Drawn::Variant);
                }
                self.quad_bits = pixels;
                (v, false)
            }
            (_, variant) => {
                let hidden = hidden_while_pending(class, || variant);
                #[cfg(feature = "diagnostics")]
                quad_count(if hidden { QuadN::Skipped } else { QuadN::Whole }, 1);
                if let Some(cut) = cut {
                    cut(if hidden { crate::cutdiag::quads::Drawn::Hidden } else { crate::cutdiag::quads::Drawn::Whole });
                }
                (p, hidden)
            }
        }
    }

    /// Diagnostics: a draw used the quad sample mask set last.
    #[cfg(feature = "diagnostics")]
    fn quad_used(&mut self) {
        if std::mem::take(&mut self.quad_unused) {
            quad_count(QuadN::UsedSets, 1);
        }
    }

    pub(crate) fn set_heaps(&mut self, heaps: &[This]) {
        self.heaps = [0; 2];
        self.heap_tables = Default::default();
        for &h in heaps {
            if !h.is_null() {
                let samplers = crate::descriptor::heap(h).samplers();
                self.heaps[usize::from(samplers)] = h as usize;
            }
        }
    }

    fn roots(&mut self, compute: bool) -> (&mut Vec<Root>, &mut ConstantPool) {
        let roots = if compute { &mut self.compute } else { &mut self.graphics };
        (roots, &mut self.spare)
    }

    /// The title binds the view table at `handle` at root parameter `slot`:
    /// the slot takes what describes it (`crate::tablefill`). A table the
    /// thread has just filled is a new table with that fill's layout,
    /// whatever the slot had. With no fill before it, the address the slot
    /// had last is the table it had (the title binds a table again with no
    /// fill only within the list it filled it in) and nothing changes;
    /// another address is a persistent table's or nothing described it,
    /// and a slot nothing described asks again at its next bind (the
    /// persistent tables are read once the title has made them).
    pub(crate) fn set_table(&mut self, compute: bool, slot: u32, handle: u64) {
        self.set_table_noted(compute, slot, handle, crate::tablefill::noted(handle));
    }

    /// [`Self::set_table`] with the fill noted taken already (`crate::tablefill::noted`,
    /// on the thread that filled it: a list written down is translated on another,
    /// `crate::list::thin`).
    pub(crate) fn set_table_noted(&mut self, compute: bool, slot: u32, handle: u64, noted: Option<u64>) {
        self.set_table_told(compute, slot, handle, noted, None);
    }

    /// [`Self::set_table_noted`] with what the thread that filled the table told of it
    /// (`crate::tabletold`): the count its slots stand under, the table's size, a line an entry.
    pub(crate) fn set_table_told(
        &mut self,
        compute: bool,
        slot: u32,
        handle: u64,
        noted: Option<u64>,
        told: Option<(u64, u32, &[crate::tabletold::Line])>,
    ) {
        let slots = &mut self.table_slots[usize::from(compute)];
        let s = slot as usize;
        if slots.len() <= s {
            slots.resize_with(s + 1, SlotTable::default);
        }
        let at = &mut slots[s];
        if let Some(layout) = noted {
            // (Whether the list of the fill before stands: a build from it.)
            at.built.prior = at.built.made;
            (at.table, at.described, at.built.made) = (handle, Described::Transient(layout), false);
            at.built.told.clear();
            if let Some((moved, count, lines)) = told {
                at.built.told.extend_from_slice(lines);
                at.built.told_under = (moved, count);
            }
        } else if at.table != handle || at.described == Described::None {
            (at.table, at.described, at.built.made) = (handle, crate::tablefill::unfilled(handle), false);
        }
        let (roots, spare) = self.roots(compute);
        set(roots, spare, slot, Root::Table(handle));
    }

    pub(crate) fn set_view(&mut self, compute: bool, slot: u32, address: u64, size: u64) {
        let (roots, spare) = self.roots(compute);
        set(roots, spare, slot, Root::View(address, size));
    }

    pub(crate) fn set_constants(&mut self, compute: bool, slot: u32, values: &[u32], offset: u32) {
        // 2026-12-15. Keep the larger pooled path when the trial is off.
        let (roots, spare) = self.roots(compute);
        update_constants(roots, spare, slot, offset as usize, values, crate::rev8::overlap());
    }

    pub(crate) fn set_vertex_buffers(&mut self, start: u32, views: &[VertexView]) {
        self.input_vertex = None;
        for (i, v) in views.iter().enumerate() {
            if let Some(slot) = self.vertex.get_mut(start as usize + i) {
                *slot = *v;
                self.vertex_end = self.vertex_end.max(start as usize + i + 1);
            }
        }
    }

    pub(crate) fn clear_vertex_buffers(&mut self, start: u32, count: u32) {
        self.input_vertex = None;
        for slot in self.vertex.iter_mut().skip(start as usize).take(count as usize) {
            *slot = VertexView::default();
        }
    }

    pub(crate) fn set_index_buffer(&mut self, view: Option<&IndexView>) {
        self.input_index = None;
        self.index = view.copied().unwrap_or_default();
    }

    /// Render targets and depth, set on the host list at once.
    pub(crate) fn set_targets(&mut self, list: &HostList, handles: &[u64], depth: u64) {
        if crate::host::host().is_none() {
            return;
        }
        self.target_handles.clear();
        self.target_handles.extend_from_slice(handles);
        self.depth_handle = depth;
        self.targets_set = true;
        self.target_views.clear();
        for &h in handles {
            match crate::descriptor::rtv_record(h) {
                Some(record) => self.target_views.push(record),
                None => once!(
                    handle = format_args!("{h:#x}"),
                    "render target: no recorded view"
                ),
            }
        }
        self.depth_view = crate::descriptor::dsv_record(depth);
        if self.depth_view.is_some_and(|record| crate::resource::depth_and_unordered(record.resource)) {
            crate::resource::DEPTH_UNORDERED[1].fetch_add(1, Ordering::Relaxed);
        }
        // (2026-12-26, p08-s2, `CMAC_AMD_W0_COUNTERS` on an AMD card: identical re-sets, on the full
        // view descriptions.)
        if crate::amd_speed::w0::on() {
            self.w0.targets(handles, depth, &self.target_views, self.depth_view.as_ref());
        }
        self.targets_viewed(list);
        // Mud-Vision's fill (AMD only, off by default): a G-buffer-shaped set (two or more targets and depth).
        if crate::gdfg::mudvision::on()
            && crate::gdfg::mudvision::config().fill
            && self.targets.len() >= 2
            && self.depth != 0
        {
            let set: Vec<This> = self.targets.iter().map(|&t| t as This).collect();
            crate::gdfg::mudvision::inputs::gbuffer_targets(&set);
        }
    }

    /// The targets the title set last, set on `list`: host views of the
    /// views its handles named then.
    fn targets_viewed(&mut self, list: &HostList) {
        let Some(host) = crate::host::host() else {
            return;
        };
        #[cfg(feature = "diagnostics")]
        CELLS_READ.with(|c| c.set((0, 0, 0)));
        self.targets_noted = None;
        self.targets.clear();
        let mut rtvs = std::mem::take(&mut self.scratch.rtvs);
        rtvs.clear();
        // Ray Reconstruction's G-buffer watch: only while it is asked.
        let collect_rr = crate::rr::gbuffer::active(self.target_handles.len(), self.depth_view.is_some());
        let mut gb_slots: Vec<(usize, u32)> = Vec::new();
        // (2026-12-26, p08-s4, `CMAC_AMD_SKIP_SAME_TARGETS` on an AMD card: the words of this set,
        // to leave it out when the host list has them already. Off: one atomic load.)
        let same_on = crate::amd_speed::draw_indirect::same_targets::SWITCH.on();
        if same_on {
            self.same_targets.begin(list.id());
        }
        for record in &self.target_views {
            let host_texture = crate::resource::host_resource(record.resource);
            if same_on {
                self.same_targets.target(record, host_texture.map_or(0, |t| t.as_raw() as usize));
            }
            let Some(texture) = host_texture else {
                if collect_rr {
                    gb_slots.push((0, 0));
                }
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
                    rtvs.push(host.rtv(rtvs.len() as u32, None, Some(&desc)));
                }
                continue;
            };
            let desc = record.desc();
            if collect_rr {
                gb_slots.push((record.resource as usize, desc.as_ref().map_or(0, |d| d.Format.0 as u32)));
            }
            self.targets.push(record.resource as usize);
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            rtvs.push(host.rtv(rtvs.len() as u32, Some(texture), desc.as_ref()));
        }
        self.depth = 0;
        self.depth_state = DEPTH_WRITE;
        let mut gb_depth_fmt = 0u32;
        let dsv = self.depth_view.and_then(|record| {
            let texture = crate::resource::host_resource(record.resource)?;
            self.depth = record.resource as usize;
            let dd = record.depth_desc();
            gb_depth_fmt = dd.as_ref().map_or(0, |d| d.Format.0 as u32);
            self.depth_state = depth_state(texture, dd.as_ref());
            // (2026-12-25, `CMAC_CUT_DIAG`: a depth texture with a twin bound, L-K6.)
            crate::cutdiag::twins::depth_used(texture.as_raw() as usize, self.depth_state == DEPTH_WRITE, false);
            // (L-K6 (a), `CMAC_AMD_TWIN_CLEAN`: any depth bind, read-only or not, makes a stencil
            // twin of it dirty.)
            list.twin_bound(texture.as_raw() as usize);
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            Some(host.dsv(texture, dd.as_ref()))
        });
        if collect_rr {
            // Missing records and unrepresentable null views shift the host slots:
            // still shown to a probe, never used as a mapped pass.
            let complete = rtvs.len() == self.target_handles.len();
            crate::rr::gbuffer::bound(&gb_slots, self.depth, gb_depth_fmt, complete);
        }
        // (`CMAC_RT_STATE_LOG`, a measurement: targets of the post and water phases.)
        if crate::rtstate::on() {
            for &t in self.targets.iter().chain((self.depth != 0).then_some(&self.depth)) {
                crate::rtstate::target(t as This);
            }
        }
        self.targets_key = self.targets.iter().fold(self.depth as u64, |key, &t| key.rotate_left(17) ^ t as u64) << 2 | 2;
        // (p08-s4: the host list has every view of this set already, so the call is left out; the
        // state above is as for a set made.)
        let leave_out = same_on && {
            let depth = self.depth_view.as_ref().map(|r| {
                (r, crate::resource::host_resource(r.resource).map_or(0, |t| t.as_raw() as usize))
            });
            self.same_targets.depth(rtvs.len(), depth);
            self.same_targets.decide()
        };
        if !leave_out {
            // SAFETY: an open list; the views were just made. (State alone:
            // `crate::rec`.)
            unsafe {
                list.list.quiet().OMSetRenderTargets(
                    rtvs.len() as u32,
                    (!rtvs.is_empty()).then_some(rtvs.as_ptr()),
                    false,
                    dsv.as_ref().map(std::ptr::from_ref),
                )
            };
        }
        self.scratch.rtvs = rtvs;
    }

    /// The bound targets for a zone's name (`crate::cardzones`): the size
    /// of the first one's texture (the depth texture's with none), and how
    /// many there are.
    fn targets_name(&self) -> std::borrow::Cow<'static, str> {
        let first = self.targets.first().copied().or((self.depth != 0).then_some(self.depth));
        let Some(texture) = first.and_then(|t| crate::resource::host_resource(t as crate::object::This)) else {
            return "draws, no target".into();
        };
        // SAFETY: a live host texture.
        let desc = unsafe { texture.GetDesc() };
        let depth = if self.depth != 0 { " and depth" } else { "" };
        match self.targets.len() {
            0 => format!("draws {}x{}, depth only", desc.Width, desc.Height).into(),
            1 => format!("draws {}x{}, 1 target{depth}", desc.Width, desc.Height).into(),
            n => format!("draws {}x{}, {n} targets{depth}", desc.Width, desc.Height).into(),
        }
    }

    /// Viewports, scissors, the blend factor and the stencil reference: set
    /// on the host list at once, and kept for [`State::replay`].
    fn cache_viewports(&mut self, viewports: &[D3D12_VIEWPORT]) -> bool {
        if !self.viewports.is_empty() && viewports_eq(&self.viewports, viewports) {
            return false;
        }
        self.viewports.clear();
        self.viewports.extend_from_slice(viewports);
        true
    }

    pub(crate) fn set_viewports(&mut self, list: &HostList, viewports: &[D3D12_VIEWPORT]) {
        if self.cache_viewports(viewports) {
            crate::draw::viewports(list, viewports);
        }
    }

    fn cache_scissors(&mut self, rects: &[RECT]) -> bool {
        // (Not after a hidden draw: the host list has empty ones, `State::quad_scissors`.)
        if !std::mem::take(&mut self.quad_hidden) && !self.scissors.is_empty() && rects_eq(&self.scissors, rects) {
            return false;
        }
        self.scissors.clear();
        self.scissors.extend_from_slice(rects);
        true
    }

    pub(crate) fn set_scissors(&mut self, list: &HostList, rects: &[RECT]) {
        if self.cache_scissors(rects) {
            crate::draw::scissors(list, rects);
        }
    }

    fn cache_blend_factor(&mut self, factor: Option<&[f32; 4]>) -> bool {
        if let (Some(prev), Some(next)) = (self.blend, factor)
            && f32_array_eq(&prev, next)
        {
            return false;
        }
        self.blend = factor.copied();
        true
    }

    pub(crate) fn set_blend_factor(&mut self, list: &HostList, factor: Option<&[f32; 4]>) {
        if self.cache_blend_factor(factor) {
            crate::draw::blend_factor(list, factor);
        }
    }

    fn cache_stencil_ref(&mut self, reference: u32) -> bool {
        if self.stencil == Some(reference) {
            return false;
        }
        self.stencil = Some(reference);
        true
    }

    pub(crate) fn set_stencil_ref(&mut self, list: &HostList, reference: u32) {
        if self.cache_stencil_ref(reference) {
            crate::draw::stencil_ref(list, reference);
        }
    }

    fn cache_depth_bounds(&mut self, min: f32, max: f32) -> bool {
        if let Some(prev) = self.depth_bounds
            && f32_array_eq(&prev, &[min, max])
        {
            return false;
        }
        self.depth_bounds = Some([min, max]);
        true
    }

    pub(crate) fn set_depth_bounds(&mut self, list: &HostList, min: f32, max: f32) {
        if self.cache_depth_bounds(min, max) {
            crate::draw::depth_bounds(list, min, max);
        }
    }

    /// A pass of ours recorded inside the dispatch's preparing (the indirect clamp, its check,
    /// p12-g2's count) set its own compute root signature and pipeline: the bind that follows
    /// sets the title's again, and with the signature every compute root argument
    /// (`Sent::begin`). The clamp run stays: it is what the shared clamp is. (np-n1risk risk-8:
    /// named so `injected`'s tests run the same code.)
    fn own_compute_set(&mut self) {
        self.host_pipeline = 0;
        self.host_roots[1] = 0;
    }

    /// Work of the layer's recorded on the host list set its own compute root signature and
    /// pipeline (`crate::rt`): the next dispatch sets the title's again.
    pub(crate) fn host_compute_lost(&mut self) {
        self.clamp_run = None;
        // (Waste hunt 4, `CMAC_AMD_CLAMP_AHEAD`: work of ours may write buffers, as a title bind
        // that stores. Off: one load.)
        self.clamp_ahead.ours();
        self.host_pipeline = 0;
        self.host_roots[1] = 0;
    }

    /// `list` is a new host list that continues the title's list (it was
    /// cut at a wait for a memory value, `crate::list::cut`): a new host
    /// list has nothing set, so what the title set so far is set again.
    /// The pipeline, the root signatures and the heaps are set by the next
    /// draw or dispatch (`bind`, which is told here that the host list has
    /// none); root arguments, vertex and index buffers are set by every
    /// draw anyway. The dynamic descriptor slots and the lists that name
    /// them stay: the parts before the cut have not run yet, and they are
    /// given back when the title's list has run or is reset.
    pub(crate) fn replay(&mut self, list: &HostList) {
        self.mark_used();
        crate::cardzones::own(list, crate::cardzones::START);
        self.part += 1;
        for block in &mut self.upload_blocks {
            block.copy = None;
        }
        self.set_again(list);
    }

    /// Something not of ours recorded into `list` and left it in a state of
    /// its own (NGX, `crate::dlss`): as for a new list ([`Self::replay`]),
    /// the next draw or dispatch sets the heaps, root signatures and
    /// pipeline, and the fixed-function state the title set is set again.
    pub(crate) fn after_foreign(&mut self, list: &HostList) {
        self.set_again(list);
    }

    fn set_again(&mut self, list: &HostList) {
        self.forget_binds();
        if list.compute() {
            // A compute list has no state of the draws, and takes no call that sets one.
            return;
        }
        if self.targets_set {
            self.targets_viewed(list);
        } else {
            // The title set none: none of ours stays set (the depth target
            // of the pass that draws a twin into its depth plane).
            // SAFETY: an open list.
            unsafe { list.list.quiet().OMSetRenderTargets(0, None, false, None) };
            // (p08-s2's count: a target set of ours; nothing while `CMAC_AMD_W0_COUNTERS` is off.)
            crate::amd_speed::draw_indirect::own_targets_set();
        }
        if self.topology_set {
            emit_topology(list, self.topology);
        }
        if !self.viewports.is_empty() {
            crate::draw::viewports(list, &self.viewports);
        }
        if !self.scissors.is_empty() {
            crate::draw::scissors(list, &self.scissors);
        }
        if let Some(factor) = self.blend {
            crate::draw::blend_factor(list, Some(&factor));
        }
        if let Some(reference) = self.stencil {
            crate::draw::stencil_ref(list, reference);
        }
        if let Some([min, max]) = self.depth_bounds {
            crate::draw::depth_bounds(list, min, max);
        }
    }

    /// [`Self::set_again`]'s first half: nothing the host list has set is known any more, so the
    /// next bind sets the heaps, both root signatures (and with them every root argument) and the
    /// pipeline, and the next draw its vertex and index buffers. (np-n1risk risk-8: named so
    /// `injected`'s tests run the same code.)
    fn forget_binds(&mut self) {
        self.clamp_run = None;
        // (Waste hunt 4, `CMAC_AMD_CLAMP_AHEAD`: work not of the title's may write buffers, as a
        // title bind that stores. Off: one load.)
        self.clamp_ahead.ours();
        self.host_pipeline = 0;
        self.host_roots = [0; 2];
        self.host_heaps = [0; 2];
        self.input_vertex = None;
        self.input_index = None;
        self.host_vertex.list = None;
        // (The title's scissor rectangles are set below.)
        self.quad_hidden = false;
        // (p08-s4: the host list has other targets or none, so the set below is always made.)
        self.same_targets.forget();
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
                        "descriptor table: outside the bound heaps, read as 0"
                    );
                    0
                }
            },
            // 2026-12-15. Inline holes and absent words both read zero.
            (Some(Root::Four(c)), RootType::Constants) => c.get(dword as usize).copied().unwrap_or(0),
            (Some(Root::Inline(_, c)), RootType::Constants) => c.get(dword as usize).copied().unwrap_or(0),
            (Some(Root::Constants(c)), RootType::Constants) => {
                c.get(dword as usize).copied().unwrap_or(0)
            }
            // The host's own ([`Self::host_word`]): no root argument.
            (_, RootType::Other(_)) => 0,
            _ => {
                once!(
                    slot,
                    ?root,
                    "root argument: a shader reads one the title did not set, it reads 0"
                );
                0
            }
        }
    }

    /// The user data of `stage` for a bind, entry by entry of its program's list. (A word of an
    /// entry that is written with others of its kind stays as it is.)
    #[inline]
    fn user_words(&mut self, stage: &crate::pipeline::host::Stage, asked: &UserAsk, values: &mut [u32]) {
        for u in &stage.translated().host.user_data {
            if let Some(word) = self.user_word(u, asked) {
                values[u.index as usize] = word;
            }
        }
    }

    /// The word a bind writes for the entry `u` of a program's user data; None for one that is
    /// written with the others of its kind.
    #[inline]
    fn user_word(&mut self, u: &cmac_shader::emit::UserData, asked: &UserAsk) -> Option<u32> {
        let compute = asked.compute;
        if u.root == RootType::Other(cmac_shader::emit::USER_PROMOTED_SHIFTS) {
            return Some(asked.shifts);
        }
        if u.root == RootType::Other(cmac_shader::emit::USER_PROMOTED_ROWS) {
            return Some(asked.rows.get(u.dword as usize).copied().unwrap_or(0));
        }
        // 2026-12-16. Only the opted-in translated shader
        // asks for a table word. An unknown binding selects
        // its original GPU read, including indirect dispatches.
        if u.root == RootType::Other(cmac_shader::emit::USER_TABLE_WORD) {
            let word = if asked.listed { gi::forwarded(self, compute, asked.made, u.slot, u.dword) } else { None };
            return Some(word.unwrap_or(u32::MAX));
        }
        if u.root == RootType::Other(cmac_shader::emit::USER_VIEW_BIAS) {
            let roots = if compute { &self.compute } else { &self.graphics };
            return Some(view_bias(roots, &self.upload_blocks, u.slot, |a| self.memo.find(a, 1, Asker::ViewBias)));
        }
        // (An inline form's views: written together, `State::inline_words`, 2026-12-22.)
        if crate::pipeline::inline_v2::tagged(u.root) {
            return None;
        }
        if let RootType::Other(kind) = u.root {
            return Some(self.host_word(compute, kind, u.slot, u.dword, asked.memory));
        }
        let listed = asked.made.iter().find(|m| m.0 == u.slot && u.root == RootType::Table);
        Some(match listed {
            Some(&(_, offset)) => offset,
            None => self.user_value(compute, u.slot, u.root, u.dword),
        })
    }

    /// The user data of `stage` for a bind, as its block lays it out (`crate::nativebind`,
    /// 2026-12-28): the same words as [`State::user_words`] writes.
    fn laid_words(&mut self, stage: &crate::pipeline::host::Stage, words: &[crate::nativebind::Word], asked: &UserAsk, values: &mut [u32]) {
        use crate::nativebind::Word;
        let compute = asked.compute;
        for &word in words {
            match word {
                Word::Constants { slot, count, at, from } => {
                    let out = &mut values[usize::from(at)..][..usize::from(count)];
                    let bound: &[u32] = match self.roots_ref(compute).get(usize::from(slot)) {
                        Some(Root::Constants(c)) => c,
                        Some(Root::Four(c)) => c,
                        Some(Root::Inline(_, c)) => c,
                        // (Not set by the title, or as something else: said once, read as 0.)
                        _ => {
                            for (k, out) in out.iter_mut().enumerate() {
                                *out = self.user_value(compute, slot, RootType::Constants, u32::from(from) + k as u32);
                            }
                            continue;
                        }
                    };
                    let bound = bound.get(usize::from(from)..).unwrap_or_default();
                    let have = bound.len().min(out.len());
                    out[..have].copy_from_slice(&bound[..have]);
                    out[have..].fill(0);
                }
                Word::Table { slot, at } => {
                    values[usize::from(at)] = match asked.made.iter().find(|m| m.0 == slot) {
                        Some(&(_, offset)) => offset,
                        None => self.user_value(compute, slot, RootType::Table, 0),
                    };
                }
                Word::Shifts { at } => values[usize::from(at)] = asked.shifts,
                Word::Rows { at, word } => values[usize::from(at)] = asked.rows.get(usize::from(word)).copied().unwrap_or(0),
                Word::Other { entry } => {
                    let u = &stage.translated().host.user_data[usize::from(entry)];
                    if let Some(word) = self.user_word(u, asked) {
                        values[u.index as usize] = word;
                    }
                }
            }
        }
    }

    /// The title address of the ray-tracing structure the view at dword `dword` of the
    /// descriptor table of root parameter `slot` names (`crate::bvh::structure_view`).
    fn structure_view_address(&self, compute: bool, slot: u8, dword: u32) -> Option<u64> {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
            return None;
        };
        crate::descriptor::view(table + u64::from(dword) * 4).as_ref().and_then(crate::bvh::structure_view)
    }

    /// A user-data dword the host computes for a translated shader
    /// (`cmac_shader::emit::USER_MEMORY_BASE`, `USER_VIEW_ADDRESS`).
    fn host_word(
        &self,
        compute: bool,
        kind: u32,
        slot: u8,
        dword: u32,
        memory: Option<&crate::memory::Ready>,
    ) -> u32 {
        use cmac_shader::emit::{
            USER_GROUP_BASE, USER_MEMORY_BASE, USER_QUAD_MASK, USER_VIEW_ADDRESS, USER_VIEW_BIAS,
            USER_ZERO,
        };
        // Set between the parts of a large dispatch (`group_base`).
        // 2026-12-16. Diagnostic reads outside a final table bind
        // cannot prove residency. Report the fallback marker.
        if kind == cmac_shader::emit::USER_TABLE_WORD {
            return u32::MAX;
        }
        if kind == USER_GROUP_BASE {
            return 0;
        }
        // Added to the row of every other user-data read (`USER_ZERO`).
        if kind == USER_ZERO {
            return 0;
        }
        // The pixels of the quad the draw enables ([`State::quad_pipeline`]).
        if kind == USER_QUAD_MASK {
            return self.quad_bits;
        }
        if kind == USER_MEMORY_BASE {
            return memory.map_or(0, |m| m.base);
        }
        if kind == USER_VIEW_BIAS {
            // ([`view_bias`]; a bind takes it with the list's memo,
            // `State::bind`.)
            return view_bias(self.roots_ref(compute), &self.upload_blocks, slot, |a| {
                crate::descriptor::host::find_in_list(a, 1)
            });
        }
        if kind.wrapping_sub(cmac_shader::emit::sites::USER_RTAS) < u32::from(cmac_shader::emit::sites::RTAS_VIEWS) {
            // The host structure view a ray query traces (`bind` binds it); the shader
            // does not read the dword.
            return 0;
        }
        if kind != USER_VIEW_ADDRESS && kind != USER_VIEW_ADDRESS + 1 {
            once!(kind, "host value: a shader reads one this build does not know, it reads 0");
            return 0;
        }
        // The title address of the buffer view at that dword of the table,
        // or of the ray-tracing structure a view names (the passes that walk
        // structures read the view's address dwords as numbers).
        let view = match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
            _ => None,
        };
        let address = view
            .as_ref()
            .and_then(|view| {
                crate::descriptor::host::buffer_range(view)
                    .map(|range| range.0)
                    .or_else(|| crate::bvh::structure_view(view))
            })
            .unwrap_or(0);
        if address == 0 {
            once!(slot, dword, view = ?view, "buffer view address: a shader takes it of a view that is not there, it reads 0");
        }
        if kind == USER_VIEW_ADDRESS {
            address as u32
        } else {
            (address >> 32) as u32
        }
    }

    /// For a shader that reads title memory by address
    /// ([`crate::memory`]): its directory, fault notes and view slots,
    /// with the pages of the root views the list has set made ready.
    fn memory_ready(
        &mut self,
        list: &HostList,
        compute: bool,
        writes: bool,
    ) -> Option<crate::memory::Ready> {
        let heap = match self.heaps[0] {
            0 => None,
            h => crate::descriptor::heap(h as This).host(),
        }?;
        let mut addresses = std::mem::take(&mut self.scratch.addresses);
        let mut constants = std::mem::take(&mut self.scratch.constants);
        addresses.clear();
        constants.clear();
        for root in self.roots_ref(compute) {
            match root {
                Root::View(address, _) => addresses.push(*address),
                Root::Constants(values) => constants.extend_from_slice(values),
                // 2026-12-15. Publish only the logical length, as for a vector.
                Root::Four(values) => constants.extend_from_slice(values),
                Root::Inline(n, values) => constants.extend_from_slice(&values[..usize::from(*n)]),
                _ => {}
            }
        }
        let ready = crate::memory::ready(list, heap, &addresses, &constants, writes);
        self.scratch.addresses = addresses;
        self.scratch.constants = constants;
        ready
    }

    /// Remember the two colour textures bound by the hair resolve.
    fn note_hair_tables(&self) {
        if let Some(&Root::Table(first)) = self.compute.first() {
            crate::hairtables::note_with(|| {
                crate::hairtables::VIEWS_AT.map(|at| {
                    let handle = first.checked_add(at)?;
                    self.heap_of(handle)?;
                    crate::descriptor::view(handle)
                })
            });
        }
    }

    /// Ray Reconstruction's two hooks, at a compute dispatch whose pipeline was bound:
    /// the camera from one pass's constants and the specular hit distance texture from
    /// another's table (`crate::rr`).
    ///
    /// The pipeline's three flags are asked first: all false for every
    /// pipeline but the three passes', so every other dispatch pays one load
    /// and a branch, Ray Reconstruction on or off. No draw comes here.
    #[inline]
    fn observe_rr_dispatch(&self, list: &HostList, p: &HostPipeline) {
        if !p.rr.any() || !crate::rr::ready() {
            return;
        }
        self.note_rr_dispatch(list, p.rr);
    }

    /// Ray Reconstruction's hook behind the title's dispatch of `p`: the water's surface
    /// and depth its ray prepass read are kept for the guides. One flag for every other
    /// pipeline.
    #[inline]
    fn keep_rr_water(&mut self, list: &HostList, p: &HostPipeline) {
        if p.rr.water
            && crate::rr::wants_water()
            && let Some(bound) = self.rr_water_bound()
            && crate::rr::water::keep(list, bound)
        {
            self.after_foreign(list);
        }
    }

    /// The two textures, where the table has them whole: no view of other
    /// memory, of a level but the first or of another plane.
    fn rr_water_bound(&self) -> Option<crate::rr::water::Bound> {
        const TEXTURE2D: u32 = 4;
        let read = |(slot, at): (u8, u32)| match self.table_view(true, slot, at)? {
            View::Shader(r, None) => Some(r),
            View::Shader(r, Some(d)) if d[1] == TEXTURE2D && d[4] == 0 && d[6] == 0 => Some(r),
            _ => None,
        };
        let bound = read(crate::rr::WATER_SURFACE_AT)
            .zip(read(crate::rr::WATER_DEPTH_AT))
            .map(|(surface, depth)| crate::rr::water::Bound { surface, depth });
        if bound.is_none() {
            once!("Ray Reconstruction: a view's water is left out of the guides: its table names no whole textures");
        }
        bound
    }

    /// [`Self::observe_rr_dispatch`] for one of the three passes with Ray
    /// Reconstruction ready: once or twice a frame.
    #[inline(never)]
    fn note_rr_dispatch(&self, list: &HostList, roles: crate::rr::Roles) {
        if roles.view {
            let (slot, at) = crate::rr::VIEW_AT;
            let words = self.probe_view_words(true, slot, at, 0, crate::rr::VIEW_WORDS);
            if !words.is_empty() {
                crate::rr::note_view(&words);
            }
            // The same pass reads the reflections' hit distance, filtered: copied in
            // front of it.
            let (slot, at) = crate::rr::hit::SIZE_AT;
            let size = match self.probe_view_words(true, slot, at, 0, 2)[..] {
                [width, height] => Some([width, height].map(f32::from_bits)),
                _ => None,
            };
            let (slot, at) = crate::rr::hit::TEXTURE_AT;
            crate::rr::hit::snapshot(list, self.resolve_table_resource(true, slot, at), size);
        }
        // The film on wet surfaces, for the reflection test's pick alone
        // (`crate::rr::wet`; 2026-12-22).
        if roles.wet && crate::rr::wants_wet() {
            let (slot, at) = crate::rr::wet::FILM_AT;
            crate::rr::wet::snapshot(list, self.resolve_table_resource(true, slot, at));
        }
        if roles.hit_distance {
            let (slot, at) = crate::rr::HIT_AT;
            if let Some(resource) = self.resolve_table_resource(true, slot, at) {
                crate::rr::note_hit_distance(resource);
            }
        }
    }

    /// The record the root table at `slot` holds `table_offset_dwords` in:
    /// none where the slot has no table, or the handle is in no bound heap
    /// (as [`Self::note_hair_tables`] asks, so no record is read past one).
    fn table_view(&self, compute: bool, slot: u8, table_offset_dwords: u32) -> Option<View> {
        let &Root::Table(table) = self.roots_ref(compute).get(usize::from(slot))? else {
            return None;
        };
        let handle = table.checked_add(u64::from(table_offset_dwords) * 4)?;
        self.heap_of(handle)?;
        crate::descriptor::view(handle)
    }

    /// `count` words, from `byte_offset`, of the buffer a root table names: all of them,
    /// or none where there is no such buffer, it is shorter, or its memory cannot be
    /// read.
    fn probe_view_words(&self, compute: bool, slot: u8, table_offset_dwords: u32, byte_offset: u64, count: usize) -> Vec<u32> {
        let Some(view) = self.table_view(compute, slot, table_offset_dwords) else {
            return Vec::new();
        };
        let want = (count * 4) as u64;
        let Some(addr) = Self::buffer_holding(&view, byte_offset, want) else {
            return Vec::new();
        };
        let mut bytes = vec![0u8; count * 4];
        // (Memory the card has taken over holds no words here, and asking for
        // them is said as an error each time.)
        let words_at = addr.checked_add(byte_offset).filter(|&at| !crate::regions::touches_taken(at as usize, bytes.len()));
        if !words_at.is_some_and(|at| crate::host::read_into(at as *const u8, &mut bytes)) {
            return Vec::new();
        }
        bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    }

    /// Where the buffer `view` shows starts, if `want` bytes from
    /// `byte_offset` are within it ([`Self::probe_view_words`]).
    fn buffer_holding(view: &View, byte_offset: u64, want: u64) -> Option<u64> {
        let end = byte_offset.checked_add(want)?;
        match view {
            View::Constant(addr, size) => (end <= u64::from(*size)).then_some(*addr),
            View::Placed(_, resource, desc) => {
                const BUFFER: u32 = 1;
                let size = u64::from(resource[4]) | (u64::from(resource[5]) << 32);
                (resource[0] == BUFFER && end <= size).then(|| u64::from(desc[10]) | (u64::from(desc[11]) << 32))
            }
            _ => match crate::descriptor::host::buffer_range(view) {
                Some((addr, size)) if end <= size => Some(addr),
                _ => None,
            },
        }
    }

    /// The title's texture a root table names (its placed texture, where the record is of
    /// one).
    fn resolve_table_resource(&self, compute: bool, slot: u8, offset_dwords: u32) -> Option<usize> {
        let view = self.table_view(compute, slot, offset_dwords)?;
        let view = crate::descriptor::host::placed_texture(&view).unwrap_or(view);
        match view {
            View::Shader(r, _) | View::Unordered(r, ..) => Some(r),
            _ => None,
        }
    }

    /// The bound heap holding `handle`.
    fn heap_of(&self, handle: u64) -> Option<&'static crate::descriptor::Heap> {
        self.heap_index(handle).map(|(heap, _)| heap)
    }

    /// Keep the index that selected the heap. The view heap still wins an overlap.
    fn heap_index(&self, handle: u64) -> Option<(&'static crate::descriptor::Heap, u32)> {
        self.heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find_map(|h| h.index(handle).map(|index| (h, index)))
    }

    /// 2026-12-18, for a stage of the translator. The bound host sampler heap's handle at
    /// sampler `first` of the title's sampler table at root parameter `table_slot`: where
    /// a promoted sampler table of `count` samplers starts (the host sampler heap's slots
    /// are the title's own). With no table set there, or one that does not lie in a
    /// sampler heap, the bound sampler heap from `first` on. None with no sampler heap
    /// bound.
    ///
    /// This gives the place only. The samplers there are made from the
    /// title's records as for every other stage, from the entries its plan
    /// names ([`State::sampler_tables`], and `State::stage_lists` for a
    /// table of the sampler heap): a promoted sampler stays in the plan's
    /// `used`.
    fn promoted_sampler_table_gpu(&self, compute: bool, table_slot: u8, first: u32, count: u8) -> Option<u64> {
        let table = match self.roots_ref(compute).get(usize::from(table_slot)) {
            Some(&Root::Table(table)) => Some(table),
            _ => None,
        };
        let of_table = table.and_then(|table| {
            let (heap, index) = self.heap_index(table)?;
            Some((heap.samplers(), heap.host()?, index))
        });
        let (host, index) = match of_table {
            Some((true, host, index)) => (host, index),
            _ => {
                let bound = self.heaps[1];
                if bound == 0 {
                    return None;
                }
                let heap = crate::descriptor::heap(bound as This);
                if !heap.samplers() {
                    return None;
                }
                (heap.host()?, 0)
            }
        };
        Some(host.gpu_handle(sampler_table_start(index, first, count, host.count())).ptr)
    }

    /// Brings the host list up to date for a draw.
    fn prepare(&mut self, list: &HostList, indexed: bool) -> Prepare {
        self.prepare_for(list, indexed, false)
    }

    /// As [`State::prepare`], for draws (`mesh` false) or mesh dispatches.
    fn prepare_for(&mut self, list: &HostList, indexed: bool, mesh: bool) -> Prepare {
        // 2026-12-15: ordinary indexed and mesh records use the original ABI.
        self.prepare_variant(list, indexed, mesh, &mut false)
    }

    /// 2026-12-15: direct callers offer a complete rectangle range, and
    /// indirect callers a validated pair. Return the actual PSO choice.
    fn prepare_variant(&mut self, list: &HostList, indexed: bool, mesh: bool, tile: &mut bool) -> Prepare {
        // (`CMAC_THIN_HITCH_MS`, a measurement, for diagnosis: the parts of a slow draw, 2026-12-18.)
        let _prepare = crate::thinhitch::part(crate::thinhitch::Part::Prepare);
        if crate::pipeline::is_skipped(self.pipeline as This) {
            return Prepare::Dropped;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return Prepare::Dropped;
        };
        // Re-check quad mask immediately after cold resolution to preserve exact
        // warm/cold parity with the pre-check in `draw`/`draw_indexed`/`dispatch_mesh`
        // (mesh pipelines normally carry no quad mask).
        if self.is_masked_out(p) {
            return Prepare::MaskedOut;
        }
        if p.compute || p.mesh != mesh {
            once!(mesh, "draw: a draw or mesh dispatch with another kind of pipeline is dropped");
            return Prepare::Dropped;
        }
        if indexed && !mesh && self.topology == RECTANGLES && !p.rects {
            // Indexed rectangles are drawn by the rectangle geometry stage
            // alone (nothing expands them on the CPU); reject before binding
            // or marking targets written.
            once!("rectangles: indexed ones not drawn");
            return Prepare::Dropped;
        }
        if p.rects && self.topology != RECTANGLES {
            // Its geometry stage would turn each triangle into a rectangle.
            once!("rectangle pipeline: drawn with another topology");
        }
        let base = p;
        let (p, hidden) = self.quad_pipeline(p);
        let quad = p;
        // (Its inline sibling, where the start made one: `CMAC_INLINE_GRAPHICS_BIND=1`, 2026-12-22.)
        let p = inline_bind::pick_pair(p);
        *tile &= p.tile_pso.is_some() && p.rects && !mesh && !indexed && self.topology == RECTANGLES;
        // (2026-12-26, p08-s2, `CMAC_AMD_W0_COUNTERS` on an AMD card: the variant's cause, for its bind.)
        if crate::amd_speed::w0::on() {
            use crate::amd_speed::draw_indirect::{CAUSE_QUAD, CAUSE_SIBLING, CAUSE_TILE};
            self.w0.cause = if std::ptr::eq(base, quad) { 0 } else { CAUSE_QUAD }
                | if std::ptr::eq(quad, p) { 0 } else { CAUSE_SIBLING }
                | if *tile { CAUSE_TILE } else { 0 };
        }
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Bind);
        let bound = self.bind_variant(list, p, false, *tile);
        drop(timed);
        if !bound {
            return Prepare::Dropped;
        }
        // After the bind, which can give a continued list the title's own.
        if let Some(rects) = self.quad_scissors(hidden) {
            crate::draw::scissors(list, rects);
        }
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Inputs);
        let inputs = self.input_buffers(list, p.slots, indexed);
        drop(timed);
        if !inputs {
            return Prepare::Dropped;
        }
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Targets);
        self.targets_used(list);
        drop(timed);
        slow::mark(slow::INPUTS);
        #[cfg(feature = "diagnostics")]
        {
            use std::hash::{Hash, Hasher};
            let mut key = std::collections::hash_map::DefaultHasher::new();
            (&self.target_handles, self.depth_handle).hash(&mut key);
            crate::barriers::drawn(list, key.finish());
        }
        Prepare::Ready
    }

    /// The vertex buffers the pipeline's input layout reads (`slots`) and,
    /// for an indexed draw, the index buffer, on the host list, each brought
    /// up to date when the list is submitted. Recorded where the title set
    /// them anew or what a recording rests on moved ([`InputKey`]); a draw
    /// that finds both as recorded notes its use of the copies and records
    /// nothing. False if the index buffer has no host copy (the draw is
    /// dropped).
    fn input_buffers(&mut self, list: &HostList, slots: u32, indexed: bool) -> bool {
        let l = &list.list;
        // (Before the finds: a change they do not see moves the count after. 2026-12-22.)
        let at = (list.refresh_key(), crate::descriptor::stage::buffer_seq(), crate::frame::current());
        // (2026-12-28, `CMAC_NATIVE_FINDS`: a change that is at none of their addresses leaves
        // what is recorded.)
        let near = crate::nativefind::on();
        if near {
            self.inputs_stand(at.1);
        }
        let vertex_key = (at.0, at.1, at.2, slots);
        let index_key = (at.0, at.1, at.2, 0);
        let vertex_stands = self.input_vertex == Some(vertex_key);
        let index_stands = !indexed || self.input_index == Some(index_key);
        // What stands: its copies' use noted.
        for (index, shadow, address, len) in &self.input_copies {
            let (stands, who) = if *index { (indexed && index_stands, Who::Index) } else { (vertex_stands, Who::Vertex) };
            if stands {
                shadow.used_by(list, *address, *len, Ask::sized(who, *len));
            }
        }
        #[cfg(feature = "diagnostics")]
        INPUT_SETS[usize::from(vertex_stands && index_stands)].fetch_add(1, Ordering::Relaxed);
        if !vertex_stands {
            self.input_vertex = None;
            self.input_copies.retain(|c| c.0);
            // Whether every slot the layout reads got its host copy (one
            // without is asked again by the next draw).
            let mut whole = true;
            let mut views = [D3D12_VERTEX_BUFFER_VIEW::default(); 32];
            let mut count = 0;
            let mut stamps = 0u64;
            for (slot, (view, &v)) in views.iter_mut().zip(&self.vertex).enumerate() {
                if slots & 1 << slot == 0 {
                    continue;
                }
                count = slot + 1;
                if v.address == 0 || v.size == 0 {
                    continue;
                }
                if near {
                    stamps = stamps.wrapping_add(crate::nativefind::stamp(v.address));
                }
                let Some(shadow) = self.memo.find_held(v.address, u64::from(v.size), Asker::Vertex) else {
                    whole = false;
                    continue;
                };
                shadow.refresh(list, v.address, u64::from(v.size), Ask::sized(Who::Vertex, u64::from(v.size)));
                *view = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: shadow.gpu(v.address),
                    SizeInBytes: v.size,
                    StrideInBytes: v.stride,
                };
                self.input_copies.push((false, shadow, v.address, u64::from(v.size)));
            }
            // 2026-12-15: keep refresh and lifetime accounting even for unchanged slots.
            let set = if crate::rev5::bindings() {
                self.host_vertex.update(at.0.0, &views[..count])
            } else {
                (count > 0).then_some(0..count)
            };
            if let Some(set) = set {
                // SAFETY: an open list; this range is within its live host views.
                unsafe { l.IASetVertexBuffers(set.start as u32, Some(&views[set])) };
            }
            if whole {
                self.input_vertex = Some(vertex_key);
                self.input_stamps[0] = stamps;
            }
        }
        if !index_stands {
            self.input_index = None;
            self.input_copies.retain(|c| !c.0);
            let v = self.index;
            self.input_stamps[1] = if near { crate::nativefind::stamp(v.address) } else { 0 };
            let Some(shadow) = self.memo.find_held(v.address, u64::from(v.size), Asker::Index) else {
                return false;
            };
            shadow.refresh(list, v.address, u64::from(v.size), Ask::sized(Who::Index, u64::from(v.size)));
            let view = D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: shadow.gpu(v.address),
                SizeInBytes: v.size,
                Format: DXGI_FORMAT(v.format as i32),
            };
            // SAFETY: an open list; the view names a live host buffer.
            unsafe { l.IASetIndexBuffer(Some(&view)) };
            self.input_copies.push((true, shadow, v.address, u64::from(v.size)));
            self.input_index = Some(index_key);
        }
        true
    }

    /// Buffers' copies have changed up to the count `seq`: the recordings of the vertex buffers and
    /// of the index buffer that rest on an earlier count rest on this one, if no change was at an
    /// address of theirs (`crate::nativefind`; the counts there only grow, so their sum is as it was
    /// only while each is).
    fn inputs_stand(&mut self, seq: u64) {
        let Self { input_vertex, input_index, input_copies, input_stamps, .. } = self;
        for (index, key) in [input_vertex, input_index].into_iter().enumerate() {
            let Some(key) = key.as_mut().filter(|key| key.1 != seq) else { continue };
            let now = input_copies
                .iter()
                .filter(|copy| usize::from(copy.0) == index)
                .fold(0u64, |sum, copy| sum.wrapping_add(crate::nativefind::stamp(copy.2)));
            if now == input_stamps[index] {
                key.1 = seq;
            }
        }
    }

    /// The render targets and the depth texture noted as the draw uses
    /// them (`HostList::uses`: the title's barriers have them in the
    /// layouts it needs), unless the list's last uses are as the last note
    /// of these targets left them.
    fn targets_used(&mut self, list: &HostList) {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        const RENDER_TARGET: u32 = 0x4;
        let depth_state = if self.depth == 0 { 0 } else { self.depth_state };
        if self.targets_noted == Some((list.uses_key(), depth_state)) {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::TARGETS_SKIPPED, 1);
                self.check_targets(list, RENDER_TARGET, depth_state);
            }
            return;
        }
        for &t in &self.targets {
            crate::list::uses(list, t as This, RENDER_TARGET);
        }
        if self.depth != 0 {
            crate::list::uses(list, self.depth as This, depth_state);
        }
        self.targets_noted = Some((list.uses_key(), depth_state));
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::TARGETS_NOTED, 1);
    }

    /// Diagnostics builds, at skipped notes: each target and the
    /// depth texture looked up in the list's last uses; one whose last use
    /// is another than the draw's counted, the first 16 said.
    #[cfg(feature = "diagnostics")]
    fn check_targets(&self, list: &HostList, target_state: u32, depth_state: u32) {
        use crate::descriptor::host::drawstat;
        let wanted = self
            .targets
            .iter()
            .map(|&t| (t, target_state))
            .chain((self.depth != 0).then_some((self.depth, depth_state)));
        for (t, state) in wanted {
            let Some(copy) = crate::resource::host_copy_made(t as This) else { continue };
            drawstat::add(drawstat::TARGETS_COMPARED, 1);
            let want = crate::host::use_class(crate::host::legal_for(copy.flags(), state));
            let found = list.last_use(&copy);
            if found == Some(want) {
                continue;
            }
            drawstat::add(drawstat::TARGETS_DIFFERENT, 1);
            static SAID: AtomicU64 = AtomicU64::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
                tracing::warn!(
                    texture = format_args!("{t:#x}"),
                    wanted = format_args!("{want:#x}"),
                    found = ?found,
                    key = ?list.uses_key(),
                    "bind path check: a draw skipped the note of its targets with a target last used otherwise (the \
                     first 16 are said)"
                );
            }
        }
    }

    /// A descriptor a shader reads through a table: its host slot made if
    /// it changed, constant data copied, textures made readable.
    /// What draws and dispatches share: heaps, our root signature, the
    /// pipeline, and per stage the user data, root views and the
    /// descriptors its tables hold.
    /// False if the draw or dispatch must not run: a root SRV it reads
    /// could not be given a view.
    pub(crate) fn bind(&mut self, list: &HostList, p: &HostPipeline, compute: bool) -> bool {
        self.bind_variant(list, p, compute, false)
    }

    /// 2026-12-15: when alternating direct and indirect tile draws the two
    /// PSOs share roots. Always cache and retain the one actually submitted.
    fn bind_variant(&mut self, list: &HostList, p: &HostPipeline, compute: bool, tile: bool) -> bool {
        // (risk-2, `CMAC_AMD_READBACK_WRITERS` (AMD): the program whose shader writes the bind notes,
        // for the read-back writers' tally; off, one load.)
        let _readback = crate::amd_speed::readback::on().then(|| {
            let program = if compute {
                p.stages.first().and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()).unwrap_or(0)
            } else {
                check::pixel_program(p)
            };
            crate::amd_speed::readback::binding(program)
        });
        // (Lane rt-distant, `CMAC_AMD_RT_DROP_READS` (AMD), a measurement: the program binding, and
        // the textures it takes as unordered access, for the not-built drops' readers; off, one load.)
        let _drop_reads = crate::amd_speed::rt_drop_reads::on().then(|| {
            let program = if compute {
                p.stages.first().and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()).unwrap_or(0)
            } else {
                check::pixel_program(p)
            };
            crate::amd_speed::rt_drop_reads::binding(program)
        });
        // (`CMAC_RR_RAW_CENSUS`, a measurement: who reads what the title's reflection programs write; off, one load.)
        if crate::rrraw::census::on() {
            crate::rrraw::census::bound(list, p, &crate::rrraw::census::Roots {
                view: &|slot, dword| self.table_view(compute, slot, dword),
                root: &|slot| match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::View(at, size)) => Some((at, size)),
                    _ => None,
                },
                constant: &|slot, dword| self.user_value(compute, slot, RootType::Constants, dword),
            });
        }
        // (Idle-2 lane LISTS, 2026-12-23: counted as a list with a draw or dispatch, `crate::rec`.)
        list.list.drawn();
        // Only the indirect dispatch right after it can share a clamp; it takes the run out
        // before this bind (`CMAC_CLAMP_HOIST`).
        self.clamp_run = None;
        // 2026-12-17. A new compute bind invalidates the previous dispatch's evidence.
        if compute {
            self.gi_bind = None;
        }
        // 2026-12-18. What the promoted constant views of earlier binds read stands no
        // further than a bind that may write buffers on the card (`promoted::Kept`).
        // (2026-12-28, `CMAC_NATIVE_BINDS`: what the stages say together is with the pipeline.)
        let facts = crate::nativebind::facts(p);
        self.promoted_kept.bind(compute || facts.map_or_else(|| p.stages.iter().any(|s| s.translated().stores), |f| f.stores));
        // (Waste hunt 4, `CMAC_AMD_CLAMP_AHEAD` on an AMD card: a program that may write buffers drops
        // the group's clamps ahead and holds the next group's until a barrier; the same "may write"
        // as `data_written` below. Off: one load.)
        if crate::amd_speed::draw_indirect::clamp_ahead::on() {
            let writes = facts.map_or_else(
                || {
                    p.stages.iter().any(|s| {
                        let t = s.translated();
                        t.stores || t.replaced
                    })
                },
                |f| f.writes,
            );
            crate::amd_speed::draw_indirect::clamp_ahead::bind(list, &mut self.clamp_ahead, writes);
        }
        // (2026-12-18, `CMAC_PROMOTE_TIMES`: one bind in some hundreds is timed.)
        let _timed = promoted::times::whole();
        // (2026-12-18, `CMAC_DISPATCH_TIMES`: the parts of a call being timed end at marks.)
        slow::mark(slow::BEFORE);
        let selected = if tile { p.tile_pso.as_ref().expect("checked direct tile draw") } else { &p.pso };
        let _zone = cmac_tracy::zone_fine!("draw: bind (pipeline, roots, tables)");
        // Scope thread-local weak shadow lookups (`descriptor::host::find_in_list`)
        // to this list while binding this draw/dispatch (zero TLS traffic when off).
        let _memo = crate::descriptor::host::copy_memo()
            .then(|| crate::descriptor::host::memo_scope(std::ptr::from_ref(list) as usize));
        // The pass that gave a depth plane what shaders wrote to its twin
        // (`HostList::twin_out`) left the list with state of its own.
        if list.pass_state_left() {
            self.set_again(list);
        }
        if self.inherited != 0 && !compute {
            self.settle_inherited(list);
        }
        // (2026-12-25, cut plan T2: by pass alone on an AMD card, a run of dispatches of one
        // family in one phase takes one mark, `crate::cardzones::dispatches_by_family`.)
        if compute && crate::cardzones::dispatches_by_family() {
            crate::cardzones::own(list, crate::cardzones::family_mark(p));
        } else if (compute || crate::cardzones::draws_by_pipeline()) && crate::cardzones::marks_by_name() {
            // (2026-12-25, the same for the sums, `CMAC_CARD_TIMES_BY_NAME` on an AMD card: pipelines
            // of the same programs one after another take one mark.)
            crate::cardzones::mark_by_name(list, selected.as_raw() as u64, p);
        } else if compute || crate::cardzones::draws_by_pipeline() {
            crate::cardzones::mark(list, selected.as_raw() as u64, || crate::cardzones::pipeline(p));
        } else {
            crate::cardzones::mark(list, self.targets_key | 2, || self.targets_name());
        }
        // (p07-s1 counter: a stretch of another render phase begins here; AMD with `CMAC_AMD_W0_COUNTERS` only.)
        crate::amd_speed::submission::pipe_stats::bind(list);
        // (`CMAC_RT_STATE_LOG`, a measurement: the program behind the textures just noted.)
        if crate::rtstate::on() {
            crate::rtstate::bound(|| crate::cardzones::pipeline(p));
        }
        let l = &list.list;
        CAST_USE.with_borrow_mut(CastUse::clear);
        #[cfg(feature = "diagnostics")]
        self.watch_picks(p, compute);
        // (`CMAC_THIN_HITCH_MS`, a measurement, for diagnosis: the parts of a slow bind, 2026-12-18.)
        let timed = crate::thinhitch::part(crate::thinhitch::Part::SetHeaps);
        // Heaps first: a root signature with directly indexed heaps must be
        // set after them.
        self.bind_heaps_if_changed(|title_heaps| {
            let mut heaps: [Option<ID3D12DescriptorHeap>; 2] = [None, None];
            let mut n = 0usize;
            for &h in title_heaps {
                if h != 0
                    && let Some(host_heap) = crate::descriptor::heap(h as This).host()
                {
                    list.keep(&host_heap.heap);
                    if n < heaps.len() {
                        heaps[n] = Some(host_heap.heap.clone());
                        n += 1;
                    }
                }
            }
            // SAFETY: an open list and shader-visible heaps.
            unsafe { l.SetDescriptorHeaps(&heaps[..n]) };
        });
        drop(timed);
        let timed = crate::thinhitch::part(crate::thinhitch::Part::SetRoot);
        let root = p.root.as_raw() as usize;
        // (2026-12-18, for `CMAC_LAST_PIPELINE`: whether this bind sets the root signature.)
        let root_set = self.host_roots[usize::from(compute)] != root;
        self.bind_root_if_changed(compute, root, || {
            // SAFETY: an open list and a live root signature.
            unsafe {
                if compute {
                    l.SetComputeRootSignature(&p.root);
                } else {
                    l.SetGraphicsRootSignature(&p.root);
                }
            }
        });
        // 2026-12-18, `CMAC_STATIC_RANGES`: the pipeline's parameters whose data its
        // signature calls static are sent again if the list may have written buffer
        // memory since this bind point was last bound (none with the switch off).
        let statics = p.stages.iter().fold(0, |all, s| all | s.static_params);
        self.sent.visited = 0;
        if statics != 0 {
            self.sent.written(compute, data_writes(list), statics);
        }
        slow::mark(slow::HEAPS);
        // By host object: a title pipeline released and another made at its
        // address is another host pipeline (the list keeps the old one).
        drop(timed);
        // (2026-12-26, p08-s2, `CMAC_AMD_W0_COUNTERS` on an AMD card: the variant's cause, taken by the bind.)
        let w0_cause = if crate::amd_speed::w0::on() { Some(std::mem::take(&mut self.w0.cause)) } else { None };
        if self.host_pipeline != selected.as_raw() as usize {
            // (p08-s2: what this pipeline set is, by cause.)
            // (gaps-3: not the set that puts back the draw's pipeline after our empty count.)
            if let Some(cause) = w0_cause.filter(|_| self.w0.title_set()) {
                self.w0.pipeline_set(compute, self.pipeline, selected.as_raw() as usize, p, cause);
            }
            // (2026-12-18, `CMAC_LAST_PIPELINE`: noted before the call, marked after it.)
            let noted = last_set::setting(compute, &p.name, selected.as_raw() as usize, (root, root_set), self.host_pipeline);
            // (Timed for `CMAC_THIN_HITCH_MS`; a slow one is said with whether the pipeline was bound
            // ahead, `CMAC_PSO_PREBIND`: `crate::pipeline::real_bind`, 2026-12-18.)
            let since = crate::thinhitch::on().then(std::time::Instant::now);
            let timed = crate::thinhitch::part(crate::thinhitch::Part::SetPipeline);
            // (The first one of a pipeline alone, `crate::pipeline::firstbind`, 2026-12-21.)
            let set = || {
                // SAFETY: an open list and a live pipeline.
                unsafe { l.SetPipelineState(selected) };
            };
            p.first_bind.run(tile, selected.as_raw() as usize, set);
            drop(timed);
            // (The self-tuning's listing, §5b B4g: one pair a graphics bind change, named by its pixel program.)
            if !compute && crate::cardzones::duel::listing() {
                crate::cardzones::duel::list_bind(list, check::pixel_program(p));
            }
            last_set::done(noted);
            if let Some(since) = since {
                crate::pipeline::real_bind(selected.as_raw() as usize, since.elapsed(), p.compute, &p.name);
            }
            let _timed = crate::thinhitch::part(crate::thinhitch::Part::KeepPipeline);
            self.host_pipeline = selected.as_raw() as usize;
            // The title may release the pipeline before it submits the list. `keep_pipeline` keeps `pso` and `root` under one
            // lock and reports whether `pso` is bound on this list for the first time since reset (tracked separately from
            // `kept_ids` so an earlier `keep` cannot hide a pipeline from hang/TDR reports).
            if list.keep_pipeline(selected, &p.root) {
                list.used_pipeline(&p.name);
            }
        }
        slow::mark(slow::PIPELINE);
        for (nth, stage) in p.stages.iter().enumerate() {
            // (2026-12-28, `CMAC_NATIVE_BINDS`: what is asked of the stage's program lies in its
            // block; without one, in its translation.)
            let block = crate::nativebind::block(stage);
            let known = block.map_or_else(|| crate::nativebind::Known::of(stage.translated()), |b| b.known);
            let plan = &stage.plan;
            if crate::cardzones::times() {
                self.count_stage(nth, std::ptr::from_ref(stage) as usize, compute);
            }
            // Diagnostics, with the fed heap's check: what the stage's roots
            // and tables ask of the fed heap is this program's.
            #[cfg(feature = "diagnostics")]
            let _fed = crate::heapfeed::Binding::stage(stage.shader.stage, &stage.shader.hash);
            #[cfg(feature = "diagnostics")]
            if plan.memory || plan.structures {
                crate::bvh::walker_bound(&stage.shader.hash);
            }
            if stage.walks_listed {
                crate::rt::walks_bound(&stage.shader.hash);
            }
            // Structures it picks from the view heap: kept for the list, or the dispatch is
            // dropped before the host side is ready.
            if stage.heap_structures && !crate::rt::heap_structures(list, &stage.shader.hash) {
                return false;
            }
            // A program that reads title memory by address and traces no host structure walks
            // the console's structures, which nothing builds.
            if plan.memory && !plan.structures {
                crate::rt::walks_unbuilt(&stage.shader.hash);
            }
            STORES.set(known.stores);
            // (`CMAC_HEAP_SAME`, `CMAC_OBJECT_SAME`, 2026-12-25: `crate::same`.)
            crate::same::binding(&stage.shader.hash);
            WRITES.set(known.writes);
            crate::same::bound(&stage.shader.hash, known.writes);
            let _asks = crate::same::asking(stage.shader.stage, &stage.shader.hash, known.writes || plan.memory);
            if known.picks
                && let Some(how) = stage.translated().picks_views.as_deref()
            {
                crate::heapfeed::picks_views(&stage.shader.hash, how);
            }
            #[cfg(feature = "diagnostics")]
            crate::nullviews::begin();
            // A stage that reads a view descriptor through a table reads
            // its view tables through lists (`t<SLOT_TABLES>`).
            let mut made = std::mem::take(&mut self.scratch.made);
            made.clear();
            let timed = promoted::times::part(promoted::times::LISTS);
            // 2026-12-28. A stage that reads no list, whose tables the threads that filled them
            // told: its views, with no list made (`crate::nativedirect`). With `check` they are
            // found so and bound the other way.
            // (2026-12-28. First by what the list remembers of the stage's last bind, whether it reads
            // lists or none: `crate::nativekeep`. With `check` it is found so and bound the other way.)
            let kept = match &stage.kept {
                Some(of) if plan.lists && crate::nativekeep::on() => {
                    self.bind_kept(list, stage, of, known, compute, &mut made).map(|found| (of, found))
                }
                None if plan.lists && crate::nativekeep::checking() => {
                    crate::nativekeep::why_never(stage);
                    None
                }
                _ => None,
            };
            let (kept, kept_to_compare) = if crate::nativekeep::checking() {
                made.clear();
                (None, kept)
            } else {
                (kept, None)
            };
            let direct = match &stage.direct {
                _ if kept.is_some() || kept_to_compare.is_some() => kept.as_ref().map(|(_, found)| found.0),
                Some(of) if plan.lists && crate::nativedirect::on() => self.bind_direct(list, stage, of, compute),
                None if plan.lists && crate::nativedirect::checking() => {
                    crate::nativedirect::why_never(stage);
                    None
                }
                _ => None,
            };
            let (direct, to_compare) =
                if kept.is_none() && crate::nativedirect::checking() { (None, direct) } else { (direct, None) };
            let list_view = if let Some((_, found)) = &kept {
                found.1
            } else if let Some(of) = stage.direct.as_ref().filter(|_| direct.is_some()) {
                // (No code of the stage reads where a list lies: the word stays as it is.)
                made.extend(of.views.iter().map(|&slot| (slot, 0)));
                None
            } else if plan.lists {
                let timed = crate::thinhitch::part(crate::thinhitch::Part::Tables);
                let listed = self.table_lists(list, stage, known, compute, &mut made);
                drop(timed);
                match listed {
                    Some(view) => Some(view),
                    None => {
                        made.clear();
                        made.push((0, u32::MAX));
                        None
                    }
                }
            } else {
                #[cfg(feature = "diagnostics")]
                if !plan.table_used.is_empty() {
                    crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::LIST_NONE, 1);
                }
                self.sampler_tables(list, &plan.table_used, compute);
                None
            };
            drop(timed);
            slow::mark(slow::LISTS);
            #[cfg(feature = "diagnostics")]
            crate::nullviews::end(stage.shader.stage, &stage.shader.hash);
            STORES.set(true);
            WRITES.set(true);
            crate::same::bound("", false);
            if made.iter().any(|m| m.1 == u32::MAX) {
                // (Counted here alone: the places below that say why the lists could not be made
                // (`stage_lists`, `place`) all end in this drop.)
                crate::flickerwatch::add(crate::flickerwatch::Count::DrawLists, 1);
                once!(
                    "draw: dropped, its tables' lists could not be made (a table nothing described, no scratch memory or \
                     no free slot)"
                );
                return false;
            }
            // What the shader stores through root views and raw addresses is
            // copied back into title memory afterwards.
            let writes = known.stores;
            // Title memory by address: what the shader finds it by.
            let memory = if plan.memory {
                // A shader that stores only through its views declares no copy of title memory
                // by address written (every one was, each list: GBs a frame compared on the
                // CPU).
                let writes = writes && known.by_address;
                slow::mark(slow::ROOTS);
                let timed = crate::thinhitch::part(crate::thinhitch::Part::Memory);
                let ready = self.memory_ready(list, compute, writes);
                drop(timed);
                slow::mark(slow::MEMORY);
                let Some(ready) = ready else {
                    crate::flickerwatch::add(crate::flickerwatch::Count::DrawOther, 1);
                    once!("draw: dropped, its shader reads title memory by address and no view heap holds its views");
                    return false;
                };
                Some(ready)
            } else {
                None
            };
            // 2026-12-18. The stage's views bound as tables of one view
            // (`CMAC_PROMOTE_BINDINGS`), from the lists just made, and the
            // shifts of the raw ones for its user data.
            slow::mark(slow::ROOTS);
            let promoted_shifts = if direct.is_some() || stage.promoted_tables.is_empty() {
                0
            } else {
                let _timed = promoted::times::part(promoted::times::TABLES);
                self.bind_promoted_tables(list, compute, &stage.promoted_tables)
            };
            let timed = promoted::times::part(promoted::times::OTHERS);
            // 2026-12-18. And its bundle (`CMAC_PROMOTE_BUNDLE`): one table at a run of
            // slots that holds copies of its views. (2026-12-18: and, for a stage of the
            // translator, its bundle of unordered-access views; the raw views of either
            // have their shifts among the stage's. `CMAC_SHADER_TRANSLATOR=vodka077`.)
            let mut promoted_shifts = promoted_shifts;
            for bundle in [&stage.promoted_bundle, &stage.promoted_uav_bundle].into_iter().flatten().filter(|_| direct.is_none()) {
                let Some(shifts) = self.bind_promoted_bundle(list, compute, bundle) else {
                    crate::flickerwatch::add(crate::flickerwatch::Count::DrawBundle, 1);
                    once!("draw: dropped, no free run of view slots for its stage's bundle of promoted views");
                    return false;
                };
                promoted_shifts |= shifts;
            }
            // 2026-12-18. And its sampler tables bound as root tables, where the translator
            // made the stage so: each at the title's table in the host's sampler heap,
            // whose samplers the stage's plan fills as for any stage.
            for &(table_slot, first, count, param) in &stage.promoted_samplers {
                let Some(handle) = self.promoted_sampler_table_gpu(compute, table_slot, first, count) else {
                    crate::flickerwatch::add(crate::flickerwatch::Count::DrawOther, 1);
                    once!("draw: dropped, a stage binds a promoted sampler table without a bound sampler heap");
                    return false;
                };
                // SAFETY: an open list with the pipeline's root signature set; `count` slots
                // inside the bound sampler heap.
                unsafe { self.sent.set(list, compute, param, Arg::Table, handle) };
            }
            // 2026-12-18. And its buffer views of tables bound as raw root views
            // (`CMAC_PROMOTE_ROOT_SRVS`): each at the bytes its table's entry names, with
            // the bytes its root view begins before them among the shifts.
            let promoted_shifts = if direct.is_some() || stage.promoted_srvs.is_empty() {
                promoted_shifts
            } else {
                let Some(raw) = self.bind_promoted_srvs(list, compute, &stage.promoted_srvs) else {
                    crate::flickerwatch::add(crate::flickerwatch::Count::DrawOther, 1);
                    once!("draw: dropped, no buffer of zeros for its stage's raw root view that reads nothing");
                    return false;
                };
                promoted_shifts | raw
            };
            drop(timed);
            // 2026-12-17. Its promoted constant views (`CMAC_PROMOTE_BINDINGS`; none unless
            // the switch is set): each a root view of the bytes its table's entry names.
            // (2026-12-18: ahead of the user data, which takes the rows of the views bound
            // below their bytes, `CMAC_PROMOTE_CBV_ROWS`.)
            let promoted_rows = if direct.is_some() || stage.promoted_cbvs.is_empty() {
                [0; PROMOTED_ROWS_WORDS]
            } else {
                let _timed = promoted::times::part(promoted::times::CONSTANTS);
                self.bind_promoted(list, compute, &stage.promoted_cbvs, &stage.shader.hash)
            };
            let (promoted_shifts, promoted_rows) = match direct {
                Some(found) => {
                    // SAFETY: an open list with the pipeline's root signature and the view heap set.
                    unsafe { self.set_direct(list, compute) };
                    (found.shifts, found.rows)
                }
                None => (promoted_shifts, promoted_rows),
            };
            if let Some(found) = to_compare {
                self.compare_direct(stage, compute, found, (promoted_shifts, promoted_rows));
            }
            if let Some((of, (found, _))) = kept_to_compare {
                self.compare_kept(stage, of, compute, found, (promoted_shifts, promoted_rows));
            }
            // 2026-12-22. Its tables whose lists it reads as root constant views, where LMB's
            // translator made the stage so (`CMAC_SHADER_TRANSLATOR=lmb081`): each at the list just
            // made for it.
            if !stage.flat_tables.is_empty() && !self.bind_flat_tables(list, compute, &stage.flat_tables) {
                once!("draw: dropped, a stage reads a table's list as constants that is not where a root view can begin");
                return false;
            }
            slow::mark(slow::PROMOTED);
            if let Some((param, dwords)) = stage.user_data {
                let mut values = std::mem::take(&mut self.scratch.values);
                values.clear();
                values.resize(dwords as usize, 0);
                let asked = UserAsk {
                    compute,
                    made: &made,
                    listed: list_view.is_some(),
                    shifts: promoted_shifts,
                    rows: promoted_rows,
                    memory: memory.as_ref(),
                };
                match block {
                    Some(block) => {
                        self.laid_words(stage, &block.words, &asked, &mut values);
                        if crate::nativebind::checking() {
                            let mut old = vec![0; dwords as usize];
                            self.user_words(stage, &asked, &mut old);
                            let same = known == crate::nativebind::Known::of(stage.translated());
                            crate::nativebind::compared(&stage.shader.hash, &values, &old, same);
                            values.copy_from_slice(&old);
                        }
                    }
                    None => self.user_words(stage, &asked, &mut values),
                }
                // 2026-12-15: only the selected replacement, after the
                // normal list walk and before direct or indirect dispatch.
                // Without a list the cleared validity word selects t252.
                // 2026-12-17. A missing list still dispatches the fallback
                // inside the GI shader and must count against fast coverage.
                if let Some(pass) = stage.gi {
                    let hit = list_view.is_some() && gi::bind(self, pass, &mut values);
                    self.gi_bind = Some((pass, hit));
                }
                // 2026-12-18. A replacement's promoted form reads its raw
                // views' shifts from a dword the translation leaves unused.
                if let Some(dword) = stage.promoted_shifts
                    && let Some(value) = values.get_mut(dword as usize)
                {
                    *value = promoted_shifts;
                }
                if let Some(plan) = &stage.inline.plan {
                    self.inline_words(compute, plan, &mut values);
                }
                // (2026-12-28, round 1 lane "scalar" P2, `CMAC_AMD_XR1_LIST_FOLD` on an AMD card: the
                // table words its fold's proof rests on, checked as the stage's user data holds them:
                // the lists' words and the ones a table not listed reads, `user_value`'s.)
                if crate::amd_speed::translator_tune::list_fold_on() {
                    crate::amd_speed::translator_tune::list_fold_words(
                        stage.translated().host.user_data
                            .iter()
                            .filter(|u| u.root == RootType::Table && u.dword == 0)
                            .filter_map(|u| Some((u.slot, *values.get(u.index as usize)?))),
                    );
                }
                // (2026-12-26, p08-s2, `CMAC_AMD_W0_COUNTERS` on an AMD card: which words changed, by source.)
                if crate::amd_speed::w0::on() {
                    let old = self.sent.previous(compute, param);
                    let user = &stage.translated().host.user_data;
                    crate::amd_speed::draw_indirect::root_words(compute, old, &values, user, &made);
                }
                // SAFETY: an open list; `values` covers the parameter.
                unsafe { self.sent.constants(list, compute, param, &values) };
                self.scratch.values = values;
            }
            self.scratch.made = made;
            // The instance arrays of the top levels bound to the structure views (`crate::rt`).
            let mut arrays = [None; cmac_shader::emit::sites::RTAS_VIEWS as usize];
            for (views, srv) in [(&stage.root_cbvs, false), (&stage.root_srvs, true)] {
                for &(slot, param) in views {
                    if srv && slot == cmac_shader::emit::SLOT_MEMORY {
                        // Ours: the directory of title memory by address.
                        if let Some(m) = &memory {
                            // SAFETY: an open list; the directory lives as
                            // long as the process and the list holds it.
                            unsafe { self.sent.set(list, compute, param, Arg::Srv, m.directory) };
                        }
                        continue;
                    }
                    if srv && cmac_shader::emit::sites::is_rtas_slot(slot) {
                        // Ours: the host top level of the structure view the shader's
                        // query traces (`crate::rt`).
                        let k = u32::from(slot - cmac_shader::emit::sites::SLOT_RTAS);
                        let title = plan.structure_user[k as usize]
                            .and_then(|(slot, dword)| self.structure_view_address(compute, slot, dword));
                        // (The view's table, for `CMAC_AMD_RT_UNBUILT_WHERE`'s measure on an AMD
                        // card only; else not looked up.)
                        let table = if crate::amd_speed::rt_unbuilt_view::where_on() {
                            plan.structure_user[k as usize].and_then(|(slot, _)| match self.roots_ref(compute).get(usize::from(slot)) {
                                Some(&Root::Table(table)) => Some(table),
                                _ => None,
                            })
                        } else {
                            None
                        };
                        let Some((gpu, array)) = crate::rt::structure(list, title, &stage.shader.hash, k, table) else {
                            return false;
                        };
                        // (its instance array, from the same look-up, for `u<SLOT_INSTANCES + k>`)
                        arrays[k as usize] = Some(array);
                        // SAFETY: an open list; the structure lives while the list holds it.
                        unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) };
                        continue;
                    }
                    if srv && slot == cmac_shader::emit::SLOT_TABLES {
                        // Ours: the stage's table lists, a one-view table of
                        // the scratch chunk that holds them.
                        if let Some(handle) = list_view {
                            // SAFETY: an open list; the slot is in the bound
                            // view heap and the list holds the chunk.
                            unsafe { self.sent.set(list, compute, param, Arg::Table, handle.ptr) };
                        }
                        continue;
                    }
                    if srv && slot == cmac_shader::emit::SLOT_STRIDES {
                        // Ours, not the title's: the shader picks buffers
                        // from the view heap by an index it computes.
                        slow::mark(slow::ROOTS);
                        let buffers = self.heap_buffers(list);
                        slow::mark(slow::HEAP_VIEWS);
                        match buffers {
                            // SAFETY: an open list; the table lives as long
                            // as the heap the list holds.
                            Some(gpu) => unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) },
                            None => once!("view heap: a shader picks buffers from one that is not set"),
                        }
                        continue;
                    }
                    if srv && slot == cmac_shader::emit::SLOT_SHIFTS {
                        // Ours, not the title's: the bytes each raw buffer
                        // view of the bound view heap begins before the
                        // title's view, which the shader adds to its offsets.
                        slow::mark(slow::ROOTS);
                        let shifts = self.view_shifts(list);
                        slow::mark(slow::HEAP_VIEWS);
                        match shifts {
                            // SAFETY: an open list; the list holds the table.
                            Some(gpu) => unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) },
                            None => once!("view heap: a shader reads buffers through one that is not set"),
                        }
                        continue;
                    }
                    let Some(&Root::View(address, size)) = self.roots_ref(compute).get(usize::from(slot))
                    else {
                        once!(slot, "root view: a shader reads one the title did not set");
                        // A root view left unset is undefined: zeros.
                        if srv && !root_srv_at(&mut self.sent, list, None, param, compute) {
                            return false;
                        }
                        continue;
                    };
                    if srv {
                        #[cfg(feature = "diagnostics")]
                        crate::nullviews::clear();
                        // The shader adds the bytes a raw view begins early by.
                        let gpu = self.root_srv(list, address, size, plan.biased(slot));
                        if !root_srv_at(&mut self.sent, list, gpu, param, compute) {
                            return false;
                        }
                        #[cfg(feature = "diagnostics")]
                        crate::nullviews::root_made(stage.shader.stage, &stage.shader.hash);
                        continue;
                    }
                    // A constant buffer view inside a block the list handed
                    // out: the block's bytes (on 256 bytes of it only).
                    let block = self
                        .upload_view(list, address)
                        .map(|(_, _, gpu, _)| gpu)
                        .filter(|gpu| gpu % 256 == 0);
                    // 2026-12-22. A view whose bytes cannot be had reads zeros, as a null view
                    // does. The parameter was left as it was: the draw then read whatever
                    // constants the draw before it had bound there.
                    let Some(gpu) = block.or_else(|| root_view(list, &mut self.memo, address, size)).or_else(|| {
                        ROOT_CONSTANTS_MISSED.fetch_add(1, Ordering::Relaxed);
                        once!(
                            slot,
                            address = format_args!("{address:#x}"),
                            "root constant view: its bytes could not be had, it reads zeros"
                        );
                        crate::shadow::zeros()
                    }) else {
                        // (No buffer of zeros either.)
                        return false;
                    };
                    // SAFETY: an open list; the address is in live memory.
                    unsafe { self.sent.set(list, compute, param, Arg::Cbv, gpu) };
                }
            }

            for &(slot, param) in &stage.root_uavs {
                if crate::rt::is_positions_slot(slot) {
                    // (2026-12-22: the driver gives them to a native form, `crate::rt::native`.)
                    if stage.native.is_some() {
                        continue;
                    }
                    // Ours: the positions' pool, or the instance array of the top level bound
                    // to structure view k (`crate::rt`; a replacement that declares positions).
                    let gpu = match crate::rt::instances_view(slot) {
                        Some(k) => arrays[k],
                        None => crate::rt::pool(),
                    };
                    let Some(gpu) = gpu else {
                        once!(slot, "dispatch: dropped, its shader reads positions the host side does not have (or its structure view is not bound)");
                        return false;
                    };
                    // SAFETY: an open list; the pool lives as long as the process, the array
                    // while the list holds it.
                    unsafe { self.sent.set(list, compute, param, Arg::Uav, gpu) };
                    continue;
                }
                if slot == cmac_shader::emit::sites::SLOT_RT_COUNTS {
                    // Ours: comparison mode's counters (`crate::rt`).
                    let Some(gpu) = crate::rt::counters() else { return false };
                    // SAFETY: an open list; the buffer lives as long as the process.
                    unsafe { self.sent.set(list, compute, param, Arg::Uav, gpu) };
                    continue;
                }
                if slot == cmac_shader::emit::SLOT_FAULTS {
                    // Ours: where shaders note the pages they found empty.
                    if let Some(m) = &memory {
                        // SAFETY: an open list; the buffer lives as long as
                        // the process and the list holds it.
                        unsafe { self.sent.set(list, compute, param, Arg::Uav, m.faults) };
                    }
                    continue;
                }
                let address = match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::View(address, _)) => Some(address),
                    _ => {
                        once!(slot, "root view: a shader writes through one the title did not set");
                        None
                    }
                };
                #[cfg(feature = "diagnostics")]
                crate::nullviews::clear();
                slow::mark(slow::ROOTS);
                let bound = self.root_uav(list, address, param, compute, writes);
                slow::mark(slow::ROOT_UAVS);
                if !bound {
                    return false;
                }
                #[cfg(feature = "diagnostics")]
                crate::nullviews::root_made(stage.shader.stage, &stage.shader.hash);
            }
            if let Some(param) = stage.native
                && !self.native_slot(list, param)
            {
                return false;
            }
        }
        slow::mark(slow::ROOTS);
        #[cfg(feature = "diagnostics")]
        if CAST_USE.with_borrow(|c| c.both) {
            crate::formatviews::both_ways(&p.name);
        }
        // 2026-12-18, `CMAC_STATIC_RANGES`: a later stage's refresh may have recorded a
        // write after an earlier stage's argument was set; and what this draw or dispatch
        // may store is a write for the binds after it.
        if statics != 0 {
            self.sent.written(compute, data_writes(list), statics);
            // SAFETY: an open list with the pipeline's root signature set; each argument
            // is one this bind set, alive as it was then.
            unsafe { self.sent.again(list, compute) };
        }
        // 2026-12-20. Only a stage that stores, or a replaced one, may write: a read-only
        // dispatch or mesh draw no longer makes every later bind send its static arguments
        // again.
        if crate::pipeline::host::static_ranges()
            && facts.map_or_else(
                || {
                    p.stages.iter().any(|s| {
                        let t = s.translated();
                        t.stores || t.replaced
                    })
                },
                |f| f.writes,
            )
        {
            data_written(list);
        }
        true
    }

    /// Binds a root UAV: a raw unordered access view of the title buffer's
    /// host copy from `address` on, as a one-view table (a null view
    /// without an address, without a host copy shaders can write, or at an
    /// address not on 16 bytes). With `writes`, what the shader stored is copied
    /// back into title memory when the list has run. False if the draw
    /// must be dropped.
    /// shortcut: a root view has no size: the view, the refresh and the
    /// copy back cover all that is left of the title's buffer.
    fn root_uav(&mut self, list: &HostList, address: Option<u64>, param: u32, compute: bool, writes: bool) -> bool {
        const UNORDERED: i32 = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
        let find = |a: u64| {
            let s = crate::descriptor::host::find_in_list(a, 1)?;
            let flags = s.host_shape().1;
            if flags.0 & UNORDERED == 0 {
                once!("root UAV: of a buffer whose host copy shaders cannot write");
                return None;
            }
            Some(s)
        };
        let ready = |a: u64, s: &std::sync::Arc<crate::shadow::Shadow>| {
            let len = s.left(a);
            #[cfg(feature = "diagnostics")]
            crate::rootsize::used(true, a, 0, len, s.left(a));
            s.refresh(list, a, len, Ask::sizeless(Who::RootUav));
            if writes {
                s.gpu_writes(list, a, len);
            }
        };
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            crate::flickerwatch::add(crate::flickerwatch::Count::DrawOther, 1);
            once!("draw: dropped, a root UAV without a bound view heap");
            return false;
        };
        let key = (std::ptr::from_ref(heap) as usize, address.unwrap_or(0), 0);
        let (index, shadow) = match self.root_uav_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| find(a).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    // (Silent and uncounted until 2026-12-22.)
                    crate::flickerwatch::add(crate::flickerwatch::Count::DrawRootView, 1);
                    once!("draw: dropped, no free view slot for a root view's table");
                    return false;
                };
                #[cfg(feature = "diagnostics")]
                crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::SLOTS_ROOT_UAVS, 1);
                self.dynamic.push((key.0, index, 1));
                if let Some((a, s)) = &shadow {
                    // SAFETY: a live buffer.
                    let base = unsafe { s.buffer.GetGPUVirtualAddress() };
                    let offset = s.gpu(*a) - base;
                    // Raw views start on 16 bytes: from the 16 bytes
                    // below, and the shader adds the rest to its offsets
                    // (`cmac_shader::emit::USER_VIEW_BIAS`).
                    let bias = offset & 15;
                    let len = s.left(*a);
                    host.raw_uav_at(index, &s.buffer, offset - bias, len + bias);
                }
                if shadow.is_none() {
                    host.null_raw_uav_at(index);
                    #[cfg(feature = "diagnostics")]
                    if let Some(a) = address {
                        use crate::descriptor::host::buffer_null as w;
                        crate::nullviews::path(crate::nullviews::PATH_ROOT);
                        crate::nullviews::made_null(if crate::shadow::find(a, 1).is_some() { w::NOT_WRITABLE } else { w::NO_COPY });
                    }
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
        // SAFETY: an open list; the slot is in the bound view heap.
        unsafe { self.sent.set(list, compute, param, Arg::Table, handle.ptr) };
        true
    }

    /// 2026-12-22. Binds compute root parameter `param` to a view of nothing in the shape of the
    /// NVIDIA extension's buffer (`crate::rt::native`), in a slot of the list's own in the bound
    /// view heap: one for each heap, held as the root UAVs' slots are.
    fn native_slot(&mut self, list: &HostList, param: u32) -> bool {
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("dispatch: dropped, native triangles without a bound view heap");
            return false;
        };
        // (No root UAV's key: those have 0 last.)
        let key = (std::ptr::from_ref(heap) as usize, 0, u64::from(crate::rt::native::REGISTER));
        let index = match self.root_uav_slots.get(&key) {
            Some((index, _)) => *index,
            None => {
                let Some(index) = host.dynamic(1) else { return false };
                self.dynamic.push((key.0, index, 1));
                crate::rt::native::null_view(host, index);
                self.root_uav_slots.insert(key, (index, None));
                index
            }
        };
        let handle = host.gpu_handle(index);
        // SAFETY: an open list; the slot is in the bound view heap and held by the list.
        unsafe { self.sent.set(list, true, param, Arg::Table, handle.ptr) };
        true
    }
    /// The host address a root SRV at `address` is bound at
    /// ([`root_srv_at`]): of its bytes in a block the list handed out
    /// (`UploadBlock`: the block's bytes in this host list's upload memory,
    /// no copy of title memory, nothing to bring up to date), or in the
    /// title buffer's host copy, brought up to date and held by the list
    /// ([`refresh_root_srv`]); from the 16 bytes below for a shader that
    /// adds the rest (`cmac_shader::emit::USER_VIEW_BIAS`). None, for
    /// zeros: a null address, no host copy, or an address not on 16 bytes
    /// of a shader that adds nothing (its every read would be shifted).
    ///
    /// A root descriptor, not a view: the title binds a root SRV at every
    /// draw by its address alone, and a descriptor is that address in the
    /// host copy, with no slot taken and no view made for a bind. Nothing
    /// bounds the shader's reads; the copy reaches to its buffer's end.
    /// shortcut: a root view has no size; without the engine's
    /// (`crate::rootsize`) all that is left of its buffer is brought up to
    /// date. (Root views were taken as 1 MiB: 1,452 of the 2,021 mesh vertex
    /// streams of a cutscene frame reach further, and what lay past the
    /// first megabyte was never brought up to date - meshes without bodies,
    /// exploded triangles.)
    fn root_srv(&mut self, list: &HostList, address: u64, size: u64, biased: bool) -> Option<u64> {
        #[cfg(feature = "diagnostics")]
        let null = |why: u8| {
            crate::nullviews::path(crate::nullviews::PATH_ROOT);
            crate::nullviews::made_null(why);
        };
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::buffer_null;
        if crate::shadow::in_null_page(address) {
            return None;
        }
        let (gpu, offset) = if self.in_upload_block(address) {
            let Some((_, offset, gpu, _)) = self.upload_view(list, address) else {
                #[cfg(feature = "diagnostics")]
                null(buffer_null::NO_COPY);
                return None;
            };
            (gpu, offset)
        } else {
            let Some(s) = self.memo.find_held(address, 1, Asker::RootSrv) else {
                #[cfg(feature = "diagnostics")]
                null(buffer_null::NO_COPY);
                return None;
            };
            let left = s.left(address);
            #[cfg(feature = "diagnostics")]
            crate::copystat::ROOT_WINDOW_REACH.note(s.window(), size, left);
            refresh_root_srv(list, &s, address, size, left);
            // SAFETY: a live buffer.
            let base = unsafe { s.buffer.GetGPUVirtualAddress() };
            (s.gpu(address), s.gpu(address) - base)
        };
        match (biased, offset & 15) {
            (true, bias) => Some(gpu - bias),
            (false, 0) => Some(gpu),
            (false, _) => {
                once!(address = format_args!("{address:#x}"), "root SRV: not on 16 bytes, it reads zeros");
                #[cfg(feature = "diagnostics")]
                null(buffer_null::ROOT_OFF_16);
                None
            }
        }
    }

    /// `CMAC_FAST_HEAP_TABLES=0` disables the early `(list.id(), heaps)` cache
    /// check in `heap_buffers` and `view_shifts` (default: on).
    #[inline]
    fn fast_heap_tables() -> bool {
        crate::perf_flags::fast_heap_tables()
    }

    /// For a shader that reads buffers through descriptors from tables or
    /// the view heap: the GPU address of the bound view heap's table of raw
    /// view shifts by host slot (`cmac_shader::emit::SLOT_SHIFTS`), held
    /// by `list`.
    fn view_shifts(&mut self, list: &HostList) -> Option<u64> {
        let id = list.id();
        if Self::fast_heap_tables()
            && self.heap_tables[1].0 == id
            && self.heap_tables[1].1 == self.heaps
            && self.heap_tables[1].2 != 0
        {
            return Some(self.heap_tables[1].2);
        }
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        let host = heap.host()?;
        let gpu = host.shifts_gpu()?;
        let asked = (id, self.heaps, gpu);
        if self.heap_tables[1] == asked {
            return Some(gpu);
        }
        self.heap_tables[1] = asked;
        // The list may outlive the title's heap object, which owns the table.
        if let Some(buffer) = host.shifts_buffer()
            && list.first_use(buffer.as_raw() as usize)
        {
            list.keep(buffer);
        }
        Some(gpu)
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
    fn heap_buffers(&mut self, list: &HostList) -> Option<u64> {
        let _zone = cmac_tracy::zone_fine!("draw: heap buffer views pass");
        let id = list.id();
        if Self::fast_heap_tables()
            && self.heap_tables[0].0 == id
            && self.heap_tables[0].1 == self.heaps
            && self.heap_tables[0].2 != 0
        {
            return Some(self.heap_tables[0].2);
        }
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        let host = heap.host()?;
        let gpu = host.strides_gpu()?;
        let asked = (id, self.heaps, gpu);
        if self.heap_tables[0] == asked {
            return Some(gpu);
        }
        self.heap_tables[0] = asked;
        // The sweep is once per list, but every bound table must live until
        // execution, including a second heap bound after the first sweep.
        if let Some(buffer) = host.strides_buffer() {
            list.keep(buffer);
        }
        // One key per list, as textures have: no title resource is there.
        const ONCE: usize = usize::MAX - 0x5e;
        // (2026-12-22, `CMAC_CARRIERS`: each title recording of a shared list asks, as in a list
        // of its own: the pass of its frame may be another than the one the list met.)
        if !list.first_use(ONCE) && !list.follows_another() {
            return Some(gpu);
        }
        // The pass itself once per frame: per list it ran up to 51 times a
        // frame over 81,000 views and 4,100 host copies, 18 s of every
        // frame.
        // shortcut: what the title writes into such buffers between lists
        // of one frame is seen a frame late.
        static CLAIMED: AtomicU64 = AtomicU64::new(0);
        let frame = crate::frame::current();
        let Some(pass) = HeapPass::begin(&CLAIMED, &settle::COMPLETED, &settle::WHOLE_PASS, frame) else {
            // (`CMAC_REBAR_FED_HEAP`: this list reads them too, 2026-12-22.)
            crate::heapfeed::picked(list.fed_names());
            // (2026-12-22, `CMAC_HEAP_PASS_SETTLE`: one that still runs is waited for at the close.)
            self.heap_pass_owed = settle::met(self.heap_pass_owed, frame);
            return Some(gpu);
        };
        let started = std::time::Instant::now();
        // (`CMAC_THIN_HITCH_MS`, a measurement, for diagnosis: the pass as a part of a slow call, 2026-12-18.)
        let _timed = crate::thinhitch::part(crate::thinhitch::Part::HeapPass);
        // Diagnostics: the pass is a phase of its own (`crate::vmcalls`).
        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::HeapPass);
        // Per host heap: what each slot's buffer view reads, kept from pass
        // to pass ([`Picks`]; to look at all 83,000 slots takes 0.1 s at
        // best). A pass looks again at the slots something named since the
        // last one: the title wrote the slot (`HostHeap::buffer_changes`),
        // a release ended its view (`descriptor::ended_in`), or the host
        // copies of its memory changed (`descriptor::stage::changes_in`).
        // At a heap's first pass, and after more releases or changes than
        // their logs keep, it looks at all of them.
        let mut kept = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = kept
            .get_or_insert_with(Default::default)
            .entry(std::ptr::from_ref(host) as usize)
            .or_default();
        // The counts before anything is resolved: what this pass finds
        // shows every change and release up to them, and a later one names
        // its slots at the next pass.
        let seq = crate::descriptor::stage::seq();
        let ended = crate::descriptor::ended_count();
        let changes = crate::descriptor::stage::changes_in(picks.seq, seq);
        let entries = crate::descriptor::ended_in(picks.ended, ended);
        let mut slots = host.buffer_changes();
        let mut why = [0u64; 5];
        let all = match (picks.passes, changes, entries) {
            (1.., Some(changes), Some(entries)) => {
                let written = slots.len();
                for entry in entries {
                    slots.extend(picks.by_entry.range((entry, 0)..=(entry, u32::MAX)).map(|&(_, slot)| slot));
                }
                let released = slots.len();
                if !changes.is_empty() {
                    let changes = joined(changes);
                    // Through the bucket index with `CMAC_WATCH_BUCKETS`, else every watched range as
                    // before.
                    picks.slots_meeting(&changes, &mut slots);
                }
                why[0] = written as u64;
                why[1] = (released - written) as u64;
                why[2] = (slots.len() - released) as u64;
                false
            }
            _ => {
                slots.extend(host.buffer_slots());
                slots.extend(picks.slots.keys().copied());
                true
            }
        };
        slots.sort_unstable();
        slots.dedup();
        if all {
            why[3] = slots.len() as u64;
        }
        picks.seq = seq;
        picks.ended = ended;
        picks.passes += 1;
        // In a diagnostics build, the sweep: a share of the heap's buffer
        // slots at every pass, named or not, so that each is looked at once
        // in `SWEEP_PASSES` passes. It checks the events above: a slot it
        // finds changed that none of them named is counted and said
        // (`HEAP_SWEEP_FOUND`), and brought up to date as a named one is.
        // (One run: none found in 45 reports, 16,000 slots swept a frame.)
        // Without it a slot is looked at when an event names it, and at no
        // other time.
        #[cfg(feature = "diagnostics")]
        let named = slots.len();
        #[cfg(feature = "diagnostics")]
        if !all {
            let share = host.buffer_slot_count().div_ceil(SWEEP_PASSES);
            let swept = host.buffer_slots_from(picks.cursor, share);
            picks.cursor = match swept.last() {
                Some(&last) if swept.len() == share => last.saturating_add(1),
                _ => 0,
            };
            for slot in swept {
                if slots[..named].binary_search(&slot).is_err() {
                    slots.push(slot);
                }
            }
            why[4] = (slots.len() - named) as u64;
        }
        for (count, n) in HEAP_PASS_WHY.iter().zip(why) {
            count.fetch_add(n, Ordering::Relaxed);
        }
        // Whether the device was there before the pass: a view that removes
        // it is named below.
        static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let mut alive = !GONE.load(Ordering::Relaxed) && crate::descriptor::host::device_removed().is_none();
        let looks = crate::thinhitch::part(crate::thinhitch::Part::HeapLooks);
        for (n, &index) in slots.iter().enumerate() {
            // For a slot of the sweep's share: whether the title wrote it
            // since the pass began, and the counts now. Taken before the
            // look, which may make a copy itself.
            #[cfg(feature = "diagnostics")]
            let swept = (n >= named)
                .then(|| (host.buffer_changed(index), crate::descriptor::stage::seq(), crate::descriptor::ended_count()));
            let handle = heap.handle(index);
            // With `CMAC_HEAP_PASS_OWN_SLOTS` the look is marked as the heap pass's own, so the slot it
            // rewrites is not named for the next pass.
            let view = {
                let _walk = crate::descriptor::host::heap_pass_own_slots().then(crate::descriptor::host::HeapPassWalk::enter);
                handle.and_then(|handle| host.mirror(index, handle, true))
            };
            let now = match (&view, handle) {
                (Some(view), Some(handle)) => {
                    // Every 64 views while the device lives (a cheap query).
                    if alive
                        && n % 64 == 63
                        && let Some(why) = crate::descriptor::host::device_removed()
                    {
                        alive = false;
                        GONE.store(true, Ordering::Relaxed);
                        let last: Vec<String> = slots[n - 63..=n]
                            .iter()
                            .filter_map(|&i| crate::descriptor::view(heap.handle(i)?).map(|v| format!("{i}: {v:?}")))
                            .map(|s| s.chars().take(200).collect())
                            .collect();
                        tracing::error!(why, slot = index, "host device: removed while buffer views of the heap were made; one of: {last:#?}");
                        crate::host::log_removal_context();
                    }
                    // The copy the slot shows (`buffer_copy`), not the one
                    // the view's range alone would find.
                    let picked = crate::descriptor::host::buffer_copy_watched(view);
                    // A slot made of a record that names the same view still shows the
                    // copy it was made from: where the copy found now is a slice of a
                    // packed slab and the slot shows another slice (or buffer), the slot
                    // is made again from it, else its reads would miss what is brought up
                    // to date below.
                    if let Some((Some(((shadow, ..), _)), _)) = &picked
                        && shadow.direct_lease().is_some()
                        && host.shows_copy(index, shadow) == Some(false)
                    {
                        host.remake(index, handle, crate::descriptor::host::By::Draw);
                    }
                    picked.map(|(found, watch)| {
                        let copy = found.map(|((shadow, address, len), _)| {
                            #[cfg(feature = "diagnostics")]
                            if host.shows(index, &shadow.buffer) == Some(false) {
                                HEAP_VIEWS_ELSEWHERE.fetch_add(1, Ordering::Relaxed);
                            }
                            (shadow.shared(), address, address + len)
                        });
                        Picked { copy, watch, entry: crate::descriptor::entry_at(handle) }
                    })
                }
                _ => None,
            };
            #[cfg(feature = "diagnostics")]
            if let Some((written, seq_then, ended_then)) = swept
                && let before = picks.slots.get(&index)
                && let Some(what) = Picks::unheard(before, view.is_some(), now.as_ref())
                && !written
            {
                // Named since the pass began, for the next pass: by a
                // change of the copies of its memory, or by a release that
                // ended its view. (A log that lost some counts as naming.)
                let watches = [before.map(|p| p.watch), now.as_ref().map(|p| p.watch)];
                let changed = crate::descriptor::stage::changes_in(seq, seq_then).is_none_or(|told| {
                    let told = joined(told);
                    watches.iter().flatten().any(|watch| meets(&told, *watch))
                });
                let released = crate::descriptor::ended_in(ended, ended_then)
                    .is_none_or(|gone| before.and_then(|p| p.entry).is_some_and(|entry| gone.contains(&entry)));
                if !changed && !released {
                    HEAP_SWEEP_FOUND[what].fetch_add(1, Ordering::Relaxed);
                    static SAID: AtomicU64 = AtomicU64::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 32 {
                        const WHAT: [&str; 5] = [
                            "its view had ended",
                            "its memory has no copy any more",
                            "its memory has a copy where it had none",
                            "its memory has another copy",
                            "its view reads another range of the same copy",
                        ];
                        let text: String =
                            view.as_ref().map(|v| format!("{v:?}")).unwrap_or_default().chars().take(200).collect();
                        tracing::warn!(
                            slot = index,
                            found = WHAT[what],
                            watched = ?before.map(|p| format!("{:#x}..{:#x}", p.watch.0, p.watch.1)),
                            entry = ?before.and_then(|p| p.entry),
                            view = %text,
                            "buffer views picked by index: the sweep found a slot changed that no event had named (the \
                             first 32 are said)"
                        );
                    }
                }
            }
            picks.update(index, now);
        }
        drop(looks);
        // Per host copy, the span its picked views cover ([`Picks`]' own).
        let views = picks.views;
        let spans = picks.published_spans();
        // Refresh can defer work on the list. Let heap destruction acquire
        // HEAP_PICKS independently of that work.
        drop(kept);
        // Memory that is not write-watched is copied whole by every refresh
        // (and must be refreshed every frame so streamed geometry is never
        // drawn from stale buffers). Each copy tracks its own monotonic
        // last-refreshed frame stamp (`Shadow::whole_due`) so an unwatched
        // copy is refreshed at most once per strictly newer frame without
        // keeping a map of past copy IDs.
        for (shadow, from, to) in spans.iter() {
            if shadow.unwatched() && !shadow.whole_due(frame) {
                continue;
            }
            shadow.refresh(list, *from, to - from, Ask::sized(Who::HeapViews, to - from));
        }
        pass.finish();
        HEAP_PASS_VIEWS[0].fetch_add(slots.len() as u64, Ordering::Relaxed);
        HEAP_PASS_VIEWS[1].fetch_add(spans.len() as u64, Ordering::Relaxed);
        crate::thinhitch::heap_pass_looked(slots.len(), spans.len(), all);
        HEAP_BUFFER_PASSES.fetch_add(1, Ordering::Relaxed);
        HEAP_BUFFER_MICROS.fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        static LOGGED: AtomicU64 = AtomicU64::new(0);
        // The first pass and every growth of the set by half.
        let seen = LOGGED.load(Ordering::Relaxed);
        if u64::from(views) > seen + seen / 2 {
            LOGGED.store(u64::from(views), Ordering::Relaxed);
            tracing::debug!(
                slots = slots.len(),
                views,
                copies = spans.len(),
                mb = spans.iter().map(|s| s.2 - s.1).sum::<u64>() >> 20,
                ms = started.elapsed().as_millis(),
                "buffer views picked by index: those of the heap made ready"
            );
        }
        Some(gpu)
    }

    /// For the frame listing, after a dropped dispatch's line: its group
    /// counts and the compute root arguments it was recorded with (root
    /// constants as hex dwords, root views with the title buffer they
    /// point into). A program that does not translate has no bindings to
    /// list; these say which memory it would have read and written.
    #[cfg(feature = "diagnostics")]
    fn list_dropped_roots(&self, list: &HostList, groups: Option<[u32; 3]>) {
        crate::capture::op(list as *const _ as usize, || {
            use std::fmt::Write;
            let mut text = dropped_root_heading(groups);
            for (slot, root) in self.compute.iter().enumerate() {
                match root {
                    Root::None => {}
                    Root::Table(a) => {
                        let _ = write!(text, " {slot}=table {a:#x}");
                    }
                    // 2026-12-15. Preserve the existing diagnostic format.
                    Root::Four(v) => { let _ = write!(text, " {slot}=constants {v:x?}"); }
                    Root::Inline(n, v) => {
                        let _ = write!(text, " {slot}=constants {:x?}", &v[..usize::from(*n)]);
                    }
                    Root::Constants(v) => {
                        let _ = write!(text, " {slot}=constants {:x?}", &v[..v.len().min(48)]);
                    }
                    Root::View(a, size) => {
                        let _ = write!(text, " {slot}=view {a:#x}");
                        if *size != 0 {
                            let _ = write!(text, " of {size} bytes");
                        }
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

    /// Diagnostics: a draw, dispatch or indirect execution was recorded
    /// into `list` (`compute`: with the compute roots). Its unordered access
    /// views ([`State::view_keys`]) are compared with those bound earlier in
    /// the host list (`crate::barriers` counts):
    /// - `indirect`, an indirect execution of the title's record: `None`
    ///   when clamped, else the record's range. As
    ///   [`crate::barriers::Execution`] has it: the record in a view bound
    ///   earlier in the list, and
    ///   whether a title barrier ordering execute-indirect stands after the
    ///   last such bind; or bound nowhere earlier in it.
    /// - Whether a command that may store bound one of the views earlier in
    ///   the list with no barrier call since: on the host nothing orders the
    ///   two (texture transitions the layer records at binds are not
    ///   counted as barrier calls: an upper bound).
    #[cfg(feature = "diagnostics")]
    fn note_views(&mut self, list: &HostList, compute: bool, indirect: Option<Option<(u64, u64)>>) {
        let (calls, ordering) = crate::barriers::epochs(list);
        let id = list.id();
        let mut views = std::mem::take(&mut self.views);
        if views.list != id {
            views.bound.clear();
            views.indirect = false;
            views.list = id;
        }
        views.keys.clear();
        let stores = self.view_keys(compute, &mut views.keys);
        if let Some(record) = indirect {
            use crate::barriers::Execution;
            let first = !std::mem::replace(&mut views.indirect, true);
            let e = match record {
                None => Execution::Clamped,
                Some((at, len)) => {
                    let r = ViewKey::Range(at, at.saturating_add(len.max(1)));
                    match views.bound.iter().filter(|b| b.key.meets(&r)).map(|b| b.ordering).max() {
                        Some(last) => Execution::Bound(last < ordering),
                        None => Execution::Elsewhere,
                    }
                }
            };
            crate::barriers::execution(e, first);
        }
        if views.keys.iter().any(|k| views.bound.iter().any(|b| b.stored == Some(calls) && b.key.meets(k))) {
            crate::barriers::unordered(indirect.is_some());
        }
        let Views { bound, keys, .. } = &mut views;
        for k in keys.iter() {
            match bound.iter_mut().find(|b| b.key == *k) {
                Some(b) => {
                    b.ordering = ordering;
                    if stores {
                        b.stored = Some(calls);
                    }
                }
                None => bound.push(Bound { key: *k, ordering, stored: stores.then_some(calls) }),
            }
        }
        self.views = views;
    }

    /// Diagnostics: the unordered access views the bound pipeline's stages
    /// name, into `keys`: root views by the title's address and the size
    /// its setter stored (4 bytes when none), the first view of each table
    /// entry the program reads as unordered access (buffers by the range
    /// they view, textures by resource); the layer's own slots and the views
    /// a program picks from the heap by index are not seen. Whether a stage
    /// may store.
    #[cfg(feature = "diagnostics")]
    fn view_keys(&self, compute: bool, keys: &mut Vec<ViewKey>) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let roots = self.roots_ref(compute);
        let mut stores = false;
        for stage in &p.stages {
            let t = stage.translated();
            stores |= t.stores || t.stores_images;
            for &(slot, _) in &stage.root_uavs {
                if slot >= cmac_shader::emit::sites::SLOT_RTAS {
                    continue;
                }
                if let Some(&Root::View(address, size)) = roots.get(usize::from(slot)) {
                    keys.push(ViewKey::Range(address, address.saturating_add(size.max(4))));
                }
            }
            for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind == ResourceType::Uav) {
                let Some(&Root::Table(table)) = roots.get(usize::from(u.slot)) else {
                    continue;
                };
                let Some(view) = crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) else {
                    continue;
                };
                let key = match (crate::descriptor::host::buffer_range(&view), &view) {
                    (Some((at, len)), _) => ViewKey::Range(at, at.saturating_add(len.max(1))),
                    (None, View::Unordered(r, _, desc)) => match crate::resource::buffer_bytes(*r as This) {
                        Some((base, size)) if desc.is_none() => {
                            ViewKey::Range(base as u64, (base as u64).saturating_add(size.max(1)))
                        }
                        _ => ViewKey::Texture(*r),
                    },
                    (None, View::Placed(true, _, desc)) => {
                        ViewKey::Texture((u64::from(desc[10]) | u64::from(desc[11]) << 32) as usize)
                    }
                    _ => continue,
                };
                keys.push(key);
            }
        }
        stores
    }

    /// 2026-12-25, `CMAC_CUT_DIAG` (PO-K3, a measurement): the compute root arguments as the title
    /// set them, with the title memory at root views and tables (`crate::cutdiag::bake`).
    fn cut_inputs(&self) -> Vec<crate::cutdiag::bake::Input> {
        use crate::cutdiag::bake::{Input, TABLE_BYTES, VIEW_BYTES, title_bytes};
        self.compute
            .iter()
            .map(|r| match r {
                Root::None => Input::None,
                Root::Table(at) => Input::Table(*at, title_bytes(*at, TABLE_BYTES)),
                Root::Constants(words) => Input::Words(words.clone()),
                Root::Inline(n, words) => Input::Words(words[..usize::from(*n).min(3)].to_vec()),
                Root::Four(words) => Input::Words(words.to_vec()),
                Root::View(at, _) => Input::View(*at, title_bytes(*at, VIEW_BYTES)),
            })
            .collect()
    }

    /// The textures the bound compute program writes (its table UAVs that are textures with a host copy), as
    /// [`Draw::bake_parts`]' UAV branch finds them. For Mud-Vision's screen shadow mask (`shadow::mask::at_dispatch`).
    fn written_textures(&self, t: &crate::pipeline::Translated) -> Vec<std::sync::Arc<crate::resource::HostTexture>> {
        let mut out = Vec::new();
        for (slot, r) in self.compute.iter().enumerate() {
            let Root::Table(table) = r else { continue };
            for u in t.used.iter().filter(|u| usize::from(u.slot) == slot && u.root == RootType::Table && u.kind == ResourceType::Uav) {
                let handle = table + u64::from(u.table_offset_dwords) * 4;
                if let Some(View::Unordered(r, _, desc)) = crate::descriptor::view(handle)
                    && crate::resource::buffer_bytes(r as This).is_none()
                    && desc.is_none_or(|d| d[1] != 1)
                    && let Some(c) = crate::resource::host_copy_made(r as This)
                {
                    out.push(c);
                }
            }
        }
        out
    }

    /// 2026-12-25, `CMAC_AMD_BAKE_PROBE` (PO-K3, a measurement): what a watched bake reads and
    /// writes, from the program's own list of the entries it uses (`crate::bakeprobe`): the group
    /// counts, root constants, the bytes of each buffer view it reads (up to the end of its fixed
    /// reads where it has no computed one, else the whole view and its size), its destination
    /// (the record and the host texture), or a reason it is not followed. And the destination's
    /// host texture (0: none known).
    fn bake_parts(&self, t: &crate::pipeline::Translated, groups: [u32; 3]) -> (Vec<crate::bakeprobe::Part>, usize) {
        use crate::bakeprobe::{
            CARDS_OWN, MOST_BYTES, NO_VIEW, OTHER_KIND, Part, ROOT_VIEW, SHORT_VIEW, STORES, TOO_BIG, UAV_BUFFER,
            UNREADABLE,
        };
        let bytes = |at: u64, n: u64| {
            let mut b = vec![0u8; n as usize];
            (at != 0 && crate::host::read_title(at as *const u8, &mut b)).then_some(b)
        };
        let mut parts = vec![Part::Words(groups.to_vec())];
        let mut dest = 0usize;
        if t.stores || t.stores_by_address {
            parts.push(Part::Unknown(STORES));
        }
        for (slot, r) in self.compute.iter().enumerate() {
            let used = || t.used.iter().filter(move |u| usize::from(u.slot) == slot);
            match r {
                Root::None => {}
                Root::Constants(words) => parts.push(Part::Words(words.clone())),
                Root::Inline(n, words) => parts.push(Part::Words(words[..usize::from(*n).min(3)].to_vec())),
                Root::Four(words) => parts.push(Part::Words(words.to_vec())),
                Root::View(..) => {
                    if used().next().is_some() {
                        parts.push(Part::Unknown(ROOT_VIEW));
                    }
                }
                Root::Table(table) => {
                    for u in used().filter(|u| u.root == RootType::Table) {
                        let handle = table + u64::from(u.table_offset_dwords) * 4;
                        let Some(view) = crate::descriptor::view(handle) else {
                            parts.push(Part::Unknown(NO_VIEW));
                            continue;
                        };
                        match u.kind {
                            ResourceType::Uav => {
                                let texture = match &view {
                                    View::Unordered(r, _, desc)
                                        if crate::resource::buffer_bytes(*r as This).is_none() && desc.is_none_or(|d| d[1] != 1) =>
                                    {
                                        crate::resource::host_copy_made(*r as This)
                                    }
                                    View::Placed(true, resource, _) if resource[0] != 1 => None,
                                    _ => {
                                        parts.push(Part::Unknown(UAV_BUFFER));
                                        continue;
                                    }
                                };
                                let record = bytes(handle, u64::from(u.dwords.max(1)) * 4).unwrap_or_default();
                                let pooled = texture.as_ref().is_some_and(|c| crate::poolheap::pooled(&c.texture));
                                dest = texture.as_ref().map_or(0, |c| c.texture.as_raw() as usize);
                                parts.push(Part::Dest(record, dest, pooled));
                            }
                            ResourceType::Srv | ResourceType::Cbv => {
                                let range = match &view {
                                    View::Constant(at, size) => Some((*at, u64::from(*size))),
                                    View::Shader(r, None) => crate::resource::buffer_bytes(*r as This).map(|(p, n)| (p as u64, n)),
                                    v => crate::descriptor::host::buffer_range(v),
                                };
                                let Some((at, len)) = range else {
                                    parts.push(Part::Unknown(OTHER_KIND));
                                    continue;
                                };
                                // The end of its fixed reads, where it has no read at a computed offset.
                                let fixed = t
                                    .host
                                    .constant_reads
                                    .iter()
                                    .find(|c| usize::from(c.0) == slot && c.1 == u.table_offset_dwords && c.3 == 0)
                                    .map(|c| u64::from(c.2));
                                let (n, size) = match fixed {
                                    Some(end) if end > len => {
                                        parts.push(Part::Unknown(SHORT_VIEW));
                                        continue;
                                    }
                                    Some(end) => (end, None),
                                    None if len > MOST_BYTES => {
                                        parts.push(Part::Unknown(TOO_BIG));
                                        continue;
                                    }
                                    None => (len, Some(len)),
                                };
                                if crate::heapfeed::touches_cards_own(at, n) {
                                    parts.push(Part::Unknown(CARDS_OWN));
                                    continue;
                                }
                                match bytes(at, n) {
                                    Some(b) => parts.push(Part::Read(size, b)),
                                    None if n == 0 => parts.push(Part::Read(size, Vec::new())),
                                    None => parts.push(Part::Unknown(UNREADABLE)),
                                }
                            }
                            _ => parts.push(Part::Unknown(OTHER_KIND)),
                        }
                    }
                }
            }
        }
        (parts, dest)
    }

    /// Runs a dispatch on the host. `threads`: x, y and z count threads
    /// (`DispatchX` with the hardware's `USE_THREAD_DIMENSIONS`), else
    /// thread groups.
    pub(crate) fn dispatch(&mut self, list: &HostList, x: u32, y: u32, z: u32, threads: bool) {
        // (2026-12-18, `CMAC_DISPATCH_TIMES`: said when it ends, if it took long.)
        let _slow = slow::begin("dispatch", self.pipeline);
        if crate::pipeline::is_skipped(self.pipeline as This) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return;
        }
        // The console's structure builder never runs (`crate::bvh`): reached only with its
        // calls not hooked.
        if crate::pipeline::is_builder(self.pipeline as This) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            once!("ray-tracing structure builder: a stage of the console's is dispatched (its calls are not hooked), not run");
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_why_of(
                self.pipeline as This,
                "a stage of the console's ray-tracing structure builder, which never runs".to_owned(),
            );
            return;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            once!(
                pipeline = format_args!("{:#x}", self.pipeline),
                "dispatch: dropped, no host pipeline"
            );
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_drop(self.pipeline as This);
                self.list_dropped_roots(list, Some([x, y, z]));
            }
            return;
        };
        if !p.compute {
            once!("dispatch: dropped, with a graphics pipeline");
            return;
        }
        // Beer RR (`crate::rrraw`): the raw sibling in the place of one of its five programs. One load without it.
        let raw = if crate::rrraw::armed() && x != 0 && y != 0 && z != 0 { self.raw_dispatch(p) } else { None };
        let p = raw.as_ref().and_then(|raw| raw.sibling).unwrap_or(p);
        // The self-tuning's siblings (`crate::tune::siblings`, 2026-12-23): `p` is bound, `hooks` is what runs today,
        // which the hooks after the dispatch read. With no sibling made in the run both are `pick`'s, as before.
        let picked = inline_bind::pick_dispatch(p, raw.is_some());
        let (p, hooks) = (picked.p, picked.hooks);
        crate::vodka077::sun_zones_runs(p);
        if hooks.hair_resolve {
            self.note_hair_tables();
        }
        // 2026-12-22, `CMAC_DEEP_BARRIERS`: the title's barriers held back are recorded for a dispatch,
        // and what they give the graphics shaders waits for the first command after it.
        let dispatching = list.list.dispatching();
        // (Speed plan p09-a4(ii), CMAC_AMD_SHADOW_TWIN_SKIP on AMD: the depth copy's held twin copy in left out.)
        // (audit P3: its arguments are worked out only when the switch is on.)
        let shadow = crate::amd_speed::twin_frame::shadow_skip::asked_on() && crate::amd_speed::twin_frame::shadow_skip::arm(
            list as *const HostList as usize,
            hooks.stages.first().map(|s| s.shader.hash.as_str()),
            p.stages.first().map(|s| s.shader.hash.as_str()),
            p.stages.first().and_then(|s| s.translated().threads),
            raw.is_none() && picked.check.is_none(),
            stream::depth_read_sticky(),
            if threads { groups_of(hooks, [x, y, z]) } else { [x, y, z] },
        );
        // (`CMAC_THIN_HITCH_MS`, a measurement, for diagnosis: the parts of a slow dispatch, 2026-12-18.)
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Bind);
        let bound = self.bind(list, p, true);
        drop(timed);
        // (Speed plan p09-a4(ii): settled after the bind; a failed bind records the held copies as before.)
        for due in crate::amd_speed::twin_frame::shadow_skip::bound(shadow, bound) {
            list.twin_in_late(due);
        }
        if !bound {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.observe_rr_dispatch(list, hooks);
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Call);
        let asked = [x, y, z];
        let mut groups = if threads { groups_of(hooks, asked) } else { asked };
        // (2026-12-30, `CMAC_DISPATCH_CAP`: a runaway dispatch of the one program held to a card's
        // limits runs with no group.)
        if !crate::indirect::cap::fits(groups) && crate::indirect::PipelineFlags::of(hooks).capped {
            crate::indirect::cap::left_out("a direct");
            groups = [0; 3];
        }
        let [x, y, z] = groups;
        // (Speed plan p09-a0, CMAC_AMD_W0_COUNTERS on AMD: does ec982aaa's grid cover its destination.)
        if let Some(stage) = hooks.stages.first()
            && crate::amd_speed::twin_frame::census::depth_copy(&stage.shader.hash)
        {
            let (_, dest) = self.bake_parts(stage.translated(), [x, y, z]);
            crate::amd_speed::twin_frame::census::depth_copy_dispatched(dest, [x, y, z], stage.translated().threads);
        }
        // (2026-12-25, `CMAC_CUT_DIAG`, a measurement for PO-K3: a watched program's inputs.)
        if crate::cutdiag::on()
            && let Some(program) = hooks.stages.first().and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok())
            && crate::cutdiag::bake::watched(program)
        {
            crate::cutdiag::bake::dispatched(program, &self.cut_inputs(), [x, y, z]);
        }
        // (2026-12-25, `CMAC_AMD_BAKE_PROBE`, a measurement for PO-K3: the bytes a watched bake reads.)
        if crate::bakeprobe::on()
            && let Some(stage) = hooks.stages.first()
            && let Some(program) = u64::from_str_radix(&stage.shader.hash, 16).ok()
            && crate::bakeprobe::watched(program)
        {
            let (parts, dest) = self.bake_parts(stage.translated(), [x, y, z]);
            crate::bakeprobe::baked(program, &parts, dest);
        }
        // (Mud-Vision `CMAC_AMD_MUDVISION_SHADOW_MASK`, AMD only: the title's screen shadow mask program's written
        // textures, for the copy after its list (`gdfg::mudvision::shadow::mask`). One switch read without it.)
        if crate::gdfg::mudvision::config().shadow_mask
            && crate::gdfg::mudvision::shadow::mask::wanted()
            && let Some(stage) = hooks.stages.first()
            && let Some(program) = u64::from_str_radix(&stage.shader.hash, 16).ok()
            && crate::gdfg::mudvision::shadow::mask::is_mask_program(program)
        {
            let written = self.written_textures(stage.translated());
            crate::gdfg::mudvision::shadow::mask::at_dispatch(list as *const HostList as usize, program, &written);
        }
        #[cfg(feature = "diagnostics")]
        if threads {
            let all = |n: [u32; 3]| n.iter().map(|n| u64::from(*n)).product();
            crate::list::note_dispatch_x(all(asked), all([x, y, z]));
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| self.op_text(format!("dispatch {x}x{y}x{z}"), true));
        #[cfg(not(feature = "diagnostics"))]
        list.note_program(|| self.program_text("dispatch"));
        #[cfg(feature = "diagnostics")]
        let recorded = self.record_before(list, true, || format!("dispatch {x}x{y}x{z}"));
        match picked.check {
            // B3's shadow check (`draw/check.rs`): the sibling (or the original itself, the twin check) runs on
            // saved outputs, they are put back, then the game's own dispatch runs exactly as today.
            Some(check) => {
                let variant = check.sibling.unwrap_or(p);
                let begun =
                    self.check_begin(list, p, &variant.pso, &variant.root, check.ask, &mut |s: &mut State| s.run_groups(list, p, x, y, z));
                self.run_groups(list, p, x, y, z);
                if let Some(begun) = begun {
                    self.check_finish(list, begun);
                }
            }
            None => {
                // B4: the duel's two timestamps around the program under test, or the listing's (1 list in 16);
                // after what is held back is recorded. One load each with nothing running.
                let timed_pair = match picked.ticket {
                    Some(ticket) => {
                        let _ = &*list.list;
                        crate::cardzones::duel::before(list, &ticket);
                        true
                    }
                    None if crate::cardzones::duel::listing() => {
                        let program = hooks.stages.first().and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()).unwrap_or(0);
                        let _ = &*list.list;
                        crate::cardzones::duel::list_before(list, program);
                        true
                    }
                    None => false,
                };
                self.run_groups(list, p, x, y, z);
                if timed_pair {
                    crate::cardzones::duel::after(list);
                }
            }
        }
        drop(dispatching);
        drop(timed);
        // (`CMAC_CARD_TIMES`: the dispatch and its groups under its mark, 2026-12-23.)
        crate::cardzones::work(list, || {
            crate::cardzones::Work::Dispatch([x, y, z], hooks.stages.first().and_then(|s| s.translated().threads))
        });
        let _timed = crate::thinhitch::part(crate::thinhitch::Part::After);
        slow::mark(slow::CALL);
        // 2026-12-17. Count one logical dispatch even if the group range was split.
        if let Some((pass, hit)) = self.gi_bind.take() && x != 0 && y != 0 && z != 0 {
            gi::recorded(pass, hit, false);
        }
        self.keep_rr_water(list, hooks);
        // The light estimate for ray tracing Off (2026-12-06, `crate::light`), for players
        // who cannot use ray tracing. It binds its own root signature, pipeline and heap, so the title's are set
        // again at the next bind. Ray tracing on: none of it runs (only the green speck
        // scrub below, 2026-12-08).
        if crate::rt::off() {
            let roots = self.roots_ref(true);
            let table = |param: u8| match roots.get(usize::from(param)) {
                Some(&Root::Table(t)) => Some(t),
                _ => None,
            };
            if crate::light::after_dispatch(list, hooks, table) {
                self.after_foreign(list);
            }
        } else {
            // Ray tracing on (2026-12-08, screenshots with
            // acid-green specks on leaf edges and hair): only the
            // scrub of those specks after the diffuse resolve, when asked for
            // (`crate::light::scrub_after`, `CMAC_LIGHT_AMBIENT_CHROMA_SCRUB`).
            let roots = self.roots_ref(true);
            let table = |param: u8| match roots.get(usize::from(param)) {
                Some(&Root::Table(t)) => Some(t),
                _ => None,
            };
            // (And of the purple in the light smoke takes, 2026-12-25: `crate::light::smoke`.)
            if crate::light::scrub_after(list, hooks, &table) || crate::light::smoke::after(list, hooks, &table) {
                self.after_foreign(list);
            }
        }
        if let Some(raw) = &raw {
            self.raw_dispatched(list, raw);
        }
        #[cfg(feature = "diagnostics")]
        crate::passrec::after(list, recorded);
        #[cfg(feature = "diagnostics")]
        self.note_views(list, true, None);
        count_dispatch();
    }

    /// The host `Dispatch` of `x` × `y` × `z` groups of bound pipeline `p`: in parts where its program takes the number
    /// of its first group and `x` is more than the host runs in one dimension. Shared by the dispatch and B3's shadow
    /// check, which runs it once more for the variant (2026-12-23).
    fn run_groups(&mut self, list: &HostList, p: &HostPipeline, x: u32, y: u32, z: u32) {
        match group_base(p) {
            Some((param, dword)) if x > crate::indirect::PART => {
                // More than the host runs in one dimension: in parts.
                // SAFETY: an open list with everything set; the parameter
                // and dword are the pipeline's.
                unsafe {
                    let mut base = 0;
                    while base < x {
                        list.list.SetComputeRoot32BitConstant(param, base, dword);
                        list.list.Dispatch((x - base).min(crate::indirect::PART), y, z);
                        base += crate::indirect::PART;
                    }
                    list.list.SetComputeRoot32BitConstant(param, 0, dword);
                }
                self.sent.forget(true, param);
            }
            // SAFETY: an open list with everything set.
            _ => unsafe { list.list.Dispatch(x, y, z) },
        }
    }

    // There the token is taken inside the bind and the sibling is another state object of the same pipeline; here the
    // sibling is a pipeline of its own, picked before the bind.
    /// The view at dword `dwords` of the root table at `slot`, a texture placed there as itself.
    fn raw_view(&self, compute: bool, slot: usize, dwords: u64) -> Option<View> {
        let view = self.table_view(compute, u8::try_from(slot).ok()?, u32::try_from(dwords).ok()?)?;
        Some(crate::descriptor::host::placed_texture(&view).unwrap_or(view))
    }

    /// What a dispatch of `p` is to the raw chain: none for a program it does not follow.
    fn raw_dispatch(&self, p: &HostPipeline) -> Option<RawDispatch> {
        use crate::rrraw::state::{self, Token};
        let Some(crate::pipeline::raw::Part::Compute(program)) = p.raw else { return None };
        let boot = state::role_of(program).and_then(|_| state::boot_frame());
        let token = if state::program_bit(program) == 0 {
            Token::STOCK
        } else {
            boot.map_or_else(
                || crate::rrraw::bind_token(program, &|slot, dwords| self.raw_view(true, slot, dwords)),
                |frame| frame.token,
            )
        };
        Some(RawDispatch { program, token, boot, sibling: crate::pipeline::raw::bound(program, token) })
    }

    /// After the dispatch that was bound as `raw` says.
    fn raw_dispatched(&mut self, list: &HostList, raw: &RawDispatch) {
        if crate::rrraw::state::program_bit(raw.program) != 0 {
            crate::pipeline::raw::executed(list, raw.program, raw.token, raw.boot, raw.sibling.is_some());
        }
        if crate::rrraw::dispatched(list, raw.program, &|slot, dwords| self.raw_view(true, slot, dwords), raw.boot) {
            self.after_foreign(list);
        }
    }

    /// After a draw of three vertices: the drawn form of the reflection trace.
    fn raw_trace_drawn(&self, list: &HostList) {
        if crate::pipeline::host_pipeline(self.pipeline as This).is_some_and(|p| p.raw == Some(crate::pipeline::raw::Part::Trace)) {
            let viewport = self.viewports.first().map(|v| [v.TopLeftX, v.TopLeftY, v.Width, v.Height]);
            crate::rrraw::trace_drawn(list, viewport, &|slot, dwords| self.raw_view(false, slot, dwords));
        }
    }

    /// With the pass recorder on (`crate::passrec`), before an execution of
    /// the bound pipeline (`what`: the command as recorded): what it reads
    /// is recorded, and what [`crate::passrec::after`] copies of what it
    /// writes.
    #[cfg(feature = "diagnostics")]
    fn record_before(&self, list: &HostList, compute: bool, what: impl FnOnce() -> String) -> Option<crate::passrec::Token> {
        if !crate::passrec::on() {
            return None;
        }
        let p = crate::pipeline::host_pipeline(self.pipeline as This)?;
        let (targets, depth): (&[usize], _) =
            if compute { (&[], None) } else { (&self.targets, Some((self.depth, self.depth_state != DEPTH_READ))) };
        crate::passrec::before(list, p, what, || self.record_views(p, compute), targets, depth)
    }

    /// The views the tables of `p`'s stages name, as the title's records
    /// have them now: each table's entries the stage names and those it
    /// picks by a root constant (a range of several views is named by its
    /// first; a view the program reaches by a heap index it computes is not
    /// here).
    #[cfg(feature = "diagnostics")]
    fn record_views(&self, p: &HostPipeline, compute: bool) -> Vec<crate::passrec::Named> {
        let roots = self.roots_ref(compute);
        let mut out = Vec::new();
        for stage in &p.stages {
            for table_plan in &stage.plan.tables {
                let Some(&Root::Table(table)) = roots.get(usize::from(table_plan.slot)) else {
                    continue;
                };
                let mut entries: Vec<u32> = table_plan
                    .named
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| n.is_some())
                    .map(|(k, _)| k as u32)
                    .collect();
                for index in &table_plan.indexed {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    entries.push(index.byte_offset.wrapping_add(constant << index.shift) / 32);
                }
                entries.sort_unstable();
                entries.dedup();
                for k in entries.into_iter().filter(|&k| k < LIST_MOST) {
                    if let Some(view) = crate::descriptor::view(table + u64::from(k) * 32) {
                        out.push(crate::passrec::Named { stage: stage.shader.stage, slot: table_plan.slot, entry: k, view });
                    }
                }
            }
        }
        out
    }

    /// Before a draw in a frame whose targets are dumped: the grid of
    /// pixels of its first target (`capture::probe_cells`), read now or as
    /// the draw before it on this list left it. With the draw's line in the
    /// frame's operations, for [`State::cells_after`].
    #[cfg(feature = "diagnostics")]
    fn cells_before(&self, list: &HostList) -> Option<(u64, usize, u64)> {
        let target = *self.targets.first()?;
        let texture = crate::resource::host_made(target as This)?;
        let (on, of, slot) = CELLS_READ.with(std::cell::Cell::get);
        let before = if on == std::ptr::from_ref(list) as usize && of == target {
            slot
        } else {
            crate::capture::probe_cells(&list.list, texture)?
        };
        Some((crate::capture::last_op(), target, before))
    }

    /// After the draw [`State::cells_before`] was called for: reads the
    /// grid again and notes the two for the frame's `frame-<n>-cells.txt`.
    #[cfg(feature = "diagnostics")]
    fn cells_after(&self, list: &HostList, before: Option<(u64, usize, u64)>) {
        CELLS_READ.with(|c| c.set((0, 0, 0)));
        let Some((op, target, before)) = before else { return };
        let Some(texture) = crate::resource::host_made(target as This) else { return };
        let Some(after) = crate::capture::probe_cells(&list.list, texture) else { return };
        crate::capture::cells_of_draw(op, target, before, after);
        CELLS_READ.with(|c| c.set((std::ptr::from_ref(list) as usize, target, after)));
    }

    /// With `CMAC_DUMP_DRAW_BYTES`, in a frame whose targets are dumped,
    /// after the draw's line in the frame's operations and before the draw:
    /// for each stage whose hash the switch names, the views its program
    /// reads, with where the host holds each one's bytes, to
    /// `capture::draw_bytes` (`frame-<n>-bytes.txt`).
    ///
    /// `arguments`: an indirect execution's record, read with the first
    /// named stage. Of a dispatch only that is read.
    #[cfg(feature = "diagnostics")]
    fn draw_bytes(&self, list: &HostList, arguments: Option<crate::capture::ByteView>) {
        let Some(wanted) = crate::capture::bytes_wanted() else { return };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else { return };
        let mut arguments = arguments;
        // (The draw's line: the dump's own wait adds one.)
        let op = crate::capture::last_op();
        for stage in &p.stages {
            let hash = stage.shader.hash.to_ascii_lowercase();
            let mut entries = wanted.iter().filter(|w| hash.starts_with(w.hash.as_str())).peekable();
            if entries.peek().is_none() {
                continue;
            }
            let follows: Vec<&crate::capture::Follow> = entries.flat_map(|w| &w.follows).collect();
            let (notes, mut views) = if p.compute {
                (vec!["a dispatch: only its arguments are read".to_owned()], Vec::new())
            } else {
                self.bytes_of(stage, &follows)
            };
            if let Some(arguments) = arguments.take() {
                views.insert(0, arguments);
            }
            crate::capture::draw_bytes(list, op, stage.shader.hash.clone(), notes, views);
        }
    }

    /// [`State::draw_bytes`] for one stage of a draw: lines for what is not
    /// read, and the views to read (each with its name in the op record,
    /// its title address, and the host buffer and offset holding its bytes
    /// as the bind found them, or why none is read). Then, per follow, the
    /// source's word and the target's bytes at the offset it gives, or the
    /// bytes of the view its heap pick names.
    #[cfg(feature = "diagnostics")]
    fn bytes_of(
        &self,
        stage: &crate::pipeline::host::Stage,
        follows: &[&crate::capture::Follow],
    ) -> (Vec<String>, Vec<crate::capture::ByteView>) {
        use crate::capture::ByteView;
        // The host buffer, the offset in it, what it is, and the bytes of
        // it from there that hold the view's memory; or why none is read.
        type Host = Result<(ID3D12Resource, u64, String, u64), String>;
        let t = stage.translated();
        let mut notes = Vec::new();
        if t.host.root_srvs.contains(&cmac_shader::emit::SLOT_MEMORY) {
            notes.push("reads title memory by address too: those reads are not listed".to_owned());
        }
        if t.host.root_srvs.contains(&cmac_shader::emit::SLOT_STRIDES) {
            notes.push("picks buffers from the view heap by index too: only those user data names are listed".to_owned());
        }
        // A host copy at a title address: its buffer and the address's
        // offset there.
        let copy_at = |s: &crate::shadow::Shadow, address: u64| -> (ID3D12Resource, u64, String, u64) {
            // SAFETY: a live buffer.
            let base = unsafe { s.buffer.GetGPUVirtualAddress() };
            let what = format!("copy {} {}", s.id(), s.placement());
            (s.buffer.clone(), s.gpu(address) - base, what, s.left(address))
        };
        // A buffer view's host bytes: the copy the slot's making finds.
        let buffer_view = |view: &View| -> Option<(u64, u64, Host)> {
            let (address, len) = crate::descriptor::host::buffer_range(view)?;
            let host = match crate::descriptor::host::buffer_copy(view) {
                Some((s, a, _)) => Ok(copy_at(&s, a)),
                None if len == 0 => Err("an empty view".to_owned()),
                None => Err("no host copy".to_owned()),
            };
            Some((address, len, host))
        };
        // (name, title address, view bytes if known, host)
        let mut base: Vec<(String, u64, Option<u64>, Host)> = Vec::new();
        for (views, what) in [(&stage.root_cbvs, "cbv"), (&stage.root_srvs, "srv"), (&stage.root_uavs, "uav")] {
            for &(slot, _) in views {
                if slot >= cmac_shader::emit::sites::SLOT_RTAS {
                    continue;
                }
                let name = format!("root{slot} {what}");
                let Some(&Root::View(address, size)) = self.roots_ref(false).get(usize::from(slot)) else {
                    notes.push(format!("{name}: not set"));
                    continue;
                };
                if crate::shadow::in_null_page(address) {
                    notes.push(format!("{name} {address:#x}: a null address (a buffer of zeros)"));
                    continue;
                }
                let block = self
                    .upload_blocks
                    .iter()
                    .find(|b| b.start <= address && address - b.start < b.len);
                let host: Host = match block {
                    // A view inside a block the list handed out: the
                    // block's bytes in the list's upload memory.
                    Some(UploadBlock { start, len, copy: Some((buffer, offset, gpu)) })
                        if what != "uav" && (what == "srv" || (gpu + address - start) % 256 == 0) =>
                    {
                        let into = address - start;
                        Ok((buffer.clone(), offset + into, "list upload block".to_owned(), len - into))
                    }
                    Some(UploadBlock { copy: None, .. }) if what != "uav" => {
                        Err("in a list upload block not yet copied".to_owned())
                    }
                    _ => match crate::shadow::find(address, 1) {
                        None => Err("no host copy".to_owned()),
                        // A root constant view not on 256 bytes of a copy
                        // the GPU does not own: filled in scratch (`root_view`).
                        Some(s) if what == "cbv" && s.gpu(address) % 256 != 0 && !s.owned() => Err(
                            "constants not on 256 bytes of their copy: filled from title memory into list scratch at \
                             submission"
                                .to_owned(),
                        ),
                        Some(s) => Ok(copy_at(&s, address)),
                    },
                };
                base.push((name, address, (size != 0).then_some(size), host));
            }
        }
        for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler) {
            let kind = format!("{:?}", u.kind).to_ascii_lowercase();
            let name = format!("s{}+{} {kind}", u.slot, u.table_offset_dwords);
            let Some(Root::Table(table)) = self.roots_ref(false).get(usize::from(u.slot)) else {
                notes.push(format!("{name}: table not set"));
                continue;
            };
            match crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) {
                None => notes.push(format!("{name}: no view in the title's slot")),
                Some(View::Constant(address, size)) => {
                    let len = u64::from(size);
                    let on_card = crate::shadow::find(address, len).filter(|s| {
                        let (a, end) = (address as usize, (address + len) as usize);
                        (crate::host::late()
                            && crate::host::flights_write(a, end)
                            && !s.writes_stay()
                            && crate::host::flights_write_only(s, a, end))
                            || ((crate::regions::owned(a, size as usize) || crate::pieces::holds(address, len))
                                && s.owned())
                    });
                    let host = match on_card {
                        // Copied on the card from its host copy, on the list.
                        Some(s) => Ok(copy_at(&s, address)),
                        None => Err("constants: filled from title memory into list scratch at submission".to_owned()),
                    };
                    base.push((name, address, Some(len), host));
                }
                Some(view) => {
                    if let Some((address, len, host)) = buffer_view(&view) {
                        base.push((name, address, Some(len), host));
                    }
                }
            }
        }
        // User data that names a slot of the view heap holding a buffer
        // view (as the op record reads them).
        let heap = (self.heaps[0] != 0).then(|| crate::descriptor::heap(self.heaps[0] as This));
        for u in &t.host.user_data {
            if let RootType::Other(_) = u.root {
                continue;
            }
            let v = self.user_value(false, u.slot, u.root, u.dword);
            let index = if u.root == RootType::Table { v / 32 } else { v };
            let Some(view) = heap.and_then(|h| h.handle(index)).and_then(crate::descriptor::view) else {
                continue;
            };
            if let Some((address, len, host)) = buffer_view(&view) {
                base.push((format!("u{} heap slot {index}", u.index), address, Some(len), host));
            }
        }
        // The host side of the bytes `by` past a view's first.
        let shift = |host: &Host, by: u64| -> Host {
            match host.clone()? {
                (_, _, what, left) if by >= left => Err(format!("{what}: {by:#x} is past the bytes it holds ({left:#x})")),
                (buffer, offset, what, left) => Ok((buffer, offset + by, what, left - by)),
            }
        };
        let mut views: Vec<ByteView> = base
            .iter()
            .map(|(name, address, len, host)| ByteView {
                label: name.clone(),
                address: *address,
                // A view of unknown length: its first 128 bytes.
                len: len.unwrap_or(128).min(crate::capture::BYTES_SLOT),
                note: len.map(|l| format!("view {l:#x}")).unwrap_or_default(),
                host: host.clone(),
            })
            .collect();
        let named = |n: &str| base.iter().find(|b| b.0.split(' ').next() == Some(n));
        // `len` bytes of a view from byte `by`, in pieces of what one read
        // holds.
        let pieces = |views: &mut Vec<ByteView>, label: &str, note: String, address: u64, host: &Host, by: u64, len: u64| {
            const PIECE: u64 = 128;
            for at in (0..len).step_by(PIECE as usize) {
                views.push(ByteView {
                    label: if at == 0 { label.to_owned() } else { format!("{label} +{at:#x}") },
                    address: address.wrapping_add(by + at),
                    len: (len - at).min(PIECE),
                    note: if at == 0 { note.clone() } else { String::new() },
                    host: shift(host, by + at),
                });
            }
        };
        for f in follows {
            if let Some(pick) = &f.pick {
                let spec = format!("heap@{}", f.source);
                let Some(u) = t
                    .host
                    .user_data
                    .iter()
                    .find(|u| u.index == pick.user && !matches!(u.root, RootType::Other(_)))
                else {
                    notes.push(format!("{spec}: the program has no such user data"));
                    continue;
                };
                let v = u64::from(self.user_value(false, u.slot, u.root, u.dword));
                let slot = v & pick.slot_mask;
                let picked = heap
                    .and_then(|h| h.handle(slot as u32))
                    .and_then(crate::descriptor::view)
                    .and_then(|view| buffer_view(&view));
                let Some((address, len, host)) = picked else {
                    notes.push(format!("{spec}: value {v:#x}, heap slot {slot} holds no buffer view"));
                    continue;
                };
                let by = ((v >> pick.shift) & pick.element_mask).wrapping_mul(f.scale);
                let note = format!(
                    "value {v:#x}: heap slot {slot}, view {address:#x} of {len:#x} bytes, from byte {by:#x}{}",
                    if by >= len { ", past its end" } else { "" }
                );
                pieces(&mut views, &spec, note, address, &host, by, f.len);
                continue;
            }
            let mut spec = format!("{}@{}.{}", f.target, f.source, f.word);
            if f.shift != 0 {
                spec.push_str(&format!(">>{}", f.shift));
            }
            if f.mask != u64::from(u32::MAX) {
                spec.push_str(&format!("&{}", f.mask));
            }
            spec.push_str(&format!("*{}", f.scale));
            if f.count != 1 {
                spec.push_str(&format!("^{}/{}", f.count, f.stride));
            }
            let Some(source) = named(&f.source) else {
                notes.push(format!("{spec}: the program reads no such view"));
                continue;
            };
            // `None`: the heap slot the value names (`slot@`).
            let target = if f.target == "slot" {
                None
            } else {
                let Some(target) = named(&f.target) else {
                    notes.push(format!("{spec}: the program reads no such view"));
                    continue;
                };
                Some(target)
            };
            // Per heap slot named, the elements that name it.
            let mut slots: std::collections::BTreeMap<u64, Vec<u64>> = std::collections::BTreeMap::new();
            let (mut spent, mut unreadable) = (0u64, 0u64);
            for e in 0..f.count {
                let at = e * f.stride + f.word * 4;
                let past = source.2.is_some_and(|l| at + 4 > l);
                if past && f.count > 1 {
                    notes.push(format!("{spec}: element {e} on is past the source view's end"));
                    break;
                }
                if f.count == 1 && target.is_some() {
                    views.push(ByteView {
                        label: format!("{} word {}", f.source, f.word),
                        address: source.1 + at,
                        len: 4,
                        note: if past { "past the view's end".to_owned() } else { String::new() },
                        host: shift(&source.3, at),
                    });
                }
                let mut word = [0u8; 4];
                if !crate::host::read_title((source.1 + at) as *const u8, &mut word) {
                    unreadable += 1;
                    continue;
                }
                let word = u64::from(u32::from_le_bytes(word));
                let by = ((word >> f.shift) & f.mask).wrapping_mul(f.scale);
                let Some(target) = target else {
                    slots.entry(by).or_default().push(e);
                    continue;
                };
                if spent + f.len > crate::capture::FOLLOW_MOST {
                    notes.push(format!("{spec}: elements from {e} on not read (more than the bytes one follow reads)"));
                    break;
                }
                spent += f.len;
                let note = format!(
                    "word {word:#x} -> {by:#x} into the view{}",
                    if target.2.is_some_and(|l| by >= l) { ", past its end" } else { "" }
                );
                let label = if f.count == 1 {
                    format!("{}@{}.{}", f.target, f.source, f.word)
                } else {
                    format!("{}@{}.{}[{e}]", f.target, f.source, f.word)
                };
                pieces(&mut views, &label, note, target.1, &target.3, by, f.len);
            }
            if unreadable > 0 {
                notes.push(format!("{spec}: the source's word is unreadable in {unreadable} element(s)"));
            }
            let view_heap = self
                .heaps
                .iter()
                .filter(|&&h| h != 0)
                .map(|&h| crate::descriptor::heap(h as This))
                .find(|h| !h.samplers());
            for (index, elements) in &slots {
                let mut named_by: Vec<String> = elements.iter().take(8).map(u64::to_string).collect();
                if elements.len() > 8 {
                    named_by.push(format!("and {} more", elements.len() - 8));
                }
                let what = match (u32::try_from(*index), view_heap) {
                    (Err(_), _) => "past any heap".to_owned(),
                    (_, None) => "no view heap set".to_owned(),
                    (Ok(index), Some(h)) => match h.host() {
                        Some(host) => host.describe_pick(index, h.handle(index)),
                        None => "the view heap has no host heap".to_owned(),
                    },
                };
                notes.push(format!(
                    "{spec}: heap slot {index} (named by {} element(s): {}): {what}",
                    elements.len(),
                    named_by.join(" ")
                ));
            }
        }
        (notes, views)
    }

    /// What a draw or dispatch runs, for the device-removed report of a
    /// build without diagnostics (`HostList::note_program`): its kind and
    /// the pipeline, whose name is its programs'.
    #[cfg(not(feature = "diagnostics"))]
    fn program_text(&self, kind: &str) -> String {
        match crate::pipeline::host_pipeline(self.pipeline as This) {
            Some(p) => format!("{kind} {}", p.name),
            None => kind.to_owned(),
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
                if let Some(Root::View(address, _)) = self.roots_ref(compute).get(usize::from(slot)) {
                    let host = crate::shadow::find(*address, 1)
                        .map(|s| (s.gpu(*address), s.left(*address)));
                    let _ = write!(text, " root{slot}={address:#x} host {host:#x?}");
                }
            }
        }
        let _ = write!(text, " tables {:?}", self.reads(compute));
        let _ = write!(text, " {{mem {}}}", self.placements(&kind, compute).join(","));
        // The timing run's slowest programs: everything they bind, said in
        // the report (`crate::copystat::where_wanted`).
        if crate::host::timing_run()
            && let Some(key) = crate::copystat::where_wanted(&text)
        {
            crate::copystat::where_note(key, self.where_text(&kind, compute));
        }
        text
    }

    /// `CMAC_WATCH_PICKS` (`crate::pickwatch`): for a stage of `p` that
    /// is the watched program, the slots it picks by the indices in its
    /// table, each with what the host heap holds there now, and the four
    /// floats of its constants.
    #[cfg(feature = "diagnostics")]
    fn watch_picks(&self, p: &HostPipeline, compute: bool) {
        use crate::pickwatch;
        let Some(w) = pickwatch::wanted() else { return };
        if self.heaps[0] == 0 {
            return;
        }
        let heap = crate::descriptor::heap(self.heaps[0] as This);
        let Some(host) = heap.host() else { return };
        // The view the listing names `s<slot>+<dword>`.
        let named = |(slot, dword): pickwatch::Named| match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
            _ => None,
        };
        for stage in &p.stages {
            let program = stage.shader.hash.to_string();
            if !program.starts_with(&w.hash) {
                continue;
            }
            let t = stage.translated();
            let Some(u) = t.host.user_data.iter().find(|u| u.index == w.user) else { continue };
            let offset = match u.root {
                RootType::Other(kind) => self.host_word(compute, kind, u.slot, u.dword, None),
                _ => self.user_value(compute, u.slot, u.root, u.dword),
            };
            let Some(View::Placed(_, _, desc)) = named(w.heap_view) else { continue };
            let table = (u64::from(desc[10]) | u64::from(desc[11]) << 32) + u64::from(offset);
            for &at in &w.offsets {
                let Some(slot) = pickwatch::peek::<u32>(table + u64::from(at)) else { continue };
                let handle = heap.handle(slot);
                if pickwatch::pick_changed(table, at, slot, host.pick_key(slot, handle)) {
                    pickwatch::say_pick(&program, table, at, slot, &host.describe_pick(slot, handle));
                }
            }
            // The floats' view: constants, or a buffer view (the glass reads
            // them from the first record of a buffer view of its draw).
            let floats_at = w.constants.and_then(|(view, byte)| {
                let address = match named(view)? {
                    View::Constant(address, _) => address,
                    view => crate::descriptor::host::buffer_range(&view)?.0,
                };
                Some(address + u64::from(byte))
            });
            if let Some(at) = floats_at
                && let Some(values) = pickwatch::peek::<[f32; 4]>(at)
            {
                pickwatch::floats(&program, table, values);
            }
        }
    }

    /// The heap of the element stride table of the bound view heap
    /// ([`cmac_shader::emit::SLOT_STRIDES`]; diagnostics).
    #[cfg(feature = "diagnostics")]
    fn strides_heap(&self) -> Option<String> {
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        Some(crate::host::heap_kind(heap.host()?.strides_buffer()?))
    }

    /// Everything a command binds, for the timing run's report on the
    /// slowest programs (diagnostics): the command (group counts of a
    /// dispatch; an indirect one's arguments are the card's, written
    /// before it runs, and are not read here), then per stage its root
    /// views and the views its tables name, each with the title range, the
    /// host copy's range and placement ([`crate::shadow::Shadow::placement`])
    /// and the heap its buffer was made in, whether the program may write
    /// it, textures with their size and heap; our directory of title memory
    /// by address with what it numbers, our fault notes and stride table;
    /// a draw's vertex and index buffers.
    #[cfg(feature = "diagnostics")]
    fn where_text(&self, kind: &str, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return format!("{kind}: no host pipeline");
        };
        let copy = |s: &crate::shadow::Shadow| {
            let (start, len) = s.span();
            format!(
                "copy {start:#x}+{len:#x} {} {}{}",
                s.placement(),
                crate::host::heap_kind(&s.buffer),
                if s.writes_pending() { " (shader writes pending)" } else { "" }
            )
        };
        let texture = |r: This| {
            crate::resource::host_made(r).map(|t| {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                format!(
                    "texture dim {} {}x{}x{} mips {} f{} {}",
                    d.Dimension.0,
                    d.Width,
                    d.Height,
                    d.DepthOrArraySize,
                    d.MipLevels,
                    d.Format.0,
                    crate::host::heap_kind(t)
                )
            })
        };
        let mut text = format!("{kind} {}", p.name);
        for stage in &p.stages {
            let t = stage.translated();
            let _ = write!(text, " | {}: stores {} stores-by-address {}", stage.shader.hash, t.stores, t.stores_by_address);
            if t.host.root_srvs.contains(&cmac_shader::emit::SLOT_MEMORY) {
                let _ = write!(text, "; reads title memory by address: {}", crate::memory::where_text());
            }
            if t.host.root_srvs.contains(&cmac_shader::emit::SLOT_STRIDES) {
                let _ = write!(
                    text,
                    "; picks buffers from the view heap by index (any buffer view of the heap; not listed), stride table {}",
                    self.strides_heap().unwrap_or_else(|| "none".into())
                );
            }
            for (views, what) in [(&stage.root_cbvs, "cbv"), (&stage.root_srvs, "srv"), (&stage.root_uavs, "uav (written)")] {
                for &(slot, _) in views {
                    if slot >= cmac_shader::emit::sites::SLOT_RTAS {
                        continue;
                    }
                    match self.roots_ref(compute).get(usize::from(slot)) {
                        Some(&Root::View(address, size)) => {
                            let host = crate::shadow::find(address, 1).map(|s| copy(&s)).unwrap_or_else(|| "no copy".into());
                            let _ = write!(text, "; root {slot} {what} {address:#x} size {size:#x}: {host}");
                        }
                        _ => {
                            let _ = write!(text, "; root {slot} {what} not set");
                        }
                    }
                }
            }
            for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler) {
                let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                    let _ = write!(text, "; table {}+{} {:?} not set", u.slot, u.table_offset_dwords, u.kind);
                    continue;
                };
                let view = crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4);
                let what = match &view {
                    None => "no view".to_owned(),
                    Some(View::Constant(address, size)) => format!("constants {address:#x} size {size:#x} (scratch: up)"),
                    Some(v) => match crate::descriptor::host::buffer_copy(v) {
                        Some((s, address, len)) => format!("buffer {address:#x} size {len:#x}: {}", copy(&s)),
                        None => match v {
                            View::Shader(r, _) | View::Unordered(r, ..) => {
                                texture(*r as This).unwrap_or_else(|| describe(Some(v)))
                            }
                            _ => describe(Some(v)),
                        },
                    },
                };
                let written = matches!(view, Some(View::Unordered(..)) | Some(View::Placed(true, ..)));
                let _ = write!(
                    text,
                    "; table {}+{} {:?}{}: {what}",
                    u.slot,
                    u.table_offset_dwords,
                    u.kind,
                    if written { " (written)" } else { "" }
                );
            }
        }
        if !compute {
            for (slot, v) in self.vertex.iter().enumerate() {
                if p.slots & 1 << slot != 0 && v.address != 0 {
                    let host = crate::shadow::find(v.address, u64::from(v.size.max(1)))
                        .map(|s| copy(&s))
                        .unwrap_or_else(|| "no copy".into());
                    let _ = write!(text, "; vertex {slot} {:#x} size {:#x}: {host}", v.address, v.size);
                }
            }
            if kind.starts_with("indexed") {
                let host = crate::shadow::find(self.index.address, u64::from(self.index.size.max(1)))
                    .map(|s| copy(&s))
                    .unwrap_or_else(|| "no copy".into());
                let _ = write!(text, "; index {:#x} size {:#x}: {host}", self.index.address, self.index.size);
            }
            for &t in &self.targets {
                if let Some(d) = texture(t as This) {
                    let _ = write!(text, "; target {d}");
                }
            }
            if let Some(d) = texture(self.depth as This) {
                let _ = write!(text, "; depth {d}");
            }
        }
        text
    }

    /// Where the buffer memory a command reads lives (diagnostics, for the
    /// timing run's sums by placement, `crate::copystat`): for its root
    /// views, vertex and index buffers and the buffer views of its tables,
    /// each host copy's [`crate::shadow::Shadow::placement`], and "up" for
    /// constant buffer views of tables (filled in scratch memory, or on the
    /// card behind flights). Views picked by index from the heap are not
    /// looked at.
    #[cfg(feature = "diagnostics")]
    fn placements(&self, kind: &str, compute: bool) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        let mut add = |what: &'static str| {
            if !out.contains(&what) {
                out.push(what);
            }
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return Vec::new();
        };
        for stage in &p.stages {
            // Our own buffers of a program that reads title memory by
            // address or picks buffers from the heap by index.
            let host = &stage.translated().host;
            if host.root_srvs.contains(&cmac_shader::emit::SLOT_MEMORY) {
                match crate::memory::directory_in_pc() {
                    Some(true) => add("dir-pc"),
                    Some(false) => add("dir-card"),
                    None => {}
                }
            }
            if host.root_uavs.contains(&cmac_shader::emit::SLOT_FAULTS) {
                add("faults-pc");
            }
            if host.root_srvs.contains(&cmac_shader::emit::SLOT_STRIDES)
                && self.strides_heap().is_some_and(|h| h.contains("PC memory"))
            {
                add("strides-pc");
            }
            for &(slot, _) in stage.root_cbvs.iter().chain(&stage.root_srvs).chain(&stage.root_uavs) {
                if let Some(Root::View(address, _)) = self.roots_ref(compute).get(usize::from(slot))
                    && let Some(s) = crate::shadow::find(*address, 1)
                {
                    add(s.placement());
                }
            }
            for u in stage.translated().used.iter().filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler) {
                let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                    continue;
                };
                match crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) {
                    Some(View::Constant(..)) => add("up"),
                    Some(view) => {
                        if let Some((s, _, _)) = crate::descriptor::host::buffer_copy(&view) {
                            add(s.placement());
                        }
                    }
                    None => {}
                }
            }
        }
        if !compute {
            for (slot, v) in self.vertex.iter().enumerate() {
                if p.slots & 1 << slot != 0
                    && v.address != 0
                    && let Some(s) = crate::shadow::find(v.address, u64::from(v.size.max(1)))
                {
                    add(s.placement());
                }
            }
            if kind.starts_with("indexed")
                && let Some(s) = crate::shadow::find(self.index.address, u64::from(self.index.size.max(1)))
            {
                add(s.placement());
            }
        }
        out
    }

    /// Runs a mesh dispatch of `x` groups on the host (the title's mesh
    /// programs are one-dimensional).
    pub(crate) fn dispatch_mesh(&mut self, list: &HostList, x: u32) {
        // (2026-12-18, `CMAC_DISPATCH_TIMES`.)
        let _slow = slow::begin("mesh dispatch", self.pipeline);
        if self.masked_out() {
            return;
        }
        // More than 65,535 groups in a dimension is undefined on the host
        // (D3D12's limit); cut to that, said once.
        let x = if x > 65_535 {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(groups = x, "a mesh dispatch over 65,535 groups is cut to 65,535"));
            65_535
        } else {
            x
        };
        #[cfg(feature = "diagnostics")]
        self.trace("mesh", x, 0);
        let prepared = self.prepare_for(list, false, true);
        if prepared == Prepare::MaskedOut {
            return;
        }
        let ran = if prepared == Prepare::Ready {
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("mesh {x}"), false));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(|| self.program_text("mesh"));
            #[cfg(feature = "diagnostics")]
            self.draw_bytes(list, None);
            #[cfg(feature = "diagnostics")]
            let cells = self.cells_before(list);
            #[cfg(feature = "diagnostics")]
            let recorded = self.record_before(list, false, || format!("mesh {x}"));
            // SAFETY: an open list7 (inherits ID3D12GraphicsCommandList6) with everything set.
            unsafe { list.list.list7().DispatchMesh(x, 1, 1) };
            crate::cardzones::work(list, || crate::cardzones::Work::Draw);
            slow::mark(slow::CALL);
            #[cfg(feature = "diagnostics")]
            crate::passrec::after(list, recorded);
            #[cfg(feature = "diagnostics")]
            self.cells_after(list, cells);
            #[cfg(feature = "diagnostics")]
            self.note_views(list, false, None);
            count_draw();
            true
        } else {
            false
        };
        self.queried(list, ran);
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// 2026-12-26, with `CMAC_CARD_TIMES`: whether the `nth` stage of a bind is the one bound
    /// there last, and whether the title has set another root argument since
    /// (`crate::tablefill::N::Stages`).
    #[cold]
    #[inline(never)]
    fn count_stage(&mut self, nth: usize, stage: usize, compute: bool) {
        use crate::tablefill::{N, add};
        let mut roots = 0xcbf2_9ce4_8422_2325u64;
        let mut fold = |v: u64| roots = (roots ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
        for root in self.roots_ref(compute) {
            match root {
                Root::None => fold(1),
                Root::Table(at) => fold(*at),
                Root::Constants(words) => words.iter().for_each(|&w| fold(u64::from(w))),
                Root::Inline(n, words) => words[..usize::from(*n).min(3)].iter().for_each(|&w| fold(u64::from(w))),
                Root::Four(words) => words.iter().for_each(|&w| fold(u64::from(w))),
                Root::View(at, size) => {
                    fold(*at);
                    fold(*size);
                }
            }
        }
        add(N::Stages, 1);
        let last = &mut self.stage_last[(usize::from(compute) * 2 + nth).min(3)];
        if last.0 == stage {
            add(N::StagesAgain, 1);
            if last.1 == roots {
                add(N::StagesUnchanged, 1);
            }
        }
        *last = (stage, roots);
    }

    fn roots_ref(&self, compute: bool) -> &Vec<Root> {
        if compute {
            &self.compute
        } else {
            &self.graphics
        }
    }

    /// The host slot of the title's slot that the table entry `u` names,
    /// made from the title's record, and the memory of its view made
    /// readable for the draw.
    fn table_entry(&self, list: &HostList, u: &UsedResource, compute: bool) {
        let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
            return;
        };
        let handle = table + u64::from(u.table_offset_dwords) * 4;
        let Some(heap) = self.heap_of(handle) else {
            return;
        };
        let (Some(host), Some(index)) = (heap.host(), heap.index(handle)) else {
            return;
        };
        // 2026-12-15: both paths still read the live record on every visit.
        Self::mirror_entry(list, u, host, index, handle);
    }

    /// 2026-12-15: a reused heap lookup must still mirror any changes and
    /// account for the memory referenced by a view at this particular bind.
    #[inline]
    fn mirror_entry(
        list: &HostList,
        u: &UsedResource,
        host: &crate::descriptor::host::HostHeap,
        index: u32,
        handle: u64,
    ) {
        #[cfg(feature = "diagnostics")]
        crate::nullviews::clear();
        if let Some(view) = host.mirror(index, handle, true) {
            // Why the slot reads nothing: as made now, or as made before.
            #[cfg(feature = "diagnostics")]
            {
                let now = crate::nullviews::last();
                let why = if now != 0 { now } else { host.null_why(index) };
                crate::nullviews::note(why, u.slot, u.table_offset_dwords, &view);
            }
            readable(list, u.kind, &view, None);
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::is_texture_view(&view) {
                crate::texlevels::bind(std::ptr::from_ref(list) as usize, handle);
            }
        }
    }

    /// Whether the table entry `u` names lies at or past the host heap's
    /// count: the title's slot there has no host slot of its own.
    fn past_host(&self, u: &UsedResource, compute: bool) -> bool {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
            return false;
        };
        let end = table + u64::from(u.table_offset_dwords) * 4;
        let Some(heap) = self.heap_of(table) else {
            return false;
        };
        let (Some(host), Some(index)) = (heap.host(), heap.index(end)) else {
            return false;
        };
        index >= host.count()
    }

    /// For a stage that reads no table through lists: the host slots of
    /// the entries `used` names in sampler tables, made from the title's
    /// records. (The translator reads every view descriptor of a table
    /// through the stage's lists; such a stage reads samplers alone through
    /// its tables.)
    fn sampler_tables(&self, list: &HostList, used: &[UsedResource], compute: bool) {
        #[cfg(feature = "diagnostics")]
        let _whole = {
            use crate::descriptor::host::drawstat;
            drawstat::span(drawstat::TABLES, drawstat::TABLES_T)
        };
        // 2026-12-15: only consecutive entries share a lookup. Keep the
        // plan's original order and never keep a host pointer across binds.
        if !used.is_empty() && crate::rev5::samplers() {
            samplers::walk_direct(self.roots_ref(compute), used, |table, group| {
                self.sampler_group(list, compute, table, group, samplers::Via::Direct);
            });
            return;
        }
        // (The plan's entries read through tables.)
        for u in used {
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                continue;
            };
            if self.heap_of(table).is_some_and(|h| h.samplers()) && !self.past_host(u, compute) {
                self.table_entry(list, u, compute);
            }
        }
    }

    /// The view tables the stage of `t` reads, as lists of host view slots
    /// in the host list's scratch memory ([`Built`]). Returns the handle of
    /// the raw view of the scratch chunk that holds them (`t<SLOT_TABLES>`)
    /// and puts into `made`, by root parameter, each table's user-data
    /// dword: its list's byte offset in the chunk times 8. None if the stage
    /// cannot run (no view heap, a table nothing described, no scratch
    /// memory, no single slot); `made` is then as it was. `plan`: the
    /// stage's tables, as its host pipeline laid them out.
    fn table_lists(
        &mut self,
        list: &HostList,
        stage: &crate::pipeline::host::Stage,
        known: crate::nativebind::Known,
        compute: bool,
        made: &mut Vec<(u8, u32)>,
    ) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        #[cfg(feature = "diagnostics")]
        let _whole = (drawstat::span(drawstat::TABLES, drawstat::TABLES_T), drawstat::span(drawstat::LIST_BINDS, drawstat::LIST_T));
        let mut words = std::mem::take(&mut self.scratch.words);
        let mut starts = std::mem::take(&mut self.scratch.starts);
        let mut selected = std::mem::take(&mut self.scratch.selected);
        words.clear();
        starts.clear();
        let lists = (&mut words, &mut starts, &mut selected);
        let handle = self.stage_lists(list, stage, known, compute, made, lists);
        self.scratch.words = words;
        self.scratch.starts = starts;
        self.scratch.selected = selected;
        #[cfg(feature = "diagnostics")]
        if handle.is_none() {
            drawstat::add(drawstat::LIST_DROPPED, 1);
        }
        handle
    }

    /// Before a bind of `list` looks at any view of the view heap `host`: whether its staged views
    /// lie there, and the counts what the bind finds stands under.
    #[inline]
    fn begin_views(&mut self, list: &HostList, host: &crate::descriptor::host::HostHeap, heap_key: usize) -> (bool, Counts) {
        let staged_here = crate::descriptor::stage::region_in(&host.heap);
        // Live from here, before any look at a staged view
        // (`crate::descriptor::stage::Live`): what the lists name and made
        // readable stands while the state stays live.
        let live = self.live.begin();
        self.seen.begin(list, live);
        // The counts the lists stand under, before any record's slot is
        // loaded: a count that moves after this is found moved at the next
        // bind.
        let now = {
            let moved = crate::descriptor::stage::moved();
            self.seen.refreshes_now(list);
            self.seen.textures_now(list);
            self.seen.objects_now();
            Counts {
                moved,
                buffers: self.seen.buffers_emptied,
                textures: self.seen.textures_emptied,
                objects: self.seen.objects_emptied,
            }
        };
        // 2026-12-17. Establish the trial's lifetime before taking any
        // record. A different heap, list or refresh invalidates all answers.
        if staged_here && StagedMemo::enabled() {
            let scope = StagedScope { heap: heap_key, list: list.id(), live, counts: now, seq: crate::descriptor::stage::seq() };
            self.staged_memo.get_or_insert_with(|| Box::new(StagedMemo::new(scope))).sync(scope);
        } else if self.staged_memo.is_some() {
            self.staged_memo = None;
        }
        (staged_here, now)
    }

    /// The entries `used` of a table of another heap than the view heap (samplers): their host
    /// slots made from the title's records.
    fn other_heaps_table(&mut self, list: &HostList, compute: bool, table: u64, used: &[UsedResource]) {
        // 2026-12-15: Plan::of already grouped these entries by root
        // slot. Use that exact table, including the fallback for a
        // non-view base whose offset names another heap.
        if crate::rev5::samplers() {
            self.sampler_group(list, compute, table, used, samplers::Via::Grouped);
            return;
        }
        for u in used {
            if !self.past_host(u, compute) {
                self.table_entry(list, u, compute);
            }
        }
    }

    /// [`State::table_lists`], with the bind's vectors: the words of the
    /// stage's own lists, where it reads each table's list, the entries a
    /// table selects.
    ///
    /// A table's list is built at the first bind that reads it and found at
    /// later ones ([`State::stand`]). The stage reads it as it is, unless it
    /// is shown the unsigned twin of a view at an entry (`crate::halves`),
    /// reads an entry named by its bytes' place that its program does not
    /// take so ([`bytes_word`]), or names or selects an entry at or past the
    /// table's size: then it reads a list of its own, made at this bind, the
    /// table's with the twins and those entries' views in place and the null
    /// slot past the table's end.
    ///
    /// The stage reads its lists through one raw view of a scratch chunk: a
    /// list that lies in another chunk than the bind's is copied into it,
    /// its words only, and lies there from then on.
    fn stage_lists(
        &mut self,
        list: &HostList,
        stage: &crate::pipeline::host::Stage,
        known: crate::nativebind::Known,
        compute: bool,
        made: &mut Vec<(u8, u32)>,
        (words, starts, selected): (&mut Vec<u32>, &mut Vec<Placed>, &mut Vec<u32>),
    ) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        let plan = &stage.plan;
        #[cfg(feature = "diagnostics")]
        let t = stage.translated();
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        // (2026-12-25, `CMAC_TWIN_READERS`, a measurement for PO-M1: shader reads noted while the
        // tables are built are this stage's program's.)
        let _twin_stage =
            crate::twinreaders::on().then(|| crate::twinreaders::stage(self.pipeline, stage.translated(), compute));
        let Some(heap) = (match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        }) else {
            once!("draw: dropped, a stage reads its tables through lists without a bound view heap");
            return None;
        };
        let host = heap.host()?;
        let heap_key = std::ptr::from_ref(heap) as usize;
        let (staged_here, now) = self.begin_views(list, host, heap_key);
        if known.halves {
            crate::halves::add(crate::halves::N::Binds, 1);
        }
        let mut own_made = None;
        for table_plan in &plan.tables {
            let slot = table_plan.slot;
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
                continue;
            };
            // A table of another heap (samplers): as without lists, its
            // entries' host slots made from the title's records. (The view
            // heap is the bound heap `heap_of` asks first, and the other
            // is a sampler heap: the table is of the view heap exactly
            // when it lies in it.)
            let Some(first) = heap.index(table) else {
                self.other_heaps_table(list, compute, table, &table_plan.used);
                continue;
            };
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::LIST_TABLES, 1);
            let described = self.table_slots[usize::from(compute)]
                .get(usize::from(slot))
                .filter(|s| s.table == table)
                .map_or(Described::None, |s| s.described);
            // (Not while the title rewrites that table: `crate::list::thin`.)
            let _table = match described {
                Described::Persistent(i) => crate::list::table_reading(i),
                _ => None,
            };
            let at = match described {
                Described::None => {
                    once!(
                        slot,
                        table = format_args!("{table:#x}"),
                        "descriptor table: a draw or dispatch reads one nothing described (not the table of its \
                         thread's last fill, not a persistent table), it is dropped"
                    );
                    crate::tablefill::add(crate::tablefill::N::Dropped, 1);
                    return None;
                }
                Described::Transient(_) => At::Slot(slot),
                Described::Persistent(i) => At::Persistent(i),
            };
            // The entries the stage reads beside those it names: those it
            // selects by a root constant, those it moves halves through (a
            // range of several views names only its first).
            let picks: &[u32] = if table_plan.indexed.is_empty() && table_plan.halves.last().is_none_or(|&k| k < LIST_MOST) {
                &table_plan.halves
            } else {
                selected.clear();
                selected.extend(table_plan.indexed.iter().map(|index| {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    // The shader adds i32 byte offsets and shifts by 5.
                    index.byte_offset.wrapping_add(constant << index.shift) / 32
                }));
                selected.extend_from_slice(&table_plan.halves);
                selected.sort_unstable();
                selected.dedup();
                if selected.last().is_some_and(|&k| k >= LIST_MOST) {
                    once!(slot, "table entry: one selected past the most a list holds is not written");
                    selected.retain(|&k| k < LIST_MOST);
                }
                &selected[..]
            };
            // No lending of the list and no copies of it (`CMAC_STANDING_FAST`)
            // (2026-12-10).
            if standing_fast() {
                let reach = (table_plan.named.len() as u32).max(picks.last().map_or(0, |&k| k + 1)).max(table_plan.least);
                let writes = match described {
                    Described::Persistent(i) => crate::tablefill::writes(i),
                    _ => 0,
                };
                if let Some(built) = self.built_ref_opt(compute, at)
                    && built.made
                    && built.part == self.part
                    && built.list == list.id()
                    && built.live == self.live.serial()
                    && built.heap == heap_key
                    && built.writes == writes
                    && built.counts == now
                    // (2026-12-22, `CMAC_STAGE_ELIDE`: by the entries this stage reads.)
                    && elide::owes_nothing(built, &Reads { named: &table_plan.named, bits: &table_plan.named_bits, picks })
                    && table_plan.half_dwords.is_empty()
                    && reach as usize <= built.words.len()
                    && (built.bytes.is_empty()
                        || !(table_plan.every_slot || table_plan.slot_bits.iter().any(|&w| w != 0))
                        // (2026-12-18, `CMAC_STANDING_FAST_BYTES`.)
                        || (elide::looks_at_bytes()
                            && !reads_a_slot_by_bytes(
                                &built.bytes,
                                &table_plan.slot_bits,
                                table_plan.every_slot,
                                &Reads { named: &table_plan.named, bits: &table_plan.named_bits, picks },
                            )))
                    && !needs_stripped_copy(known.plain_words, &built.words)
                {
                    crate::tablefill::add(crate::tablefill::N::Found, 1);
                    crate::tablefill::add(crate::tablefill::N::Skipped, 1);
                    starts.push(Placed {
                        slot,
                        source: Source::Table(at),
                        len: built.words.len(),
                        chunk: built.chunk,
                        offset: built.offset,
                    });
                    #[cfg(feature = "diagnostics")]
                    for &(dword, end, computed) in &table_plan.constant_reads {
                        let k = (dword / 8) as usize;
                        let word = built.words.get(k).copied();
                        if word.is_some_and(|w| w & cmac_shader::emit::CONSTANTS_IN_HEAP != 0)
                            && let Some(View::Constant(address, size)) = crate::descriptor::view(table + k as u64 * 32)
                        {
                            let place = (std::ptr::from_ref(t) as usize, slot, dword);
                            crate::constcheck::read_past(place, address, size, end, computed, || program_of(self.pipeline, t));
                        }
                    }
                    continue;
                }
            }
            let reads = Reads { named: &table_plan.named, bits: &table_plan.named_bits, picks };
            let lent = self.lent.take().unwrap_or_default();
            let mut built = std::mem::replace(self.built_mut(compute, at), lent);
            // 2026-12-18. `CMAC_STAND_SNAPSHOT`: the table's lock goes with the bind to
            // `stand`, which lets it go once the records are read; what follows here reads
            // them where `stand` put them. Without the switch the lock stays here to the end
            // of this table's turn, as before.
            let (_table, passed) = if stand_snapshot() { (None, _table) } else { (_table, None) };
            let mut snap = std::mem::take(&mut self.stand_snap);
            let stood = self.stand(
                list,
                host,
                heap,
                heap_key,
                staged_here,
                (table, first, described),
                now,
                reads,
                &mut built,
                (passed, &table_plan.half_dwords, &mut snap),
            );
            self.stand_snap = snap;
            self.lent = Some(std::mem::replace(self.built_mut(compute, at), built));
            stood?;
            let reach = (table_plan.named.len() as u32).max(picks.last().map_or(0, |&k| k + 1)).max(table_plan.least);
            // The entries at which the shader is shown the unsigned twin of
            // a 16-bit float or signed view (`crate::halves`).
            let twins = if table_plan.half_dwords.is_empty() {
                Vec::new()
            } else {
                half_twins(heap, &self.live, table, &table_plan.half_dwords, self.stand_snap.halves())
            };
            let built = self.built_ref(compute, at);
            let len = built.words.len();
            // The entries named by their bytes' place that the stage reads
            // and whose word its program takes as a slot alone
            // (`slot_views`): each with the class the layout names it as.
            let viewed: Vec<(u32, ResourceType)> =
                if built.bytes.is_empty() || (!table_plan.every_slot && table_plan.slot_bits.is_empty()) {
                    Vec::new()
                } else {
                    built
                        .bytes
                        .iter()
                        .filter(|&&k| {
                            let slot = table_plan.slot_bits.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0);
                            (table_plan.every_slot || slot) && reads.has(u32::from(k))
                        })
                        .filter_map(|&k| Some((u32::from(k), entry_kind(*built.entries.get(usize::from(*built.at.get(k as usize)?).checked_sub(1)?)?))))
                        .collect()
                };
            let plain_words = known.plain_words;
            let strip_shifts = needs_stripped_copy(plain_words, &built.words);
            // 2026-12-22, `CMAC_OWN_TABLE_CACHE` (`elide`): the stage's own list of this table as it
            // was put at an earlier bind of this list.
            let own_key = self.own_table_key(
                ByteViewStamp { part: self.part, list: list.id(), live: self.live.serial(), counts: now },
                heap_key,
                (built.chunk, built.offset),
                (plain_words, std::ptr::from_ref(table_plan) as usize, table),
                plan.tables.len() == 1 && twins.is_empty() && reach as usize <= len,
            );
            if !strip_shifts && twins.is_empty() && viewed.is_empty() && reach as usize <= len {
                starts.push(Placed { slot, source: Source::Table(at), len, chunk: built.chunk, offset: built.offset });
            } else if let Some((kept, chunk, offset, len)) = own_key.as_ref().and_then(|key| self.own_table_kept(key, &viewed)) {
                // (Not as the table's: its words are others, and what is bound by them, the promoted
                // views and the inline ones, reads them here.)
                starts.push(Placed { slot, source: Source::Kept(kept), len, chunk, offset });
            } else {
                if reach > built.count {
                    once!(
                        slot,
                        reach,
                        count = built.count,
                        "table entry: a stage names or selects one at or past the table's size, it reads the null \
                         slot"
                    );
                }
                let start = own_list_start(words, host.title_null());
                words.extend_from_slice(&built.words);
                words.resize(start + len.max(reach as usize), host.title_null());
                // Each twin made readable as the kind the layout names its
                // entry as. A place the layout does not name has no twin:
                // the title wrote no record there, and it reads the null
                // slot as in the table's list.
                let kinds: Vec<Option<ResourceType>> = twins
                    .iter()
                    .map(|(k, ..)| built.entries.iter().find(|&&e| e & crate::tablefill::INDEX == *k).map(|&e| entry_kind(e)))
                    .collect();
                if !twins.is_empty() {
                    crate::halves::add(crate::halves::N::Fresh, 1);
                }
                for ((k, view, twin), kind) in twins.iter().zip(kinds) {
                    let Some(kind) = kind else {
                        continue;
                    };
                    let word = self.twin_entry(list, host, heap_key, view, twin, kind)?;
                    if let Some(w) = words.get_mut(start + *k as usize) {
                        *w = word;
                    }
                }
                if table_plan.every_slot {
                    crate::tablefill::add(crate::tablefill::N::ByteViewsEvery, viewed.len() as u64);
                }
                for &(k, kind) in &viewed {
                    // (2026-12-18: the record `stand` read, with `CMAC_STAND_SNAPSHOT`.)
                    let record_at = self.stand_snap.at(k, table + u64::from(k) * 32);
                    let word = self.view_entry(list, host, heap_key, record_at, kind, now)?;
                    if let Some(w) = words.get_mut(start + k as usize) {
                        *w = word;
                    }
                }
                if plain_words {
                    strip_table_words_shifts(&mut words[start..]);
                }
                starts.push(Placed { slot, source: Source::Own(start), len: words.len() - start, chunk: 0, offset: 0 });
                own_made = own_key.map(|key| (key, viewed));
            }
            // Diagnostics: the constant views in the heap view this stage
            // reads past their size (`crate::constcheck::read_past`).
            #[cfg(feature = "diagnostics")]
            if let Some(placed) = starts.last() {
                for &(dword, end, computed) in &table_plan.constant_reads {
                    let k = (dword / 8) as usize;
                    let word = match placed.source {
                        Source::Table(at) => self.built_ref(compute, at).words.get(k).copied(),
                        Source::Own(start) => words[start..start + placed.len].get(k).copied(),
                        Source::Kept(n) => self.own_tables.words(n).get(k).copied(),
                    };
                    if word.is_some_and(|w| w & cmac_shader::emit::CONSTANTS_IN_HEAP != 0)
                        && let Some(View::Constant(address, size)) = crate::descriptor::view(table + k as u64 * 32)
                    {
                        let place = (std::ptr::from_ref(t) as usize, slot, dword);
                        crate::constcheck::read_past(place, address, size, end, computed, || program_of(self.pipeline, t));
                    }
                }
            }
        }
        // 2026-12-22. A table the title bound none for, or none of views, whose list the stage
        // reads as constants: a list of null slots, for that read has no user-data dword to
        // say so with (`CMAC_SHADER_TRANSLATOR=lmb081`; no other stage has such tables).
        for table_plan in plan.tables.iter().filter(|p| p.least > 0) {
            if starts.iter().any(|p| p.slot == table_plan.slot) {
                continue;
            }
            once!(table_plan.slot, "table entry: a stage reads the list of a table that is not bound, it reads null slots");
            let start = own_list_start(words, host.title_null());
            words.resize(start + table_plan.least as usize, host.title_null());
            starts.push(Placed { slot: table_plan.slot, source: Source::Own(start), len: table_plan.least as usize, chunk: 0, offset: 0 });
        }
        // A stage that reads no view table here still reads its view.
        let lone = starts.is_empty();
        if lone {
            words.push(host.title_null());
            starts.push(Placed { slot: 0, source: Source::Own(0), len: 1, chunk: 0, offset: 0 });
        }
        // The stage's own lists, together.
        if !words.is_empty() {
            let (chunk, offset) = self.put(list, heap_key, host, words)?;
            if let Some((key, viewed)) = own_made {
                self.own_table_made(key, &viewed, words, (chunk, offset));
            }
            for p in starts.iter_mut() {
                if let Source::Own(start) = p.source {
                    (p.chunk, p.offset) = (chunk, offset + start as u64 * 4);
                }
            }
        }
        // One chunk: that of the stage's own lists, written just now, else
        // that of the first table's list. Lists elsewhere are copied into
        // room taken for them together; if that room is in another chunk
        // (the list's scratch memory has gone on to its next), that chunk
        // is the bind's and the rest follow: three rounds at most, the
        // lists in the first chunk, then those in the second.
        let mut target = starts.iter().find(|p| matches!(p.source, Source::Own(_))).unwrap_or(&starts[0]).chunk;
        for _ in 0..3 {
            // (Each a multiple of what a list begins on, `list_words_align`.)
            let align = list_words_align();
            let away: usize = starts.iter().filter(|p| p.chunk != target).map(|p| p.len.next_multiple_of(align)).sum();
            if away == 0 {
                break;
            }
            let (chunk, offset, to) = self.place(list, heap_key, host, away)?;
            let mut at = 0;
            for p in starts.iter_mut().filter(|p| p.chunk != target) {
                {
                    let from: &[u32] = match p.source {
                        Source::Table(table) => &self.built_ref(compute, table).words,
                        Source::Own(start) => &words[start..start + p.len],
                        Source::Kept(n) => self.own_tables.words(n),
                    };
                    // SAFETY: room for `away` words at `to`, of the list's
                    // scratch memory, which nothing else writes; `at` and
                    // the list's length are within it.
                    unsafe { std::ptr::copy_nonoverlapping(from.as_ptr(), to.add(at), p.len) };
                }
                (p.chunk, p.offset) = (chunk, offset + at as u64 * 4);
                if let Source::Table(table) = p.source {
                    let built = self.built_mut(compute, table);
                    (built.chunk, built.offset) = (p.chunk, p.offset);
                    crate::tablefill::add(crate::tablefill::N::Copied, 1);
                }
                at += p.len.next_multiple_of(align);
            }
            target = chunk;
        }
        // Diagnostics: the lists' slots that show a destroyed object
        // (`crate::shows`).
        #[cfg(feature = "diagnostics")]
        if crate::shows::stale_any() {
            for p in starts.iter() {
                let list_words: &[u32] = match p.source {
                    Source::Table(table) => &self.built_ref(compute, table).words,
                    Source::Own(start) => &words[start..start + p.len],
                    Source::Kept(n) => self.own_tables.words(n),
                };
                crate::shows::listed(list_words, |word| host.cpu(table_word_slot(word)).ptr, || program_of(self.pipeline, t));
            }
        }
        let view = match self.list_views.get(&(heap_key, target)) {
            Some(&view) if starts.iter().all(|p| p.chunk == target) => view,
            _ => {
                once!("draw: dropped, a stage's table lists could not be put in one scratch chunk");
                return None;
            }
        };
        if !lone {
            made.extend(starts.iter().map(|p| (p.slot, (p.offset * 8) as u32)));
        }
        Some(host.gpu_handle(view))
    }

    /// Makes `built` the list of the view table at `table`, descriptor
    /// `first` of `heap`, as `described` lays it out, for a bind by a stage
    /// that reads the entries `reads`, under the counts `now` ([`Built`]).
    /// Where the list does not stand it is built: every entry's slot taken,
    /// the memory of those the stage reads made readable, but for the
    /// entries carried from the list of the fill before ([`Built`]), whose
    /// owed work is then done as a standing list's (and theirs alone: the
    /// build did the work of the entries it found). Where it
    /// stands, a staged slot that may have moved has every entry taken
    /// again, and a count moved leaves owed the work of the entries whose
    /// work lasted until it ([`Lasts`]); then, if any entry is owed, the
    /// work owed by the entries the stage reads is done, and nothing else
    /// is read. None (and the list not made) if the description gives no
    /// layout, an entry needs a single slot and none is free, or there is no
    /// scratch memory.
    ///
    /// 2026-12-18, `CMAC_STAND_SNAPSHOT`: `guard` is the hold of a persistent table's
    /// rewrite lock the caller took, `halves` the stage's half places in the table and
    /// `snap` where this bind's records go. With the switch the write count, the layout and
    /// the records the bind may read (every entry's where the list is built or taken again,
    /// else those of the entries the stage reads; and the half places') are read under the
    /// hold, the hold is let go, and all below reads `snap`. Without it there is no hold
    /// here (the caller keeps its own) and `snap` says that every record is read at its
    /// handle.
    // (A function of its own: a sample of the engine at work then says what it costs, 2026-12-26.)
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn stand<G>(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap: &crate::descriptor::Heap,
        heap_key: usize,
        staged_here: bool,
        (table, first, described): (u64, u32, Described),
        now: Counts,
        reads: Reads<'_>,
        built: &mut Built,
        (guard, halves, snap): (Option<G>, &[u32], &mut StandSnap),
    ) -> Option<()> {
        use crate::tablefill::{self, N};
        let snapping = stand_snapshot() && matches!(described, Described::Persistent(_));
        snap.none();
        let writes = match described {
            Described::Persistent(i) => tablefill::writes(i),
            _ => 0,
        };
        let stands = built.made
            && built.part == self.part
            && built.list == list.id()
            && built.live == self.live.serial()
            && built.heap == heap_key
            && built.writes == writes;
        // The entries with a record: those in the heap ([`entries_in`]).
        let in_heap = entries_in(heap, table);
        // 2026-12-26. A fill whose thread told what it holds: nothing of the table is read.
        if !stands && staged_here && !built.told.is_empty() && matches!(described, Described::Transient(_)) {
            return self.stand_told(list, host, heap_key, (table, first, in_heap), now, reads, built);
        }
        let title = |k: u32| (k < in_heap).then_some(first + k);
        let handle = |k: u32| table + u64::from(k) * 32;
        // `CMAC_STAND_SNAPSHOT`: the records of the layout's entries (`all`), or of those the
        // stage reads that the layout names, and the half places'; of a table of `count`
        // slots.
        let capture = |snap: &mut StandSnap, built: &Built, count: usize, all: bool, some: bool| {
            snap.begin(count);
            if all {
                // 2026-12-20. Every entry's record in batches of one fence, read into
                // room not zeroed first.
                snap.take_all(built.entries.iter().map(|&e| {
                    let k = e & tablefill::INDEX;
                    (k, title(k).map_or(0, |_| handle(k)))
                }));
                snap.halves.extend(halves.iter().map(|&dword| {
                    let at = table + u64::from(dword / 8) * 32;
                    heap.index(at).is_some().then(|| record_whole(at))
                }));
                return;
            }
            let mut take = |k: u32| snap.take(k, title(k).map(|_| handle(k)));
            if some {
                let named = |k: u32| built.at.get(k as usize).is_some_and(|&i| i != 0);
                for (at, &word) in reads.bits.iter().enumerate() {
                    let mut bits = word;
                    while bits != 0 {
                        let k = at as u32 * 64 + bits.trailing_zeros();
                        if named(k) {
                            take(k);
                        }
                        bits &= bits - 1;
                    }
                }
                reads.picks.iter().filter(|&&k| named(k)).for_each(|&k| take(k));
            }
            snap.halves.extend(halves.iter().map(|&dword| {
                let at = table + u64::from(dword / 8) * 32;
                heap.index(at).is_some().then(|| record_whole(at))
            }));
        };
        let mut guard = guard;
        if snapping && stands {
            // A standing list: every entry is read again where a staged slot may have
            // moved; else only what is owed (or may come to be, under counts that moved)
            // by the entries this stage reads, and its entries named by their bytes' place.
            let all = built.counts.moved != now.moved;
            let some = built.owed != 0 || built.counts != now || !built.bytes.is_empty();
            capture(snap, built, built.words.len(), all, some);
            drop(guard.take());
        }
        if !stands {
            // Built from the list of the fill before at this root slot
            // ([`Built`]), where that list would stand now but for the new
            // fill: it stood when this fill was bound, in the same part of
            // the title's list, host list, live serial and view heap, with
            // no staged slot moved since its words were taken, and the
            // layout is the same one and, read now, names the same entries.
            let layout = match described {
                Described::Transient(layout) => layout,
                _ => 0,
            };
            let from_before = std::mem::take(&mut built.prior)
                && layout != 0
                && built.layout == layout
                && built.part == self.part
                && built.list == list.id()
                && built.live == self.live.serial()
                && built.heap == heap_key
                && built.counts.moved == now.moved;
            built.made = false;
            built.from_told = false;
            std::mem::swap(&mut built.entries, &mut built.before);
            std::mem::swap(&mut built.bytes, &mut built.before_bytes);
            built.entries.clear();
            built.bytes.clear();
            let count = tablefill::entries(described, &mut built.entries)?;
            // 2026-12-18. `CMAC_STAND_SNAPSHOT`: the layout was read under the hold; every
            // entry's record is, and the hold ends here.
            if snapping {
                capture(snap, built, count.max(1) as usize, true, true);
            }
            drop(guard.take());
            // The count of changes of host copies, read once before any word is taken:
            // the lists kept below are kept under it, and a list before of another count
            // has each staged word asked again ([`carries_past_change`]).
            let seq = crate::descriptor::stage::seq();
            let told = built.seq != seq;
            // 2026-12-17. Snapshot only live entries of eligible transient
            // fills. A miss reuses those same records in the ordinary walk.
            let mut snapshots;
            let trial = if layout != 0 && staged_here && TransientTables::enabled()
                && (1..=256).contains(&count)
                && (1..=crate::descriptor::TABLE_BATCH).contains(&built.entries.len())
                && built.entries.iter().all(|e| e & tablefill::INDEX < count.min(in_heap))
            {
                snapshots = [[0; 4]; crate::descriptor::TABLE_BATCH];
                let records = &mut snapshots[..built.entries.len()];
                let scope = StagedScope {
                    heap: heap_key, list: list.id(), live: self.live.serial(), counts: now, seq,
                };
                crate::descriptor::snapshot_table(table, &built.entries, records);
                let hash = TransientTables::hash(layout, count, records);
                let key = TransientKey { scope, part: self.part, hash, layout, count };
                if let Some(hit) =
                    self.transient.lookup_past_change(key, &built.entries, records, stream::transient_keep_on_stream())
                    && self.seen.transient_hit_buffers(list, host, key, &hit)
                {
                    static FIRST: std::sync::Once = std::sync::Once::new();
                    FIRST.call_once(|| tracing::info!("NVIDIA transient buffer table reused"));
                    hit.restore_into(built, host.title_null());
                    built.seq = seq;
                    tablefill::add(N::Found, 1);
                    tablefill::add(N::Skipped, 1);
                    return Some(());
                }
                tablefill::built_before(hash);
                Some((key, &*records))
            } else {
                None
            };
            if from_before
                && built.entries.len() == built.before.len()
                && (built.records.len() != built.entries.len()
                    || !sized_for(count, built.words.len(), built.at.len()))
            {
                // (Issue 3844: such a build wrote a record past the end.)
                once!(
                    entries = built.entries.len(),
                    records = built.records.len(),
                    words = built.words.len(),
                    at = built.at.len(),
                    count,
                    "descriptor tables: the list before is short of a record, a word or a place for some entry; built whole (said once)"
                );
            }
            let from_before = from_before
                && count == built.count
                && names_the_same(&built.entries, &built.before, built.records.len())
                && sized_for(count, built.words.len(), built.at.len());
            if !from_before {
                built.words.clear();
                built.words.resize(count.max(1) as usize, host.title_null());
                built.at.clear();
                built.at.resize(built.words.len(), 0);
                built.records.clear();
                built.records.resize(built.entries.len(), None);
            }
            // What lasted until a count that moved is owed again by a
            // carried entry, as by a standing list's below.
            let emptied = (built.counts.buffers, built.counts.textures) != (now.buffers, now.textures);
            let opened = built.counts.objects != now.objects;
            // Whether a word is another than the list before had there (the
            // draws recorded before read that list where it lies).
            let mut changed = !from_before;
            let (mut carried, mut next_bytes) = (0u64, 0);
            built.found.clear();
            if from_before {
                built.found.resize(built.words.len().div_ceil(64), 0);
            }
            built.rebuild_entries(|built, i, e| {
                #[cfg(target_arch = "x86_64")]
                if let Some((_, records)) = trial && stream::stand_prefetch() {
                    StagedMemo::prefetch_ahead(self.staged_memo.as_deref(), records, i);
                }
                let k = e & tablefill::INDEX;
                let slot = k as TableSlot;
                // 2026-12-17. Keep the original load outside the table trial.
                // (2026-12-18: where the record is read, the bind's snapshot with
                // `CMAC_STAND_SNAPSHOT`.)
                let record_at = snap.at(k, handle(k));
                let record = match trial {
                    Some((_, records)) => Some(records[i]),
                    None if snapping => title(k).map(|_| record_bytes_at(record_at)),
                    // SAFETY: an entry of the table in the view heap, 32 bytes.
                    None => title(k).map(|_| unsafe { (handle(k) as *const [u64; 4]).read_unaligned() }),
                };
                // The entry of the list before, if its word was found from
                // this very record; and whether its word names bytes by
                // their place (the slots of those are in the entries' order).
                let before = (from_before && record.is_some() && built.records[i] == record).then(|| built.before[i]);
                let was_bytes = from_before && built.before_bytes.get(next_bytes) == Some(&slot);
                next_bytes += usize::from(was_bytes);
                // 2026-12-22, another port: once a change of host copies was told, only
                // what still answers ([`carries_past_change`]).
                let before = before.filter(|&old| {
                    !told || record.as_ref().is_some_and(|r| carries_past_change(Own::of(old), r, built.words[k as usize]))
                });
                // Carried: a staged view's slot or the null slot, bytes'
                // place, the place of constants the card reads in place.
                let carries = |old: u32| match Own::of(old) {
                    Own::None => true,
                    Own::Place => was_bytes || built.words[k as usize] & cmac_shader::emit::CONSTANTS_IN_HEAP != 0,
                    Own::View | Own::Refused => false,
                };
                let kept = match before {
                    Some(old) if carries(old) => {
                        #[cfg(feature = "diagnostics")]
                        self.carry_checked(list, title(k), host, heap_key, staged_here, record_at, old, built.words[k as usize], was_bytes);
                        let carried_entry = match Lasts::of(old) {
                            Lasts::Counts if emptied => old | OWED,
                            Lasts::Opening if opened => old | OWED,
                            _ => old,
                        };
                        if was_bytes {
                            built.bytes.push(slot);
                        }
                        carried += 1;
                        return Some(carried_entry);
                    }
                    // A single slot of the list's own with a view of the
                    // record: taken again for the same record, as at a walk
                    // again. (A constant view's bytes are taken anew.)
                    Some(old) if Own::of(old) != Own::Place => {
                        Some((Own::of(old), table_word_slot(built.words[k as usize])))
                    }
                    _ => None,
                };
                if from_before {
                    built.found[k as usize / 64] |= 1 << (k % 64);
                }
                let entry = match title(k).and_then(|_| bytes_word(list, host, record_at)) {
                    Some(word) => {
                        built.bytes.push(slot);
                        Entry { word, owed: false, lasts: Lasts::List, own: Own::Place }
                    }
                    None => {
                        self.list_entry(list, title(k), host, heap_key, staged_here, record_at, entry_kind(e), reads.has(k), kept)?
                    }
                };
                if crate::cardzones::times() && !reads.has(k) {
                    let n = match entry.own {
                        Own::Place if entry_kind(e) == ResourceType::Cbv => N::UnreadConstants,
                        Own::Place => N::UnreadBytes,
                        Own::None => N::UnreadViews,
                        _ => N::UnreadOther,
                    };
                    tablefill::add(n, 1);
                }
                changed |= entry.word != built.words[k as usize];
                built.words[k as usize] = entry.word;
                built.at[k as usize] = i as u16 + 1;
                built.records[i] = record;
                Some(walked(e, &entry))
            })?;
            if changed {
                (built.chunk, built.offset) = self.put(list, heap_key, host, &built.words)?;
            }
            (built.part, built.list, built.live, built.heap, built.writes) =
                (self.part, list.id(), self.live.serial(), heap_key, writes);
            (built.counts, built.count, built.layout, built.made) = (now, count, layout, true);
            built.seq = seq;
            // 2026-12-17. Admit only complete lists with zero pending work.
            if let Some((key, _)) = trial && self.seen.transient_buffers(list, host, key, built) {
                self.transient.remember(key, built, host.title_null());
            }
            tablefill::add(if matches!(described, Described::Persistent(_)) { N::BuiltPersistent } else { N::BuiltTransient }, 1);
            tablefill::add(N::Entries, built.entries.len() as u64);
            tablefill::add(N::Bytes, built.bytes.len() as u64);
            if !from_before {
                return Some(());
            }
            tablefill::add(N::Carries, 1);
            tablefill::add(N::Carried, carried);
            tablefill::add(N::CarriesInPlace, u64::from(!changed));
            // (The work owed by the carried entries this stage reads: below,
            // as a standing list's; not that of the entries found anew,
            // whose work this build did.)
        }
        if built.counts.moved != now.moved {
            // Taken again by the function that built it: a word that changed
            // (a staged view's slot moved) is written with the rest anew, as
            // the draws recorded before read the list where it lies.
            tablefill::add(N::Retaken, 1);
            // Rev 7, 2026-12-15. Keep the same guarded descriptor walk and
            // immediate word updates, including repeated slots. Only the
            // byte-slot lookup and pending-work accounting change.
            let changed = built.retake(crate::rev7::cpu(), |k, e, word| {
                let kept = match Own::of(e) {
                    Own::None => None,
                    Own::Place => Some((Own::Place, word)),
                    own => Some((own, table_word_slot(word))),
                };
                self.list_entry(list, title(k), host, heap_key, staged_here, snap.at(k, handle(k)), entry_kind(e), reads.has(k), kept)
            })?;
            if changed {
                let Some(place) = self.put(list, heap_key, host, &built.words) else {
                    built.made = false;
                    return None;
                };
                (built.chunk, built.offset) = place;
            }
            built.counts = now;
            return Some(());
        }
        if built.counts != now {
            // What lasted until a count that moved is owed again: bits
            // emptied, a write lock on a buffer object opened.
            let emptied = (built.counts.buffers, built.counts.textures) != (now.buffers, now.textures);
            let opened = built.counts.objects != now.objects;
            if emptied {
                tablefill::add(N::Emptied, 1);
            }
            if opened {
                tablefill::add(N::Opened, 1);
            }
            // Rev 7, 2026-12-15. Rebuild the pending bits in this walk
            // when only the buffer, texture or object counts changed.
            built.invalidate_counts(crate::rev7::cpu(), emptied, opened)?;
            built.counts = now;
        }
        // Nothing owed by any entry: nothing to read.
        if built.owed == 0 {
            built.found.clear();
            if stands {
                tablefill::add(N::Found, 1);
                tablefill::add(N::Skipped, 1);
            }
            return Some(());
        }
        // The work owed by the entries this stage reads: those it names,
        // then those the bind selects beside them.
        let mut worked = 0;
        let mut work = |state: &mut Self, built: &mut Built, k: u32| {
            let i = usize::from(built.at[k as usize]) - 1;
            let e = built.entries[i];
            worked += 1;
            if let Some(lasts) = state.read_entry(list, title(k), built.words[k as usize], snap.at(k, handle(k)), entry_kind(e)) {
                built.entries[i] = e & !(OWED | 3 << LASTS_SHIFT) | (lasts as u32) << LASTS_SHIFT;
                built.owed -= 1;
                built.owing[k as usize / 64] &= !(1 << (k % 64));
            }
        };
        for at in 0..built.owing.len().min(reads.bits.len()) {
            let mut both = built.owing[at] & reads.bits[at] & !built.found.get(at).copied().unwrap_or(0);
            while both != 0 {
                work(self, built, at as u32 * 64 + both.trailing_zeros());
                both &= both - 1;
            }
        }
        for &k in reads.picks {
            if !reads.names(k) && built.owes(k) && !built.found.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0) {
                work(self, built, k);
            }
        }
        built.found.clear();
        if !stands {
            // (A list just built: not a bind of a standing list.)
        } else if worked == 0 {
            tablefill::add(N::Found, 1);
        } else {
            tablefill::add(N::Worked, 1);
            tablefill::add(N::WorkedEntries, worked);
        }
        Some(())
    }

    /// 2026-12-26. [`State::stand`] of a transient table whose list does not stand and whose
    /// entries the thread that filled it told (`crate::tabletold`): the list a build makes, with
    /// no record read. Each word is the one [`bytes_word`] or [`State::list_entry`] gives for
    /// the entry's record:
    ///
    /// - bytes of the fed heap, and with the native tables constants of it: their place in the
    ///   heap view; the list's reads of them are noted together;
    /// - a staged view the list named already: its slot, by the same two questions
    ///   [`State::list_entry`] asks ([`Seen`]: named, ready). The slot was looked up at the fill,
    ///   and is what a look gives now while `stage::moved` is what it was then;
    /// - every other entry goes through [`State::list_entry`], with the record made again
    ///   from the line's two words where they say it whole, else read where it lies.
    ///
    /// Nothing is carried from the list of the fill before: a line costs less than the
    /// comparison did. (So the list keeps no records, and `prior` and `layout` say that no
    /// later build may start from it.)
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn stand_told(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        (table, first, in_heap): (u64, u32, u32),
        now: Counts,
        reads: Reads<'_>,
        built: &mut Built,
    ) -> Option<()> {
        use crate::descriptor::{self, stage};
        use crate::tablefill::{self, N};
        use crate::tabletold::Line;
        let (moved, count) = built.told_under;
        // (The slots told are what a look gives now.)
        let same = moved == now.moved;
        let null = host.title_null();
        let size = count.max(1) as usize;
        (built.made, built.prior, built.layout, built.from_told) = (false, false, 0, true);
        built.entries.clear();
        built.bytes.clear();
        built.records.clear();
        built.found.clear();
        built.words.clear();
        built.words.resize(size, null);
        built.at.clear();
        built.at.resize(size, 0);
        built.reset_owing();
        // (Taken out while it is read: a list that could not be made is told no more, and its
        // next bind reads the records.)
        let told = std::mem::take(&mut built.told);
        let heap = crate::heapfeed::fed_range();
        // (By the lines' kind.)
        let mut asked = [0u64; 4];
        if crate::tabletold::checks() {
            tablefill::add(N::ToldOther, crate::tabletold::other(&told, table, in_heap, same));
        }
        for (i, &line) in told.iter().enumerate() {
            let e = line.entry();
            let k = e & tablefill::INDEX;
            let title = (k < in_heap).then_some(first + k);
            let read = reads.has(k);
            let quick = match line.kind() {
                Line::BYTES if title.is_some() => heap.and_then(|(start, _)| {
                    let (at, len) = line.bytes(start);
                    let word = cmac_shader::emit::BYTES_IN_HEAP | host.heap_view(at, len)?;
                    // (Constants by their place are the entry's word for every stage: they are
                    // no view a stage could ask for as a slot. `State::list_entry`.)
                    if line.constants() {
                        crate::host::CONSTANTS_IN_PLACE.add(1);
                    } else {
                        built.bytes.push(k as TableSlot);
                    }
                    Some(Entry { word, owed: false, lasts: Lasts::List, own: Own::Place })
                }),
                Line::STAGED if same && title.is_some() => {
                    let (index, shift, texture) = line.slot();
                    stage::numbered(index).filter(|&n| self.seen.named.test(n)).and_then(|n| {
                        let ready = self.seen.ready(list, n, entry_kind(e), texture);
                        (ready.is_some() || !read).then(|| Entry {
                            word: pack_staged_word(index, Some(shift), host),
                            owed: ready.is_none(),
                            lasts: ready.unwrap_or(Lasts::Counts),
                            own: Own::None,
                        })
                    })
                }
                _ => None,
            };
            let entry = match quick {
                Some(entry) => entry,
                None => {
                    asked[line.kind() as usize] += 1;
                    let at = table + u64::from(k) * 32;
                    let again;
                    let alone = line.kind() != Line::RECORD && descriptor::words_alone(line.generation);
                    let handle = if alone {
                        again = descriptor::record_of(line.i, line.generation);
                        snapped(&again)
                    } else {
                        at
                    };
                    match title.filter(|_| !alone).and_then(|_| bytes_word(list, host, at)) {
                        Some(word) => {
                            built.bytes.push(k as TableSlot);
                            Entry { word, owed: false, lasts: Lasts::List, own: Own::Place }
                        }
                        None => self.list_entry(list, title, host, heap_key, true, handle, entry_kind(e), read, None)?,
                    }
                }
            };
            built.words[k as usize] = entry.word;
            built.at[k as usize] = i as u16 + 1;
            let e = walked(e, &entry);
            built.entries.push(e);
            built.note_owed(e);
        }
        // The list's reads of the fed heap: the copy held once, its ranges noted together.
        if let Some((start, _)) = heap
            && let mut lines = told.iter().filter(|l| l.kind() == Line::BYTES && l.entry() & tablefill::INDEX < in_heap)
            && let Some(line) = lines.next()
        {
            let (at, len) = line.bytes(start);
            if let Some(copy) = crate::heapfeed::copy_holding(at, u64::from(len)) {
                copy.refresh(list, at, u64::from(len), Ask::sized(Who::TableSrv, u64::from(len)));
                crate::heapfeed::reads_all(
                    list.fed_names(),
                    lines.map(|l| {
                        let (at, len) = l.bytes(start);
                        (at, u64::from(len))
                    }),
                );
            }
        }
        built.told = told;
        (built.chunk, built.offset) = self.put(list, heap_key, host, &built.words)?;
        (built.part, built.list, built.live, built.heap, built.writes) = (self.part, list.id(), self.live.serial(), heap_key, 0);
        (built.counts, built.count, built.made) = (now, count, true);
        tablefill::add(N::BuiltTransient, 1);
        tablefill::add(N::Entries, built.entries.len() as u64);
        tablefill::add(N::Bytes, built.bytes.len() as u64);
        tablefill::add(N::Told, 1);
        tablefill::add(N::ToldRecord, asked[Line::RECORD as usize] + asked[Line::BYTES as usize]);
        tablefill::add(N::ToldFirst, asked[Line::STAGED as usize]);
        tablefill::add(N::ToldNamed, asked[Line::NAMED as usize]);
        Some(())
    }

    /// Diagnostics builds: the word a build finds
    /// for the record at `handle`, against `word`, which the list carries
    /// for it from the list before as entry `old`. Found as a build finds it
    /// for a stage that does not read the entry (a view not staged yet is
    /// made, nothing is made readable). The first differences are said.
    #[cfg(feature = "diagnostics")]
    #[allow(clippy::too_many_arguments)]
    fn carry_checked(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        old: u32,
        word: u32,
        was_bytes: bool,
    ) {
        use crate::tablefill::{self, N};
        let found = if was_bytes {
            bytes_word(list, host, handle)
        } else {
            self.list_entry(list, title, host, heap_key, staged_here, handle, entry_kind(old), false, None)
                .filter(|e| e.own == Own::of(old))
                .map(|e| e.word)
        };
        tablefill::add(N::CarryCompared, 1);
        if found == Some(word) {
            return;
        }
        // A slot of a set of views of per-frame memory that ended (a new
        // frame began, or the set was full): a build makes the view again
        // in the thread's new set, and the list's word shows the same view
        // until the list ends (`stage::moved`), as a standing list's does.
        let record = staged_record_at(handle);
        if !was_bytes && Own::of(old) == Own::None && crate::descriptor::stage::of_ended_set(table_word_slot(word)) {
            tablefill::add(N::CarrySetEnded, 1);
            return;
        }
        tablefill::add(N::CarryDifferent, 1);
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                handle = format_args!("{handle:#x}"),
                word = format_args!("{word:#x}"),
                found = ?found.map(|w| format!("{w:#x}")),
                was_bytes,
                own = Own::of(old) as u32,
                record = ?record.map(|r| format!("i {:#x} generation {:#x} carried {:x?}", r.i, r.generation, r.carried)),
                quick = ?record.as_ref().and_then(crate::descriptor::stage::quick).map(|q| format!("{:#x} carried {}", q.index, q.carried)),
                "table lists: a list carries for a record another word than a build finds (the first 8 are said)"
            );
        }
    }

    // 2026-12-17. Only shortcut the record lookup. Both callers retain
    // numbered-slot, list ownership and current read/write readiness checks.
    //
    // 2026-12-22. `looked`: what the look at the record's entry found, if one was made (the memo
    // had no way), for the same bind's `take_looked` or `find_looked`.
    #[inline]
    fn staged_quick(
        &mut self,
        r: &crate::descriptor::Record,
        looked: &mut Option<crate::descriptor::stage::Looked>,
    ) -> Option<crate::descriptor::stage::Quick> {
        use crate::descriptor::stage;
        match &mut self.staged_memo {
            Some(memo) => memo.resolve(r, stage::moved(), || stage::look(r, looked)),
            None => stage::look(r, looked),
        }
    }

    /// The memory of a list's entry made readable for a stage that reads
    /// it, at a bind after the one that took its slot: `word` is the list's
    /// word for the record at `handle`, an entry its layout names as `kind`,
    /// and stands ([`Built`]). Whether nothing is owed at its next read, and
    /// for how long: the list's bits say its staged slot is ready
    /// ([`Seen`]), or `readable` gave a steady answer. The view is the one
    /// the record names, found with nothing taken or made: a staged view at
    /// the slot the record gives with one load (`stage::quick`), else the
    /// record's own view. `title`: as for [`State::list_entry`].
    fn read_entry(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        word: u32,
        handle: u64,
        kind: ResourceType,
    ) -> Option<Lasts> {
        use crate::descriptor::stage;
        if title.is_none() {
            return Some(Lasts::List);
        }
        let slot = if word & cmac_shader::emit::BYTES_IN_HEAP == 0 {
            Some(table_word_slot(word))
        } else {
            None
        };
        let mut looked = None;
        if let Some(slot) = slot
            && let Some(r) = staged_record_at(handle)
            && let Some(q) = self.staged_quick(&r, &mut looked)
            && q.index == slot
            && let Some(n) = stage::numbered(slot)
        {
            if self.seen.named.test(n)
                && let Some(lasts) = self.seen.ready(list, n, kind, q.texture)
            {
                #[cfg(feature = "diagnostics")]
                self.repeat_checked(list, &r, !q.texture);
                count_view(Sight::Repeat);
                return Some(lasts);
            }
            // (What the look found is at `slot`.)
            if let Some(taken) = stage::find_looked(&r, &self.live, looked)
                && (looked.is_some() || taken.index() == slot)
            {
                return match readable(list, kind, taken.view(), Some(&taken)) {
                    Some(steady) if self.seen.named.test(n) => {
                        self.seen.made_ready(list, n, steady);
                        Some(steady.lasts())
                    }
                    _ => None,
                };
            }
        }
        match view_recorded_at(handle) {
            Some(View::Constant(..)) | None => Some(Lasts::List),
            Some(view) => readable(list, kind, &view, None).map(Steady::lasts),
        }
    }

    /// The list at `at` (a root slot's of graphics or of compute, or a
    /// persistent table's), made empty where there is none yet.
    fn built_mut(&mut self, compute: bool, at: At) -> &mut Box<Built> {
        match at {
            At::Slot(slot) => &mut self.table_slots[usize::from(compute)][usize::from(slot)].built,
            At::Persistent(i) => {
                let pool = &mut self.built_pool;
                self.persistent.entry(i).or_insert_with(|| pool.pop().unwrap_or_default())
            }
        }
    }

    fn built_ref_opt(&self, compute: bool, at: At) -> Option<&Built> {
        match at {
            At::Slot(slot) => self.table_slots[usize::from(compute)].get(usize::from(slot)).map(|s| &*s.built),
            At::Persistent(i) => self.persistent.get(&i).map(|b| &**b),
        }
    }

    /// The list at `at`, which [`State::built_mut`] has made.
    fn built_ref(&self, compute: bool, at: At) -> &Built {
        match at {
            At::Slot(slot) => &self.table_slots[usize::from(compute)][usize::from(slot)].built,
            At::Persistent(i) => &self.persistent[&i],
        }
    }

    /// Room for `n` words of lists in `list`'s scratch memory: the chunk
    /// they lie in (its buffer, as a number), their byte offset there and
    /// their CPU address. The chunk's raw view, what a stage reads its
    /// lists through (`t<SLOT_TABLES>`), is made at a single slot of the
    /// list's own when a list first lies in the chunk. None without scratch
    /// memory or a free slot.
    fn place(
        &mut self,
        list: &HostList,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
        n: usize,
    ) -> Option<(usize, u64, *mut u32)> {
        // (The chunk's buffer is lent for this call, not counted: the list
        // holds the chunk until its reset, `HostList::scratch_view`.)
        // (2026-12-22: on 256 bytes where a list may be read as a root constant view too.)
        let room = if list_words_align() == 1 {
            list.scratch_words(n)
        } else {
            (n > 0).then(|| list.scratch_view(n as u64 * 4)).flatten().map(|(buffer, offset, _, data)| (buffer, offset, data.cast()))
        };
        let Some((buffer, offset, to)) = room else {
            once!("draw: dropped, no scratch memory for a stage's table lists");
            return None;
        };
        let chunk = buffer.as_raw() as usize;
        if !self.list_views.contains_key(&(heap_key, chunk)) {
            let view = self.single(heap_key, host)?;
            // SAFETY: a live buffer.
            let width = unsafe { buffer.GetDesc() }.Width;
            host.raw_at(view, &buffer, 0, width);
            self.list_views.insert((heap_key, chunk), view);
        }
        Some((chunk, offset, to))
    }

    /// `words` written into `list`'s scratch memory ([`State::place`]):
    /// their chunk and byte offset.
    fn put(
        &mut self,
        list: &HostList,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
        words: &[u32],
    ) -> Option<(usize, u64)> {
        // 2026-12-17. A5. This point follows all descriptor refreshes,
        // raw shift packing and access checks. Reuse just the scratch copy.
        let trial = if BundleWords::enabled() {
            BundleWords::key(heap_key, list.id(), self.live.serial(), self.part, words)
        } else {
            None
        };
        if let Some(key) = trial
            && let Some(place) = self.bundles.lookup(key, words, |chunk| self.list_views.get(&(heap_key, chunk)).copied())
        {
            static FIRST: std::sync::Once = std::sync::Once::new();
            FIRST.call_once(|| tracing::info!("NVIDIA packed table scratch reused"));
            return Some(place);
        }
        let (chunk, offset, to) = self.place(list, heap_key, host, words.len())?;
        // SAFETY: room for these words of the list's scratch memory, which
        // nothing else writes.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), to, words.len()) };
        // 2026-12-17. Never admit a failed placement or a missing raw view.
        if let Some(key) = trial && let Some(&view) = self.list_views.get(&(heap_key, chunk)) {
            self.bundles.remember(key, words, chunk, offset, view);
        }
        Some((chunk, offset))
    }

    /// The word a table's list holds for the record at `handle`, an entry
    /// its layout names as `kind`: the host view slot of its staged view; a
    /// single slot of the list's own for a view not staged here; the null
    /// slot for no view. For a constant view, where its constants lie: their
    /// offset in the heap view, or a single slot of the list's own made a
    /// raw view of them ([`table_constants`]). `read`: the binding stage
    /// reads the entry, and the view's memory is made readable for `kind`.
    /// The entry says whether that work is owed at its next read by a
    /// stage: unless the list's bits say its staged slot is ready
    /// ([`Seen`]), or `readable` gave a steady answer for a view at a slot
    /// of the list's own; and how long the work done stands ([`Lasts`]). A
    /// constant view's place owes nothing while the list stands: its bytes
    /// were asked for when it was made. None if a single slot is needed and
    /// none is free. `title`: the index of the record's descriptor in its
    /// heap, none past the heap's end (the caller's [`entries_in`]).
    ///
    /// `kept`: at a walk again of a list, the entry's word as built when it
    /// is the list's own ([`Own`]): taken again where the record still asks
    /// for that kind of word, with its view's memory made readable again and
    /// nothing made.
    ///
    /// A staged slot the list named already whose view the list made
    /// readable with nothing left to do ([`Seen`]) is named with no more
    /// work: its record's slot is found with one load
    /// (`crate::descriptor::stage::quick`). Otherwise the view is taken
    /// (found, or made now; nothing is held for it, [`State::live`]) and
    /// made readable.
    #[allow(clippy::too_many_arguments)]
    fn list_entry(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        kind: ResourceType,
        read: bool,
        kept: Option<(Own, u32)>,
    ) -> Option<Entry> {
        use crate::descriptor::stage::{self, Found, Got};
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        let count = |_what: usize| {
            #[cfg(feature = "diagnostics")]
            drawstat::add(_what, 1);
        };
        #[cfg(feature = "diagnostics")]
        let (staged_kind, constant_kind, single_kind, null_kind, elsewhere_kind) =
            (drawstat::LIST_STAGED, drawstat::LIST_CONSTANT, drawstat::LIST_SINGLE, drawstat::LIST_NULL, drawstat::LIST_ELSEWHERE);
        #[cfg(feature = "diagnostics")]
        let constant_made_kind = drawstat::CONSTANTS_MADE;
        #[cfg(not(feature = "diagnostics"))]
        let (staged_kind, constant_kind, single_kind, null_kind, elsewhere_kind, constant_made_kind) = (0, 0, 0, 0, 0, 0);
        // The word kept for the entry, if it was of this kind.
        let kept_as = |own: Own| kept.and_then(|(was, word)| (was == own).then_some(word));
        // Diagnostics: an entry the layout names as constants whose record
        // is another view's (the stage reads that view's slot as a raw view
        // of constants).
        let as_constants = || {
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::CONSTANTS_OTHER_RECORD, u64::from(kind == ResourceType::Cbv));
        };
        if title.is_none() {
            count(null_kind);
            return Some(Entry { word: host.title_null(), owed: false, lasts: Lasts::List, own: Own::None });
        }
        let record = staged_record_at(handle);
        // Named by the list already, with nothing left to make readable (or
        // nothing to make readable now: the stage does not read it).
        let mut looked = None;
        if staged_here
            && let Some(r) = &record
            && let Some(q) = self.staged_quick(r, &mut looked)
            && let Some(n) = stage::numbered(q.index)
            && self.seen.named.test(n)
        {
            let ready = self.seen.ready(list, n, kind, q.texture);
            if ready.is_some() || !read {
                #[cfg(feature = "diagnostics")]
                self.repeat_checked(list, r, read && !q.texture);
                count_view(if q.carried { Sight::Carried } else { Sight::Table });
                count_view(Sight::Repeat);
                count(staged_kind);
                as_constants();
                let lasts = ready.unwrap_or(Lasts::Counts);
                return Some(Entry { word: pack_staged_word(q.index, q.shift, host), owed: ready.is_none(), lasts, own: Own::None });
            }
        }
        // What follows a view's slot: its memory made readable if the stage
        // reads the entry.
        let after = |view: &View, staged: Option<&stage::Taken>| {
            if read { readable(list, kind, view, staged) } else { None }
        };
        // A buffer view the stage reads left null: counted by why for the
        // stage's program (`crate::nullviews`).
        #[cfg(feature = "diagnostics")]
        crate::nullviews::clear();
        let null_read = |_view: &View| {
            #[cfg(feature = "diagnostics")]
            if read {
                crate::nullviews::note(crate::nullviews::buffer_why(crate::nullviews::last()), 0, 0, _view);
            }
        };
        let view = match record {
            Some(r) if staged_here => match stage::take_looked(&r, &self.live, looked) {
                Got::Staged(taken) => {
                    // What its making noted (a structured view read raw).
                    #[cfg(feature = "diagnostics")]
                    let why = taken.why();
                    #[cfg(not(feature = "diagnostics"))]
                    let why = 0;
                    #[cfg(feature = "diagnostics")]
                    if read {
                        crate::nullviews::note(crate::nullviews::buffer_why(why), 0, 0, taken.view());
                    }
                    // (2026-12-22: the slot, its shift and whether it views a texture are the
                    // look's where that found the view.)
                    let index = looked.map_or_else(|| taken.index(), |l| l.index);
                    let n = stage::numbered(index);
                    count_view(match (taken.made, taken.found) {
                        (true, _) => Sight::Made,
                        (false, Found::Table) => Sight::Table,
                        (false, Found::Carried) => Sight::Carried,
                        (false, Found::Fallback) => Sight::Fallback,
                    });
                    match n {
                        Some(n) if self.seen.named.test(n) => count_view(Sight::Repeat),
                        _ => {
                            count_view(Sight::First);
                            if let Some(n) = n {
                                self.seen.named.set(n);
                            }
                        }
                    }
                    let texture = looked.map_or_else(|| crate::descriptor::host::is_texture_view(taken.view()), |l| l.texture);
                    // (A view whose making noted something is made
                    // readable at every use: the note is counted so.)
                    if !n.is_some_and(|n| self.seen.ready(list, n, kind, texture).is_some())
                        && let Some(steady) = after(taken.view(), Some(&taken))
                        && let Some(n) = n
                        && why == 0
                    {
                        self.seen.made_ready(list, n, steady);
                    }
                    // Owed at its next read unless the list's bits say the
                    // slot is ready for the kind.
                    let ready = n.and_then(|n| self.seen.ready(list, n, kind, texture));
                    count(staged_kind);
                    as_constants();
                    let lasts = ready.unwrap_or(Lasts::Counts);
                    let word = pack_staged_word(index, looked.map(|l| l.shift), host);
                    return Some(Entry { word, owed: ready.is_none(), lasts, own: Own::None });
                }
                Got::Direct(view) | Got::Other(view) => Some(view),
                Got::Refused(view) => {
                    null_read(&view);
                    let index = match kept_as(Own::Refused) {
                        Some(index) => index,
                        None => {
                            let index = self.single(heap_key, host)?;
                            host.make_null_for(index, &view);
                            index
                        }
                    };
                    let steady = after(&view, None);
                    count(single_kind);
                    as_constants();
                    return Some(Entry { word: pack_table_word(index, host), owed: steady.is_none(), lasts: lasts_of(steady), own: Own::Refused });
                }
                Got::Gone => None,
            },
            _ => {
                let view = view_recorded_at(handle);
                if record.is_some() && view.as_ref().is_some_and(|v| !matches!(v, View::Constant(..))) {
                    count(elsewhere_kind);
                }
                view
            }
        };
        let constants = |word: u32| Some(Entry { word, owed: false, lasts: Lasts::List, own: Own::Place });
        // A constant view's place, kept: its bytes were asked for when it was
        // made.
        if matches!(view, Some(View::Constant(..)))
            && let Some(word) = kept_as(Own::Place)
        {
            count(constant_kind);
            return constants(word);
        }
        // (2026-12-22: not 0 where the constants are in fresh scratch memory, `raw_single`.)
        let mut filled = 0;
        match view {
            // The null constant view (no address, or no bytes): the
            // console's view of no bytes reads zeros, so does the raw view
            // the shader reads it through. (A raw view of its scratch would
            // hold no fewer than four bytes, which no fill writes.)
            Some(View::Constant(address, size)) if address == 0 || size == 0 => {
                let index = self.null_constants(heap_key, host)?;
                count(constant_kind);
                #[cfg(feature = "diagnostics")]
                drawstat::add(drawstat::CONSTANTS_NULL, 1);
                constants(index)
            }
            // A constant view: where its constants lie, for the shader's
            // raw loads (`cmac_shader::emit::SLOT_TABLES`).
            Some(View::Constant(address, size)) => match table_constants(list, Some(host), &mut self.memo, address, size, Some(&mut filled)) {
                Some(Constants::InHeap(units)) => {
                    count(constant_kind);
                    // Diagnostics: the bytes kept for the compare once the
                    // list has run (`crate::constcheck`); and an entry the
                    // layout names as another kind of view, which reads the
                    // null slot for this dword.
                    #[cfg(feature = "diagnostics")]
                    {
                        list.heap_constants(address, size, self.pipeline);
                        drawstat::add(drawstat::CONSTANTS_OTHER_KIND, u64::from(kind != ResourceType::Cbv));
                    }
                    constants(cmac_shader::emit::CONSTANTS_IN_HEAP | units)
                }
                Some(Constants::At(buffer, offset)) => {
                    // (With the room a constant buffer view of them had:
                    // each source holds them on 256 bytes.)
                    let bytes = (offset, u64::from(size).next_multiple_of(256));
                    // (Fresh scratch memory is asked for again with `CMAC_CONSTANTS_ONCE`: its view is found then too.)
                    let (index, made) = self.raw_single(heap_key, host, &buffer, bytes, filled != 0 && !constants_once::on())?;
                    count(constant_kind);
                    if made {
                        count(constant_made_kind);
                    }
                    constants(index)
                }
                None => {
                    count(null_kind);
                    Some(Entry { word: host.title_null(), owed: false, lasts: Lasts::List, own: Own::None })
                }
            },
            Some(view) => {
                let index = match kept_as(Own::View) {
                    Some(index) => index,
                    None => self.held_single(heap_key, host, &view)?,
                };
                null_read(&view);
                let steady = after(&view, None);
                count(single_kind);
                as_constants();
                Some(Entry { word: pack_table_word(index, host), owed: steady.is_none(), lasts: lasts_of(steady), own: Own::View })
            }
            None => {
                once!("table entry: one its layout names holds no view, it is given the null slot");
                count(null_kind);
                Some(Entry { word: host.title_null(), owed: false, lasts: Lasts::List, own: Own::None })
            }
        }
    }

    /// A list's entry for the view whose record is at `handle`, made in a
    /// single slot of the stage's own list, for a stage whose program takes
    /// as a slot alone an entry named by its bytes' place ([`bytes_word`],
    /// `slot_views`); the view's
    /// memory made readable as `kind`, the layout's class of the entry. The
    /// null slot where the record names no view; None if no single slot is
    /// free.
    fn view_entry(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        handle: u64,
        kind: ResourceType,
        now: Counts,
    ) -> Option<u32> {
        self.view_entry_kept(list, host, heap_key, handle, kind, now).map(|(word, _)| word)
    }

    /// [`State::view_entry`], and whether the word is the one it gives at a later bind under the same
    /// counts with nothing asked again: it keeps those whose memory is steady.
    fn view_entry_kept(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        handle: u64,
        kind: ResourceType,
        now: Counts,
    ) -> Option<(u32, bool)> {
        // Under those a standing list's entry is not looked at again either
        // ([`State::stand`] works only owed entries). (2026-12-18: or the record read
        // before, `CMAC_STAND_SNAPSHOT`.)
        let record = record_bytes_at(handle);
        let class = match kind {
            ResourceType::Srv => 0u8,
            ResourceType::Uav => 1,
            ResourceType::Cbv => 2,
            _ => 3,
        };
        let stamp = ByteViewStamp { part: self.part, list: list.id(), live: self.live.serial(), counts: now };
        let cache = byte_view_cache();
        if cache && let Some(&(word, made)) = self.byte_views.get(&(heap_key, record, class)) && made == stamp {
            return Some((word, true));
        }
        let Some(view) = view_recorded_at(handle) else {
            return Some((host.title_null(), false));
        };
        let index = self.held_single(heap_key, host, &view)?;
        let steady = readable(list, kind, &view, None);
        crate::tablefill::add(crate::tablefill::N::ByteViews, 1);
        // The cache above keeps that word, not the bare slot: the slot holds the same
        // view under the same stamp, so its shift is the same too.
        let word = pack_table_word(index, host);
        let kept = cache && steady.is_some();
        if kept {
            self.byte_views.insert((heap_key, record, class), (word, stamp));
        }
        Some((word, kept))
    }

    /// A list's entry for `view`, at a place the shader moves halves
    /// through, shown as `twin`, its unsigned twin (`crate::halves`): a
    /// single slot of the stage's own list; the view's memory made readable
    /// as `kind`, the layout's class of the entry. None if no single slot is
    /// free.
    fn twin_entry(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        view: &View,
        twin: &View,
        kind: ResourceType,
    ) -> Option<u32> {
        let index = self.held_single(heap_key, host, twin)?;
        readable(list, kind, view, None);
        crate::halves::add(crate::halves::N::Twins, 1);
        Some(pack_table_word(index, host))
    }

    /// Diagnostics builds, at an entry of
    /// record `r` named with no more work as a staged slot: (`refreshed`: a
    /// buffer view made readable) the list has its refresh, or holds its
    /// copy whose card buffer is the layer's; of a buffer object's copy, if
    /// no write lock on an object opened since the bind's count ([`Seen`])
    /// and one on this object is open, the list noted its use under the open
    /// lock (the lock was open at the ask the slot's bit stands on).
    #[cfg(feature = "diagnostics")]
    fn repeat_checked(&self, list: &HostList, r: &crate::descriptor::Record, refreshed: bool) {
        use crate::descriptor::host::drawstat;
        drawstat::add(drawstat::REPEAT_COMPARED, 1);
        let Some(taken) = crate::descriptor::stage::find(r, &self.live) else {
            return;
        };
        let Some(((shadow, address, len), _, _)) = taken.answer().filter(|_| refreshed) else {
            return;
        };
        if !shadow.refresh_asked(list, address, len) {
            repeat_differs("a staged buffer view's refresh or its copy's hold", address, list.refresh_key().1);
        }
        if let Some(object) = shadow.object()
            && object.in_class()
            && self.seen.opened == crate::bufobj::opened()
            && object.lock_open()
            && !list.noted_open_use(object)
        {
            repeat_differs("a buffer object's use under an open write lock", address, self.seen.opened);
        }
    }

    /// The slot of the list's own, in the view heap `heap_key`, that reads
    /// zeros as a raw view: what a table's null constant view is read
    /// through. Made at the list's first such entry, held with its other
    /// dynamic slots; kept in `list_views` under no chunk.
    fn null_constants(&mut self, heap_key: usize, host: &crate::descriptor::host::HostHeap) -> Option<u32> {
        if let Some(&index) = self.list_views.get(&(heap_key, 0)) {
            return Some(index);
        }
        let index = self.single(heap_key, host)?;
        host.null_raw_at(index);
        self.list_views.insert((heap_key, 0), index);
        Some(index)
    }

    /// A single dynamic slot of the view heap `heap_key`
    /// for this list, taken [`SINGLES_AT_ONCE`] at a time and held with the
    /// list's other dynamic slots until its submission has run.
    fn single(&mut self, heap_key: usize, host: &crate::descriptor::host::HostHeap) -> Option<u32> {
        if self.singles.0 != heap_key {
            self.singles = (heap_key, Vec::new());
        }
        if let Some(index) = self.singles.1.pop() {
            return Some(index);
        }
        let (first, n) = match host.dynamic(SINGLES_AT_ONCE) {
            Some(first) => (first, SINGLES_AT_ONCE),
            None => (host.dynamic(1)?, 1),
        };
        self.dynamic.push((heap_key, first, n));
        #[cfg(feature = "diagnostics")]
        crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::LIST_SINGLES, u64::from(n));
        self.singles.1.extend((first + 1..first + n).rev());
        Some(first)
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
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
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

    /// With frame generation (`crate::hudless`), before a draw into one
    /// colour target without depth: if the target is one the title
    /// presents, the draw is told there, where the colour without the
    /// interface is copied in front of the title's interface composite.
    /// `triangle`: one triangle, one instance (the composite's shape).
    /// Only copies and bracketing barriers are recorded; invoked after
    /// `prepare` succeeds so cold pipelines are resolved and dropped draws
    /// never trigger a copy.
    fn before_shown_target(&self, list: &HostList, triangle: bool) {
        if self.depth != 0 {
            return;
        }
        let &[target] = self.targets.as_slice() else {
            return;
        };
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
            return;
        };
        if p.compute || p.mesh {
            return;
        }
        crate::hudless::before_target_draw(list, target as This, p, triangle);
    }

    /// With frame generation's camera on (`crate::fgcamera::wanted`), a
    /// triangle over the screen: if it is the velocity pass, its camera is
    /// read from root table 1 with the first viewport.
    fn velocity_camera(&self) {
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
            return;
        };
        if p.compute || p.mesh {
            return;
        }
        if let Some(Root::Table(table)) = self.graphics.get(1)
            && let Some(v) = self.viewports.first()
        {
            crate::fgcamera::draw(p, *table, [v.Width, v.Height]);
        }
    }

    /// Mud-Vision on (`crate::gdfg::mudvision::on`), a triangle over the screen: if it is the velocity pass, its
    /// render target 0 (the motion target) and bound depth are N+1's motion and depth
    /// (`crate::gdfg::mudvision::inputs`).
    fn mudvision_velocity(&self) {
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
            return;
        };
        if p.compute || p.mesh || !p.stages.iter().any(|s| s.shader.hash == crate::fgcamera::VELOCITY) {
            return;
        }
        let Some(&rt0) = self.targets.first() else {
            return;
        };
        let depth = (self.depth != 0).then_some(self.depth as This);
        crate::gdfg::mudvision::inputs::velocity_pass(rt0 as This, depth, &[]);
    }

    /// Mud-Vision's shadow fix: this draw's depth target, first viewport and root arguments
    /// (`crate::gdfg::mudvision::shadow::cascade_draw`, which returns at once off a cascade phase).
    fn mudvision_cascade(&self) {
        if self.depth == 0 {
            return;
        }
        let Some(v) = self.viewports.first() else { return };
        let mut tables = Vec::new();
        let mut views = Vec::new();
        let mut roots: Vec<&[u32]> = Vec::new();
        for root in &self.graphics {
            match root {
                Root::Table(t) => tables.push(*t),
                Root::View(address, size) => views.push((*address, *size)),
                Root::Constants(words) => roots.push(words),
                Root::Four(words) => roots.push(words),
                Root::Inline(n, words) => roots.push(&words[..usize::from(*n).min(words.len())]),
                Root::None => {}
            }
        }
        let viewport = [v.TopLeftX, v.TopLeftY, v.Width, v.Height];
        crate::gdfg::mudvision::shadow::cascade_draw(self.depth as This, viewport, &tables, &views, &roots);
    }

    pub(crate) fn draw(
        &mut self,
        list: &HostList,
        vertices: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) {
        if self.masked_out() {
            return;
        }
        // (2026-12-18, `CMAC_DISPATCH_TIMES`.)
        let _slow = slow::begin("draw", self.pipeline);
        #[cfg(feature = "diagnostics")]
        self.trace("draw", vertices, first);
        // 2026-12-15: never rewrite title arguments or translate a partial tile.
        let expanded = if self.topology == RECTANGLES && crate::rev7::tiles() {
            crate::pipeline::host::tiles::expand(vertices, first)
        } else { None };
        let mut tile = expanded.is_some();
        let prepared = self.prepare_variant(list, false, false, &mut tile);
        // (The self-tuning's ticket, §5b: taken here, so a draw that does not run never passes it on.)
        let ticket = self.tune_ticket().and_then(|t| t.ticket);
        if prepared == Prepare::MaskedOut {
            return;
        }
        let ready = prepared == Prepare::Ready;
        // A pipeline with the rectangle geometry stage draws the title's
        // vertices as they are; any other gets its rectangles expanded.
        // Guard behind `ready` so a cold pipeline skips the probe and does not
        // spuriously invalidate `self.input_vertex`.
        let rects = ready && self.topology == RECTANGLES && !self.completes_rects();
        let ran = ready && (!rects || self.rectangles(list, vertices, first));
        if rects {
            // (the expansion set vertex buffers of its own on the host list)
            self.input_vertex = None;
            self.host_vertex.list = None;
        }
        if ran {
            if crate::hudless::wanted() {
                self.before_shown_target(list, vertices == 3 && instances == 1);
            }
            // GDFG: the title's camera from its velocity pass, a triangle
            // over the screen (`crate::fgcamera`, `MUD_FRAMEGEN_CAMERA`).
            if vertices == 3 && instances == 1 && !rects && !tile {
                if crate::fgcamera::wanted() {
                    self.velocity_camera();
                }
                // Mud-Vision (AMD only, off by default): the velocity pass's motion target and depth.
                if crate::gdfg::mudvision::on() {
                    self.mudvision_velocity();
                }
            }
            // Mud-Vision's shadow fix (`CMAC_AMD_MUDVISION_SHADOW`, under the master): a draw into
            // a depth target in a cascade phase names the cascade's matrix and texture.
            if crate::gdfg::mudvision::config().shadow && crate::gdfg::mudvision::shadow::wanted() {
                self.mudvision_cascade();
            }
            // Rectangles were expanded into their own vertex buffers.
            let (count, from) = if tile {
                crate::pipeline::host::tiles::note();
                expanded.expect("checked before tile PSO selection")
            } else if rects {
                (vertices / 3 * 6, 0)
            } else {
                (vertices, first)
            };
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("draw {count}x{instances}"), false));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(|| self.program_text("draw"));
            #[cfg(feature = "diagnostics")]
            self.draw_bytes(list, None);
            #[cfg(feature = "diagnostics")]
            let cells = self.cells_before(list);
            #[cfg(feature = "diagnostics")]
            let recorded =
                self.record_before(list, false, || format!("draw {count}x{instances} from {from} instance {first_instance}"));
            let hud = self.hud_viewport();
            let frontend = hud.or_else(|| if count == 3 && instances == 1 { self.native_frontend_viewport() } else { None });
            if let Some(viewport) = hud { self.set_hud_scissors(list, viewport); }
            if let Some(viewport) = frontend {
                viewports(list, &[viewport]);
            }
            let timed = crate::thinhitch::part(crate::thinhitch::Part::Call);
            // The host call; with the self-tuning at work (§5b) a duel's pair or a shadow check around it.
            let facts = crate::tune::check::draws::DrawFacts { expanded_rects: rects, other_form: tile, ..Default::default() };
            self.tuned_draw(list, ticket, facts, crate::tune::check::draws::DrawCall::Direct { count, instances, from, first_instance });
            drop(timed);
            crate::cardzones::work(list, || crate::cardzones::Work::Draw);
            slow::mark(slow::CALL);
            if hud.is_some() { scissors(list, &self.scissors); }
            if frontend.is_some() {
                viewports(list, &self.viewports);
            }
            #[cfg(feature = "diagnostics")]
            crate::passrec::after(list, recorded);
            #[cfg(feature = "diagnostics")]
            self.cells_after(list, cells);
            #[cfg(feature = "diagnostics")]
            self.note_views(list, false, None);
            if crate::rrraw::armed() && vertices == 3 && instances == 1 {
                self.raw_trace_drawn(list);
            }
            count_draw();
        }
        self.queried(list, ran);
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// A title draw on `list`, recorded on the host if `ran`: the title's
    /// occlusion queries open there note it (`crate::query::drawn`), with
    /// the host pipeline's depth, stencil and blend state and the targets
    /// it drew into (diagnostics).
    pub(crate) fn queried(&self, list: &HostList, ran: bool) {
        // (Cut plan X13, `CMAC_AMD_QUERY_REPORT` alone: the title draws by phase.)
        if crate::queryreport::on() {
            crate::queryreport::draw(list.queries().open());
        }
        if !list.queries().open() {
            return;
        }
        crate::query::drawn(list, ran, || match crate::pipeline::peek_host_pipeline(self.pipeline as This) {
            Some(p) if ran => format!(
                "{}; {} colour targets, depth target {}",
                if p.state.is_empty() { "no state" } else { &p.state },
                self.targets.len(),
                self.depth != 0
            ),
            _ => "not drawn".to_owned(),
        });
    }

    /// Cut plan X9c: at the end of a title indirect execution's call, after everything it recorded
    /// (its query included), a distant window draw's marks its list (`crate::rec::Rec::window_drawn`).
    pub(crate) fn take_window_drawn(&mut self, list: &HostList) {
        if let Some(dispatches) = self.window_drawn.take() {
            list.list.window_drawn(dispatches);
        }
    }

    /// Whether the bound pipeline completes rectangles itself, in the
    /// geometry stage rectangle pipelines get (`HostPipeline::rects`).
    fn completes_rects(&self) -> bool {
        crate::pipeline::peek_host_pipeline(self.pipeline as This).is_some_and(|p| p.rects)
    }

    /// Draw the legacy frontend projection on its authored canvas.
    fn set_hud_scissors(&mut self, list: &HostList, viewport: D3D12_VIEWPORT) {
        map_hud_scissors_into(&mut self.hud_scissors, &self.scissors, viewport);
        scissors(list, &self.hud_scissors);
    }

    fn hud_viewport(&mut self) -> Option<D3D12_VIEWPORT> {
        if !crate::hud_layout::active() {
            return None;
        }
        let &[target] = self.targets.as_slice() else { return None };
        let resource = crate::resource::host_copy_made(target as This)?;
        // SAFETY: the shared host copy remains live for this query.
        let desc = unsafe { resource.texture.GetDesc() };
        let [viewport] = self.viewports.as_slice() else { return None };
        if (desc.Width, desc.Height, desc.Format.0) != (3840, 2160, 28)
            || (viewport.TopLeftX, viewport.TopLeftY, viewport.Width, viewport.Height) != (0.0, 0.0, 3840.0, 2160.0)
        {
            return None;
        }
        let pipeline = crate::pipeline::host_pipeline(self.pipeline as This)?;
        // A stencil quad begins the radar background group. Identify its
        // geometry as well as its shader, since menus use the same shader.
        if pipeline.stages.iter().any(|s| s.shader.hash == "2372f66e8b65736f") {
            self.hud_radar_group = (|| {
                let Root::Table(table) = self.roots_ref(false).first()? else { return None };
                let View::Constant(address, 768) = crate::descriptor::view(*table)? else { return None };
                let mut bytes = [0u8; 16];
                if !crate::host::read_into(address as *const u8, &mut bytes) { return None; }
                let x = f32::from_le_bytes(bytes[..4].try_into().ok()?);
                let translation = f32::from_le_bytes(bytes[12..].try_into().ok()?);
                Some((x - 0.3229167).abs() < 0.0001 && (translation + 0.97083336).abs() < 0.0001)
            })().is_some_and(|matched| matched) as u8;
        }
        let minimap = (|| {
            if !pipeline.stages.iter().any(|s| s.shader.hash == "67e814f3c3be6dac")
                || !pipeline.stages.iter().any(|s| s.shader.hash == "46447d58f4954cd1")
            {
                return None;
            }
            let Root::Table(table) = self.roots_ref(false).first()? else { return None };
            let View::Shader(source, _) = crate::descriptor::view(*table)? else { return None };
            let source = crate::resource::host_copy_made(source as This)?;
            // SAFETY: the shared host copy remains live for this query.
            let source = unsafe { source.texture.GetDesc() };
            // The isolated radar surface observed in the retail Series X capture.
            Some((source.Width, source.Height, source.Format.0) == (994, 624, 87))
        })().unwrap_or(false);
        let radar_group = self.hud_radar_group != 0;
        if minimap {
            // The adjacent clock and mouse glyph are submitted after the
            // radar texture, until the next stencil group starts.
            self.hud_radar_group = 2;
        }
        crate::hud_layout::viewport(*viewport, minimap || radar_group)
    }

    fn native_frontend_viewport(&self) -> Option<D3D12_VIEWPORT> {
        let &(width, height) = cmac_core::NATIVE_OUTPUT.get()?;
        if self.depth != 0 {
            return None;
        }
        let [viewport] = self.viewports.as_slice() else {
            return None;
        };
        if (viewport.TopLeftX, viewport.TopLeftY, viewport.Width, viewport.Height) != (0.0, 0.0, width as f32, height as f32) {
            return None;
        }
        let pipeline = crate::pipeline::host_pipeline(self.pipeline as This)?;
        if !pipeline.stages.iter().any(|stage| stage.shader.hash == "0602c2384acbb3b2")
            || !pipeline.stages.iter().any(|stage| stage.shader.hash == "a78d088fa55aa495")
        {
            return None;
        }
        let Root::Table(table) = self.roots_ref(false).first()? else {
            return None;
        };
        let View::Constant(address, 480) = crate::descriptor::view(table.checked_add(64)?)? else {
            return None;
        };
        let mut matrix = [0u8; 64];
        if !crate::host::read_into(address.checked_add(64)? as *const u8, &mut matrix) {
            return None;
        }
        #[rustfmt::skip]
        let legacy_projection: [f32; 16] = [
            2.0 / 3840.0, 0.0, 0.0, 0.0,
            0.0, -2.0 / 2160.0, 0.0, 0.0,
            0.0, 0.0, -1.0, 0.0,
            -1.0, 1.0, 0.0, 1.0,
        ];
        if !matrix.as_chunks::<4>().0.iter().zip(legacy_projection).all(|(word, expected)| f32::from_le_bytes(*word) == expected)
        {
            return None;
        }
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| tracing::info!("the frontend's legacy 4K projection drawn on the 1440p target"));
        Some(D3D12_VIEWPORT { Width: 3840.0, Height: 2160.0, ..*viewport })
    }

    /// Binds vertex buffers holding the rectangles of vertices `first..first
    /// + count` as triangles, made when the list is submitted.
    fn rectangles(&self, list: &HostList, count: u32, first: u32) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let rects = u64::from(count / 3);
        for slot in 0..32 {
            let (start, end) = p.input_ranges[slot as usize];
            if start == end {
                continue;
            }
            // Keep the immutable pipeline input layout alive for deferred expansion.
            // Clone its Arc instead of allocating a filtered Vec for every draw.
            let inputs = p.inputs.clone();
            let v = self.vertex[slot as usize];
            let stride = u64::from(v.stride);
            let from = v.address + u64::from(first) * stride;
            // A product that overflows u64 is refused, not wrapped: a
            // wrapped size would hand the GPU a tiny buffer for a huge
            // draw.
            let (Some(vertex_len), Some(scratch_len)) = (
                rects_scratch_len(rects, 3, stride),
                rects_scratch_len(rects, 6, stride),
            ) else {
                once!(slot, "rectangles: scratch size overflows, not drawn");
                return false;
            };
            // The view's `SizeInBytes` is u32: a scratch that does not fit
            // in u32 would truncate there, so the view would not describe
            // the bytes the CPU filled. Refused before any allocation.
            if scratch_len > u64::from(u32::MAX) {
                once!(slot, "rectangles: scratch size exceeds u32, not drawn");
                return false;
            }
            if v.address == 0
                || stride == 0
                || !vertices_fit(first, count, stride, u64::from(v.size))
                || crate::shadow::find(from, vertex_len).is_none()
            {
                once!(slot, "rectangles: vertices outside their buffer, not drawn");
                return false;
            }
            // Vertices in memory the GPU owns: title memory there holds
            // nothing (said once, counted).
            if crate::regions::touches_owned(from as usize, vertex_len as usize) {
                crate::regions::refused(crate::regions::Refused::Rects, from as usize, vertex_len as usize);
                return false;
            }
            let Some((gpu, to)) = list.scratch(scratch_len) else {
                return false;
            };
            // A piece's address is not memory: its system copy is read
            // (`crate::pieces`).
            let address = from;
            let from = crate::pieces::readable(from, vertex_len, crate::pieces::Reader::Rects);
            // No live piece behind a piece's address: nothing to read.
            if crate::pieces::holds(from, 1) {
                once!(slot, "rectangles: vertices at a piece's address with no piece, not drawn");
                return false;
            }
            // A piece's system copy lies in the streaming allocator's arena,
            // whose blocks' pages are decommitted at their release
            // (`crate::pager`), which nothing orders with the submission
            // that reads them.
            let system_copy = from != address;
            let (from, to, stride) = (from as usize, to as usize, stride as usize);
            let n = rects as usize;
            list.defer_host_read(from as *const u8, n * 3 * stride, move || {
                // The vertices are read in place, at submission: no change
                // of mapping under the read (see
                // `crate::watch::title_memory_reading`).
                let _mapped = crate::watch::title_memory_reading(from, n * 3 * stride);
                // SAFETY: the scratch memory is the list's.
                let dst = unsafe { std::slice::from_raw_parts_mut(to as *mut u8, n * 6 * stride) };
                if system_copy {
                    // A piece's system copy may be gone by now: copied with
                    // a read that fails instead of faulting. Gone, the
                    // vertices are zeros: every vertex the same, triangles
                    // of no area, nothing drawn (but by a vertex shader
                    // that places vertices by `SV_VertexID`).
                    let mut src = vec![0u8; n * 3 * stride];
                    if crate::safecopy::copy_known(from as *const u8, src.as_mut_ptr(), src.len()) {
                        crate::primitive::expand_rects(
                            &src,
                            dst,
                            stride,
                            inputs[usize::from(start)..usize::from(end)]
                                .iter()
                                .map(|e| (e.offset, e.format)),
                        );
                    } else {
                        dst.fill(0);
                        crate::pieces::rects_gone();
                    }
                    return;
                }
                // SAFETY: the vertices lie in a title buffer (checked when
                // recorded).
                let src = unsafe { std::slice::from_raw_parts(from as *const u8, n * 3 * stride) };
                crate::primitive::expand_rects(
                    src,
                    dst,
                    stride,
                    inputs[usize::from(start)..usize::from(end)]
                        .iter()
                        .map(|e| (e.offset, e.format)),
                );
            });
            let view = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: gpu,
                SizeInBytes: scratch_len as u32,
                StrideInBytes: v.stride,
            };
            // SAFETY: an open list; the view names live scratch memory.
            unsafe { list.list.IASetVertexBuffers(slot, Some(&[view])) };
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
        if self.masked_out() {
            return;
        }
        // (2026-12-18, `CMAC_DISPATCH_TIMES`.)
        let _slow = slow::begin("indexed draw", self.pipeline);
        #[cfg(feature = "diagnostics")]
        self.trace("indexed", indices, first);
        let prepared = self.prepare(list, true);
        // (The self-tuning's ticket, §5b: taken here, so a draw that does not run never passes it on.)
        let ticket = self.tune_ticket().and_then(|t| t.ticket);
        if prepared == Prepare::MaskedOut {
            return;
        }
        let ran = prepared == Prepare::Ready;
        if ran {
            if crate::hudless::wanted() {
                self.before_shown_target(list, false);
            }
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("indexed {indices}x{instances}"), false));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(|| self.program_text("indexed"));
            #[cfg(feature = "diagnostics")]
            self.draw_bytes(list, None);
            #[cfg(feature = "diagnostics")]
            let cells = self.cells_before(list);
            #[cfg(feature = "diagnostics")]
            let recorded = self.record_before(list, false, || {
                format!("indexed {indices}x{instances} from {first} base {base} instance {first_instance}")
            });
            let hud = self.hud_viewport();
            if let Some(viewport) = hud {
                self.set_hud_scissors(list, viewport);
                viewports(list, &[viewport]);
            }
            let timed = crate::thinhitch::part(crate::thinhitch::Part::Call);
            // The host call; with the self-tuning at work (§5b) a duel's pair or a shadow check around it.
            let call = crate::tune::check::draws::DrawCall::Indexed { indices, instances, first, base, first_instance };
            self.tuned_draw(list, ticket, crate::tune::check::draws::DrawFacts::default(), call);
            drop(timed);
            crate::cardzones::work(list, || crate::cardzones::Work::Draw);
            slow::mark(slow::CALL);
            if hud.is_some() {
                scissors(list, &self.scissors);
                viewports(list, &self.viewports);
            }
            #[cfg(feature = "diagnostics")]
            crate::passrec::after(list, recorded);
            #[cfg(feature = "diagnostics")]
            self.cells_after(list, cells);
            #[cfg(feature = "diagnostics")]
            self.note_views(list, false, None);
            count_draw();
        }
        self.queried(list, ran);
        if !ran {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }
}

impl State {
    /// Indirect execution of a one-argument signature of `kind` (PC
    /// numbering: 0 draw, 1 indexed draw, 2 dispatch, 10 mesh dispatch) with
    /// records `stride` bytes apart at title address `arguments`, and the
    /// record count at `count` if the title gives one: the GPU reads them
    /// from the buffer's host copy, where earlier dispatches may have
    /// written them. Returns [`Prepare::Ready`] when recorded,
    /// [`Prepare::MaskedOut`] when skipped by a zero-pixel quad mask (no drop
    /// and no occlusion-query update), or [`Prepare::Dropped`] if it cannot
    /// run on the host.
    pub(crate) fn execute_indirect(
        &mut self,
        list: &HostList,
        (kind, stride, max): (u32, u32, u32),
        arguments: u64,
        count: Option<u64>,
    ) -> Prepare {
        // (2026-12-18, `CMAC_DISPATCH_TIMES`: the preparation only, the host call is the
        // caller's.)
        let _slow = slow::begin("indirect execution (its preparation)", self.pipeline);
        // Skip before the argument clamp can mutate the indirect buffer.
        if crate::pipeline::is_skipped(self.pipeline as This) {
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_drop(self.pipeline as This);
                if kind == DISPATCH {
                    self.list_dropped_roots(list, None);
                }
            }
            return Prepare::Dropped;
        }
        if crate::pipeline::is_builder(self.pipeline as This) {
            return Prepare::Dropped;
        }
        const DRAW: u32 = 0;
        const INDEXED: u32 = 1;
        const DISPATCH: u32 = 2;
        const MESH: u32 = 10;
        // (done: nothing of it exists)
        if kind != DISPATCH && self.masked_out() {
            return Prepare::MaskedOut;
        }
        #[cfg(feature = "diagnostics")]
        let why = |what: &str| crate::pipeline::note_why(format!("indirect kind {kind}: {what}"));
        #[cfg(not(feature = "diagnostics"))]
        let why = |_: &str| {};
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_drop(self.pipeline as This);
                if kind == DISPATCH {
                    self.list_dropped_roots(list, None);
                }
            }
            return Prepare::Dropped;
        };
        // Re-check quad mask once a cold pipeline resolves synchronously,
        // matching the warm fast-path above without a second `host_pipeline` call.
        if kind != DISPATCH && self.is_masked_out(p) {
            return Prepare::MaskedOut;
        }
        // Indirect rectangles (the title's tiled lighting, 256
        // indirect draws a frame, makes their corners from the vertex
        // number) normally use the geometry stage. In the 2026-12-15
        // Rev 8 trial, replay the GPU-owned DRAW records once per triangle.
        // Neither the vertex counts nor the optional counter move to the CPU.
        // shortcut: in a pipeline without that stage, a rectangle with no
        // per-vertex inputs is drawn as its first triangle (three vertices,
        // half of it), and one with vertex buffers is not drawn.
        let made_rects = !p.rects
            && kind == DRAW
            && self.topology == RECTANGLES
            && !p.inputs.iter().any(|e| !e.per_instance);
        if made_rects {
            once!("rectangles: indirect ones without vertex inputs drawn as their first triangle");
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
            return Prepare::Dropped;
        }
        // (`CMAC_RR_RAW_CENSUS`, as at the bind: the record and the count are read too.)
        if crate::rrraw::census::on() {
            crate::rrraw::census::arguments(list, p, (arguments, u64::from(stride) * u64::from(max)), count);
        }
        // Beer RR's sibling, as at a direct dispatch ([`Self::dispatch`]).
        let raw = if kind == DISPATCH && crate::rrraw::armed() { self.raw_dispatch(p) } else { None };
        let stock = raw.as_ref().and_then(|raw| raw.sibling).unwrap_or(p);
        let p = inline_bind::pick(stock, raw.is_some());
        // (2026-12-26, p02-s1, `CMAC_AMD_INDIRECT_SIBLINGS` on an AMD card: a forced sibling is bound
        // in `p`'s place; every hook below keeps reading `p`. Off, and on any other card: `p`.)
        let bound = if kind == DISPATCH { inline_bind::pick_indirect(stock, p, raw.is_some()) } else { p };
        crate::vodka077::sun_zones_runs(bound);
        let flags = crate::indirect::PipelineFlags::of(p);
        if kind == DISPATCH && p.hair_resolve {
            self.note_hair_tables();
        }
        // 2026-12-22, `CMAC_DEEP_BARRIERS`: as at a direct dispatch, its clamp's dispatch included.
        let dispatching = (kind == DISPATCH).then(|| list.list.dispatching());
        // (`CMAC_THIN_HITCH_MS`, a measurement, 2026-12-18: an indirect execution's records
        // found, brought up to date and clamped; its bind where it is a dispatch's; the
        // driver's call. The rig's slow lists hold their time in indirect dispatches and in
        // none of the parts timed before.)
        let record = crate::thinhitch::part(crate::thinhitch::Part::Record);
        let len = u64::from(stride) * u64::from(max.max(1));
        let Some(args) = self.memo.find_held(arguments, len, Asker::Indirect) else {
            why("arguments outside title buffers");
            return Prepare::Dropped;
        };
        let counter = match count {
            Some(at) => match self.memo.find_held(at, 4, Asker::Indirect) {
                Some(s) => Some((s, at)),
                None => {
                    why("count outside title buffers");
                    return Prepare::Dropped;
                }
            },
            None => None,
        };
        let Some(signature) = matches!(kind, DRAW | INDEXED | DISPATCH | MESH)
            .then(|| host_signature(kind, stride))
            .flatten()
        else {
            why("no host signature");
            return Prepare::Dropped;
        };
        let offset = args.offset(arguments);
        // A dispatch by a program that takes the number of its first group,
        // which may have more groups than the host runs in one dimension:
        // in parts if its program's record can pass that
        // (`crate::indirect::bounded` says no), else as the title made it.
        let based = if kind == DISPATCH && max == 1 && count.is_none() {
            group_base(p)
        } else {
            None
        };
        let exempt = based.and(flags.bound);
        // One holds it all: executed as made, unclamped.
        let running = self.split_parts(p, &flags, based.is_some() && exempt.is_none());
        // Cut plan PO-K4, `CMAC_AMD_HEATHAZE_UNSPLIT` (AMD): HeatHaze's in-scattering in one part,
        // as made, where its record's bound at the render size stays under the margin
        // (`crate::barriercut`, `State::haze_parts`).
        let running = if running > 1 && based.is_some() && exempt.is_none() && crate::barriercut::haze_on() {
            self.haze_parts(p, running)
        } else {
            running
        };
        let exempt = if running == 1 { Some(crate::indirect::Bound::Screen) } else { exempt };
        let parts = based
            .filter(|_| exempt.is_none())
            .zip(host_signature(DISPATCH, crate::indirect::PART_BYTES as u32));
        let hoist = parts.is_some() && crate::indirect::hoist::hoist_enabled();
        let mut run = self.clamp_run.take();
        // 2026-12-22. Ahead of the refresh and the fetch: the distant windows' culling
        // dispatch wrote the arguments and what the shaders read ([`needs_window_mask_wait`]).
        // The wait counts as a write of buffer memory (`HostList::noted_barrier`), so no
        // argument sent before it is taken as sent still.
        //
        // Cut plan X9c, `CMAC_AMD_WINDOW_MASK_ONCE` (AMD): left out where the list holds nothing
        // recorded since the last window draw's call, whose wait ordered every compute write before
        // it for every fetch and read after it, this draw's too (`crate::barriercut`). The barrier
        // is still noted, so the list's argument and constant caches do as with the wait.
        if flags.window_mask {
            let once = crate::barriercut::window_on();
            let (redundant, marked) = if once { list.list.window_since() } else { (false, false) };
            if redundant {
                list.noted_barrier();
            } else {
                crate::barriers::wait(list, crate::barriers::Wait::WindowMask);
            }
            if once {
                crate::barriercut::note_window(redundant, !marked);
                self.window_drawn = Some(list.list.dispatches());
            }
        }
        // (2026-12-28: the title's own record is executed in the buffer of its host copy, which is
        // lent like the copy: `None` here. Its count was taken and given back at every indirect draw.)
        let (clamped, at) = {
            args.refresh(list, arguments, len, Ask::sized(Who::Indirect, len));
            if let Some((s, at)) = &counter {
                s.refresh(list, *at, 4, Ask::sized(Who::Indirect, 4));
            }
            // The title's own record is executed where it is, in its host
            // copy: an indirect execution as the title made it. By the
            // title's ordering a record holds what its writer put there when
            // it is executed (its barrier to execute-indirect after the
            // write, passed through, or its wait for the writer's value: a
            // barrier at the start of the host list after it, `crate::list`
            // `cut`), and the title bounds nothing itself;
            // a clamp pass per such
            // record changed the counts of none. The list's budget does not
            // apply to it. Records executed in parts are clamped: a clamp
            // binds a compute pipeline of its own and copies clamped active
            // records into a place of a scratch buffer.
            let mut unclamped = parts.is_none();
            let shared = if hoist {
                crate::indirect::hoist::bound_run(list, (&args.buffer, offset), args.id(), !flags.writes_buffers, &mut run)
            } else {
                None
            };
            let bounded = if let Some((buffer, at, recorded)) = shared {
                // (A lane of the clamp before: nothing of ours was bound since.)
                unclamped = !recorded;
                Some((Some(buffer), at))
            } else if parts.is_some() && !hoist && crate::amd_speed::draw_indirect::clamp_ahead::on() {
                // (Waste hunt 4, `CMAC_AMD_CLAMP_AHEAD` on an AMD card: a later clamp of a title group
                // with no barrier in it may take its place among the clamps recorded at the group's
                // first. Off, and on any other card: `bound_split` below, as before.)
                use crate::amd_speed::draw_indirect::clamp_ahead;
                let here = clamp_ahead::Here {
                    program: p.stages.first().map_or(0, |s| clamp_ahead::program_of(s.shader.hash.as_str())),
                    address: arguments,
                    copy: &*args,
                    offset,
                };
                clamp_ahead::bound(list, &mut self.clamp_ahead, here).map(|(buffer, at)| (Some(buffer), at))
            } else if parts.is_some() {
                crate::indirect::bound_split(list, (&args.buffer, offset)).map(|(buffer, at)| (Some(buffer), at))
            } else if kind == DISPATCH
                && flags.capped
                && let Some((buffer, at)) = crate::indirect::cap::held(
                    list,
                    (&args.buffer, offset),
                    counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at))),
                    (stride, max),
                )
            {
                // (2026-12-30, `CMAC_DISPATCH_CAP`: a copy in which a runaway dispatch is empty.)
                unclamped = false;
                Some((Some(buffer), at))
            } else if let Some((buffer, at)) = crate::indirect::unfilled::blanked(
                list,
                (&args.buffer, offset),
                counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at))),
                (kind, stride, max),
            ) {
                // (2026-12-30, `CMAC_BLANK_UNFILLED`, off unless set: a copy of the title's records
                // in which those it has not filled in are blank.)
                unclamped = false;
                Some((Some(buffer), at))
            } else {
                Some((None, offset))
            };
            let Some((bounded, at)) = bounded else {
                why("not bounded (no clamp, or arguments not 4-byte aligned)");
                return Prepare::Dropped;
            };
            #[cfg(feature = "diagnostics")]
            note_based(exempt, parts.is_some().then_some(p));
            // Diagnostics: whether a record executed as made by its count's
            // bound asks more than the host runs.
            #[cfg(feature = "diagnostics")]
            let checked = exempt.is_some() && crate::indirect::record_check(list, (bounded.as_ref().unwrap_or(&args.buffer), at), flags.check_tag);
            #[cfg(not(feature = "diagnostics"))]
            let checked = false;
            // (2026-12-26, p12-g2, `CMAC_AMD_W0_COUNTERS` on an AMD card: one group of ours counts
            // the title's records that run no group. Off, and on any other card, nothing.
            // 2026-12-27, gaps-3: the indirect draws' records that draw nothing too, by kind and
            // phase; the draw's graphics pipeline is bound again below, as the cleared pipeline
            // says.)
            let counted = matches!(kind, DISPATCH | DRAW | INDEXED | MESH)
                && crate::amd_speed::w0::on()
                && crate::indirect::empty_count(
                    list,
                    kind,
                    (&args.buffer, offset),
                    (stride, max),
                    counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at))),
                    self.pipeline,
                );
            // (A clamp, a check or a count bound its own compute pipeline and root.)
            if !unclamped || checked || counted {
                self.own_compute_set();
                // (gaps-3: the draw's pipeline set again below is ours, not the title's, for p08-s2.)
                if counted && kind != DISPATCH {
                    self.w0.own_rebind();
                }
            }
            // Where the record is in what the execution reads: in the
            // scratch buffer, or in the host copy itself.
            (bounded, at)
        };
        let bounded = clamped.as_ref().unwrap_or(&args.buffer);
        drop(record);
        // 2026-12-15: only the opt-in paired pipeline understands the spare
        // b0 word. Recheck the PSO choice after quad-mask selection below.
        use crate::pipeline::host::tiles;
        let tile_param = if self.topology == RECTANGLES && crate::rev8::tiles() && p.tile_pso.is_some() {
            if tiles::draw_record(kind, stride, max) {
                p.stages.first().and_then(|s| s.user_data).filter(|&(_, words)| words >= 12).map(|(param, _)| param)
            } else {
                tiles::missed(kind, stride, max, "requires a nonempty non-indexed DRAW signature");
                None
            }
        } else { None };
        let mut tile = tile_param.is_some();
        let prepared = match kind {
            DRAW | INDEXED => self.prepare_variant(list, kind == INDEXED, false, &mut tile),
            MESH => self.prepare_for(list, false, true),
            DISPATCH => {
                // (`CMAC_THIN_HITCH_MS`: a draw's bind is timed in its preparing.)
                let timed = crate::thinhitch::part(crate::thinhitch::Part::Bind);
                let bound = self.bind(list, bound, true);
                drop(timed);
                if bound {
                    // Ray Reconstruction's hooks, as at a direct dispatch: in the
                    // dispatch's arm, no draw's.
                    self.observe_rr_dispatch(list, p);
                    Prepare::Ready
                } else {
                    Prepare::Dropped
                }
            }
            _ => Prepare::Dropped,
        };
        // (The self-tuning's ticket, §5b: taken here, so a draw that does not run never passes it on.)
        let ticket = self.tune_ticket().and_then(|t| t.ticket);
        match prepared {
            Prepare::Ready => {}
            Prepare::MaskedOut => return Prepare::MaskedOut,
            Prepare::Dropped => {
                why("prepare failed");
                return Prepare::Dropped;
            }
        }
        // (`CMAC_CLAMP_HOIST`: the next dispatch may share this one's clamp, unless this one
        // may write buffers, or Beer RR records work of its own behind it.)
        if hoist && raw.is_none() && !flags.writes_buffers {
            self.clamp_run = run;
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            self.op_text(format!("indirect kind {kind} max {max} at {arguments:#x}"), kind == DISPATCH)
        });
        #[cfg(not(feature = "diagnostics"))]
        list.note_program(|| self.program_text("indirect"));
        #[cfg(feature = "diagnostics")]
        self.draw_bytes(
            list,
            Some(crate::capture::ByteView {
                label: "indirect arguments".to_owned(),
                address: arguments,
                len,
                note: format!("kind {kind}, {max} record(s) of {stride} bytes, as the execution reads them"),
                host: if parts.is_some() {
                    Err("clamped into the scratch buffer in parts: not read".to_owned())
                } else {
                    Ok((bounded.clone(), at, format!("copy {} {}", args.id(), args.placement()), len))
                },
            }),
        );
        #[cfg(feature = "diagnostics")]
        let cells = if kind == DISPATCH { None } else { self.cells_before(list) };
        #[cfg(feature = "diagnostics")]
        let recorded = self.record_before(list, kind == DISPATCH, || {
            format!("indirect kind {kind} max {max} stride {stride} at {arguments:#x}{}", if parts.is_some() { " in parts" } else { "" })
        });
        // Beer RR: how many groups run is known on the card alone, and what the raw chain adds must run on the same count.
        let raw_gate = raw.as_ref().zip(counter.as_ref()).and_then(|(raw, (counter, at))| {
            crate::rrraw::state::role_of(raw.program)?;
            Some(if crate::rrraw::indirect::supported(raw.program) {
                crate::rrraw::indirect::prepare(list, &counter.buffer, counter.offset(*at))
            } else {
                Err("the raw indirect program requires a known dispatch count")
            })
        });
        let (count_buffer, count_at) = match raw_gate.as_ref() {
            Some(Ok(gate)) => (Some(gate.buffer()), 0),
            _ => (counter.as_ref().map(|(s, _)| &s.buffer), counter.as_ref().map_or(0, |(s, at)| s.offset(*at))),
        };
        // (`CMAC_THIN_HITCH_MS`: the driver's call or calls.)
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Call);
        // SAFETY: an open list with everything set; the scratch buffer and
        // host copies are kept alive by the list, and the signature is cached.
        unsafe {
            if let Some(((param, dword), signature)) = &parts {
                for part in 0..running {
                    list.list.SetComputeRoot32BitConstant(*param, part * crate::indirect::PART, *dword);
                    let at = at + u64::from(part) * crate::indirect::PART_BYTES;
                    list.list.ExecuteIndirect(*signature, 1, bounded, at, None, 0);
                }
                list.list.SetComputeRoot32BitConstant(*param, 0, *dword);
                self.sent.forget(true, *param);
            } else {
                let execute = || list.list.ExecuteIndirect(
                    signature,
                    max,
                    bounded,
                    at,
                    count_buffer,
                    count_at,
                );
                if let Some(param) = tile_param.filter(|_| tile) {
                    // 2026-12-15: one triangle per call. Only this verified
                    // VS reads dword 0. No signature writes roots. Restore
                    // zero before the next bind so Sent remains accurate.
                    for half in [1, 2] {
                        list.list.SetGraphicsRoot32BitConstant(param, half, 0);
                        execute();
                    }
                    list.list.SetGraphicsRoot32BitConstant(param, 0, 0);
                    tiles::recorded(stride, max, counter.is_some());
                } else {
                    if tile_param.is_some() {
                        tiles::missed(kind, stride, max, "quad mask or alternate pipeline selected");
                    }
                    match kind {
                        // The one host call of an indirect draw; with the self-tuning at work (§5b) a duel's pair or
                        // a shadow check around it, both runs on the same clamped arguments.
                        DRAW | INDEXED => {
                            let facts = crate::tune::check::draws::DrawFacts { other_form: raw.is_some(), ..Default::default() };
                            let call = crate::tune::check::draws::DrawCall::Indirect {
                                signature,
                                max,
                                args: bounded,
                                at,
                                count: count_buffer,
                                count_at,
                            };
                            self.tuned_draw(list, ticket, facts, call);
                        }
                        _ => execute(),
                    }
                }
            }
        };
        drop(dispatching);
        drop(timed);
        crate::cardzones::work(list, || crate::cardzones::Work::Indirect(kind == DISPATCH));
        // (2026-12-26, p08-s2, `CMAC_AMD_W0_COUNTERS` on an AMD card: records by writer, and stride.)
        if crate::amd_speed::w0::on() {
            let count_gpu = counter.as_ref().map(|(s, _)| s.only_held());
            crate::amd_speed::draw_indirect::indirect(kind, stride, max, args.only_held(), count_gpu);
        }
        // (2026-12-25, `CMAC_CUT_DIAG`, a measurement for G-K6: the indirect mesh execution by
        // phase, `crate::cutdiag::indirect`.)
        if kind == MESH && crate::cutdiag::on() {
            let call = crate::cutdiag::indirect::Call {
                pipeline: self.pipeline,
                arguments,
                stride,
                max,
                counted: counter.is_some(),
                args_place: args.placement(),
                count_place: counter.as_ref().map(|(s, _)| s.placement()),
                changed: self.sent.changed(false),
                root_params: self.graphics.len(),
            };
            self.cut_prev = crate::cutdiag::indirect::note(self.cut_prev, call);
        }
        // (2026-12-25, `CMAC_CUT_DIAG`, a measurement for T8 / P11-N1: the group counts of phase
        // 11's indirect dispatches and HeatHaze's, read back from the card after the execution.)
        if kind == DISPATCH && crate::cutdiag::on() {
            let program = p.stages.first().and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()).unwrap_or(0);
            if crate::cutdiag::groups::wanted(program, crate::cutdiag::phase()) {
                crate::cutdiag::groups::executed(
                    list,
                    program,
                    (&args.buffer, offset),
                    (stride, max),
                    counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at))),
                );
            }
        }
        // 2026-12-17. Count an indirect command only after ExecuteIndirect.
        // Its actual group count stays on the GPU and can still be zero.
        if kind == DISPATCH && let Some((pass, hit)) = self.gi_bind.take() && max != 0 {
            gi::recorded(pass, hit, true);
        }
        if kind == DISPATCH {
            self.keep_rr_water(list, p);
        }
        #[cfg(feature = "diagnostics")]
        crate::passrec::after(list, recorded);
        #[cfg(feature = "diagnostics")]
        self.cells_after(list, cells);
        #[cfg(feature = "diagnostics")]
        self.note_views(list, kind == DISPATCH, Some(if parts.is_some() { None } else { Some((arguments, len)) }));
        if let Some(raw) = &raw {
            match raw_gate {
                Some(Ok(gate)) => gate.run(list, || self.raw_dispatched(list, raw)),
                Some(Err(why)) => {
                    if let Some(frame) = raw.boot {
                        crate::rrraw::state::boot_refused(frame, why);
                    }
                }
                None if counter.is_none() => self.raw_dispatched(list, raw),
                None => {}
            }
        }
        if kind == DISPATCH {
            count_dispatch();
        } else {
            count_draw();
        }
        Prepare::Ready
    }
}

/// `PS_DistantWindowEmissivesDeferred`: its indirect draws read arguments and instances
/// the distant window culling dispatch wrote.
const WINDOW_MASK_PIXEL: &str = "a09dcf112c9345a7";

/// 2026-12-22. Whether an indirect draw by `stages` (stage, title hash) needs
/// [`crate::barriers::Wait::WindowMask`] ahead of it: the one program's alone,
/// every other execution compares and goes on.
#[inline]
pub(crate) fn needs_window_mask_wait<'a>(mut stages: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    stages.any(|(stage, hash)| stage == "pixel" && hash == WINDOW_MASK_PIXEL)
}

/// The thread groups that hold `threads` threads in each dimension of a
/// compute pipeline's program: each count divided by the console program's
/// group size, rounded up. The host starts every lane of the last group.
fn groups_of(p: &HostPipeline, threads: [u32; 3]) -> [u32; 3] {
    let Some(stage) = p.stages.first() else { return threads };
    let Some(group) = stage.translated().threads.filter(|g| !g.contains(&0)) else {
        once!(
            pipeline = %p.name,
            "dispatch: counted in threads, of a program without a thread-group size; the counts are dispatched as \
             groups"
        );
        return threads;
    };
    std::array::from_fn(|d| threads[d].div_ceil(group[d]))
}

/// Diagnostics: indirect dispatches of programs with a group base executed
/// as made, by [`crate::indirect::Bound`], and those split, by program.
#[cfg(feature = "diagnostics")]
static BASED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
#[cfg(feature = "diagnostics")]
static SPLIT_BY: std::sync::Mutex<Option<std::collections::HashMap<usize, (std::sync::Arc<crate::pipeline::Shader>, u64)>>> =
    std::sync::Mutex::new(None);

/// Diagnostics: an indirect dispatch of a program with a group base,
/// executed as made by its count's bound (`exempt`), or split (`split`,
/// its pipeline).
#[cfg(feature = "diagnostics")]
fn note_based(exempt: Option<crate::indirect::Bound>, split: Option<&crate::pipeline::host::HostPipeline>) {
    if let Some(b) = exempt {
        BASED[b as usize].fetch_add(1, Ordering::Relaxed);
    }
    // (The program is held, so no other takes its address.)
    if let Some(first) = split.and_then(|p| p.stages.first()) {
        let mut by = SPLIT_BY.lock().unwrap_or_else(|e| e.into_inner());
        let by = by.get_or_insert_with(Default::default);
        let at = std::sync::Arc::as_ptr(&first.shader) as usize;
        by.entry(at).or_insert_with(|| (first.shader.clone(), 0)).1 += 1;
    }
}

/// The split lines (diagnostics): indirect dispatches of programs with a
/// group base, executed as made or in parts, and the check of those
/// executed as made, per frame.
#[cfg(feature = "diagnostics")]
fn split_report(frames: f64) {
    let [cpu, writer, screen, unread] = [0, 1, 2, 3].map(|i| BASED[i].swap(0, Ordering::Relaxed) as f64 / frames);
    let mut all = std::collections::HashMap::<String, u64>::new();
    for (shader, n) in SPLIT_BY.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default().into_values() {
        *all.entry(shader.hash.to_string()).or_default() += n;
    }
    let mut by: Vec<(String, u64)> = all.into_iter().collect();
    by.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let split = by.iter().map(|(_, n)| *n).sum::<u64>() as f64 / frames;
    let most: Vec<String> = by.iter().take(16).map(|(h, n)| format!("{h} {:.1}", *n as f64 / frames)).collect();
    tracing::debug!(
        "  indirect dispatches of programs that take their first group's number, per frame: {:.1} executed as the \
         title made them ({cpu:.1} bounded by the CPU's caps, {writer:.1} by their writer's groups, {screen:.1} by \
         the screen's tiles, {unread:.1} with no bound read and nothing read that passes the limit); {split:.1} \
         executed in parts through our clamp pass ({} programs), by program, most first: {}",
        cpu + writer + screen + unread,
        by.len(),
        most.join(", "),
    );
    let asked = &crate::indirect::EXEMPT_ASKED;
    let [over, largest, tag] = [0, 1, 2].map(|i| asked[i].swap(0, Ordering::Relaxed));
    tracing::debug!(
        "  indirect records executed as made that asked more than 65,535 groups in a dimension (must be 0; a \
         program that does belongs in indirect.rs OVER): {:.1} per frame; the most groups in x one asked: \
         {largest}; a program one of them was of: {}",
        over as f64 / frames,
        if over == 0 { "none".to_owned() } else { format!("{tag:08x}") },
    );
    // p12-s1: the water gathers' groups, as their checks read them (nothing unless
    // `CMAC_AMD_W0_COUNTERS` on an AMD card).
    crate::amd_speed::draw_indirect::gather_report(frames);
}

/// Where a compute pipeline's program takes the number of its first thread
/// group (`cmac_shader::emit::USER_GROUP_BASE`): the root parameter of
/// its user data and the dword in it.
fn group_base(p: &crate::pipeline::host::HostPipeline) -> Option<(u32, u32)> {
    let stage = p.stages.first().filter(|_| p.compute)?;
    let (param, _) = stage.user_data?;
    let base = RootType::Other(cmac_shader::emit::USER_GROUP_BASE);
    let word = stage.translated().host.user_data.iter().find(|u| u.root == base)?;
    Some((param, word.index))
}

/// The host command signature for one argument of `kind` with records
/// `stride` bytes apart (no root arguments, so no root signature), made
/// once and kept for the run. (2026-12-28: lent. A count of its own was taken and given back at
/// every indirect draw, one line of memory all recording threads wrote.)
fn host_signature(kind: u32, stride: u32) -> Option<&'static ID3D12CommandSignature> {
    type Made = Vec<((u32, u32), &'static ID3D12CommandSignature)>;
    // Each thread keeps the ones it asked for: the lock is taken at a
    // thread's first ask of a kind only.
    thread_local! {
        static MINE: std::cell::RefCell<Made> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mine = MINE.with_borrow(|m| m.iter().find(|(k, _)| *k == (kind, stride)).map(|&(_, s)| s));
    if mine.is_some() {
        return mine;
    }
    let signature = host_signature_made(kind, stride)?;
    MINE.with_borrow_mut(|m| m.push(((kind, stride), signature)));
    Some(signature)
}

/// [`host_signature`], from the signatures every thread shares.
fn host_signature_made(kind: u32, stride: u32) -> Option<&'static ID3D12CommandSignature> {
    static MADE: std::sync::Mutex<Vec<((u32, u32), &'static ID3D12CommandSignature)>> =
        std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, s)) = made.iter().find(|(k, _)| *k == (kind, stride)) {
        return Some(s);
    }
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
        once!(error = %e, kind, stride, "host command signature: refused");
        return None;
    }
    // (One for each kind and stride the title draws with, a handful.)
    let signature: &'static ID3D12CommandSignature = Box::leak(Box::new(signature?));
    #[cfg(feature = "diagnostics")]
    crate::passes::signature(signature, kind);
    made.push(((kind, stride), signature));
    Some(signature)
}

/// For the table at `table`, the entries among the shader's half places
/// there (`halves`, their dwords, `HostShader::half_views`) whose view has
/// an unsigned twin (`crate::halves::twin`): (entry, view, twin). Each half
/// place's view is counted by its format (`crate::halves::looked`).
fn half_twins(
    heap: &crate::descriptor::Heap,
    live: &crate::descriptor::stage::Live,
    table: u64,
    halves: &[u32],
    // 2026-12-18. Beside `halves`, their records read before (`CMAC_STAND_SNAPSHOT`,
    // [`StandSnap::halves`]); none: each is read at its handle.
    snap: Option<&[Option<[u64; 4]>]>,
) -> Vec<(u32, View, View)> {
    let mut twins = Vec::new();
    for (n, &dword) in halves.iter().enumerate() {
        let k = dword / 8;
        let handle = table + u64::from(k) * 32;
        let record_at = snap.and_then(|s| s.get(n)?.as_ref()).map_or(handle, snapped);
        // (An entry past the heap's end has no record: the list names the null slot.)
        let view = if heap.index(handle).is_none() {
            None
        } else if let Some(r) = staged_record_at(record_at)
            && let Some(taken) = crate::descriptor::stage::find(&r, live)
        {
            Some(taken.view().clone())
        } else {
            view_recorded_at(record_at)
        };
        if let Some(twin) = crate::halves::looked(view.as_ref())
            && let Some(view) = view
            && !twins.iter().any(|w: &(u32, View, View)| w.0 == k)
        {
            twins.push((k, view, twin));
        }
    }
    twins
}

/// The kind a list's entry is made readable as: its class in the table's
/// layout ([`Built::entries`]).
fn entry_kind(entry: u32) -> ResourceType {
    match entry >> crate::tablefill::CLASS_SHIFT & 3 {
        crate::tablefill::SRV => ResourceType::Srv,
        crate::tablefill::UAV => ResourceType::Uav,
        _ => ResourceType::Cbv,
    }
}

/// The word of the table entry at `handle` if its record carries bytes of
/// the fed heap (`crate::descriptor::stage::carried_bytes`): their place in
/// the heap view (`cmac_shader::emit::BYTES_IN_HEAP`), and the list's
/// read of them noted, as for a table's constants ([`table_constants`]):
/// they are complete before the list is closed, and its submission goes
/// behind their copies. No view is made and nothing is held; the word
/// stands while the list does. None for any other record, and for bytes the
/// heap view does not show on 16 bytes (or with no heap view): that entry
/// is a view like any other.
fn bytes_word(list: &HostList, host: &crate::descriptor::host::HostHeap, handle: u64) -> Option<u32> {
    let r = staged_record_at(handle)?;
    let (at, len) = crate::descriptor::stage::carried_bytes(&r)?;
    let units = host.heap_view(at, len)?;
    let copy = crate::heapfeed::copy_holding(at, u64::from(len))?;
    copy.refresh(list, at, u64::from(len), Ask::sized(Who::TableSrv, u64::from(len)));
    Some(cmac_shader::emit::BYTES_IN_HEAP | units)
}

/// A list's entry (its index and class) with what a walk found: what its
/// word is ([`Own`]), whether its work is owed again ([`OWED`]) and how long
/// the work done stands ([`Lasts`]).
fn walked(entry: u32, found: &Entry) -> u32 {
    entry & !(3 << OWN_SHIFT | OWED | 3 << LASTS_SHIFT)
        | (found.own as u32) << OWN_SHIFT
        | if found.owed { OWED } else { 0 }
        | (found.lasts as u32) << LASTS_SHIFT
}

/// Rev 7, 2026-12-15. A moved table can have many byte views. Checking
/// every entry against their full list took quadratic work under the
/// persistent table's read lock. The layout currently uses ten slot bits
/// (`tablefill::entries`). Keep tiny sets linear and fall back to the full
/// list if a future layout names a byte slot outside this local bitmap.
struct ByteSlots([u64; 16]);

impl ByteSlots {
    fn for_table(bytes: &[TableSlot]) -> Option<Self> {
        if bytes.len() < 8 {
            return None;
        }
        let mut bits = Self([0; 16]);
        for &slot in bytes {
            *bits.0.get_mut(usize::from(slot) / 64)? |= 1 << (slot % 64);
        }
        Some(bits)
    }

    fn contains(&self, slot: TableSlot) -> bool {
        self.0.get(usize::from(slot) / 64).is_some_and(|w| w & (1 << (slot % 64)) != 0)
    }
}

// Rev 7, 2026-12-15. Count only successful updates in trace runs. These
// measure the work avoided, without reading a clock for each descriptor.
static BITMAP_TABLES: AtomicU64 = AtomicU64::new(0);
static BITMAP_ENTRIES: AtomicU64 = AtomicU64::new(0);
static RESCAN_ENTRIES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn report_cpu() {
    // Rev 7, 2026-12-15. Share the existing trace cadence with the
    // independent GI trial, including runs with CPU changes disabled.
    gi::report();
    if !crate::rev7::cpu() || !crate::rev5::trace() {
        return;
    }
    // The full diagnostics build keeps its independent byte comparison.
    #[cfg(feature = "diagnostics")]
    let (retry_fills, grouped_fills) = (0u64, 0u64);
    #[cfg(not(feature = "diagnostics"))]
    let (retry_fills, grouped_fills) = crate::fillclose::take_groups();
    tracing::info!(
        bitmap_tables = BITMAP_TABLES.swap(0, Ordering::Relaxed),
        bitmap_entries = BITMAP_ENTRIES.swap(0, Ordering::Relaxed),
        rescan_entries_avoided = RESCAN_ENTRIES.swap(0, Ordering::Relaxed),
        fill_groups_enabled = !cfg!(feature = "diagnostics"),
        retry_fills,
        grouped_fills,
        "NVIDIA descriptor and constant updates in last 300 presents"
    );
}

impl Built {
    /// Rev 7, 2026-12-15. The initial build already updates pending bits
    /// as each entry is resolved. Reuse that pass for an invalidation, even
    /// for unchanged entries. Only publish a complete table. The control
    /// still recounts all entries after resolving them.
    #[inline]
    fn revisit(&mut self, fused: bool, mut resolve: impl FnMut(&mut Self, u32) -> Option<u32>) -> Option<()> {
        if fused {
            self.made = false;
            self.rebuild_entries(|table, _, e| resolve(table, e))?;
            self.made = true;
            if crate::rev5::trace() {
                RESCAN_ENTRIES.fetch_add(self.entries.len() as u64, Ordering::Relaxed);
            }
        } else {
            for i in 0..self.entries.len() {
                let e = self.entries[i];
                let Some(next) = resolve(self, e) else {
                    self.made = false;
                    return None;
                };
                self.entries[i] = next;
            }
            self.owe();
        }
        Some(())
    }

    /// Rev 7, 2026-12-15. The bitmap describes only slots whose bytes
    /// stay in place for the run. All other entries still resolve their
    /// live descriptor, in the original order, with the original word.
    fn retake(&mut self, fused: bool, mut resolve: impl FnMut(u32, u32, u32) -> Option<Entry>) -> Option<bool> {
        let mask = if fused { ByteSlots::for_table(&self.bytes) } else { None };
        let mut changed = false;
        self.revisit(fused, |table, e| {
            let k = e & crate::tablefill::INDEX;
            let slot = k as TableSlot;
            let stays = match &mask {
                Some(bits) => bits.contains(slot),
                None => table.bytes.contains(&slot),
            };
            if stays {
                return Some(e);
            }
            let word = &mut table.words[k as usize];
            let entry = resolve(k, e, *word)?;
            changed |= entry.word != *word;
            *word = entry.word;
            Some(walked(e, &entry))
        })?;
        if mask.is_some() && crate::rev5::trace() {
            BITMAP_TABLES.fetch_add(1, Ordering::Relaxed);
            BITMAP_ENTRIES.fetch_add(self.entries.len() as u64, Ordering::Relaxed);
        }
        Some(changed)
    }

    /// Rev 7, 2026-12-15. Preserve prior obligations, including entries
    /// sharing the same slot. A pending bit can represent multiple entries.
    fn invalidate_counts(&mut self, fused: bool, emptied: bool, opened: bool) -> Option<()> {
        self.revisit(fused, |_, e| {
            Some(match Lasts::of(e) {
                Lasts::Counts if emptied => e | OWED,
                Lasts::Opening if opened => e | OWED,
                _ => e,
            })
        })
    }

    /// Resolves each entry once. A failed build stays invalid and a retry
    /// starts its pending-work accounting again from zero.
    #[inline]
    fn rebuild_entries(&mut self, mut resolve: impl FnMut(&mut Self, usize, u32) -> Option<u32>) -> Option<()> {
        debug_assert!(!self.made);
        let word_count = self.words.len();
        self.reset_owing();
        for i in 0..self.entries.len() {
            let entry = self.entries[i];
            let entry = resolve(self, i, entry)?;
            debug_assert_eq!(self.words.len(), word_count);
            self.set_entry(i, entry);
        }
        #[cfg(debug_assertions)]
        self.assert_owing_matches_rescan();
        Some(())
    }

    #[cfg(debug_assertions)]
    fn assert_owing_matches_rescan(&self) {
        let mut owing = vec![0; self.words.len().div_ceil(64)];
        let mut owed = 0;
        for &entry in &self.entries {
            if entry & OWED != 0 {
                let slot = (entry & crate::tablefill::INDEX) as usize;
                owing[slot / 64] |= 1 << (slot % 64);
                owed += 1;
            }
        }
        debug_assert_eq!(self.owed, owed);
        debug_assert_eq!(self.owing, owing);
    }

    fn reset_owing(&mut self) {
        self.owing.clear();
        self.owing.resize(self.words.len().div_ceil(64), 0);
        self.owed = 0;
    }

    fn note_owed(&mut self, e: u32) {
        if e & OWED != 0 {
            let k = (e & crate::tablefill::INDEX) as usize;
            self.owing[k / 64] |= 1 << (k % 64);
            self.owed += 1;
        }
    }

    /// Record a rebuilt entry and its pending work in the same pass.
    fn set_entry(&mut self, i: usize, e: u32) {
        self.entries[i] = e;
        self.note_owed(e);
    }

    /// Recompute pending work after invalidating a standing list.
    fn owe(&mut self) {
        self.reset_owing();
        for i in 0..self.entries.len() {
            self.note_owed(self.entries[i]);
        }
    }

    /// Whether the entry at slot `k` of the table is owed.
    fn owes(&self, k: u32) -> bool {
        self.owing.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0)
    }
}

/// How long the work of `readable`'s answer stands; with none, it is owed
/// at every read.
fn lasts_of(steady: Option<Steady>) -> Lasts {
    steady.map_or(Lasts::Counts, Steady::lasts)
}

/// What a depth view does with its texture: `DEPTH_READ` if the view
/// writes no plane the format has (the title's read-only flags, with
/// which the host view is made), else `DEPTH_WRITE`
/// (`State::targets_used` notes each).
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

/// `staged`: the staged view the list took for `view`. What its making
/// resolved is used in place of resolving the view again: a buffer view's
/// copy (`crate::descriptor::stage`'s `Answer`), and what a use of a texture
/// view finds it to be (`crate::descriptor::host::TextureUse`: the view a
/// placed one stands for, the host copy, a cast, an alias). What is left
/// here is the list's and the command's: the note of the use, an alias's
/// copy, the cast's read or write, the twin's hold. Returns what a later use
/// of the view in the same list needs ([`Steady`]); none: all of this again.
///
/// A buffer view's copy whose card buffer is the layer's
/// (`Shadow::only_held`: the fed heap, pieces, memory the GPU owns, a
/// buffer object's copy) needs of the list only that it hold the copy
/// (`Shadow::owned_use`), so the answer stands while the list does; of a
/// buffer object's copy, until a write lock on an object opens (the use
/// under an open lock is noted, `crate::bufobj::opened`). Any other copy
/// gets its refresh step, which stands until the list's refreshes are
/// emptied. Shaders' writes through a copy whose writes do not stay are
/// declared at every use.
fn readable(
    list: &HostList,
    kind: ResourceType,
    view: &View,
    staged: Option<&crate::descriptor::stage::Taken>,
) -> Option<Steady> {
    #[cfg(feature = "diagnostics")]
    use crate::descriptor::host::drawstat;
    #[cfg(feature = "diagnostics")]
    let _timed = drawstat::span(drawstat::READABLE, drawstat::READABLE_T);
    #[cfg(feature = "diagnostics")]
    crate::texevents::picked(view);
    #[cfg(feature = "diagnostics")]
    if let View::Shader(resource, _) = view
        && crate::descriptor::host::is_texture_view(view)
    {
        crate::texevents::drawn_object(*resource as crate::object::This);
    }
    // Diagnostics: what the ask found.
    #[cfg(feature = "diagnostics")]
    let mut found = drawstat::OTHER;
    const UNORDERED_ACCESS: u32 = 0x8;
    // A view of nothing: nothing to make readable, now or later.
    if crate::descriptor::stage::of_nothing(view) {
        #[cfg(feature = "diagnostics")]
        drawstat::add(found, 1);
        return Some(Steady::Any);
    }
    let mut steady = None;
    // A texture view's resolution, kept by its staged view.
    let kept = staged.and_then(crate::descriptor::stage::Taken::texture);
    #[cfg(feature = "diagnostics")]
    if let Some(kept) = kept {
        use crate::descriptor::host::texture_check;
        drawstat::add(drawstat::TEXTURE_KEPT, 1);
        texture_check::compare(view, kept);
    }
    let fresh_placed;
    let placed = match kept {
        Some(kept) => kept.placed.as_ref(),
        None => {
            fresh_placed = crate::descriptor::host::placed_texture(view);
            fresh_placed.as_ref()
        }
    };
    let view = placed.unwrap_or(view);
    // Buffer views read title memory: their range is copied at submission;
    // what shaders write through unordered access goes back to it after.
    let fresh;
    let copy = match staged.and_then(crate::descriptor::stage::Taken::answer) {
        Some((resolved, _stamp, _range)) => {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_STAGED, 1);
                let (shadow, address, len) = resolved;
                let now = crate::descriptor::host::buffer_copy(view);
                resolved_check::compare(
                    Asker::TableView.words(),
                    "the staged view",
                    address,
                    len,
                    _stamp,
                    Some(_range),
                    Some((shadow, address, len)),
                    now.as_ref().map(|(s, a, l)| (&**s, *a, *l)),
                );
            }
            resolved.0.used_again();
            Some(resolved)
        }
        // A view of a texture has no buffer copy.
        None if kept.is_some() => None,
        None => {
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::buffer_range(view).is_some_and(|r| r.1 > 0) {
                drawstat::add(drawstat::FINDS + Asker::TableView as usize, 1);
            }
            fresh = crate::descriptor::host::buffer_copy(view);
            fresh.as_ref().map(|(copy, address, len)| (&**copy, *address, *len))
        }
    };
    if let Some((shadow, address, len)) = copy {
        let who = match kind {
            ResourceType::Srv => Who::TableSrv,
            ResourceType::Uav => Who::TableUav,
            ResourceType::Cbv => Who::TableCbv,
            _ => Who::TableOther,
        };
        // Shaders' writes through it stay in the buffer, with nothing to
        // declare: the fed heap. Through any other copy they are declared at
        // every use.
        let declared = kind == ResourceType::Uav && !shadow.writes_stay();
        // (`crate::same`, 2026-12-25.) A stage that stores may write through an unordered view,
        // also at an entry its program names as read first. What it may write is told now; where
        // the stage writes nothing and it was not told before, this answer is none for a later
        // stage that does. Nor where it is one that keeps off the processor's parts.
        let through = kind == ResourceType::Uav || matches!(view, View::Unordered(..) | View::Placed(true, ..));
        if through && WRITES.get() {
            shadow.card_may_write(address, len);
        }
        let told = through && shadow.writes_told(address, len);
        if shadow.only_held() {
            let _first = shadow.owned_use(list, address, len, Ask::sized(who, len));
            steady = match (shadow.uploaded(), declared || through && !told) {
                (_, true) => None,
                (true, false) => Some(Steady::Object),
                (false, false) => Some(Steady::Held { writes: shadow.writes_stay() && told }),
            };
            #[cfg(feature = "diagnostics")]
            {
                found = drawstat::BUFFER_OWNED;
                drawstat::add(if _first { drawstat::OWNED_FIRST } else { drawstat::OWNED_AGAIN }, 1);
                drawstat::add(drawstat::OWNED_OBJECT, u64::from(matches!(steady, Some(Steady::Object))));
            }
        } else {
            shadow.refresh(list, address, len, Ask::sized(who, len));
            if !declared && (!through || told) {
                steady = Some(Steady::Read);
            }
            #[cfg(feature = "diagnostics")]
            {
                found = drawstat::BUFFER_REFRESH;
                drawstat::add(drawstat::REFRESHES, 1);
            }
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::UNORDERED_DECLARED, u64::from(declared));
        if kind == ResourceType::Uav {
            // A shader that cannot store to buffers leaves the range as
            // the title has it: nothing to find afterwards.
            if STORES.get() {
                shadow.gpu_writes(list, address, len);
            } else {
                #[cfg(feature = "diagnostics")]
                {
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOut, 1);
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOutBytes, len);
                }
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    if found == drawstat::OTHER && view.is_buffer() {
        found = drawstat::BUFFER_NONE;
    }
    // A texture view's host side, asked by the uses below that read it
    // (`crate::descriptor::host::TextureSide`) unless it was kept.
    let mut asked = None;
    match (view, kind) {
        (View::Shader(resource, _), ResourceType::Srv) => {
            #[cfg(feature = "diagnostics")]
            if found == drawstat::OTHER {
                found = drawstat::TEXTURE;
            }
            let this = *resource as This;
            // Its host side: whether it is a view the title placed in
            // another format that is a view of the texture the host writes
            // there (`crate::formatviews`), its host copy, and an alias.
            let side = match kept {
                Some(kept) => &kept.side,
                None => &*asked.insert(crate::descriptor::host::TextureSide::of(view, placed.is_some())),
            };
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::TEXTURE_RESOLVED, u64::from(side.copy.is_some()));
            // A view the title placed, in another format, in the memory of
            // a texture the host writes: that texture's texels, copied on
            // the host (title memory does not have them).
            let alias = side.alias.map(|source| source as This);
            let aliased = alias.is_some_and(|source| crate::texture::alias(list, this, source));
            // Diagnostics: a use of a texture the title fills.
            #[cfg(feature = "diagnostics")]
            if !aliased
                && let Some(copy) = &side.copy
                && copy.title_written()
            {
                crate::texture::used(this);
            }
            #[cfg(not(feature = "diagnostics"))]
            let _ = aliased;
            if let Some(copy) = &side.copy {
                // Read through a view in another format by a command that
                // also writes it (`CS_ScreenProbes_PrefilterRadianceMips`):
                // the command's use of it is the write, as the console
                // reads the memory as it is.
                let written_here = side.cast && CAST_USE.with_borrow_mut(|c| c.read(*resource));
                if !written_here {
                    const SHADER_READ: u32 = 0x40 | 0x80;
                    list.uses(this, copy, SHADER_READ);
                }
                // Read again in the list, the note stands until a texture of the list is
                // written: but a view placed by the title, an alias's copy, and a depth
                // texture (a draw between may write it) are asked at every use.
                // (`CMAC_NATIVE_KEEP`, 2026-12-28: a placed view whose staged view kept what it is
                // stands like any other. What lies at its address ends that staged view when it
                // changes, `crate::descriptor::host::TextureUse`, and the slot with it.)
                let asked_placed = placed.is_some() && !(kept.is_some() && crate::nativekeep::on());
                if stream::steady_texture_read(side, asked_placed, copy.flags(), copy.rest(), stream::depth_read_sticky()) {
                    steady = Some(Steady::Texture);
                }
            }
            #[cfg(feature = "diagnostics")]
            if let Some(copy) = &side.copy {
                // SAFETY: a live resource.
                let d = unsafe { copy.texture.GetDesc() };
                // (Tidied for the code checker, 2026-12-07: same behaviour.)
                crate::skinstat::read(*resource, &d);
                if d.Flags.0 & 7 == 0 {
                    tracing::trace!(
                        resource = format_args!("{resource:#x}"),
                        ?d,
                        "texture read: a shader reads a texture the title fills"
                    );
                }
            }
        }
        (View::Unordered(resource, _, _), ResourceType::Uav) => {
            #[cfg(feature = "diagnostics")]
            if found == drawstat::OTHER {
                found = drawstat::TEXTURE_UNORDERED;
            }
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(*resource as This);
            // Its host side: its host copy and a depth texture's twin.
            let side = match kept {
                Some(kept) => &kept.side,
                None => &*asked.insert(crate::descriptor::host::TextureSide::of(view, placed.is_some())),
            };
            #[cfg(feature = "diagnostics")]
            if let Some(copy) = &side.copy {
                drawstat::add(drawstat::TEXTURE_RESOLVED, 1);
                // SAFETY: a live resource.
                let d = unsafe { copy.texture.GetDesc() };
                // (Tidied for the code checker, 2026-12-07: same behaviour.)
                crate::skinstat::written(*resource, &d);
            }
            if let Some(copy) = &side.copy {
                list.uses(*resource as This, copy, UNORDERED_ACCESS);
                match &side.twin {
                    // Unordered access to a depth texture is its colour
                    // twin's, which holds what the texture does from the
                    // title's barrier into that layout on
                    // (`HostList::twin_in`).
                    Some(twin) => list.holds_twin(twin),
                    None => CAST_USE.with_borrow_mut(|c| c.wrote(*resource)),
                }
            }
        }
        // 2026-12-28 (`CMAC_NATIVE_KEEP`). A texture of the title's files, seen through a view placed
        // in its memory: its staged view kept that it has no host side the list has a part in
        // (`TextureUse`), so a read leaves nothing to do, now or later. It was asked at every use,
        // three times a bind, for want of saying so.
        (View::Placed(false, resource, _), ResourceType::Srv) if resource[0] != 1 && crate::nativekeep::on() => {
            if copy.is_none() && kept.is_some_and(|kept| kept.placed.is_none() && kept.side.copy.is_none()) {
                steady = Some(Steady::Texture);
            }
        }
        _ => {}
    }
    #[cfg(feature = "diagnostics")]
    drawstat::add(found, 1);
    if steady.is_none() && crate::nativekeep::checking() {
        use crate::nativekeep::Again;
        let side = kept.map(|kept| &kept.side).or(asked.as_ref());
        crate::nativekeep::asked_again(match (view, side) {
            _ if copy.is_some() => Again::Written,
            (View::Unordered(..), _) => Again::Unordered,
            (View::Shader(..), Some(side)) if side.copy.is_none() => Again::NoCopy,
            (View::Shader(..), Some(side)) if side.alias.is_some() => Again::Alias,
            (View::Shader(..), Some(side)) if side.cast => Again::Cast,
            (View::Shader(..), Some(_)) if placed.is_some() && kept.is_none() => Again::Placed,
            (View::Shader(..), Some(_)) => Again::Moved,
            _ => Again::Other,
        }, || format!("{kind:?} of {view:x?}, staged {}, texture kept {}", staged.is_some(), kept.is_some()));
    }
    steady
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
        // A ray-tracing structure (dimension 11): its location.
        Some(View::Shader(0, Some(d))) if d[1] == 11 => {
            format!("structure at {:#x}", u64::from(d[4]) | u64::from(d[5]) << 32)
        }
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
        Some(View::Constant(address, size)) if *size >= 16 => {
            describe_constant(*address, *size)
        }
        Some(v) => format!("{v:?}").chars().take(60).collect(),
    }
}

#[cfg(any(feature = "diagnostics", test))]
fn describe_constant(address: u64, size: u32) -> String {
    let label = format!("Constant({address:#x}, {size})");
    match crate::host::constant_preview(address as usize) {
        Some(values) => format!("{label} {values:?}"),
        None => label,
    }
}

#[cfg(test)]
mod constant_note_tests {
    use super::*;

    #[test]
    fn a_command_note_only_previews_constants_wholly_outside_taken_buffers() {
        let values = [1.0_f32, 2.0, 3.0, 4.0, 5.0];
        let address = values.as_ptr() as u64;
        let note = || describe_constant(address, 16);
        let label = format!("Constant({address:#x}, 16)");
        let preview = format!("{label} [1.0, 2.0, 3.0, 4.0]");
        // The adjacent four bytes belong to the GPU. The preview ends before them.
        assert!(crate::regions::take(address as usize + 16, 4));
        let adjacent = note();
        assert!(crate::regions::untake(address as usize + 16));
        assert_eq!(adjacent, preview);

        // Only the last float overlaps. Its CPU bytes are still readable.
        assert!(crate::regions::take(address as usize + 12, 4));
        let overlapping = note();
        assert!(crate::regions::untake(address as usize + 12));
        assert_eq!(overlapping, label);
        assert_eq!(note(), preview);
        assert_eq!(describe_constant(0, 16), "Constant(0x0, 16)");
    }
}

/// The console's own primitive topologies.
const TRIANGLE_FAN: u32 = 6;
const RECTANGLES: u32 = 17;
const LINE_LOOP: u32 = 18;
const QUADS: u32 = 19;
const QUAD_STRIP: u32 = 20;

/// What one draw or dispatch does with textures it may also read through
/// a view in another format ([`CAST_USE`]).
struct CastUse {
    written: Vec<usize>,
    /// Diagnostics: those read through such a view, and whether one is
    /// both (counted, `crate::formatviews::both_ways`).
    #[cfg(feature = "diagnostics")]
    read: Vec<usize>,
    #[cfg(feature = "diagnostics")]
    both: bool,
}

impl CastUse {
    fn clear(&mut self) {
        self.written.clear();
        #[cfg(feature = "diagnostics")]
        {
            self.read.clear();
            self.both = false;
        }
    }

    /// The command reads `texture` through a view in another format:
    /// whether it moved it to unordered access already.
    fn read(&mut self, texture: usize) -> bool {
        let written = self.written.contains(&texture);
        #[cfg(feature = "diagnostics")]
        {
            self.read.push(texture);
            self.both |= written;
        }
        written
    }

    /// The command moves `texture` to unordered access.
    fn wrote(&mut self, texture: usize) {
        self.written.push(texture);
        #[cfg(feature = "diagnostics")]
        if !self.read.is_empty() && self.read.contains(&texture) {
            self.both = true;
        }
    }
}

/// Fixed-function state, straight onto the host list (state alone:
/// `crate::rec`).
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
    if crate::host::host().is_some_and(|h| h.depth_bounds()) {
        // SAFETY: an open list7 (inherits ID3D12GraphicsCommandList1) on a device that supports depth bounds.
        unsafe { list.list.list7().OMSetDepthBounds(min, max) };
    }
}

fn emit_topology(list: &HostList, topology: u32) {
    let host = match topology {
        RECTANGLES => 4,
        TRIANGLE_FAN | LINE_LOOP | QUADS | QUAD_STRIP => {
            once!(topology, "topology: a console topology is drawn as a triangle list");
            4
        }
        t => t,
    };
    // SAFETY: an open list. (State alone: `crate::rec`; kept through the
    // R5-3 merge, 2026-12-07.)
    unsafe {
        list.list
            .quiet()
            .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(host as i32))
    };
}

fn f32_array_eq<const N: usize>(a: &[f32; N], b: &[f32; N]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn viewports_eq(a: &[D3D12_VIEWPORT], b: &[D3D12_VIEWPORT]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.TopLeftX.to_bits() == y.TopLeftX.to_bits()
                && x.TopLeftY.to_bits() == y.TopLeftY.to_bits()
                && x.Width.to_bits() == y.Width.to_bits()
                && x.Height.to_bits() == y.Height.to_bits()
                && x.MinDepth.to_bits() == y.MinDepth.to_bits()
                && x.MaxDepth.to_bits() == y.MaxDepth.to_bits()
        })
}

/// Whether a draw's pixels are hidden until its quad mask variant is made. Without the
/// variant the draw shows every pixel of the quad. The title fades things in and out by this
/// mask, so one that should hardly show flashed in whole. Only at one pixel of four or none,
/// where leaving it out is closer to the mask than drawing it whole, and only while the
/// variant is on its way: a draw whose variant cannot be made would never show.
fn hidden_while_pending(class: Quad, variant: impl FnOnce() -> QuadVariant) -> bool {
    matches!(class, Quad::Pixels(pixels, _) if pixels.count_ones() <= 1) && variant() == QuadVariant::Pending
}

#[cfg(test)]
mod faint_fade_tests {
    use super::*;

    #[test]
    fn a_nearly_masked_draw_is_hidden_only_while_its_variant_is_being_made() {
        use QuadVariant::{Pending, Ready, Unavailable};
        for variant in [Pending, Ready, Unavailable] {
            for pixels in 0..16u32 {
                let few = matches!(pixels, 0 | 1 | 2 | 4 | 8);
                assert_eq!(hidden_while_pending(Quad::Pixels(pixels, false), || variant), few && variant == Pending);
            }
            assert!(!hidden_while_pending(Quad::Whole, || variant));
        }
    }

    #[test]
    fn a_hidden_draw_gives_the_titles_scissors_back_afterwards() {
        let title = [RECT { left: 1, top: 2, right: 300, bottom: 400 }, RECT { left: 5, top: 6, right: 70, bottom: 80 }];
        let mut s = State::default();
        assert!(s.quad_scissors(true).is_none(), "none set: nothing to put back, nothing hidden");
        assert!(s.cache_scissors(&title) && !s.cache_scissors(&title));
        assert!(s.quad_scissors(false).is_none());
        let empty = s.quad_scissors(true).unwrap().to_vec();
        assert_eq!(empty.len(), title.len());
        assert!(empty.iter().all(|r| r.right <= r.left && r.bottom <= r.top));
        assert!(s.quad_scissors(true).is_none(), "the host list has them");
        assert!(rects_eq(s.quad_scissors(false).unwrap(), &title));
        // The same rectangles set again after a hidden draw go through, once.
        s.quad_scissors(true).unwrap();
        assert!(s.cache_scissors(&title) && !s.cache_scissors(&title));
        assert!(s.quad_scissors(false).is_none());
    }
}

fn rects_eq(a: &[RECT], b: &[RECT]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.left == y.left && x.top == y.top && x.right == y.right && x.bottom == y.bottom)
}

#[cfg(test)]
mod fixed_state_tests {
    use super::*;

    #[test]
    fn f32_array_eq_is_bitwise_exact() {
        assert!(f32_array_eq(&[0.0, 1.0, -0.0, 2.5], &[0.0, 1.0, -0.0, 2.5]));
        assert!(!f32_array_eq(&[0.0, 1.0], &[-0.0, 1.0]));
        assert!(f32_array_eq(&[f32::NAN], &[f32::NAN]));
    }

    #[test]
    fn viewports_eq_checks_length_and_all_fields() {
        let vp = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 3840.0,
            Height: 2160.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        assert!(viewports_eq(&[vp], &[vp]));
        assert!(!viewports_eq(&[vp], &[vp, vp]));
        let mut neg_zero = vp;
        neg_zero.TopLeftX = -0.0;
        assert!(!viewports_eq(&[vp], &[neg_zero]));
        let mut diff_depth = vp;
        diff_depth.MaxDepth = 0.5;
        assert!(!viewports_eq(&[vp], &[diff_depth]));
    }

    #[test]
    fn empty_viewport_and_scissor_updates_are_never_suppressed() {
        let mut state = State::default();
        let vp = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 1920.0,
            Height: 1080.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let rect = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };

        // Empty cache + empty update must always emit (not suppressed).
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_scissors(&[]));
        assert!(state.cache_scissors(&[]));

        // Non-empty update emits once, then deduplicates.
        assert!(state.cache_viewports(&[vp]));
        assert!(!state.cache_viewports(&[vp]));
        assert!(state.cache_scissors(&[rect]));
        assert!(!state.cache_scissors(&[rect]));

        // Bitwise difference (-0.0 vs +0.0) must emit.
        let mut neg_vp = vp;
        neg_vp.TopLeftX = -0.0;
        assert!(state.cache_viewports(&[neg_vp]));
        assert!(!state.cache_viewports(&[neg_vp]));

        // Explicit empty update after non-empty must emit, clear cache, and let next non-empty emit.
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_viewports(&[vp]));

        assert!(state.cache_scissors(&[]));
        assert!(state.cache_scissors(&[]));
        assert!(state.cache_scissors(&[rect]));
    }

    #[test]
    fn pipeline_switch_and_clear_preserve_and_reset_cached_fixed_state() {
        let mut state = State::default();
        let vp = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 2560.0,
            Height: 1440.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let rect = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let blend = [1.0, 0.5, 0.25, 1.0];

        assert!(state.cache_topology(4));
        assert!(state.cache_viewports(&[vp]));
        assert!(state.cache_scissors(&[rect]));
        assert!(state.cache_blend_factor(Some(&blend)));
        assert!(state.cache_stencil_ref(0x7F));
        assert!(state.cache_depth_bounds(0.1, 0.9));

        // Pipeline switch keeps fixed-function cache intact for subsequent deduplication.
        state.set_pipeline(0xDEAD_BEEF as crate::object::This);
        assert!(!state.cache_topology(4));
        assert!(!state.cache_viewports(&[vp]));
        assert!(!state.cache_scissors(&[rect]));
        assert!(!state.cache_blend_factor(Some(&blend)));
        assert!(!state.cache_stencil_ref(0x7F));
        assert!(!state.cache_depth_bounds(0.1, 0.9));

        // State::clear() (on list reset) invalidates every fixed-function cache entry.
        state.clear();
        assert!(state.cache_topology(4));
        assert!(state.cache_viewports(&[vp]));
        assert!(state.cache_scissors(&[rect]));
        assert!(state.cache_blend_factor(Some(&blend)));
        assert!(state.cache_stencil_ref(0x7F));
        assert!(state.cache_depth_bounds(0.1, 0.9));
    }

    #[test]
    #[ignore = "benchmark"]
    fn benchmark_fixed_state_cache_and_qi() {
        use std::hint::black_box;
        use std::time::Instant;

        const CALLS: usize = 12_000;
        let mut state = State::default();
        let vp_a = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 2560.0,
            Height: 1440.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let vp_b = D3D12_VIEWPORT { Width: 1280.0, Height: 720.0, ..vp_a };
        let rect_a = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let rect_b = RECT { left: 0, top: 0, right: 1280, bottom: 720 };

        let t0 = Instant::now();
        let mut emitted = 0usize;
        for i in 0..CALLS {
            // ~22% unique changes (every ~9th call), ~78% duplicates matching observed frame traffic.
            let changed = i % 9 == 0;
            let vp = if changed && (i / 9) % 2 == 1 { vp_b } else { vp_a };
            let rect = if changed && (i / 9) % 2 == 1 { rect_b } else { rect_a };
            emitted += usize::from(state.cache_topology(if changed && (i / 9) % 2 == 1 { 3 } else { 4 }));
            emitted += usize::from(state.cache_viewports(black_box(&[vp])));
            emitted += usize::from(state.cache_scissors(black_box(&[rect])));
            emitted += usize::from(state.cache_stencil_ref(if changed && (i / 9) % 2 == 1 { 1 } else { 0 }));
            emitted += usize::from(state.cache_depth_bounds(0.0, if changed && (i / 9) % 2 == 1 { 0.5 } else { 1.0 }));
        }
        let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        println!(
            "fixed_state_cache ({} setter checks across 5 states = {} total): {us:.1} us ({:.2} ns/check), emitted={emitted}",
            CALLS,
            CALLS * 5,
            (us * 1000.0) / (CALLS * 5) as f64
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-22.
    #[test]
    fn window_mask_wait_is_only_for_the_distant_window_pixel_shader() {
        for geometry in ["vertex", "mesh"] {
            let target = [(geometry, "1111111111111111"), ("pixel", "a09dcf112c9345a7")];
            assert!(needs_window_mask_wait(target.into_iter()));
        }
        // Nothing else gets a barrier.
        let others: [&[(&str, &str)]; 6] = [
            &[],
            &[("compute", "2dc364df5d3278b8")],
            &[("compute", "a09dcf112c9345a7")],
            &[("mesh", "a09dcf112c9345a7"), ("pixel", "0000000000000000")],
            &[("vertex", "1111111111111111"), ("pixel", "a09dcf112c9345a6")],
            &[("vertex", "a09dcf112c9345a7")],
        ];
        for stages in others {
            assert!(!needs_window_mask_wait(stages.iter().copied()), "{stages:?}");
        }
    }

    // 2026-12-17. Verify exact packed-word and allocation lifetime
    // matching, including same-hash inputs with different raw byte shifts.
    #[test]
    fn bundle_words_respect_heap_scope_shifts_and_view_lifetime() {
        let packed = [1, 2, 0x3000_0003];
        let key = BundleWords::key(2, 3, 4, 5, &packed).unwrap();
        let mut cache = BundleWords::default();
        let view = |chunk| (chunk == 6).then_some(99);
        assert!(cache.lookup(key, &packed, view).is_none());
        cache.remember(key, &packed, 6, 32, 99);
        assert_eq!(cache.lookup(key, &packed, view), Some((6, 32)));
        assert!(cache.lookup(key, &[1, 2, 3], view).is_none());
        assert!(cache.lookup(key, &packed[..2], view).is_none());
        assert!(cache.lookup(key, &packed, |_| Some(98)).is_none());
        assert!(cache.lookup(key, &packed, |_| None).is_none());
        for stale in [
            BundleKey { heap: 3, ..key }, BundleKey { list: 4, ..key },
            BundleKey { live: 5, ..key }, BundleKey { part: 6, ..key },
            BundleKey { hash: key.hash ^ 64, ..key },
        ] {
            assert!(cache.lookup(stale, &packed, view).is_none());
        }
        assert!(BundleWords::key(2, 3, 0, 5, &packed).is_none());
        assert!(BundleWords::key(2, 3, 4, 5, &[]).is_none());
        assert!(BundleWords::key(2, 3, 4, 5, &[0; 33]).is_none());
        cache.0.clear();
        assert!(cache.lookup(key, &packed, view).is_none());
    }

    // 2026-12-17. Exercise interleaved fills in one set, a forced hash
    // collision, stale scope/shape and the checks before restoring scratch.
    #[test]
    fn transient_table_rechecks_exact_records_scope_and_readiness() {
        // 2026-12-20: both storages, the compact one and the boxed one.
        for compact in [true, false] {
            transient_table_rechecks(if compact {
                TransientTables(TransientStorage::Compact(Vec::new()))
            } else {
                TransientTables(TransientStorage::Boxed(Vec::new()))
            });
        }
    }

    fn hit_offset(hit: Option<TransientHit<'_>>) -> u64 {
        let mut b = Built::default();
        hit.unwrap().restore_into(&mut b, 0);
        b.offset
    }

    fn transient_table_rechecks(mut cache: TransientTables) {
        let scope = StagedScope { heap: 5, list: 8, live: 3, counts: Counts::default(), seq: 4 };
        let records = [[9; 4], [8; 4]];
        let key = TransientKey { scope, part: 7, layout: 6, count: 3, hash: TransientTables::hash(6, 3, &records) };
        let mut built = Built {
            made: true, entries: vec![0, 2], at: vec![1, 0, 2], words: vec![55, 0, 66],
            records: records.into_iter().map(Some).collect(), layout: 6, count: 3, chunk: 90, offset: 500,
            ..Built::default()
        };
        let entries = [0, 2];
        assert!(built.transient_ready(|_, word| word != 0));
        assert!(!built.transient_ready(|_, word| word != 66));
        cache.remember(key, &built, 0);
        built.offset = 650;
        let second = TransientKey { part: 8, ..key };
        cache.remember(second, &built, 0);
        assert_eq!(hit_offset(cache.lookup(second, &entries, &records)), 650);
        assert!(cache.lookup(key, &[0, 1], &records).is_none());
        assert!(cache.lookup(key, &[0, 2 | 1 << crate::tablefill::CLASS_SHIFT], &records).is_none());
        let mut change = records;
        change[1][3] ^= 1;
        assert!(cache.lookup(key, &entries, &change).is_none());
        let new_scope = StagedScope { seq: 5, ..scope };
        assert!(cache.lookup(TransientKey { scope: new_scope, ..key }, &entries, &records).is_none());
        built.found.push(3);
        built.prior = true;
        cache.lookup(key, &entries, &records).unwrap().restore_into(&mut built, 0);
        assert_eq!((built.chunk, built.offset), (90, 500));
        assert!(!built.prior && built.found.is_empty());
        assert_eq!((&built.words[..], &built.at[..]), (&[55, 0, 66][..], &[1, 0, 2][..]));
        cache.remember(TransientKey { part: 9, ..key }, &built, 0);
        assert!(cache.lookup(second, &entries, &records).is_none());
        assert!(cache.lookup(key, &entries, &records).is_some());
        for flag in [OWED, 1 << OWN_SHIFT, 2 << OWN_SHIFT, 3 << OWN_SHIFT] {
            built.entries[0] = flag;
            assert!(!built.transient_ready(|_, _| true));
        }
        built.entries[0] = 0;
        built.records[0] = Some([0; 4]);
        assert!(!built.transient_ready(|_, _| true));
        built.records[0] = Some(records[0]);
        built.at[2] = 1;
        assert!(!built.transient_ready(|_, _| true));
    }

    // 2026-12-17. Simulate a live numbered slot, descriptor churn and
    // cache collisions for the A5 lookup. Every fallback resolves afresh.
    #[test]
    fn staged_memo_preserves_lifetimes_and_only_reuses_ordinary_buffers() {
        use crate::descriptor::{Record, stage::Quick};
        let scope = StagedScope { heap: 5, list: 8, live: 3, counts: Counts::default(), seq: 4 };
        let mut memo = StagedMemo::new(scope);
        let record = |i, generation| Record { i, generation, carried: [0; 5] };
        let query = |index| Some(Quick { index, texture: false, carried: false, shift: None });
        let a = record(1, 2);
        assert!(memo.resolve(&a, 0, || None).is_none());
        assert_eq!(memo.resolve(&a, 0, || query(15)).unwrap().index, 15);
        memo.sync(scope);
        assert_eq!(memo.resolve(&a, 0, || panic!("expected hit")).unwrap().index, 15);
        assert!(memo.resolve(&a, 1, || None).is_none());
        assert!(memo.resolve(&record(1, 3), 0, || None).is_none());
        let hash = |i: u32| StagedMemo::index(2u64 << 32 | u64::from(i));
        let other = (2..4096).find(|&i| hash(i) == hash(a.i)).unwrap();
        assert_eq!(memo.resolve(&record(other, 2), 0, || query(27)).unwrap().index, 27);
        // 2026-12-20. Two ways a set: both stay, and a third evicts the one
        // used least lately.
        assert_eq!(memo.resolve(&a, 0, || panic!("expected hit")).unwrap().index, 15);
        let third = (other + 1..8192).find(|&i| hash(i) == hash(a.i)).unwrap();
        assert_eq!(memo.resolve(&record(third, 2), 0, || query(33)).unwrap().index, 33);
        assert!(memo.resolve(&record(other, 2), 0, || None).is_none());
        assert_eq!(memo.resolve(&a, 0, || panic!("expected hit")).unwrap().index, 15);
        memo.invalidate();
        assert!(memo.resolve(&a, 0, || None).is_none());
        for generation in [1 << 30, 2 << 30, 3 << 30] {
            let placed = record(3, generation);
            assert!(memo.resolve(&placed, 0, || query(6)).is_some());
            assert!(memo.resolve(&placed, 0, || None).is_none());
        }
        for texture in [false, true] {
            let q = Quick { index: 42, texture, carried: !texture, shift: None };
            assert!(memo.resolve(&a, 0, || Some(q)).is_some());
            assert!(memo.resolve(&a, 0, || None).is_none());
        }
        for next in [
            StagedScope { heap: 6, ..scope },
            StagedScope { list: 9, ..scope },
            StagedScope { live: 9, ..scope },
            StagedScope { seq: 5, ..scope },
            StagedScope { counts: Counts { buffers: 1, ..Counts::default() }, ..scope },
        ] {
            memo.sync(scope);
            assert!(memo.resolve(&a, 0, || query(1)).is_some());
            memo.sync(next);
            assert!(memo.resolve(&a, 0, || None).is_none());
        }
        memo.epoch = 1;
        assert!(memo.resolve(&a, 0, || query(1)).is_some());
        memo.epoch = u32::MAX;
        memo.invalidate();
        assert_eq!(memo.epoch, 1);
        assert!(memo.resolve(&a, 0, || None).is_none());
    }

    /// Valid draws keep the exact products the unchecked code computed:
    /// `rects * 3 * stride` (vertices) and `rects * 6 * stride` (scratch).
    #[test]
    fn rects_scratch_len_keeps_valid_products() {
        for &(rects, stride) in &[
            (0u64, 16u64),
            (1, 16),
            (1, u64::MAX / 6),
            (1_431_655_765, 16),
            (u64::from(u32::MAX) / 3, 2),
            (1_000_000, 1024),
        ] {
            let vertex = rects.checked_mul(3).unwrap().checked_mul(stride).unwrap();
            let scratch = rects.checked_mul(6).unwrap().checked_mul(stride).unwrap();
            assert_eq!(rects_scratch_len(rects, 3, stride), Some(vertex));
            assert_eq!(rects_scratch_len(rects, 6, stride), Some(scratch));
        }
    }

    /// The evidence's inputs: `rects = u32::MAX / 3`, `stride = u32::MAX`.
    /// Pre-fix, `rects * 6 * stride` wrapped to a wrong small u64; the
    /// helper must refuse instead.
    #[test]
    fn rects_scratch_len_refuses_overflow() {
        let rects = u64::from(u32::MAX) / 3;
        let stride = u64::from(u32::MAX);
        assert_eq!(
            rects.checked_mul(6).and_then(|v| v.checked_mul(stride)),
            None,
            "the pre-fix unchecked product must overflow"
        );
        // The pre-fix unchecked `rects * 6 * stride` wraps to this wrong
        // small value: a tiny scratch buffer for a huge draw.
        assert_eq!(rects.wrapping_mul(6).wrapping_mul(stride), 18446744056529682434);
        assert_eq!(rects_scratch_len(rects, 6, stride), None);
        // The vertex product `rects * 3 * stride` does not overflow here
        // (it wraps only past u64::MAX at the scratch factor 6); the
        // helper keeps it exact.
        assert_eq!(
            rects_scratch_len(rects, 3, stride),
            Some(rects.wrapping_mul(3).wrapping_mul(stride))
        );
    }

    /// A scratch product that fits u64 but not u32 (the reviewer's case:
    /// `rects = 699_050`, `stride = 2_048`) must be refused by the u32 cap
    /// before `list.scratch`: `SizeInBytes` is u32, so an unchecked
    /// `scratch_len as u32` would truncate the view.
    #[test]
    fn rects_scratch_len_refuses_u32_narrowing() {
        let rects = 699_050u64;
        let stride = 2_048u64;
        let vertex = rects_scratch_len(rects, 3, stride).unwrap();
        let scratch = rects_scratch_len(rects, 6, stride).unwrap();
        // The vertex span fits u32 (the source limit), so only the scratch
        // cap catches this shape.
        assert!(vertex <= u64::from(u32::MAX));
        assert_eq!(vertex, 4_294_963_200);
        // The scratch product fits u64 but not u32: the pre-cap code would
        // truncate `scratch as u32` in `SizeInBytes`.
        assert!(scratch > u64::from(u32::MAX));
        assert_eq!(scratch, 8_589_926_400);
        assert_ne!(u64::from(scratch as u32), scratch, "the truncation is lossy");
        // The guard's condition refuses this draw.
        assert!(scratch > u64::from(u32::MAX));
    }

    /// The range guard's `first + count` is added in u32: a near-max `first`
    /// plus a small `count` wraps to a small range, so the guard passes and
    /// the GPU is handed a tiny vertex span for a draw whose vertices are at
    /// the end of the buffer. The helper must add in u64 and refuse.
    #[test]
    fn rectangles_vertices_fit_refuses_wrapping_range() {
        // Pre-fix, `first + count` wraps to 0x10, `0x10 * 4 = 64 <= 4096`,
        // so the u32 sum passed the guard.
        let (first, count, stride, size) = (0xFFFF_FFF0u32, 0x20u32, 4u64, 4096u64);
        assert_eq!(
            u64::from(first.wrapping_add(count)) * stride,
            64,
            "the pre-fix wrapped product must fit the buffer"
        );
        assert!(
            !vertices_fit(first, count, stride, size),
            "a range that wraps in u32 must be refused, not drawn"
        );
        // A well-formed draw keeps passing: no behavior change in range.
        assert!(vertices_fit(100, 300, 16, 6400));
    }

    /// Rev 7, 2026-12-15. Check sparse byte slots at word boundaries,
    /// duplicate slots and the full fallback for a future wider layout.
    #[test]
    fn byte_slot_bitmap_matches_linear_membership_or_falls_back() {
        let bytes = [1023, 0, 511, 512, 64, 63, 128, 64];
        let mask = ByteSlots::for_table(&bytes).unwrap();
        for slot in 0..=1024 {
            assert_eq!(mask.contains(slot), bytes.contains(&slot));
        }
        assert!(ByteSlots::for_table(&bytes[..7]).is_none());
        assert!(ByteSlots::for_table(&[0, 1, 2, 3, 4, 5, 6, 1024]).is_none());
    }

    /// Rev 7, 2026-12-15. A repeated live slot must read the previous
    /// result immediately. Byte slots keep their obligations unchanged.
    #[test]
    fn retake_preserves_live_walk_order_words_and_pending_entries() {
        let run = |fused, bytes: Vec<TableSlot>| {
            let mut table = Built {
                made: true,
                words: vec![0; 1025],
                entries: vec![OWED, 1, 64, 1, 63 | OWED, 65, 1023, 1024],
                bytes,
                ..Built::default()
            };
            let mut reads = Vec::new();
            let changed = table.retake(fused, |k, _, word| {
                reads.push((k, word));
                Some(Entry { word: word + 1, owed: k == 1, lasts: Lasts::List, own: Own::None })
            });
            assert_eq!(changed, Some(true));
            assert!(table.made);
            assert_eq!(table.words[1], 2);
            let unchanged = table.retake(fused, |k, _, word| {
                Some(Entry { word, owed: k == 1, lasts: Lasts::List, own: Own::None })
            });
            assert_eq!(unchanged, Some(false));
            (reads, table.entries, table.words, table.owing, table.owed)
        };
        for bytes in [
            vec![0, 63],
            vec![0, 63, 64, 128, 255, 511, 512, 1023],
            vec![0, 63, 64, 128, 255, 511, 512, 1024],
        ] {
            let control = run(false, bytes.clone());
            let trial = run(true, bytes);
            assert_eq!(control, trial);
            assert_eq!(trial.4, 4);
            assert_eq!(trial.3[0], (1 << 63) | 3);
        }
    }

    /// Rev 7, 2026-12-15. A failed retake never publishes partial work.
    /// Rebuilding a shorter table clears all old bits before the next
    /// buffer/texture invalidation or object opening.
    #[test]
    fn pending_counts_match_rescan_after_failed_retake_and_retry() {
        let opening = (Lasts::Opening as u32) << LASTS_SHIFT;
        let list = (Lasts::List as u32) << LASTS_SHIFT;
        for fused in [false, true] {
            let mut table = Built { made: true, words: vec![0; 200], entries: vec![199, 100], ..Built::default() };
            let result = table.retake(fused, |k, _, word| {
                (k == 199).then_some(Entry { word, owed: true, lasts: Lasts::Counts, own: Own::None })
            });
            assert_eq!(result, None);
            assert!(!table.made);
            table.words.truncate(66);
            table.entries = vec![0, opening, 63 | list | OWED, 64 | list, 65 | opening];
            table.rebuild_entries(|_, _, e| Some(e)).unwrap();
            table.made = true;
            table.invalidate_counts(fused, true, false).unwrap();
            assert_eq!(table.owed, 2);
            assert_eq!(table.owing, [(1 << 63) | 1, 0]);
            table.invalidate_counts(fused, false, true).unwrap();
            assert_eq!(table.owed, 4);
            assert_eq!(table.owing, [(1 << 63) | 1, 2]);
            table.invalidate_counts(fused, true, true).unwrap();
            assert_eq!(table.owed, 4);
            assert!(table.made);
        }
    }

    #[test]
    fn rebuilding_records_pending_work_by_slot_and_counts_each_entry() {
        let mut built = Built { words: vec![0; 131], entries: vec![130, 64, 1, 1], ..Default::default() };
        let mut walked_slots = Vec::new();
        built
            .rebuild_entries(|_, i, entry| {
                // Carried entries bypass the walk. They still count, including
                // when their slot is also named by an entry that was walked.
                if matches!(i, 0 | 2) {
                    return Some(entry | OWED);
                }
                walked_slots.push(entry);
                Some(walked(entry, &Entry { word: 0, owed: i == 3, lasts: Lasts::List, own: Own::None }))
            })
            .unwrap();
        assert_eq!(walked_slots, [64, 1]);
        let list = (Lasts::List as u32) << LASTS_SHIFT;
        assert_eq!(built.entries, [130 | OWED, 64 | list, 1 | OWED, 1 | list | OWED]);
        assert_eq!(built.owed, 3);
        assert_eq!(built.owing, [2, 0, 4]);

        // A later error leaves the table invalid. Retry using an entry that
        // owes nothing to check that the partial accounting was reset.
        assert!(built.rebuild_entries(|_, i, entry| (i == 0).then_some(entry | OWED)).is_none());
        assert!(!built.made);
        built.rebuild_entries(|_, _, entry| Some(entry & crate::tablefill::INDEX)).unwrap();
        assert_eq!(built.owed, 0);
        assert_eq!(built.owing, [0, 0, 0]);
        built.words.truncate(2);
        built.entries.clear();
        built.entries.push(1);
        built.rebuild_entries(|_, _, entry| Some(entry)).unwrap();
        assert_eq!(built.owed, 0);
        assert_eq!(built.owing, [0]);
    }

    #[test]
    fn forgetting_a_heap_drops_only_that_heaps_picks() {
        let (gone, kept) = (usize::MAX - 1, usize::MAX - 2);
        {
            let mut guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
            let picks = guard.get_or_insert_with(Default::default);
            picks.insert(gone, Picks::default());
            picks.insert(kept, Picks::default());
        }

        forget_heap_at(gone);

        let guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = guard.as_ref().expect("the cache is made");
        assert!(!picks.contains_key(&gone), "the destroyed heap's picks must go");
        assert!(picks.contains_key(&kept), "another heap's picks must stay");
        drop(guard);
        forget_heap_at(kept);
    }

    #[test]
    fn recycled_clean_skips_redundant_clear_only_when_untouched() {
        use super::State;

        let mut state = Box::<State>::default();
        state.set_pipeline(0x1234 as crate::object::This);
        state.upload_block(0x1000, 64);
        state.clear_for_recycle();
        assert!(state.recycled_clean);
        assert!(state.upload_blocks.is_empty());

        // Inject a test-only probe into `upload_blocks` without calling `mark_used`
        // to prove an untouched `reset()` genuinely skips the duplicate `clear()`.
        state.upload_block(0x2000, 128);
        state.reset(0x5678 as crate::object::This);
        assert!(!state.recycled_clean);
        assert_eq!(state.pipeline, 0x5678);
        assert_eq!(state.upload_blocks.len(), 1);

        // `mark_used()` must force a full `clear()` on the following `reset()`.
        state.clear_for_recycle();
        state.upload_block(0x3000, 64);
        state.mark_used();
        assert!(!state.recycled_clean);
        state.reset(std::ptr::null());
        assert!(!state.recycled_clean);
        assert!(state.upload_blocks.is_empty());

        // `tables_done()` must also clear `recycled_clean` so `tables_gone` is reset.
        state.clear_for_recycle();
        state.tables_done();
        assert!(!state.recycled_clean);
        assert!(state.tables_gone);
        state.reset(std::ptr::null());
        assert!(!state.tables_gone);
    }

    #[test]
    #[ignore = "microbenchmark: compares State::clear + reset vs clear_for_recycle + reset in release"]
    fn bench_recycled_clean_reset() {
        use std::hint::black_box;
        use std::time::Instant;
        use super::{Built, State};

        const ITERS: usize = 50_000;
        let pipe = 0x1234_usize as crate::object::This;

        let make_warm_state = || {
            let mut s = Box::<State>::default();
            for slot in 0..8u32 {
                s.set_table(true, slot, 0x1000 + u64::from(slot) * 0x100);
                s.set_constants(true, slot, &[slot, slot + 1, slot + 2, slot + 3], 0);
            }
            for _ in 0..4 {
                s.built_pool.push(Box::new(Built::default()));
            }
            s.clear();
            s
        };

        let mut s_base = make_warm_state();
        let t0 = Instant::now();
        for _ in 0..ITERS {
            s_base.clear();
            s_base.reset(pipe);
        }
        let base_dt = t0.elapsed();
        black_box(&s_base);

        let mut s_opt = make_warm_state();
        let t1 = Instant::now();
        for _ in 0..ITERS {
            s_opt.clear_for_recycle();
            s_opt.reset(pipe);
        }
        let opt_dt = t1.elapsed();
        black_box(&s_opt);

        eprintln!(
            "recycled_clean benchmark ({ITERS} cycles): baseline (2x clear)={:.2} us ({:.1} ns/cycle) | recycled_clean (1x clear)={:.2} us ({:.1} ns/cycle)",
            base_dt.as_secs_f64() * 1e6,
            base_dt.as_secs_f64() * 1e9 / ITERS as f64,
            opt_dt.as_secs_f64() * 1e6,
            opt_dt.as_secs_f64() * 1e9 / ITERS as f64,
        );
    }
}

fn map_hud_scissors_into(
    output: &mut Vec<RECT>,
    source: &[RECT],
    viewport: D3D12_VIEWPORT,
) {
    output.clear();
    output.extend(source.iter().map(|r| RECT {
        left: (viewport.TopLeftX + r.left as f32 * viewport.Width / 3840.0).floor() as i32,
        right: (viewport.TopLeftX + r.right as f32 * viewport.Width / 3840.0).ceil() as i32,
        top: (viewport.TopLeftY + r.top as f32 * viewport.Height / 2160.0).floor() as i32,
        bottom: (viewport.TopLeftY + r.bottom as f32 * viewport.Height / 2160.0).ceil() as i32,
    }));
}

#[cfg(test)]
mod hud_scissors_reuse_tests {
    use super::{map_hud_scissors_into, RECT};
    use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

    #[test]
    fn reuses_capacity_and_clears_previous_scissors() {
        let source = [RECT { left: 10, top: 20, right: 30, bottom: 40 }];
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 1920.0,
            Height: 1080.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let mut output = Vec::new();

        map_hud_scissors_into(&mut output, &source, viewport);
        let capacity = output.capacity();
        assert_eq!(output.len(), 1);
        assert_eq!(
            (output[0].left, output[0].top, output[0].right, output[0].bottom),
            (5, 10, 15, 20)
        );

        map_hud_scissors_into(&mut output, &source, viewport);
        assert_eq!(output.capacity(), capacity);
        map_hud_scissors_into(&mut output, &[], viewport);
        assert!(output.is_empty());
        assert_eq!(output.capacity(), capacity);
    }
}

#[cfg(test)]
mod picks_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{HeapPass, Mutex, Picked, Picks};

    fn snap_sorted(picks: &mut Picks<u32>) -> Vec<(u32, u64, u64)> {
        let mut out: Vec<(u32, u64, u64)> =
            picks.published_spans().iter().map(|(s, from, to)| (**s, *from, *to)).collect();
        out.sort_unstable();
        out
    }

    fn expected_from_slots(picks: &Picks<u32>) -> Vec<(u32, u64, u64)> {
        let mut by_id: std::collections::BTreeMap<u32, (u64, u64)> = Default::default();
        for picked in picks.slots.values() {
            if let Some((shadow, from, to)) = &picked.copy {
                by_id
                    .entry(**shadow)
                    .and_modify(|(min_f, max_t)| {
                        *min_f = (*min_f).min(*from);
                        *max_t = (*max_t).max(*to);
                    })
                    .or_insert((*from, *to));
            }
        }
        by_id.into_iter().map(|(id, (f, t))| (id, f, t)).collect()
    }

    #[test]
    fn picks_cached_spans_skip_rebuild_on_unchanged_and_interior_updates() {
        let mut picks = Picks::<u32>::default();
        let a = Arc::new(1u32);
        let b = Arc::new(2u32);

        picks.update(0, Some(Picked { copy: Some((a.clone(), 100, 500)), watch: (100, 500), entry: Some(10) }));
        picks.update(1, Some(Picked { copy: Some((a.clone(), 200, 400)), watch: (200, 400), entry: Some(11) }));
        picks.update(2, Some(Picked { copy: Some((b.clone(), 0, 64)), watch: (0, 64), entry: None }));

        let first = picks.published_spans();
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 100, 500), (2, 0, 64)]);

        // Identical update is a complete no-op and keeps the exact same Arc.
        picks.update(0, Some(Picked { copy: Some((a.clone(), 100, 500)), watch: (100, 500), entry: Some(10) }));
        picks.update(99, None);
        let second = picks.published_spans();
        assert!(Arc::ptr_eq(&first, &second));

        // Interior range change inside [100, 500) does not invalidate the cached snapshot.
        picks.update(1, Some(Picked { copy: Some((a.clone(), 250, 350)), watch: (250, 350), entry: Some(11) }));
        let third = picks.published_spans();
        assert!(Arc::ptr_eq(&first, &third));
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));

        // Expanding the outer bound invalidates and updates the snapshot.
        picks.update(1, Some(Picked { copy: Some((a.clone(), 50, 600)), watch: (50, 600), entry: Some(11) }));
        let fourth = picks.published_spans();
        assert!(!Arc::ptr_eq(&first, &fourth));
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 50, 600), (2, 0, 64)]);

        // Removing the outer-bound slot shrinks the span back to slot 0's [100, 500).
        picks.update(1, None);
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 100, 500), (2, 0, 64)]);

        // Removing the last slot of copy `b` removes `b` from the snapshot.
        picks.update(2, None);
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 100, 500)]);
        assert_eq!(picks.views, 1);

        // Removing the last remaining slot yields an empty snapshot.
        picks.update(0, None);
        assert_eq!(snap_sorted(&mut picks), Vec::<(u32, u64, u64)>::new());
        assert_eq!(picks.views, 0);
        assert!(picks.by_entry.is_empty());
        assert!(picks.by_watch.is_empty());
    }

    #[test]
    fn picks_cached_spans_match_recomputation_across_churn() {
        let mut picks = Picks::<u32>::default();
        let copies: Vec<Arc<u32>> = (0..8u32).map(Arc::new).collect();
        let mut state: u64 = 0x1234_5678_9abc_def0;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            state >> 32
        };

        for _ in 0..2_000 {
            let slot = (next() % 64) as u32;
            let op = next() % 5;
            let now = if op == 0 {
                None
            } else if op == 1 {
                Some(Picked { copy: None, watch: (0x1000, 0x2000), entry: Some(slot % 16) })
            } else {
                let c = &copies[(next() % copies.len() as u64) as usize];
                let from = (next() % 16) * 64;
                let len = ((next() % 16) + 1) * 64;
                Some(Picked {
                    copy: Some((c.clone(), from, from + len)),
                    watch: (from, from + len),
                    entry: (next() % 2 == 0).then_some(slot % 16),
                })
            };
            picks.update(slot, now);
            assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        }
    }

    #[test]
    fn invalidating_spans_releases_the_cache_reference_but_preserves_active_readers() {
        let mut picks = Picks::<u32>::default();
        let copy = Arc::new(1);
        let weak = Arc::downgrade(&copy);
        picks.update(0, Some(Picked { copy: Some((copy, 10, 20)), watch: (10, 20), entry: None }));

        let reader = picks.published_spans();
        picks.update(0, None);
        assert_eq!(*reader[0].0, 1);
        drop(reader);
        assert_eq!(weak.strong_count(), 0, "the invalidated cache still owns the removed copy");
    }

    #[test]
    fn heap_pass_eight_thread_burst_admits_exactly_one_without_blocking_siblings() {
        use std::sync::Barrier;
        use std::sync::atomic::AtomicUsize;

        const THREADS: usize = 8;
        let claimed = Arc::new(AtomicU64::new(0));
        let completed = Arc::new(AtomicU64::new(0));
        let lock = Arc::new(Mutex::new(()));
        let start = Arc::new(Barrier::new(THREADS));
        let winners = Arc::new(AtomicUsize::new(0));
        let skipped = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::with_capacity(THREADS);
        for _ in 0..THREADS {
            let claimed = Arc::clone(&claimed);
            let completed = Arc::clone(&completed);
            let lock = Arc::clone(&lock);
            let start = Arc::clone(&start);
            let winners = Arc::clone(&winners);
            let skipped = Arc::clone(&skipped);
            handles.push(std::thread::spawn(move || {
                start.wait();
                if let Some(pass) = HeapPass::begin(&claimed, &completed, &lock, 42) {
                    winners.fetch_add(1, Ordering::Relaxed);
                    // Hold `WHOLE_PASS` until every same-frame sibling has already
                    // returned `None`; if any sibling blocked on `lock`, this
                    // loop would never terminate.
                    while skipped.load(Ordering::Acquire) < THREADS - 1 {
                        std::thread::yield_now();
                    }
                    assert_eq!(claimed.load(Ordering::Acquire), 43);
                    assert_eq!(completed.load(Ordering::Acquire), 0);
                    pass.finish();
                } else {
                    skipped.fetch_add(1, Ordering::Release);
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(winners.load(Ordering::Relaxed), 1);
        assert_eq!(skipped.load(Ordering::Relaxed), THREADS - 1);
        assert_eq!(claimed.load(Ordering::Acquire), 43);
        assert_eq!(completed.load(Ordering::Acquire), 43);
    }

    #[test]
    fn heap_pass_serializes_overlapping_different_frames_and_skips_stale() {
        use std::sync::atomic::AtomicBool;

        let claimed = Arc::new(AtomicU64::new(0));
        let completed = Arc::new(AtomicU64::new(0));
        let lock = Arc::new(Mutex::new(()));

        let pass10 = HeapPass::begin(&claimed, &completed, &lock, 10).unwrap();
        assert_eq!(claimed.load(Ordering::Acquire), 11);
        assert_eq!(completed.load(Ordering::Acquire), 0);

        // Next frame's first recorder claims frame 11 and serializes behind
        // frame 10 on `WHOLE_PASS`.
        let t2_entered = Arc::new(AtomicBool::new(false));
        let t2 = {
            let claimed = Arc::clone(&claimed);
            let completed = Arc::clone(&completed);
            let lock = Arc::clone(&lock);
            let t2_entered = Arc::clone(&t2_entered);
            std::thread::spawn(move || {
                let pass11 = HeapPass::begin(&claimed, &completed, &lock, 11).unwrap();
                assert_eq!(completed.load(Ordering::Acquire), 11);
                t2_entered.store(true, Ordering::Release);
                pass11.finish();
            })
        };

        while claimed.load(Ordering::Acquire) < 12 {
            std::thread::yield_now();
        }
        // While frame 10 still holds `WHOLE_PASS` and frame 11's winner waits
        // on it, sibling recorders for both frames return immediately.
        assert!(HeapPass::begin(&claimed, &completed, &lock, 10).is_none());
        assert!(HeapPass::begin(&claimed, &completed, &lock, 11).is_none());
        assert!(!t2_entered.load(Ordering::Acquire));

        pass10.finish();
        t2.join().unwrap();
        assert!(t2_entered.load(Ordering::Acquire));
        assert_eq!(completed.load(Ordering::Acquire), 12);

        // If a delayed earlier frame reaches `lock` after a strictly newer
        // frame already completed, it is skipped without regressing `completed`.
        let stale_claimed = AtomicU64::new(10);
        let stale_completed = AtomicU64::new(12);
        let stale_lock = Mutex::new(());
        assert!(HeapPass::begin(&stale_claimed, &stale_completed, &stale_lock, 10).is_none());
        assert_eq!(stale_completed.load(Ordering::Acquire), 12);
    }

    fn run_heap_pass(claimed: &AtomicU64, completed: &AtomicU64, lock: &Mutex<()>, frame: u64) -> bool {
        let Some(pass) = HeapPass::begin(claimed, completed, lock, frame) else { return false };
        pass.finish();
        true
    }

    #[test]
    fn heap_pass_frame_gate_rejects_out_of_order_and_duplicate_frames() {
        let claimed = AtomicU64::new(0);
        let completed = AtomicU64::new(0);
        let lock = Mutex::new(());
        let frames = [0u64, 0, 11, 10, 11, 12];
        let admitted: Vec<bool> =
            frames.iter().map(|&f| run_heap_pass(&claimed, &completed, &lock, f)).collect();
        assert_eq!(admitted, vec![true, false, true, false, false, true]);
        assert_eq!(claimed.load(Ordering::Relaxed), 13);
        assert_eq!(completed.load(Ordering::Relaxed), 13);

        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX - 2));
        assert_eq!(claimed.load(Ordering::Acquire), u64::MAX - 1);
        assert_eq!(completed.load(Ordering::Acquire), u64::MAX - 1);
        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX - 1));
        assert_eq!(claimed.load(Ordering::Acquire), u64::MAX);
        assert_eq!(completed.load(Ordering::Acquire), u64::MAX);
        assert!(!run_heap_pass(&claimed, &completed, &lock, u64::MAX));
        assert!(!run_heap_pass(&claimed, &completed, &lock, 0));
    }

    #[test]
    fn heap_pass_fast_path_and_gate_agree_at_saturation() {
        let claimed = AtomicU64::new(0);
        let completed = AtomicU64::new(0);
        let lock = Mutex::new(());
        let fast_path = |frame: u64| claimed.load(Ordering::Acquire) >= frame.saturating_add(1);

        assert!(!fast_path(u64::MAX - 2));
        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX - 2));
        assert!(fast_path(u64::MAX - 2));

        // Both recorders miss the fast path. By the time the earlier frame
        // tries to claim, the later frame has already claimed and finished.
        assert!(!fast_path(u64::MAX - 1));
        assert!(!fast_path(u64::MAX));
        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX));
        assert!(!run_heap_pass(&claimed, &completed, &lock, u64::MAX - 1));

        assert!(fast_path(u64::MAX - 2));
        assert!(fast_path(u64::MAX - 1));
        assert!(fast_path(u64::MAX));
    }

    #[test]
    fn picked_same_and_unheard_check_slot_fields() {
        let a1 = Arc::new(1u32);
        let a2 = Arc::new(1u32);
        let base = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x2000), entry: Some(7) };
        let identical = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x2000), entry: Some(7) };
        let diff_entry = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x2000), entry: Some(8) };
        let diff_watch = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x3000), entry: Some(7) };
        let diff_arc = Picked { copy: Some((a2, 100, 200)), watch: (0x1000, 0x2000), entry: Some(7) };
        let diff_range = Picked { copy: Some((a1.clone(), 100, 256)), watch: (0x1000, 0x2000), entry: Some(7) };
        let no_copy = Picked { copy: None, watch: (0x1000, 0x2000), entry: Some(7) };

        assert!(base.same(&identical));
        assert!(!base.same(&diff_entry));
        assert!(!base.same(&diff_watch));
        assert!(!base.same(&diff_arc));
        assert!(!base.same(&diff_range));
        assert!(!base.same(&no_copy));

        let mut picks = Picks::<u32>::default();
        picks.update(3, Some(base));

        #[cfg(feature = "diagnostics")]
        {
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&identical)), None);
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&diff_arc)), Some(3));
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&diff_range)), Some(4));
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&no_copy)), Some(1));
            assert_eq!(Picks::unheard(picks.slots.get(&3), false, None), Some(0));
            assert_eq!(Picks::unheard(None, true, Some(&identical)), Some(2));
        }

        let snap = picks.published_spans();
        picks.update(3, Some(identical));
        assert!(Arc::ptr_eq(&snap, &picks.published_spans()));
        picks.update(3, Some(diff_entry));
        assert!(!picks.by_entry.contains(&(7, 3)));
        assert!(picks.by_entry.contains(&(8, 3)));
        let snap = picks.published_spans();
        picks.update(3, Some(diff_range));
        assert!(!Arc::ptr_eq(&snap, &picks.published_spans()));
    }

    #[ignore = "microbenchmark"]
    #[test]
    fn bench_published_spans_vs_rebuild() {
        const SLOTS: u32 = 80_000;
        const COPIES: usize = 6_400;
        const PASSES: usize = 100;
        const UNCHANGED_UPDATES: usize = 1_000;

        let copies: Vec<Arc<u32>> = (0..COPIES as u32).map(Arc::new).collect();
        let mut picks = Picks::<u32>::default();
        for slot in 0..SLOTS {
            let copy_idx = (slot as usize) % COPIES;
            let slot_in_copy = u64::from(slot / COPIES as u32);
            let from = slot_in_copy * 256;
            let to = from + 1024;
            let watch_base = (copy_idx as u64) * 0x1_0000;
            picks.update(
                slot,
                Some(Picked {
                    copy: Some((copies[copy_idx].clone(), from, to)),
                    watch: (watch_base, watch_base + 0x1_0000),
                    entry: Some(slot),
                }),
            );
        }
        let _ = picks.published_spans();

        let start_naive = std::time::Instant::now();
        for _ in 0..PASSES {
            let rebuilt: Vec<(Arc<u32>, u64, u64)> = picks
                .spans
                .values()
                .filter_map(|span| Some((span.shadow.clone(), *span.from.keys().next()?, *span.to.keys().next_back()?)))
                .collect();
            std::hint::black_box(&rebuilt);
        }
        let naive_spans_us = start_naive.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

        let start_cached = std::time::Instant::now();
        for _ in 0..PASSES {
            let cached = picks.published_spans();
            std::hint::black_box(&cached);
        }
        let cached_spans_us = start_cached.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

        let start_take_put = std::time::Instant::now();
        for _ in 0..PASSES {
            for slot in 0..UNCHANGED_UPDATES as u32 {
                let copy_idx = (slot as usize) % COPIES;
                let slot_in_copy = u64::from(slot / COPIES as u32);
                let from = slot_in_copy * 256;
                let to = from + 1024;
                let watch_base = (copy_idx as u64) * 0x1_0000;
                let took = picks.take(slot);
                std::hint::black_box(&took);
                picks.put(
                    slot,
                    Picked {
                        copy: Some((copies[copy_idx].clone(), from, to)),
                        watch: (watch_base, watch_base + 0x1_0000),
                        entry: Some(slot),
                    },
                );
            }
        }
        let take_put_us = start_take_put.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

        let before_snap = picks.published_spans();
        let start_update_noop = std::time::Instant::now();
        for _ in 0..PASSES {
            for slot in 0..UNCHANGED_UPDATES as u32 {
                let copy_idx = (slot as usize) % COPIES;
                let slot_in_copy = u64::from(slot / COPIES as u32);
                let from = slot_in_copy * 256;
                let to = from + 1024;
                let watch_base = (copy_idx as u64) * 0x1_0000;
                picks.update(
                    slot,
                    Some(Picked {
                        copy: Some((copies[copy_idx].clone(), from, to)),
                        watch: (watch_base, watch_base + 0x1_0000),
                        entry: Some(slot),
                    }),
                );
            }
        }
        let update_noop_us = start_update_noop.elapsed().as_secs_f64() * 1e6 / PASSES as f64;
        assert!(Arc::ptr_eq(&before_snap, &picks.published_spans()));

        println!(
            "bench_published_spans_vs_rebuild (80k slots, 6.4k copies, {PASSES} passes): naive_spans={naive_spans_us:.2} us/pass, cached_spans={cached_spans_us:.2} us/pass, take_put_1k={take_put_us:.2} us/pass, update_noop_1k={update_noop_us:.2} us/pass"
        );
    }
}

#[cfg(test)]
mod table_word_tests {
    use super::{
        PACKED_SHIFT_MASK, PACKED_SLOT_MASK, has_packed_shift, needs_stripped_copy, pack_shift_into_word,
        strip_table_word_shift, strip_table_words_shifts, table_word_slot,
    };

    #[test]
    fn pack_table_word_packs_raw_shifts_and_preserves_heap_words() {
        let slot = 0x000A_BCDE;

        // Raw buffer view shifts {0, 4, 8, 12} pack into bits 28..29.
        assert_eq!(pack_shift_into_word(slot, 0), slot);
        assert_eq!(pack_shift_into_word(slot, 4), slot | (1 << 28));
        assert_eq!(pack_shift_into_word(slot, 8), slot | (2 << 28));
        assert_eq!(pack_shift_into_word(slot, 12), slot | (3 << 28));

        for shift in [0u32, 4, 8, 12] {
            let packed = pack_shift_into_word(slot, shift);
            assert_eq!(packed & cmac_shader::emit::BYTES_IN_HEAP, 0);
            assert_eq!(packed & (1 << 30), 0);
            assert_eq!(table_word_slot(packed), slot);
            assert_eq!(((packed & PACKED_SHIFT_MASK) >> 28) << 2, shift);
            // Idempotent when re-packed with the same shift.
            assert_eq!(pack_shift_into_word(packed, shift), packed);
        }

        // Never pack RTAS SHIFT_STRUCTURE (0x80), shifts > 12, or unaligned shifts.
        for shift in [1u32, 2, 3, 5, 6, 7, 9, 10, 11, 13, 16, 20, cmac_shader::emit::SHIFT_STRUCTURE, 255, 260] {
            let packed = pack_shift_into_word(slot, shift);
            assert_eq!(packed, slot, "unexpected shift bits packed for shift {shift}");
            assert_eq!(packed & PACKED_SHIFT_MASK, 0);
            assert_eq!(table_word_slot(packed), slot);
        }

        // BYTES_IN_HEAP / CONSTANTS_IN_HEAP words must NEVER be altered, even when bits 28..29 are set in units.
        let heap_word = cmac_shader::emit::BYTES_IN_HEAP | 0x3234_5678;
        assert_eq!(pack_shift_into_word(heap_word, 0), heap_word);
        assert_eq!(pack_shift_into_word(heap_word, 4), heap_word);
        assert_eq!(pack_shift_into_word(heap_word, 8), heap_word);
        assert_eq!(pack_shift_into_word(heap_word, 12), heap_word);
        assert_eq!(strip_table_word_shift(heap_word), heap_word);

        // Replacement-shader stripping clears bits 28..29 on slots only, leaving BYTES_IN_HEAP intact.
        let mut table = vec![
            pack_shift_into_word(123, 0),
            pack_shift_into_word(456, 4),
            pack_shift_into_word(789, 8),
            pack_shift_into_word(999_999, 12),
            heap_word,
        ];
        assert!(has_packed_shift(&table));
        strip_table_words_shifts(&mut table);
        assert!(!has_packed_shift(&table));
        assert_eq!(table, vec![123, 456, 789, 999_999, heap_word]);
        assert_eq!(table[3] & PACKED_SLOT_MASK, 999_999);

        // A table containing only shift-0 slots and BYTES_IN_HEAP words reports no packed shifts.
        assert!(!has_packed_shift(&[0, 123, 999_999, heap_word]));
    }

    /// What a stage of the translator made with packed shifts does with a word.
    fn vodka_reads(word: u32) -> (u32, u32) {
        const TABLE_SLOT_MASK: u32 = 0x0fff_ffff;
        (word & TABLE_SLOT_MASK, ((word >> crate::vodka077::SHIFT_PACK_SHIFT) & 3) << 2)
    }

    // 2026-12-18. The words this feed makes are the words the feed makes for a stage with
    // packed shifts: `word | ((shift >> 2) & 3) << SHIFT_PACK_SHIFT` where the word has no
    // `BYTES_IN_HEAP`, and the word as it is where it has.
    #[test]
    fn the_shift_is_packed_as_vodkas_packed_stages_read_it() {
        let slot = 0x000A_BCDE;
        for shift in [0u32, 4, 8, 12] {
            let word = pack_shift_into_word(slot, shift);
            assert_eq!(word, slot | (((shift >> 2) & 3) << crate::vodka077::SHIFT_PACK_SHIFT));
            assert_eq!(vodka_reads(word), (slot, shift));
            // (This tree's own translator: `(entry >> 26) & 12`.)
            assert_eq!((word >> 26) & 12, shift);
        }
        assert_eq!(PACKED_SHIFT_MASK, 3 << crate::vodka077::SHIFT_PACK_SHIFT);
        // A shift that is none of the three is not packed there either.
        assert_eq!(vodka_reads(pack_shift_into_word(slot, cmac_shader::emit::SHIFT_STRUCTURE)), (slot, 0));
        // A word that names bytes of the heap view keeps every bit: its low 28 are the bytes' place.
        let heap_word = cmac_shader::emit::BYTES_IN_HEAP | 0x3234_5678;
        assert_eq!(pack_shift_into_word(heap_word, 8), heap_word);
    }

    // 2026-12-18. The own-copy rule, the other way round: there a stage with packed shifts never
    // reads the title's standing words (they have no shifts); here the standing words have them,
    // and it is the stage that takes plain words that never reads them where one is set.
    #[test]
    fn a_stage_that_takes_plain_words_reads_a_copy_without_the_shifts() {
        let heap_word = cmac_shader::emit::BYTES_IN_HEAP | 0x3234_5678;
        let standing = vec![pack_shift_into_word(123, 0), pack_shift_into_word(456, 8), heap_word];
        // A stage that reads the shifts reads the table's words.
        assert!(!needs_stripped_copy(false, &standing));
        // One that takes plain words does not, and its copy has every slot and no shift.
        assert!(needs_stripped_copy(true, &standing));
        let mut own = standing.clone();
        strip_table_words_shifts(&mut own);
        assert_eq!(own, vec![123, 456, heap_word]);
        assert!(!needs_stripped_copy(true, &own));
        // The table's words stay as they were for the stages that read the shifts.
        assert_eq!(vodka_reads(standing[1]), (456, 8));
        // With no shift in the table there is nothing to clear: it reads the table's words.
        assert!(!needs_stripped_copy(true, &[0, 123, 999_999, heap_word]));
    }

    // 2026-12-18. Where a promoted sampler table starts in the host sampler heap.
    #[test]
    fn a_promoted_sampler_table_starts_at_the_titles_entry_and_stays_inside_the_heap() {
        use super::sampler_table_start;
        // Sampler `first` of the title's table, whose slots are the host heap's own.
        assert_eq!(sampler_table_start(100, 3, 4, 2048), 103);
        // No table: the bound heap from `first` on.
        assert_eq!(sampler_table_start(0, 3, 4, 2048), 3);
        // The last place at which all of the table is inside, and no further.
        assert_eq!(sampler_table_start(2040, 4, 4, 2048), 2044);
        assert_eq!(sampler_table_start(2040, 5, 4, 2048), 2044);
        assert_eq!(sampler_table_start(u32::MAX, 5, 4, 2048), 2044);
        // A heap smaller than the table: its first slot.
        assert_eq!(sampler_table_start(1, 1, 8, 4), 0);
        assert_eq!(sampler_table_start(0, 0, 1, 0), 0);
    }
}

#[cfg(any(test, feature = "diagnostics"))]
fn dropped_root_heading(groups: Option<[u32; 3]>) -> String {
    groups.map_or_else(
        || "  its roots (indirect):".to_owned(),
        |[x, y, z]| format!("  its roots ({x}x{y}x{z}):"),
    )
}

#[test]
fn indirect_root_heading_does_not_invent_a_grid() {
    assert_eq!(dropped_root_heading(None), "  its roots (indirect):");
    assert_eq!(
        dropped_root_heading(Some([2, 0, 1])),
        "  its roots (2x0x1):"
    );
}

#[cfg(all(test, feature = "diagnostics"))]
#[test]
#[ignore = "set CMAC_CAPTURE to a fresh directory and CMAC_CAPTURE_FRAMES=1; run in isolation"]
fn indirect_compute_drop_records_the_list_and_its_roots() {
    let folder = crate::capture::folder().expect("set CMAC_CAPTURE");
    let path = folder.join("frame-1-ops.txt");
    assert!(!path.exists(), "use a fresh capture directory");
    let list = crate::host::host()
        .expect("D3D12 device")
        .new_list()
        .unwrap();
    let mut state = State::default();
    state.compute = vec![Root::Table(0x1234), Root::Constants(vec![0xbeef])];
    // No pipeline set: neither command can run. Only dispatch uses compute roots.
    assert!(state.execute_indirect(&list, (0, 16, 1), 0, None) == Prepare::Dropped);
    assert!(state.execute_indirect(&list, (2, 12, 1), 0, None) == Prepare::Dropped);
    let capture = std::fs::read_to_string(path).unwrap();
    let roots: Vec<_> = capture
        .lines()
        .filter(|line| line.contains("its roots"))
        .collect();
    assert_eq!(roots.len(), 1, "{capture}");
    assert!(roots[0].contains("its roots (indirect): 0=table 0x1234 1=constants [beef]"));
    assert!(
        roots[0].contains(&format!("{:#x}", &list as *const _ as usize)),
        "{capture}"
    );
}

/// The source's tests of the bucket index, on [`Picks`] made with the index on whatever
/// `CMAC_WATCH_BUCKETS` says, and the same queries through the linear scan (the index off) for the same
/// slots.
#[cfg(test)]
mod watch_bucket_tests {
    use super::*;

    fn bucketed(on: bool) -> Picks<u32> {
        Picks { bucketed: on, ..Picks::default() }
    }

    #[test]
    fn picks_slots_meeting_matches_linear_reference() {
        let mut picks = bucketed(true);
        let mut linear = bucketed(false);
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || -> u64 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        // Insert 600 slots across small, cross-bucket, and >4 MiB large watched ranges.
        for slot in 0..600u32 {
            let base = (next() % 64) << 19; // spans 0..32 MiB
            let len = match slot % 10 {
                0 => (5 + (next() % 8)) << 20, // large > 4 MiB
                1 => (1 + (next() % 4)) << 20, // multi-bucket <= 4 MiB
                _ => 64 + (next() % (1 << 19)), // small
            };
            picks.put(slot, Picked { copy: None, watch: (base, base + len), entry: None });
            linear.put(slot, Picked { copy: None, watch: (base, base + len), entry: None });
        }
        assert!(linear.by_bucket.is_empty() && linear.large_watches.is_empty(), "no index with the switch off");
        // Remove 150 slots to test unindexing.
        for slot in (0..600u32).step_by(4) {
            picks.take(slot);
            linear.take(slot);
        }
        // 200 randomized multi-range change queries compared against linear reference.
        for _ in 0..200 {
            let n_changes = 1 + (next() % 8) as usize;
            let mut raw = Vec::with_capacity(n_changes);
            for _ in 0..n_changes {
                let s = (next() % 64) << 19;
                let l = 1 + (next() % (6 << 20));
                raw.push((s, s + l));
            }
            let changes = joined(raw);
            let mut got = Vec::new();
            picks.slots_meeting(&changes, &mut got);
            got.sort_unstable();
            let mut expected = Vec::new();
            for (watch, at) in &picks.by_watch {
                if meets(&changes, *watch) {
                    expected.extend(at.iter().copied());
                }
            }
            expected.sort_unstable();
            // Assert exact multiplicity (no dedup) so every matching watch is
            // proven to be emitted once, matching the linear scan and `why[2]`.
            assert_eq!(got, expected);
            let mut off = Vec::new();
            linear.slots_meeting(&changes, &mut off);
            off.sort_unstable();
            assert_eq!(off, expected, "the switch off finds the same slots");
        }
    }

    #[test]
    fn slots_meeting_dedups_multi_bucket_watch_across_multiple_changes() {
        let mut picks = bucketed(true);
        // A 4 MiB watched range starting halfway into bucket 0 spans 5 buckets
        // (buckets 0..=4) while staying <= WATCH_LARGE.
        let watch = (512 << 10, (512 << 10) + WATCH_LARGE);
        for slot in 0..64u32 {
            picks.put(slot, Picked { copy: None, watch, entry: None });
        }
        // Five disjoint change intervals, one inside each spanned bucket.
        let changes = joined(vec![
            (600 << 10, 700 << 10),
            ((1 << 20) + 100, (1 << 20) + 200),
            ((2 << 20) + 100, (2 << 20) + 200),
            ((3 << 20) + 100, (3 << 20) + 200),
            ((4 << 20) + 100, (4 << 20) + 200),
        ]);
        let mut got = Vec::new();
        picks.slots_meeting(&changes, &mut got);
        assert_eq!(got.len(), 64, "multi-bucket watch must be emitted once, not once per hit bucket/change");
        let cap_after_first = picks.seen_watches.capacity();
        assert!(cap_after_first > 0);
        // Subsequent pass reuses `seen_watches` without growing/allocating anew.
        got.clear();
        picks.slots_meeting(&changes, &mut got);
        assert_eq!(got.len(), 64);
        assert_eq!(picks.seen_watches.capacity(), cap_after_first);
    }
}

// Ray Reconstruction's camera hook (2026-12-22): what it will read of the
// buffer the pass's table names.
#[cfg(test)]
mod rr_hook_tests {
    use super::*;

    #[test]
    fn the_cameras_constants_are_read_whole_or_not_at_all() {
        let want = (crate::rr::VIEW_WORDS * 4) as u64;
        assert_eq!(want, 480);
        for size in [480, 512, 4096] {
            assert_eq!(State::buffer_holding(&View::Constant(0x1000, size), 0, want), Some(0x1000));
        }
        // Too short: nothing is read, so nothing is noted, and the camera of
        // an earlier frame goes stale (`crate::rr`).
        for size in [0, 4, 204, 479] {
            assert_eq!(State::buffer_holding(&View::Constant(0x1000, size), 0, want), None, "{size} bytes");
        }
        assert_eq!(State::buffer_holding(&View::Constant(0x1000, 480), 4, want), None);
        assert_eq!(State::buffer_holding(&View::Constant(0x1000, 484), 4, want), Some(0x1000));
        assert_eq!(State::buffer_holding(&View::Constant(0x1000, u32::MAX), u64::MAX, want), None, "no wrap");
        // A placed buffer: its size in the resource's words 4 and 5, where it
        // is in the record's 10 and 11. A placed texture is no buffer.
        let mut resource = [0u32; 14];
        (resource[0], resource[4]) = (1, 480);
        let mut desc = [0u32; 16];
        (desc[10], desc[11]) = (0x2000, 1);
        assert_eq!(State::buffer_holding(&View::Placed(false, resource, desc), 0, want), Some(0x1_0000_2000));
        resource[4] = 479;
        assert_eq!(State::buffer_holding(&View::Placed(false, resource, desc), 0, want), None);
        (resource[0], resource[4]) = (3, 4096);
        assert_eq!(State::buffer_holding(&View::Placed(false, resource, desc), 0, want), None);
    }

    #[test]
    fn the_hooks_read_the_places_vodka_reads() {
        assert_eq!((crate::rr::VIEW_AT, crate::rr::VIEW_WORDS), ((1, 152), 120));
        assert_eq!(crate::rr::HIT_AT, (1, 56));
        // In records of 32 bytes: the 20th and the 8th of the table.
        assert_eq!((crate::rr::VIEW_AT.1 * 4 / 32, crate::rr::HIT_AT.1 * 4 / 32), (19, 7));
    }
}
