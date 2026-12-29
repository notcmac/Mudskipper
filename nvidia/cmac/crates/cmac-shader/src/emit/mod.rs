//! DXIL emission (decision 0003, step 3): a console vertex, pixel, compute
//! or mesh shader as a PC DXIL container (SM 6.6) that host D3D12 accepts.
//! Compute shaders keep the console's thread-group size; one that depends
//! on the lane layout (cross-lane operations) declares the console's wave
//! size (`WaveSize`), so the host device must support it.
//!
//! What the host binds for a translated shader ([`HostShader`]):
//!
//! * **User data** at `b0, space 0` (32-bit root constants or a constant
//!   buffer, per stage): dword `index` holds a root parameter's value, as
//!   [`UserData`] lists. A root-constant dword is the constant. A view
//!   table (CBV/SRV/UAV) is the byte offset of its list in
//!   `t<`[`SLOT_TABLES`]`>` times 8 (below); a sampler table is the byte
//!   offset of its first descriptor in its heap, the descriptor index times
//!   16 (the console's descriptor size). The code adds offsets in the
//!   console's units (32 bytes a view descriptor, 16 a sampler). The heap
//!   bases of dynamic resources are 0 and not listed.
//! * **Descriptors** through SM 6.6 `ResourceDescriptorHeap[]` and
//!   `SamplerDescriptorHeap[]`. The root signature needs
//!   `CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED` and `SAMPLER_HEAP_DIRECTLY_INDEXED`.
//!   - A view descriptor loaded through a root parameter of type `Table` is
//!     the view at the heap slot the host wrote in dword (address / 32) of
//!     the raw buffer `t<`[`SLOT_TABLES`]`>` in [`ROOT_CBV_SPACE`] (listed
//!     in [`HostShader::root_srvs`]): the stage's lists of host view slots,
//!     one per view table.
//!   - A table's constant view is no descriptor of its own: the dword of
//!     its list says where its constants lie, in the raw view of the title
//!     memory the card reads in place ([`heap_view_slot`], by offset:
//!     [`CONSTANTS_IN_HEAP`]) or at the start of a raw view the host made
//!     for them, and the scalar loads of the console code read raw bytes
//!     there.
//!   - A sampler descriptor through a table, and any descriptor through the
//!     heap itself (root types `ResourceHeap`, `SamplerHeap`: an index the
//!     program computes), is at the index the console address gives: the
//!     host heaps keep the title's order for the title's own slots. A
//!     computed view index is clamped to [`view_title_limit`], the null
//!     slot that ends the title's slots in the host heap.
//! * **Immediate samplers** as static samplers `s<n>, space 0`, `n` the
//!   position in [`HostShader::samplers`] (the console sampler words) and
//!   [`HostShader::static_samplers`] (the same decoded into a D3D12 static
//!   sampler description). Comparison sampling: an
//!   immediate sampler it uses has a comparison filter there (bit 0x80);
//!   a heap sampler it uses must be a comparison sampler on the host.
//! * **Root CBVs and root SRVs** (raw buffers) as root descriptors
//!   `b<i>` / `t<i>` in [`ROOT_CBV_SPACE`], `i` the title's root parameter
//!   index ([`HostShader::root_cbvs`], [`HostShader::root_srvs`]); the
//!   address the title sets is the buffer's.
//! * **Vertex fetch**. The title's mesh and
//!   vertex programs fetch vertices themselves with typed-format loads
//!   (`tbuffer_load_format_*`): the format (8_8_8_8 unorm, 16_16 snorm,
//!   2_10_10_10 unorm, 8_8_8_8 and 16_16_16_16 uint...) is in the
//!   instruction, so the translation reads raw bytes and converts them
//!   itself. Their descriptors are built around a root SRV (stride 1, no
//!   record limit): the host binds the root SRV `t<slot>` above with the
//!   address the title sets, nothing more. The vertex index, the stride
//!   and the attribute offset are the shader's own arithmetic on data in
//!   that buffer (per-stream headers), not descriptor fields.
//! * **Buffer views in the heap** are declared by how the shader reads
//!   them: raw (ByteAddressBuffer) for dword loads and stores, atomics and
//!   typed-format loads without an index; structured with the used-resource
//!   entry's stride when indexed; typed with four 32-bit float channels for
//!   `buffer_load_format_*` and `buffer_store_format_*`. The host's view at
//!   that index must be of that kind and start at the console descriptor's
//!   base address (raw: `R32_TYPELESS` with the raw flag), whatever kind the
//!   title's view description says. Typed-format loads from heap
//!   descriptors (1,024 world compute programs, ray-tracing material
//!   resolves) read raw views this way.
//!
//! * **Texture atomics** use a scalar integer UAV. The host binds R32_UINT
//!   for 32-bit operations and R32G32_UINT for 64-bit operations. The latter
//!   require SM 6.6 atomic support on typed and descriptor-heap resources.
//!
//! Entry points: [`translate`] (container bytes as the title passes them
//! at pipeline creation → [`HostShader`]), [`emit`] (the same with the
//! earlier stages already run). The root constants of each stage must
//! cover [`HostShader::user_data_dwords`]. Stability: these types and the
//! binding scheme are what pipeline creation builds on; changes are
//! announced.
//! * **Signatures** as the console container has them (same semantics,
//!   registers and masks), so the input layout and stage linking are the
//!   title's; pixel outputs are plain 32-bit values.
//! * **Mesh shaders** ([`HwStage::Ms`], `ms_6_6`): user data and
//!   descriptors as above (the root constants visible to the mesh stage);
//!   the pipeline is a mesh pipeline (pipeline-state stream, no input
//!   layout) with the title's pixel shader. The thread group is the
//!   console's in lanes (`[numthreads]` in the DXIL), the vertex and
//!   primitive maxima its own, triangles only, no wave size required. The
//!   console numbers groups in x only: the draw path passes the title's
//!   count as `DispatchMesh(x, 1, 1)`. Per-primitive outputs (`PSG1`) are
//!   the console's, without `SV_PrimitiveID` and `SV_CullPrimitive` (the
//!   console never exports them).
//! * **Rectangle lists** ([`rect_list_gs`], `gs_6_6`): the console draws a
//!   rectangle from three vertices; the host has no such topology. A
//!   pipeline the title makes for rectangles (topology type 19) gets a
//!   geometry shader of ours between the translated vertex and pixel
//!   shaders and draws triangle lists with the title's own vertex counts.
//!   It binds nothing.

mod alike;
mod bitcode;
/// Typed buffer accesses run on the host GPU (normalized codes, d16 data).
#[cfg(test)]
mod buffer_tests;
// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927: its tests of the wave-wide retry by
// thread-group size, for `CMAC_WIDEN_SEEDED` ([`widen_seeded_on`]; 2026-12-10).
/// The wave-wide retry of SCC joined behind a per-lane skip, by thread-group size.
#[cfg(test)]
mod widen_tests;
pub(crate) mod by_hash;
// (`shadow_atlas_packed` and its setter: the shadow atlas' layout, from vodka efcd2ae, 2026-12-10.)
pub use by_hash::{code_key, rules_for, set_shadow_atlas_packed, shadow_atlas_packed};
// cmac-key:sibling-begin
pub use by_hash::{RR_RAW, RrRaw, rr_raw, rr_raw as rr_raw_for};
pub use by_hash::{local_wave_body, set_local_wave_body, with_local_wave_body};
pub use by_hash::{set_wide_tiles, wide_tiles, with_wide_tiles};
pub use by_hash::{FULL_RES, full_res_reflections, set_full_res_reflections, with_full_res_reflections};
// cmac-key:sibling-end
pub mod sites;
mod container;
mod counted;
// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, after GIMZZY v3.0.0: the console's
// 16-bit float results narrowed by a shorter sequence that gives the same bits
// (`CMAC_F16_NATIVE`) (2026-12-10).
mod f16native;
pub use f16native::{
    F16Native, f16_native, f16_native_live, f16_native_setting,
    program_lines as f16_native_programs, summary as f16_native_summary,
};
#[cfg(any(feature = "host", all(test, windows)))]
pub mod host;
mod lower;
mod made;
// (2026-12-11: vodka's `meshexact`, `CMAC_MESH_EXACT` (b766927, after GIMZZY v3.0.0), is not
// here: upstream LarpCity #5460's mesh count plan in `lower.rs` (`find_mesh_alloc`,
// `emit_mesh_alloc`) tells the host a mesh program's own counts the same way, always on.)
mod own_bits;
// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1/c8f4ca2, after Darner (TrustNo1): the
// screen effects a translation leaves out at the settings' request (2026-12-10).
mod postfx;
pub use postfx::{Strips, postfx_strips_for, with_postfx_strips};
mod rect;
mod sampler;
mod shader;
#[cfg(all(test, windows))]
// LarpCity #3387's tests (Xyzstk, 55f2ee00e; 2026-12-12).
mod tail_tests;
mod threading;
pub mod validator;
mod wave;
// cmac-key:sibling-begin
// 2026-12-22. An AMD card's second try with 32-lane forms (`CMAC_WAVE32_RETRY`), ported from
// upstream LarpCity's AMD release (larp-amd, GPL-3.0-or-later) as vodka 0.7.7 carries it.
mod wave32_retry;
pub use wave32_retry::{
    SWITCH as WAVE32_RETRY_SWITCH, Wave32Retry, Wave32RetryCounts, armed as wave32_retry_armed, counts as wave32_retry_counts,
    key as wave32_retry_key, set_note as set_wave32_retry_note,
};
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin keys
// 2026-12-26 (the AMD speed plan's registry step 0): the translator lanes' modules and their
// `CMAC_AMD_*` switch (an AMD host only); in no key while they change no translation.
pub mod amd_speed;
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin lds-trim
// 2026-12-23 (the learning plan's C2, `CMAC_LDS_AUTO_TRIM`): the automatic group-memory trim's
// note and counts, for the host's black box.
pub use bitcode::opt::lds_trim::{
    Kept as LdsTrimKept, LdsTrimCounts, LdsTrimNote, Trim as LdsTrim, counts as lds_trim_counts, set_note as set_lds_trim_note,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// 2026-12-23 (the learning plan's B1, `CMAC_TUNE`): per-program AMD knobs, applied only inside
// a tuned scope bound to one program; a new-work source of its own (`new_work_sources`).
// (Wave 3: `pub(crate)` for `resource::track`'s sampler-waterfall knob point.)
#[path = "new_work/tune.rs"]
pub(crate) mod tune;
pub use tune::{
    AmdKnobs, Applied as TuneApplied, DeclaredWave, Hoist as TuneHoist, KIND_OPT_SET as TUNE_KIND_OPT_SET, Knob as TuneKnob,
    MAX_LDS_FLOOR_DWORDS, OPT_SETS as TUNE_OPT_SETS, OptSet as TuneOptSet, PassKnobs, Place as TunePlace,
    RESERVED_BITS as TUNE_RESERVED_BITS, RawWidth as TuneRawWidth, Refusal as TuneRefusal, SplitJoins, TuneCounts, TuneNote,
    TuneOutcome, TuneRefused, Tuned, counts as tune_counts, rules_for_amd_tuned, set_note as set_tune_note, translate_amd_tuned,
    FirstLaneNote as TuneFirstLaneNote, first_lane_note as tune_first_lane_note,
    HOIST_VIEWS_BIT as TUNE_HOIST_VIEWS_BIT, ViewReadNote as TuneViewReadNote, view_read_note as tune_view_read_note,
    AtomicMergeNote as TuneAtomicMergeNote, MERGE_ATOMICS_BIT as TUNE_MERGE_ATOMICS_BIT, atomic_merge_note as tune_atomic_merge_note,
    // (2026-12-28, to-do 11: the part knobs)
    ExitForm as TuneExitForm, GuardForm as TuneGuardForm, HalfForm as TuneHalfForm, KIND_PART as TUNE_KIND_PART,
    OVERHAUL_LOOP_CAPS as TUNE_OVERHAUL_LOOP_CAPS, OVERHAUL_SCALAR_WRAP as TUNE_OVERHAUL_SCALAR_WRAP,
    OVERHAUL_SHARED_BOUNDS as TUNE_OVERHAUL_SHARED_BOUNDS, PART_FLAG_BIT as TUNE_PART_FLAG_BIT, PartKnobs as TunePartKnobs,
    UniformReads as TuneUniformReads,
};
// (2026-12-23, the learning plan's §6c: the rewrite rules of the search, their laboratory and
// cost estimate; applied only inside a rewrite scope bound to one program, `bitcode::opt::rules`.)
pub use bitcode::opt::rules::{
    Chain as RewriteChain, ChainError as RewriteChainError, ChainOutcome as RewriteOutcome, RULESET as REWRITE_RULESET,
    Refusal as RewriteRefusal, RewriteCounts, RewriteNote, RewriteRefused, Rewritten, Rule as RewriteRule, counts as rewrite_counts,
    lab as rewrite_lab, rewrite_score, rules_for_amd_rewritten, search_cost as rewrite_cost, set_note as set_rewrite_note, translate_amd_rewritten,
    translate_amd_searched,
    with_chain as with_rewrite_chain,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin vote-fold
// 2026-12-23 (lighting fix #4, `CMAC_VOTE_FOLD`): an AMD host's wave votes on conditions `alike`
// proves the same in every lane, lowered as the condition itself (`emit/new_work/vote_fold.rs`).
#[path = "new_work/vote_fold.rs"]
pub(crate) mod vote_fold;
pub use vote_fold::{
    SWITCH as VOTE_FOLD_SWITCH, Switch as VoteFoldSwitch, VoteFoldCounts, VoteFoldNote, armed as vote_fold_armed,
    counts as vote_fold_counts, key as vote_fold_key, parse as parse_vote_fold, set_note as set_vote_fold_note,
    switch as vote_fold_switch,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin mesh-one-site
// 2026-12-25 (the cut plan's G-K3, `CMAC_AMD_MESH_ONE_SITE`): one `emitIndices` site and one store
// site per mesh output, on an AMD card (`emit/new_work/mesh_one_site.rs`, a child of `bitcode::opt`).
pub use bitcode::opt::mesh_one_site::{
    DEFAULT_VGPRS as MESH_ONE_SITE_DEFAULT_VGPRS, MeshOneSiteCounts, MeshOneSiteNote, Merged as MeshOneSiteMerged,
    Outcome as MeshOneSiteOutcome, SWITCH as MESH_ONE_SITE_SWITCH, Switch as MeshOneSiteSwitch,
    VGPRS_SWITCH as MESH_ONE_SITE_VGPRS_SWITCH, armed as mesh_one_site_armed, counts as mesh_one_site_counts,
    parse as parse_mesh_one_site, set_note as set_mesh_one_site_note, switch as mesh_one_site_switch,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// 2026-12-25 (the cut plan's P11-K6, `CMAC_AMD_SCALAR_READS`): an AMD host's scalar buffer loads
// at addresses `alike` proves the same in every lane, read through the first lane, by program
// (`emit/new_work/scalar_reads.rs`).
#[path = "new_work/scalar_reads.rs"]
pub(crate) mod scalar_reads;
pub use scalar_reads::{
    SWITCH as SCALAR_READS_SWITCH, ScalarReadCounts, ScalarReadNote, ScalarReadTotals, Switch as ScalarReadsSwitch,
    armed as scalar_reads_armed, parse as parse_scalar_reads, programs as scalar_reads_programs,
    set_note as set_scalar_reads_note, switch as scalar_reads_switch, totals as scalar_reads_totals,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// 2026-12-25 (the cut plan's X7, `CMAC_AMD_GUARD_SELECTS`): an AMD host's guarded-write selects
// by program, the clean-up's GUARDS / SELECTS / INT_RANGE and same-guard if-regions
// (`emit/new_work/guard_sel.rs`).
pub use bitcode::opt::guard_sel::{
    GuardSelNote, GuardSelTotals, IfCounts as GuardSelCounts, SWITCH as GUARD_SELECTS_SWITCH, Switch as GuardSelSwitch,
    armed as guard_sel_armed, form_text as guard_sel_form_text, from_default as guard_sel_from_default,
    parse as parse_guard_sel, programs as guard_sel_programs,
    set_note as set_guard_sel_note, switch as guard_sel_switch, totals as guard_sel_totals,
    // (2026-12-28, round 1 lane guard: `CMAC_AMD_XR1_GUARD_WIDE` and `CMAC_AMD_XR1_MED3_TRIM`.)
    MED3_SWITCH as XR1_MED3_TRIM_SWITCH, Med3Counts as Xr1Med3Counts, Med3Note as Xr1Med3Note,
    Med3Totals as Xr1Med3Totals, WIDE as XR1_GUARD_WIDE, WIDE_SWITCH as XR1_GUARD_WIDE_SWITCH,
    med3_programs as xr1_med3_programs, med3_totals as xr1_med3_totals, med3_trim_armed as xr1_med3_trim_armed,
    med3_trim_asked as xr1_med3_trim_asked, set_med3_note as set_xr1_med3_note, wide_armed as xr1_guard_wide_armed,
    wide_asked as xr1_guard_wide_asked,
    // (2026-12-29, round 2 item 3: `CMAC_AMD_XR2_GUARD`.)
    XR2_GUARD_LIST, XR2_SWITCH as XR2_GUARD_SWITCH, Xr2Guard, parse_xr2_guard, xr2_added as xr2_guard_added,
    xr2_guard, xr2_guard_armed,
};
// (2026-12-25, the cut plan's P11-K1, `CMAC_AMD_GATHER_HOIST`): an AMD host's loop-invariant
// arithmetic out of loops by program (`emit/new_work/gather_hoist.rs`).
pub use bitcode::opt::gather_hoist::{
    HoistCounts as GatherHoistCounts, HoistNote as GatherHoistNote, HoistTotals as GatherHoistTotals,
    SWITCH as GATHER_HOIST_SWITCH, Switch as GatherHoistSwitch, armed as gather_hoist_armed,
    parse as parse_gather_hoist, programs as gather_hoist_programs, set_note as set_gather_hoist_note,
    switch as gather_hoist_switch, totals as gather_hoist_totals,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// 2026-12-25 (the cut plan's P11-K9, `CMAC_AMD_ONE_EXIT`): an AMD host's divergent loops with
// one exit, their mask branches taken by the whole wave, by program (`emit/new_work/one_exit.rs`).
#[path = "new_work/one_exit.rs"]
pub(crate) mod one_exit;
pub use one_exit::{
    OneExitCounts, OneExitNote, Outcome as OneExitOutcome, SWITCH as ONE_EXIT_SWITCH, Switch as OneExitSwitch,
    armed as one_exit_armed, counts as one_exit_counts, form_text as one_exit_form_text, parse as parse_one_exit,
    programs as one_exit_programs, set_note as set_one_exit_note, switch as one_exit_switch,
    from_default as one_exit_from_default, AMD_DEFAULT as ONE_EXIT_AMD_DEFAULT,
};
// 2026-12-28 (the translator plan's phase 3b, `CMAC_AMD_XR3B_WAVE`): an AMD host's console wave
// of 32 declared for an undeclared compute program, by program (`emit/new_work/console_wave.rs`).
#[path = "new_work/console_wave.rs"]
pub(crate) mod console_wave;
pub use console_wave::{
    ConsoleWaveCounts, ConsoleWaveNote, Kept as ConsoleWaveKept, SWITCH as XR3B_WAVE_SWITCH, Switch as ConsoleWaveSwitch,
    armed as console_wave_armed, counts as console_wave_counts, parse as parse_console_wave,
    programs as console_wave_programs, set_note as set_console_wave_note, switch as console_wave_switch,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// 2026-12-25 (the cut plan's X15, `CMAC_AMD_DEAD_LDS`): an AMD host's group memory that nothing
// reads dropped, by program (`emit/new_work/dead_lds.rs`).
pub use bitcode::opt::dead_lds::{
    DeadLdsNote, DeadLdsTotals, Kept as DeadLdsKept, SWITCH as DEAD_LDS_SWITCH, Strip as DeadLdsStrip, Switch as DeadLdsSwitch,
    armed as dead_lds_armed, parse as parse_dead_lds, set_note as set_dead_lds_note, switch as dead_lds_switch,
    totals as dead_lds_totals, from_default as dead_lds_from_default, AMD_DEFAULT as DEAD_LDS_AMD_DEFAULT,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin tune
// 2026-12-28 (order 66 row 7 "uniform-1", `CMAC_AMD_HELPER_OWN`): an AMD host's pixel helper
// selects over a value alike in every lane folded, by program (`emit/new_work/helper_own.rs`).
pub use bitcode::opt::helper_own::{
    HelperOwnCounts, HelperOwnNote, HelperOwnTotals, SWITCH as HELPER_OWN_SWITCH, Switch as HelperOwnSwitch,
    armed as helper_own_armed, parse as parse_helper_own, programs as helper_own_programs, set_note as set_helper_own_note,
    switch as helper_own_switch, totals as helper_own_totals,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin zero-sign
// 2026-12-25 (the cut plan's X3, `CMAC_AMD_ZERO_SIGN`): an AMD host's signed-zero fix-ups whose
// sign reaches no output, or whose operands cannot be -0, dropped by program
// (`emit/bitcode/opt/zero_sign.rs`).
pub use bitcode::opt::zero_sign::{
    AMD_DEFAULT as ZERO_SIGN_AMD_DEFAULT, SWITCH as ZERO_SIGN_SWITCH, Switch as ZeroSignSwitch, ZeroSignCounts, ZeroSignNote, ZeroSignTotals,
    armed as zero_sign_armed, parse as parse_zero_sign, programs as zero_sign_programs, set_note as set_zero_sign_note,
    switch as zero_sign_switch, totals as zero_sign_totals, from_default as zero_sign_from_default,
    parse_with_default as parse_zero_sign_with_default,
    // (2026-12-28, translator plan round 1, lane szero: the widened list and the tight form)
    FORM_SWITCH as ZERO_FORM_SWITCH, XR1_SWITCH as ZERO_SIGN_XR1_SWITCH, XR1_TOP as ZERO_SIGN_XR1_TOP,
    form_armed as zero_form_armed, form_switch as zero_form_switch, parse_form as parse_zero_form,
    parse_widen as parse_zero_sign_widen, widen_switch as zero_sign_widen_switch, widened as zero_sign_widened,
    // (2026-12-29, translator plan round 2 item 4: the list past the top 40)
    XR2_SWITCH as ZERO_SIGN_XR2_SWITCH, XR2_MORE as ZERO_SIGN_XR2_MORE, parse_xr2 as parse_zero_sign_xr2,
    xr2_switch as zero_sign_xr2_switch,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin half-alu
// 2026-12-25 (the cut plan's X2 step 2, `CMAC_AMD_HALF_ALU`): an AMD host's native 16-bit float
// add, subtract and multiply where the console rounds to nearest even, in the programs the
// switch names (`emit/new_work/half_alu.rs`; ported from larp-more-better v0.8.1, GPL-3.0).
#[path = "new_work/half_alu.rs"]
pub(crate) mod half_alu;
pub use half_alu::{
    AMD_DEFAULT as HALF_ALU_AMD_DEFAULT, HalfAluCounts, HalfAluNote, HalfAluSites, KEPT as HALF_ALU_KEPT, KINDS as HALF_ALU_KINDS, Refusal as HalfAluRefusal,
    SWITCH as HALF_ALU_SWITCH, Switch as HalfAluSwitch, armed as half_alu_armed, counts as half_alu_counts,
    host_native_16bit, parse as parse_half_alu, set_host_native_16bit, set_note as set_half_alu_note,
    state as half_alu_state, switch as half_alu_switch, from_default as half_alu_from_default,
    parse_with_default as parse_half_alu_with_default,
};
// 2026-12-25 (the cut plan's X2 value form, `CMAC_AMD_HALF_VALUE`): a part of the half-alu work
// (`emit/new_work/half_value.rs`).
pub use bitcode::opt::half_value::{
    HalfValueCounts, HalfValueNote, HalfValueTotals, SWITCH as HALF_VALUE_SWITCH, armed as half_value_armed,
    programs as half_value_programs, set_note as set_half_value_note, switch as half_value_switch,
    totals as half_value_totals,
};
// 2026-12-28 (the translator plan's round 1, lane f16, P2 and P3: `CMAC_AMD_XR1_F16_VALUE`,
// `CMAC_AMD_XR1_F16_RTZ`): shorter f16 narrowings, a part of the half-alu work
// (`emit/new_work/f16_xr1.rs`).
#[path = "new_work/f16_xr1.rs"]
pub(crate) mod f16_xr1;
pub use f16_xr1::{
    F16Xr1Counts, F16Xr1Note, F16Xr1Totals, Form as F16Xr1Form, RTZ_SWITCH as XR1_F16_RTZ_SWITCH,
    VALUE_SWITCH as XR1_F16_VALUE_SWITCH, armed as f16_xr1_armed, programs as f16_xr1_programs,
    set_note as set_f16_xr1_note, switch as f16_xr1_switch, totals as f16_xr1_totals,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin keys
// 2026-12-25 (the cut plan's X6, `CMAC_AMD_PROMOTE_CBVS`): an AMD host's table constant views read
// only at fixed offsets promoted to root views under the root cap, by program
// (`emit/lower/promote.rs`, its sibling lines). The switch's words for the host.
pub use lower::promote::{
    AMD_PROMOTE_DEFAULT, AMD_PROMOTE_SWITCH, AMD_ROOT_CAP, AmdPromoteNote, amd_promote_armed,
    amd_promote_from_default, amd_promote_parse, amd_promote_parse_with_default, amd_promote_switch,
    set_amd_promote_note,
};
// cmac-key:new-work-end
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-key:new-work-begin const-learn
// 2026-12-23 (the learning plan's C1, `CMAC_CONST_LEARN`): learned constants written into one
// program's specialised translation, run behind the host's guard (`emit/new_work/const_spec.rs`,
// a child of `bitcode`).
pub use bitcode::const_spec::{
    ConstCounts, ConstNote, ConstRefused, Known as ConstKnown, KnownField as ConstKnownField, MAX_FIELDS as CONST_MAX_FIELDS,
    Refusal as ConstRefusal, Specialized as ConstSpecialized, counts as const_counts, guard_word as const_guard_word,
    rules_for_const, set_note as set_const_note, translate_const, view_dword as const_view_dword,
};
// cmac-key:new-work-end
// cmac-key:sibling-end

use crate::dxbc::{Container, FourCC};
use crate::native::{HwStage, NativeProgram, RootType};
use crate::{ShaderError, io, ir, resource, structure};

pub use sampler::StaticSampler;
// cmac-key:added-begin
pub use sampler::cmp_sampler_fix;
// cmac-key:added-end
// (`amd_split_joins_enabled`: from larp-amd 9c7e942, for the shader cache's key, 2026-12-10.
// `heap_nonuniform_programs`, `set_host_rdna2`: from larp-amd 39da78c, 2026-12-10.
// `ps_keep_waterfall_enabled`, `set_ps_keep_waterfall_default`: from LarpCity #5437, 2de369b2,
// 2026-12-11.)
// From LarpCity (larpcity/larp, GPL-3.0-or-later) #5437 (2de369b2, Imontlaji): console pixel-shader waterfall loops kept on Windows AMD RDNA 1 (2026-12-11, round 5 upstream sync).
pub use lower::{
    amd_split_joins_enabled, bvh_fences_enabled, coherent_views_enabled, heap_first_lane_enabled, heap_nonuniform_programs, host_float_bits,
    host_nvidia, host_uses_wave32, ps_keep_waterfall_enabled, set_host_amd, set_host_max_wave, set_host_nvidia, set_host_rdna2,
    set_ps_keep_waterfall_default,
};
// cmac-key:sibling-begin
// (2026-12-23: split joins off by default on AMD cards of a known family before RDNA 4; only an
// AMD host runs it, so an NVIDIA card's keys stay v2.2.0's.)
pub use lower::{SplitJoinsWhy, amd_split_joins_for, amd_split_joins_resolved, set_host_amd_pre_rdna4};
// cmac-key:sibling-end
// (From vodka b766927: the host's wave size, for its optimiser's lane folds; 2026-12-10.)
pub use lower::host_max_wave;
// cmac-key:added-begin
// (2026-12-17: promoted bindings, `CMAC_PROMOTE_BINDINGS`; from vodka 0.7.2.)
pub use lower::promote::{
    PROMOTED_CBV_BASE, PROMOTED_SHAPE_RAW, PROMOTED_TABLE_SPACE, ROOT_SIGNATURE_DWORDS, USER_PROMOTED_ROWS, USER_PROMOTED_SHIFTS,
    promote_bindings_enabled, promote_bindings_switch, promote_rows_enabled, root_dwords_of, stage_root_cap, with_promotion,
    with_rows, with_table_views, promote_room_enabled, with_room, BUNDLE_MOST, PROMOTED_BUNDLED, promote_bundle_enabled, table_view_dwords, with_bundle,
    PROMOTED_SRV_BASE, PROMOTED_SRVS_MOST, promote_root_srvs_enabled, with_root_srvs, UNPROMOTED,
};

thread_local! {
    /// This thread's translations narrow to 16-bit floats by the host's conversion (or do
    /// not) whatever `CMAC_F16_HOST` says: the tests ([`with_half_host`]).
    static FORCED_HALF_HOST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// 2026-12-18. `CMAC_F16_HOST` (off unless set, and not `0`, `off`, `false` or `no`; a later
/// switch and a gate of them, `crate::LATER_GATES`, so translations made with it have keys
/// of their own): the console's 16-bit float results are narrowed by the host's one
/// operation `legacyF32ToF16` in place of the exact sequence of `CMAC_F16_NATIVE` (19 to 24
/// operations), and a half widened straight after its narrowing is the f32 it was narrowed
/// from (`bitcode::opt`). The half part of vodka's `FAST_FP` (skuza-oss/vodka,
/// GPL-3.0-or-later, 99b03b8, on for every card there) without its fast-maths flags, its
/// multiply-add, its max, min, median and sine. Not exact: the host rounds as it likes
/// whatever mode the program set, a NaN's payload is the host's, and a value that is not
/// narrowed between two operations keeps the bits a half would have lost.
pub fn half_host() -> bool {
    FORCED_HALF_HOST.get().unwrap_or_else(|| {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| crate::later_gate_on("CMAC_F16_HOST"))
    })
}

/// 2026-12-18. Runs `f` with this thread's translations narrowing to 16-bit floats by the
/// host's conversion (`on`) or not, whatever `CMAC_F16_HOST` says.
pub fn with_half_host<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED_HALF_HOST, Some(on), f)
}

/// 2026-12-18. What the translations' keys take in beside [`shader_opt`] while it names
/// `FAST_FP` or `FAST_MUL_LEGACY` (both off unless named): the form of the two as they are
/// since this date, vodka 0.7.7's strict set (`bitcode::Module::strict_fp_split`) and its
/// one compare for a legacy product with one factor that may not be finite
/// (`lower::Lower::legacy_mul`). A translation made with either bit before has another key,
/// and with neither named the keys are the ones they were.
pub fn fast_fp_key() -> Option<&'static str> {
    if shader_opt() & (FAST_FP | FAST_MUL_LEGACY) == 0 {
        return None;
    }
    Some(if class_cone_mul() {
        "fast floats 3: strict cone split, one-compare legacy product, class cone"
    } else {
        "fast floats 3: strict cone split, one-compare legacy product"
    })
}

/// 2026-12-18. `CMAC_CLASS_CONE_MUL` (on unless `0`, `off`, `false` or `no`; nothing without
/// `FAST_MUL_LEGACY`, which is off unless `CMAC_SHADER_OPT` names it): vodka's
/// `CLASS_CONE_MUL` (skuza-oss/vodka, GPL-3.0-or-later, as at v0.7.7; a bit of its
/// `LARP_SHADER_OPT`, 16384, which is another bit's here). In a program that tests a float
/// class the fast legacy product is taken where no class test, NaN test or strict output can
/// read it. Part of [`fast_fp_key`].
pub fn class_cone_mul() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("CMAC_CLASS_CONE_MUL") {
        Ok(value) => crate::later_value_on(Some(&value)),
        Err(_) => true,
    })
}
// cmac-key:added-end
pub use rect::rect_list_gs;
pub use shader::{
    BYTES_IN_HEAP, CONSTANTS_IN_HEAP, CONSTANTS_REACH, MEMORY_FAULTS, MEMORY_PAGES, ROOT_CBV_SPACE, SAMPLER_SPACE, SLOT_FAULTS, SLOT_MEMORY, SHIFT_STRUCTURE, SLOT_SHIFTS, SLOT_STRIDES,
    SLOT_STRIDES_COUNT, SLOT_TABLES, USER_DATA_SPACE, USER_GROUP_BASE, USER_MEMORY_BASE, USER_QUAD_MASK, USER_ZERO,
    USER_VIEW_ADDRESS, USER_VIEW_BIAS, VIEW_INTEGER, VIEW_SIGNED, VIEW_STRIDE_BITS, heap_view_slot, set_view_heap_limit, set_view_title_limit, view_heap_limit, view_title_limit,
};
pub use shader::{LOOP_REPORT_ENTRIES, loop_report_read, loop_report_slot};

/// The loop limit without an override: 2^20.
pub const DEFAULT_LOOP_LIMIT: u32 = lower::LOOP_LIMIT;

/// The iteration count after which a translated loop is left, per lane and
/// per entry into the loop: [`DEFAULT_LOOP_LIMIT`].
///
/// With the `diagnostics` feature, `CMAC_SHADER_LOOP_LIMIT` (decimal or
/// `0x` hex, at least 1) sets it instead. A loop that hits the limit in
/// every lane of a full-screen pass still runs for seconds (2^20 times a
/// 4K screen is about 10^13 iterations); a much lower limit shows whether
/// such loops are what makes a frame slow. The value is part of the
/// translation, so the shader cache must key on it (`cmac-gpu`'s does).
pub fn loop_limit() -> u32 {
    static LIMIT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        if cfg!(feature = "diagnostics") {
            parse_loop_limit(std::env::var("CMAC_SHADER_LOOP_LIMIT").ok().as_deref())
        } else {
            lower::LOOP_LIMIT
        }
    })
}

/// Whether a lane stopped by the iteration limit ([`loop_limit`]) says so:
/// with the `diagnostics` feature and `CMAC_LOOP_REPORT` set (not `0`),
/// the back edge that stops it stores the program's hash and the loop
/// header's console offset into the host's report buffer
/// ([`loop_report_slot`], `shader::Shader::report_loop`), and the host says
/// each loop once (`cmac-gpu`'s `loopreport`). So one run names every
/// program whose loop ends at the limit and not by its own test: a
/// translation that does not end (a value two host waves do not share), or
/// a count read from data the host has not got. The store changes the
/// translation, so the switch is part of the shader cache's key
/// ([`crate::SWITCHES`]); a pixel program with it writes a view, which the
/// card may run without early depth tests.
pub fn loop_report() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        cfg!(feature = "diagnostics") && loop_report_enabled(std::env::var_os("CMAC_LOOP_REPORT").as_deref())
    })
}

/// Whether this process runs under Wine (ntdll exports `wine_get_version`), as `cmac-gpu`'s
/// `host::on_wine` tells: the default of the translator switches measured on Windows only.
fn on_wine() -> bool {
    static WINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WINE.get_or_init(|| {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
            // SAFETY: plain lookups in ntdll, always loaded.
            unsafe {
                let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
                !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
            }
        }
        #[cfg(not(windows))]
        {
            false
        }
    })
}

/// Legacy products (`v_mul_legacy_f32` and its kin, 0 times anything is 0)
/// with their zero tests dropped where a factor is finite
/// (`CMAC_LEGACY_MUL=data`; off unless set: both factors tested, exact).
/// From Mudskipper's `MUD_LEGACY_MUL=data` (-1.46 ms a frame there), an
/// approximation: what the program reads is taken to be finite
/// (`bitcode::opt::legacy`). A zero may come out with the other sign. Part
/// of the shader cache's key ([`crate::SWITCHES`]).
pub fn legacy_mul_data() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_LEGACY_MUL_DATA.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_LEGACY_MUL").is_ok_and(|v| v.trim() == "data"))
}

#[cfg(test)]
thread_local! {
    /// A test's choice for [`legacy_mul_data`], for its thread only.
    pub(crate) static TEST_LEGACY_MUL_DATA: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether `CMAC_LOOP_REPORT`'s value `value` enables the report: any set
/// value other than `0` (the documented literal) once its surrounding
/// whitespace is gone -- which cmd keeps, so `set CMAC_LOOP_REPORT=0 && ...`
/// stores `"0 "` and must still disable. A value that is not text is not
/// the literal `0` either, so it enables, as any other set value does;
/// unset does not.
fn loop_report_enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| v.to_str().is_none_or(|s| s.trim() != "0"))
}

/// The clean-up passes that run over a translated program before it is
/// written (`bitcode::opt`): a set of that module's pass bits. Every pass
/// is exact, so the switch is for telling a translator fault from a
/// clean-up fault, and for measuring what the clean-up is worth.
/// `CMAC_SHADER_OPT`:
/// - unset: every pass (but the two bits that are not exact, 256 and 512, below).
/// - `0`: none (the module as the lowering made it).
/// - a number (decimal or `0x` hex): those passes; 1 dead code, 2 constants
///   and identities, 4 one instruction for one value, 8 what a branch taken
///   says about its condition, 16 one read for one place within a block,
///   32 a first-lane read of two host waves without the round that asks
///   which half has a lane (where every lane has one).
///   64 one read for one place of a buffer the program cannot change,
///   over the blocks above it.
///   65536 ([`SAMPLER_WATERFALL`]) a kept sampler's waterfall loop left out
///   where its words stay inside the loop.
///   131072 (`bitcode::opt::BARRIERS`) of two group barriers with no memory
///   access between them, one.
///   2048 (`bitcode::opt::GUARDS`, vodka's number) a select read only where its
///   own condition decides it gives that arm.
///   262144 (`bitcode::opt::SELECTS`) nested selects joined, and what both arms
///   of a select share taken out of it.
///   4096 (`bitcode::opt::WIDE`, vodka's number) raw SRV loads of one block at
///   adjacent places joined into one wide load; 16777216 (`bitcode::opt::RAW_READS`)
///   the same for masked raw reads; 33554432 (`bitcode::opt::NARROW`) a wide raw
///   load cut to the components up to the last one read (its start kept, vodka's
///   PR #142).
///   1048576 (`bitcode::opt::PLACE`) host table reads and uniform heap handles
///   that are the same over the program read once, where they all are, before
///   any loop; 8388608 (`bitcode::opt::FOUR_LANE`) with it, table reads of up
///   to four dwords too (vodka 6d08b4d), not one only.
///   2097152 (`bitcode::opt::HOIST`) what a loop computes alike on every pass made
///   before the loop, and a uniform heap handle both sides of a branch make made once
///   above them (vodka 513dffb); 4194304 (`bitcode::opt::DIAMONDS`) a small branch of
///   plain arithmetic on both sides made straight code with selects (vodka 6d08b4d)
///   (both in since 2026-12-10).
///   536870912 ([`UNIFORM_FIRST`], vodka 15818ed's "S5", in since 2026-12-11) a compute
///   program's first-lane read of a value every lane holds alike taken as the lane's own,
///   with no wave operation, where its console wave runs as one host wave; leaving it out
///   gives the lowering as before (from the default, `0x5fff3cff`).
///   The bits of the passes of vodka's still being ported have their numbers
///   already and do nothing until their pass is in: 128, 1024, 8192,
///   `1 << 19` and `1 << 26`, `1 << 27` in `bitcode::opt`, and here 256 ([`FAST_MUL_LEGACY`])
///   and 512 ([`FAST_FP`]), which are not exact and so off unless named, and
///   `1 << 28` and `1 << 30` ([`MINMAX`], [`NATIVE_OPS`]). (2026-12-11: [`UNIFORM_FIRST`] taken
///   out of this list, as its change is in.)
///
/// Part of the translation: the shader cache keys on it (`cmac-gpu`'s
/// does).
pub fn shader_opt() -> u32 {
    // cmac-key:sibling-begin
    // cmac-key:new-work-begin tune
    // (2026-12-23, the learning plan's B1: a tuned program's own pass word, in its scope alone;
    // one thread-local read giving `None` everywhere else, `emit::tune::passes_in_scope`. Wave 5,
    // §5b: the pass set's word too, `tune::OptSet`, ahead of the AMD branch, for pixel programs
    // as well as compute.)
    if let Some(passes) = tune::passes_in_scope() {
        return passes;
    }
    // (2026-12-25, the cut plan's X7: a program `CMAC_AMD_GUARD_SELECTS` names on an AMD host,
    // inside its own translation only, `bitcode::opt::guard_sel::passes_here`.)
    if let Some(passes) = bitcode::opt::guard_sel::passes_here() {
        return passes;
    }
    // (2026-12-25, the cut plan's P11-K1: a program `CMAC_AMD_GATHER_HOIST` names on an AMD host,
    // inside its own translation only, `bitcode::opt::gather_hoist::passes_here`; after X7's, so
    // the word X7 builds on has this one's bit too.)
    if let Some(passes) = bitcode::opt::gather_hoist::passes_here() {
        return passes;
    }
    // cmac-key:new-work-end
    // cmac-key:sibling-end
    #[cfg(test)]
    if let Some(passes) = TEST_SHADER_OPT.get() {
        return passes;
    }
    // cmac-key:sibling-begin
    // (2026-12-22: an AMD host has a default of its own, [`AMD_SHADER_OPT`].)
    PASSES_READ.store(true, std::sync::atomic::Ordering::Relaxed);
    if lower::host_is_amd() {
        static AMD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        return *AMD.get_or_init(|| passes_for_host(std::env::var("CMAC_SHADER_OPT").ok().as_deref(), true));
    }
    // cmac-key:sibling-end
    static PASSES: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *PASSES.get_or_init(|| parse_shader_opt(std::env::var("CMAC_SHADER_OPT").ok().as_deref()))
}

// cmac-key:sibling-begin
/// Whether [`shader_opt`] was read in this process ([`shader_opt_read`]).
static PASSES_READ: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether [`shader_opt`] has been read in this process: the host logs it after
/// [`lower::set_host_amd`], and on an AMD card a read before that would have taken the NVIDIA
/// default (2026-12-22).
pub fn shader_opt_read() -> bool {
    PASSES_READ.load(std::sync::atomic::Ordering::Relaxed)
}

/// 2026-12-23. The code an AMD host's translations are made with beside the stock code, for the
/// keys: what only an AMD host runs lies between the `cmac-key:sibling` lines, so an NVIDIA
/// card's kept translations do not move for it. `None`
/// on any other host.
///
/// 2026-12-23 (plan §2.1): the sibling code with the learning-and-tuning work's all-program part
/// (C2, the group-memory trim) and whether it is on ([`amd_code_key_for`]); B's and C1's code is
/// in the keys of the programs they change, not here.
pub fn amd_code_key() -> Option<&'static [u8; 32]> {
    lower::host_is_amd().then(|| amd_code_key_cached(new_work_bits()))
}

/// The passes an AMD host runs with `CMAC_SHADER_OPT` unset: upstream LarpCity's AMD release set,
/// `DEAD` to `FIXED` (`0x7f`), without vodka's later passes, which were never run on an AMD card
/// (the launcher's 2026-12-11 "AMD mode" forced the same value). 2026-12-22, one engine for both
/// makers: an AMD card plays cmac. `CMAC_SHADER_OPT` still names any set.
pub const AMD_SHADER_OPT: u32 = 0x7f;

/// [`shader_opt`]'s value for `CMAC_SHADER_OPT` as `value` on a host that is AMD's or not
/// (`amd`): [`AMD_SHADER_OPT`] on an AMD host with the switch unset or blank, else
/// [`parse_shader_opt`]'s.
fn passes_for_host(value: Option<&str>, amd: bool) -> u32 {
    if amd && value.is_none_or(|v| v.trim().is_empty()) {
        return AMD_SHADER_OPT;
    }
    parse_shader_opt(value)
}

// cmac-key:new-work-begin keys
// 2026-12-23 (plan §0b, §2.1). Which parts of the learning-and-tuning work this process's
// translations are made with. The translator reads no switch for them: `cmac-gpu`'s resolver
// (`new_work::resolve_at_host`) says them once ([`set_new_work`]) right after
// `set_host_amd` and before any translation is keyed, as `set_local_wave_body` is said.

/// C2, the automatic group-memory trim (`CMAC_LDS_AUTO_TRIM`): every program's translation.
pub const NEW_WORK_LDS_TRIM: u8 = crate::NewWorkPart::LdsTrim.bit();
/// A, the learning library (`CMAC_LIBRARY`): not the translator's; its bit is kept free here so the
/// layer's word can be given as it is.
pub const NEW_WORK_LIBRARY: u8 = 1 << 1;
/// C1, learned constants (`CMAC_CONST_LEARN`): the programs it specialises.
pub const NEW_WORK_CONST_LEARN: u8 = crate::NewWorkPart::ConstLearn.bit();
/// B, the per-program tuning (`CMAC_TUNE`): the programs it tunes.
pub const NEW_WORK_TUNE: u8 = crate::NewWorkPart::Tune.bit();
/// The bits that change what the translator makes (all but the library's).
pub const NEW_WORK_TRANSLATOR: u8 = NEW_WORK_LDS_TRIM | NEW_WORK_CONST_LEARN | NEW_WORK_TUNE;

/// The parts said by [`set_new_work`]: none until then, as on every card that is not AMD's while
/// its parts are held off.
static NEW_WORK_BITS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Whether a key read the parts ([`new_work_read`]).
static NEW_WORK_READ: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// A test's or a tool's parts for its thread only ([`with_new_work`]).
    static NEW_WORK_FORCED: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// Says which parts (bits [`NEW_WORK_LDS_TRIM`] and the rest) translations from here on are made
/// with. To be said once, before any program is translated or any key is made; the bits that are
/// not the translator's are kept but change nothing here.
pub fn set_new_work(bits: u8) {
    NEW_WORK_BITS.store(bits, std::sync::atomic::Ordering::Relaxed);
}

/// Runs `f` with this thread's parts as `bits`, whatever [`set_new_work`] said.
pub fn with_new_work<R>(bits: u8, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&NEW_WORK_FORCED, Some(bits), f)
}

/// The parts this thread's translations are made with (for the black box's event 860 too).
pub fn new_work_bits() -> u8 {
    NEW_WORK_FORCED.get().unwrap_or_else(|| NEW_WORK_BITS.load(std::sync::atomic::Ordering::Relaxed))
}

/// Whether the part of `bit` is on for this thread's translations.
pub fn new_work_on(bit: u8) -> bool {
    new_work_bits() & bit != 0
}

/// Whether a key has read the parts in this process: the host warns when it says them after
/// that, as with [`shader_opt_read`].
pub fn new_work_read() -> bool {
    NEW_WORK_READ.load(std::sync::atomic::Ordering::Relaxed)
}

/// [`amd_code_key`] for the parts `bits`, made once for each state of C2.
fn amd_code_key_cached(bits: u8) -> &'static [u8; 32] {
    static KEYS: [std::sync::OnceLock<[u8; 32]>; 2] = [const { std::sync::OnceLock::new() }; 2];
    NEW_WORK_READ.store(true, std::sync::atomic::Ordering::Relaxed);
    let trim = usize::from(bits & NEW_WORK_LDS_TRIM != 0);
    KEYS[trim].get_or_init(|| amd_code_key_for(bits))
}

/// An AMD host's code key with the parts `bits`: the sibling code and C2's bit, and C2's code
/// while it is on. Only C2 is in it (review C §3.2): B and C1 change only the programs they key
/// one by one, so turning them on or off, or editing them, leaves every other AMD program's key.
pub fn amd_code_key_for(bits: u8) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac amd code 2");
    hash.update(crate::sibling_code());
    let trim = bits & NEW_WORK_LDS_TRIM;
    hash.update(&[trim]);
    if trim != 0 {
        hash.update(crate::new_work_code(crate::NewWorkPart::LdsTrim));
    }
    *hash.finalize().as_bytes()
}

/// On a host that is not AMD's: the code and the bit of the learning-and-tuning work's
/// all-program part (C2) while it is on; `None` while it is off, so an NVIDIA card's keys are
/// the ones they were (`shader_cache.rs` `build()` and the warm manifest take it beside
/// [`amd_code_key`] once C2's lane adds the two calls). B and C1 key the programs they change.
pub fn nv_new_work_key() -> Option<[u8; 32]> {
    let bits = new_work_bits();
    NEW_WORK_READ.store(true, std::sync::atomic::Ordering::Relaxed);
    nv_new_work_key_for(lower::host_is_amd(), bits)
}

/// [`nv_new_work_key`] on a host that is AMD's or not (`amd`) with the parts `bits`.
pub fn nv_new_work_key_for(amd: bool, bits: u8) -> Option<[u8; 32]> {
    let global = bits & NEW_WORK_LDS_TRIM;
    (!amd && global != 0).then(|| {
        let mut hash = blake3::Hasher::new();
        hash.update(b"cmac nv new work 1");
        hash.update(&[global]);
        hash.update(crate::new_work_code(crate::NewWorkPart::LdsTrim));
        *hash.finalize().as_bytes()
    })
}

#[cfg(test)]
mod new_work_key_tests {
    //! 2026-12-23 (plan §2.1 T4-T6). In the new-work region: these tests move no key.
    use super::*;

    #[test]
    fn an_nvidia_card_has_no_new_work_key_while_c2_is_off() {
        for bits in 0..=u8::MAX {
            assert_eq!(nv_new_work_key_for(true, bits), None, "an AMD host: {bits:#x}");
            let nv = nv_new_work_key_for(false, bits);
            assert_eq!(nv.is_some(), bits & NEW_WORK_LDS_TRIM != 0, "{bits:#x}");
            // B, C1 and the library never enter the all-program key.
            assert_eq!(nv, nv_new_work_key_for(false, bits & NEW_WORK_LDS_TRIM), "{bits:#x}");
        }
        with_new_work(0, || assert_eq!(nv_new_work_key_for(false, new_work_bits()), None));
    }

    #[test]
    fn the_amd_key_moves_with_c2_alone() {
        let off = amd_code_key_for(0);
        let on = amd_code_key_for(NEW_WORK_LDS_TRIM);
        assert_ne!(off, on);
        for bits in 0..=u8::MAX {
            let want = if bits & NEW_WORK_LDS_TRIM != 0 { on } else { off };
            assert_eq!(amd_code_key_for(bits), want, "{bits:#x}");
        }
        assert_ne!(&off, crate::sibling_code(), "the key is not the bare sibling code");
    }

    #[test]
    fn a_thread_can_have_its_own_parts() {
        let all = NEW_WORK_TRANSLATOR | NEW_WORK_LIBRARY;
        with_new_work(all, || {
            assert_eq!(new_work_bits(), all);
            assert!(new_work_on(NEW_WORK_TUNE) && new_work_on(NEW_WORK_CONST_LEARN) && new_work_on(NEW_WORK_LDS_TRIM));
            with_new_work(0, || assert!(!new_work_on(NEW_WORK_TUNE)));
        });
        assert_eq!(NEW_WORK_TRANSLATOR, 0b1101);
        assert_eq!([NEW_WORK_LDS_TRIM, NEW_WORK_LIBRARY, NEW_WORK_CONST_LEARN, NEW_WORK_TUNE], [1, 2, 4, 8]);
    }
}
// cmac-key:new-work-end

// cmac-key:sibling-end
#[cfg(test)]
thread_local! {
    /// A test's choice for [`shader_opt`], for its thread only (as
    /// [`TEST_LEGACY_MUL_DATA`]): the ported passes are tested on and off (2026-12-10).
    pub(crate) static TEST_SHADER_OPT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with [`shader_opt`] giving `passes` on this thread (tests).
#[cfg(test)]
pub(crate) fn with_shader_opt<R>(passes: u32, f: impl FnOnce() -> R) -> R {
    let before = TEST_SHADER_OPT.replace(Some(passes));
    let r = f();
    TEST_SHADER_OPT.set(before);
    r
}

/// Bits of `CMAC_SHADER_OPT` that are no pass over the module (as `bitcode::opt::FIRST` is
/// none): speed-ups in the stages before it, ported from vodka (skuza-oss/vodka,
/// GPL-3.0-or-later), which runs them without a switch. They start at `1 << 16` so that
/// vodka's own numbers (128 to 8192) keep their meaning here (2026-12-10).
///
/// [`SAMPLER_WATERFALL`]: vodka 15818ed, Antigravity (its sprint 3, "S1"). A sampler the code
/// keeps per lane is resolved once, but the console compiler's waterfall around its sample
/// still compares the sampler's four dwords lane by lane; where those words and masks are used
/// by nothing but that loop, the loop is proven (`resource::track`) and the sample runs once.
pub(crate) const SAMPLER_WATERFALL: u32 = 1 << 16;

// The bits of vodka's lowering changes still being ported, kept here in one place so that
// several people can port at once (as in `bitcode::opt`): a bit whose change is not in yet
// does nothing (2026-12-10).

/// Vodka's `FAST_MUL_LEGACY` (15818ed, guarded in f9586a2): the host's float multiply for
/// the legacy multiply family. Not exact (a zero times an infinity), so **off unless
/// asked** here ([`OFF_BY_DEFAULT`]); vodka has it on. This tree's `CMAC_LEGACY_MUL=data`
/// is the same idea with the zero tests kept where a factor may not be finite.
pub(crate) const FAST_MUL_LEGACY: u32 = 256;
/// Vodka's `FAST_FP` (99b03b8, c3fd1d4, f9586a2): fast-maths flags on f32 arithmetic and
/// the host's own max, min, fraction, f32-to-f16 and multiply-add where no strict output
/// hangs on them. Not exact, so **off unless asked** here ([`OFF_BY_DEFAULT`]); vodka has
/// it on.
pub(crate) const FAST_FP: u32 = 512;
/// The max/min shortcuts of vodka 15818ed in the lowering: `v_max_f32`/`v_min_f32` of a
/// value with itself under a clamp is the clamp, and with a normal constant the host's own
/// `FMax`/`FMin`. Ours as a bit.
pub(crate) const MINMAX: u32 = 1 << 28;
/// Vodka's "S5" (15818ed): a first-lane read of a value every lane holds alike in a compute
/// program whose console waves are the host's (`alike::find` for them too). Ours as a bit.
///
/// In since 2026-12-11 (vodka, skuza-oss/vodka, GPL-3.0-or-later, 15818ed as at v0.5.2;
/// `lower.rs`, `Lower::new` and the `v_readfirstlane_b32` lowering): on by default, as vodka
/// runs it always; exact, as `alike` takes a value as alike only where every lane of the
/// console wave holds it. The shader cache keys `alike.rs` for every compute program with a
/// first-lane read (`by_hash::uniform_first_gate`).
pub(crate) const UNIFORM_FIRST: u32 = 1 << 29;
/// The host's own bit-field, multiply-add, multiply-high and float-class operations in the
/// lowering (vodka 99b03b8, 175d868, 250f2de: `IBfe`/`UBfe`, `IMad`, `UMulHi`,
/// `IsNaN`/`IsInf`/`IsFinite`) in place of their emulations. Ours as a bit.
pub(crate) const NATIVE_OPS: u32 = 1 << 30;

/// 2026-12-16. A fixed table constant can travel as a prepared list
/// word in a spare user-data dword. The shader keeps its original fallback.
pub(crate) const INLINE_TABLE_WORDS: u32 = 1 << 14;

/// 2026-12-16. Limit a single-rounding multiply-add to the final color
/// write. The global float shortcuts failed half and NaN checks on RTX.
pub(crate) const COLOR_MAD: u32 = 1 << 15;

/// 2026-12-16. Private host-supplied list word, outside USER_ZERO and
/// the acceleration-structure slot range. Never aliases a title parameter.
pub const USER_TABLE_WORD: u32 = 0x10b;

/// Every bit of `CMAC_SHADER_OPT` outside `bitcode::opt`.
const BEFORE_MODULE: u32 =
    SAMPLER_WATERFALL | FAST_MUL_LEGACY | FAST_FP | MINMAX | UNIFORM_FIRST | NATIVE_OPS | INLINE_TABLE_WORDS | COLOR_MAD;
/// The bits that are off unless `CMAC_SHADER_OPT` names them: what is not exact.
// 2026-12-15. Preserve the existing mask for normal builds. The trial
// mask is part of both shader and pipeline cache identity.
// 2026-12-16. Existing profiles keep the old layout and shader flags.
const OFF_BY_DEFAULT: u32 = FAST_MUL_LEGACY | FAST_FP | bitcode::opt::DISCARDS | INLINE_TABLE_WORDS | COLOR_MAD;

/// `CMAC_SHADER_OPT`'s value; every pass but [`OFF_BY_DEFAULT`]'s when it is unset or
/// unreadable.
fn parse_shader_opt(value: Option<&str>) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    // (the bits outside `bitcode::opt` too: [`BEFORE_MODULE`], 2026-12-10)
    let all = bitcode::opt::ALL | BEFORE_MODULE;
    // 2026-12-16. Keep the two global NVIDIA shortcuts in
    // skuza-oss/vodka v0.7.5 emit/mod.rs (GPL-3.0-or-later) off after
    // the precision checks. Only the primary tests final color contraction.
    if value == Some("rev9") {
        return all & !(FAST_FP | FAST_MUL_LEGACY);
    }
    if value == Some("rev9-strict") {
        return all & !(FAST_FP | FAST_MUL_LEGACY | COLOR_MAD);
    }
    if value == Some("rev8") {
        return (all & !OFF_BY_DEFAULT) | bitcode::opt::DISCARDS;
    }
    parsed.map_or(all & !OFF_BY_DEFAULT, |n| n & all)
}

/// The two bits that are not exact are off unless named, and every other bit is on
/// (2026-12-10).
#[cfg(test)]
#[test]
fn the_inexact_bits_are_off_unless_asked() {
    // 2026-12-15. No fast floating-point or legacy multiply changes.
    assert_eq!(parse_shader_opt(None), 0x7fff_3cff);
    assert_eq!(parse_shader_opt(Some("rev8")), 0xffff_3cff);
    // 2026-12-16. Cache keys must distinguish compiler profiles.
    assert_eq!(parse_shader_opt(Some("rev9")), 0xffff_fcff);
    assert_eq!(parse_shader_opt(Some("rev9-strict")), 0xffff_7cff);
    assert_eq!(parse_shader_opt(None) & (FAST_MUL_LEGACY | FAST_FP), 0);
    assert_eq!(parse_shader_opt(None) | OFF_BY_DEFAULT, bitcode::opt::ALL | BEFORE_MODULE);
    assert_eq!(parse_shader_opt(Some("0x100")), FAST_MUL_LEGACY);
    assert_eq!(parse_shader_opt(Some("512")), FAST_FP);
    assert_eq!(parse_shader_opt(Some("0xffffffff")), bitcode::opt::ALL | BEFORE_MODULE);
    // No two bits are one.
    let bits = [
        bitcode::opt::DEAD,
        bitcode::opt::FOLD,
        bitcode::opt::REUSE,
        bitcode::opt::FACTS,
        bitcode::opt::LOADS,
        bitcode::opt::FIRST,
        bitcode::opt::FIXED,
        bitcode::opt::INT_RANGE,
        FAST_MUL_LEGACY,
        FAST_FP,
        bitcode::opt::IDIOMS,
        bitcode::opt::GUARDS,
        bitcode::opt::WIDE,
        bitcode::opt::DOM_LOADS,
        INLINE_TABLE_WORDS,
        COLOR_MAD,
        SAMPLER_WATERFALL,
        bitcode::opt::BARRIERS,
        bitcode::opt::SELECTS,
        bitcode::opt::PEEPHOLES,
        bitcode::opt::PLACE,
        bitcode::opt::HOIST,
        bitcode::opt::DIAMONDS,
        bitcode::opt::FOUR_LANE,
        bitcode::opt::RAW_READS,
        bitcode::opt::NARROW,
        bitcode::opt::WAVE_UNIFORM,
        bitcode::opt::SCAN,
        bitcode::opt::DISCARDS,
        MINMAX,
        UNIFORM_FIRST,
        NATIVE_OPS,
    ];
    assert!(bits.iter().all(|b| b.count_ones() == 1));
    assert_eq!(bits.iter().fold(0, |all, b| all | b).count_ones() as usize, bits.len());
}

// cmac-key:sibling-begin
/// 2026-12-22. An AMD host takes upstream's AMD set (`0x7f`) with `CMAC_SHADER_OPT` unset or
/// blank; a named value wins on any host, and an NVIDIA host keeps its default.
#[cfg(test)]
#[test]
fn an_amd_host_defaults_to_upstreams_amd_passes() {
    assert_eq!(passes_for_host(None, true), 0x7f);
    assert_eq!(passes_for_host(Some("  "), true), 0x7f);
    assert_eq!(AMD_SHADER_OPT, bitcode::opt::DEAD
        | bitcode::opt::FOLD
        | bitcode::opt::REUSE
        | bitcode::opt::FACTS
        | bitcode::opt::LOADS
        | bitcode::opt::FIRST
        | bitcode::opt::FIXED);
    assert_eq!(passes_for_host(None, false), parse_shader_opt(None));
    assert_eq!(passes_for_host(Some("0x5fff3cff"), true), 0x5fff_3cff);
    assert_eq!(passes_for_host(Some("rev9"), true), parse_shader_opt(Some("rev9")));
    assert_eq!(passes_for_host(Some("0"), true), 0);
}

// cmac-key:sibling-end
/// The switch for vodka's sampler waterfall collapse: on unless `CMAC_SHADER_OPT` leaves its
/// bit out, and alone when only its bit is given (2026-12-10).
#[cfg(test)]
#[test]
fn the_sampler_waterfall_bit_is_on_by_default_and_can_be_left_out() {
    assert_ne!(parse_shader_opt(None) & SAMPLER_WATERFALL, 0);
    assert_ne!(parse_shader_opt(Some("unreadable")) & SAMPLER_WATERFALL, 0);
    assert_eq!(parse_shader_opt(Some("0x10000")), SAMPLER_WATERFALL);
    assert_eq!(parse_shader_opt(Some("65536")), SAMPLER_WATERFALL);
    assert_eq!(parse_shader_opt(Some("0")), 0);
    assert_eq!(parse_shader_opt(Some("127")) & SAMPLER_WATERFALL, 0);
}

/// The switch for vodka's "S5" (skuza-oss/vodka, GPL-3.0-or-later, 15818ed): on by default as in
/// vodka, alone when only its bit is given, and `0x5fff3cff` is the default without it, the
/// value for comparing a run with it off (2026-12-11).
#[cfg(test)]
#[test]
fn the_uniform_first_bit_is_on_by_default_and_can_be_left_out() {
    assert_ne!(parse_shader_opt(None) & UNIFORM_FIRST, 0);
    assert_ne!(parse_shader_opt(Some("unreadable")) & UNIFORM_FIRST, 0);
    assert_eq!(OFF_BY_DEFAULT & UNIFORM_FIRST, 0);
    assert_eq!(parse_shader_opt(Some("0x20000000")), UNIFORM_FIRST);
    assert_eq!(parse_shader_opt(Some("536870912")), UNIFORM_FIRST);
    assert_eq!(parse_shader_opt(Some("0x5fff3cff")), parse_shader_opt(None) & !UNIFORM_FIRST);
    assert_eq!(parse_shader_opt(Some("0")) & UNIFORM_FIRST, 0);
}

/// `CMAC_SHADER_LOOP_LIMIT`'s value; the default when it is unset,
/// unreadable or 0.
fn parse_loop_limit(value: Option<&str>) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    match parsed {
        Some(n) if n > 0 => n,
        _ => lower::LOOP_LIMIT,
    }
}

/// The digest D3D12 checks in a DXBC container's header (bytes 4..20): the
/// hash of the container's bytes from 20 on, as translations carry it
/// (`container::hash`). For containers made elsewhere (shader replacement).
pub fn container_digest(container: &[u8]) -> [u8; 16] {
    container::hash(container.get(20..).unwrap_or_default())
}

/// A translated shader and what the host binds for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostShader {
    pub stage: HwStage,
    /// The DXIL container, hashed as D3D12 expects.
    pub dxil: Vec<u8>,
    /// The user-data dwords the shader reads.
    pub user_data: Vec<UserData>,
    /// Immediate samplers: the four sampler words of `s<n>`.
    pub samplers: Vec<[u32; 4]>,
    /// The same samplers decoded, `s<n>` at position n: the static sampler
    /// descriptions the host's root signature declares.
    pub static_samplers: Vec<StaticSampler>,
    /// Root CBVs the shader reads: root parameter indices, each bound as
    /// `b<index>` in [`ROOT_CBV_SPACE`].
    pub root_cbvs: Vec<u8>,
    /// Root SRVs (raw buffers) the shader reads: `t<index>` in
    /// [`ROOT_CBV_SPACE`].
    pub root_srvs: Vec<u8>,
    /// Root UAVs (raw buffers) the shader reads or writes: `u<index>` in
    /// [`ROOT_CBV_SPACE`].
    pub root_uavs: Vec<u8>,
    /// Heap descriptors that can be selected from root state at bind time.
    pub root_indexed_views: Vec<crate::resource::RootIndexedView>,
    /// Table descriptors (root parameter, dword in the table), in order,
    /// whose buffer the shader moves sixteen bits a channel through as
    /// unsigned integers, through an unsigned handle: every access through
    /// the place is a d16
    /// typed access (`buffer_load_format_d16_*`, `buffer_store_format_d16_*`)
    /// or a format load whose result the code reads only as halves, and the
    /// program picks nothing from that table at run time. On the console
    /// those 16 bits move as they are through a 16-bit integer view (the
    /// title's `R16G16B16A16_UINT` and `R16_UINT` buffers) and a 16-bit
    /// float one alike; an unsigned view carries them unchanged, and the
    /// host shows a 16-bit float or signed buffer view at these places as
    /// the unsigned format of the same layout.
    pub half_views: Vec<(u8, u32)>,
    /// The accesses lowered so, for the log.
    pub half_accesses: u32,
    /// A console wave64 compute program run as two host waves of 32 that meet at a group
    /// barrier around its LDS accesses (`lower::Lower::split_lds`): the meetings made, and
    /// those left out where no LDS write can lie since the halves last met
    /// (`lower::lds_left_out`). Zero for every other program.
    pub lds_meetings: [u32; 2],
    /// The tables' constant views the program reads, each one it loads from
    /// a fixed place in a table ([`SLOT_TABLES`]): root parameter, dword of
    /// the view in its table, the end of the bytes it reads there at
    /// offsets fixed in its code, and the number of its reads at offsets
    /// the code computes. For the host's diagnostics: the reads past a
    /// view's size.
    pub constant_reads: Vec<(u8, u32, u32, u32)>,
    /// The table entries (root parameter, entry) whose dword the program
    /// takes as a view's heap slot alone: it reads the view's descriptor as
    /// numbers (its size), reads or writes the view through a handle that
    /// is no raw shader view's, or (for the programs
    /// `by_hash::BOUNDED_SCALAR_READS` names) needs its bounds for a scalar
    /// buffer read at an offset the code computes. With
    /// [`EVERY_ENTRY`] for the entry: any entry of the table (it reaches
    /// the table for such a use at a place its code does not fix). At
    /// every other entry the host may name a buffer view's bytes where they
    /// lie in place of a view ([`BYTES_IN_HEAP`]): the program makes only
    /// raw handles of it, which take the dword either way, or none.
    pub slot_views: Vec<(u8, u32)>,
    // cmac-key:added-begin
    /// The bindings of its tables that are root parameters of the host's instead ([`Promoted`];
    /// `CMAC_PROMOTE_BINDINGS`, 2026-12-17): none unless the switch is set.
    pub promoted: Promoted,
    // cmac-key:added-end
}

// cmac-key:added-begin
/// 2026-12-17. A stage's promoted bindings: what its code reads through root parameters of the
/// host's own where the console program reads a descriptor table (`lower::promote`; from vodka,
/// skuza-oss/vodka, GPL-3.0-or-later, 0.7.2, after @frizzynero's Whiskey v0.1.1). Empty for every
/// translation made without `CMAC_PROMOTE_BINDINGS`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Promoted {
    /// Constant views of tables bound as root constant buffer views: the register `b<n>` in
    /// [`ROOT_CBV_SPACE`] (also in [`HostShader::root_cbvs`], from
    /// [`PROMOTED_CBV_BASE`] up), the table's root parameter, and the entry in the table (its
    /// dword over 8). By register.
    pub cbvs: Vec<(u8, u8, u32)>,
    /// Shader resource views of tables bound as root descriptor tables of one view each: the
    /// register `t<n>` in [`PROMOTED_TABLE_SPACE`], the table's root parameter, the entry in
    /// the table, and the DXIL shape the code reads it as (2 a 2D texture, 11 a raw buffer;
    /// the host does not use it). The entry stays one the stage's table plan names, so the
    /// host makes its view as for a read through the list and binds the table at that view's
    /// slot. By register. (2026-12-18: a replacement's declaration gives them, and the
    /// translation the textures and typed buffers of `CMAC_PROMOTE_TABLE_SRVS`.)
    pub table_srvs: Vec<(u8, u8, u32, u8)>,
    /// The same for unordered-access views, `u<n>` in [`PROMOTED_TABLE_SPACE`].
    pub table_uavs: Vec<(u8, u8, u32, u8)>,
    /// 2026-12-18, `CMAC_PROMOTE_ROOT_SRVS`. Buffer views of tables bound as raw root views:
    /// the register `t<n>` in [`ROOT_CBV_SPACE`] (also in [`HostShader::root_srvs`], from
    /// [`PROMOTED_SRV_BASE`] up), the table's root parameter, the entry in the table, and the
    /// end in bytes of the code's reads of the view, all at offsets fixed in the code: the
    /// host binds zeros where the title's view is shorter. By register.
    pub srvs: Vec<(u8, u8, u32, u32)>,
}

impl Promoted {
    /// No binding is promoted: the translation is the one made without the switch.
    pub fn is_empty(&self) -> bool {
        self.cbvs.is_empty() && self.table_srvs.is_empty() && self.table_uavs.is_empty() && self.srvs.is_empty()
    }

    /// The DWORDs of root parameters the promoted bindings take: two a root constant buffer
    /// view, one a table of one view (2026-12-18: and one the bundle, [`PROMOTED_BUNDLED`]).
    pub fn root_dwords(&self) -> u32 {
        (self.cbvs.len() + self.srvs.len()) as u32 * 2 + table_view_dwords(self)
    }
}
// cmac-key:added-end

/// The entry of [`HostShader::slot_views`] that stands for every entry of
/// its table.
pub const EVERY_ENTRY: u32 = u32::MAX;

impl HostShader {
    /// Size of the user-data buffer the shader declares, in dwords (a
    /// multiple of 4; 0 when it reads none). Root constants must cover it.
    pub fn user_data_dwords(&self) -> u32 {
        let n = self
            .user_data
            .iter()
            .map(|u| u.index + 1)
            .max()
            .unwrap_or(0);
        n.next_multiple_of(4)
    }
}

/// One dword of user data and the root parameter that fills it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserData {
    /// Dword in the user-data buffer (the console's user-data index).
    pub index: u32,
    /// Root parameter index in the title's root signature.
    pub slot: u8,
    /// `Constants` or `Table` (see the module notes for the value).
    pub root: RootType,
    /// Dword within the parameter.
    pub dword: u32,
}

/// Translates the vertex, pixel, compute or mesh program of a console
/// shader container.
pub fn translate(container: &[u8]) -> Result<HostShader, ShaderError> {
    // cmac-key:sibling-begin
    // 2026-12-22. On an AMD card of 64-lane waves, a program the 64-lane forms do not translate
    // is translated once more with the 32-lane forms ([`wave32_retry`], `CMAC_WAVE32_RETRY`).
    if wave32_retry::takes(container) {
        return wave32_retry::translate(container, translate);
    }
    // cmac-key:sibling-end
    let _zone = cmac_tracy::zone!("shader: translate");
    let c = Container::parse(container)?;
    let mut native = translated_program(&c)?;
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1: the PostFX effects
    // [`with_postfx_strips`] leaves out, in the console code before anything reads it, so
    // every form and retry below starts from this program (as Darner's `translate_plain`).
    // Nothing changes when no strip is asked (2026-12-10).
    postfx::apply(&mut native);
    let p = crate::spill::build(&native)?;
    // Host ray queries in place of listed structure walks ([`sites`]); as before if that
    // form does not translate.
    if let Some(q) = sites::substituted(&c, &native, &p) {
        match translate_built(&c, &native, &q) {
            Ok(shader) => return Ok(shader),
            Err(e) => sites::note(by_hash::hash(&c), &format!("translated with its walks: {e}")),
        }
    }
    translate_built(&c, &native, &p)
}

// cmac-key:sibling-begin
/// [`translate`] of one of [`RR_RAW`] as its Beer RR sibling (LARP More Better v0.8.1,
/// 82a3657, `emit/mod.rs`): the title's program with the named instructions changed. An
/// error, never another shader, where one of them is not there. Every other program
/// translates as by [`translate`].
pub fn translate_rr_raw(container: &[u8], raw: RrRaw) -> Result<HostShader, ShaderError> {
    by_hash::with_rr_raw(raw, || translate(container))
}

/// [`rules_for`] of the translation [`translate_rr_raw`] makes.
pub fn rules_for_rr_raw(container: &[u8], raw: RrRaw) -> [u8; 32] {
    by_hash::with_rr_raw(raw, || rules_for(container))
}

// cmac-key:sibling-end
/// [`translate`] of a pixel program's container, as the variant that takes the
/// quad sample mask: the program begins by killing every pixel whose bit of the
/// [`USER_QUAD_MASK`] dword is clear, and is depth-tested after it runs
/// (`lower::with_quad_mask`). Programs of other stages translate as by [`translate`].
pub fn translate_quad_masked(container: &[u8]) -> Result<HostShader, ShaderError> {
    lower::with_quad_mask(|| translate(container))
}

/// 2026-12-16. NVIDIA trial of the fixed mesh bounds and paired signature
/// linking from skuza-oss/vodka v0.7.5 (GPL-3.0-or-later). Off by default.
pub fn rev9_mesh_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    host_nvidia() && *ON.get_or_init(|| std::env::var("CMAC_REV9_MESH").as_deref() == Ok("1"))
}

// 2026-12-16. Only accept signatures that our SM 6.6 emitter can represent
// without moving packed components. Read the actual PS read mask, not the
// declaration or the console's estimate. Unread holes stay in their columns.
fn link_signature(c: &Container<'_>, part: FourCC) -> Result<Vec<container::SigElement>, ShaderError> {
    use crate::dxbc::u32_at;
    let data = c.part(part).ok_or(ShaderError::Malformed("missing link signature"))?.data;
    let count = u32_at(data, 0)? as usize;
    let base = u32_at(data, 4)? as usize;
    if count > 128 || base < 8 || base > data.len() || (data.len() - base) / 32 < count {
        return Err(ShaderError::Malformed("invalid link signature bounds"));
    }
    let mut elements = signature(data)?;
    for (i, e) in elements.iter_mut().enumerate() {
        let at = base + 32 * i;
        let mask = data[at + 24];
        if e.col + e.cols > 4 || mask != ((1 << e.cols) - 1) << e.col {
            return Err(ShaderError::Malformed("sparse link signature declaration"));
        }
        if e.kind == 0 && (e.name.is_empty() || !e.name.is_ascii() || e.row.is_none()) {
            return Err(ShaderError::Malformed("unknown link semantic"));
        }
        if part == FourCC::ISG1 {
            let read = data[at + 25];
            if read & !mask != 0 {
                return Err(ShaderError::Malformed("pixel read outside signature"));
            }
            e.usage = read >> e.col;
        }
    }
    Ok(elements)
}

/// 2026-12-16. Measure the actual emitted mesh, not the console's maxima.
/// A cached, ordinary color shader retains its complete output signature.
pub fn mesh_within_limit(cached: &[u8]) -> Result<bool, ShaderError> {
    let c = Container::parse(cached)?;
    let psv = c.part(FourCC::PSV0).ok_or(ShaderError::Malformed("missing mesh PSV0"))?.data;
    if psv.len() < 52 || crate::dxbc::u32_at(psv, 0)? != 48 || psv[28] != 13 {
        return Err(ShaderError::Malformed("expected translated mesh PSV0"));
    }
    let vertices = u32::from(u16::from_le_bytes([psv[16], psv[17]]));
    let primitives = u32::from(u16::from_le_bytes([psv[18], psv[19]]));
    let outputs = link_signature(&c, FourCC::OSG1)?;
    let prims = link_signature(&c, FourCC::PSG1)?;
    if outputs.len() != usize::from(psv[33]) || prims.len() != usize::from(psv[34]) {
        return Err(ShaderError::Malformed("mesh signature counts disagree"));
    }
    Ok(container::mesh_output_bytes(&outputs, &prims, vertices, primitives)
        <= container::MESH_OUTPUT_LIMIT)
}

/// 2026-12-16. Adapted from skuza-oss/vodka v0.7.5 link_mesh (GPL-3.0-or-later).
/// Only oversized ordinary meshes need a pair-specific translation. Supply the
/// exact host pixel DXIL, or None only when the pipeline has no pixel consumer.
/// Keep these variants out of the ordinary per-stage translation cache.
pub fn link_mesh(
    original: &[u8], cached: &[u8], pixel: Option<&[u8]>,
) -> Result<Option<HostShader>, ShaderError> {
    if !rev9_mesh_enabled() || mesh_within_limit(cached)? {
        return Ok(None);
    }
    let inputs = if let Some(pixel) = pixel {
        let ps = Container::parse(pixel)?;
        let psv = ps.part(FourCC::PSV0).ok_or(ShaderError::Malformed("missing pixel PSV0"))?.data;
        if psv.len() < 52 || psv[28] != 0 || crate::dxbc::u32_at(psv, 0)? != 48 {
            return Err(ShaderError::Malformed("expected translated pixel PSV0"));
        }
        let inputs = link_signature(&ps, FourCC::ISG1)?;
        if inputs.len() != usize::from(psv[32]) {
            return Err(ShaderError::Malformed("pixel signature counts disagree"));
        }
        inputs
    } else {
        Vec::new()
    };
    let mesh = lower::with_mesh_inputs(inputs, || translate(original))?;
    if mesh.stage != HwStage::Ms || !mesh_within_limit(&mesh.dxil)? {
        return Err(ShaderError::Unsupported { offset: 0, what: "mesh link outside host limits" });
    }
    Ok(Some(mesh))
}

/// 2026-12-16. Pair only with a successful link_mesh result. Preserve the active
/// quad mask (skuza-oss/vodka v0.7.5 link_pixel, GPL-3.0-or-later).
pub fn link_pixel(original: &[u8], quad: bool) -> Result<HostShader, ShaderError> {
    let emit = || if quad { translate_quad_masked(original) } else { translate(original) };
    if !rev9_mesh_enabled() {
        return emit();
    }
    let shader = lower::with_linked_pixel(emit)?;
    if shader.stage != HwStage::Ps {
        return Err(ShaderError::Malformed("mesh link companion is not a pixel shader"));
    }
    Ok(shader)
}

/// The pixel stage of the quad mask variant of a pipeline that has none (depth or
/// stencil only): it reads the position the first stage writes (`first`, its
/// translation's container, at the same row of its signature), kills the pixels
/// whose bit of the [`USER_QUAD_MASK`] dword is clear and writes no target.
pub fn quad_mask_ps(first: &[u8]) -> Result<HostShader, ShaderError> {
    // cmac-key:added-begin
    // 2026-12-18. `CMAC_STALE_ROW_FIXES`: with the host's zero in its row, where wanted.
    if stale_row_fixes_enabled() && lower::user_zero_wanted_ps() {
        return quad_mask_ps_zeroed(first);
    }
    // cmac-key:added-end
    let c = Container::parse(first)?;
    let outputs = match c.part(FourCC::OSG1) {
        Some(part) => signature(part.data)?,
        None => Vec::new(),
    };
    let mut position = outputs
        .into_iter()
        .find(|e| e.kind == 3)
        .ok_or(ShaderError::Malformed("a first stage that writes no position"))?;
    position.interp = 4;
    position.usage = 0;
    let mut s = shader::Shader::new(true);
    s.inputs = vec![position];
    let b = s.entry;
    let h = s.user_data_handle();
    s.user_data = 1;
    let row = s.m.i32(0);
    let r = s.op(b, "cbufferLoadLegacy.i32", bitcode::Attr::ReadOnly, s.t.cbuf_ret, 59, &[h, row]);
    let mask = s.m.extract(b, r, 0);
    s.kill_by_quad_mask(b, 0, mask);
    s.m.terminate(b, bitcode::Term::Ret);
    Ok(HostShader {
        stage: HwStage::Ps,
        dxil: s.finish(),
        user_data: vec![UserData { index: 0, slot: 0, root: RootType::Other(USER_QUAD_MASK), dword: 0 }],
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        lds_meetings: [0; 2],
        // cmac-key:added-begin
        promoted: Promoted::default(),
        // cmac-key:added-end
    })
}

// cmac-key:added-begin
#[cfg(test)]
thread_local! {
    /// For tests on this thread: [`stale_row_fixes_enabled`], whatever the environment says.
    pub(crate) static TEST_STALE_ROW_FIXES: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// 2026-12-18, on by default since 2026-12-22. `CMAC_STALE_ROW_FIXES` (off only with `0`, `off`,
/// `false` or `no`): the reads of user data at a row the code names that were left in a
/// graphics stage get the fix the translation's own reads have (`USER_ZERO`: NVIDIA drivers
/// return stale values for some such reads; a row the driver cannot know when it compiles the
/// program reads right). The pixel stage made for a pipeline without one ([`quad_mask_ps`])
/// reads its mask at row 0 plus the host's zero on an NVIDIA host; and the hand-written
/// replacements of the title's object programs, which read their tables at rows they name, are
/// retired, so that the title's own programs as translated (which add the zero) run (`cmac-gpu`
/// `shader_replace.rs`, `RETIRED`).
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) pull request #3920 (Franco Soto Alva; open
/// when this was taken, head 48c7a1b) and its `retired_shaders.rs`. It waited behind the switch
/// until whole objects were seen black, blue and flashing after long play with the replacements
/// in use; `0` brings them back, to compare. The shader cache's keys change with the build that
/// turned it on wherever a promotion switch is on (the launcher's profiles): this file is then
/// hashed with its added lines (`code_of` in `lib.rs`), so every program is translated again once.
pub fn stale_row_fixes_enabled() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_STALE_ROW_FIXES.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        stale_row_fixes_asked(std::env::var("CMAC_STALE_ROW_FIXES").ok().as_deref())
    })
}

/// Whether a `CMAC_STALE_ROW_FIXES` value leaves the fixes on: none, and every one but `0`,
/// `off`, `false` and `no` (in any case, the spaces and quotes around it left out).
fn stale_row_fixes_asked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim().trim_matches('"').trim().to_ascii_lowercase();
        matches!(v.as_str(), "0" | "off" | "false" | "no")
    })
}

// 2026-12-22. The fixes are on unless switched off by name.
#[cfg(test)]
#[test]
fn the_stale_row_fixes_are_on_unless_switched_off() {
    for on in [None, Some("1"), Some("on"), Some(""), Some("yes")] {
        assert!(stale_row_fixes_asked(on), "{on:?}");
    }
    for off in ["0", "off", " OFF ", "\"0\"", "false", "No"] {
        assert!(!stale_row_fixes_asked(Some(off)), "{off}");
    }
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: [`mesh_fold_enabled`], whatever the environment and the host.
    pub(crate) static TEST_MESH_FOLD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// 2026-12-18. `CMAC_MESH_FOLD` (a later switch, `crate::LATER_GATES`: off unless set and not
/// `0`, `off`, `false` or `no`), on a host whose widest wave is 32 lanes: a triangle mesh
/// program of 64, 96 or 128 threads whose lanes never interact is declared with 32 threads
/// and loops over its body (`bitcode::opt::mesh_fold`, after DropItLikeItsHot
/// v1.5-playtest-rc3's `LARP_MESH_FOLD`, from larp-more-better v0.4.1, both
/// GPL-3.0-or-later). On, the keys of every translation change (`crate::later_key`).
pub fn mesh_fold_enabled() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_MESH_FOLD.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::later_gate_on("CMAC_MESH_FOLD")) && host_uses_wave32()
}

/// What `CMAC_MESH_FOLD` came to in this process so far: the mesh programs folded, those of
/// them whose passes stop at the meshlet's counts, those whose counts thread 0 had sent
/// through group memory, and each reason a program of 64, 96 or 128 threads was left as it
/// was, with its count.
pub fn mesh_fold_so_far() -> ([u64; 3], Vec<(&'static str, u64)>) {
    bitcode::opt::mesh_fold::so_far()
}

/// [`quad_mask_ps`] with the host's zero added to the row of its mask (`USER_ZERO`, user-data
/// dword 1): the mask is read at row 0 plus that dword, itself read at the row the code
/// names, as the translation's `user_at` reads the zero (`CMAC_STALE_ROW_FIXES`).
fn quad_mask_ps_zeroed(first: &[u8]) -> Result<HostShader, ShaderError> {
    let c = Container::parse(first)?;
    let outputs = match c.part(FourCC::OSG1) {
        Some(part) => signature(part.data)?,
        None => Vec::new(),
    };
    let mut position = outputs
        .into_iter()
        .find(|e| e.kind == 3)
        .ok_or(ShaderError::Malformed("a first stage that writes no position"))?;
    position.interp = 4;
    position.usage = 0;
    let mut s = shader::Shader::new(true);
    s.inputs = vec![position];
    let b = s.entry;
    let h = s.user_data_handle();
    s.user_data = 2;
    let row = s.m.i32(0);
    let r = s.op(b, "cbufferLoadLegacy.i32", bitcode::Attr::ReadOnly, s.t.cbuf_ret, 59, &[h, row]);
    let zero = s.m.extract(b, r, 1);
    let row = s.m.bin(b, bitcode::Bin::Add, row, zero);
    let r = s.op(b, "cbufferLoadLegacy.i32", bitcode::Attr::ReadOnly, s.t.cbuf_ret, 59, &[h, row]);
    let mask = s.m.extract(b, r, 0);
    s.kill_by_quad_mask(b, 0, mask);
    s.m.terminate(b, bitcode::Term::Ret);
    Ok(HostShader {
        stage: HwStage::Ps,
        dxil: s.finish(),
        user_data: vec![
            UserData { index: 0, slot: 0, root: RootType::Other(USER_QUAD_MASK), dword: 0 },
            UserData { index: 1, slot: 0, root: RootType::Other(shader::USER_ZERO), dword: 0 },
        ],
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        lds_meetings: [0; 2],
        promoted: Promoted::default(),
    })
}

// 2026-12-18. `CMAC_STALE_ROW_FIXES`: the quad mask stage of a pipeline without a pixel stage
// is the one it was with the switch off or on a host that is not NVIDIA's, and reads its mask
// at a row with the host's zero (user-data dword 1) with the switch on an NVIDIA host.
#[cfg(test)]
#[test]
fn the_quad_mask_stage_reads_its_mask_at_a_row_with_the_hosts_zero_only_where_asked_and_wanted() {
    // A container whose one part, `OSG1`, writes SV_Position (float4) at row 0 (vodka #3920's).
    let mut part: Vec<u8> = [1u32, 8, 0, 40, 0, 1, 3, 0, 0xf, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
    part.extend(b"SV_Position\0");
    let mut first = b"DXBC".to_vec();
    first.extend([0; 16]);
    for v in [1, 44 + part.len() as u32, 1, 36] {
        first.extend(v.to_le_bytes());
    }
    first.extend(b"OSG1");
    first.extend((part.len() as u32).to_le_bytes());
    first.extend(part);
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_STALE_ROW_FIXES.set(None);
            lower::TEST_HOST_NVIDIA.set(None);
        }
    }
    let _reset = Reset;
    let made = |fixes: bool, nvidia: bool| {
        TEST_STALE_ROW_FIXES.set(Some(fixes));
        lower::TEST_HOST_NVIDIA.set(Some(nvidia));
        quad_mask_ps(&first).expect("a quad mask stage")
    };
    let plain = made(false, true);
    assert_eq!(made(false, false), plain);
    assert_eq!(made(true, false), plain, "not NVIDIA's: as it was");
    let zeroed = made(true, true);
    let dwords = |h: &HostShader| h.user_data.iter().map(|u| (u.index, u.root)).collect::<Vec<_>>();
    let (mask, zero) = (RootType::Other(USER_QUAD_MASK), RootType::Other(shader::USER_ZERO));
    assert_eq!(dwords(&plain), [(0, mask)]);
    assert_eq!(dwords(&zeroed), [(0, mask), (1, zero)]);
    assert_ne!(zeroed.dxil, plain.dxil);
    assert_eq!(HostShader { dxil: Vec::new(), user_data: Vec::new(), ..zeroed.clone() }, HostShader { dxil: Vec::new(), user_data: Vec::new(), ..plain.clone() });
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        v.validate(&mut zeroed.dxil.clone()).expect("DXIL validation failed");
    }
}
// cmac-key:added-end

/// The program of `c` that [`translate`] translates: its vertex, pixel, compute or mesh
/// program.
fn translated_program(c: &Container) -> Result<NativeProgram, ShaderError> {
    // cmac-key:sibling-begin
    // cmac-key:new-work-begin keys
    // CMAC_AMD_RULES_MEMO (speed plan sc-gpu-24): the program cmac-gpu's translation_of decoded once for these bytes.
    // (In no key on any card or switch: the decode is a pure function of the bytes.)
    if let Some(p) = amd_speed::translator_pipeline::decoded(c.raw) {
        return Ok(p);
    }
    // cmac-key:new-work-end
    // cmac-key:sibling-end
    let dxil = c
        .part(FourCC::DXIL)
        .ok_or(ShaderError::Malformed("no DXIL part"))?;
    crate::native_programs(dxil.data)?
        .into_iter()
        .find(|p| {
            matches!(
                p.stage,
                HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms
            )
        })
        .ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "a container without a vertex, pixel, compute or mesh program",
        })
}

/// Whether [`translate`] of `container` can differ between builds with and without the
/// `diagnostics` feature: in a diagnostics build, for a program with a site with a candidate body
/// in [`sites`]' table, which such a build counts ([`sites::counted`], for no other program).
/// The translation reads the feature nowhere else but in [`loop_limit`], whose value is a setting
/// of its own. The shader cache keys on it.
pub fn differs_by_diagnostics(container: &[u8]) -> bool {
    sites::counted() && Container::parse(container).is_ok_and(|c| sites::has_bodies(by_hash::hash(&c)))
}

/// What `CMAC_NO_LIVE_QUADS` says of the pixel programs whose killed lanes go on with their
/// quad ([`structure::live_quad_sources`]): which of them are translated with those lanes
/// leaving at the kill instead ([`structure::without_live_quads`]).
///
/// Taken in from upstream LarpCity's AMD releases (`release/amd-v1.3.1`) on 2026-12-10, for cmac on
/// an AMD card (the Mudskipper launcher's Engine choice): another host's translations are as
/// before unless the switch is set.
///
/// On AMD cards under Windows (RX 6800 XT, RX 6950 XT, RX 6600 and RX 9070 XT in the reports;
/// driver 32.0.21045.29003) a pixel program in the first form removed the device seconds
/// into the world (0x887A0006, a page fault at an address inside no allocation): its kill
/// reads the live bit of the four lanes of the quad (`isHelperLane`, four `QuadReadLaneAt`),
/// and the lanes of a quad without a live lane leave there (`discard`, `ret`). Several
/// programs of that form each did it alone, and with every one in the other form the world
/// ran on (#353: Dyll-Dot found the form and wrote the switch; #430: 88 minutes on the
/// RX 6950 XT). Why the driver faults on it is not known.
///
/// The other form is the one a program falls back to when the first does not translate:
/// a killed lane is no quad partner past the kill, so derivatives at the edge of an
/// alpha-tested surface can differ.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NoLiveQuads {
    /// Not set, or not readable: every such program on an AMD host under Windows, none on another
    /// (nor under Wine, [`live_quads_host`]).
    ByHost,
    /// `0`, `off`, `none`, `false`, `no`.
    None,
    /// `1`, `on`, `all`, `true`, `yes`, also as one entry of a list (`all,<hash>`).
    All,
    /// A list of program hashes (16 hex digits each, `0x` before them allowed, by commas), in order.
    Named(Vec<u64>),
}

/// The words for every program and for none, as `CMAC_NO_LIVE_QUADS` takes them (case aside).
const NO_LIVE_QUADS_ALL: [&str; 5] = ["1", "on", "all", "true", "yes"];
const NO_LIVE_QUADS_NONE: [&str; 5] = ["0", "off", "none", "false", "no"];

#[cfg(test)]
fn parse_no_live_quads(value: Option<&str>) -> NoLiveQuads {
    read_no_live_quads(value).0
}

/// [`NoLiveQuads`] of a `CMAC_NO_LIVE_QUADS` value, and the entries of a list that are no
/// program hash and no word for every program, as written (for the log, [`no_live_quads_unread`]).
fn read_no_live_quads(value: Option<&str>) -> (NoLiveQuads, Vec<String>) {
    let v = value.map(str::trim).unwrap_or_default();
    let word = v.to_ascii_lowercase();
    if word.is_empty() {
        return (NoLiveQuads::ByHost, Vec::new());
    }
    if NO_LIVE_QUADS_NONE.contains(&word.as_str()) {
        return (NoLiveQuads::None, Vec::new());
    }
    if NO_LIVE_QUADS_ALL.contains(&word.as_str()) {
        return (NoLiveQuads::All, Vec::new());
    }
    let hash = |h: &str| {
        let digits = h.strip_prefix("0x").or_else(|| h.strip_prefix("0X")).unwrap_or(h);
        (digits.len() == 16).then(|| u64::from_str_radix(digits, 16).ok()).flatten()
    };
    let (mut named, mut unread, mut all) = (Vec::new(), Vec::new(), false);
    for entry in v.split(',').map(str::trim).filter(|h| !h.is_empty()) {
        if NO_LIVE_QUADS_ALL.contains(&entry.to_ascii_lowercase().as_str()) {
            all = true;
        } else if let Some(h) = hash(entry) {
            named.push(h);
        } else {
            unread.push(entry.to_owned());
        }
    }
    let asked = if all {
        // Every program: the hashes beside it name some of them.
        NoLiveQuads::All
    } else if named.is_empty() || !unread.is_empty() {
        // An entry that is no hash: as not set, so an AMD host keeps its default.
        NoLiveQuads::ByHost
    } else {
        named.sort_unstable();
        named.dedup();
        NoLiveQuads::Named(named)
    };
    (asked, unread)
}

impl NoLiveQuads {
    /// Whether the pixel program `hash` is translated with its killed lanes leaving at the kill.
    fn takes(&self, host_amd: bool, hash: u64) -> bool {
        match self {
            NoLiveQuads::ByHost => host_amd,
            NoLiveQuads::None => false,
            NoLiveQuads::All => true,
            NoLiveQuads::Named(named) => named.binary_search(&hash).is_ok(),
        }
    }

    /// What the translation cache keys: nothing when no program is taken, so the keys of
    /// the hosts and runs it changes nothing for stay as they were.
    fn key(&self, host_amd: bool) -> Option<String> {
        match self {
            NoLiveQuads::ByHost => host_amd.then(|| "all".to_owned()),
            NoLiveQuads::None => None,
            NoLiveQuads::All => Some("all".to_owned()),
            NoLiveQuads::Named(named) => {
                Some(named.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(","))
            }
        }
    }
}

fn no_live_quads_read() -> &'static (NoLiveQuads, Vec<String>) {
    static ASKED: std::sync::OnceLock<(NoLiveQuads, Vec<String>)> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| read_no_live_quads(std::env::var("CMAC_NO_LIVE_QUADS").ok().as_deref()))
}

fn no_live_quads() -> &'static NoLiveQuads {
    &no_live_quads_read().0
}

/// The entries of `CMAC_NO_LIVE_QUADS` that were not read (no program hash, no word for every
/// program), as written: for the log, which this crate does not write.
pub fn no_live_quads_unread() -> &'static [String] {
    &no_live_quads_read().1
}

/// `CMAC_NO_LIVE_QUADS` as it comes out on this host ([`NoLiveQuads`]), for the translation
/// cache's key and the log: `all`, a list of hashes, or nothing. The host's vendor is read
/// at each call (`set_host_amd`, when the host device is made), not kept.
pub fn no_live_quads_key() -> Option<String> {
    no_live_quads().key(live_quads_host())
}

/// The host [`NoLiveQuads::ByHost`] takes programs on: an AMD card under Windows only. The
/// device losses it avoids were AMD's Windows driver's (`amdxc64`); under Wine the programs go
/// to vkd3d-proton and RADV/ACO, which run the first form, and the other form there gives the
/// quad partners of killed lanes undefined derivatives (rainbow glass and lamps on an RX 9070 XT
/// under Proton). As `CMAC_LOOP_EXIT` and `CMAC_JOIN_EDGES`, measured on Windows only.
fn live_quads_host() -> bool {
    lower::host_is_amd() && !on_wine()
}

/// [`translate`] with every pixel program's killed lanes leaving at the kill, whatever
/// `CMAC_NO_LIVE_QUADS` says: the form [`NoLiveQuads`] picks, for tools and tests.
pub fn translate_leaving_at_kills(container: &[u8]) -> Result<HostShader, ShaderError> {
    let c = Container::parse(container)?;
    let native = translated_program(&c)?;
    let p = crate::spill::build(&native)?;
    FELL_BACK.with(|f| f.set(None));
    structure::without_live_quads(|| translate_structured(&c, &native, &p))
}

/// [`translate`] of the program built. A pixel program whose killed lanes go on with their
/// quad ([`structure::live_quad_sources`]) and does not translate so is translated with them
/// leaving at the kill ([`structure::without_live_quads`]), as before they went on; so is
/// one `CMAC_NO_LIVE_QUADS` takes ([`NoLiveQuads`]), without the first form being tried.
fn translate_built(c: &Container, native: &NativeProgram, p: &ir::Program) -> Result<HostShader, ShaderError> {
    FELL_BACK.with(|f| f.set(None));
    if native.stage != HwStage::Ps {
        // Whole-quad mode is a pixel program's: no other stage has a kill that goes on.
        return structure::without_live_quads(|| translate_structured(c, native, p));
    }
    if no_live_quads().takes(live_quads_host(), by_hash::hash(c)) && !structure::live_quad_sources(p).is_empty() {
        return structure::without_live_quads(|| translate_structured(c, native, p));
    }
    match translate_structured(c, native, p) {
        Err(e) if !structure::live_quad_sources(p).is_empty() => {
            FELL_BACK.with(|f| f.set(Some(e)));
            structure::without_live_quads(|| translate_structured(c, native, p))
        }
        r => r,
    }
}

thread_local! {
    /// Why the last [`translate_built`] on this thread left its killed lanes leaving at the
    /// kill, if it did ([`live_quads_fell_back`]).
    static FELL_BACK: std::cell::Cell<Option<ShaderError>> = const { std::cell::Cell::new(None) };
}

/// Whether the last translation on this thread fell back to killed lanes leaving at the kill,
/// with the error of the attempt that had them go on; taken once.
pub fn live_quads_fell_back() -> Option<ShaderError> {
    FELL_BACK.take()
}

/// The kills of the last emission on this thread ([`emit`]) whose branch a lane takes by its
/// quad ([`structure::live_quad_sources`]): those where a quad with no live lane leaves, and
/// those where every lane goes on (the kill sits where a quad's lanes may be apart).
pub fn live_quads_lowered() -> [u32; 2] {
    lower::take_live_quads()
}

/// The kills of `container`'s pixel program whose killed lanes go on with their quad
/// ([`structure::live_quad_sources`]): mask operations whose result an `s_wqm` reads and whose
/// SCC a branch reads. Zero for any other program, and for one that does not build.
pub fn live_quad_kills(container: &[u8]) -> usize {
    let Ok(c) = Container::parse(container) else { return 0 };
    let Ok(native) = translated_program(&c) else { return 0 };
    if native.stage != HwStage::Ps {
        return 0;
    }
    let Ok(p) = crate::spill::build(&native) else { return 0 };
    let sources = structure::live_quad_sources(&p);
    let read: std::collections::HashSet<_> = p
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter(|i| i.name().starts_with("s_cbranch_scc"))
        .filter_map(|i| i.read(ir::Reg::Scc))
        .collect();
    p.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter(|i| i.write(ir::Reg::Scc).is_some_and(|s| read.contains(&s)))
        .filter(|i| i.writes.iter().any(|&(r, v)| matches!(r, ir::Reg::S(_)) && sources.contains(&v)))
        .count()
}

/// The instructions of `container`'s program that read other lanes as the console's lanes:
/// [pixel reads within a quad, compute samples with implicit derivatives, `ds_bpermute_b32` in a
/// compute wave of 64] ([`lower::lane_reads`]). Zeros for a program that does not build.
pub fn lane_reads(container: &[u8]) -> [usize; 3] {
    let Ok(c) = Container::parse(container) else { return [0; 3] };
    let Ok(native) = translated_program(&c) else { return [0; 3] };
    let Ok(p) = crate::spill::build(&native) else { return [0; 3] };
    lower::lane_reads(&p, native.stage, native.wave64)
}

/// [`translate_built`] of one structurisation.
fn translate_structured(c: &Container, native: &NativeProgram, p: &ir::Program) -> Result<HostShader, ShaderError> {
    // Structurisation first: tracing per-lane descriptors needs it (its
    // failure is reported after the earlier stages').
    let st = structure::structure(p);
    let res = resource::track(p, &native.layout, native.stage, st.as_ref().ok())?;
    let io = io::raise(p, native)?;
    let st = st?;
    emit(c, native, p, &st, &io, &res)
}

/// Emits a program whose earlier stages already ran.
pub fn emit(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    let _zone = cmac_tracy::zone!("shader: emit");
    // From vodka b766927 (after GIMZZY): `CMAC_F16_NATIVE` (report or 1): the narrowings of
    // the form that stands, counted once (2026-12-10).
    f16native::begin();
    let r = ir::with_gone(by_hash::stripped_gone(c), || {
        match emit_forms(c, native, p, st, io, res) {
            // A descriptor only measured: once more with eight-dword loads taken for 2D
            // images ([`lower::with_measured_descriptors`]).
            Err(ShaderError::Unsupported { what, .. }) if what == lower::ONLY_DATA => {
                lower::with_measured_descriptors(|| emit_forms(c, native, p, st, io, res))
            }
            r => r,
        }
    });
    if f16native::f16_native() != f16native::F16Native::Off
        && let Ok(shader) = &r
    {
        f16native::settle(by_hash::hash(c), native.stage, &shader.dxil);
    }
    r
}

/// [`emit`]: the forms tried.
fn emit_forms(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    // (what an earlier program's lowering on this thread left behind)
    lower::take_needs();
    lower::take_live_quads();
    // the rules of this one program, for every form of it tried below
    let _rules = by_hash::enter(by_hash::rules(c));
    let _hash = by_hash::enter_hash(by_hash::hash(c));
    // and its lowering details by its own hash ([`by_hash::Lowering`])
    let _lowering = by_hash::enter_lowering(by_hash::lowering(c));
    // cmac-key:sibling-begin
    // cmac-key:new-work-begin mesh-one-site
    // (2026-12-25, G-K3: the console VGPRs `CMAC_AMD_MESH_ONE_SITE=all` gates by.)
    let _vgprs = bitcode::opt::mesh_one_site::enter_vgprs(native.vgprs);
    // cmac-key:new-work-end
    // cmac-key:sibling-end
    // A program named in [`by_hash`]: each host wave as a wave of its own, where its wave-wide
    // values are the allocation idiom's ([`lower::wave_local`]), before the form that has the
    // two host waves exchange them.
    if by_hash::rule(c) == Some(by_hash::Rule::LocalWaves)
        && native.stage == HwStage::Cs
        && native.wave64
        && host_uses_wave32()
        && lower::wave_local(p, st).is_ok()
    {
        let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
        if matches!(&local, Ok((_, wave)) if *wave != Some(64)) {
            return local.map(|(shader, _)| shader);
        }
    }
    // cmac-key:sibling-begin
    // cmac-key:new-work-begin tune
    // (2026-12-25, P11-K9: a program `CMAC_AMD_ONE_EXIT` names on an AMD host, its loops' mask
    // branches taken by the whole wave, `one_exit`; as before where that form is refused.)
    if let Some(form) = one_exit::takes(by_hash::hash(c)) {
        let wide = one_exit::wide_blocks(st, form);
        let n = u32::try_from(wide.len()).unwrap_or(u32::MAX);
        let taken = if wide.is_empty() || (native.wave64 && host_uses_wave32()) {
            None
        } else {
            match widen_with(c, native, p, false, wide, Some((st, io, res))) {
                Ok((shader, wave)) if !(native.wave64 && wave == Some(32)) => Some(shader),
                _ => None,
            }
        };
        let outcome = if taken.is_some() {
            one_exit::Outcome::Taken { wide: n }
        } else {
            one_exit::Outcome::Kept { wide: n }
        };
        one_exit::survey(by_hash::hash(c), form, outcome);
        if let Some(shader) = taken {
            return Ok(shader);
        }
    }
    // cmac-key:new-work-end
    // cmac-key:sibling-end
    let original = emit_program(c, native, p, st, io, res);
    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #4694 (5f05d69b, cjt42554-crypto): guest MODE.IEEE writes honoured in v_med3_f32 (2026-12-11, round 5 upstream sync).
    if native.stage == HwStage::Cs
        && matches!(&original, Err(ShaderError::Unsupported { what, .. }) if *what == lower::IEEE_WAVE)
    {
        // A host lane cannot have its own MODE bit. Start from the original program and
        // widen all its lane branches, including those choosing an SGPR written to MODE.
        let wide: Vec<_> = lower::ieee_lane_branches(st).collect();
        if !wide.is_empty() && wide.iter().all(|&b| st.wave_any[b].is_some()) {
            let (shader, wave) = widen_with(c, native, p, false, wide, Some((st, io, res)))?;
            if !(native.wave64 && host_uses_wave32() && wave == Some(64)) {
                return Ok(shader);
            }
        }
        return original.map(|(shader, _)| shader);
    }
    // A console wave64 compute program on a host of 32-lane waves that
    // still needs 64 lanes, or whose cross-lane code sits where not every
    // lane runs: once more with its early-outs left out
    // ([`ir::without_early_outs`]), which is what usually keeps the whole
    // body from being a block every lane runs.
    let stuck = match &original {
        Ok((_, wave)) => *wave == Some(64),
        Err(ShaderError::Unsupported { what, .. }) => lower::needs_every_lane(what),
        Err(_) => false,
    };
    // (a mask with lanes elsewhere is only helped by the exact forms: not by each half-wave
    // on its own)
    let exact_only = matches!(&original, Err(ShaderError::Unsupported { what, .. }) if *what == lower::MASK_ELSEWHERE);
    if stuck && native.stage == HwStage::Cs && native.wave64 && host_uses_wave32() {
        let done = |r: &Result<(HostShader, Option<u32>), ShaderError>| matches!(r, Ok((_, wave)) if *wave != Some(64));
        // A program named in [`by_hash`]: as the console runs it, two console lanes to a
        // host thread ([`lane_pairs`]).
        if by_hash::rule(c) == Some(by_hash::Rule::LanePairs) {
            let paired = lane_pairs(c, native, p);
            if done(&paired) {
                return paired.map(|(shader, _)| shader);
            }
        }
        // Each host wave as a wave of its own (`lower::with_local_waves`),
        // for programs still stopped where not every lane runs. Where the
        // wave operations are the allocation idiom ([`lower::wave_local`])
        // that is exact. Other programs are taken the same way last of all,
        // each half-wave giving its own results (approximate: a tile-wide
        // result becomes two half-tile ones).
        let idiom = |p: &ir::Program, st: &structure::Structured| match lower::wave_local(p, st) {
            Ok(()) => true,
            Err(_) => false,
        };
        // The program in two other forms: without its early-outs, and
        // without any branch that only skips code no lane is left for.
        let form = |p: Option<ir::Program>| {
            p.and_then(|p| {
                let st = structure::structure(&p).ok()?;
                let io = io::raise(&p, native).ok()?;
                let res = resource::track(&p, &native.layout, native.stage, Some(&st)).ok()?;
                Some((p, st, io, res))
            })
        };
        // A program named in [`by_hash`]: as the console runs it. No skip is left out (a
        // lane the console keeps out of a region stays out of it), the per-lane branches
        // around its cross-lane code are the whole wave's ([`widen`]), and the two host
        // waves exchange there.
        if by_hash::rule(c) == Some(by_hash::Rule::WaveWide) {
            let again = widen(c, native, p, false, Some((st, io, res)));
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        // A program named in [`by_hash`]: as the console runs it. No skip is left out (a
        // lane the console keeps out of a region stays out of it), the per-lane branches
        // around its cross-lane code are the whole wave's ([`widen`]), the two host waves
        // exchange there, and first-lane reads of values made of scalars need no exchange
        // ([`lower::with_made`]).
        if by_hash::rule(c) == Some(by_hash::Rule::WaveWideMade) {
            let again = lower::with_made(|| widen(c, native, p, false, Some((st, io, res))));
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        // (each made where it is first tried: a program the first form takes never makes the
        // second; `form` reads nothing the lowering of the first changes)
        let mut forms = [None, None];
        for (n, f) in forms.iter_mut().enumerate() {
            *f = form(if n == 0 { ir::without_early_outs(p) } else { ir::without_skips(p, false) });
            if let Some((p, st, io, res)) = f {
                let again = emit_program(c, native, p, st, io, res);
                if done(&again) {
                    return again.map(|(shader, _)| shader);
                }
            }
        }
        // The form with every skip left out that the code after it cannot see
        // ([`ir::without_skips`]): made where it is first tried (below), taken again last.
        let mut deep = None;
        // exact first: each host wave on its own where that is exact (the idiom, every
        // form; no barriers), then the other exact forms; then approximate
        for exact in [true, false] {
            if !exact {
                // Before anything approximate, the exact forms that cost group barriers.
                // Every skip left out that the code after it cannot see
                // ([`ir::without_skips`], `deep`): most of the body is then code every
                // lane runs, where the two host waves can exchange.
                let deep = deep.get_or_insert_with(|| form(ir::without_skips(p, true)));
                if let Some((p, st, io, res)) = &*deep {
                    let again = emit_program(c, native, p, st, io, res);
                    if done(&again) {
                        return again.map(|(shader, _)| shader);
                    }
                }
                // A program named in [`by_hash`]: as the console runs it. The branches around
                // its wave-wide values are taken by the whole console wave ([`widen`], on the
                // program as it is: no skip is left out, so a wave with no lane left for a
                // region stays out of it as on the console), and the two host waves exchange
                // those values there.
                if by_hash::rule(c) == Some(by_hash::Rule::ConsoleBranches) {
                    let again = lower::with_console_branches(|| widen(c, native, p, true, None));
                    if done(&again) {
                        return again.map(|(shader, _)| shader);
                    }
                }
            }
            if exact_only {
                continue;
            }
            // The program as it is before its other forms: a host wave on
            // its own may leave at an early-out as the console's wave does,
            // so nothing is gained by leaving the early-outs out, and
            // without them the lanes and groups the console drops after a
            // few loads walk every loop on whatever their records hold
            // (CS_Prop_BatchCull and CS_Tree_BatchCull: counts and offsets
            // read from the heap, in loops nested three deep).
            if idiom(p, st) == exact {
                let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
                if done(&local) {
                    return local.map(|(shader, _)| shader);
                }
            }
            for f in &forms {
                if let Some((p, st, io, res)) = f
                    && idiom(p, st) == exact
                {
                    let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
                    if done(&local) {
                        return local.map(|(shader, _)| shader);
                    }
                }
            }
        }
        if !exact_only {
            // Last: every mask and lane read per host wave.
            // (Tidied for the code checker, 2026-12-07: same behaviour.)
            for (p, st, io, res) in forms.iter().flatten() {
                let local = lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res));
                if done(&local) {
                    return local.map(|(shader, _)| shader);
                }
            }
            let local = lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res));
            if done(&local) {
                return local.map(|(shader, _)| shader);
            }
        }
        // Last of all: the per-lane branches around the places still stopped taken as the
        // console takes them, by the whole wave at once ([`widen`]), at two group barriers per
        // such branch, for a program every other form left at 64 lanes. It comes after every
        // other form because it puts group barriers inside branches and loops, and four runs
        // lost the card in a submission of two programs that had just moved to it
        // (`ptfx_CS_lightAtlas_Sprite` and `_Trail`); those programs are taken by an earlier
        // form and never get here. A program left at 64 lanes is refused by a host of 32-lane
        // waves (its pipeline fails, E_INVALIDARG on an RTX 5070), so it never runs either
        // way. On an RTX 5070 this brings `CS_Tiling_Generate_Opaque` and `CS_Visibility` to
        // 32 lanes.
        let deep = deep.get_or_insert_with(|| form(ir::without_skips(p, true)));
        let bases = [
            deep.as_ref().map(|f| &f.0),
            forms[1].as_ref().map(|f| &f.0),
            forms[0].as_ref().map(|f| &f.0),
            Some(p),
        ];
        if let Some(base) = bases.into_iter().flatten().next() {
            let first = std::ptr::eq(base, p).then_some((st, io, res));
            let again = widen(c, native, base, false, first);
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        // Still at 64 lanes: the host refuses the pipeline (E_INVALIDARG) and the program
        // never runs. Once more without the cautious half of the stall guard of
        // `ir::without_skips` (a skip kept in front of any region that reads lanes and has a
        // loop; one in front of a loop that provably never ends for an empty wave stays): with
        // it CS_CalcRasterClassificationListCounts (eae3498e6553afa8) and its two variants
        // (67353810417f6c19, 4e9b58cc637d9272) keep the skip in front of the thread-0 prefix sum
        // over the group's waves (0xfb8 in eae3...), whose two loops are bounded by scalar
        // counters and end on any wave, and an RTX 4070 refused all three.
        if matches!(&original, Ok((_, Some(64)))) {
            if ir::stall_guard_off() {
                ir::note_still_wide();
            } else {
                let (again, wide) =
                    ir::without_stall_guard(|| emit_forms(c, native, p, st, io, res));
                if again.is_ok() && !wide {
                    return again;
                }
            }
        }
    }
    // SCC of a mask operation joined with a scalar test behind a per-lane skip (the 32-lane
    // trace programs), or a scalar descriptor joined there (`lower::Lower::split_join`): right
    // once the wave takes that skip together ([`widen`]; the lowering has named the skipped
    // blocks).
    //
    // `CMAC_WIDEN_SEEDED` on ([`widen_seeded_on`], the default): as vodka (skuza-oss/vodka,
    // GPL-3.0-or-later) b766927 has it ([`widen_seeded`]): the retry starts from the per-lane
    // attempt just made (and makes nothing again where it names no branch to widen), it
    // refuses a group barrier in a widened branch in a group of several console waves
    // ([`BARRIER_IN_WIDE`]), and where it fails for a reason other than the mask itself while
    // the program has edges to thread, each lane's own descriptors wait until the threaded
    // form below has been tried (`deferred_split_joins`) (2026-12-10).
    let seeded = widen_seeded_on();
    let mut deferred_split_joins = false;
    let original = match original {
        Err(ShaderError::Unsupported { offset, what })
            if native.stage == HwStage::Cs && what == lower::LANE_MASK =>
        {
            let initial_needs = lower::take_needs();
            let again = if seeded {
                widen_seeded(
                    c,
                    native,
                    p,
                    (st, io, res),
                    Err(ShaderError::Unsupported { offset, what }),
                    &initial_needs,
                )
            } else {
                let initial_wide = if initial_needs.is_empty() {
                    Vec::new()
                } else {
                    lower::branches_around_of(p, st, res, &initial_needs).unwrap_or_default()
                };
                widen_with(c, native, p, false, initial_wide, Some((st, io, res)))
            };
            match again {
                Ok(_) => again,
                // (vodka b766927: the threaded form first, see above)
                Err(ShaderError::Unsupported { what: w, .. })
                    if seeded
                        && w != lower::LANE_MASK
                        && !threading::constant_edges(p, st).is_empty() =>
                {
                    deferred_split_joins = true;
                    again
                }
                // (a descriptor joined after a per-lane skip: each lane's own, non-uniform,
                // rather than no translation)
                Err(_) => lower::with_split_joins(|| emit_program(c, native, p, st, io, res)),
            }
        }
        other => other,
    };
    let original = original.map(|(shader, _)| shader);
    // Retry unsupported programs only. Threading can separate an unknown
    // register value from its apparent use on a mutually exclusive path.
    if !matches!(original, Err(ShaderError::Unsupported { .. })) {
        return original;
    }
    let edges = threading::constant_edges(p, st);
    if edges.is_empty() {
        return original;
    }
    // (`CMAC_WIDEN_SEEDED` on: vodka b766927's threaded form. A LANE_MASK there is retried
    // wave-wide in a compute program as above, before each lane's own descriptors; and where
    // the threaded form fails, the split joins the retry above deferred are made on the
    // program as it was; 2026-12-10.)
    if seeded {
        let threaded = (|| -> Result<HostShader, ShaderError> {
            let tp = ir::thread_edges(p, &edges)?;
            let tst = structure::structure(&tp)?;
            let tio = io::raise(&tp, native)?;
            let tres = resource::track(&tp, &native.layout, native.stage, Some(&tst))?;
            lower::take_needs();
            let attempt = emit_program(c, native, &tp, &tst, &tio, &tres);
            let tneeds = lower::take_needs();
            let split = || lower::with_split_joins(|| emit_program(c, native, &tp, &tst, &tio, &tres));
            let out = match attempt {
                Err(ShaderError::Unsupported { offset, what }) if what == lower::LANE_MASK => {
                    if native.stage == HwStage::Cs {
                        widen_seeded(
                            c,
                            native,
                            &tp,
                            (&tst, &tio, &tres),
                            Err(ShaderError::Unsupported { offset, what }),
                            &tneeds,
                        )
                        .or_else(|_| split())
                    } else {
                        split()
                    }
                }
                r => r,
            };
            out.map(|(shader, _)| shader)
        })();
        if threaded.is_err() && deferred_split_joins {
            return lower::with_split_joins(|| emit_program(c, native, p, st, io, res))
                .map(|(shader, _)| shader);
        }
        return threaded;
    }
    let p = ir::thread_edges(p, &edges)?;
    let st = structure::structure(&p)?;
    let io = io::raise(&p, native)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
    match emit_program(c, native, &p, &st, &io, &res) {
        // (a descriptor joined after a per-lane skip, as above: each lane's own rather than
        // no translation)
        Err(ShaderError::Unsupported { what, .. }) if what == lower::LANE_MASK => {
            lower::with_split_joins(|| emit_program(c, native, &p, &st, &io, &res))
        }
        r => r,
    }
    .map(|(shader, _)| shader)
}

#[cfg(test)]
thread_local! {
    /// How many branches the last [`widen`] on this thread took wave-wide, for tests.
    pub(super) static WIDENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many widened `emit_program` iterations the last [`widen`] on this thread ran, for
    /// tests. (From vodka, skuza-oss/vodka, GPL-3.0-or-later, b766927; 2026-12-10.)
    pub(super) static WIDEN_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// A test's choice for [`widen_seeded_on`], for its thread only (2026-12-10).
    pub(super) static TEST_WIDEN_SEEDED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `CMAC_WIDEN_SEEDED`: the wave-wide retry of [`emit_forms`] as vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) b766927 has it, which it runs without a switch ([`widen_seeded`]): seeded
/// from the per-lane attempt, a group barrier in a widened branch of a group of several console
/// waves refused ([`BARRIER_IN_WIDE`]), each lane's own descriptors after the threaded form, and
/// the threaded form retried wave-wide. On unless `0` or `off`, as vodka; off, the retry as this
/// tree had it before the port. Part of the shader cache's key ([`crate::SWITCHES`]): it
/// changes what some compute programs translate to. Ours, the switch (2026-12-10). Since the
/// round 5 upstream sync (2026-12-11) the barrier refusal holds with the switch off too: LarpCity
/// (larpcity/larp, GPL-3.0-or-later) #5980 (5abd782a) has it in its own retry.
fn widen_seeded_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_WIDEN_SEEDED.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| widen_seeded_from(std::env::var("CMAC_WIDEN_SEEDED").ok().as_deref()))
}

/// [`widen_seeded_on`] for the switch's value `v` (`None`: unset): on unless `0` or `off`.
fn widen_seeded_from(v: Option<&str>) -> bool {
    !v.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off"))
}

// (Vodka b766927's `BARRIER_IN_WIDE` and `barrier_in_wide` gave way on 2026-12-11 to LarpCity
// #5980's below, which also refuse a group barrier in a loop header a widened region reaches again.)

/// Whether [`widen`] may take `native`'s branches wave-wide at all (what [`widen_with`] asked
/// first, split off as vodka b766927 split it; the same answer; 2026-12-10).
fn widen_can_run(native: &NativeProgram) -> Result<(), ShaderError> {
    const NOT: ShaderError = ShaderError::Unsupported {
        offset: 0,
        what: "wave-wide branches in a thread group of several console waves",
    };
    match native.io {
        // (a program whose waves are the host's meets no one: no barrier, any group; a barrier
        // in a widened region of a group of several waves is refused in the rounds: [`BARRIER_IN_WIDE`];
        // with `CMAC_WIDEN_SEEDED` off too since LarpCity #5980, 2026-12-11)
        crate::native::StageIo::Cs(_) if !(native.wave64 && host_uses_wave32()) => Ok(()),
        crate::native::StageIo::Cs(cs) if cs.threads.iter().product::<u32>() == 64 => Ok(()),
        _ => Err(NOT),
    }
}

/// [`widen`] seeded from an already-run per-lane attempt `first` (`p`'s structure, IO and
/// resources) that failed with `initial` and left `initial_needs`: where those name no branch
/// to widen, `initial` stands (the attempt is not made again); else the rounds start with the
/// branches they name wide and keep the attempt's IO.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, over this tree's [`widen_with`],
/// which already starts from named branches (upstream LarpCity #1769) (2026-12-10).
fn widen_seeded(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    first: (&structure::Structured, &io::Io, &resource::Resources),
    initial: Result<(HostShader, Option<u32>), ShaderError>,
    initial_needs: &[usize],
) -> Result<(HostShader, Option<u32>), ShaderError> {
    widen_can_run(native)?;
    let (st, _, res) = first;
    let wide = if initial_needs.is_empty() {
        Vec::new()
    } else {
        lower::branches_around_of(p, st, res, initial_needs).unwrap_or_default()
    };
    if wide.is_empty() {
        #[cfg(test)]
        {
            WIDENED.set(0);
            WIDEN_PASSES.set(0);
        }
        return initial;
    }
    widen_with(c, native, p, false, wide, Some(first))
}

/// The refusal text of [`BARRIER_IN_WIDE`]. (This and the two below from LarpCity, larpcity/larp,
/// GPL-3.0-or-later, #5980, 5abd782a, by ExzoTikStyle and Kal0s-design; 2026-12-11.)
const BARRIER_IN_WIDE_WHAT: &str =
    "a group barrier in a wave-wide branch in a thread group of several console waves";

/// What [`widen`] stops with for a group barrier in a widened branch's region in a thread group
/// of several console waves.
const BARRIER_IN_WIDE: ShaderError = ShaderError::Unsupported {
    offset: 0,
    what: BARRIER_IN_WIDE_WHAT,
};

/// Whether a group barrier (`s_barrier`) is in a widened branch's region or its loop header
/// reached again from that region. With an indirect exit, any group barrier is considered guarded.
fn barrier_in_wide(
    p: &ir::Program,
    st: &structure::Structured,
    wide: &std::collections::HashSet<usize>,
) -> bool {
    let barrier = |blk: &ir::Block| blk.insts.iter().any(|i| i.name() == "s_barrier");
    if wide.is_empty() || !p.blocks.iter().any(barrier) {
        return false;
    }
    let Some(regions) = lower::branch_regions(st, true) else {
        return true;
    };
    let can_reach = |starts: &[usize], target: usize| -> bool {
        let mut seen = vec![false; st.exits.len()];
        let mut stack = Vec::new();
        for &from in starts {
            match st.exits.get(from) {
                Some(&structure::LaneExit::Jump(t)) => stack.push(t),
                Some(&structure::LaneExit::Branch { taken, not_taken, .. }) => {
                    stack.push(taken);
                    stack.push(not_taken);
                }
                Some(&structure::LaneExit::Indirect) => return true,
                _ => {}
            }
        }
        while let Some(u) = stack.pop() {
            if u == target {
                return true;
            }
            if u >= seen.len() {
                return true;
            }
            if seen[u] {
                continue;
            }
            seen[u] = true;
            match st.exits[u] {
                structure::LaneExit::Jump(t) => stack.push(t),
                structure::LaneExit::Branch { taken, not_taken, .. } => {
                    stack.push(taken);
                    stack.push(not_taken);
                }
                structure::LaneExit::Indirect => return true,
                _ => {}
            }
        }
        false
    };
    regions.into_iter().filter(|(b, _)| wide.contains(b)).any(|(d, region)| {
        region
            .iter()
            .enumerate()
            .any(|(blk, &inside)| inside && p.blocks.get(blk).is_some_and(barrier))
            || (p.blocks.get(d).is_some_and(barrier)
                && (region.get(d).copied().unwrap_or(true) || {
                    let starts: Vec<usize> = (0..st.exits.len())
                        .filter(|&b| b == d || region.get(b).copied().unwrap_or(true))
                        .collect();
                    can_reach(&starts, d)
                }))
    })
}

/// `p` (a console wave64 compute program on a host of 32-lane waves) with the per-lane
/// branches around its cross-lane code taken wave-wide ([`structure::structure_wide`]): the
/// lowering names the blocks where the two host waves must meet and could not
/// (`lower::take_needs`), the branches whose regions hold them are widened, and so on until
/// it translates or a branch cannot be widened. Only where a thread group is one console
/// wave: with several, the waves of a group would decide differently and a barrier inside
/// such a branch would wait for threads that never come.
///
/// A program whose console waves are the host's (the first arm of [`widen_can_run`]) is taken
/// wave-wide in a group of several waves too: each wave then takes a widened branch on its
/// own, as the console's waves do, and nothing has the waves meet. That holds only while no
/// group barrier (`s_barrier`) stands in a widened branch's region or a loop header it can
/// reach again. A wave that skips the region or exits the loop could leave the others waiting.
/// Widening then stops with [`BARRIER_IN_WIDE`] and `emit_forms` tries the program's other forms.
/// (Vodka b766927's check, with `CMAC_WIDEN_SEEDED` on, until 2026-12-11; since then LarpCity
/// #5980's, whatever the switch says.)
///
/// `per_lane_resources`: the resources are tracked on the per-lane form of the program
/// instead of the widened one. A waterfall loop is proven on what a lane knows where it
/// enters the loop ([`resource::track`]); inside a widened branch a lane knows nothing of
/// its own EXEC bit, the proof fails, and the loop's first-lane read would be exchanged
/// between the host waves inside a loop each lane leaves on its own. The loop is the same
/// console code either way: a lane in EXEC is served on the pass that reads its own value,
/// and a lane outside EXEC (which the per-lane form does not bring there) has every
/// instruction of the loop masked off and leaves after one pass.
fn widen(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    per_lane_resources: bool,
    first: Option<(&structure::Structured, &io::Io, &resource::Resources)>,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    widen_with(c, native, p, per_lane_resources, Vec::new(), first)
}

/// [`widen`], with the branches of `initial_wide` wide from the first round on (stopping with
/// [`BARRIER_IN_WIDE`] on the first round too when one holds a group barrier in a group of
/// several console waves). `first`: the caller's structure, IO and resources of `p`
/// (`structure(p)`, no branch wide), taken for the first round when it has none wide rather
/// than made again.
fn widen_with(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    per_lane_resources: bool,
    initial_wide: Vec<usize>,
    first: Option<(&structure::Structured, &io::Io, &resource::Resources)>,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    // (split off as [`widen_can_run`], unchanged, 2026-12-10)
    widen_can_run(native)?;
    let seeded = widen_seeded_on();
    // (vodka b766927, with `CMAC_WIDEN_SEEDED`: a group of several console waves, where a
    // group barrier in a widened region is refused below; 2026-12-10)
    let several_waves = match native.io {
        crate::native::StageIo::Cs(cs) => {
            cs.threads.iter().product::<u32>() > if native.wave64 { 64 } else { 32 }
        }
        _ => false,
    };
    #[cfg(test)]
    let mut passes = 0usize;
    // (LarpCity #5980, 2026-12-11: no count of an earlier call is left where this one stops.)
    #[cfg(test)]
    WIDENED.set(0);
    let mut wide: std::collections::HashSet<usize> = initial_wide.into_iter().collect();
    let per_lane = if per_lane_resources {
        let st = structure::structure(p)?;
        Some(resource::track(p, &native.layout, native.stage, Some(&st))?)
    } else {
        None
    };
    // (with `CMAC_WIDEN_SEEDED`, vodka b766927: the caller's IO of `p` serves every round,
    // its first wide or not, as `io::raise` of `p` is the same whichever branch is wide;
    // 2026-12-10)
    let caller_io = first.filter(|_| seeded).map(|(_, io, _)| io);
    // (a first round with no branch wide is `structure(p)`: the caller's, when it has it)
    let mut first = first.filter(|_| !per_lane_resources && wide.is_empty());
    // `io::raise` of `p` (no branch made wide changes it), raised where the first round
    // without the caller's asks for it and kept for every round after.
    let mut raised: Option<io::Io> = None;
    loop {
        #[cfg(test)]
        {
            passes += 1;
        }
        let (made_st, tracked);
        let (st, io, res) = match first.take() {
            Some(f) => f,
            None => {
                made_st = structure::structure_wide(p, &wide)?;
                if raised.is_none() && caller_io.is_none() {
                    raised = Some(io::raise(p, native)?);
                }
                let made_io = match caller_io {
                    Some(io) => io,
                    None => raised.as_ref().expect("raised above"),
                };
                let res = match &per_lane {
                    Some(res) => res,
                    None => {
                        tracked = resource::track(p, &native.layout, native.stage, Some(&made_st))?;
                        &tracked
                    }
                };
                (&made_st, made_io, res)
            }
        };
        // 2026-12-11 (round 5 upstream sync): from LarpCity (larpcity/larp, GPL-3.0-or-later) #5980
        // (5abd782a, by ExzoTikStyle): a group barrier in a widened region of a group of several console
        // waves, or in a loop header such a region reaches again, is refused whatever
        // `CMAC_WIDEN_SEEDED` says (vodka b766927 had the region check with the switch on only).
        if several_waves && barrier_in_wide(p, st, &wide) {
            #[cfg(test)]
            WIDENED.set(0);
            return Err(BARRIER_IN_WIDE);
        }
        lower::take_needs();
        let r = emit_program(c, native, p, st, io, res);
        let needs = lower::take_needs();
        // (or translated for 64-lane waves still: shared memory read and written where not
        // every lane runs, whose blocks the lowering names too)
        let stuck = matches!(&r, Err(ShaderError::Unsupported { what, .. })
                if lower::needs_every_lane(what) || *what == lower::LANE_MASK && !needs.is_empty())
            || matches!(&r, Ok((_, Some(64)))) && !needs.is_empty();
        if !stuck {
            // The console-wave form ([`lower::with_made`]) gives every thread the console
            // wave's scalars only if none written where some lanes run is read where the
            // others run too (a thread that skipped the writer would hold another value):
            // refused otherwise.
            if lower::made_on() && r.is_ok() {
                let escapes = lower::scalar_escapes(p, st);
                if escapes.is_none_or(|e| !e.is_empty()) {
                    return Err(ShaderError::Unsupported {
                        offset: 0,
                        what: "a scalar written where some lanes run, read where the others run",
                    });
                }
            }
            #[cfg(test)]
            {
                WIDENED.set(wide.len());
                WIDEN_PASSES.set(passes);
            }
            return r;
        }
        let more: Vec<usize> = lower::branches_around_of(p, st, res, &needs)
            .unwrap_or_default()
            .into_iter()
            .filter(|b| !wide.contains(b))
            .collect();
        if more.is_empty() {
            #[cfg(test)]
            {
                WIDENED.set(wide.len());
                WIDEN_PASSES.set(passes);
            }
            return r;
        }
        wide.extend(more);
    }
}

/// The bits of a corner's vertex index in a mesh primitive export. The hardware's export
/// gives each corner ten bits: a 9-bit index and above it the corner's edge flag (bits 9,
/// 19 and 29), which is no part of the index. `CMAC_MESH_EDGE_FLAGS=1` reads it so;
/// without it all ten bits are taken as the index, and a primitive with an edge flag set
/// names a vertex past the declared count and is culled.
fn corner_index_mask() -> u32 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("CMAC_MESH_EDGE_FLAGS").is_some_and(|v| v == "1")) {
        0x1FF
    } else {
        0x3FF
    }
}

/// A console wave64 compute program for a host of 32-lane waves, exact and without a group
/// barrier in its body: the program as the console runs it, each host thread running two
/// console lanes.
///
/// Every branch on a lane mask is taken by the whole wave ([`structure::structure_wide`]
/// with all of them), so the lanes of a wave stay together from the first instruction to the
/// last as on the console, EXEC is a guard on each vector instruction, and a scalar register
/// holds the wave's one value. Lowered as for a host of 64-lane waves, that is the console's
/// program lane for lane. [`lower::with_lane_pairs`] then gives each host thread lanes `n` and
/// `n + 32` of a console wave: a host wave of 32 holds all 64, and a ballot, a reduction, a
/// first-lane read is the console wave's without anything crossing between host waves.
///
/// For a thread group of whole console waves that uses no group memory (the console waves of
/// a group then share nothing; each is a host wave of the group's `threads / 2` host
/// threads).
fn lane_pairs(c: &Container, native: &NativeProgram, p: &ir::Program) -> Result<(HostShader, Option<u32>), ShaderError> {
    let per_lane = structure::structure(p)?;
    let wide: std::collections::HashSet<usize> =
        (0..p.blocks.len()).filter(|&b| per_lane.wave_any.get(b).copied().flatten().is_some()).collect();
    let st = structure::structure_wide(p, &wide)?;
    let io = io::raise(p, native)?;
    let res = resource::track(p, &native.layout, native.stage, Some(&st))?;
    lower::take_needs();
    let r = lower::with_lane_pairs(|| emit_program(c, native, p, &st, &io, &res));
    lower::take_needs();
    r
}

/// The translated program, and the wave size it requires of the host.
fn emit_program(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    let sig = |fourcc| -> Result<Vec<container::SigElement>, ShaderError> {
        match c.part(fourcc) {
            Some(part) => signature(part.data),
            None => Ok(Vec::new()),
        }
    };
    let pixel = native.stage == HwStage::Ps;
    let mut inputs = sig(FourCC::ISG1)?;
    let mut outputs = sig(FourCC::OSG1)?;
    // Interpolation as the console container's PSV0 declares it, falling back
    // to DXC's defaults when no PSV0 is present; pixel inputs that are read
    // also get the mode their barycentrics say.
    let psv_modes = c
        .part(FourCC::PSV0)
        .and_then(|p| psv_interps(p.data, pixel));
    let interpolated = if pixel { &mut inputs } else { &mut outputs };
    for e in interpolated {
        let from_psv = psv_modes.as_ref().and_then(|m| {
            let key = match e.row {
                Some(r) => (true, r, e.col, 0),
                None => (false, 0, 0, e.kind),
            };
            m.get(&key).copied().filter(|&mode| mode != 0)
        });
        e.interp = from_psv.unwrap_or(match (e.kind, e.comp) {
            (3, _) => 4,
            // Constant, as DXC declares it (the AMD compiler crashed on a
            // front face without a mode).
            (13, _) => 1,
            // Until a read says which mode (`lower`).
            (28, _) => 2,
            (0 | 6 | 7, 9) => 2,
            (0, _) => 1,
            _ => 0,
        });
    }
    // With a conservative depth output (SV_DepthLessEqual, GreaterEqual) DXIL
    // wants the position centroid (or per sample), as DXC declares it then.
    if pixel && outputs.iter().any(|e| matches!(e.kind, 18 | 19)) {
        for e in inputs.iter_mut().filter(|e| e.kind == 3) {
            if !matches!(e.interp, 5 | 7) {
                e.interp = 5;
            }
        }
    }
    // Per-primitive outputs are constant. The console never exports a
    // primitive id or cull flag a mesh shader writes (it culls with the
    // primitive export), so those rows are left out.
    let mut prims = sig(FourCC::PSG1)?;
    prims.retain(|e| !matches!(e.kind, 10 | 30));
    for e in &mut prims {
        e.interp = 1;
    }
    // A mesh group's id arrives multiplied by max(threads, vertices,
    // primitives) (the code divides by that); the thread count is in PSV0
    // from runtime info version 2 on.
    // shortcut: older containers fall back to the group's lane count, right
    // when the HLSL group fills its waves (the title's do).
    let mesh_stride = match &native.io {
        crate::native::StageIo::Ms(ms) => {
            let psv = c.part(FourCC::PSV0).map(|p| p.data);
            let threads = psv
                .filter(|d| crate::dxbc::u32_at(d, 0).is_ok_and(|n| n >= 48))
                .and_then(|d| crate::dxbc::u32_at(d, 4 + 36).ok());
            threads.map_or(ms.threads, |t| {
                t.max(ms.max_vertices).max(ms.max_primitives)
            })
        }
        _ => 0,
    };
    let parts = lower::Parts {
        native,
        p,
        st,
        io,
        res,
        inputs,
        outputs,
        prims,
        mesh_stride,
    };
    let mut l = lower::with_idle_lds_reads(by_hash::idle_lds_reads(c), || lower::lower(&parts))?;
    // (From vodka b766927, after GIMZZY: this attempt's 16-bit narrowings, kept for
    // [`f16native::settle`] if its module is the one that stands; 2026-12-10.)
    f16native::attempt(&l.dxil, std::mem::take(&mut l.f16_sites));
    let wave_size = l.wave_size;
    let shader = HostShader {
        stage: native.stage,
        dxil: l.dxil,
        user_data: l.user_data,
        static_samplers: l
            .samplers
            .iter()
            .enumerate()
            .map(|(n, &w)| {
                let mut s = StaticSampler::from_words(w);
                if l.cmp_samplers >> n & 1 != 0 {
                    s.filter |= 0x80;
                    // cmac-key:added-begin
                    // (2026-12-19: `CMAC_CMP_SAMPLER_FIX`, `sampler::cmp_sampler_fix`.)
                    if sampler::cmp_sampler_fix() {
                        s.compare_in();
                    }
                    // cmac-key:added-end
                }
                s
            })
            .collect(),
        samplers: l.samplers,
        root_cbvs: l.root_cbvs,
        root_srvs: l.root_srvs,
        root_uavs: l.root_uavs,
        root_indexed_views: res.root_indexed_views.clone(),
        half_views: l.half_views,
        half_accesses: l.half_accesses,
        lds_meetings: l.lds_meetings,
        constant_reads: l.constant_reads,
        slot_views: l.slot_views,
        // cmac-key:added-begin
        promoted: l.promoted,
        // cmac-key:added-end
    };
    Ok((shader, wave_size))
}

/// Per-element interpolation modes from a console container's `PSV0` part,
/// keyed by `(allocated, row, col, unallocated_kind)`.
fn psv_interps(
    d: &[u8],
    inputs: bool,
) -> Option<std::collections::HashMap<(bool, u32, u8, u8), u8>> {
    use crate::dxbc::u32_at;
    let info_sz = u32_at(d, 0).ok()? as usize;
    if info_sz < 36 || 4 + info_sz > d.len() {
        return None;
    }
    let in_el = usize::from(*d.get(4 + 28)?);
    let out_el = usize::from(*d.get(4 + 29)?);
    let mut pos = 4 + info_sz;
    let res_cnt = u32_at(d, pos).ok()? as usize;
    pos += 4;
    if res_cnt > 0 {
        let res_sz = u32_at(d, pos).ok()? as usize;
        pos = pos.checked_add(4)?.checked_add(res_cnt.checked_mul(res_sz)?)?;
    }
    let str_len = u32_at(d, pos).ok()? as usize;
    pos = pos.checked_add(4)?.checked_add(str_len)?;
    let idx_cnt = u32_at(d, pos).ok()? as usize;
    pos = pos.checked_add(4)?.checked_add(idx_cnt.checked_mul(4)?)?;
    if pos >= d.len() {
        return Some(std::collections::HashMap::new());
    }
    let el_sz = u32_at(d, pos).ok()? as usize;
    pos += 4;
    if el_sz < 14 {
        return None;
    }
    let (start, count) = if inputs { (0, in_el) } else { (in_el, out_el) };
    let end = start.checked_add(count)?;
    if pos.checked_add(end.checked_mul(el_sz)?)? > d.len() {
        return None;
    }
    let mut out = std::collections::HashMap::with_capacity(count);
    for k in start..end {
        let e = &d[pos + k * el_sz..pos + (k + 1) * el_sz];
        let alloc = e[10] >> 6 & 1 != 0;
        let key = if alloc {
            (true, u32::from(e[9]), (e[10] >> 4) & 3, 0)
        } else {
            (false, 0, 0, e[11])
        };
        out.insert(key, e[13]);
    }
    Some(out)
}

/// The rows of an `ISG1`/`OSG1` part.
fn signature(part: &[u8]) -> Result<Vec<container::SigElement>, ShaderError> {
    use crate::dxbc::u32_at;
    let count = u32_at(part, 0)? as usize;
    let base = u32_at(part, 4)? as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let at = base + 32 * i;
        let name_at = u32_at(part, at + 4)? as usize;
        let name = part
            .get(name_at..)
            .and_then(|s| s.split(|&b| b == 0).next())
            .ok_or(ShaderError::Malformed("signature name out of bounds"))?;
        let mask = *part
            .get(at + 24)
            .ok_or(ShaderError::Malformed("truncated"))?;
        if u32_at(part, at + 28)? != 0 {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "a minimum-precision signature element",
            });
        }
        if u32_at(part, at)? != 0 {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "a signature element of another stream",
            });
        }
        let kind = match u32_at(part, at + 12)? {
            0 => 0,
            1 => 3,
            2 => 6,
            3 => 7,
            4 => 4,
            5 => 5,
            6 => 1,
            7 => 10,
            8 => 2,
            9 => 13,
            10 => 12,
            64 => 16,
            65 => 17,
            66 => 14,
            67 => 19,
            68 => 18,
            69 => 20,
            70 => 15,
            23 => 28, // barycentrics
            25 => 30, // cull primitive
            _ => {
                return Err(ShaderError::Unsupported {
                    offset: 0,
                    what: "a system value in the signature",
                });
            }
        };
        // 16-bit elements are declared 32-bit; reading or writing one
        // converts (16-bit values travel packed on the console).
        let raw = u32_at(part, at + 16)?;
        let comp = match (kind, raw) {
            // DXIL declares the front face a uint (the validator insists).
            (13, _) => 5,
            (_, 1 | 4) => 5,
            (_, 2 | 5) => 4,
            (_, 3 | 6) => 9,
            (_, c) => {
                return Err(ShaderError::Unsupported {
                    offset: 0,
                    what: match c {
                        0 => "a signature element of unknown type",
                        _ => "a 64-bit signature element",
                    },
                });
            }
        };
        let register = u32_at(part, at + 20)?;
        out.push(container::SigElement {
            name: String::from_utf8_lossy(name).into_owned(),
            index: u32_at(part, at + 8)?,
            kind,
            comp,
            interp: 0,
            row: (register != u32::MAX).then_some(register),
            col: mask.trailing_zeros().min(3) as u8,
            cols: mask.count_ones().max(1) as u8,
            usage: 0,
            half: (4..=6).contains(&raw),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod no_live_quads_tests {
    use super::{NoLiveQuads, parse_no_live_quads, read_no_live_quads};

    const A: u64 = 0xc10e_7d95_d826_6d2a;
    const B: u64 = 0x43fc_2af1_f709_20f1;

    #[test]
    fn unset_takes_every_program_on_an_amd_host_and_none_on_another() {
        for unset in [None, Some(""), Some("  ")] {
            let asked = parse_no_live_quads(unset);
            assert_eq!(asked, NoLiveQuads::ByHost);
            assert!(asked.takes(true, A));
            assert!(!asked.takes(false, A));
        }
    }

    #[test]
    fn off_takes_none_and_all_takes_every_program_whatever_the_host() {
        for off in ["0", "off", "none", " OFF ", "false", "No"] {
            let asked = parse_no_live_quads(Some(off));
            assert_eq!(asked, NoLiveQuads::None, "{off:?}");
            assert!(!asked.takes(true, A) && !asked.takes(false, A));
        }
        for all in ["1", "on", "all", "All", "true", " YES "] {
            let asked = parse_no_live_quads(Some(all));
            assert_eq!(asked, NoLiveQuads::All, "{all:?}");
            assert!(asked.takes(true, A) && asked.takes(false, A));
        }
    }

    #[test]
    fn a_list_takes_the_programs_it_names_only_on_any_host() {
        let asked = parse_no_live_quads(Some(" C10E7D95D8266D2A , 43fc2af1f70920f1,c10e7d95d8266d2a,"));
        assert_eq!(asked, NoLiveQuads::Named(vec![B, A]));
        for amd in [false, true] {
            assert!(asked.takes(amd, A) && asked.takes(amd, B));
            assert!(!asked.takes(amd, A + 1));
        }
    }

    #[test]
    fn a_value_that_is_no_list_of_hashes_is_as_unset() {
        for bad in ["maybe", "c10e7d95", "c10e7d95d8266d2a,xyz", "c10e7d95d8266d2a;43fc2af1f70920f1", ",", "0,c10e7d95d8266d2a"] {
            assert_eq!(parse_no_live_quads(Some(bad)), NoLiveQuads::ByHost, "{bad:?}");
        }
    }

    #[test]
    fn hashes_may_be_written_with_0x() {
        let asked = parse_no_live_quads(Some("0xc10e7d95d8266d2a, 0X43FC2AF1F70920F1"));
        assert_eq!(asked, NoLiveQuads::Named(vec![B, A]));
        assert_eq!(parse_no_live_quads(Some("0XC10E7D95D8266D2A")), NoLiveQuads::Named(vec![A]));
        // Still 16 digits after the prefix.
        assert_eq!(parse_no_live_quads(Some("0xc10e7d95")), NoLiveQuads::ByHost);
        assert_eq!(parse_no_live_quads(Some("0x0c10e7d95d8266d2a")), NoLiveQuads::ByHost);
    }

    #[test]
    fn all_in_a_list_takes_every_program() {
        for all in ["all,c10e7d95d8266d2a", "c10e7d95d8266d2a, ALL", "yes,0x43fc2af1f70920f1", "all,xyz"] {
            let asked = parse_no_live_quads(Some(all));
            assert_eq!(asked, NoLiveQuads::All, "{all:?}");
            assert!(asked.takes(false, A) && asked.takes(true, B));
        }
    }

    #[test]
    fn the_entries_not_read_are_named_as_written() {
        let read = |value: &str| read_no_live_quads(Some(value)).1;
        assert_eq!(read("c10e7d95d8266d2a, XYZ ,c10e7d95"), ["XYZ", "c10e7d95"]);
        assert_eq!(read("all,Junk"), ["Junk"]);
        assert_eq!(read("0,c10e7d95d8266d2a"), ["0"]);
        // A word, a list of hashes or nothing leaves nothing unread.
        for read_all in ["", "0", "true", "all,c10e7d95d8266d2a", "0xc10e7d95d8266d2a,", ","] {
            assert!(read(read_all).is_empty(), "{read_all:?}");
        }
        assert!(read_no_live_quads(None).1.is_empty());
    }

    /// The cache's key holds the switch only where it takes a program, and one spelling of
    /// each choice: a host or run it changes nothing for keeps the translations it has, and
    /// one it changes something for is never served the other form's.
    #[test]
    fn the_cache_key_differs_exactly_where_the_translations_do() {
        let key = |value: Option<&str>, amd: bool| parse_no_live_quads(value).key(amd);
        // As before the switch: another vendor's host with it unset or off, an AMD host with it off.
        assert_eq!(key(None, false), None);
        assert_eq!(key(Some("0"), false), None);
        assert_eq!(key(Some("0"), true), None);
        // An AMD host's default is `all`, and is keyed as `all` asked for is.
        assert_eq!(key(None, true).as_deref(), Some("all"));
        assert_eq!(key(Some("ALL"), false), key(None, true));
        assert_eq!(key(Some("1"), true), key(None, true));
        assert_eq!(key(Some("yes"), false), key(None, true));
        assert_eq!(key(Some("all,c10e7d95d8266d2a"), false), key(None, true));
        // A list is keyed by its programs, however it is written.
        let list = key(Some("c10e7d95d8266d2a,43fc2af1f70920f1"), true);
        assert_eq!(list.as_deref(), Some("43fc2af1f70920f1,c10e7d95d8266d2a"));
        assert_eq!(key(Some(" 43FC2AF1F70920F1 ,c10e7d95d8266d2a, 43fc2af1f70920f1"), false), list);
        assert_eq!(key(Some("0x43fc2af1f70920f1,0XC10E7D95D8266D2A"), false), list);
        assert_ne!(list, key(Some("all"), true));
        assert_ne!(key(Some("c10e7d95d8266d2a"), true), list);
        // What is keyed takes programs, and what is not keyed takes none.
        for value in [None, Some("0"), Some("all"), Some("c10e7d95d8266d2a"), Some("junk")] {
            for amd in [false, true] {
                let asked = parse_no_live_quads(value);
                let takes_some = asked.takes(amd, A) || asked.takes(amd, B);
                assert_eq!(asked.key(amd).is_some(), takes_some, "{value:?} amd={amd}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::loop_report_enabled;
    use std::ffi::OsStr;

    fn enabled(value: &str) -> bool {
        loop_report_enabled(Some(OsStr::new(value)))
    }

    #[test]
    fn loop_report_is_disabled_only_by_trimmed_zero() {
        // Unset, and the literal `0` -- with the trailing space cmd keeps
        // (`set CMAC_LOOP_REPORT=0 && ...` stores `"0 "`) gone -- disable.
        assert!(!loop_report_enabled(None), "unset");
        for value in ["0", "0 ", " 0", " 0\r"] {
            assert!(!enabled(value), "{value:?} should disable the loop report");
        }
        // Any other set value enables it, as documented -- the literal `0`
        // is the only off word here, so even `off` and the empty value do.
        for value in ["1", "", "00", "0 0", "off"] {
            assert!(enabled(value), "{value:?} should enable the loop report");
        }
    }

    #[cfg(unix)]
    #[test]
    fn loop_report_is_enabled_by_a_value_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        // Not the literal `0`, so it enables, as any other set value does.
        assert!(loop_report_enabled(Some(OsStr::from_bytes(b"0\xFF"))));
    }

    #[cfg(windows)]
    #[test]
    fn loop_report_is_enabled_by_a_value_that_is_not_utf16_text() {
        use std::os::windows::ffi::OsStringExt;
        // `0` with a lone surrogate in it: not the literal `0`, so it
        // enables, as any other set value does.
        let value = std::ffi::OsString::from_wide(&[0x30, 0xD800]);
        assert!(loop_report_enabled(Some(&value)));
    }
}

/// The wave-wide retry ([`widen`]) of SCC of a mask operation joined with a scalar test behind a
/// per-lane skip (`lower.rs`: "SCC of a mask operation ... joined with a scalar test"), in thread
/// groups of one console wave and of several, with and without a group barrier in the skipped
/// region.
// From LarpCity (larpcity/larp, GPL-3.0-or-later) #5980 (5abd782a), its tests; named
// `widen_barrier_tests` here, as this tree's `widen_tests` (vodka b766927's) is a file of its own
// (2026-12-11, round 5 upstream sync).
#[cfg(test)]
mod widen_barrier_tests {
    use super::{HostShader, ShaderError};
    use crate::native::{
        ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo,
        UsedResource,
    };
    use crate::{io, ir, resource, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;
    const S_BARRIER: u32 = 0xBF8A_0000;
    const VCC_LO: u32 = 106;
    const EXEC_LO: u32 = 126;

    /// SOP1 `s_mov_b32 sdst, src0`.
    const fn s_mov_b32(sdst: u32, src0: u32) -> u32 {
        0xBE80_0000 | sdst << 16 | 0x03 << 8 | src0
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], 0`.
    const fn s_load_dwordx4(dst: u32, base: u32) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | dst << 6 | (base >> 1), 125 << 25]
    }

    /// The per-lane skip around a mask operation whose SCC ("some lane is left") is read after
    /// the join, as the compiler writes it: `v_cmp_eq_u32 vcc, 0, v0` (lane 0), `s_and_saveexec`
    /// into `s[20..]` (its SCC, no lane, is what the skip brings), `s_cbranch_execz` over the
    /// region, in the region `s_and` of VCC and EXEC into `s[22..]` (its SCC: some lane), then
    /// `s_cselect_b32 s23, 1, 0` after the join, EXEC restored, and `v0 = s23`. `barrier`: an
    /// `s_barrier` in the region after the `s_and`.
    fn scc_after_skip(wave64: bool, barrier: bool) -> Vec<u32> {
        let (saveexec, and, or) = if wave64 {
            (0x24, 0x0F, 0x11)
        } else {
            (0x3C, 0x0E, 0x10)
        };
        let mut body = vec![
            // v_cmp_eq_u32 vcc, 0, v0
            0x7C00_0000 | 0xC2 << 17 | 128,
            // s_and_saveexec s20, vcc
            0xBE80_0000 | 20 << 16 | saveexec << 8 | VCC_LO,
            // s_cbranch_execz over the region
            0xBF80_0000 | 8 << 16 | (1 + u32::from(barrier)),
            // s_and s22, vcc, exec
            0x8000_0000 | and << 23 | 22 << 16 | EXEC_LO << 8 | VCC_LO,
        ];
        if barrier {
            body.push(S_BARRIER);
        }
        body.extend([
            // s_cselect_b32 s23, 1, 0
            0x8000_0000 | 0x0A << 23 | 23 << 16 | 128 << 8 | 129,
            // s_or exec, exec, s20
            0x8000_0000 | or << 23 | EXEC_LO << 16 | 20 << 8 | EXEC_LO,
            // v_mov_b32 v0, s23
            0x7E00_0000 | 0x001 << 9 | 23,
        ]);
        body
    }

    /// A loop that shrinks EXEC on each backedge, with a barrier in its header or at its exit.
    fn scc_in_loop(wave64: bool, barrier_in_header: bool) -> Vec<u32> {
        let mov = if wave64 { 0x04 } else { 0x03 };
        let and = if wave64 { 0x0F } else { 0x0E };
        let inner = scc_after_skip(wave64, false);
        let mut body = vec![
            // Save the original EXEC in s[24..].
            0xBE80_0000 | 24 << 16 | mov << 8 | EXEC_LO,
        ];
        let header = body.len();
        if barrier_in_header {
            body.push(S_BARRIER);
        }
        // s_cbranch_execz to the exit, past the inner skip, the EXEC update and the backedge.
        body.push(0xBF88_0000 | (inner.len() as u32 + 3));
        body.extend(inner);
        body.extend([
            // v_cmp_eq_u32 vcc, 1, v0; s_and exec, vcc, exec
            0x7C00_0000 | 0xC2 << 17 | 129,
            0x8000_0000 | and << 23 | EXEC_LO << 16 | EXEC_LO << 8 | VCC_LO,
        ]);
        // s_branch back to the header.
        let backedge = header as i32 - (body.len() as i32 + 1);
        body.push(0xBF82_0000 | u32::from(backedge as u16));
        // Restore the original EXEC at reconvergence.
        body.push(0xBE80_0000 | EXEC_LO << 16 | mov << 8 | 24);
        if !barrier_in_header {
            body.push(S_BARRIER);
        }
        body
    }

    struct Built {
        native: NativeProgram,
        p: ir::Program,
        st: structure::Structured,
        res: resource::Resources,
        io: io::Io,
    }

    fn empty_container() -> crate::dxbc::Container<'static> {
        crate::dxbc::Container {
            digest: [0; 16],
            version: (0, 0),
            size: 0,
            parts: Vec::new(),
            raw: &[],
        }
    }

    fn build_fixture(body: &[u32], threads: u32, wave64: bool) -> Built {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.extend_from_slice(body);
        // buffer_store_dword v0, off, s[8:11], 0
        words.extend([0x38 << 26 | 0x1C << 18, 0x80 << 24 | (8 >> 2) << 16]);
        words.push(S_ENDPGM);
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64,
            vgprs: 8,
            layout: vec![
                RootParam {
                    root: RootType::Constants,
                    table_offset_dwords: 0,
                    sgprs: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                RootParam {
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 4,
                    slot: 1,
                },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo {
                rsrc2: 5 << 1,
                threads: [threads, 1, 1],
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))
            .expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        Built { native, p, st, res, io }
    }

    fn validate_dxil(dxil: &[u8]) {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        static VALIDATED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let default = super::validator::Validator::default_path();
        match super::validator::Validator::load(default.as_deref()) {
            Ok(mut v) => {
                let mut copy = dxil.to_vec();
                v.validate(&mut copy).expect("DXIL validation failed");
                let count = VALIDATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                LOGGED.call_once(|| {
                    eprintln!("widen_tests: dxil.dll validator loaded and active (check #{count})");
                });
            }
            Err(err) => {
                assert!(
                    !(cfg!(windows) && default.is_some()),
                    "dxil.dll exists at {default:?} but Validator::load failed: {err}",
                );
            }
        }
    }

    fn with_host_wave32<T>(host_wave32: bool, f: impl FnOnce() -> T) -> T {
        struct Restore(Option<bool>);
        impl Drop for Restore {
            fn drop(&mut self) {
                super::lower::TEST_HOST_WAVE32.set(self.0);
            }
        }
        let _restore = Restore(super::lower::TEST_HOST_WAVE32.replace(Some(host_wave32)));
        f()
    }

    /// Translates `body` in a group of `threads` as [`super::emit`] does, its retries included.
    fn emitted(body: &[u32], threads: u32, wave64: bool) -> Result<HostShader, ShaderError> {
        let b = build_fixture(body, threads, wave64);
        let c = empty_container();
        super::WIDENED.set(0);
        let shader = super::emit(&c, &b.native, &b.p, &b.st, &b.io, &b.res)?;
        validate_dxil(&shader.dxil);
        Ok(shader)
    }

    /// Calls [`super::widen`] directly (`initial_wide = []`).
    fn widened(body: &[u32], threads: u32, wave64: bool) -> Result<HostShader, ShaderError> {
        let b = build_fixture(body, threads, wave64);
        let c = empty_container();
        super::WIDENED.set(0);
        let (shader, _) =
            super::widen(&c, &b.native, &b.p, false, Some((&b.st, &b.io, &b.res)))?;
        validate_dxil(&shader.dxil);
        Ok(shader)
    }

    /// Derives the initial widening set the same way as `emit_forms`.
    fn initial_wide(c: &crate::dxbc::Container<'_>, b: &Built) -> Vec<usize> {
        super::lower::take_needs();
        let initial = super::emit_program(c, &b.native, &b.p, &b.st, &b.io, &b.res);
        assert!(
            matches!(
                &initial,
                Err(ShaderError::Unsupported { what, .. }) if *what == super::lower::LANE_MASK
            ),
            "expected LANE_MASK before seeded widen, got {:?}",
            initial.map(|_| "translated"),
        );
        let initial_needs = super::lower::take_needs();
        assert!(!initial_needs.is_empty(), "LANE_MASK produced no initial_needs");
        let initial_wide =
            super::lower::branches_around_of(&b.p, &b.st, &b.res, &initial_needs)
                .unwrap_or_default();
        assert!(!initial_wide.is_empty(), "no branches around initial_needs");
        initial_wide
    }

    /// Calls [`super::widen_with`] directly with a seeded branch set.
    fn widened_seeded(body: &[u32], threads: u32, wave64: bool) -> Result<HostShader, ShaderError> {
        let b = build_fixture(body, threads, wave64);
        let c = empty_container();
        let initial_wide = initial_wide(&c, &b);
        super::WIDENED.set(0);
        let (shader, _) = super::widen_with(
            &c,
            &b.native,
            &b.p,
            false,
            initial_wide,
            Some((&b.st, &b.io, &b.res)),
        )?;
        validate_dxil(&shader.dxil);
        Ok(shader)
    }

    type Translate = fn(&[u32], u32, bool) -> Result<HostShader, ShaderError>;

    const ENTRY_POINTS: [(&str, Translate); 3] =
        [("emit", emitted), ("widen", widened), ("widen_with", widened_seeded)];

    /// The test program is the case the retry is for: SCC of a mask operation
    /// ([`structure::Structured::scc_some`]) joined behind the per-lane skip.
    #[test]
    fn the_test_program_joins_an_scc_of_a_mask_operation() {
        let body = scc_after_skip(false, false);
        let p = {
            let mut words = vec![s_mov_b32(5, 0x80)];
            words.extend_from_slice(&s_load_dwordx4(8, 4));
            words.extend_from_slice(&body);
            words.push(S_ENDPGM);
            words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()
        };
        let p = ir::build(&p, false, 8).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        assert!(!st.scc_some.is_empty(), "no SCC of a mask operation in the test program");
    }

    /// In a group of one console wave the retry takes the skip wave-wide and the program
    /// translates, a barrier in the region or not (the whole group is the wave, which enters or
    /// does not).
    #[test]
    fn an_scc_join_in_a_group_of_one_wave_is_taken_wave_wide() {
        for host_wave32 in [false, true] {
            with_host_wave32(host_wave32, || {
                for (threads, wave64) in [(32, false), (64, true)] {
                    for barrier in [false, true] {
                        let body = scc_after_skip(wave64, barrier);
                        for (entry, translate) in ENTRY_POINTS {
                            let result = translate(&body, threads, wave64);
                            assert_eq!(
                                super::WIDENED.get(),
                                1,
                                "host_wave32 {host_wave32}, {entry}, {threads} threads, wave64 {wave64}, barrier {barrier}",
                            );
                            assert!(
                                result.is_ok(),
                                "host_wave32 {host_wave32}, {entry}, {threads} threads, wave64 {wave64}, barrier {barrier}: {:?}",
                                result.err(),
                            );
                        }
                    }
                }
            });
        }
    }

    /// In a group of several console waves without a barrier in the region each wave takes the
    /// skip on its own, as on the console: still taken wave-wide, as before.
    #[test]
    fn an_scc_join_in_a_group_of_several_waves_without_a_barrier_is_taken_wave_wide() {
        for host_wave32 in [false, true] {
            with_host_wave32(host_wave32, || {
                for (threads, wave64) in [(64, false), (128, false), (128, true)] {
                    if super::host_uses_wave32() && wave64 {
                        continue;
                    }
                    let body = scc_after_skip(wave64, false);
                    for (entry, translate) in ENTRY_POINTS {
                        let result = translate(&body, threads, wave64);
                        assert_eq!(
                            super::WIDENED.get(),
                            1,
                            "host_wave32 {host_wave32}, {entry}, {threads} threads, wave64 {wave64}",
                        );
                        assert!(
                            result.is_ok(),
                            "host_wave32 {host_wave32}, {entry}, {threads} threads, wave64 {wave64}: {:?}",
                            result.err(),
                        );
                    }
                }
            });
        }
    }

    /// A barrier after the join, outside the region, in a group of several console waves: every
    /// wave reaches it whichever way it went, so the skip is still taken wave-wide.
    #[test]
    fn an_scc_join_before_a_group_barrier_in_several_waves_is_taken_wave_wide() {
        for host_wave32 in [false, true] {
            with_host_wave32(host_wave32, || {
                for (threads, wave64) in [(64, false), (128, false), (128, true)] {
                    if super::host_uses_wave32() && wave64 {
                        continue;
                    }
                    let mut body = scc_after_skip(wave64, false);
                    body.push(S_BARRIER);
                    for (entry, translate) in ENTRY_POINTS {
                        let result = translate(&body, threads, wave64);
                        assert_eq!(
                            super::WIDENED.get(),
                            1,
                            "host_wave32 {host_wave32}, {entry}, {threads} threads, wave64 {wave64}",
                        );
                        assert!(
                            result.is_ok(),
                            "host_wave32 {host_wave32}, {entry}, {threads} threads, wave64 {wave64}: {:?}",
                            result.err(),
                        );
                    }
                }
            });
        }
    }

    /// With an `s_barrier` in the region, in a group of several console waves: a wave with no
    /// lane in the region would not reach the barrier the others wait at. Not taken wave-wide
    /// (both [`super::widen`] and seeded [`super::widen_with`] stop with
    /// [`super::BARRIER_IN_WIDE`]); the per-lane form cannot read the SCC either, so the program
    /// is refused, not translated into a group barrier only some waves reach.
    #[test]
    fn an_scc_join_around_a_group_barrier_in_several_waves_is_refused_not_widened() {
        for host_wave32 in [false, true] {
            with_host_wave32(host_wave32, || {
                for (threads, wave64) in [(64, false), (128, false), (128, true)] {
                    let body = scc_after_skip(wave64, true);
                    let r = emitted(&body, threads, wave64);
                    match r {
                        Err(ShaderError::Unsupported { .. }) => {}
                        other => panic!(
                            "host_wave32 {host_wave32}, emit, {threads} threads, wave64 {wave64}: {:?}",
                            other.map(|_| "translated"),
                        ),
                    }
                    assert_eq!(
                        super::WIDENED.get(),
                        0,
                        "host_wave32 {host_wave32}, emit widened {threads} threads, wave64 {wave64}",
                    );

                    if !super::host_uses_wave32() || !wave64 {
                        for (entry, translate) in ENTRY_POINTS.into_iter().skip(1) {
                            let result = translate(&body, threads, wave64);
                            assert_eq!(
                                super::WIDENED.get(),
                                0,
                                "host_wave32 {host_wave32}, {entry} widened {threads} threads, wave64 {wave64}",
                            );
                            match result {
                                Err(ShaderError::Unsupported { offset: 0, what })
                                    if what == super::BARRIER_IN_WIDE_WHAT => {}
                                other => panic!(
                                    "host_wave32 {host_wave32}, {entry}, {threads} threads, wave64 {wave64}: expected BARRIER_IN_WIDE, got {:?}",
                                    other.map(|_| "translated"),
                                ),
                            }
                        }
                    }
                }
            });
        }
    }

    #[test]
    fn a_group_barrier_in_a_widened_loop_header_is_refused_in_several_waves() {
        for host_wave32 in [false, true] {
            with_host_wave32(host_wave32, || {
                for (wave_threads, wave64) in [(32, false), (64, true)] {
                    if host_wave32 && wave64 {
                        continue;
                    }
                    let body = scc_in_loop(wave64, true);
                    let threads = wave_threads * 2;
                    let b = build_fixture(&body, threads, wave64);
                    let header = b
                        .p
                        .blocks
                        .iter()
                        .position(|block| block.insts.iter().any(|inst| inst.name() == "s_barrier"))
                        .expect("loop header barrier");
                    let wide: std::collections::HashSet<_> =
                        initial_wide(&empty_container(), &b).into_iter().collect();
                    assert!(wide.contains(&header), "the loop header must be widened");
                    assert!(
                        super::barrier_in_wide(&b.p, &b.st, &wide),
                        "the backedge makes the header barrier conditional",
                    );

                    for (entry, translate) in ENTRY_POINTS {
                        let result = translate(&body, threads, wave64);
                        assert_eq!(super::WIDENED.get(), 0, "{entry} widened a loop header barrier");
                        assert!(
                            matches!(
                                &result,
                                Err(ShaderError::Unsupported { offset, what })
                                    if entry == "emit"
                                        || (*offset == 0 && *what == super::BARRIER_IN_WIDE_WHAT)
                            ),
                            "{entry}: expected barrier refusal, got {:?}",
                            result.map(|_| "translated"),
                        );
                    }

                    let after_loop = scc_in_loop(wave64, false);
                    for (body, threads) in [(&body, wave_threads), (&after_loop, threads)] {
                        for (entry, translate) in ENTRY_POINTS {
                            let result = translate(body, threads, wave64);
                            assert!(super::WIDENED.get() >= 1, "{entry} never widened the loop");
                            assert!(
                                result.is_ok(),
                                "{entry}, host_wave32 {host_wave32}, {threads} threads, wave64 {wave64}: {:?}",
                                result.err(),
                            );
                        }
                    }
                }
            });
        }
    }

    #[test]
    fn barrier_in_wide_fails_closed_on_indirect_exit_and_out_of_range_wide_index() {
        let body = scc_in_loop(false, true);
        let mut b = build_fixture(&body, 64, false);
        let mut wide = std::collections::HashSet::new();
        // Out-of-range block id in `wide` must not panic.
        wide.insert(b.p.blocks.len() + 99);
        assert!(!super::barrier_in_wide(&b.p, &b.st, &wide));

        // Indirect exit in structured metadata must fail closed (true) when a barrier exists.
        if let Some(exit) = b.st.exits.first_mut() {
            *exit = structure::LaneExit::Indirect;
        }
        wide.clear();
        wide.insert(0);
        assert!(super::barrier_in_wide(&b.p, &b.st, &wide));
    }

    #[test]
    fn barrier_in_wide_catches_backedge_through_post_dominator() {
        // CFG shape from review: d (barrier) -> body/q, body -> q, q -> d or exit.
        // q post-dominates d so branch_regions excludes q from d's region, yet q can
        // branch back to d on the next iteration.
        let body = scc_in_loop(false, true);
        let base = build_fixture(&body, 64, false);
        let barrier_block = base
            .p
            .blocks
            .iter()
            .find(|blk| blk.insts.iter().any(|i| i.name() == "s_barrier"))
            .expect("barrier block")
            .clone();
        let plain_block = base
            .p
            .blocks
            .iter()
            .find(|blk| !blk.insts.iter().any(|i| i.name() == "s_barrier"))
            .expect("plain block")
            .clone();

        let p = ir::Program {
            blocks: vec![barrier_block, plain_block.clone(), plain_block.clone(), plain_block],
            wave64: false,
            vgprs: base.p.vgprs,
            inputs: base.p.inputs.clone(),
        };
        let when = base
            .st
            .exits
            .iter()
            .find_map(|e| match e {
                structure::LaneExit::Branch { when, .. } => Some(*when),
                _ => None,
            })
            .expect("branch condition");
        let mut st = base.st.clone();
        st.exits = vec![
            structure::LaneExit::Branch { when, taken: 1, not_taken: 2 },
            structure::LaneExit::Jump(2),
            structure::LaneExit::Branch { when, taken: 0, not_taken: 3 },
            structure::LaneExit::End,
        ];
        // Verify q=2 is indeed excluded from d=0's branch region.
        let regions = super::lower::branch_regions(&st, true).expect("structured regions");
        let (_, region0) = regions.iter().find(|(b, _)| *b == 0).expect("region for d=0");
        assert!(!region0[2], "post-dominator q=2 must be outside d=0's region");

        let wide: std::collections::HashSet<usize> = [0].into_iter().collect();
        assert!(
            super::barrier_in_wide(&p, &st, &wide),
            "backedge through post-dominator q=2 back to barrier header d=0 must be refused",
        );

        // Negative control: without the backedge from q=2 to d=0, d=0 runs once unconditionally.
        st.exits[2] = structure::LaneExit::Jump(3);
        assert!(
            !super::barrier_in_wide(&p, &st, &wide),
            "acyclic post-dominator q=2 -> exit must not refuse widening",
        );
    }
}
