//! Thread-local reads of the title without a call ("direct reads").
//!
//! Ported from LARP More Better v0.8.1 (commit 82a3657),
//! `crates/larp-loader/src/tls.rs`: the paths behind its switches
//! `LARP_TLS_` + `KEEP_INDEX`, `ELIDE` and `LEGACY_47118ED`, and their
//! tests. GPL-3.0-or-later. Its names are ours with `CMAC_` in the place of
//! `LARP_`, but for `KEEP_INDEX`, which is `CMAC_TLS_DIRECT` here.
//!
//! The parent module turns every `mov r64, gs:[0x58]` of the title into a
//! call to a thunk that yields `&array[index]`, and sets the image's
//! `_tls_index` to 0. With `CMAC_TLS_DIRECT=0` that is all that happens and
//! this module changes no byte of the title.
//!
//! By default (since 2026-12-22, the owner's word: everything on; as in the
//! source), on the 1.0.2.1 build only, the planner of LARP
//! More Better proves, function by function, which of those loads feed
//! nothing but `mov dst, [base + idx*8]` with `idx` read from `_tls_index`
//! in the same function. Such a load goes back to the plain
//! `mov r64, gs:[0x58]` it was. A load that is copied, spilled, compared or
//! handed on keeps its call, and the scaled loads it feeds become
//! `mov dst, [base]`.
//!
//! What is done differently from LARP More Better, and why:
//!
//! - **The index is pinned in the code, not in the image.** More Better
//!   leaves `_tls_index` at the OS index for the whole image and writes
//!   `mov r32, 0` into the functions it cannot prove. Here `_tls_index`
//!   stays 0 and `mov r32, <index>` goes into the functions that are
//!   rewritten. Instruction for instruction the two plans compute the same
//!   values (the tests compare them), and here a function nobody rewrote is
//!   byte for byte the parent's, so a copy of title code a hook made before
//!   (a detour's displaced head) keeps reading the 0 it was made for.
//! - **It runs after every hook, and a function another hook wrote into
//!   keeps the call.** More Better rewrites at map time. Here the image is
//!   copied before the parent's redirect ([`before_redirect`]) and the plan
//!   is committed on the title's main thread before any title code runs
//!   ([`commit`]). The live code is compared with what the parent's redirect
//!   left: a function (or a gap between functions) with any byte that is
//!   neither the original's nor the redirect's is left whole, as is one whose
//!   bytes are not the expected ones for any other reason. Nothing is listed
//!   by hand, so a hook added later is covered too.
//! - **Two more proofs** (`strict`): the index register of every scaled load
//!   must come from a `_tls_index` load of the same function on every path
//!   back, and a function whose decode stops early gives all its possible
//!   branch targets instead of none.
//! - **Guards are elided too, unless `CMAC_TLS_ELIDE=0`** (on by default, as
//!   in the source; its switch is one of its own because of this). A direct
//!   read returns, on every thread, exactly what the call returned: both are
//!   `[gs:[0x58] + index*8]`. An elided `__dyn_tls_on_demand_init` guard is
//!   only equal on a thread on which the CRT's `__dyn_tls_init` has run, and
//!   a thread of ours that existed before the title attached never got it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::ops::{Bound, Range};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use anyhow::{Result, bail};
use cmac_pe::{ImageInfo, ImportSymbol};
use iced_x86::{
    Decoder, DecoderOptions, FlowControl, Instruction, InstructionInfoFactory, Mnemonic, OpAccess,
    OpKind, Register, RflagsBits,
};
use windows_sys::Win32::System::Diagnostics::Debug::{FlushInstructionCache, ReadProcessMemory};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The AMD speed plan's sc-everything-13 (`CMAC_AMD_TLS_PLAN_PARALLEL`, AMD cards only, off by
/// default): the phases of [`commit_plan`] timed, and the plan made on a worker from the moment
/// the image is redirected. Asked for by the app (`cmac_loader::set_tls_plan`); unasked, none of
/// it runs.
pub(crate) mod speed;

const SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const TLS64_ADDRESS_OF_INDEX: usize = 16;
/// `mov r64, gs:[0x58]` is `65 REX 8B ModRM 25 58 00 00 00`.
const LOAD_LEN: usize = 9;
const THUNK_SIZE: usize = 32;
const CODE_PAGE: usize = 4096;
const DLL_THREAD_ATTACH: u32 = 2;

/// The build More Better pinned its counts on (retail b99f876b); ours calls
/// it 1.0.2.1. The first 16 hex digits of the BLAKE3 hash of the original.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// Arithmetic flags tested/modified by `cmp byte ptr [blk+8], 0`.
const ARITH_EFLAGS: u32 =
    RflagsBits::CF | RflagsBits::PF | RflagsBits::AF | RflagsBits::ZF | RflagsBits::SF | RflagsBits::OF;

/// Verified CRT `__dyn_tls_init` callback RVA (`u32::MAX`: none / elision inactive).
static DYN_TLS_INIT_TARGET_RVA: AtomicU32 = AtomicU32::new(u32::MAX);

/// What [`commit`] changed, sorted by address.
static REWRITES: Mutex<Vec<Rewrite>> = Mutex::new(Vec::new());

/// The title's executable sections as they were before the parent's redirect.
static SNAPSHOT: Mutex<Option<Snapshot>> = Mutex::new(None);

/// For the real-image test's report: the units the index-origin proof (phase
/// 2b) took back to the call since the last reset, and the loads in them.
#[cfg(test)]
static IDX_UNPROVEN: (std::sync::atomic::AtomicUsize, std::sync::atomic::AtomicUsize) =
    (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));

struct Snapshot {
    base: usize,
    /// Whether the image is the 1.0.2.1 build.
    build: bool,
    /// (section RVA, its bytes), empty on another build.
    sections: Vec<(usize, Vec<u8>)>,
}

/// One run of title code [`commit`] changed: the bytes it found at `at` and the bytes it wrote there.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rewrite {
    at: usize,
    original: Box<[u8]>,
    written: Box<[u8]>,
}

/// The runs where `now` differs from `orig` (both mapped at `at`), runs closer than one load apart joined into one.
fn rewrites_between(at: usize, orig: &[u8], now: &[u8]) -> Vec<Rewrite> {
    assert_eq!(orig.len(), now.len());
    let mut runs: Vec<Range<usize>> = Vec::new();
    for page in dirty_page_runs(orig, now, CODE_PAGE) {
        for i in page.filter(|&i| orig[i] != now[i]) {
            match runs.last_mut() {
                Some(run) if i - run.end < LOAD_LEN => run.end = i + 1,
                _ => runs.push(i..i + 1),
            }
        }
    }
    runs.into_iter()
        .map(|run| Rewrite { at: at + run.start, original: orig[run.clone()].into(), written: now[run].into() })
        .collect()
}

/// `live` (mapped at `at`) with every run of the sorted `log` whose written bytes still stand put back to its original bytes.
fn before_rewrites(at: usize, live: &[u8], log: &[Rewrite]) -> Vec<u8> {
    let end = at + live.len();
    let mut view = live.to_vec();
    let first = log.partition_point(|r| r.at + r.written.len() <= at);
    for r in log[first..].iter().take_while(|r| r.at < end) {
        let (lo, hi) = (r.at.max(at), (r.at + r.written.len()).min(end));
        let (logged, here) = (lo - r.at..hi - r.at, lo - at..hi - at);
        if live[here.clone()] == r.written[logged.clone()] {
            view[here].copy_from_slice(&r.original[logged]);
        }
    }
    view
}

/// The title's code at `at` as the loader's redirect left it (every TLS-array
/// load a call, `_tls_index` read from the image), read from the `live`
/// bytes there: the direct reads this module wrote are taken back out, and
/// nothing a later write changed is. With `CMAC_TLS_DIRECT=0` it is `live`.
///
/// For code that compares the title's functions with bytes it expects.
pub fn title_code_as_loaded(at: usize, live: &[u8]) -> Vec<u8> {
    before_rewrites(at, live, &REWRITES.lock().unwrap_or_else(PoisonError::into_inner))
}

fn record_rewrites(mut log: Vec<Rewrite>) {
    log.sort_unstable_by_key(|r| r.at);
    *REWRITES.lock().unwrap_or_else(PoisonError::into_inner) = log;
}

/// Rewrites every `mov r64, gs:[0x58]` in `code` (mapped at `at`) as a call into `thunks`, as the
/// zero-index redirect does, and returns the loads patched with the runs it changed.
#[cfg(test)]
fn redirect_loads(code: &mut [u8], at: usize, thunks: usize) -> Result<(usize, Vec<Rewrite>)> {
    let orig = code.to_vec();
    let patched = patch(code, at, thunks, &[])?;
    Ok((patched, rewrites_between(at, &orig, code)))
}

/// A switch of ours that is off: on with `1`, off with anything else.
fn switch_on(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v == "1")
}

/// `CMAC_TLS_DIRECT` (`0` turns it off): thread-local reads of the title
/// without a call where the proof holds (More Better's keep-index switch, on
/// by default there and, since 2026-12-22, here). Read once.
pub(crate) fn direct_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on_unless_off("CMAC_TLS_DIRECT"))
}

/// `CMAC_TLS_ELIDE` (`0` turns it off), with [`direct_enabled`]: also elide
/// provably dead MSVC `__dyn_tls_on_demand_init` guards (More Better's elide
/// switch, on by default there and, since 2026-12-22, here): see the module
/// text for the one thread it is not equal on.
fn elide_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on_unless_off("CMAC_TLS_ELIDE"))
}

/// `CMAC_TLS_LEGACY_47118ED=1`: More Better's older, more conservative
/// matcher (its 21,012-thunk one), kept for A/B comparison as it keeps it.
fn legacy_47118ed_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch_on("CMAC_TLS_LEGACY_47118ED"))
}

/// (RVA, length) of each executable section, as the parent's redirect walks them.
fn exec_sections(info: &ImageInfo) -> impl Iterator<Item = (usize, usize)> + '_ {
    info.sections
        .iter()
        .filter(|s| s.characteristics & SCN_MEM_EXECUTE != 0)
        .map(|s| (s.rva as usize, s.virtual_size as usize))
}

/// Copies the title's code before the parent's redirect rewrites it, for
/// [`commit`] to plan on. Does nothing (reads nothing, keeps nothing) with
/// `CMAC_TLS_DIRECT=0`.
///
/// # Safety
/// `base` is the image `info` describes, mapped and not yet running.
pub(crate) unsafe fn before_redirect(base: usize, info: &ImageInfo, hash: &blake3::Hash) {
    if !direct_enabled() {
        return;
    }
    let began = speed::phases_on().then(std::time::Instant::now);
    // SAFETY: forwarded from the caller.
    let snapshot = unsafe { snapshot_of(base, info, hash) };
    *SNAPSHOT.lock().unwrap_or_else(PoisonError::into_inner) = Some(snapshot);
    if let Some(began) = began {
        speed::snapshot_took(began.elapsed());
    }
}

/// Right after the parent's redirect, with `CMAC_AMD_TLS_PLAN_PARALLEL` only (the AMD speed
/// plan's sc-everything-13): starts the plan of [`commit`] on a worker, from the copy
/// [`before_redirect`] kept, so that it overlaps the rest of the setup. Unasked (every other card
/// and run), or with `CMAC_TLS_DIRECT=0`, it does nothing.
///
/// # Safety
/// `base` is the image `info` describes, mapped, redirected and not yet running.
pub(crate) unsafe fn after_redirect(base: usize, info: &ImageInfo) {
    if !direct_enabled() || !speed::parallel_on() {
        return;
    }
    // SAFETY: forwarded from the caller.
    unsafe { speed::spawn(base, info) };
}

/// The copy [`before_redirect`] keeps: the executable sections, and only on the 1.0.2.1 build.
///
/// # Safety
/// See [`before_redirect`].
unsafe fn snapshot_of(base: usize, info: &ImageInfo, hash: &blake3::Hash) -> Snapshot {
    let build = hash.to_hex().starts_with(BUILD_1_0_2_1);
    let sections = if build && info.tls.is_some() {
        exec_sections(info)
            .map(|(rva, len)| {
                // SAFETY: a mapped section of the image, before anything rewrote it.
                (rva, unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) }.to_vec())
            })
            .collect()
    } else {
        Vec::new()
    };
    Snapshot { base, build, sections }
}

/// What became of the loads the parent's redirect found.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Counts {
    /// Loads of the TLS array the parent turned into calls.
    found: usize,
    /// Read directly again: the load is back in the place of the call.
    direct: usize,
    /// Gone with a guard that was elided (`CMAC_TLS_ELIDE=1`).
    elided: usize,
    /// Kept the call: the proof does not cover the site.
    kept_unproven: usize,
    /// Kept the call: the plan had the site, and something else changed code
    /// in its function since the parent's redirect.
    kept_beside_foreign: usize,
    /// No longer the parent's call: another hook owns the site's bytes.
    foreign_sites: usize,
    /// Functions (or gaps between functions) rewritten.
    units_rewritten: usize,
    /// Functions the plan would have rewritten and another hook wrote into.
    units_kept_foreign: usize,
    /// Bytes of the title's code that are neither the original's nor the parent's redirect.
    foreign_bytes: usize,
}

impl Counts {
    fn rewritten(&self) -> usize {
        self.direct + self.elided
    }

    fn left(&self) -> usize {
        self.found - self.rewritten()
    }
}

/// The plan for the live image: its code as it will stand.
struct DirectPlan {
    sections: Vec<Vec<u8>>,
    counts: Counts,
    /// Whether the keep-index proof held for the image (else only elision, if on).
    keep_index: bool,
    elide_stats: ElideStats,
    keep_idx_stats: KeepIdxStats,
    dyn_tls_init_rva: Option<u32>,
}

/// The function `off` (an offset into the section at `section_rva`, `len`
/// bytes) lies in, or the gap between functions, as offsets into the
/// section. A unit of the planner is never larger than this.
fn unit_bounds(section_rva: usize, len: usize, pdata_funcs: &[(u32, u32)], off: usize) -> Option<Range<usize>> {
    let rva = section_rva + off;
    let sec_end = section_rva + len;
    let idx = pdata_funcs.partition_point(|&(b, _)| b as usize <= rva);
    let (lo, hi) = if idx > 0 && rva < pdata_funcs[idx - 1].1 as usize {
        (pdata_funcs[idx - 1].0 as usize, pdata_funcs[idx - 1].1 as usize)
    } else {
        let lo = if idx > 0 { (pdata_funcs[idx - 1].1 as usize).max(section_rva) } else { section_rva };
        let hi = if idx < pdata_funcs.len() { (pdata_funcs[idx].0 as usize).min(sec_end) } else { sec_end };
        (lo, hi)
    };
    (lo >= section_rva && hi <= sec_end && lo <= rva && rva < hi).then(|| lo - section_rva..hi - section_rva)
}

/// The half of the plan that needs the original code alone, and the time.
struct UnitPlan {
    /// What the parent's redirect left of each section: every load a call.
    baseline: Vec<Vec<u8>>,
    /// LARP More Better's plan for it, with the index pinned in the code.
    planned: PlannedImage,
    /// Loads the parent's redirect found.
    found: usize,
    /// With `timed` (the speed plan's phase log only): microseconds of the baseline patch and of
    /// [`plan_sections`]; 0 else.
    micros: [u64; 2],
}

/// Plans the direct reads for an image whose code was `sections` before the
/// parent's redirect and is `live` now: [`plan_units`], then [`take_units`].
#[cfg(test)]
fn plan_direct(
    sections: &[SectionInput<'_>],
    live: &[&[u8]],
    thunks: usize,
    tls_idx_rva: usize,
    index: u32,
    tls_callback_rvas: &[u32],
    pdata_funcs: &[(u32, u32)],
    chained_pdata: &HashSet<(u32, u32)>,
    iat_arity: &HashMap<u32, u8>,
    elide_on: bool,
    legacy_47118ed: bool,
) -> Result<DirectPlan> {
    let plan = plan_units(
        sections,
        thunks,
        tls_idx_rva,
        index,
        tls_callback_rvas,
        pdata_funcs,
        chained_pdata,
        iat_arity,
        elide_on,
        legacy_47118ed,
        false,
    )?;
    take_units(sections, &plan, live, pdata_funcs)
}

/// The plan of LARP More Better, made on the original code, with the index
/// pinned in the code and the stricter proofs, beside what the parent's
/// redirect made of the same code.
fn plan_units(
    sections: &[SectionInput<'_>],
    thunks: usize,
    tls_idx_rva: usize,
    index: u32,
    tls_callback_rvas: &[u32],
    pdata_funcs: &[(u32, u32)],
    chained_pdata: &HashSet<(u32, u32)>,
    iat_arity: &HashMap<u32, u8>,
    elide_on: bool,
    legacy_47118ed: bool,
    timed: bool,
) -> Result<UnitPlan> {
    let began = timed.then(std::time::Instant::now);
    let mut baseline: Vec<Vec<u8>> = Vec::with_capacity(sections.len());
    let mut found = 0;
    for sec in sections {
        let mut code = sec.bytes.to_vec();
        found += patch(&mut code, sec.start_va, thunks, &[])?;
        baseline.push(code);
    }
    let patched = began.map(|b| (b.elapsed(), std::time::Instant::now()));
    let planned = plan_sections(
        sections,
        thunks,
        tls_idx_rva,
        index,
        tls_callback_rvas,
        pdata_funcs,
        chained_pdata,
        iat_arity,
        elide_on,
        true,
        legacy_47118ed,
        IndexMode::Pinned,
        true,
    )?;
    let micros = patched.map_or([0; 2], |(patch, at)| [speed::micros(patch), speed::micros(at.elapsed())]);
    Ok(UnitPlan { baseline, planned, found, micros })
}

/// Takes the plan over into the code as it is `live` now, one unit (a
/// `.pdata` function, or a gap between two) at a time, and only where the
/// live unit is exactly what the parent's redirect left: a unit with a
/// foreign byte stays as it is, whole. So the result differs from `live`
/// only inside units no other hook wrote into. This is the hook-overlap
/// check, and it is cheap: it is run on code read the moment before the
/// commit.
fn take_units(
    sections: &[SectionInput<'_>],
    plan: &UnitPlan,
    live: &[&[u8]],
    pdata_funcs: &[(u32, u32)],
) -> Result<DirectPlan> {
    if sections.len() != live.len() || sections.iter().zip(live).any(|(s, l)| s.bytes.len() != l.len()) {
        bail!("the live code is not the size of its copy");
    }
    let (baseline, planned) = (&plan.baseline, &plan.planned);
    let mut counts = Counts { found: plan.found, ..Counts::default() };
    let mut out: Vec<Vec<u8>> = Vec::with_capacity(sections.len());
    for (s, sec) in sections.iter().enumerate() {
        let (orig, base, plan, now) = (sec.bytes, &baseline[s], &planned.sections[s], live[s]);
        let n = orig.len();
        counts.foreign_bytes += base.iter().zip(now).filter(|(b, l)| b != l).count();
        let mut fin = now.to_vec();
        let mut i = 0;
        while i < n {
            if base[i] == plan[i] {
                i += 1;
                continue;
            }
            let Some(unit) = unit_bounds(sec.section_rva, n, pdata_funcs, i) else {
                bail!("a planned change at {:#x} is in no function and no gap", sec.section_rva + i);
            };
            if now[unit.clone()] == base[unit.clone()] {
                fin[unit.clone()].copy_from_slice(&plan[unit.clone()]);
                counts.units_rewritten += 1;
            } else {
                counts.units_kept_foreign += 1;
            }
            i = unit.end;
        }
        // What became of each load, found as the parent's redirect finds them.
        let mut i = 0;
        while i + LOAD_LEN <= n {
            if match_gs_load(orig, i).is_none() {
                i += 1;
                continue;
            }
            let site = i..i + LOAD_LEN;
            if now[site.clone()] != base[site.clone()] {
                counts.foreign_sites += 1;
            } else if fin[site.clone()] == base[site.clone()] {
                if plan[site.clone()] == base[site.clone()] {
                    counts.kept_unproven += 1;
                } else {
                    counts.kept_beside_foreign += 1;
                }
            } else if fin[site.clone()] == orig[site.clone()] {
                counts.direct += 1;
            } else {
                counts.elided += 1;
            }
            i += LOAD_LEN;
        }
        out.push(fin);
    }
    Ok(DirectPlan {
        sections: out,
        counts,
        keep_index: planned.keep_idx_active,
        elide_stats: planned.elide_stats,
        keep_idx_stats: planned.keep_idx_stats,
        dyn_tls_init_rva: planned.dyn_tls_init_rva,
    })
}

/// The parent's thunk for `reg`: `mov r, gs:[0x58]; lea r, [r + index * 8]; ret`.
fn thunk_code(reg: u8, index: u32) -> Vec<u8> {
    let (r, low) = (reg >> 3, reg & 7);
    let mut code = vec![0x65, 0x48 | r << 2, 0x8B, low << 3 | 4, 0x25, 0x58, 0, 0, 0];
    code.extend([0x48 | r << 2 | r, 0x8D, 0x80 | low << 3 | low]);
    if low == 4 {
        code.push(0x24); // SIB: [r12 + disp32]
    }
    code.extend((index * 8).to_le_bytes());
    code.push(0xC3);
    code
}

/// Where the parent put its thunks: the target of a redirected load, taken
/// only if the sixteen thunks for `index` stand there (`read` copies bytes of
/// this process, and says whether it could).
fn find_thunks(
    sections: &[SectionInput<'_>],
    live: &[&[u8]],
    index: u32,
    read: impl Fn(usize, &mut [u8]) -> bool,
) -> Result<usize> {
    let mut tried = 0;
    for (sec, now) in sections.iter().zip(live) {
        let mut i = 0;
        while i + LOAD_LEN <= sec.bytes.len() {
            let Some(reg) = match_gs_load(sec.bytes, i) else {
                i += 1;
                continue;
            };
            let c = &now[i..i + LOAD_LEN];
            if c[0] == 0xE8 && c[5..] == [0x0F, 0x1F, 0x40, 0x00] {
                let rel = i64::from(i32::from_le_bytes(c[1..5].try_into().unwrap()));
                let target = (sec.start_va + i + 5) as i64 + rel;
                let table = target - i64::from(reg) * THUNK_SIZE as i64;
                if table > 0 {
                    let table = table as usize;
                    let stands = (0..16u8).all(|r| {
                        let want = thunk_code(r, index);
                        let mut got = vec![0u8; want.len()];
                        read(table + usize::from(r) * THUNK_SIZE, &mut got) && got == want
                    });
                    if stands {
                        return Ok(table);
                    }
                }
            }
            tried += 1;
            if tried == 256 {
                bail!("none of the first 256 loads calls the loader's thunks");
            }
            i += LOAD_LEN;
        }
    }
    bail!("no load of the title calls the loader's thunks")
}

/// Copies `out.len()` bytes of this process at `at`, if they can be read.
fn read_own(at: usize, out: &mut [u8]) -> bool {
    let mut done = 0usize;
    // SAFETY: the kernel copies at most `out.len()` bytes into `out`, and
    // fails where there is nothing to read.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), out.len(), &mut done) };
    ok != 0 && done == out.len()
}

/// What [`commit`] did, for its log line.
struct Done {
    index: u32,
    plan_counts: Counts,
    keep_index: bool,
    elide_stats: ElideStats,
    keep_idx_stats: KeepIdxStats,
    dirty_pages: usize,
    total_pages: usize,
    ms: u128,
}

/// Makes the direct reads in the live image, or leaves it as it is.
///
/// # Safety
/// See [`commit`].
unsafe fn commit_plan(
    base: usize,
    info: &ImageInfo,
    snapshot: Option<Snapshot>,
    elide_on: bool,
    legacy_47118ed: bool,
    phases: &mut speed::Phases,
    early: Option<speed::Early>,
) -> Result<Done> {
    let began = std::time::Instant::now();
    let Some(snap) = snapshot else {
        bail!("there is no copy of the title's code from before the loader's redirect");
    };
    // SAFETY: forwarded from the caller.
    let prep = unsafe { prep_of(base, info, &snap) }?;
    phases.mark(speed::PREP);
    let Prep { index, tls_idx_rva, ref pdata_funcs, ref chained_pdata, ref iat_arity } = prep;
    let Some(tls) = &info.tls else {
        unreachable!("prep_of checked the TLS directory");
    };
    let read_live = || -> Vec<Vec<u8>> {
        snap.sections
            .iter()
            .map(|(rva, orig)| {
                // SAFETY: the same mapped section the copy was made from.
                unsafe { std::slice::from_raw_parts((base + rva) as *const u8, orig.len()) }.to_vec()
            })
            .collect()
    };
    let inputs: Vec<SectionInput<'_>> = snap
        .sections
        .iter()
        .map(|(rva, orig)| SectionInput { start_va: base + rva, section_rva: *rva, bytes: orig.as_slice() })
        .collect();
    let thunks = {
        let live = read_live();
        let live_refs: Vec<&[u8]> = live.iter().map(Vec::as_slice).collect();
        find_thunks(&inputs, &live_refs, index, read_own)?
    };
    phases.mark(speed::THUNKS);
    // The speed plan's worker made the same plan from the same inputs, or it is made here, as
    // without it: an early plan is taken only when every input it was made from is this one.
    let early = early.and_then(|e| e.take_if_same(&prep, thunks, &tls.callback_rvas, elide_on, legacy_47118ed));
    let units = match early {
        Some(units) => {
            phases.used_early(units.micros);
            units
        }
        None => {
            let units = plan_units(
                &inputs,
                thunks,
                tls_idx_rva,
                index,
                &tls.callback_rvas,
                pdata_funcs,
                chained_pdata,
                iat_arity,
                elide_on,
                legacy_47118ed,
                phases.on(),
            )?;
            phases.planned_here(units.micros);
            units
        }
    };
    // The plan took its time. The live code is read only now, the moment before the
    // commit, so that a hook placed meanwhile is seen like every other.
    let live = read_live();
    let live_refs: Vec<&[u8]> = live.iter().map(Vec::as_slice).collect();
    let plan = take_units(&inputs, &units, &live_refs, pdata_funcs)?;
    drop(units);
    phases.mark(speed::TAKE);
    // SAFETY: mapped sections whose code no thread runs yet, with owned copies and plans.
    let (dirty_pages, total_pages) = unsafe {
        commit_dirty_pages(
            inputs
                .iter()
                .zip(&live)
                .zip(&plan.sections)
                .map(|((sec, now), fin)| (sec.start_va, now.as_slice(), fin.as_slice())),
        )?
    };
    record_rewrites(
        inputs
            .iter()
            .zip(&live)
            .zip(&plan.sections)
            .flat_map(|((sec, now), fin)| rewrites_between(sec.start_va, now, fin))
            .collect(),
    );
    if plan.counts.elided > 0
        && let Some(rva) = plan.dyn_tls_init_rva
    {
        DYN_TLS_INIT_TARGET_RVA.store(rva, Ordering::Release);
    }
    phases.mark(speed::COMMIT);
    let ms = began.elapsed().as_millis();
    phases.committed(&plan.sections);
    Ok(Done {
        index,
        plan_counts: plan.counts,
        keep_index: plan.keep_index,
        elide_stats: plan.elide_stats,
        keep_idx_stats: plan.keep_idx_stats,
        dirty_pages,
        total_pages,
        ms,
    })
}

/// What the plan is made from, besides the copy of the code and the thunks: read from the
/// mapped image after the parent's redirect, and the same until the title runs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Prep {
    index: u32,
    tls_idx_rva: usize,
    pdata_funcs: Vec<(u32, u32)>,
    chained_pdata: HashSet<(u32, u32)>,
    iat_arity: HashMap<u32, u8>,
}

/// The checks [`commit_plan`] makes before it plans, in its order, and what they read.
///
/// # Safety
/// `base` is the image `info` describes, mapped and redirected.
unsafe fn prep_of(base: usize, info: &ImageInfo, snap: &Snapshot) -> Result<Prep> {
    if snap.base != base {
        bail!("the copy from before the loader's redirect is of another image");
    }
    if !snap.build {
        bail!("this is not the 1.0.2.1 build of the game (its hash does not start with {BUILD_1_0_2_1})");
    }
    let Some(tls) = &info.tls else {
        bail!("the title has no static TLS");
    };
    let Some(index) = super::title_tls_index().filter(|&i| i != 0) else {
        bail!("the title's TLS index is 0 or not known, so its loads were not redirected");
    };
    if index >= 1 << 20 {
        bail!("TLS index {index} is out of the range this was written for");
    }
    // SAFETY: the TLS directory is in the image, and the OS relocated the pointer.
    let index_at = unsafe {
        ((base + tls.directory_rva as usize + TLS64_ADDRESS_OF_INDEX) as *const usize).read_unaligned()
    };
    let tls_idx_rva = index_at.wrapping_sub(base);
    if tls_idx_rva.checked_add(4).is_none_or(|end| end > info.size_of_image as usize) {
        bail!("the image's _tls_index is not inside the image");
    }
    // SAFETY: inside the mapped image, as just checked.
    if unsafe { (index_at as *const u32).read_unaligned() } != 0 {
        bail!("the image's _tls_index is not 0, so the loader's redirect is not in place");
    }
    let (pdata_funcs, chained_pdata) = read_pdata_funcs(base, info);
    if pdata_funcs.is_empty() {
        bail!("the title has no function table (.pdata)");
    }
    let iat_arity = build_iat_arity_map(info);
    Ok(Prep { index, tls_idx_rva, pdata_funcs, chained_pdata, iat_arity })
}

/// Makes the direct reads, after every hook is in and before the title runs,
/// and says in one log line what the setting is and what was done: sites
/// found, rewritten, left. With `CMAC_TLS_DIRECT=0` it only says so. Whatever
/// fails, the title's code stays as it was: every read keeps its call.
///
/// # Safety
/// `base` is the image `info` describes. No thread runs its code yet, and
/// none starts to before this returns.
pub(crate) unsafe fn commit(base: usize, info: &ImageInfo) {
    DYN_TLS_INIT_TARGET_RVA.store(u32::MAX, Ordering::Release);
    if !direct_enabled() {
        tracing::info!(
            "static TLS: direct reads off (CMAC_TLS_DIRECT=0): every thread-local read of the title keeps its call"
        );
        return;
    }
    // The speed plan's phases (`cmac_loader::set_tls_plan`; off unless asked, and then nothing
    // is timed, joined or hashed), and its worker's plan if one was started.
    let mut phases = speed::Phases::start();
    let (worked, early) = speed::join(&mut phases);
    let snapshot = worked.or_else(|| SNAPSHOT.lock().unwrap_or_else(PoisonError::into_inner).take());
    let (elide_on, legacy_47118ed) = (elide_enabled(), legacy_47118ed_enabled());
    // SAFETY: forwarded from the caller.
    let result = unsafe { commit_plan(base, info, snapshot, elide_on, legacy_47118ed, &mut phases, early) };
    phases.report(result.is_ok());
    match result {
        Ok(done) => {
            let c = done.plan_counts;
            tracing::info!(
                found = c.found,
                rewritten = c.rewritten(),
                left = c.left(),
                direct = c.direct,
                elided = c.elided,
                left_unproven = c.kept_unproven,
                left_beside_a_hook = c.kept_beside_foreign,
                left_hooked = c.foreign_sites,
                functions_rewritten = c.units_rewritten,
                functions_left_for_a_hook = c.units_kept_foreign,
                foreign_bytes = c.foreign_bytes,
                index = done.index,
                keep_index_proof = done.keep_index,
                scaled_native = done.keep_idx_stats.scaled_native,
                mixed_rewritten = done.keep_idx_stats.mixed_rewritten,
                guards_skipped = done.elide_stats.guards_skipped,
                slide_inlined = done.elide_stats.slide_inlined,
                cmp_je_nopped = done.elide_stats.cmp_je_nopped,
                dirty_pages = done.dirty_pages,
                total_pages = done.total_pages,
                ms = done.ms,
                "static TLS: direct reads on (CMAC_TLS_DIRECT=1, CMAC_TLS_ELIDE={}, CMAC_TLS_LEGACY_47118ED={}): sites found, rewritten, left",
                u8::from(elide_on),
                u8::from(legacy_47118ed),
            );
        }
        Err(why) => tracing::warn!(
            why = %format!("{why:#}"),
            "static TLS: direct reads asked for (CMAC_TLS_DIRECT=1) and not made: every thread-local read of the title keeps its call"
        ),
    }
}

/// With guards elided (`CMAC_TLS_ELIDE=1` and at least one elided): runs the
/// title's verified CRT `__dyn_tls_init`, and only it, as a thread attach on
/// the calling thread (the title's main thread, after `DLL_PROCESS_ATTACH`
/// and before the image counts as attached), as LARP More Better does. Every
/// thread made later gets it with the other TLS callbacks. Does nothing else.
///
/// # Safety
/// Runs title code: the image at `base` (`info`, handle `module`) is bound
/// and its `DLL_PROCESS_ATTACH` callbacks have run on this thread.
pub(crate) unsafe fn main_thread_attach(module: *mut c_void, base: usize, info: &ImageInfo) {
    let rva = DYN_TLS_INIT_TARGET_RVA.load(Ordering::Acquire);
    if rva == u32::MAX || !info.tls.as_ref().is_some_and(|tls| tls.callback_rvas.contains(&rva)) {
        return;
    }
    type TlsCallback = unsafe extern "system" fn(*mut c_void, u32, *mut c_void);
    // SAFETY: `rva` is one of the image's own TLS callbacks.
    let callback: TlsCallback = unsafe { std::mem::transmute(base + rva as usize) };
    // SAFETY: forwarded from the caller.
    unsafe { callback(module, DLL_THREAD_ATTACH, std::ptr::null_mut()) };
}

/// Signature of MSVC's `__dyn_tls_on_demand_init` thunk (`0x55db994` in the 1.0.2.1 build):
/// `xor r8d, r8d; xor ecx, ecx; lea edx, [r8 + 2]; jmp rel32 __dyn_tls_init`.
const DYN_TLS_INIT_SIG: [u8; 10] = [0x45, 0x33, 0xC0, 0x33, 0xC9, 0x41, 0x8D, 0x50, 0x02, 0xE9];

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct ElideStats {
    guards_skipped: usize,
    slide_inlined: usize,
    cmp_je_nopped: usize,
}

impl ElideStats {
    fn merge(&mut self, other: Self) {
        self.guards_skipped += other.guards_skipped;
        self.slide_inlined += other.slide_inlined;
        self.cmp_je_nopped += other.cmp_je_nopped;
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct KeepIdxStats {
    scaled_native: usize,
    mixed_rewritten: usize,
}

impl KeepIdxStats {
    fn merge(&mut self, other: Self) {
        self.scaled_native += other.scaled_native;
        self.mixed_rewritten += other.mixed_rewritten;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScaledRewrite {
    off: usize,
    len: usize,
    dst_reg: u8,
    base_reg: u8,
}

/// In-place rewrite of `mov r32, dword ptr [rip + _tls_index]` (`6/7` bytes) to
/// `mov r32, 0; nop` (`5/6` bytes + 1-byte NOP, zero flags modified) for units where
/// an index register exits the unit or a scaled load's base crosses an indirect/external edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ZeroIdxRewrite {
    off: usize,
    len: usize,
    dst_reg: u8,
}

struct SectionInput<'a> {
    start_va: usize,
    section_rva: usize,
    bytes: &'a [u8],
}

struct PlannedImage {
    sections: Vec<Vec<u8>>,
    #[cfg_attr(not(test), allow(dead_code))]
    patched_thunks: usize,
    keep_idx_active: bool,
    elide_stats: ElideStats,
    keep_idx_stats: KeepIdxStats,
    dyn_tls_init_rva: Option<u32>,
    /// Per section: the `_tls_index` loads of the units that are equal to the zero-index plan.
    #[cfg(test)]
    zero_idx: Vec<Vec<ZeroIdxRewrite>>,
    /// Per section: the `_tls_index` loads of the units that work with the real index.
    #[cfg(test)]
    pin_idx: Vec<Vec<ZeroIdxRewrite>>,
}

/// Where the units that work with the real index get it from. Not in LARP
/// More Better, which only has [`IndexMode::Global`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IndexMode {
    /// As LARP More Better: the image's `_tls_index` holds the OS index, and
    /// the units equal to the zero-index plan get `mov r32, 0` in the place
    /// of their `_tls_index` loads.
    #[cfg_attr(not(test), allow(dead_code))]
    Global,
    /// The image's `_tls_index` stays 0, and the units that work with the
    /// real index get `mov r32, <index>` in the place of their `_tls_index`
    /// loads. The units equal to the zero-index plan keep their loads, so
    /// they are byte for byte the zero-index plan.
    Pinned,
}

/// LARP More Better's planner as it is there (`IndexMode::Global`, without
/// the two stricter proofs), for its tests. Each run also makes the plan
/// this module ships (`IndexMode::Pinned`, strict) and holds the two against
/// each other: see [`assert_pinned_plan_is_the_global_one`].
#[cfg(test)]
fn plan_sections_transactional(
    sections: &[SectionInput<'_>],
    thunks: usize,
    tls_idx_rva: usize,
    index: u32,
    tls_callback_rvas: &[u32],
    pdata_funcs: &[(u32, u32)],
    chained_pdata: &HashSet<(u32, u32)>,
    iat_arity: &HashMap<u32, u8>,
    elide_on: bool,
    keep_idx_on: bool,
    legacy_47118ed: bool,
) -> Result<PlannedImage> {
    let plan = |mode, strict| {
        plan_sections(
            sections,
            thunks,
            tls_idx_rva,
            index,
            tls_callback_rvas,
            pdata_funcs,
            chained_pdata,
            iat_arity,
            elide_on,
            keep_idx_on,
            legacy_47118ed,
            mode,
            strict,
        )
    };
    let theirs = plan(IndexMode::Global, false)?;
    for strict in [false, true] {
        let global = plan(IndexMode::Global, strict)?;
        let pinned = plan(IndexMode::Pinned, strict)?;
        assert_pinned_plan_is_the_global_one(sections, index, &global, &pinned);
        if strict && global.keep_idx_active {
            // The stricter proofs only ever keep more calls.
            assert!(theirs.keep_idx_active);
            assert!(global.patched_thunks >= theirs.patched_thunks);
        }
    }
    Ok(theirs)
}

/// The pinned plan is the global one but for the `_tls_index` loads: where
/// the global plan keeps a load (which reads the real index there), the
/// pinned one has `mov r32, <index>`, and where the global plan has
/// `mov r32, 0`, the pinned one keeps the load (which reads 0 there). So
/// every instruction of the two computes the same values.
#[cfg(test)]
fn assert_pinned_plan_is_the_global_one(
    sections: &[SectionInput<'_>],
    index: u32,
    global: &PlannedImage,
    pinned: &PlannedImage,
) {
    assert_eq!(global.keep_idx_active, pinned.keep_idx_active);
    assert_eq!(global.patched_thunks, pinned.patched_thunks);
    assert_eq!(global.keep_idx_stats, pinned.keep_idx_stats);
    assert_eq!(global.elide_stats, pinned.elide_stats);
    assert_eq!(global.zero_idx, pinned.zero_idx);
    assert_eq!(global.pin_idx, pinned.pin_idx);
    for (i, sec) in sections.iter().enumerate() {
        let mut expected = global.sections[i].clone();
        for rw in &global.zero_idx[i] {
            // The global plan wrote `mov r32, 0` here; the load itself is in the input,
            // unless the elision pass ran over it first, and then it is not a load any more.
            let mut zero = sec.bytes.to_vec();
            apply_idx_imm_rewrite(&mut zero, *rw, 0);
            assert_eq!(expected[rw.off..rw.off + rw.len], zero[rw.off..rw.off + rw.len]);
            expected[rw.off..rw.off + rw.len].copy_from_slice(&sec.bytes[rw.off..rw.off + rw.len]);
        }
        for rw in &global.pin_idx[i] {
            assert_eq!(expected[rw.off..rw.off + rw.len], sec.bytes[rw.off..rw.off + rw.len]);
            apply_idx_imm_rewrite(&mut expected, *rw, index);
        }
        assert_eq!(expected, pinned.sections[i], "section {i}");
        if !global.keep_idx_active {
            assert!(global.zero_idx[i].is_empty() && global.pin_idx[i].is_empty());
        }
    }
}

/// Two-phase transactional planner over private section copies.
///
/// Never mutates live title memory directly. Runs optional elision first, snapshots
/// post-elide buffers, then attempts `KEEP_INDEX` across ALL sections; if ANY
/// section fails dataflow verification (e.g., an escaped base register), rolls back
/// EVERY section cleanly to the zero-index plan before returning.
///
/// `mode` and `strict` are not in LARP More Better: see [`IndexMode`] and
/// [`analyze_keep_index`].
fn plan_sections(
    sections: &[SectionInput<'_>],
    thunks: usize,
    tls_idx_rva: usize,
    index: u32,
    tls_callback_rvas: &[u32],
    pdata_funcs: &[(u32, u32)],
    chained_pdata: &HashSet<(u32, u32)>,
    iat_arity: &HashMap<u32, u8>,
    elide_on: bool,
    keep_idx_on: bool,
    legacy_47118ed: bool,
    mode: IndexMode,
    strict: bool,
) -> Result<PlannedImage> {
    let mut elide_stats = ElideStats::default();
    let mut dyn_tls_init_rva: Option<u32> = None;

    // Phase 1A: Stage private copies and optionally apply verified guard elision.
    let mut staged_after_elide: Vec<Vec<u8>> = Vec::with_capacity(sections.len());
    let mut elide_skips_per_sec: Vec<Vec<usize>> = Vec::with_capacity(sections.len());
    for sec in sections {
        let mut buf = sec.bytes.to_vec();
        let skips = if elide_on && !pdata_funcs.is_empty() {
            let (skips, stats, found_cb) = elide_dyn_tls_guards(
                &mut buf,
                sec.section_rva,
                tls_idx_rva,
                index,
                tls_callback_rvas,
                pdata_funcs,
            );
            if let Some(cb) = found_cb {
                dyn_tls_init_rva = Some(cb);
            }
            elide_stats.merge(stats);
            skips
        } else {
            Vec::new()
        };
        staged_after_elide.push(buf);
        elide_skips_per_sec.push(skips);
    }

    // Phase 1B: Attempt KEEP_INDEX across ALL sections on private copies.
    let mut keep_idx_active = keep_idx_on && !pdata_funcs.is_empty();
    let mut keep_idx_stats = KeepIdxStats::default();
    let mut final_sections = staged_after_elide.clone();
    let mut final_skips = elide_skips_per_sec.clone();

    #[cfg(test)]
    let mut zero_idx: Vec<Vec<ZeroIdxRewrite>> = vec![Vec::new(); sections.len()];
    #[cfg(test)]
    let mut pin_idx: Vec<Vec<ZeroIdxRewrite>> = vec![Vec::new(); sections.len()];
    if keep_idx_active {
        let mut per_sec_plans: Vec<KeepPlan> = Vec::with_capacity(sections.len());
        for (i, sec) in sections.iter().enumerate() {
            match analyze_keep_index(
                &staged_after_elide[i],
                sec.section_rva,
                tls_idx_rva,
                &elide_skips_per_sec[i],
                pdata_funcs,
                chained_pdata,
                iat_arity,
                legacy_47118ed,
                strict,
            ) {
                Some(plan) => per_sec_plans.push(plan),
                None => {
                    keep_idx_active = false;
                    tracing::warn!(
                        section_rva = format_args!("{:#x}", sec.section_rva),
                        "static TLS: keep-index verification rejected; rolling back ALL sections to _tls_index=0"
                    );
                    break;
                }
            }
        }
        if keep_idx_active {
            for (i, plan) in per_sec_plans.into_iter().enumerate() {
                for rw in plan.rewrites {
                    apply_scaled_to_zero_rewrite(&mut final_sections[i], rw);
                }
                match mode {
                    IndexMode::Global => {
                        for &zrw in &plan.zero_idx {
                            apply_zero_idx_rewrite(&mut final_sections[i], zrw);
                        }
                    }
                    IndexMode::Pinned => {
                        for &prw in &plan.pin_idx {
                            apply_idx_imm_rewrite(&mut final_sections[i], prw, index);
                        }
                    }
                }
                final_skips[i].extend(plan.extra_skips);
                final_skips[i].sort_unstable();
                final_skips[i].dedup();
                keep_idx_stats.merge(plan.stats);
                #[cfg(test)]
                {
                    zero_idx[i] = plan.zero_idx;
                    pin_idx[i] = plan.pin_idx;
                }
            }
        }
    }

    // Phase 1C: Apply thunk calls on private staged buffers; fail before any live write.
    let mut patched_thunks = 0usize;
    for (i, sec) in sections.iter().enumerate() {
        patched_thunks += patch(&mut final_sections[i], sec.start_va, thunks, &final_skips[i])?;
    }

    let recorded_cb = (elide_stats.guards_skipped > 0 || elide_stats.cmp_je_nopped > 0)
        .then_some(dyn_tls_init_rva)
        .flatten();

    Ok(PlannedImage {
        sections: final_sections,
        patched_thunks,
        keep_idx_active,
        elide_stats,
        keep_idx_stats,
        dyn_tls_init_rva: recorded_cb,
        #[cfg(test)]
        zero_idx,
        #[cfg(test)]
        pin_idx,
    })
}

/// Coalesces adjacent changed pages, clipping the last run to the section size.
fn dirty_page_runs(orig: &[u8], planned: &[u8], page_size: usize) -> Vec<Range<usize>> {
    assert_eq!(orig.len(), planned.len());
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (page, (before, after)) in orig.chunks(page_size).zip(planned.chunks(page_size)).enumerate() {
        if before == after {
            continue;
        }
        let start = page * page_size;
        let end = start + before.len();
        if let Some(last) = runs.last_mut().filter(|last| last.end == start) {
            last.end = end;
        } else {
            runs.push(start..end);
        }
    }
    runs
}

/// Commits changed code pages and returns (dirty pages, total pages).
///
/// # Safety
/// The addresses name mapped executable sections whose code cannot run until
/// the commit finishes. The byte slices are owned snapshots outside that image.
unsafe fn commit_dirty_pages<'a>(
    sections: impl IntoIterator<Item = (usize, &'a [u8], &'a [u8])>,
) -> Result<(usize, usize)> {
    let protect = |at: usize, len: usize, protection| {
        let mut old = 0;
        // SAFETY: callers supply addresses in the mapped image.
        if unsafe { VirtualProtect(at as _, len, protection, &mut old) } == 0 {
            bail!(
                "VirtualProtect(code) failed: {}",
                std::io::Error::last_os_error()
            );
        }
        Ok(old)
    };

    let mut committed = Vec::new();
    let result: Result<_> = (|| {
        let (mut dirty_pages, mut total_pages) = (0, 0);
        for (start_va, orig, planned) in sections {
            total_pages += orig.len().div_ceil(CODE_PAGE);
            for run in dirty_page_runs(orig, planned, CODE_PAGE) {
                let at = start_va + run.start;
                let len = run.len();
                let old = protect(at, len, PAGE_EXECUTE_READWRITE)?;
                // Only the bytes that change are written (LARP More Better copies the whole
                // run): a byte of the page that is not ours to change is not touched.
                for i in run.clone().filter(|&i| planned[i] != orig[i]) {
                    // SAFETY: writable, quiescent image and a disjoint heap snapshot.
                    unsafe { ((start_va + i) as *mut u8).write(planned[i]) };
                }
                committed.push((at, &orig[run.clone()], &planned[run], old));
                protect(at, len, old)?;
                // SAFETY: flush only the bytes just written in our image.
                unsafe { FlushInstructionCache(GetCurrentProcess(), at as _, len) };
                dirty_pages += len.div_ceil(CODE_PAGE);
            }
        }
        Ok((dirty_pages, total_pages))
    })();

    if result.is_err() {
        for (at, orig, planned, old) in committed.into_iter().rev() {
            let len = orig.len();
            let restore = (|| {
                protect(at, len, PAGE_EXECUTE_READWRITE)?;
                for i in (0..len).filter(|&i| planned[i] != orig[i]) {
                    // SAFETY: writable image and the disjoint original snapshot.
                    unsafe { ((at + i) as *mut u8).write(orig[i]) };
                }
                let restored = protect(at, len, old);
                // SAFETY: flush the bytes restored in our image.
                unsafe { FlushInstructionCache(GetCurrentProcess(), at as _, len) };
                restored
            })();
            if let Err(error) = restore {
                tracing::error!(at, len, %error, "static TLS: could not roll back code");
            }
        }
    }
    result
}

/// Parses `.pdata` `RUNTIME_FUNCTION` entries and identifies every fragment participating
/// in a `UNW_FLAG_CHAININFO` (`0x04`) or indirect (`unwind_rva & 1 != 0`) unwind chain.
///
/// Both child and parent `(begin_rva, end_rva)` pairs (plus any entry with unreadable or
/// unrecognized `UNWIND_INFO`) are returned in `chained_pdata` so PGO/EH-split switch
/// fragments conservatively treat every instruction as an indirect jump-table target.
fn parse_pdata_and_chained(
    pdata_bytes: &[u8],
    read_rva: impl Fn(u32, &mut [u8]) -> bool,
) -> (Vec<(u32, u32)>, HashSet<(u32, u32)>) {
    const UNW_FLAG_CHAININFO: u8 = 0x04;
    let mut funcs = Vec::with_capacity(pdata_bytes.len() / 12);
    let mut chained: HashSet<(u32, u32)> = HashSet::new();
    for chunk in pdata_bytes.chunks_exact(12) {
        let begin = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
        let end = u32::from_le_bytes(chunk[4..8].try_into().unwrap());
        let unwind_rva = u32::from_le_bytes(chunk[8..12].try_into().unwrap());
        if begin == 0 || end <= begin {
            continue;
        }
        funcs.push((begin, end));

        let mut cur_unwind = unwind_rva;
        for _depth in 0..16 {
            if cur_unwind & 1 != 0 {
                chained.insert((begin, end));
                let mut rf = [0u8; 12];
                if read_rva(cur_unwind & !1, &mut rf) {
                    let pb = u32::from_le_bytes(rf[0..4].try_into().unwrap());
                    let pe = u32::from_le_bytes(rf[4..8].try_into().unwrap());
                    let pu = u32::from_le_bytes(rf[8..12].try_into().unwrap());
                    if pb != 0 && pe > pb {
                        chained.insert((pb, pe));
                    }
                    if pu != cur_unwind {
                        cur_unwind = pu;
                        continue;
                    }
                }
                break;
            }
            let mut hdr = [0u8; 4];
            if !read_rva(cur_unwind, &mut hdr) {
                chained.insert((begin, end));
                break;
            }
            let version = hdr[0] & 0x07;
            let flags = hdr[0] >> 3;
            if version != 1 && version != 2 {
                chained.insert((begin, end));
                break;
            }
            if (flags & UNW_FLAG_CHAININFO) == 0 {
                break;
            }
            chained.insert((begin, end));
            let count_of_codes = hdr[2] as u32;
            let padded_codes = (count_of_codes + 1) & !1;
            let Some(chain_rva) = cur_unwind.checked_add(4 + 2 * padded_codes) else {
                break;
            };
            let mut parent_rf = [0u8; 12];
            if !read_rva(chain_rva, &mut parent_rf) {
                break;
            }
            let pb = u32::from_le_bytes(parent_rf[0..4].try_into().unwrap());
            let pe = u32::from_le_bytes(parent_rf[4..8].try_into().unwrap());
            let pu = u32::from_le_bytes(parent_rf[8..12].try_into().unwrap());
            if pb != 0 && pe > pb {
                chained.insert((pb, pe));
            }
            if pu == cur_unwind {
                break;
            }
            cur_unwind = pu;
        }
    }
    funcs.sort_unstable_by_key(|&(b, _)| b);
    (funcs, chained)
}

/// Reads `(begin_rva, end_rva)` function entries and `UNW_FLAG_CHAININFO` split fragments
/// from the mapped image's `.pdata` section.
fn read_pdata_funcs(base: usize, info: &ImageInfo) -> (Vec<(u32, u32)>, HashSet<(u32, u32)>) {
    let Some(sec) = info
        .sections
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(".pdata"))
    else {
        return (Vec::new(), HashSet::new());
    };
    let len = sec.virtual_size as usize;
    if len < 12 {
        return (Vec::new(), HashSet::new());
    }
    // SAFETY: `.pdata` is a mapped read-only section inside the image.
    let bytes = unsafe { std::slice::from_raw_parts((base + sec.rva as usize) as *const u8, len) };
    parse_pdata_and_chained(bytes, |rva, dst| {
        let rva_u = rva as usize;
        let Some(end) = rva_u.checked_add(dst.len()) else {
            return false;
        };
        let in_sec = info.sections.iter().any(|s| {
            let sr = s.rva as usize;
            let slen = s.virtual_size as usize;
            rva_u >= sr && end <= sr.saturating_add(slen)
        });
        if !in_sec {
            return false;
        }
        // SAFETY: `[rva, rva + dst.len())` is verified within a mapped image section.
        let slice = unsafe { std::slice::from_raw_parts((base + rva_u) as *const u8, dst.len()) };
        dst.copy_from_slice(slice);
        true
    })
}

#[inline]
fn gpr_index(reg: Register) -> Option<u8> {
    match reg.full_register() {
        Register::RAX => Some(0),
        Register::RCX => Some(1),
        Register::RDX => Some(2),
        Register::RBX => Some(3),
        Register::RSP => Some(4),
        Register::RBP => Some(5),
        Register::RSI => Some(6),
        Register::RDI => Some(7),
        Register::R8 => Some(8),
        Register::R9 => Some(9),
        Register::R10 => Some(10),
        Register::R11 => Some(11),
        Register::R12 => Some(12),
        Register::R13 => Some(13),
        Register::R14 => Some(14),
        Register::R15 => Some(15),
        _ => None,
    }
}

#[inline]
fn has_addr_size_override(code: &[u8], off: usize, len: usize) -> bool {
    let end = (off + len).min(code.len());
    for &b in &code[off..end] {
        match b {
            0x67 => return true,
            0x26 | 0x2E | 0x36 | 0x3E | 0x64 | 0x65 | 0x66 | 0xF0 | 0xF2 | 0xF3 | 0x40..=0x4F => continue,
            _ => return false,
        }
    }
    false
}

fn match_gs_load(code: &[u8], pos: usize) -> Option<u8> {
    if pos + LOAD_LEN > code.len() {
        return None;
    }
    let c = &code[pos..pos + LOAD_LEN];
    let rex = c[1];
    let reg = ((c[3] >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
    if c[0] == 0x65
        && (rex == 0x48 || rex == 0x4C)
        && c[2] == 0x8B
        && c[3] & 0xC7 == 0x04
        && c[4..] == [0x25, 0x58, 0, 0, 0]
        && reg != 4
    {
        Some(reg)
    } else {
        None
    }
}

#[inline]
fn match_self_deref(code: &[u8], pos: usize, len: usize, reg: u8) -> bool {
    if len != 3 || pos + 3 > code.len() || (reg & 7) == 4 || (reg & 7) == 5 {
        return false;
    }
    let hi = (reg >> 3) & 1;
    let lo = reg & 7;
    let expected_rex = 0x48 | (hi << 2) | hi;
    let expected_modrm = (lo << 3) | lo;
    code[pos] == expected_rex && code[pos + 1] == 0x8B && code[pos + 2] == expected_modrm
}

#[inline]
fn match_tls_index_load(
    code: &[u8],
    off: usize,
    len: usize,
    section_rva: usize,
    tls_idx_rva: usize,
) -> Option<u8> {
    let (base, hi) = if len == 6 {
        (off, 0u8)
    } else if len == 7 && code[off] == 0x44 {
        (off + 1, 8u8)
    } else {
        return None;
    };
    if code[base] != 0x8B || (code[base + 1] & 0xC7) != 0x05 {
        return None;
    }
    let disp = i32::from_le_bytes(code[base + 2..base + 6].try_into().unwrap()) as isize;
    let target_rva = (section_rva + base + 6).wrapping_add_signed(disp);
    if target_rva != tls_idx_rva {
        return None;
    }
    Some(hi | ((code[base + 1] >> 3) & 7))
}

#[inline]
fn match_tls_block_load(code: &[u8], off: usize, len: usize, arr_reg: u8, idx_reg: u8) -> Option<u8> {
    if len != 4 || off + 4 > code.len() {
        return None;
    }
    let rex = code[off];
    if !matches!(rex, 0x48 | 0x49 | 0x4A | 0x4B | 0x4C | 0x4D | 0x4E | 0x4F)
        || code[off + 1] != 0x8B
        || (code[off + 2] & 0xC7) != 0x04
        || (code[off + 3] & 0xC0) != 0xC0
    {
        return None;
    }
    let blk_reg = ((code[off + 2] >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
    let sib_base = (code[off + 3] & 7) | if rex & 1 != 0 { 8 } else { 0 };
    let sib_idx = ((code[off + 3] >> 3) & 7) | if rex & 2 != 0 { 8 } else { 0 };
    if sib_base == arr_reg && sib_idx == idx_reg {
        Some(blk_reg)
    } else {
        None
    }
}

#[inline]
fn match_tls_guard_cmp(code: &[u8], off: usize, len: usize) -> Option<u8> {
    if len == 7
        && code[off] == 0x80
        && (code[off + 1] & 0xF8) == 0xB8
        && code[off + 2..off + 7] == [0x08, 0, 0, 0, 0]
    {
        Some(code[off + 1] & 7)
    } else if len == 8
        && code[off] == 0x41
        && code[off + 1] == 0x80
        && (code[off + 2] & 0xF8) == 0xB8
        && code[off + 3..off + 8] == [0x08, 0, 0, 0, 0]
    {
        Some(8 | (code[off + 2] & 7))
    } else {
        None
    }
}

fn fill_nops(mut dst: &mut [u8]) {
    const NOPS: [&[u8]; 9] = [
        &[0x90],
        &[0x66, 0x90],
        &[0x0F, 0x1F, 0x00],
        &[0x0F, 0x1F, 0x40, 0x00],
        &[0x0F, 0x1F, 0x44, 0x00, 0x00],
        &[0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00],
        &[0x0F, 0x1F, 0x80, 0x00, 0x00, 0x00, 0x00],
        &[0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00],
        &[0x66, 0x0F, 0x1F, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00],
    ];
    while !dst.is_empty() {
        let take = dst.len().min(9);
        dst[..take].copy_from_slice(NOPS[take - 1]);
        dst = &mut dst[take..];
    }
}

fn emit_jmp_and_nop(code: &mut [u8], from: usize, to: usize, nop_end: usize) {
    let rel8 = (to as isize) - (from as isize + 2);
    let jmp_len = if (-128..=127).contains(&rel8) {
        code[from] = 0xEB;
        code[from + 1] = rel8 as i8 as u8;
        2
    } else {
        let rel32 = ((to as isize) - (from as isize + 5)) as i32;
        code[from] = 0xE9;
        code[from + 1..from + 5].copy_from_slice(&rel32.to_le_bytes());
        5
    };
    if from + jmp_len < nop_end {
        fill_nops(&mut code[from + jmp_len..nop_end]);
    }
}

#[inline]
fn inline_tls_len(index: u32) -> usize {
    if index * 8 <= 120 { 13 } else { 16 }
}

fn emit_slide_inline_tls(code: &mut [u8], at: usize, end: usize, reg: u8, index: u32) {
    let hi = (reg >> 3) & 1;
    let lo = reg & 7;
    code[at..at + 9].copy_from_slice(&[
        0x65,
        0x48 | (hi << 2),
        0x8B,
        (lo << 3) | 4,
        0x25,
        0x58,
        0x00,
        0x00,
        0x00,
    ]);
    let disp = index * 8;
    let written = if disp <= 120 {
        code[at + 9] = 0x48 | (hi << 2) | hi;
        code[at + 10] = 0x8B;
        code[at + 11] = 0x40 | (lo << 3) | lo;
        code[at + 12] = disp as u8;
        13
    } else {
        code[at + 9] = 0x48 | (hi << 2) | hi;
        code[at + 10] = 0x8B;
        code[at + 11] = 0x80 | (lo << 3) | lo;
        code[at + 12..at + 16].copy_from_slice(&disp.to_le_bytes());
        16
    };
    if at + written < end {
        if end - (at + written) <= 9 {
            fill_nops(&mut code[at + written..end]);
        } else {
            emit_jmp_and_nop(code, at + written, end, end);
        }
    }
}

#[inline]
/// Checks whether ANY direct branch target across the entire section (including
/// cross-function / hot-cold split jumps and `.pdata` function entries) lands strictly
/// inside `(start, end)`, allowing at most one internal `ignore_one` edge (the guard's own `jne`).
fn has_interior_target(
    targets: &BTreeMap<u64, usize>,
    start: u64,
    end: u64,
    ignore_one: Option<u64>,
) -> bool {
    targets
        .range((Bound::Excluded(start), Bound::Excluded(end)))
        .any(|(&t, &cnt)| cnt > 1 || ignore_one != Some(t))
}

/// Collects every direct branch target (conditional/unconditional jump and call) and
/// `.pdata` function entry across all `.pdata` functions in the section so cross-function
/// and hot/cold split jumps into an elided span are unconditionally detected.
fn collect_section_branch_targets(
    code: &[u8],
    section_rva: usize,
    pdata_funcs: &[(u32, u32)],
) -> BTreeMap<u64, usize> {
    let sec_end_rva = section_rva + code.len();
    let mut targets: BTreeMap<u64, usize> = BTreeMap::new();
    for &(fb, fe) in pdata_funcs {
        let fb_u = fb as usize;
        let fe_u = fe as usize;
        if fb_u < section_rva || fe_u > sec_end_rva || fe_u <= fb_u {
            continue;
        }
        // Any function entry is an externally callable target (count >= 2 so it can never be ignored).
        *targets.entry(fb as u64).or_insert(0) += 2;
        let mut decoder = Decoder::with_ip(
            64,
            &code[(fb_u - section_rva)..(fe_u - section_rva)],
            fb as u64,
            DecoderOptions::NONE,
        );
        while decoder.can_decode() {
            let ins = decoder.decode();
            if ins.is_invalid() {
                break;
            }
            match ins.flow_control() {
                FlowControl::UnconditionalBranch
                | FlowControl::ConditionalBranch
                | FlowControl::Call => {
                    *targets.entry(ins.near_branch_target()).or_insert(0) += 1;
                }
                _ => {}
            }
        }
    }
    targets
}

/// Proves via conservative whole-function forward DFS that all 6 arithmetic
/// flags (`CF|PF|AF|ZF|SF|OF`) written by `cmp [blk+8], 0` are dead at `start_idx`
/// (overwritten before read on EVERY reachable path, or discarded by `ret`/`call`).
fn is_eflags_dead_at(
    insns: &[Instruction],
    addr_to_idx: &HashMap<u64, usize>,
    start_idx: usize,
) -> bool {
    let mut visited = vec![0u32; insns.len()];
    let mut stack = vec![(start_idx, ARITH_EFLAGS)];
    while let Some((mut idx, mut live)) = stack.pop() {
        loop {
            if live == 0 {
                break;
            }
            if idx >= insns.len() {
                return false;
            }
            if (visited[idx] & live) == live {
                break;
            }
            visited[idx] |= live;
            let ins = &insns[idx];
            if (ins.rflags_read() & live) != 0 {
                return false;
            }
            let killed =
                ins.rflags_written() | ins.rflags_cleared() | ins.rflags_set() | ins.rflags_undefined();
            live &= !killed;
            if live == 0 {
                break;
            }
            match ins.flow_control() {
                FlowControl::Next => idx += 1,
                // Win64 ABI: arithmetic flags are caller-clobbered across `ret` and `call`.
                FlowControl::Return | FlowControl::Call => break,
                FlowControl::UnconditionalBranch => {
                    let Some(&tgt) = addr_to_idx.get(&ins.near_branch_target()) else {
                        return false;
                    };
                    idx = tgt;
                }
                FlowControl::ConditionalBranch => {
                    let Some(&tgt) = addr_to_idx.get(&ins.near_branch_target()) else {
                        return false;
                    };
                    stack.push((tgt, live));
                    idx += 1;
                }
                _ => return false,
            }
        }
    }
    true
}

fn is_reg_dead_at(
    insns: &[Instruction],
    addr_to_idx: &HashMap<u64, usize>,
    factory: &mut InstructionInfoFactory,
    start_idx: usize,
    reg: u8,
) -> bool {
    if !matches!(reg, 0 | 1 | 2 | 8 | 9 | 10 | 11) {
        return false;
    }
    let mut visited = vec![false; insns.len()];
    let mut stack = vec![start_idx];
    while let Some(mut idx) = stack.pop() {
        loop {
            if idx >= insns.len() {
                return false;
            }
            if visited[idx] {
                break;
            }
            visited[idx] = true;
            let ins = &insns[idx];
            let info = factory.info(ins);
            let mut full_write = false;
            for ur in info.used_registers() {
                if gpr_index(ur.register()) != Some(reg) {
                    continue;
                }
                match ur.access() {
                    OpAccess::Read
                    | OpAccess::CondRead
                    | OpAccess::ReadWrite
                    | OpAccess::ReadCondWrite => return false,
                    OpAccess::Write => {
                        if ur.register().size() >= 4 {
                            full_write = true;
                        }
                    }
                    _ => {}
                }
            }
            match ins.flow_control() {
                FlowControl::Next => {
                    if full_write {
                        break;
                    }
                    idx += 1;
                }
                FlowControl::Return => {
                    if reg == 0 {
                        return false;
                    }
                    break;
                }
                FlowControl::Call => {
                    if matches!(reg, 10 | 11) {
                        break;
                    }
                    return false;
                }
                FlowControl::UnconditionalBranch => {
                    if full_write {
                        break;
                    }
                    let Some(&tgt) = addr_to_idx.get(&ins.near_branch_target()) else {
                        return false;
                    };
                    idx = tgt;
                }
                FlowControl::ConditionalBranch => {
                    if full_write {
                        break;
                    }
                    let Some(&tgt) = addr_to_idx.get(&ins.near_branch_target()) else {
                        return false;
                    };
                    stack.push(tgt);
                    idx += 1;
                }
                _ => return false,
            }
        }
    }
    true
}

fn are_regs_dead_at(
    insns: &[Instruction],
    addr_to_idx: &HashMap<u64, usize>,
    factory: &mut InstructionInfoFactory,
    start_idx: usize,
    mut mask: u16,
) -> bool {
    while mask != 0 {
        let reg = mask.trailing_zeros() as u8;
        mask &= mask - 1;
        if !is_reg_dead_at(insns, addr_to_idx, factory, start_idx, reg) {
            return false;
        }
    }
    true
}

/// Elides dead MSVC `__dyn_tls_on_demand_init` guards on a private staged section
/// buffer, verifying both GPR and arithmetic `EFLAGS` liveness and confirming the
/// thunk's `jmp __dyn_tls_init` target appears in `tls_callback_rvas`.
fn elide_dyn_tls_guards(
    code: &mut [u8],
    section_rva: usize,
    tls_idx_rva: usize,
    index: u32,
    tls_callback_rvas: &[u32],
    pdata_funcs: &[(u32, u32)],
) -> (Vec<usize>, ElideStats, Option<u32>) {
    let mut skip_inline = Vec::new();
    let mut stats = ElideStats::default();
    let n = code.len();
    let sec_end_rva = section_rva + n;

    // 1. Locate `__dyn_tls_on_demand_init` (`DYN_TLS_INIT_SIG` + rel32 target) and
    //    verify its jump target is a registered TLS directory callback!
    let Some(init_off) = code
        .windows(DYN_TLS_INIT_SIG.len())
        .position(|w| w == DYN_TLS_INIT_SIG)
    else {
        return (skip_inline, stats, None);
    };
    if init_off + DYN_TLS_INIT_SIG.len() + 4 > n {
        return (skip_inline, stats, None);
    }
    let jmp_rel = i32::from_le_bytes(
        code[init_off + DYN_TLS_INIT_SIG.len()..init_off + DYN_TLS_INIT_SIG.len() + 4]
            .try_into()
            .unwrap(),
    ) as isize;
    let Some(cb_rva_usize) = (section_rva + init_off + DYN_TLS_INIT_SIG.len() + 4).checked_add_signed(jmp_rel) else {
        return (skip_inline, stats, None);
    };
    let Ok(cb_rva) = u32::try_from(cb_rva_usize) else {
        return (skip_inline, stats, None);
    };
    if !tls_callback_rvas.contains(&cb_rva) {
        tracing::warn!(
            cb_rva = format_args!("{cb_rva:#x}"),
            "static TLS: __dyn_tls_init target not in TLS callback directory; skipping elision"
        );
        return (skip_inline, stats, None);
    }
    let init_rva = (section_rva + init_off) as u64;

    // 2. Find unique `.pdata` functions containing a `call __dyn_tls_on_demand_init`.
    let mut target_funcs: Vec<(u32, u32)> = Vec::new();
    let mut pos = 0usize;
    while pos + 5 <= n {
        if code[pos] == 0xE8 {
            let rel = i32::from_le_bytes(code[pos + 1..pos + 5].try_into().unwrap()) as isize;
            if (pos + 5).checked_add_signed(rel) == Some(init_off) {
                let call_rva = (section_rva + pos) as u32;
                let idx = pdata_funcs.partition_point(|&(b, _)| b <= call_rva);
                if idx > 0 {
                    let (fb, fe) = pdata_funcs[idx - 1];
                    if call_rva >= fb
                        && call_rva < fe
                        && (fb as usize) >= section_rva
                        && (fe as usize) <= sec_end_rva
                    {
                        target_funcs.push((fb, fe));
                    }
                }
            }
        }
        pos += 1;
    }
    target_funcs.sort_unstable();
    target_funcs.dedup();

    // 3. Decode each candidate function and patch verified guards (requiring EFLAGS dead!).
    let mut factory = InstructionInfoFactory::new();
    // Section-wide direct branch & entry targets (catches hot/cold chunks & cross-function jumps).
    let section_targets = collect_section_branch_targets(code, section_rva, pdata_funcs);
    let mut insns: Vec<Instruction> = Vec::with_capacity(512);
    let mut addr_to_idx: HashMap<u64, usize> = HashMap::new();
    let inline_len = inline_tls_len(index);

    for (fb, fe) in target_funcs {
        let fb_off = (fb as usize) - section_rva;
        let fe_off = (fe as usize) - section_rva;
        insns.clear();
        addr_to_idx.clear();

        let mut decoder = Decoder::with_ip(64, &code[fb_off..fe_off], fb as u64, DecoderOptions::NONE);
        let mut has_indirect_branch = false;
        while decoder.can_decode() {
            let ins = decoder.decode();
            if ins.is_invalid() {
                break;
            }
            let idx = insns.len();
            addr_to_idx.insert(ins.ip(), idx);
            if ins.flow_control() == FlowControl::IndirectBranch {
                has_indirect_branch = true;
            }
            insns.push(ins);
        }
        // Reject indirect branches (jump tables / computed jumps) across ALL three elide subcases.
        if insns.len() < 3 || has_indirect_branch {
            continue;
        }

        let mut patched_until = 0usize;
        for k in 0..insns.len() - 1 {
            if k < patched_until {
                continue;
            }
            let cmp_ins = &insns[k];
            if cmp_ins.mnemonic() != Mnemonic::Cmp {
                continue;
            }
            let cmp_off = (cmp_ins.ip() as usize) - section_rva;
            let Some(blk_reg) = match_tls_guard_cmp(code, cmp_off, cmp_ins.len()) else {
                continue;
            };

            let j_ins = &insns[k + 1];
            let guard_kind = match j_ins.mnemonic() {
                Mnemonic::Jne => {
                    let after_addr = j_ins.near_branch_target();
                    let Some(&after_idx) = addr_to_idx.get(&after_addr) else {
                        continue;
                    };
                    if after_idx <= k + 2 {
                        continue;
                    }
                    let mut saw_init = false;
                    let mut pure_cold = true;
                    for c_ins in &insns[k + 2..after_idx] {
                        match c_ins.flow_control() {
                            FlowControl::Next => {}
                            FlowControl::Call if c_ins.near_branch_target() == init_rva => {
                                saw_init = true;
                            }
                            _ => {
                                pure_cold = false;
                                break;
                            }
                        }
                    }
                    if !saw_init || !pure_cold {
                        continue;
                    }
                    Some((true, after_idx, after_addr))
                }
                Mnemonic::Je => {
                    let cold_addr = j_ins.near_branch_target();
                    let Some(&cold_idx) = addr_to_idx.get(&cold_addr) else {
                        continue;
                    };
                    let cold_ins = &insns[cold_idx];
                    if cold_ins.flow_control() != FlowControl::Call
                        || cold_ins.near_branch_target() != init_rva
                    {
                        continue;
                    }
                    let after_idx = k + 2;
                    let after_addr = j_ins.next_ip();
                    Some((false, after_idx, after_addr))
                }
                _ => None,
            };
            let Some((is_inline_jne, after_idx, after_addr)) = guard_kind else {
                continue;
            };
            // Mandatory EFLAGS liveness check: never remove `cmp` if arithmetic flags are live!
            if !is_eflags_dead_at(&insns, &addr_to_idx, after_idx) {
                continue;
            }
            let after_off = (after_addr as usize) - section_rva;

            let contiguous = if k >= 3 && k - 3 >= patched_until {
                let i0 = &insns[k - 3];
                let i1 = &insns[k - 2];
                let i2 = &insns[k - 1];
                let o0 = (i0.ip() as usize) - section_rva;
                let o1 = (i1.ip() as usize) - section_rva;
                let o2 = (i2.ip() as usize) - section_rva;
                let regs = if let (Some(idx_reg), Some(arr_reg)) = (
                    match_tls_index_load(code, o0, i0.len(), section_rva, tls_idx_rva),
                    if i1.len() == LOAD_LEN {
                        match_gs_load(code, o1)
                    } else {
                        None
                    },
                ) {
                    Some((idx_reg, arr_reg))
                } else if let (Some(arr_reg), Some(idx_reg)) = (
                    if i0.len() == LOAD_LEN {
                        match_gs_load(code, o0)
                    } else {
                        None
                    },
                    match_tls_index_load(code, o1, i1.len(), section_rva, tls_idx_rva),
                ) {
                    Some((idx_reg, arr_reg))
                } else {
                    None
                };
                if let Some((idx_reg, arr_reg)) = regs
                    && match_tls_block_load(code, o2, i2.len(), arr_reg, idx_reg) == Some(blk_reg)
                {
                    Some((i0.ip(), o0, idx_reg, arr_reg))
                } else {
                    None
                }
            } else {
                None
            };

            let own_after = is_inline_jne.then_some(after_addr);
            if let Some((g_start_addr, g_start_off, idx_reg, arr_reg)) = contiguous {
                let guard_mask = (1u16 << idx_reg) | (1u16 << arr_reg) | (1u16 << blk_reg);

                // Subcase 1 (Slide-inline)
                if after_idx + 1 < insns.len() {
                    let s0 = &insns[after_idx];
                    let s1 = &insns[after_idx + 1];
                    let s0_off = (s0.ip() as usize) - section_rva;
                    let s1_off = (s1.ip() as usize) - section_rva;
                    let end_addr = s1.next_ip();
                    let end_off = (end_addr as usize) - section_rva;
                    if s0.len() == LOAD_LEN
                        && let Some(nr) = match_gs_load(code, s0_off)
                        && match_self_deref(code, s1_off, s1.len(), nr)
                        && end_off - g_start_off >= inline_len
                        && !has_interior_target(&section_targets, g_start_addr, end_addr, own_after)
                        && are_regs_dead_at(
                            &insns,
                            &addr_to_idx,
                            &mut factory,
                            after_idx + 2,
                            guard_mask & !(1u16 << nr),
                        )
                    {
                        emit_slide_inline_tls(code, g_start_off, end_off, nr, index);
                        skip_inline.push(g_start_off);
                        stats.guards_skipped += 1;
                        stats.slide_inlined += 1;
                        patched_until = after_idx + 2;
                        continue;
                    }
                }

                // Subcase 2 (SkipFull)
                if !has_interior_target(&section_targets, g_start_addr, after_addr, None)
                    && are_regs_dead_at(&insns, &addr_to_idx, &mut factory, after_idx, guard_mask)
                {
                    emit_jmp_and_nop(code, g_start_off, after_off, after_off);
                    stats.guards_skipped += 1;
                    patched_until = after_idx;
                    continue;
                }
            }

            // Subcase 3 (NopCmp)
            if !has_interior_target(&section_targets, cmp_ins.ip(), after_addr, None) {
                if is_inline_jne {
                    emit_jmp_and_nop(code, cmp_off, after_off, after_off);
                } else {
                    fill_nops(&mut code[cmp_off..after_off]);
                }
                stats.cmp_je_nopped += 1;
                patched_until = after_idx;
            }
        }
    }

    skip_inline.sort_unstable();
    (skip_inline, stats, Some(cb_rva))
}

fn apply_scaled_to_zero_rewrite(code: &mut [u8], rw: ScaledRewrite) {
    debug_assert!(rw.len >= 4 && rw.base_reg != 4);
    let hi_b = (rw.dst_reg >> 3) & 1;
    let lo_b = rw.dst_reg & 7;
    let hi_a = (rw.base_reg >> 3) & 1;
    let lo_a = rw.base_reg & 7;
    let rex = 0x48 | (hi_b << 2) | hi_a;
    let written = if lo_a == 4 {
        code[rw.off..rw.off + 4].copy_from_slice(&[rex, 0x8B, (lo_b << 3) | 4, 0x24]);
        4
    } else if lo_a == 5 {
        code[rw.off..rw.off + 4].copy_from_slice(&[rex, 0x8B, 0x40 | (lo_b << 3) | 5, 0x00]);
        4
    } else {
        code[rw.off..rw.off + 3].copy_from_slice(&[rex, 0x8B, (lo_b << 3) | lo_a]);
        3
    };
    if written < rw.len {
        fill_nops(&mut code[rw.off + written..rw.off + rw.len]);
    }
}

/// Rewrites `mov r32, dword ptr [rip + _tls_index]` (`6/7` bytes) in-place to
/// `mov r32, 0` (`5/6` bytes, zero flags touched) + NOP padding.
fn apply_zero_idx_rewrite(code: &mut [u8], rw: ZeroIdxRewrite) {
    let hi = (rw.dst_reg >> 3) & 1;
    let lo = rw.dst_reg & 7;
    let written = if hi != 0 {
        debug_assert!(rw.len >= 6);
        code[rw.off..rw.off + 6].copy_from_slice(&[0x41, 0xB8 | lo, 0, 0, 0, 0]);
        6
    } else {
        debug_assert!(rw.len >= 5);
        code[rw.off..rw.off + 5].copy_from_slice(&[0xB8 | lo, 0, 0, 0, 0]);
        5
    };
    if written < rw.len {
        fill_nops(&mut code[rw.off + written..rw.off + rw.len]);
    }
}

/// Rewrites `mov r32, dword ptr [rip + _tls_index]` (`6/7` bytes) in place to
/// `mov r32, imm` (`5/6` bytes, no flag touched, the upper half zeroed as the
/// load does) + NOP padding. Not in LARP More Better, whose
/// [`apply_zero_idx_rewrite`] is this with `imm` 0.
fn apply_idx_imm_rewrite(code: &mut [u8], rw: ZeroIdxRewrite, imm: u32) {
    let hi = (rw.dst_reg >> 3) & 1;
    let lo = rw.dst_reg & 7;
    let at = rw.off;
    let written = if hi != 0 {
        debug_assert!(rw.len >= 6);
        code[at..at + 2].copy_from_slice(&[0x41, 0xB8 | lo]);
        code[at + 2..at + 6].copy_from_slice(&imm.to_le_bytes());
        6
    } else {
        debug_assert!(rw.len >= 5);
        code[at] = 0xB8 | lo;
        code[at + 1..at + 5].copy_from_slice(&imm.to_le_bytes());
        5
    };
    if written < rw.len {
        fill_nops(&mut code[at + written..at + rw.len]);
    }
}

/// What [`analyze_keep_index`] found for one section.
struct KeepPlan {
    /// Offsets of the `gs:[0x58]` loads that stay native (no call).
    extra_skips: Vec<usize>,
    /// Scaled loads fed by a load that keeps its call: they become `[base]`.
    rewrites: Vec<ScaledRewrite>,
    /// `_tls_index` loads of the units that must be equal to the zero-index plan.
    zero_idx: Vec<ZeroIdxRewrite>,
    /// `_tls_index` loads of every other unit: these work with the real index.
    pin_idx: Vec<ZeroIdxRewrite>,
    stats: KeepIdxStats,
}

/// Every branch a decoder could read out of `bytes` (at RVA `rva`) from any
/// byte offset: `jmp`/`jcc` with `rel8` or `rel32`. For code whose decode
/// stopped: the real branches in it are among these.
fn possible_branch_targets(bytes: &[u8], rva: u64, mut found: impl FnMut(u64)) {
    for (i, &b) in bytes.iter().enumerate() {
        let at = rva + i as u64;
        let rel8 = |len: u64| bytes.get(i + len as usize - 1).map(|&d| (at + len).wrapping_add_signed(i64::from(d as i8)));
        let rel32 = |len: u64| {
            let from = i + len as usize - 4;
            bytes
                .get(from..from + 4)
                .map(|d| (at + len).wrapping_add_signed(i64::from(i32::from_le_bytes(d.try_into().unwrap()))))
        };
        let target = match b {
            0xEB | 0x70..=0x7F | 0xE0..=0xE3 => rel8(2),
            0xE9 => rel32(5),
            0x0F if matches!(bytes.get(i + 1), Some(0x80..=0x8F)) => rel32(6),
            _ => None,
        };
        if let Some(target) = target {
            found(target);
        }
    }
}

#[inline]
fn as_scaled_tls_load(ins: &Instruction, reg: u8) -> Option<u8> {
    if ins.mnemonic() != Mnemonic::Mov
        || ins.len() < 4
        || ins.op0_kind() != OpKind::Register
        || ins.op0_register().size() != 8
        || ins.op1_kind() != OpKind::Memory
        || ins.segment_prefix() != Register::None
        || ins.memory_base().size() != 8
        || gpr_index(ins.memory_base()) != Some(reg)
        || ins.memory_index() == Register::None
        || ins.memory_index().size() != 8
        || ins.memory_index_scale() != 8
        || ins.memory_displacement64() != 0
    {
        return None;
    }
    if gpr_index(ins.memory_index()) == Some(reg) {
        return None;
    }
    gpr_index(ins.op0_register())
}

/// Returns the Win64 integer-argument count (0..=4) for well-known Win32 synchronization
/// and thread-identity imports whose IAT calls never read higher argument registers.
fn known_win32_int_arity(name: &str) -> Option<u8> {
    Some(match name {
        "GetCurrentThreadId"
        | "GetCurrentProcessId"
        | "GetLastError"
        | "GetCurrentThread"
        | "GetCurrentProcess"
        | "GetTickCount"
        | "GetTickCount64"
        | "SwitchToThread" => 0,
        "EnterCriticalSection"
        | "LeaveCriticalSection"
        | "DeleteCriticalSection"
        | "TryEnterCriticalSection"
        | "InitializeCriticalSection"
        | "AcquireSRWLockExclusive"
        | "ReleaseSRWLockExclusive"
        | "AcquireSRWLockShared"
        | "ReleaseSRWLockShared"
        | "WakeConditionVariable"
        | "WakeAllConditionVariable"
        | "Sleep"
        | "SetLastError"
        | "QueryPerformanceCounter"
        | "QueryPerformanceFrequency"
        | "CloseHandle"
        | "SetEvent"
        | "ResetEvent" => 1,
        "WaitForSingleObject" | "InitializeCriticalSectionAndSpinCount" => 2,
        "InitializeCriticalSectionEx" | "SleepConditionVariableCS" => 3,
        _ => return None,
    })
}

/// Builds an `iat_slot_rva -> win64_int_arity` map from standard Windows kernel/core DLLs
/// in the PE's import table (module-scoped so non-system imports are never assumed).
fn build_iat_arity_map(info: &ImageInfo) -> HashMap<u32, u8> {
    let mut map = HashMap::new();
    for module in &info.imports {
        let dll = module.dll.to_ascii_lowercase();
        let is_core_win32 = dll == "kernel32.dll"
            || dll == "kernelbase.dll"
            || dll == "ntdll.dll"
            || dll.starts_with("api-ms-win-core-");
        if !is_core_win32 {
            continue;
        }
        for entry in &module.entries {
            if let ImportSymbol::Name { name, .. } = &entry.symbol {
                if let Some(arity) = known_win32_int_arity(name) {
                    map.insert(entry.iat_slot_rva, arity);
                }
            }
        }
    }
    map
}

#[inline]
fn arg_slot_index(reg: u8) -> Option<u8> {
    match reg {
        1 => Some(0), // RCX
        2 => Some(1), // RDX
        8 => Some(2), // R8
        9 => Some(3), // R9
        _ => None,
    }
}

/// Byte mask of a GPR sub-register when READ (`bit k` = byte `k` of the 64-bit GPR).
#[inline]
fn reg_read_mask(r: Register) -> u8 {
    use Register::*;
    match r {
        AH | CH | DH | BH => 0x02,
        _ => match r.size() {
            1 => 0x01,
            2 => 0x03,
            4 => 0x0F,
            8 => 0xFF,
            _ => 0xFF,
        },
    }
}

/// Byte mask of a GPR sub-register KILLED by an unconditional WRITE.
/// On x86-64, writing a 32-bit GPR zero-extends to 64 bits (killing all 8 bytes).
#[inline]
fn reg_write_kill_mask(r: Register) -> u8 {
    use Register::*;
    match r {
        AH | CH | DH | BH => 0x02,
        _ => match r.size() {
            1 => 0x01,
            2 => 0x03,
            4 | 8 => 0xFF,
            _ => 0x00,
        },
    }
}

/// Recognizes register-independent self-zero / sign-fill idioms (`xor r,r`, `sub r,r`,
/// `sbb r,r`) whose output does not depend on the input value of `reg`.
#[inline]
fn is_self_zero_idiom(ins: &Instruction, reg: u8) -> Option<u8> {
    if matches!(ins.mnemonic(), Mnemonic::Xor | Mnemonic::Sub | Mnemonic::Sbb)
        && ins.op_count() == 2
        && ins.op0_kind() == OpKind::Register
        && ins.op1_kind() == OpKind::Register
        && ins.op0_register() == ins.op1_register()
        && gpr_index(ins.op0_register()) == Some(reg)
    {
        Some(reg_write_kill_mask(ins.op0_register()))
    } else {
        None
    }
}

/// Recognizes 64-bit-addressed, unsegmented `mov dst64, qword ptr [base_reg + idx_reg * 8]`.
#[inline]
fn as_scaled_tls_load_for_idx(ins: &Instruction, idx_reg: u8) -> Option<(u8, u8)> {
    if ins.mnemonic() != Mnemonic::Mov
        || ins.len() < 4
        || ins.op0_kind() != OpKind::Register
        || ins.op0_register().size() != 8
        || ins.op1_kind() != OpKind::Memory
        || ins.segment_prefix() != Register::None
        || ins.memory_base().size() != 8
        || ins.memory_index().size() != 8
        || gpr_index(ins.memory_index()) != Some(idx_reg)
        || ins.memory_index_scale() != 8
        || ins.memory_displacement64() != 0
        || ins.memory_base() == Register::None
    {
        return None;
    }
    let base = gpr_index(ins.memory_base())?;
    if base == idx_reg || base == 4 {
        return None;
    }
    let dst = gpr_index(ins.op0_register())?;
    Some((base, dst))
}

/// Collects all byte offsets `p` in `slice` (mapped at `base_rva`) where a 4-byte signed
/// RIP-relative displacement could address `target_rva` (with 0..=8 bytes of immediate tail).
fn collect_rva_ref_hits(slice: &[u8], base_rva: usize, target_rva: usize) -> Vec<usize> {
    let mut hits = Vec::new();
    if slice.len() < 4 {
        return hits;
    }
    let target = target_rva as i64;
    for p in 0..slice.len() - 3 {
        let disp = i32::from_le_bytes([slice[p], slice[p + 1], slice[p + 2], slice[p + 3]]) as i64;
        let diff = target - ((base_rva + p + 4) as i64 + disp);
        if (0..=8).contains(&diff) {
            hits.push(p);
        }
    }
    hits
}

/// Checks whether a byte-level displacement hit at `hit_off` inside `slice` can be part of
/// a valid RIP-relative instruction targeting `target_rva` whose start offset is NOT in
/// `decoded_starts` (catches decoder desynchronization hiding a real `_tls_index` ref).
fn has_unaligned_rip_ref(
    slice: &[u8],
    base_rva: usize,
    target_rva: usize,
    hit_off: usize,
    decoded_starts: &HashSet<usize>,
) -> bool {
    let lo = hit_off.saturating_sub(11);
    for start in lo..hit_off {
        if decoded_starts.contains(&start) {
            continue;
        }
        let end = (hit_off + 12).min(slice.len());
        let mut dec = Decoder::with_ip(64, &slice[start..end], (base_rva + start) as u64, DecoderOptions::NONE);
        if dec.can_decode() {
            let ins = dec.decode();
            if !ins.is_invalid()
                && ins.is_ip_rel_memory_operand()
                && ins.ip_rel_memory_address() == target_rva as u64
                && start + ins.len() >= hit_off + 4
            {
                return true;
            }
        }
    }
    false
}

/// Resolves `(start_off, end_off)` inside `code` for a call/jump target `rva` (exact `.pdata`
/// function start or leaf/thunk gap; rejects mid-function entries conservatively).
fn find_func_bounds(
    pdata_funcs: &[(u32, u32)],
    rva: u32,
    section_rva: usize,
    sec_end_rva: usize,
) -> Option<(usize, usize)> {
    if let Ok(i) = pdata_funcs.binary_search_by_key(&rva, |&(b, _)| b) {
        let (fb, fe) = pdata_funcs[i];
        if (fb as usize) >= section_rva && (fe as usize) <= sec_end_rva && fe > fb {
            return Some(((fb as usize) - section_rva, (fe as usize) - section_rva));
        }
    }
    let idx = pdata_funcs.partition_point(|&(b, _)| b <= rva);
    if idx > 0 {
        let (fb, fe) = pdata_funcs[idx - 1];
        if rva >= fb && rva < fe {
            return None;
        }
    }
    if (rva as usize) < section_rva || (rva as usize) >= sec_end_rva {
        return None;
    }
    let gap_end = if idx < pdata_funcs.len() {
        (pdata_funcs[idx].0 as usize).min(sec_end_rva)
    } else {
        sec_end_rva
    };
    Some(((rva as usize) - section_rva, gap_end - section_rva))
}

/// Interprocedural summary of how a callee interacts with entry register `reg`.
///
/// Distinguishes `UnreadMustKill` from `UnreadMayPreserve` so `/GL` LTCG interprocedural
/// register preservation (e.g. `__chkstk` or small helpers that leave a volatile register
/// untouched) never causes a caller's forward walk to drop live post-call uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CalleeRegEffect {
    Reads,
    UnreadMustKill,
    UnreadMayPreserve,
}

struct KeepIdxEnv<'a> {
    code: &'a [u8],
    section_rva: usize,
    pdata_funcs: &'a [(u32, u32)],
    iat_arity: &'a HashMap<u32, u8>,
    effect_cache: HashMap<(u32, u8), CalleeRegEffect>,
    preserve_cache: HashMap<(u32, u8), bool>,
    visiting: HashSet<(u32, u8)>,
    factory: InstructionInfoFactory,
}

impl<'a> KeepIdxEnv<'a> {
    fn indirect_target_dead(&self, ins: &Instruction, reg: u8) -> bool {
        if ins.is_ip_rel_memory_operand() {
            if let Ok(iat_rva) = u32::try_from(ins.ip_rel_memory_address()) {
                if let Some(&arity) = self.iat_arity.get(&iat_rva) {
                    if let Some(slot) = arg_slot_index(reg) {
                        return slot >= arity;
                    }
                    if matches!(reg, 0 | 10 | 11) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Proves that a small self-contained helper (e.g. `__chkstk`) neither reads nor writes
    /// `reg` on any path, allowing exact backward/forward propagation across `call target_rva`.
    fn callee_preserves_reg_unread(&mut self, target_rva: u32, reg: u8) -> bool {
        if let Some(&v) = self.preserve_cache.get(&(target_rva, reg)) {
            return v;
        }
        let res = (|| -> bool {
            let Some((s_off, e_off)) = find_func_bounds(
                self.pdata_funcs,
                target_rva,
                self.section_rva,
                self.section_rva + self.code.len(),
            ) else {
                return false;
            };
            let mut dec = Decoder::with_ip(
                64,
                &self.code[s_off..e_off],
                target_rva as u64,
                DecoderOptions::NONE,
            );
            let mut insns = Vec::new();
            let mut a2i = HashMap::new();
            while dec.can_decode() && insns.len() < 64 {
                let ins = dec.decode();
                if ins.is_invalid() {
                    return false;
                }
                if ins.mnemonic() == Mnemonic::Int3 {
                    break;
                }
                a2i.insert(ins.ip(), insns.len());
                insns.push(ins);
            }
            if insns.is_empty() {
                return false;
            }
            let mut visited = vec![false; insns.len()];
            let mut stack = vec![0usize];
            while let Some(mut idx) = stack.pop() {
                loop {
                    if idx >= insns.len() {
                        return false;
                    }
                    if visited[idx] {
                        break;
                    }
                    visited[idx] = true;
                    let ins = &insns[idx];
                    let info = self.factory.info(ins);
                    for ur in info.used_registers() {
                        if gpr_index(ur.register()) == Some(reg) {
                            return false;
                        }
                    }
                    match ins.flow_control() {
                        FlowControl::Next => idx += 1,
                        FlowControl::Return | FlowControl::Interrupt => break,
                        FlowControl::UnconditionalBranch => {
                            let Some(&t) = a2i.get(&ins.near_branch_target()) else {
                                return false;
                            };
                            idx = t;
                        }
                        FlowControl::ConditionalBranch => {
                            let Some(&t) = a2i.get(&ins.near_branch_target()) else {
                                return false;
                            };
                            stack.push(t);
                            idx += 1;
                        }
                        _ => return false,
                    }
                }
            }
            true
        })();
        self.preserve_cache.insert((target_rva, reg), res);
        res
    }

    /// Computes a sound, memoized summary of how `target_rva` treats entry register `reg`.
    fn callee_reg_effect(&mut self, target_rva: u32, reg: u8, depth: u8, legacy_47118ed: bool) -> CalleeRegEffect {
        if let Some(&v) = self.effect_cache.get(&(target_rva, reg)) {
            return v;
        }
        if !self.visiting.insert((target_rva, reg)) {
            return CalleeRegEffect::Reads;
        }
        let res = (|| -> CalleeRegEffect {
            let Some((s_off, e_off)) = find_func_bounds(
                self.pdata_funcs,
                target_rva,
                self.section_rva,
                self.section_rva + self.code.len(),
            ) else {
                return CalleeRegEffect::Reads;
            };
            let is_pdata = self
                .pdata_funcs
                .binary_search_by_key(&target_rva, |&(b, _)| b)
                .is_ok();
            let mut dec = Decoder::with_ip(
                64,
                &self.code[s_off..e_off],
                target_rva as u64,
                DecoderOptions::NONE,
            );
            let mut insns = Vec::new();
            let mut a2i = HashMap::new();
            while dec.can_decode() && insns.len() < 4096 {
                let ins = dec.decode();
                if ins.is_invalid() {
                    return CalleeRegEffect::Reads;
                }
                if !is_pdata && ins.mnemonic() == Mnemonic::Int3 {
                    break;
                }
                a2i.insert(ins.ip(), insns.len());
                insns.push(ins);
            }
            if insns.is_empty() {
                return CalleeRegEffect::Reads;
            }
            let mut visited = vec![0u8; insns.len()];
            let mut stack: Vec<(usize, u8)> = vec![(0, 0xFF)];
            let mut may_preserve = false;
            while let Some((mut idx, mut live)) = stack.pop() {
                loop {
                    if idx >= insns.len() {
                        return CalleeRegEffect::Reads;
                    }
                    if live & !visited[idx] == 0 {
                        break;
                    }
                    visited[idx] |= live;
                    let ins = &insns[idx];
                    let info = self.factory.info(ins);
                    let mut read_mask = 0u8;
                    let mut write_mask = 0u8;
                    if let Some(km) = is_self_zero_idiom(ins, reg) {
                        write_mask |= km;
                    } else {
                        for ur in info.used_registers() {
                            if gpr_index(ur.register()) != Some(reg) {
                                continue;
                            }
                            match ur.access() {
                                OpAccess::Read
                                | OpAccess::CondRead
                                | OpAccess::ReadWrite
                                | OpAccess::ReadCondWrite => {
                                    read_mask |= reg_read_mask(ur.register());
                                }
                                OpAccess::Write => {
                                    write_mask |= reg_write_kill_mask(ur.register());
                                }
                                _ => {}
                            }
                        }
                    }
                    if read_mask & live != 0 {
                        return CalleeRegEffect::Reads;
                    }
                    live &= !write_mask;
                    if live == 0 {
                        break;
                    }
                    match ins.flow_control() {
                        FlowControl::Next => idx += 1,
                        FlowControl::Return => {
                            if legacy_47118ed && reg == 0 {
                                return CalleeRegEffect::Reads;
                            }
                            may_preserve = true;
                            break;
                        }
                        FlowControl::Interrupt => break,
                        FlowControl::Call => {
                            let Ok(callee) = u32::try_from(ins.near_branch_target()) else {
                                return CalleeRegEffect::Reads;
                            };
                            if matches!(reg, 0 | 1 | 2 | 8 | 9 | 10 | 11) {
                                if depth == 0 {
                                    return CalleeRegEffect::Reads;
                                }
                                match self.callee_reg_effect(callee, reg, depth - 1, legacy_47118ed) {
                                    CalleeRegEffect::Reads => return CalleeRegEffect::Reads,
                                    CalleeRegEffect::UnreadMustKill => break,
                                    CalleeRegEffect::UnreadMayPreserve => idx += 1,
                                }
                            } else {
                                idx += 1;
                            }
                        }
                        FlowControl::IndirectCall => {
                            if matches!(reg, 0 | 1 | 2 | 8 | 9) {
                                if self.indirect_target_dead(ins, reg) {
                                    idx += 1;
                                } else {
                                    return CalleeRegEffect::Reads;
                                }
                            } else {
                                idx += 1;
                            }
                        }
                        FlowControl::UnconditionalBranch => {
                            if let Some(&t) = a2i.get(&ins.near_branch_target()) {
                                idx = t;
                            } else {
                                let Ok(callee) = u32::try_from(ins.near_branch_target()) else {
                                    return CalleeRegEffect::Reads;
                                };
                                if depth == 0 {
                                    return CalleeRegEffect::Reads;
                                }
                                match self.callee_reg_effect(callee, reg, depth - 1, legacy_47118ed) {
                                    CalleeRegEffect::Reads => return CalleeRegEffect::Reads,
                                    CalleeRegEffect::UnreadMustKill => break,
                                    CalleeRegEffect::UnreadMayPreserve => {
                                        may_preserve = true;
                                        break;
                                    }
                                }
                            }
                        }
                        FlowControl::ConditionalBranch => {
                            if let Some(&t) = a2i.get(&ins.near_branch_target()) {
                                stack.push((t, live));
                                idx += 1;
                            } else {
                                let Ok(callee) = u32::try_from(ins.near_branch_target()) else {
                                    return CalleeRegEffect::Reads;
                                };
                                if depth == 0 {
                                    return CalleeRegEffect::Reads;
                                }
                                match self.callee_reg_effect(callee, reg, depth - 1, legacy_47118ed) {
                                    CalleeRegEffect::Reads => return CalleeRegEffect::Reads,
                                    CalleeRegEffect::UnreadMustKill => idx += 1,
                                    CalleeRegEffect::UnreadMayPreserve => {
                                        may_preserve = true;
                                        idx += 1;
                                    }
                                }
                            }
                        }
                        FlowControl::IndirectBranch => {
                            if self.indirect_target_dead(ins, reg) {
                                may_preserve = true;
                                break;
                            }
                            return CalleeRegEffect::Reads;
                        }
                        _ => return CalleeRegEffect::Reads,
                    }
                }
            }
            if may_preserve {
                CalleeRegEffect::UnreadMayPreserve
            } else {
                CalleeRegEffect::UnreadMustKill
            }
        })();
        self.visiting.remove(&(target_rva, reg));
        if res != CalleeRegEffect::Reads {
            self.effect_cache.insert((target_rva, reg), res);
        } else if self.visiting.is_empty() && depth >= 3 {
            self.effect_cache.insert((target_rva, reg), res);
        }
        res
    }
}

/// Whole-section `.pdata` + `iced-x86` dataflow pass for `CMAC_TLS_DIRECT=1`.
///
/// Guarantees zero double-indexing (`array[2 * index]`) and zero wrong-slot (`array[0]`) reads
/// via a sound three-phase proof with per-unit zero-pinning fallback:
/// 1. **Global `_tls_index` audit:** every reference to `tls_idx_rva` across all `.pdata`
///    functions and non-`.pdata` gaps must be `mov r32, [_tls_index]` (`>=5/6` bytes) whose
///    in-unit reads are strictly `mov dst64, [base + idx*8]`. If `idx_reg` can escape a unit
///    exit (switch table, cold split, indirect call, `ret` in `RAX`, or unknown callee), that
///    unit falls back to **zero-pinning** (`mov r32, 0; nop`, zero flags touched) and forcing
///    all `gs:[0x58]` sites in the unit thunked (`&arr[index]`), making the unit 100% equivalent
///    to baseline `_tls_index = 0` so no escaping `index` can ever double-index downstream.
/// 2. **Backward base-origin proof (with complete predecessors):** instruction `0`, every
///    cross-unit direct-branch target (`collect_section_branch_targets`), and every block in a
///    unit containing an `IndirectBranch` are treated as external entry points. Every scaled
///    load's base must resolve strictly to local `gs:[0x58]` sites (handling register copies,
///    proven register-preserving helpers like `__chkstk`, and non-escaping `[rsp + disp]`
///    spills); if an `IndirectBranch` / external predecessor prevents local proof for a unit
///    whose `_tls_index` loads are all `mov r32, [_tls_index]`, that unit likewise zero-pins
///    its `_tls_index` loads to `0` and forces all sites in the unit thunked.
/// 3. **Per-site native-vs-thunked classification:** a `gs:[0x58]` site stays native (`arr`)
///    only when byte-lane liveness + `CalleeRegEffect` prove all reachable uses are verified
///    scaled loads (with full-path cross-checking so no scaled load can escape undetected);
///    otherwise that individual site stays thunked (`&arr[index]`), fixed-point merged across
///    shared scaled loads, and its scaled loads are rewritten to `[base]`.
///
/// Not in LARP More Better: the result also lists the `_tls_index` loads of
/// the units that work with the real index ([`KeepPlan::pin_idx`]), and with
/// `strict` two more things are proved, each of which can only move a unit
/// to the zero-index plan (never the other way):
/// - **Index origin (phase 2b).** On every path back from a verified scaled
///   load, its index register is written last by a `_tls_index` load of the
///   same unit, with no external entry, no other write and (for a volatile
///   register) no call in between. Phase 1 walks forward from the loads, so
///   it does not see a scaled load that is also reached from outside the
///   unit with the index already in the register; the unit that loaded it
///   would be on the zero-index plan and hand over a 0.
/// - **Branches of code that does not decode.** Where the collection of
///   cross-unit branch targets stops at an invalid instruction, every branch
///   that could be read out of the rest of that function is taken as one.
fn analyze_keep_index(
    code: &[u8],
    section_rva: usize,
    tls_idx_rva: usize,
    already_skipped: &[usize],
    pdata_funcs: &[(u32, u32)],
    chained_pdata: &HashSet<(u32, u32)>,
    iat_arity: &HashMap<u32, u8>,
    legacy_47118ed: bool,
    strict: bool,
) -> Option<KeepPlan> {
    let n = code.len();
    let sec_end_rva = section_rva.checked_add(n)?;
    if sec_end_rva > u32::MAX as usize {
        tracing::warn!(
            section_rva = format_args!("{:#x}", section_rva),
            len = n,
            "keep-index: section exceeds 4 GiB RVA space; rejecting globally"
        );
        return None;
    }

    // Reject if any `.pdata` function straddles this section's boundaries.
    for &(fb, fe) in pdata_funcs {
        let fb_u = fb as usize;
        let fe_u = fe as usize;
        let overlaps = fb_u < sec_end_rva && fe_u > section_rva;
        let contained = fb_u >= section_rva && fe_u <= sec_end_rva && fe_u > fb_u;
        if overlaps && !contained {
            tracing::warn!(
                func = format_args!("{:#x}..{:#x}", fb, fe),
                section_rva = format_args!("{:#x}", section_rva),
                "keep-index: .pdata function straddles section boundary; rejecting globally"
            );
            return None;
        }
    }

    let mut skip_cursor = 0usize;
    let mut func_sites: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    let mut gap_sites: HashMap<(u32, u32), Vec<usize>> = HashMap::new();

    let mut pos = 0usize;
    while pos + LOAD_LEN <= n {
        while skip_cursor < already_skipped.len() && already_skipped[skip_cursor] < pos {
            skip_cursor += 1;
        }
        if skip_cursor < already_skipped.len() && already_skipped[skip_cursor] == pos {
            skip_cursor += 1;
            pos += LOAD_LEN;
            continue;
        }
        if match_gs_load(code, pos).is_some() {
            let rva = (section_rva + pos) as u32;
            let idx = pdata_funcs.partition_point(|&(b, _)| b <= rva);
            if idx > 0 {
                let (fb, fe) = pdata_funcs[idx - 1];
                if rva >= fb
                    && rva < fe
                    && (fb as usize) >= section_rva
                    && (fe as usize) <= sec_end_rva
                {
                    func_sites.entry((fb, fe)).or_default().push(pos);
                    pos += LOAD_LEN;
                    continue;
                }
            }
            let gb = if idx > 0 {
                pdata_funcs[idx - 1].1.max(section_rva as u32)
            } else {
                section_rva as u32
            };
            let ge = if idx < pdata_funcs.len() {
                pdata_funcs[idx].0.min(sec_end_rva as u32)
            } else {
                sec_end_rva as u32
            };
            if ge <= gb || (ge as usize) < section_rva + pos + LOAD_LEN {
                tracing::warn!(
                    rva = format_args!("{:#x}", rva),
                    "keep-index: malformed gap bounds; rejecting globally"
                );
                return None;
            }
            gap_sites.entry((gb, ge)).or_default().push(pos);
            pos += LOAD_LEN;
        } else {
            pos += 1;
        }
    }

    // Collect every non-`.pdata` gap and ensure every `.pdata` function referencing `_tls_index`
    // is audited even if it has no remaining `gs:[0x58]` load.
    let mut non_pdata_gaps: Vec<(u32, u32)> = Vec::new();
    let mut prev_end = section_rva as u32;
    for &(fb, fe) in pdata_funcs {
        if (fe as usize) <= section_rva || (fb as usize) >= sec_end_rva {
            continue;
        }
        if fb > prev_end {
            non_pdata_gaps.push((prev_end, fb));
        }
        if fe > prev_end {
            prev_end = fe;
        }
        if !func_sites.contains_key(&(fb, fe)) {
            let fslice = &code[(fb as usize) - section_rva..(fe as usize) - section_rva];
            let hits = collect_rva_ref_hits(fslice, fb as usize, tls_idx_rva);
            if !hits.is_empty() {
                let mut dec = Decoder::with_ip(64, fslice, fb as u64, DecoderOptions::NONE);
                let mut decoded_starts: HashSet<usize> = HashSet::new();
                let mut found_ref = false;
                while dec.can_decode() {
                    let ins = dec.decode();
                    if ins.is_invalid() {
                        tracing::warn!(
                            func = format_args!("{:#x}..{:#x}", fb, fe),
                            "keep-index: invalid instruction in _tls_index candidate func; rejecting globally"
                        );
                        return None;
                    }
                    decoded_starts.insert((ins.ip() as usize) - (fb as usize));
                    if ins.is_ip_rel_memory_operand()
                        && ins.ip_rel_memory_address() == tls_idx_rva as u64
                    {
                        found_ref = true;
                    }
                }
                if found_ref {
                    func_sites.entry((fb, fe)).or_default();
                } else if hits
                    .iter()
                    .any(|&h| has_unaligned_rip_ref(fslice, fb as usize, tls_idx_rva, h, &decoded_starts))
                {
                    tracing::warn!(
                        func = format_args!("{:#x}..{:#x}", fb, fe),
                        "keep-index: unaligned _tls_index byte hit in non-site .pdata func; rejecting globally"
                    );
                    return None;
                }
            }
        }
    }
    if (prev_end as usize) < sec_end_rva {
        non_pdata_gaps.push((prev_end, sec_end_rva as u32));
    }

    // Collect section-wide direct branch targets from BOTH `.pdata` functions AND non-`.pdata`
    // gaps so Phase 2 detects every cross-unit branch (including gap-to-func and off-boundary
    // targets inside a unit).
    let mut external_branch_targets_pdata: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    let mut external_branch_targets_gap: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
    for &(fb, fe) in pdata_funcs {
        if (fb as usize) < section_rva || (fe as usize) > sec_end_rva || fe <= fb {
            continue;
        }
        let fslice = &code[(fb as usize) - section_rva..(fe as usize) - section_rva];
        let mut dec = Decoder::with_ip(64, fslice, fb as u64, DecoderOptions::NONE);
        while dec.can_decode() {
            let ins = dec.decode();
            if ins.is_invalid() {
                if strict {
                    // Not in LARP More Better. The decode stops here, and the branches of the
                    // rest of the function are among those readable from any of its byte
                    // offsets. As guesses they go with the gap targets, where one that lands
                    // off an instruction marks its unit instead of rejecting the image.
                    let from = (ins.ip() as usize) - (fb as usize);
                    possible_branch_targets(&fslice[from..], ins.ip(), |tgt| {
                        if tgt < fb as u64 || tgt >= fe as u64 {
                            external_branch_targets_gap.insert(tgt);
                        }
                    });
                }
                break;
            }
            if matches!(
                ins.flow_control(),
                FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch
            ) {
                let tgt = ins.near_branch_target();
                if tgt < fb as u64 || tgt >= fe as u64 {
                    external_branch_targets_pdata.insert(tgt);
                }
            }
        }
    }
    for &(gb, ge) in &non_pdata_gaps {
        let gb_off = (gb as usize) - section_rva;
        let ge_off = (ge as usize) - section_rva;
        let mut cursor = gb_off;
        while cursor < ge_off {
            while cursor < ge_off && code[cursor] == 0xCC {
                cursor += 1;
            }
            if cursor >= ge_off {
                break;
            }
            let mut run_end = cursor;
            while run_end < ge_off && code[run_end] != 0xCC {
                run_end += 1;
            }
            let run_lo = (section_rva + cursor) as u64;
            let run_hi = (section_rva + run_end) as u64;
            let mut dec = Decoder::with_ip(64, &code[cursor..run_end], run_lo, DecoderOptions::NONE);
            while dec.can_decode() {
                let ins = dec.decode();
                if ins.is_invalid() {
                    if strict {
                        // Not in LARP More Better: as for a function whose decode stops.
                        let from = cursor + (ins.ip() - run_lo) as usize;
                        possible_branch_targets(&code[from..run_end], ins.ip(), |tgt| {
                            if tgt < run_lo || tgt >= run_hi {
                                external_branch_targets_gap.insert(tgt);
                            }
                        });
                    }
                    break;
                }
                if matches!(
                    ins.flow_control(),
                    FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch
                ) {
                    let tgt = ins.near_branch_target();
                    if tgt < run_lo || tgt >= run_hi {
                        external_branch_targets_gap.insert(tgt);
                    }
                }
            }
            cursor = run_end;
        }
    }

    let mut env = KeepIdxEnv {
        code,
        section_rva,
        pdata_funcs,
        iat_arity,
        effect_cache: HashMap::new(),
        preserve_cache: HashMap::new(),
        visiting: HashSet::new(),
        factory: InstructionInfoFactory::new(),
    };

    let mut extra_skips = Vec::new();
    let mut rewrites = Vec::new();
    let mut zero_idx_rewrites = Vec::new();
    let mut pin_idx_rewrites = Vec::new();
    let mut stats = KeepIdxStats::default();
    let mut insns: Vec<Instruction> = Vec::new();
    let mut addr_to_idx: HashMap<u64, usize> = HashMap::new();

    let mut analyze_unit = |env: &mut KeepIdxEnv<'_>,
                            unit_insns: &[Instruction],
                            unit_a2i: &HashMap<u64, usize>,
                            site_offs: &[usize],
                            unit_rva: u32,
                            unit_end_rva: u32|
     -> Option<()> {
        if unit_insns.is_empty() {
            return Some(());
        }

        // Build CFG predecessors, detect `RSP` address escape, and mark external entry points
        // (instruction 0, any cross-unit direct-branch target, and all blocks if `IndirectBranch`).
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); unit_insns.len()];
        let mut has_ext_pred: Vec<bool> = vec![false; unit_insns.len()];
        has_ext_pred[0] = true; // Function entry always has external caller predecessor (tail-rec safe!).
        let mut has_ind_branch = false;
        let mut rsp_escapes = false;

        // Every `.pdata` direct branch landing inside `[unit_rva, unit_end_rva)` MUST land
        // on a decoded instruction boundary and marks that instruction externally reachable.
        for &tgt in external_branch_targets_pdata.range(unit_rva as u64..unit_end_rva as u64) {
            if let Some(&idx) = unit_a2i.get(&tgt) {
                has_ext_pred[idx] = true;
            } else {
                tracing::warn!(
                    unit = format_args!("{:#x}..{:#x}", unit_rva, unit_end_rva),
                    target = format_args!("{:#x}", tgt),
                    "keep-index: .pdata external branch target lands off instruction boundary; rejecting globally"
                );
                return None;
            }
        }
        // Non-`.pdata` gaps can contain jump-table/alignment data bytes decoded as spurious
        // branches: on-boundary targets mark that instruction, off-boundary targets conservatively
        // mark the entire unit externally reachable (forcing safe zero-pin + thunk fallback).
        for &tgt in external_branch_targets_gap.range(unit_rva as u64..unit_end_rva as u64) {
            if let Some(&idx) = unit_a2i.get(&tgt) {
                has_ext_pred[idx] = true;
            } else {
                has_ext_pred.fill(true);
            }
        }

        for (i, ins) in unit_insns.iter().enumerate() {
            if (ins.mnemonic() == Mnemonic::Lea
                && (ins.memory_base() == Register::RSP || ins.memory_index() == Register::RSP))
                || matches!(ins.mnemonic(), Mnemonic::Enter | Mnemonic::Leave)
            {
                rsp_escapes = true;
            } else {
                for op_i in 0..ins.op_count() {
                    if ins.op_kind(op_i) == OpKind::Register
                        && gpr_index(ins.op_register(op_i)) == Some(4)
                    {
                        let ok_rsp_op = matches!(
                            ins.mnemonic(),
                            Mnemonic::Sub | Mnemonic::Add | Mnemonic::And
                        ) && op_i == 0
                            && ins.op_count() == 2
                            && ins.op1_kind() != OpKind::Register;
                        if !ok_rsp_op {
                            rsp_escapes = true;
                        }
                    }
                }
            }
            match ins.flow_control() {
                FlowControl::Next | FlowControl::Call | FlowControl::IndirectCall => {
                    if i + 1 < unit_insns.len() {
                        preds[i + 1].push(i);
                    }
                }
                FlowControl::UnconditionalBranch => {
                    let tgt = ins.near_branch_target();
                    if let Some(&t) = unit_a2i.get(&tgt) {
                        preds[t].push(i);
                    } else if tgt >= unit_rva as u64 && tgt < unit_end_rva as u64 {
                        tracing::warn!(
                            unit = format_args!("{:#x}..{:#x}", unit_rva, unit_end_rva),
                            at = format_args!("{:#x}", ins.ip()),
                            target = format_args!("{:#x}", tgt),
                            "keep-index: in-unit branch lands off instruction boundary; rejecting globally"
                        );
                        return None;
                    }
                }
                FlowControl::ConditionalBranch => {
                    if i + 1 < unit_insns.len() {
                        preds[i + 1].push(i);
                    }
                    let tgt = ins.near_branch_target();
                    if let Some(&t) = unit_a2i.get(&tgt) {
                        preds[t].push(i);
                    } else if tgt >= unit_rva as u64 && tgt < unit_end_rva as u64 {
                        tracing::warn!(
                            unit = format_args!("{:#x}..{:#x}", unit_rva, unit_end_rva),
                            at = format_args!("{:#x}", ins.ip()),
                            target = format_args!("{:#x}", tgt),
                            "keep-index: in-unit conditional branch lands off instruction boundary; rejecting globally"
                        );
                        return None;
                    }
                }
                FlowControl::IndirectBranch => {
                    if !env.indirect_target_dead(ins, 0) {
                        has_ind_branch = true;
                    }
                }
                _ => {}
            }
        }
        // In any unit containing an unresolved indirect branch (intra-unit switch table)
        // OR any `.pdata` fragment participating in a `UNW_FLAG_CHAININFO` unwind chain
        // (PGO/EH-split hot/cold fragment reachable via a parent/sibling switch table),
        // any instruction (including a fallthrough case label) can be an indirect target;
        // conservatively mark every instruction externally reachable.
        if has_ind_branch || chained_pdata.contains(&(unit_rva, unit_end_rva)) {
            has_ext_pred.fill(true);
        }

        // Phase 1: Audit every `_tls_index` reference strictly.
        // Any non-`mov r32, [_tls_index]` or non-scaled in-unit read rejects globally (`return None`).
        // If `idx_reg` can escape a unit exit (switch, cold split, call/icall, ret in RAX), we set
        // `force_zero_pin_unit = true`, rewriting every `_tls_index` load in this unit to
        // `mov r32, 0; nop` and forcing every `gs:[0x58]` site in this unit thunked (`&arr[index]`).
        let mut unit_idx_loads: Vec<ZeroIdxRewrite> = Vec::new();
        let mut unit_scaled_loads: BTreeMap<usize, (u8, u8)> = BTreeMap::new();
        let mut force_zero_pin_unit = false;

        for (i, ins) in unit_insns.iter().enumerate() {
            if !(ins.is_ip_rel_memory_operand()
                && ins.ip_rel_memory_address() == tls_idx_rva as u64)
            {
                continue;
            }
            if ins.mnemonic() != Mnemonic::Mov
                || ins.op0_kind() != OpKind::Register
                || ins.op0_register().size() != 4
                || ins.segment_prefix() != Register::None
                || has_addr_size_override(code, (ins.ip() as usize) - section_rva, ins.len())
            {
                tracing::warn!(
                    unit = format_args!("{:#x}..{:#x}", unit_rva, unit_end_rva),
                    at = format_args!("{:#x}", ins.ip()),
                    "keep-index: non-mov32 _tls_index reference; rejecting KEEP_INDEX globally"
                );
                return None;
            }
            let idx_reg = gpr_index(ins.op0_register())?;
            let min_len = if idx_reg >= 8 { 6 } else { 5 };
            if ins.len() < min_len {
                tracing::warn!(
                    unit = format_args!("{:#x}", unit_rva),
                    at = format_args!("{:#x}", ins.ip()),
                    "keep-index: _tls_index load too short for zero-pin; rejecting globally"
                );
                return None;
            }
            unit_idx_loads.push(ZeroIdxRewrite {
                off: (ins.ip() as usize) - section_rva,
                len: ins.len(),
                dst_reg: idx_reg,
            });

            let mut vis = vec![0u8; unit_insns.len()];
            let mut stack = vec![(i + 1, 0xFFu8)];
            let mut found_scaled = false;
            while let Some((mut cur, mut live)) = stack.pop() {
                loop {
                    if cur >= unit_insns.len() {
                        force_zero_pin_unit = true;
                        break;
                    }
                    if live & !vis[cur] == 0 {
                        break;
                    }
                    vis[cur] |= live;
                    let ci = &unit_insns[cur];
                    let info = env.factory.info(ci);
                    let mut rmask = 0u8;
                    let mut wmask = 0u8;
                    if let Some(km) = is_self_zero_idiom(ci, idx_reg) {
                        wmask |= km;
                    } else {
                        for ur in info.used_registers() {
                            if gpr_index(ur.register()) != Some(idx_reg) {
                                continue;
                            }
                            match ur.access() {
                                OpAccess::Read
                                | OpAccess::CondRead
                                | OpAccess::ReadWrite
                                | OpAccess::ReadCondWrite => {
                                    rmask |= reg_read_mask(ur.register());
                                }
                                OpAccess::Write => {
                                    wmask |= reg_write_kill_mask(ur.register());
                                }
                                _ => {}
                            }
                        }
                    }
                    if rmask & live != 0 {
                        if let Some((base_reg, dst_reg)) = as_scaled_tls_load_for_idx(ci, idx_reg) {
                            unit_scaled_loads.insert(cur, (base_reg, dst_reg));
                            found_scaled = true;
                        } else {
                            tracing::warn!(
                                unit = format_args!("{:#x}", unit_rva),
                                at = format_args!("{:#x}", ci.ip()),
                                "keep-index: non-scaled read of _tls_index; rejecting KEEP_INDEX globally"
                            );
                            return None;
                        }
                    }
                    live &= !wmask;
                    if live == 0 {
                        break;
                    }
                    match ci.flow_control() {
                        FlowControl::Next => cur += 1,
                        FlowControl::Return => {
                            if idx_reg == 0 {
                                force_zero_pin_unit = true;
                            }
                            break;
                        }
                        FlowControl::Interrupt => break,
                        FlowControl::Call => {
                            let Ok(tgt) = u32::try_from(ci.near_branch_target()) else {
                                force_zero_pin_unit = true;
                                break;
                            };
                            let call_depth = if legacy_47118ed { 3 } else { 8 };
                            if matches!(idx_reg, 0 | 1 | 2 | 8 | 9 | 10 | 11) {
                                match env.callee_reg_effect(tgt, idx_reg, call_depth, legacy_47118ed) {
                                    CalleeRegEffect::UnreadMustKill => break,
                                    CalleeRegEffect::UnreadMayPreserve => cur += 1,
                                    CalleeRegEffect::Reads => {
                                        force_zero_pin_unit = true;
                                        break;
                                    }
                                }
                            } else {
                                cur += 1;
                            }
                        }
                        FlowControl::IndirectCall => {
                            if matches!(idx_reg, 0 | 1 | 2 | 8 | 9) {
                                if env.indirect_target_dead(ci, idx_reg) {
                                    break;
                                }
                                force_zero_pin_unit = true;
                                break;
                            }
                            if matches!(idx_reg, 10 | 11) {
                                // External / virtual indirect call (Win64 volatile scratch).
                                break;
                            }
                            cur += 1;
                        }
                        FlowControl::UnconditionalBranch => {
                            if let Some(&t) = unit_a2i.get(&ci.near_branch_target()) {
                                cur = t;
                            } else {
                                let tgt_dead = u32::try_from(ci.near_branch_target())
                                    .ok()
                                    .is_some_and(|t| {
                                        let eff = env.callee_reg_effect(t, idx_reg, if legacy_47118ed { 3 } else { 8 }, legacy_47118ed);
                                        if !legacy_47118ed && idx_reg == 0 {
                                            eff == CalleeRegEffect::UnreadMustKill
                                        } else {
                                            eff != CalleeRegEffect::Reads
                                        }
                                    });
                                if !tgt_dead {
                                    force_zero_pin_unit = true;
                                }
                                break;
                            }
                        }
                        FlowControl::ConditionalBranch => {
                            if let Some(&t) = unit_a2i.get(&ci.near_branch_target()) {
                                stack.push((t, live));
                                cur += 1;
                            } else {
                                let tgt_dead = u32::try_from(ci.near_branch_target())
                                    .ok()
                                    .is_some_and(|t| {
                                        let eff = env.callee_reg_effect(t, idx_reg, if legacy_47118ed { 3 } else { 8 }, legacy_47118ed);
                                        if !legacy_47118ed && idx_reg == 0 {
                                            eff == CalleeRegEffect::UnreadMustKill
                                        } else {
                                            eff != CalleeRegEffect::Reads
                                        }
                                    });
                                if !tgt_dead {
                                    force_zero_pin_unit = true;
                                }
                                cur += 1;
                            }
                        }
                        FlowControl::IndirectBranch => {
                            if !env.indirect_target_dead(ci, idx_reg) {
                                force_zero_pin_unit = true;
                            }
                            break;
                        }
                        _ => {
                            force_zero_pin_unit = true;
                            break;
                        }
                    }
                }
            }
            if !found_scaled && !force_zero_pin_unit {
                tracing::warn!(
                    unit = format_args!("{:#x}", unit_rva),
                    at = format_args!("{:#x}", ins.ip()),
                    "keep-index: _tls_index load has no scaled TLS use; rejecting KEEP_INDEX globally"
                );
                return None;
            }
        }

        // Phase 2b (not in LARP More Better, `strict` only): index-origin proof. Walks back
        // from every verified scaled load over all predecessors; the index register must be
        // written last by a `_tls_index` load of this unit on each path. An external entry,
        // any other write, or (for a volatile register) a call on the way means the index
        // may come from elsewhere, and the unit goes to the zero-index plan, on the terms of a
        // unit whose base is unproven (below).
        let mut idx_unproven = false;
        if strict && !force_zero_pin_unit {
            let idx_loads: HashMap<usize, u8> = unit_idx_loads
                .iter()
                .filter_map(|l| Some((*unit_a2i.get(&((section_rva + l.off) as u64))?, l.dst_reg)))
                .collect();
            'origin: for &l_idx in unit_scaled_loads.keys() {
                let Some(idx_reg) = gpr_index(unit_insns[l_idx].memory_index()) else {
                    idx_unproven = true;
                    break;
                };
                if has_ext_pred[l_idx] || preds[l_idx].is_empty() {
                    idx_unproven = true;
                    break;
                }
                let mut seen: HashSet<usize> = HashSet::new();
                let mut stack: Vec<usize> = preds[l_idx].clone();
                while let Some(p) = stack.pop() {
                    if !seen.insert(p) {
                        continue;
                    }
                    if idx_loads.get(&p) == Some(&idx_reg) {
                        continue; // this path's index is a load of this unit
                    }
                    let pi = &unit_insns[p];
                    let writes = env.factory.info(pi).used_registers().iter().any(|ur| {
                        gpr_index(ur.register()) == Some(idx_reg)
                            && matches!(
                                ur.access(),
                                OpAccess::Write
                                    | OpAccess::ReadWrite
                                    | OpAccess::CondWrite
                                    | OpAccess::ReadCondWrite
                            )
                    });
                    let lost_in_call = matches!(pi.flow_control(), FlowControl::Call | FlowControl::IndirectCall)
                        && matches!(idx_reg, 0 | 1 | 2 | 8 | 9 | 10 | 11);
                    if writes || lost_in_call || has_ext_pred[p] || preds[p].is_empty() {
                        idx_unproven = true;
                        break 'origin;
                    }
                    stack.extend(preds[p].iter().copied());
                }
            }
        }

        // If this unit's `_tls_index` load(s) can escape a unit exit, zero-pin EVERY `_tls_index`
        // load in this unit to `mov r32, 0; nop` and force all `gs:[0x58]` sites in this unit
        // thunked (`&arr[index]`). Because Phase 3 never lets a native site escape any unit,
        // every site in this unit AND any downstream consumer sees `(&arr[index])[0] == arr[index]`.
        struct SiteInfo {
            off: usize,
            insn_idx: usize,
            reg: u8,
            scaled_uses: Vec<(usize, u8, u8)>,
            thunked: bool,
        }
        let mut sites: Vec<SiteInfo> = Vec::with_capacity(site_offs.len());
        let mut site_idx_to_pos: HashMap<usize, usize> = HashMap::new();
        for &off in site_offs {
            let rva = (section_rva + off) as u64;
            let Some(&s_idx) = unit_a2i.get(&rva) else {
                tracing::warn!(
                    unit = format_args!("{:#x}", unit_rva),
                    site = format_args!("{:#x}", rva),
                    "keep-index: site not aligned in decoded unit; rejecting globally"
                );
                return None;
            };
            let Some(reg) = match_gs_load(code, off) else {
                tracing::warn!(
                    unit = format_args!("{:#x}", unit_rva),
                    off = format_args!("{:#x}", off),
                    "keep-index: expected gs:[0x58] load failed re-match; rejecting globally"
                );
                return None;
            };
            site_idx_to_pos.insert(s_idx, sites.len());
            sites.push(SiteInfo {
                off,
                insn_idx: s_idx,
                reg,
                scaled_uses: Vec::new(),
                thunked: false,
            });
        }

        // Phase 2: Backward base-origin proof for every verified scaled load (with complete
        // external-predecessor set `has_ext_pred`).
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        enum Loc {
            Reg(u8),
            RspSlot(i64),
        }
        let mut base_unproven = false;
        'loads: for (&l_idx, &(base_reg, dst_reg)) in &unit_scaled_loads {
            if force_zero_pin_unit {
                break;
            }
            if has_ext_pred[l_idx] || preds[l_idx].is_empty() {
                base_unproven = true;
                break;
            }
            let mut bvis: HashSet<(usize, Loc)> = HashSet::new();
            let mut bstack: Vec<(usize, Loc)> = preds[l_idx]
                .iter()
                .map(|&p| (p, Loc::Reg(base_reg)))
                .collect();
            let mut reaching_sites: Vec<usize> = Vec::new();
            while let Some((p, loc)) = bstack.pop() {
                if !bvis.insert((p, loc)) {
                    continue;
                }
                let pi = &unit_insns[p];
                match loc {
                    Loc::Reg(r) => {
                        let pinfo = env.factory.info(pi);
                        let mut writes_r = false;
                        for ur in pinfo.used_registers() {
                            if gpr_index(ur.register()) == Some(r)
                                && matches!(
                                    ur.access(),
                                    OpAccess::Write
                                        | OpAccess::ReadWrite
                                        | OpAccess::CondWrite
                                        | OpAccess::ReadCondWrite
                                )
                            {
                                writes_r = true;
                            }
                        }
                        if writes_r {
                            if let Some(&spos) = site_idx_to_pos.get(&p) {
                                if sites[spos].reg == r {
                                    reaching_sites.push(spos);
                                    continue;
                                }
                            }
                            if !rsp_escapes
                                && pi.mnemonic() == Mnemonic::Mov
                                && pi.op0_kind() == OpKind::Register
                                && pi.op0_register().size() == 8
                                && gpr_index(pi.op0_register()) == Some(r)
                                && pi.op1_kind() == OpKind::Memory
                                && pi.memory_base() == Register::RSP
                                && pi.memory_index() == Register::None
                                && (pi.memory_displacement64() as i64) >= 0x20
                            {
                                let disp = pi.memory_displacement64() as i64;
                                if has_ext_pred[p] || preds[p].is_empty() {
                                    base_unproven = true;
                                    break 'loads;
                                }
                                for &pp in &preds[p] {
                                    bstack.push((pp, Loc::RspSlot(disp)));
                                }
                                continue;
                            }
                            if pi.mnemonic() == Mnemonic::Mov
                                && pi.op0_kind() == OpKind::Register
                                && pi.op0_register().size() == 8
                                && gpr_index(pi.op0_register()) == Some(r)
                                && pi.op1_kind() == OpKind::Register
                                && pi.op1_register().size() == 8
                            {
                                if let Some(src) = gpr_index(pi.op1_register()) {
                                    if has_ext_pred[p] || preds[p].is_empty() {
                                        base_unproven = true;
                                        break 'loads;
                                    }
                                    for &pp in &preds[p] {
                                        bstack.push((pp, Loc::Reg(src)));
                                    }
                                    continue;
                                }
                            }
                            base_unproven = true;
                            break 'loads;
                        }
                        if pi.flow_control() == FlowControl::Call
                            && matches!(r, 0 | 1 | 2 | 8 | 9 | 10 | 11)
                        {
                            let ok = u32::try_from(pi.near_branch_target())
                                .ok()
                                .is_some_and(|tgt| env.callee_preserves_reg_unread(tgt, r));
                            if !ok {
                                base_unproven = true;
                                break 'loads;
                            }
                        } else if pi.flow_control() == FlowControl::IndirectCall
                            && matches!(r, 0 | 1 | 2 | 8 | 9 | 10 | 11)
                        {
                            base_unproven = true;
                            break 'loads;
                        }
                        if has_ext_pred[p] || preds[p].is_empty() {
                            base_unproven = true;
                            break 'loads;
                        }
                        for &pp in &preds[p] {
                            bstack.push((pp, Loc::Reg(r)));
                        }
                    }
                    Loc::RspSlot(disp) => {
                        let pinfo = env.factory.info(pi);
                        if !matches!(
                            pi.flow_control(),
                            FlowControl::Call | FlowControl::IndirectCall
                        ) {
                            for ur in pinfo.used_registers() {
                                if gpr_index(ur.register()) == Some(4)
                                    && matches!(
                                        ur.access(),
                                        OpAccess::Write
                                            | OpAccess::ReadWrite
                                            | OpAccess::CondWrite
                                            | OpAccess::ReadCondWrite
                                    )
                                {
                                    base_unproven = true;
                                    break 'loads;
                                }
                            }
                        }
                        let is_exact_spill = pi.mnemonic() == Mnemonic::Mov
                            && pi.op0_kind() == OpKind::Memory
                            && pi.memory_base() == Register::RSP
                            && pi.memory_index() == Register::None
                            && (pi.memory_displacement64() as i64) == disp
                            && pi.op1_kind() == OpKind::Register
                            && pi.op1_register().size() == 8;
                        if is_exact_spill {
                            let Some(src) = gpr_index(pi.op1_register()) else {
                                base_unproven = true;
                                break 'loads;
                            };
                            if has_ext_pred[p] || preds[p].is_empty() {
                                base_unproven = true;
                                break 'loads;
                            }
                            for &pp in &preds[p] {
                                bstack.push((pp, Loc::Reg(src)));
                            }
                            continue;
                        }
                        let overlaps = pinfo.used_memory().iter().any(|m| {
                            if !matches!(
                                m.access(),
                                OpAccess::Write
                                    | OpAccess::ReadWrite
                                    | OpAccess::CondWrite
                                    | OpAccess::ReadCondWrite
                            ) {
                                return false;
                            }
                            // Catch both `RSP` and `ESP`-based stack writes.
                            if gpr_index(m.base()) != Some(4) {
                                return false;
                            }
                            if m.index() != Register::None {
                                return true;
                            }
                            let md = m.displacement() as i64;
                            let sz = (m.memory_size().size() as i64).max(8);
                            md < disp + 8 && md + sz > disp
                        });
                        if overlaps || has_ext_pred[p] || preds[p].is_empty() {
                            base_unproven = true;
                            break 'loads;
                        }
                        for &pp in &preds[p] {
                            bstack.push((pp, Loc::RspSlot(disp)));
                        }
                    }
                }
            }
            if reaching_sites.is_empty() {
                base_unproven = true;
                break;
            }
            reaching_sites.sort_unstable();
            reaching_sites.dedup();
            for spos in reaching_sites {
                sites[spos].scaled_uses.push((l_idx, dst_reg, base_reg));
            }
        }

        // Phase 3: Per-site classification (runs even on `force_zero_pin_unit` / `base_unproven`
        // units so a live `gs:[0x58]` base crossing an unresolved `IndirectBranch` ALWAYS rejects
        // globally, closing cross-unit PGO-split jump-table hazards) (native `arr` vs conservatively thunked `&arr[index]`).
        // Walks ALL reachable paths inside the unit (no early `break 'dfs`) so every reachable
        // `as_scaled_tls_load` is cross-checked against Phase 1+2.
        for s in &mut sites {
            if s.scaled_uses.is_empty() {
                s.thunked = true;
            }
            let reg = s.reg;
            let mut vis = vec![0u8; unit_insns.len()];
            let mut stack = vec![(s.insn_idx + 1, 0xFFu8)];
            while let Some((mut idx, mut live)) = stack.pop() {
                loop {
                    if idx >= unit_insns.len() {
                        s.thunked = true;
                        break;
                    }
                    if live & !vis[idx] == 0 {
                        break;
                    }
                    vis[idx] |= live;
                    let ins = &unit_insns[idx];
                    let info = env.factory.info(ins);
                    let mut rmask = 0u8;
                    let mut wmask = 0u8;
                    if let Some(km) = is_self_zero_idiom(ins, reg) {
                        wmask |= km;
                    } else {
                        for ur in info.used_registers() {
                            if gpr_index(ur.register()) != Some(reg) {
                                continue;
                            }
                            match ur.access() {
                                OpAccess::Read
                                | OpAccess::CondRead
                                | OpAccess::ReadWrite
                                | OpAccess::ReadCondWrite => {
                                    rmask |= reg_read_mask(ur.register());
                                }
                                OpAccess::Write => {
                                    wmask |= reg_write_kill_mask(ur.register());
                                }
                                _ => {}
                            }
                        }
                    }
                    if rmask & live != 0 {
                        if as_scaled_tls_load(ins, reg).is_some() {
                            // Cross-check: every reachable scaled load MUST be verified by Phase 1+2.
                            if !force_zero_pin_unit
                                && !base_unproven
                                && !unit_scaled_loads
                                    .get(&idx)
                                    .is_some_and(|&(b, _)| b == reg)
                            {
                                tracing::warn!(
                                    unit = format_args!("{:#x}", unit_rva),
                                    at = format_args!("{:#x}", ins.ip()),
                                    "keep-index: scaled load on TLS base missing _tls_index proof; rejecting globally"
                                );
                                return None;
                            }
                        } else {
                            // Pure zero-offset deref or any other read/copy/spill forces this site
                            // thunked, while continuing the walk to finish cross-checking all paths.
                            s.thunked = true;
                        }
                    }
                    live &= !wmask;
                    if live == 0 {
                        break;
                    }
                    match ins.flow_control() {
                        FlowControl::Next => idx += 1,
                        FlowControl::Return => {
                            if reg == 0 {
                                s.thunked = true;
                            }
                            break;
                        }
                        FlowControl::Interrupt => break,
                        FlowControl::Call => {
                            let Ok(tgt) = u32::try_from(ins.near_branch_target()) else {
                                s.thunked = true;
                                break;
                            };
                            let call_depth = if legacy_47118ed { 3 } else { 8 };
                            if matches!(reg, 0 | 1 | 2 | 8 | 9 | 10 | 11) {
                                match env.callee_reg_effect(tgt, reg, call_depth, legacy_47118ed) {
                                    CalleeRegEffect::Reads => {
                                        s.thunked = true;
                                        break;
                                    }
                                    CalleeRegEffect::UnreadMustKill => break,
                                    CalleeRegEffect::UnreadMayPreserve => idx += 1,
                                }
                            } else {
                                idx += 1;
                            }
                        }
                        FlowControl::IndirectCall => {
                            if matches!(reg, 0 | 10 | 11) {
                                break;
                            }
                            if matches!(reg, 1 | 2 | 8 | 9) {
                                if env.indirect_target_dead(ins, reg) {
                                    break;
                                }
                                s.thunked = true;
                                break;
                            }
                            idx += 1;
                        }
                        FlowControl::UnconditionalBranch => {
                            if let Some(&t) = unit_a2i.get(&ins.near_branch_target()) {
                                idx = t;
                            } else {
                                let tgt_dead = u32::try_from(ins.near_branch_target())
                                    .ok()
                                    .is_some_and(|t| {
                                        let eff = env.callee_reg_effect(t, reg, if legacy_47118ed { 3 } else { 8 }, legacy_47118ed);
                                        if !legacy_47118ed && reg == 0 {
                                            eff == CalleeRegEffect::UnreadMustKill
                                        } else {
                                            eff != CalleeRegEffect::Reads
                                        }
                                    });
                                if !tgt_dead {
                                    s.thunked = true;
                                }
                                break;
                            }
                        }
                        FlowControl::ConditionalBranch => {
                            if let Some(&t) = unit_a2i.get(&ins.near_branch_target()) {
                                stack.push((t, live));
                                idx += 1;
                            } else {
                                let tgt_dead = u32::try_from(ins.near_branch_target())
                                    .ok()
                                    .is_some_and(|t| {
                                        let eff = env.callee_reg_effect(t, reg, if legacy_47118ed { 3 } else { 8 }, legacy_47118ed);
                                        if !legacy_47118ed && reg == 0 {
                                            eff == CalleeRegEffect::UnreadMustKill
                                        } else {
                                            eff != CalleeRegEffect::Reads
                                        }
                                    });
                                if !tgt_dead {
                                    s.thunked = true;
                                }
                                idx += 1;
                            }
                        }
                        FlowControl::IndirectBranch => {
                            if !env.indirect_target_dead(ins, reg) {
                                // Unresolved indirect branch (intra-unit switch, PGO-split switch,
                                // or virtual/IAT tail call): thunk this site so any target sees
                                // `&arr[index]`. Intra-unit switches (`has_ind_branch`), PGO-split
                                // fragments (`chained_pdata`), and tail-call function entries
                                // (`has_ext_pred[0]`) all have `has_ext_pred = true` and therefore
                                // zero-pin `_tls_index` (or reject if no local `gs:[0x58]`).
                                s.thunked = true;
                            }
                            break;
                        }
                        _ => {
                            s.thunked = true;
                            break;
                        }
                    }
                }
            }
        }

        if force_zero_pin_unit {
            if unit_idx_loads.is_empty() {
                tracing::warn!(
                    unit = format_args!("{:#x}", unit_rva),
                    "keep-index: force_zero_pin_unit with no _tls_index loads; rejecting globally"
                );
                return None;
            }
            zero_idx_rewrites.extend(unit_idx_loads);
            return Some(());
        }
        if base_unproven {
            if sites.is_empty() || unit_idx_loads.is_empty() {
                tracing::warn!(
                    unit = format_args!("{:#x}", unit_rva),
                    "keep-index: scaled TLS load has unproven external base with no local gs:[0x58]; rejecting globally"
                );
                return None;
            }
            zero_idx_rewrites.extend(unit_idx_loads);
            return Some(());
        }
        if idx_unproven {
            // Not in LARP More Better (phase 2b), and on the terms of `base_unproven`.
            #[cfg(test)]
            {
                IDX_UNPROVEN.0.fetch_add(1, Ordering::Relaxed);
                IDX_UNPROVEN.1.fetch_add(sites.len(), Ordering::Relaxed);
            }
            if sites.is_empty() || unit_idx_loads.is_empty() {
                tracing::warn!(
                    unit = format_args!("{:#x}", unit_rva),
                    "keep-index: scaled TLS load has an unproven index with no local gs:[0x58]; rejecting globally"
                );
                return None;
            }
            zero_idx_rewrites.extend(unit_idx_loads);
            return Some(());
        }

        // Fixed-point merge check: if any scaled load is reached by both a thunked and an
        // unthunked site, upgrade the unthunked site to thunked.
        loop {
            let mut changed = false;
            let mut thunked_scaled: HashSet<usize> = HashSet::new();
            for s in &sites {
                if s.thunked {
                    for &(u_idx, _, _) in &s.scaled_uses {
                        thunked_scaled.insert(u_idx);
                    }
                }
            }
            for s in &mut sites {
                if !s.thunked
                    && s.scaled_uses
                        .iter()
                        .any(|&(u_idx, _, _)| thunked_scaled.contains(&u_idx))
                {
                    s.thunked = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut func_rewrites: HashMap<usize, ScaledRewrite> = HashMap::new();
        for s in &sites {
            if !s.thunked {
                extra_skips.push(s.off);
                stats.scaled_native += 1;
            } else {
                for &(u_idx, dst_reg, base_reg) in &s.scaled_uses {
                    let ins = &unit_insns[u_idx];
                    let rw = ScaledRewrite {
                        off: (ins.ip() as usize) - section_rva,
                        len: ins.len(),
                        dst_reg,
                        base_reg,
                    };
                    if let Some(prev) = func_rewrites.insert(u_idx, rw) {
                        if prev != rw {
                            tracing::warn!(
                                unit = format_args!("{:#x}", unit_rva),
                                at = format_args!("{:#x}", ins.ip()),
                                "keep-index: conflicting scaled rewrite; rejecting globally"
                            );
                            return None;
                        }
                    }
                }
            }
        }
        stats.mixed_rewritten += func_rewrites.len();
        rewrites.extend(func_rewrites.into_values());
        // Not in LARP More Better: this unit works with the real index.
        pin_idx_rewrites.extend(unit_idx_loads);
        Some(())
    };

    let mut sorted_funcs: Vec<((u32, u32), Vec<usize>)> = func_sites.into_iter().collect();
    sorted_funcs.sort_unstable_by_key(|&((fb, _), _)| fb);
    for ((fb, fe), site_offs) in sorted_funcs {
        let fb_off = (fb as usize) - section_rva;
        let fe_off = (fe as usize) - section_rva;
        insns.clear();
        addr_to_idx.clear();
        let mut decoder =
            Decoder::with_ip(64, &code[fb_off..fe_off], fb as u64, DecoderOptions::NONE);
        while decoder.can_decode() {
            let ins = decoder.decode();
            if ins.is_invalid() {
                tracing::warn!(
                    func = format_args!("{:#x}..{:#x}", fb, fe),
                    "keep-index: invalid instruction in .pdata func; rejecting globally"
                );
                return None;
            }
            addr_to_idx.insert(ins.ip(), insns.len());
            insns.push(ins);
        }
        analyze_unit(&mut env, &insns, &addr_to_idx, &site_offs, fb, fe)?;
    }

    // Decode each non-`.pdata` leaf gap by splitting cleanly at `int3` padding boundaries,
    // clamping `chosen >= prev_chunk_end` so consecutive chunks can never overlap.
    let mut covered_gap_ranges: Vec<(usize, usize)> = Vec::new();
    let mut sorted_gaps: Vec<((u32, u32), Vec<usize>)> = gap_sites.into_iter().collect();
    sorted_gaps.sort_unstable_by_key(|&((gb, _), _)| gb);
    for ((gb, ge), mut site_offs) in sorted_gaps {
        site_offs.sort_unstable();
        let gb_off = (gb as usize) - section_rva;
        let ge_off = (ge as usize) - section_rva;
        let mut prev_chunk_end = gb_off;
        let mut idx_s = 0usize;
        while idx_s < site_offs.len() {
            let s_off = site_offs[idx_s];
            let min_start = prev_chunk_end;
            let mut chunk_start = s_off;
            while chunk_start > min_start && code[chunk_start - 1] != 0xCC {
                chunk_start -= 1;
            }
            let mut chosen = s_off;
            for cand in [
                chunk_start,
                s_off.saturating_sub(6),
                s_off.saturating_sub(7),
                s_off,
            ] {
                if cand < min_start || cand > s_off {
                    continue;
                }
                let mut dec = Decoder::with_ip(
                    64,
                    &code[cand..ge_off],
                    (section_rva + cand) as u64,
                    DecoderOptions::NONE,
                );
                let mut aligned = false;
                while dec.can_decode() {
                    let ins = dec.decode();
                    if ins.is_invalid() || ins.mnemonic() == Mnemonic::Int3 {
                        break;
                    }
                    if ins.ip() == (section_rva + s_off) as u64 {
                        aligned = true;
                        break;
                    }
                    if ins.ip() > (section_rva + s_off) as u64 {
                        break;
                    }
                }
                if aligned {
                    chosen = cand;
                    break;
                }
            }
            insns.clear();
            addr_to_idx.clear();
            let mut decoder = Decoder::with_ip(
                64,
                &code[chosen..ge_off],
                (section_rva + chosen) as u64,
                DecoderOptions::NONE,
            );
            let mut chunk_end = chosen;
            while decoder.can_decode() {
                let ins = decoder.decode();
                if ins.is_invalid() || ins.mnemonic() == Mnemonic::Int3 {
                    break;
                }
                addr_to_idx.insert(ins.ip(), insns.len());
                chunk_end = (ins.next_ip() as usize) - section_rva;
                insns.push(ins);
            }
            covered_gap_ranges.push((chosen, chunk_end));
            prev_chunk_end = chunk_end;
            let mut group = vec![s_off];
            idx_s += 1;
            while idx_s < site_offs.len() && site_offs[idx_s] < chunk_end {
                group.push(site_offs[idx_s]);
                idx_s += 1;
            }
            analyze_unit(
                &mut env,
                &insns,
                &addr_to_idx,
                &group,
                (section_rva + chosen) as u32,
                (section_rva + chunk_end) as u32,
            )?;
        }
    }

    // Verify no uncovered non-`.pdata` gap contains an unaudited `_tls_index` reference,
    // re-synchronizing after every `0xCC` padding run so a desynchronized prefix cannot hide
    // a leaf function referencing `_tls_index`.
    for (gb, ge) in non_pdata_gaps {
        let gb_off = (gb as usize) - section_rva;
        let ge_off = (ge as usize) - section_rva;
        let gslice = &code[gb_off..ge_off];
        if collect_rva_ref_hits(gslice, gb as usize, tls_idx_rva).is_empty() {
            continue;
        }
        let mut cursor = gb_off;
        while cursor < ge_off {
            while cursor < ge_off && code[cursor] == 0xCC {
                cursor += 1;
            }
            if cursor >= ge_off {
                break;
            }
            let mut run_end = cursor;
            while run_end < ge_off && code[run_end] != 0xCC {
                run_end += 1;
            }
            let run_slice = &code[cursor..run_end];
            let hits = collect_rva_ref_hits(run_slice, section_rva + cursor, tls_idx_rva);
            if !hits.is_empty() {
                let mut decoder = Decoder::with_ip(
                    64,
                    run_slice,
                    (section_rva + cursor) as u64,
                    DecoderOptions::NONE,
                );
                let mut decoded_starts: HashSet<usize> = HashSet::new();
                while decoder.can_decode() {
                    let ins = decoder.decode();
                    if ins.is_invalid() {
                        break;
                    }
                    decoded_starts.insert((ins.ip() as usize) - (section_rva + cursor));
                    if ins.is_ip_rel_memory_operand()
                        && ins.ip_rel_memory_address() == tls_idx_rva as u64
                    {
                        let ins_off = (ins.ip() as usize) - section_rva;
                        let covered = covered_gap_ranges
                            .iter()
                            .any(|&(s, e)| ins_off >= s && ins_off < e);
                        if !covered {
                            tracing::warn!(
                                at = format_args!("{:#x}", ins.ip()),
                                "keep-index: unaudited _tls_index reference in non-.pdata gap; rejecting globally"
                            );
                            return None;
                        }
                    }
                }
                for &h in &hits {
                    let abs_off = cursor + h;
                    let covered = covered_gap_ranges
                        .iter()
                        .any(|&(s, e)| abs_off >= s && abs_off < e);
                    if !covered
                        && has_unaligned_rip_ref(run_slice, section_rva + cursor, tls_idx_rva, h, &decoded_starts)
                    {
                        tracing::warn!(
                            at = format_args!("{:#x}", section_rva + abs_off),
                            "keep-index: unaligned _tls_index byte hit in non-.pdata gap; rejecting globally"
                        );
                        return None;
                    }
                }
            }
            cursor = run_end;
        }
    }

    Some(KeepPlan { extra_skips, rewrites, zero_idx: zero_idx_rewrites, pin_idx: pin_idx_rewrites, stats })
}

/// Rewrites each `mov r64, gs:[0x58]` in `code` (at address `at`) as
/// `call thunks[r]; nop4`, skipping offsets in sorted `skip_inline`.
fn patch(code: &mut [u8], at: usize, thunks: usize, skip_inline: &[usize]) -> Result<usize> {
    let mut count = 0;
    let mut skip_cursor = 0usize;
    let mut i = 0;
    while i + LOAD_LEN <= code.len() {
        while skip_cursor < skip_inline.len() && skip_inline[skip_cursor] < i {
            skip_cursor += 1;
        }
        if skip_cursor < skip_inline.len() && skip_inline[skip_cursor] == i {
            skip_cursor += 1;
            i += LOAD_LEN;
            continue;
        }
        let c = &code[i..i + LOAD_LEN];
        let rex = c[1];
        let reg = usize::from((c[3] >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
        if c[0] == 0x65
            && (rex == 0x48 || rex == 0x4C)
            && c[2] == 0x8B
            && c[3] & 0xC7 == 0x04
            && c[4..] == [0x25, 0x58, 0, 0, 0]
            && reg != 4
        {
            let rel = (thunks + reg * THUNK_SIZE) as i64 - (at + i + 5) as i64;
            let Ok(rel) = i32::try_from(rel) else {
                bail!("TLS thunk out of rel32 reach");
            };
            code[i] = 0xE8;
            code[i + 1..i + 5].copy_from_slice(&rel.to_le_bytes());
            code[i + 5..i + 9].copy_from_slice(&[0x0F, 0x1F, 0x40, 0x00]);
            count += 1;
            i += LOAD_LEN;
        } else {
            i += 1;
        }
    }
    Ok(count)
}

/// LARP More Better's analysis as it is there (without the stricter proofs),
/// for its tests. Each run also makes the strict one, and checks that it
/// only ever moves loads to the zero-index plan.
#[cfg(test)]
fn analyze_keep_tls_index(
    code: &[u8],
    section_rva: usize,
    tls_idx_rva: usize,
    already_skipped: &[usize],
    pdata_funcs: &[(u32, u32)],
    chained_pdata: &HashSet<(u32, u32)>,
    iat_arity: &HashMap<u32, u8>,
    legacy_47118ed: bool,
) -> Option<(Vec<usize>, Vec<ScaledRewrite>, Vec<ZeroIdxRewrite>, KeepIdxStats)> {
    let run = |strict| {
        analyze_keep_index(
            code,
            section_rva,
            tls_idx_rva,
            already_skipped,
            pdata_funcs,
            chained_pdata,
            iat_arity,
            legacy_47118ed,
            strict,
        )
    };
    let theirs = run(false);
    match (&theirs, run(true)) {
        (Some(t), Some(s)) => {
            let loads = |p: &KeepPlan| {
                let mut all: Vec<usize> = p.zero_idx.iter().chain(&p.pin_idx).map(|r| r.off).collect();
                all.sort_unstable();
                all
            };
            assert_eq!(loads(t), loads(&s), "both list every _tls_index load once");
            assert!(s.extra_skips.iter().all(|o| t.extra_skips.contains(o)), "strict made a load native");
            assert!(t.zero_idx.iter().all(|z| s.zero_idx.contains(z)), "strict took a unit off the zero-index plan");
        }
        (None, Some(_)) => panic!("the strict analysis accepted what LARP More Better's rejects"),
        _ => {}
    }
    theirs.map(|p| (p.extra_skips, p.rewrites, p.zero_idx, p.stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

    #[test]
    fn dirty_page_runs_skip_unchanged_pages() {
        let orig = vec![0; 3 * CODE_PAGE];
        let mut planned = orig.clone();
        assert!(dirty_page_runs(&[], &[], CODE_PAGE).is_empty());
        assert!(dirty_page_runs(&orig, &planned, CODE_PAGE).is_empty());
        planned[CODE_PAGE + 3] = 1;
        assert_eq!(
            dirty_page_runs(&orig, &planned, CODE_PAGE),
            vec![CODE_PAGE..2 * CODE_PAGE],
        );
    }

    #[test]
    fn dirty_page_runs_coalesce_and_clip_the_tail() {
        let orig = vec![0; 3 * CODE_PAGE + 17];
        let mut planned = orig.clone();
        planned[CODE_PAGE - 1] = 1;
        planned[CODE_PAGE] = 2;
        planned[orig.len() - 1] = 3;
        assert_eq!(
            dirty_page_runs(&orig, &planned, CODE_PAGE),
            vec![0..2 * CODE_PAGE, 3 * CODE_PAGE..orig.len()],
        );
        planned[2 * CODE_PAGE] = 4;
        assert_eq!(dirty_page_runs(&orig, &planned, CODE_PAGE), vec![0..orig.len()]);
    }

    #[test]
    fn dirty_page_commit_skips_reserved_clean_page_and_rolls_back_written_runs() {
        use windows_sys::Win32::System::Memory::{
            MEM_RELEASE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, VirtualFree, VirtualQuery,
        };

        // SAFETY: reserve five private pages and commit only the first four.
        let at = unsafe {
            VirtualAlloc(std::ptr::null(), 5 * CODE_PAGE, MEM_RESERVE, PAGE_READWRITE)
        };
        assert!(!at.is_null());
        // SAFETY: the first four pages lie inside the reservation.
        assert_eq!(
            unsafe { VirtualAlloc(at, 4 * CODE_PAGE, MEM_COMMIT, PAGE_EXECUTE_READ) },
            at,
        );
        let orig = vec![0; 5 * CODE_PAGE];
        let mut planned = orig.clone();
        planned[0] = 1;
        planned[2 * CODE_PAGE] = 2;
        // SAFETY: no code runs here, and only committed pages differ.
        let committed = unsafe {
            commit_dirty_pages([(at as usize, orig.as_slice(), planned.as_slice())])
        }.unwrap();
        assert_eq!(committed, (2, 5));
        // SAFETY: the first four committed pages are readable.
        assert_eq!(
            unsafe { std::slice::from_raw_parts(at.cast::<u8>(), 4 * CODE_PAGE) },
            &planned[..4 * CODE_PAGE],
        );
        // SAFETY: restore the original bytes while there are no readers.
        unsafe { commit_dirty_pages([(at as usize, planned.as_slice(), orig.as_slice())]) }
            .unwrap();

        // The last dirty run is reserved, so VirtualProtect fails after two writes.
        planned[4 * CODE_PAGE] = 3;
        // SAFETY: the reserved page cannot be made writable and will not be touched.
        let failure = unsafe {
            commit_dirty_pages([(at as usize, orig.as_slice(), planned.as_slice())])
        };
        assert!(failure.is_err());
        // SAFETY: inspect only the first four committed pages.
        let bytes = unsafe { std::slice::from_raw_parts(at.cast::<u8>(), 4 * CODE_PAGE) };
        assert_eq!(bytes, &orig[..4 * CODE_PAGE]);
        for page in [0, 2] {
            let mut info = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: query our mapping with a sized output.
            assert_ne!(unsafe {
                VirtualQuery(
                    at.cast::<u8>().add(page * CODE_PAGE).cast(),
                    &mut info,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            }, 0);
            assert_eq!(info.Protect, PAGE_EXECUTE_READ);
        }
        // SAFETY: release our reservation after the last read.
        assert_ne!(unsafe { VirtualFree(at, 0, MEM_RELEASE) }, 0);
    }

    /// `mov rax, gs:[0x58]`
    const LOAD_RAX: [u8; LOAD_LEN] = [0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0, 0, 0];

    #[test]
    fn the_zero_index_redirect_logs_each_load_it_rewrites() {
        let at = 0x7ff6_1000_0000;
        let loads = [5, CODE_PAGE - 4, 2 * CODE_PAGE + 100];
        let mut code = vec![0x90; 3 * CODE_PAGE];
        for off in loads {
            code[off..off + LOAD_LEN].copy_from_slice(&LOAD_RAX);
        }
        let orig = code.clone();
        let (patched, log) = redirect_loads(&mut code, at, at + 4 * CODE_PAGE).unwrap();
        assert_eq!(patched, loads.len());
        assert_eq!(log.iter().map(|r| r.at).collect::<Vec<_>>(), loads.map(|off| at + off));
        for r in &log {
            assert_eq!(r.written[0], 0xE8);
            assert_eq!(&r.original[..], &LOAD_RAX[..r.original.len()]);
        }
        assert_ne!(code, orig);
        assert_eq!(before_rewrites(at, &code, &log), orig);
    }

    #[test]
    fn the_rewrite_log_gives_back_the_original_code_and_nothing_a_later_write_changed() {
        let at = 0x7ff6_2000_0000;
        let mut orig: Vec<u8> = (0..3 * CODE_PAGE).map(|i| (i * 7 % 251) as u8).collect();
        for off in [5, CODE_PAGE - 4, 2 * CODE_PAGE + 100] {
            orig[off..off + LOAD_LEN].copy_from_slice(&LOAD_RAX);
        }
        let mut planned = orig.clone();
        redirect_loads(&mut planned[..2 * CODE_PAGE], at, at + 4 * CODE_PAGE).unwrap();
        planned[CODE_PAGE + 40..CODE_PAGE + 45].copy_from_slice(&[0x0F, 0x1F, 0x44, 0x00, 0x00]);
        planned[2 * CODE_PAGE + 100] = 0xE8;
        planned[2 * CODE_PAGE + 3000] ^= 0x01;
        let log = rewrites_between(at, &orig, &planned);
        assert_eq!(before_rewrites(at, &planned, &log), orig);
        for lo in (0..planned.len()).step_by(37) {
            let hi = (lo + 85).min(planned.len());
            assert_eq!(before_rewrites(at + lo, &planned[lo..hi], &log), orig[lo..hi], "{lo:#x}");
        }
        let near_a_run = |i: usize| log.iter().any(|r| i + 4 >= r.at - at && i < r.at - at + r.written.len() + 4);
        for i in (0..planned.len()).filter(|&i| near_a_run(i) || i % 509 == 0) {
            let mut tampered = planned.clone();
            tampered[i] ^= 0x5A;
            let view = before_rewrites(at, &tampered, &log);
            assert_ne!(view, orig, "a write at {i:#x} slipped through");
        }
    }

    fn decode_slice(bytes: &[u8], ip: u64) -> (Vec<Instruction>, HashMap<u64, usize>) {
        let mut dec = Decoder::with_ip(64, bytes, ip, DecoderOptions::NONE);
        let mut insns = Vec::new();
        let mut a2i = HashMap::new();
        while dec.can_decode() {
            let ins = dec.decode();
            assert!(!ins.is_invalid());
            a2i.insert(ins.ip(), insns.len());
            insns.push(ins);
        }
        (insns, a2i)
    }

    #[test]
    fn eflags_liveness_rejects_live_flags_and_accepts_overwritten_flags() {
        // `cmove eax, ecx; ret` reads ZF before overwrite -> NOT dead.
        let live_code = [0x0F, 0x44, 0xC1, 0xC3];
        let (insns, a2i) = decode_slice(&live_code, 0x1000);
        assert!(!is_eflags_dead_at(&insns, &a2i, 0));

        // `xor eax, eax; ret` overwrites all 6 arithmetic flags before any read -> dead.
        let dead_code = [0x31, 0xC0, 0xC3];
        let (insns, a2i) = decode_slice(&dead_code, 0x1000);
        assert!(is_eflags_dead_at(&insns, &a2i, 0));

        // `mov eax, 1; ret` -> `ret` discards arithmetic flags -> dead.
        let ret_code = [0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3];
        let (insns, a2i) = decode_slice(&ret_code, 0x1000);
        assert!(is_eflags_dead_at(&insns, &a2i, 0));
    }

    #[test]
    fn slide_inline_encodes_both_disp8_and_disp32_indices() {
        // index = 5 (disp8 = 40, written = 13, rem = 11 > 9 -> emits jmp to end + NOPs)
        let mut buf = vec![0x90u8; 24];
        emit_slide_inline_tls(&mut buf, 0, 24, 0, 5);
        let (insns, _) = decode_slice(&buf, 0x1000);
        assert_eq!(insns[0].mnemonic(), Mnemonic::Mov);
        assert_eq!(insns[1].mnemonic(), Mnemonic::Mov);
        assert_eq!(insns[1].memory_base(), Register::RAX);
        assert_eq!(insns[1].memory_displacement64(), 40);
        assert_eq!(insns[2].mnemonic(), Mnemonic::Jmp);
        assert_eq!(insns[2].near_branch_target(), 0x1000 + 24);
        assert!(insns[3..].iter().all(|i| i.mnemonic() == Mnemonic::Nop));

        // index = 25 (disp32 = 200, written = 16, rem = 8 <= 9 -> emits pure NOPs)
        let mut buf2 = vec![0x90u8; 24];
        emit_slide_inline_tls(&mut buf2, 0, 24, 0, 25);
        let (insns2, _) = decode_slice(&buf2, 0x1000);
        assert_eq!(insns2[0].mnemonic(), Mnemonic::Mov);
        assert_eq!(insns2[1].mnemonic(), Mnemonic::Mov);
        assert_eq!(insns2[1].memory_base(), Register::RAX);
        assert_eq!(insns2[1].memory_displacement64(), 200);
        assert!(insns2[2..].iter().all(|i| i.mnemonic() == Mnemonic::Nop));
    }

    /// Helper: emits `mov r32, dword ptr [rip + (target_rva - next_ip)]` (6 bytes for r0..r7, 7 for r8..r15).
    fn emit_mov_r32_rip(buf: &mut Vec<u8>, sec_rva: usize, reg: u8, target_rva: usize) {
        if reg >= 8 {
            buf.push(0x44);
        }
        buf.push(0x8B);
        buf.push(((reg & 7) << 3) | 0x05);
        let next_rva = sec_rva + buf.len() + 4;
        let disp = (target_rva as i64 - next_rva as i64) as i32;
        buf.extend_from_slice(&disp.to_le_bytes());
    }

    #[test]
    fn keep_index_rejects_unproven_scaled_load_and_rolls_back_all_sections_transactionally() {
        let tls_idx_rva = 0x9000usize;
        let iat = HashMap::new();

        // Section 1: clean scaled load `mov ecx, [_tls_index]; mov rax, gs:[0x58]; mov rax, [rax + rcx*8]; ret`
        let mut sec1 = Vec::new();
        emit_mov_r32_rip(&mut sec1, 0x1000, 1, tls_idx_rva);
        sec1.extend_from_slice(&LOAD_RAX);
        sec1.extend_from_slice(&[0x48, 0x8B, 0x04, 0xC8]); // mov rax, [rax + rcx*8]
        sec1.push(0xC3); // ret

        // Section 2: UNPROVEN external base register (caller-provided RBX, NO local `gs:[0x58]` def)
        // `mov ecx, [_tls_index]; mov rax, [rbx + rcx*8]; ret` -> MUST reject globally!
        let mut sec2 = Vec::new();
        emit_mov_r32_rip(&mut sec2, 0x2000, 1, tls_idx_rva);
        sec2.extend_from_slice(&[0x48, 0x8B, 0x04, 0xCB]); // mov rax, [rbx + rcx*8] (base RBX unproven!)
        sec2.push(0xC3); // ret

        let pdata = vec![
            (0x1000u32, 0x1000u32 + sec1.len() as u32),
            (0x2000u32, 0x2000u32 + sec2.len() as u32),
        ];

        // Alone, Section 1 passes KEEP_INDEX (native scaled, 0 thunks).
        let ok_one = plan_sections_transactional(
            &[SectionInput { start_va: 0x1_0000_1000, section_rva: 0x1000, bytes: &sec1 }],
            0x1_0001_0000,
            tls_idx_rva,
            5,
            &[],
            &pdata,
            &HashSet::new(),
            &iat,
            false,
            true,
            false,
        )
        .unwrap();
        assert!(ok_one.keep_idx_active);
        assert_eq!(ok_one.patched_thunks, 0);
        assert_eq!(ok_one.keep_idx_stats.scaled_native, 1);

        // Together with Section 2 (unproven base at scaled load), KEEP_INDEX MUST reject globally
        // and roll back Section 1 to the zero-index thunked plan (NO partial commit!).
        let rolled = plan_sections_transactional(
            &[
                SectionInput { start_va: 0x1_0000_1000, section_rva: 0x1000, bytes: &sec1 },
                SectionInput { start_va: 0x1_0000_2000, section_rva: 0x2000, bytes: &sec2 },
            ],
            0x1_0001_0000,
            tls_idx_rva,
            5,
            &[],
            &pdata,
            &HashSet::new(),
            &iat,
            false,
            true,
            false,
        )
        .unwrap();
        assert!(!rolled.keep_idx_active, "unproven base in sec2 must reject KEEP_INDEX globally");
        assert_eq!(rolled.patched_thunks, 1, "sec1 must be thunked after global rollback");
        assert_eq!(rolled.sections[0][6], 0xE8, "sec1 must have thunk call, not unpatched native load");
    }

    #[test]
    fn keep_index_thunks_potential_escapes_and_rejects_unverified_scaled_loads() {
        let tls_idx_rva = 0x9000usize;
        let iat = HashMap::new();

        // 1. Return with live TLS base in RAX (`mov ecx, [_tls_index]; mov rax, gs:[0x58]; mov rdx, [rax + rcx*8]; ret`)
        //    Must NOT leave `mov rax, gs:[0x58]` native: keeps it thunked & rewrites `[rax+rcx*8]` -> `[rax]`.
        let mut ret_rax = Vec::new();
        emit_mov_r32_rip(&mut ret_rax, 0x1000, 1, tls_idx_rva);
        ret_rax.extend_from_slice(&LOAD_RAX);
        ret_rax.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC8]); // mov rdx, [rax + rcx*8]
        ret_rax.push(0xC3);
        let (skips, rws, zrws, st) = analyze_keep_tls_index(
            &ret_rax, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + ret_rax.len() as u32)], &HashSet::new(), &iat, false).expect("ret_in_rax stays conservatively thunked");
        assert!(zrws.is_empty());
        assert!(skips.is_empty(), "site returning live RAX must stay thunked");
        assert_eq!(st.scaled_native, 0);
        assert_eq!(rws.len(), 1);

        // 2. Call to unknown target with live TLS base in RCX: stays thunked & rewrites scaled load.
        let mut call_rcx = Vec::new();
        emit_mov_r32_rip(&mut call_rcx, 0x1000, 0, tls_idx_rva);
        call_rcx.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0, 0, 0]); // mov rcx, gs:[0x58]
        call_rcx.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC1]); // mov rdx, [rcx + rax*8]
        call_rcx.extend_from_slice(&[0xE8, 0x00, 0x01, 0x00, 0x00]); // call unknown
        call_rcx.push(0xC3);
        let (skips, rws, zrws, _) = analyze_keep_tls_index(
            &call_rcx, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + call_rcx.len() as u32)], &HashSet::new(), &iat, false).unwrap();
        assert!(skips.is_empty(), "call with live RCX to unknown callee must stay thunked");
        assert!(rws.len() == 1 || zrws.len() == 1, "must rewrite scaled load or zero-pin _tls_index");

        // Regression test: an IN-SECTION callee reading RCX
        // and an IndirectCall with live RCX must BOTH stay conservatively thunked in default mode.
        let mut in_sec_reads = Vec::new();
        in_sec_reads.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0x00, 0x00, 0x00]); // mov rcx, gs:[0x58]
        in_sec_reads.extend_from_slice(&[0x8B, 0x05]);
        let disp_r = (tls_idx_rva as i32) - (0x1000 + in_sec_reads.len() as i32 + 4);
        in_sec_reads.extend_from_slice(&disp_r.to_le_bytes()); // mov eax, [rip + _tls_index]
        in_sec_reads.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC1]); // mov rdx, [rcx + rax*8]
        // call rel32 to helper right after ret (inside same section!)
        in_sec_reads.extend_from_slice(&[0xE8, 0x01, 0x00, 0x00, 0x00]); // call +1 (past ret)
        in_sec_reads.push(0xC3); // ret
        let helper_rva = 0x1000u32 + in_sec_reads.len() as u32;
        in_sec_reads.extend_from_slice(&[0x48, 0x8B, 0x01]); // mov rax, [rcx]  <-- READS RCX!
        in_sec_reads.push(0xC3); // ret
        let helper_end = 0x1000u32 + in_sec_reads.len() as u32;
        let pdata_pair = [(0x1000u32, helper_rva), (helper_rva, helper_end)];
        let (skips_in, rws_in, zrws_in, _) = analyze_keep_tls_index(
            &in_sec_reads, 0x1000, tls_idx_rva, &[], &pdata_pair, &HashSet::new(), &iat, false
        ).unwrap();
        assert!(skips_in.is_empty(), "in-section callee reading live RCX must stay thunked");
        assert!(rws_in.len() == 1 || zrws_in.len() == 1);

        let mut ind_call_rcx = Vec::new();
        ind_call_rcx.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0x00, 0x00, 0x00]); // mov rcx, gs:[0x58]
        ind_call_rcx.extend_from_slice(&[0x8B, 0x05]);
        let disp_i = (tls_idx_rva as i32) - (0x1000 + ind_call_rcx.len() as i32 + 4);
        ind_call_rcx.extend_from_slice(&disp_i.to_le_bytes()); // mov eax, [rip + _tls_index]
        ind_call_rcx.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC1]); // mov rdx, [rcx + rax*8]
        ind_call_rcx.extend_from_slice(&[0x31, 0xC0]); // xor eax, eax (kill _tls_index; RCX stays live)
        ind_call_rcx.extend_from_slice(&[0xFF, 0x52, 0x18]); // call qword ptr [rdx + 0x18]
        ind_call_rcx.push(0xC3);
        let (skips_ic, rws_ic, zrws_ic, _) = analyze_keep_tls_index(
            &ind_call_rcx, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + ind_call_rcx.len() as u32)], &HashSet::new(), &iat, false
        ).unwrap();
        assert!(skips_ic.is_empty(), "indirect call with live RCX must stay thunked");
        assert!(rws_ic.len() == 1 || zrws_ic.len() == 1);

        // 3. Partial 8-bit write (`setne dl`) followed by 64-bit read (`mov [rdi], rdx`):
        //    Byte-lane mask `0xFE & 0xFF != 0` detects upper-byte leak -> must stay thunked!
        let mut upper_leak = Vec::new();
        emit_mov_r32_rip(&mut upper_leak, 0x1000, 1, tls_idx_rva); // mov ecx, [_tls_index]
        upper_leak.extend_from_slice(&[0x65, 0x48, 0x8B, 0x14, 0x25, 0x58, 0, 0, 0]); // mov rdx, gs:[0x58]
        upper_leak.extend_from_slice(&[0x48, 0x8B, 0x04, 0xCA]); // mov rax, [rdx + rcx*8]
        upper_leak.extend_from_slice(&[0x0F, 0x95, 0xC2]); // setne dl
        upper_leak.extend_from_slice(&[0x48, 0x89, 0x17]); // mov [rdi], rdx
        upper_leak.push(0xC3);
        let (skips, rws, zrws, _) = analyze_keep_tls_index(
            &upper_leak, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + upper_leak.len() as u32)], &HashSet::new(), &iat, false).unwrap();
        assert!(zrws.is_empty());
        assert!(skips.is_empty(), "64-bit read after 8-bit write must stay thunked");
        assert_eq!(rws.len(), 1);

        // 4. Non-scaled read of `_tls_index` (`mov eax, [_tls_index]; mov [rdi], eax; ret`) MUST reject globally!
        let mut bad_idx = Vec::new();
        emit_mov_r32_rip(&mut bad_idx, 0x1000, 0, tls_idx_rva);
        bad_idx.extend_from_slice(&[0x89, 0x07, 0xC3]); // mov [rdi], eax; ret
        assert!(
            analyze_keep_tls_index(
                &bad_idx, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + bad_idx.len() as u32)], &HashSet::new(), &iat, false).is_none(),
            "non-scaled read of _tls_index must reject KEEP_INDEX globally"
        );

        // 5. Scaled load on TLS base whose index did NOT come from `_tls_index` MUST reject globally!
        let mut unverified_scaled = Vec::new();
        unverified_scaled.extend_from_slice(&LOAD_RAX);
        unverified_scaled.extend_from_slice(&[0x48, 0x8B, 0x04, 0xC8, 0xC3]); // mov rax, [rax + rcx*8]; ret
        assert!(
            analyze_keep_tls_index(
                &unverified_scaled, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + unverified_scaled.len() as u32)], &HashSet::new(), &iat, false).is_none(),
            "scaled load missing _tls_index proof must reject KEEP_INDEX globally"
        );
    }

    #[test]
    fn keep_index_unlocks_byte_lane_sbb_int3_dead_callee_and_rewrites_spill_and_chkstk() {
        let tls_idx_rva = 0x9000usize;
        let iat = HashMap::new();

        // 1. Byte-lane partial write + 8-bit read + `sbb` self-zero + `int3` trap -> all NATIVE!
        let mut byte_lane = Vec::new();
        emit_mov_r32_rip(&mut byte_lane, 0x1000, 0, tls_idx_rva);
        byte_lane.extend_from_slice(&[0x65, 0x48, 0x8B, 0x14, 0x25, 0x58, 0, 0, 0]); // mov rdx, gs:[0x58]
        byte_lane.extend_from_slice(&[0x48, 0x8B, 0x0C, 0xC2]); // mov rcx, [rdx + rax*8]
        byte_lane.extend_from_slice(&[0x0F, 0x95, 0xC2]); // setne dl
        byte_lane.extend_from_slice(&[0x88, 0x17]); // mov [rdi], dl (only byte 0 -> 0x01 & 0xFE == 0!)
        byte_lane.extend_from_slice(&[0x19, 0xD2]); // sbb edx, edx (self-zero idiom kills all 8 bytes)
        byte_lane.push(0xCC); // int3 terminal trap
        let (skips, rws, zrws, st) = analyze_keep_tls_index(
            &byte_lane, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + byte_lane.len() as u32)], &HashSet::new(), &iat, false).unwrap();
        assert!(zrws.is_empty());
        assert_eq!(skips.len(), 1, "byte-lane + sbb + int3 should unlock as native");
        assert_eq!(st.scaled_native, 1);
        assert!(rws.is_empty());

        // 2. Direct call to 1-arg callee (`rdx` dead) vs `/GL` LTCG helper that preserves `rdx`
        //    into a post-call zero-offset deref `[rdx]` (MUST stay thunked!).
        let mut two_funcs = Vec::new();
        // funcA @ 0x1000: mov eax, [_tls_index]; mov rdx, gs:[0x58]; mov rcx, [rdx+rax*8]; call funcB; ret
        emit_mov_r32_rip(&mut two_funcs, 0x1000, 0, tls_idx_rva);
        two_funcs.extend_from_slice(&[0x65, 0x48, 0x8B, 0x14, 0x25, 0x58, 0, 0, 0]);
        two_funcs.extend_from_slice(&[0x48, 0x8B, 0x0C, 0xC2]);
        let call_off = two_funcs.len();
        two_funcs.extend_from_slice(&[0xE8, 0, 0, 0, 0]);
        two_funcs.push(0xC3);
        let func_b_rva = 0x1000 + two_funcs.len() as u32;
        let rel = (func_b_rva as i32) - (0x1000 + call_off as i32 + 5);
        two_funcs[call_off + 1..call_off + 5].copy_from_slice(&rel.to_le_bytes());
        // funcB: 1-arg function `mov eax, [rcx]; xor edx, edx; ret` (UnreadMustKill on rdx!)
        two_funcs.extend_from_slice(&[0x8B, 0x01, 0x31, 0xD2, 0xC3]);
        let func_b_end = 0x1000 + two_funcs.len() as u32;
        let (skips, rws, zrws, _) = analyze_keep_tls_index(
            &two_funcs, 0x1000, tls_idx_rva, &[],
            &[(0x1000, func_b_rva), (func_b_rva, func_b_end)], &HashSet::new(), &iat, false).unwrap();
        assert!(zrws.is_empty());
        assert_eq!(skips.len(), 1, "dead arg reg across proven-unread callee must unlock");
        assert!(rws.is_empty());

        // 3. `/GL` LTCG preservation hazard: caller uses `[rdx]` AFTER calling helper that leaves `rdx` intact!
        let mut ltcg = Vec::new();
        emit_mov_r32_rip(&mut ltcg, 0x1000, 0, tls_idx_rva);
        ltcg.extend_from_slice(&[0x65, 0x48, 0x8B, 0x14, 0x25, 0x58, 0, 0, 0]);
        ltcg.extend_from_slice(&[0x48, 0x8B, 0x0C, 0xC2]); // mov rcx, [rdx + rax*8]
        let c_off = ltcg.len();
        ltcg.extend_from_slice(&[0xE8, 0, 0, 0, 0]); // call preserves_rdx
        ltcg.extend_from_slice(&[0x4C, 0x8B, 0x02]); // mov r8, [rdx] (post-call zero deref!)
        ltcg.push(0xC3);
        let helper_rva = 0x1000 + ltcg.len() as u32;
        let rel = (helper_rva as i32) - (0x1000 + c_off as i32 + 5);
        ltcg[c_off + 1..c_off + 5].copy_from_slice(&rel.to_le_bytes());
        // helper: `mov eax, 1; ret` (does NOT touch rdx -> UnreadMayPreserve!)
        ltcg.extend_from_slice(&[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC3]);
        let helper_end = 0x1000 + ltcg.len() as u32;
        let (skips, rws, zrws, _) = analyze_keep_tls_index(
            &ltcg, 0x1000, tls_idx_rva, &[],
            &[(0x1000, helper_rva), (helper_rva, helper_end)], &HashSet::new(), &iat, false).unwrap();
        assert!(zrws.is_empty());
        assert!(skips.is_empty(), "post-call zero-deref via UnreadMayPreserve must keep site thunked");
        assert_eq!(rws.len(), 1, "scaled load must be rewritten to [rdx]");

        // 4. Local stack spill (`0x9f6e80` pattern): spilled `rax` -> reloaded into `rcx` -> scaled `[rcx+rax*8]`
        //    MUST keep `0x9f6f28` thunked AND rewrite `[rcx+rax*8]` using `base_reg = RCX (1)`, NOT `RAX`!
        let mut spill = Vec::new();
        spill.extend_from_slice(&LOAD_RAX);
        spill.extend_from_slice(&[0x48, 0x89, 0x44, 0x24, 0x40]); // mov [rsp+0x40], rax
        spill.extend_from_slice(&[0x48, 0x8B, 0x00]); // mov rax, [rax] (zero deref -> thunked!)
        emit_mov_r32_rip(&mut spill, 0x1000, 0, tls_idx_rva); // mov eax, [_tls_index]
        spill.extend_from_slice(&[0x48, 0x8B, 0x4C, 0x24, 0x40]); // mov rcx, [rsp+0x40]
        let scaled_off = spill.len();
        spill.extend_from_slice(&[0x48, 0x8B, 0x04, 0xC1]); // mov rax, [rcx + rax*8]
        spill.push(0xC3);
        let (skips, rws, zrws, _) = analyze_keep_tls_index(
            &spill, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + spill.len() as u32)], &HashSet::new(), &iat, false).unwrap();
        assert!(zrws.is_empty());
        assert!(skips.is_empty(), "spilled zero+scaled site must stay thunked");
        assert_eq!(rws.len(), 1);
        assert_eq!(rws[0].off, scaled_off);
        assert_eq!(rws[0].base_reg, 1, "rewrite must use reloaded base RCX, not original RAX");
        assert_eq!(rws[0].dst_reg, 0);

        // 5. `__chkstk` pattern (`0xf9f650`): `rcx` survives `call chkstk` into post-call scaled load!
        let mut chkstk = Vec::new();
        chkstk.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0, 0, 0]); // mov rcx, gs:[0x58]
        chkstk.extend_from_slice(&[0x48, 0x8B, 0x11]); // mov rdx, [rcx] (zero deref -> thunked!)
        let ck_call = chkstk.len();
        chkstk.extend_from_slice(&[0xE8, 0, 0, 0, 0]); // call chkstk_stub
        emit_mov_r32_rip(&mut chkstk, 0x1000, 0, tls_idx_rva); // mov eax, [_tls_index]
        let ck_scaled = chkstk.len();
        chkstk.extend_from_slice(&[0x48, 0x8B, 0x04, 0xC1]); // mov rax, [rcx + rax*8]
        chkstk.push(0xC3);
        let ck_stub_rva = 0x1000 + chkstk.len() as u32;
        let rel = (ck_stub_rva as i32) - (0x1000 + ck_call as i32 + 5);
        chkstk[ck_call + 1..ck_call + 5].copy_from_slice(&rel.to_le_bytes());
        // chkstk_stub: `nop; ret` (neither reads nor writes rcx)
        chkstk.extend_from_slice(&[0x90, 0xC3]);
        let ck_stub_end = 0x1000 + chkstk.len() as u32;
        let (skips, rws, zrws, _) = analyze_keep_tls_index(
            &chkstk, 0x1000, tls_idx_rva, &[],
            &[(0x1000, ck_stub_rva), (ck_stub_rva, ck_stub_end)], &HashSet::new(), &iat, false).unwrap();
        assert!(zrws.is_empty());
        assert!(skips.is_empty(), "chkstk-preserved mixed site must stay thunked");
        assert_eq!(rws.len(), 1, "post-chkstk scaled load MUST be rewritten to [rcx]");
        assert_eq!(rws[0].off, ck_scaled);
        assert_eq!(rws[0].base_reg, 1);
    }

    #[test]
    fn elide_rejects_cross_function_interior_target_and_indirect_branch() {
        // Section-wide branch target collector catches a jump from func2 landing inside func1.
        // func1 @ 0x1000: 8 bytes of NOPs
        // func2 @ 0x1008: jmp 0x1004 (E9 F7 FF FF FF)
        let mut code = vec![0x90u8; 16];
        // jmp rel32 from IP=0x1008 (next_ip=0x100D) to 0x1004 => rel32 = -9 = 0xFFFF_FFF7
        code[8..13].copy_from_slice(&[0xE9, 0xF7, 0xFF, 0xFF, 0xFF]);
        let targets = collect_section_branch_targets(&code, 0x1000, &[(0x1000, 0x1008), (0x1008, 0x1010)]);
        assert!(
            has_interior_target(&targets, 0x1000, 0x1008, None),
            "cross-function jump into (0x1000, 0x1008) must be detected"
        );
        assert!(
            !has_interior_target(&targets, 0x1008, 0x1010, None),
            "no interior target inside func2"
        );
    }


    #[test]
    fn keep_index_zero_pins_switch_hot_cold_and_tail_recursion_counterexamples() {
        let tls_idx_rva = 0x9000usize;
        let iat = HashMap::new();

        // 1. Switch table counterexample:
        //    `mov eax, [_tls_index]; mov rcx, gs:[0x58]; mov rdx, [rcx+rax*8]; jmp r8; caseK: mov r9, [rcx+rax*8]; ret`
        //    Must zero-pin `mov eax, [_tls_index]` -> `mov eax, 0; nop` AND keep `rcx` thunked so `caseK`
        //    reads `(&arr[index])[0]` instead of `arr[2*index]`!
        let mut sw = Vec::new();
        emit_mov_r32_rip(&mut sw, 0x1000, 0, tls_idx_rva);
        sw.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0, 0, 0]); // mov rcx, gs:[0x58]
        sw.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC1]); // mov rdx, [rcx + rax*8]
        sw.extend_from_slice(&[0x41, 0xFF, 0xE0]); // jmp r8 (switch dispatch!)
        sw.extend_from_slice(&[0x4C, 0x8B, 0x0C, 0xC1]); // caseK: mov r9, [rcx + rax*8]
        sw.push(0xC3);
        let (skips, _rws, zrws, _) = analyze_keep_tls_index(
            &sw, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + sw.len() as u32)], &HashSet::new(), &iat, false).unwrap();
        assert!(skips.is_empty(), "switch table must keep gs:[0x58] site thunked");
        assert_eq!(zrws.len(), 1, "switch table must zero-pin _tls_index so caseK reads [rcx + 0]");

        // 2. Hot/cold split counterexample:
        //    `mov eax, [_tls_index]; mov rcx, gs:[0x58]; mov rdx, [rcx+rax*8]; jne cold; ret`
        //    where `cold` is a separate `.pdata` chunk doing `mov r9, [rcx+rax*8]; ret`.
        let mut hc = Vec::new();
        emit_mov_r32_rip(&mut hc, 0x1000, 0, tls_idx_rva);
        hc.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0, 0, 0]);
        hc.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC1]); // mov rdx, [rcx + rax*8]
        hc.extend_from_slice(&[0x75, 0x01]); // jne +1 (lands on cold!)
        hc.push(0xC3); // ret
        let cold_rva = 0x1000 + hc.len() as u32;
        hc.extend_from_slice(&[0x4C, 0x8B, 0x0C, 0xC1, 0xC3]); // cold: mov r9, [rcx + rax*8]; ret
        let cold_end = 0x1000 + hc.len() as u32;
        let (skips, _rws, zrws, _) = analyze_keep_tls_index(
            &hc, 0x1000, tls_idx_rva, &[], &[(0x1000, cold_rva), (cold_rva, cold_end)], &HashSet::new(), &iat, false).unwrap();
        assert!(skips.is_empty(), "hot/cold split must force hot site thunked");
        assert_eq!(zrws.len(), 1, "hot/cold split must zero-pin _tls_index so cold chunk reads [rcx + 0]");
        let mut patched = hc.clone();
        apply_zero_idx_rewrite(&mut patched, zrws[0]);
        assert_eq!(&patched[0..6], &[0xB8, 0, 0, 0, 0, 0x90], "mov eax, 0; nop");

        // 3. Self-tail-recursion counterexample:
        //    entry 0x1000: `mov eax, [_tls_index]; mov rdx, [rcx+rax*8]; mov rcx, gs:[0x58]; jmp 0x1000`
        //    Here instruction 0 has a back-edge from `jmp 0x1000` AND an external caller entry!
        //    Phase 2 MUST detect `has_ext_pred[0] = true` -> cannot prove caller's `rcx` locally ->
        //    zero-pin `mov eax, [_tls_index]` and force site thunked!
        let mut tail_rec = Vec::new();
        emit_mov_r32_rip(&mut tail_rec, 0x1000, 0, tls_idx_rva);
        tail_rec.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC1]); // mov rdx, [rcx + rax*8] (uses caller's rcx on iter 0!)
        tail_rec.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0, 0, 0]); // mov rcx, gs:[0x58]
        let jmp_back = -(tail_rec.len() as i32 + 5);
        tail_rec.push(0xE9);
        tail_rec.extend_from_slice(&jmp_back.to_le_bytes());
        let (skips, _rws, zrws, _) = analyze_keep_tls_index(
            &tail_rec, 0x1000, tls_idx_rva, &[], &[(0x1000, 0x1000 + tail_rec.len() as u32)], &HashSet::new(), &iat, false).unwrap();
        assert!(skips.is_empty(), "self-tail-recursion must NOT leave site native");
        assert_eq!(zrws.len(), 1, "self-tail-recursion must zero-pin _tls_index load");
    }

    #[test]
    #[ignore = "requires CMAC_TEST_TITLE_IMAGE pointing to the title's image (1.0.2.1), original or prepared"]
    fn keep_index_verifies_real_pe_image_when_env_set() {
        let exe_path = std::env::var("CMAC_TEST_TITLE_IMAGE")
            .expect("set CMAC_TEST_TITLE_IMAGE to run this test");
        let mut pe = std::fs::read(&exe_path).expect("read PE image");
        // Not in LARP More Better: the engine's prepared copy of the image serves as well
        // as the original, once what `prepare` cleared in its headers is found again.
        restore_import_directory(&mut pe);
        let mut info = ImageInfo::parse(&pe).expect("parse PE ImageInfo");
        if info.tls.as_ref().is_some_and(|tls| tls.callback_rvas.is_empty()) {
            let found = dyn_tls_init_by_signature(&pe, &info);
            eprintln!("REAL_PE TLS callbacks cleared in this file; taken from the on-demand helper's jump: {found:x?}");
            info.tls.as_mut().unwrap().callback_rvas = found;
        }
        eprintln!("REAL_PE import modules={} imports={}", info.imports.len(), info.import_count());
        let tls = info.tls.as_ref().expect("image must have TLS directory");
        let rva_to_file = |rva: usize| -> usize {
            for s in &info.sections {
                let sr = s.rva as usize;
                let slen = (s.virtual_size as usize).max(s.file_size as usize);
                if rva >= sr && rva < sr + slen {
                    return (s.file_offset as usize) + (rva - sr);
                }
            }
            panic!("RVA {rva:#x} not in any section");
        };
        let tls_off = rva_to_file(tls.directory_rva as usize);
        let addr_of_idx = u64::from_le_bytes(
            pe[tls_off + TLS64_ADDRESS_OF_INDEX..tls_off + TLS64_ADDRESS_OF_INDEX + 8]
                .try_into()
                .unwrap(),
        );
        let tls_idx_rva = (addr_of_idx - info.image_base) as usize;

        let pdata_sec = info
            .sections
            .iter()
            .find(|s| s.name == ".pdata")
            .expect(".pdata section");
        let pdata_bytes = &pe[pdata_sec.file_offset as usize
            ..pdata_sec.file_offset as usize
                + (pdata_sec.virtual_size as usize).min(pdata_sec.file_size as usize)];
        let (pdata_funcs, chained_pdata) = parse_pdata_and_chained(pdata_bytes, |rva, dst| {
            let rva_u = rva as usize;
            for s in &info.sections {
                let sr = s.rva as usize;
                let fsize = s.file_size as usize;
                if rva_u >= sr && rva_u.saturating_add(dst.len()) <= sr.saturating_add(fsize) {
                    let foff = (s.file_offset as usize) + (rva_u - sr);
                    if foff + dst.len() <= pe.len() {
                        dst.copy_from_slice(&pe[foff..foff + dst.len()]);
                        return true;
                    }
                }
            }
            false
        });
        eprintln!(
            "REAL_PE pdata_funcs={} chained_pdata={}",
            pdata_funcs.len(),
            chained_pdata.len()
        );
        assert!(chained_pdata.len() >= 515, "expected real PE chained unwind fragments");

        let iat_arity = build_iat_arity_map(&info);
        let exec_bufs: Vec<(usize, usize, Vec<u8>)> = info
            .sections
            .iter()
            .filter(|s| s.characteristics & SCN_MEM_EXECUTE != 0)
            .map(|s| {
                let mut v = vec![0u8; s.virtual_size as usize];
                let clen = (s.virtual_size as usize).min(s.file_size as usize);
                v[..clen].copy_from_slice(
                    &pe[s.file_offset as usize..s.file_offset as usize + clen],
                );
                (info.image_base as usize + s.rva as usize, s.rva as usize, v)
            })
            .collect();
        let inputs: Vec<SectionInput<'_>> = exec_bufs
            .iter()
            .map(|(start_va, section_rva, v)| SectionInput {
                start_va: *start_va,
                section_rva: *section_rva,
                bytes: v.as_slice(),
            })
            .collect();
        let thunks_va = (info.image_base as usize) + (info.size_of_image as usize).next_multiple_of(0x10000);

        let plan = |elide_on: bool, legacy_47118ed: bool, mode: IndexMode, strict: bool| {
            let began = std::time::Instant::now();
            let planned = plan_sections(
                &inputs,
                thunks_va,
                tls_idx_rva,
                18,
                &tls.callback_rvas,
                &pdata_funcs,
                &chained_pdata,
                &iat_arity,
                elide_on,
                true,
                legacy_47118ed,
                mode,
                strict,
            )
            .expect("plan_sections failed");
            eprintln!("REAL_PE planned in {} ms ({mode:?}, strict={strict})", began.elapsed().as_millis());
            planned
        };
        for (elide_on, legacy_47118ed) in [(false, false), (true, false), (true, true)] {
            // LARP More Better's planner as it is there.
            let planned = plan(elide_on, legacy_47118ed, IndexMode::Global, false);
            eprintln!(
                "REAL_PE elide={} legacy_47118ed={} keep_idx_active={} patched_thunks={} scaled_native={} mixed_rewritten={} guards_skipped={} slide_inlined={} cmp_je_nopped={}",
                elide_on,
                legacy_47118ed,
                planned.keep_idx_active,
                planned.patched_thunks,
                planned.keep_idx_stats.scaled_native,
                planned.keep_idx_stats.mixed_rewritten,
                planned.elide_stats.guards_skipped,
                planned.elide_stats.slide_inlined,
                planned.elide_stats.cmp_je_nopped,
            );
            assert!(planned.keep_idx_active, "KEEP_INDEX must stay active (elide={elide_on})");
            assert!(planned.keep_idx_stats.scaled_native > 20_000);
            if elide_on && !legacy_47118ed {
                assert_eq!(
                    planned.patched_thunks, 20_931,
                    "sound depth-8 matcher must pin exact 20,931 thunks (neither unsoundly lower nor regressed)"
                );
            }
            if elide_on && legacy_47118ed {
                assert_eq!(planned.patched_thunks, 21_012, "legacy mode must reproduce 47118ed exactly");
            }

            // Verify critical double-indexing traps (`0x9f6f6d` stack spill & `0xf9fa2a` __chkstk)
            // were rewritten to `mov rax, [rcx]; nop` (`48 8B 01 90`) and their source loads thunked (`0xE8`).
            let text_out = &planned.sections[0];
            let sec_rva = inputs[0].section_rva;
            assert_eq!(text_out[0x9f6f28 - sec_rva], 0xE8, "0x9f6f28 must be thunked");
            assert_eq!(&text_out[0x9f6f6d - sec_rva..0x9f6f6d - sec_rva + 4], &[0x48, 0x8B, 0x01, 0x90], "0x9f6f6d must be rewritten to mov rax, [rcx]; nop");
            assert_eq!(text_out[0xf9f9f7 - sec_rva], 0xE8, "0xf9f9f7 must be thunked");
            assert_eq!(&text_out[0xf9fa2a - sec_rva..0xf9fa2a - sec_rva + 4], &[0x48, 0x8B, 0x01, 0x90], "0xf9fa2a must be rewritten to mov rax, [rcx]; nop");
        }

        // Not in LARP More Better: what this module ships (index pinned in the code, the
        // stricter proofs, no elision), held against the same plan with the index in the image.
        let global = plan(false, false, IndexMode::Global, true);
        IDX_UNPROVEN.0.store(0, Ordering::Relaxed);
        IDX_UNPROVEN.1.store(0, Ordering::Relaxed);
        let pinned = plan(false, false, IndexMode::Pinned, true);
        eprintln!(
            "REAL_PE the index-origin proof took back {} functions with {} loads in them",
            IDX_UNPROVEN.0.load(Ordering::Relaxed),
            IDX_UNPROVEN.1.load(Ordering::Relaxed),
        );
        assert!(pinned.keep_idx_active);
        assert_pinned_plan_is_the_global_one(&inputs, 18, &global, &pinned);
        let index_loads = |p: &PlannedImage| {
            (p.pin_idx.iter().map(Vec::len).sum::<usize>(), p.zero_idx.iter().map(Vec::len).sum::<usize>())
        };
        eprintln!(
            "REAL_PE shipped (pinned, strict, no elision): patched_thunks={} scaled_native={} mixed_rewritten={} index_loads_pinned={} index_loads_left={}",
            pinned.patched_thunks,
            pinned.keep_idx_stats.scaled_native,
            pinned.keep_idx_stats.mixed_rewritten,
            index_loads(&pinned).0,
            index_loads(&pinned).1,
        );
        // Every load of `_tls_index` the code has is in one of the two lists. With the index
        // pinned, a load in neither would read 0 where LARP More Better's reads the index.
        // Counted here without the decoder, by the bytes `8B /r disp32` that name the variable.
        let loads_in_code: usize = inputs
            .iter()
            .map(|sec| {
                sec.bytes
                    .windows(6)
                    .enumerate()
                    .filter(|(at, w)| {
                        let disp = i64::from(i32::from_le_bytes(w[2..6].try_into().unwrap()));
                        w[0] == 0x8B && w[1] & 0xC7 == 0x05 && (sec.section_rva + at + 6) as i64 + disp == tls_idx_rva as i64
                    })
                    .count()
            })
            .sum();
        eprintln!("REAL_PE loads of _tls_index in the code, by their bytes: {loads_in_code}");
        assert_eq!(loads_in_code, index_loads(&pinned).0 + index_loads(&pinned).1);

        // The same with the guard elision (`CMAC_TLS_ELIDE=1`).
        let global_elide = plan(true, false, IndexMode::Global, true);
        let pinned_elide = plan(true, false, IndexMode::Pinned, true);
        assert_pinned_plan_is_the_global_one(&inputs, 18, &global_elide, &pinned_elide);
        eprintln!(
            "REAL_PE with elision (pinned, strict): patched_thunks={} scaled_native={} mixed_rewritten={} guards_skipped={} slide_inlined={} cmp_je_nopped={} index_loads_pinned={} index_loads_left={}",
            pinned_elide.patched_thunks,
            pinned_elide.keep_idx_stats.scaled_native,
            pinned_elide.keep_idx_stats.mixed_rewritten,
            pinned_elide.elide_stats.guards_skipped,
            pinned_elide.elide_stats.slide_inlined,
            pinned_elide.elide_stats.cmp_je_nopped,
            index_loads(&pinned_elide).0,
            index_loads(&pinned_elide).1,
        );

        // The whole of `commit`'s plan, on code no hook wrote into.
        let live: Vec<Vec<u8>> = inputs
            .iter()
            .map(|sec| {
                let mut code = sec.bytes.to_vec();
                patch(&mut code, sec.start_va, thunks_va, &[]).unwrap();
                code
            })
            .collect();
        let live_refs: Vec<&[u8]> = live.iter().map(Vec::as_slice).collect();
        let began = std::time::Instant::now();
        let direct = plan_direct(
            &inputs,
            &live_refs,
            thunks_va,
            tls_idx_rva,
            18,
            &tls.callback_rvas,
            &pdata_funcs,
            &chained_pdata,
            &iat_arity,
            false,
            false,
        )
        .expect("plan_direct failed");
        let c = direct.counts;
        eprintln!(
            "REAL_PE commit plan in {} ms: found={} rewritten={} left={} (direct={} elided={} left_unproven={} left_beside_a_hook={} left_hooked={}) functions_rewritten={} dirty_pages={} of {}",
            began.elapsed().as_millis(),
            c.found,
            c.rewritten(),
            c.left(),
            c.direct,
            c.elided,
            c.kept_unproven,
            c.kept_beside_foreign,
            c.foreign_sites,
            c.units_rewritten,
            live.iter().zip(&direct.sections).map(|(l, d)| dirty_page_runs(l, d, CODE_PAGE).iter().map(|r| r.len().div_ceil(CODE_PAGE)).sum::<usize>()).sum::<usize>(),
            live.iter().map(|l| l.len().div_ceil(CODE_PAGE)).sum::<usize>(),
        );
        assert_eq!(direct.sections, pinned.sections, "with no hook in the code, the commit is the plan");
        assert_eq!(c.direct, pinned.keep_idx_stats.scaled_native);
        assert_eq!(c.left(), pinned.patched_thunks);
        assert_eq!((c.elided, c.kept_beside_foreign, c.foreign_sites, c.foreign_bytes), (0, 0, 0, 0));
    }

    /// The engine's prepared copy of an image has its import directory pointed at the
    /// list's terminator (`prepare`). This points it back at the first descriptor, found
    /// by walking back while the entries are descriptors of DLLs. Another file is left as it is.
    fn restore_import_directory(pe: &mut [u8]) {
        use cmac_pe::layout::{self, dir};
        let Ok(info) = ImageInfo::parse(pe) else { return };
        if !info.imports.is_empty() {
            return;
        }
        let Some(at) = layout::data_directory_offset(pe, dir::IMPORT) else { return };
        let Some(rva) = layout::read_u32(pe, at) else { return };
        let field = |rva: u32, n: usize| -> Option<u32> {
            let off = info.rva_to_file_offset(rva)? as usize + n * 4;
            Some(u32::from_le_bytes(pe.get(off..off + 4)?.try_into().unwrap()))
        };
        let names_a_dll = |rva: u32| -> bool {
            let Some(off) = info.rva_to_file_offset(rva) else { return false };
            let name = &pe[off as usize..];
            let len = name.iter().take(64).position(|&b| b == 0).unwrap_or(0);
            len > 4 && name[..len].is_ascii() && name[..len].to_ascii_lowercase().ends_with(b".dll")
        };
        let mut first = rva;
        while first >= 20 {
            let (Some(name), Some(thunks)) = (field(first - 20, 3), field(first - 20, 4)) else { break };
            if thunks == 0 || thunks >= info.size_of_image || !names_a_dll(name) {
                break;
            }
            first -= 20;
        }
        pe[at..at + 4].copy_from_slice(&first.to_le_bytes());
    }

    /// Where the `__dyn_tls_on_demand_init` helpers of the image jump: the CRT's
    /// `__dyn_tls_init`, for a file whose TLS callback list was cleared.
    fn dyn_tls_init_by_signature(pe: &[u8], info: &ImageInfo) -> Vec<u32> {
        let mut found = Vec::new();
        for s in info.sections.iter().filter(|s| s.characteristics & SCN_MEM_EXECUTE != 0) {
            let len = (s.virtual_size as usize).min(s.file_size as usize);
            let code = &pe[s.file_offset as usize..s.file_offset as usize + len];
            for at in (0..len.saturating_sub(DYN_TLS_INIT_SIG.len() + 4)).filter(|&at| code[at..].starts_with(&DYN_TLS_INIT_SIG)) {
                let rel = i32::from_le_bytes(code[at + 10..at + 14].try_into().unwrap());
                let target = (s.rva as i64 + at as i64 + 14 + i64::from(rel)) as u32;
                if !found.contains(&target) {
                    found.push(target);
                }
            }
        }
        found
    }

    #[test]
    fn keep_index_switch_fallthrough_case_label_cannot_double_index() {
        // Indirect call counterexample:
        //   mov rcx, gs:[58h]   ; S' (thunked via jmp rdx)
        //   jmp rdx             ; switch dispatch (idx NOT live across jmp)
        // case0:
        //   nop
        //   mov rcx, gs:[58h]   ; S (falls through to case1)
        // case1:                ; jump-table target whose only static pred is S
        //   mov eax, [_tls_index]
        //   mov rdx, [rcx+rax*8] ; L — MUST be pinned/rewritten, never left unrewritten!
        //   ret
        let sec_rva: usize = 0x1000;
        let tls_idx_rva: usize = 0x9000;
        let mut code: Vec<u8> = Vec::new();
        // S': mov rcx, gs:[0x58] (9 bytes)
        let s_prime_off = code.len();
        code.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0x00, 0x00, 0x00]);
        // jmp rdx (2 bytes)
        code.extend_from_slice(&[0xFF, 0xE2]);
        // case0: nop; S: mov rcx, gs:[0x58] (falls through directly into case1!)
        code.push(0x90);
        let s_off = code.len();
        code.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0x00, 0x00, 0x00]);
        // case1: mov eax, [rip + disp32] (6 bytes)
        let idx_off = code.len();
        let next_ip = sec_rva + idx_off + 6;
        let disp = (tls_idx_rva as i64 - next_ip as i64) as i32;
        code.extend_from_slice(&[0x8B, 0x05]);
        code.extend_from_slice(&disp.to_le_bytes());
        // L: mov rdx, [rcx + rax*8] (4 bytes: 48 8B 14 C1)
        let l_off = code.len();
        code.extend_from_slice(&[0x48, 0x8B, 0x14, 0xC1]);
        // ret
        code.push(0xC3);

        let pdata = vec![(sec_rva as u32, (sec_rva + code.len()) as u32)];
        let iat = HashMap::new();
        let (skips, _rws, zrws, _) = analyze_keep_tls_index(
            &code,
            sec_rva,
            tls_idx_rva,
            &[],
            &pdata,
            &HashSet::new(),
            &iat, false)
        .expect("same-unit switch fallthrough must resolve cleanly via zero-pin + thunk");
        assert!(skips.is_empty(), "both S' and S must stay thunked");
        assert_eq!(zrws.len(), 1, "mov eax, [_tls_index] at case1 must be zero-pinned");
        let _ = (s_prime_off, l_off);

        // Cross-unit PGO-split variant A : fragment A holds `S'; jmp rdx`,
        // separate chained `.pdata` fragment B holds `S; case1: mov eax, [_tls_index]; mov rdx, [rcx+rax*8]; ret`.
        let split_rva = (sec_rva + s_off - 1) as u32;
        let pdata_split = vec![
            (sec_rva as u32, split_rva),
            (split_rva, (sec_rva + code.len()) as u32),
        ];
        let chained: HashSet<(u32, u32)> = pdata_split.iter().copied().collect();
        let (skips_b, _rws_b, zrws_b, _) = analyze_keep_tls_index(
            &code,
            sec_rva,
            tls_idx_rva,
            &[],
            &pdata_split,
            &chained,
            &iat, false)
        .expect("chained PGO-split with local S must zero-pin fragment B and thunk S'+S");
        assert!(skips_b.is_empty(), "both S' and S must stay thunked across chained PGO split");
        assert_eq!(zrws_b.len(), 1, "fragment B's mov eax, [_tls_index] must be zero-pinned");

        // Cross-unit PGO-split variant B: chained fragment B has `case1: mov r8d, [_tls_index]; mov rdx, [rcx+r8*8]; ret`
        // (non-escaping `r8` index, NO local `gs:[0x58]` site) -> `base_unproven && sites.is_empty()` -> must reject globally (`None`).
        let mut code_no_s: Vec<u8> = Vec::new();
        code_no_s.extend_from_slice(&[0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0x00, 0x00, 0x00]); // S'
        code_no_s.extend_from_slice(&[0xFF, 0xE2]); // jmp rdx
        let split_b_rva = (sec_rva + code_no_s.len()) as u32;
        let idx_b_off = code_no_s.len();
        let next_ip_b = sec_rva + idx_b_off + 7;
        let disp_b = (tls_idx_rva as i64 - next_ip_b as i64) as i32;
        code_no_s.extend_from_slice(&[0x44, 0x8B, 0x05]); // mov r8d, [rip + disp32]
        code_no_s.extend_from_slice(&disp_b.to_le_bytes());
        code_no_s.extend_from_slice(&[0x4A, 0x8B, 0x14, 0xC1, 0xC3]); // mov rdx, [rcx + r8*8]; ret
        let pdata_no_s = vec![
            (sec_rva as u32, split_b_rva),
            (split_b_rva, (sec_rva + code_no_s.len()) as u32),
        ];
        let chained_no_s: HashSet<(u32, u32)> = pdata_no_s.iter().copied().collect();
        let res_no_s = analyze_keep_tls_index(
            &code_no_s,
            sec_rva,
            tls_idx_rva,
            &[],
            &pdata_no_s,
            &chained_no_s,
            &iat, false);
        assert!(
            res_no_s.is_none(),
            "chained PGO-split fragment with scaled load and no local gs:[0x58] must reject globally"
        );
    }

    #[test]
    fn parse_pdata_and_chained_detects_unw_flag_chaininfo_and_unreadable() {
        // Synthetic xdata image starting at RVA 0x2000:
        // - 0x2000: normal UNWIND_INFO (version=1, flags=0, codes=0)
        // - 0x2010: chained UNWIND_INFO (version=1, flags=UNW_FLAG_CHAININFO=4 -> byte0=0x21, codes=1 -> padded=2)
        //           followed at 0x2010 + 4 + 4 = 0x2018 by parent RUNTIME_FUNCTION (0x1000, 0x1100, 0x2000)
        let mut xdata = vec![0u8; 0x40];
        xdata[0x00..0x04].copy_from_slice(&[0x01, 0x04, 0x00, 0x00]); // normal
        xdata[0x10..0x14].copy_from_slice(&[0x21, 0x00, 0x01, 0x00]); // version=1, CHAININFO, 1 code
        xdata[0x18..0x1C].copy_from_slice(&0x1000u32.to_le_bytes()); // parent begin
        xdata[0x1C..0x20].copy_from_slice(&0x1100u32.to_le_bytes()); // parent end
        xdata[0x20..0x24].copy_from_slice(&0x2000u32.to_le_bytes()); // parent unwind

        let mut pdata = Vec::new();
        for (b, e, u) in [
            (0x1000u32, 0x1100u32, 0x2000u32), // parent (no chain flag on itself)
            (0x1200u32, 0x1280u32, 0x2010u32), // chained cold child
            (0x1300u32, 0x1350u32, 0x2000u32), // independent unchained func
            (0x1400u32, 0x1420u32, 0x9999u32), // unreadable unwind RVA -> conservatively chained
        ] {
            pdata.extend_from_slice(&b.to_le_bytes());
            pdata.extend_from_slice(&e.to_le_bytes());
            pdata.extend_from_slice(&u.to_le_bytes());
        }

        let (funcs, chained) = parse_pdata_and_chained(&pdata, |rva, dst| {
            let Some(off) = rva.checked_sub(0x2000).map(|x| x as usize) else {
                return false;
            };
            if off + dst.len() > xdata.len() {
                return false;
            }
            dst.copy_from_slice(&xdata[off..off + dst.len()]);
            true
        });
        assert_eq!(funcs.len(), 4);
        assert!(chained.contains(&(0x1000, 0x1100)), "parent of chained child must be marked");
        assert!(chained.contains(&(0x1200, 0x1280)), "chained cold child must be marked");
        assert!(!chained.contains(&(0x1300, 0x1350)), "unrelated unchained func stays unmarked");
        assert!(chained.contains(&(0x1400, 0x1420)), "unreadable unwind_rva conservatively marked");
    }

    // ---------------------------------------------------------------------
    // Tests of what this module adds to LARP More Better's planner: the
    // pinned index against the calls on real threads, the hook-overlap
    // check, the stricter proofs, and the switch being off.
    // ---------------------------------------------------------------------

    const RSP: u8 = 4;
    /// The registers a function hands back as it got them, in push order.
    const SAVED: [u8; 8] = [3, 5, 6, 7, 12, 13, 14, 15];

    fn push(buf: &mut Vec<u8>, reg: u8) {
        if reg >= 8 {
            buf.push(0x41);
        }
        buf.push(0x50 | (reg & 7));
    }

    fn pop(buf: &mut Vec<u8>, reg: u8) {
        if reg >= 8 {
            buf.push(0x41);
        }
        buf.push(0x58 | (reg & 7));
    }

    /// `mov r64, gs:[0x58]`
    fn emit_gs_load(buf: &mut Vec<u8>, reg: u8) {
        buf.extend([0x65, 0x48 | ((reg >> 3) << 2), 0x8B, ((reg & 7) << 3) | 4, 0x25, 0x58, 0, 0, 0]);
    }

    /// `mov dst, [base + idx*8]`
    fn emit_scaled_load(buf: &mut Vec<u8>, dst: u8, base: u8, idx: u8) {
        let rex = 0x48 | ((dst >> 3) << 2) | ((idx >> 3) << 1) | (base >> 3);
        let sib = 0xC0 | ((idx & 7) << 3) | (base & 7);
        if base & 7 == 5 {
            buf.extend([rex, 0x8B, 0x44 | ((dst & 7) << 3), sib, 0x00]);
        } else {
            buf.extend([rex, 0x8B, 0x04 | ((dst & 7) << 3), sib]);
        }
    }

    /// `mov dst, src`, 64-bit
    fn emit_mov_reg(buf: &mut Vec<u8>, dst: u8, src: u8) {
        buf.extend([0x48 | ((src >> 3) << 2) | (dst >> 3), 0x89, 0xC0 | ((src & 7) << 3) | (dst & 7)]);
    }

    /// `mov [at], src`, 64-bit, `at` one of rax, rcx, rdx, rbx, rsi, rdi, r8 to r11, r14, r15
    fn emit_store(buf: &mut Vec<u8>, at: u8, src: u8) {
        assert!(!matches!(at & 7, 4 | 5));
        buf.extend([0x48 | ((src >> 3) << 2) | (at >> 3), 0x89, ((src & 7) << 3) | (at & 7)]);
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Shape {
        /// `mov idx, [_tls_index]; mov base, gs:[0x58]; mov dst, [base + idx*8]`
        IndexFirst,
        /// `mov base, gs:[0x58]; mov idx, [_tls_index]; mov dst, [base + idx*8]`
        ArrayFirst,
        /// As `IndexFirst` with the array pointer copied before the scaled load, so the load keeps its call.
        Copied,
        /// As `IndexFirst` with the index in `rax` and alive at the `ret`, so the function stays on the zero-index plan.
        IndexEscapes,
    }

    struct Func {
        begin: usize,
        end: usize,
        shape: Shape,
        /// Offset of its `mov base, gs:[0x58]`.
        site: usize,
    }

    /// One function per shape and choice of registers: every base register, nine index
    /// registers, three destinations. Each stores the block pointer it read at `[rcx]` and
    /// returns with every non-volatile register as it got it, so it can be called.
    fn emit_funcs(sec_rva: usize, tls_idx_rva: usize) -> (Vec<u8>, Vec<Func>) {
        let mut code = Vec::new();
        let mut funcs = Vec::new();
        let other = |taken: &[u8]| (0..16u8).find(|r| *r != RSP && !taken.contains(r)).unwrap();
        for base in (0..16u8).filter(|&r| r != RSP) {
            for idx in [0u8, 1, 2, 8, 11, 3, 12, 13, 15].into_iter().filter(|&r| r != base) {
                for dst in [base, idx, other(&[base, idx])] {
                    for shape in [Shape::IndexFirst, Shape::ArrayFirst, Shape::Copied, Shape::IndexEscapes] {
                        if shape == Shape::IndexEscapes && (idx != 0 || dst == 0) {
                            continue;
                        }
                        let begin = code.len();
                        for reg in SAVED {
                            push(&mut code, reg);
                        }
                        push(&mut code, 1); // where the caller wants the result
                        let site;
                        if shape == Shape::ArrayFirst {
                            site = code.len();
                            emit_gs_load(&mut code, base);
                            emit_mov_r32_rip(&mut code, sec_rva, idx, tls_idx_rva);
                        } else {
                            emit_mov_r32_rip(&mut code, sec_rva, idx, tls_idx_rva);
                            site = code.len();
                            emit_gs_load(&mut code, base);
                        }
                        if shape == Shape::Copied {
                            emit_mov_reg(&mut code, other(&[base, idx, dst]), base);
                        }
                        emit_scaled_load(&mut code, dst, base, idx);
                        let out = [10u8, 11, 9].into_iter().find(|&r| r != dst).unwrap();
                        pop(&mut code, out);
                        emit_store(&mut code, out, dst);
                        for reg in SAVED.into_iter().rev() {
                            pop(&mut code, reg);
                        }
                        if shape != Shape::IndexEscapes {
                            code.extend([0x31, 0xC0]); // xor eax, eax: nothing of ours is returned
                        }
                        code.push(0xC3);
                        funcs.push(Func { begin, end: code.len(), shape, site });
                        while code.len() % 16 != 0 {
                            code.push(0xCC);
                        }
                    }
                }
            }
        }
        (code, funcs)
    }

    /// Executable, writable memory of ours.
    fn rwx(len: usize) -> usize {
        // SAFETY: a fresh allocation.
        let at = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
        assert!(!at.is_null());
        at as usize
    }

    /// # Safety
    /// `at` is writable for `bytes.len()` bytes and no thread runs code there.
    unsafe fn poke(at: usize, bytes: &[u8]) {
        // SAFETY: forwarded from the caller.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
            FlushInstructionCache(GetCurrentProcess(), at as _, bytes.len());
        }
    }

    /// # Safety
    /// `at` is readable for `len` bytes.
    unsafe fn peek(at: usize, len: usize) -> Vec<u8> {
        // SAFETY: forwarded from the caller.
        unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec()
    }

    /// A TLS array for the calling thread: slot 0 is the thread's real one (this test
    /// binary's own thread-locals), every other slot a value no other slot or thread has.
    /// `block_exists` false: the title's block is not there yet (a null slot).
    fn tls_slots(seed: usize, index: u32, block_exists: bool) -> Vec<usize> {
        let mut slots: Vec<usize> = (0..64).map(|k| seed + k * 0x100 + 8).collect();
        if !block_exists {
            slots[index as usize] = 0;
        }
        let real: usize;
        // SAFETY: the thread's TLS array pointer (TEB+0x58), a plain load.
        unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) real, options(nostack, readonly, preserves_flags)) };
        if real != 0 {
            // SAFETY: the array has at least the slot of the exe.
            slots[0] = unsafe { (real as *const usize).read() };
        }
        slots
    }

    /// Calls every function at `entries` on the calling thread with `slots` as its TLS
    /// array, and returns what each stored.
    fn run_with_tls_array(entries: &[usize], slots: &[usize]) -> Vec<usize> {
        let mut got = vec![usize::MAX; entries.len()];
        let out = got.as_mut_ptr();
        let new = slots.as_ptr() as usize;
        // SAFETY: between the two swaps only the generated functions run: they read the
        // array, store one value and return. The thread's own array is back before
        // anything else can read thread-local storage.
        unsafe {
            let old: usize;
            std::arch::asm!("mov {old}, gs:[0x58]", "mov gs:[0x58], {new}", old = out(reg) old, new = in(reg) new, options(nostack, preserves_flags));
            for (k, &entry) in entries.iter().enumerate() {
                let f: extern "system" fn(*mut usize) = std::mem::transmute(entry);
                f(out.add(k));
            }
            std::arch::asm!("mov gs:[0x58], {old}", old = in(reg) old, options(nostack, preserves_flags));
        }
        got
    }

    /// A thread that stays for the whole test, with its own TLS array.
    struct Worker {
        go: std::sync::mpsc::Sender<()>,
        got: std::sync::mpsc::Receiver<(usize, Vec<usize>)>,
        thread: std::thread::JoinHandle<()>,
    }

    impl Worker {
        fn spawn(entries: Vec<usize>, seed: usize, index: u32, block_exists: bool) -> Worker {
            let (go, go_rx) = std::sync::mpsc::channel::<()>();
            let (got_tx, got) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                let slots = tls_slots(seed, index, block_exists);
                while go_rx.recv().is_ok() {
                    got_tx.send((slots[index as usize], run_with_tls_array(&entries, &slots))).unwrap();
                }
            });
            Worker { go, got, thread }
        }

        /// (what every function must have read on this thread, what each read)
        fn run(&self) -> (usize, Vec<usize>) {
            self.go.send(()).unwrap();
            self.got.recv().unwrap()
        }
    }

    const TEXT_RVA: usize = 0x1000;
    const TEXT2_RVA: usize = 0x2_2000;
    const PDATA_RVA: usize = 0x2_4000;
    const RDATA_RVA: usize = 0x2_A000;
    const DATA_RVA: usize = 0x2_C000;
    const STUB_RVA: usize = 0x2_E000;
    const IMAGE_SIZE: usize = 0x3_0000;
    const TLS_DIR_RVA: usize = RDATA_RVA + 0x100;
    const TLS_INDEX_RVA: usize = DATA_RVA;
    const FLAG_RVA: usize = DATA_RVA + 0x10;

    /// An image as the Windows loader leaves one: two code sections, a function table, a
    /// TLS directory whose index the OS has written, and a TLS callback that stores the
    /// reason it is called with.
    struct FakeImage {
        base: usize,
        info: ImageInfo,
        funcs: Vec<Func>,
        text_len: usize,
    }

    impl FakeImage {
        fn map(index: u32) -> FakeImage {
            let base = rwx(IMAGE_SIZE);
            let (code, funcs) = emit_funcs(TEXT_RVA, TLS_INDEX_RVA);
            assert!(code.len() <= TEXT2_RVA - TEXT_RVA);
            let mut pdata = Vec::new();
            for f in &funcs {
                for v in [TEXT_RVA + f.begin, TEXT_RVA + f.end, RDATA_RVA] {
                    pdata.extend((v as u32).to_le_bytes());
                }
            }
            assert!(pdata.len() <= RDATA_RVA - PDATA_RVA);
            // mov [rip + flag], edx; ret
            let mut callback = vec![0x89, 0x15];
            callback.extend(((FLAG_RVA as i64 - (TEXT2_RVA + 6) as i64) as i32).to_le_bytes());
            callback.push(0xC3);
            // SAFETY: our own fresh memory.
            unsafe {
                poke(base + TEXT_RVA, &code);
                poke(base + TEXT2_RVA, &callback);
                poke(base + PDATA_RVA, &pdata);
                poke(base + RDATA_RVA, &[0x01, 0, 0, 0]); // UNWIND_INFO: version 1, no flags, no codes
                poke(base + TLS_DIR_RVA + TLS64_ADDRESS_OF_INDEX, &(base + TLS_INDEX_RVA).to_le_bytes());
                poke(base + TLS_INDEX_RVA, &index.to_le_bytes());
            }
            let section = |name: &str, rva: usize, size: usize, characteristics: u32| cmac_pe::SectionInfo {
                name: name.into(),
                rva: rva as u32,
                virtual_size: size as u32,
                file_offset: 0,
                file_size: 0,
                characteristics,
            };
            let info = ImageInfo {
                machine: 0x8664,
                characteristics: 0x0022,
                timestamp: 0,
                subsystem: 2,
                dll_characteristics: 0,
                image_base: base as u64,
                size_of_image: IMAGE_SIZE as u32,
                entry_rva: 0,
                stack_reserve: 0,
                stack_commit: 0,
                sections: vec![
                    section(".text", TEXT_RVA, code.len(), 0x6000_0020),
                    section(".text2", TEXT2_RVA, 0x100, 0x6000_0020),
                    section(".pdata", PDATA_RVA, pdata.len(), 0x4000_0040),
                    section(".rdata", RDATA_RVA, 0x1000, 0x4000_0040),
                    section(".data", DATA_RVA, 0x1000, 0xC000_0040),
                ],
                imports: Vec::new(),
                delay_imports: Vec::new(),
                exports: Vec::new(),
                tls: Some(cmac_pe::TlsInfo {
                    directory_rva: TLS_DIR_RVA as u32,
                    callbacks_va: 0,
                    callback_rvas: vec![TEXT2_RVA as u32],
                }),
                has_relocations: true,
                has_exception_table: true,
                has_load_config: false,
                codeview: None,
            };
            FakeImage { base, info, funcs, text_len: code.len() }
        }

        fn text(&self) -> Vec<u8> {
            // SAFETY: our own mapped section.
            unsafe { peek(self.base + TEXT_RVA, self.text_len) }
        }

        fn tls_index(&self) -> u32 {
            // SAFETY: our own mapped data.
            u32::from_le_bytes(unsafe { peek(self.base + TLS_INDEX_RVA, 4) }.try_into().unwrap())
        }

        fn flag(&self) -> u32 {
            // SAFETY: our own mapped data.
            u32::from_le_bytes(unsafe { peek(self.base + FLAG_RVA, 4) }.try_into().unwrap())
        }
    }

    fn build_1_0_2_1() -> blake3::Hash {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&[0xb9, 0x9f, 0x87, 0x6b, 0x74, 0xd4, 0xa7, 0x7f]);
        blake3::Hash::from_bytes(bytes)
    }

    /// The whole path on a mapped image, through the parent's real redirect: every shape
    /// of load, with the call and without, on the same five threads (four that stay for
    /// the whole test, one of them with no block yet, and this one, which makes the
    /// commit as the title's main thread does). Also: the switch off, another build, two
    /// functions another hook wrote into, the view that gives the code back, and the one
    /// TLS callback for elided guards.
    ///
    /// The only test that uses the statics of this module and of its parent.
    #[test]
    fn direct_reads_on_a_mapped_image_return_what_the_calls_returned_on_every_thread() {
        for index in [11u32, 40] {
            let image = FakeImage::map(index);
            let (base, info) = (image.base, &image.info);
            let text_va = base + TEXT_RVA;
            let entries: Vec<usize> = image.funcs.iter().map(|f| text_va + f.begin).collect();
            let original = image.text();

            // Off: nothing is copied. (On by default: seen where the run has `CMAC_TLS_DIRECT=0`.)
            if !direct_enabled() {
                // SAFETY: mapped, not running.
                unsafe { before_redirect(base, info, &build_1_0_2_1()) };
                assert!(SNAPSHOT.lock().unwrap().is_none());
            }
            // SAFETY: mapped, not running.
            let snapshot = unsafe { snapshot_of(base, info, &build_1_0_2_1()) };
            // SAFETY: mapped, not running.
            let other_build = unsafe { snapshot_of(base, info, &blake3::hash(b"another build")) };
            assert!(snapshot.build && snapshot.sections.len() == 2 && snapshot.sections[0].1 == original);
            assert!(!other_build.build && other_build.sections.is_empty());

            // The parent's redirect, as `load` runs it.
            // SAFETY: mapped, not running.
            let redirected_loads = unsafe { super::super::redirect(base, info) }.unwrap();
            assert_eq!(redirected_loads, image.funcs.len());
            assert_eq!(super::super::title_tls_index(), Some(index));
            assert_eq!(image.tls_index(), 0);
            let redirected = image.text();
            assert_ne!(redirected, original);

            let workers: Vec<Worker> = (0..4)
                .map(|t| Worker::spawn(entries.clone(), 0x1000_0000 * (t + 1), index, t != 3))
                .collect();
            let mine = tls_slots(0x7000_0000, index, true);
            let run_all = || {
                let mut all: Vec<(usize, Vec<usize>)> = workers.iter().map(Worker::run).collect();
                all.push((mine[index as usize], run_with_tls_array(&entries, &mine)));
                all
            };
            let with_calls = run_all();
            for (t, (want, got)) in with_calls.iter().enumerate() {
                assert!(got.iter().all(|g| g == want), "thread {t}: a call read another slot");
            }
            assert_eq!(with_calls[3].0, 0, "the thread without a block reads a null block");
            assert_eq!(with_calls.iter().map(|w| w.0).collect::<HashSet<_>>().len(), 5);

            // Off: `commit` says so and changes nothing.
            if !direct_enabled() {
                // SAFETY: no thread runs the image's code now.
                unsafe { commit(base, info) };
                assert_eq!(image.text(), redirected);
                assert_eq!(title_code_as_loaded(text_va, &redirected), redirected);
            }
            // Another build, or no copy from before the redirect: an error, and nothing changed.
            // SAFETY: no thread runs the image's code now.
            let refused = unsafe { commit_plan(base, info, Some(other_build), false, false, &mut speed::Phases::start(), None) };
            assert!(format!("{:#}", refused.err().unwrap()).contains("1.0.2.1"));
            // SAFETY: as above.
            assert!(unsafe { commit_plan(base, info, None, false, false, &mut speed::Phases::start(), None) }.is_err());
            assert_eq!(image.text(), redirected);

            // Two hooks, placed after the redirect as ours are. One takes over the very
            // first load's call (as `call_site` does): its target is a copy of the thunk.
            // One rewrites two bytes elsewhere in a function (`xor eax, eax`, the other way).
            let first = &image.funcs[0];
            let first_reg = match_gs_load(&original, first.site).unwrap();
            let stub = base + STUB_RVA;
            let mut call = vec![0xE8];
            call.extend(((stub as i64 - (text_va + first.site + 5) as i64) as i32).to_le_bytes());
            let tail = image
                .funcs
                .iter()
                .position(|f| f.shape == Shape::IndexFirst && f.begin > first.begin)
                .unwrap();
            let tail_fn = &image.funcs[tail];
            assert_eq!(redirected[tail_fn.end - 3..tail_fn.end], [0x31, 0xC0, 0xC3]);
            // SAFETY: our own memory, and no thread runs it now.
            unsafe {
                poke(stub, &thunk_code(first_reg, index));
                poke(text_va + first.site, &call);
                poke(text_va + tail_fn.end - 3, &[0x33, 0xC0]);
            }
            let hooked = image.text();
            assert_eq!(run_all(), with_calls, "the two hooks change no result");

            // On.
            // SAFETY: no thread runs the image's code now.
            let done = unsafe { commit_plan(base, info, Some(snapshot), false, false, &mut speed::Phases::start(), None) }.unwrap();
            let c = done.plan_counts;
            let direct = image.text();
            assert_eq!(done.index, index);
            assert!(done.keep_index);
            assert_eq!(c.found, image.funcs.len());
            assert_eq!(c.foreign_sites, 1);
            let foreign = redirected.iter().zip(&hooked).filter(|(a, b)| a != b).count();
            assert!(foreign >= 2, "the call's target and the xor");
            assert_eq!(c.foreign_bytes, foreign);
            assert_eq!(c.elided, 0);
            assert_eq!(c.direct + c.kept_unproven + c.kept_beside_foreign + c.foreign_sites, c.found);
            assert_eq!(c.left(), c.found - c.direct);
            assert!(c.direct > 0 && c.kept_unproven > 0);
            assert_eq!(image.tls_index(), 0, "the image's _tls_index stays 0");
            assert_eq!(title_code_as_loaded(text_va, &direct), hooked, "the view takes the direct reads back out");
            let mut natives = 0;
            let mut kept_for_a_hook = 0;
            for (k, f) in image.funcs.iter().enumerate() {
                let (was, now) = (&hooked[f.begin..f.end], &direct[f.begin..f.end]);
                let site = f.site - f.begin..f.site - f.begin + LOAD_LEN;
                let native = now[site.clone()] == original[f.site..f.site + LOAD_LEN];
                natives += usize::from(native);
                if k == 0 || k == tail {
                    assert_eq!(was, now, "function {k}: another hook wrote into it, it is left whole");
                    kept_for_a_hook += 1;
                    continue;
                }
                match f.shape {
                    Shape::IndexEscapes => assert_eq!(was, now, "function {k}: the zero-index plan, byte for byte"),
                    Shape::Copied => {
                        assert!(!native && was != now, "function {k}: the call stays, the scaled load loses its index");
                        assert_eq!(now[site.clone()], was[site]);
                    }
                    Shape::IndexFirst | Shape::ArrayFirst => {
                        assert_ne!(was, now, "function {k}: nothing was done");
                    }
                }
            }
            assert_eq!(natives, c.direct);
            assert_eq!(c.units_kept_foreign, kept_for_a_hook);
            assert_eq!(c.units_rewritten + c.units_kept_foreign + image.funcs.iter().filter(|f| f.shape == Shape::IndexEscapes).count(), image.funcs.len());
            // The gaps between the functions, and the other code section, are untouched.
            for pair in image.funcs.windows(2) {
                assert_eq!(direct[pair[0].end..pair[1].begin], original[pair[0].end..pair[1].begin]);
            }

            assert_eq!(run_all(), with_calls, "a direct read returned something else than the call");

            // The one TLS callback for elided guards: only a callback of the image, only when set.
            assert_eq!(image.flag(), 0);
            // SAFETY: the callback is our own and stores its reason.
            unsafe { main_thread_attach(base as *mut c_void, base, info) };
            assert_eq!(image.flag(), 0, "nothing was elided: no callback");
            DYN_TLS_INIT_TARGET_RVA.store(TEXT2_RVA as u32 + 0x10, Ordering::Release);
            // SAFETY: as above.
            unsafe { main_thread_attach(base as *mut c_void, base, info) };
            assert_eq!(image.flag(), 0, "not a TLS callback of the image: not called");
            DYN_TLS_INIT_TARGET_RVA.store(TEXT2_RVA as u32, Ordering::Release);
            // SAFETY: as above.
            unsafe { main_thread_attach(base as *mut c_void, base, info) };
            assert_eq!(image.flag(), DLL_THREAD_ATTACH);
            DYN_TLS_INIT_TARGET_RVA.store(u32::MAX, Ordering::Release);

            for w in workers {
                drop(w.go);
                w.thread.join().unwrap();
            }
        }
        record_rewrites(Vec::new());
    }

    /// The hook-overlap check on its own: one foreign byte, anywhere in a function, and
    /// that function is the live one, whole; every other function is as without it.
    #[test]
    fn a_function_another_hook_wrote_into_keeps_its_calls_whole() {
        let index = 18u32;
        let (at, sec_rva, tls_idx_rva) = (0x7ff6_4000_0000usize, 0x1000usize, 0x40_0000usize);
        let thunks = at + 0x10_0000;
        let (code, funcs) = emit_funcs(sec_rva, tls_idx_rva);
        let pdata: Vec<(u32, u32)> =
            funcs.iter().map(|f| ((sec_rva + f.begin) as u32, (sec_rva + f.end) as u32)).collect();
        let inputs = [SectionInput { start_va: at, section_rva: sec_rva, bytes: &code }];
        let mut baseline = code.clone();
        assert_eq!(patch(&mut baseline, at, thunks, &[]).unwrap(), funcs.len());
        let plan = |live: &[u8]| {
            plan_direct(&inputs, &[live], thunks, tls_idx_rva, index, &[], &pdata, &HashSet::new(), &HashMap::new(), false, false)
                .unwrap()
        };

        let clean = plan(&baseline);
        let c = clean.counts;
        assert!(clean.keep_index);
        assert_eq!(c.found, funcs.len());
        assert_eq!((c.foreign_bytes, c.foreign_sites, c.units_kept_foreign, c.kept_beside_foreign, c.elided), (0, 0, 0, 0, 0));
        assert_eq!(c.direct + c.kept_unproven, c.found);
        assert!(c.direct > 0 && c.kept_unproven > 0);
        let escapes = funcs.iter().filter(|f| f.shape == Shape::IndexEscapes).count();
        assert!(escapes > 0);
        assert_eq!(c.units_rewritten, funcs.len() - escapes);
        // Every register is read directly in some function, and keeps its call in another.
        for reg in (0..16u8).filter(|&r| r != RSP) {
            let of_reg = |f: &&Func| match_gs_load(&code, f.site) == Some(reg);
            let native = |f: &&Func| clean.sections[0][f.site..f.site + LOAD_LEN] == code[f.site..f.site + LOAD_LEN];
            assert!(funcs.iter().filter(of_reg).any(|f| native(&f)), "register {reg} is never read directly");
            assert!(funcs.iter().filter(of_reg).any(|f| !native(&f)), "register {reg} never keeps its call");
        }

        for (k, f) in funcs.iter().enumerate().step_by(89) {
            for off in [f.begin, f.site + 2, f.end - 1] {
                let mut live = baseline.clone();
                live[off] ^= 0x01;
                let hooked = plan(&live);
                let fin = &hooked.sections[0];
                assert_eq!(fin[f.begin..f.end], live[f.begin..f.end], "function {k} was written into");
                assert_eq!(fin[..f.begin], clean.sections[0][..f.begin], "function {k}: another one changed");
                assert_eq!(fin[f.end..], clean.sections[0][f.end..], "function {k}: another one changed");
                assert_eq!(hooked.counts.foreign_bytes, 1);
                assert_eq!(hooked.counts.foreign_sites, usize::from(off == f.site + 2));
                let planned = baseline[f.begin..f.end] != clean.sections[0][f.begin..f.end];
                assert_eq!(hooked.counts.units_kept_foreign, usize::from(planned));
                assert_eq!(hooked.counts.units_rewritten, c.units_rewritten - usize::from(planned));
            }
        }
        // A byte in the padding between two functions is no function's: the plan stands.
        let pad = funcs.windows(2).find(|w| w[0].end < w[1].begin).unwrap()[0].end;
        let mut live = baseline.clone();
        live[pad] ^= 0x01;
        let padded = plan(&live);
        assert_eq!(padded.counts.units_rewritten, c.units_rewritten);
        assert_eq!(padded.sections[0][..pad], clean.sections[0][..pad]);
        assert_eq!(padded.sections[0][pad], live[pad]);
        assert_eq!(padded.sections[0][pad + 1..], clean.sections[0][pad + 1..]);
        // Live code of another size than the copy: refused.
        assert!(
            plan_direct(&inputs, &[&baseline[1..]], thunks, tls_idx_rva, index, &[], &pdata, &HashSet::new(), &HashMap::new(), false, false)
                .is_err()
        );
    }

    /// The AMD speed plan's sc-everything-13: the worker's plan (made on another thread from the
    /// copy and the inputs alone) is the serial plan byte for byte, so the code committed hashes
    /// the same; and it is taken only when every input it was made from is the commit's.
    #[test]
    fn the_worker_plan_is_the_serial_plan_byte_for_byte() {
        let index = 18u32;
        let (at, sec_rva, tls_idx_rva) = (0x7ff6_4000_0000usize, 0x1000usize, 0x40_0000usize);
        let thunks = at + 0x10_0000;
        let (code, funcs) = emit_funcs(sec_rva, tls_idx_rva);
        let pdata: Vec<(u32, u32)> =
            funcs.iter().map(|f| ((sec_rva + f.begin) as u32, (sec_rva + f.end) as u32)).collect();
        let prep = || Prep {
            index,
            tls_idx_rva,
            pdata_funcs: pdata.clone(),
            chained_pdata: HashSet::new(),
            iat_arity: HashMap::new(),
        };
        let inputs = [SectionInput { start_va: at, section_rva: sec_rva, bytes: &code }];
        let mut baseline = code.clone();
        patch(&mut baseline, at, thunks, &[]).unwrap();
        let serial =
            plan_units(&inputs, thunks, tls_idx_rva, index, &[], &pdata, &HashSet::new(), &HashMap::new(), false, false, false)
                .unwrap();
        assert_eq!(serial.micros, [0; 2], "untimed unless asked");

        let job = speed::Job {
            snapshot: Snapshot { base: at - sec_rva, build: true, sections: vec![(sec_rva, code.clone())] },
            prep: prep(),
            thunks,
            callback_rvas: Vec::new(),
            elide_on: false,
            legacy_47118ed: false,
        };
        let worked = std::thread::spawn(move || speed::work(job)).join().unwrap();
        assert_eq!(worked.snapshot.sections, vec![(sec_rva, code.clone())], "the copy comes back whole");
        let early = worked.early.expect("the worker planned");
        let units = &early.units;
        assert_eq!(units.found, serial.found);
        assert_eq!(units.baseline, serial.baseline);
        assert_eq!(units.planned.sections, serial.planned.sections);
        assert_eq!(units.planned.keep_idx_active, serial.planned.keep_idx_active);
        assert_eq!(units.planned.patched_thunks, serial.planned.patched_thunks);
        let fin = |u: &UnitPlan| take_units(&inputs, u, &[&baseline], &pdata).unwrap();
        let (a, b) = (fin(units), fin(&serial));
        assert_ne!(a.sections[0], baseline, "the plan changes something");
        assert_eq!(speed::plan_hash(&a.sections), speed::plan_hash(&b.sections));
        assert_eq!(a.sections, b.sections);
        assert_eq!(a.counts, b.counts);

        // Any input other than the commit's: the worker's plan is not taken.
        let other = |e: speed::Early| {
            let mut p = prep();
            p.pdata_funcs.pop();
            e.take_if_same(&p, thunks, &[], false, false).is_none()
        };
        let again = || {
            let job = speed::Job {
                snapshot: Snapshot { base: at - sec_rva, build: true, sections: vec![(sec_rva, code.clone())] },
                prep: prep(),
                thunks,
                callback_rvas: Vec::new(),
                elide_on: false,
                legacy_47118ed: false,
            };
            speed::work(job).early.unwrap()
        };
        assert!(other(again()));
        assert!(again().take_if_same(&prep(), thunks + 32, &[], false, false).is_none());
        assert!(again().take_if_same(&prep(), thunks, &[7], false, false).is_none());
        assert!(again().take_if_same(&prep(), thunks, &[], true, false).is_none());
        assert!(again().take_if_same(&prep(), thunks, &[], false, true).is_none());
        assert!(again().take_if_same(&prep(), thunks, &[], false, false).is_some());
    }

    /// Phase 2b. `f` loads the index and falls into `l0`, which loads the array and reads
    /// the block; `g` loads the index too and jumps to `l0`. LARP More Better's proof
    /// reads `f`'s load directly (its index is `f`'s own on the path it walks) and puts
    /// `g` on the zero-index plan (its index leaves the function), so through `g` the
    /// read lands in slot 0, another module's block. With the index-origin proof `f`
    /// keeps its call, and both ways in read the title's block.
    #[test]
    fn an_index_that_can_come_from_another_function_keeps_the_call() {
        let index = 11u32;
        let at = rwx(0x3000);
        let (sec_rva, thunks, tls_idx_rva) = (0x1000usize, at + 0x1000, 0x3000usize);
        let mut code = Vec::new();
        push(&mut code, 1);
        emit_mov_r32_rip(&mut code, sec_rva, 0, tls_idx_rva);
        let l0 = code.len();
        emit_gs_load(&mut code, 1);
        emit_scaled_load(&mut code, 2, 1, 0);
        pop(&mut code, 10);
        emit_store(&mut code, 10, 2);
        code.extend([0x31, 0xC0, 0xC3]);
        let f_end = code.len();
        while code.len() % 16 != 0 {
            code.push(0xCC);
        }
        let g = code.len();
        push(&mut code, 1);
        emit_mov_r32_rip(&mut code, sec_rva, 0, tls_idx_rva);
        code.push(0xE9);
        code.extend((l0 as i32 - (code.len() as i32 + 4)).to_le_bytes());
        let pdata = vec![(sec_rva as u32, (sec_rva + f_end) as u32), ((sec_rva + g) as u32, (sec_rva + code.len()) as u32)];
        let inputs = [SectionInput { start_va: at, section_rva: sec_rva, bytes: &code }];
        let plan = |strict| {
            plan_sections(&inputs, thunks, tls_idx_rva, index, &[], &pdata, &HashSet::new(), &HashMap::new(), false, true, false, IndexMode::Pinned, strict)
                .unwrap()
        };
        // SAFETY: our own fresh memory: the thunks as the parent writes them, and a `_tls_index` of 0.
        unsafe {
            for reg in 0..16u8 {
                poke(thunks + usize::from(reg) * THUNK_SIZE, &thunk_code(reg, index));
            }
            poke(at + 0x2000, &0u32.to_le_bytes());
        }
        let slots = tls_slots(0x5150_0000, index, true);
        let want = slots[index as usize];
        let run = |bytes: &[u8]| {
            // SAFETY: our own memory, and nothing runs it now.
            unsafe { poke(at, bytes) };
            run_with_tls_array(&[at, at + g], &slots)
        };
        let mut baseline = code.clone();
        assert_eq!(patch(&mut baseline, at, thunks, &[]).unwrap(), 1);
        assert_eq!(run(&baseline), [want, want]);

        let strict = plan(true);
        assert!(strict.keep_idx_active);
        assert_eq!(strict.sections[0], baseline, "nothing is proven here: the parent's code, byte for byte");
        assert_eq!(run(&strict.sections[0]), [want, want]);

        let theirs = plan(false);
        assert!(theirs.keep_idx_active);
        assert_eq!(theirs.sections[0][l0..l0 + LOAD_LEN], code[l0..l0 + LOAD_LEN], "More Better's proof reads it directly");
        assert_eq!(run(&theirs.sections[0]), [want, slots[0]], "and through `g` that is slot 0");
    }

    #[test]
    fn unit_bounds_names_the_function_or_the_gap() {
        let pdata = [(0x1010u32, 0x1020u32), (0x1040, 0x1050)];
        assert_eq!(unit_bounds(0x1000, 0x100, &pdata, 0x00), Some(0x00..0x10));
        assert_eq!(unit_bounds(0x1000, 0x100, &pdata, 0x10), Some(0x10..0x20));
        assert_eq!(unit_bounds(0x1000, 0x100, &pdata, 0x1f), Some(0x10..0x20));
        assert_eq!(unit_bounds(0x1000, 0x100, &pdata, 0x20), Some(0x20..0x40));
        assert_eq!(unit_bounds(0x1000, 0x100, &pdata, 0x4f), Some(0x40..0x50));
        assert_eq!(unit_bounds(0x1000, 0x100, &pdata, 0xff), Some(0x50..0x100));
        assert_eq!(unit_bounds(0x1000, 0x100, &[], 0x80), Some(0..0x100));
        // A function that runs past the section is no unit.
        assert_eq!(unit_bounds(0x1000, 0x100, &[(0x10f0, 0x1200)], 0xf8), None);
    }

    #[test]
    fn possible_branch_targets_reads_every_offset() {
        let bytes = [0x90, 0xEB, 0x02, 0xE9, 0x10, 0x00, 0x00, 0x00, 0x0F, 0x84, 0xF0, 0xFF, 0xFF, 0xFF, 0x74];
        let mut got = Vec::new();
        possible_branch_targets(&bytes, 0x1000, |t| got.push(t));
        assert!(got.contains(&0x1005), "jmp short at +1");
        assert!(got.contains(&0x1018), "jmp near at +3");
        assert!(got.contains(&0x0FFE), "je near at +8");
        // The 0x74 at the end has no displacement: nothing, and no panic.
        assert!(got.iter().all(|&t| t != 0x1010));
    }

    /// With `strict`, a function whose decode stops gives its possible branches: here one
    /// into the middle of a function that would otherwise be read directly.
    #[test]
    fn a_branch_out_of_code_that_does_not_decode_counts() {
        let (sec_rva, tls_idx_rva) = (0x1000usize, 0x9000usize);
        let mut code = Vec::new();
        // f: mov eax, [_tls_index]; l0: mov rcx, gs:[0x58]; mov rdx, [rcx + rax*8]; xor eax, eax; ret
        emit_mov_r32_rip(&mut code, sec_rva, 0, tls_idx_rva);
        let l0 = code.len();
        emit_gs_load(&mut code, 1);
        emit_scaled_load(&mut code, 2, 1, 0);
        code.extend([0x31, 0xC0, 0xC3]);
        let f_end = code.len();
        while code.len() % 16 != 0 {
            code.push(0xCC);
        }
        // g: an instruction that does not decode in 64-bit code, then `jmp l0`.
        let g = code.len();
        code.push(0x06);
        code.push(0xE9);
        code.extend((l0 as i32 - (code.len() as i32 + 4)).to_le_bytes());
        let pdata = vec![(sec_rva as u32, (sec_rva + f_end) as u32), ((sec_rva + g) as u32, (sec_rva + code.len()) as u32)];
        let run = |strict| {
            analyze_keep_index(&code, sec_rva, tls_idx_rva, &[], &pdata, &HashSet::new(), &HashMap::new(), false, strict).unwrap()
        };
        assert_eq!(run(false).extra_skips, [l0], "More Better's analysis does not see the jump");
        let strict = run(true);
        assert!(strict.extra_skips.is_empty(), "the load is reachable from outside with the index of another");
        assert_eq!(strict.zero_idx.len(), 1);
        assert!(strict.pin_idx.is_empty());
    }

    #[test]
    fn the_baseline_planned_on_is_the_parents_redirect() {
        let mut code: Vec<u8> = (0..4096u32).map(|i| (i * 31 % 253) as u8).collect();
        let mut at = 16;
        for reg in 0..16u8 {
            let mut load = Vec::new();
            emit_gs_load(&mut load, reg);
            code[at..at + LOAD_LEN].copy_from_slice(&load);
            // A near miss beside each: another displacement, and a 32-bit load.
            code[at + 32..at + 32 + LOAD_LEN].copy_from_slice(&load);
            code[at + 32 + 5] = 0x60;
            code[at + 64..at + 64 + LOAD_LEN].copy_from_slice(&load);
            code[at + 64 + 1] &= !0x08;
            at += 128;
        }
        let (va, thunks) = (0x7ff6_3000_0000usize, 0x7ff6_3100_0000usize);
        let (mut ours, mut parents) = (code.clone(), code.clone());
        let n = patch(&mut ours, va, thunks, &[]).unwrap();
        assert_eq!(n, 15, "every register but rsp");
        assert_eq!(super::super::patch(&mut parents, va, thunks).unwrap(), n);
        assert_eq!(ours, parents);
    }

    #[test]
    fn the_thunks_looked_for_are_the_parents() {
        let index = 23u32;
        let at = rwx(0x3000);
        // SAFETY: our own fresh page; the parent makes it read-and-execute.
        let table = super::super::thunks((at + 0x1000) as *mut u8, index).unwrap();
        for reg in 0..16u8 {
            let want = thunk_code(reg, index);
            // SAFETY: inside the page of thunks.
            assert_eq!(unsafe { peek(table + usize::from(reg) * THUNK_SIZE, want.len()) }, want, "register {reg}");
        }
        // Found from the second load when another hook owns the first, and not found
        // when no load calls into a table of thunks for this index.
        let mut code = vec![0x90u8; 64];
        let mut load = Vec::new();
        emit_gs_load(&mut load, 9);
        code[4..4 + LOAD_LEN].copy_from_slice(&load);
        code[30..30 + LOAD_LEN].copy_from_slice(&load);
        let inputs = [SectionInput { start_va: at, section_rva: 0x1000, bytes: &code }];
        let mut live = code.clone();
        patch(&mut live, at, table, &[]).unwrap();
        assert_eq!(find_thunks(&inputs, &[live.as_slice()], index, read_own).unwrap(), table);
        live[5] ^= 0x40;
        assert_eq!(find_thunks(&inputs, &[live.as_slice()], index, read_own).unwrap(), table);
        assert!(find_thunks(&inputs, &[live.as_slice()], index + 1, read_own).is_err());
        assert!(find_thunks(&inputs, &[code.as_slice()], index, read_own).is_err());
    }
}
