//! 2026-12-17. Table constant views bound as root constant buffer views ("promoted
//! bindings"), a child module of the emitter so it shares its state.
//!
//! Ported from vodka (skuza-oss/vodka, GPL-3.0-or-later) 0.7.2, commit 60e4ffd, with the
//! fixes of 0.7.3 that belong to it; the direct root bindings there are after @frizzynero's
//! Whiskey v0.1.1 (nerofrizzy/Whiskey). vodka's first tier only so far: constant views
//! (`LARP_PROMOTE_CBVS`), its legacy planner (`plan_promoted_cbvs`, `cbv_candidates`), its
//! root budget guard (`LARP_ROOT_BUDGET_GUARD`, `ABI_SHRINK`). Here it is off unless
//! `CMAC_PROMOTE_BINDINGS` is set (vodka: on unless `0`), and nothing of it is in a
//! translation's key until then (`crate::LATER_SWITCHES`).
//!
//! What it changes. A program reads a constant view of a descriptor table with scalar loads
//! from the address in the view's descriptor. Unpromoted, the translation reads the stage's
//! list of the table (`t252`, [`super::super::shader::SLOT_TABLES`]) for the word that says
//! where the view's bytes lie, then the bytes with raw buffer loads through a view of the
//! heap ([`Lower::table_constants`]): two dependent memory reads through shader resource
//! views for every constant. Promoted, the view at a place the code fixes is a root constant
//! buffer view of the host's root signature, `b<128 + n>` in
//! [`super::super::shader::ROOT_CBV_SPACE`], and its reads are `cbufferLoadLegacy`: the
//! driver's constant path, with no list word in front. The host binds the bytes of the
//! table's view there at each bind (`cmac-gpu`'s `draw/promoted.rs`).
//!
//! A place is promoted only when every use of the descriptor loaded there is a read of
//! constants (a scalar buffer load, or an untyped vector load of a view the layout names a
//! constant buffer), from a load at a fixed place of a table, outside the waterfall loops,
//! and no read at an offset fixed in the code ends past the 64 KiB a constant buffer view
//! declares (ours: vodka does not look). The most read places go first, as many as the
//! stage's share of the root signature's 64 DWORDs leaves room for at 2 DWORDs each.
//!
//! 2026-12-18. vodka's third tier, its table views (`LARP_PROMOTE_TABLE_SRVS`,
//! `plan_promoted_table_srvs`), for textures and typed buffers: `CMAC_PROMOTE_TABLE_SRVS`,
//! off unless set, and nothing without `CMAC_PROMOTE_BINDINGS`. A texture loaded at a fixed
//! place of a table is read through the word the stage's list has for it and a handle made
//! from the view heap at that index, in every block that uses it. Read by register it is
//! `t<n>` in [`PROMOTED_TABLE_SPACE`], a root descriptor table of one view the host points at
//! the view's slot at each bind: one handle in the entry block, no list word, no index into
//! the heap ([`Lower::plan_promoted_tables`], [`Lower::promoted_table_handle`]). The list
//! keeps the entry, so a use the register does not serve reads the view as it did.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::{
    Attr, Bin, Fields, HwStage, Inst, Lower, Lowered, NULL, Operand, Parts, Reg, ResourceType,
    RootType, ShaderError, Source, V,
};

/// The register of the first promoted constant view: `b128` in
/// [`super::super::shader::ROOT_CBV_SPACE`], past every root parameter of the title's (its
/// own root views are `b<root parameter>` there). (vodka's `PROMOTED_CBV_BASE`.)
pub const PROMOTED_CBV_BASE: u8 = 128;

/// 2026-12-18. The register space of the views promoted to root descriptor tables of one
/// view each (`Promoted::table_srvs`, `table_uavs`; vodka's `PROMOTED_TABLE_SRV_SPACE`):
/// `t<n>` and `u<n>` from 0, apart from the user data's and samplers' space 0 and the root
/// views' space 1.
pub const PROMOTED_TABLE_SPACE: u32 = 2;

/// 2026-12-18. The DXIL shape of a raw buffer view (`Promoted::table_srvs`' last field): the
/// promoted views of this shape have their raw view's shift in the stage's
/// [`USER_PROMOTED_SHIFTS`] dword.
pub const PROMOTED_SHAPE_RAW: u8 = 11;

/// 2026-12-18. In the shape of a view of `Promoted::table_srvs`: the view is one of the stage's
/// bundle, the views that share one root descriptor table (`CMAC_PROMOTE_BUNDLE`,
/// [`Lower::plan_promoted_tables`]): a DWORD of the root signature for all of them, their
/// registers in a row from the lowest such to the highest (a register between them that the
/// code came not to read is the null view's). No shape has the bit.
pub const PROMOTED_BUNDLED: u8 = 0x40;

/// 2026-12-18. The most views of a stage's bundle (vodka 0.7.7's `MOST_BUNDLED`).
pub const BUNDLE_MOST: usize = 48;

/// 2026-12-18. The DWORDs of the root signature the views a stage reads by register take: one
/// a view with a table of its own, and one for the bundle whatever it holds.
pub fn table_view_dwords(promoted: &super::super::Promoted) -> u32 {
    let views = || promoted.table_srvs.iter().chain(&promoted.table_uavs);
    let own = views().filter(|v| v.3 & PROMOTED_BUNDLED == 0).count() as u32;
    own + u32::from(views().any(|v| v.3 & PROMOTED_BUNDLED != 0))
}

/// 2026-12-18. The kind of the user-data dword that holds the shifts of a stage's promoted
/// raw buffer views (vodka's `USER_PROMOTED_SRV_SHIFTS`): two bits each, the view's shift in
/// bytes over 4 (a raw view begins on 16 bytes; 0, 4, 8 or 12 bytes before the bytes the
/// title's view names), view k of the raw ones in the order of `Promoted::table_srvs` then
/// `Promoted::table_uavs` at bits 2k and 2k + 1. At most 16 raw views a stage.
pub const USER_PROMOTED_SHIFTS: u32 = 0x10c;

/// 2026-12-18. The kind of the user-data dwords that hold, for a stage's promoted constant
/// views, how far each view's bytes begin past the 256 bytes its root view is bound at, in
/// rows of 16 bytes (`CMAC_PROMOTE_CBV_ROWS`): four bits a view, those of `b<128 + n>` at bits
/// `4 * (n % 8)` on of the dword `n / 8` of this kind. A translation made with the switch
/// adds the rows to the row of every load from the view, so the host may bind bytes that lie
/// in a buffer on the card off 256 bytes where they lie, at the 256 bytes below them (a root
/// constant buffer view begins on 256 bytes); the host sets 0 where it binds the bytes at
/// their first. Ours: vodka copies such bytes into scratch memory, as the port first did.
pub const USER_PROMOTED_ROWS: u32 = 0x10d;

/// The DWORDs of a D3D12 root signature.
pub const ROOT_SIGNATURE_DWORDS: u32 = 64;

thread_local! {
    /// This thread's translations promote (or do not) whatever the switch says: the tests,
    /// and the unpromoted form of a program ([`with_promotion`]).
    static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    /// This thread's translations add the promoted constant views' rows (or do not) whatever
    /// the switch says: the tests ([`with_rows`]).
    static FORCED_ROWS: Cell<Option<bool>> = const { Cell::new(None) };
    /// This thread's translations read textures and typed buffers of tables by register (or
    /// do not) whatever the switch says: the tests ([`with_table_views`]).
    static FORCED_TABLES: Cell<Option<bool>> = const { Cell::new(None) };
    /// The DWORDs a stage that came out past its cap gives back when it is lowered again
    /// (vodka's `ABI_SHRINK`).
    static SHRINK: Cell<u32> = const { Cell::new(0) };
    /// [`guarded`] is running on this thread: its own calls of the emitter are not guarded
    /// again.
    static GUARDED: Cell<bool> = const { Cell::new(false) };
    /// 2026-12-18. This thread's translations take the room a first lowering measured (or do
    /// not) whatever `CMAC_PROMOTE_ROOM` says: the tests ([`with_room`]).
    static FORCED_ROOM: Cell<Option<bool>> = const { Cell::new(None) };
    /// 2026-12-18. What a first lowering of the stage measured ([`guarded`], [`Measured`]): the
    /// planners count from it, not from their estimate.
    static MEASURED: Cell<Option<Measured>> = const { Cell::new(None) };
    /// 2026-12-18. A planner of this lowering left a candidate out for want of room.
    static CUT: Cell<bool> = const { Cell::new(false) };
    /// 2026-12-18. This thread's translations bundle the views that find no table of their own
    /// (or do not) whatever `CMAC_PROMOTE_BUNDLE` says: the tests ([`with_bundle`]).
    static FORCED_BUNDLE: Cell<Option<bool>> = const { Cell::new(None) };
    /// 2026-12-18. `Some(on)`: this thread's translations bind raw views of tables as root
    /// views (or do not) whatever `CMAC_PROMOTE_ROOT_SRVS` says: the tests ([`with_root_srvs`]).
    static FORCED_SRVS: Cell<Option<bool>> = const { Cell::new(None) };
}

/// 2026-12-18. The first register, `t<n>` in [`super::super::shader::ROOT_CBV_SPACE`], of the
/// buffer views of tables bound as raw root views (`CMAC_PROMOTE_ROOT_SRVS`); the title's own
/// root views have their root parameters' numbers there and the host's the registers from 248.
pub const PROMOTED_SRV_BASE: u8 = 160;
/// The most such views a stage has: each has two bits of the [`USER_PROMOTED_SHIFTS`] dword.
pub const PROMOTED_SRVS_MOST: usize = 16;

/// 2026-12-18. `CMAC_PROMOTE_ROOT_SRVS` (off unless set, and not `0`, `off`, `false` or `no`;
/// nothing without `CMAC_PROMOTE_BINDINGS`): a buffer view at a fixed place of a table that
/// the code reads only with scalar loads at offsets fixed in the code is bound as a raw root
/// view at the host address of its bytes, `t<PROMOTED_SRV_BASE + n>`: two DWORDs of the root
/// signature, no view made, no read of the table's list and no index into the view heap. The
/// host binds it from the 16 bytes at or below its first byte and says the bytes between in
/// two bits of the [`USER_PROMOTED_SHIFTS`] dword, which the loads add, as for the title's
/// own raw root views.
///
/// A root view has no end: where the title's view is shorter than the last byte the code
/// reads at its fixed offsets, the host binds zeros in its place ([`Promoted::srvs`] carries
/// that last byte). That is why only reads at fixed offsets are taken: with those the host
/// can tell.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) as at v0.7.7, its promoted root shader
/// resource views (`LARP_PROMOTE_SRVS`, `promoted_srv_reg`, `USER_PROMOTED_SRV_SHIFTS`), after
/// @frizzynero's Whiskey v0.1.1; narrower here (vodka also takes reads at computed offsets).
pub fn promote_root_srvs_enabled() -> bool {
    FORCED_SRVS.get().unwrap_or_else(|| {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| crate::later_gate_on("CMAC_PROMOTE_ROOT_SRVS"))
    })
}

/// 2026-12-18. Runs `f` with this thread's translations binding raw views of tables as root
/// views (`on`) or not, whatever the switch says.
pub fn with_root_srvs<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED_SRVS, Some(on), f)
}

/// 2026-12-18. `CMAC_PROMOTE_BUNDLE` (off unless set, and not `0`, `off`, `false` or `no`;
/// nothing without `CMAC_PROMOTE_BINDINGS` and `CMAC_PROMOTE_TABLE_SRVS`): where a stage reads
/// more textures and typed buffers at fixed places of tables than it has DWORDs for at one
/// each, the most read keep a table of their own but for the last DWORD, and that one is a
/// table of all the others, [`BUNDLE_MOST`] at most, in registers in a row
/// ([`PROMOTED_BUNDLED`]). The host fills a run of view slots with copies of those views for
/// each set of them a list binds and points the table at it (`cmac-gpu`'s
/// `draw/promoted.rs`).
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) as at v0.7.7, its `LARP_BUNDLE_TABLE_SRVS`
/// in the mode it has by default (`Bundle::Overflow`: what fitted before keeps its own table
/// and its bind without a copy), after @frizzynero's Whiskey v0.1.1. Not its unified planner:
/// the constant views are planned first here, as before.
///
/// **A trial only: not to be offered to players, nor set in a build that ships, as it is.**
/// The host fills a run by copying descriptors out of the shader-visible view heap, which
/// D3D12 does not allow as the source of a copy (the debug layer's
/// `COPY_DESCRIPTORS_WRITE_ONLY_DESCRIPTOR`); a driver may fail on it. The switch may be
/// offered only once the host copies from a second heap that is not shader-visible, written
/// beside every staged, single and null slot, as vodka's `shadow` is
/// (`nvidia/cmac-port-notes.md`, "The condition for offering `CMAC_PROMOTE_BUNDLE`").
pub fn promote_bundle_enabled() -> bool {
    FORCED_BUNDLE.get().unwrap_or_else(|| {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| crate::later_gate_on("CMAC_PROMOTE_BUNDLE"))
    })
}

/// 2026-12-18. Runs `f` with this thread's translations bundling views (`on`) or not, whatever
/// the switch says.
pub fn with_bundle<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED_BUNDLE, Some(on), f)
}

/// 2026-12-18. What a lowering of a stage came out with ([`measure`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Measured {
    /// The DWORDs of its root parameters without its promoted bindings, each counted as the
    /// host declares it.
    fixed: u32,
    /// Whether its user data holds the rows of promoted constant views already.
    rows: bool,
}

/// 2026-12-18. `CMAC_PROMOTE_ROOM` (off unless set, and not `0`, `off`, `false` or `no`;
/// nothing without `CMAC_PROMOTE_BINDINGS` and the root budget guard): a stage whose planners
/// left a candidate out for want of room, by their estimate of what else the stage binds, is
/// lowered again with the room counted from what the first lowering came out with
/// ([`guarded`]). Ours. The estimate (vodka 0.7.2's) counts every root view of the pass's
/// layout, three DWORDs of the host's and a DWORD for the zero word; a stage that reads none
/// of its layout's root views, whose shifts are in its list's words and whose zero word is
/// one of its user data's has up to six DWORDs it was not given, and a mesh or vertex stage
/// with twenty DWORDs of user data was given none at all.
pub fn promote_room_enabled() -> bool {
    FORCED_ROOM.get().unwrap_or_else(|| {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| crate::later_gate_on("CMAC_PROMOTE_ROOM"))
    })
}

/// 2026-12-18. Runs `f` with this thread's translations taking the measured room (`on`) or
/// not, whatever the switch says.
pub fn with_room<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED_ROOM, Some(on), f)
}

/// 2026-12-18. For the tests: runs `f` with the planners' estimate of what a stage binds
/// beside its promoted bindings `by` DWORDs higher on this thread (what a first lowering
/// measured is not raised).
#[cfg(test)]
pub(crate) fn with_estimate_raised<R>(by: u32, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&SHRINK, by, f)
}

/// 2026-12-18. The DWORDs a stage's promoted bindings may take beside everything else it
/// binds, where the room is measured: its cap, less a margin of four for a compute stage
/// (the whole signature is its own; vodka 0.7.7's unified planner keeps the same four).
fn measured_cap(stage: HwStage) -> u32 {
    stage_root_cap(stage) - if stage == HwStage::Cs { 4 } else { 0 }
}

/// 2026-12-18. The DWORDs of the lowered stage's root parameters as the host declares them:
/// [`root_dwords_of`] and the DWORD it leaves out of the table lists' root view and of each
/// root unordered-access view, and a DWORD each view read by register.
fn declared_dwords(l: &Lowered) -> u32 {
    let user = l.user_data.iter().map(|u| u.index + 1).max().unwrap_or(0).next_multiple_of(4);
    let lists = u32::from(l.root_srvs.contains(&super::super::shader::SLOT_TABLES));
    let tables = table_view_dwords(&l.promoted);
    root_dwords_of(user, &l.root_cbvs, &l.root_srvs, &l.root_uavs) + lists + l.root_uavs.len() as u32 + tables
}

/// 2026-12-18. [`Measured`] of a lowered stage.
fn measure(l: &Lowered) -> Measured {
    let promoted = 2 * (l.promoted.cbvs.len() + l.promoted.srvs.len()) as u32 + table_view_dwords(&l.promoted);
    Measured {
        fixed: declared_dwords(l).saturating_sub(promoted),
        rows: promote_rows_enabled() && !l.promoted.cbvs.is_empty(),
    }
}

/// Whether translations on this thread promote bindings: `CMAC_PROMOTE_BINDINGS` (off
/// unless set, and not `0`, `off`, `false` or `no`), unless [`with_promotion`] says
/// otherwise for this thread.
pub fn promote_bindings_enabled() -> bool {
    FORCED.get().unwrap_or_else(promote_bindings_switch)
}

/// `CMAC_PROMOTE_BINDINGS` as the process was started with it.
pub fn promote_bindings_switch() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::later_gate_on("CMAC_PROMOTE_BINDINGS"))
}

/// Runs `f` with this thread's translations promoting bindings (`on`) or not, whatever the
/// switch says. With `false`: the unpromoted form of a program, which is the translation
/// the switch off gives (a program with a replacement written against that form, a
/// pipeline whose root signature has no room for the promoted one). (vodka's
/// `with_promote_cbvs_disabled`.)
pub fn with_promotion<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED, Some(on), f)
}

/// 2026-12-18. Whether translations on this thread add the rows of [`USER_PROMOTED_ROWS`] to
/// the loads from promoted constant views: `CMAC_PROMOTE_CBV_ROWS` (off unless set, and not
/// `0`, `off`, `false` or `no`; nothing without `CMAC_PROMOTE_BINDINGS`), unless
/// [`with_rows`] says otherwise for this thread.
pub fn promote_rows_enabled() -> bool {
    FORCED_ROWS.get().unwrap_or_else(|| {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| crate::later_gate_on("CMAC_PROMOTE_CBV_ROWS"))
    })
}

/// Runs `f` with this thread's translations adding the promoted constant views' rows (`on`)
/// or not, whatever the switch says.
pub fn with_rows<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED_ROWS, Some(on), f)
}

/// 2026-12-18. Runs `f` with this thread's translations reading the textures and typed
/// buffers of tables by register (`on`; every stage that may) or not, whatever
/// `CMAC_PROMOTE_TABLE_SRVS` says. Nothing without promotion ([`with_promotion`]).
pub fn with_table_views<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED_TABLES, Some(on), f)
}

/// `CMAC_ROOT_BUDGET_GUARD` (on unless `0`, `off`, `false` or `no`): a stage whose root
/// parameters come out past its cap with promoted bindings is lowered again with a smaller
/// budget, then with none ([`guarded`]). (vodka's `LARP_ROOT_BUDGET_GUARD`.)
pub fn root_budget_guard() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("CMAC_ROOT_BUDGET_GUARD") {
        Ok(value) => crate::later_value_on(Some(&value)),
        Err(_) => true,
    })
}

/// The DWORDs of the root signature a stage may take with promoted bindings: a compute
/// stage all of them, a pixel stage 36, a vertex or mesh stage 28 (together 64). (vodka's
/// `stage_root_cap`.)
pub fn stage_root_cap(stage: HwStage) -> u32 {
    match stage {
        HwStage::Cs => ROOT_SIGNATURE_DWORDS,
        HwStage::Ps => 36,
        _ => 28,
    }
}

/// The DWORDs of root parameters a stage with these bindings takes, as `cmac-gpu`'s
/// `pipeline/host.rs` lays them out: one a user-data dword, two a root view, one a table of
/// one view (the table lists, a root unordered-access view; ours of those are root views of
/// two, counted as one here, which is short by one each and what the host's own count at
/// the pipeline is for).
pub fn root_dwords_of(user_dwords: u32, root_cbvs: &[u8], root_srvs: &[u8], root_uavs: &[u8]) -> u32 {
    let srvs: u32 = root_srvs
        .iter()
        .map(|&slot| if slot == super::super::shader::SLOT_TABLES { 1 } else { 2 })
        .sum();
    user_dwords + root_cbvs.len() as u32 * 2 + srvs + root_uavs.len() as u32
}

/// The programs that keep their unpromoted form whatever is switched on. vodka 0.7.3 and
/// 0.7.6 (#2571; isolated by @PandaChanMan, PandaChanMan#1221): the two 16x16 sun-tile
/// compute programs, the depth processor and the sun-tile classifier, showed black sun
/// tiles with promoted bindings, on every vendor's cards.
pub const UNPROMOTED: [u64; 2] = [0x2f03_a2df_1050_3cef, 0x9991_e29f_eaa2_6e3e];

/// Which stages' constant views `CMAC_PROMOTE_CBVS` promotes.
enum Mode {
    Off,
    All,
    Cs,
    Ps,
    Hashes(Vec<u64>),
}

/// `CMAC_PROMOTE_CBVS`: unset, empty, `1` or `all` every stage; `0` or `off` none; `cs` or
/// `ps` that stage alone; else the programs whose hashes it lists (hexadecimal, by commas).
fn mode_of(raw: Option<&str>) -> Mode {
    let Some(raw) = raw else {
        return Mode::All;
    };
    let s = raw.trim();
    if s.is_empty() || s == "1" || s.eq_ignore_ascii_case("all") {
        Mode::All
    } else if s == "0" || s.eq_ignore_ascii_case("off") {
        Mode::Off
    } else if s.eq_ignore_ascii_case("cs") {
        Mode::Cs
    } else if s.eq_ignore_ascii_case("ps") {
        Mode::Ps
    } else {
        let hashes: Vec<u64> = s
            .split(',')
            .filter_map(|p| u64::from_str_radix(p.trim().trim_start_matches("0x"), 16).ok())
            .collect();
        if hashes.is_empty() { Mode::Off } else { Mode::Hashes(hashes) }
    }
}

fn mode() -> &'static Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    MODE.get_or_init(|| mode_of(std::env::var("CMAC_PROMOTE_CBVS").ok().as_deref()))
}

/// 2026-12-18. `CMAC_PROMOTE_TABLE_SRVS`, which stages' textures and typed buffers of tables
/// are read by register: none unless it is set (vodka's `LARP_PROMOTE_TABLE_SRVS` is on
/// unless `0`); `1` or `all` every stage, `cs` or `ps` that stage alone, else the programs
/// whose hashes it lists, as `CMAC_PROMOTE_CBVS`.
fn table_mode() -> &'static Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    MODE.get_or_init(|| match std::env::var("CMAC_PROMOTE_TABLE_SRVS") {
        Ok(raw) if crate::later_value_on(Some(&raw)) => mode_of(Some(&raw)),
        _ => Mode::Off,
    })
}

/// Whether `mode` takes the program `hash` of `stage`.
fn mode_takes(mode: &Mode, stage: HwStage, hash: u64) -> bool {
    let may = matches!(stage, HwStage::Cs | HwStage::Ps | HwStage::Vs | HwStage::Ms);
    match mode {
        Mode::Off => false,
        Mode::All => may,
        Mode::Cs => stage == HwStage::Cs,
        Mode::Ps => stage == HwStage::Ps,
        Mode::Hashes(hashes) => may && hashes.contains(&hash),
    }
}

/// By how many DWORDs the root parameters of the lowered stage `l` pass the cap of `stage`,
/// where it has promoted bindings to give up. (vodka's `root_overshoot`.)
fn overshoot(stage: HwStage, l: &Lowered) -> Option<u32> {
    if l.promoted.is_empty() {
        return None;
    }
    let user = l.user_data.iter().map(|u| u.index + 1).max().unwrap_or(0).next_multiple_of(4);
    // (2026-12-18: and a DWORD each view read by register, a table of one view; and one for
    // the bundle.)
    let tables = table_view_dwords(&l.promoted);
    (root_dwords_of(user, &l.root_cbvs, &l.root_srvs, &l.root_uavs) + tables)
        .checked_sub(stage_root_cap(stage))
        .filter(|&over| over > 0)
}

/// [`super::lower`] under the root budget guard, where bindings are promoted: a stage that
/// came out past its cap is lowered again with that much less room for promoted views, and
/// if it is still past it, without any. `None` where there is nothing to guard (promotion
/// off, the guard off, or a call of the guard's own).
pub(super) fn guarded(parts: &Parts) -> Option<Result<Lowered, ShaderError>> {
    // cmac-key:sibling-begin
    // cmac-dk2-begin
    // 2026-12-27 (the next plan's dk-2, `emit/amd_speed/root_views.rs`): before X6, which it extends.
    if let Some(done) = dk2_guarded(parts) {
        return Some(done);
    }
    // cmac-dk2-end
    // 2026-12-25 (cut plan X6, `CMAC_AMD_PROMOTE_CBVS`, an AMD host by program).
    if let Some(done) = amd_guarded(parts) {
        return Some(done);
    }
    // cmac-key:sibling-end
    if GUARDED.get() || !promote_bindings_enabled() || !root_budget_guard() {
        return None;
    }
    Some(crate::scope::with_cell(&GUARDED, true, || {
        let stage = parts.native.stage;
        CUT.set(false);
        let first = super::lower(parts)?;
        let Some(over) = overshoot(stage, &first) else {
            // 2026-12-18. `CMAC_PROMOTE_ROOM`: a candidate was left out and the stage came
            // out with room: once more, the planners counting from what it came out with.
            // The first form stands unless the second holds more and is within the cap as
            // the host declares it.
            if promote_room_enabled() && CUT.get() {
                let measured = measure(&first);
                if measured.fixed < measured_cap(stage) {
                    let held = |l: &Lowered| l.promoted.cbvs.len() + l.promoted.table_srvs.len() + l.promoted.srvs.len();
                    match crate::scope::with_cell(&MEASURED, Some(measured), || super::lower(parts)) {
                        Ok(second) if held(&second) > held(&first) && declared_dwords(&second) <= measured_cap(stage) => {
                            return Ok(second);
                        }
                        Ok(_) => {}
                        Err(_) => {
                            super::take_needs();
                        }
                    }
                }
            }
            return Ok(first);
        };
        let shrunk = SHRINK.get() + over + 2;
        // (An attempt that stops leaves its notes for the caller's next form; the one that
        // stood before it is given, so they are taken away.)
        let second = match crate::scope::with_cell(&SHRINK, shrunk, || super::lower(parts)) {
            Ok(second) => second,
            Err(_) => {
                super::take_needs();
                return Ok(first);
            }
        };
        if overshoot(stage, &second).is_none() {
            return Ok(second);
        }
        match with_promotion(false, || super::lower(parts)) {
            Ok(third) => Ok(third),
            Err(_) => {
                super::take_needs();
                Ok(second)
            }
        }
    }))
}

/// [`super::super::Promoted`] of a lowered stage: the places planned whose root view the
/// code came to read (a place read only in code that was not lowered has none), by register;
/// and (2026-12-18) the places in `tables` whose register is among `table_views`, those the
/// code came to read by register.
// (A &Vec: the caller's vector has no type yet where it is passed.)
#[allow(clippy::ptr_arg)]
pub(super) fn lowered(
    planned: &BTreeMap<(u8, u32), u8>,
    root_cbvs: &Vec<u8>,
    tables: &BTreeMap<(u8, u32), (u8, u8)>,
    table_views: &[u8],
    // (2026-12-18: and the places whose raw root view the code came to read, among the
    // stage's root shader resource views.)
    raw: &BTreeMap<(u8, u32), (u8, u32)>,
    root_srvs: &Vec<u8>,
) -> super::super::Promoted {
    let mut srvs: Vec<(u8, u8, u32, u32)> = raw
        .iter()
        .filter(|&(_, (reg, _))| root_srvs.contains(reg))
        .map(|(&(slot, entry), &(reg, end))| (reg, slot, entry, end))
        .collect();
    srvs.sort_unstable();
    let mut table_srvs: Vec<(u8, u8, u32, u8)> = tables
        .iter()
        .filter(|&(_, (reg, _))| table_views.contains(reg))
        .map(|(&(slot, entry), &(reg, shape))| (reg, slot, entry, shape))
        .collect();
    table_srvs.sort_unstable();
    let mut cbvs: Vec<(u8, u8, u32)> = planned
        .iter()
        .filter(|&(_, reg)| root_cbvs.contains(reg))
        .map(|(&(slot, entry), &reg)| (reg, slot, entry))
        .collect();
    cbvs.sort_unstable();
    super::super::Promoted { cbvs, table_srvs, srvs, ..Default::default() }
}

impl<'a> Lower<'a> {
    /// Whether this stage's constant views are promoted at all.
    fn cbv_promotion_on(&self) -> bool {
        // cmac-key:sibling-begin
        // cmac-dk2-begin
        // 2026-12-27 (dk-2): a program it takes, inside its own guard.
        if dk2_on() {
            return true;
        }
        // cmac-dk2-end
        // 2026-12-25 (X6): a program `CMAC_AMD_PROMOTE_CBVS` takes, inside its own guard.
        if AMD_PLAN.get().is_some() && amd_takes(self.x.native.stage, super::super::by_hash::current_hash()) {
            return true;
        }
        // cmac-key:sibling-end
        if !promote_bindings_enabled() {
            return false;
        }
        let stage = self.x.native.stage;
        let hash = super::super::by_hash::current_hash();
        // The two sun-tile programs (vodka 0.7.3), and the three whose replacements pack
        // their bindings into spare user-data words and whose table walks stay as they are
        // on every lowering ([`super::gi_owns_spare_words`]).
        if UNPROMOTED.contains(&hash) || super::gi_owns_spare_words(stage, hash) {
            return false;
        }
        mode_takes(mode(), stage, hash)
    }

    /// 2026-12-18. Whether this stage's textures and typed buffers of tables are read by
    /// register at all (`CMAC_PROMOTE_TABLE_SRVS`, [`with_table_views`]): never without
    /// promotion, nor in the programs that keep their unpromoted form.
    fn table_promotion_on(&self) -> bool {
        if !promote_bindings_enabled() {
            return false;
        }
        let stage = self.x.native.stage;
        let hash = super::super::by_hash::current_hash();
        if UNPROMOTED.contains(&hash) || super::gi_owns_spare_words(stage, hash) {
            return false;
        }
        match FORCED_TABLES.get() {
            Some(on) => on && mode_takes(&Mode::All, stage, hash),
            None => mode_takes(table_mode(), stage, hash),
        }
    }

    /// The DWORDs of the root signature the stage takes before any promoted binding, as the
    /// planners estimate them ([`guarded`] checks what came out): its user data, its root
    /// views, the host's own root views, a graphics stage's zero word, and what a stage that
    /// passed its cap gives back. (vodka's `abi_fixed_dwords`.)
    fn fixed_dwords(&self) -> u32 {
        let stage = self.x.native.stage;
        let layout = &self.x.native.layout;
        let user = layout
            .iter()
            .map(|e| u32::from(e.user_data) + e.sgprs)
            .max()
            .unwrap_or(0)
            .min(24)
            .next_multiple_of(4)
            + self.user_first();
        let root_views = layout.iter().filter(|e| e.root == RootType::Descriptor).count() as u32 * 2;
        // The table lists (one), the raw views' shifts (two), and the strides by heap slot
        // of a program that picks from the view heap (two).
        let ours = if layout.iter().any(|e| e.root == RootType::ResourceHeap) { 5 } else { 3 };
        user + root_views + ours + u32::from(stage != HwStage::Cs) + SHRINK.get()
    }

    /// The table places (root parameter, entry) whose constant view is promoted, and the
    /// register of each: the most read first, as many as the stage's share of the root
    /// signature leaves room for by an estimate of what else it binds ([`guarded`] checks
    /// what came out). (vodka's `plan_promoted_cbvs`.)
    pub(super) fn plan_promoted_cbvs(&self) -> BTreeMap<(u8, u32), u8> {
        if !self.cbv_promotion_on() {
            return BTreeMap::new();
        }
        // cmac-key:sibling-begin
        // cmac-dk2-begin
        // 2026-12-27 (dk-2): its joint planner's constant views.
        if let Some(taken) = self.dk2_plan(Dk2Kind::Cbv) {
            return taken.iter().enumerate().map(|(n, c)| (c.place, PROMOTED_CBV_BASE + n as u8)).collect();
        }
        // cmac-dk2-end
        // 2026-12-25 (X6): its own planner, under the AMD root cap.
        if let Some(plan) = AMD_PLAN.get() {
            return self.plan_amd_cbvs(plan);
        }
        // cmac-key:sibling-end
        let stage = self.x.native.stage;
        let base = self.fixed_dwords();
        let (limit, most) = match stage {
            HwStage::Cs => (14, 14.min(60u32.saturating_sub(base) / 2)),
            HwStage::Ps => (8, 8.min(36u32.saturating_sub(base) / 2)),
            HwStage::Vs | HwStage::Ms => (3, 3.min(28u32.saturating_sub(base) / 2)),
            _ => (0, 0),
        };
        // (2026-12-18: from a measured stage, the room it has, less the row of user data the
        // views' rows may take where it holds none yet.)
        let most = match MEASURED.get() {
            Some(m) if limit != 0 => {
                let rows = if promote_rows_enabled() && !m.rows { 4 } else { 0 };
                limit.min(measured_cap(stage).saturating_sub(m.fixed + rows) / 2)
            }
            _ => most,
        } as usize;
        let mut ranked = self.cbv_candidates();
        if ranked.len() > most && most < limit as usize {
            CUT.set(true);
        }
        if most == 0 {
            return BTreeMap::new();
        }
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(most);
        ranked
            .into_iter()
            .enumerate()
            .map(|(n, (place, _))| (place, PROMOTED_CBV_BASE + n as u8))
            .collect()
    }

    /// 2026-12-18. The table places whose texture or typed buffer the code reads by register,
    /// `t<n>` in [`PROMOTED_TABLE_SPACE`], a root descriptor table of one view of the host's
    /// (a DWORD of the root signature each), with the register and the DXIL shape: the most
    /// read first, as many as the stage's share of the root signature leaves after its
    /// promoted constant views. Read so, a view costs no read of the table's list and no
    /// index into the view heap: the driver knows the view at the bind.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 0.7.2, its `plan_promoted_table_srvs`
    /// and the shares it gives (20, 12 and 6 views of 58, 34 and 24 DWORDs), after
    /// @frizzynero's Whiskey v0.1.1. Not its raw buffers: a raw view of a table here may be
    /// bytes the list names by their place in the heap's view, with no view of their own.
    pub(super) fn plan_promoted_tables(&self) -> BTreeMap<(u8, u32), (u8, u8)> {
        // cmac-key:sibling-begin
        // cmac-dk2-begin
        // 2026-12-27 (dk-2): its joint planner's views read by register.
        if let Some(taken) = self.dk2_plan(Dk2Kind::Table) {
            return taken.iter().enumerate().map(|(n, c)| (c.place, (n as u8, c.extra as u8))).collect();
        }
        // cmac-dk2-end
        // cmac-key:sibling-end
        if !self.table_promotion_on() {
            return BTreeMap::new();
        }
        // (The rows of the promoted constant views may take another row of user data.)
        let rows = if promote_rows_enabled() && !self.promoted_cbvs.is_empty() { 4 } else { 0 };
        // (2026-12-18: and the raw root views, with the row their shifts may take.)
        let rows = rows + self.promoted_srv_dwords();
        let base = self.fixed_dwords() + 2 * self.promoted_cbvs.len() as u32 + rows;
        let stage = self.x.native.stage;
        let (limit, most) = match stage {
            HwStage::Cs => (20, 20.min(58u32.saturating_sub(base))),
            HwStage::Ps => (12, 12.min(34u32.saturating_sub(base))),
            HwStage::Vs | HwStage::Ms => (6, 6.min(24u32.saturating_sub(base))),
            _ => (0, 0),
        };
        // (2026-12-18: from a measured stage, the room it has after its constant views.)
        let most = match MEASURED.get() {
            Some(m) if limit != 0 => {
                let rows = if m.rows { self.promoted_srv_dwords() } else { rows };
                let taken = m.fixed + 2 * self.promoted_cbvs.len() as u32 + rows;
                limit.min(measured_cap(stage).saturating_sub(taken))
            }
            _ => most,
        } as usize;
        let mut ranked = self.table_view_candidates();
        ranked.retain(|(place, _)| !self.promoted_cbvs.contains_key(place));
        // (2026-12-18, `CMAC_PROMOTE_BUNDLE`: more views than DWORDs, and a DWORD at least:
        // the last DWORD is the bundle's, of every view from there on.)
        let bundle = promote_bundle_enabled() && most != 0 && ranked.len() > most;
        let keep = if bundle { most - 1 + BUNDLE_MOST } else { most };
        if ranked.len() > keep && (bundle || most < limit as usize) {
            CUT.set(true);
        }
        if most == 0 {
            return BTreeMap::new();
        }
        ranked.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(keep);
        let bundled_from = if bundle { most - 1 } else { usize::MAX };
        ranked
            .into_iter()
            .enumerate()
            .map(|(n, (place, (_, shape)))| (place, (n as u8, if n >= bundled_from { shape | PROMOTED_BUNDLED } else { shape })))
            .collect()
    }

    /// 2026-12-18. The DWORDs the stage's planned raw root views take: two each, and a row
    /// of user data their shifts' dword may open.
    fn promoted_srv_dwords(&self) -> u32 {
        match self.promoted_srvs.len() as u32 {
            0 => 0,
            n => 2 * n + 4,
        }
    }

    /// 2026-12-18. The table places whose buffer view is bound as a raw root view
    /// ([`promote_root_srvs_enabled`]), with the register of each and the end of the code's
    /// reads of it: the most read first, as many as the stage's share of the root signature
    /// has room for after its promoted constant views and after a DWORD for each view that
    /// can be read by register (up to that planner's most): a raw root view takes two DWORDs
    /// and never the one a table view would have had, with the bundle or without.
    pub(super) fn plan_promoted_srvs(&self) -> BTreeMap<(u8, u32), (u8, u32)> {
        // cmac-key:sibling-begin
        // cmac-dk2-begin
        // 2026-12-27 (dk-2): its joint planner's raw root views.
        if let Some(taken) = self.dk2_plan(Dk2Kind::Raw) {
            return taken.iter().enumerate().map(|(n, c)| (c.place, (PROMOTED_SRV_BASE + n as u8, c.extra))).collect();
        }
        // cmac-dk2-end
        // cmac-key:sibling-end
        if !promote_root_srvs_enabled() || !self.cbv_promotion_on() {
            return BTreeMap::new();
        }
        // cmac-key:sibling-begin
        // 2026-12-25 (X6): constant views only.
        if AMD_PLAN.get().is_some() {
            return BTreeMap::new();
        }
        // cmac-key:sibling-end

        let stage = self.x.native.stage;
        let rows = if promote_rows_enabled() && !self.promoted_cbvs.is_empty() { 4 } else { 0 };
        let taken = 2 * self.promoted_cbvs.len() as u32 + rows + 4;
        // The most of them, the DWORDs the stage's promoted bindings may reach, and the
        // most views read by register ([`Self::plan_promoted_tables`]).
        let (limit, cap, tables): (u32, u32, u32) = match stage {
            HwStage::Cs => (6, 58, 20),
            HwStage::Ps => (5, 34, 12),
            HwStage::Vs | HwStage::Ms => (2, 24, 6),
            _ => (0, 0, 0),
        };
        // The DWORDs the views read by register want, one each.
        let left = if self.table_promotion_on() {
            let wanted = self.table_view_candidates().iter().filter(|(place, _)| !self.promoted_cbvs.contains_key(place)).count();
            tables.min(wanted as u32)
        } else {
            0
        };
        let room = match MEASURED.get() {
            Some(m) => measured_cap(stage).saturating_sub(m.fixed + taken),
            None => cap.saturating_sub(self.fixed_dwords() + taken),
        };
        let most = limit.min(room.saturating_sub(left) / 2).min(PROMOTED_SRVS_MOST as u32) as usize;
        let mut ranked = self.srv_candidates();
        ranked.retain(|(place, _)| !self.promoted_cbvs.contains_key(place));
        if ranked.len() > most && most < limit as usize {
            CUT.set(true);
        }
        ranked.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(most);
        ranked
            .into_iter()
            .enumerate()
            .map(|(n, (place, (_, end)))| (place, (PROMOTED_SRV_BASE + n as u8, end)))
            .collect()
    }

    /// 2026-12-18. The table places every use of which is a scalar load, at an offset fixed
    /// in the code, of a buffer the stage's layout names a shader resource view, loaded at a
    /// fixed place of a table outside the waterfall loops: with the number of those loads and
    /// the end of the furthest, in place order. (vodka's raw candidates of
    /// `table_srv_candidates`, without the reads at computed offsets and the vector loads.)
    fn srv_candidates(&self) -> Vec<((u8, u32), (u64, u32))> {
        let mut found: BTreeMap<(u8, u32), (u64, u32)> = BTreeMap::new();
        let mut banned: HashSet<(u8, u32)> = HashSet::new();
        for (b, block) in self.x.p.blocks.iter().enumerate() {
            for (i, inst) in block.insts.iter().enumerate() {
                let Some(&src) = self.descriptors.get(&((b, i), false)) else {
                    continue;
                };
                let end = match &inst.fields {
                    Fields::Smem { offset, soffset: Operand::Scalar { code: NULL, .. }, .. } => {
                        inst.name().strip_prefix("s_buffer_load_dword").and_then(|rest| {
                            let count = match rest {
                                "" => 1u64,
                                _ => rest.strip_prefix('x')?.parse().ok()?,
                            };
                            u32::try_from(u64::from(*offset as u32) + 4 * count).ok().filter(|&end| end <= 0x1_0000)
                        })
                    }
                    _ => None,
                };
                let place = match src {
                    Source::Loaded { load, .. } if !self.x.res.waterfall.loads.contains(load) => {
                        self.table_place(src).filter(|&(_, dword)| dword % 8 == 0).map(|(slot, dword)| (slot, dword / 8))
                    }
                    _ => None,
                };
                match (place, end) {
                    (Some(place), Some(end)) if self.used_kind(src).is_some_and(|u| u.kind == ResourceType::Srv) => {
                        let at = found.entry(place).or_insert((0, 0));
                        at.0 += 1;
                        at.1 = at.1.max(end);
                    }
                    // Any other use of a descriptor rules out every place it may come from.
                    _ => {
                        for leaf in src.leaves() {
                            if let Some((slot, dword)) = self.table_place(leaf)
                                && dword % 8 == 0
                            {
                                banned.insert((slot, dword / 8));
                            }
                        }
                    }
                }
            }
        }
        found.into_iter().filter(|(place, _)| !banned.contains(place)).collect()
    }

    /// 2026-12-18. The register of the raw root view `src` names, if it names one: the buffer
    /// view loaded at a fixed place of a table that [`Self::plan_promoted_srvs`] took.
    pub(super) fn promoted_srv_reg(&self, src: &Source) -> Option<u8> {
        if self.promoted_srvs.is_empty() {
            return None;
        }
        let Source::Loaded { load, .. } = src else {
            return None;
        };
        if self.x.res.waterfall.loads.contains(load) {
            return None;
        }
        let (slot, dword) = self.table_place(src)?;
        if dword % 8 != 0 {
            return None;
        }
        self.promoted_srvs.get(&(slot, dword / 8)).map(|&(reg, _)| reg)
    }

    /// 2026-12-18. The bytes the host bound the raw root view `t<reg>` before its first byte
    /// (0, 4, 8 or 12: two bits of the [`USER_PROMOTED_SHIFTS`] dword), taken from the user
    /// data once, in the entry block, which every load is behind.
    fn promoted_srv_shift(&mut self, reg: u8) -> V {
        if let Some(&shift) = self.promoted_srv_shifts.get(&reg) {
            return shift;
        }
        let word = self.host_word(RootType::Other(USER_PROMOTED_SHIFTS), 0, 0);
        let entry = self.s.entry;
        let word = match 2 * u32::from(reg - PROMOTED_SRV_BASE) {
            0 => word,
            by => {
                let by = self.s.m.i32(by);
                self.s.m.bin(entry, Bin::LShr, word, by)
            }
        };
        let three = self.s.m.i32(3);
        let units = self.s.m.bin(entry, Bin::And, word, three);
        let two = self.s.m.i32(2);
        let shift = self.s.m.bin(entry, Bin::Shl, units, two);
        self.promoted_srv_shifts.insert(reg, shift);
        shift
    }

    /// 2026-12-18. A scalar buffer load of `count` dwords into `s<code>` on, at the byte
    /// `addr` fixed in the code, from the raw root view `t<reg>`.
    pub(super) fn promoted_raw_smem(&mut self, inst: &Inst, reg: u8, code: u8, count: u32, addr: V) {
        let h = self.s.root_srv_handle(reg);
        let shift = self.promoted_srv_shift(reg);
        for (k, x) in self.raw_buffer_load_dwords(h, addr, Some((shift, 12)), None, count).into_iter().enumerate() {
            self.write(inst, Reg::S(code + k as u8), x, None);
        }
    }

    /// The table places a texture or a typed buffer is read at, loaded at a fixed place of a
    /// table outside the waterfall loops as a shader resource view, with the number of such
    /// reads and the DXIL shape they read it as, in place order; not a place read as two
    /// shapes. (vodka's `table_srv_candidates`, without its raw buffers. Ours: a place's
    /// other uses do not rule it out, since the table's list stays and with it the handle
    /// every other use takes; and the component type is not looked for here, the first
    /// handle asked for the register gives it, [`Self::promoted_table_handle`].)
    fn table_view_candidates(&self) -> Vec<((u8, u32), (u64, u8))> {
        let mut found: BTreeMap<(u8, u32), (u64, u8)> = BTreeMap::new();
        let mut mixed: HashSet<(u8, u32)> = HashSet::new();
        for (b, block) in self.x.p.blocks.iter().enumerate() {
            for (i, inst) in block.insts.iter().enumerate() {
                let Some(&src) = self.descriptors.get(&((b, i), false)) else {
                    continue;
                };
                let Source::Loaded { load, .. } = src else {
                    continue;
                };
                if self.x.res.waterfall.loads.contains(load) {
                    continue;
                }
                let Some((slot, dword)) = self.table_place(src).filter(|&(_, dword)| dword % 8 == 0) else {
                    continue;
                };
                let name = inst.name();
                let shape = match &inst.fields {
                    Fields::Buffer { format: None, lds: false, tfe: false, .. } if name.starts_with("buffer_load_format") => {
                        Some(10u8)
                    }
                    Fields::Image { dim, tfe: false, lwe: false, .. }
                        if !name.starts_with("image_store")
                            && !name.starts_with("image_atomic_")
                            && !name.starts_with("image_bvh") =>
                    {
                        match dim {
                            0 => Some(1),
                            1 => Some(2),
                            2 => Some(4),
                            // (A cube is sampled or sized only, as `Lower::image` has it.)
                            3 if name.starts_with("image_sample")
                                || name.starts_with("image_gather")
                                || name == "image_get_resinfo" =>
                            {
                                Some(5)
                            }
                            4 => Some(6),
                            5 => Some(7),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                let Some(shape) = shape else {
                    continue;
                };
                if !self.used_kind(src).is_some_and(|u| u.kind == ResourceType::Srv) {
                    continue;
                }
                let place = (slot, dword / 8);
                let at = found.entry(place).or_insert((0, shape));
                if at.1 == shape {
                    at.0 += 1;
                } else {
                    mixed.insert(place);
                }
            }
        }
        found.into_iter().filter(|(place, _)| !mixed.contains(place)).collect()
    }

    /// The register and shape of the view `src` names, if it names one read by register: the
    /// view loaded at a fixed place of a table that [`Self::plan_promoted_tables`] took.
    /// (vodka's `promoted_table_srv_info`.)
    fn promoted_table(&self, src: &Source) -> Option<(u8, u8)> {
        if self.promoted_tables.is_empty() {
            return None;
        }
        let Source::Loaded { load, .. } = src else {
            return None;
        };
        if self.x.res.waterfall.loads.contains(load) {
            return None;
        }
        let (slot, dword) = self.table_place(src)?;
        if dword % 8 != 0 {
            return None;
        }
        self.promoted_tables.get(&(slot, dword / 8)).copied()
    }

    /// The handle by register of the view `src` names, for a use that reads it with `props`:
    /// none where the place is not read by register, the use reads another shape (an
    /// unordered-access view too: its shape has the bit of one), or the register was made
    /// for another component type. The use then takes the view through the table's list as
    /// it did. (The hook of vodka's `handle`.)
    pub(super) fn promoted_table_handle(&mut self, src: &Source, props: (u32, u32)) -> Option<V> {
        let (reg, shape) = self.promoted_table(src)?;
        // (2026-12-18: the bit of the bundle is no part of the shape.)
        if props.0 != u32::from(shape & !PROMOTED_BUNDLED) {
            return None;
        }
        self.s.table_srv_handle(reg, props)
    }

    /// The table places every use of which is a read of a constant buffer loaded at a fixed
    /// place of a table, with the number of their uses, in place order. (vodka's
    /// `cbv_candidates`; the 64 KiB test is ours.)
    fn cbv_candidates(&self) -> Vec<((u8, u32), u64)> {
        let mut counts: BTreeMap<(u8, u32), u64> = BTreeMap::new();
        let mut banned: HashSet<(u8, u32)> = HashSet::new();
        let ban_leaves = |src: &Source, banned: &mut HashSet<(u8, u32)>| {
            for leaf in src.leaves() {
                if let Some((slot, dword)) = self.table_place(leaf)
                    && dword % 8 == 0
                {
                    banned.insert((slot, dword / 8));
                }
            }
        };
        for (b, block) in self.x.p.blocks.iter().enumerate() {
            for (i, inst) in block.insts.iter().enumerate() {
                let Some(&src) = self.descriptors.get(&((b, i), false)) else {
                    continue;
                };
                let constants = |l: &Self| l.used_kind(src).is_some_and(|u| u.kind == ResourceType::Cbv);
                // The end of a read at an offset fixed in the code, where it is one.
                let mut fixed_end = None;
                let cbv_read = match &inst.fields {
                    Fields::Smem { offset, soffset, .. } => {
                        let name = inst.name();
                        if let Some(rest) = name.strip_prefix("s_buffer_load_dword")
                            && matches!(soffset, Operand::Scalar { code: NULL, .. })
                        {
                            let count = rest.strip_prefix('x').and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
                            fixed_end = Some(u64::from(*offset as u32) + 4 * u64::from(count));
                        }
                        name.starts_with("s_buffer_load_dword") && constants(self)
                    }
                    Fields::Buffer { .. } => {
                        let name = inst.name();
                        !name.contains("_format_") && name.contains("_load_") && constants(self)
                    }
                    _ => false,
                };
                let place = match src {
                    Source::Loaded { load, .. } if cbv_read && !self.x.res.waterfall.loads.contains(load) => {
                        self.table_place(src).filter(|&(_, dword)| dword % 8 == 0)
                    }
                    _ => None,
                };
                match place {
                    Some((slot, dword)) if fixed_end.is_none_or(|end| end <= 0x1_0000) => {
                        *counts.entry((slot, dword / 8)).or_insert(0) += 1;
                    }
                    _ => ban_leaves(src, &mut banned),
                }
            }
        }
        counts.into_iter().filter(|(place, _)| !banned.contains(place)).collect()
    }

    /// The register of the promoted root constant buffer view `src` names, if it names one:
    /// the view loaded at a fixed place of a table that [`Self::plan_promoted_cbvs`] took.
    /// (vodka's `promoted_cbv_reg`.)
    pub(super) fn promoted_cbv_reg(&self, src: &Source) -> Option<u8> {
        if self.promoted_cbvs.is_empty() {
            return None;
        }
        let Source::Loaded { load, .. } = src else {
            return None;
        };
        if self.x.res.waterfall.loads.contains(load) {
            return None;
        }
        let (slot, dword) = self.table_place(src)?;
        if dword % 8 != 0 {
            return None;
        }
        self.promoted_cbvs.get(&(slot, dword / 8)).copied()
    }

    /// 2026-12-18. With `CMAC_PROMOTE_CBV_ROWS`: the rows the bytes of the promoted constant
    /// view `b<reg>` begin past where its root view is bound, and those rows in bytes
    /// ([`USER_PROMOTED_ROWS`]); taken from the user data once, in the entry block, which
    /// every load is behind.
    fn promoted_rows(&mut self, reg: u8) -> Option<(V, V)> {
        if !promote_rows_enabled() {
            return None;
        }
        // cmac-key:sibling-begin
        // 2026-12-25 (X6): no rows, whatever `CMAC_PROMOTE_CBV_ROWS` says (the host binds the
        // view at its first byte or a copy of it, never below it).
        if AMD_PLAN.get().is_some() {
            return None;
        }
        // cmac-key:sibling-end

        if let Some(&rows) = self.promoted_rows.get(&reg) {
            return Some(rows);
        }
        let n = u32::from(reg - PROMOTED_CBV_BASE);
        let word = self.host_word(RootType::Other(USER_PROMOTED_ROWS), 0, n / 8);
        let entry = self.s.entry;
        let word = match 4 * (n % 8) {
            0 => word,
            by => {
                let by = self.s.m.i32(by);
                self.s.m.bin(entry, Bin::LShr, word, by)
            }
        };
        let fifteen = self.s.m.i32(15);
        let rows = self.s.m.bin(entry, Bin::And, word, fifteen);
        let four = self.s.m.i32(4);
        let bytes = self.s.m.bin(entry, Bin::Shl, rows, four);
        self.promoted_rows.insert(reg, (rows, bytes));
        Some((rows, bytes))
    }

    /// 2026-12-18. The dword the host sets to 0 (`USER_ZERO`) that the rows of a promoted
    /// constant view get added where the program's stage wants it ([`super::user_zero_wanted`]:
    /// on NVIDIA, the stages of a graphics pipeline), and its 16 times in bytes; none
    /// elsewhere. NVIDIA drivers return stale values for some reads of root constants at a
    /// row the code names (`USER_ZERO` says which), and a table's constant view promoted to a
    /// root view was found to be read stale the same way; the same rows read at a row the
    /// driver cannot know when it compiles the program are right. A view whose rows the host
    /// gives ([`Self::promoted_rows`]) is read at such a row already and gets no zero.
    ///
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) pull request #3894 (subbon, after
    /// shiroaki193's #3213; open when this was taken, head 5493e68): its `unknown_row` and
    /// the `promoted` argument of its `cbuffer_dword`.
    fn promoted_zero(&mut self) -> Option<(V, V)> {
        if self.user_zero_loading || !super::user_zero_wanted(self.x.native.stage) {
            return None;
        }
        let zero = match self.user_zero {
            Some(z) => z,
            None => {
                self.user_zero_loading = true;
                let z = self.host_word(RootType::Other(super::super::shader::USER_ZERO), 0, 0);
                self.user_zero_loading = false;
                self.user_zero = Some(z);
                z
            }
        };
        let bytes = match self.promoted_zero_bytes {
            Some(bytes) => bytes,
            None => {
                let entry = self.s.entry;
                let four = self.s.m.i32(4);
                let bytes = self.s.m.bin(entry, Bin::Shl, zero, four);
                self.promoted_zero_bytes = Some(bytes);
                bytes
            }
        };
        Some((zero, bytes))
    }

    /// The rows, and those rows in bytes, a load of the promoted constant view `b<reg>` adds
    /// to the row or the byte address its code names: the rows the host gives for the view
    /// ([`Self::promoted_rows`]), else the host's zero where the stage wants it
    /// ([`Self::promoted_zero`]), else none.
    fn promoted_past(&mut self, reg: u8) -> Option<(V, V)> {
        match self.promoted_rows(reg) {
            Some(rows) => Some(rows),
            None => self.promoted_zero(),
        }
    }

    /// A scalar buffer load of `count` dwords into `s<code>` on from the promoted constant
    /// view `b<reg>`: at the byte `constant` fixed in the code, else at the computed `addr`.
    /// The loads are those of a root constant buffer view of the title's own
    /// ([`Lower::smem`]'s last lines).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn promoted_smem(
        &mut self,
        inst: &Inst,
        src: &Source,
        reg: u8,
        code: u8,
        count: u32,
        constant: Option<u32>,
        addr: V,
    ) {
        self.note_constants(src, constant.map(|base| base.saturating_add(4 * count)));
        let c = self.cur;
        let h = self.s.root_cbv_handle(reg);
        let past = self.promoted_past(reg);
        let mut rows: HashMap<u32, V> = HashMap::new();
        for k in 0..count {
            let x = match constant {
                Some(base) => {
                    let byte = base + 4 * k;
                    let row = match rows.get(&(byte >> 4)) {
                        Some(&r) => r,
                        None => {
                            let ri = self.s.m.i32(byte >> 4);
                            let ri = match past {
                                Some((past, _)) if byte >> 4 == 0 => past,
                                Some((past, _)) => self.s.m.bin(c, Bin::Add, past, ri),
                                None => ri,
                            };
                            let r = self.s.op(
                                c,
                                "cbufferLoadLegacy.i32",
                                Attr::ReadOnly,
                                self.s.t.cbuf_ret,
                                59,
                                &[h, ri],
                            );
                            rows.insert(byte >> 4, r);
                            r
                        }
                    };
                    self.s.m.extract(c, row, (byte >> 2) & 3)
                }
                None => {
                    let off = self.s.m.i32(4 * k);
                    let a = self.s.m.bin(c, Bin::Add, addr, off);
                    let a = match past {
                        Some((_, bytes)) => self.s.m.bin(c, Bin::Add, a, bytes),
                        None => a,
                    };
                    self.cbuffer_dword(h, a)
                }
            };
            self.write(inst, Reg::S(code + k as u8), x, None);
        }
    }

    /// A vector load of `count` dwords into `v<reg>` on, per lane at the computed `byte`,
    /// from the promoted constant view `b<b_reg>` ([`Lower::buffer`]'s read of a root
    /// constant buffer view).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn promoted_buffer(
        &mut self,
        inst: &Inst,
        src: &Source,
        b_reg: u8,
        reg: u8,
        byte: V,
        count: u32,
        guard: Option<V>,
    ) {
        self.note_constants(src, None);
        let c = self.cur;
        let h = self.s.root_cbv_handle(b_reg);
        let past = self.promoted_past(b_reg);
        for k in 0..count {
            let four = self.s.m.i32(4 * k);
            let a = self.s.m.bin(c, Bin::Add, byte, four);
            let a = match past {
                Some((_, bytes)) => self.s.m.bin(c, Bin::Add, a, bytes),
                None => a,
            };
            let x = self.cbuffer_dword(h, a);
            self.write(inst, Reg::V(reg + k as u8), x, guard);
        }
    }
}

// cmac-key:sibling-begin
// ---- 2026-12-25. The cut plan's X6 (P11-K3 I1 with the A13 root cap): an AMD host's promoted
// constant views, by program (`CMAC_AMD_PROMOTE_CBVS`). ----
//
// What it does. In a compute program the switch names, on an AMD host, the table constant views
// that the program reads only at offsets fixed in its code become root constant buffer views
// (`b128` on), as `CMAC_PROMOTE_BINDINGS` makes them ([`Lower::plan_promoted_cbvs`]'s places,
// [`Lower::promoted_smem`]'s loads), but only as many as keep the program's root signature at or
// under [`AMD_ROOT_CAP`] DWORDs, the most read first. The driver then reads them at immediate
// offsets and merges rows into wide loads (`s_buffer_load_b256`), where the unpromoted read is at
// a run-time byte offset (`at = select(in_heap, word << 4, 0)`, [`Lower::table_constants`]).
// Nothing else of the program changes; no other program changes; `CMAC_PROMOTE_BINDINGS` is not
// set, so no other program's key moves (a later gate re-keys every program).
//
// Exact, the same values for every read, by construction:
// - only views every read of which is at an offset fixed in the code are taken: the first,
//   unpromoted lowering notes each view's reads (`constant_reads`: the end of the fixed reads and
//   the number at computed offsets), and a view with one computed read is never a candidate; the
//   promoted lowering is checked again the same way and refused whole if it reads one so. A
//   computed offset could fall past the view's bytes, where the unpromoted read gives the memory
//   behind them and the promoted one zeros or other bytes: such views are left out, not proved.
// - a fixed read ends inside the 64 KiB a root constant buffer view shows (`cbv_candidates`);
// - the host binds each promoted view at the same bytes the unpromoted read reads, from the same
//   sources in the same order against the list's other work (`cmac-gpu` `draw/promoted.rs`,
//   `promoted_cbv` and `table_constants`), at its first byte (no rows: [`Lower::promoted_rows`]
//   gives none here), so a read at a fixed offset inside the view's size returns the same dword;
// - a fixed offset past the size of the view a draw binds is the one case left: the host then
//   binds a copy with zeros after the view's bytes (`padded_cbv`), where the unpromoted read gave
//   the bytes behind the view. The host counts every such bind of these programs and puts it in
//   the black box (`amd_promote_cbvs`, 981; its detector's verdict is a picture risk), so a pair
//   is exact only with that count at zero. The gathers' fixed reads end at 16 to 3,412 bytes of
//   views the title declares for them [unproven until the pair's count].
//
// The A13 root cap: AMD's guide says to keep a root signature under 13 DWORDs (GPUOpen RDNA
// performance guide); the gathers are at 9 (8 root constants and the table lists), so one
// promoted view (2 DWORDs) fits, two do not. The DWORDs are counted as the host declares them
// ([`declared_dwords`], one over for the table lists' table), so the cap is never passed.
//
// AMD only: [`amd_promote_armed`] needs `lower::host_is_amd`; on any other host nothing here
// runs. Off unless the switch names programs: 16 hexadecimal digits each, apart by commas
// (`1` or `all` is refused: by program only); with `CMAC_PROMOTE_BINDINGS` on it stands aside.
//
// Keys: this code lies in sibling regions of a later source, which no key takes
// (`crate::full_code_of` leaves them out); each program it takes has its tag and this file's
// code in its own rules digest ([`amd_feed`]), so no other key on any host moves.
//
// Plan (`AGENTS.md`: "becomes default or removed"): a tester switch by hash until one Benchmark
// off/on pair of the gathers shows a gain with the past-view count at zero and the same pictures;
// then its hashes go into the AMD defaults, or the switch and this code are removed.
//
// Done 2026-12-25 (the cut plan's chains 8 and 9): with the switch unset an AMD host takes
// [`AMD_PROMOTE_DEFAULT`], the four gathers. Two Benchmark flights measured 8bbc 0.54 -> 0.52 ms
// and 982f 0.167 -> 0.160 ms a frame, the past-view count at zero in both, and fixed-exposure
// pictures the same within noise. Any value set wins (`0`/`off`: none).

/// The switch.
pub const AMD_PROMOTE_SWITCH: &str = "CMAC_AMD_PROMOTE_CBVS";

/// The most DWORDs a program's root signature takes with its promoted views (A13: under 13).
pub const AMD_ROOT_CAP: u32 = 12;

/// The rules digest's tag of a program this takes (`X6CBV`, version 1).
const AMD_PROMOTE_TAG: u64 = 0x5836_4342_5600_0001;

/// The most views read at a computed offset a program may have and still be planned.
const AMD_BANNED_MOST: usize = 16;

/// What the planner may take in a lowering of a program this takes ([`amd_guarded`]): the views
/// it may promote at most, and the places (root parameter, entry) it may not take.
#[derive(Clone, Copy, Debug)]
pub(super) struct AmdPlan {
    room: u32,
    banned: [(u8, u32); AMD_BANNED_MOST],
    banned_len: usize,
}

impl AmdPlan {
    fn banned(&self) -> &[(u8, u32)] {
        &self.banned[..self.banned_len]
    }
}

thread_local! {
    /// The plan of the lowering under way of a program this takes; `None` for every other one.
    static AMD_PLAN: Cell<Option<AmdPlan>> = const { Cell::new(None) };
    /// Tests: `Some(true)` this thread's compute programs are all taken, on an AMD host.
    #[cfg(test)]
    static AMD_TEST: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Runs `f` with every compute program of this thread taken (`on`) or none (tests).
#[cfg(test)]
pub(crate) fn with_amd_promote<R>(on: bool, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&AMD_TEST, Some(on), f)
}

/// 2026-12-25 (the cut plan's chains 8 and 9). The programs an AMD host takes with the switch
/// unset (sorted): the four gathers, and since 2026-12-27 9938 (next plan onewave-3 / opdiff-9938: X6
/// takes its one table constant view; C9 and C10 flights: not slower, -11% on the full track, pictures
/// pass, event 981 at 0).
pub const AMD_PROMOTE_DEFAULT: [u64; 5] =
    [0x8bbc_bda6_008e_aa37, 0x915e_d81e_a580_a276, 0x982f_3ccc_d5c0_4294, 0x9938_c251_a313_fe28, 0xa3d1_a26a_d0c8_c2cd];

/// The switch as this process has it (read once): its programs, sorted; empty off; unset the AMD
/// default ([`AMD_PROMOTE_DEFAULT`]; only an AMD host arms it, [`amd_promote_armed`]).
pub fn amd_promote_switch() -> &'static [u64] {
    static LIST: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| amd_promote_parse_with_default(std::env::var(AMD_PROMOTE_SWITCH).ok().as_deref()))
}

/// [`amd_promote_parse`], with the switch unset (`None`) [`AMD_PROMOTE_DEFAULT`] in its place:
/// any value set, an off word too, is [`amd_promote_parse`]'s.
pub fn amd_promote_parse_with_default(value: Option<&str>) -> Vec<u64> {
    match value {
        None => AMD_PROMOTE_DEFAULT.to_vec(),
        Some(_) => amd_promote_parse(value),
    }
}

/// Whether this process's switch is unset (its list the AMD default's).
pub fn amd_promote_from_default() -> bool {
    std::env::var_os(AMD_PROMOTE_SWITCH).is_none()
}

/// The programs a value of the switch names: hashes only (the wave-vote fold's reading,
/// `vote_fold::parse`); every program (`1`, `all`) and anything it cannot read are none.
pub fn amd_promote_parse(value: Option<&str>) -> Vec<u64> {
    match super::super::vote_fold::parse(value) {
        super::super::vote_fold::Switch::Programs(list) => list,
        _ => Vec::new(),
    }
}

/// 2026-12-25 (the cut plan's chains 8 and 9): unset is the AMD default's four gathers, sorted (the
/// takes binary-search it); any value set wins, an off word naming none.
#[cfg(test)]
#[test]
fn unset_is_the_amd_default_and_a_value_wins() {
    assert_eq!(amd_promote_parse_with_default(None), AMD_PROMOTE_DEFAULT.to_vec());
    assert!(AMD_PROMOTE_DEFAULT.is_sorted());
    for off in ["", "0", "off", "all", "1"] {
        assert!(amd_promote_parse_with_default(Some(off)).is_empty(), "{off:?}");
    }
    assert_eq!(amd_promote_parse_with_default(Some("a3d1a26ad0c8c2cd")), vec![0xa3d1_a26a_d0c8_c2cd]);
}

/// Whether this is armed in this process: an AMD host, programs named, and promoted bindings
/// (`CMAC_PROMOTE_BINDINGS`) not on.
pub fn amd_promote_armed() -> bool {
    #[cfg(test)]
    if let Some(on) = AMD_TEST.get() {
        return on;
    }
    super::host_is_amd() && !amd_promote_switch().is_empty() && !promote_bindings_switch()
}

/// Whether the program `hash` of `stage` is taken: armed, a compute stage, named by the switch
/// (in tests every one), not one of those that keep their unpromoted form, and no form forced on
/// this thread ([`with_promotion`]: the unpromoted form, or the tests' promoted one).
fn amd_takes(stage: HwStage, hash: u64) -> bool {
    if stage != HwStage::Cs || FORCED.get().is_some() || !amd_promote_armed() {
        return false;
    }
    #[cfg(test)]
    let named = AMD_TEST.get() == Some(true) || amd_promote_switch().contains(&hash);
    #[cfg(not(test))]
    let named = amd_promote_switch().binary_search(&hash).is_ok();
    named && !UNPROMOTED.contains(&hash) && !super::gi_owns_spare_words(stage, hash)
}

/// The code this keys: this file's lines of code (its whole-line comments and blank lines left
/// out), the planner and the promoted loads with it.
fn amd_code() -> &'static [u8; 32] {
    static CODE: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        hash.update(b"cmac x6 promoted cbvs 1");
        // cmac-dk2-begin
        // 2026-12-27 (dk-2): its lines are dk-2's key, not X6's, so X6's programs keep theirs.
        let mut dk2 = false;
        // cmac-dk2-end
        for line in include_str!("promote.rs").lines() {
            let t = line.trim();
            // cmac-dk2-begin
            if t == DK2_MARKS[0] {
                dk2 = true;
            } else if t == DK2_MARKS[1] {
                dk2 = false;
            }
            if dk2 {
                continue;
            }
            // cmac-dk2-end
            if !t.is_empty() && !t.starts_with("//") {
                hash.update(line.trim_end().as_bytes());
                hash.update(b"\n");
            }
        }
        *hash.finalize().as_bytes()
    })
}

/// `program`'s part of its rules digest (`by_hash::rules_for`): the tag, the cap and this code
/// where [`amd_takes`] says so; nothing for any other program, so every other key stays.
pub(in crate::emit) fn amd_feed(hash: u64, stage: Option<HwStage>, f: &mut super::super::by_hash::Feed) -> bool {
    if !stage.is_some_and(|s| amd_takes(s, hash)) {
        return false;
    }
    f.u64(AMD_PROMOTE_TAG);
    f.u64(u64::from(AMD_ROOT_CAP));
    f.bytes(amd_code());
    true
}

/// What happened to one program this took ([`set_amd_promote_note`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmdPromoteNote {
    /// The program's hash.
    pub program: u64,
    /// The DWORDs of its root signature unpromoted, as the host declares them.
    pub fixed: u32,
    /// Its promoted views: register, root parameter, entry, end of the fixed reads. Empty: left
    /// as it was, for [`Self::left`].
    pub views: Vec<(u8, u8, u32, u32)>,
    /// The DWORDs with them.
    pub dwords: u32,
    /// The views it reads at computed offsets, left out.
    pub computed: u32,
    /// Why it was left as it was ("" where it was not).
    pub left: &'static str,
}

static AMD_NOTE: std::sync::OnceLock<fn(&AmdPromoteNote)> = std::sync::OnceLock::new();
static AMD_SAID: std::sync::Mutex<Option<HashMap<u64, AmdPromoteNote>>> = std::sync::Mutex::new(None);

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once.
pub fn set_amd_promote_note(note: fn(&AmdPromoteNote)) {
    let _ = AMD_NOTE.set(note);
}

/// Tells [`AMD_NOTE`] of `n`, unless the same was told for the program before (a lowering again).
fn amd_tell(n: AmdPromoteNote) {
    let mut said = AMD_SAID.lock().unwrap_or_else(|e| e.into_inner());
    let said = said.get_or_insert_with(HashMap::new);
    if said.get(&n.program) == Some(&n) {
        return;
    }
    if let Some(note) = AMD_NOTE.get() {
        note(&n);
    }
    said.insert(n.program, n);
}

/// [`super::lower`] of a program this takes: once with nothing promoted (the unpromoted form,
/// the translation without the switch), which measures its DWORDs and its views' reads; then, if
/// the cap leaves room, once more with the planner taking that many of the views read only at
/// fixed offsets. The second form stands only if it promotes a view, stays at or under the cap
/// and reads no promoted view at a computed offset; else the first. `None`: not taken.
fn amd_guarded(parts: &Parts) -> Option<Result<Lowered, ShaderError>> {
    let stage = parts.native.stage;
    let hash = super::super::by_hash::current_hash();
    if GUARDED.get() || AMD_PLAN.get().is_some() || !amd_takes(stage, hash) {
        return None;
    }
    let none = AmdPlan { room: 0, banned: [(0, 0); AMD_BANNED_MOST], banned_len: 0 };
    Some(crate::scope::with_cell(&GUARDED, true, || {
        let first = crate::scope::with_cell(&AMD_PLAN, Some(none), || super::lower(parts))?;
        let fixed = declared_dwords(&first);
        let mut note = AmdPromoteNote { program: hash, fixed, views: Vec::new(), dwords: fixed, computed: 0, left: "" };
        // The views read at a computed offset anywhere (a view's place: its dword in the table, 8 an entry).
        let computed: Vec<(u8, u32)> =
            first.constant_reads.iter().filter(|r| r.3 != 0 && r.1 % 8 == 0).map(|r| (r.0, r.1 / 8)).collect();
        note.computed = computed.len() as u32;
        let room = AMD_ROOT_CAP.saturating_sub(fixed) / 2;
        let left = |mut note: AmdPromoteNote, why: &'static str, first: Lowered| {
            note.left = why;
            amd_tell(note);
            Ok(first)
        };
        if room == 0 {
            return left(note, "no room under the root cap", first);
        }
        if computed.len() > AMD_BANNED_MOST || first.constant_reads.iter().any(|r| r.3 != 0 && r.1 % 8 != 0) {
            return left(note, "too many views read at computed offsets", first);
        }
        let mut plan = AmdPlan { room, ..none };
        for (k, &place) in computed.iter().enumerate() {
            plan.banned[k] = place;
        }
        plan.banned_len = computed.len();
        let second = match crate::scope::with_cell(&AMD_PLAN, Some(plan), || super::lower(parts)) {
            Ok(second) => second,
            Err(_) => {
                super::take_needs();
                return left(note, "the promoted form did not lower", first);
            }
        };
        if second.promoted.cbvs.is_empty() {
            return left(note, "no view read only at fixed offsets", first);
        }
        let dwords = declared_dwords(&second);
        if dwords > AMD_ROOT_CAP {
            return left(note, "past the root cap", first);
        }
        let read = |slot: u8, entry: u32| second.constant_reads.iter().find(|r| (r.0, r.1) == (slot, entry * 8)).copied();
        if second.promoted.cbvs.iter().any(|&(_, slot, entry)| read(slot, entry).is_none_or(|r| r.3 != 0)) {
            return left(note, "a promoted view read at a computed offset", first);
        }
        note.views = second.promoted.cbvs.iter().map(|&(reg, slot, entry)| (reg, slot, entry, read(slot, entry).map_or(0, |r| r.2))).collect();
        note.dwords = dwords;
        amd_tell(note);
        Ok(second)
    }))
}

impl Lower<'_> {
    /// [`Self::plan_promoted_cbvs`] for a program this takes: of [`Self::cbv_candidates`], those
    /// not in `plan`'s banned places, the most read first, `plan.room` at most.
    fn plan_amd_cbvs(&self, plan: AmdPlan) -> BTreeMap<(u8, u32), u8> {
        let mut ranked = self.cbv_candidates();
        ranked.retain(|(place, _)| !plan.banned().contains(place));
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(plan.room as usize);
        ranked.into_iter().enumerate().map(|(n, (place, _))| (place, PROMOTED_CBV_BASE + n as u8)).collect()
    }
}
// cmac-key:sibling-end
// cmac-key:sibling-begin
// cmac-dk2-begin
// ---- 2026-12-27. The next plan's dk-2: views in the root signature, an AMD host's own switch by
// program or `auto` (`emit/amd_speed/root_views.rs`, which says what it does, why it is exact and
// how it is keyed). Here its lowering: X6's guard (`amd_guarded`) widened to the three kinds of
// promoted views under the same root cap, with one joint planner (`root_views::plan`). ----
//
// The lines between a `// cmac-dk2-begin` line and a `// cmac-dk2-end` line are dk-2's: X6's code
// digest (`amd_code`) leaves them out, and dk-2's own (`root_views::code`) takes them.

/// The lines around dk-2's code in this file.
const DK2_MARKS: [&str; 2] = ["// cmac-dk2-begin", "// cmac-dk2-end"];

use super::super::amd_speed::root_views::{self as rv, Kind as Dk2Kind};

/// A dk-2 lowering under way: the first (nothing promoted, the candidates found) or the second (these
/// places taken).
#[derive(Clone, Debug)]
enum Dk2 {
    Measure(Vec<rv::Cand>),
    Take(Vec<rv::Cand>),
}

thread_local! {
    /// The dk-2 lowering under way on this thread, if any.
    static DK2: std::cell::RefCell<Option<Dk2>> = const { std::cell::RefCell::new(None) };
}

/// Whether a dk-2 lowering is under way on this thread.
fn dk2_on() -> bool {
    DK2.with_borrow(|d| d.is_some())
}

/// Whether dk-2 takes the program `hash` of `stage`: armed (`root_views::armed`), named (or `auto`),
/// a compute stage, not one of those that keep their unpromoted form, and no form forced on this
/// thread ([`with_promotion`]). The key ([`rv::feed_staged`]) and the lowering ask the same.
pub(in crate::emit) fn dk2_takes(stage: HwStage, hash: u64) -> bool {
    stage == HwStage::Cs
        && FORCED.get().is_none()
        && rv::armed()
        && rv::setting().names(hash)
        && !UNPROMOTED.contains(&hash)
        && !super::gi_owns_spare_words(stage, hash)
}

/// [`super::lower`] of `parts` with `mode` as the dk-2 lowering under way; the mode it ended with.
fn dk2_with(mode: Dk2, parts: &Parts) -> (Result<Lowered, ShaderError>, Option<Dk2>) {
    let was = DK2.replace(Some(mode));
    let out = super::lower(parts);
    let mode = DK2.replace(was);
    (out, mode)
}

/// The views of `second` as the note names them: kind, register, table root parameter, entry, and
/// the weight the planner gave the place.
fn dk2_planned(second: &Lowered, taken: &[rv::Cand]) -> Vec<(Dk2Kind, u8, u8, u32, u64)> {
    let weight = |kind: Dk2Kind, place: (u8, u32)| taken.iter().find(|c| c.kind == kind && c.place == place).map_or(0, |c| c.weight);
    let p = &second.promoted;
    let mut out: Vec<(Dk2Kind, u8, u8, u32, u64)> = Vec::new();
    out.extend(p.cbvs.iter().map(|&(reg, slot, entry)| (Dk2Kind::Cbv, reg, slot, entry, weight(Dk2Kind::Cbv, (slot, entry)))));
    out.extend(p.srvs.iter().map(|&(reg, slot, entry, _)| (Dk2Kind::Raw, reg, slot, entry, weight(Dk2Kind::Raw, (slot, entry)))));
    out.extend(p.table_srvs.iter().map(|&(reg, slot, entry, _)| (Dk2Kind::Table, reg, slot, entry, weight(Dk2Kind::Table, (slot, entry)))));
    out
}

/// [`super::lower`] of a program dk-2 takes: once with nothing promoted (the translation without the
/// switch), which measures its DWORDs and finds the candidates with their weights; then, with the
/// planner's places, once more. The second form stands only if it binds a planned view, stays at or
/// under [`AMD_ROOT_CAP`] and reads no promoted constant view at a computed offset (X6's checks);
/// past the cap the room is cut and it is planned again (three tries); else the first. `None`: not
/// taken, or (2026-12-27, the review of dk-2) left as it was in a program X6 takes too: X6's guarded
/// lowering ([`amd_guarded`]) then runs as without dk-2, with its own note and black-box line.
fn dk2_guarded(parts: &Parts) -> Option<Result<Lowered, ShaderError>> {
    let stage = parts.native.stage;
    let hash = super::super::by_hash::current_hash();
    if GUARDED.get() || AMD_PLAN.get().is_some() || dk2_on() || !dk2_takes(stage, hash) {
        return None;
    }
    let x6 = amd_takes(stage, hash);
    // (X6's plan marks the lowering as an AMD promotion's: no rows, its root views planner aside.)
    let none = AmdPlan { room: 0, banned: [(0, 0); AMD_BANNED_MOST], banned_len: 0 };
    crate::scope::with_cell(&GUARDED, true, || {
        crate::scope::with_cell(&AMD_PLAN, Some(none), || {
            let (first, found) = dk2_with(Dk2::Measure(Vec::new()), parts);
            let first = match first {
                Ok(first) => first,
                Err(e) => return Some(Err(e)),
            };
            let found = match found {
                Some(Dk2::Measure(found)) => found,
                _ => Vec::new(),
            };
            let fixed = declared_dwords(&first);
            // X6's rule: a constant view read at a computed offset anywhere is never a candidate.
            let computed: Vec<(u8, u32)> =
                first.constant_reads.iter().filter(|r| r.3 != 0 && r.1 % 8 == 0).map(|r| (r.0, r.1 / 8)).collect();
            let odd = first.constant_reads.iter().any(|r| r.3 != 0 && r.1 % 8 != 0);
            let cands: Vec<rv::Cand> =
                found.into_iter().filter(|c| c.kind != Dk2Kind::Cbv || (!odd && !computed.contains(&c.place))).collect();
            let mut note = rv::Note {
                program: hash,
                fixed,
                dwords: fixed,
                planned: Vec::new(),
                spilled: cands.len() as u32,
                computed: computed.len() as u32,
                left: "",
            };
            let left = |mut note: rv::Note, why: &'static str, first: Lowered| {
                note.left = why;
                rv::tell(note);
                dk2_left_form(x6, first)
            };
            if cands.is_empty() {
                return left(note, "no view to plan", first);
            }
            let mut room = AMD_ROOT_CAP.saturating_sub(fixed);
            let mut cands = cands;
            // (dk-2 extends X6: in a program X6 takes, X6's own constant views come first.)
            if x6 {
                rv::pin_x6(&mut cands, room);
            }
            // (A raw view's shifts dword opens a row of user data where the rows held are full.)
            let user = first.user_data.iter().map(|u| u.index + 1).max().unwrap_or(0);
            let shift_row = if user % 4 == 0 { 4 } else { 0 };
            for _ in 0..3 {
                let plan = rv::plan(&cands, room, shift_row);
                note.spilled = plan.spilled.len() as u32;
                if plan.taken.is_empty() {
                    let why = if room == 0 { "no room under the root cap" } else { "no view fits under the root cap" };
                    return left(note, why, first);
                }
                let second = match dk2_with(Dk2::Take(plan.taken.clone()), parts).0 {
                    Ok(second) => second,
                    Err(_) => {
                        super::take_needs();
                        return left(note, "the promoted form did not lower", first);
                    }
                };
                let dwords = match DK2_TEST_OVER.get() {
                    0 => declared_dwords(&second),
                    over => AMD_ROOT_CAP + over,
                };
                if dwords > AMD_ROOT_CAP {
                    room = room.saturating_sub((dwords - AMD_ROOT_CAP).max(1));
                    continue;
                }
                let read = |slot: u8, entry: u32| second.constant_reads.iter().find(|r| (r.0, r.1) == (slot, entry * 8)).copied();
                if second.promoted.cbvs.iter().any(|&(_, slot, entry)| read(slot, entry).is_none_or(|r| r.3 != 0)) {
                    return left(note, "a promoted view read at a computed offset", first);
                }
                let planned = dk2_planned(&second, &plan.taken);
                if planned.is_empty() {
                    return left(note, "no planned view was read", first);
                }
                // (A place taken whose view the code came not to read is left in the heap too.)
                note.spilled += (plan.taken.len() - planned.len()) as u32;
                note.planned = planned;
                note.dwords = dwords;
                rv::tell(note);
                return Some(Ok(second));
            }
            left(note, "past the root cap", first)
        })
    })
}

/// What dk-2 answers where it leaves a program as it was (pure): in a program X6 takes too, `None`,
/// so X6's guarded lowering runs as it does without dk-2 (its promotion and its note kept); else the
/// form with nothing promoted.
fn dk2_left_form(x6: bool, first: Lowered) -> Option<Result<Lowered, ShaderError>> {
    if x6 { None } else { Some(Ok(first)) }
}

thread_local! {
    /// Tests only (0 elsewhere): where not 0, each dk-2 second lowering counts that many DWORDs past the
    /// cap, to drive the three tries.
    static DK2_TEST_OVER: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Tests: `f` with each dk-2 second lowering counted `over` DWORDs past the cap (0: as it is).
#[cfg(test)]
pub(in crate::emit) fn with_dk2_over<R>(over: u32, f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&DK2_TEST_OVER, over, f)
}

/// Tests: X6's note for `program`, if told: the views it promoted (table root parameter, entry) and
/// why it was left as it was ("" where it was not).
#[cfg(test)]
pub(in crate::emit) fn x6_note_for_tests(program: u64) -> Option<(Vec<(u8, u32)>, &'static str)> {
    let said = AMD_SAID.lock().unwrap_or_else(|e| e.into_inner());
    said.as_ref()?.get(&program).map(|n| (n.views.iter().map(|v| (v.1, v.2)).collect(), n.left))
}

impl Lower<'_> {
    /// The dk-2 places of `kind` for this lowering's planner: `None` where no dk-2 lowering is under
    /// way; none in the first (which finds the candidates, at the constant views' planner, the first
    /// to run); the planner's places of `kind` in the second, by place.
    fn dk2_plan(&self, kind: Dk2Kind) -> Option<Vec<rv::Cand>> {
        let measuring = DK2.with_borrow(|d| match d {
            None => None,
            Some(Dk2::Measure(_)) => Some(true),
            Some(Dk2::Take(_)) => Some(false),
        })?;
        if measuring {
            if kind == Dk2Kind::Cbv {
                let found = self.dk2_candidates();
                DK2.with_borrow_mut(|d| *d = Some(Dk2::Measure(found)));
            }
            return Some(Vec::new());
        }
        DK2.with_borrow(|d| match d {
            Some(Dk2::Take(taken)) => Some(taken.iter().filter(|c| c.kind == kind).copied().collect()),
            _ => Some(Vec::new()),
        })
    }

    /// The places the three planners would take ([`Self::cbv_candidates`], [`Self::srv_candidates`],
    /// [`Self::table_view_candidates`], each with its own rules), each weighed by its uses, a use
    /// `8^depth` for the loops around its block ([`rv::loop_depths`], [`rv::use_weight`]).
    fn dk2_candidates(&self) -> Vec<rv::Cand> {
        let blocks = &self.x.p.blocks;
        let succ: Vec<Vec<usize>> = blocks.iter().map(|b| b.exit.successors().into_iter().collect()).collect();
        let depths = rv::loop_depths(&succ);
        let mut weights: HashMap<(u8, u32), u64> = HashMap::new();
        for (&((b, _), _), &src) in self.descriptors.iter() {
            if let Some((slot, dword)) = self.table_place(src)
                && dword % 8 == 0
            {
                *weights.entry((slot, dword / 8)).or_insert(0) += rv::use_weight(depths.get(b).copied().unwrap_or(0));
            }
        }
        let weigh = |place: (u8, u32), count: u64| weights.get(&place).copied().unwrap_or(0).max(count);
        let mut out = Vec::new();
        for (place, count) in self.cbv_candidates() {
            out.push(rv::Cand { kind: Dk2Kind::Cbv, place, weight: weigh(place, count), dwords: 2, extra: 0, uses: count, pinned: false });
        }
        for (place, (count, end)) in self.srv_candidates() {
            out.push(rv::Cand { kind: Dk2Kind::Raw, place, weight: weigh(place, count), dwords: 2, extra: end, uses: count, pinned: false });
        }
        for (place, (count, shape)) in self.table_view_candidates() {
            out.push(rv::Cand { kind: Dk2Kind::Table, place, weight: weigh(place, count), dwords: 1, extra: u32::from(shape), uses: count, pinned: false });
        }
        out
    }
}

/// For the tests: X6's code digest (`amd_code`), which dk-2's lines leave as it was.
#[cfg(test)]
pub(in crate::emit) fn x6_code_for_tests() -> [u8; 32] {
    *amd_code()
}
// cmac-dk2-end
// cmac-key:sibling-end

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_for_the_stages_reads_as_vodkas() {
        assert!(matches!(mode_of(None), Mode::All));
        assert!(matches!(mode_of(Some("")), Mode::All));
        assert!(matches!(mode_of(Some(" 1 ")), Mode::All));
        assert!(matches!(mode_of(Some("ALL")), Mode::All));
        assert!(matches!(mode_of(Some("0")), Mode::Off));
        assert!(matches!(mode_of(Some("off")), Mode::Off));
        assert!(matches!(mode_of(Some("cs")), Mode::Cs));
        assert!(matches!(mode_of(Some("PS")), Mode::Ps));
        assert!(matches!(mode_of(Some("zz")), Mode::Off), "no hash in it: none");
        let Mode::Hashes(hashes) = mode_of(Some("2f03a2df10503cef, 0x9991e29feaa26e3e")) else {
            panic!("a list of hashes");
        };
        assert_eq!(hashes, UNPROMOTED);
    }

    #[test]
    fn the_stage_caps_share_the_root_signature() {
        assert_eq!(stage_root_cap(HwStage::Cs), ROOT_SIGNATURE_DWORDS);
        assert_eq!(stage_root_cap(HwStage::Ps) + stage_root_cap(HwStage::Vs), ROOT_SIGNATURE_DWORDS);
        assert_eq!(stage_root_cap(HwStage::Ms), stage_root_cap(HwStage::Vs));
    }

    #[test]
    fn root_parameters_cost_what_the_host_lays_out() {
        let tables = super::super::super::shader::SLOT_TABLES;
        // 8 user-data dwords, two root constant views, the table lists and one more root
        // shader view, one root unordered view.
        assert_eq!(root_dwords_of(8, &[128, 129], &[tables, 3], &[4]), 8 + 4 + 1 + 2 + 1);
        assert_eq!(root_dwords_of(0, &[], &[], &[]), 0);
    }

    #[test]
    fn a_planned_place_nothing_read_is_not_bound() {
        let planned = BTreeMap::from([((0u8, 4u32), 129u8), ((1, 0), 128), ((1, 7), 130)]);
        let none = BTreeMap::new();
        let no_raw = BTreeMap::new();
        let promoted = lowered(&planned, &vec![2, 130, 128], &none, &[], &no_raw, &vec![]);
        assert_eq!(promoted.cbvs, vec![(128, 1, 0), (130, 1, 7)]);
        assert!(lowered(&planned, &vec![2], &none, &[], &no_raw, &vec![]).is_empty());
        // 2026-12-18. And the views read by register: those whose handle was made, by register.
        let tables = BTreeMap::from([((1u8, 2u32), (1u8, 2u8)), ((1, 5), (0, 10)), ((3, 0), (2, 7))]);
        let no_cbvs = BTreeMap::new();
        let promoted = lowered(&no_cbvs, &vec![], &tables, &[1, 0], &no_raw, &vec![]);
        assert!(promoted.cbvs.is_empty() && promoted.table_uavs.is_empty());
        assert_eq!(promoted.table_srvs, vec![(0, 1, 5, 10), (1, 1, 2, 2)]);
        assert!(lowered(&no_cbvs, &vec![], &tables, &[], &no_raw, &vec![]).is_empty());
        // 2026-12-18. And the raw root views: those whose root view the code came to read.
        let raw = BTreeMap::from([((1u8, 3u32), (161u8, 16u32)), ((2, 0), (160, 64)), ((2, 9), (162, 8))]);
        let promoted = lowered(&no_cbvs, &vec![], &none, &[], &raw, &vec![252, 161, 160]);
        assert_eq!(promoted.srvs, vec![(160, 2, 0, 64), (161, 1, 3, 16)]);
        assert_eq!(promoted.root_dwords(), 4);
        assert!(lowered(&no_cbvs, &vec![], &none, &[], &raw, &vec![252]).is_empty());
    }

    #[test]
    fn the_switch_for_the_table_views_is_off_unless_it_names_stages() {
        let (cs, ps, gs) = (HwStage::Cs, HwStage::Ps, HwStage::Gs);
        assert!(!mode_takes(&Mode::Off, cs, 1));
        assert!(mode_takes(&Mode::All, cs, 1) && mode_takes(&Mode::All, ps, 1) && !mode_takes(&Mode::All, gs, 1));
        assert!(mode_takes(&Mode::Cs, cs, 1) && !mode_takes(&Mode::Cs, ps, 1));
        assert!(mode_takes(&Mode::Ps, ps, 1) && !mode_takes(&Mode::Ps, cs, 1));
        let listed = Mode::Hashes(vec![7]);
        assert!(mode_takes(&listed, ps, 7) && !mode_takes(&listed, ps, 8) && !mode_takes(&listed, gs, 7));
    }

    #[test]
    fn promotion_is_off_unless_asked_and_a_thread_can_say_otherwise() {
        // (The test process is started without the switch.)
        if std::env::var_os("CMAC_PROMOTE_BINDINGS").is_some() {
            return;
        }
        assert!(!promote_bindings_enabled());
        with_promotion(true, || {
            assert!(promote_bindings_enabled());
            with_promotion(false, || assert!(!promote_bindings_enabled()));
            assert!(promote_bindings_enabled());
        });
        assert!(!promote_bindings_enabled());
    }
}
