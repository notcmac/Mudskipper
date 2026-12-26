//! Which of the host's processors the title runs on.
//!
//! The console is uniform: eight cores of one kind with two hardware
//! threads each, seven of them the title's, which are the fourteen
//! processors its masks count. The title places its threads by those
//! numbers with `SetThreadGroupAffinity`, its only placement call (the five
//! recording threads share 8 to 12). On the console that only keeps groups
//! of threads apart; it says nothing about which of a host's cores are the
//! better ones, and a host has kinds: cores with a larger shared cache, or
//! cores of a faster class.
//!
//! `CMAC_CORES` says what is done:
//! - `fast`, the default: the threads that run the title are bound to the
//!   host's better cores ([`better`]), with the layer's threads that do a
//!   frame's work beside them, and the title's masks are not passed on: the
//!   host's scheduler spreads those threads over those cores. Every other
//!   thread runs on all the processors the process was started with, so
//!   that compiles and writes do not take processors from the title's
//!   threads while the others idle: the layer's pipeline workers, its
//!   writers and watchers, the emulated console units (storage, XMA), and
//!   the host libraries' threads (the host D3D12's, the card driver's, the
//!   host's thread pool). The process itself is not bound: a thread's mask
//!   must lie inside its process's. A new thread starts with its process's
//!   mask, not its creator's (on Windows; Wine's server does the same), so
//!   each thread is bound by itself, before it runs anything of its own:
//!   - the title's main thread first thing (`spawn_main`'s start, [`title_thread`]);
//!   - every thread a title image creates: the title's `CreateThread` is
//!     this module's, which creates it suspended and binds it ([`CreateThread`]);
//!   - the layer's threads that run title code (the task queues' workers,
//!     delayed deliveries and completions, input callbacks, suspend
//!     routines) as each starts ([`title_thread`]);
//!   - the layer's frame threads as each starts (`cmac_gpu::on_frame_thread`).
//!
//!   A mask a title image gives a thread with `SetThreadAffinityMask` (the
//!   video library's, for its own threads: one console processor) is not
//!   passed on either ([`SetThreadAffinityMask`]): it would take the thread
//!   off those cores, or put it on one processor of them.
//!
//!   A thread the card driver starts from the host's own side under Proton
//!   is not a Windows thread: it takes its creator's mask (Linux), which is
//!   all of the process's processors unless a bound thread created it. A host
//!   whose cores are all alike to the process binds nothing.
//! - `ccd0` (from MiniXS, Androtim/MiniXS, GPL-3.0-or-later, c057e8c,
//!   v2.1.3-rc.1, its issue #607; 2026-12-11): as `fast`,
//!   but where the largest third-level caches are alike over several core
//!   complexes (a Ryzen with two complexes and no stacked cache), one of them
//!   is taken whatever its size ([`one_cache_mask`]): the one with the most
//!   of the process's processors, the lowest-numbered at a tie. `fast` takes
//!   one only where it has the console's fourteen processors (upstream's
//!   [`largest_cache_mask`]), so a twelve-core part (two complexes of six
//!   cores) stays on all of them there; `ccd0` is the opt-in for it. Read as
//!   `fast` reads its caches, whatever `CMAC_CACHE_CORES` says (the word asks
//!   for one cache).
//! - `title`: the process is not bound, and a mask of console processors is
//!   translated: each console processor is one host core, taken in the
//!   host's order, and the thread may run on every hardware thread of the
//!   cores its mask names. (The call as it was put the five recording
//!   threads on two cores and a half on Windows, which numbers a core's two
//!   hardware threads next to each other: the other hardware thread of a
//!   recording thread's core busy for 76 to 84% of its running time, kernel
//!   traces.) A host that cannot give each console processor
//!   a core of its own gets no placement.
//! - `free`: nothing is bound and no mask is passed on.
//!
//! `CMAC_CACHE_CORES=0` (2026-12-06, the twin of Mudskipper's
//! `MUD_CACHE_CORES`): in `fast`, the better cores are every core of the
//! fastest class, the largest cache not looked at ([`cache_cores`]).
//!
//! `CMAC_CORES_BG=1` (off unless set; on in MiniXS, which this is from:
//! c057e8c, v2.1.3-rc.1, its issue #607; 2026-12-11): in `fast` or `ccd0`,
//! where the title's threads are bound and at least
//! [`MIN_BACKGROUND_THREADS`] of the process's processors are left over (an
//! Intel processor's E-cores, a Ryzen's second complex), the layer's heavy
//! background workers are bound to those ([`background_thread`]): the
//! pipeline workers kept for play once the bulk is made, the pipeline blob
//! writer, and the DirectStorage workers. Every other thread is as above.
//! Off by default here as a change of where threads run (the parity rule): the
//! DirectStorage workers stream the world, and on slow cores they may stream
//! it later. With `CMAC_TITLE_SLOW_CORES=2` on an Intel hybrid the title's
//! job workers share those cores with them.
//!
//! `CMAC_TITLE_SLOW_CORES=2` (off unless set; from Mudskipper's
//! `MUD_TITLE_SLOW_CORES=2`, plan-hardware-unlocks step 4.8), whatever
//! `CMAC_CORES` says: on a processor with two kinds of cores (Intel's
//! hybrid ones), a thread the title places on fewer than all fourteen
//! console processors (its job workers, the threads of 8 to 12, audio) runs
//! on the slow cores instead, the console's processor `k` standing as the
//! `k`-th slow processor ([`slow_mask`]); its main, render and submission
//! threads (placed on all fourteen) stay where the mode puts them. A slow
//! core of such a processor is about as fast as a console core; in
//! Mudskipper on an i9-14900KF this took 15 to 22-33 frames a second.
//! Nothing changes on an AMD processor or where all cores are of one kind,
//! unless `CMAC_AMD_HYBRID_CORES=1` (off unless set) and the AMD processor
//! has two kinds of cores (the Zen 4c/5c cores of Ryzen 7040/8040 and Ryzen
//! AI 300 laptop parts): then as on Intel's ([`slow_cores_allowed`]).
//!
//! `CMAC_AUDIO_CORES` (from vodka's `LARP_AUDIO_CORES`, 2026-12-22) says
//! where the layer's audio thread (the XMA decoder) runs, where the mode binds
//! the title's threads: `fast`, the default as in vodka, with the title's
//! threads; `primary` there too, but on one hardware thread of each core, and
//! the title's own time-critical threads (its mixer) with it; `all`, as above,
//! on all of the process's processors, which is what this engine did before.
//! Where the mode binds nothing (a host whose cores are all alike to the
//! process, or one that does not tell them apart: it would not describe them,
//! or has several processor groups) `fast` and `primary` bind nothing either
//! and ask the host nothing, the same as `all`, call for call
//! ([`audio_mask`]).
//!
//! `CMAC_PRIORITY_BOOST=title` (from vodka v0.9.0, 2026-12-22): a title that
//! turns Windows' wake boosts off for the process turns them off for its own
//! threads only ([`SetProcessPriorityBoost`]).
#![allow(non_snake_case)]
// Title code calls this through its import table, passing pointers the real
// API would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, OwnedHandle};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

use crate::modules::files::host;
use crate::{HleModule, hle_export};

// The title's threads by their part of a frame (LARP More Better v0.8.1; 2026-12-22).
mod roles;

/// `GROUP_AFFINITY`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GroupAffinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

/// Processors the console gives a title, numbered from 0.
const CONSOLE_PROCESSORS: usize = 14;

/// Why the host has no core for each console processor.
#[derive(Clone, Copy)]
enum NoCores {
    /// The host would not describe its cores.
    NotTold,
    /// Its processors are in more than one group: a thread's mask names
    /// processors of one group only.
    Groups,
    /// It has this many cores of its fastest kind, fewer than the console
    /// has processors.
    Few(usize),
}

/// The host's cores of its fastest kind in the host's order, as the mask of
/// each core's processors: the first [`CONSOLE_PROCESSORS`] of them, one
/// for each console processor.
fn cores() -> &'static Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    static CORES: OnceLock<Result<[u64; CONSOLE_PROCESSORS], NoCores>> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = host_cores();
        match &cores {
            Ok(cores) => tracing::info!(
                "thread placement: a console processor is a host core; console processors 0 to {} are the host's \
                 processors {}",
                CONSOLE_PROCESSORS - 1,
                cores.iter().map(|&core| listed(core)).collect::<Vec<_>>().join(", ")
            ),
            Err(why) => tracing::info!(
                "thread placement: the host has no core for each of the console's {CONSOLE_PROCESSORS} processors \
                 ({}); the title's placement of its threads is not passed on",
                match why {
                    NoCores::NotTold => "it would not describe its cores".to_owned(),
                    NoCores::Groups => "its processors are in more than one group".to_owned(),
                    NoCores::Few(cores) => format!("it has {cores} cores of its fastest kind"),
                }
            ),
        }
        cores
    })
}

/// `RelationProcessorCore`.
const CORE: u32 = 0;
/// `RelationCache`.
const CACHE: u32 = 2;

/// The host's description of itself by `relation`
/// (`GetLogicalProcessorInformationEx`): of each entry, its bytes.
fn described(relation: u32) -> Option<Vec<Vec<u8>>> {
    let describe = host!("kernel32.dll", "GetLogicalProcessorInformationEx": extern "system" fn(u32, *mut u8, *mut u32) -> i32);
    let mut len = 0u32;
    describe(relation, std::ptr::null_mut(), &mut len);
    // (In 8-byte words: the entries hold 8-byte masks.)
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    if len == 0 || describe(relation, words.as_mut_ptr().cast(), &mut len) == 0 {
        return None;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take(len as usize).collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = word(&bytes, at + 4, 4) as usize;
        if size < 8 || at + size > bytes.len() {
            return None;
        }
        if word(&bytes, at, 4) as u32 == relation {
            entries.push(bytes[at..at + size].to_vec());
        }
        at += size;
    }
    Some(entries)
}

/// The `n` bytes of `bytes` at `at` as a number.
fn word(bytes: &[u8], at: usize, n: usize) -> u64 {
    bytes[at..at + n].iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b))
}

/// The host's cores: of each, its efficiency class and its processors.
fn classed_cores() -> Result<Vec<(u8, u64)>, NoCores> {
    classed_of(described(CORE))
}

/// [`classed_cores`] of the host's entries of its cores ([`described`];
/// `None`: it would not describe them). Split out for the test of what is
/// not told apart, 2026-12-22.
fn classed_of(entries: Option<Vec<Vec<u8>>>) -> Result<Vec<(u8, u64)>, NoCores> {
    /// A `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` of a core with one group:
    /// relationship and size, flags, efficiency class, 20 reserved bytes,
    /// the group count at 30, the group's mask at 32 and its number at 40.
    const ENTRY: usize = 48;
    let mut found = Vec::new();
    for entry in entries.ok_or(NoCores::NotTold)? {
        if entry.len() < ENTRY {
            return Err(NoCores::NotTold);
        }
        if word(&entry, 30, 2) != 1 || word(&entry, 40, 2) != 0 {
            return Err(NoCores::Groups);
        }
        found.push((entry[9], word(&entry, 32, 8)));
    }
    Ok(found)
}

/// The processors under the largest L3 cache(s), restricted to the fastest core class.
///
/// On symmetric multi-CCD CPUs, equally sized L3 domains would otherwise be
/// unioned and disable `fast` placement. Pick the lowest-numbered domain only
/// when it can provide all console processors; otherwise preserve the union.
fn largest_cache_mask(caches: &[(u64, u64)], fast: u64) -> u64 {
    let largest = caches
        .iter()
        .filter(|(_, mask)| *mask & fast != 0)
        .map(|(size, _)| *size)
        .max();
    let Some(largest) = largest else {
        return 0;
    };
    let mut masks: Vec<u64> = caches
        .iter()
        .filter(|(size, mask)| *size == largest && *mask & fast != 0)
        .map(|(_, mask)| *mask & fast)
        .collect();
    masks.sort_unstable();
    masks.dedup();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() > 1
        && let Some(mask) = masks
            .iter()
            .copied()
            .find(|mask| mask.count_ones() >= CONSOLE_PROCESSORS as u32)
    {
        return mask;
    }
    masks.into_iter().fold(0, |all, mask| all | mask)
}

/// The host's better cores, as a mask of their processors: of its cores of
/// the fastest class, those under the largest third-level cache where cache
/// sizes differ, or one sufficiently large domain when equal-sized L3 caches
/// span multiple CCDs; otherwise all of that class. `None` where the host
/// does not describe its cores or has several processor groups.
///
/// With `CMAC_CORES=ccd0` ([`Mode::Ccd0`]), one of caches alike whatever its
/// size, chosen within `allowed`, the process's processors ([`ccd0_of`];
/// MiniXS c057e8c, 2026-12-11).
fn better(allowed: u64) -> Option<u64> {
    /// A cache's entry: its level at 8, its size at 12, its processors'
    /// mask at 40 and their group at 48.
    const ENTRY: usize = 56;
    let cores = classed_cores().ok()?;
    // (size, the processors under it) of each third-level cache.
    let caches: Vec<(u64, u64)> = described(CACHE)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.len() >= ENTRY && entry[8] == 3 && word(entry, 48, 2) == 0)
        .map(|entry| (word(entry, 12, 4), word(entry, 40, 8)))
        .collect();
    if mode() == Mode::Ccd0 {
        return ccd0_of(&cores, &caches, allowed);
    }
    better_of(&cores, &caches, cache_cores())
}

/// [`better`] with `CMAC_CORES=ccd0`: of `cores` of the fastest class, those
/// under one third-level cache of the largest size ([`one_cache_mask`]), else
/// all of that class. From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) c057e8c's
/// `plan_masks` (v2.1.3-rc.1, its issue #607), 2026-12-11.
fn ccd0_of(cores: &[(u8, u64)], caches: &[(u64, u64)], allowed: u64) -> Option<u64> {
    let fastest = cores.iter().map(|core| core.0).max()?;
    let fast = cores.iter().filter(|core| core.0 == fastest).fold(0, |all, core| all | core.1);
    let one = one_cache_mask(caches, fast, allowed);
    Some(if one & fast != 0 { one & fast } else { fast })
}

/// Of the third-level caches of the largest size over `fast` processors, the
/// processors (of `fast`) under one: the one with the most of `allowed`, the
/// lowest-numbered at a tie; 0 with none, or none over `allowed`. One cache
/// listed twice under different sizes counts at its larger. Upstream's
/// [`largest_cache_mask`] takes one of caches alike only where it has the
/// console's fourteen processors; this takes one whatever its size. From
/// MiniXS c057e8c's `plan_masks` (Androtim/MiniXS, GPL-3.0-or-later), 2026-12-11.
fn one_cache_mask(caches: &[(u64, u64)], fast: u64, allowed: u64) -> u64 {
    // (size, processors of `fast`) of each cache over them, each set of processors once, at
    // its largest size (MiniXS's `fast_caches`).
    let mut over: Vec<(u64, u64)> = Vec::new();
    for &(size, mask) in caches {
        let under = mask & fast;
        if under == 0 {
            continue;
        }
        match over.iter_mut().find(|(_, seen)| *seen == under) {
            Some(seen) => seen.0 = seen.0.max(size),
            None => over.push((size, under)),
        }
    }
    let Some(largest) = over.iter().map(|(size, _)| *size).max() else {
        return 0;
    };
    over.into_iter()
        .filter(|&(size, mask)| size == largest && mask & allowed != 0)
        .map(|(_, mask)| mask)
        .max_by(|&a, &b| {
            (a & allowed)
                .count_ones()
                .cmp(&(b & allowed).count_ones())
                .then_with(|| (b & allowed).trailing_zeros().cmp(&(a & allowed).trailing_zeros()))
        })
        .unwrap_or(0)
}

/// [`better`] of `cores` (each one's class and processors) and `caches`
/// (each third-level cache's size and processors): with `by_cache`, those of
/// the fastest class under the largest cache (upstream's
/// [`largest_cache_mask`] since the R5-3 merge, 2026-12-07: of caches alike,
/// one the console's size), else all of that class.
///
/// Split out of [`better`] on 2026-12-06 (the master plan's S3.4 and S5,
/// `CACHE_CORES`) so that [`cache_cores`] can be tested; with `by_cache`
/// it is what [`better`] did before.
fn better_of(cores: &[(u8, u64)], caches: &[(u64, u64)], by_cache: bool) -> Option<u64> {
    let fastest = cores.iter().map(|core| core.0).max()?;
    let fast = cores.iter().filter(|core| core.0 == fastest).fold(0, |all, core| all | core.1);
    if !by_cache {
        return Some(fast);
    }
    let under = largest_cache_mask(caches, fast);
    Some(if under & fast != 0 { under & fast } else { fast })
}

/// Whether the cores under the largest third-level cache count as the better
/// ones ([`better`]) where all cores are of one class (`CMAC_CACHE_CORES=0`:
/// not; on otherwise, as cmac always did).
///
/// Added 2026-12-06 as the twin of Mudskipper's `MUD_CACHE_CORES` (the master
/// plan's S3.4 and S5): the same name after the prefix, the same default (on)
/// and the same `0` to turn it off, so the A/B of the stacked-cache placement
/// on a Ryzen X3D part with two core complexes (7900X3D, 7950X3D, 9900X3D,
/// 9950X3D) can be run on both engines by one switch name. Nothing changes
/// unless it is set to `0`.
fn cache_cores() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_CACHE_CORES").is_none_or(|v| v != "0");
        if !on {
            tracing::info!("thread placement: CMAC_CACHE_CORES=0; the largest cache does not choose the better cores");
        }
        on
    })
}

/// What `CMAC_CORES` asks for (the module's text).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Fast,
    /// `ccd0`: as `Fast`, one complex of caches alike whatever its size (MiniXS c057e8c,
    /// 2026-12-11).
    Ccd0,
    Title,
    Free,
}

/// The mode, read when first asked ([`start`]).
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(std::env::var_os("CMAC_CORES").as_deref());
        if mode == Mode::Free {
            tracing::info!("thread placement: CMAC_CORES=free; nothing is bound");
        }
        mode
    })
}

/// `CMAC_CORES` (`fast`, `ccd0`, `title` or `free`), as [`cmac_core::switch::word`]
/// reads it: anything else is [`Mode::Fast`]. (`ccd0` from MiniXS c057e8c, 2026-12-11.)
fn parse_mode(value: Option<&std::ffi::OsStr>) -> Mode {
    match cmac_core::switch::word_in("CMAC_CORES", value, &["fast", "ccd0", "title", "free"]) {
        Some("ccd0") => Mode::Ccd0,
        Some("title") => Mode::Title,
        Some("free") => Mode::Free,
        _ => Mode::Fast,
    }
}

/// Reads the mode and, in [`Mode::Fast`] or [`Mode::Ccd0`], which processors
/// threads are bound to, and has the layer's frame threads bound as they
/// start, and with `CMAC_CORES_BG=1` its heavy background workers (MiniXS
/// c057e8c, 2026-12-11). Called once, before any title code runs.
pub fn start() {
    let plan = plan();
    // 2026-12-26: Windows' background compiler threads go beside these (`cmac_gpu`'s `aside`).
    cmac_gpu::set_frame_mask(plan.title.unwrap_or(0));
    // 2026-12-19: the frame threads' processors and physical cores, for the
    // pools sized by them (`cmac_gpu::set_frame_topology`; vodka 0.7.7's
    // `set_frame_threads` and `set_stream_topology`, GPL-3.0-or-later).
    if let Some((logical, physical, slower)) = frame_topology(plan.title) {
        cmac_gpu::set_frame_topology(logical, physical);
        // 2026-12-22 (vodka v0.9.0, 6c64949): pools bound to neither count both.
        cmac_gpu::set_background_logical(slower);
        tracing::info!(
            logical, physical, slower,
            "thread placement: frame threads' processors for the translator and recording pools, and the slower cores' beside them"
        );
    }
    if plan.title.is_some() {
        cmac_gpu::on_frame_thread(frame_thread);
        #[cfg(feature = "diagnostics")]
        cmac_gpu::on_report(report);
    }
    if plan.background.is_some() {
        cmac_gpu::on_background_thread(background_thread);
    }
}

/// The logical processors the frame threads may use (`title`, the bound
/// mask, else the process's own), the physical cores among them (0 where
/// the host does not describe its cores) and the logical processors of the
/// slower cores beside them ([`slower_beside`]); `None` where the process's
/// processors are not told (2026-12-19; the last 2026-12-22).
fn frame_topology(title: Option<u64>) -> Option<(usize, usize, usize)> {
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 || allowed == 0 {
        return None;
    }
    let frame = title.unwrap_or(allowed as u64) & allowed as u64;
    let frame = if frame == 0 { allowed as u64 } else { frame };
    let cores = classed_cores().unwrap_or_default();
    let slower = if title.is_some() { slower_beside(&cores, allowed as u64) } else { 0 };
    Some((frame.count_ones() as usize, physical_in(&cores, frame), slower))
}

/// The logical processors of `allowed` on slower cores than its fastest, where
/// there are at least four of either: 0 on a processor of one kind of core,
/// also where the title is bound to a part of it (a complex with more cache).
/// From vodka v0.9.0's `spare_cores` and `background_ecores_count`
/// (skuza-oss/vodka, GPL-3.0-or-later, efb4938), 2026-12-22.
fn slower_beside(cores: &[(u8, u64)], allowed: u64) -> usize {
    let fast = better_of(cores, &[], false).unwrap_or(allowed);
    let slow = allowed & !fast;
    if slow.count_ones() >= 4 && (allowed & fast).count_ones() >= 4 { slow.count_ones() as usize } else { 0 }
}

/// The cores of `cores` (class, processors) with a processor in `mask`.
fn physical_in(cores: &[(u8, u64)], mask: u64) -> usize {
    cores.iter().filter(|(_, siblings)| siblings & mask != 0).count()
}

/// Where threads are bound (MiniXS c057e8c's `PlacementPlan`, 2026-12-11): the title's
/// and the layer's frame threads ([`bound_to`]) and the layer's heavy background workers
/// ([`background_bound_to`]); `None` binds nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Plan {
    title: Option<u64>,
    background: Option<u64>,
}

/// The plan, read when first asked ([`start`]): in [`Mode::Fast`] or
/// [`Mode::Ccd0`] the host's ([`chosen`]), otherwise nothing bound.
fn plan() -> Plan {
    static PLAN: OnceLock<Plan> = OnceLock::new();
    *PLAN.get_or_init(|| if matches!(mode(), Mode::Fast | Mode::Ccd0) { chosen() } else { Plan::default() })
}

/// The processors the title's threads and the layer's frame threads are
/// bound to (the module's text): in [`Mode::Fast`] (or [`Mode::Ccd0`]) the
/// host's better cores within the process's processors, where they are fewer
/// than those; otherwise none, and nothing is bound.
fn bound_to() -> Option<usize> {
    plan().title.map(|mask| mask as usize)
}

/// The processors the layer's heavy background workers are bound to
/// (`CMAC_CORES_BG=1`, the module's text), if any (MiniXS c057e8c, 2026-12-11).
fn background_bound_to() -> Option<usize> {
    plan().background.map(|mask| mask as usize)
}

/// The fewest processors left over from the title's that the heavy
/// background workers are bound to (MiniXS c057e8c's, 2026-12-11): fewer, and
/// they stay on all of the process's processors.
const MIN_BACKGROUND_THREADS: u32 = 4;

/// `CMAC_CORES_BG` (off unless `1`/`on`/`true`/`yes`; on in MiniXS, off here
/// as a change of where threads run, the parity rule), read once. From MiniXS
/// (Androtim/MiniXS, GPL-3.0-or-later) c057e8c, v2.1.3-rc.1, its issue #607;
/// 2026-12-11.
pub(crate) fn cores_bg() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on("CMAC_CORES_BG"))
}

/// The processors the heavy background workers are bound to: those of
/// `allowed` (the process's) not in `title` (the title's), where there are at
/// least [`MIN_BACKGROUND_THREADS`] and `on` (`CMAC_CORES_BG`). From MiniXS
/// c057e8c's `plan_masks`, 2026-12-11.
fn background_of(allowed: u64, title: u64, on: bool) -> Option<u64> {
    let spare = allowed & !title;
    (on && title != 0 && spare.count_ones() >= MIN_BACKGROUND_THREADS).then_some(spare)
}

/// The processors the title's threads are bound to: the host's `better`
/// cores ([`better`]; `None`: it does not tell its cores apart) inside
/// `allowed`, what the process was started with, where they are fewer than
/// those. `None`, and nothing is bound: not told apart, none of them the
/// process's, or all of the process's (its cores all alike to it). Split out
/// of [`chosen`] for the audio thread's test, 2026-12-22.
fn title_of(better: Option<u64>, allowed: u64) -> Option<u64> {
    let wanted = better? & allowed;
    (wanted != 0 && wanted != allowed).then_some(wanted)
}

fn chosen() -> Plan {
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 {
        tracing::warn!("thread placement: the host would not say the process's processors; nothing is bound");
        return Plan::default();
    }
    let Some(better) = better(allowed as u64) else {
        tracing::info!("thread placement: the host does not describe its cores in one group; nothing is bound");
        return Plan::default();
    };
    let Some(wanted) = title_of(Some(better), allowed as u64) else {
        tracing::info!(
            processors = listed(allowed as u64),
            "thread placement: the host's cores are all alike to the process; nothing is bound"
        );
        return Plan::default();
    };
    // `CMAC_CORES_BG=1` (MiniXS c057e8c, 2026-12-11): the heavy background workers on what
    // is left over.
    let background = background_of(allowed as u64, wanted, cores_bg());
    match background {
        Some(spare) => tracing::info!(
            bound = listed(wanted),
            background = listed(spare),
            free = listed(allowed as u64),
            "thread placement: the title's threads and the layer's frame threads are bound to the host's better cores \
             as each starts; the layer's heavy background workers (pipeline compiles in play, the blob writer, \
             DirectStorage) to the cores left over (CMAC_CORES_BG); every other thread runs on all of the process's \
             processors"
        ),
        None => tracing::info!(
            bound = listed(wanted),
            free = listed(allowed as u64),
            "thread placement: the title's threads and the layer's frame threads are bound to the host's better cores \
             as each starts; every other thread (pipeline compiles, the layer's writers, storage and XMA, the host \
             libraries' threads) runs on all of the process's processors"
        ),
    }
    if cores_bg() && background.is_none() {
        tracing::info!(
            "thread placement: CMAC_CORES_BG asked, but fewer than {MIN_BACKGROUND_THREADS} processors are left over \
             from the title's; the background workers run on all of the process's processors"
        );
    }
    Plan { title: Some(wanted), background }
}

/// Whose a bound thread is.
#[derive(Clone, Copy)]
enum Side {
    Title = 0,
    Layer = 1,
    /// A heavy background worker (`CMAC_CORES_BG`; MiniXS c057e8c, 2026-12-11).
    Background = 2,
}

/// Threads bound so far: the title's, the layer's frame threads, its heavy
/// background workers (MiniXS c057e8c, 2026-12-11); and binds the host
/// refused.
static BOUND_THREADS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Binds `thread` to [`bound_to`]'s processors, if any.
fn bind(thread: *mut c_void, side: Side) {
    bind_mask(thread, bound_to(), side);
}

/// Binds `thread` to `mask`'s processors, if any (split out of [`bind`] for
/// the background workers' mask, MiniXS c057e8c, 2026-12-11).
fn bind_mask(thread: *mut c_void, mask: Option<usize>, side: Side) {
    bind_mask_by(thread, mask, side, |thread, mask| {
        host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize)(thread, mask)
    });
}

/// [`bind_mask`] over the host's call (`set`: `SetThreadAffinityMask`), which
/// is not made without a mask (split out for the test of that, 2026-12-22).
fn bind_mask_by(thread: *mut c_void, mask: Option<usize>, side: Side, set: impl FnOnce(*mut c_void, usize) -> usize) {
    let Some(mask) = mask else { return };
    if set(thread, mask) == 0 {
        if BOUND_THREADS[3].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "thread placement: the host refused to bind a thread; it runs on all of the process's processors"
            );
        }
        return;
    }
    BOUND_THREADS[side as usize].fetch_add(1, Relaxed);
}

/// Binds the calling thread, one of the layer's heavy background workers (a
/// pipeline worker kept for play, the blob writer, a DirectStorage worker), to
/// the processors left over from the title's, with `CMAC_CORES_BG=1` (the
/// module's text); nothing otherwise. From MiniXS (Androtim/MiniXS,
/// GPL-3.0-or-later) c057e8c, v2.1.3-rc.1, its issue #607; 2026-12-11.
pub fn background_thread() {
    // (Off: no plan is read, so a worker started in a test asks the host nothing.)
    if !cores_bg() {
        return;
    }
    bind_mask(current_thread(), background_bound_to(), Side::Background);
}

fn current_thread() -> *mut c_void {
    host!("kernel32.dll", "GetCurrentThread": extern "system" fn() -> *mut c_void)()
}

/// Binds the calling thread, one that runs title code, where the title's
/// threads run (the module's text), and sets the console's floating-point
/// mode ([`console_float_mode`]). Called first by such a thread.
pub fn title_thread() {
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, GIMZZY v3.0.0:
    // denormals flushed on the threads that run title code (2026-12-10).
    console_float_mode();
    bind(current_thread(), Side::Title);
}

/// [`title_thread`] for the title's main thread, called before its DLLs attach
/// and its TLS callbacks run. The layer's own threads that run title callbacks
/// go through [`title_thread`] alone and keep their wake boosts (vodka v0.9.0
/// 3ae4688, 2026-12-22).
pub fn title_main_thread() {
    title_thread();
    if priority_boost() == PriorityBoost::Title {
        track_title_thread(current_thread());
    }
}

/// Where the layer's audio thread runs (`CMAC_AUDIO_CORES`, the module's
/// text). From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0
/// `crates/larp-hle/src/modules/placement.rs`, 2026-12-22. `fast` unless set,
/// as vodka ships it (`all` until the review of 2026-12-22); `all` is what
/// this engine did before, and asks the host nothing. Narrower than vodka's,
/// which binds its Opus and convolution workers too: here the XMA decoder
/// alone (the `cmac-apu` and `cmac-dsp` threads stay on every processor).
#[derive(Clone, Copy, Debug, PartialEq)]
enum AudioCores {
    Fast,
    Primary,
    All,
}

impl AudioCores {
    /// Unset, empty or any other word (with a warning): `fast`, as vodka's.
    fn parse(value: Option<&std::ffi::OsStr>) -> Self {
        match cmac_core::switch::word_in("CMAC_AUDIO_CORES", value, &["fast", "primary", "all"]) {
            Some("primary") => Self::Primary,
            Some("all") => Self::All,
            _ => Self::Fast,
        }
    }

    fn get() -> Self {
        static POLICY: OnceLock<AudioCores> = OnceLock::new();
        *POLICY.get_or_init(|| {
            let cores = Self::parse(std::env::var_os("CMAC_AUDIO_CORES").as_deref());
            tracing::info!(
                ?cores,
                "thread placement: the audio decoder's processors (CMAC_AUDIO_CORES=fast|primary|all; fast unless set, \
                 all: never bound)"
            );
            cores
        })
    }

    /// The processors, of `bound` (the title's) over `cores`; `None`: not bound.
    fn mask(self, cores: &[(u8, u64)], bound: Option<usize>) -> Option<usize> {
        let bound = bound?;
        match self {
            Self::All => None,
            Self::Fast => Some(bound),
            Self::Primary => Some(first_threads(cores, bound as u64) as usize).filter(|&m| m != 0).or(Some(bound)),
        }
    }
}

/// Of each of `cores` (class, processors) with a processor in `mask`, the
/// first such processor.
fn first_threads(cores: &[(u8, u64)], mask: u64) -> u64 {
    cores.iter().fold(0, |all, &(_, siblings)| {
        let here = siblings & mask;
        all | (here & here.wrapping_neg())
    })
}

/// The processors an audio thread is bound to by `policy`
/// ([`AudioCores::mask`]) of `bound`, the title's ([`bound_to`]), over
/// `cores`, the host's ([`classed_cores`]); `None`: it is not bound, and the
/// host is asked nothing for it. Each of the two is asked only where it is
/// needed: with `all` neither, and where the title's threads are not bound
/// (the host's cores all alike to the process, or not told apart) the host's
/// cores are not asked for. So `fast`, the default, is `all` there, call for
/// call (2026-12-22).
fn audio_mask(
    policy: AudioCores,
    bound: impl FnOnce() -> Option<usize>,
    cores: impl FnOnce() -> Vec<(u8, u64)>,
) -> Option<usize> {
    if policy == AudioCores::All {
        return None;
    }
    let bound = bound()?;
    let cores = if policy == AudioCores::Primary { cores() } else { Vec::new() };
    policy.mask(&cores, Some(bound))
}

/// [`audio_mask`] of this run, read once, with its line for the log.
fn audio_bound() -> Option<usize> {
    static MASK: OnceLock<Option<usize>> = OnceLock::new();
    *MASK.get_or_init(|| {
        let policy = AudioCores::get();
        let mask = audio_mask(policy, bound_to, || classed_cores().unwrap_or_default());
        match mask {
            Some(mask) => tracing::info!(
                bound = listed(mask as u64),
                "thread placement: the audio decoder is bound with the title's threads (CMAC_AUDIO_CORES=all leaves it \
                 on all of the process's processors)"
            ),
            None if policy != AudioCores::All => tracing::info!(
                "thread placement: the audio decoder is not bound, as the title's threads are not (CMAC_AUDIO_CORES)"
            ),
            None => {}
        }
        mask
    })
}

fn bind_audio(thread: *mut c_void) {
    bind_mask(thread, audio_bound(), Side::Layer);
}

/// Called by the layer's audio thread as it starts.
pub(crate) fn audio_worker() {
    // (Not bound: nothing is asked of the host, not the thread's handle either.)
    if audio_bound().is_some() {
        bind_audio(current_thread());
    }
}

/// MXCSR's flush-to-zero (results) and denormals-are-zero (inputs) bits.
#[cfg(target_arch = "x86_64")]
const FTZ_DAZ: u32 = 0x8000 | 0x0040;

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, GIMZZY v3.0.0
/// (2026-12-10): whether title threads and the audio threads get
/// [`FTZ_DAZ`] (`CMAC_DENORMALS`, on unless `keep`). Arithmetic on denormal
/// floats (the quiet tails of reverbs, filters and fades in the title's
/// mixer) is many times slower on x86, and a mixer block full of them
/// misses its deadline, which is heard as crackle. Read once.
fn flush_denormals() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let keep = std::env::var("CMAC_DENORMALS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("keep"));
        tracing::info!(
            flush = !keep,
            "title and audio threads: denormal floats flushed to zero (CMAC_DENORMALS=keep turns it off)"
        );
        !keep
    })
}

/// Sets FTZ and DAZ in the calling thread's MXCSR, unless
/// `CMAC_DENORMALS=keep` (vodka b766927, GIMZZY v3.0.0, 2026-12-10).
pub(crate) fn console_float_mode() {
    if !flush_denormals() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let mut csr = 0u32;
        // SAFETY: reads and writes this thread's SSE control word; only the
        // two denormal bits change.
        unsafe {
            std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack));
            csr |= FTZ_DAZ;
            std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const csr, options(nostack));
        }
    }
}

/// A title thread's start routine and its parameter, for [`title_start`]
/// (vodka b766927, GIMZZY v3.0.0, 2026-12-10).
struct Start {
    start: extern "system" fn(*mut c_void) -> u32,
    parameter: *mut c_void,
}

/// Where a title image's new thread starts: the console's floating-point
/// mode first, then the title's own start routine (vodka b766927, GIMZZY
/// v3.0.0, 2026-12-10).
extern "system" fn title_start(start: *mut c_void) -> u32 {
    // SAFETY: made by `CreateThread` below with `Box::into_raw`, for this
    // thread alone.
    let Start { start, parameter } = *unsafe { Box::from_raw(start.cast::<Start>()) };
    console_float_mode();
    let result = start(parameter);
    if priority_boost() == PriorityBoost::Title {
        // SAFETY: this ID cannot be reused while this thread is running.
        let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        TITLE_BOOST.lock().unwrap_or_else(|e| e.into_inner()).threads.remove(&id);
    }
    result
}

/// [`title_thread`] for a thread of the layer's that does a frame's work
/// (`cmac_gpu::on_frame_thread`).
fn frame_thread() {
    bind(current_thread(), Side::Layer);
}

/// The report's line, when threads were bound since the last one.
#[cfg(feature = "diagnostics")]
fn report() {
    // (The background workers' count with `CMAC_CORES_BG`, MiniXS c057e8c, 2026-12-11.)
    static SAID: Mutex<[u64; 4]> = Mutex::new([0; 4]);
    let now: [u64; 4] = std::array::from_fn(|i| BOUND_THREADS[i].load(Relaxed));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == now {
        return;
    }
    *said = now;
    tracing::debug!(
        "thread placement: bound to the better cores so far: {} title threads, {} of the layer's frame threads; \
         {} background workers to the cores left over; {} binds refused",
        now[0],
        now[1],
        now[2],
        now[3]
    );
}

/// `CREATE_SUSPENDED`.
const CREATE_SUSPENDED: u32 = 4;

fn resume_created_thread(
    thread: *mut c_void,
    flags: u32,
    resume: impl FnOnce(*mut c_void) -> u32,
    close: impl FnOnce(*mut c_void),
) -> bool {
    if flags & CREATE_SUSPENDED != 0 {
        return true;
    }
    if resume(thread) == u32::MAX {
        close(thread);
        false
    } else {
        true
    }
}

/// A title image's new thread, bound where the title's threads run (the
/// module's text) before it runs: created suspended, bound, then let go
/// unless the title asked for it suspended. It starts in the console's
/// floating-point mode ([`title_start`], `CMAC_DENORMALS`).
pub extern "system" fn CreateThread(
    attributes: *const c_void,
    stack: usize,
    start: *const c_void,
    parameter: *mut c_void,
    flags: u32,
    id: *mut u32,
) -> *mut c_void {
    let create = host!("kernel32.dll", "CreateThread": extern "system" fn(*const c_void, usize, *const c_void, *mut c_void, u32, *mut u32) -> *mut c_void);
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927, GIMZZY v3.0.0
    // (2026-12-10): the thread starts at `title_start`, which flushes
    // denormals (the title's mixer runs on such a thread) and then calls the
    // title's routine; whether or not it is bound.
    // (And, with `CMAC_PRIORITY_BOOST=title`, says when the thread ends.)
    let track = priority_boost() == PriorityBoost::Title;
    // (Merged 2026-12-22: the thread roles read the title's own start and parameter, before the wrapper
    // takes their place.)
    let routine = roles::routine(start, parameter);
    let (start, parameter, wrapped) = if !start.is_null() && (flush_denormals() || track) {
        // SAFETY: the title passes a thread start routine with this signature.
        let routine = unsafe { std::mem::transmute::<*const c_void, extern "system" fn(*mut c_void) -> u32>(start) };
        let wrapped = Box::into_raw(Box::new(Start { start: routine, parameter }));
        (title_start as *const c_void, wrapped.cast::<c_void>(), Some(wrapped))
    } else {
        (start, parameter, None)
    };
    // (Tracked before it runs too: it can turn the boosts off at once.)
    let bind_first = bound_to().is_some() || track;
    let thread = create(attributes, stack, start, parameter, if bind_first { flags | CREATE_SUSPENDED } else { flags }, id);
    if thread.is_null() {
        if let Some(wrapped) = wrapped {
            // SAFETY: no thread was made to take it.
            drop(unsafe { Box::from_raw(wrapped) });
        }
        return thread;
    }
    roles::made(thread, routine);
    // Merged 2026-12-10: the vodka audio port creates the thread suspended
    // and binds it only when placement is on (`bind_first`), and upstream
    // cmac (rc.4 line) closes a suspended title thread it could not resume
    // instead of leaving it stuck. A thread not bound was made with the
    // title's own flags and needs neither.
    if bind_first {
        bind(thread, Side::Title);
        if track {
            track_title_thread(thread);
        }
        if !resume_created_thread(
            thread,
            flags,
            |thread| host!("kernel32.dll", "ResumeThread": extern "system" fn(*mut c_void) -> u32)(thread),
            |thread| {
                host!("kernel32.dll", "CloseHandle": extern "system" fn(*mut c_void) -> i32)(thread);
            },
        ) {
            tracing::warn!("thread placement: ResumeThread failed; closing the suspended title thread");
            if let Some(wrapped) = wrapped {
                // SAFETY: the thread never ran, so `title_start` never took it
                // (2026-12-10).
                drop(unsafe { Box::from_raw(wrapped) });
            }
            return std::ptr::null_mut();
        }
    }
    thread
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) a89d025 (MiniXS #501)
/// and f57e5a4 (v0.5.1) (2026-12-10): the highest priority a title thread
/// is given (`CMAC_TITLE_PRIORITY_MAX`: a level from -2 to 15, or `off`;
/// not set: `ABOVE_NORMAL` (1) on a processor of 12 threads or fewer, so
/// the title's busy workers at `HIGHEST` do not starve the layer's submission
/// and audio threads there, and no cap on a larger one). Read once.
fn title_priority_max() -> Option<i32> {
    static MAX: OnceLock<Option<i32>> = OnceLock::new();
    *MAX.get_or_init(|| {
        let logical = std::thread::available_parallelism().map_or(8, |n| n.get());
        let max = title_priority_max_value(std::env::var("CMAC_TITLE_PRIORITY_MAX").ok().as_deref(), logical);
        tracing::info!(?max, logical, "title threads: highest priority given (CMAC_TITLE_PRIORITY_MAX; the mixer's time-critical one is kept)");
        max
    })
}

/// [`title_priority_max`] for the switch's value and `logical` processors.
fn title_priority_max_value(value: Option<&str>, logical: usize) -> Option<i32> {
    if let Some(value) = value.map(str::trim) {
        if value.eq_ignore_ascii_case("off") || value.eq_ignore_ascii_case("none") {
            return None;
        }
        if let Ok(level) = value.parse::<i32>() {
            return Some(level.clamp(-2, 15));
        }
    }
    (logical <= 12).then_some(1)
}

/// `THREAD_PRIORITY_TIME_CRITICAL`.
const TIME_CRITICAL: i32 = 15;

/// The priority a title's `SetThreadPriority` gets: capped at
/// [`title_priority_max`], except `THREAD_PRIORITY_TIME_CRITICAL` (15),
/// which the title's real-time audio mixer asks for and always keeps (vodka
/// f57e5a4, v0.5.1: capping it too crackled; 2026-12-10).
fn title_priority(asked: i32, max: Option<i32>) -> i32 {
    match max {
        Some(max) if asked < TIME_CRITICAL && asked > max => max,
        _ => asked,
    }
}

/// A title image's thread priority: the one its part of a frame needs
/// ([`roles`], 2026-12-22), then as [`title_priority`] gives it (vodka
/// a89d025, MiniXS #501, and f57e5a4, 2026-12-10).
pub extern "system" fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32 {
    // (Merged 2026-12-22: the level by the thread's role first, unless `CMAC_THREAD_ROLES=0`; the mixer
    // below is told by what the title itself asked for.)
    let given = title_priority(roles::priority(thread, priority), title_priority_max());
    let set = host!("kernel32.dll", "SetThreadPriority": extern "system" fn(*mut c_void, i32) -> i32)(thread, given);
    // The title's own time-critical thread is its mixer (vodka v0.9.0).
    if set != 0 && priority == TIME_CRITICAL && AudioCores::get() == AudioCores::Primary && mode() != Mode::Title {
        bind_audio(thread);
    }
    set
}

/// What `CMAC_PRIORITY_BOOST` asks for when the title turns Windows' priority
/// boosts off for the process. `Keep`, the default (vodka b766927, GIMZZY
/// v3.0.0, 2026-12-10): they stay, so a thread woken from a wait (the mixer,
/// by its device's event) runs at once instead of after the threads already
/// running at its level. `Allow` (`0` or `allow`): the title's call as it is.
/// `Title`: off for the title's own threads, and the layer's keep theirs.
///
/// `Title` and all of [`TitleBoost`] are from vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) v0.9.0 `crates/larp-hle/src/modules/placement.rs`
/// (3ae4688, 243ce9b), 2026-12-22.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PriorityBoost {
    Keep,
    Allow,
    Title,
}

fn parse_priority_boost(value: Option<&str>) -> PriorityBoost {
    let value = value.unwrap_or_default().trim();
    if value.eq_ignore_ascii_case("title") {
        PriorityBoost::Title
    } else if value == "0" || value.eq_ignore_ascii_case("allow") {
        PriorityBoost::Allow
    } else {
        PriorityBoost::Keep
    }
}

fn priority_boost() -> PriorityBoost {
    static MODE: OnceLock<PriorityBoost> = OnceLock::new();
    *MODE.get_or_init(|| {
        let boosts = parse_priority_boost(std::env::var("CMAC_PRIORITY_BOOST").ok().as_deref());
        tracing::info!(
            ?boosts,
            "process: Windows' priority boosts when the title turns them off (CMAC_PRIORITY_BOOST: kept, 0 or allow, title)"
        );
        boosts
    })
}

/// Serializes registration and Windows' updates, so a thread made while the
/// title changes its mind neither misses the change nor undoes a newer one.
/// `None` leaves a thread's first boosts alone.
struct TitleBoost {
    disable: Option<bool>,
    threads: BTreeMap<u32, OwnedHandle>,
}

static TITLE_BOOST: Mutex<TitleBoost> = Mutex::new(TitleBoost { disable: None, threads: BTreeMap::new() });

impl TitleBoost {
    fn prune(&mut self) {
        use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;

        // ExitThread and termination can bypass title_start's normal return.
        // SAFETY: the registry owns each handle throughout the zero-time wait.
        self.threads.retain(|_, thread| unsafe { WaitForSingleObject(thread.as_raw_handle(), 0) == WAIT_TIMEOUT });
    }
}

fn apply_title_boost(thread: *mut c_void, disable: bool) -> std::io::Result<()> {
    use windows_sys::Win32::System::Threading::SetThreadPriorityBoost;
    // SAFETY: a live borrowed handle during registration or an owned duplicate
    // protected by TITLE_BOOST. Windows never takes ownership.
    if unsafe { SetThreadPriorityBoost(thread, i32::from(disable)) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn track_title_thread(thread: *mut c_void) {
    use windows_sys::Win32::System::Threading::GetThreadId;
    // SAFETY: either our own pseudo-handle or a newly created suspended
    // thread, before the caller can close its handle. Only keep a duplicate.
    let borrowed = unsafe { BorrowedHandle::borrow_raw(thread) };
    let owned = borrowed.try_clone_to_owned();
    let mut state = TITLE_BOOST.lock().unwrap_or_else(|e| e.into_inner());
    state.prune();
    let update = state.disable.map(|disable| apply_title_boost(thread, disable));
    let tracked = owned.map(|owned| {
        // SAFETY: the duplicate is valid and refers to this same thread.
        let id = unsafe { GetThreadId(owned.as_raw_handle()) };
        state.threads.insert(id, owned);
    });
    drop(state);
    if let Some(Err(error)) = update {
        tracing::warn!(%error, "priority boost: title thread update failed");
    }
    if let Err(error) = tracked {
        tracing::warn!(%error, "priority boost: could not track title thread");
    }
}

/// The title's wish for the whole process, as [`PriorityBoost`] says. In
/// `Title` the process's own setting is never touched, on again included.
pub extern "system" fn SetProcessPriorityBoost(process: *mut c_void, disable: i32) -> i32 {
    match priority_boost() {
        PriorityBoost::Title => {
            let mut state = TITLE_BOOST.lock().unwrap_or_else(|e| e.into_inner());
            state.disable = Some(disable != 0);
            state.prune();
            let count = state.threads.len();
            let mut errors = Vec::new();
            for thread in state.threads.values() {
                if let Err(error) = apply_title_boost(thread.as_raw_handle(), disable != 0) {
                    errors.push(error);
                }
            }
            drop(state);
            if disable != 0 && count > errors.len() {
                static LOGGED: OnceLock<()> = OnceLock::new();
                LOGGED.get_or_init(|| {
                    tracing::info!(
                        threads = count,
                        failed = errors.len(),
                        "priority boost: disabled wake boosts on title threads only (CMAC_PRIORITY_BOOST=title)"
                    )
                });
            }
            for error in errors {
                tracing::warn!(%error, "priority boost: title thread update failed");
            }
            1
        }
        PriorityBoost::Keep if disable != 0 => 1,
        _ => {
            host!("kernel32.dll", "SetProcessPriorityBoost": extern "system" fn(*mut c_void, i32) -> i32)(process, disable)
        }
    }
}

/// A title image's mask for a thread: in [`Mode::Fast`] (and [`Mode::Ccd0`],
/// MiniXS c057e8c, 2026-12-11) not passed on (the
/// module's text; the answer is the mask the thread is taken to have, the
/// better cores); in the other modes the host's call as it is.
pub extern "system" fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize {
    static SAID: std::sync::Once = std::sync::Once::new();
    match bound_to() {
        Some(bound) => {
            SAID.call_once(|| {
                tracing::debug!(
                    asked = listed(mask as u64),
                    "thread placement: a title image places a thread with SetThreadAffinityMask; not passed on"
                )
            });
            bound
        }
        None => host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize)(thread, mask),
    }
}

fn host_cores() -> Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    // (efficiency class, the core's processors)
    let found = classed_cores()?;
    // On a host with two kinds of core, the faster kind (the higher class).
    let fastest = found.iter().map(|core| core.0).max().ok_or(NoCores::NotTold)?;
    let mut masks: Vec<u64> = found.iter().filter(|core| core.0 == fastest && core.1 != 0).map(|core| core.1).collect();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() < CONSOLE_PROCESSORS {
        return Err(NoCores::Few(masks.len()));
    }
    Ok(std::array::from_fn(|k| masks[k]))
}

/// The processors of `mask` as text: "8-12", "0-7, 13".
fn listed(mask: u64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    while n < 64 {
        if mask >> n & 1 == 0 {
            n += 1;
            continue;
        }
        let first = n;
        while n < 64 && mask >> n & 1 == 1 {
            n += 1;
        }
        out.push(if n - 1 == first { format!("{first}") } else { format!("{first}-{}", n - 1) });
    }
    out.join(", ")
}

/// What the layer does with a mask the title places a thread with, in
/// [`Mode::Title`].
enum Placed {
    /// A mask of console processors: these host processors.
    Host(u64),
    /// A mask of console processors on a host with no core for each: the
    /// thread is not placed.
    Dropped,
    /// Not console processors (no processor, or one past the console's:
    /// the title's mask of "all", which it makes from the host's own
    /// count): to the host as it is.
    AsItIs,
}

fn placed(mask: u64) -> Placed {
    if mask == 0 || mask >> CONSOLE_PROCESSORS != 0 {
        return Placed::AsItIs;
    }
    match cores() {
        Ok(cores) => Placed::Host(
            (0..CONSOLE_PROCESSORS).filter(|k| mask >> k & 1 == 1).fold(0, |host, k| host | cores[k]),
        ),
        Err(_) => Placed::Dropped,
    }
}

/// Says each mask of console processors the title places threads with once,
/// with what became of it.
fn said(mask: u64, host: Option<u64>, done: bool) {
    static SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&mask) {
        return;
    }
    said.push(mask);
    match host {
        Some(host) => tracing::debug!(
            console = listed(mask),
            host = listed(host),
            accepted = done,
            "thread placement: the title places a thread on console processors; it runs on the host's"
        ),
        None => tracing::debug!(console = listed(mask), "thread placement: the title places a thread on console processors; not passed on"),
    }
}

/// Whether the title's named threads go to the slow cores
/// (`CMAC_TITLE_SLOW_CORES=2`, the module's text): not on an AMD
/// processor unless [`slow_cores_allowed`]. Read once.
fn title_slow() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("CMAC_TITLE_SLOW_CORES").is_ok_and(|v| v.trim() == "2");
        if asked && amd_processor() {
            let switch = std::env::var("CMAC_AMD_HYBRID_CORES").ok();
            let classes: Vec<u8> = match switch {
                Some(_) => classed_cores().map_or_else(|_| Vec::new(), |cores| cores.iter().map(|core| core.0).collect()),
                None => Vec::new(),
            };
            if !slow_cores_allowed(true, &classes, switch.as_deref()) {
                tracing::info!(
                    "thread placement: the title's threads stay off the slow cores on an AMD processor (CMAC_TITLE_SLOW_CORES                      not used; CMAC_AMD_HYBRID_CORES=1 lets one with two kinds of cores use them)"
                );
                return false;
            }
            tracing::info!("thread placement: an AMD processor with two kinds of cores, as an Intel one (CMAC_AMD_HYBRID_CORES=1)");
        }
        if asked {
            tracing::info!(
                slow = listed(slow_processors().iter().fold(0, |m, &p| m | 1 << p)),
                "thread placement: the title's threads placed on fewer than all of the console's processors run on the \
                 slow cores (CMAC_TITLE_SLOW_CORES=2){}",
                if slow_processors().is_empty() { "; none here, all cores of one kind" } else { "" }
            );
        }
        asked
    })
}

/// Whether the title's threads may go to the slow cores of a processor
/// (`amd`: AMD's) whose cores report the efficiency classes `classes`,
/// `switch` being `CMAC_AMD_HYBRID_CORES` (`None`: not set): always on any
/// other maker's; on AMD's only with the switch at `1` and two or more
/// classes among `classes`.
fn slow_cores_allowed(amd: bool, classes: &[u8], switch: Option<&str>) -> bool {
    if !amd {
        return true;
    }
    let on = switch.is_some_and(|v| v.trim() == "1");
    on && classes.first().is_some_and(|&first| classes.iter().any(|&c| c != first))
}

/// Whether the processor is AMD's (CPUID's vendor string).
fn amd_processor() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        #[allow(unused_unsafe)]
        // SAFETY: leaf 0 is on every x86-64 processor.
        let id = unsafe { std::arch::x86_64::__cpuid(0) };
        let vendor: Vec<u8> = [id.ebx, id.edx, id.ecx].iter().flat_map(|r| r.to_le_bytes()).collect();
        vendor == b"AuthenticAMD"
    }
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// The processors of the cores below the fastest class (`cores`: each
/// core's class and processors) within `allowed`, in order; none where all
/// are of one class.
fn slow_of(cores: &[(u8, u64)], allowed: u64) -> Vec<u32> {
    let Some(fastest) = cores.iter().map(|core| core.0).max() else { return Vec::new() };
    let slow = cores.iter().filter(|core| core.0 < fastest).fold(0, |all, core| all | core.1) & allowed;
    (0..64).filter(|p| slow >> p & 1 == 1).collect()
}

/// [`slow_of`] this host, within the process's processors; read once.
fn slow_processors() -> &'static [u32] {
    static SLOW: OnceLock<Vec<u32>> = OnceLock::new();
    SLOW.get_or_init(|| {
        let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
        let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
        let (mut allowed, mut system) = (0usize, 0usize);
        if get(process, &mut allowed, &mut system) == 0 {
            return Vec::new();
        }
        classed_cores().map_or_else(|_| Vec::new(), |cores| slow_of(&cores, allowed as u64))
    })
}

/// The host processors a thread the title places on console processors
/// `named` of `group` runs on with `CMAC_TITLE_SLOW_CORES=2`: the console's
/// `k`-th as the `k`-th of `slow` (round again past the last), where it
/// named fewer than all of them; `None` (the mode's placement) for all of
/// them, no processor, a mask that is not of console processors, another
/// group, or no slow processors.
fn slow_mask(named: u64, group: u16, slow: &[u32]) -> Option<u64> {
    if group != 0 || slow.is_empty() || named == 0 || named >> CONSOLE_PROCESSORS != 0 {
        return None;
    }
    if named.count_ones() as usize >= CONSOLE_PROCESSORS {
        return None;
    }
    Some((0..CONSOLE_PROCESSORS).filter(|&k| named >> k & 1 == 1).fold(0, |mask, k| mask | 1 << slow[k % slow.len()]))
}

/// The title's placement of a thread: not passed on, or translated from the
/// console's processors to the host's, by the mode (the module's text).
pub extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const GroupAffinity,
    previous: *mut GroupAffinity,
) -> i32 {
    let set = host!("kernel32.dll", "SetThreadGroupAffinity": extern "system" fn(*mut c_void, *const GroupAffinity, *mut GroupAffinity) -> i32);
    if affinity.is_null() {
        return set(thread, affinity, previous);
    }
    // SAFETY: the title passes a `GROUP_AFFINITY`.
    let asked = unsafe { affinity.read_unaligned() };
    // On the slow cores (`CMAC_TITLE_SLOW_CORES=2`, the module's text).
    if title_slow()
        && let Some(mask) = slow_mask(asked.mask as u64, asked.group, slow_processors())
    {
        let host = GroupAffinity { mask: mask as usize, ..asked };
        let done = set(thread, &host, previous);
        said(asked.mask as u64, Some(mask), done != 0);
        return done;
    }
    let placed = if mode() == Mode::Title { placed(asked.mask as u64) } else { Placed::Dropped };
    match placed {
        Placed::AsItIs => set(thread, affinity, previous),
        Placed::Host(mask) => {
            // (The group as the title has it: it reads the thread's own
            // first, and the cores are all of group 0.)
            let host = GroupAffinity { mask: mask as usize, ..asked };
            let done = set(thread, &host, previous);
            said(asked.mask as u64, Some(mask), done != 0);
            done
        }
        Placed::Dropped => {
            said(asked.mask as u64, None, true);
            if previous.is_null() {
                return 1;
            }
            // What the thread has, as the call would have told it.
            let get = host!("kernel32.dll", "GetThreadGroupAffinity": extern "system" fn(*mut c_void, *mut GroupAffinity) -> i32);
            get(thread, previous)
        }
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "placement",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processtopology-*",
            "api-ms-win-core-processthreads-*",
        ],
        // (`SetThreadPriority` and `SetProcessPriorityBoost` from vodka
        // b766927, a89d025 and f57e5a4, 2026-12-10.)
        exports: vec![
            hle_export!(SetThreadGroupAffinity),
            hle_export!(SetThreadAffinityMask),
            hle_export!(CreateThread),
            hle_export!(SetThreadPriority),
            hle_export!(SetProcessPriorityBoost),
        ],
    }
}

#[cfg(test)]
// (Named apart from upstream's `tests` in the R5-3 merge, 2026-12-07.)
mod our_tests {
    use super::*;

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) a89d025 (MiniXS #501)
    /// and f57e5a4 (v0.5.1) (2026-12-10): title threads are capped at
    /// `ABOVE_NORMAL` on 12 threads or fewer, but the mixer's
    /// `TIME_CRITICAL` is always kept.
    #[test]
    fn title_priorities_are_capped_but_the_mixer_keeps_time_critical() {
        assert_eq!(title_priority_max_value(None, 8), Some(1));
        assert_eq!(title_priority_max_value(None, 12), Some(1));
        assert_eq!(title_priority_max_value(None, 16), None);
        assert_eq!(title_priority_max_value(Some(" off "), 8), None);
        assert_eq!(title_priority_max_value(Some("NONE"), 8), None);
        assert_eq!(title_priority_max_value(Some("2"), 32), Some(2));
        assert_eq!(title_priority_max_value(Some("99"), 8), Some(15));
        assert_eq!(title_priority_max_value(Some("-9"), 8), Some(-2));
        // Not a number: the default for the processor.
        assert_eq!(title_priority_max_value(Some("high"), 8), Some(1));
        // HIGHEST (2) capped at ABOVE_NORMAL; TIME_CRITICAL kept; lower
        // ones untouched; no cap, nothing changes.
        assert_eq!(title_priority(2, Some(1)), 1);
        assert_eq!(title_priority(TIME_CRITICAL, Some(1)), TIME_CRITICAL);
        assert_eq!(title_priority(0, Some(1)), 0);
        assert_eq!(title_priority(-15, Some(1)), -15);
        assert_eq!(title_priority(2, None), 2);
    }

    /// FTZ and DAZ are set on the calling thread unless
    /// `CMAC_DENORMALS=keep` (vodka b766927, GIMZZY v3.0.0, 2026-12-10).
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn console_float_mode_flushes_denormals() {
        std::thread::spawn(|| {
            console_float_mode();
            let tiny = std::hint::black_box(f32::MIN_POSITIVE);
            let half = std::hint::black_box(tiny) / std::hint::black_box(2.0f32);
            if flush_denormals() {
                assert_eq!(half, 0.0, "a denormal result is flushed to zero");
            } else {
                assert!(half > 0.0);
            }
        })
        .join()
        .unwrap();
    }

    /// `CMAC_AUDIO_CORES`: with the title's threads unless set (`fast`, as
    /// vodka ships it), nothing bound with `all`, and with `primary` one
    /// hardware thread of each of the title's cores.
    #[test]
    fn the_audio_thread_follows_the_titles_cores_unless_told_not_to() {
        let parse = |v: &str| AudioCores::parse(Some(std::ffi::OsStr::new(v)));
        assert_eq!([AudioCores::parse(None), parse("what"), parse("")], [AudioCores::Fast; 3]);
        assert_eq!([parse("all"), parse(" ALL\r")], [AudioCores::All; 2]);
        assert_eq!([parse(" fast "), parse("PRIMARY")], [AudioCores::Fast, AudioCores::Primary]);
        // Six fast cores of two threads, eight slow ones of one.
        let mut cores: Vec<(u8, u64)> = (0..6).map(|i| (1, 3u64 << (2 * i))).collect();
        cores.extend((12..20).map(|i| (0, 1u64 << i)));
        for (policy, want) in [(AudioCores::All, None), (AudioCores::Fast, Some(0x0fff)), (AudioCores::Primary, Some(0x0555))] {
            assert_eq!(policy.mask(&cores, Some(0x0fff)), want);
            // The mode binds nothing: nor is the audio thread bound.
            assert_eq!(policy.mask(&cores, None), None);
        }
        // Only a core's second thread may be used: that one.
        assert_eq!(AudioCores::Primary.mask(&cores, Some(0x0002)), Some(0x0002));
        // The host does not describe its cores.
        assert_eq!(AudioCores::Primary.mask(&[], Some(0x0fff)), Some(0x0fff));
    }

    /// `CMAC_AUDIO_CORES` unset is `fast` (2026-12-22). Where the mode binds
    /// nothing, the audio thread is not bound either and the host is asked
    /// nothing for it, the same as with `all`, call for call: a host whose
    /// cores are all alike to the process (a Ryzen 7 9800X3D: eight cores of
    /// one class, sixteen processors, one cache), and one whose cores are not
    /// told apart (it would not describe them or the process's processors,
    /// or it has several processor groups, as every host with more than 64
    /// processors has).
    #[test]
    fn fast_audio_cores_ask_the_host_nothing_where_its_cores_are_alike_or_not_told_apart() {
        use std::cell::Cell;
        const MB: u64 = 1 << 20;
        /// What one audio thread asks of the host as it starts.
        #[derive(Debug, PartialEq)]
        struct Asked {
            mask: Option<usize>,
            /// The title's processors read ([`bound_to`]: the plan, read once before any title code).
            plan: u32,
            /// The host's cores described again (`GetLogicalProcessorInformationEx`).
            described: u32,
            /// `SetThreadAffinityMask` called.
            set: u32,
        }
        const NOTHING: Asked = Asked { mask: None, plan: 0, described: 0, set: 0 };
        // (`title`: what the mode binds the title's threads to; `cores`: the host's.)
        let start = |policy: AudioCores, title: Option<u64>, cores: &[(u8, u64)]| {
            let (plan, described, set) = (Cell::new(0), Cell::new(0), Cell::new(0));
            let count = |cell: &Cell<u32>| cell.set(cell.get() + 1);
            let mask = audio_mask(
                policy,
                || {
                    count(&plan);
                    title.map(|mask| mask as usize)
                },
                || {
                    count(&described);
                    cores.to_vec()
                },
            );
            bind_mask_by(std::ptr::null_mut(), mask, Side::Layer, |_, _| {
                count(&set);
                1
            });
            Asked { mask, plan: plan.get(), described: described.get(), set: set.get() }
        };
        // A core's entry as the host gives it (`classed_of`'s text).
        let entry = |class: u8, mask: u64, groups: u16, group: u16| {
            let mut entry = vec![0u8; 48];
            entry[4..8].copy_from_slice(&48u32.to_le_bytes());
            entry[9] = class;
            entry[30..32].copy_from_slice(&groups.to_le_bytes());
            entry[32..40].copy_from_slice(&mask.to_le_bytes());
            entry[40..42].copy_from_slice(&group.to_le_bytes());
            entry
        };
        // The title's processors as `better` and `chosen` make them, by the cache or not.
        let title = |cores: Result<Vec<(u8, u64)>, NoCores>, caches: &[(u64, u64)], allowed: u64| {
            let cores = cores.ok();
            [true, false].map(|by_cache| title_of(cores.as_ref().and_then(|cores| better_of(cores, caches, by_cache)), allowed))
        };

        assert_eq!(AudioCores::parse(None), AudioCores::Fast);

        // The 9800X3D: eight cores of class 0, two processors each, under one 96 MB cache.
        let eight: Vec<(u8, u64)> = (0..8).map(|c| (0, 0b11 << (2 * c))).collect();
        let told = classed_of(Some(eight.iter().map(|&(class, mask)| entry(class, mask, 1, 0)).collect()));
        assert_eq!(told.ok(), Some(eight.clone()));
        let one_cache = [(96 * MB, 0xffff)];
        assert_eq!(title(Ok(eight.clone()), &one_cache, 0xffff), [None; 2]);
        // (No cache told, `CMAC_CORES=ccd0`, the process kept to four of the cores: the same.)
        assert_eq!(title(Ok(eight.clone()), &[], 0xffff), [None; 2]);
        assert_eq!(title_of(ccd0_of(&eight, &one_cache, 0xffff), 0xffff), None);
        assert_eq!(title(Ok(eight.clone()), &one_cache, 0x00ff), [None; 2]);
        // Nothing bound for the title: nothing asked for the audio thread, whatever the word.
        for policy in [AudioCores::Fast, AudioCores::Primary] {
            assert_eq!(start(policy, None, &eight), Asked { plan: 1, ..NOTHING }, "{policy:?}");
        }
        // `all` does not read the plan either.
        assert_eq!(start(AudioCores::All, None, &eight), NOTHING);

        // Not told apart: the host would not describe its cores, an entry is cut short, a core
        // in two groups, a core of a second group (more than 64 processors).
        let two_groups = vec![entry(0, 0b11, 1, 0), entry(0, 0b11, 1, 1)];
        assert!(matches!(classed_of(None), Err(NoCores::NotTold)));
        assert!(matches!(classed_of(Some(vec![vec![0u8; 40]])), Err(NoCores::NotTold)));
        assert!(matches!(classed_of(Some(vec![entry(0, 0b11, 2, 0)])), Err(NoCores::Groups)));
        assert!(matches!(classed_of(Some(two_groups)), Err(NoCores::Groups)));
        for why in [NoCores::NotTold, NoCores::Groups] {
            assert_eq!(title(Err(why), &one_cache, 0xffff), [None; 2]);
        }
        // (Its cores described but none of them the process's: nothing bound.)
        assert_eq!(title_of(Some(0xffff), 0xffff_0000), None);
        // (The process's processors not told: `chosen` binds nothing before it asks for cores.)

        // Against that, a host that tells two kinds apart: eight fast cores of two processors
        // (class 1) and sixteen slow ones of one (an i9-14900K). The title's threads are bound
        // to the fast cores and the audio thread with them: one call, as in vodka.
        let hybrid: Vec<(u8, u64)> = (0..8).map(|c| (1, 0b11 << (2 * c))).chain((16..32).map(|p| (0, 1u64 << p))).collect();
        let bound = title(Ok(hybrid.clone()), &[(36 * MB, 0xffff_ffff)], 0xffff_ffff);
        assert_eq!(bound, [Some(0xffff); 2]);
        assert_eq!(start(AudioCores::Fast, bound[0], &hybrid), Asked { mask: Some(0xffff), plan: 1, described: 0, set: 1 });
        assert_eq!(start(AudioCores::Primary, bound[0], &hybrid), Asked { mask: Some(0x5555), plan: 1, described: 1, set: 1 });
        assert_eq!(start(AudioCores::All, bound[0], &hybrid), NOTHING);
        // And a host of one class with a larger cache over half of it (a 9950X3D): the title's
        // threads are bound to that half by the cache, and the audio thread follows them there.
        let sixteen: Vec<(u8, u64)> = (0..16).map(|c| (0, 0b11 << (2 * c))).collect();
        let x3d = title(Ok(sixteen.clone()), &[(96 * MB, 0xffff), (32 * MB, 0xffff_0000)], 0xffff_ffff);
        assert_eq!(x3d, [Some(0xffff), None]);
        assert_eq!(start(AudioCores::Fast, x3d[0], &sixteen).set, 1);
        assert_eq!(start(AudioCores::Fast, x3d[1], &sixteen), Asked { plan: 1, ..NOTHING });
    }

    // The next two are from vodka v0.9.0 3ae4688 and 243ce9b (2026-12-22).
    #[test]
    fn priority_boost_modes_preserve_keep_and_allow() {
        use super::{PriorityBoost, parse_priority_boost};
        for value in [None, Some("1"), Some(" keep "), Some(" OFF "), Some(""), Some("unknown")] {
            assert_eq!(parse_priority_boost(value), PriorityBoost::Keep);
        }
        for value in ["0", "allow"] {
            assert_eq!(parse_priority_boost(Some(value)), PriorityBoost::Allow);
        }
        assert_eq!(parse_priority_boost(Some(" Title ")), PriorityBoost::Title);
    }

    #[cfg(windows)]
    #[test]
    fn wake_boost_requests_reach_only_the_selected_threads() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetExitCodeThread, GetProcessPriorityBoost, GetThreadPriorityBoost,
            ResumeThread, SetProcessPriorityBoost, WaitForSingleObject,
        };

        // Isolate the cached mode and real process-wide policy from other tests.
        let Ok(mode) = std::env::var("CMAC_TEST_PRIORITY_BOOST") else {
            for value in ["default", "off", "0", "title"] {
                let mut child = std::process::Command::new(std::env::current_exe().unwrap());
                child.args(["--exact", std::thread::current().name().unwrap()])
                    .env("CMAC_TEST_PRIORITY_BOOST", value)
                    .env("CMAC_CORES", "free")
                    .env_remove("CMAC_PRIORITY_BOOST");
                if value != "default" {
                    child.env("CMAC_PRIORITY_BOOST", value);
                }
                let output = child.output().unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && stdout.contains("1 passed;"),
                    "{value}: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };

        fn disabled(thread: *mut std::ffi::c_void) -> bool {
            let mut value = 0;
            // SAFETY: the test keeps the queried thread handle valid.
            assert_ne!(unsafe { GetThreadPriorityBoost(thread, &mut value) }, 0);
            value != 0
        }

        extern "system" fn entry(_: *mut std::ffi::c_void) -> u32 {
            let mut value = 0;
            // SAFETY: our own thread and a writable result.
            if unsafe { GetThreadPriorityBoost(super::current_thread(), &mut value) } == 0 {
                return 2;
            }
            u32::from(value != 0)
        }

        fn worker(flags: u32) -> OwnedHandle {
            let thread = super::CreateThread(null(), 0, entry as *const _, null_mut(), flags, null_mut());
            assert!(!thread.is_null());
            // SAFETY: the successful creation transfers a fresh handle to us.
            unsafe { OwnedHandle::from_raw_handle(thread) }
        }

        fn join(thread: OwnedHandle, expected: bool) {
            let mut result = 0;
            // SAFETY: we own the handle until the query completes.
            unsafe {
                assert_eq!(WaitForSingleObject(thread.as_raw_handle(), 5000), WAIT_OBJECT_0);
                assert_ne!(GetExitCodeThread(thread.as_raw_handle(), &mut result), 0);
            }
            assert_eq!(result, u32::from(expected));
        }

        // SAFETY: establish a known baseline in this disposable child only.
        let process = unsafe { GetCurrentProcess() };
        assert_ne!(unsafe { SetProcessPriorityBoost(process, 0) }, 0);
        let process_disabled = || {
            let mut value = 0;
            // SAFETY: this process and a writable result.
            assert_ne!(unsafe { GetProcessPriorityBoost(process, &mut value) }, 0);
            value != 0
        };
        super::title_main_thread();
        let early = worker(super::CREATE_SUSPENDED);
        assert!(!disabled(early.as_raw_handle()));
        // Close the title's original handle before the hook runs.
        let retained = early.try_clone().unwrap();
        drop(early);
        assert_ne!(super::SetProcessPriorityBoost(process, 1), 0);
        assert_eq!(process_disabled(), mode == "0");
        if mode != "0" {
            let title = mode == "title";
            assert_eq!(disabled(super::current_thread()), title);
            assert_eq!(disabled(retained.as_raw_handle()), title);
            join(worker(0), title);
            std::thread::spawn(|| {
                super::title_thread();
                assert!(!disabled(super::current_thread()));
            }).join().unwrap();
        }
        let late = worker(super::CREATE_SUSPENDED);
        if mode == "title" {
            assert!(disabled(late.as_raw_handle()));
        }
        assert_ne!(super::SetProcessPriorityBoost(process, 0), 0);
        assert!(!process_disabled());
        assert!(!disabled(super::current_thread()));
        for thread in [retained, late] {
            assert!(!disabled(thread.as_raw_handle()));
            // SAFETY: the test owns this suspended thread's handle.
            assert_eq!(unsafe { ResumeThread(thread.as_raw_handle()) }, 1);
            join(thread, false);
        }
        join(worker(0), false);
        if mode == "title" {
            // ExitThread bypasses title_start's normal deregistration. The
            // next creation must prune its signalled handle, even without
            // another process policy request.
            extern "system" fn exit_early(_: *mut std::ffi::c_void) -> u32 {
                // SAFETY: exit only this disposable worker, with no live guards.
                unsafe { windows_sys::Win32::System::Threading::ExitThread(0) }
            }
            let thread = super::CreateThread(null(), 0, exit_early as *const _, null_mut(), 0, null_mut());
            assert!(!thread.is_null());
            // SAFETY: the successful creation transfers a fresh handle to us.
            join(unsafe { OwnedHandle::from_raw_handle(thread) }, false);
            assert_eq!(super::TITLE_BOOST.lock().unwrap().threads.len(), 2);
            join(worker(0), false);
            assert_eq!(super::TITLE_BOOST.lock().unwrap().threads.len(), 1);

            // A host policy change must survive the title's re-enable request.
            // SAFETY: this test runs alone in a disposable child process.
            assert_ne!(unsafe { SetProcessPriorityBoost(process, 1) }, 0);
            assert_ne!(super::SetProcessPriorityBoost(process, 0), 0);
            assert!(process_disabled());
            assert!(!disabled(super::current_thread()));
        }
        let state = super::TITLE_BOOST.lock().unwrap();
        assert_eq!(state.disable, (mode == "title").then_some(false));
        assert_eq!(state.threads.len(), usize::from(mode == "title"));
    }

    #[test]
    fn named_threads_go_to_the_slow_cores_of_a_hybrid_processor() {
        // An i9-14900K: eight fast cores of two threads (processors 0 to
        // 15, class 1), sixteen slow ones of one (16 to 31, class 0).
        let cores: Vec<(u8, u64)> =
            (0..8).map(|c| (1, 0b11 << (2 * c))).chain((16..32).map(|p| (0, 1u64 << p))).collect();
        let slow = slow_of(&cores, u64::from(u32::MAX));
        assert_eq!(slow, (16..32).collect::<Vec<u32>>());
        // Only within the process's processors.
        assert_eq!(slow_of(&cores, 0xffff_ffff & !(1 << 16)), (17..32).collect::<Vec<u32>>());
        // All of one class (a Ryzen, a plain Intel): none, nothing moves.
        let ryzen: Vec<(u8, u64)> = (0..8).map(|c| (0, 0b11 << (2 * c))).collect();
        assert!(slow_of(&ryzen, u64::MAX).is_empty());
        assert!(slow_of(&[], u64::MAX).is_empty());
        assert_eq!(slow_mask(0xff, 0, &[]), None);
        // The console's processor k is the k-th slow one; sets stay apart.
        assert_eq!(slow_mask(0xff, 0, &slow), Some(0xff << 16));
        assert_eq!(slow_mask(0x1f00, 0, &slow), Some(0x1f00 << 16));
        assert_eq!(slow_mask(0x2000, 0, &slow), Some(1 << 29));
        // Fewer slow processors than the console's: round again.
        assert_eq!(slow_mask(0b10_0001, 0, &[20, 21, 22, 23]), Some(1 << 20 | 1 << 21));
        // All fourteen (main, render, submission): the mode's placement.
        assert_eq!(slow_mask(0x3fff, 0, &slow), None);
        // No processor, more than the console's, another group: as before.
        assert_eq!(slow_mask(0, 0, &slow), None);
        assert_eq!(slow_mask(0x1_0000, 0, &slow), None);
        assert_eq!(slow_mask(0xff, 1, &slow), None);
    }

    /// `CMAC_CACHE_CORES` (2026-12-06, the twin of `MUD_CACHE_CORES`): on, the
    /// stacked cache's complex; `0`, every core of the fastest class.
    #[test]
    fn the_largest_cache_chooses_the_better_cores_unless_told_not_to() {
        const MB: u64 = 1 << 20;
        // A 9950X3D: sixteen cores of one class, two threads each; the first
        // complex (processors 0 to 15) under 96 MB, the second under 32 MB.
        let cores: Vec<(u8, u64)> = (0..16).map(|c| (0, 0b11 << (2 * c))).collect();
        let caches = [(96 * MB, 0xffff), (32 * MB, 0xffff_0000)];
        assert_eq!(better_of(&cores, &caches, true), Some(0xffff));
        assert_eq!(better_of(&cores, &caches, false), Some(0xffff_ffff));
        // The stacked cache on the second complex: that one.
        let flipped = [(32 * MB, 0xffff), (96 * MB, 0xffff_0000)];
        assert_eq!(better_of(&cores, &flipped, true), Some(0xffff_0000));
        // Caches alike (9950X): one complex the console's size with the
        // cache's choice (upstream's `largest_cache_mask`, R5-3 merge,
        // 2026-12-07), every core without; not known: every core.
        let even = [(32 * MB, 0xffff), (32 * MB, 0xffff_0000)];
        assert_eq!(better_of(&cores, &even, true), Some(0xffff));
        assert_eq!(better_of(&cores, &even, false), Some(0xffff_ffff));
        for by_cache in [true, false] {
            assert_eq!(better_of(&cores, &[], by_cache), Some(0xffff_ffff));
        }
        // Two kinds of cores: the class decides, either way.
        let hybrid: Vec<(u8, u64)> = (0..8).map(|c| (1, 0b11 << (2 * c))).chain((16..32).map(|p| (0, 1u64 << p))).collect();
        assert_eq!(better_of(&hybrid, &[(36 * MB, 0xffff_ffff)], true), Some(0xffff));
        assert_eq!(better_of(&hybrid, &[], false), Some(0xffff));
        assert_eq!(better_of(&[], &caches, true), None);
    }

    /// From vodka v0.9.0's test of `spare_cores`, on cores instead of masks.
    #[test]
    fn slower_cores_count_from_four_on_either_side_and_never_on_an_even_processor() {
        // 6 fast cores of two threads and four slower ones of one.
        let cores: Vec<(u8, u64)> = (0..6).map(|c| (1, 0b11 << (2 * c))).chain((12..16).map(|p| (0, 1u64 << p))).collect();
        assert_eq!(slower_beside(&cores, 0xffff), 4);
        // Three of them left to the process; one processor of the fast ones.
        assert_eq!(slower_beside(&cores, 0x7fff), 0);
        assert_eq!(slower_beside(&cores, 0xf001), 0);
        assert_eq!(slower_beside(&cores, 0x0fff), 0);
        // One kind of core, and a host that does not say.
        let even: Vec<(u8, u64)> = (0..16).map(|c| (0, 0b11 << (2 * c))).collect();
        assert_eq!(slower_beside(&even, 0xffff_ffff), 0);
        assert_eq!(slower_beside(&[], 0xffff), 0);
    }

    /// `CMAC_CORES=ccd0` and `CMAC_CORES_BG=1`: MiniXS c057e8c's
    /// `topology_plan_handles_single_ccd_dual_ccd_x3d_and_intel_hybrid`
    /// (v2.1.3-rc.1, its issue #607), on this tree's pieces (`ccd0_of`,
    /// `better_of`, `background_of`), 2026-12-11.
    #[test]
    fn ccd0_takes_one_complex_and_the_background_takes_the_rest() {
        const MB: u64 = 1 << 20;
        // The title's and the background's masks as `chosen` makes them.
        let plan = |better: Option<u64>, allowed: u64, bg: bool| {
            let wanted = better.unwrap_or(0) & allowed;
            if wanted == 0 || wanted == allowed {
                return Plan::default();
            }
            Plan { title: Some(wanted), background: background_of(allowed, wanted, bg) }
        };
        let both = |cores: &[(u8, u64)], caches: &[(u64, u64)], allowed: u64, bg: bool| {
            (plan(better_of(cores, caches, true), allowed, bg), plan(ccd0_of(cores, caches, allowed), allowed, bg))
        };
        // One complex of eight cores (a 9800X3D): nothing bound either way.
        let eight: Vec<(u8, u64)> = (0..8).map(|c| (0, 0b11 << (2 * c))).collect();
        assert_eq!(both(&eight, &[(96 * MB, 0xffff)], 0xffff, true), (Plan::default(), Plan::default()));
        // Two complexes of eight, the stacked cache on the first (a 9950X3D): the first for the
        // title either way, the second for the background when asked.
        let sixteen: Vec<(u8, u64)> = (0..16).map(|c| (0, 0b11 << (2 * c))).collect();
        let x3d = [(96 * MB, 0xffff), (32 * MB, 0xffff_0000)];
        let split = Plan { title: Some(0xffff), background: Some(0xffff_0000) };
        assert_eq!(both(&sixteen, &x3d, u64::from(u32::MAX), true), (split, split));
        // Off (the default here): the title's as before, nothing for the background.
        let title_only = Plan { title: Some(0xffff), background: None };
        assert_eq!(both(&sixteen, &x3d, u64::from(u32::MAX), false), (title_only, title_only));
        // Caches alike, two complexes of eight (a 9950X): sixteen processors each, so `fast`
        // takes one already (upstream's rule); `ccd0` the same.
        let even16 = [(32 * MB, 0xffff), (32 * MB, 0xffff_0000)];
        assert_eq!(both(&sixteen, &even16, u64::from(u32::MAX), true), (split, split));
        // Caches alike, two complexes of six (a 9900X): twelve each, under the console's
        // fourteen: `fast` binds nothing, `ccd0` takes the first.
        let twelve: Vec<(u8, u64)> = (0..12).map(|c| (0, 0b11 << (2 * c))).collect();
        let even12 = [(32 * MB, 0x0fff), (32 * MB, 0x00ff_f000)];
        assert_eq!(
            both(&twelve, &even12, 0x00ff_ffff, true),
            (Plan::default(), Plan { title: Some(0x0fff), background: Some(0x00ff_f000) })
        );
        // ... the complex with more of the process's processors, at a tie the first.
        assert_eq!(ccd0_of(&twelve, &even12, 0x00ff_f00f), Some(0x00ff_f000));
        // An Intel hybrid of 8 P-cores and 16 E-cores (a 14900K): the P-cores for the title,
        // the E-cores for the background.
        let hybrid: Vec<(u8, u64)> = (0..8).map(|c| (1, 0b11 << (2 * c))).chain((16..32).map(|p| (0, 1u64 << p))).collect();
        let shared = [(36 * MB, 0xffff_ffff)];
        assert_eq!(both(&hybrid, &shared, u64::from(u32::MAX), true), (split, split));
        // 6 P-cores and 2 E-cores: under four left over, the background is not bound.
        let small: Vec<(u8, u64)> = (0..6).map(|c| (1, 0b11 << (2 * c))).chain((12..14).map(|p| (0, 1u64 << p))).collect();
        let small_split = Plan { title: Some(0x0fff), background: None };
        assert_eq!(both(&small, &[(24 * MB, 0x3fff)], 0x3fff, true), (small_split, small_split));
        // The process kept to the second complex beforehand: nothing bound either way.
        assert_eq!(both(&sixteen, &x3d, 0xffff_0000, true), (Plan::default(), Plan::default()));
        assert_eq!(both(&sixteen, &even16, 0xffff_0000, true), (Plan::default(), Plan::default()));
        // Two complexes of four cores (Zen 2, 16 MB each): eight each, `fast` binds nothing.
        assert_eq!(plan(better_of(&eight, &[(16 * MB, 0x00ff), (16 * MB, 0xff00)], true), 0xffff, true), Plan::default());
        // One cache listed twice, at 32 and 96 MB: its larger size counts.
        let twice = [(32 * MB, 0xffff), (96 * MB, 0xffff), (32 * MB, 0xffff_0000)];
        assert_eq!(ccd0_of(&sixteen, &twice, u64::from(u32::MAX)), Some(0xffff));
        // No cache known: every core of the fastest class.
        assert_eq!(ccd0_of(&sixteen, &[], u64::from(u32::MAX)), Some(0xffff_ffff));
        assert_eq!(ccd0_of(&[], &x3d, u64::from(u32::MAX)), None);
    }

    #[test]
    fn an_amd_hybrid_uses_its_slow_cores_only_when_asked() {
        // Ryzen AI 9 HX 370: four Zen 5 cores (class 1), eight Zen 5c (class 0).
        let strix: Vec<u8> = [1u8; 4].into_iter().chain([0u8; 8]).collect();
        // Ryzen 5 7545U (Phoenix 2): two Zen 4, four Zen 4c.
        let phoenix2: Vec<u8> = [1u8; 2].into_iter().chain([0u8; 4]).collect();
        let desktop = [0u8; 16];
        for hybrid in [&strix[..], &phoenix2[..]] {
            assert!(slow_cores_allowed(true, hybrid, Some("1")));
            assert!(slow_cores_allowed(true, hybrid, Some(" 1")));
            for off in [None, Some("0"), Some(""), Some("on"), Some("2")] {
                assert!(!slow_cores_allowed(true, hybrid, off), "{off:?}");
            }
        }
        // One class, or none known: nothing changes, switch or not; any
        // other maker as before.
        for switch in [None, Some("1")] {
            assert!(!slow_cores_allowed(true, &desktop, switch));
            assert!(!slow_cores_allowed(true, &[], switch));
            assert!(slow_cores_allowed(false, &strix, switch));
            assert!(slow_cores_allowed(false, &desktop, switch));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CONSOLE_PROCESSORS, CREATE_SUSPENDED, Mode, largest_cache_mask, parse_mode,
        resume_created_thread,
    };
    use std::ffi::c_void;
    use std::ffi::OsStr;

    #[test]
    fn cores_mode_reads_each_word_whatever_its_case() {
        let mode = |v: &str| parse_mode(Some(OsStr::new(v)));
        assert_eq!(parse_mode(None), Mode::Fast, "unset");
        assert_eq!(mode("fast"), Mode::Fast);
        assert_eq!(mode("title"), Mode::Title);
        assert_eq!(mode("free"), Mode::Free);
        assert_eq!(mode("FREE"), Mode::Free);
        assert_eq!(mode(" Title\r"), Mode::Title);
        // (`ccd0`, MiniXS c057e8c, 2026-12-11.)
        assert_eq!(mode("ccd0"), Mode::Ccd0);
        assert_eq!(mode(" CCD0 "), Mode::Ccd0);
    }

    #[test]
    fn cores_mode_reads_empty_and_other_values_as_fast() {
        let mode = |v: &str| parse_mode(Some(OsStr::new(v)));
        for value in ["", " ", "fre", "freely", "1"] {
            assert_eq!(mode(value), Mode::Fast, "{value:?}");
        }
    }

    #[test]
    fn failed_resume_closes_the_new_thread() {
        let thread = std::ptr::NonNull::<c_void>::dangling().as_ptr();
        let mut closed = std::ptr::null_mut();
        assert!(!resume_created_thread(
            thread,
            0,
            |_| u32::MAX,
            |handle| closed = handle,
        ));
        assert_eq!(closed, thread);
    }

    #[test]
    fn caller_suspended_threads_are_not_resumed_or_closed() {
        let thread = std::ptr::NonNull::<c_void>::dangling().as_ptr();
        assert!(resume_created_thread(
            thread,
            CREATE_SUSPENDED,
            |_| panic!("a caller-suspended thread must stay suspended"),
            |_| panic!("a caller-suspended thread must stay open"),
        ));
    }

    #[test]
    fn symmetric_l3_domains_choose_one_console_sized_domain() {
        let first = 0xffff;
        let second = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, second), (32, first)], first | second),
            first
        );
    }

    #[test]
    fn symmetric_l3_domains_smaller_than_console_keep_the_union() {
        let first = 0x0fff;
        let second = 0x0fff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, first), (32, second)], first | second),
            first | second
        );
    }

    #[test]
    fn symmetric_l3_tie_uses_the_exact_console_processor_threshold() {
        let fourteen = (1u64 << CONSOLE_PROCESSORS) - 1;
        let second_fourteen = fourteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_fourteen), (32, fourteen)],
                fourteen | second_fourteen
            ),
            fourteen
        );

        let thirteen = (1u64 << (CONSOLE_PROCESSORS - 1)) - 1;
        let second_thirteen = thirteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_thirteen), (32, thirteen)],
                thirteen | second_thirteen
            ),
            thirteen | second_thirteen
        );
    }

    #[test]
    fn unequal_l3_sizes_keep_the_largest_domain() {
        let first = 0xffff;
        let second = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, first), (96, second)], first | second),
            second
        );
    }

    #[test]
    fn a_single_largest_l3_domain_keeps_existing_selection() {
        let larger_cache = 0x0fff;
        let smaller_cache = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(
                &[(96, larger_cache), (32, smaller_cache)],
                larger_cache | smaller_cache
            ),
            larger_cache
        );
    }

    #[test]
    fn selected_l3_mask_is_limited_to_the_fastest_class() {
        let first = 0xffff;
        let fastest = 0x00ff;
        assert_eq!(largest_cache_mask(&[(96, first)], fastest), fastest);
    }

    #[test]
    fn no_l3_cache_data_returns_an_empty_mask() {
        assert_eq!(largest_cache_mask(&[], u64::MAX), 0);
    }
}
