//! Replacement shaders for host ray tracing (`plan-dxr-port.md`,
//! phase 1): our own compiled programs in place of the translations of the
//! game's programs that walk the ray-tracing structures, chosen by the game
//! program's hash. Ported from larp (`larp-gpu\src\shader_replace.rs`),
//! whose replacements these are.
//!
//! The build (`build.rs`) compiles them with dxc into `shader-replace`
//! beside the program, and `mudskipper.exe` carries them packed
//! (2026-12-14, `apps/mudskipper/build.rs` `rt_pack`: a release ships the
//! exe alone); at run time the set is read from the first that holds any of
//! `<the program's folder>\shader-replace`, the ones the exe carries
//! (unpacked then, [`carried_by`]) and the folder the build wrote
//! (`MUD_RT_REPLACE_BUILT`) ([`found_in`]). It is read once, when the host
//! device is made ([`open`]), and only when host ray tracing is asked for
//! (`MUD_RT_HOST=1`) on an AMD card with DXR tier 1.1 (`super::hardware`).
//! NVIDIA cards run larp, which has its own ray tracing. In every other
//! case nothing is read, [`find`] finds nothing and the shader cache's key
//! ([`key`]) is what it was.
//!
//! Only the replacements that declare structure views (a `.views` file:
//! the programs that trace) are used. Larp's set also holds replacements of
//! programs that trace nothing (21 of its 85: shadow cascades, decals, water
//! and others, mostly its NVIDIA workarounds, whose results were never
//! compared with the translation's); those are left out unless
//! `MUD_RT_REPLACE_OTHERS=1` ([`Set::structure_programs_only`]), so that
//! host ray tracing changes only the programs that trace.
//!
//! The folder holds `<hash>.<stage>.dxil`: the first 16 hex digits of the
//! BLAKE3 of the game's shader container ([`name_of`], the same as
//! `pipeline::Shader::hash`), and `compute`, `pixel`, `vertex` or `mesh`.
//! Beside a container:
//! - `<hash>.<stage>.views` declares the structure views the replacement
//!   traces with ray queries ([`View`]), and with a `heap` line that it also
//!   picks structures from the view heap;
//! - `<hash>.<stage>.interface` gives the interface of a program that does
//!   not translate ([`Interface`]).
//!
//! A replacement binds a subset of what the translation offers, which
//! [`fits`] checks from the container's `PSV0` against an [`Offer`] made
//! from the translation and the replacement's views. Nothing is put in
//! place yet: binding and use are later phases of the plan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use mudskipper_shader::emit::{HostShader, ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
use mudskipper_shader::{Container, DxilProgram, FourCC, ShaderKind};

/// Structure views a replacement can declare (larp's `RTAS_VIEWS`).
pub const RTAS_VIEWS: u8 = 4;
/// The root SRV `t<SLOT_RTAS + k> space1`: the host top-level structure of
/// structure view `k` (larp's binding contract, `emit::sites::SLOT_RTAS`).
pub const SLOT_RTAS: u8 = 248;
/// The root UAV `u<SLOT_INSTANCES + k> space1`: the instance array of the
/// top level bound at `t<SLOT_RTAS + k>`, for a view declared with
/// `positions` (larp's `rt::SLOT_INSTANCES`).
pub const SLOT_INSTANCES: u8 = SLOT_RTAS;
/// The root UAV `u<SLOT_RT_COUNTS> space1`: the counters a replacement that
/// reads positions adds to (larp's `emit::sites::SLOT_RT_COUNTS`).
pub const SLOT_RT_COUNTS: u8 = 252;
/// The root UAV `u<SLOT_POOL> space1`: the pool of the bottom levels'
/// copies of their triangles' positions (larp's `rt::SLOT_POOL`).
pub const SLOT_POOL: u8 = 254;

/// The stages a replacement can be for, as the program names them.
const STAGES: [(&str, ShaderKind); 4] = [
    ("vertex", ShaderKind::Vertex),
    ("pixel", ShaderKind::Pixel),
    ("compute", ShaderKind::Compute),
    ("mesh", ShaderKind::Mesh),
];

/// DXIL's resource kind of a `RaytracingAccelerationStructure`.
const KIND_STRUCTURE: u32 = 16;

/// A resource a replacement binds by register, as its `PSV0` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    /// PSV resource type: 1 sampler, 2 CBV, 3 to 5 SRV (typed, raw,
    /// structured), 6 to 9 UAV (the same, and structured with a counter).
    pub kind: u32,
    pub space: u32,
    pub lower: u32,
    pub upper: u32,
    /// Whether the resource is a `RaytracingAccelerationStructure` (DXIL
    /// resource kind 16, in the records of `PSV0` version 1 and later; a
    /// raw SRV by its type).
    pub structure: bool,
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

/// A structure view a replacement declares: the host top level bound at
/// `t<SLOT_RTAS + k> space1` is the one the game's view names that begins
/// at dword `dword` of the descriptor table at root parameter `slot`.
///
/// With `positions` (the word after the dword) the replacement also binds
/// `u<SLOT_INSTANCES + k>`, `u<SLOT_POOL>` and `u<SLOT_RT_COUNTS>` in
/// space 1, for its position reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub k: u8,
    pub slot: u8,
    pub dword: u32,
    pub positions: bool,
}

/// What `<hash>.<stage>.interface` declares, one per line (`#` begins a
/// comment):
/// - `user <index> group-base`: user-data dword `index` is the number of
///   the first thread group in x, which a dispatch in parts sets;
/// - `strides`: the root SRV of the view heap's buffer strides;
/// - `sampler <n> <w0> <w1> <w2> <w3> [compare]`: the immediate sampler
///   `s<n> space0`, the console's four sampler words in hex (a comparison
///   sampler with `compare`), `n` from 0 without gaps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interface {
    pub group_base: Option<u32>,
    pub strides: bool,
    pub samplers: Vec<([u32; 4], bool)>,
}

/// A usable replacement of the set.
#[derive(Debug, Clone)]
pub struct Replacement {
    /// The game program's name ([`name_of`]).
    pub hash: String,
    /// `compute`, `pixel`, `vertex` or `mesh`.
    pub stage: &'static str,
    /// Its compiled file.
    pub path: PathBuf,
    /// The compiled container (digest set by dxc's validation).
    pub dxil: Vec<u8>,
    /// What it binds by register.
    pub bindings: Vec<Binding>,
    /// The structure views its `.views` file declares (none without one).
    pub views: Vec<View>,
    /// Its `.views` file has a `heap` line: it picks structures from the
    /// view heap.
    pub heap: bool,
    /// Its `.interface` file, for a program that does not translate.
    pub interface: Option<Interface>,
}

/// The set read from a folder.
#[derive(Debug, Default)]
pub struct Set {
    folder: PathBuf,
    files: HashMap<(String, &'static str), Replacement>,
    /// Each file refused, by name, and why.
    refused: Vec<(String, String)>,
    /// The BLAKE3 of every file used, with its name.
    key: [u8; 32],
}

/// How many of each a set has, for the log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Census {
    /// Usable compiled replacements.
    pub shaders: usize,
    /// Those with structure views (a `.views` file).
    pub programs: usize,
    /// Those with an `.interface` file.
    pub interfaces: usize,
    /// Those that also pick structures from the view heap.
    pub heap: usize,
    /// Files refused.
    pub refused: usize,
}

impl Set {
    /// The replacement for the game program named `hash` of `stage`.
    pub fn get(&self, hash: &str, stage: &str) -> Option<&Replacement> {
        let stage = STAGES.iter().find(|s| s.0 == stage)?.0;
        self.files.get(&(hash.to_owned(), stage))
    }

    pub fn census(&self) -> Census {
        let files = self.files.values();
        Census {
            shaders: self.files.len(),
            programs: files.clone().filter(|f| !f.views.is_empty()).count(),
            interfaces: files.clone().filter(|f| f.interface.is_some()).count(),
            heap: files.filter(|f| f.heap).count(),
            refused: self.refused.len(),
        }
    }

    /// Every usable replacement of the set, in no particular order.
    pub fn replacements(&self) -> impl Iterator<Item = &Replacement> {
        self.files.values()
    }

    /// The folder it was read from.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Each file refused, by name, and why.
    pub fn refused(&self) -> &[(String, String)] {
        &self.refused
    }

    /// The set without the replacements that declare no structure views
    /// (programs that trace nothing), and how many were left out. When any
    /// were, the key is the whole set's with a tag, so that translations
    /// made with and without them are kept apart; when none were, it is the
    /// whole set's.
    pub fn structure_programs_only(mut self) -> (Self, usize) {
        let before = self.files.len();
        self.files.retain(|_, f| !f.views.is_empty());
        let left = before - self.files.len();
        if left > 0 {
            let mut hash = blake3::Hasher::new();
            hash.update(&self.key);
            hash.update(b"structure programs only\0");
            self.key = *hash.finalize().as_bytes();
        }
        (self, left)
    }

    /// The set without the replacements of the game programs named in
    /// `skip` (every stage), and how many were left out. When any were, the
    /// key takes the names, so that translations made with and without them
    /// are kept apart.
    pub fn without(mut self, skip: &[String]) -> (Self, usize) {
        let before = self.files.len();
        self.files.retain(|(hash, _), _| !skip.contains(hash));
        let left = before - self.files.len();
        if left > 0 {
            let mut hash = blake3::Hasher::new();
            hash.update(&self.key);
            hash.update(b"without\0");
            for name in skip {
                hash.update(name.as_bytes());
                hash.update(b"\0");
            }
            self.key = *hash.finalize().as_bytes();
        }
        (self, left)
    }
}

/// A build of the replacements other than the one for larp's view heap of
/// 1,000,000 views, which `build.rs` writes for each program with structure
/// views in a folder of its own beside the set (2026-12-09, the hang hunt).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// For Mudskipper's view heap with raw twins (4,194,304 views): the null
    /// slot the replacements clamp a list's slot to is the last twin, so the
    /// raw twins the table lists name are read. Built for larp's layout they
    /// clamp every twin (from 2^21) to slot 999,999, a null view, and every
    /// buffer they read through a table reads zeros (`MUD_RT_REPLACE_WIDE`).
    /// Each buffer is read at the slot of its kind (`MUD_RT_SLOT_KINDS`,
    /// `build.rs`'s `slot_kinds`): a typed one (`Buffer<..>`, `RWBuffer<..>`)
    /// at the title's typed view where a list names its raw twin, a raw one
    /// at the raw twin where the title's data names the slot.
    Wide,
    /// Larp's layout, each of the translator's loop caps at 256 passes
    /// instead of 4,096 (`MUD_RT_LOOP_CAP`).
    Cap,
    /// Both.
    WideCap,
    /// [`Variant::Wide`] with each ray's TMin at least 1e-3 (`MUD_RT_TMIN=3`).
    WideTmin3,
    /// [`Variant::Wide`] with each ray's TMin at least 1e-2 (`MUD_RT_TMIN=2`).
    WideTmin2,
    /// [`Variant::Wide`] with the translations' undefined values marked
    /// (`MUD_RT_UNDEF_MARK=1`, diagnostics; `build.rs`'s `undef_marked`).
    WideUndef,
    /// [`Variant::Wide`] with f22a's ray-miss distance chain given its
    /// carried value where the translation gives the undefined one
    /// (`MUD_RT_UNDEF_KEEP=f22a`; `build.rs`'s `undef_kept`).
    WideKeep,
    /// [`Variant::Wide`] reading every slot as the lists or the title's data
    /// name it, as before 2026-12-10 (`MUD_RT_SLOT_KINDS=0`; with
    /// `MUD_RT_LOOP_CAP` too, the capped wide build, by kind).
    WideListed,
    /// [`Variant::Wide`] with the distant shadow's rays culling front faces
    /// instead of back ones (the default unless `MUD_RT_DISTANT_FRONT=0` or
    /// `MUD_RT_SWAP_INVERT=1`; `build.rs`'s `distant_front`): the dark band
    /// around the player (2026-12-15). The test builds (`MUD_RT_TMIN`,
    /// `MUD_RT_UNDEF_*`, `MUD_RT_SLOT_KINDS=0`, `MUD_RT_LOOP_CAP`) have it too;
    /// [`Variant::Wide`] alone keeps the source's back faces.
    WideFront,
    /// [`Variant::WideTmin3`] with the distant shadow culling back faces as
    /// its source does (`MUD_RT_DISTANT_FRONT=0` or `MUD_RT_SWAP_INVERT=1`
    /// with the raised TMin, the default since 2026-12-15).
    WideTmin3Back,
}

impl Variant {
    /// The one the switches ask for: `wide` (`MUD_RT_REPLACE_WIDE`), `cap`
    /// (`MUD_RT_LOOP_CAP`), buffers read at the slots of their kinds
    /// (`kinds`, `MUD_RT_SLOT_KINDS`); none for neither of the first two.
    pub fn of(wide: bool, cap: bool, kinds: bool) -> Option<Variant> {
        match (wide, cap) {
            (false, false) => None,
            (true, false) if kinds => Some(Variant::Wide),
            (true, false) => Some(Variant::WideListed),
            (false, true) => Some(Variant::Cap),
            (true, true) => Some(Variant::WideCap),
        }
    }

    /// Its folder beside the set (`build.rs`'s `VARIANTS`).
    pub fn folder(self) -> &'static str {
        match self {
            Variant::Wide => "wide",
            Variant::Cap => "cap",
            Variant::WideCap => "wide-cap",
            Variant::WideListed => "wide-listed",
            Variant::WideTmin3 => "wide-tmin3",
            Variant::WideTmin2 => "wide-tmin2",
            Variant::WideUndef => "wide-undef",
            Variant::WideKeep => "wide-keep",
            Variant::WideFront => "wide-front",
            Variant::WideTmin3Back => "wide-tmin3-back",
        }
    }

    /// Whether it is for Mudskipper's heap with raw twins.
    pub fn wide(self) -> bool {
        matches!(
            self,
            Variant::Wide | Variant::WideCap | Variant::WideListed | Variant::WideTmin3 | Variant::WideTmin2 | Variant::WideUndef | Variant::WideKeep
                | Variant::WideFront
                | Variant::WideTmin3Back
        )
    }
}

impl Set {
    /// The set with each replacement's code taken from the build `variant`
    /// (the file of the same name in its folder beside the set), its views
    /// and interface kept; one without that build, or whose build binds
    /// other registers, is left out (refused, with why), and how many were.
    ///
    /// The key stays the set's: the translations do not hold the
    /// replacements' code (it is put in place after the shader cache,
    /// `crate::pipeline`), and a pipeline's cached blob is kept under a name
    /// made from its code (`crate::pipeline::library::name`), so another
    /// build costs no translation and serves no blob of the other's.
    pub fn with_variant(mut self, variant: Variant) -> (Self, usize) {
        let dir = self.folder.join(variant.folder());
        let mut left = 0;
        let keys: Vec<(String, &'static str)> = self.files.keys().cloned().collect();
        for key in keys {
            let Some(base) = self.files.get(&key) else { continue };
            let file = base.path.file_name().map(PathBuf::from).unwrap_or_default();
            let why = match load(&dir.join(&file)) {
                Ok(built) if built.bindings == base.bindings => {
                    let f = self.files.get_mut(&key).expect("looked up above");
                    f.dxil = built.dxil;
                    f.path = built.path;
                    continue;
                }
                Ok(_) => format!("its {} build binds other registers than its own", variant.folder()),
                Err(why) => format!("no usable {} build ({why})", variant.folder()),
            };
            self.files.remove(&key);
            self.refused.push((file.display().to_string(), format!("{why}; not used")));
            left += 1;
        }
        (self, left)
    }
}

/// `MUD_RT_TMIN=<3|2|0>` (3 by default since 2026-12-15, the user's; a test
/// from 2026-12-11): the replacements' wide build whose rays' TMin is raised
/// to at least 1e-3 (3, or `0.001`) or 1e-2 (2, or `0.01`) world units, and
/// to no more than each ray's TMax (`build.rs`'s `tmin_raised`, on our copies
/// of larp's sources); `0`: the sources' TMin. Rays leaving a surface at t
/// min 0 hit it again: in the dark launches of 2026-12-11 about 40% of b58e's
/// used rays hit at t = 0, and the user's drive of 2026-12-15 with 1e-3 had
/// no coloured sparks in the reflections, and nothing worse. Only with the
/// wide build by kind (the default); `None` otherwise.
fn tmin_asked() -> Option<Variant> {
    static ASKED: std::sync::OnceLock<Option<Variant>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let asked = std::env::var("MUD_RT_TMIN").ok();
        let v = match asked.as_deref().map(str::trim) {
            None | Some("3" | "1e-3" | "0.001") => Variant::WideTmin3,
            Some("2" | "1e-2" | "0.01") => Variant::WideTmin2,
            Some("0") => {
                tracing::warn!("host ray tracing: the rays' TMin is the sources' (MUD_RT_TMIN=0)");
                return None;
            }
            Some(other) => {
                tracing::warn!(asked = other, "MUD_RT_TMIN: 3 (1e-3, the default), 2 (1e-2) or 0 (the sources'); 3 used");
                Variant::WideTmin3
            }
        };
        tracing::info!(build = v.folder(), "host ray tracing: the rays' TMin is raised (MUD_RT_TMIN)");
        Some(v)
    })
}

/// `MUD_RT_UNDEF_MARK=1` (a diagnostic, diagnostics builds only, off by
/// default, 2026-12-11): the replacements' wide build whose translations'
/// undefined values (`static uint _587;` and kin, 0 here, where the console's
/// register keeps what it held) are a NaN marker, 0x7FBADBAD (`build.rs`'s
/// `undef_marked`), so that the dumps tell which outputs carry them: f22a's
/// store at T5 +0x180, read by the screen probes' ray-miss pass alone, was 0
/// for every ray in the dark launches. Pictures with it may show the NaNs;
/// it is for the dumps. Only with the wide build by kind (the default).
fn undef_asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let on = cfg!(feature = "diagnostics") && crate::switch::on("MUD_RT_UNDEF_MARK");
        if on {
            tracing::warn!("host ray tracing: the replacements' undefined values are marked 0x7FBADBAD (MUD_RT_UNDEF_MARK)");
        }
        on
    })
}

/// `MUD_RT_UNDEF_KEEP=f22a` (a test, off by default, 2026-12-11): the
/// replacements' wide build in which f22a's store at T5 +0x180 (the ray's
/// distance out of its probe's sphere, which the screen probes' ray-miss
/// pass alone reads) gets the value it carries on the seven branches where
/// the translation gives its undefined value, 0 here, where the console's
/// register still holds that value (`build.rs`'s `undef_kept`): every ray
/// stored 0 there in the dark launches. The other programs are as in the
/// wide build. Only with the wide build by kind (the default).
fn keep_asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let on = std::env::var("MUD_RT_UNDEF_KEEP").is_ok_and(|v| matches!(v.trim(), "f22a" | "1"));
        if on {
            tracing::warn!("host ray tracing: f22a's ray-miss distance keeps its carried value on the undefined branches (MUD_RT_UNDEF_KEEP)");
        }
        on
    })
}

/// `MUD_RT_DISTANT_FRONT` (on unless `0`, 2026-12-15): the replacements'
/// wide build whose distant shadow (a1b20bc47e3c9597, and its leak-plug traces afeea48bbb9913ad and e8c962358d862e3f) culls front faces
/// instead of back ones ([`Variant::WideFront`], `build.rs`'s
/// `distant_front`). With the packed index format read as larp, vodka and
/// the NVIDIA engine read it (`MUD_RT_SWAP_INVERT` off, the default), that
/// shadow hit the ground it ends on: a dark band about 40-60 m around the
/// player (the user's drives of 2026-12-15: gone with it off, and with
/// `MUD_RT_SWAP_INVERT=1`, which turned the other light's shade black). Off
/// with `MUD_RT_SWAP_INVERT=1`, whose triangles already face the way this
/// turns over. Only with the wide build by kind (the default).
fn front_asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let off = std::env::var("MUD_RT_DISTANT_FRONT").is_ok_and(|v| v.trim() == "0");
        let on = !off && !crate::rt::inputs::swap_invert();
        if !on {
            tracing::warn!(
                "host ray tracing: the distant shadow culls back faces as its source does (MUD_RT_DISTANT_FRONT=0 or                  MUD_RT_SWAP_INVERT=1): with larp's reading of the packed format it darkens a band around the player"
            );
        }
        on
    })
}

/// `MUD_RT_REPLACE_WIDE` (on unless `0` since 2026-12-10): the replacements'
/// `wide` build ([`Variant::Wide`]), where the view heaps have raw twins
/// (`MUD_RAW_VIEWS` not `0`, and not `MUD_RT_HEAP_1M`); said and not used
/// otherwise. Larp's own build reads every buffer of a table as zeros on
/// those heaps (the twins past its null slot): run R18 had the right
/// picture with the wide one, every run with larp's a dark one. `0`:
/// larp's build, as before.
fn wide_asked() -> bool {
    !std::env::var_os("MUD_RT_REPLACE_WIDE").is_some_and(|v| v == "0")
}

/// `MUD_RT_SLOT_KINDS` (on unless `0`, 2026-12-10): the wide build that
/// reads each buffer at the slot of its kind ([`Variant::Wide`]): typed
/// loads at the title's typed views, not the raw twins the lists name,
/// whose raw bytes they read as values (the rainbow noise on windows and
/// paint of runs R24 to R26); raw loads at a slot the title's data names at
/// its raw twin, which bounds them, not at the title's structured or typed
/// view, which on AMD does not (run R27's page fault). `0`: the one that
/// reads every slot as named ([`Variant::WideListed`]). With it on, a list
/// naming a slot or its twin reads the same, and `MUD_RT_LIST_TYPED`
/// changes nothing.
fn slot_kinds_asked() -> bool {
    !std::env::var_os("MUD_RT_SLOT_KINDS").is_some_and(|v| v == "0")
}

/// `MUD_RT_LOOP_CAP=1`: the replacements' capped build ([`Variant::Cap`]).
fn cap_asked() -> bool {
    crate::switch::on("MUD_RT_LOOP_CAP")
}

/// Whether the view heaps will have raw twins (`descriptor::host`'s
/// `probe_view_limit`, which runs after the set is read): not with
/// `MUD_RAW_VIEWS=0` nor with `MUD_RT_HEAP_1M`.
fn twins_expected() -> bool {
    !std::env::var_os("MUD_RAW_VIEWS").is_some_and(|v| v == "0") && !crate::switch::on("MUD_RT_HEAP_1M")
}

/// The build in use ([`Variant`]); `None` for larp's own.
static VARIANT: OnceLock<Option<Variant>> = OnceLock::new();

/// The build of the replacements in use, when a set is.
pub fn variant() -> Option<Variant> {
    VARIANT.get().copied().flatten().filter(|_| loaded())
}

/// Whether the replacements in use are built for Mudskipper's heap with raw
/// twins ([`Variant::wide`]).
pub fn wide() -> bool {
    variant().is_some_and(Variant::wide)
}

/// `MUD_RT_REPLACE_SKIP=<hash>[,<hash>...]` (a test switch, 2026-12-07): the
/// game programs, by the 16 hex digits of [`name_of`], that keep their
/// translation with host ray tracing: their replacements are not used. Unset:
/// none. Commas, spaces or semicolons part the names; case does not matter.
fn skip_asked() -> Vec<String> {
    skip_names(&std::env::var("MUD_RT_REPLACE_SKIP").unwrap_or_default())
}

/// The names `text` gives ([`skip_asked`]); a word that is not 16 hex digits
/// is said once and dropped.
fn skip_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for word in text.split([',', ' ', ';']).map(str::trim).filter(|w| !w.is_empty()) {
        let name = word.to_ascii_lowercase();
        if name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
            if !names.contains(&name) {
                names.push(name);
            }
        } else {
            tracing::warn!(word, "MUD_RT_REPLACE_SKIP: not a program's name (16 hex digits); left out");
        }
    }
    names
}

/// `MUD_RT_REPLACE_OTHERS=1`: with host ray tracing, the replacements that
/// declare no structure views are used too (larp's set as a whole). Unset or
/// anything else: only those with a `.views` file.
fn others_asked() -> bool {
    std::env::var_os("MUD_RT_REPLACE_OTHERS").is_some_and(|v| v == "1")
}

/// The set, when host ray tracing is on and it was read (`None` otherwise).
static SET: OnceLock<Option<Set>> = OnceLock::new();

/// The name the game's shader container `container` is known by: the first
/// 16 hex digits of its BLAKE3, as `pipeline::Shader::hash` names it and as
/// larp names its replacements.
pub fn name_of(container: &[u8]) -> String {
    blake3::hash(container).to_hex()[..16].to_owned()
}

/// `MUD_RT_HOST=1`.
fn asked() -> bool {
    std::env::var_os("MUD_RT_HOST").is_some_and(|v| v == "1")
}

/// Reads the set once, when the host device is made on a card that is
/// `amd`'s or not (after `super::probe` has its tier), if host ray tracing
/// is asked for there; says in one line what was read, or why nothing was.
pub(crate) fn open(amd: bool) {
    SET.get_or_init(|| {
        let why = if !asked() {
            Some("MUD_RT_HOST is not 1".to_owned())
        } else if !amd {
            Some("not an AMD card (on NVIDIA cards larp traces with its own)".to_owned())
        } else if !super::hardware() {
            Some("the card has no DXR tier 1.1".to_owned())
        } else {
            None
        };
        if let Some(why) = why {
            tracing::info!("host ray tracing: off, no replacement shaders read: {why}");
            return None;
        }
        let (found, looked) = folder();
        let Some((origin, dir)) = found else {
            tracing::warn!(
                looked = %looked.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", "),
                "host ray tracing: off, no replacement shaders were found: this mudskipper.exe carries none and no \
                 shader-replace folder is beside it (the build compiles them with dxc and packs them into the exe; \
                 MUD_RT_REPLACE_DIR names their sources at build time, MUD_RT_PACK=0 leaves them out)"
            );
            return None;
        };
        tracing::info!(from = origin.said(), folder = %dir.display(), "host ray tracing: replacement shaders found");
        let (set, left_out) = if others_asked() { (read(&dir), 0) } else { read(&dir).structure_programs_only() };
        let skip = skip_asked();
        let (set, skipped) = set.without(&skip);
        if !skip.is_empty() {
            tracing::info!(
                names = %skip.join(","),
                skipped,
                "host ray tracing: replacements not used, their programs keep the translation (MUD_RT_REPLACE_SKIP)"
            );
        }
        // Another build of them (`MUD_RT_REPLACE_WIDE`, `MUD_RT_LOOP_CAP`).
        let wide = wide_asked() && twins_expected();
        if wide_asked() && !wide {
            tracing::warn!(
                "host ray tracing: MUD_RT_REPLACE_WIDE is for view heaps with raw twins; with MUD_RAW_VIEWS=0 or \
                 MUD_RT_HEAP_1M they have none, so larp's build is used"
            );
        }
        // (`MUD_RT_TMIN`: the wide build with its rays' TMin raised.)
        // (`MUD_RT_UNDEF_MARK`: the wide build with its undefined values
        // marked, before `MUD_RT_TMIN`.)
        let variant = match (Variant::of(wide, cap_asked(), slot_kinds_asked()), tmin_asked()) {
            (Some(Variant::Wide), _) if undef_asked() => Some(Variant::WideUndef),
            (Some(Variant::Wide), _) if keep_asked() => Some(Variant::WideKeep),
            (Some(Variant::Wide), None) if front_asked() => Some(Variant::WideFront),
            // (The raised TMin's builds turn the distant shadow over too;
            // without that, the 1e-3 build that keeps its back faces.)
            (Some(Variant::Wide), Some(t)) => Some(if front_asked() { t } else { Variant::WideTmin3Back }),
            (v, _) => v,
        };
        let _ = VARIANT.set(variant);
        let set = match variant {
            Some(v) => {
                let (set, left) = set.with_variant(v);
                tracing::warn!(
                    build = v.folder(),
                    left_out = left,
                    "host ray tracing: the replacements' {} build is used (MUD_RT_REPLACE_WIDE: for the view heap \
                     with raw twins, each buffer read at the slot of its kind unless MUD_RT_SLOT_KINDS=0; MUD_RT_LOOP_CAP: \
                     loops capped at 256 passes); those without it are not used",
                    v.folder()
                );
                set
            }
            None => set,
        };
        let c = set.census();
        for (name, why) in &set.refused {
            tracing::warn!(file = %name, "host ray tracing: replacement shader refused: {why}");
        }
        if c.shaders == 0 {
            tracing::warn!(folder = %dir.display(), refused = c.refused, "host ray tracing: off, no usable replacement shader");
            return None;
        }
        tracing::info!(
            folder = %set.folder().display(),
            programs = c.programs,
            shaders = c.shaders,
            interfaces = c.interfaces,
            heap = c.heap,
            refused = c.refused,
            left_out,
            key = %&blake3::Hash::from(set.key).to_hex()[..16],
            "host ray tracing: replacement shaders read (programs with structure views, shaders, interfaces, \
             picking from the heap, refused, left out for declaring no structure views: MUD_RT_REPLACE_OTHERS=1 \
             uses them)"
        );
        Some(set)
    });
}

/// The set, when it was read.
fn set() -> Option<&'static Set> {
    SET.get().and_then(Option::as_ref)
}

/// Whether a set of replacements is in use (host ray tracing asked for, on
/// an AMD card with DXR tier 1.1, and at least one usable file).
pub fn loaded() -> bool {
    set().is_some()
}

/// The replacement for the game program named `hash` ([`name_of`]) of
/// `stage`, when a set is in use.
pub fn find(hash: &str, stage: &str) -> Option<&'static Replacement> {
    set()?.get(hash, stage)
}

/// What the set in use holds, when one is.
pub fn census() -> Option<Census> {
    set().map(Set::census)
}

/// The set's part of the shader cache's key (`crate::shader_cache`): the
/// BLAKE3 of its files, only when a set is in use, so that with host ray
/// tracing off every key stays as it was.
pub(crate) fn key() -> Option<[u8; 32]> {
    set().map(|s| s.key)
}

/// What gives the folder of the replacements the program carries, unpacked
/// (2026-12-14): `mudskipper.exe`'s `launcher::rt_replacements`, set by its
/// `main`. Unset (tests, other programs): none carried.
static CARRIED: OnceLock<fn() -> Option<PathBuf>> = OnceLock::new();

/// Tells this crate how to get the replacement shaders the program carries
/// packed (2026-12-14): `unpack` unpacks them, once, and gives their folder,
/// or `None` where there are none. It is called only when the set is read
/// and no folder beside the program has them ([`found_in`]). The first call
/// stands.
pub fn carried_by(unpack: fn() -> Option<PathBuf>) {
    let _ = CARRIED.set(unpack);
}

/// Where the replacements in use came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A `shader-replace` folder beside the program: put there by hand, or
    /// the build's own folder for a program run where it was built.
    Beside,
    /// Packed in `mudskipper.exe` and unpacked ([`carried_by`]).
    Packed,
    /// The folder the build wrote (`MUD_RT_REPLACE_BUILT`), on the PC that
    /// built the program.
    Built,
}

impl Origin {
    /// As the log says it.
    pub fn said(self) -> &'static str {
        match self {
            Origin::Beside => "beside the exe",
            Origin::Packed => "packed in mudskipper.exe",
            Origin::Built => "the build's folder",
        }
    }
}

/// Whether `dir` holds a compiled replacement (`<hash>.<stage>.dxil`).
fn holds(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_str().is_some_and(|n| key_of(n, ".dxil").is_some()))
}

/// The first folder that holds a compiled replacement, in this order
/// (2026-12-14): `beside` (a folder put beside the program wins, as
/// before), the one the program carries (`packed`, asked for, so unpacked,
/// only when `beside` has none), then `built`; with the folders looked in.
/// Before 2026-12-14 only `beside` and `built` were looked in, and a
/// release, the exe alone, had neither.
pub fn found_in(
    beside: Option<PathBuf>,
    packed: impl FnOnce() -> Option<PathBuf>,
    built: Option<PathBuf>,
    holds: impl Fn(&Path) -> bool,
) -> (Option<(Origin, PathBuf)>, Vec<PathBuf>) {
    let mut looked: Vec<PathBuf> = Vec::new();
    let look = |from: Origin, dir: PathBuf, looked: &mut Vec<PathBuf>| {
        if looked.contains(&dir) {
            return None;
        }
        looked.push(dir.clone());
        holds(&dir).then_some((from, dir))
    };
    if let Some(found) = beside.and_then(|dir| look(Origin::Beside, dir, &mut looked)) {
        return (Some(found), looked);
    }
    if let Some(found) = packed().and_then(|dir| look(Origin::Packed, dir, &mut looked)) {
        return (Some(found), looked);
    }
    let found = built.and_then(|dir| look(Origin::Built, dir, &mut looked));
    (found, looked)
}

/// The folder of the replacements for this run ([`found_in`]), with the
/// folders looked in.
fn folder() -> (Option<(Origin, PathBuf)>, Vec<PathBuf>) {
    let beside = std::env::current_exe().ok().as_deref().and_then(Path::parent).map(|at| at.join("shader-replace"));
    let packed = || CARRIED.get().and_then(|unpack| unpack());
    found_in(beside, packed, option_env!("MUD_RT_REPLACE_BUILT").map(PathBuf::from), holds)
}

/// The (hash, stage) a file of the folder is for, by its name:
/// `<16 lower-case hex digits>.<stage><suffix>`.
fn key_of(name: &str, suffix: &str) -> Option<(String, &'static str, ShaderKind)> {
    name.strip_suffix(suffix)
        .and_then(|stem| stem.split_once('.'))
        .filter(|(hash, _)| hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .and_then(|(hash, stage)| STAGES.iter().find(|s| s.0 == stage).map(|s| (hash.to_owned(), s.0, s.1)))
}

/// Reads the set in `dir`: every compiled file checked, then each `.views`
/// and `.interface` file given to its container. A file that is not usable
/// is refused (listed with why); a container whose `.views` file is
/// refused is not used, as it was written to trace those views.
pub fn read(dir: &Path) -> Set {
    let mut set = Set { folder: dir.to_owned(), ..Set::default() };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    let ext = |p: &Path, e: &str| p.extension().is_some_and(|x| x == e);
    // The bytes of each file used, by name, for the key.
    let mut used: Vec<(String, Vec<u8>)> = Vec::new();
    for path in paths.iter().filter(|p| ext(p, "dxil")) {
        match load(path) {
            Ok(file) => {
                used.push((name(path), file.dxil.clone()));
                set.files.insert((file.hash.clone(), file.stage), file);
            }
            Err(why) => set.refused.push((name(path), why)),
        }
    }
    for path in paths.iter().filter(|p| ext(p, "views")) {
        let n = name(path);
        let declared = key_of(&n, ".views")
            .ok_or_else(|| "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.views".to_owned())
            .and_then(|(hash, stage, _)| {
                let key = (hash, stage);
                if !set.files.contains_key(&key) {
                    return Err(format!("structure views with no usable {}.{}.dxil beside them", key.0, key.1));
                }
                let bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
                match parse_views(&String::from_utf8_lossy(&bytes)) {
                    Ok((views, heap)) => {
                        let file = set.files.get_mut(&key).expect("checked above");
                        file.views = views;
                        file.heap = heap;
                        used.push((n.clone(), bytes));
                        Ok(())
                    }
                    Err(why) => {
                        let file = set.files.remove(&key).map(|f| name(&f.path)).unwrap_or_default();
                        used.retain(|(u, _)| *u != file);
                        Err(format!("{why}; the replacement {file} beside it is not used"))
                    }
                }
            });
        if let Err(why) = declared {
            set.refused.push((n, why));
        }
    }
    for path in paths.iter().filter(|p| ext(p, "interface")) {
        let n = name(path);
        let declared = key_of(&n, ".interface")
            .ok_or_else(|| "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.interface".to_owned())
            .and_then(|(hash, stage, _)| {
                let key = (hash, stage);
                if !set.files.contains_key(&key) {
                    return Err(format!("an interface with no usable {}.{}.dxil beside it", key.0, key.1));
                }
                let bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
                let interface = parse_interface(&String::from_utf8_lossy(&bytes))?;
                set.files.get_mut(&key).expect("checked above").interface = Some(interface);
                used.push((n.clone(), bytes));
                Ok(())
            });
        if let Err(why) = declared {
            set.refused.push((n, why));
        }
    }
    used.sort();
    let mut hash = blake3::Hasher::new();
    for (n, bytes) in &used {
        hash.update(n.as_bytes());
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    set.key = *hash.finalize().as_bytes();
    set
}

/// The structure views a `.views` file declares: one per line, `<k> <root
/// parameter> <dword>` (decimal; `#` begins a comment), `k` below
/// [`RTAS_VIEWS`] and each at most once, the dword a multiple of 8 (a view
/// descriptor is 32 bytes), optionally followed by the word `positions`;
/// and a line `heap` for a replacement that also picks structures from the
/// view heap. Whether it has that line.
pub fn parse_views(text: &str) -> Result<(Vec<View>, bool), String> {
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
pub fn parse_interface(text: &str) -> Result<Interface, String> {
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

/// A compiled file of the folder, or why it is refused.
fn load(path: &Path) -> Result<Replacement, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let Some((hash, stage, kind)) = key_of(name, ".dxil") else {
        return Err("not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.dxil".to_owned());
    };
    let bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
    let bindings = check(&bytes, kind)?;
    Ok(Replacement {
        hash,
        stage,
        path: path.to_owned(),
        dxil: bytes,
        bindings,
        views: Vec::new(),
        heap: false,
        interface: None,
    })
}

/// Checks a compiled container for a program of `kind`: it parses, is as
/// long as it says, holds a DXIL program of that kind, has no root
/// signature of its own, carries the digest dxc's validation writes (the
/// host refuses a container without one outside developer mode), and
/// lists its bindings in `PSV0`. Those bindings.
pub fn check(bytes: &[u8], kind: ShaderKind) -> Result<Vec<Binding>, String> {
    let c = Container::parse(bytes).map_err(|e| format!("its container does not parse ({e})"))?;
    let size = bytes.get(0x18..0x1C).map_or(0, |b| u32::from_le_bytes(b.try_into().expect("4 bytes")) as usize);
    if size != bytes.len() {
        return Err(format!("{} bytes, its container {size}", bytes.len()));
    }
    let part = c.part(FourCC::DXIL).ok_or("a container without a DXIL part")?;
    let program = DxilProgram::parse(part.data).map_err(|e| format!("its DXIL part does not parse: {e}"))?;
    if program.kind != kind {
        return Err(format!("a {:?} program, named {kind:?}", program.kind));
    }
    if c.part(FourCC::RTS0).is_some() {
        return Err("it has a root signature of its own (RTS0); the host's is made from the translation".to_owned());
    }
    if c.digest == [0; 16] {
        return Err("it has no digest (compiled without validation)".to_owned());
    }
    bindings(&c)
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

/// What the host offers a program by register, from its translation
/// (`mudskipper_shader::emit`, the module notes): user data as root
/// constants at `b0 space0`, root CBVs, raw root SRVs and raw root UAVs at
/// `b/t/u<root parameter> space1`, immediate samplers at `s<n> space0`; and
/// what a replacement's structure views add ([`Offer::with_views`]).
/// Views the program picks from the heap (SM 6.6) are not bound by register
/// and not listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    pub user_dwords: u32,
    pub cbvs: Vec<u8>,
    pub srvs: Vec<u8>,
    pub uavs: Vec<u8>,
    /// Root SRVs that hold a host structure (`t<SLOT_RTAS + k> space1`).
    pub structures: Vec<u8>,
    pub samplers: usize,
}

impl Offer {
    /// What the translation `host` binds.
    pub fn of(host: &HostShader) -> Self {
        Offer {
            user_dwords: host.user_data_dwords(),
            cbvs: host.root_cbvs.clone(),
            srvs: host.root_srvs.clone(),
            uavs: host.root_uavs.clone(),
            structures: Vec::new(),
            samplers: host.static_samplers.len(),
        }
    }

    /// Adds the structure views `views`: the structure at `t<SLOT_RTAS + k>`,
    /// and for one with positions the instance array, the pool and the
    /// counters. Why not, when the translation already binds a raw SRV
    /// at a structure's register.
    pub fn with_views(mut self, views: &[View]) -> Result<Self, String> {
        for v in views {
            let slot = SLOT_RTAS + v.k;
            if self.srvs.contains(&slot) {
                return Err(format!("the translation binds a raw SRV at t{slot} space1, structure view {}'s", v.k));
            }
            if !self.structures.contains(&slot) {
                self.structures.push(slot);
            }
            if v.positions {
                for slot in [SLOT_INSTANCES + v.k, SLOT_POOL, SLOT_RT_COUNTS] {
                    if !self.uavs.contains(&slot) {
                        self.uavs.push(slot);
                    }
                }
            }
        }
        Ok(self)
    }

    /// Whether register `register` of binding `b`'s kind is offered.
    fn declares(&self, b: &Binding, register: u32) -> bool {
        let root = |slots: &[u8]| b.space == ROOT_CBV_SPACE && u8::try_from(register).is_ok_and(|r| slots.contains(&r));
        match b.kind {
            2 => (b.space == USER_DATA_SPACE && register == 0 && self.user_dwords > 0) || root(&self.cbvs),
            4 if b.structure => root(&self.structures),
            4 => root(&self.srvs) && !root(&self.structures),
            7 => root(&self.uavs),
            1 => b.space == SAMPLER_SPACE && (register as usize) < self.samplers,
            _ => false,
        }
    }
}

impl std::fmt::Display for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let slots = |s: &[u8]| s.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
        write!(
            f,
            "user data b0 space0 {} dwords; root CBVs b space1 [{}]; raw SRVs t space1 [{}]; structures t space1 \
             [{}]; raw UAVs u space1 [{}]; immediate samplers {}",
            self.user_dwords,
            slots(&self.cbvs),
            slots(&self.srvs),
            slots(&self.structures),
            slots(&self.uavs),
            self.samplers,
        )
    }
}

/// Whether every binding of `r` is one `offer` declares (larp's check at a
/// program's first use): a range of 256 registers or more, or one that
/// ends before it begins, never is. Why not otherwise.
pub fn fits(r: &Replacement, offer: &Offer) -> Result<(), String> {
    let undeclared = r.bindings.iter().find(|b| {
        let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
        unbounded || (b.lower..=b.upper).any(|reg| !offer.declares(b, reg))
    });
    match undeclared {
        Some(b) => Err(format!("it binds {b}, which the host does not offer this program (it offers: {offer})")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A container of `parts` with a digest that is not zero.
    fn container(parts: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let table = 0x20 + 4 * parts.len();
        let total = table + parts.iter().map(|(_, d)| 8 + d.len()).sum::<usize>();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"DXBC");
        out.extend_from_slice(&[7; 16]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
        let mut at = table;
        for (_, d) in parts {
            out.extend_from_slice(&(at as u32).to_le_bytes());
            at += 8 + d.len();
        }
        for (fourcc, d) in parts {
            out.extend_from_slice(*fourcc);
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(d);
        }
        out
    }

    /// A DXIL part of a program of DXIL kind `kind` (5 compute, 0 pixel),
    /// SM 6.6, whose bitcode is the magic alone.
    fn program(kind: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&((u32::from(kind) << 16) | 0x66).to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(b"DXIL");
        out.extend_from_slice(&0x106u32.to_le_bytes());
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&[b'B', b'C', 0xC0, 0xDE, 0, 0, 0, 0]);
        out
    }

    /// A `PSV0` part with an info of 24 bytes and 24-byte records of
    /// (type, space, lower, upper, kind).
    fn psv(records: &[[u32; 5]]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&24u32.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        out.extend_from_slice(&(records.len() as u32).to_le_bytes());
        out.extend_from_slice(&24u32.to_le_bytes());
        for r in records {
            for w in r.iter().chain(&[0]) {
                out.extend_from_slice(&w.to_le_bytes());
            }
        }
        out
    }

    /// A compiled replacement for a compute program: user data, a raw
    /// SRV t3 space1, a structure t248 space1, a raw UAV u254 space1, and
    /// an immediate sampler s0.
    fn compiled() -> Vec<u8> {
        container(&[
            (b"DXIL", program(5)),
            (
                b"PSV0",
                psv(&[[2, 0, 0, 0, 13], [4, 1, 3, 3, 11], [4, 1, 248, 248, 16], [7, 1, 254, 254, 11], [1, 0, 0, 0, 0]]),
            ),
        ])
    }

    fn host() -> HostShader {
        HostShader {
            stage: mudskipper_shader::HwStage::Cs,
            dxil: Vec::new(),
            user_data: vec![mudskipper_shader::emit::UserData {
                index: 0,
                slot: 0,
                root: mudskipper_shader::RootType::Constants,
                dword: 0,
            }],
            samplers: vec![[0; 4]],
            static_samplers: vec![mudskipper_shader::emit::StaticSampler::from_words([0; 4])],
            root_cbvs: Vec::new(),
            root_srvs: vec![3],
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
        }
    }

    #[test]
    fn views_are_read_from_their_lines() {
        let text = "# structure views\n0 2 16\n\n1 3 0 positions  # with its triangles\nheap\n";
        let (views, heap) = parse_views(text).unwrap();
        assert!(heap);
        assert_eq!(
            views,
            [
                View { k: 0, slot: 2, dword: 16, positions: false },
                View { k: 1, slot: 3, dword: 0, positions: true }
            ]
        );
        let (_, heap) = parse_views("3 0 8").unwrap();
        assert!(!heap);
        for bad in ["", "heap", "4 0 0", "0 0 4", "0 0 0\n0 1 8", "0 300 0", "0 1", "0 1 8 9", "0 1 8 position", "a 1 8"]
        {
            assert!(parse_views(bad).is_err(), "{bad:?} was taken");
        }
    }

    #[test]
    fn interfaces_are_read_from_their_lines() {
        let text = "user 12 group-base\nstrides # the heap's\nsampler 0 1 2 0xA 0\nsampler 1 0 0 0 ff compare\n";
        let f = parse_interface(text).unwrap();
        assert_eq!(f.group_base, Some(12));
        assert!(f.strides);
        assert_eq!(f.samplers, [([1, 2, 10, 0], false), ([0, 0, 0, 255], true)]);
        assert_eq!(parse_interface("# nothing\n").unwrap(), Interface::default());
        for bad in [
            "user 1 group-base\nuser 2 group-base",
            "sampler 1 0 0 0 0",
            "sampler 0 0 0 0",
            "sampler 0 0 0 0 g",
            "sampler 0 0 0 0 0 other",
            "group-base",
        ] {
            assert!(parse_interface(bad).is_err(), "{bad:?} was taken");
        }
    }

    /// Another build (`MUD_RT_REPLACE_WIDE`, `MUD_RT_LOOP_CAP`): each
    /// replacement's code is its file in the build's folder, its views kept
    /// and the set's key unchanged; one without that build is left out.
    #[test]
    fn a_variant_build_takes_the_place_of_larps() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = ("00000000000000aa", "00000000000000bb");
        for name in [a, b] {
            std::fs::write(dir.path().join(format!("{name}.compute.dxil")), compiled()).unwrap();
            std::fs::write(dir.path().join(format!("{name}.compute.views")), "0 1 8\n").unwrap();
        }
        let mut wide = compiled();
        wide[4..20].fill(9);
        std::fs::create_dir_all(dir.path().join("wide")).unwrap();
        std::fs::write(dir.path().join("wide").join(format!("{a}.compute.dxil")), &wide).unwrap();

        let set = read(dir.path());
        let key = set.key;
        assert_eq!(set.census().shaders, 2, "the builds' folders are not read as the set: {:?}", set.refused());
        let (set, left) = set.with_variant(Variant::Wide);
        assert_eq!(left, 1, "the program without a wide build is left out");
        let r = set.get(a, "compute").expect("the program with one");
        assert_eq!(r.dxil, wide, "its code is the wide build's");
        assert_eq!(r.views, [View { k: 0, slot: 1, dword: 8, positions: false }], "its views are kept");
        assert!(set.get(b, "compute").is_none());
        assert!(set.refused().iter().any(|(n, why)| n.starts_with(b) && why.contains("wide")), "{:?}", set.refused());
        assert_eq!(set.key, key, "the key stays: the translations do not hold the replacements' code");

        assert_eq!(Variant::of(false, false, true), None);
        assert_eq!(Variant::of(true, true, true).map(Variant::folder), Some("wide-cap"));
        assert_eq!(Variant::of(true, false, true).map(Variant::folder), Some("wide"));
        assert_eq!(Variant::of(true, false, false).map(Variant::folder), Some("wide-listed"));
        assert!(Variant::WideCap.wide() && Variant::WideListed.wide() && !Variant::Cap.wide());
        assert!(Variant::WideTmin3.wide() && Variant::WideTmin2.wide());
        assert_eq!((Variant::WideTmin3.folder(), Variant::WideTmin2.folder()), ("wide-tmin3", "wide-tmin2"));
        assert!(Variant::WideUndef.wide() && Variant::WideKeep.wide());
        assert_eq!((Variant::WideUndef.folder(), Variant::WideKeep.folder()), ("wide-undef", "wide-keep"));
        assert!(Variant::WideFront.wide());
        assert_eq!(Variant::WideFront.folder(), "wide-front");
        assert!(Variant::WideTmin3Back.wide());
        assert_eq!(Variant::WideTmin3Back.folder(), "wide-tmin3-back");
    }

    #[test]
    fn files_are_matched_by_the_game_program_name() {
        // The game's container: any bytes; its name as `pipeline::Shader::hash` makes it.
        let game = b"a container of the game's".to_vec();
        let name = name_of(&game);
        assert_eq!(name, blake3::hash(&game).to_hex()[..16]);
        assert_eq!(key_of(&format!("{name}.compute.dxil"), ".dxil").map(|k| k.1), Some("compute"));
        for bad in ["0123456789ABCDEF.compute.dxil", "0123456789abcde.compute.dxil", "0123456789abcdef.hull.dxil"] {
            assert!(key_of(bad, ".dxil").is_none(), "{bad}");
        }

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(format!("{name}.compute.dxil")), compiled()).unwrap();
        std::fs::write(dir.path().join(format!("{name}.compute.views")), "0 1 8\nheap\n").unwrap();
        std::fs::write(dir.path().join(format!("{name}.compute.interface")), "strides\n").unwrap();
        // A pixel program named compute, views with no container, a container without a digest.
        std::fs::write(dir.path().join("00000000000000aa.compute.dxil"), container(&[(b"DXIL", program(0))])).unwrap();
        std::fs::write(dir.path().join("00000000000000bb.compute.views"), "0 1 8\n").unwrap();
        let mut plain = compiled();
        plain[4..20].fill(0);
        std::fs::write(dir.path().join("00000000000000cc.compute.dxil"), plain).unwrap();

        let set = read(dir.path());
        let r = set.get(&name, "compute").expect("matched by the game program's name");
        assert_eq!(r.views, [View { k: 0, slot: 1, dword: 8, positions: false }]);
        assert!(r.heap);
        assert_eq!(r.interface.as_ref().map(|i| i.strides), Some(true));
        assert!(set.get(&name, "pixel").is_none());
        assert_eq!(
            set.census(),
            Census { shaders: 1, programs: 1, interfaces: 1, heap: 1, refused: 3 },
            "{:?}",
            set.refused()
        );

        // The key follows the files' bytes.
        let before = set.key;
        std::fs::write(dir.path().join(format!("{name}.compute.views")), "0 1 16\nheap\n").unwrap();
        assert_ne!(read(dir.path()).key, before);
    }

    #[test]
    fn skipped_programs_keep_their_translation() {
        let dir = tempfile::tempdir().unwrap();
        let kept = name_of(b"a program that keeps its replacement");
        let skipped = name_of(b"a program that keeps its translation");
        for name in [&kept, &skipped] {
            std::fs::write(dir.path().join(format!("{name}.compute.dxil")), compiled()).unwrap();
            std::fs::write(dir.path().join(format!("{name}.compute.views")), "0 1 8\n").unwrap();
        }
        // Nothing named: the set and its key as read.
        let whole = read(dir.path());
        let key = whole.key;
        let (same, left) = whole.without(&[]);
        assert_eq!((left, same.key), (0, key));

        // Named in any case, with other separators and a bad word: that one left out, the key apart.
        let names = skip_names(&format!(" {} ;nothex, {}", skipped.to_ascii_uppercase(), skipped));
        assert_eq!(names, std::slice::from_ref(&skipped));
        let (set, left) = read(dir.path()).without(&names);
        assert_eq!(left, 1);
        assert_ne!(set.key, key);
        assert!(set.get(&skipped, "compute").is_none());
        assert!(set.get(&kept, "compute").is_some());
        assert!(skip_names("").is_empty());
    }

    #[test]
    fn programs_that_trace_nothing_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let traced = name_of(b"a program that traces");
        let plain = name_of(b"a program that traces nothing");
        std::fs::write(dir.path().join(format!("{traced}.compute.dxil")), compiled()).unwrap();
        std::fs::write(dir.path().join(format!("{traced}.compute.views")), "0 1 8\n").unwrap();
        // Nothing to leave out: the set and its key as read.
        let whole = read(dir.path());
        let key = whole.key;
        let (only, left) = whole.structure_programs_only();
        assert_eq!((left, only.key), (0, key));
        assert!(only.get(&traced, "compute").is_some());

        // One without structure views: left out, and the key tells the two apart.
        std::fs::write(dir.path().join(format!("{plain}.compute.dxil")), compiled()).unwrap();
        let whole = read(dir.path());
        assert_eq!(whole.census().shaders, 2);
        let key = whole.key;
        let (only, left) = whole.structure_programs_only();
        assert_eq!(left, 1);
        assert_ne!(only.key, key);
        assert!(only.get(&traced, "compute").is_some());
        assert!(only.get(&plain, "compute").is_none());
        assert_eq!(only.census(), Census { shaders: 1, programs: 1, interfaces: 0, heap: 0, refused: 0 });
    }

    #[test]
    fn bindings_must_be_a_subset_of_the_offer() {
        let bytes = compiled();
        let bindings = check(&bytes, ShaderKind::Compute).unwrap();
        assert_eq!(bindings.len(), 5);
        assert!(bindings[2].structure && !bindings[1].structure);
        assert!(check(&bytes, ShaderKind::Pixel).is_err());
        let mut short = bytes.clone();
        short.push(0);
        assert!(check(&short, ShaderKind::Compute).is_err());

        let r = |views: Vec<View>| Replacement {
            hash: "0123456789abcdef".to_owned(),
            stage: "compute",
            path: PathBuf::new(),
            dxil: bytes.clone(),
            bindings: bindings.clone(),
            views,
            heap: false,
            interface: None,
        };
        // Without its structure view the translation offers neither t248 nor u254.
        let plain = r(Vec::new());
        let why = fits(&plain, &Offer::of(&host()).with_views(&plain.views).unwrap()).unwrap_err();
        assert!(why.contains("ray-tracing structure t248 space1"), "{why}");
        // With the view but not its positions: u254 is missing.
        let viewed = r(vec![View { k: 0, slot: 1, dword: 0, positions: false }]);
        let why = fits(&viewed, &Offer::of(&host()).with_views(&viewed.views).unwrap()).unwrap_err();
        assert!(why.contains("raw UAV u254 space1"), "{why}");
        // With positions it fits.
        let positioned = r(vec![View { k: 0, slot: 1, dword: 0, positions: true }]);
        fits(&positioned, &Offer::of(&host()).with_views(&positioned.views).unwrap()).unwrap();
        // A translation without user data, or without the sampler, does not offer b0 or s0.
        let mut bare = host();
        bare.user_data.clear();
        assert!(fits(&positioned, &Offer::of(&bare).with_views(&positioned.views).unwrap()).is_err());
        let mut bare = host();
        bare.static_samplers.clear();
        assert!(fits(&positioned, &Offer::of(&bare).with_views(&positioned.views).unwrap()).is_err());
        // A raw SRV of the translation at a structure's register is a conflict.
        let mut clash = host();
        clash.root_srvs.push(SLOT_RTAS);
        assert!(Offer::of(&clash).with_views(&positioned.views).is_err());
        // A structure is never offered as a raw SRV, nor a raw SRV as a structure.
        let mut as_raw = positioned.clone();
        as_raw.bindings[2].structure = false;
        assert!(fits(&as_raw, &Offer::of(&host()).with_views(&positioned.views).unwrap()).is_err());
        // An unbounded range never fits.
        let mut unbounded = positioned.clone();
        unbounded.bindings[1].upper = u32::MAX;
        assert!(fits(&unbounded, &Offer::of(&host()).with_views(&positioned.views).unwrap()).is_err());
    }

    /// The folders are looked in beside the program, then the packed ones,
    /// then the build's (2026-12-14); the packed ones are unpacked only
    /// where the folder beside has none, and a folder is looked in once.
    #[test]
    fn replacements_are_looked_for_beside_then_packed_then_built() {
        let root = tempfile::tempdir().unwrap();
        let [beside, packed, built] = ["beside", "packed", "built"].map(|n| root.path().join(n));
        for dir in [&beside, &packed, &built] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let shader = |dir: &Path| std::fs::write(dir.join("0123456789abcdef.compute.dxil"), b"dxil").unwrap();
        let asked = std::cell::Cell::new(0);
        let unpack = || {
            asked.set(asked.get() + 1);
            Some(packed.clone())
        };
        // None holds one: each looked in, in order.
        let (found, looked) = found_in(Some(beside.clone()), unpack, Some(built.clone()), holds);
        assert_eq!(found, None);
        assert_eq!(looked, [beside.clone(), packed.clone(), built.clone()]);
        assert_eq!(asked.get(), 1);
        // The build's alone.
        shader(&built);
        assert_eq!(found_in(Some(beside.clone()), unpack, Some(built.clone()), holds).0, Some((Origin::Built, built.clone())));
        // The packed ones before the build's.
        shader(&packed);
        assert_eq!(found_in(Some(beside.clone()), unpack, Some(built.clone()), holds).0, Some((Origin::Packed, packed.clone())));
        // A folder beside the program wins, and nothing is unpacked then.
        shader(&beside);
        let before = asked.get();
        let (found, looked) = found_in(Some(beside.clone()), unpack, Some(built.clone()), holds);
        assert_eq!(found, Some((Origin::Beside, beside.clone())));
        assert_eq!(looked, std::slice::from_ref(&beside));
        assert_eq!(asked.get(), before, "nothing unpacked where the folder beside has them");
        // A program that carries none, run where it was built (the build's
        // folder beside it): looked in once.
        let (found, looked) = found_in(Some(built.clone()), || None, Some(built.clone()), holds);
        assert_eq!(found, Some((Origin::Beside, built.clone())));
        assert_eq!(looked, std::slice::from_ref(&built));
        let empty = root.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let (found, looked) = found_in(Some(empty.clone()), || None, Some(empty.clone()), holds);
        assert_eq!((found, looked), (None, vec![empty]));
    }

    #[test]
    fn nothing_is_read_without_host_ray_tracing() {
        // With MUD_RT_HOST unset (as tests run) nothing is read and the cache key is unchanged.
        if asked() {
            eprintln!("skipped: MUD_RT_HOST=1 in the test's environment");
            return;
        }
        open(true);
        assert!(!loaded());
        assert!(key().is_none());
        assert!(find("0123456789abcdef", "compute").is_none());
    }

    /// Lists the compiled set of this build (`MUD_RT_REPLACE_BUILT`): only
    /// counts and names, never what the files hold.
    #[test]
    fn the_compiled_set_is_counted() {
        let Some(dir) = option_env!("MUD_RT_REPLACE_BUILT").map(PathBuf::from) else {
            eprintln!("skipped: the build made no replacement folder");
            return;
        };
        let set = read(&dir);
        let c = set.census();
        if c.shaders == 0 && c.refused == 0 {
            eprintln!("skipped: no compiled replacement shaders in {}", dir.display());
            return;
        }
        eprintln!(
            "compiled set in {}: {} programs with structure views, {} shaders, {} interfaces, {} picking from \
             the heap, {} refused",
            dir.display(),
            c.programs,
            c.shaders,
            c.interfaces,
            c.heap,
            c.refused
        );
        let positions = set.replacements().filter(|r| r.views.iter().any(|v| v.positions)).count();
        let views = set.replacements().map(|r| r.views.len()).max().unwrap_or(0);
        eprintln!("of them {positions} read positions; at most {views} structure views a program");
        let refused: Vec<&str> = set.refused().iter().map(|(n, _)| n.as_str()).collect();
        assert!(refused.is_empty(), "refused: {refused:?}");
        // Each name is a game program's: 16 hex digits and a stage.
        assert!(set.files.keys().all(|(h, _)| h.len() == 16));
    }
}
