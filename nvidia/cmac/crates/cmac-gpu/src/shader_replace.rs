//! Our own compiled shaders in place of the translator's output, chosen by
//! the title program's hash (the binding contract: `shaders/replace/README.md`).
//!
//! The folder ([`folder`]) is `CMAC_SHADER_REPLACE=<folder>` when that is
//! set, else the first that exists of `shader-replace` in the executable's
//! folder (a distribution's layout), then the build tree's
//! `target\shader-replace`, where the build compiles the replacements
//! ([`candidates`] lists them). The folder taken is logged, with any other set
//! that exists beside it, so a package's older shaders shadowing a local build
//! are visible instead of inferred (#2918).
//! `cmac run` and `translate` stop at their start, with the folders
//! they looked for, when none is found or it cannot be read ([`open`]):
//! the programs the layer runs are those with their replacements.
//!
//! The folder holds `<hash>.<stage>.dxil`: the 16 hex digits the layer
//! prints for a program, and `vertex`, `pixel`, `compute` or `mesh`. Only
//! the code is replaced: the translation still runs (or comes from the
//! shader cache, which therefore never holds a replacement) and its
//! [`HostShader`] is kept, its `dxil` swapped for the file's bytes. So a
//! replacement binds a subset of what the translation binds; that is
//! checked against the container's `PSV0` at the program's first use.
//!
//! The folder is read once per process, at [`open`]; every file is checked
//! then and a file that is not a usable container is refused with one
//! line. A refused file, or a replacement whose bindings the host does not
//! declare, leaves the translation in place, as does one whose program uses
//! native 16-bit types (`float16_t`, `SFI0`) on a host device without native
//! 16-bit shader operations ([`device_refusal`]).
//!
//! Beside a container, `<hash>.<stage>.views` declares the structure views
//! the replacement traces with ray queries ([`View`]): what the translation
//! of a program in `sites::TABLE` declares when its walk is substituted, for
//! a program whose walk is not. [`apply`] adds them to the translation's
//! interface. A view declared with `positions` also has its top level's
//! instance array and the pool of the triangles' positions (`crate::rt`) and
//! the counters (`u252`) bound, for the replacement's position reads. A
//! `heap` line says the replacement also traces structures it picks from the
//! view heap by index, which the layer shows in their slots (`crate::rt`
//! "heap slots").
//!
//! A program that does not translate has no interface to take. Its
//! replacement comes with `<hash>.<stage>.interface` ([`Interface`]): the
//! interface is made from the console's layout and that file
//! ([`without_translation`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use cmac_shader::emit::sites::{RTAS_VIEWS, SLOT_RT_COUNTS, SLOT_RTAS, USER_RTAS, is_rtas_slot};
use cmac_shader::emit::{
    HostShader, ROOT_CBV_SPACE, SAMPLER_SPACE, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, StaticSampler, USER_DATA_SPACE,
    USER_GROUP_BASE, UserData,
};
use cmac_shader::{Container, DxilProgram, FourCC, HwStage, NativeProgram, ResourceType, RootType, ShaderKind};

/// The stages a replacement can be for, as the layer names them.
const STAGES: [(&str, ShaderKind); 4] = [
    ("vertex", ShaderKind::Vertex),
    ("pixel", ShaderKind::Pixel),
    ("compute", ShaderKind::Compute),
    ("mesh", ShaderKind::Mesh),
];

/// The layer's name of a translated program's stage.
pub fn stage_name(stage: HwStage) -> Option<&'static str> {
    match stage {
        HwStage::Vs => Some("vertex"),
        HwStage::Ps => Some("pixel"),
        HwStage::Cs => Some("compute"),
        HwStage::Ms => Some("mesh"),
        _ => None,
    }
}

/// A resource bound by register, as `PSV0` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Binding {
    /// PSV resource type: 1 sampler, 2 CBV, 3 to 5 SRV (typed, raw,
    /// structured), 6 to 9 UAV (the same, and structured with a counter).
    kind: u32,
    space: u32,
    lower: u32,
    upper: u32,
    /// Whether the resource is a `RaytracingAccelerationStructure` (DXIL
    /// resource kind 16, in the records of `PSV0` version 1 and later; a raw
    /// SRV by its type).
    structure: bool,
}

/// DXIL's resource kind of a `RaytracingAccelerationStructure`.
const KIND_STRUCTURE: u32 = 16;

/// A structure view a replacement declares: the host top level bound at
/// `t<SLOT_RTAS + k> space1` is the one the title's view names that begins
/// at dword `dword` of the descriptor table at root parameter `slot`, as the
/// translation of a substituted walk declares it (`emit::sites`: root SRV
/// `SLOT_RTAS + k` and a user-data dword of kind `USER_RTAS + k` naming the
/// table and dword, which the shader does not read).
///
/// With `positions` (the word after the dword): also the root UAVs
/// `u<SLOT_INSTANCES + k> space1`, the instance array of that top level,
/// `u<SLOT_POOL> space1`, the pool of the bottom levels' copies of their
/// triangles' positions, and `u<SLOT_RT_COUNTS> space1`, the counters the
/// replacement adds to (`crate::rt::POSITION_COUNTS_AT`), all read only but
/// the counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    k: u8,
    slot: u8,
    dword: u32,
    positions: bool,
}

impl std::fmt::Display for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (class, what) = match self.kind {
            4 if self.structure => ('t', "ray-tracing structure"),
            1 => ('s', "sampler"),
            2 => ('b', "constant buffer"),
            3 => ('t', "typed SRV"),
            4 => ('t', "raw SRV"),
            5 => ('t', "structured SRV"),
            6 => ('u', "typed UAV"),
            7 => ('u', "raw UAV"),
            8 => ('u', "structured UAV"),
            9 => ('u', "structured UAV with a counter"),
            _ => ('?', "resource of unknown type"),
        };
        write!(f, "{what} {class}{}", self.lower)?;
        if self.upper != self.lower {
            write!(f, "..{}", self.upper)?;
        }
        write!(f, " space{}", self.space)
    }
}

/// A compact key for the replacement filename's 16 hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ReplacementHash(u64);

impl ReplacementHash {
    fn parse(hash: &str) -> Option<Self> {
        if hash.len() != 16 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        u64::from_str_radix(hash, 16).ok().map(Self)
    }
}

/// A usable file of the folder.
struct File {
    path: PathBuf,
    /// The container, its digest set if the file's did not match.
    bytes: Vec<u8>,
    /// Whether the file's digest was wrong (zero: compiled without
    /// validation) and was set.
    digest_set: bool,
    bindings: Vec<Binding>,
    /// Its program uses native 16-bit types ([`uses_native_16bit`]).
    native_16bit: bool,
    /// The structure views its `.views` file declares (none without one).
    views: Vec<View>,
    /// Its `.views` file has a `heap` line: it picks structures from the view heap.
    heap: bool,
    /// Its `.interface` file, for a program that does not translate.
    interface: Option<Interface>,
    /// Same program and interface compiled for the 2M-slot descriptor heap.
    wide: Option<Box<File>>,
    /// 2026-12-15: optional GI build for this exact heap size. The ordinary
    /// replacement remains available if either side of the layout differs.
    gi: Option<Box<File>>,
    /// Sidecar `-Od` build for drivers whose compiler OOMs on the `-O3` binary.
    od: Option<Box<File>>,
    /// One of the shadow atlas' seven ([`ATLAS`]): its build in the layer's layout of the atlas
    /// byte (`shadow-atlas-packed/`), with that build's own `wide` (2026-12-10).
    atlas: Option<Box<File>>,
    /// The cascade shadow program's ([`TILES`]) build with its tile list as an unsigned view
    /// (`tile-list-uint/`), with that build's own `wide` and `od` (2026-12-10).
    tiles: Option<Box<File>>,
    /// Same program compiled with its diagnostic counters (`CMAC_RT_COUNTS`,
    /// `rt-counts/`): read, and used in its place, by a diagnostics build only.
    counted: Option<Box<File>>,
    /// 2026-12-18. Its promoted form (`promoted/`, [`PromotedForm`]): read only with
    /// `CMAC_PROMOTE_REPLACED`. The same for both heap sizes (it reads no view by its slot).
    promoted: Option<std::sync::Arc<PromotedForm>>,
    /// 2026-12-22. One of [`KEPT_ON_NVIDIA`]: its build that reads its user-data row at the row
    /// plus the host's zero (`user-zero/`, [`ZERO_DIR`]), with that build's own `wide`.
    zero: Option<Box<File>>,
    /// 2026-12-22. One of [`WIDE_TILES`]: its build with the wider tile word (`wide-tiles/`), with
    /// that build's own `wide`, `od` and `tiles`.
    wide_tiles: Option<Box<File>>,
    /// 2026-12-22. One of [`TRIANGLES`]: its build that asks the driver for a hit's triangle
    /// (`native-triangles/`), for this exact heap size.
    native: Option<Box<File>>,
}

/// 2026-12-22. The replacements that read the positions of a hit's triangle, each with a build that
/// asks the NVIDIA driver for them in place of our copy (`crate::rt::native`; `apps/cmac/build.rs`
/// makes it from the same source). All six run it or none.
const TRIANGLES: [&str; 6] = [
    "08e50a381bf0a55d",
    "0fa0a1fcb90a8d21",
    "381ef16494cc782d",
    "41d9434155880e8a",
    "6d7fe7745ab9c6d8",
    "8e5d070d8d4793ea",
];

/// The folder of those builds, and in it the program of their self test.
const TRIANGLES_DIR: &str = "native-triangles";
const TRIANGLES_PROBE: &str = "0000000000000098.compute.dxil";
static PROBE: OnceLock<Vec<u8>> = OnceLock::new();

/// Whether compute program `hash` is one of [`TRIANGLES`].
pub(crate) fn reads_triangles(hash: &str) -> bool {
    TRIANGLES.contains(&hash)
}

/// The native build of `base`, if it takes the place of it as it is: the same resources, with the
/// extension's slot in place of the pool and the instance arrays.
fn native_of(base: &File) -> Option<&[u8]> {
    let native = base.native.as_deref()?;
    let copies = |b: &Binding| {
        b.kind == 7 && b.space == ROOT_CBV_SPACE && u8::try_from(b.lower).is_ok_and(crate::rt::is_positions_slot)
    };
    let slot = |b: &Binding| {
        matches!(b.kind, 8 | 9)
            && (b.space, b.lower, b.upper) == (crate::rt::native::SPACE, crate::rt::native::REGISTER, crate::rt::native::REGISTER)
    };
    let rest = |file: &File, own: &dyn Fn(&Binding) -> bool| {
        let mut rest: Vec<_> = file
            .bindings
            .iter()
            .filter(|b| !own(b))
            .map(|b| (b.kind, b.space, b.lower, b.upper, b.structure))
            .collect();
        rest.sort_unstable();
        rest
    };
    (reads_positions(base)
        && native.bindings.iter().filter(|b| slot(b)).count() == 1
        && rest(base, &copies) == rest(native, &slot)
        && !base.digest_set
        && !native.digest_set
        && native.native_16bit == base.native_16bit)
        .then_some(native.bytes.as_slice())
}

/// The native build of [`TRIANGLES`] program `hash`, where the code it takes the place of is
/// `current`.
pub(crate) fn native_triangles_form(hash: &str, current: &[u8]) -> Option<&'static [u8]> {
    let base = file(hash, "compute")?;
    (base.bytes == current).then(|| native_of(base)).flatten()
}

/// The self test's program, where every one of the six has its native build for this run's heap; why
/// not otherwise.
pub(crate) fn native_triangles_probe() -> Result<&'static [u8], String> {
    if !FOLDER.get().is_some_and(Result::is_ok) {
        return Err("the shader replacements are not read".into());
    }
    for hash in TRIANGLES {
        if file(hash, "compute").and_then(native_of).is_none() {
            return Err(format!("the replacement {hash} is not used, or has no matching build in {TRIANGLES_DIR}"));
        }
    }
    PROBE.get().map(Vec::as_slice).ok_or_else(|| format!("no self test program in {TRIANGLES_DIR}"))
}

/// Reads the native builds beside `file` and its own `wide`.
fn attach_native(dir: &Path, hash: &str, stage: &str, file: &mut File, refused: &mut u64) {
    if !crate::rt::native::asked() || stage != "compute" || !reads_triangles(hash) {
        return;
    }
    let dir = dir.join(TRIANGLES_DIR);
    let name = file.path.file_name().expect("loaded from the folder").to_owned();
    file.native = load_variant(&dir.join(&name), file, "native triangles", refused).map(Box::new);
    if let Some(wide) = file.wide.as_deref_mut() {
        wide.native = load_variant(&dir.join("heap-2097152").join(&name), wide, "native triangles wide", refused).map(Box::new);
    }
    if PROBE.get().is_none()
        && let Ok((_, probe)) = load(&dir.join(TRIANGLES_PROBE))
    {
        let _ = PROBE.set(probe.bytes);
    }
}

// 2026-12-15: the two GI replacements have spare b0 lanes. The v0.7.5
// vodka/Whiskey sidecars identify the same inputs. Here we retain CMAC's
// heap, resource readiness, null handling and raw shifts on both paths.
const GI_DIR: &str = "gi-slots-v1";
// 2026-12-15: keep probe and temporal v1 available as the control. Only
// the second set contains the translucent program. Use the same selection
// for the cache identity, file scan and actual shader load.
const GI_V2_DIR: &str = "gi-slots-v2";

fn gi_dirs() -> [&'static str; 2] {
    if crate::rev8::compute() {
        [GI_V2_DIR, "gi-slots-v2/heap-2097152"]
    } else {
        [GI_DIR, "gi-slots-v1/heap-2097152"]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gi {
    Probe,
    Temporal,
    Translucent,
}

impl Gi {
    fn program(hash: &str, stage: &str) -> Option<Self> {
        match (hash, stage) {
            ("2dc364df5d3278b8", "compute") => Some(Self::Probe),
            ("34fb51b8a0312e82", "compute") => Some(Self::Temporal),
            ("940c2635dc1312f4", "compute") => Some(Self::Translucent),
            _ => None,
        }
    }

    // 2026-12-15: never look for the extra probe pass in a v1 installation.
    fn enabled(hash: &str, stage: &str) -> Option<Self> {
        Self::program(hash, stage).filter(|&p| p != Self::Translucent || crate::rev8::compute())
    }

    /// 2026-12-15: reject every layout except the exact two tables and,
    /// for the one-dimensional dispatch, the group-base constant. This
    /// leaves words 0..=3 and 7 free without increasing root cost.
    fn compatible(self, data: &[UserData]) -> bool {
        let expected = if self == Self::Temporal { 2 } else { 3 };
        data.len() == expected
            && [0, 1].into_iter().all(|slot| {
                data.iter().any(|u| {
                    u.root == RootType::Table && u.slot == slot && u.index == 4 + u32::from(slot) && u.dword == 0
                })
            })
            && (self == Self::Temporal
                || data.iter().any(|u| u.index == 6 && u.root == RootType::Other(USER_GROUP_BASE)))
    }

    /// 2026-12-15: verify the pair independently of the active device.
    /// The installed-file check below exercises the same digest, bytecode,
    /// register and user-data guards used when creating the live pipeline.
    fn checked<'a>(
        self,
        base: &'a File,
        current: &[u8],
        data: &[UserData],
        srvs: &[u8],
    ) -> Option<&'a [u8]> {
        let candidate = base.gi.as_deref()?;
        (self.compatible(data)
            && srvs.contains(&SLOT_TABLES)
            && base.views.is_empty()
            && base.interface.is_none()
            && !base.digest_set
            && base.bytes == current
            && !candidate.digest_set
            && candidate.native_16bit == base.native_16bit
            && candidate.bindings == base.bindings
            && candidate.bytes != base.bytes)
            .then_some(candidate.bytes.as_slice())
    }
}

// 2026-12-15: a translator change that consumes the slot words must use
// the ordinary replacement, including an unexpected split dispatch layout.
#[test]
fn gi_slots_require_compatible_pass_and_root_layout() {
    let table = |slot: u8| UserData { slot, index: 4 + u32::from(slot), root: RootType::Table, dword: 0 };
    let mut data = [
        table(0),
        table(1),
        UserData { slot: 0, index: 6, root: RootType::Other(USER_GROUP_BASE), dword: 0 },
    ];
    assert_eq!(Gi::program("2dc364df5d3278b8", "compute"), Some(Gi::Probe));
    assert_eq!(Gi::program("34fb51b8a0312e82", "compute"), Some(Gi::Temporal));
    assert_eq!(Gi::program("34fb51b8a0312e82", "pixel"), None);
    assert_eq!(Gi::program("940c2635dc1312f4", "compute"), Some(Gi::Translucent));
    assert_eq!(Gi::program("940c2635dc1312f4", "pixel"), None);
    assert!(Gi::Translucent.compatible(&data));
    assert!(!Gi::Translucent.compatible(&data[..2]));
    assert!(Gi::Probe.compatible(&data));
    assert!(Gi::Temporal.compatible(&data[..2]));
    assert!(!Gi::Temporal.compatible(&data));
    assert!(!Gi::Probe.compatible(&data[..2]));
    data[2].index = 7;
    assert!(!Gi::Probe.compatible(&data));
    data[0].index = 3;
    assert!(!Gi::Temporal.compatible(&data[..2]));
    data[0] = table(1);
    assert!(!Gi::Temporal.compatible(&data[..2]));
}

// 2026-12-15: exercise DXC's real output in both heap layouts, without a
// live device, environment mutation, or changing the process-wide folder.
#[test]
#[ignore = "requires the app build's compiled GI replacements"]
fn gi_slots_installed_pairs_pass_the_runtime_guard() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let layout = [
        UserData { slot: 0, index: 4, root: RootType::Table, dword: 0 },
        UserData { slot: 1, index: 5, root: RootType::Table, dword: 0 },
        UserData { slot: 0, index: 6, root: RootType::Other(USER_GROUP_BASE), dword: 0 },
    ];
    let srvs = [SLOT_TABLES, SLOT_SHIFTS];
    let mut identities = std::collections::HashSet::new();
    // 2026-12-15: every new binary must remain distinct from both the
    // previous experiment and the ordinary program in the same layout.
    for (folder, hash, count) in [
        (GI_DIR, "2dc364df5d3278b8", 3),
        (GI_DIR, "34fb51b8a0312e82", 2),
        (GI_V2_DIR, "2dc364df5d3278b8", 3),
        (GI_V2_DIR, "34fb51b8a0312e82", 2),
        (GI_V2_DIR, "940c2635dc1312f4", 3),
    ] {
        let pass = Gi::program(hash, "compute").unwrap();
        let data = &layout[..count];
        for heap in ["", "heap-2097152"] {
            let name = format!("{hash}.compute.dxil");
            let (_, mut base) = load(&dir.join(heap).join(&name)).unwrap();
            let mut refused = 0;
            base.gi = load_variant(&dir.join(folder).join(heap).join(&name), &base, "GI", &mut refused).map(Box::new);
            assert_eq!(refused, 0);
            let fast = pass.checked(&base, &base.bytes, data, &srvs).expect("GI pair refused");
            if folder == GI_DIR || pass == Gi::Translucent {
                assert!(identities.insert(blake3::hash(&base.bytes)));
            }
            assert!(identities.insert(blake3::hash(fast)));
            assert!(pass.checked(&base, fast, data, &srvs).is_none());
            assert!(pass.checked(&base, &base.bytes, data, &[SLOT_SHIFTS]).is_none());
            base.gi.as_mut().unwrap().digest_set = true;
            assert!(pass.checked(&base, &base.bytes, data, &srvs).is_none());
            let candidate = base.gi.as_mut().unwrap();
            candidate.digest_set = false;
            candidate.bindings.clear();
            assert!(pass.checked(&base, &base.bytes, data, &srvs).is_none());
            base.gi = None;
            assert!(pass.checked(&base, &base.bytes, data, &srvs).is_none());
        }
    }
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, by way of larpcity/larp's "bind the
/// cascade tile list as R32_UINT" (owsware), 2026-12-10: the cascade shadow program, whose
/// replacement reads and marks the tile list (its table 0 +0x780). The view there is R32_UINT
/// (packed coordinates and flags; the shadow classifiers' translations take it as unsigned,
/// `cmac-shader` `by_hash` `uint_buffer`), and the replacement's float handle on it is of another
/// class than the view's format, which D3D12 leaves undefined. The build compiles the program a
/// second time with `CMAC_TILE_LIST_UINT` into `tile-list-uint/` (`apps/cmac/build.rs`): an
/// unsigned handle, the tile's mark as one atomic OR. The layer takes that build unless
/// `CMAC_TILE_LIST_UINT` is `0` or `off` (vodka has no other build), or the folder has none.
const TILES: &str = "191ecaed66eea3b1";

/// The folder that holds [`TILES`]' builds with the unsigned tile list.
const TILES_DIR: &str = "tile-list-uint";

/// Whether [`TILES`]' build with the unsigned tile list is taken: `CMAC_TILE_LIST_UINT`, on
/// unless `0`/`off`/`none` (read once).
fn tiles_uint() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("CMAC_TILE_LIST_UINT").is_ok_and(|v| off_value(&v));
        tracing::info!(
            unsigned = on,
            "shader replacements: the cascade shadows' tile list handle (CMAC_TILE_LIST_UINT=0 for the float one)"
        );
        on
    })
}

/// `file`, or its build with the unsigned tile list where the run takes that and the file has
/// one ([`TILES`], 2026-12-10).
fn tiles_variant(file: &File) -> &File {
    match file.tiles.as_deref() {
        Some(tiles) if tiles_uint() => tiles,
        _ => file,
    }
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) efcd2ae, its port of larpcity/larp #3096 by
/// eipastel (issue #2806), 2026-12-10: the seven replacements that write or read the ray-traced
/// local shadows' mask atlas (`rt_local_shadows` medium and above). The console's layout of an
/// atlas byte, `class << 6 | round(63 sqrt(v))`, is read by the tiled lighting as a plain
/// visibility, which lights a fully shadowed pixel at 75% and leaves the shadow in square blocks;
/// the layer's layout, `round(63 sqrt(v)) << 2 | class`, reads right. The build compiles each of
/// the seven for both (`apps/cmac/build.rs` `SHADOW_ATLAS`): the layer's into
/// `shadow-atlas-packed/`. The layer takes that build of all seven, with the rules of the two
/// translated writers (`cmac-shader` `by_hash/code.rs`), unless `CMAC_SHADOW_ATLAS` is `0`, `off`
/// or `console`, or the folder lacks one of them ([`settle_atlas`]): never some of each.
const ATLAS: [&str; 7] = [
    "002e93a6cc2aa355",
    "07c93bfb77fecebb",
    "0e64f14fae060d04",
    "96ccb14ef981fd85",
    "b1eb5db361c10621",
    "c07823591d4c66c0",
    "dbdbf36298727135",
];

/// The folder that holds the [`ATLAS`] shaders' builds in the layer's layout.
const ATLAS_DIR: &str = "shadow-atlas-packed";

/// 2026-12-16. Only the five local trace programs use the new raw loads.
/// Their packed byte layout still has to pass the all-seven atlas check.
const LOCAL_TRACES: [&str; 5] = [
    "002e93a6cc2aa355", "07c93bfb77fecebb", "0e64f14fae060d04",
    "96ccb14ef981fd85", "dbdbf36298727135",
];

/// 2026-12-16. Require both heap variants and the original packed
/// registers. A missing, changed or malformed build leaves both controls.
fn checked_traces(dir: &Path, base: &File, refused: &mut u64) -> Option<File> {
    let name = base.path.file_name()?;
    let dir = dir.join("rev9-shadows");
    let pair = |control: &File, path: &Path, count: &mut u64| {
        let v = load_variant(path, control, "rev9 shadow", count)?;
        (!control.digest_set && !v.digest_set && v.bytes != control.bytes
            && v.native_16bit == control.native_16bit && v.bindings == control.bindings).then_some(v)
    };
    let mut small = pair(base, &dir.join(name), refused)?;
    let wide = pair(base.wide.as_deref()?, &dir.join("heap-2097152").join(name), refused)?;
    small.wide = Some(Box::new(wide));
    Some(small)
}

/// 2026-12-16. Validate all ten DXC outputs and the missing-pair fallback.
#[test]
#[ignore = "requires compiled shadow variants"]
fn rev9_installed_shadows_keep_the_packed_registers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    for id in LOCAL_TRACES {
        assert!(ATLAS.contains(&id));
        let path = root.join(ATLAS_DIR);
        let name = format!("{id}.compute.dxil");
        let mut base = load(&path.join(&name)).unwrap().1;
        let mut refused = 0;
        assert!(checked_traces(&root, &base, &mut refused).is_none());
        base.wide = Some(Box::new(load(&path.join("heap-2097152").join(&name)).unwrap().1));
        assert!(checked_traces(&root, &base, &mut refused).is_some(), "{id}");
        base.digest_set = true;
        assert!(checked_traces(&root, &base, &mut refused).is_none());
        assert_eq!(refused, 0);
    }
}

/// Whether the folder read has the layer's-layout build of every [`ATLAS`] shader, for each heap
/// size the shader's own build has (2026-12-10).
fn atlas_complete(files: &HashMap<(ReplacementHash, &'static str), File>) -> bool {
    ATLAS.iter().all(|hash| {
        let key = (ReplacementHash::parse(hash).expect("16 hex digits"), "compute");
        files.get(&key).is_some_and(|file| {
            file.atlas.as_deref().is_some_and(|atlas| file.wide.is_none() || atlas.wide.is_some())
        })
    })
}

/// Settles the shadow atlas' layout for the run, once the folder is read and before any program
/// is translated: the layer's (`cmac_shader::emit::shadow_atlas_packed`, asked by
/// `CMAC_SHADOW_ATLAS`) only where the folder has that build of all seven [`ATLAS`] shaders; else
/// the console's for the replacements and the translated writers alike (a set of replacements
/// from before the change, or `CMAC_SHADER_REPLACE=0`, where the seven run as their
/// translations, which keep the console's layout) (2026-12-10).
fn settle_atlas(files: &HashMap<(ReplacementHash, &'static str), File>) {
    let asked = cmac_shader::emit::shadow_atlas_packed();
    let complete = atlas_complete(files);
    if asked && !complete {
        cmac_shader::emit::set_shadow_atlas_packed(false);
        tracing::warn!(
            "shader replacements: no {ATLAS_DIR} build of all seven shadow-atlas shaders in the folder; the ray-traced \
             local shadows keep the console's atlas layout (square blocks at rt_local_shadows medium and above)"
        );
    } else {
        tracing::info!(
            layout = if asked { "the layer's (CMAC_SHADOW_ATLAS=console for the console's)" } else { "the console's (CMAC_SHADOW_ATLAS=console)" },
            "shader replacements: the ray-traced local shadows' atlas layout"
        );
    }
}

/// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), d43fc84, "Ported from
/// @challi1337's #3916, adapted from fablinoo/kelvaroq (GPL-3.0-or-later)": the replacements that
/// write (`b8f3f7979d6bbc50`) or read the lighting tiles' packed word. The title gives a tile's column
/// eight bits, so from pixel 4,096 on the sun goes missing. The build compiles each of them a second time
/// with nine (`apps/cmac/build.rs` `WIDE_TILES`); the layer takes those of all sixteen, with the rules
/// of the 34 translated programs that share the buffer (`by_hash/wide_tile_rules.rs` of both
/// translators), or none of either ([`settle_wide_tiles`]): never some of each.
const WIDE_TILES: [&str; 16] = [
    "1250dc0656b3c091",
    "17829ac71aab4e8d",
    "191ecaed66eea3b1",
    "221925bf9ed4e06e",
    "22f3f0f74693bff9",
    "534b3645dd344ab2",
    "693d1d787d4a22eb",
    "7ec122fc9eedf367",
    "813783478ebb80e6",
    "a1b20bc47e3c9597",
    "a41f0b553a07e79d",
    "afeea48bbb9913ad",
    "b8f3f7979d6bbc50",
    "e8c962358d862e3f",
    "fb515ca95d694c18",
    "ffd9788ba9fec033",
];

/// The folder that holds the [`WIDE_TILES`] shaders' builds with the wider word.
const WIDE_TILES_DIR: &str = "wide-tiles";

/// What `CMAC_SHADER_TRANSLATOR` says for LARP More Better v0.8.1's translator.
const LMB_TRANSLATOR: &str = "lmb081";

/// Whether the wider tile word is asked for (`CMAC_WIDE_TILES`, on unless `0`/`off`/`none`) and can
/// be had: not in a run whose programs LMB's translator makes ([`wide_tiles_wanted`]).
fn wide_tiles_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = |name| std::env::var(name).ok();
        // (2026-12-23, one engine for both makers: never beside the AMD builds, `take_amd_inlined`,
        // which hold the title's own tile word. Three of the sixteen are among them, and a run has
        // the wider word in all or in none.)
        !amd_inlined() && wide_tiles_wanted(value("CMAC_WIDE_TILES").as_deref(), value("CMAC_SHADER_TRANSLATOR").as_deref())
    })
}

/// [`wide_tiles_asked`] for the values of the two switches. LMB's translator always gives the column a
/// ninth bit of its own, bit 30, and leaves the row where the title has it: with the sixteen shaders
/// in this layout beside its 18 programs, every tile would be read wrong in every picture.
fn wide_tiles_wanted(switch: Option<&str>, translator: Option<&str>) -> bool {
    !switch.is_some_and(off_value) && !translator.is_some_and(|name| name.trim() == LMB_TRANSLATOR)
}

/// Whether `tiles`, a [`WIDE_TILES`] build, has every form that `own`, the program's own build, has:
/// the other heap's, the `-Od` one and the one with the unsigned tile list, each with its own.
fn as_many_forms(own: &File, tiles: &File) -> bool {
    let one = |own: &Option<Box<File>>, tiles: &Option<Box<File>>| match (own, tiles) {
        (None, _) => true,
        (Some(own), Some(tiles)) => as_many_forms(own, tiles),
        (Some(_), None) => false,
    };
    one(&own.wide, &tiles.wide) && one(&own.od, &tiles.od) && one(&own.tiles, &tiles.tiles)
}

/// Whether the folder read has the wider build of every [`WIDE_TILES`] shader, in every form.
fn wide_tiles_complete(files: &HashMap<(ReplacementHash, &'static str), File>) -> bool {
    WIDE_TILES.iter().all(|hash| {
        let key = (ReplacementHash::parse(hash).expect("16 hex digits"), "compute");
        files.get(&key).is_some_and(|file| file.wide_tiles.as_deref().is_some_and(|tiles| as_many_forms(file, tiles)))
    })
}

/// Settles the lighting tiles' word for the run, once the folder is read and before any program is
/// translated ([`WIDE_TILES`]). Without the folder the sixteen run as translated, in the title's
/// word, and so do all others.
fn settle_wide_tiles(files: Option<&HashMap<(ReplacementHash, &'static str), File>>) {
    let (asked, complete) = (wide_tiles_asked(), files.is_some_and(wide_tiles_complete));
    let on = asked && complete;
    cmac_shader::emit::set_wide_tiles(on);
    larp_shader::emit::set_wide_tiles(on);
    if asked && !complete && files.is_some() {
        tracing::warn!(
            "shader replacements: no {WIDE_TILES_DIR} build of all sixteen lighting-tile shaders in the folder; a \
             picture wider than 4096 pixels loses the sun past that column"
        );
    }
    tracing::info!(on, "shader replacements: lighting tiles past pixel 4096 (CMAC_WIDE_TILES=0 for the title's word)");
}

/// `file`, or its build with the wider tile word where the run uses that ([`settle_wide_tiles`]).
fn wide_tiles_variant(file: &File) -> &File {
    match file.wide_tiles.as_deref() {
        Some(tiles) if cmac_shader::emit::wide_tiles() => tiles,
        _ => file,
    }
}

/// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), 599d6c4: whether each half of
/// a console wave runs the body of three shadow mask programs for itself (`cmac-shader` and
/// `larp-shader`, `by_hash/local_wave_body.rs`), on unless `CMAC_LOCAL_WAVE_BODY` is `0`. Said to
/// both translators before any program is translated; the three have a key of their own for it.
fn settle_local_wave_body() {
    let on = !std::env::var("CMAC_LOCAL_WAVE_BODY").is_ok_and(|v| off_value(&v));
    cmac_shader::emit::set_local_wave_body(on);
    larp_shader::emit::set_local_wave_body(on);
    tracing::info!(on, "translation: the shadow masks' body in half waves (CMAC_LOCAL_WAVE_BODY=0 for whole ones)");
}

/// `file`, or its build in the layer's layout of the shadow atlas where the run uses that
/// ([`settle_atlas`]) and the file has one (2026-12-10).
fn atlas_variant(file: &File) -> &File {
    match file.atlas.as_deref() {
        Some(atlas) if cmac_shader::emit::shadow_atlas_packed() => atlas,
        _ => file,
    }
}

/// The usable files of the folder, or why the folder was not read.
static FOLDER: OnceLock<Result<HashMap<(ReplacementHash, &'static str), File>, String>> =
    OnceLock::new();

/// Programs replaced; files refused (when the folder was read, or at a
/// program's first use); files whose program does not translate.
static REPLACED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static UNTRANSLATED: AtomicU64 = AtomicU64::new(0);
/// Programs replaced without a translation (an interface from the layout and the file).
static WITHOUT: AtomicU64 = AtomicU64::new(0);

/// What the folder [`open`] read holds, taken just before [`read`]: its path
/// and every file of it and of its variant folders, by name and bytes
/// ([`folder_identity`]).
static READ_IDENTITY: OnceLock<[u8; 32]> = OnceLock::new();

/// What identifies the replacements this run uses, for the pipelines' warm
/// manifest (`pipeline::manifest`): whether they are switched off, whether
/// and why the folder was not read, and what it holds ([`READ_IDENTITY`]).
pub(crate) fn identity() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&[u8::from(switched_off())]);
    // The shadow atlas' layout picks other code for seven programs (2026-12-10, [`ATLAS`]): only
    // once the folder is read, which settles it (an unread folder's answer is the same for all).
    if FOLDER.get().is_some() {
        hash.update(&[u8::from(cmac_shader::emit::shadow_atlas_packed())]);
    }
    // 2026-12-22: three programs' translations are other ones with it (`settle_local_wave_body`),
    // on a host of 32-lane waves; elsewhere, and without it, the identity is the one it was.
    if FOLDER.get().is_some() && cmac_shader::emit::local_wave_body() && cmac_shader::emit::host_uses_wave32() {
        hash.update(b"local-wave-body-v1");
    }
    // (and with the wider tile word, [`WIDE_TILES`]: the identity without it is the one it was)
    if FOLDER.get().is_some() && cmac_shader::emit::wide_tiles() {
        hash.update(b"wide-lighting-tiles-v1");
    }
    // (and the cascade shadow program's tile list handle, 2026-12-10, [`TILES`])
    hash.update(&[u8::from(tiles_uint())]);
    // (the local-light march retired, vodka a3afc7a, 2026-12-12: only when asked, so the identity of a
    // run without `CMAC_RETIRE_LOCAL_LIGHT_MARCH` stays what it was)
    if local_light_march_retired() {
        hash.update(b"local-light-march-retired");
    }
    // (2026-12-22: and the graphics replacements retired with `CMAC_STALE_ROW_FIXES`; without
    // the retirement the identity is the one it was.)
    if graphics_retired() {
        hash.update(b"graphics-replacements-retired-v1");
    }
    // (2026-12-22: and larp-amd 4.7.4's seven left out, an AMD card's default: only then, so an
    // NVIDIA run's identity stays what it was.)
    if !amd_rt_replace() {
        hash.update(b"amd-rt-replacements-left-out");
        // (2026-12-26, sc-gpu-06: and those `CMAC_AMD_RT_REPLACE_ONLY` puts back, only when it
        // names one on an AMD card: off, the identity is the one it was, on every card.)
        let only = crate::amd_speed::shader_replace::rt_replace_only();
        if !only.is_empty() {
            hash.update(b"amd-rt-replace-only-v1");
            for h in only {
                hash.update(h.as_bytes());
            }
        }
    }
    // (2026-12-22: and the AMD builds without out-of-line calls taken, an AMD card's default;
    // likewise only then.)
    if amd_inlined() {
        hash.update(b"amd-inlined-replacements-v1");
    }
    // (2026-12-23: and the local shadow traces' LDS-trimmed builds taken, an AMD card's default;
    // likewise only then.)
    if amd_lds_trim() {
        hash.update(b"amd-lds-trim-v1");
    }
    // (2026-12-25, the cut plan's X8 / P11-K10: and the register-lean AMD builds the run takes, by
    // hash, only when `CMAC_AMD_LEAN_REPLACE` names one on an AMD card: off, the identity is the one
    // it was, on every card.)
    if !amd_lean().is_empty() {
        hash.update(b"amd-lean-v1");
        for h in amd_lean() {
            hash.update(h.as_bytes());
        }
    }
    // (2026-12-25: and 6d7f's register-step build taken, an AMD card with CMAC_AMD_REGS_6D7F; likewise
    // only then.)
    if amd_regs_6d7f() {
        hash.update(b"amd-regs-6d7f-v1");
    }
    // (2026-12-26, sc-gpu-21: and 6d7f's heap-merge build, an AMD card with
    // CMAC_AMD_6D7F_HEAP_MERGE; likewise only then.)
    if crate::amd_speed::shader_replace::heap_merge_6d7f() {
        hash.update(b"amd-heap-6d7f-v1");
    }
    // (2026-12-26, p09-g1-a: and 2809's parallel ray-bin scan, an AMD card with
    // CMAC_AMD_RAYBIN_SCAN; likewise only then.)
    if crate::amd_speed::shader_replace::raybin_scan() {
        hash.update(b"amd-raybin-v1");
    }
    // (2026-12-27, the next plan's onewave-4: and 9d1d's light one-wave form, an AMD card with
    // CMAC_AMD_RAYBIN_9D1D under CMAC_AMD_RAYBIN_SCAN; likewise only then.)
    if crate::amd_speed::shader_replace::raybin_9d1d() {
        hash.update(b"amd-raybin-9d1d-v1");
    }
    // (2026-12-26, p05-s3: and 39f0's hand program, an AMD card with CMAC_AMD_39F0_HAND; likewise
    // only then.)
    if crate::amd_speed::shader_replace::hand_39f0() {
        hash.update(b"amd-39f0-v1");
    }
    // (2026-12-28, X16: and the composite's fused build, an AMD card with CMAC_AMD_COMPOSITE_FMA;
    // likewise only then.)
    if crate::amd_speed::shader_replace::composite_fma() {
        hash.update(b"amd-fma-7c64-v1");
    }
    // (2026-12-28, translator plan phase 3: and the hand programs `CMAC_AMD_HAND` names, an AMD card
    // with it set; likewise only then. The builds' bytes are in the folder's identity, [`AMD_HAND_DIR`].)
    if !crate::amd_speed::shader_replace::hand::hand().is_off() {
        hash.update(b"amd-hand-v1");
        hash.update(crate::amd_speed::shader_replace::hand::hand().words().as_bytes());
    }
    // (2026-12-28: and the replacements `CMAC_AMD_REPLACE_SKIP` leaves out, an AMD card with it set;
    // likewise only then.)
    if !crate::amd_speed::shader_replace::hand::replace_skip().is_empty() {
        hash.update(b"amd-replace-skip-v1");
        for h in crate::amd_speed::shader_replace::hand::replace_skip() {
            hash.update(h.as_bytes());
        }
    }
    // 2026-12-15: opt-in manifest entries must never skip the ordinary
    // PSO or vice versa. The off path keeps its original identity.
    if crate::rev7::gi() {
        hash.update(gi_dirs()[0].as_bytes());
    }
    // 2026-12-18. And the replacements' promoted forms, only when asked for: the identity of
    // a run without `CMAC_PROMOTE_REPLACED` stays what it was.
    if promote_replaced() {
        hash.update(b"promoted-replacements-v1");
    }
    // 2026-12-17. Separate the trial's warm manifest even when all
    // replacement files are identical. Preserve the existing default key.
    if let Some((name, programs)) = translation_trial() {
        hash.update(b"translated-compute-family-v1");
        hash.update(name.as_bytes());
        for id in programs {
            hash.update(id.as_bytes());
        }
    }
    match FOLDER.get() {
        None => {
            hash.update(b"unopened");
        }
        Some(Err(why)) => {
            hash.update(b"unread");
            hash.update(why.as_bytes());
        }
        Some(Ok(_)) => {
            hash.update(b"read");
            hash.update(READ_IDENTITY.get().map_or(&[0u8; 32][..], |id| &id[..]));
        }
    }
    *hash.finalize().as_bytes()
}

/// The folder's path and its files and those of its variant folders
/// ([`attach_variants`]), each by its path in the folder and its bytes, in
/// sorted order; a file that does not read counts by its error's kind.
fn folder_identity(dir: &Path) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    let mut part = |bytes: &[u8]| {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    part(dir.as_os_str().as_encoded_bytes());
    // (the last two: the shadow atlas' builds in the layer's layout, 2026-12-10, [`ATLAS`])
    for sub in [
        "",
        "heap-2097152",
        "nvidia-od",
        "nvidia-od/heap-2097152",
        "shadow-atlas-packed",
        "shadow-atlas-packed/heap-2097152",
        // (the cascade shadow program's builds with the unsigned tile list, 2026-12-10, [`TILES`])
        "tile-list-uint",
        "tile-list-uint/heap-2097152",
        "tile-list-uint/nvidia-od",
        "tile-list-uint/nvidia-od/heap-2097152",
        "rt-counts",
        "rt-counts/heap-2097152",
    ]
    .into_iter()
    // 2026-12-15: a changed or missing GI variant also invalidates a
    // warm manifest. Ignore the optional folder completely when off.
    .chain(gi_dirs().into_iter().filter(|_| crate::rev7::gi()))
    // 2026-12-15: changing the extra VS must invalidate only the opted-in
    // preparation identity. Ordinary launches keep their former inputs.
    .chain(["rev7-tiles", "rev7-tiles/heap-2097152"].into_iter().filter(|_| crate::rev7::tiles()))
    // 2026-12-15: include the paired ABI only in its own opt-in warm manifest.
    .chain(["rev8-tiles", "rev8-tiles/heap-2097152"].into_iter().filter(|_| crate::rev8::tiles()))
    // 2026-12-16. The opt-in shadow binaries belong to their own manifest.
    .chain(["rev9-shadows", "rev9-shadows/heap-2097152"].into_iter().filter(|_| crate::rev9::shadows()))
    // 2026-12-18. The promoted forms and their declarations, only with `CMAC_PROMOTE_REPLACED`.
    .chain([PROMOTED_DIR].into_iter().filter(|_| promote_replaced()))
    // 2026-12-22. The kept graphics replacements' builds with the host's zero ([`ZERO_DIR`]),
    // which only a run that retires the others reads (`CMAC_STALE_ROW_FIXES`).
    .chain([ZERO_DIR, "user-zero/heap-2097152"].into_iter().filter(|_| graphics_retired()))
    // 2026-12-22. The lighting tiles' builds with the wider word, unless it is switched off.
    .chain(
        [
            WIDE_TILES_DIR,
            "wide-tiles/heap-2097152",
            "wide-tiles/nvidia-od",
            "wide-tiles/nvidia-od/heap-2097152",
            "wide-tiles/tile-list-uint",
            "wide-tiles/tile-list-uint/heap-2097152",
            "wide-tiles/tile-list-uint/nvidia-od",
            "wide-tiles/tile-list-uint/nvidia-od/heap-2097152",
        ]
        .into_iter()
        .filter(|_| wide_tiles_asked()),
    )
    // 2026-12-22. The native triangles' builds, unless they are switched off.
    .chain([TRIANGLES_DIR, "native-triangles/heap-2097152"].into_iter().filter(|_| crate::rt::native::asked()))
    // 2026-12-22. The AMD builds without out-of-line calls, only where they are read (an AMD
    // card, `CMAC_AMD_INLINED` not off): an NVIDIA run's identity stays what it was.
    .chain([AMD_INLINED_DIR, AMD_INLINED_WIDE_DIR].into_iter().filter(|_| amd_inlined()))
    // 2026-12-23. The LDS-trimmed shadow traces, likewise only where they are read.
    .chain([AMD_LDS_DIR, AMD_LDS_WIDE_DIR].into_iter().filter(|_| amd_lds_trim()))
    // 2026-12-25. The register-lean AMD builds, likewise only where they are read.
    .chain([AMD_LEAN_DIR, AMD_LEAN_WIDE_DIR].into_iter().filter(|_| !amd_lean().is_empty()))
    // 2026-12-25. 6d7f's register-step builds, likewise only where they are read.
    .chain([AMD_REGS_6D7F_DIR, AMD_REGS_6D7F_WIDE_DIR].into_iter().filter(|_| amd_regs_6d7f()))
    // 2026-12-26 (sc-gpu-21). 6d7f's heap-merge builds, likewise only where they are read.
    .chain([AMD_HEAP_6D7F_DIR, AMD_HEAP_6D7F_WIDE_DIR].into_iter().filter(|_| crate::amd_speed::shader_replace::heap_merge_6d7f()))
    // 2026-12-26 (p09-g1-a). 2809's parallel ray-bin scan, likewise only where it is read.
    .chain([AMD_RAYBIN_DIR, AMD_RAYBIN_WIDE_DIR].into_iter().filter(|_| crate::amd_speed::shader_replace::raybin_scan()))
    // 2026-12-26 (p05-s3). 39f0's hand program, likewise only where it is read.
    .chain([AMD_39F0_DIR, AMD_39F0_WIDE_DIR].into_iter().filter(|_| crate::amd_speed::shader_replace::hand_39f0()))
    // 2026-12-28 (X16). The composite's fused builds, likewise only where they are read.
    .chain([AMD_FMA_7C64_DIR, AMD_FMA_7C64_WIDE_DIR].into_iter().filter(|_| crate::amd_speed::shader_replace::composite_fma()))
    // 2026-12-28 (translator plan phase 3). The hand programs, likewise only where they are read.
    .chain([AMD_HAND_DIR, AMD_HAND_WIDE_DIR].into_iter().filter(|_| !crate::amd_speed::shader_replace::hand::hand().is_off()))
    {
        let at = if sub.is_empty() { dir.to_path_buf() } else { dir.join(sub) };
        let Ok(entries) = std::fs::read_dir(&at) else {
            part(format!("{sub}: none").as_bytes());
            continue;
        };
        let mut names: Vec<_> =
            entries.flatten().filter(|e| e.path().is_file()).map(|e| e.file_name()).collect();
        names.sort();
        part(format!("{sub}: {}", names.len()).as_bytes());
        for name in names {
            part(name.as_encoded_bytes());
            match std::fs::read(at.join(&name)) {
                Ok(bytes) => part(&bytes),
                Err(e) => part(format!("unreadable: {:?}", e.kind()).as_bytes()),
            }
        }
    }
    *hash.finalize().as_bytes()
}

/// The programs whose replacement in use picks structures from the view heap, by hash.
static HEAP: std::sync::Mutex<Vec<ReplacementHash>> = std::sync::Mutex::new(Vec::new());

/// What `<hash>.<stage>.interface` declares, one per line (`#` begins a comment):
/// - `user <index> group-base`: user-data dword `index` is the number of the first thread
///   group in x (`USER_GROUP_BASE`), which a dispatch in parts sets;
/// - `strides`: the root SRV `t<SLOT_STRIDES> space1`, the stride table of the view heap's
///   buffer views, which also has those views made ready for the dispatch;
/// - `sampler <n> <w0> <w1> <w2> <w3> [compare]`: the immediate sampler `s<n> space0`, the
///   console's four sampler words in hex (a comparison sampler with `compare`), `n` from 0
///   without gaps.
///
/// The rest of the interface is the console layout's (see [`without_translation`]).
#[derive(Debug, Clone, Default)]
struct Interface {
    group_base: Option<u32>,
    strides: bool,
    samplers: Vec<([u32; 4], bool)>,
}

fn entry(hash: &str, stage: &str) -> Option<&'static File> {
    let stage = STAGES.iter().find(|s| s.0 == stage)?.0;
    // 2026-12-28 (translator plan phase 3). A hand program taken (`CMAC_AMD_HAND`, an AMD card): its
    // own build, past the filters below, which are for the folder's own set. One load without it.
    if hand_taken(hash, stage) {
        return files().get(&(ReplacementHash::parse(hash)?, stage));
    }
    // 2026-12-28. A program `CMAC_AMD_REPLACE_SKIP` names (an AMD card): its translation runs. Off,
    // one load (the list read once, empty).
    if crate::amd_speed::shader_replace::hand::skips(hash) {
        return None;
    }
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later): its own compute replacements, on an NVIDIA
    // host only (see `NATIVE`), 2026-12-10.
    if !native_allowed(hash, stage) {
        return None;
    }
    // 2026-12-22. larp-amd 4.7.4's seven ray-walking replacements, left out on an AMD card
    // (see `AMD_LEFT_OUT`; `CMAC_AMD_RT_REPLACE=1` puts them back). 2026-12-26, sc-gpu-06: but those
    // `CMAC_AMD_RT_REPLACE_ONLY` names on an AMD card (off by default; never 3592/b58e).
    if amd_left_out_for(hash, stage, amd_rt_replace())
        && !crate::amd_speed::shader_replace::rt_only_takes(hash, stage)
    {
        return None;
    }
    // From vodka a3afc7a, v0.6.1: the local-light march retired, only when
    // `CMAC_RETIRE_LOCAL_LIGHT_MARCH` asks (see `LOCAL_LIGHT_MARCH`; off by default, 2026-12-12).
    if retired_for(hash, stage, local_light_march_retired()) {
        return None;
    }
    // 2026-12-22. From vodka's `retired_shaders.rs`: the replacements
    // of graphics programs that read user data at rows they name, which NVIDIA drivers can
    // answer with an older draw's values (see `RETIRED`).
    if graphics_retired_for(hash, stage, graphics_retired(), cmac_shader::emit::host_nvidia()) {
        return None;
    }
    // 2026-12-22. The kept ones run on an NVIDIA host in their build with the host's zero
    // ([`ZERO_DIR`]); a folder without that build has none for such a host.
    let zero = zero_form_for(hash, stage, graphics_retired(), cmac_shader::emit::host_nvidia());
    let hash = ReplacementHash::parse(hash)?;
    // (the shadow atlas' seven: the build of the layout the run uses; the cascade shadow
    // program: its build with the unsigned tile list; 2026-12-10)
    // (2026-12-22: and before them, the lighting tiles' sixteen: the build of the word the run uses)
    let file = files().get(&(hash, stage)).map(wide_tiles_variant).map(atlas_variant).map(tiles_variant)?;
    if zero { file.zero.as_deref() } else { Some(file) }
}

/// A replacement was handed out for use (`apply`, `without_translation`; never a lookup): risk-3,
/// `CMAC_AMD_SOAK` (AMD), the last one for a lost card's note. Off, one load.
fn handed_out(hash: &str, stage: &str) {
    // (2026-12-28, translator plan phase 3: a hand program's first hand-out, `CMAC_AMD_HAND`; one load
    // without it.)
    if hand_taken(hash, stage) {
        crate::amd_speed::shader_replace::hand::handed_out(hash, stage);
    }
    if crate::amd_speed::soak::on() {
        crate::amd_speed::soak::replacement(hash, stage);
    }
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 491d131, ff9ebc0, 7cc0980, 5ffa8f6 and efcd2ae: the
/// compute replacements vodka wrote itself (no translation's decompile), which this tree takes on its
/// view_heap_layout.hlsli. Seven run `[WaveSize(32)]` groups sized for one NVIDIA wave and all eight
/// were measured on NVIDIA only, so they are used on an NVIDIA host (`cmac_shader::emit::host_nvidia`)
/// and nowhere else: cmac on AMD keeps the translation for these programs, as before.
/// `CMAC_NATIVE_REPLACE=0` (or `off`, `none`) leaves them out on NVIDIA too; on by default, as vodka
/// ships them (2026-12-10).
const NATIVE: [&str; 8] = [
    "0908c3a85098c08c",
    "2dc364df5d3278b8",
    "34fb51b8a0312e82",
    "940c2635dc1312f4",
    "a25ed0e3d4d521ba",
    "b1317a69b11072be",
    "eae3498e6553afa8",
    "f0c91b4d2578f5bf",
];

/// Whether the folder's replacement for program `hash` of `stage` may be used on this host: every
/// one but the [`NATIVE`] set always; those on an NVIDIA host without `CMAC_NATIVE_REPLACE` off
/// (2026-12-10).
fn native_allowed(hash: &str, stage: &str) -> bool {
    native_allowed_for(
        hash,
        stage,
        cmac_shader::emit::host_nvidia(),
        std::env::var("CMAC_NATIVE_REPLACE").ok().as_deref(),
    )
}

/// [`native_allowed`] with the host's vendor and the switch given, for the tests (2026-12-10).
fn native_allowed_for(hash: &str, stage: &str, nvidia: bool, switch: Option<&str>) -> bool {
    if stage != "compute" || !NATIVE.iter().any(|n| n.eq_ignore_ascii_case(hash)) {
        return true;
    }
    nvidia && !switch.is_some_and(off_value)
}

/// 2026-12-22 (one engine for both makers). The seven ray-walking compute replacements larp-amd
/// (iceboerg00/larp-amd, GPL-3.0-or-later) amd-4.7.4 (0fc7cf14, 2026-12-15) removed: with them AMD
/// cards hung or faulted in 3592426e3e9142d8 and b58eb3ca6ee46427 (its issues 1120, 1131, 1150),
/// and 3592426e3e9142d8 is the "RT hang in 3592..." of Mudskipper's own AMD notes. On an AMD card
/// the title's own programs, as translated, run in their place; an NVIDIA card keeps them.
/// `CMAC_AMD_RT_REPLACE=1` (or `on`) puts them back on AMD; `0` leaves them out on any card. The
/// shader files stay.
pub(crate) const AMD_LEFT_OUT: [&str; 7] = [
    "0873f80dd84a3c5c",
    "32ed072b9f845048",
    "3592426e3e9142d8",
    "36f04a4ed0ad1d9b",
    "b58eb3ca6ee46427",
    "f22a76fcb967ee59",
    "f607780aa8e502d0",
];

/// Whether [`AMD_LEFT_OUT`]'s replacements are used on this card: on unless an AMD card, then
/// `CMAC_AMD_RT_REPLACE` wins (`crate::hwinfo::on_unless_amd`), read once the host is made.
fn amd_rt_replace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    if crate::host::host_if_initialized().is_none() {
        // (Before the host: not cached, so the card the host takes decides.)
        return crate::hwinfo::switch_on_unless_amd(
            std::env::var("CMAC_AMD_RT_REPLACE").ok().as_deref(),
            crate::hwinfo::amd_card,
        );
    }
    *ON.get_or_init(|| {
        let on = crate::hwinfo::on_unless_amd("CMAC_AMD_RT_REPLACE");
        crate::blackbox::shape::note_amd_rt_replace(on);
        if !on {
            tracing::info!(
                programs = ?AMD_LEFT_OUT,
                "shader replacements: larp-amd 4.7.4's seven ray-walking replacements left out, the title's own \
                 programs run (CMAC_AMD_RT_REPLACE=1 puts them back)"
            );
        }
        on
    })
}

/// Whether program `hash` of `stage` is one of [`AMD_LEFT_OUT`] with the replacements off (`use_them`
/// false): their compute programs only, by the whole hash (2026-12-22).
fn amd_left_out_for(hash: &str, stage: &str, use_them: bool) -> bool {
    !use_them && stage == "compute" && AMD_LEFT_OUT.iter().any(|h| h.eq_ignore_ascii_case(hash))
}

// 2026-12-22. The seven are left out only when the switch says so (an AMD card's default), and
// only those compute programs; every shipped one has its file.
#[cfg(test)]
#[test]
fn larp_amd_474s_seven_ray_replacements_are_left_out_only_when_off() {
    for h in AMD_LEFT_OUT {
        assert!(amd_left_out_for(h, "compute", false), "{h}");
        assert!(amd_left_out_for(&h.to_ascii_uppercase(), "compute", false), "{h}");
        assert!(!amd_left_out_for(h, "compute", true), "{h}");
        assert!(!amd_left_out_for(h, "pixel", false), "{h}");
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../shaders/replace")
            .join(format!("{h}.compute.hlsl"));
        assert!(file.is_file(), "{}", file.display());
    }
    assert!(!amd_left_out_for(LOCAL_LIGHT_MARCH, "compute", false));
    // NVIDIA's default (not AMD) keeps them; AMD's leaves them out; a value wins on either.
    assert!(crate::hwinfo::switch_on_unless_amd(None, || false));
    assert!(!crate::hwinfo::switch_on_unless_amd(None, || true));
    assert!(crate::hwinfo::switch_on_unless_amd(Some("1"), || true));
    assert!(!crate::hwinfo::switch_on_unless_amd(Some("0"), || false));
}

/// 2026-12-22 (one engine for both makers). The folder of the AMD builds of the replacements whose
/// source has `[noinline]` (`apps/cmac/build.rs`, `amd_inlined_copy`; ported from Mudskipper's AMD
/// engine, `crates/mudskipper-gpu/build.rs` `inlined`), and its wide heap's. Those sources keep
/// their query walks as out-of-line functions with `out` arguments (LarpCity #6234), so the DXIL
/// holds calls that pass pointers. AMD's driver compiler takes none: on an RX 7900 XTX it printed
/// "Unknown pointer operation encountered during ParseAddress" while making these programs'
/// pipelines and the device was removed (0x887A0020) at the start of every run, RT on or off (the
/// warm catalog makes them either way). The AMD builds are the same sources with the attribute left
/// out, so dxc inlines the walks: the same results, a larger program.
const AMD_INLINED_DIR: &str = "amd-inlined";
const AMD_INLINED_WIDE_DIR: &str = "amd-inlined/heap-2097152";

/// The replacements whose shipped source has `[noinline]` (a test checks the list against
/// `shaders/replace`): on an AMD card each is taken from [`AMD_INLINED_DIR`], and where that build
/// is missing it is left out and the title's program's draws and dispatches are dropped
/// ([`inlined_left_out`], 2026-12-22: cmac's sites table does not hold these three, so "as translated"
/// would walk the console's structure format over host-built memory), never the build with the calls.
const AMD_NEEDS_INLINED: [&str; 3] = ["1250dc0656b3c091", "fb515ca95d694c18", "ffd9788ba9fec033"];

/// The programs of [`AMD_NEEDS_INLINED`] left out on this AMD card for want of their build, set
/// once by [`take_amd_inlined`] (in [`open`], before any pipeline): their draws and dispatches
/// are dropped (`crate::pipeline`'s skip list) rather than run as translated (2026-12-22).
static INLINED_LEFT_OUT: OnceLock<Vec<String>> = OnceLock::new();

/// [`INLINED_LEFT_OUT`]: lowercase hashes, empty off AMD or when every build is there.
pub(crate) fn inlined_left_out() -> &'static [String] {
    INLINED_LEFT_OUT.get().map_or(&[], Vec::as_slice)
}


/// Whether the AMD builds without out-of-line calls are taken: on an AMD card unless
/// `CMAC_AMD_INLINED=0` (or `off`), which keeps the builds with the calls, for an A/B; never on
/// another card. Read once (2026-12-22).
fn amd_inlined() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        amd_inlined_for(crate::hwinfo::amd_card(), || cmac_core::switch::on_unless_off("CMAC_AMD_INLINED"))
    })
}

/// [`amd_inlined`] with the card and the switch given; the switch is read only on an AMD card.
fn amd_inlined_for(amd: bool, switch: impl FnOnce() -> bool) -> bool {
    amd && switch()
}

/// What an AMD build means for replacement `hash` of `stage`: taken where there is one; else left
/// out where its source has out-of-line calls ([`AMD_NEEDS_INLINED`]); else the file as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AmdInlined {
    Take,
    LeaveOut,
    Keep,
}

fn amd_inlined_choice(hash: &str, stage: &str, has_build: bool) -> AmdInlined {
    if has_build {
        AmdInlined::Take
    } else if stage == "compute" && AMD_NEEDS_INLINED.iter().any(|h| h.eq_ignore_ascii_case(hash)) {
        AmdInlined::LeaveOut
    } else {
        AmdInlined::Keep
    }
}

/// On an AMD card ([`amd_inlined`]): each replacement with a build in [`AMD_INLINED_DIR`] takes it
/// (its wide heap's from [`AMD_INLINED_WIDE_DIR`]; none there, none on the wide heap); one of
/// [`AMD_NEEDS_INLINED`] without one is left out. The other variant builds of a replacement taken
/// so (`-Od`, atlas, tile list, counters, GI) are from the source with the calls and are dropped.
/// Said once in the log and as the black box's meta `shader.amd_inlined` (2026-12-22).
fn take_amd_inlined(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    if !amd_inlined() {
        if crate::hwinfo::amd_card() {
            tracing::warn!(
                "shader replacements: CMAC_AMD_INLINED=0, the builds with out-of-line calls are used on this AMD card \
                 (the driver removed the device making them, 0x887A0020)"
            );
            mudskipper_blackbox::set_meta("shader.amd_inlined", "off (CMAC_AMD_INLINED=0)");
        }
        return;
    }
    let mut taken = Vec::new();
    let mut left_out = Vec::new();
    files.retain(|(hash, stage), file| {
        let Some(fname) = file.path.file_name().map(ToOwned::to_owned) else {
            return true;
        };
        let path = dir.join(AMD_INLINED_DIR).join(&fname);
        let build = load_variant(&path, file, "AMD inlined", refused);
        match amd_inlined_choice(hash, stage, build.is_some()) {
            AmdInlined::Take => {
                let mut build = build.expect("checked");
                build.wide = file.wide.as_deref().and_then(|wide| {
                    load_variant(&dir.join(AMD_INLINED_WIDE_DIR).join(&fname), wide, "AMD inlined wide", refused)
                        .map(Box::new)
                });
                build.promoted = file.promoted.take();
                *file = build;
                taken.push(hash.clone());
                true
            }
            AmdInlined::LeaveOut => {
                left_out.push(hash.clone());
                false
            }
            AmdInlined::Keep => true,
        }
    });
    taken.sort();
    left_out.sort();
    tracing::info!(
        used = taken.len(),
        left_out = left_out.len(),
        programs = ?taken,
        missing = ?left_out,
        "shader replacements: the AMD builds without out-of-line calls ([noinline] left out) are used on this card; one \
         without its build is left out and its draws and dispatches are dropped (CMAC_AMD_INLINED=0 for the builds \
         with the calls)"
    );
    mudskipper_blackbox::set_meta(
        "shader.amd_inlined",
        &format!("used={} left_out={} ({})", taken.len(), left_out.len(), taken.join(",")),
    );
    if !left_out.is_empty() {
        mudskipper_blackbox::set_meta("shader.amd_inlined_missing", &format!("{} (dropped)", left_out.join(",")));
    }
    let _ = INLINED_LEFT_OUT.set(left_out.iter().map(|h| h.to_ascii_lowercase()).collect());
}

// 2026-12-22. The list names exactly the shipped sources with `[noinline]`, and an AMD build is
// taken where there is one, the build with the calls never.
#[cfg(test)]
#[test]
fn amd_takes_the_inlined_builds_and_leaves_out_one_without() {
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let mut with: Vec<String> = std::fs::read_dir(&sources)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "hlsl"))
        .filter(|p| std::fs::read_to_string(p).unwrap().contains("[noinline]"))
        .map(|p| p.file_name().unwrap().to_str().unwrap().split('.').next().unwrap().to_owned())
        .collect();
    with.sort();
    let mut listed: Vec<String> = AMD_NEEDS_INLINED.iter().map(|h| (*h).to_owned()).collect();
    listed.sort();
    assert_eq!(with, listed, "AMD_NEEDS_INLINED must name every shipped source with [noinline]");
    for h in AMD_NEEDS_INLINED {
        assert_eq!(amd_inlined_choice(h, "compute", true), AmdInlined::Take);
        assert_eq!(amd_inlined_choice(h, "compute", false), AmdInlined::LeaveOut);
        assert_eq!(amd_inlined_choice(&h.to_ascii_uppercase(), "compute", false), AmdInlined::LeaveOut);
        assert_eq!(amd_inlined_choice(h, "pixel", false), AmdInlined::Keep);
    }
    assert_eq!(amd_inlined_choice(LOCAL_LIGHT_MARCH, "compute", false), AmdInlined::Keep);
    assert_eq!(amd_inlined_choice(LOCAL_LIGHT_MARCH, "compute", true), AmdInlined::Take);
    // Never on another card (the switch is not even read); on AMD the switch decides.
    assert!(!amd_inlined_for(false, || panic!("not read off AMD")));
    assert!(amd_inlined_for(true, || true));
    assert!(!amd_inlined_for(true, || false));
}

// 2026-12-22. The build's AMD builds of the three, both heaps, load and differ from the builds
// with the calls, with the same bindings.
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_inlined_installed_builds_load_beside_the_others() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    for h in AMD_NEEDS_INLINED {
        let name = format!("{h}.compute.dxil");
        for (base_dir, amd_dir) in [(root.clone(), root.join(AMD_INLINED_DIR)), (root.join("heap-2097152"), root.join(AMD_INLINED_WIDE_DIR))] {
            let (_, base) = load(&base_dir.join(&name)).unwrap();
            let mut refused = 0;
            let amd = load_variant(&amd_dir.join(&name), &base, "AMD inlined", &mut refused).expect("AMD build");
            assert_eq!(refused, 0);
            assert!(!amd.digest_set && !base.digest_set);
            assert_ne!(amd.bytes, base.bytes, "{h}");
            assert_eq!(amd.bindings, base.bindings, "{h}");
        }
    }
}

/// 2026-12-23. The folder of the AMD builds of the five local shadow traces ([`LOCAL_TRACES`]) with
/// their dead groupshared dwords left out (`apps/cmac/build.rs`, `CMAC_LDS_TRIM`), and its wide
/// heap's. Each source declares the console's stack array (640 dwords; 07c93bfb77fecebb 1155) and
/// touches at most twenty of its dwords, all at known indices (512..531, 1024 and 1154; a test in
/// `apps/cmac/tests/shader_sources.rs` proves each from the source). AMD's compiler sizes the
/// group's LDS by the declaration: 4,608 bytes a one-wave group (9,216 for 07c9), so an RX 7900
/// XTX holds 7 waves a SIMD where the registers allow 12. The trimmed builds keep those dwords
/// only (2,560 and 5,120 bytes, RGA gfx1100), each at its index less the first: the same values
/// in other LDS addresses, so the results are bit for bit the same. They are builds of the
/// layer's atlas layout and take the place of the `shadow-atlas-packed/` builds only.
const AMD_LDS_DIR: &str = "amd-lds";
const AMD_LDS_WIDE_DIR: &str = "amd-lds/heap-2097152";

/// Why the LDS-trimmed builds are taken or not ([`amd_lds_trim_resolved`]); the code rides in
/// event 860's `shader_opt` bits 37-40 (on 37, why 38-40;
/// `mudskipper_blackbox::detect::submit_shape`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LdsTrimWhy {
    /// Not an AMD card: never read, never taken.
    NotAmd,
    /// `CMAC_AMD_LDS_TRIM=0` (or `off`).
    Switch,
    /// `CMAC_REV9=shadows` takes its own builds of the five, which are not trimmed.
    Rev9,
    /// An AMD card's default.
    Default,
}

impl LdsTrimWhy {
    /// The black box's code (0 is "not read").
    pub(crate) fn code(self) -> u8 {
        match self {
            LdsTrimWhy::NotAmd => 1,
            LdsTrimWhy::Switch => 2,
            LdsTrimWhy::Rev9 => 3,
            LdsTrimWhy::Default => 4,
        }
    }
}

static LDS_TRIM: OnceLock<(bool, LdsTrimWhy)> = OnceLock::new();

/// Whether the LDS-trimmed builds ([`AMD_LDS_DIR`]) are taken: on an AMD card unless
/// `CMAC_AMD_LDS_TRIM=0` (or `off`) or `CMAC_REV9=shadows`; never on another card, where the
/// switch is not read. Read once (2026-12-23).
fn amd_lds_trim() -> bool {
    LDS_TRIM
        .get_or_init(|| {
            amd_lds_trim_for(crate::hwinfo::amd_card(), crate::rev9::shadows(), || {
                cmac_core::switch::on_unless_off("CMAC_AMD_LDS_TRIM")
            })
        })
        .0
}

/// [`amd_lds_trim`] as resolved and why, for the black box: `None` not read yet.
pub(crate) fn amd_lds_trim_resolved() -> Option<(bool, LdsTrimWhy)> {
    LDS_TRIM.get().copied()
}

/// [`amd_lds_trim`] with the card, `CMAC_REV9=shadows` and the switch given; the switch is read
/// only on an AMD card.
fn amd_lds_trim_for(amd: bool, rev9_shadows: bool, switch: impl FnOnce() -> bool) -> (bool, LdsTrimWhy) {
    if !amd {
        (false, LdsTrimWhy::NotAmd)
    } else if !switch() {
        (false, LdsTrimWhy::Switch)
    } else if rev9_shadows {
        (false, LdsTrimWhy::Rev9)
    } else {
        (true, LdsTrimWhy::Default)
    }
}

/// Whether `trim` may stand for `atlas`: the same bindings and 16-bit types, both validated.
fn lds_trim_matches(atlas: &File, trim: &File) -> bool {
    !atlas.digest_set && !trim.digest_set && trim.bindings == atlas.bindings && trim.native_16bit == atlas.native_16bit
}

/// On an AMD card ([`amd_lds_trim`]): each of [`LOCAL_TRACES`] whose `shadow-atlas-packed/` build
/// has its LDS-trimmed build in [`AMD_LDS_DIR`] (and, where it has a wide heap's, one in
/// [`AMD_LDS_WIDE_DIR`]), with the same bindings, takes that in its place. The console's layout
/// (`CMAC_SHADOW_ATLAS=console`) keeps the program's own file, untouched. Said once in the log and
/// as the black box's meta `shader.amd_lds_trim` (2026-12-23).
fn take_amd_lds_trim(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    if !amd_lds_trim() {
        if let Some((_, why)) = amd_lds_trim_resolved().filter(|(_, why)| *why != LdsTrimWhy::NotAmd) {
            tracing::info!(?why, "shader replacements: the LDS-trimmed shadow traces (amd-lds) are not used on this AMD card");
            mudskipper_blackbox::set_meta("shader.amd_lds_trim", &format!("off ({why:?})"));
        }
        return;
    }
    let mut taken = Vec::new();
    for ((hash, stage), file) in files.iter_mut() {
        if *stage != "compute" || !LOCAL_TRACES.contains(&hash.as_str()) {
            continue;
        }
        let Some(atlas) = file.atlas.as_deref_mut() else {
            continue;
        };
        let Some(fname) = file.path.file_name().map(ToOwned::to_owned) else {
            continue;
        };
        let Some(mut trim) = load_variant(&dir.join(AMD_LDS_DIR).join(&fname), atlas, "AMD LDS-trimmed", refused)
            .filter(|trim| lds_trim_matches(atlas, trim))
        else {
            continue;
        };
        if let Some(wide) = atlas.wide.as_deref() {
            let Some(trim_wide) =
                load_variant(&dir.join(AMD_LDS_WIDE_DIR).join(&fname), wide, "AMD LDS-trimmed wide", refused)
                    .filter(|trim| lds_trim_matches(wide, trim))
            else {
                continue;
            };
            trim.wide = Some(Box::new(trim_wide));
        }
        *atlas = trim;
        taken.push(hash.clone());
    }
    taken.sort();
    tracing::info!(
        used = taken.len(),
        programs = ?taken,
        "shader replacements: the local shadow traces' LDS-trimmed builds (amd-lds, bit-exact) are used on this AMD card \
         (CMAC_AMD_LDS_TRIM=0 for the shadow-atlas-packed builds)"
    );
    mudskipper_blackbox::set_meta("shader.amd_lds_trim", &format!("used={} ({})", taken.len(), taken.join(",")));
}

// 2026-12-23. The trimmed builds: on an AMD card by default, the switch read there only; never on
// another card; the five are the local traces, each source with its trimmed form.
#[cfg(test)]
#[test]
fn amd_lds_trim_is_taken_on_amd_only_and_names_the_five_local_traces() {
    assert_eq!(amd_lds_trim_for(false, false, || panic!("not read off AMD")), (false, LdsTrimWhy::NotAmd));
    assert_eq!(amd_lds_trim_for(false, true, || panic!("not read off AMD")), (false, LdsTrimWhy::NotAmd));
    // (So off AMD [`identity`] and [`folder_identity`], which add the trim only behind
    // `amd_lds_trim()`, are what they were: an NVIDIA run's warm manifest does not move.)
    assert_eq!(amd_lds_trim_for(true, false, || true), (true, LdsTrimWhy::Default));
    assert_eq!(amd_lds_trim_for(true, false, || false), (false, LdsTrimWhy::Switch));
    assert_eq!(amd_lds_trim_for(true, true, || true), (false, LdsTrimWhy::Rev9));
    let codes: Vec<u8> =
        [LdsTrimWhy::NotAmd, LdsTrimWhy::Switch, LdsTrimWhy::Rev9, LdsTrimWhy::Default].map(LdsTrimWhy::code).into();
    assert_eq!(codes, [1, 2, 3, 4]);
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    for h in LOCAL_TRACES {
        assert!(ATLAS.contains(&h));
        let text = std::fs::read_to_string(sources.join(format!("{h}.compute.hlsl"))).unwrap();
        assert!(text.contains("#ifdef CMAC_LDS_TRIM"), "{h}");
        assert!(text.contains("#if defined(CMAC_LDS_TRIM) && !defined(CMAC_SHADOW_ATLAS_PACKED)"), "{h}");
    }
}

// 2026-12-23. The build's trimmed builds, both heaps, load beside the packed ones: the same
// bindings, other bytes.
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_lds_trimmed_builds_load_beside_the_packed_ones() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    for h in LOCAL_TRACES {
        let name = format!("{h}.compute.dxil");
        for (packed, trim) in [
            (root.join(ATLAS_DIR), root.join(AMD_LDS_DIR)),
            (root.join(ATLAS_DIR).join("heap-2097152"), root.join(AMD_LDS_WIDE_DIR)),
        ] {
            let (_, base) = load(&packed.join(&name)).unwrap();
            let mut refused = 0;
            let t = load_variant(&trim.join(&name), &base, "AMD LDS-trimmed", &mut refused).expect("trimmed build");
            assert_eq!(refused, 0);
            assert!(lds_trim_matches(&base, &t), "{h}");
            assert_ne!(t.bytes, base.bytes, "{h}");
        }
    }
}

/// 2026-12-25 (the cut plan's X8 / P11-K10). The folder of the register-lean AMD builds
/// (`apps/cmac/build.rs`, `CMAC_AMD_LEAN`), and its wide heap's. A lean build has the same
/// operations in the same order as the program's own build: in 6f225b641c5b0708
/// (CS_TransmissionVolumetrics_Tiled_LocalLights, `water_transmission.hlsli`) the walk of the
/// cluster's lights runs over the bits of the OR over the wave of the lanes' words, as the
/// console's code does (0x304c-0x309c), and a lane runs `light_one` for the bits of its own word,
/// lowest first: per lane the same lights in the same order, and `light_one` passes nothing between
/// lanes and takes no derivative. Only the light's number is the wave's, so its record is read by
/// scalar loads: RGA gfx1100 210 -> 192 VGPRs (216 -> 192 allocated), 3 -> 4 waves a SIMD, vector
/// buffer loads 77 -> 21. The DXIL of the two builds has the same float operations and DXIL
/// operations, in the same order, with the same flags, but one wave OR (`dx.op.waveActiveBit`).
const AMD_LEAN_DIR: &str = "amd-lean";
const AMD_LEAN_WIDE_DIR: &str = "amd-lean/heap-2097152";

/// The programs with a register-lean build in [`AMD_LEAN_DIR`] (lowercase hashes).
const AMD_LEAN: [&str; 1] = ["6f225b641c5b0708"];

/// What `CMAC_AMD_LEAN_REPLACE` asks for: the programs whose register-lean build is to be taken
/// (lowercase, sorted, each once), or why none is. Unset, `0`, `off` or `none`: none (the default
/// on every card). `all` (or `1`, `on`): every one of [`AMD_LEAN`]. Else 16-hex-digit program
/// hashes apart by commas; a short hash or any other word turns it off (`Err`). A hash without a
/// lean build is kept here and said in the log at the folder's reading.
fn amd_lean_asked(value: Option<&str>) -> Result<Vec<String>, String> {
    let Some(value) = value.map(|v| v.trim().trim_matches('"').trim()) else {
        return Ok(Vec::new());
    };
    if value.is_empty() || off_value(value) {
        return Ok(Vec::new());
    }
    if ["all", "1", "on"].iter().any(|w| value.eq_ignore_ascii_case(w)) {
        return Ok(AMD_LEAN.iter().map(|h| (*h).to_owned()).collect());
    }
    let mut out = Vec::new();
    for word in value.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        if word.len() != 16 || !word.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("`{word}` is not a program hash of 16 hex digits"));
        }
        out.push(word.to_ascii_lowercase());
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// [`amd_lean`] with the card and the switch's value given; the value is read only on an AMD card.
fn amd_lean_for(amd: bool, value: impl FnOnce() -> Option<String>) -> Result<Vec<String>, String> {
    if !amd { Ok(Vec::new()) } else { amd_lean_asked(value().as_deref()) }
}

/// What `CMAC_AMD_LEAN_REPLACE` names when unset on an AMD card (the speed plan's Stage C
/// AMD defaults, 2026-12-27): 6f22's register-lean build, a card-time win in C3 and C4 with the
/// same pictures (`research/speed-plan/exec/c4-result.md`). `CMAC_AMD_LEAN_REPLACE=0` turns it off;
/// on any other card the switch is not read and nothing is replaced.
const AMD_LEAN_DEFAULT: &str = "6f225b641c5b0708";

static LEAN: OnceLock<Vec<String>> = OnceLock::new();

/// The programs whose register-lean build is taken in this run: on an AMD card those
/// `CMAC_AMD_LEAN_REPLACE` names ([`AMD_LEAN_DEFAULT`] when unset); none on any other card, where
/// the switch is not read. Read once, said once in the log.
fn amd_lean() -> &'static [String] {
    LEAN.get_or_init(|| {
        let amd = crate::hwinfo::amd_card();
        match amd_lean_for(amd, || Some(std::env::var("CMAC_AMD_LEAN_REPLACE").unwrap_or_else(|_| AMD_LEAN_DEFAULT.to_owned()))) {
            Ok(list) => {
                if amd {
                    tracing::info!(
                        programs = ?list,
                        "shader replacements: CMAC_AMD_LEAN_REPLACE (register-lean AMD builds, amd-lean): {}",
                        if list.is_empty() { "off" } else { "on for the programs named" }
                    );
                }
                list
            }
            Err(why) => {
                tracing::warn!("shader replacements: CMAC_AMD_LEAN_REPLACE refused, off: {why}");
                mudskipper_blackbox::set_meta("shader.amd_lean", &format!("off (refused: {why})"));
                Vec::new()
            }
        }
    })
}

/// Why a program `CMAC_AMD_LEAN_REPLACE` names takes its lean build or not: event 984's `taken`
/// field (`mudskipper_blackbox` `AmdLeanReplace`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeanWhy {
    /// The lean build runs in place of the program's own.
    Taken,
    /// The program has no lean build ([`AMD_LEAN`]).
    NotLean,
    /// The folder has no replacement of the program.
    NoReplacement,
    /// `amd-lean/` has no usable build of it (missing, refused, or for want of the wide heap's).
    NoBuild,
    /// The lean build binds otherwise, or differs in 16-bit types, from the program's own.
    Bindings,
}

impl LeanWhy {
    fn code(self) -> u64 {
        match self {
            LeanWhy::Taken => 1,
            LeanWhy::NotLean => 2,
            LeanWhy::NoReplacement => 3,
            LeanWhy::NoBuild => 4,
            LeanWhy::Bindings => 5,
        }
    }
}

/// Whether `lean` may stand for `own`: the same bindings and 16-bit types, both validated.
fn lean_matches(own: &File, lean: &File) -> bool {
    !own.digest_set && !lean.digest_set && lean.bindings == own.bindings && lean.native_16bit == own.native_16bit
}

/// On an AMD card, for each program [`amd_lean`] names: its build in [`AMD_LEAN_DIR`] (and, where
/// its own has a wide heap's, one in [`AMD_LEAN_WIDE_DIR`]) with the same bindings takes the place
/// of its own build. The own build's other forms (`-Od`, atlas, tile list, counters, GI, promoted)
/// are from the source without the define and are dropped (6f225b641c5b0708 has none). Said per
/// program in the log, as event 984 `amd_lean_replace` and as the black box's meta
/// `shader.amd_lean` (2026-12-25).
fn take_amd_lean(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    let asked = amd_lean();
    if asked.is_empty() {
        return;
    }
    let mut taken = Vec::new();
    for hash in asked {
        let why = 'why: {
            if !AMD_LEAN.contains(&hash.as_str()) {
                break 'why LeanWhy::NotLean;
            }
            let Some(file) = files.get_mut(&(hash.clone(), "compute")) else {
                break 'why LeanWhy::NoReplacement;
            };
            let Some(fname) = file.path.file_name().map(ToOwned::to_owned) else {
                break 'why LeanWhy::NoBuild;
            };
            let Some(mut lean) = load_variant(&dir.join(AMD_LEAN_DIR).join(&fname), file, "AMD register-lean", refused)
            else {
                break 'why LeanWhy::NoBuild;
            };
            if !lean_matches(file, &lean) {
                break 'why LeanWhy::Bindings;
            }
            if let Some(wide) = file.wide.as_deref() {
                let Some(lean_wide) =
                    load_variant(&dir.join(AMD_LEAN_WIDE_DIR).join(&fname), wide, "AMD register-lean wide", refused)
                else {
                    break 'why LeanWhy::NoBuild;
                };
                if !lean_matches(wide, &lean_wide) {
                    break 'why LeanWhy::Bindings;
                }
                lean.wide = Some(Box::new(lean_wide));
            }
            *file = lean;
            LeanWhy::Taken
        };
        let bytes = files.get(&(hash.clone(), "compute")).map_or(0, |f| f.bytes.len() as u64);
        if why == LeanWhy::Taken {
            tracing::info!(
                program = %hash,
                bytes,
                "shader replacements: the register-lean AMD build (amd-lean, the same operations in the same order) runs \
                 in place of the program's own (CMAC_AMD_LEAN_REPLACE)"
            );
            taken.push(hash.clone());
        } else {
            tracing::warn!(
                program = %hash,
                ?why,
                "shader replacements: CMAC_AMD_LEAN_REPLACE names the program but its register-lean build is not taken; \
                 its own build runs"
            );
        }
        if mudskipper_blackbox::running() {
            let program = u64::from_str_radix(hash, 16).unwrap_or(0);
            mudskipper_blackbox::event_with(
                mudskipper_blackbox::EventKind::AmdLeanReplace,
                0,
                mudskipper_blackbox::intern(hash),
                [program, why.code(), bytes, asked.len() as u64],
            );
        }
    }
    mudskipper_blackbox::set_meta(
        "shader.amd_lean",
        &format!("used={} of {} ({})", taken.len(), asked.len(), taken.join(",")),
    );
}

// 2026-12-25. The register-lean builds: off by default and off any card but AMD (where the switch
// is not read), so every NVIDIA run's identity and folder identity are what they were; by hash.
#[cfg(test)]
/// Unset on an AMD card the default names 6f22, one of the lean builds there are (2026-12-27).
#[test]
fn amd_lean_default_is_6f22_and_a_lean_build() {
    assert!(AMD_LEAN.contains(&AMD_LEAN_DEFAULT));
    assert_eq!(amd_lean_for(true, || Some(AMD_LEAN_DEFAULT.to_owned())), Ok(vec![AMD_LEAN_DEFAULT.to_owned()]));
    assert_eq!(amd_lean_for(true, || Some("0".to_owned())), Ok(Vec::new()), "=0 turns it off");
    assert_eq!(amd_lean_for(false, || panic!("not read off AMD")), Ok(Vec::new()));
}

#[test]
fn amd_lean_is_off_by_default_amd_only_and_by_hash() {
    assert_eq!(amd_lean_for(false, || panic!("not read off AMD")), Ok(Vec::new()));
    assert_eq!(amd_lean_for(true, || None), Ok(Vec::new()));
    for off in ["0", "off", "none", " OFF ", ""] {
        assert_eq!(amd_lean_asked(Some(off)), Ok(Vec::new()), "{off:?}");
    }
    for all in ["all", "1", "on", "ALL"] {
        assert_eq!(amd_lean_asked(Some(all)), Ok(vec!["6f225b641c5b0708".to_owned()]), "{all:?}");
    }
    assert_eq!(
        amd_lean_asked(Some("6F225B641C5B0708, 6f225b641c5b0708,0123456789abcdef")),
        Ok(vec!["0123456789abcdef".to_owned(), "6f225b641c5b0708".to_owned()])
    );
    assert!(amd_lean_asked(Some("6f225b64")).is_err());
    assert!(amd_lean_asked(Some("yes")).is_err());
    let codes: Vec<u64> =
        [LeanWhy::Taken, LeanWhy::NotLean, LeanWhy::NoReplacement, LeanWhy::NoBuild, LeanWhy::Bindings]
            .map(LeanWhy::code)
            .into();
    assert_eq!(codes, [1, 2, 3, 4, 5]);
    // Each lean program's source builds its lean form behind the define, the default build without it.
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let text = std::fs::read_to_string(sources.join("water_transmission.hlsli")).unwrap();
    assert_eq!(text.matches("#ifdef CMAC_AMD_LEAN").count(), 1);
    for h in AMD_LEAN {
        let own = std::fs::read_to_string(sources.join(format!("{h}.compute.hlsl"))).unwrap();
        assert!(own.contains("#include \"water_transmission.hlsli\""), "{h}");
    }
}

// 2026-12-25. The build's lean build loads beside the program's own: the same bindings, other bytes.
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_lean_build_loads_beside_the_own_one() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    for h in AMD_LEAN {
        let name = format!("{h}.compute.dxil");
        let (_, own) = load(&root.join(&name)).unwrap();
        let mut refused = 0;
        let lean = load_variant(&root.join(AMD_LEAN_DIR).join(&name), &own, "AMD register-lean", &mut refused)
            .expect("lean build");
        assert_eq!(refused, 0);
        assert!(lean_matches(&own, &lean), "{h}");
        assert_ne!(lean.bytes, own.bytes, "{h}");
        assert!(own.wide.is_none() && !root.join(AMD_LEAN_WIDE_DIR).join(&name).exists(), "{h}");
    }
}
/// 2026-12-25 (cut plan X8 / L-K9). The AMD register-step build of the RaytraceVBuffer replacement
/// (`apps/cmac/build.rs`, the source with `CMAC_AMD_REGS_6D7F`), and its wide heap's. Sites 2 and 5
/// (and 4 and 6) share their hit's fields (instance id, contribution, index, geometry, primitive,
/// triangle copy, object-to-world); the source gave them their miss values (0, `RT_NONE`) at the
/// declaration, so AMD's compiler held those constants in 18 registers through both candidate loops.
/// The build declares them without a value and gives each site's miss values after its query
/// (`if (!hit)`); the second site of a pair runs only when the first missed (`0u == _17128`,
/// `0u == _5537`), so they held those values already. The same values on every path: the DXIL
/// differs only in phi operands (every other instruction, each float operation among them, the
/// same; the gfx1100 ISA has the same float operations by kind). RGA gfx1100: 123 -> 113 VGPRs
/// requested (144 -> 120 allocated, 10 -> 12 waves a SIMD), both heaps.
const AMD_REGS_6D7F: &str = "6d7fe7745ab9c6d8";
const AMD_REGS_6D7F_DIR: &str = "amd-regs-6d7f";
const AMD_REGS_6D7F_WIDE_DIR: &str = "amd-regs-6d7f/heap-2097152";

/// Whether [`AMD_REGS_6D7F`]'s register-step build is taken: on an AMD card with
/// `CMAC_AMD_REGS_6D7F=1` (or `on`); off by default; never on another card, where the switch is
/// not read. Read once.
fn amd_regs_6d7f() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| amd_regs_6d7f_for(crate::hwinfo::amd_card(), || cmac_core::switch::on("CMAC_AMD_REGS_6D7F")))
}

/// [`amd_regs_6d7f`] with the card and the switch given; the switch is read only on an AMD card.
fn amd_regs_6d7f_for(amd: bool, switch: impl FnOnce() -> bool) -> bool {
    amd && switch()
}

/// Whether `regs` may stand for `base`: the same bindings and 16-bit types, both validated.
fn amd_regs_matches(base: &File, regs: &File) -> bool {
    !base.digest_set && !regs.digest_set && regs.bindings == base.bindings && regs.native_16bit == base.native_16bit
}

/// Why [`take_amd_regs_6d7f`] took the build or not (event 990's `why`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Regs6d7f {
    Taken,
    NoBuild,
    Bindings,
    NoReplacement,
}

/// What to do with the program's file, given its build and the build's wide one: take them where
/// the build matches, and the wide build only where the program has a wide one and it matches too
/// (a wide heap without it would run the program's own wide build, so then nothing is taken).
fn amd_regs_choice(base: &File, regs: Option<&File>, wide: Option<Option<&File>>) -> Regs6d7f {
    let Some(regs) = regs else { return Regs6d7f::NoBuild };
    if !amd_regs_matches(base, regs) {
        return Regs6d7f::Bindings;
    }
    match (base.wide.as_deref(), wide) {
        (Some(_), None | Some(None)) => Regs6d7f::NoBuild,
        (Some(bw), Some(Some(w))) if !amd_regs_matches(bw, w) => Regs6d7f::Bindings,
        _ => Regs6d7f::Taken,
    }
}

/// On an AMD card with [`amd_regs_6d7f`]: [`AMD_REGS_6D7F`]'s file takes its register-step build
/// from [`AMD_REGS_6D7F_DIR`] (its wide heap's from [`AMD_REGS_6D7F_WIDE_DIR`]). The other variant
/// builds of the program (native triangles, counters) are from the source without the step and
/// are dropped; its promoted form is kept. Said once in the log, as the meta `shader.amd_regs_6d7f`
/// and as event 990 (2026-12-25).
fn take_amd_regs_6d7f(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    if !amd_regs_6d7f() {
        if crate::hwinfo::amd_card() {
            tracing::info!(
                "shader replacements: CMAC_AMD_REGS_6D7F off (the default), the RaytraceVBuffer replacement's own build"
            );
            mudskipper_blackbox::set_meta("shader.amd_regs_6d7f", "off");
        }
        return;
    }
    let name = format!("{AMD_REGS_6D7F}.compute.dxil");
    let why = match files.get_mut(&(AMD_REGS_6D7F.to_owned(), "compute")) {
        None => Regs6d7f::NoReplacement,
        Some(file) => {
            let regs = load_variant(&dir.join(AMD_REGS_6D7F_DIR).join(&name), file, "AMD register-step", refused);
            let wide = file.wide.as_deref().map(|bw| {
                load_variant(&dir.join(AMD_REGS_6D7F_WIDE_DIR).join(&name), bw, "AMD register-step wide", refused)
            });
            let why = amd_regs_choice(file, regs.as_ref(), wide.as_ref().map(Option::as_ref));
            if why == Regs6d7f::Taken {
                let mut regs = regs.expect("checked");
                regs.wide = wide.flatten().map(Box::new);
                regs.promoted = file.promoted.take();
                *file = regs;
            }
            why
        }
    };
    let taken = why == Regs6d7f::Taken;
    let wide = taken && files.get(&(AMD_REGS_6D7F.to_owned(), "compute")).is_some_and(|f| f.wide.is_some());
    tracing::info!(
        program = AMD_REGS_6D7F,
        taken,
        wide,
        ?why,
        "shader replacements: CMAC_AMD_REGS_6D7F, the RaytraceVBuffer replacement's register-step build \
         (amd-regs-6d7f, the same values; 123 -> 113 VGPRs on gfx1100)"
    );
    mudskipper_blackbox::set_meta("shader.amd_regs_6d7f", &format!("{} ({why:?})", if taken { "used" } else { "not used" }));
    if mudskipper_blackbox::running() {
        let code = match why {
            Regs6d7f::Taken => 1,
            Regs6d7f::NoBuild => 2,
            Regs6d7f::Bindings => 3,
            Regs6d7f::NoReplacement => 4,
        };
        let program = u64::from_str_radix(AMD_REGS_6D7F, 16).expect("hex");
        mudskipper_blackbox::event_with(
            mudskipper_blackbox::EventKind::AmdRegs6d7f,
            0,
            mudskipper_blackbox::intern(AMD_REGS_6D7F),
            [program, u64::from(taken), u64::from(wide), code],
        );
    }
}

/// 2026-12-26 (speed plan sc-gpu-21). The AMD heap-merge build of the RaytraceVBuffer replacement
/// (`apps/cmac/build.rs`, the source with `CMAC_AMD_6D7F_HEAP_MERGE`, without the register step),
/// and its wide heap's: each view a lane indexes by its own heap index read in one waterfall, the
/// same reads and values (`crate::amd_speed::shader_replace`). RGA gfx1100: 101 -> 21 waterfall
/// loops, 123 VGPRs both.
const AMD_HEAP_6D7F_DIR: &str = "amd-heap-6d7f";
const AMD_HEAP_6D7F_WIDE_DIR: &str = "amd-heap-6d7f/heap-2097152";

/// On an AMD card with `CMAC_AMD_6D7F_HEAP_MERGE` ([`crate::amd_speed::shader_replace::heap_merge_6d7f`]):
/// [`AMD_REGS_6D7F`]'s file takes its heap-merge build from [`AMD_HEAP_6D7F_DIR`] (its wide heap's
/// from [`AMD_HEAP_6D7F_WIDE_DIR`]), by the register step's rules ([`amd_regs_choice`]); the other
/// variant builds are dropped and the promoted form kept, as there. Not with `CMAC_AMD_REGS_6D7F`
/// on (one change at a time: that build stays). Off: nothing is read, logged or recorded.
fn take_amd_heap_6d7f(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    use crate::amd_speed::shader_replace::{HeapMerge, heap_merge_6d7f, note_heap_merge};
    if !heap_merge_6d7f() {
        return;
    }
    let name = format!("{AMD_REGS_6D7F}.compute.dxil");
    let why = match files.get_mut(&(AMD_REGS_6D7F.to_owned(), "compute")) {
        _ if amd_regs_6d7f() => HeapMerge::RegsOn,
        None => HeapMerge::NoReplacement,
        Some(file) => {
            let merged = load_variant(&dir.join(AMD_HEAP_6D7F_DIR).join(&name), file, "AMD heap-merge", refused);
            let wide = file.wide.as_deref().map(|bw| {
                load_variant(&dir.join(AMD_HEAP_6D7F_WIDE_DIR).join(&name), bw, "AMD heap-merge wide", refused)
            });
            let why = match amd_regs_choice(file, merged.as_ref(), wide.as_ref().map(Option::as_ref)) {
                Regs6d7f::Taken => HeapMerge::Taken,
                Regs6d7f::NoBuild => HeapMerge::NoBuild,
                Regs6d7f::Bindings => HeapMerge::Bindings,
                Regs6d7f::NoReplacement => HeapMerge::NoReplacement,
            };
            if why == HeapMerge::Taken {
                let mut merged = merged.expect("checked");
                merged.wide = wide.flatten().map(Box::new);
                merged.promoted = file.promoted.take();
                *file = merged;
            }
            why
        }
    };
    let wide = why == HeapMerge::Taken
        && files.get(&(AMD_REGS_6D7F.to_owned(), "compute")).is_some_and(|f| f.wide.is_some());
    note_heap_merge(AMD_REGS_6D7F, why, wide);
}

/// 2026-12-26 (speed plan p09-g1-a). The AMD-only replacement of 2809db6c31de483d
/// (CS_GenerateRayBinOffsets), a program with no replacement in the folder itself: its source is
/// `shaders/amd-raybin/` (not `shaders/replace/`), built only into these two folders
/// (`apps/cmac/build.rs`), so no other card and no run without the switch has it.
const AMD_RAYBIN_DIR: &str = "amd-raybin";
const AMD_RAYBIN_WIDE_DIR: &str = "amd-raybin/heap-2097152";

/// On an AMD card with `CMAC_AMD_RAYBIN_SCAN` ([`crate::amd_speed::shader_replace::raybin_scan`]):
/// 2809's build from [`AMD_RAYBIN_DIR`], with its wide heap's from [`AMD_RAYBIN_WIDE_DIR`], becomes
/// the program's replacement (both or neither: one without its wide build would hold the run to
/// the narrow heap). A replacement already in the folder for it stays. Off: nothing is read,
/// logged or recorded.
fn take_amd_raybin(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    if !crate::amd_speed::shader_replace::raybin_scan() {
        return;
    }
    let (why, wide) = raybin_choice(dir, files, refused, crate::amd_speed::shader_replace::RAYBIN_PROGRAM);
    crate::amd_speed::shader_replace::note_raybin(why, wide);
}

/// 2026-12-27 (the next plan's onewave-4). On an AMD card with `CMAC_AMD_RAYBIN_9D1D` under
/// `CMAC_AMD_RAYBIN_SCAN` ([`crate::amd_speed::shader_replace::raybin_9d1d`]): 9d1d's light
/// one-wave build from [`AMD_RAYBIN_DIR`], with its wide heap's, becomes the program's replacement
/// (both or neither), as 2809's. Off: nothing is read, logged or recorded.
fn take_amd_raybin_9d1d(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    if !crate::amd_speed::shader_replace::raybin_9d1d() {
        return;
    }
    let (why, wide) = raybin_choice(dir, files, refused, crate::amd_speed::shader_replace::RAYBIN_9D1D_PROGRAM);
    crate::amd_speed::shader_replace::note_raybin_9d1d(why, wide);
}

/// The work of [`take_amd_raybin`] (and, 2026-12-27, [`take_amd_raybin_9d1d`]) for `program`,
/// whatever the switch: what became of the build, and whether its wide heap's was taken with it.
fn raybin_choice(
    dir: &Path,
    files: &mut HashMap<(String, &'static str), File>,
    refused: &mut u64,
    program: &str,
) -> (crate::amd_speed::shader_replace::RayBin, bool) {
    use crate::amd_speed::shader_replace::RayBin;
    let key = (program.to_owned(), "compute");
    if files.contains_key(&key) {
        return (RayBin::HasReplacement, false);
    }
    let name = format!("{program}.compute.dxil");
    let (narrow, wide) = (dir.join(AMD_RAYBIN_DIR).join(&name), dir.join(AMD_RAYBIN_WIDE_DIR).join(&name));
    if !narrow.is_file() || !wide.is_file() {
        return (RayBin::NoBuild, false);
    }
    let mut file = match load(&narrow) {
        Ok((loaded, file)) if loaded == key => file,
        Ok(_) => return (RayBin::Refused, false),
        Err(why) => {
            *refused += 1;
            tracing::warn!(file = %narrow.display(), "AMD ray-bin shader replacement refused: {why}");
            return (RayBin::Refused, false);
        }
    };
    let Some(wide) = load_variant(&wide, &file, "AMD ray-bin wide", refused) else {
        return (RayBin::Refused, false);
    };
    file.wide = Some(Box::new(wide));
    files.insert(key, file);
    (RayBin::Taken, true)
}

// 2026-12-26 (p09-g1-a). Off (the default, and on every card that is not AMD's) nothing is taken
// and the folder's identity reads no ray-bin folder, so the files and a warm manifest stay as they
// were; the choice takes both heaps' builds or none.
#[cfg(test)]
#[test]
fn amd_raybin_is_off_by_default_and_takes_both_heaps_or_nothing() {
    use crate::amd_speed::shader_replace::{RAYBIN_PROGRAM, RAYBIN_SCAN, RayBin, raybin_scan, raybin_scan_for};
    assert!(!raybin_scan_for(false, || panic!("not read off AMD")));
    let root = std::env::temp_dir().join(format!("cmac-raybin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(AMD_RAYBIN_WIDE_DIR)).unwrap();
    let mut files = HashMap::new();
    let mut refused = 0;
    // Unset it is an AMD default (2026-12-27): off only where the card is not AMD's, and there
    // nothing is taken.
    if std::env::var_os(RAYBIN_SCAN).is_none() && !crate::amd_speed::amd() {
        assert!(!raybin_scan());
        take_amd_raybin(&root, &mut files, &mut refused);
        assert!(files.is_empty() && refused == 0);
    }
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_PROGRAM), (RayBin::NoBuild, false));
    // One heap's build alone: not taken.
    let name = format!("{RAYBIN_PROGRAM}.compute.dxil");
    std::fs::write(root.join(AMD_RAYBIN_DIR).join(&name), b"no").unwrap();
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_PROGRAM), (RayBin::NoBuild, false));
    // Both, but not containers: refused, nothing taken.
    std::fs::write(root.join(AMD_RAYBIN_WIDE_DIR).join(&name), b"no").unwrap();
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_PROGRAM), (RayBin::Refused, false));
    assert!(files.is_empty() && refused == 1);
    let _ = std::fs::remove_dir_all(&root);
}

// 2026-12-27 (onewave-4). 9d1d's light form: off unless asked (and never off AMD or without the
// scan); its choice takes both heaps' builds or none, under its own name, and leaves 2809's alone.
#[cfg(test)]
#[test]
fn amd_raybin_9d1d_is_off_in_tests_and_takes_both_heaps_or_nothing() {
    use crate::amd_speed::shader_replace::{RAYBIN_9D1D, RAYBIN_9D1D_PROGRAM, RAYBIN_PROGRAM, RayBin, raybin_9d1d};
    let root = std::env::temp_dir().join(format!("cmac-raybin-9d1d-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(AMD_RAYBIN_WIDE_DIR)).unwrap();
    let mut files = HashMap::new();
    let mut refused = 0;
    // Unit tests run on no AMD card, so the default (AMD only, since 2026-12-27) stays off here.
    if std::env::var_os(RAYBIN_9D1D).is_none() && !crate::amd_speed::amd() {
        assert!(!raybin_9d1d());
        take_amd_raybin_9d1d(&root, &mut files, &mut refused);
        assert!(files.is_empty() && refused == 0);
    }
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_9D1D_PROGRAM), (RayBin::NoBuild, false));
    let name = format!("{RAYBIN_9D1D_PROGRAM}.compute.dxil");
    std::fs::write(root.join(AMD_RAYBIN_DIR).join(&name), b"no").unwrap();
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_9D1D_PROGRAM), (RayBin::NoBuild, false));
    std::fs::write(root.join(AMD_RAYBIN_WIDE_DIR).join(&name), b"no").unwrap();
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_9D1D_PROGRAM), (RayBin::Refused, false));
    assert!(files.is_empty() && refused == 1);
    // 9d1d's files are not 2809's build.
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_PROGRAM), (RayBin::NoBuild, false));
    let _ = std::fs::remove_dir_all(&root);
}

// 2026-12-26 (p09-g1-a). The app build's outputs: the ray-bin builds load, with the wide heap's,
// and the folder's own set has no 2809 (so every card without the switch runs the translation).
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_raybin_builds_load_and_stay_out_of_the_own_set() {
    use crate::amd_speed::shader_replace::{RAYBIN_PROGRAM, RayBin};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let name = format!("{RAYBIN_PROGRAM}.compute.dxil");
    assert!(!root.join(&name).exists() && !root.join("heap-2097152").join(&name).exists());
    let mut files = HashMap::new();
    let mut refused = 0;
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, RAYBIN_PROGRAM), (RayBin::Taken, true));
    assert_eq!(refused, 0);
    let file = &files[&(RAYBIN_PROGRAM.to_owned(), "compute")];
    assert!(file.wide.is_some() && !file.native_16bit);
    // (2026-12-27, onewave-4: 9d1d's light form loads the same way, and is not in the own set.)
    let p = crate::amd_speed::shader_replace::RAYBIN_9D1D_PROGRAM;
    assert!(!root.join(format!("{p}.compute.dxil")).exists());
    assert_eq!(raybin_choice(&root, &mut files, &mut refused, p), (RayBin::Taken, true));
    assert_eq!(refused, 0);
    assert!(files[&(p.to_owned(), "compute")].wide.is_some());
}

/// 2026-12-26 (speed plan p05-s3). The AMD-only hand program for 39f0e9aeb156a61c (the big ray
/// program), which has no replacement in the folder itself: its source is `shaders/amd-39f0/`
/// (not `shaders/replace/`), built only into these two folders (`apps/cmac/build.rs`), so no other
/// card and no run without the switch has it.
const AMD_39F0_DIR: &str = "amd-39f0";
const AMD_39F0_WIDE_DIR: &str = "amd-39f0/heap-2097152";

/// On an AMD card with `CMAC_AMD_39F0_HAND` ([`crate::amd_speed::shader_replace::hand_39f0`]):
/// 39f0's build from [`AMD_39F0_DIR`], with its wide heap's from [`AMD_39F0_WIDE_DIR`], becomes the
/// program's replacement (both or neither: one without its wide build would hold the run to the
/// narrow heap). A replacement already in the folder for it stays, and nothing is taken while a
/// translator route for 39f0 is on (one change at a time; such a route can also change the
/// interface the build is checked against). Off: nothing is read, logged or recorded.
fn take_amd_39f0(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    use crate::amd_speed::shader_replace::{Hand39f0, hand_39f0, hand_39f0_translator_route, note_hand_39f0};
    if !hand_39f0() {
        return;
    }
    if let Some(route) = hand_39f0_translator_route() {
        note_hand_39f0(Hand39f0::TranslatorRoute, false, Some(route));
        return;
    }
    let (why, wide) = hand_39f0_choice(dir, files, refused);
    note_hand_39f0(why, wide, None);
}

/// The work of [`take_amd_39f0`], whatever the switch and the routes: what became of the build,
/// and whether its wide heap's was taken with it.
fn hand_39f0_choice(
    dir: &Path,
    files: &mut HashMap<(String, &'static str), File>,
    refused: &mut u64,
) -> (crate::amd_speed::shader_replace::Hand39f0, bool) {
    use crate::amd_speed::shader_replace::{HAND_39F0_PROGRAM, Hand39f0};
    let key = (HAND_39F0_PROGRAM.to_owned(), "compute");
    if files.contains_key(&key) {
        return (Hand39f0::HasReplacement, false);
    }
    let name = format!("{HAND_39F0_PROGRAM}.compute.dxil");
    let (narrow, wide) = (dir.join(AMD_39F0_DIR).join(&name), dir.join(AMD_39F0_WIDE_DIR).join(&name));
    if !narrow.is_file() || !wide.is_file() {
        return (Hand39f0::NoBuild, false);
    }
    let mut file = match load(&narrow) {
        Ok((loaded, file)) if loaded == key => file,
        Ok(_) => return (Hand39f0::Refused, false),
        Err(why) => {
            *refused += 1;
            tracing::warn!(file = %narrow.display(), "AMD 39f0 hand program refused: {why}");
            return (Hand39f0::Refused, false);
        }
    };
    let Some(wide) = load_variant(&wide, &file, "AMD 39f0 hand wide", refused) else {
        return (Hand39f0::Refused, false);
    };
    file.wide = Some(Box::new(wide));
    files.insert(key, file);
    (Hand39f0::Taken, true)
}

/// 2026-12-28 (the to-do list's X16). The composite 7c649c422f6208e4's own builds with dxc's
/// precise mark taken off their FMads (`apps/cmac/build.rs` `fused_copy`), and its wide heap's.
const AMD_FMA_7C64_DIR: &str = "amd-fma-7c64";
const AMD_FMA_7C64_WIDE_DIR: &str = "amd-fma-7c64/heap-2097152";

/// On an AMD card with `CMAC_AMD_COMPOSITE_FMA` ([`crate::amd_speed::shader_replace::composite_fma`]):
/// the composite's file takes its fused build from [`AMD_FMA_7C64_DIR`] (its wide heap's from
/// [`AMD_FMA_7C64_WIDE_DIR`]; both or neither where the program has a wide build). The fused build
/// carries the program's views, interface (the colour table's guard), promoted form and host-zero
/// form (NVIDIA's, never read on AMD). Off: nothing is read, logged or recorded.
fn take_amd_composite_fma(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    use crate::amd_speed::shader_replace::{composite_fma, note_composite_fma};
    if !composite_fma() {
        return;
    }
    let (why, wide) = composite_fma_choice(dir, files, refused);
    note_composite_fma(why, wide);
}

/// The work of [`take_amd_composite_fma`], whatever the switch: what became of the build, and
/// whether a wide heap's build was taken with it.
fn composite_fma_choice(
    dir: &Path,
    files: &mut HashMap<(String, &'static str), File>,
    refused: &mut u64,
) -> (crate::amd_speed::shader_replace::CompositeFma, bool) {
    use crate::amd_speed::shader_replace::{COMPOSITE_FMA_PROGRAM, CompositeFma};
    let Some(file) = files.get_mut(&(COMPOSITE_FMA_PROGRAM.to_owned(), "pixel")) else {
        return (CompositeFma::NoReplacement, false);
    };
    let name = format!("{COMPOSITE_FMA_PROGRAM}.pixel.dxil");
    let (narrow, wide) = (dir.join(AMD_FMA_7C64_DIR).join(&name), dir.join(AMD_FMA_7C64_WIDE_DIR).join(&name));
    if !narrow.is_file() || (file.wide.is_some() && !wide.is_file()) {
        return (CompositeFma::NoBuild, false);
    }
    let Some(mut fused) = load_variant(&narrow, file, "AMD composite fused", refused) else {
        return (CompositeFma::Refused, false);
    };
    if !amd_regs_matches(file, &fused) {
        *refused += 1;
        tracing::warn!(file = %narrow.display(), "AMD composite fused build refused: its bindings or 16-bit use differ");
        return (CompositeFma::Refused, false);
    }
    if let Some(bw) = file.wide.as_deref() {
        let Some(w) = load_variant(&wide, bw, "AMD composite fused wide", refused) else {
            return (CompositeFma::Refused, false);
        };
        if !amd_regs_matches(bw, &w) {
            *refused += 1;
            tracing::warn!(file = %wide.display(), "AMD composite fused wide build refused: its bindings or 16-bit use differ");
            return (CompositeFma::Refused, false);
        }
        fused.wide = Some(Box::new(w));
    }
    let taken_wide = fused.wide.is_some();
    fused.promoted = file.promoted.take();
    fused.zero = file.zero.take();
    *file = fused;
    (CompositeFma::Taken, taken_wide)
}

/// 2026-12-28 (translator plan phase 3, `crate::amd_speed::shader_replace::hand`). The generic AMD
/// hand programs: sources in `shaders/amd-hand/` (`<hash>.<stage>.hlsl`, optional `.views` /
/// `.interface` beside them), built for both heaps into these two folders (`apps/cmac/build.rs`)
/// with their sidecars copied beside each build; never in the folder's own set.
const AMD_HAND_DIR: &str = "amd-hand";
const AMD_HAND_WIDE_DIR: &str = "amd-hand/heap-2097152";

/// The hand programs taken in this run (hash, stage): set once at the folder's reading, only on an
/// AMD card with `CMAC_AMD_HAND`; unset (one load) on every other run.
static HAND_TAKEN: OnceLock<Vec<(String, &'static str)>> = OnceLock::new();

/// Whether program `hash` of `stage` runs its hand build (`CMAC_AMD_HAND`).
fn hand_taken(hash: &str, stage: &str) -> bool {
    HAND_TAKEN.get().is_some_and(|taken| taken.iter().any(|(h, s)| h == hash && *s == stage))
}

/// On an AMD card with `CMAC_AMD_HAND` ([`crate::amd_speed::shader_replace::hand::hand`]): each
/// build in [`AMD_HAND_DIR`] the switch names (or all) becomes its program's replacement, with its
/// wide heap's build ([`AMD_HAND_WIDE_DIR`], both or neither), in place of the folder's own where
/// there is one. Said per program (log, event 733, meta `amd.hand`). Off: nothing is read, logged
/// or recorded.
fn take_amd_hand(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    use crate::amd_speed::shader_replace::hand;
    let ask = hand::hand();
    if ask.is_off() {
        return;
    }
    let outcomes = hand_choice(dir, ask, files, refused);
    let taken = outcomes
        .iter()
        .filter(|o| o.why == hand::Why::Taken)
        .map(|o| (o.hash.clone(), o.stage))
        .collect();
    let _ = HAND_TAKEN.set(taken);
    hand::note(ask, &outcomes);
}

/// The hand builds' names in `dir`'s [`AMD_HAND_DIR`] (hash, stage), sorted.
fn hand_builds(dir: &Path) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = std::fs::read_dir(dir.join(AMD_HAND_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().to_str().and_then(|n| key(n, ".dxil")).map(|(h, s, _)| (h, s)))
        .collect();
    out.sort();
    out
}

/// The work of [`take_amd_hand`], whatever the switch and the card: what became of each program
/// asked for.
fn hand_choice(
    dir: &Path,
    ask: &crate::amd_speed::shader_replace::hand::Ask,
    files: &mut HashMap<(String, &'static str), File>,
    refused: &mut u64,
) -> Vec<crate::amd_speed::shader_replace::hand::Outcome> {
    use crate::amd_speed::shader_replace::hand::{Ask, Outcome, Why};
    let builds = hand_builds(dir);
    let mut outcomes = Vec::new();
    if let Ask::List(list) = ask {
        for h in list.iter().filter(|h| !builds.iter().any(|(b, _)| b == *h)) {
            outcomes.push(Outcome { hash: h.clone(), stage: "", why: Why::NotInFolder, wide: false, over: false, blake: 0, more: String::new() });
        }
    }
    for (hash, stage) in builds.into_iter().filter(|(h, _)| ask.takes(h)) {
        let mut o = Outcome { hash: hash.clone(), stage, why: Why::Refused, wide: false, over: false, blake: 0, more: String::new() };
        let name = format!("{hash}.{stage}");
        let (narrow, wide) = (dir.join(AMD_HAND_DIR).join(format!("{name}.dxil")), dir.join(AMD_HAND_WIDE_DIR).join(format!("{name}.dxil")));
        if !wide.is_file() {
            o.why = Why::NoBuild;
            outcomes.push(o);
            continue;
        }
        let mut file = match load(&narrow) {
            Ok((_, file)) => file,
            Err(why) => {
                *refused += 1;
                o.more = format!("{}: {why}", narrow.display());
                outcomes.push(o);
                continue;
            }
        };
        // The sidecars, in the folder's formats ([`views`], [`read_interface`]).
        let views_path = dir.join(AMD_HAND_DIR).join(format!("{name}.views"));
        if views_path.is_file() {
            match views(&views_path) {
                Ok((v, heap)) => {
                    file.views = v;
                    file.heap = heap;
                }
                Err(why) => {
                    *refused += 1;
                    o.more = format!("{}: {why}", views_path.display());
                    outcomes.push(o);
                    continue;
                }
            }
        }
        let interface_path = dir.join(AMD_HAND_DIR).join(format!("{name}.interface"));
        if interface_path.is_file() {
            match read_interface(&interface_path) {
                Ok(i) => file.interface = Some(i),
                Err(why) => {
                    *refused += 1;
                    o.more = format!("{}: {why}", interface_path.display());
                    outcomes.push(o);
                    continue;
                }
            }
        }
        let Some(w) = load_variant(&wide, &file, "AMD hand wide", refused) else {
            o.more = format!("{}: its wide heap's build does not load", wide.display());
            outcomes.push(o);
            continue;
        };
        file.wide = Some(Box::new(w));
        o.blake = u32::from_le_bytes(blake3::hash(&file.bytes).as_bytes()[..4].try_into().expect("4 bytes"));
        o.over = files.insert((hash, stage), file).is_some();
        o.why = Why::Taken;
        o.wide = true;
        outcomes.push(o);
    }
    outcomes
}

// 2026-12-28 (translator plan phase 3). Off (the default, and on every card that is not AMD's)
// nothing is taken and the folder's identity reads no amd-hand folder; the choice takes both heaps'
// builds or none, by name or all, reads the sidecars, refuses what does not load, and takes the
// place of the folder's own replacement.
#[cfg(test)]
#[test]
fn amd_hand_is_off_by_default_and_takes_both_heaps_or_nothing() {
    use crate::amd_speed::shader_replace::hand::{Ask, HAND, Why, hand};
    let root = std::env::temp_dir().join(format!("cmac-amd-hand-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    if std::env::var_os(HAND).is_none() {
        assert!(hand().is_off());
        let before = folder_identity(&root);
        std::fs::create_dir_all(root.join(AMD_HAND_WIDE_DIR)).unwrap();
        std::fs::write(root.join(AMD_HAND_DIR).join("0873f80dd84a3c5c.compute.dxil"), b"x").unwrap();
        assert_eq!(folder_identity(&root), before);
        let mut files = HashMap::new();
        let mut refused = 0;
        take_amd_hand(&root, &mut files, &mut refused);
        assert!(files.is_empty() && refused == 0 && HAND_TAKEN.get().is_none());
        assert!(!hand_taken("0873f80dd84a3c5c", "compute"));
    }
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(AMD_HAND_WIDE_DIR)).unwrap();
    let (a, b) = ("0873f80dd84a3c5c", "39f0e9aeb156a61c");
    let mut files = HashMap::new();
    let mut refused = 0;
    // Nothing in the folder: a named program is not in it; `all` has nothing to say.
    let list = Ask::List(vec![a.to_owned()]);
    let got = hand_choice(&root, &list, &mut files, &mut refused);
    assert_eq!(got.iter().map(|o| o.why).collect::<Vec<_>>(), [Why::NotInFolder]);
    assert!(hand_choice(&root, &Ask::All, &mut files, &mut refused).is_empty());
    // The narrow build alone: not taken.
    std::fs::write(root.join(AMD_HAND_DIR).join(format!("{a}.compute.dxil")), b"no").unwrap();
    std::fs::write(root.join(AMD_HAND_DIR).join(format!("{b}.pixel.dxil")), b"no").unwrap();
    std::fs::write(root.join(AMD_HAND_DIR).join("README.md"), b"names nothing").unwrap();
    let got = hand_choice(&root, &list, &mut files, &mut refused);
    assert_eq!(got.iter().map(|o| (o.stage, o.why)).collect::<Vec<_>>(), [("compute", Why::NoBuild)]);
    // Both, not containers: refused (with the file named), nothing taken; `all` asks for both programs.
    std::fs::write(root.join(AMD_HAND_WIDE_DIR).join(format!("{a}.compute.dxil")), b"no").unwrap();
    let got = hand_choice(&root, &Ask::All, &mut files, &mut refused);
    assert_eq!(got.iter().map(|o| (o.hash.as_str(), o.why)).collect::<Vec<_>>(), [(a, Why::Refused), (b, Why::NoBuild)]);
    assert!(got[0].more.contains(&format!("{a}.compute.dxil")));
    assert!(files.is_empty() && refused == 1);
    // A list that names neither: nothing asked, nothing read.
    assert!(hand_choice(&root, &Ask::List(vec!["0000000000000001".to_owned()]), &mut files, &mut refused)[0].why == Why::NotInFolder);
    assert_eq!(hand_builds(&root), [(a.to_owned(), "compute"), (b.to_owned(), "pixel")]);
    let _ = std::fs::remove_dir_all(&root);
}

// 2026-12-28 (translator plan phase 3). The app build's outputs (whatever the helpers put in
// `shaders/amd-hand/`): every hand build loads with its wide heap's and its sidecars, and none is
// in the folder's own set by its folder (they are read only from `amd-hand/`).
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_hand_builds_load_with_both_heaps() {
    use crate::amd_speed::shader_replace::hand::{Ask, Why};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let mut files = HashMap::new();
    let mut refused = 0;
    for o in hand_choice(&root, &Ask::All, &mut files, &mut refused) {
        assert_eq!(o.why, Why::Taken, "{o:?}");
    }
    assert_eq!(refused, 0);
}

// 2026-12-28 (X16). Off (the default, and on every card that is not AMD's) nothing is taken and the
// folder's identity reads no amd-fma-7c64 folder; the choice swaps only a replacement the folder
// has, takes both heaps' builds or none, and refuses a file that is not a container.
#[cfg(test)]
#[test]
fn amd_composite_fma_is_off_by_default_and_takes_both_heaps_or_nothing() {
    use crate::amd_speed::shader_replace::{COMPOSITE_FMA, COMPOSITE_FMA_PROGRAM, CompositeFma, composite_fma};
    let root = std::env::temp_dir().join(format!("cmac-fma-7c64-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    if std::env::var_os(COMPOSITE_FMA).is_none() {
        assert!(!composite_fma());
        let before = folder_identity(&root);
        std::fs::create_dir_all(root.join(AMD_FMA_7C64_WIDE_DIR)).unwrap();
        std::fs::write(root.join(AMD_FMA_7C64_DIR).join("x.dxil"), b"x").unwrap();
        assert_eq!(folder_identity(&root), before);
        let mut files = HashMap::new();
        let mut refused = 0;
        take_amd_composite_fma(&root, &mut files, &mut refused);
        assert!(files.is_empty() && refused == 0);
    }
    std::fs::create_dir_all(root.join(AMD_FMA_7C64_WIDE_DIR)).unwrap();
    let mut files = HashMap::new();
    let mut refused = 0;
    assert_eq!(composite_fma_choice(&root, &mut files, &mut refused), (CompositeFma::NoReplacement, false));
    let own = |bytes: Vec<u8>| File {
        path: PathBuf::from("own.dxil"),
        bytes,
        digest_set: false,
        bindings: Vec::new(),
        native_16bit: false,
        views: Vec::new(),
        heap: false,
        interface: None,
        wide: None,
        gi: None,
        od: None,
        atlas: None,
        tiles: None,
        counted: None,
        promoted: None,
        zero: None,
        wide_tiles: None,
        native: None,
    };
    let mut base = own(vec![7]);
    base.wide = Some(Box::new(own(vec![8])));
    files.insert((COMPOSITE_FMA_PROGRAM.to_owned(), "pixel"), base);
    assert_eq!(composite_fma_choice(&root, &mut files, &mut refused), (CompositeFma::NoBuild, false));
    // The narrow build alone, while the program has a wide one: not taken.
    let name = format!("{COMPOSITE_FMA_PROGRAM}.pixel.dxil");
    std::fs::write(root.join(AMD_FMA_7C64_DIR).join(&name), b"no").unwrap();
    assert_eq!(composite_fma_choice(&root, &mut files, &mut refused), (CompositeFma::NoBuild, false));
    // Both, but not containers: refused, the program's own build stays.
    std::fs::write(root.join(AMD_FMA_7C64_WIDE_DIR).join(&name), b"no").unwrap();
    assert_eq!(composite_fma_choice(&root, &mut files, &mut refused), (CompositeFma::Refused, false));
    assert_eq!(refused, 1);
    assert_eq!(files[&(COMPOSITE_FMA_PROGRAM.to_owned(), "pixel")].bytes, [7u8]);
    let _ = std::fs::remove_dir_all(&root);
}

// 2026-12-28 (X16). The app build's outputs: the fused builds load for both heaps, with the same
// bindings and 16-bit use as the composite's own, and differ from them in bytes.
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_composite_fma_builds_load_and_match_the_own_builds() {
    use crate::amd_speed::shader_replace::{COMPOSITE_FMA_PROGRAM, CompositeFma};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let name = format!("{COMPOSITE_FMA_PROGRAM}.pixel.dxil");
    let (_, mut own) = load(&root.join(&name)).expect("the composite's own build");
    let mut refused = 0;
    own.wide = Some(Box::new(load_variant(&root.join("heap-2097152").join(&name), &own, "wide", &mut refused).expect("wide")));
    let own_bytes = (own.bytes.clone(), own.wide.as_ref().unwrap().bytes.clone());
    let mut files = HashMap::new();
    files.insert((COMPOSITE_FMA_PROGRAM.to_owned(), "pixel"), own);
    assert_eq!(composite_fma_choice(&root, &mut files, &mut refused), (CompositeFma::Taken, true));
    assert_eq!(refused, 0);
    let file = &files[&(COMPOSITE_FMA_PROGRAM.to_owned(), "pixel")];
    assert!(file.bytes != own_bytes.0 && file.wide.as_ref().unwrap().bytes != own_bytes.1);
    assert!(!file.digest_set && !file.wide.as_ref().unwrap().digest_set, "the step writes the container's hash");
}

// 2026-12-26 (p05-s3). Off (the default, and on every card that is not AMD's) nothing is taken and
// the folder's identity reads no 39f0 folder, so the files and a warm manifest stay as they were;
// the choice takes both heaps' builds or none, and leaves a replacement already in the folder.
#[cfg(test)]
#[test]
fn amd_39f0_is_off_by_default_and_takes_both_heaps_or_nothing() {
    use crate::amd_speed::shader_replace::{HAND_39F0, HAND_39F0_PROGRAM, Hand39f0, hand_39f0, hand_39f0_for};
    assert!(!hand_39f0_for(false, || panic!("not read off AMD")));
    let root = std::env::temp_dir().join(format!("cmac-hand-39f0-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(AMD_39F0_WIDE_DIR)).unwrap();
    let mut files = HashMap::new();
    let mut refused = 0;
    // Unset it is an AMD default (2026-12-27): the off case is another card's.
    if std::env::var_os(HAND_39F0).is_none() && !crate::amd_speed::amd() {
        assert!(!hand_39f0());
        take_amd_39f0(&root, &mut files, &mut refused);
        assert!(files.is_empty() && refused == 0);
    }
    assert_eq!(hand_39f0_choice(&root, &mut files, &mut refused), (Hand39f0::NoBuild, false));
    // One heap's build alone: not taken.
    let name = format!("{HAND_39F0_PROGRAM}.compute.dxil");
    std::fs::write(root.join(AMD_39F0_DIR).join(&name), b"no").unwrap();
    assert_eq!(hand_39f0_choice(&root, &mut files, &mut refused), (Hand39f0::NoBuild, false));
    // Both, but not containers: refused, nothing taken.
    std::fs::write(root.join(AMD_39F0_WIDE_DIR).join(&name), b"no").unwrap();
    assert_eq!(hand_39f0_choice(&root, &mut files, &mut refused), (Hand39f0::Refused, false));
    assert!(files.is_empty() && refused == 1);
    // A replacement already in the folder for it stays, untouched, and nothing more is read.
    let own = File {
        path: PathBuf::from("own.dxil"),
        bytes: vec![7],
        digest_set: false,
        bindings: Vec::new(),
        native_16bit: false,
        views: Vec::new(),
        heap: false,
        interface: None,
        wide: None,
        gi: None,
        od: None,
        atlas: None,
        tiles: None,
        counted: None,
        promoted: None,
        zero: None,
        wide_tiles: None,
        native: None,
    };
    files.insert((HAND_39F0_PROGRAM.to_owned(), "compute"), own);
    assert_eq!(hand_39f0_choice(&root, &mut files, &mut refused), (Hand39f0::HasReplacement, false));
    assert_eq!(files[&(HAND_39F0_PROGRAM.to_owned(), "compute")].bytes, [7u8]);
    assert_eq!(refused, 1);
    let _ = std::fs::remove_dir_all(&root);
}

// 2026-12-26 (p05-s3). With the switch unset the folder's identity reads no 39f0 folder (its files
// change nothing), and on a card that is not AMD's the switch is not read at all.
#[cfg(test)]
#[test]
fn amd_39f0_off_leaves_the_identity_alone() {
    use crate::amd_speed::shader_replace::{HAND_39F0, HAND_39F0_PROGRAM, hand_39f0, hand_39f0_for};
    assert!(!hand_39f0_for(false, || panic!("not read off AMD")));
    // Unset it is an AMD default (2026-12-27): the off case is another card's.
    if std::env::var_os(HAND_39F0).is_none() && !crate::amd_speed::amd() {
        assert!(!hand_39f0());
        let root = std::env::temp_dir().join(format!("cmac-hand-39f0-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let before = folder_identity(&root);
        std::fs::create_dir_all(root.join(AMD_39F0_WIDE_DIR)).unwrap();
        let name = format!("{HAND_39F0_PROGRAM}.compute.dxil");
        std::fs::write(root.join(AMD_39F0_DIR).join(&name), b"x").unwrap();
        std::fs::write(root.join(AMD_39F0_WIDE_DIR).join(&name), b"y").unwrap();
        assert_eq!(folder_identity(&root), before);
        let _ = std::fs::remove_dir_all(&root);
    }
}

// 2026-12-26 (p05-s3). The app build's outputs: the 39f0 builds load, with the wide heap's, with no
// native 16-bit use, and the folder's own set has no 39f0 (so every card without the switch runs
// the translation).
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_39f0_builds_load_and_stay_out_of_the_own_set() {
    use crate::amd_speed::shader_replace::{HAND_39F0_PROGRAM, Hand39f0};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let name = format!("{HAND_39F0_PROGRAM}.compute.dxil");
    assert!(!root.join(&name).exists() && !root.join("heap-2097152").join(&name).exists());
    let mut files = HashMap::new();
    let mut refused = 0;
    assert_eq!(hand_39f0_choice(&root, &mut files, &mut refused), (Hand39f0::Taken, true));
    assert_eq!(refused, 0);
    let file = &files[&(HAND_39F0_PROGRAM.to_owned(), "compute")];
    assert!(file.wide.is_some() && !file.native_16bit);
}

// 2026-12-25. The register-step build: on an AMD card only, with the switch, never read off AMD;
// the source keeps the step behind its define (so the program's own builds are what they were).
#[cfg(test)]
#[test]
fn amd_regs_6d7f_is_amd_only_and_off_by_default() {
    assert!(!amd_regs_6d7f_for(false, || panic!("not read off AMD")));
    assert!(!amd_regs_6d7f_for(true, || false));
    assert!(amd_regs_6d7f_for(true, || true));
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../shaders/replace/{AMD_REGS_6D7F}.compute.hlsl")),
    )
    .unwrap();
    assert_eq!(text.matches("#ifdef CMAC_AMD_REGS_6D7F").count(), 6);
    // Each site of the two pairs gives the miss values after its query.
    for hit in ["rq2_hit", "rq5_hit", "rq4_hit", "rq6_hit"] {
        assert_eq!(text.matches(&format!("if (!{hit}) {{")).count(), 1, "{hit}");
    }
}

#[cfg(test)]
#[test]
fn amd_regs_6d7f_takes_its_build_only_where_it_matches() {
    let file = |bytes: u8, digest_set: bool| File {
        path: PathBuf::from("x.dxil"),
        bytes: vec![bytes],
        digest_set,
        bindings: Vec::new(),
        native_16bit: false,
        views: Vec::new(),
        heap: false,
        interface: None,
        wide: None,
        gi: None,
        od: None,
        atlas: None,
        tiles: None,
        counted: None,
        promoted: None,
        zero: None,
        wide_tiles: None,
        native: None,
    };
    let base = file(1, false);
    assert_eq!(amd_regs_choice(&base, None, None), Regs6d7f::NoBuild);
    assert_eq!(amd_regs_choice(&base, Some(&file(2, true)), None), Regs6d7f::Bindings);
    assert_eq!(amd_regs_choice(&base, Some(&file(2, false)), None), Regs6d7f::Taken);
    let mut wide_base = file(1, false);
    wide_base.wide = Some(Box::new(file(3, false)));
    assert_eq!(amd_regs_choice(&wide_base, Some(&file(2, false)), Some(None)), Regs6d7f::NoBuild);
    assert_eq!(amd_regs_choice(&wide_base, Some(&file(2, false)), Some(Some(&file(4, true)))), Regs6d7f::Bindings);
    assert_eq!(amd_regs_choice(&wide_base, Some(&file(2, false)), Some(Some(&file(4, false)))), Regs6d7f::Taken);
}

// 2026-12-25. The build's register-step builds, both heaps, load beside the program's own: the
// same bindings, other bytes.
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_regs_6d7f_builds_load_beside_the_program_s_own() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let name = format!("{AMD_REGS_6D7F}.compute.dxil");
    for (own, regs) in [
        (root.clone(), root.join(AMD_REGS_6D7F_DIR)),
        (root.join("heap-2097152"), root.join(AMD_REGS_6D7F_WIDE_DIR)),
    ] {
        let (_, base) = load(&own.join(&name)).unwrap();
        let mut refused = 0;
        let r = load_variant(&regs.join(&name), &base, "AMD register-step", &mut refused).expect("register-step build");
        assert_eq!(refused, 0);
        assert!(amd_regs_matches(&base, &r));
        assert_ne!(r.bytes, base.bytes);
    }
}

// 2026-12-26 (sc-gpu-21). The build's heap-merge builds, both heaps, load beside the program's
// own: the same bindings and 16-bit types (so `take_amd_heap_6d7f` takes them), other bytes.
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements"]
fn amd_heap_6d7f_builds_load_beside_the_program_s_own() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let name = format!("{AMD_REGS_6D7F}.compute.dxil");
    for (own, merged) in [
        (root.clone(), root.join(AMD_HEAP_6D7F_DIR)),
        (root.join("heap-2097152"), root.join(AMD_HEAP_6D7F_WIDE_DIR)),
    ] {
        let (_, base) = load(&own.join(&name)).unwrap();
        let mut refused = 0;
        let m = load_variant(&merged.join(&name), &base, "AMD heap-merge", &mut refused).expect("heap-merge build");
        assert_eq!(refused, 0);
        assert!(amd_regs_matches(&base, &m));
        assert_ne!(m.bytes, base.bytes);
    }
}

// 2026-12-26 (sc-gpu-21). Off (the default, and on every card that is not AMD's) the folder's
// identity reads no heap-merge folder, so a warm manifest made before stays valid.
#[cfg(test)]
#[test]
fn amd_heap_6d7f_off_leaves_the_identity_alone() {
    assert!(!crate::amd_speed::shader_replace::heap_merge_6d7f_for(false, || panic!("not read off AMD")));
    if std::env::var_os(crate::amd_speed::shader_replace::HEAP_MERGE_6D7F).is_none() {
        assert!(!crate::amd_speed::shader_replace::heap_merge_6d7f());
    }
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) a3afc7a, v0.6.1 ("Restore nightclub lighting", its
/// issues #663 and #675), 2026-12-12: the volumetric froxel light-march replacement this tree took in
/// round 6 (vodka c0014e1, OceanDrive's shader, `shaders/replace/6697dff15287e544.compute.hlsl`) leaves
/// bright blocks in nightclub fog, and vodka 0.6.1 retires it (its `RETIRED` list), so the title's own
/// program, as translated, runs again. That changes the picture, so here it waits behind a switch that
/// starts off: `CMAC_RETIRE_LOCAL_LIGHT_MARCH=1` (or `on`, `true`, `yes`) retires it as vodka does;
/// unset (or anything else), the replacement stays in use as before. The shader file itself stays.
/// Not Darner-credited code: the replacement is OceanDrive's, the translation the layer's.
const LOCAL_LIGHT_MARCH: &str = "6697dff15287e544";

/// Whether `CMAC_RETIRE_LOCAL_LIGHT_MARCH` retires [`LOCAL_LIGHT_MARCH`] (read once; 2026-12-12).
fn local_light_march_retired() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = retire_asked(std::env::var("CMAC_RETIRE_LOCAL_LIGHT_MARCH").ok().as_deref());
        if on {
            tracing::info!(
                hash = LOCAL_LIGHT_MARCH,
                "shader replacements: the local-light march is retired, the title's own program runs \
                 (CMAC_RETIRE_LOCAL_LIGHT_MARCH, vodka 0.6.1's nightclub fog fix)"
            );
        }
        on
    })
}

/// Whether a `CMAC_RETIRE_LOCAL_LIGHT_MARCH` value asks for the retirement: `1`, `on`, `true` or
/// `yes` in any case, the spaces and quotes around it left out (2026-12-12).
fn retire_asked(value: Option<&str>) -> bool {
    value
        .map(|v| v.trim().trim_matches('"').trim())
        .is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|on| v.eq_ignore_ascii_case(on)))
}

/// Whether program `hash` of `stage` is the retired [`LOCAL_LIGHT_MARCH`] with `retire` asked: its
/// compute program only, by the whole hash, as vodka's `retired` matches whole names (2026-12-12).
fn retired_for(hash: &str, stage: &str, retire: bool) -> bool {
    retire && stage == "compute" && hash.eq_ignore_ascii_case(LOCAL_LIGHT_MARCH)
}

/// 2026-12-22. From vodka (skuza-oss/vodka, GPL-3.0-or-later) `crates/larp-gpu/src/retired_shaders.rs`
/// (2c10381): hand-written
/// replacements of graphics programs that are not used any more. Each reads the addresses of its
/// tables, and its material's place, from user data at rows it names (`ud[2]`, `ud[3]`). NVIDIA
/// drivers can answer such a read with an older draw's values
/// (`cmac_shader::emit::USER_ZERO`; LarpCity #2811), by vodka's notes more often the longer a
/// session runs: the object's textures are then another object's or none, so whole props, faces
/// and clothes are black, one flat colour or flashing, while the decals on them stay right. The
/// translations add the host's zero to those rows.
///
/// vodka retired its thirteen for that (its issues #31, #63, #80, #109, #123). Eight of them came
/// into this tree on 2026-12-20 with tequila's shaders (c11eb66) and shipped in 2.1.0 to 2.1.3.
/// The four meshes at the end are vodka's retirement of 0.4.9 (vertex explosions on foliage).
/// All stand here by name, as in vodka, so that a file left in a folder is not used either. The
/// sources stay for `CMAC_STALE_ROW_FIXES=0`, which brings them back to compare.
///
/// (2026-12-22, later that day. c3f65a5eb6b8cbb3, which vodka's pull request #3920 by Franco
/// Soto Alva retires (not merged on this day), is not in this list: vodka 0.8.1 and 0.9.0-rc.4
/// still have its replacement and do not retire it, and this tree has run it since it has the
/// engine (1.4.1), so that program's translation has not run by default here. Its replacement
/// stays, and reads its row with the host's zero on an NVIDIA host: [`KEPT_ON_NVIDIA`].)
const RETIRED: [(&str, &str); 17] = [
    ("43e24028d4a1faef", "pixel"),
    ("43fc2af1f70920f1", "pixel"),
    ("456f02b52910aabc", "pixel"),
    ("64ea0f3428db6a24", "pixel"),
    ("6539386abadf88c7", "pixel"),
    ("2d0cace65bc05bb2", "pixel"),
    ("f841ad74ec6e7367", "mesh"),
    ("5bd95fdec765c0d6", "mesh"),
    ("e732a8b4bea4c0dd", "vertex"),
    ("1d7b30217b395cd8", "vertex"),
    ("23f70fe3863757dc", "vertex"),
    ("25ebc92075b62822", "vertex"),
    ("72c739b61097456d", "vertex"),
    ("adc5c689b0552cc2", "mesh"),
    ("89a622617919c92a", "mesh"),
    ("a6a6702e5c2a8ba9", "mesh"),
    ("b7a81f5b96f4ca93", "mesh"),
];

/// 2026-12-22. The graphics replacements an NVIDIA host does run: 7c649c422f6208e4, the final
/// picture's one full-screen triangle, as vodka does (2c10381). It draws no object, its stage is
/// drawn with a vertex program (the stale reads were seen in the pixel programs of mesh-shader
/// pipelines), and it carries the colour table's guard against the purple outlines (larpcity/larp
/// #1418), which the translation has not.
///
/// (2026-12-22, later that day.) And c3f65a5eb6b8cbb3, which sorts items into the depth slices of
/// a grid: its replacement is what has run here since 1.4.1 (vodka 0.8.1 and 0.9.0-rc.4 have it
/// too), its translation never by default. Both read their tables' row from user data at a row
/// they name (`ud[2]`), so an NVIDIA host runs neither as it is. It takes the build of each that
/// reads the row at 2 plus the host's zero ([`ZERO_DIR`], [`zero_form_for`]); where the folder
/// has no such build, or the zero is not where that build reads it ([`ZERO_DWORD`]), the
/// translation runs.
///
/// (2026-12-25: Yotikz v4.3's form of 6318f669e4f17d65, the final picture's triangle with the motion
/// blur's picture, was flown and left out: 0.23 ms a frame on an RTX 5070 Ti against the 0.15 of
/// vodka's translation.)
const KEPT_ON_NVIDIA: [(&str, &str); 2] = [("7c649c422f6208e4", "pixel"), ("c3f65a5eb6b8cbb3", "pixel")];

/// 2026-12-22. The folder that holds the [`KEPT_ON_NVIDIA`] shaders' builds with the host's zero
/// in their row (`apps/cmac/build.rs` `USER_ZERO`, compiled with `CMAC_USER_ZERO`).
const ZERO_DIR: &str = "user-zero";

/// 2026-12-22. The user-data dword those builds add to their row as the host's zero: 10,
/// `ud[2].z`, for both programs.
///
/// Why 10. A replacement's interface is its program's translation by this tree's translator,
/// without promoted bindings (`pipeline`, `shader_cache::keeps_unpromoted`). There every read of
/// user data goes through `user_at`, which on an NVIDIA host asks for the zero before a graphics
/// stage's first read (`cmac_shader` `lower.rs`, `user_zero_wanted`), and `host_word` gives a new
/// word the first free dword at or after the end of the console layout. Both layouts end with
/// table A at dword 8 and table B at dword 9, and neither program asks for another word of that
/// kind (a view's address or bias, the memory base, a structure view), so the zero is dword 10:
/// what a play log of 2026-12-22 (RTX 5070 Ti) shows for both (`10:0/Other(266)/0`). The table
/// words (`USER_TABLE_WORD`) take dwords below the layout's end and cannot move it.
///
/// A change to the translator could move it, and the build cannot know the dword: [`apply`]
/// refuses the build where the translation's zero is anywhere else ([`zero_at`]).
const ZERO_DWORD: u32 = 10;

/// Whether program `hash` of `stage` runs in its build with the host's zero: one of
/// [`KEPT_ON_NVIDIA`] on an NVIDIA host (`nvidia`) with `retire` (`CMAC_STALE_ROW_FIXES`).
/// Without it, and on every other host, each runs in the build it ran before.
fn zero_form_for(hash: &str, stage: &str, retire: bool, nvidia: bool) -> bool {
    retire && nvidia && KEPT_ON_NVIDIA.iter().any(|(h, s)| *s == stage && h.eq_ignore_ascii_case(hash))
}

/// Whether the interface `data` has the host's zero (`cmac_shader::emit::USER_ZERO`) at
/// user-data dword `dword`.
fn zero_at(data: &[UserData], dword: u32) -> bool {
    data.iter().any(|u| u.index == dword && u.root == RootType::Other(cmac_shader::emit::USER_ZERO))
}

/// Whether `CMAC_STALE_ROW_FIXES` (on by default) retires the graphics replacements (said once).
fn graphics_retired() -> bool {
    static SAID: OnceLock<bool> = OnceLock::new();
    *SAID.get_or_init(|| {
        let on = cmac_shader::emit::stale_row_fixes_enabled();
        if on {
            tracing::info!(
                "shader replacements: those of the title's object programs are retired, its own programs run (they \
                 read user data at named rows, which NVIDIA drivers can answer with an older draw's values; \
                 CMAC_STALE_ROW_FIXES=0 brings them back)"
            );
        } else {
            tracing::warn!(
                "shader replacements: those of the title's object programs are in use (CMAC_STALE_ROW_FIXES=0): on \
                 NVIDIA whole objects can be drawn black or flashing after long play"
            );
        }
        on
    })
}

/// Whether the replacement of program `hash` of `stage` is not used: with `retire`, the
/// [`RETIRED`] ones on every host, and on an NVIDIA host (`nvidia`) every one of a graphics stage
/// but [`KEPT_ON_NVIDIA`]. One written later reads user data at named rows as these do unless it
/// adds the host's zero by hand, so none runs there by being in the folder alone.
fn graphics_retired_for(hash: &str, stage: &str, retire: bool, nvidia: bool) -> bool {
    let named = |list: &[(&str, &str)]| list.iter().any(|(h, s)| *s == stage && h.eq_ignore_ascii_case(hash));
    retire && stage != "compute" && (named(&RETIRED) || (nvidia && !named(&KEPT_ON_NVIDIA)))
}

// 2026-12-22. `CMAC_STALE_ROW_FIXES`, on by default, retires the graphics replacements: the named
// ones on every host, on NVIDIA all but the kept ones, and no compute program's. The kept ones run
// there in their build with the host's zero, and only there.
#[cfg(test)]
#[test]
fn the_graphics_replacements_are_retired_by_name_and_on_nvidia_all_but_the_kept_one() {
    for (hash, stage) in RETIRED {
        for nvidia in [false, true] {
            assert!(graphics_retired_for(hash, stage, true, nvidia), "{hash}.{stage}");
            assert!(graphics_retired_for(&hash.to_uppercase(), stage, true, nvidia), "{hash}.{stage}");
            assert!(!graphics_retired_for(hash, stage, false, nvidia), "{hash}.{stage}: switched off");
            assert!(!graphics_retired_for(hash, "compute", true, nvidia), "{hash}: a compute program's");
        }
    }
    for (hash, stage) in KEPT_ON_NVIDIA {
        assert!(!graphics_retired_for(hash, stage, true, true), "{hash}.{stage}");
        assert!(!RETIRED.contains(&(hash, stage)), "{hash}.{stage}");
        // Not as it is on an NVIDIA host: in its build with the host's zero, there alone.
        assert!(zero_form_for(hash, stage, true, true), "{hash}.{stage}");
        assert!(zero_form_for(&hash.to_uppercase(), stage, true, true), "{hash}.{stage}");
        assert!(!zero_form_for(hash, stage, true, false), "{hash}.{stage}: another vendor's host");
        assert!(!zero_form_for(hash, stage, false, true), "{hash}.{stage}: switched off");
        assert!(!zero_form_for(hash, "compute", true, true), "{hash}: a compute program's");
    }
    // The one vodka's pull request #3920 retires stays, on every host.
    for nvidia in [false, true] {
        assert!(!graphics_retired_for("c3f65a5eb6b8cbb3", "pixel", true, nvidia));
    }
    // One nobody has named yet: not on NVIDIA, and it has no build with the host's zero.
    assert!(graphics_retired_for("0123456789abcdef", "pixel", true, true));
    assert!(!graphics_retired_for("0123456789abcdef", "pixel", true, false));
    assert!(!zero_form_for("0123456789abcdef", "pixel", true, true));
    assert!(!zero_form_for("43e24028d4a1faef", "pixel", true, true), "a retired one has none either");
    assert!(!graphics_retired_for("43e24028d4a1fae", "pixel", true, false), "a part of a hash is not it");
    assert!(!zero_form_for("7c649c422f6208e", "pixel", true, true), "a part of a hash is not it");
}

// 2026-12-22. A build with the host's zero in its row is used only where the translation has its
// zero at the dword that build adds ([`ZERO_DWORD`]): `apply` refuses it anywhere else.
#[cfg(test)]
#[test]
fn a_build_with_the_hosts_zero_needs_the_translations_zero_at_its_dword() {
    let word = |index, root| UserData { index, slot: 0, root, dword: 0 };
    let zero = RootType::Other(cmac_shader::emit::USER_ZERO);
    // What both kept programs' translations ask for on an NVIDIA host (a play log of 2026-12-22).
    let logged = [
        UserData { index: 8, slot: 0, root: RootType::Table, dword: 0 },
        UserData { index: 9, slot: 1, root: RootType::Table, dword: 0 },
        word(10, zero),
    ];
    assert!(zero_at(&logged, ZERO_DWORD));
    // No zero (another vendor's translation), the zero one dword on, another word at its dword.
    assert!(!zero_at(&logged[..2], ZERO_DWORD));
    assert!(!zero_at(&[logged[0], logged[1], word(11, zero)], ZERO_DWORD));
    assert!(!zero_at(&[logged[0], logged[1], word(10, RootType::Other(USER_GROUP_BASE))], ZERO_DWORD));
}

// 2026-12-22. The direct tile vertex program is loaded past `entry`, so past the retirement: it is
// left out on an NVIDIA host while the graphics replacements are retired, and nowhere else.
#[cfg(test)]
#[test]
fn the_tile_vertex_program_is_left_out_on_nvidia_while_the_graphics_replacements_are_retired() {
    assert!(tile_vertex_retired_for(true, true));
    assert!(!tile_vertex_retired_for(true, false), "another vendor's host keeps it");
    assert!(!tile_vertex_retired_for(false, true), "CMAC_STALE_ROW_FIXES=0 brings it back");
    assert!(!tile_vertex_retired_for(false, false));
    // Why: its source reads user data at rows it names.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/rev7-tiles.vertex.hlsl");
    let source = std::fs::read_to_string(source).expect("the tile vertex program's source");
    assert!(source.contains("= ud[2];"), "it names no row any more: an NVIDIA host can have it back");
}

// 2026-12-22. No graphics replacement of the source folder but the kept ones runs on an NVIDIA
// host: a shader added there later cannot bring the fault back unseen. And each kept one has the
// build such a host takes, with the host's zero in the row of its one read of user data.
#[cfg(test)]
#[test]
fn no_graphics_replacement_of_the_source_folder_but_the_kept_one_runs_on_an_nvidia_host() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let mut used = Vec::new();
    let mut seen = 0;
    for file in std::fs::read_dir(&dir).expect("the replacements' sources").flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let Some((hash, stage)) = name.strip_suffix(".hlsl").and_then(|n| n.split_once('.')) else { continue };
        if stage == "compute" || !STAGES.iter().any(|(s, _)| *s == stage) {
            continue;
        }
        seen += 1;
        if !graphics_retired_for(hash, stage, true, true) {
            used.push(name);
        }
    }
    assert!(seen >= 10, "the folder was read ({seen} found)");
    used.sort();
    assert_eq!(used, ["7c649c422f6208e4.pixel.hlsl", "c3f65a5eb6b8cbb3.pixel.hlsl"]);
    // The build with `CMAC_USER_ZERO` (`apps/cmac/build.rs`): the row at 2 plus `ud[2].z`, the
    // dword `apply` wants the translation's zero at. No read of user data outside that choice.
    let zero = format!("ud[{}].{}", ZERO_DWORD / 4, ["x", "y", "z", "w"][ZERO_DWORD as usize % 4]);
    for name in &used {
        let source = std::fs::read_to_string(dir.join(name)).expect("a kept replacement's source");
        let code: Vec<&str> =
            source.lines().map(|l| l.split("//").next().unwrap_or("").trim()).filter(|l| !l.is_empty()).collect();
        let at = code
            .iter()
            .position(|l| *l == "#ifdef CMAC_USER_ZERO")
            .unwrap_or_else(|| panic!("{name}: no build with the host's zero"));
        assert!(code[at + 1].ends_with(&format!(" = ud[2u + {zero}];")), "{name}: {}", code[at + 1]);
        assert_eq!(code[at + 2], "#else", "{name}");
        assert!(code[at + 3].ends_with(" = ud[2];"), "{name}: {}", code[at + 3]);
        assert_eq!(code[at + 4], "#endif", "{name}");
        // The declaration and the two forms of the one read.
        assert_eq!(code.iter().filter(|l| l.contains("ud[")).count(), 3, "{name}");
    }
    // And the build compiles that build of each kept one, and of no other (`USER_ZERO` there).
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/cmac/build.rs");
    let script = std::fs::read_to_string(script).expect("the build script");
    let list = script.split("const USER_ZERO:").nth(1).and_then(|rest| rest.split("];").next()).expect("its list");
    for (hash, stage) in KEPT_ON_NVIDIA {
        assert!(list.contains(&format!("\"{hash}.{stage}\"")), "{hash}.{stage}: no build with the host's zero");
    }
    assert_eq!(list.matches('"').count(), 2 * KEPT_ON_NVIDIA.len(), "a build for one that is not kept");
}

// ---------------------------------------------------------------------------------------------
// 2026-12-26 (the AMD speed plan's p05-s3 twin, `crate::amd_speed::shader_replace::p05s3_twin`,
// `CMAC_AMD_P05S3_TWIN`, AMD only, off by default). The hand build of 39f0 for the twin check
// alone: read from the folder's p05-s3 own-source folders (the same two the play switch
// `CMAC_AMD_39F0_HAND` reads), never put in the replacements' set, so nothing here changes which
// code any program runs, the folder's identity or a warm manifest. Off it is never called.
// ---------------------------------------------------------------------------------------------

/// The hand build's folders, under the replacements' folder: the 1,000,000-slot heap's and the
/// 2,097,152-slot heap's (both or neither, as every own-source AMD build).
const P05S3_TWIN_DIR: &str = "amd-39f0";
const P05S3_TWIN_WIDE_DIR: &str = "amd-39f0/heap-2097152";

/// The hand build the twin runs, for the heap in use.
pub(crate) struct TwinForm {
    pub(crate) bytes: Vec<u8>,
    pub(crate) path: PathBuf,
    /// The 2,097,152-slot heap's build.
    pub(crate) wide: bool,
    /// Its unordered views were held against the translation's own `PSV0` (else against the host
    /// interface alone, which the translation's views make: [`declared`]).
    pub(crate) psv_checked: bool,
}

/// Why the twin has no hand build to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TwinRefusal {
    /// Not both heaps' files.
    NoBuild,
    /// A file that does not load, or binds what the translation does not (the reason).
    Refused(String),
}

/// The p05-s3 twin's hand build of program `hash` (a compute program), checked against the plain
/// translation's host interface `host` and its code `translation`: both heaps' files present and
/// loading ([`load`]: a container, no root signature of its own), the one of the heap in use, runnable
/// on the device (native 16-bit), every binding declared by `host` (the twin cannot change the root
/// signature: no `SLOT_SHIFTS` is added as [`apply`] would), and its unordered views a subset of the
/// translation's (u-twin §2 fix 3 (b)).
pub(crate) fn p05s3_twin_form(hash: &str, host: &HostShader, translation: &[u8]) -> Result<TwinForm, TwinRefusal> {
    let dir = folder().map_err(TwinRefusal::Refused)?;
    let wide_heap = cmac_shader::emit::view_heap_limit() == (1 << 21) - 1;
    twin_form_in(&dir, (P05S3_TWIN_DIR, P05S3_TWIN_WIDE_DIR), hash, host, translation, wide_heap, crate::host::native_16bit_ops())
}

/// 2026-12-28 (translator plan phase 3, `CMAC_AMD_HAND_TWIN`): [`p05s3_twin_form`] for program
/// `hash`'s compute hand build in [`AMD_HAND_DIR`] (both heaps), with the same checks.
pub(crate) fn hand_twin_form(hash: &str, host: &HostShader, translation: &[u8]) -> Result<TwinForm, TwinRefusal> {
    let dir = folder().map_err(TwinRefusal::Refused)?;
    let wide_heap = cmac_shader::emit::view_heap_limit() == (1 << 21) - 1;
    twin_form_in(&dir, (AMD_HAND_DIR, AMD_HAND_WIDE_DIR), hash, host, translation, wide_heap, crate::host::native_16bit_ops())
}

/// [`p05s3_twin_form`] in folder `dir` (its two heaps' subfolders `subs`), the heap (`wide_heap`)
/// and the device's native 16-bit answer (`device_16bit`) given.
fn twin_form_in(
    dir: &Path,
    subs: (&str, &str),
    hash: &str,
    host: &HostShader,
    translation: &[u8],
    wide_heap: bool,
    device_16bit: Option<bool>,
) -> Result<TwinForm, TwinRefusal> {
    let refuse = |why: String| Err(TwinRefusal::Refused(why));
    let name = format!("{hash}.compute.dxil");
    let (narrow, wide) = (dir.join(subs.0).join(&name), dir.join(subs.1).join(&name));
    if !narrow.is_file() || !wide.is_file() {
        return Err(TwinRefusal::NoBuild);
    }
    let file = match load(&narrow) {
        Ok((key, file)) if key.0 == hash && key.1 == "compute" => file,
        Ok(_) => return refuse(format!("{} is not {hash}'s compute program", narrow.display())),
        Err(why) => return refuse(format!("{}: {why}", narrow.display())),
    };
    let wide_file = match load(&wide) {
        Ok((key, file)) if key.0 == hash && key.1 == "compute" => file,
        Ok(_) => return refuse(format!("{} is not {hash}'s compute program", wide.display())),
        Err(why) => return refuse(format!("{}: {why}", wide.display())),
    };
    let file = if wide_heap { wide_file } else { file };
    if let Some(why) = device_refusal(file.native_16bit, device_16bit) {
        return refuse(why.to_owned());
    }
    let undeclared = file.bindings.iter().find(|&b| {
        let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
        unbounded || (b.lower..=b.upper).any(|r| !declared(host, b, r))
    });
    if let Some(b) = undeclared {
        return refuse(format!("it binds {b}, which the translation does not declare (it declares: {})", interface(host)));
    }
    // (A translation's container with no readable `PSV0` leaves the host interface's check alone.)
    let translated = Container::parse(translation).ok().and_then(|c| bindings(&c).ok());
    if let Some(t) = &translated
        && !uav_subset(&file.bindings, t)
    {
        return refuse("its unordered views are not a subset of the translation's (PSV0)".to_owned());
    }
    Ok(TwinForm { bytes: file.bytes, path: file.path, wide: wide_heap, psv_checked: translated.is_some() })
}

/// Whether every unordered-access register `hand` binds (PSV0 kinds 6-9) is one `translation`
/// binds as unordered access too, in the same space.
fn uav_subset(hand: &[Binding], translation: &[Binding]) -> bool {
    let uav = |b: &Binding| (6..=9).contains(&b.kind);
    hand.iter().filter(|b| uav(b)).all(|b| {
        b.upper >= b.lower
            && b.upper - b.lower < 256
            && (b.lower..=b.upper).all(|r| translation.iter().any(|t| uav(t) && t.space == b.space && (t.lower..=t.upper).contains(&r)))
    })
}

// p05-s3: the twin's hand build takes both heaps' files or none, refuses what does not load, and
// holds its unordered views to the translation's.
#[cfg(test)]
#[test]
fn p05s3_twin_takes_both_heaps_or_nothing_and_only_the_translation_s_views() {
    let host = HostShader {
        stage: HwStage::Cs,
        dxil: Vec::new(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [0; 2],
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        promoted: Default::default(),
    };
    let hash = "39f0e9aeb156a61c";
    let root = std::env::temp_dir().join(format!("cmac-p05s3-twin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(P05S3_TWIN_WIDE_DIR)).unwrap();
    let form = |wide| twin_form_in(&root, (P05S3_TWIN_DIR, P05S3_TWIN_WIDE_DIR), hash, &host, &[], wide, None).map(|f| f.wide);
    assert_eq!(form(false), Err(TwinRefusal::NoBuild));
    // One heap's build alone: none.
    let name = format!("{hash}.compute.dxil");
    std::fs::write(root.join(P05S3_TWIN_DIR).join(&name), b"no").unwrap();
    assert_eq!(form(false), Err(TwinRefusal::NoBuild));
    // Both, not containers: refused, with the file named.
    std::fs::write(root.join(P05S3_TWIN_WIDE_DIR).join(&name), b"no").unwrap();
    assert!(matches!(form(true), Err(TwinRefusal::Refused(why)) if why.contains(&name)));
    let _ = std::fs::remove_dir_all(&root);
    // The views: a subset of the translation's unordered views in the same space, or refused.
    let b = |kind, space, lower, upper| Binding { kind, space, lower, upper, structure: false };
    let translation = [b(7, 1, 3, 3), b(7, 1, 10, 12), b(4, 1, 252, 252)];
    assert!(uav_subset(&[], &translation));
    assert!(uav_subset(&[b(7, 1, 3, 3), b(6, 1, 11, 12), b(4, 1, 252, 252), b(2, 0, 0, 0)], &translation));
    assert!(!uav_subset(&[b(7, 1, 4, 4)], &translation), "a view the translation has not");
    assert!(!uav_subset(&[b(7, 0, 3, 3)], &translation), "another space");
    assert!(!uav_subset(&[b(7, 1, 252, 252)], &translation), "an SRV's register");
    assert!(!uav_subset(&[b(7, 1, 0, u32::MAX)], &translation), "unbounded");
}

fn pick_heap_variant(file: &File) -> Option<&File> {
    if cmac_shader::emit::view_heap_limit() == (1 << 21) - 1 {
        return file.wide.as_deref();
    }
    Some(file)
}

/// The usable file for program `hash` of `stage`.
fn file(hash: &str, stage: &str) -> Option<&'static File> {
    entry(hash, stage).and_then(pick_heap_variant)
}

/// Reads the folder, once. Called at the start of `cmac run` and
/// `translate`, before any program is translated; each stops on the error,
/// which names the folders looked for.
pub fn open() -> Result<(), String> {
    FOLDER
        .get_or_init(|| {
            settle_local_wave_body();
            if switched_off() {
                tracing::info!(
                    "shader replacements: off (CMAC_SHADER_REPLACE=0), every shader is the translation's"
                );
                // (the seven shadow-atlas programs then run as translated, in the console's
                // layout: the translated writers keep it too, 2026-12-10)
                cmac_shader::emit::set_shadow_atlas_packed(false);
                settle_wide_tiles(None);
                return Ok(HashMap::new());
            }
            let read = folder().and_then(|dir| {
                // Before the files load: an edit while reading changes this, so it fails closed.
                let _ = READ_IDENTITY.set(folder_identity(&dir));
                read(&dir).map(compact)
            });
            // The shadow atlas' layout, for the replacements and the translation (2026-12-10).
            match &read {
                Ok(files) => settle_atlas(files),
                Err(_) => cmac_shader::emit::set_shadow_atlas_packed(false),
            }
            settle_wide_tiles(read.as_ref().ok());
            read
        })
        .as_ref()
        .map(|_| ())
        .map_err(Clone::clone)
}

/// `CMAC_SHADER_REPLACE=0` (or `off`): no replacement is read and every
/// shader is the translation's, to tell a fault that goes with a
/// replacement from one that does not without moving the folder.
fn switched_off() -> bool {
    std::env::var("CMAC_SHADER_REPLACE").is_ok_and(|v| off_value(&v))
}

/// Whether a `CMAC_SHADER_REPLACE` value is an off value: `0`, `off` or
/// `none`, in any case, the spaces and quotes around it left out. (`OFF`
/// was taken for a folder of that name, and `cmac run` stopped at the start.)
fn off_value(value: &str) -> bool {
    let value = value.trim().trim_matches('"').trim();
    ["0", "off", "none"].iter().any(|off| value.eq_ignore_ascii_case(off))
}

/// The folder a `CMAC_SHADER_REPLACE` value names, the spaces and quotes
/// around it left out as for the other folder variables
/// ([`cmac_core::config::env_path_value`]): a cmd line's `set X=<folder> &&
/// ...` keeps the space before `&&`, `set X="<folder>"` keeps the quotes, and
/// the folder with either could not be read, which stopped `cmac run` at the
/// start. Nothing left names none (the default folders are looked for, as
/// when it is unset).
fn named_folder(value: &std::ffi::OsStr) -> Option<PathBuf> {
    cmac_core::config::env_path_value(value)
}

/// The usable files, read by [`open`] at the start.
fn files() -> &'static HashMap<(ReplacementHash, &'static str), File> {
    FOLDER.get().and_then(|f| f.as_ref().ok()).expect("shader_replace::open succeeded at the start")
}

/// 2026-12-15: a second PSO for direct tiled draws, never a global override.
/// Use the normal validated loader and require the exact two input bindings.
pub(crate) fn tile_vertex() -> Option<&'static [u8]> {
    static TILE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    TILE.get_or_init(|| {
        if switched_off() { return None; }
        // 2026-12-22. It reads its row from user data at a row it names (`ud[2]`, `ud[0]`), and
        // is loaded here, past `entry` and its retirement: not on an NVIDIA host while the
        // graphics replacements are retired (`RETIRED` says why). The draws keep the original
        // geometry stage, as where the file is missing.
        if tile_vertex_retired_for(graphics_retired(), cmac_shader::emit::host_nvidia()) {
            tracing::info!(
                "shader replacements: the direct tile vertex program is not used on NVIDIA (it reads user data at \
                 named rows; CMAC_STALE_ROW_FIXES=0 brings it back)"
            );
            return None;
        }
        read_tiles(&folder().ok()?, cmac_shader::emit::view_heap_limit(), crate::rev8::tiles())
    }).as_deref()
}

/// 2026-12-22. Whether the direct tile vertex program is left out: on an NVIDIA host (`nvidia`)
/// while the graphics replacements are retired (`retire`, `CMAC_STALE_ROW_FIXES`).
fn tile_vertex_retired_for(retire: bool, nvidia: bool) -> bool {
    retire && nvidia
}

/// 2026-12-15: use the same validated file selection in the device checks.
fn read_tiles(folder: &Path, limit: u32, paired: bool) -> Option<Vec<u8>> {
    // 2026-12-15: a missing paired shader must keep the original GS.
    let mut dir = folder.join(if paired { "rev8-tiles" } else { "rev7-tiles" });
    match limit {
        999_999 => (),
        2_097_151 => dir.push("heap-2097152"),
        _ => return None,
    }
    let (_, f) = load(&dir.join("25ebc92075b62822.vertex.dxil")).ok()?;
    let expected = [
        Binding { kind: 2, space: 0, lower: 0, upper: 0, structure: false },
        Binding { kind: 4, space: 1, lower: 252, upper: 252, structure: false },
    ];
    (!f.digest_set && f.bindings.len() == 2 && expected.iter().all(|b| f.bindings.contains(b))).then_some(f.bytes)
}

#[test]
#[ignore = "requires both compiled tile vertex shaders"]
fn tile_installed_variants_pass_the_runtime_guard() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    // 2026-12-15: check both ABIs and reject any unsupported heap size.
    let mut seen = Vec::new();
    for paired in [false, true] {
        for limit in [999_999, 2_097_151] {
            let program = read_tiles(&dir, limit, paired).expect("tile variant");
            assert!(!seen.contains(&program));
            seen.push(program);
        }
        assert!(read_tiles(&dir, 999_998, paired).is_none());
    }
}

/// Active replacements that cannot be used with the wide descriptor heap.
pub(super) fn missing_wide_variants() -> usize {
    FOLDER
        .get()
        .and_then(|folder| folder.as_ref().ok())
        .map_or(0, |files| files.values().filter(|file| file.wide.is_none()).count())
}

/// The replacements' folder: `CMAC_SHADER_REPLACE` when set (and not
/// [`switched_off`]), else the
/// first that exists of [`candidates`].
fn folder() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("CMAC_SHADER_REPLACE").as_deref().and_then(named_folder) {
        return Ok(dir);
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("no replacement shaders: the executable's folder is not known ({e})"))?;
    let at = exe.parent().unwrap_or(Path::new("."));
    let looked = candidates(at);
    let taken = first_folder(&looked).ok_or_else(|| {
        let looked: Vec<String> = looked.iter().map(|d| d.display().to_string()).collect();
        format!(
            "no replacement shaders: none of these folders exists: {} (CMAC_SHADER_REPLACE=<folder> names another)",
            looked.join(", ")
        )
    })?;
    // #2918: a set that lost, or that the search path never reached, was invisible.
    tracing::info!(folder = %taken.display(), "shader replacements: the folder taken");
    let cwd = std::env::current_dir().ok();
    let others = other_sets(&taken, &looked, cwd.as_deref());
    if !others.is_empty() {
        let others: Vec<String> = others.iter().map(|d| d.display().to_string()).collect();
        tracing::info!(
            folders = %others.join(", "),
            "shader replacements: these other sets exist and are not the one taken"
        );
    }
    Ok(taken)
}

/// Where the replacements' folder is looked for, in order, from the
/// executable's folder `at`: beside the executable (a distribution's
/// layout), then the build tree's `target\shader-replace`, which `build.rs`
/// writes: one level up from `target\<profile>\` (a plain `cargo build`,
/// as the README builds) and two levels up from `target\<target>\<profile>\`
/// (a build with `--target`). `build.rs` writes only `target\shader-replace`,
/// so the folder one level up is tried only when it is `target`: under
/// `--target` it is `target\<target>`, and a stale `shader-replace` left
/// there must not win over the real one.
fn candidates(at: &Path) -> Vec<PathBuf> {
    let up = at.parent().filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("target")));
    [Some(at), up, at.parent().and_then(Path::parent)]
        .into_iter()
        .flatten()
        .map(|d| d.join("shader-replace"))
        .collect()
}

/// The first of `looked` that is a folder.
fn first_folder(looked: &[PathBuf]) -> Option<PathBuf> {
    looked.iter().find(|d| d.is_dir()).cloned()
}

/// The sets that exist and are not `taken`: the candidates after it, and the
/// checkout's own build output when the working directory `cwd` is a
/// repository root -- a set a package's layout never searches, which is the
/// one #2918's report was shadowed by. Named in the log only: the folder
/// taken stays [`first_folder`]'s, so a distribution's install is never
/// overridden by whichever checkout the shell happens to be in.
fn other_sets(taken: &Path, looked: &[PathBuf], cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut others: Vec<PathBuf> =
        looked.iter().filter(|dir| dir.as_path() != taken && dir.is_dir()).cloned().collect();
    let built = cwd
        .and_then(checkout_build_output)
        .filter(|built| built != taken && !others.contains(built));
    if let Some(built) = built {
        others.push(built);
    }
    others
}

/// A checkout's own `target\shader-replace`, when `cwd` is the repository root
/// (`Cargo.toml` beside it). `build.rs` writes that folder.
fn checkout_build_output(cwd: &Path) -> Option<PathBuf> {
    let built = cwd.join("target").join("shader-replace");
    (cwd.join("Cargo.toml").is_file() && built.is_dir()).then_some(built)
}

fn read(dir: &Path) -> Result<HashMap<(String, &'static str), File>, String> {
    let mut files = HashMap::new();
    let mut refused = 0u64;
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("the replacement shaders' folder {} cannot be read: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    paths.sort();
    // The names as this pass saw them, for the warning below (no second listing).
    let names = file_names(&paths);
    let (declarations, paths): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.into_iter().partition(|p| p.extension().is_some_and(|e| e == "views"));
    let (interfaces, paths): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.into_iter().partition(|p| p.extension().is_some_and(|e| e == "interface"));
    for path in paths {
        match load(&path) {
            Ok((key, file)) => {
                files.insert(key, file);
            }
            Err(why) => {
                refused += 1;
                tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
            }
        }
    }
    for path in declarations {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let declared = key(name, ".views").ok_or_else(|| {
            "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.views".to_owned()
        });
        let declared = declared.and_then(|(hash, stage, _)| {
            let key = (hash, stage);
            if !files.contains_key(&key) {
                return Err(format!(
                    "a declaration of structure views with no usable {}.{}.dxil beside it",
                    key.0, key.1
                ));
            }
            let views = views(&path);
            match views {
                Ok((views, heap)) => {
                    let file = files.get_mut(&key).expect("checked above");
                    file.views = views;
                    file.heap = heap;
                    Ok(())
                }
                Err(why) => {
                    // The container was written to trace these views: without them it is not used.
                    let name = files.remove(&key).map(|f| f.path.display().to_string()).unwrap_or_default();
                    Err(format!("{why}; the replacement {name} beside it is not used"))
                }
            }
        });
        if let Err(why) = declared {
            refused += 1;
            tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
        }
    }
    for path in interfaces {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let declared = key(name, ".interface")
            .ok_or_else(|| "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.interface".to_owned())
            .and_then(|(hash, stage, _)| {
                let key = (hash, stage);
                if !files.contains_key(&key) {
                    return Err(format!("an interface with no usable {}.{}.dxil beside it", key.0, key.1));
                }
                let interface = read_interface(&path)?;
                files.get_mut(&key).expect("checked above").interface = Some(interface);
                Ok(())
            });
        if let Err(why) = declared {
            refused += 1;
            tracing::warn!(file = %path.display(), "shader replacement interface refused: {why}");
        }
    }
    attach_variants(dir, &mut files, &mut refused);
    attach_wide_tiles(dir, &mut files, &mut refused);
    // 2026-12-22. On an AMD card, the builds without out-of-line calls ([`AMD_INLINED_DIR`]).
    take_amd_inlined(dir, &mut files, &mut refused);
    // 2026-12-23. On an AMD card, the local shadow traces' LDS-trimmed builds ([`AMD_LDS_DIR`]).
    take_amd_lds_trim(dir, &mut files, &mut refused);
    // 2026-12-25. On an AMD card, the register-lean builds `CMAC_AMD_LEAN_REPLACE` names ([`AMD_LEAN_DIR`]).
    take_amd_lean(dir, &mut files, &mut refused);
    // 2026-12-25. On an AMD card with CMAC_AMD_REGS_6D7F, 6d7f's register-step build ([`AMD_REGS_6D7F_DIR`]).
    take_amd_regs_6d7f(dir, &mut files, &mut refused);
    // 2026-12-26 (sc-gpu-21). On an AMD card with CMAC_AMD_6D7F_HEAP_MERGE, 6d7f's heap-merge build ([`AMD_HEAP_6D7F_DIR`]).
    take_amd_heap_6d7f(dir, &mut files, &mut refused);
    // 2026-12-26 (p09-g1-a). On an AMD card with CMAC_AMD_RAYBIN_SCAN, 2809's parallel scan ([`AMD_RAYBIN_DIR`]).
    take_amd_raybin(dir, &mut files, &mut refused);
    // 2026-12-27 (onewave-4). On an AMD card with CMAC_AMD_RAYBIN_9D1D (under the scan), 9d1d's light form ([`AMD_RAYBIN_DIR`]).
    take_amd_raybin_9d1d(dir, &mut files, &mut refused);
    // 2026-12-26 (p05-s3). On an AMD card with CMAC_AMD_39F0_HAND, 39f0's hand program ([`AMD_39F0_DIR`]).
    take_amd_39f0(dir, &mut files, &mut refused);
    // 2026-12-28 (X16). On an AMD card with CMAC_AMD_COMPOSITE_FMA, the composite's fused build ([`AMD_FMA_7C64_DIR`]).
    take_amd_composite_fma(dir, &mut files, &mut refused);
    // 2026-12-28 (translator plan phase 3). On an AMD card with CMAC_AMD_HAND, the hand programs it names ([`AMD_HAND_DIR`]).
    take_amd_hand(dir, &mut files, &mut refused);
    // 2026-12-28. On an AMD card with CMAC_AMD_REPLACE_SKIP, the replacements it leaves out, said.
    crate::amd_speed::shader_replace::hand::note_replace_skip(&files.keys().map(|(h, s)| (h.clone(), *s)).collect::<Vec<_>>());
    REFUSED.fetch_add(refused, Relaxed);
    tracing::info!(
        folder = %dir.display(),
        usable = files.len(),
        with_structure_views = files.values().filter(|f| !f.views.is_empty()).count(),
        with_interface = files.values().filter(|f| f.interface.is_some()).count(),
        // Diagnostics builds only: plain builds never read `rt-counts/`.
        with_counters = files.values().filter(|f| f.counted.is_some()).count(),
        refused,
        "shader replacements: folder read"
    );
    if let Some(why) = nothing_usable(files.len(), &names) {
        tracing::warn!(folder = %dir.display(), "shader replacements: {why}");
    }
    Ok(files)
}

fn load_variant(path: &Path, base: &File, label: &str, refused: &mut u64) -> Option<File> {
    if !path.is_file() {
        return None;
    }
    match load(path) {
        Ok((_, mut variant)) => {
            variant.views.clone_from(&base.views);
            variant.interface.clone_from(&base.interface);
            variant.heap = base.heap;
            Some(variant)
        }
        Err(why) => {
            *refused += 1;
            tracing::warn!(file = %path.display(), "{label} shader replacement refused: {why}");
            None
        }
    }
}

fn compact(
    files: HashMap<(String, &'static str), File>,
) -> HashMap<(ReplacementHash, &'static str), File> {
    files
        .into_iter()
        .map(|((hash, stage), file)| {
            let hash =
                ReplacementHash::parse(&hash).expect("key() validated the replacement hash");
            ((hash, stage), file)
        })
        .collect()
}

/// 2026-12-22. The [`WIDE_TILES`] shaders' builds with the wider word: `wide-tiles/` is laid out as
/// the folder itself, so each gets its forms for the other heap and drivers as an own build does.
fn attach_wide_tiles(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    if !wide_tiles_asked() {
        return;
    }
    let dir = dir.join(WIDE_TILES_DIR);
    let mut builds = HashMap::new();
    for ((hash, stage), file) in files.iter().filter(|((hash, _), _)| WIDE_TILES.contains(&hash.as_str())) {
        let name = file.path.file_name().expect("loaded from the folder");
        if let Some(build) = load_variant(&dir.join(name), file, "wide-tiles", refused) {
            builds.insert((hash.clone(), *stage), build);
        }
    }
    attach_forms(&dir, &mut builds, refused);
    for (key, build) in builds {
        files.get_mut(&key).expect("its own build").wide_tiles = Some(Box::new(build));
    }
}

/// A variant inherits the portable file's interface and structure views.
/// Only installed replacements qualify, so removing one also removes its variant.
fn attach_variants(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) {
    let promoted_loaded = attach_forms(dir, files, refused);
    if promote_replaced() {
        say_promoted(dir, promoted_loaded);
    }
}

/// The work of [`attach_variants`]; how many promoted forms there were.
fn attach_forms(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64) -> usize {
    let mut promoted_loaded = 0;
    for ((hash, stage), file) in files {
        let fname = file
            .path
            .file_name()
            .expect("loaded from the folder")
            .to_owned();
        file.wide = load_variant(&dir.join("heap-2097152").join(&fname), file, "wide", refused).map(Box::new);
        // (2026-12-22: the native triangles' builds, for both heap sizes.)
        attach_native(dir, hash, stage, file, refused);
        // 2026-12-15: load only known compute variants, paired with the
        // ordinary file for the same heap. Never cross the two heap sizes.
        if crate::rev7::gi() && Gi::enabled(hash, stage).is_some() {
            let folder = dir.join(gi_dirs()[0]);
            file.gi = load_variant(&folder.join(&fname), file, "GI", refused).map(Box::new);
            if let Some(wide) = file.wide.as_deref_mut() {
                wide.gi = load_variant(&folder.join("heap-2097152").join(&fname), wide, "GI wide", refused)
                    .map(Box::new);
            }
        }
        if let Some(mut od) = load_variant(&dir.join("nvidia-od").join(&fname), file, "-Od", refused) {
            od.wide = load_variant(
                &dir.join("nvidia-od").join("heap-2097152").join(&fname),
                file,
                "-Od wide",
                refused,
            )
            .map(Box::new);
            file.od = Some(Box::new(od));
        }
        // The shadow atlas' seven: their builds in the layer's layout (2026-12-10, [`ATLAS`]).
        if let Some(mut atlas) = load_variant(&dir.join(ATLAS_DIR).join(&fname), file, "shadow-atlas", refused) {
            atlas.wide = load_variant(
                &dir.join(ATLAS_DIR).join("heap-2097152").join(&fname),
                file,
                "shadow-atlas wide",
                refused,
            )
            .map(Box::new);
            // 2026-12-16. Only override the packed side of the atlas pair.
            // atlas_variant still selects the ordinary file in console mode.
            if crate::rev9::shadows() && *stage == "compute" && LOCAL_TRACES.contains(&hash.as_str())
                && let Some(fast) = checked_traces(dir, &atlas, refused)
            {
                tracing::info!(hash = %hash, "rev9 packed shadow pair ready");
                atlas = fast;
            }
            file.atlas = Some(Box::new(atlas));
        }
        // The cascade shadow program's builds with the unsigned tile list, with the same variants
        // as its own (2026-12-10, [`TILES`]).
        let tiles_dir = dir.join(TILES_DIR);
        if fname.to_str().is_some_and(|name| name.starts_with(TILES))
            && let Some(mut tiles) = load_variant(&tiles_dir.join(&fname), file, "tile-list", refused)
        {
            tiles.wide =
                load_variant(&tiles_dir.join("heap-2097152").join(&fname), file, "tile-list wide", refused).map(Box::new);
            if let Some(mut od) = load_variant(&tiles_dir.join("nvidia-od").join(&fname), file, "tile-list -Od", refused) {
                od.wide = load_variant(
                    &tiles_dir.join("nvidia-od").join("heap-2097152").join(&fname),
                    file,
                    "tile-list -Od wide",
                    refused,
                )
                .map(Box::new);
                tiles.od = Some(Box::new(od));
            }
            // Taken only with every variant the program's own build has (a host that needs the
            // wide heap's or the `-Od` one would else lose the replacement).
            let wide = |f: &File| f.wide.is_some();
            let complete = (!wide(file) || wide(&tiles))
                && file.od.as_deref().is_none_or(|od| tiles.od.as_deref().is_some_and(|t| !wide(od) || wide(t)));
            if complete {
                file.tiles = Some(Box::new(tiles));
            } else {
                tracing::warn!(
                    file = %tiles.path.display(),
                    "tile-list shader replacement left out: a variant of the program's own build is missing beside it"
                );
            }
        }
        // 2026-12-22. The kept graphics replacements' builds that read their row with the host's
        // zero ([`KEPT_ON_NVIDIA`], [`ZERO_DIR`]): the build has them for no other program.
        if let Some(mut zero) = load_variant(&dir.join(ZERO_DIR).join(&fname), file, "user-zero", refused) {
            zero.wide =
                load_variant(&dir.join(ZERO_DIR).join("heap-2097152").join(&fname), file, "user-zero wide", refused)
                    .map(Box::new);
            file.zero = Some(Box::new(zero));
        }
        // Said here, once: an NVIDIA host would run the program's translation and nothing else
        // would show why (the final picture's then has no guard against the purple outlines).
        if zero_form_for(hash, stage, graphics_retired(), true)
            && file.zero.as_deref().is_none_or(|zero| file.wide.is_some() && zero.wide.is_none())
        {
            tracing::warn!(
                file = %file.path.display(),
                "shader replacement has no {ZERO_DIR} build beside it for every heap size: on an NVIDIA host the \
                 program's translation is used where that build is missing"
            );
        }
        // 2026-12-18. The promoted form of a compute replacement, with its declaration, only
        // with `CMAC_PROMOTE_REPLACED` (one form for both heap sizes).
        if promote_replaced() && *stage == "compute" {
            let form = load_promoted(&dir.join(PROMOTED_DIR).join(&fname), refused).map(std::sync::Arc::new);
            promoted_loaded += usize::from(form.is_some());
            if let Some(wide) = file.wide.as_deref_mut() {
                wide.promoted.clone_from(&form);
            }
            file.promoted = form;
        }
        // The counters only a diagnostics build reads (`crate::rt`, positions):
        // a plain build leaves the folder alone.
        if cfg!(feature = "diagnostics")
            && let Some(mut counted) =
                load_variant(&dir.join("rt-counts").join(&fname), file, "counters", refused)
        {
            counted.wide =
                load_variant(&dir.join("rt-counts").join("heap-2097152").join(&fname), file, "counters wide", refused)
                    .map(Box::new);
            file.counted = Some(Box::new(counted));
        }
    }
    promoted_loaded
}

/// 2026-12-18. What `promoted/` in `dir` declares: the names (`<hash>.<stage>`) of its
/// `.promoted` files, and of those the ones with no compiled `.dxil` beside them, both in
/// rising order.
fn promoted_in(dir: &Path) -> (Vec<String>, Vec<String>) {
    let (mut declared, mut uncompiled) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(dir.join(PROMOTED_DIR)).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "promoted")
            && let Some(name) = path.file_stem().and_then(|s| s.to_str())
        {
            declared.push(name.to_owned());
            if !path.with_extension("dxil").is_file() {
                uncompiled.push(name.to_owned());
            }
        }
    }
    declared.sort();
    uncompiled.sort();
    (declared, uncompiled)
}

/// 2026-12-18. With `CMAC_PROMOTE_REPLACED`, once: how many promoted forms were loaded of
/// those the folder declares, and by name each declaration without its compiled program. A
/// folder of the sources (`shaders\promoted`) in place of the compiled one
/// (`target\shader-replace\promoted`) loaded nothing and said nothing: five builds were
/// measured that way.
fn say_promoted(dir: &Path, loaded: usize) {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        let (declared, uncompiled) = promoted_in(dir);
        tracing::info!(
            loaded,
            declared = declared.len(),
            without_their_dxil = %uncompiled.join(" "),
            "shader replacements: promoted forms loaded from promoted/, of those it declares (CMAC_PROMOTE_REPLACED)"
        );
        if loaded < declared.len() {
            tracing::warn!(
                loaded,
                declared = declared.len(),
                without_their_dxil = %uncompiled.join(" "),
                "shader replacements: CMAC_PROMOTE_REPLACED is on and not every declared promoted form was loaded; a \
                 declaration without its .dxil is the sources' folder in place of the compiled one"
            );
        }
    });
}

/// The file names of `paths` (those that are not valid Unicode left out).
fn file_names(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().filter_map(|p| p.file_name()?.to_str().map(str::to_owned)).collect()
}

/// Whether `name` is an HLSL source, by its extension in any case.
fn is_hlsl(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("hlsl"))
}

/// Why a folder that gave no usable replacement deserves a warning: every
/// program then runs as translated, and the ray tracing programs among them
/// (the distant shadow traces, the shadow rays, the VBuffer trace) walk the
/// console's own structures, which nothing builds under host ray tracing, so
/// their effects silently miss (`rt::walks_unbuilt`). The usual cause is
/// naming the HLSL sources (`shaders\replace`) in place of the compiled
/// folder the build writes (`target\shader-replace`). `None` when something
/// is usable.
fn nothing_usable(usable: usize, names: &[String]) -> Option<String> {
    if usable > 0 {
        return None;
    }
    let sources = names.iter().filter(|n| is_hlsl(n)).count();
    Some(if sources > 0 {
        format!(
            "no usable replacement: the folder holds {sources} HLSL sources (.hlsl), not compiled .dxil files; \
             name the compiled folder the build writes (target\\shader-replace, or bin\\shader-replace in the \
             package). Without them ray traced shadows and reflections are missing"
        )
    } else {
        "no usable replacement in the folder: every program runs as translated, and ray traced shadows and \
         reflections are missing (CMAC_SHADER_REPLACE=0 is the way to run without them on purpose)"
            .to_owned()
    })
}

#[cfg(test)]
#[test]
fn a_folder_of_sources_or_of_nothing_is_warned_about_and_a_usable_one_is_not() {
    let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    let sources = names(&["002e93a6cc2aa355.compute.hlsl", "002e93a6cc2aa355.compute.views"]);
    assert!(nothing_usable(0, &sources).is_some_and(|w| w.contains("1 HLSL sources") && w.contains("target\\shader-replace")));
    assert!(nothing_usable(0, &names(&[])).is_some_and(|w| w.contains("no usable replacement in the folder")));
    assert_eq!(nothing_usable(85, &sources), None);
    // Any case of the extension.
    assert!(nothing_usable(0, &names(&["002E93A6CC2AA355.COMPUTE.HLSL"])).is_some_and(|w| w.contains("1 HLSL sources")));
}

#[cfg(test)]
#[test]
fn a_folder_of_hlsl_sources_reads_as_nothing_usable_and_its_names_give_the_hint() {
    let dir = std::env::temp_dir().join(format!("cmac-shader-replace-sources-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["002e93a6cc2aa355.compute.hlsl", "02737aba304c298a.compute.HLSL", "002e93a6cc2aa355.compute.views"] {
        std::fs::write(dir.join(name), b"// source, not a container").unwrap();
    }
    let files = read(&dir).expect("a readable folder");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
    paths.sort();
    let warning = nothing_usable(files.len(), &file_names(&paths));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(files.is_empty());
    assert!(warning.is_some_and(|w| w.contains("2 HLSL sources") && w.contains("target\\shader-replace")));
}

/// The (hash, stage name, stage) a file of the folder is for, by its name:
/// `<16 lower-case hex digits>.<stage><suffix>`.
fn key(name: &str, suffix: &str) -> Option<(String, &'static str, ShaderKind)> {
    name.strip_suffix(suffix)
        .and_then(|stem| stem.split_once('.'))
        .filter(|(hash, _)| ReplacementHash::parse(hash).is_some())
        .and_then(|(hash, stage)| STAGES.iter().find(|s| s.0 == stage).map(|s| (hash.to_owned(), s.0, s.1)))
}

/// The structure views a `.views` file declares: one per line, `<k> <root
/// parameter> <dword>` (decimal; `#` begins a comment), `k` below
/// `RTAS_VIEWS` and each at most once, the dword a multiple of 8 (a view
/// descriptor is 32 bytes), optionally followed by the word `positions`
/// ([`View`]); and a line `heap` for a replacement that also picks
/// structures from the view heap. Whether it has that line.
fn views(path: &Path) -> Result<(Vec<View>, bool), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("unreadable: {e}"))?;
    let mut views: Vec<View> = Vec::new();
    let mut heap = false;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line == "heap" {
            heap = true;
            continue;
        }
        let bad =
            |what: &str| format!("line {}: {what} (a line is `<k> <root parameter> <dword>` [positions])", n + 1);
        let mut words: Vec<&str> = line.split_whitespace().collect();
        let positions = words.len() == 4 && words[3] == "positions";
        if positions {
            words.pop();
        }
        let words: Vec<u32> = words
            .into_iter()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| bad("not three decimal numbers"))?;
        let &[k, slot, dword] = words.as_slice() else {
            return Err(bad("not three numbers"));
        };
        if k >= u32::from(RTAS_VIEWS) {
            return Err(bad(&format!("structure view {k}: there are {RTAS_VIEWS} (t{SLOT_RTAS}..)")));
        }
        let slot = u8::try_from(slot).map_err(|_| bad(&format!("root parameter {slot}")))?;
        if dword % 8 != 0 {
            return Err(bad(&format!("dword {dword} is not the start of a descriptor (a multiple of 8)")));
        }
        if views.iter().any(|v| u32::from(v.k) == k) {
            return Err(bad(&format!("structure view {k} declared twice")));
        }
        views.push(View { k: k as u8, slot, dword, positions });
    }
    if views.is_empty() {
        return Err("it declares no structure view".to_owned());
    }
    Ok((views, heap))
}

/// What an `.interface` file declares ([`Interface`]).
fn read_interface(path: &Path) -> Result<Interface, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("unreadable: {e}"))?;
    let mut f = Interface::default();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: {what}", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["user", index, "group-base"] => {
                let index = index.parse().map_err(|_| bad("not a decimal user-data dword"))?;
                if f.group_base.replace(index).is_some() {
                    return Err(bad("the group base declared twice"));
                }
            }
            ["strides"] => f.strides = true,
            ["sampler", at, w @ ..] if (4..=5).contains(&w.len()) => {
                let at: usize = at.parse().map_err(|_| bad("not a decimal sampler number"))?;
                if at != f.samplers.len() {
                    return Err(bad(&format!("sampler {at} where s{} comes next", f.samplers.len())));
                }
                let compare = match w.get(4) {
                    None => false,
                    Some(&"compare") => true,
                    Some(_) => return Err(bad("the word after the sampler's four is not `compare`")),
                };
                let mut words = [0u32; 4];
                for (k, word) in w[..4].iter().enumerate() {
                    words[k] = u32::from_str_radix(word.trim_start_matches("0x"), 16)
                        .map_err(|_| bad("a sampler word that is not hex"))?;
                }
                f.samplers.push((words, compare));
            }
            _ => {
                return Err(bad(
                    "not `user <index> group-base`, `strides` or `sampler <n> <four hex words> [compare]`",
                ));
            }
        }
    }
    Ok(f)
}

/// A file of the folder: its key (hash, stage) and contents, or why it is
/// refused.
fn load(path: &Path) -> Result<((String, &'static str), File), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let Some((hash, stage, kind)) = key(name, ".dxil") else {
        return Err(
            "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.dxil (or .views, a declaration)".to_owned()
        );
    };
    let mut bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
    let c = Container::parse(&bytes).map_err(|e| format!("its container does not parse ({e})"))?;
    if c.size != bytes.len() {
        return Err(format!("{} bytes, its container {}", bytes.len(), c.size));
    }
    let part = c.part(FourCC::DXIL).ok_or("a container without a DXIL part")?;
    let program = DxilProgram::parse(part.data).map_err(|e| format!("its DXIL part does not parse: {e}"))?;
    if program.kind != kind {
        return Err(format!("a {:?} program, named {stage}", program.kind));
    }
    if c.part(FourCC::RTS0).is_some() {
        return Err("it has a root signature of its own (RTS0); the host's is made from the translation".to_owned());
    }
    let bindings = bindings(&c)?;
    let native_16bit = uses_native_16bit(&c);
    let digest = cmac_shader::emit::container_digest(&bytes);
    let digest_set = bytes[4..20] != digest;
    if digest_set {
        bytes[4..20].copy_from_slice(&digest);
    }
    let file = File {
        path: path.to_owned(),
        bytes,
        digest_set,
        bindings,
        native_16bit,
        views: Vec::new(),
        heap: false,
        interface: None,
        wide: None,
        gi: None,
        od: None,
        atlas: None,
        tiles: None,
        counted: None,
        promoted: None,
        zero: None,
        wide_tiles: None,
        native: None,
    };
    Ok(((hash, stage), file))
}

/// `SFI0`'s feature bit for native 16-bit (low precision) types, which dxc
/// sets for a program compiled with `-enable-16bit-types` that uses them
/// (`float16_t`, `uint16_t`).
const SFI0_NATIVE_LOW_PRECISION: u64 = 1 << 18;

/// Whether the container's program uses native 16-bit types (its `SFI0`
/// feature bits), which only a device with native 16-bit shader operations
/// runs.
fn uses_native_16bit(c: &Container) -> bool {
    c.part(FourCC::SFI0)
        .and_then(|p| p.data.get(..8))
        .is_some_and(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")) & SFI0_NATIVE_LOW_PRECISION != 0)
}

/// Why a replacement cannot run on the host device, if it cannot: its
/// program uses native 16-bit types (`uses`) and the device reports no
/// native 16-bit shader operations (`device`, `crate::host::native_16bit_ops`).
/// An unknown answer (no host device yet, as offline, or a failed query)
/// refuses nothing: the pipeline's creation is then the test.
fn device_refusal(uses: bool, device: Option<bool>) -> Option<&'static str> {
    (uses && device == Some(false)).then_some(
        "it uses native 16-bit types (float16_t) and the host device has no native 16-bit shader operations",
    )
}

/// The resources a container binds by register (`PSV0`: the runtime
/// info's size and the info, the resource count, the record size, the
/// records, each starting type, space, lower and upper register, from
/// version 1 (24-byte records) then the resource kind and flags).
fn bindings(c: &Container) -> Result<Vec<Binding>, String> {
    let psv = c.part(FourCC::PSV0).ok_or("no PSV0 part: its bindings cannot be checked")?.data;
    let word = |at: usize| {
        psv.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
            .ok_or_else(|| "a PSV0 part cut short".to_owned())
    };
    let info = word(0)? as usize;
    let count = word(4 + info)? as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let stride = word(8 + info)? as usize;
    if stride < 16 {
        return Err(format!("PSV0 resource records of {stride} bytes"));
    }
    (0..count)
        .map(|i| {
            let at = 12 + info + i * stride;
            Ok(Binding {
                kind: word(at)?,
                space: word(at + 4)?,
                lower: word(at + 8)?,
                upper: word(at + 12)?,
                structure: stride >= 24 && word(at + 16)? == KIND_STRUCTURE,
            })
        })
        .collect()
}

/// Whether the host's root signature declares register `register` of
/// binding `b`'s kind for a stage translated as `host`
/// (`pipeline::host::HostPipeline::new`): user data as root constants at
/// `b0 space0`, root views at `b/t/u<root parameter> space1` (SRVs and UAVs
/// are raw views or, the layer's own, root descriptors), immediate samplers
/// at `s<n> space0`. A structure binds only at a host structure's slot
/// (`t<SLOT_RTAS + k>`), and nothing else does.
fn declared(host: &HostShader, b: &Binding, register: u32) -> bool {
    let root = |slots: &[u8]| b.space == ROOT_CBV_SPACE && u8::try_from(register).is_ok_and(|r| slots.contains(&r));
    match b.kind {
        2 => {
            (b.space == USER_DATA_SPACE && register == 0 && host.user_data_dwords() > 0) || root(&host.root_cbvs)
        }
        4 => root(&host.root_srvs) && u8::try_from(register).is_ok_and(is_rtas_slot) == b.structure,
        7 => root(&host.root_uavs),
        1 => b.space == SAMPLER_SPACE && (register as usize) < host.static_samplers.len(),
        _ => false,
    }
}

/// What the host declares for a stage translated as `host`, for the log.
fn interface(host: &HostShader) -> String {
    let slots = |s: &[u8]| s.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let user = host
        .user_data
        .iter()
        .map(|u| format!("{}:{}/{:?}/{}", u.index, u.slot, u.root, u.dword))
        .collect::<Vec<_>>()
        .join(" ");
    let (structures, raw): (Vec<u8>, Vec<u8>) = host.root_srvs.iter().partition(|&&s| is_rtas_slot(s));
    format!(
        "user data b0 space0 {} dwords [dword:root parameter/type/dword {user}]; root CBVs b space1 [{}]; raw SRVs t \
         space1 [{}]; structures t space1 [{}]; raw UAVs u space1 [{}]; immediate samplers s0..s{} space0",
        host.user_data_dwords(),
        slots(&host.root_cbvs),
        slots(&raw),
        slots(&structures),
        slots(&host.root_uavs),
        host.static_samplers.len() as i64 - 1,
    )
}

/// The declared structure views, for the log: `t<slot>=<root parameter>/<dword>`, and
/// `+positions` for one declared with them.
fn views_text(views: &[View]) -> String {
    if views.is_empty() {
        return "none declared".to_owned();
    }
    let positions = |v: &View| {
        if v.positions {
            format!("+positions(u{},u{})", crate::rt::SLOT_INSTANCES + v.k, crate::rt::SLOT_POOL)
        } else {
            String::new()
        }
    };
    views
        .iter()
        .map(|v| format!("t{}={}/{}{}", SLOT_RTAS + v.k, v.slot, v.dword, positions(v)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a container binds the positions' pool (`u<SLOT_POOL> space1`).
fn reads_positions(file: &File) -> bool {
    file.bindings.iter().any(|b| {
        b.kind == 7 && b.space == ROOT_CBV_SPACE && (b.lower..=b.upper).contains(&u32::from(crate::rt::SLOT_POOL))
    })
}

/// vkd3d-proton's hash of a shader (`vkd3d_shader_hash`, FNV-1 over the
/// bytes): the name of its dumps (`VKD3D_SHADER_DUMP_PATH`).
fn fnv1(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| h.wrapping_mul(0x0000_0100_0000_01b3) ^ u64::from(b))
}

/// `host` with the structure views `views` declared as the translation of a
/// substituted walk declares them (`emit::sites`): root SRV `SLOT_RTAS + k`,
/// and a user-data dword of kind `USER_RTAS + k` naming the view's table and
/// dword, at the first dword after the translation's last (so the root
/// constants, `user_data_dwords`, cover it). A view the translation already
/// declares must be declared at the same place; why not otherwise.
fn with_views(host: &HostShader, views: &[View]) -> Result<HostShader, String> {
    let mut with = host.clone();
    for v in views {
        let root = RootType::Other(USER_RTAS + u32::from(v.k));
        if let Some(u) = host.user_data.iter().find(|u| u.root == root) {
            if (u.slot, u.dword) != (v.slot, v.dword) {
                return Err(format!(
                    "it declares structure view {} at root parameter {} dword {}, the translation at root parameter {} \
                     dword {}",
                    v.k, v.slot, v.dword, u.slot, u.dword
                ));
            }
        } else {
            let index = with.user_data.iter().map(|u| u.index + 1).max().unwrap_or(0);
            with.user_data.push(UserData { index, slot: v.slot, root, dword: v.dword });
        }
        let slot = SLOT_RTAS + v.k;
        if !with.root_srvs.contains(&slot) {
            with.root_srvs.push(slot);
        }
        if v.positions {
            for slot in [crate::rt::SLOT_INSTANCES + v.k, crate::rt::SLOT_POOL, SLOT_RT_COUNTS] {
                if !with.root_uavs.contains(&slot) {
                    with.root_uavs.push(slot);
                }
            }
        }
    }
    Ok(with)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NvidiaShadowPolicy {
    UseO3,
    UseOd,
    SkipByOverride,
    SkipMissingOd,
}

/// DXIL byte-size ceiling below which the refactored structured `-O3`
/// replacement for `191ecaed66eea3b1` (`CS_ShadowRenderTiledCascades`) avoids
/// NVIDIA Blackwell 616-620 `ptxas` OOM (#249/#230/#520/#750). The legacy flat
/// `-O3` DXIL is ~173 KB (~5,182 PHIs) and triggers `ptxas` OOM, whereas the
/// structured `-O3` DXIL is ~41 KB (~269 PHIs) and compiles cleanly in ~244 ms /
/// ~96 MB RAM. Any replacement larger than this ceiling keeps the `-Od` / skip
/// safety fallback.
const STRUCTURED_O3_MAX_BYTES: usize = 80_000;

/// Selects how `191ecaed66eea3b1` (`CS_ShadowRenderTiledCascades`) is loaded:
/// - Only NVIDIA Blackwell (`RTX 50xx`) on `616.00..621.00` triggers `ptxas` OOM
///   (#249/#230/#520/#750) on large flat `-O3` packs (`o3_bytes > STRUCTURED_O3_MAX_BYTES`);
///   those automatically select the `-Od` sidecar (falling back to `SkipMissingOd`
///   if `nvidia-od/` is absent).
/// - Compact structured `-O3` replacements (`o3_bytes <= STRUCTURED_O3_MAX_BYTES`)
///   compile cleanly on Blackwell 616-620 without OOM and are used directly (`UseO3`).
/// - Ada/Ampere/Turing (`#1201`) keep the `-O3` replacement so blocky shadows do not regress.
/// - `CMAC_NVIDIA_SHADOW_REPLACE` overrides: `1`/`o3`/`on`, `od`, or `0`/`off`/`skip`.
fn nvidia_shadow_policy(
    hash: &str,
    stage: &str,
    env_override: Option<&str>,
    driver_version: Option<u32>,
    is_blackwell: bool,
    has_od: bool,
    o3_bytes: usize,
) -> NvidiaShadowPolicy {
    if stage != "compute" || hash != "191ecaed66eea3b1" {
        return NvidiaShadowPolicy::UseO3;
    }
    match env_override.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "o3" | "on") => return NvidiaShadowPolicy::UseO3,
        Some("od") => {
            return if has_od {
                NvidiaShadowPolicy::UseOd
            } else {
                NvidiaShadowPolicy::UseO3
            };
        }
        Some("0" | "off" | "skip") => return NvidiaShadowPolicy::SkipByOverride,
        _ => {}
    }
    if is_blackwell && driver_version.is_some_and(|v| (61600..62100).contains(&v)) {
        if o3_bytes <= STRUCTURED_O3_MAX_BYTES {
            return NvidiaShadowPolicy::UseO3;
        }
        return if has_od {
            NvidiaShadowPolicy::UseOd
        } else {
            NvidiaShadowPolicy::SkipMissingOd
        };
    }
    NvidiaShadowPolicy::UseO3
}

/// Reads NVIDIA driver/Blackwell metadata only if the host D3D12 device is
/// already initialized. Offline `cmac translate` runs without a host device and
/// must not lazily initialize D3D12 here, because host creation mutates the
/// process-wide `HOST_MAX_WAVE` mid-run (#3238).
fn initialized_nvidia_shadow_info<T>(
    cell: &std::sync::OnceLock<Option<T>>,
    inspect: impl FnOnce(&T) -> (Option<u32>, bool),
) -> (Option<u32>, bool) {
    match crate::host::initialized(cell) {
        Some(host) => inspect(host),
        None => (None, false),
    }
}

/// 2026-12-15: use an optional variant only in the live compute pipeline,
/// after the ordinary replacement has passed all of its checks. An offline
/// translation or fallback needs no knowledge of the extra slot words.
pub(crate) fn gi_variant(
    hash: &str,
    host: &HostShader,
    current: &[u8],
) -> Option<(Gi, &'static [u8])> {
    let pass = Gi::enabled(hash, "compute")?;
    let base = file(hash, "compute")?;
    if let Some(bytes) = pass.checked(base, current, &host.user_data, &host.root_srvs) {
        Some((pass, bytes))
    } else {
        // 2026-12-17. Distinguish a missing sidecar from a root layout
        // change as seen in the Rev 9 drive. Keep the ordinary fallback.
        tracing::warn!(hash, ?pass, installed = base.gi.is_some(), layout = pass.compatible(&host.user_data),
            entries = host.user_data.len(), "missing or incompatible GI slots, keeping the ordinary replacement");
        None
    }
}

/// 2026-12-18. The folder of the replacements' promoted forms.
const PROMOTED_DIR: &str = "promoted";

/// 2026-12-18. `CMAC_PROMOTE_REPLACED` (off unless `1`, `on`, `true` or `yes`): a compute
/// replacement that has a promoted form in `promoted/` runs that form.
pub(crate) fn promote_replaced() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = retire_asked(std::env::var("CMAC_PROMOTE_REPLACED").ok().as_deref());
        if on {
            tracing::info!(
                "shader replacements: the promoted forms in promoted/ are used where a replacement has one \
                 (CMAC_PROMOTE_REPLACED)"
            );
        }
        on
    })
}

/// 2026-12-18. The promoted form of a replacement: the same program compiled to read views
/// of the title's tables through root parameters of the host's own (root constant buffer
/// views `b128` on in space 1, tables of one view at `t<n>` and `u<n>` in space 2) where the
/// replacement beside it reads the tables' lists and the view heap, with the file that
/// declares which entry of which table each register reads (`<hash>.<stage>.promoted`).
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 0.7.2 to 0.7.7, its replacements' `.cbvs`,
/// `.srvs`, `.tsrvs` and `.tuavs` sidecars, after @frizzynero's Whiskey v0.1.1. One file
/// here, and no root shader resource views: vodka's are views of tables like the others.
pub(crate) struct PromotedForm {
    path: PathBuf,
    /// The container, its digest right.
    pub(crate) bytes: Vec<u8>,
    bindings: Vec<Binding>,
    /// What the form's file declares.
    pub(crate) promoted: cmac_shader::emit::Promoted,
    /// The user-data dword it reads its raw views' shifts from
    /// (`cmac_shader::emit::USER_PROMOTED_SHIFTS`), if it declares one.
    pub(crate) shifts: Option<u32>,
}

/// What a `.promoted` file declares, one per line (`#` begins a comment), numbers decimal:
/// - `cbv <register> <table root parameter> <entry>`: the constant buffer `b<register>
///   space1`, from 128 up, is the constant view at that entry of that table;
/// - `srv <register> <table root parameter> <entry> <tex2d|buf|raw>`: `t<register> space2`
///   is the view there, a 2D texture, a typed buffer or a raw buffer;
/// - `uav <register> <table root parameter> <entry> <tex2d|buf|raw>`: `u<register> space2`;
/// - `shifts <dword>`: the user-data dword of the raw views' shifts, two bits each in the
///   order of the file's raw `srv` lines, then its raw `uav` lines.
///
/// Each register once, in rising order within its kind.
fn promoted_declared(text: &str) -> Result<(cmac_shader::emit::Promoted, Option<u32>), String> {
    use cmac_shader::emit::{PROMOTED_CBV_BASE, PROMOTED_SHAPE_RAW};
    let mut promoted = cmac_shader::emit::Promoted::default();
    let mut shifts = None;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: {what}", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = |word: &str| word.parse::<u32>().map_err(|_| bad("a number that is not decimal"));
        let small = |word: &str| number(word).and_then(|v| u8::try_from(v).map_err(|_| bad("a register or root parameter past 255")));
        match words.as_slice() {
            ["shifts", dword] => {
                if shifts.replace(number(dword)?).is_some() {
                    return Err(bad("the shifts dword declared twice"));
                }
            }
            ["cbv", register, table, entry] => {
                let register = small(register)?;
                if register < PROMOTED_CBV_BASE || promoted.cbvs.last().is_some_and(|last| last.0 >= register) {
                    return Err(bad("a constant buffer register below 128, or not above the one before"));
                }
                promoted.cbvs.push((register, small(table)?, number(entry)?));
            }
            [kind @ ("srv" | "uav"), register, table, entry, shape] => {
                let shape = match *shape {
                    "tex2d" => 2,
                    "buf" => 10,
                    "raw" => PROMOTED_SHAPE_RAW,
                    _ => return Err(bad("a shape that is not tex2d, buf or raw")),
                };
                let views = if *kind == "uav" { &mut promoted.table_uavs } else { &mut promoted.table_srvs };
                let register = small(register)?;
                if views.last().is_some_and(|last| last.0 >= register) {
                    return Err(bad("a register not above the one before"));
                }
                views.push((register, small(table)?, number(entry)?, shape));
            }
            _ => {
                return Err(bad(
                    "not `cbv <register> <table> <entry>`, `srv|uav <register> <table> <entry> <tex2d|buf|raw>` or \
                     `shifts <dword>`",
                ));
            }
        }
    }
    let raw = promoted.table_srvs.iter().chain(&promoted.table_uavs).filter(|v| v.3 == PROMOTED_SHAPE_RAW).count();
    if promoted.is_empty() {
        return Err("it declares no binding".to_owned());
    }
    if raw > 16 || (raw > 0 && shifts.is_none()) {
        return Err(format!("{raw} raw views: at most 16, and with a `shifts` line"));
    }
    Ok((promoted, shifts))
}

/// The promoted form at `path` (`promoted/<hash>.<stage>.dxil`) with the declaration beside
/// it. None without the container; refused, with a line, if either does not read or they do
/// not agree: every register the container binds in the promoted views' spaces is declared
/// with its kind. A declared register the container does not bind is left out (the compiler
/// drops what the code does not read), but for a raw view, whose place among the shifts
/// stays.
fn load_promoted(path: &Path, refused: &mut u64) -> Option<PromotedForm> {
    use cmac_shader::emit::{PROMOTED_CBV_BASE, PROMOTED_SHAPE_RAW, PROMOTED_TABLE_SPACE};
    if !path.is_file() {
        return None;
    }
    let made = (|| {
        let (_, file) = load(path)?;
        if file.digest_set {
            return Err("its digest is not right (compiled without validation)".to_owned());
        }
        let declaration = path.with_extension("promoted");
        let text = std::fs::read_to_string(&declaration).map_err(|e| format!("{}: {e}", declaration.display()))?;
        let (mut promoted, shifts) = promoted_declared(&text).map_err(|why| format!("{}: {why}", declaration.display()))?;
        let binds = |kinds: std::ops::RangeInclusive<u32>, space: u32, register: u8| {
            file.bindings.iter().any(|b| {
                kinds.contains(&b.kind) && !b.structure && b.space == space && (b.lower..=b.upper).contains(&u32::from(register))
            })
        };
        for b in &file.bindings {
            let declared = |register: u32| {
                let register = u8::try_from(register).ok();
                match (b.kind, b.space) {
                    (2, ROOT_CBV_SPACE) if b.lower >= u32::from(PROMOTED_CBV_BASE) => {
                        promoted.cbvs.iter().any(|p| Some(p.0) == register)
                    }
                    (3..=5, PROMOTED_TABLE_SPACE) => promoted
                        .table_srvs
                        .iter()
                        .any(|p| Some(p.0) == register && (b.kind == 4) == (p.3 == PROMOTED_SHAPE_RAW)),
                    (6..=7, PROMOTED_TABLE_SPACE) => promoted
                        .table_uavs
                        .iter()
                        .any(|p| Some(p.0) == register && (b.kind == 7) == (p.3 == PROMOTED_SHAPE_RAW)),
                    (_, PROMOTED_TABLE_SPACE) => false,
                    // (The rest is the replacement's own interface: `promoted_form`.)
                    _ => true,
                }
            };
            if b.upper < b.lower || b.upper - b.lower >= 256 || !(b.lower..=b.upper).all(declared) {
                return Err(format!("it binds {b}, which {} does not declare so", declaration.display()));
            }
        }
        promoted.cbvs.retain(|p| binds(2..=2, ROOT_CBV_SPACE, p.0));
        promoted.table_srvs.retain(|p| p.3 == PROMOTED_SHAPE_RAW || binds(3..=5, PROMOTED_TABLE_SPACE, p.0));
        promoted.table_uavs.retain(|p| p.3 == PROMOTED_SHAPE_RAW || binds(6..=7, PROMOTED_TABLE_SPACE, p.0));
        Ok(PromotedForm { path: path.to_owned(), bytes: file.bytes, bindings: file.bindings, promoted, shifts })
    })();
    match made {
        Ok(form) => Some(form),
        Err(why) => {
            *refused += 1;
            tracing::warn!(file = %path.display(), "promoted shader replacement refused: {why}; the replacement runs as it is");
            None
        }
    }
}

/// 2026-12-18. The promoted form to run in place of compute program `hash`'s replacement, whose
/// code `current` the pipeline has and whose interface is `host` (`CMAC_PROMOTE_REPLACED`).
/// None, with a line where one is installed and not usable, unless: the replacement is the
/// folder's ordinary one for the heap in use, without structure views or an interface file
/// of its own; the stage reads its tables through lists (the bind finds each view's slot
/// there); every table the form names is one of the stage's; its shifts dword is one the
/// stage's user data has and no other entry uses; and the host declares the rest of what the
/// form binds, as for any replacement.
pub(crate) fn promoted_form(hash: &str, host: &HostShader, current: &[u8]) -> Option<&'static PromotedForm> {
    if !promote_replaced() {
        return None;
    }
    let base = file(hash, "compute")?;
    let form = base.promoted.as_deref()?;
    let why = if device_refusal(uses_native_16bit_bytes(&form.bytes), crate::host::native_16bit_ops()).is_some() {
        Some("it uses native 16-bit types the host device lacks".to_owned())
    } else {
        promoted_refusal(base, form, host, current)
    };
    match why {
        None => Some(form),
        Some(why) => {
            REFUSED.fetch_add(1, Relaxed);
            tracing::warn!(hash, file = %form.path.display(), "promoted shader replacement not used: {why}; the replacement runs as it is");
            None
        }
    }
}

/// Why `form` cannot run in place of the replacement `base` whose code `current` a stage with
/// the interface `host` has ([`promoted_form`]); None if it can.
fn promoted_refusal(base: &File, form: &PromotedForm, host: &HostShader, current: &[u8]) -> Option<String> {
    let tabled = |slot: u8| host.user_data.iter().any(|u| u.root == RootType::Table && u.slot == slot);
    let promoted = &form.promoted;
    if host.stage != HwStage::Cs || !base.views.is_empty() || base.interface.is_some() || base.bytes != current {
        Some("the replacement in use is not the folder's ordinary one".to_owned())
    } else if !host.root_srvs.contains(&SLOT_TABLES) {
        Some("the stage reads no table list".to_owned())
    } else if let Some(slot) = (promoted.cbvs.iter().map(|p| p.1))
        .chain(promoted.table_srvs.iter().chain(&promoted.table_uavs).map(|p| p.1))
        .find(|&slot| !tabled(slot))
    {
        Some(format!("root parameter {slot} is no table of the stage's"))
    } else if form.shifts.is_some_and(|d| d >= host.user_data_dwords() || host.user_data.iter().any(|u| u.index == d)) {
        Some("its shifts dword is not a free dword of the stage's user data".to_owned())
    } else {
        form.bindings
            .iter()
            .filter(|b| {
                b.space != cmac_shader::emit::PROMOTED_TABLE_SPACE
                    && !(b.kind == 2 && b.space == ROOT_CBV_SPACE && b.lower >= u32::from(cmac_shader::emit::PROMOTED_CBV_BASE))
            })
            .find(|b| !(b.lower..=b.upper).all(|r| declared(host, b, r)))
            .map(|b| format!("it binds {b}, which the host does not declare for this program"))
    }
}

/// The promoted form at `path` with its declaration, for the tests that create its pipeline
/// (`pipeline::host`).
#[cfg(test)]
pub(crate) fn promoted_form_at(path: &Path) -> Option<PromotedForm> {
    load_promoted(path, &mut 0)
}
/// Whether the container `bytes` uses native 16-bit types ([`uses_native_16bit`]).
fn uses_native_16bit_bytes(bytes: &[u8]) -> bool {
    Container::parse(bytes).is_ok_and(|c| uses_native_16bit(&c))
}

#[cfg(test)]
#[test]
fn a_promoted_declaration_reads_as_written_and_a_wrong_one_is_refused() {
    let (promoted, shifts) = promoted_declared(
        "# a comment\ncbv 128 1 28\ncbv 129 0 123 # the tile constants\nsrv 0 0 86 tex2d\nsrv 1 1 1 buf\nsrv 2 0 35 raw\n\
         uav 0 1 16 tex2d\nshifts 7\n",
    )
    .unwrap();
    assert_eq!(promoted.cbvs, [(128, 1, 28), (129, 0, 123)]);
    assert_eq!(promoted.table_srvs, [(0, 0, 86, 2), (1, 1, 1, 10), (2, 0, 35, 11)]);
    assert_eq!(promoted.table_uavs, [(0, 1, 16, 2)]);
    assert_eq!(shifts, Some(7));
    for wrong in [
        "",
        "cbv 127 1 28",
        "cbv 128 1 28\ncbv 128 0 1",
        "srv 1 0 1 tex2d\nsrv 0 0 2 tex2d",
        "srv 0 0 1 cube",
        "srv 0 0 1 raw",
        "srv 0 0 1 tex2d\nshifts 7\nshifts 7",
        "srv 0 300 1 tex2d",
        "table 0 0 1",
    ] {
        assert!(promoted_declared(wrong).is_err(), "{wrong:?}");
    }
}

// 2026-12-18. What a folder's `promoted/` declares, and which of its declarations have no
// compiled program beside them (the sources' folder delivered in place of the compiled one).
#[cfg(test)]
#[test]
fn a_promoted_declaration_without_its_compiled_program_is_named() {
    let root = std::env::temp_dir().join(format!("cmac-shader-replace-promoted-{}", std::process::id()));
    assert_eq!(promoted_in(&root), (Vec::new(), Vec::new()));
    let dir = root.join(PROMOTED_DIR);
    std::fs::create_dir_all(&dir).unwrap();
    for name in [
        "34fb51b8a0312e82.compute.promoted",
        "34fb51b8a0312e82.compute.hlsl",
        "2dc364df5d3278b8.compute.promoted",
        "2dc364df5d3278b8.compute.dxil",
        "940c2635dc1312f4.compute.dxil",
    ] {
        std::fs::write(dir.join(name), b"").unwrap();
    }
    let (declared, uncompiled) = promoted_in(&root);
    assert_eq!(declared, ["2dc364df5d3278b8.compute", "34fb51b8a0312e82.compute"]);
    assert_eq!(uncompiled, ["34fb51b8a0312e82.compute"]);
    std::fs::remove_dir_all(&root).unwrap();
}

// 2026-12-18. The build's promoted forms against the interface the three GI programs'
// translations have (two tables at user-data dwords 4 and 5, the group base at 6 for the two
// probe passes, eight dwords, two immediate samplers), as `gi_slots_installed_pairs_pass_the_runtime_guard`
// has it: read with their declarations, fit, and refused for each thing that would not.
// (Later that day: and the material masks' program, f0c91b4d2578f5bf, whose sixth dword is a
// root constant and which has one immediate sampler.)
#[cfg(test)]
#[test]
#[ignore = "requires the app build's compiled replacements and their promoted forms"]
fn promoted_forms_installed_fit_the_gi_programs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let sampler = StaticSampler::from_words([0; 4]);
    let group_base = || Some(RootType::Other(USER_GROUP_BASE));
    for (hash, sixth, constants, views, stores, raw) in [
        ("34fb51b8a0312e82", None, 4, 23, 11, 3),
        ("2dc364df5d3278b8", group_base(), 3, 22, 6, 6),
        ("940c2635dc1312f4", group_base(), 3, 28, 6, 7),
        ("f0c91b4d2578f5bf", Some(RootType::Constants), 5, 23, 7, 7),
    ] {
        let name = format!("{hash}.compute.dxil");
        let (_, base) = load(&dir.join(&name)).unwrap();
        let mut refused = 0;
        let form = load_promoted(&dir.join(PROMOTED_DIR).join(&name), &mut refused).expect("a promoted form");
        assert_eq!(refused, 0);
        let p = &form.promoted;
        assert_eq!((p.cbvs.len(), form.shifts), (constants, Some(7)), "{hash}");
        // A register the code does not read may be left out, never a raw view.
        assert!(p.table_srvs.len() <= views && p.table_uavs.len() <= stores, "{hash}");
        let raw_views = p.table_srvs.iter().filter(|v| v.3 == cmac_shader::emit::PROMOTED_SHAPE_RAW).count();
        assert_eq!(raw_views, raw, "{hash}");
        assert_ne!(form.bytes, base.bytes);
        let mut user_data = vec![
            UserData { slot: 0, index: 4, root: RootType::Table, dword: 0 },
            UserData { slot: 1, index: 5, root: RootType::Table, dword: 0 },
        ];
        if let Some(root) = sixth {
            user_data.push(UserData { slot: 0, index: 6, root, dword: 0 });
        }
        let mut host = HostShader {
            stage: HwStage::Cs,
            dxil: base.bytes.clone(),
            user_data,
            samplers: Vec::new(),
            static_samplers: vec![sampler; 2],
            root_cbvs: Vec::new(),
            root_srvs: vec![SLOT_TABLES, SLOT_SHIFTS],
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: Vec::new(),
            half_accesses: 0,
            lds_meetings: [0, 0],
            constant_reads: Vec::new(),
            slot_views: Vec::new(),
            promoted: Default::default(),
        };
        assert_eq!(host.user_data_dwords(), 8);
        assert_eq!(promoted_refusal(&base, &form, &host, &base.bytes), None, "{hash}");
        // The root parameters it adds, with the stage's own (eight dwords of user data, the
        // lists' table, the shifts' root view), fit a root signature.
        let dwords = 8 + 1 + 2 + p.root_dwords();
        assert!(dwords <= cmac_shader::emit::ROOT_SIGNATURE_DWORDS, "{hash}: {dwords} DWORDs");
        // Not on another code than the folder's replacement, without lists, with its shifts
        // dword taken, or without one of its tables.
        assert!(promoted_refusal(&base, &form, &host, &form.bytes).is_some());
        host.root_srvs.retain(|&s| s != SLOT_TABLES);
        assert!(promoted_refusal(&base, &form, &host, &base.bytes).is_some());
        host.root_srvs.push(SLOT_TABLES);
        host.user_data.push(UserData { slot: 0, index: 7, root: RootType::Constants, dword: 0 });
        assert!(promoted_refusal(&base, &form, &host, &base.bytes).is_some());
        host.user_data.pop();
        host.user_data.retain(|u| u.slot != 1);
        assert!(promoted_refusal(&base, &form, &host, &base.bytes).is_some());
    }
}

// 2026-12-17. Test the larp-more-better performance hypothesis one
// compute family at a time. This is a local allowlist, not a bulk bypass.
// RT entries must also pass the translated structure contract below.
type TrialFamily = (&'static str, &'static [&'static str]);
const TRANSLATION_TRIALS: &[TrialFamily] = &[
    ("gi", &["2dc364df5d3278b8", "940c2635dc1312f4", "34fb51b8a0312e82"]),
    ("signals", &["b1317a69b11072be", "eae3498e6553afa8", "f0c91b4d2578f5bf"]),
    ("lighting", &[
        "0908c3a85098c08c", "a25ed0e3d4d521ba", "6871d6e4b3ac9a10", "926c46bab3b86bd6", "a10179ab7eda0dc3",
    ]),
    ("shadows", &["32ed072b9f845048", "f607780aa8e502d0"]),
    ("geometry", &[
        "0873f80dd84a3c5c", "36f04a4ed0ad1d9b", "3592426e3e9142d8", "b58eb3ca6ee46427", "f22a76fcb967ee59",
    ]),
];

/// 2026-12-17. One named experiment or ordinary replacements. A typo
/// cannot silently activate all experiments in a combined trial.
fn trial_named(name: &str) -> Option<TrialFamily> {
    TRANSLATION_TRIALS.iter().copied().find(|&(key, _)| key == name)
}

fn translation_trial() -> Option<TrialFamily> {
    static TRIAL: OnceLock<Option<TrialFamily>> = OnceLock::new();
    *TRIAL.get_or_init(|| trial_named(&std::env::var("CMAC_TRIAL_TRANSLATE").unwrap_or_default()))
}

/// 2026-12-17. A DXIL container alone cannot prove a substituted ray
/// query. Require the exact root views of the original replacement. Keep
/// all atlas readers/writers, device workarounds and interface-only files.
fn can_keep_translation(family: &str, hash: &str, file: &File, host: &HostShader) -> bool {
    host.stage == HwStage::Cs && !host.dxil.is_empty()
        && !ATLAS.contains(&hash) && hash != "191ecaed66eea3b1"
        && file.interface.is_none() && !file.heap && file.counted.is_none()
        // 2026-12-17. A missing ray-query sidecar cannot prove compatibility.
        && (!matches!(family, "geometry" | "shadows") || !file.views.is_empty())
        && file.views.iter().all(|v| {
            !v.positions && host.root_srvs.contains(&(SLOT_RTAS + v.k))
                && host.user_data.iter().any(|u| {
                    u.root == RootType::Other(USER_RTAS + u32::from(v.k))
                        && u.slot == v.slot && u.dword == v.dword
                })
        })
}

/// 2026-12-17. Whether compute program `hash` is of the trial in force (`CMAC_TRIAL_TRANSLATE`):
/// one whose translation may run in place of its replacement ([`trial_keeps`]).
pub(crate) fn trial_names(hash: &str) -> bool {
    translation_trial().is_some_and(|(_, programs)| programs.contains(&hash))
}

/// 2026-12-17. Whether [`apply`] leaves `host`, the translation of compute program `hash`, in
/// place of the replacement the folder has for it: the tests it makes for the trial in force,
/// for `crate::shader_cache` to know before it which form of the translation to give it. With
/// promoted bindings (`CMAC_PROMOTE_BINDINGS`) a program with a replacement is translated
/// unpromoted, as the replacement is written; one the trial runs as translated has its
/// promoted form, as any program without a replacement.
pub(crate) fn trial_keeps(hash: &str, host: &HostShader) -> bool {
    let Some(base) = entry(hash, "compute") else {
        return false;
    };
    let Some((family, programs)) = translation_trial() else {
        return false;
    };
    cmac_shader::emit::host_nvidia()
        && programs.contains(&hash)
        && pick_heap_variant(base).is_some_and(|file| can_keep_translation(family, hash, file, host))
}

// 2026-12-17. Validate that an experiment neither selects another
// family nor withdraws a replacement-only or vendor-specific shader.
#[test]
fn translation_trials_are_disjoint_and_leave_protected_shaders_alone() {
    let mut ids = std::collections::BTreeSet::new();
    for &(name, programs) in TRANSLATION_TRIALS {
        assert_eq!(trial_named(name), Some((name, programs)));
        for &hash in programs {
            assert!(ids.insert(hash));
            assert!(ReplacementHash::parse(hash).is_some());
            assert!(!ATLAS.contains(&hash));
            assert_ne!(hash, "191ecaed66eea3b1");
            assert_ne!(hash, LOCAL_LIGHT_MARCH);
            assert_eq!(Gi::program(hash, "compute").is_some(), name == "gi");
        }
    }
    for name in ["", "all", "off", "gi,signals", "lighting ", "GI"] {
        assert!(trial_named(name).is_none());
    }
}

// 2026-12-17. Validate both real translations and RT binding evidence
// against every allowlisted DXC pair in a dedicated offline process.
#[test]
#[ignore = "requires recorded compute inputs, compiled variants and the NVIDIA trial environment"]
fn recorded_translation_trials_are_available_on_both_heaps() {
    use crate::pipeline::host::RecordedShaders;
    use cmac_shader::emit::{self, validator::Validator};
    assert_eq!(emit::shader_opt(), 0xffff_fcff);
    emit::set_host_nvidia(true);
    emit::set_host_max_wave(32);
    open().unwrap();
    let dir = PathBuf::from(std::env::var_os("CMAC_CACHE_DIR").unwrap());
    let raw = std::fs::read(dir.join("pipelines/created-shaders.bin")).unwrap();
    let (mut catalog, _) = RecordedShaders::new(&raw);
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    for limit in [999_999, 2_097_151] {
        crate::descriptor::translate_as_host(limit);
        for &(name, programs) in TRANSLATION_TRIALS {
            for &hash in programs {
                let id = u64::from_str_radix(hash, 16).unwrap();
                let input = catalog.resolve("compute", id).expect("recorded compute shader");
                let mut host = input.with_container(emit::translate).unwrap().unwrap();
                validator.validate(&mut host.dxil).unwrap();
                let base = file(hash, "compute").expect("compiled replacement");
                assert!(can_keep_translation(name, hash, base, &host), "{name} {hash} heap {limit}");
                // 2026-12-17. Exercise the actual selector after validation:
                // selected programs must retain the exact translated shader.
                if let Some((trial, _)) = translation_trial() {
                    let mut selected = host.clone();
                    let path = apply(hash, "compute", &mut selected);
                    assert_eq!(path.is_none(), trial == name, "{name} {hash} heap {limit}");
                    if trial == name {
                        assert_eq!(selected, host);
                    }
                }
                if matches!(name, "geometry" | "shadows") {
                    assert!(!base.views.is_empty());
                    host.root_srvs.clear();
                    assert!(!can_keep_translation(name, hash, base, &host));
                }
                host.dxil.clear();
                assert!(!can_keep_translation(name, hash, base, &host));
            }
        }
    }
}

/// Puts the replacement for program `hash` of `stage`, if the folder has a
/// usable one, in place of `host`'s code, with the structure views it
/// declares added to the interface. The file's path when it did.
pub fn apply(hash: &str, stage: &str, host: &mut HostShader) -> Option<&'static Path> {
    let base = entry(hash, stage)?;
    // 2026-12-17. Decide after successful translation, so the existing
    // untranslated fallback and every unrelated replacement stay available.
    if let Some((family, programs)) = translation_trial()
        && stage == "compute" && cmac_shader::emit::host_nvidia()
        && programs.contains(&hash)
        && let Some(file) = pick_heap_variant(base)
    {
        if can_keep_translation(family, hash, file, host) {
            tracing::info!(hash, family, "NVIDIA compute trial kept translation");
            return None;
        }
        tracing::warn!(hash, family, "NVIDIA compute trial kept required replacement");
    }
    // A diagnostics build's counters variant, when it has one for the heap in use.
    let o3_variant = base.counted.as_deref().and_then(pick_heap_variant).or_else(|| pick_heap_variant(base));
    let od_variant = base.od.as_deref().and_then(pick_heap_variant);
    let env = std::env::var("CMAC_NVIDIA_SHADOW_REPLACE").ok();
    let file = if stage == "compute" && hash == "191ecaed66eea3b1" {
        let (ver, blackwell) = initialized_nvidia_shadow_info(crate::host::host_cell(), |h| {
            (h.nvidia_driver_version(), h.is_nvidia_blackwell())
        });
        let o3_bytes = o3_variant.map_or(usize::MAX, |f| f.bytes.len());
        match nvidia_shadow_policy(
            hash,
            stage,
            env.as_deref(),
            ver,
            blackwell,
            od_variant.is_some(),
            o3_bytes,
        ) {
            NvidiaShadowPolicy::SkipByOverride => {
                tracing::warn!(hash, "shader replacement skipped by CMAC_NVIDIA_SHADOW_REPLACE override");
                return None;
            }
            NvidiaShadowPolicy::SkipMissingOd => {
                if let Some(version) = ver {
                    tracing::warn!(
                        hash,
                        driver = format_args!("{}.{:02}", version / 100, version % 100),
                        "shader replacement skipped on NVIDIA Blackwell 616-620 driver (nvidia-od sidecar missing; set CMAC_NVIDIA_SHADOW_REPLACE=1 to force)"
                    );
                } else {
                    tracing::warn!(hash, "shader replacement skipped (nvidia-od sidecar missing)");
                }
                return None;
            }
            NvidiaShadowPolicy::UseOd => {
                let driver = ver.map_or_else(|| "override".to_owned(), |v| format!("{}.{:02}", v / 100, v % 100));
                tracing::info!(
                    hash,
                    driver = %driver,
                    "shader replacement using -Od variant for 191ecaed66eea3b1 on NVIDIA Blackwell 616-620 driver to avoid compiler OOM (#249) while keeping shadow fixes (#1201/#1215)"
                );
                od_variant?
            }
            NvidiaShadowPolicy::UseO3 => {
                if env
                    .as_deref()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("od"))
                    && od_variant.is_none()
                {
                    tracing::warn!(
                        hash,
                        stage,
                        "CMAC_NVIDIA_SHADOW_REPLACE=od requested, but nvidia-od variant is missing; falling back to default replacement"
                    );
                } else if blackwell
                    && ver.is_some_and(|v| (61600..62100).contains(&v))
                    && o3_bytes <= STRUCTURED_O3_MAX_BYTES
                {
                    let driver = ver.map_or_else(
                        || "unknown".to_owned(),
                        |v| format!("{}.{:02}", v / 100, v % 100),
                    );
                    tracing::info!(
                        hash,
                        driver = %driver,
                        o3_bytes,
                        max_bytes = STRUCTURED_O3_MAX_BYTES,
                        "shader replacement using compact structured -O3 variant directly on NVIDIA Blackwell 616-620 driver"
                    );
                }
                o3_variant?
            }
        }
    } else {
        o3_variant?
    };
    // 2026-12-22. A build with the host's zero in its row ([`ZERO_DIR`]) adds user-data dword
    // [`ZERO_DWORD`]: the translation must have its zero there, or the build would add another
    // word, or none, to the row it reads.
    if zero_form_for(hash, stage, graphics_retired(), cmac_shader::emit::host_nvidia())
        && !zero_at(&host.user_data, ZERO_DWORD)
    {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(
            hash,
            stage,
            file = %file.path.display(),
            "shader replacement refused: it adds user-data dword {ZERO_DWORD} to its row as the host's zero, and the \
             translation has its zero elsewhere or none (it declares: {}); the translation is used",
            interface(host)
        );
        return None;
    }
    if let Some(why) = device_refusal(file.native_16bit, crate::host::native_16bit_ops()) {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(
            hash,
            stage,
            file = %file.path.display(),
            "shader replacement refused: {why}; the translation is used"
        );
        return None;
    }
    let mut with = match with_views(host, &file.views) {
        Ok(with) => with,
        Err(why) => {
            REFUSED.fetch_add(1, Relaxed);
            tracing::warn!(
                hash,
                stage,
                file = %file.path.display(),
                "shader replacement refused: {why}; the translation is used"
            );
            return None;
        }
    };
    // Translated pure-table shaders decode raw-view shifts from `t252` bits
    // 28..29 and omit `SLOT_SHIFTS` (`t253`) from `root_srvs`. Replacement
    // HLSL shaders receive stripped `t252` words and still read `t253`, which
    // the host always keeps populated.
    if !with.root_srvs.contains(&SLOT_SHIFTS)
        && file.bindings.iter().any(|b| {
            b.kind == 4
                && !b.structure
                && b.space == ROOT_CBV_SPACE
                && b.lower <= u32::from(SLOT_SHIFTS)
                && u32::from(SLOT_SHIFTS) <= b.upper
        })
    {
        with.root_srvs.push(SLOT_SHIFTS);
    }
    // (Tidied for the code checker, 2026-12-07: same behaviour.)
    let undeclared = file.bindings.iter().find(|&b| {
        let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
        unbounded || (b.lower..=b.upper).any(|r| !declared(&with, b, r))
    });
    if let Some(b) = undeclared {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(
            hash,
            stage,
            file = %file.path.display(),
            "shader replacement refused: it binds {b}, which the host does not declare for this program (it \
             declares: {}); the translation is used",
            interface(&with)
        );
        return None;
    }
    *host = with;
    host.dxil = file.bytes.clone();
    // The replacement's own code says how it reads its views: no place is
    // shown an unsigned twin for it (`crate::halves`).
    host.half_views.clear();
    host.half_accesses = 0;
    // And it takes every entry of its tables as a view's slot alone: none
    // is named by its bytes' place for it
    // (`cmac_shader::emit::BYTES_IN_HEAP`).
    host.slot_views = host
        .user_data
        .iter()
        .filter(|u| u.root == RootType::Table)
        .map(|u| (u.slot, cmac_shader::emit::EVERY_ENTRY))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    // (nor are the translation's meetings its)
    host.lds_meetings = [0; 2];
    REPLACED.fetch_add(1, Relaxed);
    handed_out(hash, stage);
    if file.heap {
        let mut heap = HEAP.lock().unwrap_or_else(|e| e.into_inner());
        let hash = ReplacementHash::parse(hash).expect("entry validated the replacement hash");
        if !heap.contains(&hash) {
            heap.push(hash);
        }
    }
    tracing::info!(
        hash,
        stage,
        file = %file.path.display(),
        size = file.bytes.len(),
        blake3 = %&blake3::hash(&file.bytes).to_hex()[..16],
        vkd3d_hash = format_args!("{:016x}", fnv1(&file.bytes)),
        digest = if file.digest_set { "set (the file's did not match)" } else { "kept" },
        structure_views = %views_text(&file.views),
        heap_structures = file.heap,
        positions = if reads_positions(file) { "read" } else { "not read" },
        interface = %interface(host),
        "shader replaced"
    );
    Some(&file.path)
}

/// Whether the folder has a usable replacement for program `hash` of `stage`. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1: a program with screen effects left out keeps
/// its translation instead (`pipeline`) (2026-12-10).
pub fn has(hash: &str, stage: &str) -> bool {
    file(hash, stage).is_some()
}

/// Program `hash` of `stage` does not translate: said if the folder has a
/// replacement for it, which then is not used.
pub fn untranslated(hash: &str, stage: &str) {
    let Some(file) = file(hash, stage) else {
        return;
    };
    if file.interface.is_some() {
        // Its interface from the layout was refused: said there.
        return;
    }
    UNTRANSLATED.fetch_add(1, Relaxed);
    tracing::warn!(
        hash,
        stage,
        file = %file.path.display(),
        "shader replacement not used: the program does not translate, and its binding interface comes from the \
         translation"
    );
}

/// For program `hash` of `stage`, which does not translate, the interface
/// its replacement's `.interface` file asks for, if the folder has both: what
/// [`apply`] then puts the replacement in. Made from the console layout
/// `native`, as the translation binds the same parameters:
/// - user data for each `Constants` and `Table` parameter: dword `d` of the
///   parameter at index `user_data + d` (a parameter's ranges share it);
/// - the table lists `t<SLOT_TABLES>` when a table holds views;
/// - root descriptors (`Descriptor` parameters) as root views `b`, `t` or
///   `u<root parameter> space1` by the kind the used-resource list gives (a
///   root UAV gets no bias dword: the replacement reads it from its start);
/// - what the file adds ([`Interface`]).
///
/// A program with a spilled user-data table is refused (its parameters'
/// dwords are not where the layout says), as is a layout parameter of another
/// kind.
pub fn without_translation(hash: &str, stage: &str, native: &NativeProgram) -> Option<HostShader> {
    let file = file(hash, stage)?;
    let f = file.interface.as_ref()?;
    let refuse = |why: String| {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(hash, stage, file = %file.path.display(), "shader replacement refused: {why}");
        None
    };
    if cmac_shader::spill::is_spilled(native) {
        return refuse("the program does not translate and has a spilled user-data table".to_owned());
    }
    let mut host = HostShader {
        stage: native.stage,
        dxil: Vec::new(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [0; 2],
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        // (2026-12-17: an interface made from the console layout promotes nothing.)
        promoted: Default::default(),
    };
    for p in &native.layout {
        match p.root {
            RootType::Constants | RootType::Table => {
                for dword in 0..p.sgprs.max(1) {
                    let index = u32::from(p.user_data) + dword;
                    if !host.user_data.iter().any(|u| u.index == index) {
                        host.user_data.push(UserData { index, slot: p.slot, root: p.root, dword });
                    }
                }
            }
            RootType::Descriptor => {
                let kinds: Vec<ResourceType> =
                    native.used.iter().filter(|u| u.slot == p.slot && u.root == p.root).map(|u| u.kind).collect();
                let list = match kinds.first() {
                    Some(ResourceType::Cbv) => &mut host.root_cbvs,
                    Some(ResourceType::Srv) => &mut host.root_srvs,
                    Some(ResourceType::Uav) => &mut host.root_uavs,
                    _ => return refuse(format!("root descriptor parameter {} is read as {kinds:?}", p.slot)),
                };
                if !list.contains(&p.slot) {
                    list.push(p.slot);
                }
            }
            RootType::ImmediateSampler | RootType::ResourceHeap | RootType::SamplerHeap => {}
            RootType::Other(n) => return refuse(format!("a layout parameter of kind {n}")),
        }
    }
    let views_in_tables =
        native.used.iter().any(|u| u.root == RootType::Table && !matches!(u.kind, ResourceType::Sampler));
    if views_in_tables {
        host.root_srvs.push(SLOT_TABLES);
    }
    if f.strides {
        host.root_srvs.push(SLOT_STRIDES);
    }
    // The bytes each raw buffer view of the heap begins early by, as the
    // translation binds them for a program that reads views from tables or
    // the heap.
    if views_in_tables || f.strides {
        host.root_srvs.push(SLOT_SHIFTS);
    }
    if let Some(index) = f.group_base {
        if host.user_data.iter().any(|u| u.index == index) {
            return refuse(format!("user-data dword {index} is the layout's and the group base's"));
        }
        host.user_data.push(UserData { index, slot: 0, root: RootType::Other(USER_GROUP_BASE), dword: 0 });
    }
    for &(words, compare) in &f.samplers {
        let mut s = StaticSampler::from_words(words);
        if compare {
            s.filter |= 0x80;
            // 2026-12-19, `CMAC_CMP_SAMPLER_FIX` (off unless set): the comparison reduction in place
            // of the sampler's own, not a minimum sampler made a maximum one (larp-more-better
            // v0.6.3, GPL-3.0-or-later, through VGLALALA/vodka-rdna bee70e6).
            if cmac_shader::emit::cmp_sampler_fix() {
                s.compare_in();
            }
        }
        host.samplers.push(words);
        host.static_samplers.push(s);
    }
    host.user_data.sort_by_key(|u| u.index);
    WITHOUT.fetch_add(1, Relaxed);
    handed_out(hash, stage);
    tracing::debug!(
        hash,
        stage,
        file = %file.path.display(),
        interface = %interface(&host),
        "shader replacement: the program does not translate, the replacement's interface is made from the console \
         layout and its .interface file"
    );
    Some(host)
}

/// Whether the replacement in use for program `hash` picks structures from
/// the view heap (its `.views` file's `heap` line).
pub fn heap_structures(hash: &str) -> bool {
    ReplacementHash::parse(hash).is_some_and(|hash| {
        HEAP.lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hash)
    })
}

/// Programs replaced, files refused and files for programs that do not
/// translate (and have no interface of their own), since the start.
pub fn counts() -> [u64; 3] {
    [REPLACED.load(Relaxed), REFUSED.load(Relaxed), UNTRANSLATED.load(Relaxed)]
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let [replaced, refused, untranslated] = counts();
    let without_translation = WITHOUT.load(Relaxed);
    tracing::debug!(
        replaced,
        without_translation,
        refused,
        untranslated,
        "shader replacements since the start: programs replaced, of which without a translation (an interface \
         from the layout), files refused (when the folder was read or at the program's first use), files for \
         programs that do not translate"
    );
}

#[cfg(test)]
mod tests {
    use super::{NvidiaShadowPolicy, nvidia_shadow_policy};

    #[test]
    fn replacement_folder_is_looked_for_beside_the_exe_then_in_both_build_tree_layouts() {
        use std::path::Path;
        let repo = Path::new("repo");
        let target = repo.join("target");
        // `cargo build --release -p cmac`: target\release\cmac.exe, and build.rs
        // writes target\shader-replace, one level up.
        let plain = target.join("release");
        assert_eq!(
            super::candidates(&plain),
            vec![
                plain.join("shader-replace"),
                target.join("shader-replace"),
                repo.join("shader-replace"),
            ]
        );
        // `--target x86_64-pc-windows-msvc`: target\<target>\release\cmac.exe,
        // two levels up, as before, and not target\<target>\shader-replace,
        // which the build never writes.
        let explicit = target.join("x86_64-pc-windows-msvc").join("release");
        assert_eq!(super::candidates(&explicit), vec![explicit.join("shader-replace"), target.join("shader-replace")]);
    }

    #[test]
    fn a_stale_target_triple_shader_replace_does_not_win_over_the_build_output() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let repo = std::env::temp_dir().join(format!("cmac-shader-replace-order-{}-{unique}", std::process::id()));
        let triple = repo.join("target").join("x86_64-pc-windows-msvc");
        let built = repo.join("target").join("shader-replace");
        std::fs::create_dir_all(triple.join("shader-replace")).unwrap();
        std::fs::create_dir_all(triple.join("release")).unwrap();
        std::fs::create_dir_all(&built).unwrap();
        let found = super::first_folder(&super::candidates(&triple.join("release")));
        std::fs::remove_dir_all(&repo).unwrap();
        assert_eq!(found, Some(built));
    }

    #[test]
    fn the_sets_that_lose_or_are_never_searched_are_named_and_the_taken_one_is_not() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("cmac-shader-replace-others-{}-{unique}", std::process::id()));
        let repo = root.join("repo");
        let package_bin = root.join("Cmac").join("bin");
        let packaged = package_bin.join("shader-replace");
        let sibling = root.join("Cmac").join("shader-replace");
        let built = repo.join("target").join("shader-replace");
        std::fs::create_dir_all(&packaged).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::create_dir_all(&built).unwrap();
        std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
        let looked = vec![packaged.clone(), sibling.clone()];
        // Started from the checkout: its build output is named although the
        // search path never reached it, and the candidates after `taken` too.
        let from_checkout = super::other_sets(&packaged, &looked, Some(&repo));
        // Started from a package: nothing of the checkout is named.
        let from_package = super::other_sets(&packaged, &looked, Some(&package_bin));
        // A build output that is already a candidate is not named twice.
        let candidate_copy = super::other_sets(&packaged, &looked, Some(&repo));
        let deduplicated = super::other_sets(&built, &[packaged.clone(), built.clone()], Some(&repo));
        // Every set is the taken one: nothing to say.
        let alone = super::other_sets(&packaged, std::slice::from_ref(&packaged), None);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(from_checkout, vec![sibling.clone(), built.clone()]);
        assert_eq!(from_package, vec![sibling.clone()]);
        assert_eq!(candidate_copy, from_checkout);
        assert_eq!(deduplicated, vec![packaged]);
        assert!(alone.is_empty());
    }

    #[test]
    fn no_set_that_exists_is_reported_as_none() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("cmac-shader-replace-none-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let looked = vec![root.join("bin").join("shader-replace"), root.join("target").join("shader-replace")];
        let taken = super::first_folder(&looked);
        let others = super::other_sets(&root, &looked, Some(&root));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(taken, None);
        assert!(others.is_empty());
    }

    #[test]
    fn replacement_hash_uses_inline_u64_and_preserves_filename_format() {
        assert_eq!(
            std::mem::size_of::<super::ReplacementHash>(),
            std::mem::size_of::<u64>()
        );
        let hash = super::ReplacementHash::parse("191ecaed66eea3b1").unwrap();
        assert_eq!(hash.0, 0x191ecaed66eea3b1);

        assert!(super::ReplacementHash::parse("191ECAED66EEA3B1").is_none());
        assert!(super::ReplacementHash::parse("191ecaed66eea3").is_none());
        assert!(super::ReplacementHash::parse("191ecaed66eea3bZ").is_none());
        let (parsed, stage, _) = super::key("191ecaed66eea3b1.compute.dxil", ".dxil").unwrap();
        assert_eq!(super::ReplacementHash::parse(&parsed), Some(hash));
        assert_eq!(stage, "compute");
        assert!(super::key("191ECAED66EEA3B1.compute.dxil", ".dxil").is_none());
    }

    #[test]
    fn nvidia_shadow_policy_scopes_oom_workaround_to_blackwell_and_selects_od() {
        const H: &str = "191ecaed66eea3b1";
        const LEGACY_O3: usize = 173_496;
        const COMPACT_O3: usize = 40_712;
        assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(61742), false, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(61692), false, false, LEGACY_O3), NvidiaShadowPolicy::UseO3);

        // Legacy large flat -O3 keeps the Blackwell 616-620 -Od / skip safety fallback.
        for drv in [61656, 61664, 61692, 61714] {
            assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, LEGACY_O3), NvidiaShadowPolicy::UseOd);
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, LEGACY_O3),
                NvidiaShadowPolicy::SkipMissingOd
            );
            // Compact structured -O3 avoids ptxas OOM and runs directly on Blackwell 616-620.
            assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, COMPACT_O3), NvidiaShadowPolicy::UseO3);
            assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, COMPACT_O3), NvidiaShadowPolicy::UseO3);
        }

        assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(62147), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", None, None, true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);

        assert_eq!(nvidia_shadow_policy(H, "compute", Some("1"), Some(61664), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("o3"), Some(61664), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("od"), Some(61742), false, true, COMPACT_O3), NvidiaShadowPolicy::UseOd);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("od"), Some(61742), false, false, COMPACT_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("0"), Some(61742), false, true, COMPACT_O3), NvidiaShadowPolicy::SkipByOverride);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("off"), Some(62147), true, true, COMPACT_O3), NvidiaShadowPolicy::SkipByOverride);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("0"), Some(62147), true, true, COMPACT_O3), NvidiaShadowPolicy::SkipByOverride);
        assert_eq!(nvidia_shadow_policy("07c93bfb77fecebb", "compute", Some("0"), Some(61664), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
    }

    /// The shadow atlas' seven (2026-12-10): the layer's layout is taken only when the folder has
    /// that build of every one of them, with the wide build wherever the shader's own has one;
    /// a set from before the change, or one with a build missing, keeps the console's for all.
    #[test]
    fn the_shadow_atlas_layout_needs_its_build_of_all_seven() {
        use super::{ATLAS, File, ReplacementHash, atlas_complete};
        let file = |wide: bool, atlas: Option<bool>| File {
            path: std::path::PathBuf::new(),
            bytes: Vec::new(),
            digest_set: false,
            bindings: Vec::new(),
            native_16bit: false,
            views: Vec::new(),
            heap: false,
            interface: None,
            wide: wide.then(|| Box::new(bare())),
            gi: None,
            promoted: None,
            od: None,
            atlas: atlas.map(|atlas_wide| {
                let mut a = bare();
                a.wide = atlas_wide.then(|| Box::new(bare()));
                Box::new(a)
            }),
            tiles: None,
            counted: None,
            zero: None,
            wide_tiles: None,
            native: None,
        };
        fn bare() -> File {
            File {
                path: std::path::PathBuf::new(),
                bytes: Vec::new(),
                digest_set: false,
                bindings: Vec::new(),
                native_16bit: false,
                views: Vec::new(),
                heap: false,
                interface: None,
                wide: None,
                gi: None,
            promoted: None,
                od: None,
                atlas: None,
                tiles: None,
                counted: None,
                zero: None,
                wide_tiles: None,
                native: None,
            }
        }
        let set = |each: &dyn Fn(usize) -> Option<File>| {
            let mut files = std::collections::HashMap::new();
            for (n, hash) in ATLAS.iter().enumerate() {
                if let Some(f) = each(n) {
                    files.insert((ReplacementHash::parse(hash).unwrap(), "compute"), f);
                }
            }
            files
        };
        // Every one with both builds and both heap sizes: the layer's layout.
        assert!(atlas_complete(&set(&|_| Some(file(true, Some(true))))));
        // No wide build anywhere: the narrow ones are enough.
        assert!(atlas_complete(&set(&|_| Some(file(false, Some(false))))));
        // An older set (no build in the layer's layout), an empty folder, one shader missing,
        // one without its build, one whose wide build is missing: the console's layout.
        assert!(!atlas_complete(&set(&|_| Some(file(true, None)))));
        assert!(!atlas_complete(&set(&|_| None)));
        assert!(!atlas_complete(&set(&|n| (n != 3).then(|| file(true, Some(true))))));
        assert!(!atlas_complete(&set(&|n| Some(file(true, (n != 5).then_some(true))))));
        assert!(!atlas_complete(&set(&|n| Some(file(true, Some(n != 0))))));
    }

    /// The wider tile word (2026-12-22): on as vodka 0.9.0 has it, off by its switch, and never beside
    /// LARP More Better's translator, whose word has the ninth bit elsewhere.
    #[test]
    fn the_wider_tile_word_is_never_beside_lmbs_translator() {
        use super::wide_tiles_wanted;
        for translator in [None, Some("vodka077"), Some("cmac"), Some("")] {
            assert!(wide_tiles_wanted(None, translator), "{translator:?}");
            assert!(wide_tiles_wanted(Some("1"), translator), "{translator:?}");
            for off in ["0", "off", "NONE", " 0 "] {
                assert!(!wide_tiles_wanted(Some(off), translator), "{off:?} {translator:?}");
            }
        }
        for lmb in ["lmb081", " lmb081 "] {
            for switch in [None, Some("1"), Some("0")] {
                assert!(!wide_tiles_wanted(switch, Some(lmb)), "{switch:?} {lmb:?}");
            }
        }
    }

    /// The lighting tiles' sixteen (2026-12-22): the wider word is taken only when the folder has that
    /// build of every one of them, in every form the shader's own build has.
    #[test]
    fn the_wider_tile_word_needs_its_build_of_all_sixteen_in_every_form() {
        use super::{File, ReplacementHash, WIDE_TILES, wide_tiles_complete};
        // Which forms a build has: the other heap's, the `-Od` one (with the other heap's), and the
        // unsigned tile list's (with all of those).
        fn build(wide: bool, od: bool, tiles: bool) -> File {
            File {
                path: std::path::PathBuf::new(),
                bytes: Vec::new(),
                digest_set: false,
                bindings: Vec::new(),
                native_16bit: false,
                views: Vec::new(),
                heap: false,
                interface: None,
                wide: wide.then(|| Box::new(build(false, false, false))),
                gi: None,
                promoted: None,
                od: od.then(|| Box::new(build(wide, false, false))),
                atlas: None,
                tiles: tiles.then(|| Box::new(build(wide, od, false))),
                counted: None,
                zero: None,
                wide_tiles: None,
                native: None,
            }
        }
        let set = |each: &dyn Fn(usize) -> Option<File>| {
            let mut files = std::collections::HashMap::new();
            for (n, hash) in WIDE_TILES.iter().enumerate() {
                if let Some(f) = each(n) {
                    files.insert((ReplacementHash::parse(hash).unwrap(), "compute"), f);
                }
            }
            files
        };
        let with = |own: File, tiles: Option<File>| Some(File { wide_tiles: tiles.map(Box::new), ..own });
        let full = || build(true, true, true);
        let bare = || build(false, false, false);
        assert!(wide_tiles_complete(&set(&|_| with(full(), Some(full())))));
        assert!(wide_tiles_complete(&set(&|_| with(bare(), Some(bare())))));
        // An older set, an empty folder, one shader or one build missing.
        assert!(!wide_tiles_complete(&set(&|_| with(full(), None))));
        assert!(!wide_tiles_complete(&set(&|_| None)));
        for one in 0..WIDE_TILES.len() {
            assert!(!wide_tiles_complete(&set(&|n| if n == one { None } else { with(full(), Some(full())) })));
            assert!(!wide_tiles_complete(&set(&|n| with(full(), (n != one).then(full)))));
        }
        // One form missing.
        for (wide, od, tiles) in [(false, true, true), (true, false, true), (true, true, false)] {
            assert!(!wide_tiles_complete(&set(&|_| with(full(), Some(build(wide, od, tiles))))), "{wide} {od} {tiles}");
        }
        // And the build compiles exactly these sixteen a second time (`WIDE_TILES` there).
        let engine = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the engine's folder");
        let script = std::fs::read_to_string(engine.join("apps/cmac/build.rs")).expect("the build script");
        let list = script.split("const WIDE_TILES:").nth(1).and_then(|rest| rest.split("];").next()).expect("its list");
        for hash in WIDE_TILES {
            assert!(list.contains(&format!("{hash}.compute")), "{hash}");
        }
        assert_eq!(list.matches(".compute").count(), WIDE_TILES.len());
    }

    /// The folder the build wrote (2026-12-22): it has the sixteen a second time in every form, and
    /// none of those builds is the same code as the shader's own.
    #[test]
    #[ignore = "requires the app build's compiled replacements"]
    fn the_built_folder_has_the_wider_tile_word_of_all_sixteen() {
        use super::{ReplacementHash, WIDE_TILES, compact, read, wide_tiles_complete};
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
        let files = compact(read(&dir).expect("the built folder"));
        assert!(wide_tiles_complete(&files));
        for hash in WIDE_TILES {
            let own = &files[&(ReplacementHash::parse(hash).unwrap(), "compute")];
            let tiles = own.wide_tiles.as_deref().expect("its build with the wider word");
            assert_ne!(own.bytes, tiles.bytes, "{hash}");
            assert_eq!(own.bindings, tiles.bindings, "{hash}");
        }
    }

    /// vodka's own compute replacements (2026-12-10): on an NVIDIA host unless `CMAC_NATIVE_REPLACE`
    /// is off, never on another; every other replacement as before.
    #[test]
    fn vodka_native_replacements_are_nvidia_only_and_switchable() {
        use super::native_allowed_for;
        for hash in super::NATIVE {
            assert!(native_allowed_for(hash, "compute", true, None));
            assert!(native_allowed_for(hash, "compute", true, Some("1")));
            assert!(!native_allowed_for(hash, "compute", false, None));
            assert!(!native_allowed_for(hash, "compute", false, Some("1")));
            for off in ["0", "off", " NONE "] {
                assert!(!native_allowed_for(hash, "compute", true, Some(off)));
            }
        }
        // Not one of them, or another stage: untouched by vendor and switch.
        for nvidia in [false, true] {
            assert!(native_allowed_for("191ecaed66eea3b1", "compute", nvidia, Some("0")));
            assert!(native_allowed_for("7c649c422f6208e4", "pixel", nvidia, Some("0")));
            assert!(native_allowed_for("f0c91b4d2578f5bf", "pixel", nvidia, Some("0")));
        }
        // Each is a file in the sources, a compute program.
        let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
        for hash in super::NATIVE {
            assert!(sources.join(format!("{hash}.compute.hlsl")).is_file(), "{hash}");
        }
    }

    /// vodka a3afc7a, v0.6.1 (2026-12-12): the local-light march is retired only when
    /// `CMAC_RETIRE_LOCAL_LIGHT_MARCH` asks, only its compute program and by its whole hash, as
    /// vodka's `retired_replacements_match_whole_names_only`.
    #[test]
    fn the_local_light_march_is_retired_only_when_asked() {
        use super::{LOCAL_LIGHT_MARCH, retire_asked, retired_for};
        for on in ["1", "on", "ON", " true ", "\"yes\""] {
            assert!(retire_asked(Some(on)), "{on:?}");
        }
        for off in [None, Some(""), Some("0"), Some("off"), Some("2")] {
            assert!(!retire_asked(off), "{off:?}");
        }
        assert!(retired_for(LOCAL_LIGHT_MARCH, "compute", true));
        assert!(retired_for("6697DFF15287E544", "compute", true));
        assert!(!retired_for(LOCAL_LIGHT_MARCH, "compute", false));
        assert!(!retired_for(LOCAL_LIGHT_MARCH, "pixel", true));
        assert!(!retired_for("6697dff15287e545", "compute", true));
        assert!(!retired_for("06697dff15287e544", "compute", true));
        // Its file stays in the sources (the switch, not a deletion, retires it).
        let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
        assert!(sources.join(format!("{LOCAL_LIGHT_MARCH}.compute.hlsl")).is_file());
    }

    #[test]
    fn nvidia_shadow_info_skips_uninitialized_host_without_creating_device() {
        use std::sync::OnceLock;
        const H: &str = "191ecaed66eea3b1";

        let uninitialized: OnceLock<Option<(Option<u32>, bool)>> = OnceLock::new();
        let mut called = false;
        let (ver, blackwell) = super::initialized_nvidia_shadow_info(&uninitialized, |&(v, b)| {
            called = true;
            (v, b)
        });
        assert!(!called);
        assert!(uninitialized.get().is_none());
        assert_eq!((ver, blackwell), (None, false));
        const LEGACY_O3: usize = 173_496;
        const COMPACT_O3: usize = 40_712;
        assert_eq!(
            nvidia_shadow_policy(H, "compute", None, ver, blackwell, true, LEGACY_O3),
            NvidiaShadowPolicy::UseO3
        );
        assert_eq!(
            nvidia_shadow_policy(H, "compute", Some("od"), ver, blackwell, true, COMPACT_O3),
            NvidiaShadowPolicy::UseOd
        );

        let initialized: OnceLock<Option<(Option<u32>, bool)>> = OnceLock::new();
        let _ = initialized.set(Some((Some(61714), true)));
        let (ver, blackwell) = super::initialized_nvidia_shadow_info(&initialized, |&(v, b)| (v, b));
        assert_eq!((ver, blackwell), (Some(61714), true));
        assert_eq!(
            nvidia_shadow_policy(H, "compute", None, ver, blackwell, true, LEGACY_O3),
            NvidiaShadowPolicy::UseOd
        );
        assert_eq!(
            nvidia_shadow_policy(H, "compute", None, ver, blackwell, true, COMPACT_O3),
            NvidiaShadowPolicy::UseO3
        );
    }

    #[test]
    fn compact_structured_o3_bypasses_blackwell_od_fallback_at_ceiling() {
        const H: &str = "191ecaed66eea3b1";
        let at_ceiling = super::STRUCTURED_O3_MAX_BYTES;
        let above_ceiling = at_ceiling + 1;

        for drv in [61600, 61664, 61714, 62099] {
            // Compact structured -O3 (<= STRUCTURED_O3_MAX_BYTES) runs directly on Blackwell 616-620,
            // even when no -Od sidecar is present.
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, at_ceiling),
                NvidiaShadowPolicy::UseO3
            );
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, at_ceiling),
                NvidiaShadowPolicy::UseO3
            );
            // Any pack above the ceiling keeps the -Od / skip safety guard against ptxas OOM.
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, above_ceiling),
                NvidiaShadowPolicy::UseOd
            );
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, above_ceiling),
                NvidiaShadowPolicy::SkipMissingOd
            );
            // Explicit user overrides remain honored for compact packs too.
            assert_eq!(
                nvidia_shadow_policy(H, "compute", Some("od"), Some(drv), true, true, at_ceiling),
                NvidiaShadowPolicy::UseOd
            );
            assert_eq!(
                nvidia_shadow_policy(H, "compute", Some("0"), Some(drv), true, true, at_ceiling),
                NvidiaShadowPolicy::SkipByOverride
            );
        }
    }
}

#[cfg(test)]
mod native_16bit_tests {
    use super::{Container, device_refusal, uses_native_16bit};

    /// A container of one `SFI0` part holding `flags`.
    fn with_features(flags: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"DXBC");
        bytes.extend_from_slice(&[0; 16]);
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&52u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&36u32.to_le_bytes());
        bytes.extend_from_slice(b"SFI0");
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes
    }

    #[test]
    fn the_native_low_precision_feature_bit_is_read_from_sfi0() {
        // What dxc 1.10 writes for a cs_6_6 program using float16_t with
        // -enable-16bit-types (0x40000), alone and with other feature bits beside it.
        for flags in [0x4_0000, 0x4_0000 | 0x4000 | 0x2] {
            let bytes = with_features(flags);
            assert!(uses_native_16bit(&Container::parse(&bytes).unwrap()), "{flags:#x}");
        }
        for flags in [0, 0x4000 | 0x2, 0x10] {
            let bytes = with_features(flags);
            assert!(!uses_native_16bit(&Container::parse(&bytes).unwrap()), "{flags:#x}");
        }
        // No SFI0 part: nothing is required.
        let mut none = with_features(0);
        none.truncate(32);
        none[24..28].copy_from_slice(&32u32.to_le_bytes());
        none[28..32].copy_from_slice(&0u32.to_le_bytes());
        assert!(!uses_native_16bit(&Container::parse(&none).unwrap()));
    }

    #[test]
    fn only_a_device_known_to_lack_native_16bit_ops_refuses_a_16bit_replacement() {
        assert!(device_refusal(true, Some(false)).is_some_and(|why| why.contains("16-bit")));
        assert_eq!(device_refusal(true, Some(true)), None);
        // Unknown (no host device yet, offline translate, failed query): not refused here.
        assert_eq!(device_refusal(true, None), None);
        for device in [Some(false), Some(true), None] {
            assert_eq!(device_refusal(false, device), None);
        }
    }
}

#[cfg(test)]
mod env_tests {
    use super::{named_folder, off_value};
    use std::ffi::OsStr;
    use std::path::PathBuf;

    #[test]
    fn the_off_values_are_read_whatever_their_case_and_spaces() {
        for v in ["0", "off", "none", "OFF", "Off", " None ", "0 ", "\"off\""] {
            assert!(off_value(v), "{v:?} turns the replacements off");
        }
        for v in ["1", r"D:\shaders", "offline"] {
            assert!(!off_value(v), "{v:?} is not an off value");
        }
    }

    #[test]
    fn a_named_folder_is_taken_without_the_spaces_around_it() {
        // `set CMAC_SHADER_REPLACE=D:\x && cmac ...` in cmd keeps the space
        // before `&&`; Windows names never end in a space.
        assert_eq!(named_folder(OsStr::new(r"D:\cmac\shader-replace ")), Some(PathBuf::from(r"D:\cmac\shader-replace")));
        assert_eq!(named_folder(OsStr::new(r"D:\cmac\shader-replace")), Some(PathBuf::from(r"D:\cmac\shader-replace")));
        // cmd keeps the quotes of `set X="D:\My Games\shader-replace"`.
        assert_eq!(
            named_folder(OsStr::new(r#""D:\My Games\shader-replace" "#)),
            Some(PathBuf::from(r"D:\My Games\shader-replace"))
        );
        // Only spaces or quotes: as if unset, the default folders are looked for.
        assert_eq!(named_folder(OsStr::new("  ")), None);
        assert_eq!(named_folder(OsStr::new(r#""""#)), None);
    }
}
