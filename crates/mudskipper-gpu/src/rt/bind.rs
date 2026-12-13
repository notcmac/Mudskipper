//! Binding the host-built structures to the replacement programs and
//! turning them on (`plan-dxr-port.md`, phase 6; ported from larp
//! `larp-gpu\src\draw.rs` and `rt.rs`, GPL-3.0-or-later). AMD cards only,
//! behind `MUD_RT_HOST=1`: with it unset no pipeline has a plan of host ray
//! tracing's (`super::contract::StagePlan`), and nothing here is reached.
//!
//! A bind of a replaced stage (`crate::draw`'s bind, [`stage`]) gives the
//! root views of its plan, after the translation's:
//!
//! - `t<248 + k> space1`: the host top level the title's structure view `k`
//!   names (the view at the table and dword of the plan's
//!   `structure_user`), found by its address (`super::builds::bind`); the
//!   empty top level for an address with none yet. The list holds the top
//!   level, its bottom levels and their copies of positions until it is
//!   reset.
//! - `t252`, the table lists: the view heap's own ([`lists`]), a dword per
//!   slot naming the slot a replacement reads for it, the slot itself or
//!   its raw twin where it has one (`MUD_RAW_VIEWS`).
//! - `t253`, the raw views' shifts: zeros (Mudskipper's raw twins begin at
//!   the title's view), but [`super::contract::SHIFT_STRUCTURE`] at a view
//!   heap slot that shows a built host structure ([`mark`],
//!   `MUD_RT_STRUCTURE_MARK`, on unless `0`; larp-amd 67fafdb: replacements
//!   that pick a structure by a slot a light record names trace only a
//!   marked slot, as tracing any other view removed the device at the
//!   world's first frames).
//! - `u<248 + k>`, the instance array of the top level bound at `t<248 +
//!   k>`; `u252` the counters (the replacements' own statistics, never
//!   read); `u254` the positions' pool.
//!
//! A program that picks structures from the view heap reads the slots the
//! title wrote structure views to. Each such slot is made a real structure
//! view ([`structure_view`]): of the host top level there once the list
//! that first built it has run, else of the empty one; the slots of the
//! title's heap are noted ([`slot_made`]) and shown again at the bind of
//! such a program where what they should show changed, and the list holds
//! what they show ([`heap_slots`]).
//!
//! Nothing draws wrong silently: a draw or dispatch that cannot be bound
//! as its program needs is skipped and counted by reason ([`Skip`]), and so
//! is every draw or dispatch of a program that walks structures with its
//! translation and has no replacement ([`skipped`]): nothing builds the
//! console's structures it would walk. The recorder's line ([`tick`]) says
//! both, with the structures bound.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;

use super::builds::{self, Structure};
use super::contract::StagePlan;

/// Bytes of the counters' buffer (`u252`): the replacements that read
/// positions count from byte 34,000 on (larp's `POSITION_COUNTS_AT`, 16
/// dwords), and a root view has no bounds.
const COUNTS_BYTES: u64 = 64 << 10;

/// Dwords of the table lists and the shifts: every slot of a host view heap
/// and of its raw twins (2^22), as a computed index may name either.
pub(crate) const LIST_DWORDS: u32 = 1 << 22;

/// Why a draw or dispatch of host ray tracing's is skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    /// Its program walks structures with its translation and has no
    /// replacement: nothing builds what it would walk.
    Unreplaced,
    /// The builds do not answer the title's builder (its hooks not placed,
    /// or the builder not set up): no structure to bind.
    NoBuilds,
    /// It reads positions and there is no positions' pool (a card of 10 GB
    /// or less, or the pool could not be made).
    NoPool,
    /// It reads table lists and the bound view heap has none.
    NoLists,
    /// The counters' or the shifts' buffer could not be made.
    NoBuffers,
    /// The replacements are built for the view heap with raw twins
    /// (`MUD_RT_REPLACE_WIDE`) and the bound heap has none: the null slot
    /// they clamp to would lie past its end.
    Layout,
    /// `MUD_RT_SKIP_UNTIL_BUILT=1`: every structure view it traces would
    /// show the empty top level (nothing built there yet).
    Unbuilt,
    /// `MUD_RT_DISPATCH_SKIP` names its program.
    Asked,
}

impl Skip {
    const ALL: [Skip; 8] = [
        Skip::Unreplaced,
        Skip::NoBuilds,
        Skip::NoPool,
        Skip::NoLists,
        Skip::NoBuffers,
        Skip::Layout,
        Skip::Unbuilt,
        Skip::Asked,
    ];

    fn name(self) -> &'static str {
        match self {
            Skip::Unreplaced => "walks without a replacement",
            Skip::NoBuilds => "no builds",
            Skip::NoPool => "no positions pool",
            Skip::NoLists => "no table lists",
            Skip::NoBuffers => "no counters or shifts",
            Skip::Layout => "built for another view heap",
            Skip::Unbuilt => "only the empty top level to trace (MUD_RT_SKIP_UNTIL_BUILT)",
            Skip::Asked => "named by MUD_RT_DISPATCH_SKIP",
        }
    }
}

/// `MUD_RT_SKIP_UNTIL_BUILT` (on by default with host ray tracing since
/// 2026-12-10; `0` turns it off): a replaced program's draw or dispatch is
/// skipped and counted while every structure view it binds would show the
/// empty top level; it runs once one shows a structure the card built.
/// Run R9 of 2026-12-09: with it the replaced programs ran for two minutes
/// on built structures, where without it the card hung in the first frame
/// in which only the empty top level was bound (runs R0-R8). What those
/// draws would have traced has nothing to hit; what they write beside it
/// is not written for those frames (the first frames of a place, before
/// the title's first builds there). Off: they run on the empty top level.
fn skip_until_built() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var_os("MUD_RT_SKIP_UNTIL_BUILT").is_some_and(|v| v == "0");
        tracing::info!(on, "host ray tracing: replaced programs wait for a built structure (MUD_RT_SKIP_UNTIL_BUILT)");
        on
    })
}

/// `MUD_RT_MISS_ONLY=<hash>[,<hash>...]` (a split test, 2026-12-10, the
/// dark ring around the player): the replaced programs named (16 hex digits
/// each) run, with the empty top level (one instance of mask 0) bound for
/// every structure view of their root: every ray they trace there misses,
/// so a shadow pass comes out lit and a gather sees the sky. Unlike
/// `MUD_RT_REPLACE_SKIP` the set of replacements, and with it the shader
/// cache's key, stays as it is: no shader is translated again, and the
/// first load is as fast as any. Structures a program picks from the view
/// heap stay as they are. Like any replaced stage it waits until a top level
/// it would trace is built (`MUD_RT_SKIP_UNTIL_BUILT`; since run Test 13).
/// With `MUD_AB` naming `MUD_RT_MISS_ONLY` the list still comes from this
/// variable, and is used in the phases where the switch is on alone (an A/B
/// of the misses in one launch). Unset: none.
fn miss_only(hash: &str) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let text = std::env::var("MUD_RT_MISS_ONLY").unwrap_or_default();
        let names = program_names(&text);
        if !names.is_empty() {
            tracing::warn!(names = %names.join(","), "host ray tracing: these replaced programs trace the empty top level, every ray a miss (MUD_RT_MISS_ONLY)");
        }
        names
    });
    names.iter().any(|n| n.eq_ignore_ascii_case(hash))
}

/// `MUD_RT_MISS_VIEWS=<hash>:<views>[,<hash>:<views>...]` (a split test,
/// 2026-12-10, the dark ring and the dark shadows): as `MUD_RT_MISS_ONLY`,
/// for the structure views named alone (`<views>` the digits of their
/// numbers, 0 for `t248`, 1 for `t249`, 2 for `t250`): e.g.
/// `a1b20bc47e3c9597:1` makes the distant shadow's far scene miss and keeps
/// its near one. No shader translated again. The views of program `hash`,
/// a bit each; 0 for none.
fn miss_views(hash: &str) -> u32 {
    static NAMED: OnceLock<Vec<(String, u32)>> = OnceLock::new();
    views_named(&NAMED, "MUD_RT_MISS_VIEWS", hash)
}

/// `MUD_RT_MISS_VIEWS_B=<hash>:<views>[,...]` (a split test, 2026-12-13,
/// the black shade and the flicker with `MUD_RT_PARTS=all`): a second list
/// read as [`miss_views`]'s, which `MUD_AB` switches on its own, so that one
/// launch splits two sets of views (with `MUD_RT_MISS_ONLY`, three sets of
/// the light's programs) phase by phase. The views made to miss are those
/// of both lists in force ([`views_missing`]).
fn miss_views_b(hash: &str) -> u32 {
    static NAMED: OnceLock<Vec<(String, u32)>> = OnceLock::new();
    views_named(&NAMED, "MUD_RT_MISS_VIEWS_B", hash)
}

/// The views of program `hash` that variable `var` names (read once into
/// `cell`, said once); 0 for none.
fn views_named(cell: &OnceLock<Vec<(String, u32)>>, var: &str, hash: &str) -> u32 {
    let named = cell.get_or_init(|| {
        let named = parse_miss_views(&std::env::var(var).unwrap_or_default());
        if !named.is_empty() {
            let said: Vec<String> = named.iter().map(|(h, v)| format!("{h}:{v:#b}")).collect();
            tracing::warn!(views = %said.join(","), switch = var, "host ray tracing: these structure views trace the empty top level, every ray a miss");
        }
        named
    });
    named.iter().filter(|(h, _)| h.eq_ignore_ascii_case(hash)).fold(0, |m, (_, v)| m | v)
}

/// The views made to miss from lists of views, each with whether it is in
/// force now (its `MUD_AB` phase, or always where `MUD_AB` does not name
/// it). Pure.
fn views_missing(lists: &[(bool, u32)]) -> u32 {
    lists.iter().filter(|(on, _)| *on).fold(0, |m, (_, v)| m | v)
}

/// The entries of `MUD_RT_MISS_VIEWS`' `text`: each program name (16 hex
/// digits, lower case) with the bits of the view numbers after its colon;
/// anything else is left out. Pure.
fn parse_miss_views(text: &str) -> Vec<(String, u32)> {
    text.split([',', ' ', ';'])
        .filter_map(|entry| {
            let (hash, views) = entry.trim().split_once(':')?;
            let hash = program_names(hash).into_iter().next()?;
            let bits = views.chars().filter_map(|c| c.to_digit(10)).filter(|&d| d < 32).fold(0, |m, d| m | (1 << d));
            (bits != 0).then_some((hash, bits))
        })
        .collect()
}

/// `MUD_RT_DISPATCH_SKIP=<hash>[,<hash>...]` (a split test, 2026-12-09):
/// the replaced programs named (16 hex digits each) are not run, their
/// draws and dispatches skipped and counted. Unlike `MUD_RT_REPLACE_SKIP`
/// the set of replacements stays as it is, and with it the shader cache's
/// key: no shader is translated again. Unset: none.
fn dispatch_skipped(hash: &str) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let text = std::env::var("MUD_RT_DISPATCH_SKIP").unwrap_or_default();
        let names = program_names(&text);
        if !names.is_empty() {
            tracing::warn!(names = %names.join(","), "host ray tracing: these replaced programs are not run (MUD_RT_DISPATCH_SKIP)");
        }
        names
    });
    names.iter().any(|n| n.eq_ignore_ascii_case(hash))
}

/// `MUD_RT_LIST_TYPED=1` (2026-12-10): the table lists (`t252`) name a
/// typed buffer view's own slot, not its raw twin
/// (`descriptor::host`'s `rt_list_typed`): the replacements read such
/// views with typed loads, which through the raw twin give wrong values. Off
/// by default: a replacement that reads such a view as raw bytes reads it
/// unbounded on AMD. Off: every buffer slot names its raw twin, as before.
pub(crate) fn list_typed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_LIST_TYPED"))
}

/// The program names in `text`: words of 16 hex digits, parted by commas,
/// spaces or semicolons, in lower case; anything else is left out.
fn program_names(text: &str) -> Vec<String> {
    text.split([',', ' ', ';'])
        .map(str::trim)
        .filter(|w| w.len() == 16 && w.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Whether `MUD_RT_SKIP_UNTIL_BUILT` skips a stage that traces structure
/// views (`traces`) of which `host` show a structure the card built.
fn unbuilt(on: bool, traces: bool, host: u64) -> bool {
    on && traces && host == 0
}

/// Where the raw twins begin in a view heap the `wide` build of the
/// replacements is for (`MUD_RT_REPLACE_WIDE`; `descriptor::host`'s
/// `RAW_TWINS`): their null slot is the last twin, 2 x this - 1.
const WIDE_TWINS: u32 = 1 << 21;

/// Whether the replacements in use can read the bound view heaps: larp's
/// build any heap (it clamps within 1,000,000 views), the `wide` build only
/// heaps with raw twins from [`WIDE_TWINS`] (its null slot lies past the end
/// of any other).
fn layout_fits(wide: bool, twins_at: u32) -> bool {
    !wide || twins_at == WIDE_TWINS
}

/// The counts since the recorder's last line, and since the start.
struct Counts {
    run: AtomicU64,
    skipped: [AtomicU64; Skip::ALL.len()],
    skipped_all: [AtomicU64; Skip::ALL.len()],
    bound_host: AtomicU64,
    bound_empty: AtomicU64,
    heap_rewritten: AtomicU64,
    /// Of `run`, those of lifted programs (`super::lift`, `MUD_RT_LIFT`).
    lifted: AtomicU64,
}

static COUNTS: Counts = Counts {
    run: AtomicU64::new(0),
    skipped: [const { AtomicU64::new(0) }; Skip::ALL.len()],
    skipped_all: [const { AtomicU64::new(0) }; Skip::ALL.len()],
    bound_host: AtomicU64::new(0),
    bound_empty: AtomicU64::new(0),
    heap_rewritten: AtomicU64::new(0),
    lifted: AtomicU64::new(0),
};

/// Per program (its hash, or a pipeline's name for a skip before the bind),
/// since the recorder's last line: [run, structure views bound to a host top
/// level, to the empty one, skipped].
static BY_PROGRAM: Mutex<Option<HashMap<String, [u64; 4]>>> = Mutex::new(None);

/// Adds `counts` to program `what`'s in [`BY_PROGRAM`]. The first draw or
/// dispatch of each program is also said at once, with what it bound: a
/// hang a moment into the world comes before the recorder's first line.
fn by_program(what: &str, counts: [u64; 4]) {
    static SEEN: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);
    if SEEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(what.to_owned()) {
        let [_, host, empty, skipped] = counts;
        tracing::info!(
            program = what,
            host,
            empty,
            skipped,
            "host ray tracing: the first replaced draw or dispatch of this program: structure views bound to a host top \
             level {host}, to the empty one {empty}; skipped {skipped}"
        );
    }
    let mut by = BY_PROGRAM.lock().unwrap_or_else(|e| e.into_inner());
    let entry = by.get_or_insert_with(HashMap::new).entry(what.to_owned()).or_default();
    for (e, c) in entry.iter_mut().zip(counts) {
        *e += c;
    }
}

/// [`BY_PROGRAM`]'s text for the recorder's line, taken: the `most`
/// programs with the most run and skipped, each `hash run R (host H, empty
/// E), skipped S`.
fn by_program_text(most: usize) -> String {
    let taken = BY_PROGRAM.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let mut all: Vec<(String, [u64; 4])> = taken.into_iter().collect();
    all.sort_by(|a, b| (b.1[0] + b.1[3]).cmp(&(a.1[0] + a.1[3])).then_with(|| a.0.cmp(&b.0)));
    let left = all.len().saturating_sub(most);
    let mut text: Vec<String> = all
        .iter()
        .take(most)
        .map(|(what, [run, host, empty, skipped])| format!("{what} run {run} (host {host}, empty {empty}), skipped {skipped}"))
        .collect();
    if left > 0 {
        text.push(format!("{left} more"));
    }
    text.join("; ")
}

/// A draw or dispatch skipped for `why`: counted, the first of each reason
/// said with its program.
fn skip(why: Skip, what: &str) {
    by_program(what, [0, 0, 0, 1]);
    COUNTS.skipped[why as usize].fetch_add(1, Relaxed);
    if COUNTS.skipped_all[why as usize].fetch_add(1, Relaxed) == 0 {
        tracing::warn!(
            program = what,
            why = why.name(),
            "host ray tracing: a draw or dispatch is skipped (counted on the recorder's line); the first of this reason"
        );
    }
    tick();
}

/// Draws and dispatches skipped for `why` since the start.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn skipped_count(why: Skip) -> u64 {
    COUNTS.skipped_all[why as usize].load(Relaxed)
}

/// Whether a draw or dispatch of `p` is skipped before it is bound: a stage
/// of it walks structures with its translation and has no replacement
/// (`StagePlan::walks_unreplaced`). Counted. One flag with host ray tracing
/// off.
pub(crate) fn skipped(p: &crate::pipeline::host::HostPipeline) -> bool {
    skips(p.rt_skips, &p.name)
}

/// [`skipped`] for a pipeline whose flag is `walks_unreplaced`, named `name`.
fn skips(walks_unreplaced: bool, name: &str) -> bool {
    if !walks_unreplaced {
        return false;
    }
    skip(Skip::Unreplaced, name);
    true
}

/// A root view of ours a bind sets: root parameter, whether it is a UAV
/// (else an SRV), card address.
pub(crate) type RootView = (u32, bool, u64);

/// The root views of a replaced stage of plan `plan` (program `hash`) on
/// `list`, with `heap` the bound view heap and `view` the title address of
/// the view at a table's dword (0 for none); `None` (skipped and counted)
/// where the bind cannot give what the program reads.
pub(crate) fn stage(
    list: &crate::host::HostList,
    plan: &StagePlan,
    hash: &str,
    heap: Option<&crate::descriptor::host::HostHeap>,
    view: &dyn Fn(u8, u32) -> u64,
) -> Option<Vec<RootView>> {
    let _timed = super::spent::time(super::spent::Part::Binds);
    let refuse = |why| {
        skip(why, hash);
        None
    };
    if dispatch_skipped(hash) {
        return refuse(Skip::Asked);
    }
    if builds::empty_gpu().is_none() {
        return refuse(Skip::NoBuilds);
    }
    // (`MUD_VRAM_STEPS`: the first bind of each replacement told.)
    crate::vram_steps::replaced_bound(hash);
    if !layout_fits(super::replace::wide() && !plan.lifted, mudskipper_shader::emit::raw_views()) {
        return refuse(Skip::Layout);
    }
    let lists = match plan.lists {
        Some(_) => match heap.and_then(crate::descriptor::host::HostHeap::rt_lists_gpu) {
            Some(gpu) => Some(gpu),
            None => return refuse(Skip::NoLists),
        },
        None => None,
    };
    let pool = if plan.pool.is_some() || !plan.instances.is_empty() {
        match super::sparse::positions() {
            Some((_, gpu, _)) => Some(gpu),
            None => return refuse(Skip::NoPool),
        }
    } else {
        None
    };
    let (counts, shifts) = if plan.counts.is_some() || plan.shifts.is_some() {
        match buffers() {
            Some(b) => {
                if plan.counts.is_some() && counters_on() {
                    copy_counters(list, b);
                }
                (Some(b.counts_gpu), Some(b.shifts_gpu))
            }
            None => return refuse(Skip::NoBuffers),
        }
    } else {
        (None, None)
    };
    let mut bound = [0u64; 2];
    // (Each list from its variable; with `MUD_AB` naming it, on in its
    // phases alone.)
    let missing = miss_only(hash) && crate::ab::pick("MUD_RT_MISS_ONLY").unwrap_or(true);
    let only = views_missing(&[
        (crate::ab::pick("MUD_RT_MISS_VIEWS").unwrap_or(true), miss_views(hash)),
        (crate::ab::pick("MUD_RT_MISS_VIEWS_B").unwrap_or(true), miss_views_b(hash)),
    ]);
    // Views made to miss (`MUD_RT_MISS_ONLY`, `MUD_RT_MISS_VIEWS`,
    // `MUD_RT_MISS_VIEWS_B`) whose own top level is built.
    let mut built = 0u64;
    let Some(out) = root_views(plan, [lists, shifts, counts, pool], view, |k, name| {
        if builds::top_log_on() {
            builds::note_view(hash, k, name);
        }
        let b = if missing || (only >> k) & 1 != 0 {
            built += u64::from(builds::bind(list, name).is_some_and(|b| b.host));
            builds::bind_empty(list)
        } else {
            builds::bind(list, name)
        };
        if let Some(b) = &b {
            bound[usize::from(!b.host)] += 1;
        }
        b
    }) else {
        return refuse(Skip::NoBuilds);
    };
    // A stage made to miss waits for a built structure as the others do
    // (`MUD_RT_SKIP_UNTIL_BUILT`), counting the top levels it would have
    // traced: run Test 13 (2026-12-10) ran six programs at the empty top
    // level from the first frame on, before anything was built, and lost
    // the card a second later (runs R0-R8 of 2026-12-09 hung the same way).
    if unbuilt(skip_until_built(), !plan.structures.is_empty(), bound[0] + built) {
        return refuse(Skip::Unbuilt);
    }
    by_program(hash, [1, bound[0], bound[1], 0]);
    if plan.heap_structures {
        heap_slots(list);
    }
    COUNTS.run.fetch_add(1, Relaxed);
    if plan.lifted {
        COUNTS.lifted.fetch_add(1, Relaxed);
    }
    tick();
    Some(out)
}

/// The root views of `plan` ([`stage`]): `shared` the card addresses of the
/// table lists, the shifts, the counters and the positions' pool (each
/// given where the plan reads it), `view` the title address of the view at
/// a table's dword, `bind` the top level a title address names (held by
/// the list). `None` where `bind` does not answer.
fn root_views(
    plan: &StagePlan,
    shared: [Option<u64>; 4],
    view: &dyn Fn(u8, u32) -> u64,
    mut bind: impl FnMut(usize, u64) -> Option<builds::Bound>,
) -> Option<Vec<RootView>> {
    let mut out = Vec::with_capacity(plan.structures.len() + plan.instances.len() + 4);
    // Each structure view's top level, and its instance array, from one
    // look-up.
    let mut bound = [None; super::replace::RTAS_VIEWS as usize];
    let ks = plan.structures.iter().chain(&plan.instances).map(|&(k, _)| usize::from(k));
    for k in ks {
        if bound[k].is_some() {
            continue;
        }
        let name = plan.structure_user[k].map_or(0, |(slot, dword)| view(slot, dword));
        let b = bind(k, name)?;
        (if b.host { &COUNTS.bound_host } else { &COUNTS.bound_empty }).fetch_add(1, Relaxed);
        bound[k] = Some(b);
    }
    for &(k, param) in &plan.structures {
        out.push((param, false, bound[usize::from(k)].map_or(0, |b| b.gpu)));
    }
    for &(k, param) in &plan.instances {
        out.push((param, true, bound[usize::from(k)].map_or(0, |b| b.array)));
    }
    let [lists, shifts, counts, pool] = shared;
    for (param, uav, gpu) in [(plan.lists, false, lists), (plan.shifts, false, shifts), (plan.counts, true, counts), (plan.pool, true, pool)] {
        if let (Some(param), Some(gpu)) = (param, gpu) {
            out.push((param, uav, gpu));
        }
    }
    Some(out)
}

/// The buffers every replaced program shares.
struct Buffers {
    /// The counters (`u252`), on the card in unordered access for good.
    counts: super::sparse::Whole,
    counts_gpu: u64,
    /// The shifts (`t253`): [`LIST_DWORDS`] zeros, in memory the card reads,
    /// and the marks of the slots showing a structure ([`mark`]).
    _shifts: ID3D12Resource,
    shifts_gpu: u64,
    /// The shifts' mapping, for [`mark`].
    shifts_at: *mut u32,
    /// A read-back copy of the reflection traces' counters ([`COUNTERS`]),
    /// mapped for good: [`copy_counters`] fills it, [`counters_text`] reads
    /// it.
    readback: Option<ID3D12Resource>,
    readback_at: *const u32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Buffers {}
// SAFETY: as above.
unsafe impl Sync for Buffers {}

/// Where the reflection traces' counters lie in `u252` (larp's
/// `RT_COUNTS_AT`, the same in all six `RaytraceVBuffer` replacements) and
/// how many dwords: for blocks 0 to 3 of sites, at dword 3b the lanes at
/// the block's position test, 3b + 1 those whose hit had a copy of its
/// triangle, 3b + 2 those whose triangle's normal had length 0; dword 12
/// the lanes at the facing test, 13 those passing it. Running totals.
const COUNTERS: (u64, usize) = (34000, 14);

/// A read-back buffer of 256 bytes, mapped (`None` where it cannot be made).
fn readback(device: &ID3D12Device) -> Option<(ID3D12Resource, *const u32)> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..super::sparse::buffer_desc(256) };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer, mapped whole for good.
    unsafe {
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made)
            .ok()?;
        let made = made?;
        let mut at: *mut std::ffi::c_void = std::ptr::null_mut();
        made.Map(0, None, Some(&mut at)).ok()?;
        crate::host::name(&made, || "host ray tracing: the reflection traces' counters, read back".to_owned());
        (!at.is_null()).then_some((made, at.cast_const().cast()))
    }
}

/// `MUD_RT_HEAP_FRESH=1` (a test, off by default, 2026-12-10): each list
/// that runs a replaced stage brings the heap's buffers up to date again
/// (`crate::draw`'s `heap_pass_for_rt`), not only the frame's first list.
/// With `MUD_AB` naming it, on in its phases alone.
pub(crate) fn heap_fresh() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_HEAP_FRESH");
        if on {
            tracing::warn!("host ray tracing: each list with a replaced stage brings the heap's buffers up to date (MUD_RT_HEAP_FRESH)");
        }
        on
    });
    crate::ab::pick("MUD_RT_HEAP_FRESH").unwrap_or(on)
}

/// The heap passes [`heap_fresh`] made since the last line.
static HEAP_FRESH: AtomicU64 = AtomicU64::new(0);

/// Counts a heap pass of [`heap_fresh`].
pub(crate) fn heap_fresh_made() {
    HEAP_FRESH.fetch_add(1, Relaxed);
}

/// The programs not replaced that read title memory by address while host
/// ray tracing runs (they walk the structures, which hold the host's
/// structures there, not the console's), by name: their dispatches since
/// the last line, and whether each was named.
static WALKERS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// Notes a dispatch of program `hash` (`name`) that reads title memory by
/// address and is not replaced: named in a log line the first time.
pub(crate) fn walker(hash: &str, name: &str) {
    let mut w = WALKERS.lock().unwrap_or_else(|e| e.into_inner());
    let map = w.get_or_insert_with(HashMap::new);
    let key = format!("{hash} {name}");
    let n = map.entry(key.clone()).or_default();
    if *n == 0 {
        tracing::warn!(program = %key, "host ray tracing: a program not replaced reads title memory by address (it walks structure memory, which holds the host's structures)");
        *n = 1;
    }
    *n += 1;
}

/// [`WALKERS`] for the recorder's line: each program's dispatches since the
/// last line, taken.
fn walkers_text() -> String {
    let mut w = WALKERS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(map) = w.as_mut() else { return String::new() };
    let mut seen: Vec<String> = map.iter_mut().filter(|(_, n)| **n > 0).map(|(k, n)| format!("{k} {}", std::mem::replace(n, 1) - 1)).collect();
    seen.retain(|s| !s.ends_with(" 0"));
    if seen.is_empty() {
        return String::new();
    }
    seen.sort();
    format!("; programs not replaced reading title memory by address{}: {}", if skip_walkers() { " (dropped, MUD_RT_SKIP_WALKERS)" } else { "" }, seen.join(", "))
}

/// `MUD_RT_SKIP_WALKERS=1` (a test, off by default, 2026-12-10, the
/// flicker of shadows and reflections with host ray tracing on): the
/// dispatches of programs not replaced that read title memory by address
/// ([`walker`]) are dropped. With `MUD_AB` naming it, in its phases alone.
///
/// Also the A/B of the device-removed crash (2026-12-12, play-1797080240):
/// with the default `MUD_RT_PARTS` these are the title's own programs of
/// the parts not traced on the host, which walk the structure memory with
/// their translation (R3 of the render sweep: the irradiance cache's shadow
/// rays and gather, the primary gather, the screen probes, the see-through
/// volume's light, the laser lights' shadows, the particles' collisions).
/// For crash isolation only: their probes and light are not drawn, so they
/// may go stale or black (warned once, when it first drops one).
pub(crate) fn skip_walkers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| crate::switch::on("MUD_RT_SKIP_WALKERS"));
    let skip = crate::ab::pick("MUD_RT_SKIP_WALKERS").unwrap_or(on);
    if skip {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                "MUD_RT_SKIP_WALKERS: a crash-isolation test only: the title's own ray-tracing programs that walk structure memory under host ray tracing are skipped (irradiance cache, primary gather, screen probes, see-through light, laser shadows, particle collision); their probes and light may go stale or black"
            );
        });
    }
    skip
}

/// `MUD_RT_WALKER_ROOTS=1` (a probe, off by default, 2026-12-12, R3 of the
/// render sweep): at each dispatch of a program [`walker`] names, what its
/// walk would read first is read on the CPU, after the dispatch's pages
/// were made ready (`crate::memory::walk_reads`): at the title addresses
/// in its root constants and view addresses, and at every top level's
/// title address (where a walk of the title's begins). The assumption is a
/// root of zeros (no copy of the page, or zero bytes in it): every ray a
/// miss. A non-zero root means the walk reads structure memory, console
/// structures the title streamed or wrote, and light that may change from
/// frame to frame. Said per program every 5 s, and each non-zero root once
/// with its first bytes. Changes nothing the card does.
pub(crate) fn walker_roots_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_RT_WALKER_ROOTS");
        if on {
            tracing::info!("host ray tracing: the roots the title's own walkers read are probed (MUD_RT_WALKER_ROOTS)");
        }
        on
    })
}

/// Per program since the last line: dispatches; of the addresses in its
/// constants and views, and of the top levels' addresses: looked at, with a
/// copy of their page, of those not all zeros.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct RootCounts {
    dispatches: u64,
    named: [u64; 3],
    tops: [u64; 3],
}

impl RootCounts {
    /// Counts `reads` (as `crate::memory::walk_reads` gives them) into
    /// `into` (`named` or `tops`); the addresses read not all zeros.
    fn count(into: &mut [u64; 3], reads: &[(u64, Option<Vec<u8>>)]) -> Vec<u64> {
        let mut nonzero = Vec::new();
        for (at, bytes) in reads {
            into[0] += 1;
            if let Some(bytes) = bytes {
                into[1] += 1;
                if bytes.iter().any(|&b| b != 0) {
                    into[2] += 1;
                    nonzero.push(*at);
                }
            }
        }
        nonzero
    }

    fn text(&self) -> String {
        format!(
            "{} dispatches; addresses in its constants and views {} (a copy {}, not zeros {}); top levels' addresses {} (a copy {}, not zeros {})",
            self.dispatches, self.named[0], self.named[1], self.named[2], self.tops[0], self.tops[1], self.tops[2]
        )
    }
}

struct Roots {
    since: std::time::Instant,
    programs: std::collections::BTreeMap<String, RootCounts>,
    /// Addresses said not to read zeros.
    said: std::collections::HashSet<u64>,
}

static ROOTS: Mutex<Option<Roots>> = Mutex::new(None);

/// The top levels looked at, at most, a dispatch.
const ROOT_TOPS: usize = 64;

/// [`walker_roots_on`] for a dispatch of `program`: `constants` its root
/// constants, `addresses` the title addresses of its views.
pub(crate) fn probe_roots(program: &str, constants: &[u32], addresses: &[u64]) {
    let mut named = crate::memory::constant_addresses(constants);
    named.extend(addresses.iter().copied().filter(|&a| a >= 1 << 32));
    named.sort_unstable();
    named.dedup();
    let named = crate::memory::walk_reads(&named);
    let tops = crate::memory::walk_reads(&builds::top_names(ROOT_TOPS));
    let mut all = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
    let r = all.get_or_insert_with(|| Roots {
        since: std::time::Instant::now(),
        programs: Default::default(),
        said: Default::default(),
    });
    let c = r.programs.entry(program.to_owned()).or_default();
    c.dispatches += 1;
    let mut first = Vec::new();
    for (kind, reads, nonzero) in [
        ("an address in its constants or views", &named, RootCounts::count(&mut c.named, &named)),
        ("a top level's address", &tops, RootCounts::count(&mut c.tops, &tops)),
    ] {
        for at in nonzero {
            if r.said.len() < 4096 && r.said.insert(at) {
                let bytes = reads.iter().find(|(a, _)| *a == at).and_then(|(_, b)| b.as_ref());
                let hex: String = bytes.map_or(String::new(), |b| b.iter().take(32).map(|x| format!("{x:02x}")).collect());
                first.push(format!("{kind} {at:#x}: {hex}"));
            }
        }
    }
    for line in first {
        tracing::warn!(program, "host ray tracing: a walker's root is not zeros (MUD_RT_WALKER_ROOTS): {line}");
    }
    if r.since.elapsed() >= std::time::Duration::from_secs(5) {
        r.since = std::time::Instant::now();
        let lines: Vec<String> = std::mem::take(&mut r.programs).into_iter().map(|(p, c)| format!("{p}: {}", c.text())).collect();
        tracing::info!("host ray tracing: the walkers' roots, last 5 s (MUD_RT_WALKER_ROOTS): {}", lines.join("; "));
    }
}

std::thread_local! {
    /// The tables being made are a replaced stage's ([`rt_tables`]).
    static RT_TABLES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Notes whether the tables this thread makes next are a replaced stage's
/// (`crate::draw`'s tables), for [`note_rt_constant`].
pub(crate) fn rt_tables(on: bool) {
    RT_TABLES.with(|t| t.set(on));
}

/// Where the replaced stages' table constant buffers lie, since the last
/// line: all, read in place (renderer port 5), and of those in place in the
/// title's ported graphics memory (renderer port 1's twin, synced twice a
/// frame); and the top levels' instance lists, all and in ported memory
/// (2026-12-10: the twin holds one version, so a submission may read the
/// bytes of a later one).
static PORTED: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// Counts a constant buffer of `size` bytes at title `address` of the
/// tables being made, read in place or not, when they are a replaced
/// stage's ([`rt_tables`]).
pub(crate) fn note_rt_constant(address: u64, size: u32, in_place: bool) {
    if !RT_TABLES.with(std::cell::Cell::get) {
        return;
    }
    PORTED[0].fetch_add(1, Relaxed);
    late_range(address, u64::from(size), u8::from(in_place));
    #[cfg(feature = "diagnostics")]
    claimed_table(0, address, u64::from(size));
    if in_place {
        PORTED[1].fetch_add(1, Relaxed);
        if crate::port::holds(address, u64::from(size)) {
            PORTED[2].fetch_add(1, Relaxed);
        }
    }
}

/// Counts a buffer view of `len` bytes at title `address` of the tables
/// being made, when they are a replaced stage's ([`rt_tables`]): the
/// records, per-instance data and the like the replacements read;
/// `written` when shaders write through it (unordered access).
pub(crate) fn note_rt_buffer(address: u64, len: u64, written: bool) {
    if !RT_TABLES.with(std::cell::Cell::get) {
        return;
    }
    PORTED[5].fetch_add(1, Relaxed);
    late_range(address, len, 2 + u8::from(written));
    #[cfg(feature = "diagnostics")]
    claimed_table(1 + u8::from(written), address, len);
    if crate::port::holds(address, len) {
        PORTED[6].fetch_add(1, Relaxed);
    }
}

/// `MUD_RT_LATE_PROBE=1` (diagnostic, off by default, 2026-12-10): the title
/// memory a replaced RT stage's tables name (constant buffers and buffer
/// views: records, per-instance data), and the top levels' instance lists,
/// are hashed when their list is submitted, as our copies of them are taken
/// then, and again at the title's next present ([`late_writes_present`]);
/// what changed in between was written after our copy point. Run of 18:19
/// (`MUD_RT_CONTRIB_LOG`): the instance ids change for 98.6% of objects and
/// the contributions for 26.9% from frame to frame, so the records and
/// per-instance data the traces read must be of the top level's very frame.
///
/// Run of 18:48 (standing, 90 s): of the ranges hashed at submission, 36%
/// (21% of the bytes) had changed by the next present. Hence the breakdown
/// ([`late_text`]), hashed by 4 KiB blocks: by kind of range, by stage, in
/// ported memory or not, by the title presents between the tables' making
/// and our submission (none: what is written after our submission is
/// written in the list's own title frame; one or more: the title is that far
/// ahead), whether our shaders' writes landed in the changed pages, and, at
/// a range's next use, whether its bytes then are those found at the present
/// (what was written after our submission was the next use's).
pub(crate) fn late_probe_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_LATE_PROBE"))
}

/// What a range of [`late_probe_on`] is, by its kind number.
const LATE_KINDS: [&str; 5] = [
    "constants copied",
    "constants in place",
    "views read",
    "views written",
    "top levels' instance lists",
];

/// A range noted for [`late_probe_on`].
#[derive(Clone)]
struct LateNote {
    address: u64,
    /// Bytes hashed (at most [`LATE_RANGE_MOST`]).
    len: u64,
    /// Into [`LATE_KINDS`].
    kind: u8,
    /// In ported graphics memory (renderer port 1): read in place.
    ported: bool,
    /// The replaced program whose tables name it.
    program: &'static str,
    /// The title's presents when it was noted (the tables made).
    made: u64,
    /// Its blocks' hashes then (empty where it could not be read).
    at_making: Vec<u64>,
}

std::thread_local! {
    /// The ranges the replaced stage's tables being made name, for
    /// [`rt_tables_done`].
    static LATE_RANGES: std::cell::RefCell<Vec<LateNote>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// At most this many bytes of a range are hashed ([`late_probe_on`]).
const LATE_RANGE_MOST: u64 = 4 << 20;

/// Ranges are hashed by blocks of this many bytes (a page).
const LATE_BLOCK: usize = 4096;

/// The title's presents counted by [`late_writes_present`].
static LATE_PRESENTS: AtomicU64 = AtomicU64::new(0);

/// Notes a range of the tables being made ([`note_rt_constant`],
/// [`note_rt_buffer`]), of kind `kind` ([`LATE_KINDS`]).
fn late_range(address: u64, len: u64, kind: u8) {
    if let Some(note) = late_note(address, len, kind, "") {
        LATE_RANGES.with(|r| r.borrow_mut().push(note));
    }
}

/// A note of `[address, address + len)`, made now; none with the probe off.
fn late_note(address: u64, len: u64, kind: u8, program: &'static str) -> Option<LateNote> {
    if !late_probe_on() || len == 0 {
        return None;
    }
    let len = len.min(LATE_RANGE_MOST);
    Some(LateNote {
        address,
        len,
        kind,
        ported: crate::port::holds(address, len),
        program,
        made: LATE_PRESENTS.load(Relaxed),
        at_making: late_blocks(address, len).unwrap_or_default(),
    })
}

/// A range hashed at a submission, for the next present.
struct LatePending {
    note: LateNote,
    /// The title's presents at the submission.
    submitted: u64,
    /// Its blocks' hashes there.
    blocks: Vec<u64>,
}

/// A range hashed again at a present, for its next use.
struct LateFound {
    /// The title's presents when its tables were made.
    made: u64,
    /// Its blocks' hashes at the present.
    blocks: Vec<u64>,
    /// They differ from those at the submission.
    changed: bool,
}

/// The probe's counts since the line ([`late_text`]).
#[derive(Default)]
struct LateCounts {
    /// Hashed at submission: ranges, bytes; again at a present: ranges,
    /// bytes; changed in between: ranges, bytes (whole ranges); left out
    /// (too many waiting); hashed again at a later submission before the
    /// present and changed by then.
    totals: [u64; 8],
    /// By kind ([`LATE_KINDS`]): ranges at a present, changed, bytes of
    /// changed blocks.
    kinds: [[u64; 3]; 5],
    /// Not in ported memory, in it: ranges, changed, bytes of changed
    /// blocks.
    ported: [[u64; 3]; 2],
    /// By the title's presents between the tables' making and our
    /// submission (0, 1, 2 or more): ranges, changed, bytes of changed
    /// blocks.
    lag: [[u64; 3]; 3],
    /// Bytes of changed blocks, and of them in pages our shaders' writes
    /// landed in during this frame or the last.
    blocks: [u64; 2],
    /// At a range's next use, by the title's presents between its two
    /// makings (0, 1, 2, 3 or more): unchanged after the earlier
    /// submission (uses, of them with the same bytes as at the present),
    /// changed after it (uses, of them with the same bytes as at the
    /// present).
    reuse: [[u64; 4]; 4],
    /// By program: ranges, changed, bytes of changed blocks.
    programs: HashMap<&'static str, [u64; 3]>,
    /// Between the tables' making and our submission (run of 19:42: 85% of
    /// the ranges were copied a present after their making, 15% two or
    /// more, and the title wrote the next use's bytes into 41% of the
    /// latter after our copy; were they written before it too?), by the
    /// title's presents in between (0, 1, 2 or more): ranges, changed,
    /// bytes of changed blocks.
    making: [[u64; 3]; 3],
    /// The same, by kind ([`LATE_KINDS`]).
    making_kinds: [[u64; 3]; 5],
    /// The first changed ranges since the line, in full.
    samples: Vec<String>,
}

/// What the probe holds between submissions and presents.
#[derive(Default)]
struct LateState {
    pending: HashMap<(u64, u64), LatePending>,
    found: HashMap<(u64, u64), LateFound>,
    counts: LateCounts,
}

static LATE_STATE: Mutex<Option<LateState>> = Mutex::new(None);

/// Runs `f` on the probe's state.
fn late_state<T>(f: impl FnOnce(&mut LateState) -> T) -> T {
    let mut state = LATE_STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(state.get_or_insert_with(Default::default))
}

/// The hashes of the title memory `[address, address + len)` by
/// [`LATE_BLOCK`]; `None` where it cannot be read.
fn late_blocks(address: u64, len: u64) -> Option<Vec<u64>> {
    let mut bytes = vec![0u8; len as usize];
    crate::host::read_into(address as *const u8, &mut bytes).then(|| bytes.chunks(LATE_BLOCK).map(late_hash).collect())
}

/// A hash of `bytes`, eight at a time.
fn late_hash(bytes: &[u8]) -> u64 {
    let mut words = bytes.chunks_exact(8);
    let mut h = 0x9e37_79b9_7f4a_7c15u64;
    for word in &mut words {
        let mut w = [0u8; 8];
        w.copy_from_slice(word);
        h = (h ^ u64::from_le_bytes(w)).wrapping_mul(0xff51_afd7_ed55_8ccd).rotate_left(31);
    }
    for &b in words.remainder() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// `MUD_RT_THROTTLE=1` (a test, off by default; A/B-able, 2026-12-10): the
/// title's present waits (at most [`THROTTLE_MOST`]) until the replaced RT
/// stages' tables made in the frame it ends have been copied (their lists
/// submitted by us), so that the title cannot write a later frame's data
/// into what they read before we copy it. Runs of 19:42 (`MUD_RT_LATE_PROBE`):
/// by default 15% of those ranges were copied two or more presents after
/// their tables were made, and by the next present the title had written the
/// next use's bytes into 41% of them (6d7f's views, about 78 MB per 5 s);
/// with `MUD_SUBMIT_FRAMES=0` (each present waits until its whole frame is
/// sent) none, at about 13% of the frame rate. This waits for the lists with
/// replaced stages only, not for the rest of the frame.
fn throttle_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_THROTTLE") || crate::ab::bit("MUD_RT_THROTTLE").is_some())
}

/// Whether presents wait now ([`throttle_asked`]; `MUD_AB` may turn it on and
/// off).
fn throttle_now() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| crate::switch::on("MUD_RT_THROTTLE"));
    crate::ab::pick("MUD_RT_THROTTLE").unwrap_or(on)
}

/// The longest a present waits ([`throttle_asked`]).
const THROTTLE_MOST: std::time::Duration = std::time::Duration::from_millis(50);

/// Replaced stages' tables made and not yet copied, by the title's presents
/// at their making (mod 4), and the signal of a copy.
static THROTTLE: (Mutex<[u64; 4]>, std::sync::Condvar) = (Mutex::new([0; 4]), std::sync::Condvar::new());

/// Since the line: presents that waited, microseconds waited, the longest
/// wait, waits given up at [`THROTTLE_MOST`].
static THROTTLED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A replaced stage's tables made on `list`: counted until the list is
/// submitted ([`throttle_asked`]).
fn throttle_made(list: &crate::host::HostList) {
    if !throttle_asked() {
        return;
    }
    let k = (crate::queue::title_presents() % 4) as usize;
    THROTTLE.0.lock().unwrap_or_else(|e| e.into_inner())[k] += 1;
    list.defer_host(move || {
        let mut n = THROTTLE.0.lock().unwrap_or_else(|e| e.into_inner());
        n[k] = n[k].saturating_sub(1);
        drop(n);
        THROTTLE.1.notify_all();
    });
}

/// At the title's present that makes `frame` presents, once it is in the
/// line: waits until the replaced stages' tables made in the frame it ends
/// are copied ([`throttle_asked`]). Counts left two presents back (lists
/// never submitted) are dropped.
pub(crate) fn rt_throttle(frame: u64) {
    if !throttle_asked() {
        return;
    }
    let k = (frame.wrapping_sub(1) % 4) as usize;
    let mut n = THROTTLE.0.lock().unwrap_or_else(|e| e.into_inner());
    n[((frame + 2) % 4) as usize] = 0;
    if !throttle_now() || n[k] == 0 {
        return;
    }
    let began = std::time::Instant::now();
    let (n, waited) = THROTTLE.1.wait_timeout_while(n, THROTTLE_MOST, |n| n[k] > 0).unwrap_or_else(|e| e.into_inner());
    drop(n);
    let micros = began.elapsed().as_micros() as u64;
    THROTTLED[0].fetch_add(1, Relaxed);
    THROTTLED[1].fetch_add(micros, Relaxed);
    THROTTLED[2].fetch_max(micros, Relaxed);
    if waited.timed_out() {
        THROTTLED[3].fetch_add(1, Relaxed);
    }
}

/// [`THROTTLED`] for the recorder's line, taken; empty with none.
fn throttle_text() -> String {
    let n = THROTTLED.each_ref().map(|a| a.swap(0, Relaxed));
    if !throttle_asked() {
        return String::new();
    }
    format!(
        "; presents held for the replaced stages' copies {} ({:.1} ms in all, the longest {:.1} ms, given up {}) (MUD_RT_THROTTLE{})",
        n[0],
        n[1] as f64 / 1000.0,
        n[2] as f64 / 1000.0,
        n[3],
        if throttle_now() { "" } else { ", off now" }
    )
}

/// After a replaced stage's tables are made on `list`, for the program
/// `applied`: the ranges they name are hashed when the list is submitted
/// ([`late_probe_on`]).
pub(crate) fn rt_tables_done(list: &crate::host::HostList, applied: Option<&super::contract::Applied>) {
    if applied.is_some() {
        throttle_made(list);
    }
    #[cfg(feature = "diagnostics")]
    if claimed_on() {
        let program: &'static str = applied.map_or("", |a| {
            let r: &'static super::replace::Replacement = a.replacement;
            r.hash.as_str()
        });
        for (kind, address, len, _) in CLAIMED_RANGES.with(|r| std::mem::take(&mut *r.borrow_mut())) {
            claimed_note(kind, address, len, program);
        }
    }
    if !late_probe_on() {
        return;
    }
    let mut notes = LATE_RANGES.with(|r| std::mem::take(&mut *r.borrow_mut()));
    if notes.is_empty() {
        return;
    }
    let program: &'static str = match applied {
        Some(a) => {
            let r: &'static super::replace::Replacement = a.replacement;
            r.hash.as_str()
        }
        None => "",
    };
    notes.sort_unstable_by_key(|n| (n.address, n.len));
    notes.dedup_by_key(|n| (n.address, n.len));
    for n in &mut notes {
        n.program = program;
    }
    let notes = Mutex::new(Some(notes));
    list.defer_host(move || {
        if let Some(notes) = notes.lock().unwrap_or_else(|e| e.into_inner()).take() {
            late_submitted(notes);
        }
    });
}

/// A top level's instance list `[at, at + len)` built by `rec`: hashed when
/// its list is submitted ([`late_probe_on`]), as the frame's reference (the
/// instance lists are the frame's, two of them taken in turn).
pub(crate) fn late_instances(rec: &dyn super::work::Rec, at: u64, len: u64) {
    let Some(note) = late_note(at, len, 4, "top level") else { return };
    let notes = Mutex::new(Some(vec![note]));
    rec.at_submit(Box::new(move || {
        if let Some(notes) = notes.lock().unwrap_or_else(|e| e.into_inner()).take() {
            late_submitted(notes);
        }
    }));
}

/// At a submission: `notes` hashed, for the next present.
fn late_submitted(notes: Vec<LateNote>) {
    let submitted = LATE_PRESENTS.load(Relaxed);
    let hashed: Vec<(LateNote, Vec<u64>)> = notes.into_iter().filter_map(|n| late_blocks(n.address, n.len).map(|b| (n, b))).collect();
    late_state(|LateState { pending, found, counts }| {
        for (mut note, blocks) in hashed {
            counts.totals[0] += 1;
            counts.totals[1] += note.len;
            let at_making = std::mem::take(&mut note.at_making);
            if at_making.len() == blocks.len() {
                let changed: Vec<usize> = at_making.iter().zip(&blocks).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
                let bytes: u64 = changed.iter().map(|&i| (note.len - (i * LATE_BLOCK) as u64).min(LATE_BLOCK as u64)).sum();
                let hit = u64::from(!changed.is_empty());
                let lag = submitted.saturating_sub(note.made).min(2) as usize;
                for row in [&mut counts.making[lag], &mut counts.making_kinds[usize::from(note.kind)]] {
                    row[0] += 1;
                    row[1] += hit;
                    row[2] += bytes;
                }
            }
            let key = (note.address, note.len);
            if let Some(last) = found.remove(&key) {
                let since = note.made.saturating_sub(last.made).min(3) as usize;
                let at = if last.changed { 2 } else { 0 };
                counts.reuse[since][at] += 1;
                if last.blocks == blocks {
                    counts.reuse[since][at + 1] += 1;
                }
            }
            if let Some(p) = pending.get_mut(&key) {
                if p.blocks != blocks {
                    counts.totals[7] += 1;
                }
                *p = LatePending { note, submitted, blocks };
            } else if pending.len() >= 65_536 {
                counts.totals[6] += 1;
            } else {
                pending.insert(key, LatePending { note, submitted, blocks });
            }
        }
    });
}

/// At each title present: the ranges hashed at submissions before it are
/// hashed again and compared ([`late_probe_on`]).
pub(crate) fn late_writes_present() {
    if !late_probe_on() {
        return;
    }
    let frame = LATE_PRESENTS.fetch_add(1, Relaxed) + 1;
    let due: Vec<LatePending> = late_state(|s| {
        let keys: Vec<(u64, u64)> = s.pending.iter().filter(|(_, p)| p.submitted < frame).map(|(&k, _)| k).collect();
        keys.into_iter().filter_map(|k| s.pending.remove(&k)).collect()
    });
    let now: Vec<Option<Vec<u64>>> = due.iter().map(|p| late_blocks(p.note.address, p.note.len)).collect();
    late_state(|LateState { found, counts, .. }| {
        for (p, now) in due.into_iter().zip(now) {
            let Some(now) = now else { continue };
            let n = &p.note;
            let changed: Vec<usize> = now.iter().zip(&p.blocks).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i).collect();
            let block_bytes = |i: usize| (n.len - (i * LATE_BLOCK) as u64).min(LATE_BLOCK as u64);
            let bytes: u64 = changed.iter().map(|&i| block_bytes(i)).sum();
            let landed: u64 = changed
                .iter()
                .filter(|&&i| crate::watch::landed_lately(n.address as usize + i * LATE_BLOCK, block_bytes(i) as usize, 1))
                .map(|&i| block_bytes(i))
                .sum();
            let hit = u64::from(!changed.is_empty());
            let lag = p.submitted.saturating_sub(n.made).min(2) as usize;
            counts.totals[2] += 1;
            counts.totals[3] += n.len;
            counts.totals[4] += hit;
            counts.totals[5] += hit * n.len;
            for row in [&mut counts.kinds[usize::from(n.kind)], &mut counts.ported[usize::from(n.ported)], &mut counts.lag[lag]] {
                row[0] += 1;
                row[1] += hit;
                row[2] += bytes;
            }
            let program = counts.programs.entry(n.program).or_default();
            program[0] += 1;
            program[1] += hit;
            program[2] += bytes;
            counts.blocks[0] += bytes;
            counts.blocks[1] += landed;
            if let (Some(&first), Some(&last)) = (changed.first(), changed.last())
                && counts.samples.len() < 8
            {
                counts.samples.push(format!(
                    "{:#x} {} KB, {} of {}{}: blocks changed {} of {} (from +{} KB to +{} KB), presents at making {} and submission {}, landed in {} KB",
                    n.address,
                    n.len >> 10,
                    LATE_KINDS[usize::from(n.kind)],
                    if n.program.is_empty() { "?" } else { n.program },
                    if n.ported { ", ported" } else { "" },
                    changed.len(),
                    now.len(),
                    (first * LATE_BLOCK) >> 10,
                    ((last + 1) * LATE_BLOCK) >> 10,
                    n.made,
                    p.submitted,
                    landed >> 10
                ));
            }
            if found.len() > 131_072 {
                found.clear();
            }
            found.insert((n.address, n.len), LateFound { made: n.made, blocks: now, changed: hit == 1 });
        }
    });
}

/// One row of the breakdown ([`late_text`]): changed of ranges, and the
/// bytes of their changed blocks.
fn late_row(name: &str, r: &[u64; 3]) -> String {
    format!("{name} {} of {} ({:.1} MB)", r[1], r[0], r[2] as f64 / (1 << 20) as f64)
}

/// The probe's counts for the recorder's line, taken; empty with none. The
/// breakdown goes on a line of its own.
fn late_text() -> String {
    let Some(c) = LATE_STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|s| std::mem::take(&mut s.counts)) else {
        return String::new();
    };
    let t = c.totals;
    if t[0] == 0 && t[2] == 0 {
        return String::new();
    }
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let kinds: Vec<String> = LATE_KINDS.iter().zip(&c.kinds).filter(|(_, r)| r[0] > 0).map(|(&name, r)| late_row(name, r)).collect();
    let lags: Vec<String> = ["none", "one", "two or more"].iter().zip(&c.lag).filter(|(_, r)| r[0] > 0).map(|(&name, r)| late_row(name, r)).collect();
    let making: Vec<String> = ["none", "one", "two or more"].iter().zip(&c.making).filter(|(_, r)| r[0] > 0).map(|(&name, r)| late_row(name, r)).collect();
    let making_kinds: Vec<String> = LATE_KINDS.iter().zip(&c.making_kinds).filter(|(_, r)| r[0] > 0).map(|(&name, r)| late_row(name, r)).collect();
    let reuse: Vec<String> = c
        .reuse
        .iter()
        .enumerate()
        .filter(|(_, r)| r.iter().any(|&v| v > 0))
        .map(|(k, r)| {
            format!(
                "{}: changed after our submission {} (bytes then as at the present {}), unchanged {} (as at the present {})",
                if k == 3 { "3 or more".to_string() } else { k.to_string() },
                r[2],
                r[3],
                r[0],
                r[1]
            )
        })
        .collect();
    let mut programs: Vec<(&'static str, [u64; 3])> = c.programs.into_iter().collect();
    programs.sort_by(|a, b| b.1[2].cmp(&a.1[2]).then_with(|| a.0.cmp(b.0)));
    let programs: Vec<String> = programs.iter().take(10).map(|(name, r)| late_row(if name.is_empty() { "?" } else { name }, r)).collect();
    tracing::info!(
        "RT late writes (MUD_RT_LATE_PROBE), changed between our submission and the next present: by kind: {}; {}, {}; by the title's presents between the tables' making and our submission: {}; changed blocks {:.1} MB, of them in pages our shaders' writes landed in lately {:.1} MB; changed again between two of our submissions before a present {}; at a range's next use, by the title's presents between its makings: {}; by program: {}; first changed: {}; changed between the tables' making and our submission, by the title's presents in between: {}; by kind: {}",
        kinds.join(", "),
        late_row("not ported", &c.ported[0]),
        late_row("ported", &c.ported[1]),
        lags.join(", "),
        mb(c.blocks[0]),
        mb(c.blocks[1]),
        t[7],
        reuse.join("; "),
        programs.join(", "),
        c.samples.join("; "),
        making.join(", "),
        making_kinds.join(", ")
    );
    format!(
        "; RT stages' table ranges hashed at submission {} ({:.1} MB), again at the next present {} ({:.1} MB), changed in between {} ({:.1} MB){} (MUD_RT_LATE_PROBE)",
        t[0],
        mb(t[1]),
        t[2],
        mb(t[3]),
        t[4],
        mb(t[5]),
        if t[6] > 0 { format!(", {} left out", t[6]) } else { String::new() }
    )
}

/// `MUD_RT_CLAIMED=1` (diagnostics builds; off by default, 2026-12-10):
/// which of the ranges host ray tracing reads lie in buffers `MUD_HOME_GPU`
/// claims (their shader writes stay on the card and never reach title
/// memory; refreshes may put the title's older bytes over them). Test 32
/// (play-1796943711, `MUD_HOME_GPU=0`): the reflections' pop-in ended. By
/// kind: the replaced stages' table constant buffers, views read, views
/// written, the top levels' instance lists, the builds' sources (positions
/// and indices, `work::TitleRec::source`); and the claimed ranges read most,
/// with the program whose tables named them.
#[cfg(feature = "diagnostics")]
pub(crate) fn claimed_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_RT_CLAIMED"))
}

/// [`claimed_on`]'s kinds.
#[cfg(feature = "diagnostics")]
const CLAIMED_KINDS: [&str; 5] = ["table constants", "views read", "views written", "instance lists", "build sources"];

/// [`claimed_on`]'s counts since the line: ranges looked at, of them in a
/// claim, by kind; and the claimed ranges by (kind, address, bytes): reads
/// and the program.
#[cfg(feature = "diagnostics")]
static CLAIMED: Mutex<Option<([[u64; 2]; 5], HashMap<(u8, u64, u64), (u64, &'static str)>)>> = Mutex::new(None);

#[cfg(feature = "diagnostics")]
std::thread_local! {
    /// The claimed ranges the replaced stage's tables being made name, for
    /// [`rt_tables_done`] (which knows the program).
    static CLAIMED_RANGES: std::cell::RefCell<Vec<(u8, u64, u64, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A range of kind `kind` ([`CLAIMED_KINDS`]) that host ray tracing reads:
/// counted, and whether it lies in a claim.
#[cfg(feature = "diagnostics")]
fn claimed_check(kind: u8, address: u64, len: u64) -> bool {
    let claimed = crate::home::claimed_at(address as usize) || (len > 1 && crate::home::claimed_at((address + len - 1) as usize));
    let mut c = CLAIMED.lock().unwrap_or_else(|e| e.into_inner());
    let (n, _) = c.get_or_insert_with(Default::default);
    n[usize::from(kind)][0] += 1;
    n[usize::from(kind)][1] += u64::from(claimed);
    claimed
}

/// A claimed range read by `program` ([`claimed_on`]).
#[cfg(feature = "diagnostics")]
fn claimed_note(kind: u8, address: u64, len: u64, program: &'static str) {
    let mut c = CLAIMED.lock().unwrap_or_else(|e| e.into_inner());
    let (_, ranges) = c.get_or_insert_with(Default::default);
    if ranges.len() < 4096 || ranges.contains_key(&(kind, address, len)) {
        let e = ranges.entry((kind, address, len)).or_insert((0, program));
        e.0 += 1;
    }
}

/// A range of the replaced stage's tables being made ([`note_rt_constant`],
/// [`note_rt_buffer`]).
#[cfg(feature = "diagnostics")]
fn claimed_table(kind: u8, address: u64, len: u64) {
    if claimed_on() && claimed_check(kind, address, len) {
        CLAIMED_RANGES.with(|r| r.borrow_mut().push((kind, address, len, true)));
    }
}

/// A source the builds read ([`work::TitleRec::source`]).
#[cfg(feature = "diagnostics")]
pub(crate) fn claimed_source(at: u64, len: u64) {
    if claimed_on() && claimed_check(4, at, len) {
        claimed_note(4, at, len, "build");
    }
}

/// [`CLAIMED`] for the recorder's line, taken; empty with none.
#[cfg(feature = "diagnostics")]
fn claimed_text() -> String {
    let Some((n, ranges)) = CLAIMED.lock().unwrap_or_else(|e| e.into_inner()).take() else { return String::new() };
    let kinds: Vec<String> = CLAIMED_KINDS.iter().zip(&n).filter(|(_, r)| r[0] > 0).map(|(k, r)| format!("{k} {} of {}", r[1], r[0])).collect();
    let mut most: Vec<((u8, u64, u64), (u64, &'static str))> = ranges.into_iter().collect();
    most.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
    let most: Vec<String> = most
        .iter()
        .take(12)
        .map(|((kind, at, len), (reads, program))| format!("{at:#x} {len} B {} of {} x{reads}", CLAIMED_KINDS[usize::from(*kind)], if program.is_empty() { "?" } else { program }))
        .collect();
    format!("; ranges host ray tracing reads in buffers MUD_HOME_GPU claims (MUD_RT_CLAIMED): {}; read most: {}", kinds.join(", "), most.join("; "))
}

/// `MUD_RT_CBV_COPY=1` (a test, off by default, 2026-12-10): the constant
/// buffers of a replaced RT stage's tables that lie in ported graphics
/// memory (renderer port 1's twin, which holds one version: run of 17:27,
/// 52% of those constant buffers read in place there, `MUD_TWIN_DIFFS` 219
/// pages a submission differing from what it should read) are copied at
/// the list's submission, as the tables that do not keep their slots are,
/// instead of read in place from the twin. Only while the tables being
/// made are a replaced stage's ([`rt_tables`]). With `MUD_AB` naming it, on
/// in its phases alone.
pub(crate) fn rt_cbv_copy() -> bool {
    if !RT_TABLES.with(std::cell::Cell::get) {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| crate::switch::on("MUD_RT_CBV_COPY"));
    crate::ab::pick("MUD_RT_CBV_COPY").unwrap_or(on)
}

/// Counts a top level's instance list of `len` bytes at title `at`.
pub(crate) fn note_instances(at: u64, len: u64) {
    #[cfg(feature = "diagnostics")]
    if claimed_on() && claimed_check(3, at, len) {
        claimed_note(3, at, len, "top level");
    }
    PORTED[3].fetch_add(1, Relaxed);
    if crate::port::holds(at, len) {
        PORTED[4].fetch_add(1, Relaxed);
    }
}

/// [`PORTED`] for the recorder's line, taken; empty with nothing counted.
fn ported_text() -> String {
    let n = PORTED.each_ref().map(|a| a.swap(0, Relaxed));
    if n.iter().all(|&v| v == 0) {
        return String::new();
    }
    format!(
        "; replaced stages' table constant buffers {} (read in place {}, of them in ported graphics memory {}), table buffer views {} (in ported graphics memory {}); top levels' instance lists {} (in ported graphics memory {})",
        n[0], n[1], n[2], n[5], n[6], n[3], n[4]
    )
}

/// `MUD_RT_COUNTERS` (on unless `0`, 2026-12-10): the reflection traces'
/// counters are copied back once a second for the recorder's line
/// ([`copy_counters`]). `0`: never copied (nothing recorded for them).
fn counters_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_RT_COUNTERS").is_none_or(|v| v != "0"))
}

/// Copies the reflection traces' counters ([`COUNTERS`]) to `b`'s read-back
/// buffer on `list`, at most once a second (a stage that binds them is
/// about to run there). The counters are in unordered access for good: the
/// copy takes them to a copy source and back.
fn copy_counters(list: &crate::host::HostList, b: &Buffers) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let Some(readback) = b.readback.as_ref() else { return };
    {
        let Ok(mut last) = LAST.try_lock() else { return };
        let now = std::time::Instant::now();
        if last.is_some_and(|t| now - t < std::time::Duration::from_secs(1)) {
            return;
        }
        *last = Some(now);
    }
    let counts = b.counts.resource();
    use crate::host::transition;
    // SAFETY: an open list; both buffers are ours and alive for the run;
    // the counters go back to unordered access, as every list takes them.
    unsafe {
        list.list.ResourceBarrier(&[transition(counts, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.list.CopyBufferRegion(readback, 0, counts, COUNTERS.0, 4 * COUNTERS.1 as u64);
        list.list.ResourceBarrier(&[transition(counts, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
    }
}

/// The reflection traces' counters for the recorder's line: what they
/// added since the last line, as the last copy read back has them; empty
/// with nothing added.
fn counters_text() -> String {
    static BEFORE: Mutex<[u32; COUNTERS.1]> = Mutex::new([0; COUNTERS.1]);
    let Some(b) = MADE_BUFFERS.get().and_then(Option::as_ref) else { return String::new() };
    if b.readback_at.is_null() {
        return String::new();
    }
    // SAFETY: the mapping of a live read-back buffer of 256 bytes; the
    // card may be writing it (a torn count is a count of a second).
    let now: [u32; COUNTERS.1] = std::array::from_fn(|k| unsafe { b.readback_at.add(k).read_volatile() });
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    let d: [u32; COUNTERS.1] = std::array::from_fn(|k| now[k].wrapping_sub(before[k]));
    *before = now;
    if d.iter().all(|&v| v == 0) {
        return String::new();
    }
    let blocks: Vec<String> = (0..4).map(|b| format!("{} {}/{}/{}", b, d[3 * b], d[3 * b + 1], d[3 * b + 2])).collect();
    format!(
        "; reflection traces' lanes (u252; by site block: at the position test/with a copy of the hit triangle/its normal 0): {}; at the facing test {}, passing {}",
        blocks.join(", "),
        d[12],
        d[13]
    )
}

/// The shared buffers once made ([`buffers`]).
static MADE_BUFFERS: OnceLock<Option<Buffers>> = OnceLock::new();

/// The shared buffers, made at the first bind that needs them; `None`
/// (said) where they cannot be.
fn buffers() -> Option<&'static Buffers> {
    MADE_BUFFERS.get_or_init(|| {
        let made = (|| {
            let host = crate::host::host()?;
            let counts = super::sparse::Whole::new(
                &host.device,
                COUNTS_BYTES,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                super::sparse::Class::Work,
            )?;
            crate::host::name(counts.resource(), || "host ray tracing: the replacements' counters".to_owned());
            let bytes = u64::from(LIST_DWORDS) * 4;
            let (shifts, data) = host.gpu_upload_buffer(bytes).or_else(|| host.upload_buffer(bytes))?;
            // SAFETY: the buffer's whole mapping; a live buffer.
            let (counts_gpu, shifts_gpu) = unsafe {
                std::ptr::write_bytes(data, 0, bytes as usize);
                (counts.resource().GetGPUVirtualAddress(), shifts.GetGPUVirtualAddress())
            };
            crate::host::name(&shifts, || "host ray tracing: raw views' shifts (zeros)".to_owned());
            let (readback, readback_at) = readback(&host.device).map_or((None, std::ptr::null()), |(r, at)| (Some(r), at));
            Some(Buffers {
                counts,
                counts_gpu,
                _shifts: shifts,
                shifts_gpu,
                shifts_at: data.cast(),
                readback,
                readback_at,
            })
        })();
        if made.is_none() {
            tracing::warn!("host ray tracing: the replacements' counters or shifts could not be made; their programs are skipped");
        }
        made
    })
    .as_ref()
}

/// Whether the structure mark is written (`MUD_RT_STRUCTURE_MARK`; on
/// unless `0` or `off`, read once). Only reached with host ray tracing on.
fn marks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("MUD_RT_STRUCTURE_MARK").is_ok_and(|v| matches!(v.trim(), "0" | "off"));
        tracing::info!(on, "host ray tracing: structure slots marked in the shifts (MUD_RT_STRUCTURE_MARK)");
        on
    })
}

/// The shifts' dword for view heap slot `index`: [`SHIFT_STRUCTURE`] where
/// it shows a built structure (`structure`), 0 otherwise.
///
/// [`SHIFT_STRUCTURE`]: super::contract::SHIFT_STRUCTURE
fn shift_of(structure: bool) -> u32 {
    if structure { super::contract::SHIFT_STRUCTURE } else { 0 }
}

/// Marks view heap slot `index` in the shifts (`t253`) as showing a built
/// structure or not ([`shift_of`]). The dword is written before any list
/// that reads the slot is submitted; a slot past the table is left alone.
fn mark(index: u32, structure: bool) {
    if index >= LIST_DWORDS || !marks() {
        return;
    }
    let Some(b) = buffers() else { return };
    // SAFETY: `index` is within the mapping's LIST_DWORDS dwords, which live
    // as long as the buffers (for the run); a dword store.
    unsafe { b.shifts_at.add(index as usize).write_volatile(shift_of(structure)) };
}

// ---- the view heap's structure views ----

/// `D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE`, as a view's
/// description words hold it.
const STRUCTURE: u32 = D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE.0 as u32;

/// The title address of the top level a view's description (`desc`, the
/// title's words) names, if it is a structure view.
fn named(desc: Option<&[u32; 10]>) -> Option<u64> {
    let d = desc.filter(|d| d[1] == STRUCTURE)?;
    Some(u64::from(d[4]) | u64::from(d[5]) << 32)
}

/// Writes a structure view of the top level at `gpu` at `at`.
fn write_view(gpu: u64, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> bool {
    let Some(host) = crate::host::host() else { return false };
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV { Location: gpu },
        },
    };
    // SAFETY: a slot of a heap of ours; a structure view names no resource.
    unsafe { host.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), at) };
    true
}

/// For a view of the title's being made at `at` (`crate::descriptor::host`):
/// with host ray tracing on and `desc` a structure view's, a real structure
/// view of what the slot is to show ([`builds::shown`]), and whether it was
/// made (`false`: the builds do not answer, the slot is made null). `None`
/// for any other view, or with host ray tracing off: one flag.
pub(crate) fn structure_view(desc: Option<&[u32; 10]>, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<bool> {
    if !super::contract::on() {
        return None;
    }
    let name = named(desc)?;
    let _timed = super::spent::time(super::spent::Part::StructureViews);
    Some(builds::shown(name).is_some_and(|(gpu, _)| write_view(gpu, at)))
}

/// A slot of the title's view heap showing a structure view.
struct Shown {
    /// The heap, held so no other heap is made where it was.
    _heap: ID3D12DescriptorHeap,
    /// The slot's descriptor, and its index in the heap (its shifts dword).
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    index: u32,
    /// The title's record at the slot (its handle and key), to tell that the
    /// title wrote another view there since.
    handle: u64,
    key: u64,
    /// The title address of the top level it names, the card address it
    /// shows and the structure, held.
    name: u64,
    gpu: u64,
    held: Option<Arc<Structure>>,
}

// SAFETY: D3D12 objects are free-threaded; the handle is a plain address.
unsafe impl Send for Shown {}

/// The slots showing structure views, by the slot's descriptor address.
static SHOWN: Mutex<Option<HashMap<usize, Shown>>> = Mutex::new(None);

/// By slot index, how many heaps' slots there are noted in [`SHOWN`]. A
/// slot made again with another view where none is has nothing in
/// [`SHOWN`] and a shifts dword of 0 (an entry let go of clears it when the
/// last goes, [`forget_slot`]), so it takes no lock and writes nothing:
/// every view the title's heaps make came through [`SHOWN`]'s lock, under
/// the heap slot's own, before (2026-12-10, translation 2.5 times slower per
/// call with host ray tracing). A bit a slot never cleared did not do: the
/// title writes its structure views into slots of passing tables, and run
/// P1 still came here 3,700 to 16,600 times a frame (3 slots noted, 1 to 7
/// ms on the translators a frame). Indices past it take the lock as before.
static NOTED: [AtomicU8; LIST_DWORDS as usize] = [const { AtomicU8::new(0) }; LIST_DWORDS as usize];

/// Noted slots looked at by binds since the last line ([`heap_slots`]).
static SHOWN_LOOKED: AtomicU64 = AtomicU64::new(0);

/// A slot at `index` came into [`SHOWN`] ([`NOTED`]; at most 255 a slot).
fn note_slot(index: u32) {
    if let Some(n) = NOTED.get(index as usize) {
        let _ = n.fetch_update(Relaxed, Relaxed, |n| n.checked_add(1));
    }
}

/// A slot at `index` left [`SHOWN`]: whether it was the last there.
fn forget_slot(index: u32) -> bool {
    NOTED.get(index as usize).is_some_and(|n| n.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)) == Ok(1))
}

/// Whether slot `index` may have something in [`SHOWN`] or a non-zero
/// shifts dword: some noted there, or any index past [`NOTED`].
fn maybe_noted(index: u32) -> bool {
    NOTED.get(index as usize).is_none_or(|n| n.load(Relaxed) != 0)
}

/// Slot `index` (`at`) of the title's view heap `heap` was made from the
/// title's record at `handle` (key `key`, as `HostHeap::mirror` names it)
/// showing `view`: noted if it is a structure view, let go of otherwise,
/// and marked in the shifts as showing a built structure or not ([`mark`]).
/// Called with host ray tracing on only.
pub(crate) fn slot_made(
    view: &crate::descriptor::View,
    heap: &ID3D12DescriptorHeap,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    index: u32,
    handle: u64,
    key: u64,
) {
    let name = match view {
        crate::descriptor::View::Shader(_, desc) => named(desc.as_ref()),
        _ => None,
    };
    // (Nothing noted at this index ever: nothing to let go of.)
    if name.is_none() && !maybe_noted(index) {
        return;
    }
    let _timed = super::spent::time(super::spent::Part::SlotViews);
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let map = shown.get_or_insert_with(HashMap::new);
    match name {
        Some(name) => {
            let (gpu, held) = builds::shown(name).unwrap_or((0, None));
            // (Written again: a slot made from this thread's cache of made
            // views shows what the view showed when the cache made it.)
            let built = gpu != 0 && write_view(gpu, at);
            mark(index, built);
            if map.insert(at.ptr, Shown { _heap: heap.clone(), at, index, handle, key, name, gpu, held }).is_none() {
                note_slot(index);
            }
        }
        None => {
            mark(index, false);
            if map.remove(&at.ptr).is_some() {
                forget_slot(index);
            }
        }
    }
}

/// The record key at the title's descriptor `handle` (as
/// `HostHeap::mirror` reads it), if it can be read.
fn key_at(handle: u64) -> Option<u64> {
    let mut words = [0u8; 12];
    if !crate::host::read_into(handle as *const u8, &mut words) {
        return None;
    }
    let i = u32::from_le_bytes(words[4..8].try_into().ok()?);
    let generation = u32::from_le_bytes(words[8..12].try_into().ok()?);
    Some(u64::from(generation) << 32 | u64::from(i))
}

/// At a bind of a program that picks structures from the view heap: each
/// noted slot whose title record is still the one it was made from shows
/// what it is to show now (made again where that changed: the top level's
/// first build ran, or it ended), and `list` holds what every slot shows
/// until it is reset. The others are let go of (their slots are made again
/// from the title's new records when read).
///
/// The title's records and the builds are looked at outside [`SHOWN`]'s
/// lock, which every structure view made takes ([`slot_made`]), the builds'
/// under one lock of theirs; a slot made again meanwhile is left as it was
/// made, and held.
fn heap_slots(list: &crate::host::HostList) {
    let _timed = super::spent::time(super::spent::Part::HeapSlots);
    // The noted slots: where, the record they were made from, what they name.
    let noted: Vec<(usize, u64, u64, u64)> = {
        let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        let Some(map) = shown.as_ref() else { return };
        map.iter().map(|(&at, s)| (at, s.handle, s.key, s.name)).collect()
    };
    SHOWN_LOOKED.fetch_add(noted.len() as u64, Relaxed);
    if noted.is_empty() {
        return;
    }
    let names: Vec<u64> = noted.iter().map(|n| n.3).collect();
    let Some(now) = builds::shown_all(&names) else { return };
    // (The title wrote another view there since: let go of.)
    let stale: Vec<bool> = noted.iter().map(|&(_, handle, key, _)| key_at(handle) != Some(key)).collect();
    let mut held: Vec<Arc<Structure>> = Vec::new();
    {
        let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        let Some(map) = shown.as_mut() else { return };
        for ((&(at, handle, key, _), (gpu, now)), stale) in noted.iter().zip(now).zip(stale) {
            let Some(s) = map.get_mut(&at) else { continue };
            if s.handle != handle || s.key != key {
                held.extend(s.held.clone());
                continue;
            }
            if stale {
                // (The last noted at that index: its shifts dword as a slot
                // made again with another view leaves it.)
                if let Some(gone) = map.remove(&at)
                    && forget_slot(gone.index)
                {
                    mark(gone.index, false);
                }
                continue;
            }
            if gpu != s.gpu && write_view(gpu, s.at) {
                s.gpu = gpu;
                mark(s.index, gpu != 0);
                COUNTS.heap_rewritten.fetch_add(1, Relaxed);
            }
            s.held = now;
            held.extend(s.held.clone());
        }
    }
    if !held.is_empty() {
        list.defer_host(move || {
            let _ = &held;
        });
    }
}

// ---- the recorder ----

/// The recorder's line: every second while F2 records, else every five.
fn tick() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let recording = crate::overlay::record::recording();
    let every = std::time::Duration::from_secs(if recording { 1 } else { 5 });
    {
        let Ok(mut last) = LAST.try_lock() else { return };
        let now = std::time::Instant::now();
        match *last {
            Some(t) if now - t < every => return,
            None => {
                *last = Some(now);
                return;
            }
            _ => *last = Some(now),
        }
    }
    let text = line();
    if recording {
        crate::overlay::recording_line(&format!("RT {text}"));
    }
    tracing::info!("{text}");
}

/// The line's text, its counts taken.
fn line() -> String {
    let take = |a: &AtomicU64| a.swap(0, Relaxed);
    let skips: Vec<String> = Skip::ALL
        .iter()
        .filter_map(|&why| {
            let n = take(&COUNTS.skipped[why as usize]);
            (n > 0).then(|| format!("{} {n}", why.name()))
        })
        .collect();
    let skipped: u64 = skips.iter().filter_map(|s| s.rsplit(' ').next()?.parse::<u64>().ok()).sum();
    // (Only while `MUD_RT_LIFT` is on: the line is as before with it off.)
    let lifted = take(&COUNTS.lifted);
    let lifted = if super::lift::on() { format!("; lifted programs run {lifted}") } else { String::new() };
    // Why the empty top level was bound: none built there, its build not
    // run yet (`MUD_RT_BIND_RAN`), every bind (`MUD_RT_BIND_EMPTY`).
    let [none, unran, forced] = builds::empty_why();
    let by = by_program_text(8);
    let by = if by.is_empty() { String::new() } else { format!("; by program: {by}") };
    let counters = format!("{}{}{}{}{}", counters_text(), walkers_text(), ported_text(), late_text(), throttle_text());
    #[cfg(feature = "diagnostics")]
    let counters = format!("{counters}{}", claimed_text());
    let fresh = HEAP_FRESH.swap(0, Relaxed);
    let counters = if fresh > 0 { format!("{counters}; heap passes on lists with a replaced stage {fresh} (MUD_RT_HEAP_FRESH)") } else { counters };
    format!(
        "host traced: replaced draws and dispatches run {}, skipped {skipped} [{}]; structures bound {} host, {} empty \
         (none built {none}, build not run {unran}, forced {forced}); heap slots shown again {} (slots noted {}, looked at {}){lifted}{by}{counters}",
        take(&COUNTS.run),
        skips.join(", "),
        take(&COUNTS.bound_host),
        take(&COUNTS.bound_empty),
        take(&COUNTS.heap_rewritten),
        SHOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, HashMap::len),
        take(&SHOWN_LOOKED),
    )
}

#[cfg(test)]
mod tests;
