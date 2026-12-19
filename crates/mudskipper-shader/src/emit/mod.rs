//! DXIL emission (decision 0003, step 3): a console vertex, pixel, compute,
//! mesh or geometry shader as a PC DXIL container (SM 6.6) that host D3D12
//! accepts.
//! Compute shaders keep the console's thread-group size; one that depends
//! on the lane layout (cross-lane operations) declares the console's wave
//! size (`WaveSize`), so the host device must support it.
//!
//! What the host binds for a translated shader ([`HostShader`]):
//!
//! * **User data** at `b0, space 0` (32-bit root constants or a constant
//!   buffer, per stage): dword `index` holds a root parameter's value, as
//!   [`UserData`] lists. A root-constant dword is the constant. A
//!   descriptor table is the byte offset of its first descriptor in its
//!   heap: the descriptor index times 32 for CBV/SRV/UAV tables, times 16
//!   for sampler tables (the console's descriptor sizes; the code adds
//!   offsets in those units). The heap bases of dynamic resources are 0
//!   and not listed.
//! * **Descriptors** through SM 6.6 `ResourceDescriptorHeap[]` and
//!   `SamplerDescriptorHeap[]`, at the index the console address gives, so
//!   the host heaps keep the title's descriptor order. The root signature
//!   needs `CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED` and
//!   `SAMPLER_HEAP_DIRECTLY_INDEXED`.
//! * **Immediate samplers** as static samplers `s<n>, space 0`, `n` the
//!   position in [`HostShader::samplers`] (the console sampler words) and
//!   [`HostShader::static_samplers`] (the same decoded into a D3D12 static
//!   sampler description). Comparison sampling (added 2026-11-23): an
//!   immediate sampler it uses has a comparison filter there (bit 0x80);
//!   a heap sampler it uses must be a comparison sampler on the host.
//! * **Root CBVs and root SRVs** (raw buffers) as root descriptors
//!   `b<i>` / `t<i>` in [`ROOT_CBV_SPACE`], `i` the title's root parameter
//!   index ([`HostShader::root_cbvs`], [`HostShader::root_srvs`]); the
//!   address the title sets is the buffer's.
//! * **Vertex fetch** (added 2026-11-23). The title's mesh and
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
//! * **Geometry programs** ([`HwStage::Gs`], `gs_6_6`; added 2026-11-27):
//!   the GS half of the console's merged ES+GS stage (the title's 195
//!   `GS_VoxelizeGeneric` programs). Triangles in, a triangle strip out on
//!   stream 0, the console's maximum vertex count and signatures. Its LDS
//!   reads of input vertices are input loads (`io::Geometry`), its LDS
//!   writes of output vertices fill an array of its own, and each
//!   `s_sendmsg` GS emit stores the next vertex of it as the outputs. The
//!   pipeline's vertex shader is the vertex container's hardware-VS
//!   program, which computes the outputs its ES program writes to LDS for
//!   the GS; user data and descriptors as above (root constants visible to
//!   the geometry stage).
//! * **Rectangle lists** ([`rect_list_gs`], `gs_6_6`): the console draws a
//!   rectangle from three vertices; the host has no such topology. A
//!   pipeline the title makes for rectangles (topology type 19) gets a
//!   geometry shader of ours between the translated vertex and pixel
//!   shaders and draws triangle lists with the title's own vertex counts.
//!   It binds nothing.

mod bitcode;
/// Replaced code for single programs ([`by_hash::replace_code`]).
pub(crate) mod by_hash;
mod container;
mod counted;
#[cfg(all(test, windows))]
mod cube_array_tests;
#[cfg(all(test, windows))]
mod cube_lod_tests;
/// The same program gives the same DXIL bytes every time (2026-12-06, the
/// master plan's S2.4: the driver's cache keys on those bytes). Tests only.
#[cfg(test)]
mod determinism_tests;
#[cfg(all(test, windows))]
mod diff_tests;
/// `MUD_JOIN_EDGES`, `MUD_LOOP_EXIT` and `MUD_FIRSTLANE_UNIFORM` give the same results as
/// the translation without them (2026-12-09). Tests only.
#[cfg(all(test, windows))]
mod exact_switch_tests;
/// Whether the host's driver drops mesh outputs the pixel program does not read (a
/// measurement, ignored; 2026-12-10). Tests only.
#[cfg(all(test, windows))]
mod link_cost_tests;
#[cfg(test)]
mod folded_join_tests;
#[cfg(all(test, windows))]
mod folded_tests;
#[cfg(all(test, windows))]
mod intersect_tests;
#[cfg(all(test, windows))]
mod isa_tests;
#[cfg(test)]
mod gs_tests;
#[cfg(all(windows, any(test, feature = "host")))]
pub mod host;
mod heap_first;
pub mod lift;
#[cfg(test)]
mod lift_tests;
mod lower;
mod own_bits;
#[cfg(all(test, windows))]
mod permlane_tests;
mod rect;
mod sampler;
mod shader;
/// The ray-query lifting's table and substitution ([`lift`]).
pub(crate) mod sites;
mod threading;
#[cfg(windows)]
pub mod validator;
#[cfg(all(test, windows))]
mod probe_tests;
#[cfg(all(test, windows))]
mod size_tests;
#[cfg(all(test, windows))]
mod typed_half_tests;
#[cfg(all(test, windows))]
mod valu_tests;
#[cfg(all(test, windows))]
mod waterfall_tests;
#[cfg(all(test, windows))]
mod wave64_tests;
mod wave;

use crate::dxbc::{Container, FourCC};
use crate::native::{HwStage, NativeProgram, RootType};
use crate::{ShaderError, io, ir, resource, structure};

pub use bitcode::census;
pub use sampler::StaticSampler;
pub use lower::{
    MESH_COUNTS_FORM, host_settings, legacy_mul_key, lds_front_on, exact_changes_key, mesh_counts_plans_key, mesh_lds_whole, mesh_quad_ops_on, legacy_ranges_key, legacy_ranges_on, legacy_proofs_key, legacy_proofs_on, mesh_cull_past_on, mesh_real_counts, mesh_real_counts_on, set_host_max_wave, take_mesh_counts_plan, set_host_rdna,
    mesh_split_choice, mesh_split_default, set_host_mesh_unsplit, with_mesh_split,
    set_thread_max_wave,
};
pub use heap_first::{heap_first_lane, heap_nonuniform_key, heap_nonuniform_programs, key as heap_first_lane_key, set_host_no_byte_views};
pub use rect::rect_list_gs;
pub use shader::{
    MEMORY_FAULTS, MEMORY_PAGES, MEMORY_READ_ONLY, PROBE_DWORDS, PROBE_SLOTS, ROOT_CBV_SPACE, SAMPLER_SPACE, SLOT_FAULTS, SLOT_MEMORY, SLOT_PROBE, SLOT_STRIDES,
    SLOT_STRIDES_BYTES, SLOT_STRIDES_COUNT, VIEW_ADDRESSES, VIEW_SIZES, USER_DATA_SPACE, VIEW_INTEGER, VIEW_SIGNED, VIEW_STRIDE_BITS, USER_DISPATCH_THREADS_X, USER_MEMORY_BASE, USER_MESH_SPLIT, USER_ROOT_ADDRESS, USER_VIEW_ADDRESS, USER_VIEW_BIAS,
    constants_raw, index_probe_dims, index_probe_slots, index_probe_stages, parse_probe_dims, parse_probe_slots, parse_probe_stages, probe_place, raw_views, with_index_probe, set_raw_views, set_view_heap_limit, size_from_table, view_heap_limit,
};

/// The loop limit without an override: 2^20.
pub const DEFAULT_LOOP_LIMIT: u32 = lower::LOOP_LIMIT;

/// The iteration count after which a translated loop is left, per lane and
/// per entry into the loop: [`DEFAULT_LOOP_LIMIT`].
///
/// With the `diagnostics` feature, `MUD_SHADER_LOOP_LIMIT` (decimal or
/// `0x` hex, at least 1) sets it instead. A loop that hits the limit in
/// every lane of a full-screen pass still runs for seconds (2^20 times a
/// 4K screen is about 10^13 iterations); a much lower limit shows whether
/// such loops are what makes a frame slow. The value is part of the
/// translation, so the shader cache must key on it (`mudskipper-gpu`'s does).
pub fn loop_limit() -> u32 {
    static LIMIT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        if cfg!(feature = "diagnostics") {
            parse_loop_limit(std::env::var("MUD_SHADER_LOOP_LIMIT").ok().as_deref())
        } else {
            lower::LOOP_LIMIT
        }
    })
}

/// `MUD_CMP_SAMPLER_FIX` (read once; 2026-12-19, off unless set and not `0`/`off`): a comparing
/// instruction's static sampler takes the comparison reduction ([`compare_filter`]). Part of the
/// translation: the shader cache keys on it while it is on (`mudskipper-gpu` `shader_cache.rs`).
/// The twin of cmac's `CMAC_CMP_SAMPLER_FIX`.
pub fn cmp_sampler_fix() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("MUD_CMP_SAMPLER_FIX").is_ok_and(|v| {
            let v = v.trim();
            !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false"))
        })
    })
}

/// A D3D12 filter with the comparison reduction (0x80) in place of its own 2-bit reduction
/// (bits 7-8). OR-ing 0x80 in made a minimum sampler (0x100) a maximum one (0x180), so shadow
/// PCF took the depths' maximum instead of comparing. From larp-more-better v0.6.3
/// (GPL-3.0-or-later), through VGLALALA/vodka-rdna bee70e6, 2026-12-19.
pub fn compare_filter(filter: u32) -> u32 {
    (filter & !0x180) | 0x80
}

#[cfg(test)]
#[test]
fn a_comparison_replaces_the_reduction_instead_of_making_a_maximum() {
    // Trilinear (0x15) and anisotropic (0x55), each with a standard, minimum and maximum
    // reduction, as `filter |= 0x80` left them.
    for low in [0x15u32, 0x55] {
        for plain in [0x00u32, 0x100, 0x180] {
            assert_eq!(compare_filter(low | plain | 0x80), low | 0x80, "{:#x}", low | plain);
        }
    }
}

/// Whether a pixel shader's helper lane reads its own value where the console reads the first
/// lane's (`lower.rs` `first_lane`); on unless `MUD_HELPER_OWN=0`. Part of the translation:
/// the shader cache keys on it.
pub fn helper_own() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_HELPER_OWN").is_none_or(|v| v != "0"))
}

/// Which of a translated program's group barriers wait for the whole
/// group (`GroupMemoryBarrierWithGroupSync`); the others keep their memory
/// fence and lose the wait. A wait that some thread of the group never
/// reaches is undefined on the host, and NVIDIA's wait is for every
/// thread: the group stands until Windows resets the card. (The console's
/// barrier is the wave's, whatever lanes are live, and a wave that ended
/// is not waited for.) `MUD_GROUP_SYNC`:
/// - unset or `2`: every barrier waits, as before.
/// - `1`: the title's `s_barrier` waits only in a block every lane runs,
///   in a program no lane can be cut out of at the iteration limit.
/// - `0`: no barrier waits, neither the title's nor the ones the
///   translation adds (wave64 programs in two host waves exchange through
///   them, so such programs compute wrong values). For one run that tells
///   whether a barrier is what stops the card: with it no run can stand in
///   a barrier.
///
/// Part of the translation: the shader cache keys on it (`mudskipper-gpu`'s
/// does).
pub fn group_sync() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("MUD_GROUP_SYNC").ok().as_deref().map(str::trim) {
        Some("0") => 0,
        Some("1") => 1,
        _ => 2,
    })
}

/// Whether the title's group barriers in a program whose groups cannot talk
/// to each other fence the UAVs it writes at group scope (`auto`, the
/// default) or at device scope (`MUD_GROUP_FENCE=device`: every such
/// barrier, as before). Part of the translation: the shader cache keys on
/// it (`mudskipper-gpu`'s does). See `lower`'s `groups_alone`.
pub fn group_fence() -> bool {
    if let Some(on) = TEST_GROUP_FENCE.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("MUD_GROUP_FENCE").is_ok_and(|v| v.trim() == "device"))
}

thread_local! {
    /// Tests: [`group_fence`] as given here.
    pub(crate) static TEST_GROUP_FENCE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether buffer atomics of the ray-tracing structure builder stand between
/// two fences (`MUD_BVH_FENCES=0`: they do not). Part of the
/// translation: the shader cache keys on it.
pub fn builder_fences() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_BVH_FENCES").is_none_or(|v| v != "0"))
}

/// Whether the structure builder's accesses through its root views stay near
/// them, and a size in a structure's header that cannot be one counts as none
/// (`MUD_BVH_BOUNDS=0`: neither). Part of the translation: the shader
/// cache keys on it.
pub fn builder_bounds() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_BVH_BOUNDS").is_none_or(|v| v != "0"))
}

/// Whether a page [`Lower::memory`] finds without a copy is noted for the
/// host after the reads that follow it in its block rather than at once
/// (`MUD_FAULT_NOTES_LATE`; on, `0` or `off`: at once, as before). The
/// same notes in the same frame and the same bytes read; at once, the note's
/// branch made the card finish every read by address before it started the
/// next (`memory_read_cost`: a 128-byte node read through the translation's
/// lookups 2.1-2.7x a plain read, 1.03-1.10x with the notes after the
/// node's reads). Part of the translation: the shader cache keys on it.
///
/// [`Lower::memory`]: lower::Lower
pub fn fault_notes_late() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_FAULT_NOTES_LATE").map_or(true, |v| !matches!(v.trim(), "0" | "off")))
}

/// `MUD_RT_WALK_OFF=1`, for one measuring recording only: the ray-tracing
/// node test reads no node and answers a miss (no box child, no triangle),
/// so every walk ends at its first node. The lighting is wrong while it is
/// on; the ray-tracing programs' time against a recording without it in the
/// same place is the walk's own time, the most a walk on the card's
/// ray-tracing units could take off. Part of the translation: the shader
/// cache keys on it when it is set.
pub fn rt_walk_off() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_RT_WALK_OFF").is_ok_and(|v| v.trim() == "1"))
}

/// `MUD_REFLECT_SSR_ONLY` (on unless `0` or `off`): reflections take what
/// the title finds on screen and nothing traced. In the reflections' trace
/// (`CS_RaytraceVBuffer_*`, the rays the screen-space march left over) the
/// ray-tracing node test reads no node and answers a miss, as with
/// [`rt_walk_off`], so those rays go to the title's miss shading
/// (`CS_RayMiss`, its probe). Every other ray program (the lighting's
/// probes, the irradiance cache, shadows) traces as before. Asked for
/// 2026-12-07 in place of the traced reflections, which showed green and red
/// rows and diagonal stripes in windows and puddles with the alias pool on.
/// Part of the translation: the shader cache keys on it when it is set.
pub fn reflect_ssr_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_REFLECT_SSR_ONLY").map_or(true, |v| !matches!(v.trim(), "0" | "off")))
}

/// The program names whose rays [`reflect_ssr_only`] leaves untraced.
const REFLECTION_TRACES: &[&[u8]] = &[b"CS_RaytraceVBuffer_"];

/// Whether `container` holds a program [`reflect_ssr_only`] leaves
/// untraced: its name (`CS_Name_1234abcd_Wrapped`) starts with one of
/// [`REFLECTION_TRACES`].
fn reflection_trace(container: &[u8]) -> bool {
    container
        .split(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .filter(|run| run.ends_with(b"_Wrapped"))
        .any(|run| REFLECTION_TRACES.iter().any(|name| run.starts_with(name)))
}

std::thread_local! {
    /// The program being translated is one [`reflect_ssr_only`] leaves
    /// untraced.
    static UNTRACED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the ray-tracing node test answers a miss without reading a node
/// in the program being translated ([`rt_walk_off`], [`reflect_ssr_only`]).
pub(crate) fn walk_off_here() -> bool {
    rt_walk_off() || UNTRACED.with(std::cell::Cell::get)
}

/// Whether the ray-tracing node test reads the second half of a 128-byte box
/// node through the first half's copy of title memory when both lie in one
/// 64 KiB page (all but nodes that start in a page's last 64 bytes), instead
/// of looking at the directory and taking a copy's view again
/// (`MUD_BVH_PAGE_REUSE=0`: always looked at again, as before). The
/// same bytes either way. Part of the translation: the shader cache keys on
/// it when it is set.
pub fn bvh_page_reuse() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_BVH_PAGE_REUSE").is_none_or(|v| v != "0"))
}

/// The f32 denormal mode a translation declares (DXIL's `fp32-denorm-mode`
/// on the entry), `MUD_F32_DENORM`: unset, none (DXIL's "any": the
/// driver picks, as before); `ftz` flushes them, as the console does (every
/// program the title made starts with MODE 0xC0: f32 denormals flushed on
/// input and output, f16 and f64 ones kept, whatever the HLSL compiler's
/// `-denorm` said: checked with its compiler, GDK 2610); `preserve` keeps
/// them. Part of the translation: the shader cache keys on it.
pub(crate) fn f32_denorm() -> Option<&'static str> {
    static MODE: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("MUD_F32_DENORM").ok().as_deref().map(str::trim) {
        Some("ftz") => Some("ftz"),
        Some("preserve") => Some("preserve"),
        _ => None,
    })
}

std::thread_local! {
    static ZERO_MIP_LOADS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A diagnostic: while `f` translates, every `image_load_mip` gives zeros
/// (`mudskipper-gpu`'s `MUD_ZERO_MIP_LOADS` names the programs). The
/// title's culling programs read their depth pyramid so; zeros there (the
/// far plane with reversed depth) say nothing is in front of anything.
pub fn with_zero_mip_loads<T>(f: impl FnOnce() -> T) -> T {
    ZERO_MIP_LOADS.set(true);
    let out = f();
    ZERO_MIP_LOADS.set(false);
    out
}

fn zero_mip_loads() -> bool {
    ZERO_MIP_LOADS.get()
}

/// The clean-up passes that run over a translated program before it is
/// written (`bitcode::opt`): a set of that module's pass bits. Every pass
/// is exact, so the switch is for telling a translator fault from a
/// clean-up fault, and for measuring what the clean-up is worth.
/// `MUD_SHADER_OPT`:
/// - unset: every pass but the last one below (63).
/// - `0`: none (the module as the lowering made it).
/// - a number (decimal or `0x` hex): those passes; 1 dead code, 2 constants
///   and identities, 4 one instruction for one value, 8 what a branch taken
///   says about its condition, 16 one read for one place within a block,
///   32 a first-lane read of two host waves without the round that asks
///   which half has a lane (where every lane has one).
///   64 the dwords of one console load read by one call for every four
///   (not on unless asked: `127` is every pass with it).
///
/// Part of the translation: the shader cache keys on it (`mudskipper-gpu`'s
/// does).
pub fn shader_opt() -> u32 {
    static PASSES: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *PASSES.get_or_init(|| parse_shader_opt(std::env::var("MUD_SHADER_OPT").ok().as_deref()))
}

/// On a host whose shaders run on the console's own kind of hardware (AMD
/// RDNA, [`set_host_rdna`]): which of the console's float instructions are
/// written as the one host operation the driver makes the same instruction
/// of, instead of spelled out in operations every host agrees on.
/// `MUD_RDNA_FLOAT`: a set of [`rdna`]'s bits (decimal or `0x` hex); all
/// of them when it is unset, `0` none. Nothing on other hosts.
///
/// Measured on an RX 7900 XTX (a frame of the yard, replayed turn by turn with
/// and without): the title's dispatches and draws 18.4 -> 17.6 ms, 0.4 of it
/// without [`rdna::LEGACY`]. Tried and worth nothing there: `v_mad_f32` as one
/// multiply-add, a fast reciprocal, scalar buffer loads of four dwords at once,
/// a wave size for every compute program (32, 64, the console's).
///
/// Part of the translation: the shader cache keys on it ([`host_settings`]).
pub fn rdna_float() -> u32 {
    static BITS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BITS.get_or_init(|| {
        let value = std::env::var("MUD_RDNA_FLOAT").ok();
        parse_set(value.as_deref(), rdna::ALL, rdna::ALL)
    })
}

/// The bits of [`rdna_float`].
pub mod rdna {
    /// `v_max_f32` and the like: the host's FMax and FMin, without the code
    /// that orders -0 below +0.
    pub const MAX_MIN: u32 = 1;
    /// `v_mul_legacy_f32` and the like (0 times anything is 0): a plain product
    /// where no factor can be an infinity or no number where the other is 0,
    /// and one comparison where it can. A zero may have the other sign.
    pub const LEGACY: u32 = 2;
    /// `v_med3_f32` of a value between two ordered constants: a minimum of a
    /// maximum.
    pub const MED3: u32 = 4;
    /// `v_fract_f32`: the host's Frc as it is.
    pub const FRACT: u32 = 8;
    /// A normalized channel of `tbuffer_load_format` (UNORM and SNORM, up to
    /// 16 bits): the code over its largest as the product by the float
    /// nearest that largest's reciprocal, corrected once by the remainder a
    /// fused multiply-add finds: five operations where the quotient spelled
    /// out in integers for every host takes 18 to 60 (an integer division for
    /// 10- and 11-bit channels), for every attribute of every mesh vertex.
    /// The float nearest the exact quotient for every code of every width
    /// (`valu_tests::rdna_normalized_formats_load_correctly_rounded_quotients`).
    pub const NORM: u32 = 16;
    /// `v_cvt_pkrtz_f16_f32`: the host's conversion as it is, which on RDNA
    /// rounds toward zero as the console's does (overflow to the largest
    /// half included), without the code that steps a result rounded away
    /// back by one (docs/gpu-plan.md B6; the ISA tests' `v_cvt_pkrtz_f16_f32`
    /// cases run it on the card). `MUD_RDNA_FLOAT=31` leaves it out.
    pub const PKRTZ: u32 = 32;
    pub const ALL: u32 = 63;
}

/// A switch's set of bits; `unset` when it is unset or unreadable. Pure, for
/// testing.
fn parse_set(value: Option<&str>, unset: u32, all: u32) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    parsed.map_or(unset, |n| n & all)
}

/// Whether lane guards are lowered from their form in the opposite variable
/// order (`crate::structure::Reordered`: a nested guard is its parent's and
/// one instruction; `MUD_REORDERED_GUARDS`, on by default since 2026-12-10,
/// `0`: the order as before). The same guards in the same lanes, smaller
/// code. Engine exchange §3.4 T3. Part of the translation: the shader cache
/// keys on it. Measured with `MUD_CVT_MAX_NAN` (F5, recordings 175014
/// against 180253, the same scene at about 4,200 draws, `MUD_SHADER_COSTS=1`):
/// the game's commands 16.10 to 15.85 ms a frame, about 1.85 % less a
/// dispatch over 23 programs, mesh programs 4-20 % less a draw.
pub fn reordered_guards() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_REORDERED_GUARDS").is_none_or(|v| v != "0"))
}

pub use by_hash::{mesh_record_fix, mesh_record_patched};

/// Whether loops that count to a literal (`counted`) are lowered without
/// the iteration limit (`MUD_COUNTED_LOOPS=1`, as `counted.rs` says). Exact:
/// such a loop ends after the passes its code states, and the limit only cut
/// it short (larp: three pixel programs taking 1,024 samples a pixel left
/// after 128). Engine exchange §3.4 T2. Part of the translation: the shader
/// cache keys on it. Mudskipper(1) had it on unless `0`; off unless set
/// since the 2026-12-06 evening merge: a translator change waits for the
/// user's yes and the translator parity check (plan rule 1, S0.2).
pub fn counted_loops() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var_os("MUD_COUNTED_LOOPS").is_none_or(|v| v != "0"))
}

/// How translated loops are bounded (`MUD_LOOP_LIMITS`; 2026-12-12, the translator
/// review). The console bounds no loop: a GFX10 loop is a scalar branch back, taken as
/// long as the program's data says, and nothing in the hardware counts its passes (a
/// program that never leaves one is ended only by the GPU's hang recovery). The
/// translation counts the passes of every loop that does not count to a literal
/// ([`counted_loops`]) and cuts it short at a limit per stage (`lower.rs` `count_ahead`):
/// 128 in pixel programs, 256 in vertex and mesh programs, 4,096 in compute programs.
/// They were set so low (from 1,024, 4,096 and 65,536) when the opening cutscene lost the
/// card in shaders that looped over data the host had not mirrored yet; a genuine loop
/// longer than that (a ray march, a long light list in a pixel) is cut, a picture the
/// console does not draw.
/// - unset or `stage`: as before.
/// - `wide`: 2^20 passes in every stage ([`DEFAULT_LOOP_LIMIT`]): no loop the console
///   finishes in a frame's time is cut; a runaway one still ends.
/// - `console`: no count at all, the console's own loops (and no counter's add and
///   compare per pass). A loop over data that never ends it hangs the card as it would
///   the console's.
///
/// Part of the translation (the shader cache keys on its value): one cold start each.
/// A `MUD_LOOP_PROBE=1` run says which programs reach the limits as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopLimits {
    Stage,
    Wide,
    Console,
}

/// [`LoopLimits`] from `MUD_LOOP_LIMITS`, read once.
pub fn loop_limits() -> LoopLimits {
    #[cfg(test)]
    if let Some(limits) = TEST_LOOP_LIMITS.get() {
        return limits;
    }
    static LIMITS: std::sync::OnceLock<LoopLimits> = std::sync::OnceLock::new();
    *LIMITS.get_or_init(|| parse_loop_limits(std::env::var("MUD_LOOP_LIMITS").ok().as_deref()))
}

/// [`loop_limits`]' text. Pure.
fn parse_loop_limits(text: Option<&str>) -> LoopLimits {
    match text.map(|t| t.trim().to_ascii_lowercase()).as_deref() {
        Some("wide") => LoopLimits::Wide,
        Some("console" | "none" | "off") => LoopLimits::Console,
        _ => LoopLimits::Stage,
    }
}

#[cfg(test)]
thread_local! {
    /// A test's choice for [`loop_limits`], for its thread only.
    pub(crate) static TEST_LOOP_LIMITS: std::cell::Cell<Option<LoopLimits>> = const { std::cell::Cell::new(None) };
}

/// `MUD_LOOP_PROBE=1` (off unless set; a diagnostic, part of the translation): a lane that
/// reaches a loop's limit ([`loop_limits`]) has its program write the first 32 bits of its
/// hash into the probe buffer (`u<SLOT_PROBE>`, [`LOOP_PROBE_SLOT`]'s place), which the host
/// reads back and names (`mudskipper-gpu`'s `indexprobe`): which shipped programs the
/// limits cut. Every translated program carries it (one cold start).
pub fn loop_probe_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_LOOP_PROBE.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_LOOP_PROBE").is_ok_and(|v| matches!(v.trim(), "1" | "on")))
}

/// The place of [`loop_probe_on`]'s notes among a program's probe places (the last of
/// them: `MUD_INDEX_PROBE` takes one per watched index from the first, so the two meet
/// only with all [`PROBE_SLOTS`] indices watched).
pub const LOOP_PROBE_SLOT: u32 = PROBE_SLOTS - 1;

#[cfg(test)]
thread_local! {
    /// A test's choice for [`loop_probe_on`], for its thread only.
    pub(crate) static TEST_LOOP_PROBE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `MUD_UNIFORM_BRANCHES=1` (off unless set; part of the translation; 2026-12-12, the
/// translator review's "ActivateRays' scalar collapse"): a branch whose condition is over
/// SCC values alone (the console's `s_cbranch_scc*` and the like: one bit for the wave)
/// takes that condition through `WaveReadLaneFirst`, which tells AMD's compiler the branch
/// is the wave's. Where it cannot see that (a condition made from a per-lane load read
/// back for the wave, say), every join after the branch is a per-lane one to it: the
/// wave's values meeting there go to vector registers and are read back one by one.
/// `CS_ScreenProbes_ActivateRays` (66,501 console instructions, 79 % scalar, 49 VGPRs):
/// 22,505 `v_readfirstlane`, 256 VGPRs and 2.5 KB of scratch on the RX 7900 XTX (RGA),
/// against 1,989 lane reads on the console. Exact: the condition is the same in every lane
/// that gets there, so the first lane's is each lane's.
///
/// **Measured worse; stays off** (RGA, gfx1100, ActivateRays as the game translates it):
/// lane reads 22,774 -> 26,202, scratch accesses 7,553 -> 9,594, code 481 -> 587 KB; only
/// the scalar registers' spills to lanes fell (2,404 -> 289). AMD's compiler saw those
/// branches as the wave's already: the collapse is register pressure (102 of 106 SGPRs,
/// 256 VGPRs), not divergence. Kept as the experiment's record.
pub fn uniform_branches_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_UNIFORM_BRANCHES.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_UNIFORM_BRANCHES").is_ok_and(|v| matches!(v.trim(), "1" | "on")))
}

#[cfg(test)]
thread_local! {
    /// A test's choice for [`uniform_branches_on`], for its thread only.
    pub(crate) static TEST_UNIFORM_BRANCHES: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod loop_limit_tests {
    use super::*;

    /// Not a check (ignored; `cargo test -p mudskipper-shader translate_to_a_file --
    /// --ignored`): the container at `MUD_TEST_CONTAINER` translated as on the game's AMD
    /// card (waves up to 64, RDNA, the view heap's raw twins at 2^21) into the DXIL file
    /// `MUD_TEST_DXIL_OUT` (outside the repository: the title's code), for an offline
    /// compiler (RGA); the switches as the environment says.
    #[test]
    #[ignore]
    fn translate_to_a_file() {
        let (Some(input), Some(output)) = (std::env::var_os("MUD_TEST_CONTAINER"), std::env::var_os("MUD_TEST_DXIL_OUT")) else {
            eprintln!("MUD_TEST_CONTAINER and MUD_TEST_DXIL_OUT not set: nothing done");
            return;
        };
        set_host_max_wave(64);
        set_host_rdna(true);
        set_raw_views(1 << 21);
        set_view_heap_limit((1 << 21) - 1);
        let container = std::fs::read(input).expect("container");
        let shader = translate(&container).expect("translates");
        std::fs::write(output, &shader.dxil).expect("written");
    }

    #[test]
    fn the_switch_names_the_bounds() {
        assert_eq!(parse_loop_limits(None), LoopLimits::Stage);
        assert_eq!(parse_loop_limits(Some("stage")), LoopLimits::Stage);
        assert_eq!(parse_loop_limits(Some(" Wide ")), LoopLimits::Wide);
        assert_eq!(parse_loop_limits(Some("console")), LoopLimits::Console);
        assert_eq!(parse_loop_limits(Some("none")), LoopLimits::Console);
        assert_eq!(parse_loop_limits(Some("12")), LoopLimits::Stage);
    }
}

/// Everything a translation depends on besides the container: the
/// translator's own source (hashed at build time), the value of every
/// `MUD_*` switch it reads, the host facts the device hands it (widest
/// wave, view heap limit) and the settings above. The shader cache keys on
/// this instead of on the whole executable, so a rebuild that leaves the
/// translator alone keeps its translations. Call it after the device is made.
pub fn translation_fingerprint() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(env!("MUD_SHADER_SOURCE_HASH").as_bytes());
    out.push(u8::from(cfg!(feature = "diagnostics")));
    out.push(u8::from(cfg!(debug_assertions)));
    for name in env!("MUD_SHADER_SWITCHES").split(',').filter(|n| !n.is_empty()) {
        out.extend_from_slice(name.as_bytes());
        out.push(b'=');
        if let Some(value) = std::env::var_os(name) {
            out.extend_from_slice(value.as_encoded_bytes());
        }
        out.push(0);
    }
    out.extend_from_slice(&lower::host_max_wave().to_le_bytes());
    out.extend_from_slice(&lower::host_rdna().to_le_bytes());
    out.extend_from_slice(&shader::view_heap_limit().to_le_bytes());
    out.extend_from_slice(&shader::raw_views().to_le_bytes());
    out.extend_from_slice(&loop_limit().to_le_bytes());
    out.push(group_sync());
    out.extend_from_slice(&shader_opt().to_le_bytes());
    out
}

/// `MUD_SHADER_OPT`'s value; every pass when it is unset or
/// unreadable. Pure, for testing.
fn parse_shader_opt(value: Option<&str>) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    parsed.map_or(bitcode::opt::DEFAULT, |n| n & bitcode::opt::ALL)
}

/// `MUD_SHADER_LOOP_LIMIT`'s value; the default when it is unset,
/// unreadable or 0. Pure, for testing.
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
}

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

/// Translates the vertex, pixel, compute, mesh or geometry program of a
/// console shader container.
///
/// A program refused because the first half of an interpolation is read as
/// data is translated once more with first halves evaluated as the pair
/// they start (`lower::with_first_half_pairs`), and only such a program:
/// with that on for every program, 8,551 pixel programs of the title that
/// already translated came out changed (an extra evaluation in each), for
/// the sake of 9 that did not translate.
///
/// A program refused at a lane mask with lanes elsewhere read as data is
/// translated once more with mask operations on numbers read as the
/// numbers they compute (`lower::with_mask_ops_on_numbers`), and only such
/// a program: with that on for every program, 69 compute programs that
/// already translated came out changed (`CS_RaytracingResolve`, ...).
/// [`translate`] as without `MUD_MESH_REAL_COUNTS`: comparing its code
/// with a translation made with the switch tells whether that one gives
/// the host the program's own counts, wherever and whenever it was made.
pub fn translate_with_maxima(container: &[u8]) -> Result<HostShader, ShaderError> {
    lower::with_maxima(|| translate(container))
}

/// Why the last mesh program this thread translated with real counts was
/// told the maxima, taken (2026-12-14, for `translate --list`; `None`: it
/// gives its own, or none was translated so).
pub fn take_mesh_counts_why() -> Option<String> {
    lower::take_plan_why()
}

/// Why a mesh program translated with `MUD_MESH_REAL_COUNTS` is told the
/// maxima: the first rule its allocation request breaks (`None`: it gives its
/// own counts, or it is no mesh program, or it does not translate).
pub fn mesh_counts_why(container: &[u8]) -> Option<String> {
    lower::with_counts(|| {
        lower::take_plan_why();
        translate(container).ok()?;
        lower::take_plan_why()
    })
}

/// The census of our translation of `container` (`census`), counted
/// whatever `MUD_SHADER_CENSUS` says; `None` if it does not translate.
/// Translated as [`translate`] does, without the shader cache.
pub fn census_of(container: &[u8]) -> Option<census::Census> {
    let shader = census::counting(|| translate(container)).ok()?;
    census::take(&shader.dxil)
}

pub fn translate(container: &[u8]) -> Result<HostShader, ShaderError> {
    heap_first::translating(container, || with_loop_probe(container, || translate_retried(container)))
}

thread_local! {
    /// [`loop_probe_on`]: the program being translated's id (the first 32 bits of its
    /// container's hash, never 0); 0 outside [`with_loop_probe`].
    static LOOP_PROBE_ID: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Runs `f` (a translation of `container`) with [`loop_probe_on`]'s notes in it.
pub(crate) fn with_loop_probe<T>(container: &[u8], f: impl FnOnce() -> T) -> T {
    if !loop_probe_on() {
        return f();
    }
    let hash = blake3::hash(container);
    let id = u32::from_be_bytes(hash.as_bytes()[..4].try_into().expect("4 bytes")).max(1);
    let before = LOOP_PROBE_ID.replace(id);
    let out = f();
    LOOP_PROBE_ID.set(before);
    out
}

/// The id [`with_loop_probe`] set; 0 when none.
pub(crate) fn loop_probe_id() -> u32 {
    LOOP_PROBE_ID.get()
}

/// `MUD_INDEX_PROBE` (diagnostics): whether the host translates `container`'s program
/// with the probe ([`with_index_probe`]): indices are watched and the program has an image
/// access of a dimension [`index_probe_dims`] names (any program with `all`). Decodes the
/// console code only (no translation); `false` for what does not decode.
pub fn index_probe_wanted(container: &[u8]) -> bool {
    if index_probe_slots().is_empty() {
        return false;
    }
    let (dims, stages) = (index_probe_dims(), index_probe_stages());
    if dims.is_none() && stages.is_empty() {
        return true;
    }
    let Ok(c) = Container::parse(container) else { return false };
    let Some(dxil) = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) else { return false };
    let Ok(programs) = crate::native_programs(dxil.data) else { return false };
    // (The program translated: the first of these stages, as `translate_plain` takes it.)
    let Some(p) = programs.iter().find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms | HwStage::Gs))
    else {
        return false;
    };
    if !stages.is_empty() && !stages.contains(&p.stage) {
        return false;
    }
    let Some(dims) = dims else { return true };
    crate::gfx10::decode(&p.code).is_ok_and(|list| {
        list.iter().any(|i| matches!(i.fields(p.wave64), crate::gfx10::Fields::Image { dim, .. } if dims.contains(&dim)))
    })
}

fn translate_retried(container: &[u8]) -> Result<HostShader, ShaderError> {
    match translate_plain(container) {
        Err(ShaderError::Unsupported { what, .. }) if what == lower::FIRST_HALF => {
            lower::with_first_half_pairs(|| translate_plain(container))
        }
        Err(ShaderError::Unsupported { what, .. }) if what == lower::MASK_ELSEWHERE => {
            lower::with_mask_ops_on_numbers(|| translate_plain(container))
        }
        other => other,
    }
}

fn translate_plain(container: &[u8]) -> Result<HostShader, ShaderError> {
    UNTRACED.with(|u| u.set(reflect_ssr_only() && reflection_trace(container)));
    let c = Container::parse(container)?;
    let dxil = c
        .part(FourCC::DXIL)
        .or(c.part(FourCC::ACCC))
        .ok_or(ShaderError::Malformed("no DXIL part"))?;
    let native = crate::native_programs(dxil.data)?
        .into_iter()
        .find(|p| {
            matches!(
                p.stage,
                HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms | HwStage::Gs
            )
        })
        .ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "a container without a vertex, pixel, compute, mesh or geometry program",
        })?;
    let p = crate::spill::build(&native)?;
    // Structurisation first: tracing per-lane descriptors needs it (its
    // failure is reported after the earlier stages').
    let st = structure::structure(&p);
    let res = resource::track(&p, &native.layout, native.stage, st.as_ref().ok())?;
    let io = io::raise(&p, &native)?;
    let st = st?;
    emit(&c, &native, &p, &st, &io, &res)
}

/// [`emit`] with the same second tries as [`translate`] (first halves of
/// interpolations as pairs, mask operations on numbers), for tools that
/// run the stages themselves.
pub fn emit_with_retries(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    match emit(c, native, p, st, io, res) {
        Err(ShaderError::Unsupported { what, .. }) if what == lower::FIRST_HALF => {
            lower::with_first_half_pairs(|| emit(c, native, p, st, io, res))
        }
        Err(ShaderError::Unsupported { what, .. }) if what == lower::MASK_ELSEWHERE => {
            lower::with_mask_ops_on_numbers(|| emit(c, native, p, st, io, res))
        }
        other => other,
    }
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
    // (what an earlier program's lowering on this thread left behind)
    lower::take_needs();
    let original = emit_program(c, native, p, st, io, res);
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
    if stuck && native.stage == HwStage::Cs && native.wave64 && lower::host_max_wave() == 32 {
        let why = std::env::var_os("MUD_WAVE_WHY").is_some();
        let report = |what: &str, r: &Result<(HostShader, Option<u32>), ShaderError>| {
            if why {
                match r {
                    Ok((_, wave)) => eprintln!("WAVE64-RETRY {what}: wave {wave:?}"),
                    Err(e) => eprintln!("WAVE64-RETRY {what}: {e}"),
                }
            }
        };
        let done = |r: &Result<(HostShader, Option<u32>), ShaderError>| matches!(r, Ok((_, wave)) if *wave != Some(64));
        // (a fold that failed fails again: the late tries skip a program tried before)
        let fold_tried = std::cell::Cell::new(false);
        let try_fold = |when: &str| {
            fold_tried.set(true);
            let r = folded(c, native, why);
            if why {
                match &r {
                    Ok(_) => eprintln!("WAVE64-RETRY folded ({when}): wave Some(32)"),
                    Err(e) => eprintln!("WAVE64-RETRY folded ({when}): {e}"),
                }
            }
            r
        };
        // Each host wave as a wave of its own (`lower::with_local_waves`),
        // for programs still stopped where not every lane runs.
        let local_on = std::env::var_os("MUD_WAVE_LOCAL").is_none_or(|v| v != "0");
        // Where the wave operations are the allocation idiom
        // ([`lower::wave_local`]) that is exact. Other programs are taken
        // the same way last of all, each half-wave giving its own results
        // (approximate: a tile-wide result becomes two half-tile ones);
        // `MUD_WAVE_LOCAL=idiom` refuses those instead.
        let strict = std::env::var_os("MUD_WAVE_LOCAL").is_some_and(|v| v == "idiom");
        let idiom = |p: &ir::Program, st: &structure::Structured| match lower::wave_local(p, st) {
            Ok(()) => true,
            Err((offset, what)) => {
                if why {
                    eprintln!("WAVE64-RETRY local waves: not the allocation idiom at {offset:#x}: {what}");
                }
                false
            }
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
        let forms = [
            ("without early-outs", form(ir::without_early_outs(p))),
            ("without skips", form(ir::without_skips(p, false))),
        ];
        for (name, f) in &forms {
            if let Some((p, st, io, res)) = f {
                let again = emit_program(c, native, p, st, io, res);
                report(name, &again);
                if done(&again) {
                    return again.map(|(shader, _)| shader);
                }
            }
        }
        // Off unless asked for (`MUD_WAVE_WIDE=1`), for a console wave run as two host
        // waves: this form puts group barriers inside branches and loops, and runs 121-124
        // lost the card in a submission of two programs that had just moved to it
        // (`ptfx_CS_lightAtlas_Sprite` and `_Trail`). The 32-lane programs' form below, which
        // has no barrier, stays on.
        let wide_on = std::env::var_os("MUD_WAVE_WIDE").is_some_and(|v| v == "1");
        // exact first: each host wave on its own where that is exact (the idiom, every
        // form; no barriers), then the other exact forms; then approximate
        for exact in [true, false] {
            if !exact {
                // Before the forms that cost group barriers (deep skips, wave-wide branches)
                // and the approximate ones, the program folded (`crate::fold`, the RTX 5070
                // tree's default there): one host lane runs two console lanes, the console's
                // 64-lane semantics exact. `MUD_WAVE_FOLDED=0` leaves this out.
                if !crate::fold::enabled()
                    && crate::fold::last_resort()
                    && fold_named(c)
                    && let Ok(shader) = try_fold("before wave-wide")
                {
                    return Ok(shader);
                }
                // Before anything approximate, the exact forms that cost group barriers.
                // Every skip left out that the code after it cannot see
                // ([`ir::without_skips`], `deep`): most of the body is then code every
                // lane runs, where the two host waves can exchange.
                // (`MUD_WAVE_DEEP_SKIPS=0` and `MUD_WAVE_WIDE=0` turn the two off.)
                let deep_on = std::env::var_os("MUD_WAVE_DEEP_SKIPS").is_none_or(|v| v != "0");
                let deep = if deep_on { form(ir::without_skips(p, true)) } else { None };
                if let Some((p, st, io, res)) = &deep {
                    let again = emit_program(c, native, p, st, io, res);
                    report("without skips, scalars followed", &again);
                    if done(&again) {
                        return again.map(|(shader, _)| shader);
                    }
                }
                // With `MUD_WAVE_FOLDED=1`: folded before `widen`, capped to 255 host VGPRs
                // ([`crate::fold::fits_host_regs`]) unless named first ([`fold_first`]).
                if crate::fold::enabled()
                    && fold_named(c)
                    && (crate::fold::fits_host_regs(native.vgprs) || fold_first(c))
                    && let Ok(shader) = try_fold("before wave-wide, MUD_WAVE_FOLDED=1")
                {
                    return Ok(shader);
                }
                // Still stopped where not every lane runs: the per-lane branches around
                // those places taken as the console takes them, by the whole wave at once
                // ([`widen`]), at two group barriers per such branch.
                if wide_on {
                    let bases = [
                        deep.as_ref().map(|f| &f.0),
                        forms[1].1.as_ref().map(|f| &f.0),
                        forms[0].1.as_ref().map(|f| &f.0),
                        Some(p),
                    ];
                    if let Some(base) = bases.into_iter().flatten().next() {
                        let again = widen(c, native, base, why);
                        report("wave-wide branches", &again);
                        if done(&again) {
                            return again.map(|(shader, _)| shader);
                        }
                    }
                }
                if strict {
                    break;
                }
            }
            if !local_on || exact_only {
                continue;
            }
            for (name, f) in &forms {
                if let Some((p, st, io, res)) = f
                    && idiom(p, st) == exact
                {
                    let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
                    report(&format!("local waves ({}), {name}", if exact { "idiom" } else { "APPROXIMATE" }), &local);
                    if done(&local) {
                        return local.map(|(shader, _)| shader);
                    }
                }
            }
            if idiom(p, st) == exact {
                let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
                report(if exact { "local waves (idiom)" } else { "local waves (APPROXIMATE)" }, &local);
                if done(&local) {
                    return local.map(|(shader, _)| shader);
                }
            }
        }
        if local_on && !exact_only {
            // Last: every mask and lane read per host wave.
            if !strict {
                for (name, f) in &forms {
                    if let Some((p, st, io, res)) = f {
                        let local = lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res));
                        report(&format!("local waves (APPROXIMATE, any mask), {name}"), &local);
                        if done(&local) {
                            return local.map(|(shader, _)| shader);
                        }
                    }
                }
                let local = lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res));
                report("local waves (APPROXIMATE, any mask)", &local);
                if done(&local) {
                    return local.map(|(shader, _)| shader);
                }
            }
        }
        // Last: with `MUD_WAVE_FOLDED=1` the programs past the 255 host VGPRs, and with
        // folding off a program no other form takes (its dispatches dropped otherwise);
        // `MUD_WAVE_FOLDED=0` leaves them out.
        if crate::fold::enabled()
            && !fold_tried.get()
            && fold_named(c)
            && !crate::fold::fits_host_regs(native.vgprs)
            && let Ok(shader) = try_fold("past 255 host VGPRs")
        {
            return Ok(shader);
        }
        if !crate::fold::enabled()
            && !fold_tried.get()
            && crate::fold::last_resort()
            && fold_named(c)
            && let Ok(shader) = try_fold("last resort")
        {
            return Ok(shader);
        }
    }
    // SCC of a mask operation joined with a scalar test behind a per-lane skip (the 32-lane
    // trace programs): right once the wave takes that skip together ([`widen`]; the
    // lowering has named the skipped blocks).
    let original = match original {
        Err(ShaderError::Unsupported { what, .. })
            if native.stage == HwStage::Cs
                && what == lower::LANE_MASK
                && std::env::var_os("MUD_WAVE_WIDE").is_none_or(|v| v != "0") =>
        {
            let again = widen(c, native, p, std::env::var_os("MUD_WAVE_WHY").is_some());
            match again {
                Ok(_) => again,
                Err(_) => emit_program(c, native, p, st, io, res),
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
    let p = ir::thread_edges(p, &edges)?;
    let st = structure::structure(&p)?;
    let io = io::raise(&p, native)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
    emit_program(c, native, &p, &st, &io, &res).map(|(shader, _)| shader)
}

/// `p` (a console wave64 compute program on a host of 32-lane waves) with the per-lane
/// branches around its cross-lane code taken wave-wide ([`structure::structure_wide`]): the
/// lowering names the blocks where the two host waves must meet and could not
/// (`lower::take_needs`), the branches whose regions hold them are widened, and so on until
/// it translates or a branch cannot be widened. Only where a thread group is one console
/// wave: with several, the waves of a group would decide differently and a barrier inside
/// such a branch would wait for threads that never come.
fn widen(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    why: bool,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    const NOT: ShaderError = ShaderError::Unsupported {
        offset: 0,
        what: "wave-wide branches in a thread group of several console waves",
    };
    match native.io {
        // (a program whose waves are the host's meets no one: no barrier, any group)
        crate::native::StageIo::Cs(_) if !(native.wave64 && lower::host_max_wave() == 32) => {}
        crate::native::StageIo::Cs(cs) if cs.threads.iter().product::<u32>() == 64 => {}
        crate::native::StageIo::Cs(cs) => {
            if why {
                eprintln!("WAVE64-WIDE not tried: thread groups of {:?}", cs.threads);
            }
            return Err(NOT);
        }
        _ => return Err(NOT),
    }
    let mut wide = std::collections::HashSet::new();
    loop {
        let st = structure::structure_wide(p, &wide)?;
        let io = io::raise(p, native)?;
        let res = resource::track(p, &native.layout, native.stage, Some(&st))?;
        lower::take_needs();
        let r = emit_program(c, native, p, &st, &io, &res);
        let needs = lower::take_needs();
        // (or translated for 64-lane waves still: shared memory read and written where not
        // every lane runs, whose blocks the lowering names too)
        let stuck = matches!(&r, Err(ShaderError::Unsupported { what, .. })
                if lower::needs_every_lane(what) || *what == lower::LANE_MASK && !needs.is_empty())
            || matches!(&r, Ok((_, Some(64)))) && !needs.is_empty();
        if !stuck {
            if why {
                eprintln!("WAVE64-WIDE {} branches taken wave-wide", wide.len());
            }
            return r;
        }
        let more: Vec<usize> = lower::branches_around(&st, &needs)
            .unwrap_or_default()
            .into_iter()
            .filter(|b| !wide.contains(b))
            .collect();
        if more.is_empty() {
            if why {
                eprintln!("WAVE64-WIDE stopped with {} branches wave-wide: a branch around it cannot be", wide.len());
            }
            return r;
        }
        wide.extend(more);
    }
}

// Folding (`crate::fold`), ported from the RTX 5070 tree (Darner 2026.12.03.01,
// `crates/darner-shader/src/emit/mod.rs`, GPL-3.0-or-later): reached only for a console wave64
// compute program on a host of 32-lane waves (`lower::host_max_wave() == 32`), never on an AMD
// card's 64-lane waves.

/// The form of folded translations: bump it with any change to what folding makes.
const FOLD_FORM: u32 = 1;

/// Folding's part of a shader cache's key: its form and switches (`MUD_WAVE_FOLDED`,
/// `_ONLY`, `_SKIP`, `_FIRST`), on a host of 32-lane waves only, where folding is reached.
/// `None` elsewhere, so an AMD card's translations keep their key.
pub fn fold_key() -> Option<String> {
    if lower::host_max_wave() != 32 {
        return None;
    }
    let mut key = format!("fold {FOLD_FORM}");
    for name in ["MUD_WAVE_FOLDED", "MUD_WAVE_FOLDED_ONLY", "MUD_WAVE_FOLDED_SKIP", "MUD_WAVE_FOLDED_FIRST"] {
        key.push('\0');
        key.push_str(name);
        if let Some(value) = std::env::var_os(name) {
            key.push('=');
            key.push_str(&value.to_string_lossy());
        }
    }
    Some(key)
}

/// Whether a folded program's instruction relies on the console wave's lanes running
/// together: an LDS access (not a lane swizzle or permute, which no memory carries) or a
/// group barrier.
fn shares_lanes(i: &ir::Inst) -> bool {
    let n = i.name();
    n == "s_barrier"
        || matches!(i.fields, crate::gfx10::Fields::Ds { .. }) && !(n.starts_with("ds_swizzle") || n.contains("permute"))
}

/// The branches a folded program takes wave-wide (see `folded`): every branch on a lane mask
/// when the program uses LDS or group barriers, else none.
pub(crate) fn wave_wide_branches(p: &ir::Program, st: &structure::Structured) -> std::collections::HashSet<usize> {
    if !p.blocks.iter().flat_map(|b| &b.insts).any(shares_lanes) {
        return std::collections::HashSet::new();
    }
    (0..p.blocks.len()).filter(|&b| st.wave_any.get(b).copied().flatten().is_some()).collect()
}

/// Whether the console code sets EXEC to every lane (`s_or_saveexec_b64 s[0:1], -1`,
/// `s_mov_b64 exec, -1`): lanes that left come back.
fn widens_exec(native: &NativeProgram) -> bool {
    use crate::gfx10::{Fields, Operand};
    let code = native.patched_code();
    let Ok(list) = crate::gfx10::decode(&code) else { return false };
    list.iter().any(|i| {
        let Some(name) = i.name() else { return false };
        let Fields::Sop { dst, src, .. } = i.fields(true) else { return false };
        // (-1 is the inline constant 193)
        src.iter().any(|s| matches!(s, Operand::Const(193)))
            && (name.contains("saveexec") || matches!(dst, Some(Operand::Scalar { code: 126, .. })))
    })
}

/// The particle light atlas programs (`ptfx_CS_lightAtlas_Sprite` and `_Trail`) are
/// clustered-lighting loops whose every wave operation is a union, exact per half-wave
/// (`local waves`); folded they hold 2 x 129 VGPRs a host lane (past the 255 an NVIDIA
/// thread has, so they spill), 13 to 124 ms a frame of card time indoors on an RTX 5070.
const UNFOLDED_BY_DEFAULT: &[&str] = &["lightAtlas"];

/// The water's tiled light (`water_shading:CS_TransmissionVolumetrics_Tiled...`): with
/// `MUD_WAVE_FOLDED=1` folded before the wave-wide branches even past 255 host VGPRs.
const FOLDED_FIRST_BY_DEFAULT: &[&str] = &["TransmissionVolumetrics"];

/// Never folded (by DXBC digest): the reflections' programs (`sr_tracing:CS_RayPrePass_Opaque_SSR`,
/// `sr_denoising:CS_TemporalResolve*`) and the indirect light's screen probes, the RTX 5070
/// tree's wave-wide skip list (by container hash there: 068786c4b7e04851 0ffd3b911e35e7d0
/// 1069ceb574bc92ca 34992f2b65a789a5 3c9d23fa83d63d43 4031c6c05fa7ec48 441c0b3940ddfa2d
/// 6547aeeef562cc81 7168dd781ca7efb9 71883e40620a567a 780546beec578f2c 81c535cf85fd9fd5
/// cdaa46da629ca631; probes 0f9382de73901605 5964b734c70b91eb be1e7049f0bd75d0
/// c44697c4f620d86e ca91c1392fd098a4 d5f6125b52723fc9 f76abe011ea678b3). Folded they left
/// white specks on walls and ceilings and glitter in windows there. Here they keep the forms
/// they had before the fold came in.
const FOLD_SKIP_DIGESTS: [[u8; 16]; 20] = [
    [0x1f, 0x45, 0x97, 0x79, 0x5b, 0x56, 0x83, 0x50, 0xfd, 0x47, 0x3b, 0x58, 0x44, 0x20, 0xa5, 0xd9],
    [0xdd, 0xbf, 0x5b, 0xcd, 0xd3, 0x27, 0x0c, 0x06, 0x03, 0x78, 0xec, 0xa4, 0x46, 0x4e, 0xe9, 0x20],
    [0x69, 0xc8, 0xca, 0x4f, 0x25, 0x30, 0xb5, 0x64, 0x81, 0x86, 0x1f, 0x58, 0x57, 0x13, 0xbc, 0xe7],
    [0x75, 0x14, 0x92, 0xca, 0xb0, 0x0e, 0x6b, 0xa0, 0x87, 0xd7, 0x37, 0x09, 0x06, 0xed, 0xf2, 0x0a],
    [0x87, 0x75, 0xa4, 0x1c, 0x70, 0xb5, 0x0c, 0x9d, 0xce, 0xd6, 0x70, 0x73, 0x59, 0x8f, 0xda, 0xa5],
    [0xcd, 0x20, 0x65, 0xfd, 0xd2, 0x92, 0x7b, 0x7a, 0x24, 0x73, 0xaa, 0x25, 0xd6, 0x88, 0xcf, 0x14],
    [0x5f, 0x1d, 0x2f, 0x31, 0x5d, 0x91, 0xa7, 0x86, 0x18, 0x33, 0x66, 0xa8, 0x09, 0x93, 0xc7, 0x85],
    [0x1b, 0x0e, 0x58, 0x92, 0xc8, 0xb4, 0x0b, 0xba, 0x06, 0x17, 0xe8, 0x66, 0x16, 0x14, 0x5f, 0x09],
    [0xad, 0x9b, 0x96, 0x01, 0xbb, 0x2b, 0x2a, 0x5e, 0x7a, 0x77, 0xfb, 0xdc, 0x6a, 0x44, 0x12, 0x60],
    [0x2b, 0x53, 0xca, 0x68, 0x7f, 0xa9, 0xa5, 0xe8, 0x68, 0xfc, 0x60, 0x03, 0x62, 0x7b, 0xc6, 0x0e],
    [0xab, 0xdf, 0x35, 0xfa, 0x81, 0x01, 0x9d, 0x37, 0x8f, 0x0e, 0x1e, 0x74, 0x74, 0xb1, 0x1a, 0xbb],
    [0x83, 0x2a, 0xda, 0x81, 0x6e, 0x75, 0x0b, 0x0c, 0x42, 0x65, 0x1c, 0x6c, 0xa5, 0x8e, 0xe5, 0x3c],
    [0xcd, 0xbe, 0xec, 0x94, 0x72, 0x3f, 0xcd, 0x7a, 0xe0, 0x05, 0x91, 0x85, 0x01, 0xad, 0x65, 0xdb],
    [0x8f, 0xa0, 0xbc, 0xb6, 0x4e, 0xfb, 0x82, 0xf1, 0xcc, 0xe4, 0x75, 0x86, 0x87, 0x70, 0x74, 0x9c],
    [0xfa, 0xf2, 0xf5, 0x39, 0xe1, 0x4d, 0x98, 0x63, 0x1b, 0x0b, 0xd8, 0x4a, 0x99, 0xbd, 0x3b, 0x83],
    [0xe0, 0x2e, 0xae, 0x8e, 0xc1, 0xda, 0xcc, 0x87, 0x16, 0x44, 0x11, 0xc8, 0x08, 0x57, 0xf8, 0xd8],
    [0xb3, 0xb8, 0xff, 0x8d, 0x35, 0x52, 0x85, 0xee, 0x91, 0xd8, 0x95, 0xe7, 0xaf, 0x66, 0x0f, 0x59],
    [0x25, 0x33, 0x37, 0x38, 0x8f, 0xcd, 0xa0, 0xd9, 0x76, 0xd4, 0xbc, 0xb5, 0x6d, 0x59, 0xa0, 0xaf],
    [0x93, 0x2b, 0xce, 0x40, 0x8f, 0xee, 0xd6, 0xb9, 0x3b, 0xd0, 0xee, 0xe5, 0xb5, 0x1a, 0xb1, 0x9f],
    [0xf2, 0x6d, 0x9e, 0x88, 0x20, 0x0b, 0x6a, 0xcf, 0x60, 0x6b, 0x04, 0x1f, 0x74, 0x38, 0xe0, 0x76],
];

/// Never folded either (by DXBC digest): programs whose folded form the RTX 5070 Ti's driver
/// refuses as a pipeline ("not enough memory resources") where their earlier form makes one, so
/// folding would drop their dispatches. `GpuParticleUpdate:CS_UpdateSkinnedAttachMeshTreeParticles`
/// (container hash c1eee35dbc50a9ef), 2026-12-05.
const FOLD_REFUSED_DIGESTS: [[u8; 16]; 1] =
    [[0x07, 0xd1, 0xcc, 0xf3, 0x3c, 0x9b, 0x4b, 0x4c, 0x76, 0x19, 0xea, 0xff, 0xba, 0x86, 0x96, 0xed]];

/// The texts of a comma-separated list in the environment variable `name`, if it is set.
fn env_texts(name: &str) -> Option<Vec<String>> {
    std::env::var(name)
        .ok()
        .map(|v| v.split(',').map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect())
}

/// Whether a part of `c` holds one of `texts` (a program name, `CS_ShadowRender`...).
fn container_holds(c: &Container, texts: &[String]) -> bool {
    texts.iter().any(|t| {
        let t = t.as_bytes();
        c.parts.iter().any(|p| p.data.windows(t.len()).any(|w| w == t))
    })
}

/// Whether `c` may be folded. For finding which folded program does what:
/// `MUD_WAVE_FOLDED_ONLY=<text>,<text>...` folds only containers holding one of the texts,
/// `MUD_WAVE_FOLDED_SKIP=<text>,...` none that hold one (unset: [`UNFOLDED_BY_DEFAULT`]; set
/// empty, nothing skipped by name). [`FOLD_SKIP_DIGESTS`] and [`FOLD_REFUSED_DIGESTS`] are
/// never folded.
fn fold_named(c: &Container) -> bool {
    type Texts = std::sync::OnceLock<Option<Vec<String>>>;
    static ONLY: Texts = std::sync::OnceLock::new();
    static SKIP: Texts = std::sync::OnceLock::new();
    let only = ONLY.get_or_init(|| env_texts("MUD_WAVE_FOLDED_ONLY"));
    let skip = SKIP.get_or_init(|| {
        env_texts("MUD_WAVE_FOLDED_SKIP").or_else(|| Some(UNFOLDED_BY_DEFAULT.iter().map(|t| t.to_string()).collect()))
    });
    !FOLD_SKIP_DIGESTS.contains(&c.digest)
        && !FOLD_REFUSED_DIGESTS.contains(&c.digest)
        && only.as_ref().is_none_or(|l| container_holds(c, l))
        && !skip.as_ref().is_some_and(|l| container_holds(c, l))
}

/// Programs folded (with `MUD_WAVE_FOLDED=1`) before the wave-wide branches even past
/// [`crate::fold::fits_host_regs`]: `MUD_WAVE_FOLDED_FIRST=<text>,...`; unset,
/// [`FOLDED_FIRST_BY_DEFAULT`]; set empty, none.
fn fold_first(c: &Container) -> bool {
    static FIRST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let first = FIRST.get_or_init(|| {
        env_texts("MUD_WAVE_FOLDED_FIRST").unwrap_or_else(|| FOLDED_FIRST_BY_DEFAULT.iter().map(|t| t.to_string()).collect())
    });
    container_holds(c, first)
}

/// `native` (a console wave64 compute program) folded for a host of 32-lane waves
/// ([`crate::fold`]): the wave32 program the rewrite makes, through every stage as any
/// wave32 program goes.
fn folded(c: &Container, native: &NativeProgram, why: bool) -> Result<HostShader, ShaderError> {
    let (f, info) = crate::fold::fold(native).map_err(|(offset, what)| ShaderError::Unsupported { offset, what })?;
    if why {
        eprintln!(
            "WAVE64-FOLD {} console VGPRs, {} host threads per group, {} bytes of code",
            info.console_vgprs,
            info.host_threads,
            f.code.len()
        );
    }
    // `MUD_FOLD_DUMP=<folder>` (with `MUD_WAVE_WHY`): the folded code as text
    if why && let Some(dir) = std::env::var_os("MUD_FOLD_DUMP") {
        let mut text = String::new();
        for i in crate::gfx10::decode(&f.code).unwrap_or_default() {
            let words: Vec<String> = i.words.iter().map(|w| format!("{w:08X}")).collect();
            text.push_str(&format!("{:06x}: {:<28} {}\n", i.offset, words.join(" "), i.text(false)));
        }
        let name = c.digest.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>();
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}.fold.txt")), text);
    }
    let p = crate::spill::build(&f)?;
    // The folded code's EXEC branches (`s_cbranch_execz` / `_execnz` on the console wave's
    // EXEC), which the wave takes together where it must (`structure_wide`), as the console
    // does: one host wave is one console wave.
    let exec_branches: std::collections::HashSet<usize> = p
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            matches!(b.exit, ir::Exit::Branch { .. })
                && b.insts.last().is_some_and(|i| matches!(i.name(), "s_cbranch_execz" | "s_cbranch_execnz"))
        })
        .map(|(i, _)| i)
        .collect();
    // ... and, in a program with LDS or barriers, every other branch on a lane mask too (SCC
    // of a mask operation, VCC), which that structure names
    let wide_exec = |what: &str| {
        if why {
            eprintln!("WAVE64-FOLD {what}: {} EXEC branches taken wave-wide", exec_branches.len());
        }
        match structure::structure_wide(&p, &exec_branches) {
            Ok(st) => {
                let more = wave_wide_branches(&p, &st);
                if more.is_subset(&exec_branches) {
                    Ok(st)
                } else {
                    let all: std::collections::HashSet<usize> = exec_branches.union(&more).copied().collect();
                    if why {
                        eprintln!("WAVE64-FOLD LDS or barriers: {} lane-mask branches taken wave-wide", all.len());
                    }
                    structure::structure_wide(&p, &all)
                }
            }
            e => e,
        }
    };
    // A lane that an EXEC branch takes elsewhere per lane (`v_cmpx`, then `s_cbranch_execz` to
    // the end) is gone for the rest of the host's program; a console wave that sets EXEC to
    // every lane again (`s_or_saveexec_b64 s[0:1], -1` before a wave OR) runs it on and reads
    // it: such a program takes its EXEC branches wave-wide. So does one whose lanes would
    // decide them on conditions over both halves' compares too large to follow.
    let st = if widens_exec(native) {
        wide_exec("EXEC set to every lane again")
    } else {
        match structure::structure(&p) {
            Err(ShaderError::Isa { reason: "lane conditions too large", .. }) => wide_exec("lane conditions too large"),
            // Branches on lane masks are the wave's on the console: all 64 lanes write LDS before
            // any reads it, and every thread of the group reaches a group barrier. A program that
            // uses LDS or barriers takes every branch on a lane mask wave-wide, which one host
            // wave per console wave makes exact.
            Ok(st) => {
                let wide = wave_wide_branches(&p, &st);
                if wide.is_empty() {
                    Ok(st)
                } else {
                    if why {
                        eprintln!("WAVE64-FOLD LDS or barriers: {} lane-mask branches taken wave-wide", wide.len());
                    }
                    structure::structure_wide(&p, &wide)
                }
            }
            Err(e) => Err(e),
        }
    };
    let res = resource::track(&p, &f.layout, f.stage, st.as_ref().ok())?;
    let io = io::raise(&p, &f)?;
    let st = st?;
    lower::with_folded(|| emit(c, &f, &p, &st, &io, &res))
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
    // Interpolation as DXC declares it by default; pixel inputs that are
    // read get the mode their barycentrics say.
    let interpolated = if pixel { &mut inputs } else { &mut outputs };
    for e in interpolated {
        e.interp = match (e.kind, e.comp) {
            (3, _) => 4,
            // Constant, as DXC declares it (the AMD compiler crashed on a
            // front face without a mode).
            (13, _) => 1,
            // Until a read says which mode (`lower`).
            (28, _) => 2,
            (0 | 6 | 7, 9) => 2,
            (0, _) => 1,
            _ => 0,
        };
    }
    // (DexNom/VIctory 5f4c3df4.)
    if matches!(native.stage, HwStage::Vs | HwStage::Gs)
        && let Some(psv) = c.part(FourCC::PSV0)
    {
        vertex_output_interpolation(psv.data, &mut outputs)?;
    }
    if native.stage == HwStage::Gs {
        geometry_state(c, native)?;
        // A geometry shader's inputs carry the modes the vertex shader
        // declares its outputs with (`rect.rs`).
        for e in &mut inputs {
            e.interp = match (e.kind, e.comp) {
                (3, _) => 4,
                (0 | 6 | 7, 9) => 2,
                (0, _) => 1,
                _ => 0,
            };
        }
    }
    // With a conservative depth output (SV_DepthLessEqual, GreaterEqual) DXIL
    // wants the position centroid (or per sample), as DXC declares it then.
    if pixel && outputs.iter().any(|e| matches!(e.kind, 18 | 19)) {
        for e in inputs.iter_mut().filter(|e| e.kind == 3) {
            e.interp = 5;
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
    // The resource kinds the console compiler noted for the descriptor loads
    // (it notes some of them): what tells a cube array's 2D-array accesses.
    let view_kinds = c
        .part(FourCC::DXIL)
        .and_then(|d| crate::native::program_notes(d.data).ok())
        .and_then(|notes| notes.into_iter().find(|n| n.stage == native.stage))
        .map(|n| n.descriptor_loads.iter().map(|d| (d.at, d.kind)).collect())
        .unwrap_or_default();
    let l = lower::with_view_kinds(view_kinds, || {
        lower::lower(&lower::Parts {
            native,
            p,
            st,
            io,
            res,
            inputs,
            outputs,
            prims,
            mesh_stride,
        })
    })?;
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
                    if cmp_sampler_fix() {
                        s.filter = compare_filter(s.filter);
                    }
                }
                s
            })
            .collect(),
        samplers: l.samplers,
        root_cbvs: l.root_cbvs,
        root_srvs: l.root_srvs,
        root_uavs: l.root_uavs,
        root_indexed_views: res.root_indexed_views.clone(),
    };
    Ok((shader, wave_size))
}

/// Refuses a geometry program whose pipeline state the host stage cannot
/// declare as the console has it: the container's `PSV0` (geometry info:
/// input primitive, output topology, stream mask; then the maximum vertex
/// count) must say triangles in, triangle strips out on stream 0, and the
/// stage data ([`crate::native::GsIo`]) the same maximum, with one
/// invocation's output that many vertices.
fn geometry_state(c: &Container, native: &NativeProgram) -> Result<(), ShaderError> {
    use crate::dxbc::u32_at;
    let unsupported = |what| ShaderError::Unsupported { offset: 0, what };
    let crate::native::StageIo::Gs(gs) = &native.io else {
        return Err(unsupported("a geometry program without its stage data"));
    };
    let psv = c
        .part(FourCC::PSV0)
        .map(|p| p.data)
        .ok_or(unsupported("a geometry program without PSV0"))?;
    // Size, then PSVRuntimeInfo0 (24 bytes) and Info1 (stage at 24, the
    // maximum vertex count a u16 at 26).
    let info = u32_at(psv, 0)? as usize;
    let at = |k: usize| u32_at(psv, 4 + k);
    if info < 28 || psv.len() < 4 + 28 {
        return Err(unsupported("a geometry program without its PSV0 geometry info"));
    }
    let (input, topology, streams) = (at(0)?, at(4)?, at(8)?);
    let stage = psv[4 + 24];
    let max = u32::from(u16::from_le_bytes([psv[4 + 26], psv[4 + 27]]));
    if stage != 2 {
        return Err(unsupported("a geometry program whose PSV0 is not a geometry stage's"));
    }
    if input != 3 {
        return Err(unsupported("a geometry program of other primitives than triangles"));
    }
    if topology != 5 || streams != 1 {
        return Err(unsupported("a geometry program that emits other than triangle strips on stream 0"));
    }
    if max == 0 || max != gs.max_vertices || gs.vertex_dwords == 0 || gs.primitive_dwords != max * gs.vertex_dwords {
        return Err(unsupported("geometry stage data that disagrees with PSV0"));
    }
    Ok(())
}

/// The title's vertex output interpolation lives in PSV0. A float packed
/// beside an integer can be explicitly constant, as can a float on its own.
/// OSG1 supplies the physical rows and columns used to match both tables.
fn vertex_output_interpolation(
    mut data: &[u8],
    outputs: &mut [container::SigElement],
) -> Result<(), ShaderError> {
    const TRUNCATED: ShaderError =
        ShaderError::Malformed("truncated vertex pipeline validation data");
    fn take<'a>(data: &mut &'a [u8], len: usize) -> Result<&'a [u8], ShaderError> {
        let (head, tail) = data.split_at_checked(len).ok_or(TRUNCATED)?;
        *data = tail;
        Ok(head)
    }
    fn size(data: &mut &[u8]) -> Result<usize, ShaderError> {
        Ok(u32::from_le_bytes(take(data, 4)?.try_into().unwrap()) as usize)
    }
    let info_size = size(&mut data)?;
    let info = take(&mut data, info_size)?;
    // PSVRuntimeInfo0 has no signature. PSVRuntimeInfo1 and later share
    // these stage and signature count fields (stage 1 vertex, 2 geometry).
    if info.len() < 36 || !matches!(info[24], 1 | 2) || info[29] == 0 {
        return Ok(());
    }
    let resources = size(&mut data)?;
    if resources != 0 {
        let stride = size(&mut data)?;
        take(&mut data, resources.checked_mul(stride).ok_or(TRUNCATED)?)?;
    }
    let strings = size(&mut data)?;
    take(&mut data, strings)?;
    let indices = size(&mut data)?;
    take(&mut data, indices.checked_mul(4).ok_or(TRUNCATED)?)?;
    let stride = size(&mut data)?;
    if stride < 16 {
        return Err(TRUNCATED);
    }
    let count = usize::from(info[28]) + usize::from(info[29]);
    let elements = take(&mut data, count.checked_mul(stride).ok_or(TRUNCATED)?)?;
    for record in elements.chunks_exact(stride).skip(usize::from(info[28])) {
        let packed = record[10];
        if packed & 0x40 == 0 {
            continue;
        }
        if record[13] > 7 {
            return Err(ShaderError::Malformed("invalid vertex output interpolation"));
        }
        let first = u32::from(record[9]);
        let rows = first..first + u32::from(record[8]);
        for output in outputs.iter_mut().filter(|e| {
            e.row.is_some_and(|r| rows.contains(&r))
                && e.col == ((packed >> 4) & 3)
                && e.cols == (packed & 15)
                && e.kind == record[11]
        }) {
            output.interp = record[13];
        }
    }
    Ok(())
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
mod tests {
    #[test]
    fn only_the_reflections_trace_is_left_untraced() {
        assert!(super::reflection_trace(b".. CS_RaytraceVBuffer_Opaque_1234abcd_Wrapped .."));
        assert!(!super::reflection_trace(b".. CS_GatherAlphaVBuffer_WithFar_1234abcd_Wrapped .."));
        assert!(!super::reflection_trace(b".. CS_ScreenProbes_TraceRays_1234abcd_Wrapped .."));
        assert!(!super::reflection_trace(b"CS_RaytraceVBuffer_Opaque but no name"));
    }

    use super::bitcode::Attr;
    use super::lower::LOOP_LIMIT;
    use super::parse_loop_limit;

    /// The LLVM text `dxc -dumpbin` prints for a DXIL container, when dxc
    /// is installed.
    #[cfg(windows)]
    fn dump_dxil(container: &[u8]) -> Option<String> {
        let dxc = match std::env::var_os("MUD_PC_DXC") {
            Some(p) => std::path::PathBuf::from(p),
            None => super::validator::Validator::default_path()?.with_file_name("dxc.exe"),
        };
        if !dxc.exists() {
            return None;
        }
        let file = std::env::temp_dir().join(format!("mudskipper-interp-{}.dxil", std::process::id()));
        std::fs::write(&file, container).ok()?;
        let out = std::process::Command::new(dxc)
            .arg("-dumpbin")
            .arg(&file)
            .output()
            .ok()?;
        let _ = std::fs::remove_file(&file);
        assert!(
            out.status.success(),
            "dxc -dumpbin failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    #[cfg(windows)]
    #[test]
    fn interpolated_f16_writes_the_op_sel_half_with_modifiers() {
        // p1_f32 v2, v0, attr0.x; then a p2_f16 completing it into v3, which holds a value
        // (v2's own is no number here: a first half is evaluated with its second).
        let p2 = |dst_high: bool, omod: u32, clamp: bool| {
            let vgpr = |n: u32| 256 + n;
            let mut w0 = 0x35u32 << 26 | 0x35au32 << 16 | 3;
            if dst_high {
                w0 |= 1 << 14; // op_sel[3]: the high destination half.
            }
            if clamp {
                w0 |= 1 << 15;
            }
            let w1 = vgpr(1) << 9 | vgpr(2) << 18;
            [w0, w1 | omod << 27]
        };
        let dump = |dst_high: bool, omod: u32, clamp: bool| {
            let [w0, w1] = p2(dst_high, omod, clamp);
            let words = [
                0x7E06_0301u32, // v_mov_b32 v3, v1
                0xC808_0000, // v_interp_p1_f32 v2, v0, attr0.x
                w0,
                w1, // v_interp_p2_f16 v3, attr0, v1, v2
                0xF800_180F,
                0x0303_0303, // exp mrt0, v3, v3, v3, v3 done vm
                0xBF81_0000,
            ];
            let native = super::NativeProgram {
                stage: super::HwStage::Ps,
                wave64: false,
                vgprs: 4,
                layout: vec![],
                used: vec![],
                io: crate::native::StageIo::Ps {
                    inputs: vec![crate::native::PsInput {
                        usage: crate::native::Usage::Generic,
                        row: 0,
                        mask: 0b1111,
                        attr: 0,
                        flat: false,
                        fp16: true,
                        pack2: false,
                        row2: 0,
                    }],
                    input_addr: 2,
                    db_shader_control: 0,
                    patches: vec![],
                },
                code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            };
            let el = |name: &str, kind, usage, half| SigElement {
                name: name.into(),
                index: 0,
                kind,
                comp: 9,
                interp: 0,
                row: Some(0),
                col: 0,
                cols: 4,
                usage,
                half,
            };
            let isg1 = super::container::signature(&[el("TEXCOORD", 0, 0, true)], true);
            let osg1 = super::container::signature(&[el("SV_Target", 16, 15, false)], false);
            let bytes =
                crate::dxbc::build(&[(super::FourCC::ISG1, &isg1), (super::FourCC::OSG1, &osg1)]);
            let c = super::Container::parse(&bytes).unwrap();
            let p = crate::ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
            let st = crate::structure::structure(&p).unwrap();
            let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
            let io = crate::io::raise(&p, &native).unwrap();
            super::emit(&c, &native, &p, &st, &io, &res).unwrap().dxil
        };
        let (Some(low), Some(high)) = (
            dump_dxil(&dump(false, 0, false)),
            dump_dxil(&dump(true, 1, true)),
        ) else {
            eprintln!("no dxc.exe; DXIL check skipped");
            return;
        };
        // The low-half write keeps the destination's high half.
        assert!(low.contains("-65536"), "low write keeps the high half");
        // The high-half write shifts the result up by 16.
        assert!(high.contains("shl i32"), "op_sel[3] writes the high half");
        // omod mul:2 and clamp (dx.op.unary.f32, opcode 7) are applied.
        assert!(high.contains("2.000000e+00"), "omod multiplies by two");
        assert!(
            high.contains("dx.op.unary.f32(i32 7"),
            "clamp saturates the result"
        );
        assert!(!low.contains("dx.op.unary.f32(i32 7"));
    }

    #[test]
    fn the_clean_up_switch_parses_or_runs_every_pass() {
        let (all, usual) = (super::bitcode::opt::ALL, super::bitcode::opt::DEFAULT);
        assert_eq!(usual, 63, "the passes of the builds before the wide loads");
        assert_eq!(parse_shader_opt(None), usual);
        assert_eq!(parse_shader_opt(Some("0")), 0);
        assert_eq!(parse_shader_opt(Some(" 1 ")), 1);
        assert_eq!(parse_shader_opt(Some("0x1")), 1);
        assert_eq!(parse_shader_opt(Some("127")), 127, "the wide loads without the fixed reads");
        assert_eq!(parse_shader_opt(Some("191")), usual | super::bitcode::opt::FIXED);
        assert_eq!(parse_shader_opt(Some("255")), all);
        assert_eq!(parse_shader_opt(Some("0xffffffff")), all);
        assert_eq!(parse_shader_opt(Some("on")), usual);
    }

    #[test]
    fn the_loop_limit_switch_parses_or_falls_back() {
        assert_eq!(parse_loop_limit(None), LOOP_LIMIT);
        assert_eq!(parse_loop_limit(Some("4096")), 4096);
        assert_eq!(parse_loop_limit(Some(" 0x1000 ")), 4096);
        assert_eq!(parse_loop_limit(Some("1")), 1);
        for bad in ["", "0", "-5", "lots", "0x", "4294967296"] {
            assert_eq!(parse_loop_limit(Some(bad)), LOOP_LIMIT, "{bad:?}");
        }
    }
    use super::container::SigElement;
    use super::shader::Shader;
    use super::*;
    use crate::native::{ComputeIo, StageIo};

    /// `DB_SHADER_CONTROL.DEPTH_BEFORE_SHADER` becomes the entry's
    /// ForceEarlyDepthStencil (bit 3 of its ShaderFlags), which dxil.dll,
    /// where there is one, accepts. `0x1450` is the title's `PS_AlphaPrepass`
    /// (tests first, kills, runs even if it colours nothing), `0x50` one that
    /// kills and tests as the hardware likes.
    #[test]
    fn tests_before_the_program_are_declared() {
        let el = |name: &str, kind| SigElement {
            name: name.into(),
            index: 0,
            kind,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: if kind == 16 { 4 } else { 1 },
            usage: 15,
            half: false,
        };
        let io = |db_shader_control| StageIo::Ps {
            inputs: vec![],
            input_addr: 0,
            db_shader_control,
            patches: vec![],
        };
        let target = [el("SV_Target", 16)];
        for (control, want) in [(0x1450, true), (0x1010, true), (0x50, false), (0x10, false), (0x200, false), (0x70, false)] {
            assert_eq!(super::lower::tests_before(&io(control), &target), want, "{control:#x}");
        }
        // What the test is of comes out of the program.
        for kind in 17..=20 {
            assert!(!super::lower::tests_before(&io(0x1050), &[el("SV_Depth", kind)]));
        }
        assert!(!super::lower::tests_before(&StageIo::None, &target));
        let words = [
            0x7E00_02F2u32, // v_mov_b32 v0, 1.0
            0xF800_180F,
            0x0000_0000, // exp mrt0, v0, v0, v0, v0 done vm
            0xBF81_0000,
        ];
        let flags_of = |control| {
            let native = NativeProgram {
                stage: HwStage::Ps,
                wave64: false,
                vgprs: 2,
                layout: vec![],
                used: vec![],
                io: io(control),
                code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            };
            let osg1 = container::signature(&target, false);
            let bytes = crate::dxbc::build(&[(FourCC::OSG1, &osg1)]);
            let c = Container::parse(&bytes).unwrap();
            let p = crate::ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
            let st = crate::structure::structure(&p).unwrap();
            let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
            let io = crate::io::raise(&p, &native).unwrap();
            let mut out = emit(&c, &native, &p, &st, &io, &res).unwrap();
            #[cfg(windows)]
            if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
                v.validate(&mut out.dxil).unwrap();
            }
            out.dxil
        };
        assert_ne!(flags_of(0x1450), flags_of(0x50), "the flag is in the module");
        assert_eq!(flags_of(0x10), flags_of(0x50), "and nothing else of the state is");
    }

    /// A pixel shader writing SV_StencilRef (channel y of `exp mrtz`).
    /// DXC sets ShaderFlags.StencilRef (bit 11) for a pixel shader whose
    /// output signature has SV_StencilRef, and the feature bit
    /// D3D_SHADER_FEATURE_STENCIL_REF (0x200) in SFI0; the validator checks
    /// both against the module.
    #[test]
    fn a_stencil_export_declares_the_stencil_ref_feature() {
        let words = [
            0x7E00_02F2u32, // v_mov_b32 v0, 1.0
            0x7E02_0285,    // v_mov_b32 v1, 5
            0xF800_1883,
            0x0000_0100, // exp mrtz v0, v1, off, off done vm
            0xBF81_0000,
        ];
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 2,
            layout: vec![],
            used: vec![],
            io: StageIo::Ps {
                inputs: vec![],
                input_addr: 0,
                db_shader_control: 0,
                patches: vec![],
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let el = |name: &str, kind, comp| SigElement {
            name: name.into(),
            index: 0,
            kind,
            comp,
            interp: 0,
            row: None,
            col: 0,
            cols: 1,
            usage: 1,
            half: false,
        };
        let osg1 =
            container::signature(&[el("SV_Depth", 17, 9), el("SV_StencilRef", 20, 5)], false);
        let bytes = crate::dxbc::build(&[(FourCC::OSG1, &osg1)]);
        let c = Container::parse(&bytes).unwrap();
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
        let st = structure::structure(&p).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let out = emit(&c, &native, &p, &st, &io, &res).unwrap();
        // dxil.dll, where there is one, checks the flags against the module.
        #[cfg(windows)]
        if let Ok(mut v) = super::validator::Validator::load(
            super::validator::Validator::default_path().as_deref(),
        ) {
            v.validate(&mut out.dxil.clone()).unwrap();
        }
        let host = Container::parse(&out.dxil).unwrap();
        let sfi0 = host.part(FourCC::SFI0).unwrap().data;
        let features = u64::from_le_bytes(sfi0.try_into().unwrap());
        assert_ne!(features & 0x200, 0, "SFI0 {features:#x}: no StencilRef");
    }

    /// A level query (`image_get_lod`) of a 2D array passes no array slice:
    /// DXIL's `CalculateLOD` takes the spatial coordinates only and the
    /// validator refuses a defined third one ("out of bound coord must be
    /// undef"), whatever the program left in that register.
    #[test]
    fn a_level_query_of_an_array_takes_no_slice() {
        use crate::native::{ResourceType, RootParam, UsedResource};
        let mut words = vec![
            0xBE81_0380u32,
            0xBE83_0380, // s1, s3 = 0 (upper halves of the tables)
            0xF40C_0400,
            0xFA00_0000, // 2D array SRV to s[16:23] from s[0:1]
            0xF408_0601,
            0xFA00_0000, // sampler to s[24:27] from s[2:3]
        ];
        for (reg, value) in [0.25f32, 0.5, 7.0].iter().enumerate() {
            words.extend([0x7E00_02FF | ((reg as u32) << 17), value.to_bits()]);
        }
        words.extend([
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
            // image_get_lod v[10:11], v[0:2], s[16:23], s[24:27] dmask:0x3 dim:2D_ARRAY
            0xF000_0328 | (0x60 << 18),
            0x00C4_0A00,
            0xBF8C_3F70, // s_waitcnt vmcnt(0)
            0xF800_180F,
            0x0B0A_0B0A, // exp mrt0, v10, v11, v10, v11 done vm
            0xBF81_0000,
        ]);
        let table = |slot, user_data| RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data,
            slot,
        };
        let range = |kind, words, slot, user_data| UsedResource {
            kind,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: words,
            user_data,
            slot,
        };
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 12,
            layout: vec![table(0, 0), table(1, 2)],
            used: vec![range(ResourceType::Srv, 8, 0, 0), range(ResourceType::Sampler, 4, 1, 2)],
            io: StageIo::Ps {
                inputs: vec![],
                input_addr: 0,
                db_shader_control: 0,
                patches: vec![],
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let target = SigElement {
            name: "SV_Target".into(),
            index: 0,
            kind: 16,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 0xF,
            half: false,
        };
        let osg1 = container::signature(&[target], false);
        let bytes = crate::dxbc::build(&[(FourCC::OSG1, &osg1)]);
        let c = Container::parse(&bytes).unwrap();
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
        let st = structure::structure(&p).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let out = emit(&c, &native, &p, &st, &io, &res).unwrap();
        #[cfg(windows)]
        if let Ok(mut v) = super::validator::Validator::load(
            super::validator::Validator::default_path().as_deref(),
        ) {
            v.validate(&mut out.dxil.clone()).expect("the level query validates");
        }
    }

    /// A pixel program with an ordered section, as the console compiler
    /// makes one of rasterizer ordered views (the title's hair cards keep
    /// their nearest layers that way): the wait for overlapped waves is
    /// skipped, the views inside the section are the host's ordered ones,
    /// the one after it is not.
    #[test]
    fn an_ordered_section_uses_rasterizer_ordered_views() {
        let section = [
            0xBE82_0300u32, // s_mov_b32 s2, s0
            0xBE83_0380,    // s_mov_b32 s3, 0
            0xF40C_0201,    // s_load_dwordx8 s[8:15], s[2:3], 0
            0xFA00_0000,
            0x9390_FF01, // s_bfe_u32 s16, s1, 0x2001c
            0x0002_001C,
            0x9391_FF01, // s_bfe_u32 s17, s1, 0xa0000
            0x000A_0000,
            0x8F10_8110, // s_lshl_b32 s16, s16, 1
            0x9392_FF01, // s_bfe_u32 s18, s1, 0xa0010
            0x000A_0010,
            0xBE91_0711, // s_not_b32 s17, s17
            0x9013_9F01, // s_lshr_b32 s19, s1, 31
            0x8810_8110, // s_or_b32 s16, s16, 1
            0x8112_1112, // s_add_i32 s18, s18, s17
            0xBF06_8013, // s_cmp_eq_u32 s19, 0
            0xB990_1019, // s_setreg_b32 hwreg(HW_REG_POPS_PACKER, 0, 3), s16
            0x8514_807E, // s_cselect_b32 s20, exec_lo, 0
            0x8115_11EF, // s_add_i32 s21, src_pops_exiting_wave_id, s17
            0xBF08_1215, // s_cmp_gt_u32 s21, s18
            0x8516_807E, // s_cselect_b32 s22, exec_lo, 0
            0x8814_1614, // s_or_b32 s20, s20, s22
            0x876A_147E, // s_and_b32 vcc_lo, exec_lo, s20
            0xBF87_0004, // s_cbranch_vccnz past the wait
            0xBF8E_FFFF, // s_sleep 0xffff
            0x8115_11EF, // s_add_i32 s21, src_pops_exiting_wave_id, s17
            0xBF0A_1512, // s_cmp_lt_u32 s18, s21
            0xBF84_FFFC, // s_cbranch_scc0 back to the sleep
            0x7E00_0280, // v_mov_b32 v0, 0
            0x7E02_0280, // v_mov_b32 v1, 0
            0xF000_3F88, // image_load v[2:5], v[0:1], s[8:15] dmask:0xf 2D glc dlc
            0x0002_0200,
            0x0604_04F2, // v_add_f32 v2, 1.0, v2
            0xF020_3F08, // image_store v[2:5], v[0:1], s[8:15] dmask:0xf 2D glc
            0x0002_0200,
            0xBEFC_0380, // s_mov_b32 m0, 0
            0xBF90_0007, // s_sendmsg sendmsg(MSG_ORDERED_PS_DONE)
        ];
        let end = [
            0xF800_180Fu32, // exp mrt0 v2, v2, v2, v2 done vm
            0x0202_0202,
            0xBF81_0000, // s_endpgm
        ];
        // A store after the section, through an ordinary view.
        let after = [0xF020_3F08u32, 0x0002_0200];
        let lower = |words: Vec<u32>| {
            let native = NativeProgram {
                stage: HwStage::Ps,
                wave64: false,
                vgprs: 8,
                layout: vec![crate::native::RootParam {
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                }],
                used: vec![crate::native::UsedResource {
                    kind: crate::native::ResourceType::Uav,
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    lower_bound: 0,
                    stride: 4,
                    dwords: 8,
                    user_data: 0,
                    slot: 0,
                }],
                io: StageIo::Ps {
                    inputs: vec![],
                    input_addr: 0,
                    db_shader_control: 0,
                    patches: vec![],
                },
                code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            };
            let target = SigElement {
                name: "SV_Target".into(),
                index: 0,
                kind: 16,
                comp: 9,
                interp: 0,
                row: Some(0),
                col: 0,
                cols: 4,
                usage: 15,
                half: false,
            };
            let osg1 = container::signature(&[target], false);
            let bytes = crate::dxbc::build(&[(FourCC::OSG1, &osg1)]);
            let c = Container::parse(&bytes).unwrap();
            let p = ir::build(&native.patched_code(), native.wave64, native.vgprs)?;
            let st = structure::structure(&p)?;
            let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
            let io = io::raise(&p, &native)?;
            let out = emit(&c, &native, &p, &st, &io, &res)?;
            #[cfg(windows)]
            if let Ok(mut v) = super::validator::Validator::load(
                super::validator::Validator::default_path().as_deref(),
            ) {
                v.validate(&mut out.dxil.clone()).unwrap();
            }
            let host = Container::parse(&out.dxil).unwrap();
            let sfi0 = host.part(FourCC::SFI0).unwrap().data;
            Ok::<u64, ShaderError>(u64::from_le_bytes(sfi0.try_into().unwrap()))
        };
        // D3D_SHADER_REQUIRES_ROVS
        let features = lower([&section[..], &end].concat()).unwrap();
        assert_ne!(features & 0x1000, 0, "SFI0 {features:#x}: no ROVs");
        lower([&section[..], &after, &end].concat()).unwrap();
        // The same accesses outside a section: ordinary views, no feature.
        let plain = [&section[..4], &section[28..35], &end].concat();
        let features = lower(plain).unwrap();
        assert_eq!(features & 0x1000, 0, "SFI0 {features:#x}: ROVs");
        // Without the section's start the wait stays unknown.
        let mut unmarked = [&section[..], &end].concat();
        unmarked.remove(16);
        assert!(lower(unmarked).is_err());
    }

    #[test]
    fn immediate_sampler_slots_distinguish_comparison_uses() {
        let words = [
            0xBE81_0380u32, // s_mov_b32 s1, 0
            0xF40C_0000,
            0xFA00_0000, // s_load_dwordx8 s[0:7], s[0:1], null
            0xBE88_0380, // s_mov_b32 s8, 0
            0xBE89_0380, // s_mov_b32 s9, 0
            0xBE8A_0380, // s_mov_b32 s10, 0
            0xBE8B_0380, // s_mov_b32 s11, 0
            0x7E00_02F0, // v_mov_b32 v0, 0.5 (comparison reference)
            0x7E02_02F0, // v_mov_b32 v1, 0.5 (u)
            0x7E04_02F0, // v_mov_b32 v2, 0.5 (v)
            0xBF8C_0070, // s_waitcnt vmcnt(0) lgkmcnt(0)
            0xF080_0108,
            0x0040_0301, // image_sample v3, v[1:2], s[0:7], s[8:11]
            0xF0A0_0108,
            0x0040_0400, // image_sample_c v4, v[0:2], s[0:7], s[8:11]
            0xF0BC_0108,
            0x0040_0500, // image_sample_c_lz v5, v[0:2], s[0:7], s[8:11]
            0xF080_0108,
            0x0040_0601, // image_sample v6, v[1:2], s[0:7], s[8:11]
            0xBF8C_3F70, // s_waitcnt vmcnt(0)
            0xF800_180F,
            0x0605_0403, // exp mrt0, v3, v4, v5, v6 done vm
            0xBF81_0000,
        ];
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 7,
            layout: vec![crate::native::RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 0,
                slot: 0,
            }],
            used: vec![crate::native::UsedResource {
                kind: crate::native::ResourceType::Srv,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 8,
                user_data: 0,
                slot: 0,
            }],
            io: StageIo::Ps {
                inputs: vec![],
                input_addr: 0,
                db_shader_control: 0,
                patches: vec![],
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let output = SigElement {
            name: "SV_Target".into(),
            index: 0,
            kind: 16,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        };
        let osg1 = container::signature(&[output], false);
        let bytes = crate::dxbc::build(&[(FourCC::OSG1, &osg1)]);
        let c = Container::parse(&bytes).unwrap();
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
        let st = structure::structure(&p).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let out = emit(&c, &native, &p, &st, &io, &res).unwrap();

        let sampler = StaticSampler::from_words([0; 4]);
        let comparison = StaticSampler {
            filter: sampler.filter | 0x80,
            ..sampler
        };
        assert_eq!(out.samplers, [[0; 4]; 2]);
        assert_eq!(out.static_samplers, [sampler, comparison]);
        #[cfg(windows)]
        if let Some(path) = super::validator::Validator::default_path() {
            let mut v = super::validator::Validator::load(Some(&path)).unwrap();
            v.validate(&mut out.dxil.clone()).unwrap();
        }
    }

    /// A wave64 compute program that writes only EXEC's high dword
    /// (`s_mov_b32 exec_hi, 0`) before a vector instruction. The new mask was
    /// opaque and keyed by the unchanged low dword, so building its lane bit
    /// needed the mask's own value: lowering recursed until the stack
    /// overflowed, which takes the whole process down (found by
    /// random-input testing). Now that low dword, seen with two high
    /// dwords, has no mask, and the instruction fails like any other that
    /// cannot be expressed: its result is missing, and only a side effect
    /// that uses it would stop the translation.
    #[test]
    fn an_exec_high_write_does_not_overflow_the_stack() {
        // s_mov_b32 exec_hi, 0; v_mov_b32 v1, v0; s_endpgm
        let words = [0xBEFF_0380u32, 0x7E02_0300, 0xBF81_0000];
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 2,
            layout: vec![],
            used: vec![],
            io: StageIo::Cs(ComputeIo {
                rsrc2: 0,
                threads: [64, 1, 1],
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
        let st = structure::structure(&p).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let container = crate::dxbc::build(&[]);
        let c = Container::parse(&container).unwrap();
        if let Err(e) = emit(&c, &native, &p, &st, &io, &res) {
            assert!(e.to_string().contains("its own value"), "{e}");
        }
    }

    /// A wave64 compute program: `body`, then a store of v1 to a UAV.
    fn stores_v1(body: &[u32]) -> Result<(), ShaderError> {
        use crate::native::RootParam;
        use crate::{ResourceType, RootType, UsedResource};
        // s_mov_b32 s1, 0; s_load_dwordx4 s[8:11], s[0:1], 0
        let mut words = vec![0xBE81_0380, 0xF408_0200, 0xFA00_0000];
        words.extend_from_slice(body);
        // v_lshlrev_b32 v3, 2, v0; buffer_store_dword v1, v3, s[8:11], 0 offen;
        // s_endpgm
        words.extend_from_slice(&[0x3406_0082, 0xE070_1000, 0x8002_0103, 0xBF81_0000]);
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 4,
            layout: vec![RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 0,
                slot: 0,
            }],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 0,
                slot: 0,
            }],
            io: StageIo::Cs(ComputeIo {
                rsrc2: 2,
                threads: [64, 1, 1],
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, None).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let st = structure::structure(&p).unwrap();
        let container = crate::dxbc::build(&[]);
        let c = Container::parse(&container).unwrap();
        emit(&c, &native, &p, &st, &io, &res).map(|_| ())
    }

    /// The high dword of a wave64 mask rewritten alone (`s_mov_b32 vcc_hi`
    /// or `exec_hi`): lanes 32-63 took the mask the low dword was first
    /// written with (the compare's, EXEC's on entry). Now the store refuses;
    /// without the write it translates.
    #[test]
    fn a_mask_whose_high_dword_is_rewritten_is_refused() {
        // v_cmp_eq_u32 vcc, 0, v0; v_mov_b32 v2, 11; v_cndmask_b32 v1, 0, v2, vcc
        let select = [0x7D84_0080, 0x7E04_028B, 0x0202_0480];
        // The same with v_add_co_ci_u32 v1, vcc, 0, v2, vcc.
        let carry = [0x7D84_0080, 0x7E04_028B, 0x5002_0480];
        // v_mov_b32 v1, 7
        let mov = [0x7E02_0287];
        for body in [&select[..], &carry, &mov] {
            stores_v1(body).unwrap();
        }
        // s_mov_b32 vcc_hi, 0 after the compare.
        let select_hi = [0x7D84_0080, 0xBEEB_0380, 0x7E04_028B, 0x0202_0480];
        let carry_hi = [0x7D84_0080, 0xBEEB_0380, 0x7E04_028B, 0x5002_0480];
        // s_mov_b32 exec_hi, 0; v_mov_b32 v1, 7, then the same after
        // s_mov_b64 s[2:3], exec.
        let exec_hi = [0xBEFF_0380, 0x7E02_0287];
        let exec_hi_saved = [0xBE82_047E, 0xBEFF_0380, 0x7E02_0287];
        for body in [&select_hi[..], &carry_hi, &exec_hi, &exec_hi_saved] {
            assert!(stores_v1(body).is_err(), "{body:x?}");
        }
    }

    /// `ds_bpermute_b32` stores nothing: each lane reads the lane its address
    /// names. It stopped as "LDS the program does not allocate" (sticky lips)
    /// or "an LDS operation" (the checkerboard shadow masks).
    #[test]
    fn a_backward_permute_reads_the_lane_its_address_names() {
        // v_mov_b32 v2, 11; ds_bpermute_b32 v1, v0, v2
        stores_v1(&[0x7E04_028B, 0xDACC_0000, 0x0100_0200]).unwrap();
    }

    /// A carry-in reading a join of compares after a divergent branch. A
    /// lane that skipped the inner compare has VCC clear there (VOPC clears
    /// inactive lanes), not the first compare's bit, so the join is no
    /// per-lane phi: lowering refuses it.
    #[test]
    fn a_carry_in_from_a_divergent_join_is_refused() {
        let body = [
            0x7E04_028B, // v_mov_b32 v2, 11
            0x7D84_0080, // v_cmp_eq_u32 vcc, 0, v0
            0xBE82_376A, // s_andn1_saveexec_b64 s[2:3], vcc
            0xBF88_0001, // s_cbranch_execz 1
            0x7D84_0081, // v_cmp_eq_u32 vcc, 1, v0
            0x88FE_027E, // s_or_b64 exec, exec, s[2:3]
            0x5002_0480, // v_add_co_ci_u32 v1, vcc, 0, v2, vcc
        ];
        let e = stores_v1(&body).unwrap_err().to_string();
        assert!(e.contains("a carry-in from an untracked mask"), "{e}");
    }

    /// A pixel shader writing a constant colour.
    #[cfg(windows)]
    fn constant_color() -> Vec<u8> {
        let mut s = Shader::new(true);
        s.outputs.push(SigElement {
            name: "SV_Target".into(),
            index: 0,
            kind: 16,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        });
        let b = s.entry;
        for (c, v) in [1.0f32, 0.5, 0.25, 1.0].into_iter().enumerate() {
            let args = [
                s.m.i32(0),
                s.m.i32(0),
                s.m.i8(c as u8),
                s.m.f32(v.to_bits()),
            ];
            s.op(b, "storeOutput.f32", Attr::NoUnwind, s.t.void, 5, &args);
        }
        s.m.terminate(b, super::bitcode::Term::Ret);
        s.finish()
    }

    #[test]
    #[cfg(windows)]
    fn stub_pipeline_is_created() {
        let host = match super::host::Host::new(false) {
            Ok(host) => host,
            Err(e) => {
                eprintln!("no SM 6.6 device ({e}); skipped");
                return;
            }
        };
        let ps = super::HostShader {
            stage: crate::HwStage::Ps,
            dxil: constant_color(),
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
        };
        let file = |var: &str, stage| {
            std::env::var(var).ok().map(|p| super::HostShader {
                stage,
                dxil: std::fs::read(p).unwrap(),
                user_data: Vec::new(),
                samplers: Vec::new(),
                static_samplers: Vec::new(),
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                root_indexed_views: Vec::new(),
            })
        };
        let ps = file("MUD_REF_PS", crate::HwStage::Ps).unwrap_or(ps);
        let vs = file("MUD_REF_VS", crate::HwStage::Vs)
            .unwrap_or_else(|| super::host::stub_vs(&ps).unwrap());
        if let Ok(mut v) = super::validator::Validator::load(
            super::validator::Validator::default_path().as_deref(),
        ) {
            v.validate(&mut vs.dxil.clone()).unwrap();
        }
        host.pipeline(&vs, &ps).unwrap();
        // The runtime checks the container hash: no hash or a wrong one is
        // refused. (Recent runtimes also take sixteen 0x01 bytes, a bypass
        // value; ours works with older ones too.)
        let mut wrong = ps.dxil[4..20].to_vec();
        wrong[0] ^= 1;
        for digest in [&[0u8; 16][..], &wrong] {
            let mut other = ps.clone();
            other.dxil[4..20].copy_from_slice(digest);
            assert!(
                host.pipeline(&vs, &other).is_err(),
                "digest {digest:02x?} accepted"
            );
        }
    }

    #[test]
    #[cfg(windows)]
    fn constant_color_validates() {
        let mut c = constant_color();
        let path = super::validator::Validator::default_path();
        let Ok(mut v) = super::validator::Validator::load(path.as_deref()) else {
            eprintln!("no dxil.dll; skipped");
            return;
        };
        let ours = c[4..20].to_vec();
        v.validate(&mut c).unwrap();
        assert_eq!(c[4..20], ours[..], "our hash differs from the validator's");
    }

    /// A pixel program of `words` with no user data.
    fn emit_native(words: &[u32], input_addr: u32) -> NativeProgram {
        NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 4,
            layout: vec![],
            used: vec![],
            io: StageIo::Ps {
                inputs: vec![],
                input_addr,
                db_shader_control: 0,
                patches: vec![],
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    /// A pixel program that takes its neighbour's position across its quad
    /// (`ds_swizzle_b32`, as the console's compiler makes derivatives) and
    /// exports the differences in x and y: 1 and -1 in every pixel of a
    /// triangle, those at its edges too, whose neighbours are helpers.
    #[test]
    #[cfg(windows)]
    fn quad_neighbours_at_a_triangles_edge_are_read() {
        use super::host::{Draw, Host, Root};
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_SHADER_VISIBILITY_MESH, D3D12_SHADER_VISIBILITY_PIXEL,
        };
        let _one = super::valu_tests::ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // v2, v3: position x, y (input address: POS_X and POS_Y after the
        // two perspective barycentrics).
        let swizzle = |dst: u32, src: u32, pattern: u32| {
            [
                0xD800_0000 | 0x35 << 18 | 0x8000 | pattern,
                dst << 24 | src,
            ]
        };
        let mut words = vec![0xBEFC_0380u32]; // s_mov_b32 m0, 0
        words.extend(swizzle(4, 2, 0xB1)); // lanes 1 0 3 2
        words.extend(swizzle(5, 3, 0x4E)); // lanes 2 3 0 1
        words.extend(swizzle(6, 2, 0xA0)); // lanes 0 0 2 2
        words.extend([
            0x0808_0504,  // v_sub_f32 v4, v4, v2
            0x080A_0705,  // v_sub_f32 v5, v5, v3
            0x080C_0506,  // v_sub_f32 v6, v6, v2
            0xF800_180F,
            0x0302_0504, // exp mrt0 v4, v5, v2, v3 done vm
            0xBF81_0000,
        ]);
        let _ = 6;
        let mut native = emit_native(&words, 1 << 1 | 1 << 8 | 1 << 9);
        native.vgprs = 8;
        let out = SigElement {
            name: "SV_Target".into(),
            index: 0,
            kind: 16,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        };
        let position = SigElement {
            name: "SV_Position".into(),
            index: 0,
            kind: 3,
            comp: 9,
            interp: 4,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 3,
            half: false,
        };
        let isg1 = container::signature(&[position], true);
        let osg1 = container::signature(&[out], false);
        let bytes = crate::dxbc::build(&[(FourCC::ISG1, &isg1), (FourCC::OSG1, &osg1)]);
        let c = Container::parse(&bytes).unwrap();
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
        let st = structure::structure(&p).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let ps = emit(&c, &native, &p, &st, &io, &res).unwrap();
        if let Some(path) = super::validator::Validator::default_path() {
            let mut v = super::validator::Validator::load(Some(&path)).unwrap();
            v.validate(&mut ps.dxil.clone()).unwrap();
        }
        let ms = triangle_mesh_to(TRIANGLE, 1.3).unwrap();
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let Ok(host) = Host::new(warp) else {
                continue;
            };
            let Ok(root) = host.root_signature_for(&[
                (&ms, D3D12_SHADER_VISIBILITY_MESH),
                (&ps, D3D12_SHADER_VISIBILITY_PIXEL),
            ]) else {
                continue;
            };
            let Ok(pso) = host.mesh_pipeline_with(&root, &ms.dxil, &ps.dxil) else {
                eprintln!("no mesh pipeline on {label}; skipped");
                continue;
            };
            let texels = host
                .draw(
                    &root,
                    &pso,
                    &Draw {
                        roots: vec![(0, Root::Constants(vec![0])), (1, Root::Constants(vec![0]))],
                        textures: &[],
                        samplers: &[],
                        vertices: &[],
                        stride: 0,
                        size: (16, 16),
                        mesh_groups: 1,
                    },
                )
                .unwrap_or_else(|e| panic!("{label}: draw: {e}"));
            let lit: Vec<(usize, &[f32; 4])> = texels.iter().enumerate().filter(|t| t.1[2] != 0.0).collect();
            assert!((20..240).contains(&lit.len()), "{label}: {} texels lit", lit.len());
            let bad: Vec<_> = lit
                .iter()
                .filter(|(n, t)| {
                    let x = if n % 2 == 0 { 1.0 } else { -1.0 };
                    let y = if n / 16 % 2 == 0 { 1.0 } else { -1.0 };
                    (t[0], t[1]) != (x, y)
                })
                .collect();
            assert!(bad.is_empty(), "{label}: {} of {} texels: {:?}", bad.len(), lit.len(), bad[0]);
        }
    }

    /// Triangle (0, 1, 2), each corner's 9-bit index in its 10-bit field.
    const TRIANGLE: u32 = 1 << 10 | 2 << 20;
    /// The edge flags of the three corners (bits 9, 19 and 29).
    const EDGE_FLAGS: u32 = 1 << 9 | 1 << 19 | 1 << 29;
    /// The culling bit.
    const CULL: u32 = 1 << 31;

    /// A one-wave (32-lane) triangle mesh program whose lanes all export
    /// primitive `prim` and, as vertex `lane`, the position
    /// (lane & 1 ? 3 : -1, lane & 2 ? 3 : -1, 0.5, 1): triangle (0, 1, 2)
    /// covers the whole target.
    fn triangle_mesh(prim: u32) -> Result<HostShader, ShaderError> {
        triangle_mesh_to(prim, 4.0)
    }

    /// The triangle with its far corners at `reach` - 1.
    fn triangle_mesh_to(prim: u32, reach: f32) -> Result<HostShader, ShaderError> {
        triangle_mesh_after(&[], prim, reach)
    }

    /// [`triangle_mesh_to`] with `extra` after the lane number (v1).
    fn triangle_mesh_after(extra: &[u32], prim: u32, reach: f32) -> Result<HostShader, ShaderError> {
        triangle_mesh_with(extra, prim, reach, 0)
    }

    /// [`triangle_mesh_after`] for a program of `lds_bytes` of shared memory.
    fn triangle_mesh_with(extra: &[u32], prim: u32, reach: f32, lds_bytes: u32) -> Result<HostShader, ShaderError> {
        // (the second corner's y comes out as 2 x its lane bit: half of it)
        let [x, y] = [reach.to_bits(), (reach / 2.0).to_bits()];
        let mut words = vec![
            0xD765_0001u32, // v_mbcnt_lo_u32_b32 v1, -1, 0
            0x0001_00C1,
        ];
        words.extend_from_slice(extra);
        words.extend_from_slice(&[
            0x3604_0281, // v_and_b32 v2, 1, v1
            0x3606_0282, // v_and_b32 v3, 2, v1
            0x7E04_0D02, // v_cvt_f32_u32 v2, v2
            0x7E06_0D03, // v_cvt_f32_u32 v3, v3
            0x1008_04FF, // v_mul_f32 v4, reach, v2
            x,
            0x0608_08F3, // v_add_f32 v4, -1.0, v4
            0x100A_06FF, // v_mul_f32 v5, reach / 2, v3
            y,
            0x060A_0AF3, // v_add_f32 v5, -1.0, v5
            0x7E0C_02F0, // v_mov_b32 v6, 0.5
            0x7E0E_02F2, // v_mov_b32 v7, 1.0
            0x7E12_02FF, // v_mov_b32 v9, prim
            prim,
            0xF800_0941, // exp prim v9, off, off, off done
            0x0000_0009,
            0xF800_08CF, // exp pos0 v4, v5, v6, v7 done
            0x0706_0504,
            0xBF81_0000, // s_endpgm
        ]);
        let native = NativeProgram {
            stage: HwStage::Ms,
            wave64: false,
            vgprs: 10,
            layout: vec![],
            used: vec![],
            io: StageIo::Ms(crate::native::MeshIo {
                outputs: vec![],
                clip_cntl: 0,
                threads: 32,
                max_vertices: 32,
                max_primitives: 32,
                topology: 2,
                lds_bytes,
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let position = SigElement {
            name: "SV_Position".into(),
            index: 0,
            kind: 3,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 0xF,
            half: false,
        };
        let osg1 = container::signature(&[position], false);
        let bytes = crate::dxbc::build(&[(FourCC::OSG1, &osg1)]);
        let c = Container::parse(&bytes)?;
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs)?;
        let st = structure::structure(&p)?;
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
        let io = io::raise(&p, &native)?;
        emit(&c, &native, &p, &st, &io, &res)
    }

    /// A primitive export's corners are 9-bit indices: the edge flag above
    /// each (bits 9, 19, 29) is no part of it. Masking ten bits made a
    /// flagged corner index 512 or more, past any mesh program's vertices
    /// (the draw test below shows the triangle). Flagged, unflagged and
    /// culled exports translate, and dxil.dll, where there is one, takes
    /// each module.
    #[test]
    fn primitive_export_indices_drop_the_edge_flags() {
        #[cfg(windows)]
        let mut validator = super::validator::Validator::load(
            super::validator::Validator::default_path().as_deref(),
        )
        .ok();
        for prim in [
            TRIANGLE,
            TRIANGLE | EDGE_FLAGS,
            TRIANGLE | EDGE_FLAGS | CULL,
        ] {
            let ms = triangle_mesh(prim).unwrap_or_else(|e| panic!("{prim:#x}: {e}"));
            #[cfg(windows)]
            if let Some(v) = validator.as_mut() {
                v.validate(&mut ms.dxil.clone())
                    .unwrap_or_else(|e| panic!("{prim:#x}: {e}"));
            }
        }
    }

    /// A triangle mesh program on the host GPU and on WARP (where they have
    /// mesh shaders): triangle (0, 1, 2) covers the target with its corners'
    /// edge flags set as without them; with the culling bit, nothing is lit.
    #[test]
    #[cfg(windows)]
    fn edge_flagged_triangles_draw_as_unflagged_ones() {
        use super::host::{Draw, Host, Root};
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
            D3D12_MESH_SHADER_TIER_NOT_SUPPORTED, D3D12_SHADER_VISIBILITY_MESH,
        };
        let _one = super::valu_tests::ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ps = constant_color();
        let mut ran = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let Ok(host) = Host::new(warp) else {
                eprintln!("no SM 6.6 {label} device; skipped");
                continue;
            };
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            // SAFETY: the query writes the structure of the given size.
            let queried = unsafe {
                host.device.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    (&raw mut options).cast(),
                    size_of_val(&options) as u32,
                )
            };
            if queried.is_err() || options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
                eprintln!("no mesh shaders on the {label} device; skipped");
                continue;
            }
            for (prim, culled) in [
                (TRIANGLE, false),
                (TRIANGLE | EDGE_FLAGS, false),
                (TRIANGLE | EDGE_FLAGS | CULL, true),
            ] {
                let ms = triangle_mesh(prim).unwrap();
                let root = host
                    .root_signature_for(&[(&ms, D3D12_SHADER_VISIBILITY_MESH)])
                    .unwrap();
                let pso = host
                    .mesh_pipeline_with(&root, &ms.dxil, &ps)
                    .unwrap_or_else(|e| panic!("{label}: mesh pipeline: {e}"));
                let texels = host
                    .draw(
                        &root,
                        &pso,
                        &Draw {
                            roots: vec![(0, Root::Constants(vec![0]))],
                            textures: &[],
                            samplers: &[],
                            vertices: &[],
                            stride: 0,
                            size: (16, 16),
                            mesh_groups: 1,
                        },
                    )
                    .unwrap_or_else(|e| panic!("{label}: draw: {e}"));
                let lit = texels.iter().filter(|t| t[3] != 0.0).count();
                if culled {
                    assert_eq!(lit, 0, "{label}, {prim:#x}: a culled triangle lit texels");
                    continue;
                }
                assert!(
                    texels.iter().all(|t| *t == [1.0, 0.5, 0.25, 1.0]),
                    "{label}, {prim:#x}: {lit} of 256 texels lit"
                );
            }
            eprintln!("{label}: edge-flagged triangles drew");
            ran += 1;
        }
        if ran == 0 {
            eprintln!("no device with mesh shaders; skipped");
        }
    }

    /// A quad pattern in a mesh program (B4, `MUD_MESH_QUAD_OPS`): the
    /// lane number goes through quad reads that give it back only if each
    /// lane reads the lane its pattern names (a DPP quad permutation across
    /// in x, one across and its own, and quad swizzles likewise). With the
    /// switch on and off the triangle covers the target as without them; on,
    /// the module is smaller (quad reads across, not four lane reads and
    /// selects); dxil.dll takes both.
    #[test]
    #[cfg(windows)]
    fn quad_reads_in_mesh_programs_draw_as_before() {
        use super::host::{Draw, Host, Root};
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
            D3D12_MESH_SHADER_TIER_NOT_SUPPORTED, D3D12_SHADER_VISIBILITY_MESH,
        };
        let op = |name: &str| u32::from(crate::gfx10::valu_opcode(name).unwrap().1);
        let vop2 = |name: &str, dst: u32, src0: u32, vsrc1: u32| op(name) << 25 | dst << 17 | vsrc1 << 9 | src0;
        // v9 = v8 of lane pattern `ctrl` (DPP16, bound_ctrl, fi).
        let dpp = |ctrl: u32| [0x7E12_02FA, 0xFF0C_0008 | ctrl << 8];
        // v9 = v8 of quad swizzle `offset`.
        let swizzle = |offset: u32| [0xD800_0000 | op("ds_swizzle_b32") << 18 | offset, 9 << 24 | 8];
        // v8 = v1 ^ k; the read; v1 = v9 ^ out ^ (v1 & own): the lane number
        // again where each lane read the lane its pattern names (and not where
        // it read its own), `own` the bits of the lane the pattern keeps.
        let through = |read: [u32; 2], k: u32, out: u32, own: u32| {
            let mut w = vec![vop2("v_xor_b32", 8, 128 + k, 1)];
            w.extend(read);
            w.extend([
                vop2("v_xor_b32", 9, 128 + out, 9),
                vop2("v_and_b32", 8, 128 + own, 1),
                vop2("v_xor_b32", 1, 256 + 9, 8),
            ]);
            w
        };
        let cases = [
            ("dpp quad_perm [1,0,3,2]", through(dpp(0xB1), 1, 0, 0)),
            ("dpp quad_perm [3,2,1,0]", through(dpp(0x1B), 3, 0, 0)),
            ("dpp quad_perm [0,0,2,2]", through(dpp(0xA0), 1, 1, 1)),
            ("swizzle quad [2,3,0,1]", through(swizzle(0x804E), 2, 0, 0)),
            ("swizzle quad [0,0,2,2]", through(swizzle(0x80A0), 1, 1, 1)),
        ];
        let translate = |on: bool, extra: &[u32]| {
            super::lower::TEST_MESH_QUAD_OPS.set(Some(on));
            let ms = triangle_mesh_after(extra, TRIANGLE, 4.0);
            super::lower::TEST_MESH_QUAD_OPS.set(None);
            ms.unwrap_or_else(|e| panic!("on {on}: {e}"))
        };
        let mut validator =
            super::validator::Validator::load(super::validator::Validator::default_path().as_deref()).ok();
        for (label, extra) in &cases {
            let (on, off) = (translate(true, extra), translate(false, extra));
            assert!(on.dxil.len() < off.dxil.len(), "{label}: {} bytes on, {} off", on.dxil.len(), off.dxil.len());
            if let Some(v) = validator.as_mut() {
                for ms in [&on, &off] {
                    v.validate(&mut ms.dxil.clone()).unwrap_or_else(|e| panic!("{label}: {e}"));
                }
            }
        }
        let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let ps = constant_color();
        let mut ran = 0;
        let mut bad = Vec::new();
        for (device, warp) in [("hardware", false), ("warp", true)] {
            let Ok(host) = Host::new(warp) else {
                eprintln!("no SM 6.6 {device} device; skipped");
                continue;
            };
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            // SAFETY: the query writes the structure of the given size.
            let queried = unsafe {
                host.device.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    (&raw mut options).cast(),
                    size_of_val(&options) as u32,
                )
            };
            if queried.is_err() || options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
                eprintln!("no mesh shaders on the {device} device; skipped");
                continue;
            }
            for (label, extra) in &cases {
                for on in [false, true] {
                    let ms = translate(on, extra);
                    let root = host.root_signature_for(&[(&ms, D3D12_SHADER_VISIBILITY_MESH)]).unwrap();
                    let pso = host
                        .mesh_pipeline_with(&root, &ms.dxil, &ps)
                        .unwrap_or_else(|e| panic!("{device}, {label}: mesh pipeline: {e}"));
                    let texels = host
                        .draw(
                            &root,
                            &pso,
                            &Draw {
                                roots: vec![(0, Root::Constants(vec![0]))],
                                textures: &[],
                                samplers: &[],
                                vertices: &[],
                                stride: 0,
                                size: (16, 16),
                                mesh_groups: 1,
                            },
                        )
                        .unwrap_or_else(|e| panic!("{device}, {label}: draw: {e}"));
                    let lit = texels.iter().filter(|t| t[3] != 0.0).count();
                    eprintln!("{device}, {label}, quad reads across {on}: {lit} of 256 texels lit");
                    if !texels.iter().all(|t| *t == [1.0, 0.5, 0.25, 1.0]) {
                        bad.push(format!("{device}, {label}, quad reads across {on}: {lit} of 256 texels lit"));
                    }
                }
            }
            eprintln!("{device}: quad reads in mesh programs drew");
            ran += 1;
        }
        if ran == 0 {
            eprintln!("no device with mesh shaders; skipped");
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// `s_mov_b32 m0, counts` and `s_sendmsg sendmsg(MSG_GS_ALLOC_REQ)`:
    /// `vertices` and `primitives` as the program's own counts.
    fn alloc_request(vertices: u32, primitives: u32) -> [u32; 3] {
        [0xBEFC_03FF, vertices | primitives << 12, 0xBF90_0009]
    }

    /// A mesh program translated with `MUD_MESH_REAL_COUNTS` as `on`.
    fn with_real_counts(on: bool, extra: &[u32]) -> Vec<u8> {
        super::lower::TEST_REAL_COUNTS.set(Some(on));
        let ms = triangle_mesh_after(extra, TRIANGLE, 4.0);
        super::lower::TEST_REAL_COUNTS.set(None);
        ms.unwrap().dxil
    }

    /// Without the switch, and with it where no counts are asked for (no
    /// allocation request), a mesh program translates as before, byte for
    /// byte. With it, counts made of constants are given where they are
    /// made; counts a lane made (here its own number, read as its wave's
    /// first lane's) are held to the end. Both modules dxil.dll, where there
    /// is one, takes.
    #[test]
    fn real_counts_change_only_the_programs_they_can() {
        assert_eq!(with_real_counts(true, &[]), with_real_counts(false, &[]));
        let lane_counts = [
            0x7E00_0501, // v_readfirstlane_b32 s0, v1
            0xBEFC_0300, // s_mov_b32 m0, s0
            0xBF90_0009, // s_sendmsg sendmsg(MSG_GS_ALLOC_REQ)
        ];
        let at_end = with_real_counts(true, &lane_counts);
        assert_ne!(at_end, with_real_counts(false, &lane_counts));
        #[cfg(windows)]
        if let Some(path) = super::validator::Validator::default_path() {
            let mut v = super::validator::Validator::load(Some(&path)).unwrap();
            v.validate(&mut at_end.clone()).unwrap();
        }
        let alloc = alloc_request(3, 1);
        let given = with_real_counts(true, &alloc);
        assert_ne!(given, with_real_counts(false, &alloc));
        // Given in each case: no reason left.
        super::lower::TEST_REAL_COUNTS.set(None);
        let why = super::lower::with_counts(|| {
            let _ = super::lower::take_plan_why();
            triangle_mesh_after(&lane_counts, TRIANGLE, 4.0).unwrap();
            super::lower::take_plan_why()
        });
        assert_eq!(why, None);
        let own_why = super::lower::with_counts(|| {
            let _ = super::lower::take_plan_why();
            triangle_mesh_after(&alloc, TRIANGLE, 4.0).unwrap();
            super::lower::take_plan_why()
        });
        assert_eq!(own_why, None);
        // As without the switch, with it on.
        let maxima = super::lower::with_maxima(|| triangle_mesh_after(&alloc, TRIANGLE, 4.0)).unwrap().dxil;
        assert_eq!(maxima, with_real_counts(false, &alloc));
        #[cfg(windows)]
        if let Some(path) = super::validator::Validator::default_path() {
            let mut v = super::validator::Validator::load(Some(&path)).unwrap();
            v.validate(&mut given.clone()).unwrap();
        }
    }

    /// The request sent by the first lane alone, as the console compiler
    /// makes it: `v_cmp_eq_u32 vcc, 0, v1`, `s_and_saveexec_b32 s2, vcc_lo`,
    /// past the request when no lane is left, `s_mov_b32 m0` and the
    /// request, then EXEC back (`s_or_b32 exec_lo, exec_lo, s2`).
    fn first_lane_request(vertices: u32, primitives: u32) -> [u32; 7] {
        [
            0x7D84_0280,
            0xBE82_3C6A,
            0xBF88_0003, // s_cbranch_execz past the next three dwords
            0xBEFC_03FF,
            vertices | primitives << 12,
            0xBF90_0009,
            0x887E_027E,
        ]
    }

    /// [`first_lane_request`] whose lane ends the program on its own when
    /// it asks for no primitives, as the console compiler's path for counts
    /// out of range does: `s_cmp_eq_u32 m0, 0`, past the end unless so
    /// (`s_cbranch_scc0`), `s_endpgm`.
    fn first_lane_request_ending(vertices: u32, primitives: u32) -> [u32; 10] {
        [
            0x7D84_0280,
            0xBE82_3C6A,
            0xBF88_0006, // s_cbranch_execz past the next six dwords
            0xBEFC_03FF,
            vertices | primitives << 12,
            0xBF90_0009,
            0xBF06_807C,
            0xBF84_0001, // s_cbranch_scc0 past the end
            0xBF81_0000,
            0x887E_027E,
        ]
    }

    /// Counts the first lane sends through its own branch are none every
    /// thread knows where they are made: they go through group-shared
    /// memory, and the module validates. Where that lane may end the program
    /// on its own, there is no block every thread meets in before the
    /// exports: the outputs are held to the end, and that module validates
    /// too.
    #[test]
    fn real_counts_sent_by_one_lane_are_shared() {
        for request in [first_lane_request(3, 1).to_vec(), first_lane_request_ending(3, 1).to_vec()] {
            let shared = with_real_counts(true, &request);
            assert_ne!(shared, with_real_counts(false, &request));
            let why = super::lower::with_counts(|| {
                let _ = super::lower::take_plan_why();
                triangle_mesh_after(&request, TRIANGLE, 4.0).unwrap();
                super::lower::take_plan_why()
            });
            assert_eq!(why, None);
            #[cfg(windows)]
            if let Some(path) = super::validator::Validator::default_path() {
                let mut v = super::validator::Validator::load(Some(&path)).unwrap();
                v.validate(&mut shared.clone()).unwrap();
            }
        }
    }

    /// A mesh program with shared memory of its own whose counts go through
    /// group-shared memory (B5, `MUD_LDS_FRONT`): with the switch, the
    /// counts dword lies in front of the program's memory and the program's
    /// accesses go unchecked (a smaller module); without, behind, checked.
    /// Each lane writes its number to its dword and a marker past the
    /// program's 512 bytes, then reads both back: its number again, and 0
    /// from past the end (the console's reads there; a write there is
    /// dropped). On the host GPU and on WARP the triangle covers the target
    /// either way, the counts given (3 vertices, 1 primitive) and kept.
    #[test]
    #[cfg(windows)]
    fn counts_in_front_of_shared_memory_draw_as_behind() {
        use super::host::{Draw, Host, Root};
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
            D3D12_MESH_SHADER_TIER_NOT_SUPPORTED, D3D12_SHADER_VISIBILITY_MESH,
        };
        let op = |name: &str| u32::from(crate::gfx10::valu_opcode(name).unwrap().1);
        let vop2 = |name: &str, dst: u32, src0: u32, vsrc1: u32| op(name) << 25 | dst << 17 | vsrc1 << 9 | src0;
        let ds = |code: u32, vdst: u32, addr: u32, data0: u32, offset: u32| {
            [0x36 << 26 | code << 18 | offset, vdst << 24 | data0 << 8 | addr]
        };
        let (write, read, barrier) = (0x0D, 0x36, 0xBF8A_0000u32);
        let mut extra = vec![
            vop2("v_lshlrev_b32", 8, 128 + 2, 1), // v8 = 4 * lane
            0x7E12_02FF,                          // v_mov_b32 v9, marker
            0x5EE7_1E00,
        ];
        extra.extend(ds(write, 0, 8, 1, 0)); // LDS[v8] = v1
        // LDS[v8 + 512] = marker, past the program's memory (offset 512
        // does not fit the field's 16 bits... it does: offset0/offset1).
        extra.extend(ds(write, 0, 8, 9, 512));
        extra.push(barrier);
        extra.extend(ds(read, 1, 8, 0, 0)); // v1 = LDS[v8]
        extra.extend(ds(read, 9, 8, 0, 512)); // v9 = LDS[v8 + 512]
        extra.push(0xBF8C_0000); // s_waitcnt 0
        extra.push(vop2("v_or_b32", 1, 256 + 9, 1)); // v1 |= v9 (0 past the end)
        extra.extend(first_lane_request(3, 1));
        let translate = |front: bool| {
            super::lower::TEST_LDS_FRONT.set(Some(front));
            super::lower::TEST_REAL_COUNTS.set(Some(true));
            let ms = triangle_mesh_with(&extra, TRIANGLE, 4.0, 512);
            super::lower::TEST_REAL_COUNTS.set(None);
            super::lower::TEST_LDS_FRONT.set(None);
            ms.unwrap_or_else(|e| panic!("front {front}: {e}"))
        };
        let (on, off) = (translate(true), translate(false));
        if super::lower::host_max_wave() >= 64 {
            assert!(on.dxil.len() < off.dxil.len(), "{} bytes in front, {} behind", on.dxil.len(), off.dxil.len());
        }
        if let Some(path) = super::validator::Validator::default_path() {
            let mut v = super::validator::Validator::load(Some(&path)).unwrap();
            for ms in [&on, &off] {
                v.validate(&mut ms.dxil.clone()).unwrap();
            }
        }
        let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let ps = constant_color();
        let mut ran = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let Ok(host) = Host::new(warp) else {
                eprintln!("no SM 6.6 {label} device; skipped");
                continue;
            };
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            // SAFETY: the query writes the structure of the given size.
            let queried = unsafe {
                host.device.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    (&raw mut options).cast(),
                    size_of_val(&options) as u32,
                )
            };
            if queried.is_err() || options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
                eprintln!("no mesh shaders on the {label} device; skipped");
                continue;
            }
            for front in [false, true] {
                let ms = translate(front);
                let root = host.root_signature_for(&[(&ms, D3D12_SHADER_VISIBILITY_MESH)]).unwrap();
                let pso = host
                    .mesh_pipeline_with(&root, &ms.dxil, &ps)
                    .unwrap_or_else(|e| panic!("{label}: mesh pipeline: {e}"));
                let texels = host
                    .draw(
                        &root,
                        &pso,
                        &Draw {
                            roots: vec![(0, Root::Constants(vec![0]))],
                            textures: &[],
                            samplers: &[],
                            vertices: &[],
                            stride: 0,
                            size: (16, 16),
                            mesh_groups: 1,
                        },
                    )
                    .unwrap_or_else(|e| panic!("{label}: draw: {e}"));
                let lit = texels.iter().filter(|t| t[3] != 0.0).count();
                assert!(
                    texels.iter().all(|t| *t == [1.0, 0.5, 0.25, 1.0]),
                    "{label}, counts in front {front}: {lit} of 256 texels lit"
                );
            }
            eprintln!("{label}: counts in front of shared memory drew");
            ran += 1;
        }
        if ran == 0 {
            eprintln!("no device with mesh shaders; skipped");
        }
    }

    /// On the host GPU and on WARP: given its own counts (3 vertices, 1
    /// primitive) the program draws its first lane's triangle over the
    /// target, the other lanes' primitives past the count left out; with
    /// counts of none, nothing. Told the maxima, it draws in both.
    #[test]
    #[cfg(windows)]
    fn real_counts_draw_what_the_program_asked_for() {
        use super::host::{Draw, Host, Root};
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
            D3D12_MESH_SHADER_TIER_NOT_SUPPORTED, D3D12_SHADER_VISIBILITY_MESH,
        };
        let _one = super::valu_tests::ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ps = constant_color();
        let mut ran = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let Ok(host) = Host::new(warp) else {
                eprintln!("no SM 6.6 {label} device; skipped");
                continue;
            };
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            // SAFETY: the query writes the structure of the given size.
            let queried = unsafe {
                host.device.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    (&raw mut options).cast(),
                    size_of_val(&options) as u32,
                )
            };
            if queried.is_err() || options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
                eprintln!("no mesh shaders on the {label} device; skipped");
                continue;
            }
            // (The ending form only with the switch: told the maxima, the
            // lane that ends leaves its vertex unwritten.)
            for (on, (vertices, primitives), lit_all, one_lane) in [
                (true, (3, 1), true, 0),
                (true, (0, 0), false, 0),
                (false, (0, 0), true, 0),
                (true, (3, 1), true, 1),
                (true, (0, 0), false, 1),
                (false, (0, 0), true, 1),
                (true, (3, 1), true, 2),
                (true, (0, 0), false, 2),
                (true, (2, 1), false, 2),
            ] {
                super::lower::TEST_REAL_COUNTS.set(Some(on));
                let request: Vec<u32> = match one_lane {
                    1 => first_lane_request(vertices, primitives).to_vec(),
                    2 => first_lane_request_ending(vertices, primitives).to_vec(),
                    _ => alloc_request(vertices, primitives).to_vec(),
                };
                let ms = triangle_mesh_after(&request, TRIANGLE, 4.0);
                super::lower::TEST_REAL_COUNTS.set(None);
                let ms = ms.unwrap();
                let root = host
                    .root_signature_for(&[(&ms, D3D12_SHADER_VISIBILITY_MESH)])
                    .unwrap();
                let pso = host
                    .mesh_pipeline_with(&root, &ms.dxil, &ps)
                    .unwrap_or_else(|e| panic!("{label}: mesh pipeline: {e}"));
                let texels = host
                    .draw(
                        &root,
                        &pso,
                        &Draw {
                            roots: vec![(0, Root::Constants(vec![0]))],
                            textures: &[],
                            samplers: &[],
                            vertices: &[],
                            stride: 0,
                            size: (16, 16),
                            mesh_groups: 1,
                        },
                    )
                    .unwrap_or_else(|e| panic!("{label}: draw: {e}"));
                let lit = texels.iter().filter(|t| t[3] != 0.0).count();
                let what = format!("{label}, counts {vertices}/{primitives}, switch {on}, form {one_lane}");
                if lit_all {
                    assert!(texels.iter().all(|t| *t == [1.0, 0.5, 0.25, 1.0]), "{what}: {lit} of 256 texels lit");
                } else {
                    assert_eq!(lit, 0, "{what}: texels lit past the counts");
                }
            }
            eprintln!("{label}: real counts drew");
            ran += 1;
        }
        if ran == 0 {
            eprintln!("no device with mesh shaders; skipped");
        }
    }

    /// [`first_lane_request`] behind a lane test no lane of the group passes
    /// (`v_cmp_eq_u32 vcc, 33, v1` of 32 lanes): no lane sends the request.
    fn no_lane_request(vertices: u32, primitives: u32) -> [u32; 7] {
        let mut words = first_lane_request(vertices, primitives);
        words[0] = 0x7D84_02A1;
        words
    }

    /// The request in form `form`: 0 constants, 1 [`first_lane_request`]
    /// (through group-shared memory), 2 [`first_lane_request_ending`] (held to
    /// the end), 3 [`no_lane_request`].
    fn request_of_form(form: u8, vertices: u32, primitives: u32) -> Vec<u32> {
        match form {
            1 => first_lane_request(vertices, primitives).to_vec(),
            2 => first_lane_request_ending(vertices, primitives).to_vec(),
            3 => no_lane_request(vertices, primitives).to_vec(),
            _ => alloc_request(vertices, primitives).to_vec(),
        }
    }

    /// A mesh program translated with `MUD_MESH_CULL_PAST` as `on`.
    fn with_cull_past(on: bool, extra: &[u32]) -> Result<HostShader, ShaderError> {
        super::lower::TEST_CULL_PAST.set(Some(on));
        let ms = triangle_mesh_after(extra, TRIANGLE, 4.0);
        super::lower::TEST_CULL_PAST.set(None);
        ms
    }

    /// `MUD_MESH_CULL_PAST` (2026-12-14): off, every form translates as
    /// before, byte for byte; on, each comes out changed (the maxima in the
    /// entry with finite positions), its plan the one real counts make
    /// (`take_mesh_counts_plan`), and dxil.dll, where there is one, takes
    /// every module.
    #[test]
    fn cull_past_keeps_the_maxima_and_validates() {
        #[cfg(windows)]
        let mut validator = super::validator::Validator::default_path()
            .map(|path| super::validator::Validator::load(Some(&path)).unwrap());
        for (form, plan) in [(0, "after"), (1, "shared"), (2, "at end"), (3, "shared")] {
            let request = request_of_form(form, 3, 1);
            let before = triangle_mesh_after(&request, TRIANGLE, 4.0).unwrap().dxil;
            assert_eq!(with_cull_past(false, &request).unwrap().dxil, before, "form {form}");
            let _ = super::lower::take_mesh_counts_plan();
            let on = with_cull_past(true, &request).unwrap_or_else(|e| panic!("form {form}: {e}"));
            assert_eq!(super::lower::take_mesh_counts_plan(), Some(plan), "form {form}");
            assert_ne!(on.dxil, before, "form {form}");
            #[cfg(windows)]
            if let Some(v) = validator.as_mut() {
                v.validate(&mut on.dxil.clone()).unwrap_or_else(|e| panic!("form {form}: {e}"));
            }
        }
        // No request: the maxima, as before, with the positions set first.
        let none = with_cull_past(true, &[]).unwrap();
        assert_eq!(super::lower::take_mesh_counts_plan(), Some("maxima"));
        #[cfg(windows)]
        if let Some(v) = validator.as_mut() {
            v.validate(&mut none.dxil.clone()).unwrap();
        }
    }

    /// On the host GPU and on WARP, with `MUD_MESH_CULL_PAST` (2026-12-14):
    /// every lane of the program exports its triangle and its vertex, as a
    /// program may past its count. Told the maxima, they all drew whatever
    /// the counts (the program's own triangle past its count drawn); with
    /// the switch, a count of one primitive draws the first lane's triangle
    /// over the target in every form, a count of none draws nothing, a
    /// triangle naming a vertex past the vertex count is culled, and a group
    /// whose request no lane sent draws as told the maxima.
    #[test]
    #[cfg(windows)]
    fn cull_past_draws_what_the_program_asked_for() {
        use super::host::{Draw, Host, Root};
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
            D3D12_MESH_SHADER_TIER_NOT_SUPPORTED, D3D12_SHADER_VISIBILITY_MESH,
        };
        let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let ps = constant_color();
        let mut ran = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let Ok(host) = Host::new(warp) else {
                eprintln!("no SM 6.6 {label} device; skipped");
                continue;
            };
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            // SAFETY: the query writes the structure of the given size.
            let queried = unsafe {
                host.device.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    (&raw mut options).cast(),
                    size_of_val(&options) as u32,
                )
            };
            if queried.is_err() || options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
                eprintln!("no mesh shaders on the {label} device; skipped");
                continue;
            }
            let mut cases = Vec::new();
            for form in 0..3 {
                cases.push((form, (3, 1), true));
                cases.push((form, (0, 0), false));
            }
            cases.push((2, (2, 1), false));
            cases.push((1, (2, 1), false));
            cases.push((3, (0, 0), true));
            for (form, (vertices, primitives), lit_all) in cases {
                let ms = with_cull_past(true, &request_of_form(form, vertices, primitives)).unwrap();
                let root = host.root_signature_for(&[(&ms, D3D12_SHADER_VISIBILITY_MESH)]).unwrap();
                let pso = host
                    .mesh_pipeline_with(&root, &ms.dxil, &ps)
                    .unwrap_or_else(|e| panic!("{label}: mesh pipeline: {e}"));
                let texels = host
                    .draw(
                        &root,
                        &pso,
                        &Draw {
                            roots: vec![(0, Root::Constants(vec![0]))],
                            textures: &[],
                            samplers: &[],
                            vertices: &[],
                            stride: 0,
                            size: (16, 16),
                            mesh_groups: 1,
                        },
                    )
                    .unwrap_or_else(|e| panic!("{label}: draw: {e}"));
                let lit = texels.iter().filter(|t| t[3] != 0.0).count();
                let what = format!("{label}, counts {vertices}/{primitives}, form {form}");
                if lit_all {
                    assert!(texels.iter().all(|t| *t == [1.0, 0.5, 0.25, 1.0]), "{what}: {lit} of 256 texels lit");
                } else {
                    assert_eq!(lit, 0, "{what}: texels lit past the counts");
                }
            }
            eprintln!("{label}: culled past the counts");
            ran += 1;
        }
        if ran == 0 {
            eprintln!("no device with mesh shaders; skipped");
        }
    }

    /// A pixel shader interpolating at sample positions (PERSP_SAMPLE
    /// barycentrics, `SPI_PS_INPUT_ADDR` bit 0) runs at sample frequency:
    /// DXC's PSV0 says so in PSInfo.SampleFrequency (runtime info byte 1)
    /// whenever an input is interpolated per sample.
    #[test]
    fn sample_interpolated_inputs_set_psv_sample_frequency() {
        let words = [
            0xC808_0000u32, // v_interp_p1_f32 v2, v0, attr0.x
            0xC809_0001,    // v_interp_p2_f32 v2, v1, attr0.x
            0xF800_180F,
            0x0202_0202, // exp mrt0, v2, v2, v2, v2 done vm
            0xBF81_0000,
        ];
        let psv_of = |input_addr: u32| {
            let native = super::NativeProgram {
                stage: super::HwStage::Ps,
                wave64: false,
                vgprs: 4,
                layout: vec![],
                used: vec![],
                io: crate::native::StageIo::Ps {
                    inputs: vec![crate::native::PsInput {
                        usage: crate::native::Usage::Generic,
                        row: 0,
                        mask: 0b1111,
                        attr: 0,
                        flat: false,
                        fp16: false,
                        pack2: false,
                        row2: 0,
                    }],
                    input_addr,
                    db_shader_control: 0,
                    patches: vec![],
                },
                code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            };
            let el = |name: &str, kind, usage| SigElement {
                name: name.into(),
                index: 0,
                kind,
                comp: 9,
                interp: 0,
                row: Some(0),
                col: 0,
                cols: 4,
                usage,
                half: false,
            };
            let isg1 = super::container::signature(&[el("TEXCOORD", 0, 0)], true);
            let osg1 = super::container::signature(&[el("SV_Target", 16, 15)], false);
            let bytes =
                crate::dxbc::build(&[(super::FourCC::ISG1, &isg1), (super::FourCC::OSG1, &osg1)]);
            let c = super::Container::parse(&bytes).unwrap();
            let p = crate::ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
            let st = crate::structure::structure(&p).unwrap();
            let res =
                crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
            let io = crate::io::raise(&p, &native).unwrap();
            let out = super::emit(&c, &native, &p, &st, &io, &res).unwrap();
            // dxil.dll, where there is one, checks PSV0 against the module.
            #[cfg(windows)]
            if let Ok(mut v) = super::validator::Validator::load(
                super::validator::Validator::default_path().as_deref(),
            ) {
                v.validate(&mut out.dxil.clone()).unwrap();
            }
            let host = super::Container::parse(&out.dxil).unwrap();
            host.part(super::FourCC::PSV0).unwrap().data.to_vec()
        };
        // Runtime info starts after its size; PSInfo is {DepthOutput, SampleFrequency}.
        let center = psv_of(1 << 1);
        assert_eq!(center[4 + 1], 0, "center interpolation is per pixel");
        let sample = psv_of(1 << 0);
        assert_eq!(sample[4 + 1], 1, "PSInfo.SampleFrequency");
    }

    /// A pixel shader reading channel z of an input whose element starts at
    /// w. Looking the channel up subtracted the element's first channel
    /// before checking the channel lies in it, so in a build with overflow
    /// checks (tests, debug) any read below an element that starts at z or
    /// w panicked, whichever row it was in (found by random-input testing).
    #[test]
    fn reading_a_channel_below_an_input_element_does_not_underflow() {
        // v_interp_mov_f32 v3, p0, attr0.z; s_endpgm
        let words = [0xC80E_0202u32, 0xBF81_0000];
        let native = super::NativeProgram {
            stage: super::HwStage::Ps,
            wave64: false,
            vgprs: 4,
            layout: vec![],
            used: vec![],
            io: crate::native::StageIo::Ps {
                inputs: vec![crate::native::PsInput {
                    usage: crate::native::Usage::Generic,
                    row: 0,
                    mask: 0b1000,
                    attr: 0,
                    flat: false,
                    fp16: false,
                    pack2: false,
                    row2: 0,
                }],
                input_addr: 0,
                db_shader_control: 0,
                patches: vec![],
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let w_only = SigElement {
            name: "TEXCOORD".into(),
            index: 0,
            kind: 0,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 3,
            cols: 1,
            usage: 0,
            half: false,
        };
        let isg1 = super::container::signature(&[w_only], true);
        let bytes = crate::dxbc::build(&[(super::FourCC::ISG1, &isg1)]);
        let c = super::Container::parse(&bytes).unwrap();
        let p = crate::ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
        let st = crate::structure::structure(&p).unwrap();
        let res = crate::resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = crate::io::raise(&p, &native).unwrap();
        // Translated or refused with a reason; it must not panic.
        let _ = super::emit(&c, &native, &p, &st, &io, &res);
    }

    /// `s_buffer_load_dwordx4`, `x8` and `x16` from a raw SRV read the dwords
    /// the console's range-checked load reads, a call a dword or
    /// (`MUD_SHADER_OPT` with 64) a call for every four: also where a
    /// call's four dwords lie across the view's end (the dwords out of it
    /// are 0, the others are read). On the software adapter only: run the
    /// test once plain and once with `MUD_SHADER_OPT=127`.
    #[test]
    #[cfg(windows)]
    fn scalar_buffer_loads_read_the_same_dwords_one_call_or_four() {
        // (first register, dwords) of the three loads, in order.
        const LOADS: [(u32, u32); 3] = [(16, 8), (24, 4), (32, 16)];
        let mut words: Vec<u32> = vec![
            0xBE85_0380, // s_mov_b32 s5, 0
            0xF408_0202,
            0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0x0 (the SRV)
            0xF408_0302,
            0xFA00_0020, // s_load_dwordx4 s[12:15], s[4:5], 0x20 (the UAV)
            0xF42C_0404,
            0x0000_0000, // s_buffer_load_dwordx8 s[16:23], s[8:11], s0
            0xF428_0604,
            0xFA00_0008, // s_buffer_load_dwordx4 s[24:27], s[8:11], 0x8
            0xF430_0804,
            0x0200_0004, // s_buffer_load_dwordx16 s[32:47], s[8:11], s1, 0x4
        ];
        let mut out_dword = 0u32;
        for (first, n) in LOADS {
            for k in 0..n {
                // v_mov_b32 v1, s<first + k>
                words.push(0x7E00_0000 | 1 << 17 | 0x001 << 9 | (first + k));
                // buffer_store_dword v1, s[12:15], offset 4 * out_dword
                words.push(0x38 << 26 | 0x1C << 18 | (4 * out_dword));
                words.push(0x80 << 24 | (12 >> 2) << 16 | 1 << 8);
                out_dword += 1;
            }
        }
        words.push(0xBF81_0000); // s_endpgm
        let table = |kind, at| crate::UsedResource {
            kind,
            root: crate::RootType::Table,
            table_offset_dwords: at,
            lower_bound: 0,
            stride: 4,
            dwords: 4,
            user_data: 4,
            slot: 1,
        };
        let native = super::NativeProgram {
            stage: super::HwStage::Cs,
            wave64: false,
            vgprs: 4,
            layout: vec![
                crate::RootParam {
                    root: crate::RootType::Constants,
                    table_offset_dwords: 0,
                    sgprs: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                crate::RootParam {
                    root: crate::RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 4,
                    slot: 1,
                },
            ],
            used: vec![table(crate::ResourceType::Srv, 0), table(crate::ResourceType::Uav, 8)],
            io: crate::native::StageIo::Cs(crate::native::ComputeIo {
                rsrc2: 5 << 1,
                threads: [1, 1, 1],
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
        let res = crate::resource::track(&p, &native.layout, native.stage, None).unwrap();
        let io = crate::io::raise(&p, &native).unwrap();
        let st = crate::structure::structure(&p).unwrap();
        let l = super::lower::lower(&super::lower::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .unwrap();
        // The calls that read the SRV: 28 a dword, 7 with four a call.
        let wide = shader_opt() & super::bitcode::opt::WIDE != 0;
        let mut dxil = l.dxil;
        if let Ok(mut v) = super::validator::Validator::load(
            super::validator::Validator::default_path().as_deref(),
        ) {
            v.validate(&mut dxil).unwrap();
        }
        let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(host) = super::host::Host::new(true) else {
            eprintln!("no software adapter; the dispatch is skipped");
            return;
        };
        let cs = super::HostShader {
            stage: super::HwStage::Cs,
            dxil,
            user_data: l.user_data,
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: l.root_cbvs,
            root_srvs: l.root_srvs,
            root_uavs: l.root_uavs,
            root_indexed_views: Vec::new(),
        };
        let (root, pso) = host.compute_pipeline(&cs).unwrap();
        // Twelve dwords: the loads below run across the view's end.
        let data: Vec<u32> = (0..12u32).map(|i| 0x1111_1111u32.wrapping_mul(i + 1) ^ 0x8000_0000).collect();
        let dword = |byte: u64| -> u32 {
            if byte.is_multiple_of(4) && byte + 4 <= 4 * data.len() as u64 { data[(byte / 4) as usize] } else { 0 }
        };
        for (s0, s1) in [(0u32, 0u32), (16, 0), (24, 4), (40, 28), (48, 44), (8, 12)] {
            let out = host
                .dispatch(
                    &root,
                    &pso,
                    &super::host::Dispatch {
                        roots: vec![(0, super::host::Root::Constants(vec![s0, s1, 0, 0, 0]))],
                        views: &[
                            super::host::View::Buffer {
                                data: &data,
                                stride: super::host::Stride::Raw,
                            },
                            super::host::View::RawUav(32),
                        ],
                        samplers: &[],
                        groups: [1, 1, 1],
                    },
                )
                .unwrap();
            let starts = [u64::from(s0), 8, u64::from(s1) + 4];
            let mut want = Vec::new();
            for (&(_, n), start) in LOADS.iter().zip(starts) {
                want.extend((0..u64::from(n)).map(|k| dword(start + 4 * k)));
            }
            eprintln!("offsets {s0} and {s1}, four dwords a call: {wide}: {:x?}", &out[0][..28]);
            assert_eq!(out[0][..28], want[..], "offsets {s0} and {s1}, four dwords a call: {wide}");
        }
    }

    /// Renderer port 5 (`MUD_PORT_CBV=1`): a table's constant buffer is
    /// read as raw bytes through the raw twin of its slot, at a constant and
    /// at a computed offset, and gives the dwords the constant buffer read
    /// gives without the switch; the slot itself (a constant buffer view, of
    /// other bytes here) is not read.
    #[test]
    #[cfg(windows)]
    fn table_constant_buffers_read_as_raw_bytes_through_their_twins() {
        let mut words: Vec<u32> = vec![
            0xBE85_0380, // s_mov_b32 s5, 0
            0xF408_0202,
            0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0x0 (the constant buffer)
            0xF408_0302,
            0xFA00_0020, // s_load_dwordx4 s[12:15], s[4:5], 0x20 (the UAV)
            0xF428_0404,
            0xFA00_0010, // s_buffer_load_dwordx4 s[16:19], s[8:11], 0x10
            0xF420_0504,
            0x0000_0000, // s_buffer_load_dword s20, s[8:11], s0
        ];
        for (out, s) in (16..21u32).enumerate() {
            // v_mov_b32 v1, s<s>; buffer_store_dword v1, s[12:15], offset 4 * out
            words.push(0x7E00_0000 | 1 << 17 | 0x001 << 9 | s);
            words.push(0x38 << 26 | 0x1C << 18 | (4 * out as u32));
            words.push(0x80 << 24 | (12 >> 2) << 16 | 1 << 8);
        }
        words.push(0xBF81_0000); // s_endpgm
        let table = |kind, at| crate::UsedResource {
            kind,
            root: crate::RootType::Table,
            table_offset_dwords: at,
            lower_bound: 0,
            stride: 4,
            dwords: 4,
            user_data: 4,
            slot: 1,
        };
        let native = super::NativeProgram {
            stage: super::HwStage::Cs,
            wave64: false,
            vgprs: 4,
            layout: vec![
                crate::RootParam { root: crate::RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                crate::RootParam { root: crate::RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![table(crate::ResourceType::Cbv, 0), table(crate::ResourceType::Uav, 8)],
            io: crate::native::StageIo::Cs(crate::native::ComputeIo { rsrc2: 5 << 1, threads: [1, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        // The twins start at slot 2: the constant buffer's (slot 0) is 2, the UAV's (1) 3.
        const TWINS: u32 = 2;
        let lowered = |raw: bool| {
            super::shader::CONSTANTS_RAW_HERE.set(Some(raw));
            super::shader::RAW_VIEWS_HERE.set(Some(if raw { TWINS } else { 0 }));
            let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
            let res = crate::resource::track(&p, &native.layout, native.stage, None).unwrap();
            let io = crate::io::raise(&p, &native).unwrap();
            let st = crate::structure::structure(&p).unwrap();
            let l = super::lower::lower(&super::lower::Parts {
                native: &native,
                p: &p,
                st: &st,
                io: &io,
                res: &res,
                inputs: Vec::new(),
                outputs: Vec::new(),
                prims: Vec::new(),
                mesh_stride: 0,
            })
            .unwrap();
            super::shader::CONSTANTS_RAW_HERE.set(None);
            super::shader::RAW_VIEWS_HERE.set(None);
            l
        };
        let (before, after) = (lowered(false), lowered(true));
        assert_ne!(before.dxil, after.dxil, "the switch changes the translation");
        let data: Vec<u32> = (0..16u32).map(|i| 0x0101_0101u32.wrapping_mul(i + 3) ^ 0x4000_0000).collect();
        let other: Vec<u32> = vec![0xdead_beef; 64];
        let s0 = 8u32;
        let want: Vec<u32> = vec![data[4], data[5], data[6], data[7], data[(s0 / 4) as usize]];
        let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        for (raw, l) in [(false, before), (true, after)] {
            let mut dxil = l.dxil;
            if let Ok(mut v) = super::validator::Validator::load(super::validator::Validator::default_path().as_deref()) {
                v.validate(&mut dxil).unwrap();
            }
            let Ok(host) = super::host::Host::new(true) else {
                eprintln!("no software adapter; the dispatch is skipped");
                return;
            };
            let cs = super::HostShader {
                stage: super::HwStage::Cs,
                dxil,
                user_data: l.user_data,
                samplers: Vec::new(),
                static_samplers: Vec::new(),
                root_cbvs: l.root_cbvs,
                root_srvs: l.root_srvs,
                root_uavs: l.root_uavs,
                root_indexed_views: Vec::new(),
            };
            let (root, pso) = host.compute_pipeline(&cs).unwrap();
            let views: Vec<super::host::View> = if raw {
                vec![
                    super::host::View::Cbv(&other),
                    super::host::View::RawUav(8),
                    super::host::View::Buffer { data: &data, stride: super::host::Stride::Raw },
                    super::host::View::RawUav(8),
                ]
            } else {
                vec![super::host::View::Cbv(&data), super::host::View::RawUav(8)]
            };
            let out = host
                .dispatch(
                    &root,
                    &pso,
                    &super::host::Dispatch {
                        roots: vec![(0, super::host::Root::Constants(vec![s0, 0, 0, 0, 0]))],
                        views: &views,
                        samplers: &[],
                        groups: [1, 1, 1],
                    },
                )
                .unwrap();
            // The UAV is written where the program reads it: its twin with the switch.
            let got = out.iter().find(|o| o[..5].iter().any(|&w| w != 0)).map(|o| o[..5].to_vec());
            assert_eq!(got.as_deref(), Some(&want[..]), "switch {raw}: {out:x?}");
        }
    }

    /// `MUD_CBV_RAW=1` (`lower::cbv_raw_on`, AMD RDNA only): a table's constant buffer
    /// read at an offset the code states is read as raw bytes from its own slot (a
    /// constant buffer view; no raw twins), and gives on the card the dwords the
    /// constant buffer read gives; a read at a computed offset keeps the rows. The
    /// dwords hold NaNs, infinities, -0, denormals and integers, read as bits.
    #[test]
    #[cfg(windows)]
    fn table_constant_buffers_read_as_raw_bytes_in_their_own_slot_on_amd() {
        let mut words: Vec<u32> = vec![
            0xBE85_0380, // s_mov_b32 s5, 0
            0xF408_0202,
            0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0x0 (the constant buffer)
            0xF408_0302,
            0xFA00_0020, // s_load_dwordx4 s[12:15], s[4:5], 0x20 (the UAV)
            0xF428_0404,
            0xFA00_0010, // s_buffer_load_dwordx4 s[16:19], s[8:11], 0x10
            0xF420_0504,
            0x0000_0000, // s_buffer_load_dword s20, s[8:11], s0
            0xF424_0584,
            0xFA00_0034, // s_buffer_load_dwordx2 s[22:23], s[8:11], 0x34
        ];
        for (out, s) in [16u32, 17, 18, 19, 20, 22, 23].into_iter().enumerate() {
            // v_mov_b32 v1, s<s>; buffer_store_dword v1, s[12:15], offset 4 * out
            words.push(0x7E00_0000 | 1 << 17 | 0x001 << 9 | s);
            words.push(0x38 << 26 | 0x1C << 18 | (4 * out as u32));
            words.push(0x80 << 24 | (12 >> 2) << 16 | 1 << 8);
        }
        words.push(0xBF81_0000); // s_endpgm
        let table = |kind, at| crate::UsedResource {
            kind,
            root: crate::RootType::Table,
            table_offset_dwords: at,
            lower_bound: 0,
            stride: 4,
            dwords: 4,
            user_data: 4,
            slot: 1,
        };
        let native = super::NativeProgram {
            stage: super::HwStage::Cs,
            wave64: false,
            vgprs: 4,
            layout: vec![
                crate::RootParam { root: crate::RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                crate::RootParam { root: crate::RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![table(crate::ResourceType::Cbv, 0), table(crate::ResourceType::Uav, 8)],
            io: crate::native::StageIo::Cs(crate::native::ComputeIo { rsrc2: 5 << 1, threads: [1, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let lowered = |on: bool| {
            super::lower::TEST_CBV_RAW.set(Some(on));
            super::lower::TEST_RDNA.set(Some(super::rdna::ALL));
            let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
            let res = crate::resource::track(&p, &native.layout, native.stage, None).unwrap();
            let io = crate::io::raise(&p, &native).unwrap();
            let st = crate::structure::structure(&p).unwrap();
            let l = super::lower::lower(&super::lower::Parts {
                native: &native,
                p: &p,
                st: &st,
                io: &io,
                res: &res,
                inputs: Vec::new(),
                outputs: Vec::new(),
                prims: Vec::new(),
                mesh_stride: 0,
            })
            .unwrap();
            super::lower::TEST_CBV_RAW.set(None);
            super::lower::TEST_RDNA.set(None);
            l
        };
        let (before, after) = (lowered(false), lowered(true));
        assert_ne!(before.dxil, after.dxil, "the switch changes the translation");
        let mut data: Vec<u32> = (0..32u32).map(|i| 0x0101_0101u32.wrapping_mul(i + 3) ^ 0x4000_0000).collect();
        for (k, bits) in [0x7FC0_0000u32, 0xFF80_0000, 0x7F80_0000, 0x8000_0000, 0x0000_0001, 0x7F80_0001].into_iter().enumerate() {
            data[4 + k] = bits;
        }
        let s0 = 8u32;
        let want: Vec<u32> = vec![data[4], data[5], data[6], data[7], data[(s0 / 4) as usize], data[13], data[14]];
        if !super::valu_tests::rdna_card() {
            eprintln!("no AMD RDNA card; the dispatch is skipped");
            return;
        }
        let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        for (on, l) in [(false, before), (true, after)] {
            let mut dxil = l.dxil;
            if let Ok(mut v) = super::validator::Validator::load(super::validator::Validator::default_path().as_deref()) {
                v.validate(&mut dxil).unwrap();
            }
            let host = super::host::Host::new(false).unwrap();
            let cs = super::HostShader {
                stage: super::HwStage::Cs,
                dxil,
                user_data: l.user_data,
                samplers: Vec::new(),
                static_samplers: Vec::new(),
                root_cbvs: l.root_cbvs,
                root_srvs: l.root_srvs,
                root_uavs: l.root_uavs,
                root_indexed_views: Vec::new(),
            };
            let (root, pso) = host.compute_pipeline(&cs).unwrap();
            let views = vec![super::host::View::Cbv(&data), super::host::View::RawUav(8)];
            let out = host
                .dispatch(
                    &root,
                    &pso,
                    &super::host::Dispatch {
                        roots: vec![(0, super::host::Root::Constants(vec![s0, 0, 0, 0, 0]))],
                        views: &views,
                        samplers: &[],
                        groups: [1, 1, 1],
                    },
                )
                .unwrap();
            let got = out.iter().find(|o| o[..7].iter().any(|&w| w != 0)).map(|o| o[..7].to_vec());
            assert_eq!(got.as_deref(), Some(&want[..]), "switch {on}: {out:x?}");
        }
    }

    #[test]
    fn valu_div_f32_sequence_executes_on_gpu() {
        let words: &[u32] = &[
            0xBE85_0380, // s_mov_b32 s5, 0
            0xF408_0202,
            0xFA00_0000, // s_load_dwordx4 s[8:11], s[4:5], 0x0
            0xF408_0302,
            0xFA00_0020, // s_load_dwordx4 s[12:15], s[4:5], 0x20
            0x340E_0083, // v_lshlrev_b32 v7, 3, v0
            0xE034_1000,
            0x8002_0107, // buffer_load_dwordx2 v[1:2], v7, s[8:11], 0 offen
            0xD56D_6A03,
            0x0406_0502, // v_div_scale_f32 v3, vcc_lo, v2, v2, v1
            0xD56D_1008,
            0x0406_0501, // v_div_scale_f32 v8, s16, v1, v2, v1
            0x7E08_5503, // v_rcp_f32 v4, v3
            0xD54B_0005,
            0x23CA_0903, // v_fma_f32 v5, -v3, v4, 1.0
            0xD54B_0004,
            0x0412_0905, // v_fma_f32 v4, v5, v4, v4
            0x100A_0908, // v_mul_f32 v5, v8, v4
            0xD54B_0006,
            0x2422_0B03, // v_fma_f32 v6, -v3, v5, v8
            0xD56F_0004,
            0x0416_0906, // v_div_fmas_f32 v4, v6, v4, v5
            0xD55F_0001,
            0x0406_0504, // v_div_fixup_f32 v1, v4, v2, v1
            0x340E_0082, // v_lshlrev_b32 v7, 2, v0
            0xE070_1000,
            0x8003_0107, // buffer_store_dword v1, v7, s[12:15], 0 offen
            0xBF81_0000, // s_endpgm
        ];
        let native = super::NativeProgram {
            stage: super::HwStage::Cs,
            wave64: false,
            vgprs: 9,
            layout: vec![
                crate::RootParam {
                    root: crate::RootType::Constants,
                    table_offset_dwords: 0,
                    sgprs: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                crate::RootParam {
                    root: crate::RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 4,
                    slot: 1,
                },
            ],
            used: vec![
                crate::UsedResource {
                    kind: crate::ResourceType::Srv,
                    root: crate::RootType::Table,
                    table_offset_dwords: 0,
                    lower_bound: 0,
                    stride: 4,
                    dwords: 4,
                    user_data: 4,
                    slot: 1,
                },
                crate::UsedResource {
                    kind: crate::ResourceType::Uav,
                    root: crate::RootType::Table,
                    table_offset_dwords: 8,
                    lower_bound: 0,
                    stride: 4,
                    dwords: 4,
                    user_data: 4,
                    slot: 1,
                },
            ],
            io: crate::native::StageIo::Cs(crate::native::ComputeIo {
                rsrc2: 5 << 1,
                threads: [7, 1, 1],
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).unwrap();
        let res = crate::resource::track(&p, &native.layout, native.stage, None).unwrap();
        let io = crate::io::raise(&p, &native).unwrap();
        let st = crate::structure::structure(&p).unwrap();
        let l = super::lower::lower(&super::lower::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .unwrap();
        let mut dxil = l.dxil;
        #[cfg(windows)]
        if let Ok(mut v) = super::validator::Validator::load(
            super::validator::Validator::default_path().as_deref(),
        ) {
            v.validate(&mut dxil).unwrap();
        }
        #[cfg(windows)]
        if let Ok(host) = super::host::Host::new(false) {
            let cs = super::HostShader {
                stage: super::HwStage::Cs,
                dxil,
                user_data: l.user_data,
                samplers: Vec::new(),
                static_samplers: Vec::new(),
                root_cbvs: l.root_cbvs,
                root_srvs: l.root_srvs,
                root_uavs: l.root_uavs,
                root_indexed_views: Vec::new(),
            };
            let (root, pso) = host.compute_pipeline(&cs).unwrap();
            let inputs: Vec<u32> = [
                7.0f32, 3.0, -1.0, 1e-40, 1.0, 1e35, 1e-35, 1e-36, 0.0, 0.0, -1.0, 0.0, -1e35, 1e35,
            ]
            .into_iter()
            .map(f32::to_bits)
            .collect();
            let out = host
                .dispatch(
                    &root,
                    &pso,
                    &super::host::Dispatch {
                        roots: vec![(0, super::host::Root::Constants(vec![0, 0, 0, 0, 0]))],
                        views: &[
                            super::host::View::Buffer {
                                data: &inputs,
                                stride: super::host::Stride::Raw,
                            },
                            super::host::View::RawUav(64),
                        ],
                        samplers: &[],
                        groups: [1, 1, 1],
                    },
                )
                .unwrap();
            let got: Vec<f32> = out[0][..7].iter().copied().map(f32::from_bits).collect();
            assert!((got[0] - (7.0f32 / 3.0)).abs() < 1e-6, "got {:?}", got);
            assert_eq!(out[0][1], (-1.0f32 / 1e-40).to_bits());
            assert!(
                (got[2] - 1e-35).abs() <= 1e-40,
                "lane 2 got {:?} ({:#x})",
                got[2],
                out[0][2]
            );
            assert!(
                (got[3] - 10.0).abs() < 1e-5,
                "lane 3 got {:?} ({:#x})",
                got[3],
                out[0][3]
            );
            assert_eq!(out[0][4], 0xFFC0_0000);
            assert_eq!(out[0][5], (-1.0f32 / 0.0).to_bits());
            assert!(
                (got[6] - (-1.0)).abs() < 1e-6,
                "lane 6 got {:?} ({:#x})",
                got[6],
                out[0][6]
            );
        }
    }
}

#[cfg(test)]
mod atomic_tests {
    use super::*;
    use crate::native::{ComputeIo, RootParam, StageIo};

    #[test]
    fn heap_texture_atomic_widths() {
        // A synthetic compute shader loads a 2D UAV from a root table,
        // compares or adds at (0, 0), then uses the returned register(s).
        for (opcode, mask, wide) in [
            (16u32, 3, false),
            (16, 15, true),
            (17, 1, false),
            (17, 3, true),
        ] {
            let words = [
                0xBE81_0380, // s_mov_b32 s1, 0 (table address high)
                0xF40C_0200,
                0xFA00_0000, // s_load_dwordx8 s[8:15], s[0:1], 0
                0x7E00_0280,
                0x7E02_0280, // v0, v1 = coordinates
                0x7E04_0281,
                0x7E06_0282,
                0x7E08_0283,
                0x7E0A_0284, // v2..v5 = 1..4
                0xF000_2008 | opcode << 18 | mask << 8,
                0x0002_0200,
                // Use the old value in a second atomic at the same location.
                0xF044_0008 | (if wide { 3 } else { 1 }) << 8,
                0x0002_0200,
                0xBF81_0000,
            ];
            let native = NativeProgram {
                stage: HwStage::Cs,
                wave64: false,
                vgprs: 6,
                layout: vec![RootParam {
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                }],
                used: vec![],
                io: StageIo::Cs(ComputeIo {
                    rsrc2: 2,
                    threads: [32, 1, 1],
                }),
                code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            };
            let p = ir::build(&native.code, false, native.vgprs).unwrap();
            let bytes = crate::dxbc::build(&[]);
            let shader = emit(
                &Container::parse(&bytes).unwrap(),
                &native,
                &p,
                &structure::structure(&p).unwrap(),
                &io::raise(&p, &native).unwrap(),
                &resource::track(&p, &native.layout, native.stage, None).unwrap(),
            )
            .unwrap();
            let container = Container::parse(&shader.dxil).unwrap();
            let features = u64::from_le_bytes(
                container
                    .part(FourCC::SFI0)
                    .unwrap()
                    .data
                    .try_into()
                    .unwrap(),
            );
            let required = 0x1040_8000; // heap atomics, typed atomics, Int64Ops
            assert_eq!(features & required, if wide { required } else { 0 });
            #[cfg(windows)]
            if let Ok(mut v) =
                validator::Validator::load(validator::Validator::default_path().as_deref())
            {
                v.validate(&mut shader.dxil.clone()).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod barycentric_tests {
    use super::container::SigElement;
    use super::*;
    use crate::native::{PsInput, StageIo, Usage};

    /// `SPI_PS_INPUT_ADDR` bits: PERSP_CENTER, LINEAR_CENTER.
    const PERSP_CENTER: u32 = 1 << 1;
    const LINEAR_CENTER: u32 = 1 << 5;

    /// `exp mrt0, v<r>, v<r>, v<r>, v<r> done vm`.
    fn exp_mrt0(r: u32) -> [u32; 2] {
        [0xF800_180F, r * 0x0101_0101]
    }

    /// VOP2 `v_add_f32 v<dst>, v<a>, v<b>`.
    fn v_add_f32(dst: u32, a: u32, b: u32) -> u32 {
        3 << 25 | dst << 17 | b << 9 | (256 + a)
    }

    fn element(name: &str, kind: u8, row: u32) -> SigElement {
        SigElement {
            name: name.into(),
            index: 0,
            kind,
            comp: 9,
            interp: 0,
            row: Some(row),
            col: 0,
            cols: 4,
            usage: 0,
            half: false,
        }
    }

    /// Translates a pixel program with the input VGPRs `input_addr`
    /// enables and one float4 TEXCOORD0 attribute (attr 0, row 0).
    fn pixel(words: &[u32], input_addr: u32) -> Result<HostShader, ShaderError> {
        pixel_with_inputs(words, input_addr, &[element("TEXCOORD", 0, 0)])
    }

    fn pixel_with_inputs(words: &[u32], input_addr: u32, inputs: &[container::SigElement]) -> Result<HostShader, ShaderError> {
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 8,
            layout: vec![],
            used: vec![],
            io: StageIo::Ps {
                inputs: vec![PsInput {
                    usage: Usage::Generic,
                    row: 0,
                    mask: 0b1111,
                    attr: 0,
                    flat: false,
                    fp16: false,
                    pack2: false,
                    row2: 0,
                }],
                input_addr,
                db_shader_control: 0,
                patches: vec![],
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let mut target = element("SV_Target", 16, 0);
        target.usage = 15;
        let isg1 = container::signature(inputs, true);
        let osg1 = container::signature(&[target], false);
        let bytes = crate::dxbc::build(&[(FourCC::ISG1, &isg1), (FourCC::OSG1, &osg1)]);
        let c = Container::parse(&bytes).unwrap();
        let p = ir::build(&native.patched_code(), native.wave64, native.vgprs)?;
        let res = resource::track(&p, &native.layout, native.stage, None)?;
        let io = io::raise(&p, &native)?;
        let st = structure::structure(&p)?;
        emit(&c, &native, &p, &st, &io, &res)
    }

    #[test]
    fn an_unused_packed_input_matches_its_provoking_vertex_sibling() {
        let [e0, e1] = exp_mrt0(3);
        // v_interp_mov_f32 v3, p0, attr0.z followed by exp mrt0.
        let words = [0xC80E_0202, e0, e1, 0xBF81_0000];
        let xy = container::SigElement { cols: 2, ..element("TEXCOORD", 0, 0) };
        let zw = container::SigElement { col: 2, cols: 2, ..element("NORMAL", 0, 0) };
        let shader = pixel_with_inputs(&words, PERSP_CENTER, &[xy, zw]).unwrap();
        let c = Container::parse(&shader.dxil).unwrap();
        let psv = c.part(FourCC::PSV0).unwrap().data;
        for columns in [0x42, 0x62] {
            let record = [1, 0, columns, 0, 3, 1];
            assert!(psv.windows(record.len()).any(|w| w == record));
        }
        let inputs = c.part(FourCC::ISG1).unwrap().data;
        assert_eq!((inputs[8 + 25], inputs[8 + 32 + 25]), (0, 4));
        validate(&shader);
    }

    /// A pixel program's first-lane loop (no table entry in it, so not a waterfall the tracker
    /// knows) asks for helper lanes, which is valid DXIL (upstream #946's program).
    #[test]
    fn a_pixel_first_lane_loop_serves_helper_lanes() {
        let shader = pixel(
            &[
                0xD765_0000, 0x0001_00C1, // v_mbcnt_lo_u32_b32 v0, -1, 0
                0x7E02_0280, // v_mov_b32 v1, 0
                0xBE97_037E, // s_mov_b32 s23, exec_lo
                0x7E18_0500, // v_readfirstlane_b32 s12, v0
                0x7D84_000C, // v_cmp_eq_u32 vcc, s12, v0
                0xBE95_3C6A, // s_and_saveexec_b32 s21, vcc_lo
                0xBF80_0000, // s_nop 0
                0x7E02_02FF, 0x3F80_0000, // v_mov_b32 v1, 1.0
                0x897E_157E, // s_xor_b32 exec_lo, exec_lo, s21
                0xBF89_FFF8, // s_cbranch_execnz loop
                0xBEFE_0317, // s_mov_b32 exec_lo, s23
                0xF800_180F, 0x0101_0101, // exp mrt0 v1 v1 v1 v1 done vm
                0xBF81_0000, // s_endpgm
            ],
            0,
        )
        .unwrap();
        validate(&shader);
    }

    /// The translation's `SFI0` features and `ISG1` rows.
    fn parts(shader: &HostShader) -> (u64, Vec<SigElement>) {
        let c = Container::parse(&shader.dxil).unwrap();
        let sfi0 = c.part(FourCC::SFI0).unwrap().data.try_into().unwrap();
        (
            u64::from_le_bytes(sfi0),
            signature(c.part(FourCC::ISG1).unwrap().data).unwrap(),
        )
    }

    fn validate(shader: &HostShader) {
        #[cfg(windows)]
        if let Ok(mut v) =
            validator::Validator::load(validator::Validator::default_path().as_deref())
        {
            v.validate(&mut shader.dxil.clone()).unwrap();
        }
        let _ = shader;
    }

    /// Custom interpolation reads I and J (v0, v1 with PERSP_CENTER) as
    /// plain floats: they are channels y and z of `SV_Barycentrics`, the
    /// weights of vertices 1 and 2.
    #[test]
    fn barycentrics_read_as_values_are_sv_barycentrics() {
        let [e0, e1] = exp_mrt0(2);
        let words = [v_add_f32(2, 0, 1), e0, e1, 0xBF81_0000];
        let shader = pixel(&words, PERSP_CENTER).unwrap();
        let (features, inputs) = parts(&shader);
        assert_ne!(features & 0x2_0000, 0, "no Barycentrics feature");
        let bary: Vec<_> = inputs.iter().filter(|e| e.kind == 28).collect();
        assert_eq!(bary.len(), 1, "{inputs:?}");
        assert_eq!((bary[0].index, bary[0].col, bary[0].cols), (0, 0, 3));
        // Not packed: the validator wants packing location -1.
        assert_eq!(bary[0].row, None);
        // Only y and z (I and J) are read.
        let isg1 = Container::parse(&shader.dxil).unwrap();
        let isg1 = isg1.part(FourCC::ISG1).unwrap().data;
        let rw: Vec<u8> = (0..2).map(|k| isg1[8 + 32 * k + 25]).collect();
        assert!(rw.contains(&0b110), "{rw:?}");
        validate(&shader);
    }

    /// Two kinds of barycentrics read directly: one element per mode.
    #[test]
    fn two_barycentric_modes_get_two_elements() {
        // v0-v1 perspective i, j; v2-v3 linear i, j.
        let [e0, e1] = exp_mrt0(4);
        let words = [v_add_f32(4, 0, 3), e0, e1, 0xBF81_0000];
        let shader = pixel(&words, PERSP_CENTER | LINEAR_CENTER).unwrap();
        let (_, inputs) = parts(&shader);
        let mut indices: Vec<u32> = inputs
            .iter()
            .filter(|e| e.kind == 28)
            .map(|e| e.index)
            .collect();
        indices.sort();
        assert_eq!(indices, [0, 1], "{inputs:?}");
        validate(&shader);
    }

    /// I and J only fed to `v_interp_*` stay host interpolation: no
    /// barycentrics are declared.
    #[test]
    fn interpolation_alone_declares_no_barycentrics() {
        let [e0, e1] = exp_mrt0(2);
        let words = [
            0xC808_0000, // v_interp_p1_f32 v2, v0, attr0.x
            0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
            e0,
            e1,
            0xBF81_0000,
        ];
        let shader = pixel(&words, PERSP_CENTER).unwrap();
        let (features, inputs) = parts(&shader);
        assert_eq!(features & 0x2_0000, 0);
        assert!(inputs.iter().all(|e| e.kind != 28), "{inputs:?}");
        validate(&shader);
    }

    #[test]
    fn a_standalone_first_half_reads_the_vertices() {
        let shader = first_half_pixel(false);
        let (_, inputs) = parts(&shader);
        assert_eq!(inputs.iter().filter(|e| e.kind == 28).count(), 1);
        assert_eq!(texcoord_mode(&shader), 1);
        validate(&shader);
    }

    #[test]
    fn a_first_half_read_beside_its_pair_keeps_its_partial_value() {
        let shader = first_half_pixel(true);
        assert_eq!(texcoord_mode(&shader), 1);
        validate(&shader);
    }

    fn first_half_pixel(paired: bool) -> HostShader {
        let [e0, e1] = exp_mrt0(2);
        let mut words = vec![0xC808_0000]; // v_interp_p1_f32 v2, v0, attr0.x
        if paired {
            words.extend([
                0x7E06_0302, // v_mov_b32 v3, v2 (keep the partial value)
                0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
                v_add_f32(2, 2, 3),
            ]);
        }
        words.extend([e0, e1, 0xBF81_0000]);
        pixel(&words, PERSP_CENTER).unwrap()
    }

    #[test]
    #[cfg(windows)]
    fn first_half_values_render_on_hardware_and_warp() {
        use super::bitcode::{Attr, Term};
        use super::host::{Draw, Host};
        use super::shader::Shader;
        let _one = super::valu_tests::ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Pass POSITION and TEXCOORD through, with TEXCOORD in the same
        // output row as the translated pixel shader's input signature.
        let mut s = Shader::new(false);
        s.inputs = vec![element("POSITION", 0, 0), element("TEXCOORD", 0, 1)];
        for e in &mut s.inputs {
            e.usage = 15;
        }
        s.outputs = vec![element("TEXCOORD", 0, 0), element("SV_Position", 3, 1)];
        for (i, e) in s.outputs.iter_mut().enumerate() {
            e.usage = 15;
            e.interp = if i == 1 { 4 } else { 2 };
        }
        for row in 0..2 {
            for col in 0..4 {
                let args = [s.m.i32(row), s.m.i32(0), s.m.i8(col), s.m.undef(s.t.i32)];
                let v = s.op(s.entry, "loadInput.f32", Attr::ReadNone, s.t.f32, 4, &args);
                let args = [s.m.i32(1 - row), s.m.i32(0), s.m.i8(col), v];
                s.op(
                    s.entry,
                    "storeOutput.f32",
                    Attr::NoUnwind,
                    s.t.void,
                    5,
                    &args,
                );
            }
        }
        s.m.terminate(s.entry, Term::Ret);
        let vs = HostShader {
            stage: HwStage::Vs,
            dxil: s.finish(),
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
        };
        validate(&vs);
        // One triangle covers an 8x8 target, with attribute values 2, 6, 10.
        let vertices = [
            -1.0, 1.0, 0.5, 1.0, 2.0, 0.0, 0.0, 0.0, -1.0, -3.0, 0.5, 1.0, 6.0, 0.0, 0.0, 0.0, 3.0,
            1.0, 0.5, 1.0, 10.0, 0.0, 0.0, 0.0,
        ];
        let mut ran = 0;
        for (backend, warp) in [("hardware", false), ("WARP", true)] {
            let Ok(host) = Host::new(warp) else { continue };
            let mut options =
                windows::Win32::Graphics::Direct3D12::D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
            // SAFETY: a correctly sized output for the feature query.
            unsafe {
                host.device
                    .CheckFeatureSupport(
                        windows::Win32::Graphics::Direct3D12::D3D12_FEATURE_D3D12_OPTIONS3,
                        (&raw mut options).cast(),
                        size_of_val(&options) as u32,
                    )
                    .unwrap();
            }
            if !options.BarycentricsSupported.as_bool() {
                eprintln!("no barycentrics on {backend}; skipped");
                continue;
            }
            for paired in [false, true] {
                let ps = first_half_pixel(paired);
                validate(&ps);
                let (root, pso) = host.pipeline(&vs, &ps).expect("interpolation pipeline");
                let out = host
                    .draw(
                        &root,
                        &pso,
                        &Draw {
                            roots: Vec::new(),
                            textures: &[],
                            samplers: &[],
                            vertices: &vertices,
                            stride: 32,
                            size: (8, 8),
                            mesh_groups: 0,
                        },
                    )
                    .expect("draw partial interpolation");
                for (n, texel) in out.iter().enumerate() {
                    let i = (n / 8) as f32 / 16.0 + 0.5 / 16.0;
                    let j = (n % 8) as f32 / 16.0 + 0.5 / 16.0;
                    let partial = 2.0 + i * 4.0;
                    let want = if paired {
                        partial + 2.0 + i * 4.0 + j * 8.0
                    } else {
                        partial
                    };
                    for &got in texel {
                        assert!(
                            (got - want).abs() < 1e-5,
                            "{backend} paired={paired} pixel={n}: got {got}, want {want}"
                        );
                    }
                }
            }
            ran += 1;
            eprintln!("partial interpolation renders correctly on {backend}");
        }
        if ran == 0 {
            eprintln!("no SM 6.6 host with barycentrics; GPU checks skipped");
        }
    }

    /// Both: the attribute is interpolated and J is used as a value.
    #[test]
    fn interpolation_and_a_barycentric_value_together() {
        let [e0, e1] = exp_mrt0(3);
        let words = [
            0xC808_0000,        // v_interp_p1_f32 v2, v0, attr0.x
            0xC809_0001,        // v_interp_p2_f32 v2, v1, attr0.x
            v_add_f32(3, 2, 1), // v3 = attribute + j
            e0,
            e1,
            0xBF81_0000,
        ];
        let shader = pixel(&words, PERSP_CENTER).unwrap();
        let (features, inputs) = parts(&shader);
        assert_ne!(features & 0x2_0000, 0);
        assert_eq!(inputs.iter().filter(|e| e.kind == 28).count(), 1);
        validate(&shader);
    }
    /// The `PSV0` interpolation mode of TEXCOORD0 (row 0, x-w, float).
    fn texcoord_mode(shader: &HostShader) -> u8 {
        let c = Container::parse(&shader.dxil).unwrap();
        let psv = c.part(FourCC::PSV0).unwrap().data;
        let row = [1, 0, 0x44, 0, 3];
        let at = psv.windows(5).position(|w| w == row).unwrap();
        psv[at + 5]
    }

    const S_ENDPGM: u32 = 0xBF81_0000;

    /// An interpolation whose i is computed (`v_mul_f32 v3, 0.5, v0`) reads
    /// the attribute's vertices: TEXCOORD0 becomes constant, read with
    /// `attributeAtVertex`; i and j are `SV_Barycentrics` values.
    #[test]
    fn computed_barycentrics_read_the_vertices() {
        let [e0, e1] = exp_mrt0(2);
        let words = [
            0x1006_00F0, // v_mul_f32 v3, 0.5, v0
            0xC808_0003, // v_interp_p1_f32 v2, v3, attr0.x
            0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
            e0,
            e1,
            S_ENDPGM,
        ];
        let shader = pixel(&words, PERSP_CENTER).unwrap();
        let (features, inputs) = parts(&shader);
        assert_ne!(features & 0x2_0000, 0, "no Barycentrics feature");
        assert_eq!(inputs.iter().filter(|e| e.kind == 28).count(), 1);
        assert_eq!(texcoord_mode(&shader), 1);
        validate(&shader);
    }

    /// Weights from constants alone: the vertices, no `SV_Barycentrics`.
    #[test]
    fn constant_weights_need_no_barycentrics() {
        let [e0, e1] = exp_mrt0(2);
        let words = [
            0x7E06_02F0, // v_mov_b32 v3, 0.5
            0xC808_0003, // v_interp_p1_f32 v2, v3, attr0.x
            0xC809_0003, // v_interp_p2_f32 v2, v3, attr0.x
            e0,
            e1,
            S_ENDPGM,
        ];
        let shader = pixel(&words, PERSP_CENTER).unwrap();
        let (features, inputs) = parts(&shader);
        assert_ne!(features & 0x2_0000, 0, "no Barycentrics feature");
        assert!(inputs.iter().all(|e| e.kind != 28), "{inputs:?}");
        assert_eq!(texcoord_mode(&shader), 1);
        validate(&shader);
    }

    /// The same attribute interpolated with the loaded i and j and with a
    /// computed j: both from its vertices, the first weighed with
    /// `SV_Barycentrics`.
    #[test]
    fn computed_and_loaded_barycentrics_on_one_attribute() {
        let [e0, e1] = exp_mrt0(2);
        let words = [
            0xC810_0100, // v_interp_p1_f32 v4, v0, attr0.y
            0xC811_0101, // v_interp_p2_f32 v4, v1, attr0.y
            0x1006_02F0, // v_mul_f32 v3, 0.5, v1
            0xC808_0000, // v_interp_p1_f32 v2, v0, attr0.x
            0xC809_0003, // v_interp_p2_f32 v2, v3, attr0.x
            v_add_f32(2, 2, 4),
            e0,
            e1,
            S_ENDPGM,
        ];
        let shader = pixel(&words, PERSP_CENTER).unwrap();
        let (_, inputs) = parts(&shader);
        assert_eq!(inputs.iter().filter(|e| e.kind == 28).count(), 1);
        assert_eq!(texcoord_mode(&shader), 1);
        validate(&shader);
    }

    /// P10 of an attribute the program interpolates is P1 - P0.
    #[test]
    fn p10_of_an_interpolated_attribute() {
        let [e0, e1] = exp_mrt0(2);
        let words = [
            0xC808_0000, // v_interp_p1_f32 v2, v0, attr0.x
            0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
            0xC812_0000, // v_interp_mov_f32 v4, p10, attr0.x
            v_add_f32(2, 2, 4),
            e0,
            e1,
            S_ENDPGM,
        ];
        let shader = pixel(&words, PERSP_CENTER).unwrap();
        assert_eq!(texcoord_mode(&shader), 1);
        validate(&shader);
        // Alone, what the hardware holds is not known.
        let [e0, e1] = exp_mrt0(4);
        let words = [0xC812_0000, e0, e1, S_ENDPGM];
        assert!(pixel(&words, PERSP_CENTER).is_err());
    }
}
