//! The binding contract between larp's replacement shaders and Mudskipper's
//! pipelines (`plan-dxr-port.md`, phase 2), for host ray tracing
//! (`MUD_RT_HOST=1`, AMD cards with DXR tier 1.1).
//!
//! A replacement ([`super::replace`]) was written against larp's layout of a
//! program's bindings. Mudskipper's differs, so a replaced program gets an
//! adapter of its own, and no other program's translation, root signature or
//! cache key changes:
//!
//! - **Its code** is the replacement's, put in place of the translation's
//!   when the program is translated ([`apply`]). The shader cache keeps the
//!   translator's own output, as before.
//! - **Its user data** (`b0 space0`, root constants) is the translation's:
//!   both translators give a console user-data dword the same index, and
//!   place the host's own dwords after the layout's by the same rule, but
//!   for one dword: larp's has the group base first for a compute program
//!   told the x number alone, which ours does not ask for, so the adapter
//!   puts it in there and moves ours one on ([`with_group_base`],
//!   `MUD_RT_GROUP_BASE`, 2026-12-10). To it
//!   are added, after its last dword, one dword per structure view, of
//!   [`USER_RT_STRUCTURE`]` + k` (larp's `USER_RTAS + k`), which names the
//!   descriptor table and dword of the title's structure view and which the
//!   shader does not read; and for a program made from its `.interface` file
//!   the group base, of [`USER_RT_GROUP_BASE`]. The root constants cover them
//!   as larp's do. larp's codes and ours are mapped by [`from_larp`]: larp's
//!   `0x104` to `0x108` are other things in Mudskipper (`USER_ROOT_ADDRESS`
//!   and its high half, `USER_DISPATCH_THREADS_X`, `USER_MESH_SPLIT`), so
//!   these take new codes, and no code of Mudskipper's is renumbered.
//! - **A table's dword** means one thing in each: in larp the place of the
//!   table's list in `t252` times 8, in Mudskipper the table's byte offset in
//!   the view heap. With lists that send heap slot `i` to the view a
//!   replacement is to read for slot `i` (the slot, or its raw twin for a
//!   buffer, `MUD_RAW_VIEWS`) the two are the same number, so the dword stays
//!   Mudskipper's and the lists are ours to give at the bind ([`SLOT_LISTS`]).
//! - **Root views of its own**, root descriptors after the translation's,
//!   for what the replacement binds of these: `t248..t251 space1`, the top
//!   levels of its structure views; `t252` the table lists and `t253` the
//!   raw views' shifts (larp's `SLOT_TABLES`, `SLOT_SHIFTS`); `u248 + k` the
//!   instance arrays, `u252` the counters (256 dwords) and `u254` the
//!   positions' pool. The view heap's strides (`t255`), Mudskipper's own as
//!   larp's, join the translation's root views when the replacement binds
//!   them.
//!
//! Every replaced program's bindings are checked against what that offers
//! ([`super::replace::fits`]); a program whose replacement does not fit, or
//! whose pipeline the host refuses, is counted with why ([`census_text`]),
//! and the first keeps its translation.
//!
//! A replaced program runs (phase 6): [`StagePlan`] in each stage of a host
//! pipeline says what `super::bind` binds for it (`structure_user`: the
//! table and dword of each structure view, which `draw`'s bind reads to find
//! the title's view and so the host structure for `t248 + k`; the root
//! parameters of each of our root views; `heap_structures`, the programs that
//! pick structures from the view heap, whose slots then show real structure
//! views; `walks_unreplaced`, programs that walk structures with no
//! replacement, whose draws and dispatches are skipped and counted), and the
//! user-data dwords of [`is_ours`] are set to 0 by `draw`. A replaced
//! program's root signature is checked against D3D12's 64 dwords before it
//! is made ([`root_fits`]): one that does not fit is refused with why,
//! counted in the census.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use mudskipper_shader::emit::{
    HostShader, ROOT_CBV_SPACE, SLOT_STRIDES, StaticSampler, USER_MEMORY_BASE, USER_VIEW_ADDRESS, USER_VIEW_BIAS,
    UserData,
};
use mudskipper_shader::{NativeProgram, ResourceType, RootType};
use windows::Win32::Graphics::Direct3D12::*;

use super::replace::{self, Interface, Offer, RTAS_VIEWS, Replacement, SLOT_INSTANCES, SLOT_POOL, SLOT_RT_COUNTS, SLOT_RTAS};

/// `RootType::Other` code of the user-data dword that names structure view
/// `k`'s descriptor table and dword (`+ k`, k below [`RTAS_VIEWS`]): larp's
/// `USER_RTAS`. The shader does not read it; the host sets it to 0.
pub const USER_RT_STRUCTURE: u32 = 0x110;
/// `RootType::Other` code of the user-data dword that holds the number of
/// the first thread group in x (larp's `USER_GROUP_BASE`), which an
/// `.interface` file can ask for. Mudskipper does not run a dispatch in
/// parts: it is 0.
pub const USER_RT_GROUP_BASE: u32 = 0x114;

/// The root SRV `t<SLOT_LISTS> space1`: the table lists, a dword per view
/// heap slot that names the slot a replacement reads for it (larp's
/// `SLOT_TABLES`).
pub const SLOT_LISTS: u8 = 252;
/// The root SRV `t<SLOT_SHIFTS> space1`: a dword per view heap slot, the
/// bytes by which the raw view read for it begins before the title's view
/// (larp's `SLOT_SHIFTS`; Mudskipper's raw twins begin at the view).
pub const SLOT_SHIFTS: u8 = 253;
/// The [`SLOT_SHIFTS`] dword of a view heap slot that shows a built host
/// structure, and of no other slot (larp-amd 67fafdb, `SHIFT_STRUCTURE`):
/// the shadow-ray replacements that pick a structure from the view heap by
/// a slot a light record names trace only a slot with it. At the world's
/// first frames some records name slots holding a texture, a buffer or a
/// null view, and tracing one as a structure removed the device
/// (`crate::rt::bind`, `MUD_RT_STRUCTURE_MARK`).
pub const SHIFT_STRUCTURE: u32 = 0x80;

/// larp's user-data codes (`larp_shader::emit`), for [`from_larp`].
pub mod larp {
    pub const MEMORY_BASE: u32 = 0x100;
    pub const VIEW_ADDRESS: u32 = 0x101;
    pub const VIEW_BIAS: u32 = 0x103;
    pub const GROUP_BASE: u32 = 0x104;
    pub const RTAS: u32 = 0x105;
    pub const QUAD_MASK: u32 = 0x109;
}

/// The adapter's table: Mudskipper's `RootType::Other` code for what larp's
/// code `kind` means, or why there is none.
pub fn from_larp(kind: u32) -> Result<u32, &'static str> {
    match kind {
        larp::MEMORY_BASE => Ok(USER_MEMORY_BASE),
        larp::VIEW_ADDRESS => Ok(USER_VIEW_ADDRESS),
        k if k == larp::VIEW_ADDRESS + 1 => Ok(USER_VIEW_ADDRESS + 1),
        larp::VIEW_BIAS => Ok(USER_VIEW_BIAS),
        larp::GROUP_BASE => Ok(USER_RT_GROUP_BASE),
        k if (larp::RTAS..larp::RTAS + u32::from(RTAS_VIEWS)).contains(&k) => Ok(USER_RT_STRUCTURE + (k - larp::RTAS)),
        larp::QUAD_MASK => Err("larp's quad mask: Mudskipper's pipelines have no quad mask variants"),
        _ => Err("not a code of larp's"),
    }
}

/// Whether user-data code `kind` is one of this module's, which `draw`
/// sets to 0.
pub(crate) fn is_ours(kind: u32) -> bool {
    (USER_RT_STRUCTURE..USER_RT_STRUCTURE + u32::from(RTAS_VIEWS)).contains(&kind) || kind == USER_RT_GROUP_BASE
}

#[cfg(test)]
thread_local! {
    /// For a test's thread alone: the set in use in place of the run's.
    static HERE: std::cell::Cell<Option<&'static replace::Set>> = const { std::cell::Cell::new(None) };
}

/// For a test's thread alone: `set` is in use (host ray tracing on), or
/// with `None` the run's again.
#[cfg(test)]
pub(crate) fn use_here(set: Option<&'static replace::Set>) {
    HERE.set(set);
}

/// Whether host ray tracing is on: a set of replacements is in use
/// (`MUD_RT_HOST=1` on an AMD card with DXR tier 1.1).
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if HERE.get().is_some() {
        return true;
    }
    replace::loaded()
}

/// The replacement in use for program `hash` of `stage`.
fn find(hash: &str, stage: &str) -> Option<&'static Replacement> {
    #[cfg(test)]
    if let Some(set) = HERE.get() {
        return set.get(hash, stage);
    }
    replace::find(hash, stage)
}

/// A translated program whose code is its replacement's.
#[derive(Debug, Clone)]
pub(crate) struct Applied {
    pub(crate) replacement: &'static Replacement,
    /// Its interface was made from the console layout and its `.interface`
    /// file: the program does not translate.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) without_translation: bool,
}

/// What a bind of a stage of a host pipeline binds or skips beyond its
/// translation, for host ray tracing (larp's `Plan` and `Stage` fields).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StagePlan {
    /// Its program is replaced ([`Applied`]).
    pub(crate) replaced: bool,
    /// Structure view k's title descriptor: (root parameter of its table,
    /// dword in it) (larp's `structure_user`).
    pub(crate) structure_user: [Option<(u8, u32)>; RTAS_VIEWS as usize],
    /// Root parameters: of the top level `t<SLOT_RTAS + k>`, by k.
    pub(crate) structures: Vec<(u8, u32)>,
    /// Of the instance array `u<SLOT_INSTANCES + k>`, by k.
    pub(crate) instances: Vec<(u8, u32)>,
    /// Of the positions' pool `u<SLOT_POOL>`, the counters
    /// `u<SLOT_RT_COUNTS>`, the table lists `t<SLOT_LISTS>` and the shifts
    /// `t<SLOT_SHIFTS>`.
    pub(crate) pool: Option<u32>,
    pub(crate) counts: Option<u32>,
    pub(crate) lists: Option<u32>,
    pub(crate) shifts: Option<u32>,
    /// It picks structures from the view heap (larp's `heap_structures`).
    pub(crate) heap_structures: bool,
    /// It walks structures with its translation and has no replacement
    /// (larp's `walks_listed`, for a program it does not lift): phase 6
    /// skips its dispatches.
    pub(crate) walks_unreplaced: bool,
    /// Its program's replacement was refused and it runs its translation
    /// with its walks lifted to ray queries (`super::lift`, `MUD_RT_LIFT`);
    /// it is bound as a replaced one (`replaced`), with its structures only.
    pub(crate) lifted: bool,
}

/// Program `hash` of `stage` translated (`done`), with the replacement in
/// use for it in place of the translation's code, made to offer what the
/// replacement binds; for a program that does not translate, made from its
/// `.interface` file and the container's console layout. The translation as
/// it is when there is no replacement, or when it is refused (counted).
pub(crate) fn apply(
    hash: &str,
    stage: &'static str,
    container: &[u8],
    done: Result<crate::pipeline::Translated, String>,
) -> Result<crate::pipeline::Translated, String> {
    let Some(r) = find(hash, stage) else {
        return done;
    };
    // A program of a part host ray tracing leaves alone (`MUD_RT_PARTS`):
    // its translation, as with ray tracing off (one that does not translate
    // is refused, as then). The translation is the same either way: the
    // shader cache's key stays.
    if !super::parts::traces_program(container) {
        super::parts::said(hash, container, "keeps its translation");
        return done;
    }
    match done {
        Ok(mut t) => match adapt(r, &t.host).map(|host| with_group_base(host, container, hash)) {
            Ok(host) => {
                t.host = host;
                t.rt = Some(Applied { replacement: r, without_translation: false });
                Ok(t)
            }
            Err(why) => {
                refused(r, &format!("{why}; the translation is used"));
                Ok(t)
            }
        },
        Err(e) => {
            let Some(f) = &r.interface else {
                refused(r, &format!("the program does not translate ({e}) and its replacement has no .interface file"));
                return Err(e);
            };
            let made = console_programs(container)
                .ok_or_else(|| "its console programs do not read".to_owned())
                .and_then(|programs| {
                    let native = programs
                        .iter()
                        .find(|p| matches!(p.stage, mudskipper_shader::HwStage::Cs | mudskipper_shader::HwStage::Ps))
                        .ok_or("no console compute or pixel program")?;
                    let host = adapt(r, &without_translation(f, native)?)?;
                    Ok(crate::pipeline::translated_from(programs, host))
                });
            match made {
                Ok(mut t) => {
                    t.rt = Some(Applied { replacement: r, without_translation: true });
                    Ok(t)
                }
                Err(why) => {
                    refused(r, &format!("the program does not translate and its .interface file does not serve: {why}"));
                    Err(e)
                }
            }
        }
    }
}

/// `MUD_RT_GROUP_BASE` (on unless `0`, 2026-12-10): a replaced program's
/// user data get the group base larp's translation has and ours has not
/// ([`group_base_at`]). Without it every dword from there on was one place
/// early for the replacement: it took the title address our translation
/// puts there (the first structure view's) for the number of its first
/// thread group, so each group worked on another group's probe or pixel,
/// far past them (dumps of 2026-12-09: 0xcba65700 at f22a's dword 8,
/// 0xc8890000 at f607's and 36f0's dword 12, where each reads its group
/// base): the picture dark and noisy where the traces' results land.
/// `0`: as before.
fn group_base_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var_os("MUD_RT_GROUP_BASE").is_some_and(|v| v == "0"))
}

/// `MUD_RT_GROUP_BASE_ONLY=<hash>[,<hash>...]` (a split test, 2026-12-10):
/// only the replaced programs named get the group base
/// ([`group_base_on`] still on); unset: every one larp's rule gives one.
fn group_base_for(hash: &str) -> bool {
    static ONLY: std::sync::OnceLock<Option<Vec<String>>> = std::sync::OnceLock::new();
    let only = ONLY.get_or_init(|| {
        let text = std::env::var("MUD_RT_GROUP_BASE_ONLY").ok()?;
        let names: Vec<String> = text
            .split([',', ' ', ';'])
            .map(str::trim)
            .filter(|w| w.len() == 16 && w.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
            .collect();
        tracing::warn!(names = %names.join(","), "host ray tracing: only these replaced programs get the group base (MUD_RT_GROUP_BASE_ONLY)");
        Some(names)
    });
    only.as_ref().is_none_or(|names| names.iter().any(|n| n.eq_ignore_ascii_case(hash)))
}

/// Which of the group ids in x, y and z the console code of `native` reads
/// before writing the register (larp's `reads`, from the inputs its
/// translation raises): the registers the code takes on entry
/// (`mudskipper_shader::ir::build`); where the code does not build, the ones
/// the dispatch enables. Enabled is not read: the dispatch can enable y and
/// z for a program that reads x alone (run R16: 3592, 559d and four
/// distant-shadow programs given no group base where larp's has one).
fn group_ids_read(native: &NativeProgram) -> [bool; 3] {
    let mudskipper_shader::native::StageIo::Cs(cs) = &native.io else { return [false; 3] };
    let (ids, _) = cs.system_sgprs();
    match mudskipper_shader::ir::build(&native.code, native.wave64, native.vgprs) {
        Ok(p) => ids.map(|s| s.is_some_and(|s| p.inputs.iter().any(|(r, _)| *r == mudskipper_shader::ir::Reg::S(s)))),
        Err(_) => ids.map(|s| s.is_some()),
    }
}

/// Where larp's translation of `native` has its group base, the number of
/// the first thread group in x (larp's `USER_GROUP_BASE`, which ours does
/// not have), if it has one: a compute program told the x number alone
/// (the group id in x read, not in y or z: `reads`), with its layout in at
/// most 20 user-data dwords, not spilled (larp's `one_dimensional`). Larp
/// asks for it when the code first reads the group id, before any other
/// dword of the host's (the group id is read at a program's start), so it
/// is the first dword after the layout's, and each of the host's dwords ours
/// places from there on is one later in larp's. The replaced programs that
/// ran on 2026-12-09 and 10 read it there (`gl_WorkGroupID.x + ` the dword
/// at the layout's end: 6 to 12).
fn group_base_at(native: &NativeProgram, reads: [bool; 3]) -> Option<u32> {
    const MOST: u32 = 20;
    if !matches!(native.io, mudskipper_shader::native::StageIo::Cs(_)) {
        return None;
    }
    let words = native.layout.iter().map(|e| u32::from(e.user_data) + e.sgprs).max().unwrap_or(0);
    let [x, y, z] = reads;
    (x && !y && !z && words <= MOST && !mudskipper_shader::spill::is_spilled(native)).then_some(words)
}

/// `host` (the adapter's, [`adapt`]) with the group base larp's translation
/// has at `at` ([`group_base_at`]): each dword of ours from `at` on moves one
/// later and the group base, of [`USER_RT_GROUP_BASE`] (0: Mudskipper does
/// not run a dispatch in parts), takes `at`. As it was where there is none
/// or one is there already.
fn insert_group_base(mut host: HostShader, at: Option<u32>) -> HostShader {
    let root = RootType::Other(USER_RT_GROUP_BASE);
    let Some(at) = at.filter(|_| !host.user_data.iter().any(|u| u.root == root)) else { return host };
    for u in &mut host.user_data {
        if u.index >= at {
            u.index += 1;
        }
    }
    host.user_data.push(UserData { index: at, slot: 0, root, dword: 0 });
    host.user_data.sort_by_key(|u| u.index);
    host
}

/// [`insert_group_base`] for program `hash` from its `container`, with the
/// switch on ([`group_base_on`]); said once per program.
fn with_group_base(host: HostShader, container: &[u8], hash: &str) -> HostShader {
    if !group_base_on() {
        return host;
    }
    let programs = console_programs(container);
    let native = programs.as_ref().and_then(|p| p.iter().find(|p| matches!(p.stage, mudskipper_shader::HwStage::Cs)));
    let reads = native.map_or([false; 3], group_ids_read);
    let enabled = native
        .and_then(|n| match &n.io {
            mudskipper_shader::native::StageIo::Cs(cs) => Some(cs.system_sgprs().0.map(|s| s.is_some())),
            _ => None,
        })
        .unwrap_or_default();
    let found = native.and_then(|n| group_base_at(n, reads));
    let asked = group_base_for(hash);
    let at = found.filter(|_| asked);
    let kinds: Vec<String> = host.user_data.iter().map(|u| format!("{}:{:?}", u.index, u.root)).collect();
    tracing::info!(
        program = hash,
        group_base = ?at,
        larps = ?found,
        group_ids_read = ?reads,
        group_ids_enabled = ?enabled,
        ours = %kinds.join(" "),
        "host ray tracing: a replaced program's user data, the group base larp's translation has put in at that dword \
         (MUD_RT_GROUP_BASE, MUD_RT_GROUP_BASE_ONLY)"
    );
    insert_group_base(host, at)
}

/// The console programs of a container.
fn console_programs(container: &[u8]) -> Option<Vec<NativeProgram>> {
    use mudskipper_shader::{Container, FourCC};
    let c = Container::parse(container).ok()?;
    let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC))?;
    mudskipper_shader::native_programs(part.data).ok()
}

/// Whether the replacement binds register `register` of PSV type `kind`
/// (4 raw SRV, 7 raw UAV) in space 1.
fn binds(r: &Replacement, kind: u32, register: u8) -> bool {
    r.bindings
        .iter()
        .any(|b| b.kind == kind && b.space == ROOT_CBV_SPACE && (b.lower..=b.upper).contains(&u32::from(register)))
}

/// What a replaced stage offers ([`Offer`]): the translation `host` with
/// the structure views of `r`, and the lists and shifts, ours.
fn offer(r: &Replacement, host: &HostShader) -> Result<Offer, String> {
    let mut offer = Offer::of(host).with_views(&r.views)?;
    for slot in [SLOT_LISTS, SLOT_SHIFTS] {
        if offer.srvs.contains(&slot) {
            return Err(format!("the translation binds a raw SRV at t{slot} space1, which is ours"));
        }
        offer.srvs.push(slot);
    }
    Ok(offer)
}

/// The adapter: the translation `host` of the program `r` replaces, with
/// `r`'s code, a user-data dword of [`USER_RT_STRUCTURE`]` + k` after its
/// last for each structure view, and the view heap's strides where `r` binds
/// them; why not, where `r` binds what that does not offer.
pub(crate) fn adapt(r: &Replacement, host: &HostShader) -> Result<HostShader, String> {
    let mut with = host.clone();
    for v in &r.views {
        let root = RootType::Other(from_larp(larp::RTAS + u32::from(v.k)).map_err(str::to_owned)?);
        if let Some(u) = with.user_data.iter().find(|u| u.root == root) {
            return Err(format!("the translation already has structure view {}'s dword at {}", v.k, u.index));
        }
        let index = with.user_data.iter().map(|u| u.index + 1).max().unwrap_or(0);
        with.user_data.push(UserData { index, slot: v.slot, root, dword: v.dword });
    }
    if binds(r, 4, SLOT_STRIDES) && !with.root_srvs.contains(&SLOT_STRIDES) {
        with.root_srvs.push(SLOT_STRIDES);
    }
    replace::fits(r, &offer(r, &with)?)?;
    with.dxil.clone_from(&r.dxil);
    Ok(with)
}

/// For a program that does not translate, the interface its `.interface`
/// file `f` asks for, made from the console layout of `native` as a
/// translation binds the same parameters (larp's `without_translation`, in
/// Mudskipper's layout):
/// - user data for each `Constants` and `Table` parameter: dword `d` of the
///   parameter at index `user_data + d`;
/// - root descriptors as root views `b`, `t` or `u<root parameter> space1`
///   by the kind the used-resource list gives;
/// - the strides `t<SLOT_STRIDES>`, the group base and the immediate
///   samplers the file asks for.
///
/// A table's views are read through the lists ([`SLOT_LISTS`]), which the
/// adapter offers. A program with a spilled user-data table is refused, as
/// is a layout parameter of another kind.
pub(crate) fn without_translation(f: &Interface, native: &NativeProgram) -> Result<HostShader, String> {
    if mudskipper_shader::spill::is_spilled(native) {
        return Err("it has a spilled user-data table".to_owned());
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
                let kind = native.used.iter().find(|u| u.slot == p.slot && u.root == p.root).map(|u| u.kind);
                let list = match kind {
                    Some(ResourceType::Cbv) => &mut host.root_cbvs,
                    Some(ResourceType::Srv) => &mut host.root_srvs,
                    Some(ResourceType::Uav) => &mut host.root_uavs,
                    _ => return Err(format!("root descriptor parameter {} is read as {kind:?}", p.slot)),
                };
                if !list.contains(&p.slot) {
                    list.push(p.slot);
                }
            }
            RootType::ImmediateSampler | RootType::ResourceHeap | RootType::SamplerHeap => {}
            RootType::Other(n) => return Err(format!("a layout parameter of kind {n}")),
        }
    }
    if f.strides {
        host.root_srvs.push(SLOT_STRIDES);
    }
    if let Some(index) = f.group_base {
        if host.user_data.iter().any(|u| u.index == index) {
            return Err(format!("user-data dword {index} is the layout's and the group base's"));
        }
        let root = RootType::Other(from_larp(larp::GROUP_BASE).map_err(str::to_owned)?);
        host.user_data.push(UserData { index, slot: 0, root, dword: 0 });
    }
    for &(words, compare) in &f.samplers {
        let mut s = StaticSampler::from_words(words);
        if compare {
            s.filter |= 0x80;
            // 2026-12-19, `MUD_CMP_SAMPLER_FIX` (off unless set): the comparison reduction in place
            // of the sampler's own (larp-more-better v0.6.3 via VGLALALA/vodka-rdna bee70e6).
            if mudskipper_shader::emit::cmp_sampler_fix() {
                s.filter = mudskipper_shader::emit::compare_filter(s.filter);
            }
        }
        host.samplers.push(words);
        host.static_samplers.push(s);
    }
    host.user_data.sort_by_key(|u| u.index);
    Ok(host)
}

/// A root descriptor of ours at register `register` of space 1.
pub(crate) fn root_view(kind: D3D12_ROOT_PARAMETER_TYPE, register: u8, visibility: D3D12_SHADER_VISIBILITY) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: u32::from(register),
                RegisterSpace: ROOT_CBV_SPACE,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: visibility,
    }
}

/// The root views of ours a replaced stage binds, added to `params` (a
/// host pipeline's root parameters, `crate::pipeline::host`) as root
/// descriptors visible to the stage, and what its binds are to do.
pub(crate) fn root_parameters(
    applied: &Applied,
    visibility: D3D12_SHADER_VISIBILITY,
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
) -> StagePlan {
    let r = applied.replacement;
    let mut plan = StagePlan { replaced: true, heap_structures: r.heap, ..StagePlan::default() };
    for v in &r.views {
        plan.structure_user[usize::from(v.k)] = Some((v.slot, v.dword));
    }
    let mut add = |kind, register| {
        params.push(root_view(kind, register, visibility));
        params.len() as u32 - 1
    };
    for k in 0..RTAS_VIEWS {
        if r.bindings.iter().any(|b| b.structure && b.space == ROOT_CBV_SPACE && b.lower <= u32::from(SLOT_RTAS + k) && u32::from(SLOT_RTAS + k) <= b.upper) {
            plan.structures.push((k, add(D3D12_ROOT_PARAMETER_TYPE_SRV, SLOT_RTAS + k)));
        }
    }
    if binds(r, 4, SLOT_LISTS) {
        plan.lists = Some(add(D3D12_ROOT_PARAMETER_TYPE_SRV, SLOT_LISTS));
    }
    if binds(r, 4, SLOT_SHIFTS) {
        plan.shifts = Some(add(D3D12_ROOT_PARAMETER_TYPE_SRV, SLOT_SHIFTS));
    }
    for k in 0..RTAS_VIEWS {
        if binds(r, 7, SLOT_INSTANCES + k) {
            plan.instances.push((k, add(D3D12_ROOT_PARAMETER_TYPE_UAV, SLOT_INSTANCES + k)));
        }
    }
    if binds(r, 7, SLOT_RT_COUNTS) {
        plan.counts = Some(add(D3D12_ROOT_PARAMETER_TYPE_UAV, SLOT_RT_COUNTS));
    }
    if binds(r, 7, SLOT_POOL) {
        plan.pool = Some(add(D3D12_ROOT_PARAMETER_TYPE_UAV, SLOT_POOL));
    }
    plan
}

/// For a stage whose program is not replaced, while host ray tracing is on:
/// whether its console code has a node test (`image_bvh_intersect_ray`),
/// which walks structures nothing builds then.
pub(crate) fn walking(shader: &crate::pipeline::Shader) -> Option<StagePlan> {
    if !on() {
        return None;
    }
    let walks = shader.programs()?.iter().any(|p| {
        mudskipper_shader::gfx10::decode(&p.code)
            .is_ok_and(|code| code.iter().any(|i| i.name().is_some_and(|n| n.contains("_bvh") && n.contains("intersect_ray"))))
    });
    // A program of a part host ray tracing leaves alone (`MUD_RT_PARTS`)
    // walks with its translation, as with ray tracing off: the title's
    // structure memory is our host buffers, of which title memory has no
    // copy, so the walk reads a root of zeros and every ray misses.
    if walks && !super::parts::traces_program(shader.container()) {
        super::parts::said(&shader.hash, shader.container(), "walks with its translation");
        return None;
    }
    walks.then(|| StagePlan { walks_unreplaced: true, ..StagePlan::default() })
}

/// What has become of the replaced programs since the start.
#[derive(Default)]
struct Census {
    /// Programs (hash, stage) that have a host pipeline, and of those the
    /// ones with structure views.
    made: BTreeSet<(String, &'static str)>,
    views: BTreeSet<(String, &'static str)>,
    /// Programs refused, with the last why.
    refused: BTreeMap<(String, &'static str), String>,
    /// The census line was said.
    said: bool,
}

static CENSUS: Mutex<Census> =
    Mutex::new(Census { made: BTreeSet::new(), views: BTreeSet::new(), refused: BTreeMap::new(), said: false });

/// Replacement `r` is refused for `why`: said once per program.
fn refused(r: &Replacement, why: &str) {
    let key = (r.hash.clone(), r.stage);
    let mut c = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    if c.refused.insert(key, why.to_owned()).is_none() {
        tracing::warn!(hash = %r.hash, stage = r.stage, file = %r.path.display(), "host ray tracing: replacement refused: {why}");
    }
    say(&mut c);
}

/// Whether the replacement of program `hash` of `stage` has been refused
/// (by its contract or by the host, [`note`]), for the lifting
/// (`super::lift`).
pub(crate) fn was_refused(hash: &str, stage: &'static str) -> bool {
    let c = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    c.refused.contains_key(&(hash.to_owned(), stage))
}

/// `MUD_RT_LIFT=force` (`super::lift`): the replacement of program `hash` of
/// `stage`, if there is one in use, counted as refused, so the census tells
/// the program runs lifted.
pub(crate) fn forced_out(hash: &str, stage: &'static str) {
    if let Some(r) = find(hash, stage) {
        refused(r, "MUD_RT_LIFT=force: its lifted translation runs in its place");
    }
}

/// A host pipeline of `stages` was made (`Ok`) or refused: counted for
/// each replaced stage.
pub(crate) fn note(stages: &[crate::pipeline::host::Stage], made: Result<(), String>) {
    let replaced: Vec<&Replacement> =
        stages.iter().filter_map(|s| s.translated().rt.as_ref().map(|a| a.replacement)).collect();
    if replaced.is_empty() {
        return;
    }
    match made {
        Ok(()) => {
            let mut c = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
            for r in replaced {
                let key = (r.hash.clone(), r.stage);
                if !r.views.is_empty() {
                    c.views.insert(key.clone());
                }
                c.made.insert(key);
            }
            say(&mut c);
        }
        Err(why) => {
            for r in replaced {
                refused(r, &why);
            }
        }
    }
}

/// Says the census line once every replacement of the set in use has been
/// made or refused.
fn say(c: &mut Census) {
    let Some(set) = replace::census() else { return };
    let seen = c.made.len() + c.refused.keys().filter(|k| !c.made.contains(*k)).count();
    if !c.said && seen >= set.shaders {
        c.said = true;
        tracing::info!("{}", text(c));
    }
}

/// The census line of `c`.
fn text(c: &Census) -> String {
    let refused: Vec<String> = c
        .refused
        .iter()
        .filter(|(k, _)| !c.made.contains(*k))
        .map(|((hash, stage), why)| format!("{hash}.{stage}: {why}"))
        .collect();
    let mut line = format!(
        "host ray tracing: replaced programs made {} ({} with structure views), refused {}, title views kept out \
         of null heap slots {}",
        c.made.len(),
        c.views.len(),
        refused.len(),
        super::slots::refused_count()
    );
    if !refused.is_empty() {
        line.push_str(&format!(" (why: {})", refused.join("; ")));
    }
    line
}

/// The census line: replaced programs with a host pipeline (and of them
/// those with structure views), refused and why.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn census_text() -> String {
    text(&CENSUS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The dwords a root signature of `params` takes of D3D12's 64: a root
/// constant one each, a root descriptor two, a table one (static samplers
/// none).
pub(crate) fn root_dwords(params: &[D3D12_ROOT_PARAMETER1]) -> u32 {
    params
        .iter()
        .map(|p| match p.ParameterType {
            // SAFETY: the member its type says.
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => unsafe { p.Anonymous.Constants.Num32BitValues },
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => 1,
            _ => 2,
        })
        .sum()
}

/// D3D12's limit of a root signature, in dwords.
pub(crate) const ROOT_DWORDS: u32 = 64;

/// Whether a root signature of `params` with a replaced stage fits D3D12's
/// 64 dwords; why not (the pipeline is refused, counted, before the device
/// is asked).
pub(crate) fn root_fits(params: &[D3D12_ROOT_PARAMETER1]) -> Result<(), String> {
    let dwords = root_dwords(params);
    if dwords > ROOT_DWORDS {
        return Err(format!("its root signature takes {dwords} dwords, over D3D12's {ROOT_DWORDS}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
