//! What the title asks of its ray-tracing structure builder
//! (the console's ray-tracing structure builder DLL), counted per frame (`MUD_BVH_PROBE`).
//!
//! The title does not call a ray-tracing API of the runtime: it links the
//! console SDK's builder, a DLL of its package that records compute
//! dispatches into the title's lists (`docs/fork-ray-tracing.md`). Its three
//! entry points take the standard D3D12 descriptions, though: a batch of
//! builds (destination, inputs with their flags and geometry, source and
//! scratch memory), copies by mode (clone, compact, ...) and batches of
//! rehydrations of the structures the title ships packed. The probe binds
//! the title's imports of them to wrappers that count what each call asks
//! and call the DLL as before: nothing it asks is changed.
//!
//! What it tells: how many bottom and top levels are built afresh and how
//! many refitted (`PERFORM_UPDATE`) each frame, with how many geometries,
//! triangles and instances, and the build flags; the copies by mode; the
//! rehydrations. That is how often the title rebuilds and refits, and the
//! first thing a host-side (DXR) build would need: the geometry
//! descriptions of the dynamic structures.
//!
//! On while the builder runs (`MUD_BVH_BUILDER=1`) unless
//! `MUD_BVH_PROBE=0`; `MUD_BVH_PROBE=1` turns it on without the
//! builder.
//!
//! Host ray tracing (`MUD_RT_HOST=1`, `crate::rt_hooks`) uses the same
//! wrappers and a fourth, for the prebuild info. With it the resolver only
//! notes what the four imports are bound to; `rt_hooks::install` then takes
//! all four import slots, or none, once the memory detours are in place.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use mudskipper_loader::{ImportResolver, Provenance, Resolution};
use mudskipper_pe::ImportSymbol;

/// The builder's exports the probe wraps, in [`ORIGINAL`]'s order.
const NAMES: [&str; 3] = [
    "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList6@@IPEBUD3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2@@@Z",
    "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@_K1W4D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE@@@Z",
    "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@PEB_K@Z",
];

/// The start of the prebuild info export's name, the fourth that host ray
/// tracing takes (its whole decorated name is not needed: larp matches it
/// the same way).
const PREBUILD_NAME: &str = "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@";

/// The indices of the four exports in [`ORIGINAL`]: [`NAMES`]' three, then
/// the prebuild info.
pub(crate) const BUILD: usize = 0;
pub(crate) const COPY: usize = 1;
pub(crate) const REHYDRATE: usize = 2;
pub(crate) const PREBUILD: usize = 3;

/// The DLL's own addresses of [`NAMES`] and of the prebuild info (0: not
/// bound).
static ORIGINAL: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// The DLL's own addresses of the four exports, by the indices above, as the
/// title's imports were bound (0 where one was not).
pub(crate) fn originals() -> [usize; 4] {
    std::array::from_fn(|i| ORIGINAL[i].load(Ordering::Relaxed))
}

/// Our wrappers of the four exports, by the indices above.
pub(crate) fn wrappers() -> [usize; 4] {
    [build as BuildFn as usize, copy as CopyFn as usize, rehydrate as RehydrateFn as usize, prebuild as PrebuildFn as usize]
}

/// Whether the probe is on (`MUD_BVH_PROBE`, see the module).
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("MUD_BVH_PROBE").as_deref().map(str::trim) {
        Ok("0") => false,
        Ok("1") => true,
        _ => std::env::var("MUD_BVH_BUILDER").is_ok_and(|v| v.trim() == "1"),
    })
}

// The D3D12 descriptions, as d3d12.h lays them out (the console's header
// has the same ones).

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Inputs {
    pub(crate) kind: u32,
    pub(crate) flags: u32,
    pub(crate) count: u32,
    pub(crate) layout: u32,
    /// Instance descriptions' GPU address (top level), or a pointer to the
    /// geometry descriptions (layout 0) or to pointers to them (layout 1).
    pub(crate) descs: u64,
}

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct BuildDesc {
    pub(crate) dest: u64,
    pub(crate) inputs: Inputs,
    pub(crate) source: u64,
    pub(crate) scratch: u64,
}

/// `D3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct BatchedDesc2 {
    pub(crate) desc: BuildDesc,
    pub(crate) postbuild_count: u32,
    pub(crate) postbuild: u64,
    pub(crate) extra_size: usize,
    pub(crate) extra: u64,
}

/// `D3D12_RAYTRACING_GEOMETRY_DESC` (triangles; AABBs share the start).
#[repr(C)]
#[derive(Clone, Copy)]
struct GeometryDesc {
    kind: u32,
    flags: u32,
    transform: u64,
    index_format: u32,
    vertex_format: u32,
    index_count: u32,
    vertex_count: u32,
    index_buffer: u64,
    vertex_start: u64,
    vertex_stride: u64,
}

const _: () = assert!(size_of::<Inputs>() == 24);
const _: () = assert!(size_of::<BuildDesc>() == 48);
const _: () = assert!(size_of::<BatchedDesc2>() == 80);
const _: () = assert!(size_of::<GeometryDesc>() == 56);

const TOP: u32 = 0;
const ALLOW_UPDATE: u32 = 0x1;
const ALLOW_COMPACTION: u32 = 0x2;
const FAST_TRACE: u32 = 0x4;
const FAST_BUILD: u32 = 0x8;
const MINIMIZE_MEMORY: u32 = 0x10;
const PERFORM_UPDATE: u32 = 0x20;
const TRIANGLES: u32 = 0;
/// `DXGI_FORMAT_UNKNOWN`: a geometry without indices.
const NO_INDICES: u32 = 0;

/// What the calls asked since the last line.
#[derive(Default, Debug, Clone, PartialEq)]
struct Counts {
    calls: u64,
    /// Bottom levels built afresh, refitted; top levels the same.
    bottom: u64,
    bottom_refits: u64,
    top: u64,
    top_refits: u64,
    /// Refits from another structure (source not the destination).
    refits_elsewhere: u64,
    geometries: u64,
    triangles: u64,
    aabbs: u64,
    instances: u64,
    /// Bottom-level triangles of refits.
    refit_triangles: u64,
    /// Builds with each flag.
    allow_update: u64,
    compaction: u64,
    fast_trace: u64,
    fast_build: u64,
    minimize: u64,
    postbuild: u64,
    /// The largest bottom level's triangles.
    largest: u64,
    /// Copies by mode (clone, compact, the rest).
    copies: [u64; 3],
    rehydrate_calls: u64,
    rehydrated: u64,
}

impl Counts {
    /// Adds one build.
    fn build(&mut self, desc: &BuildDesc, geometries: &[GeometryDesc], postbuild: u32) {
        let i = &desc.inputs;
        let refit = i.flags & PERFORM_UPDATE != 0;
        if i.kind == TOP {
            if refit {
                self.top_refits += 1;
            } else {
                self.top += 1;
            }
            self.instances += u64::from(i.count);
        } else {
            if refit {
                self.bottom_refits += 1;
            } else {
                self.bottom += 1;
            }
            self.geometries += u64::from(i.count);
            let mut triangles = 0;
            for g in geometries {
                if g.kind == TRIANGLES {
                    let n = if g.index_format == NO_INDICES { g.vertex_count } else { g.index_count };
                    triangles += u64::from(n / 3);
                } else {
                    // The AABB count is the first word after the flags.
                    self.aabbs += g.transform;
                }
            }
            self.triangles += triangles;
            if refit {
                self.refit_triangles += triangles;
            }
            self.largest = self.largest.max(triangles);
        }
        if refit && desc.source != 0 && desc.source != desc.dest {
            self.refits_elsewhere += 1;
        }
        let flag = |f: u32| u64::from(i.flags & f != 0);
        self.allow_update += flag(ALLOW_UPDATE);
        self.compaction += flag(ALLOW_COMPACTION);
        self.fast_trace += flag(FAST_TRACE);
        self.fast_build += flag(FAST_BUILD);
        self.minimize += flag(MINIMIZE_MEMORY);
        self.postbuild += u64::from(postbuild);
    }
}

struct State {
    counts: Counts,
    /// When the last line was written, and the frame then.
    since: std::time::Instant,
    frame: u64,
    /// Vertex and index formats seen (each said once).
    formats: Vec<(u32, u32)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Every so many seconds a line.
const EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// Runs `f` on the counts, and writes the line when it is time.
fn tally(f: impl FnOnce(&mut Counts, &mut Vec<(u32, u32)>)) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = state.get_or_insert_with(|| State {
        counts: Counts::default(),
        since: std::time::Instant::now(),
        frame: crate::frames_begun(),
        formats: Vec::new(),
    });
    f(&mut s.counts, &mut s.formats);
    if s.since.elapsed() < EVERY {
        return;
    }
    let frame = crate::frames_begun();
    let frames = frame.saturating_sub(s.frame).max(1) as f64;
    let c = std::mem::take(&mut s.counts);
    s.since = std::time::Instant::now();
    s.frame = frame;
    drop(state);
    let text = line(&c, frames);
    tracing::info!("{text}");
    mudskipper_gpu::overlay::recording_line(&format!("BUILDER {text}"));
}

/// The line for `c` over `frames` frames.
fn line(c: &Counts, frames: f64) -> String {
    let per = |n: u64| n as f64 / frames;
    let builds = (c.bottom + c.bottom_refits + c.top + c.top_refits).max(1) as f64;
    let share = |n: u64| 100.0 * n as f64 / builds;
    format!(
        "structure builder calls per frame (MUD_BVH_PROBE): {:.1} batches; bottom levels {:.1} built and {:.1} refitted, \
         top levels {:.1} built and {:.1} refitted ({:.1} refits from another structure); {:.1} geometries, {:.0} triangles \
         ({:.0} of them refitted, the largest level {} since the last line), {:.1} boxes, {:.0} instances; flags of the builds: \
         allow update {:.0}%, compaction {:.0}%, fast trace {:.0}%, fast build {:.0}%, least memory {:.0}%; {:.1} sizes asked; \
         copies {:.1} clones, {:.1} compactions, {:.1} other; {:.2} rehydration batches of {:.1} structures",
        per(c.calls),
        per(c.bottom),
        per(c.bottom_refits),
        per(c.top),
        per(c.top_refits),
        per(c.refits_elsewhere),
        per(c.geometries),
        per(c.triangles),
        per(c.refit_triangles),
        c.largest,
        per(c.aabbs),
        per(c.instances),
        share(c.allow_update),
        share(c.compaction),
        share(c.fast_trace),
        share(c.fast_build),
        share(c.minimize),
        per(c.postbuild),
        per(c.copies[0]),
        per(c.copies[1]),
        per(c.copies[2]),
        per(c.rehydrate_calls),
        per(c.rehydrated),
    )
}

/// The geometry descriptions of a bottom-level build's inputs.
///
/// # Safety
///
/// `i` is a description the title passes, whose pointers are valid for the
/// call.
unsafe fn geometries(i: &Inputs) -> Vec<GeometryDesc> {
    if i.kind == TOP || i.descs == 0 || i.count > 1 << 20 {
        return Vec::new();
    }
    let n = i.count as usize;
    // SAFETY: per the contract, `count` descriptions or pointers to them.
    unsafe {
        match i.layout {
            0 => std::slice::from_raw_parts(i.descs as *const GeometryDesc, n).to_vec(),
            1 => std::slice::from_raw_parts(i.descs as *const *const GeometryDesc, n)
                .iter()
                .filter(|p| !p.is_null())
                .map(|&p| *p)
                .collect(),
            _ => Vec::new(),
        }
    }
}

use crate::rt_hooks::{BuildFn, CopyFn, PrebuildFn, RehydrateFn};

/// The DLL's own function `i`, of signature `F`.
///
/// # Safety
/// `F` is the signature of export `i`, which was bound (the wrapper of an
/// import is only reached once it was).
unsafe fn dll<F: Copy>(i: usize) -> F {
    let at = ORIGINAL[i].load(Ordering::Relaxed);
    // SAFETY: by the contract, a function pointer of that signature.
    unsafe { std::mem::transmute_copy(&at) }
}

extern "system" fn build(this: usize, list: usize, count: u32, descs: *const u8) {
    if on() && !descs.is_null() && count < 1 << 20 {
        // SAFETY: the title passes `count` descriptions, valid for the call.
        let all = unsafe { std::slice::from_raw_parts(descs.cast::<BatchedDesc2>(), count as usize) };
        let mut seen = Vec::new();
        let mut each = Vec::with_capacity(all.len());
        for d in all {
            // SAFETY: as above.
            let g = unsafe { geometries(&d.desc.inputs) };
            seen.extend(g.iter().filter(|g| g.kind == TRIANGLES).map(|g| (g.vertex_format, g.index_format)));
            each.push((d.desc, g, d.postbuild_count));
        }
        tally(|c, formats| {
            c.calls += 1;
            for (desc, g, postbuild) in &each {
                c.build(desc, g, *postbuild);
            }
            for f in seen {
                if !formats.contains(&f) && formats.len() < 32 {
                    formats.push(f);
                    tracing::info!(
                        vertex_format = f.0,
                        index_format = f.1,
                        "structure builder (MUD_BVH_PROBE): a bottom level's triangles in a format not seen before (DXGI numbers)"
                    );
                }
            }
        });
    }
    // SAFETY: the DLL's export of this signature, bound before the title ran.
    let f: BuildFn = unsafe { dll(BUILD) };
    if crate::rt_hooks::active() {
        crate::rt_hooks::build(this, list, count, descs, f)
    } else {
        f(this, list, count, descs)
    }
}

extern "system" fn copy(this: usize, list: usize, dest: u64, source: u64, mode: u32) {
    if on() {
        tally(|c, _| c.copies[(mode as usize).min(2)] += 1);
    }
    // SAFETY: as in `build`.
    let f: CopyFn = unsafe { dll(COPY) };
    if crate::rt_hooks::active() {
        crate::rt_hooks::copy(this, list, dest, source, mode, f)
    } else {
        f(this, list, dest, source, mode)
    }
}

extern "system" fn rehydrate(this: usize, list: usize, count: u32, descs: *const u8, sizes: *const u64) -> i32 {
    if on() {
        tally(|c, _| {
            c.rehydrate_calls += 1;
            c.rehydrated += u64::from(count);
        });
    }
    // SAFETY: as in `build`.
    let f: RehydrateFn = unsafe { dll(REHYDRATE) };
    if crate::rt_hooks::active() {
        crate::rt_hooks::rehydrate(this, list, count, descs, sizes, f)
    } else {
        f(this, list, count, descs, sizes)
    }
}

/// The prebuild info: only host ray tracing takes it (the probe does not
/// count it).
extern "system" fn prebuild(this: usize, inputs: *const u8, stream: *const u8, info: *mut u8) {
    // SAFETY: as in `build`.
    let f: PrebuildFn = unsafe { dll(PREBUILD) };
    if crate::rt_hooks::active() {
        crate::rt_hooks::prebuild(this, inputs, stream, info, f)
    } else {
        f(this, inputs, stream, info)
    }
}

/// Which of the four exports `name` is, by the indices above.
fn export_index(name: &str) -> Option<usize> {
    NAMES.iter().position(|n| *n == name).or_else(|| name.starts_with(PREBUILD_NAME).then_some(PREBUILD))
}

/// What the title's import of export `name` of `dll`, found at `address`,
/// is bound to: our wrapper where the probe counts it, else the export
/// itself. Where the probe or host ray tracing wants it, the export's
/// address is noted; host ray tracing takes its slots later
/// (`crate::rt_hooks::install`), all four or none.
fn wrap(dll: &str, name: &str, address: usize) -> usize {
    if !dll.eq_ignore_ascii_case("XboxBvhBuilder.dll") {
        return address;
    }
    let Some(i) = export_index(name) else {
        return address;
    };
    let probe = on() && i != PREBUILD;
    if !probe && !crate::rt_hooks::on() {
        return address;
    }
    ORIGINAL[i].store(address, Ordering::Relaxed);
    if !probe {
        return address;
    }
    tracing::info!(export = name, "structure builder (MUD_BVH_PROBE): the title's calls of this export are counted");
    wrappers()[i]
}

/// Resolves through `inner`, binding the title's imports of the builder's
/// entry points to the wrappers above when the probe is on.
pub struct BuilderProbe<'a> {
    pub inner: &'a dyn ImportResolver,
}

impl ImportResolver for BuilderProbe<'_> {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        match (self.inner.resolve(dll, symbol), symbol) {
            (
                Resolution::Found {
                    address,
                    provenance: Provenance::Title,
                },
                ImportSymbol::Name { name, .. },
            ) => Resolution::Found {
                address: wrap(dll, name, address),
                provenance: Provenance::Title,
            },
            (found, _) => found,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangles(index_format: u32, index_count: u32, vertex_count: u32) -> GeometryDesc {
        GeometryDesc {
            kind: TRIANGLES,
            flags: 0,
            transform: 0,
            index_format,
            vertex_format: 6,
            index_count,
            vertex_count,
            index_buffer: 0,
            vertex_start: 0,
            vertex_stride: 12,
        }
    }

    fn desc(kind: u32, flags: u32, count: u32, dest: u64, source: u64) -> BuildDesc {
        BuildDesc {
            dest,
            inputs: Inputs { kind, flags, count, layout: 0, descs: 0 },
            source,
            scratch: 0,
        }
    }

    #[test]
    fn builds_are_counted_by_level_and_kind() {
        let mut c = Counts::default();
        // A bottom level of two geometries, one indexed (R16), one not.
        let g = [triangles(57, 300, 50), triangles(NO_INDICES, 0, 30)];
        c.build(&desc(1, ALLOW_UPDATE | FAST_TRACE, 2, 0x100, 0), &g, 1);
        // Its refit in place, and one from another structure.
        c.build(&desc(1, ALLOW_UPDATE | PERFORM_UPDATE, 2, 0x100, 0x100), &g, 0);
        c.build(&desc(1, PERFORM_UPDATE | FAST_BUILD, 1, 0x200, 0x300), &g[..1], 0);
        // A top level of 40 instances.
        c.build(&desc(TOP, FAST_BUILD, 40, 0x400, 0), &[], 0);
        assert_eq!((c.bottom, c.bottom_refits, c.top, c.top_refits), (1, 2, 1, 0));
        assert_eq!(c.refits_elsewhere, 1);
        assert_eq!(c.geometries, 5);
        assert_eq!(c.triangles, 110 + 110 + 100);
        assert_eq!(c.refit_triangles, 210);
        assert_eq!(c.instances, 40);
        assert_eq!(c.largest, 110);
        assert_eq!((c.allow_update, c.fast_trace, c.fast_build, c.postbuild), (2, 1, 2, 1));
        let text = line(&c, 2.0);
        assert!(text.contains("bottom levels 0.5 built and 1.0 refitted"), "{text}");
        assert!(text.contains("20 instances"), "{text}");
    }

    #[test]
    fn geometry_descriptions_are_read_in_both_layouts() {
        let g = [triangles(57, 3, 3), triangles(57, 6, 6)];
        let mut i = Inputs { kind: 1, flags: 0, count: 2, layout: 0, descs: g.as_ptr() as u64 };
        // SAFETY: pointers to live descriptions.
        assert_eq!(unsafe { geometries(&i) }.len(), 2);
        let pointers = [&g[1] as *const GeometryDesc, std::ptr::null()];
        i.layout = 1;
        i.descs = pointers.as_ptr() as u64;
        // SAFETY: as above; the null one is skipped.
        let read = unsafe { geometries(&i) };
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].index_count, 6);
        // A top level's are instance descriptions on the card: not read.
        i.kind = TOP;
        // SAFETY: not read.
        assert!(unsafe { geometries(&i) }.is_empty());
    }

    #[test]
    fn only_the_builders_entry_points_are_wrapped() {
        // (The probe is off in tests unless asked: nothing is wrapped.)
        if !on() {
            assert_eq!(wrap("XboxBvhBuilder.dll", NAMES[0], 0x1234), 0x1234);
        }
        assert_eq!(wrap("Other.dll", NAMES[0], 0x1234), 0x1234);
        assert_eq!(wrap("XboxBvhBuilder.dll", "?Other@@", 0x1234), 0x1234);
    }

    #[test]
    fn the_four_exports_are_told_apart() {
        assert_eq!(export_index(NAMES[0]), Some(BUILD));
        assert_eq!(export_index(NAMES[1]), Some(COPY));
        assert_eq!(export_index(NAMES[2]), Some(REHYDRATE));
        let prebuild = format!("{PREBUILD_NAME}QEAAXPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS@@@Z");
        assert_eq!(export_index(&prebuild), Some(PREBUILD));
        assert_eq!(export_index("?Set64BitMortonCodes@XboxBvhBuilder@@QEAAX_N@Z"), None);
        // Without the probe and host ray tracing (as in tests), the prebuild
        // is bound to the DLL itself and nothing is noted.
        if !on() && !crate::rt_hooks::on() {
            assert_eq!(wrap("XboxBvhBuilder.dll", &prebuild, 0x5678), 0x5678);
            assert_eq!(originals()[PREBUILD], 0);
        }
    }
}
