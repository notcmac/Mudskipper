//! Which processors our own threads run on, where a processor has two kinds
//! of cores. `cpu_sets` and `keep_on_fast_cores` are fxceless/victory-fork's
//! (`framelog.rs`, commit 0b0074e0, GPL-3.0-or-later, as this).

/// The system's processor sets of group 0: each one's id, its efficiency
/// class (higher is faster) and its core (which two of them may share).
fn cpu_sets() -> Vec<(u32, u8, u8)> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the records.
    let ok = unsafe { GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), bytes, &mut bytes, GetCurrentProcess(), 0) };
    let mut sets = Vec::new();
    let mut at = 0usize;
    while ok != 0 && at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes as usize {
        // SAFETY: a record inside the buffer; each says its own size.
        let info = unsafe { &*(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_CPU_SET_INFORMATION>()) };
        if info.Size == 0 {
            break;
        }
        // SAFETY: the record's type is CpuSet (the only one there is).
        let set = unsafe { &info.Anonymous.CpuSet };
        if set.Group == 0 {
            sets.push((set.Id, set.EfficiencyClass, set.CoreIndex));
        }
        at += info.Size as usize;
    }
    sets
}

/// The processor's cores and logical processors of group 0 (`None`: not
/// known), for the launcher's Home screen (`crate::maker::pc`).
pub(crate) fn cores_and_threads() -> Option<(usize, usize)> {
    let sets = cpu_sets();
    let mut cores: Vec<u8> = sets.iter().map(|s| s.2).collect();
    cores.sort_unstable();
    cores.dedup();
    (!sets.is_empty()).then_some((cores.len(), sets.len()))
}

/// The bytes of the last-level cache each processor set of group 0 shares,
/// and the mask of the logical processors that share it (its core complex on
/// a Ryzen), by set id (none known: empty).
fn l3_groups_of_sets() -> Vec<(u32, u32, u64)> {
    use windows_sys::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, GetSystemCpuSetInformation, RelationCache, SYSTEM_CPU_SET_INFORMATION,
        SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // The largest cache of each logical processor of group 0, by its index,
    // and the processors that share it.
    let mut by_processor = [(0u32, 0u64); 64];
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetLogicalProcessorInformationEx(RelationCache, std::ptr::null_mut(), &mut bytes) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the records.
    let ok = unsafe { GetLogicalProcessorInformationEx(RelationCache, buffer.as_mut_ptr().cast(), &mut bytes) };
    let mut at = 0usize;
    while ok != 0 && at + size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() <= bytes as usize {
        // SAFETY: a record inside the buffer; each says its own size.
        let info = unsafe { &*(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()) };
        if info.Size == 0 {
            break;
        }
        if info.Relationship == RelationCache {
            // SAFETY: a cache record (asked for), with at least its first group mask.
            let cache = unsafe { &info.Anonymous.Cache };
            let mask = unsafe { cache.Anonymous.GroupMask };
            if mask.Group == 0 {
                for (p, (size, shared)) in by_processor.iter_mut().enumerate() {
                    if mask.Mask >> p & 1 != 0 && cache.CacheSize > *size {
                        *size = cache.CacheSize;
                        *shared = mask.Mask as u64;
                    }
                }
            }
        }
        at += info.Size as usize;
    }
    // Processor indices to set ids.
    let mut bytes = 0u32;
    // SAFETY: as for `cpu_sets`.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above.
    let ok = unsafe { GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), bytes, &mut bytes, GetCurrentProcess(), 0) };
    let mut sizes = Vec::new();
    let mut at = 0usize;
    while ok != 0 && at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes as usize {
        // SAFETY: a record inside the buffer; each says its own size.
        let info = unsafe { &*(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_CPU_SET_INFORMATION>()) };
        if info.Size == 0 {
            break;
        }
        // SAFETY: the record's type is CpuSet (the only one there is).
        let set = unsafe { &info.Anonymous.CpuSet };
        if set.Group == 0 && let Some(&(size, shared)) = by_processor.get(set.LogicalProcessorIndex as usize) {
            sizes.push((set.Id, size, shared));
        }
        at += info.Size as usize;
    }
    sizes
}

/// Whether the cores of the largest last-level cache count as the fast
/// ones where all cores are of one class (`MUD_CACHE_CORES=0`: not).
/// On a processor with two core complexes of which one has the stacked cache
/// (Ryzen 7900X3D, 7950X3D, 9900X3D, 9950X3D) every core reports the same
/// efficiency class, so nothing was asked for: our threads ran on either
/// complex. Their work (compares, hashes, copies of tens of megabytes a
/// frame) is the kind the larger cache serves. Nothing changes on a processor
/// whose caches are all alike, or with two kinds of cores.
fn cache_cores() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_CACHE_CORES") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_CACHE_CORES").is_none_or(|v| v != "0"))
}

/// Whether our threads stay on the first core complex of a processor with
/// two alike (`MUD_ONE_CCD=1`; off by default): a Ryzen 7950X or 9950X,
/// whose two complexes each have their own last-level cache of one size and
/// no stacked cache, so [`cache_cores`] finds nothing to choose. The
/// submitting thread and its helpers then share one cache instead of
/// crossing between complexes. Nothing on an Intel processor, on one with
/// one complex or with two kinds of cores, nor on an X3D part (there
/// [`cache_cores`] decides).
fn one_ccd() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_ONE_CCD").is_ok_and(|v| v.trim() == "1") && amd_processor())
}

/// Whether the processor is AMD's (CPUID's vendor string).
fn amd_processor() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let id = std::arch::x86_64::__cpuid(0);
        let vendor: Vec<u8> = [id.ebx, id.edx, id.ecx].iter().flat_map(|r| r.to_le_bytes()).collect();
        vendor == b"AuthenticAMD"
    }
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// The sets of the first of exactly two last-level caches of one size
/// (`l3`: set id, bytes, the processors that share it), each serving at
/// least four sets, for [`one_ccd`]; else none. The first: the one of the
/// lowest set id.
fn first_complex(sets: &[(u32, u8, u8)], l3: &[(u32, u32, u64)]) -> Vec<u32> {
    let of = |id: u32| l3.iter().find(|s| s.0 == id).map(|s| (s.1, s.2));
    let mut groups: Vec<(u32, u64)> = Vec::new();
    for s in sets {
        let Some((size, mask)) = of(s.0) else { return Vec::new() };
        if size == 0 || mask == 0 {
            return Vec::new();
        }
        if !groups.contains(&(size, mask)) {
            groups.push((size, mask));
        }
    }
    if groups.len() != 2 || groups[0].0 != groups[1].0 {
        return Vec::new();
    }
    let Some(first) = sets.iter().min_by_key(|s| s.0).and_then(|s| of(s.0)) else {
        return Vec::new();
    };
    let count = |g: (u32, u64)| sets.iter().filter(|s| of(s.0) == Some(g)).count();
    if groups.iter().any(|&g| count(g) < 4) {
        return Vec::new();
    }
    sets.iter().filter(|s| of(s.0) == Some(first)).map(|s| s.0).collect()
}

/// The sets of the fastest class, if there are slower ones too.
fn fast_by_class(sets: &[(u32, u8, u8)]) -> Vec<u32> {
    let best = sets.iter().map(|c| c.1).max().unwrap_or(0);
    let fast: Vec<u32> = sets.iter().filter(|c| c.1 == best).map(|c| c.0).collect();
    if fast.len() == sets.len() { Vec::new() } else { fast }
}

/// The sets on the largest last-level cache (`l3`: bytes by set id), if
/// another one is smaller and the largest serves at least eight sets.
fn fast_by_cache(sets: &[(u32, u8, u8)], l3: &[(u32, u32)]) -> Vec<u32> {
    let size = |id: u32| l3.iter().find(|s| s.0 == id).map_or(0, |s| s.1);
    let sizes: Vec<u32> = sets.iter().map(|s| size(s.0)).collect();
    let (Some(&most), Some(&least)) = (sizes.iter().max(), sizes.iter().min()) else {
        return Vec::new();
    };
    if least == 0 || least == most {
        return Vec::new();
    }
    let fast: Vec<u32> = sets.iter().filter(|s| size(s.0) == most).map(|s| s.0).collect();
    if fast.len() < 8 { Vec::new() } else { fast }
}

/// The fast sets: those of the fastest class if there are slower ones, else
/// those of the largest cache ([`cache_cores`]), else with [`one_ccd`] those
/// of the first of two alike complexes. `now`: as things are at this
/// moment (else whether there could be any, for threads to ask at all).
fn fast_sets(sets: &[(u32, u8, u8)], now: bool) -> Vec<u32> {
    let by_class = fast_by_class(sets);
    if !by_class.is_empty() {
        return by_class;
    }
    static L3: std::sync::OnceLock<Vec<(u32, u32, u64)>> = std::sync::OnceLock::new();
    fast_by_l3(sets, L3.get_or_init(l3_groups_of_sets), !now || cache_cores(), one_ccd())
}

/// [`fast_sets`] where all sets are of one class: by the largest cache
/// (`by_cache`), else the first of two alike complexes (`one`).
fn fast_by_l3(sets: &[(u32, u8, u8)], l3: &[(u32, u32, u64)], by_cache: bool, one: bool) -> Vec<u32> {
    let sizes: Vec<(u32, u32)> = l3.iter().map(|&(id, size, _)| (id, size)).collect();
    let fast = if by_cache { fast_by_cache(sets, &sizes) } else { Vec::new() };
    if fast.is_empty() && one { first_complex(sets, l3) } else { fast }
}

fn fast_of(sets: &[(u32, u8, u8)]) -> Vec<u32> {
    fast_sets(sets, true)
}

/// The sets of one fast core of the last, and all the others, for
/// [`lane_core`]; `None` with fewer than six fast cores. `fast`: the sets the
/// helpers are kept on ([`fast_of`]); the core is one of theirs, so that the
/// submitting thread and the threads it shares work with sit on one
/// complex. Where every core is of one class (Ryzen X3D parts) the best class
/// is every core, and the last of them was on the complex without the stacked
/// cache, away from all its helpers. Empty `fast`: by class alone.
fn one_core(sets: &[(u32, u8, u8)], fast: &[u32]) -> Option<(Vec<u32>, Vec<u32>)> {
    let best = sets.iter().map(|c| c.1).max()?;
    let mut cores: Vec<u8> =
        sets.iter().filter(|c| c.1 == best && (fast.is_empty() || fast.contains(&c.0))).map(|c| c.2).collect();
    cores.sort_unstable();
    cores.dedup();
    let core = *cores.last().filter(|_| cores.len() >= 6)?;
    let of = |own: bool| sets.iter().filter(|c| (c.2 == core) == own).map(|c| c.0).collect();
    Some((of(true), of(false)))
}

/// Whether the submitting thread has a fast core to itself, as far as this
/// process goes (`MUD_LANE_CORE=1`): nothing else of it runs on the
/// core's two threads. It was the one a frame waited for (94 % of it in a
/// street), and shared its core's units with whatever ran beside it.
fn lane_core() -> bool {
    if let Some(on) = lane_core_ab() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_LANE_CORE").is_some_and(|v| v == "1"))
}

/// [`lane_core`] as `MUD_AB` has it now, where `MUD_AB` names it (in every
/// build since 2026-12-10, diagnostics builds alone before; fps survey Q2).
fn lane_core_ab() -> Option<bool> {
    static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    BIT.get_or_init(|| crate::ab::bit("MUD_LANE_CORE")).map(crate::ab::on)
}

/// Where `MUD_AB` changes [`lane_core`]: the threads told again
/// ([`settle`]) when the phase has changed it since the last call. Asked at
/// each present by our line's thread (`crate::queue` `behind`); in
/// diagnostics builds the title's present does it already.
pub(crate) fn follow_lane_core() {
    use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
    // (0: not known yet, 1: off, 2: on.)
    static WAS: AtomicU8 = AtomicU8::new(0);
    let Some(on) = lane_core_ab() else {
        return;
    };
    let now = 1 + u8::from(on);
    if WAS.swap(now, Relaxed) != now && !cfg!(feature = "diagnostics") {
        settle();
    }
}

/// Whether the submitting thread and those it waits for run at a priority the
/// title's threads do not stand above (`MUD_LANE_PRIORITY`, on; `0`: as
/// before, "above normal" for the one and "normal" for the others).
///
/// The title's eight job workers run at "highest", its main threads at "above
/// normal" (as it set them, read from the running title), so each of them that
/// woke could take the processor from the thread a frame waits for, or from a
/// helper it waits for. In the profile of play-20261128-170540 a fourth of the
/// submitting thread's time in dense places was spent off the processor in the
/// middle of plain code, some 0.7 ms at a time.
fn lane_priority() -> bool {
    crate::toggled!("MUD_LANE_PRIORITY")
}

/// What a thread that asked is to the frame, for its priority
/// ([`lane_priority`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    /// The submitting thread.
    Lane,
    /// One it or the title waits for.
    Helper,
    /// One whose work nothing waits for at once.
    Beside,
}

/// The part of the thread `what`.
fn part_of(what: &str) -> Part {
    match what {
        "mudskipper-submit" => Part::Lane,
        "mudskipper-textures" | "mudskipper-list" | "mudskipper-records" | "mudskipper-views" => Part::Beside,
        _ => Part::Helper,
    }
}

/// The priority of a thread that is `part` (Windows' numbers: 0 normal,
/// 1 above, 2 highest).
fn priority_of(part: Part, raised: bool) -> i32 {
    match (part, raised) {
        (Part::Lane, true) => 2,
        (Part::Lane, false) | (Part::Helper, true) => 1,
        _ => 0,
    }
}

/// A thread that asked ([`ask`]): a handle, what it is to the frame, the
/// [`stage`] it asked from, and what it is under [`plan`] 2 ([`planned_part`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Asker {
    thread: usize,
    part: Part,
    from: u32,
    planned: Part,
}

/// Threads that asked.
static ASKED: std::sync::Mutex<Vec<Asker>> = std::sync::Mutex::new(Vec::new());

/// `MUD_CORE_PLAN` as asked: `1` or `2`; anything else (unset, `0`) 0.
fn asked_plan() -> u32 {
    static PLAN: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *PLAN.get_or_init(|| match std::env::var("MUD_CORE_PLAN").ok().as_deref().map(str::trim) {
        Some("1") => 1,
        Some("2") => 2,
        _ => 0,
    })
}

/// Which processors and priorities our threads take where the processor has
/// two kinds of cores (`MUD_CORE_PLAN`; off by default, as before; an
/// i9-14900KF: logical processors 0 to 15 are its eight fast cores, two
/// threads each, 16 to 31 its sixteen slow ones).
///
/// Why: the title names the console's processors 0 to 13 for its 34 threads,
/// its eight job workers at "highest" on 0 to 7 (`title_set`), which on such
/// a processor are the first seven fast cores. Our helpers, which the
/// submitting thread waits for, are kept on the fast cores
/// ([`keep_helper_on_fast_cores`]) at "above normal", below those workers;
/// the list translators run anywhere at "normal". In the profile of
/// play-20261128-170540 the job workers stood off the processor 55-61 % of
/// the time they had work: the title alone fills its fourteen processors.
/// With host ray tracing (2026-12-10) a translated call took 4 times as long
/// (2.6-3.7 us against 12.8-15.6) and the views of the heaps' records 3 to 5
/// times, the same work, while the submitting thread, which has its priority,
/// did not slow: our threads stood off the processor while they had work.
///
/// `1`: what works beside the frame on the slow cores (the list translators,
/// as `MUD_LIST_OTHER=1`, and the threads that make views and the heaps'
/// records, and the texture thread); nothing else changes.
/// `2`: the title keeps its fast cores and we keep off them: the submitting
/// thread has the fast core the title does not name (the last; as
/// `MUD_LANE_CORE=1`) to itself; every other thread that asked goes to the
/// slow cores, which no thread of the title's names, at its priority (those
/// the submitting thread waits for at "above normal" with `MUD_LANE_PRIORITY`,
/// the heaps' records' threads among them now); and a list translator goes one
/// step above its own priority while it translates a list the title has
/// submitted already, which the submitting thread waits for ([`translating`]).
///
/// Measured (2026-12-10, release, host ray tracing, standing still, `MUD_AB`
/// phases of 20 s, frames of 1,000+ draws, medians): both plans lost, keep it
/// off. Plan 0 21.5 ms a frame (card 21.0, the line stood at lists being
/// translated 3.3) against plan 2 48.4 (card 27.7, stood 12.2), recording
/// 2026-12-10-025150; plan 0 21.4 (card 20.7, stood 1.7) against plan 1 29.1
/// (card 22.3, stood 6.0), recording 2026-12-10-025730. On the slow cores our
/// threads lose more than they lost to the title's workers on the fast ones.
///
/// Nothing where all cores are of one class, nor on an AMD processor
/// (`crate::maker::CpuMaker::may_use_e_cores`). `MUD_AB` may change it while
/// the title runs (every build): its phases with the switch off are plan 0,
/// the others the plan asked (2 when none is).
fn plan() -> u32 {
    match crate::ab::pick("MUD_CORE_PLAN") {
        Some(false) => 0,
        Some(true) if asked_plan() == 0 => 2,
        _ => asked_plan(),
    }
}

/// Whether [`plan`] is asked for at all (here or by `MUD_AB`): threads that
/// would not ask at this [`stage`] are noted for it.
fn plan_wanted() -> bool {
    asked_plan() != 0 || crate::ab::bit("MUD_CORE_PLAN").is_some()
}

/// [`plan`] on this processor: 0 where it has one kind of cores or is AMD's.
fn plan_here() -> u32 {
    let plan = plan();
    if plan == 0 {
        return 0;
    }
    static HYBRID: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let hybrid = *HYBRID.get_or_init(|| {
        let (cpu, name) = crate::maker::this_cpu();
        let hybrid = !fast_by_class(&cpu_sets()).is_empty() && cpu.may_use_e_cores();
        if !hybrid {
            tracing::info!(cpu = %name, "MUD_CORE_PLAN not used: the processor has cores of one kind, or is AMD's");
        }
        hybrid
    });
    if hybrid { plan } else { 0 }
}

/// What a thread that asked as `what` is to the frame under [`plan`] 2: the
/// threads that copy the heaps' records (the submissions wait for them) and
/// put the title's bytes in under flights' writes help the submitting thread;
/// otherwise as [`part_of`].
fn planned_part(what: &str) -> Part {
    match what {
        "mudskipper-records" | "mudskipper-under" => Part::Helper,
        _ => part_of(what),
    }
}

/// Placement rules for a processor with fast and slow cores
/// (`MUD_CORE_RULES`; `turn` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
/// `0` or `off` turns it off; fps plan 2.3, 2026-12-14; `MUD_AB` can
/// pick it in every build). What the submitting thread waits for at its turn
/// runs on the fast cores at or below its priority; only work ahead of need
/// goes to the slow cores; nothing of ours above the submitting thread.
///
/// - `turn` (in every mode): the threads that copy the heaps' records and the
///   ones a submission's askings and the title's bytes under flights' writes
///   are spread over (`mudskipper-records`, `mudskipper-under`; until now
///   anywhere at "normal", since they ask from stage 3), on the fast cores at
///   the helpers' priority; a list translator, while the list it translates
///   has been submitted (the line waits for it), on the fast cores, one step
///   above its own priority and never above the line's.
/// - `ahead` (`1`, `all`): also a translator of a list not submitted yet on
///   the slow cores, and the threads whose work is ahead of need
///   ([`ahead_of_need`]: DirectStorage's workers, the pipeline preload and
///   its cache writer, the censuses) on the slow cores at their own priority.
/// - `keep-lists`: as `1` but the translators of lists not submitted yet stay
///   where they were (anywhere), for an A/B of that part alone.
///
/// What lost before, and is not done here: core plans 1 and 2 moved the
/// line's helpers, or every translator, to the slow cores (the line stood at
/// lists being translated 6.0 against 1.7 ms, and 12.2 against 3.3); this
/// moves the helpers the other way, and a translator only while nothing
/// waits for its list. `MUD_URGENT_FAST` (urgent translators to the fast
/// cores at "highest", above the line's helpers) gave nothing; here they stay
/// at most at the line's priority. `MUD_LANE_CORE` and `MUD_KEEP_BOOST` are
/// left as they are.
///
/// Nothing where the processor has cores of one kind or is AMD's, nor with a
/// core plan ([`plan_here`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rules {
    Off,
    /// The turn's helpers and urgent translators on the fast cores.
    Turn,
    /// [`Rules::Turn`], and the threads of [`ahead_of_need`] on the slow
    /// cores; translators of lists not submitted yet left alone.
    KeepLists,
    /// Everything: [`Rules::KeepLists`] and translators of lists not
    /// submitted yet on the slow cores.
    All,
}

impl Rules {
    fn turn(self) -> bool {
        self != Rules::Off
    }

    fn ahead(self) -> bool {
        matches!(self, Rules::KeepLists | Rules::All)
    }

    fn lists_ahead(self) -> bool {
        self == Rules::All
    }
}

/// `MUD_CORE_RULES` as set: unset, empty or another word, `turn` (on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good));
/// `0` or `off` off. Pure.
fn rules_of(value: Option<&str>) -> Rules {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off") => Rules::Off,
        Some("1" | "on" | "all") => Rules::All,
        Some("keep-lists" | "keep_lists") => Rules::KeepLists,
        _ => Rules::Turn,
    }
}

/// [`Rules`] as set (`MUD_CORE_RULES`), else `MUD_AB`'s phase (on: the value
/// set, `turn`, the default, when it is `0` or `off`; off: off), on this
/// processor.
fn rules() -> Rules {
    static ASKED: std::sync::OnceLock<Rules> = std::sync::OnceLock::new();
    let asked = *ASKED.get_or_init(|| {
        let rules = rules_of(std::env::var("MUD_CORE_RULES").ok().as_deref());
        if rules != Rules::Off || crate::ab::bit("MUD_CORE_RULES").is_some() {
            tracing::info!(?rules, "our threads' processors by rules (MUD_CORE_RULES; turn: the line's helpers and urgent translators on the fast cores; all: work ahead of need on the slow cores too)");
        }
        rules
    });
    // (Asked before each stretch a translator takes: the bit found once.)
    static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let now = match BIT.get_or_init(|| crate::ab::bit("MUD_CORE_RULES")).map(crate::ab::on) {
        Some(false) => Rules::Off,
        Some(true) if asked == Rules::Off => Rules::Turn,
        _ => asked,
    };
    if now != Rules::Off && hybrid_here() && plan_here() == 0 { now } else { Rules::Off }
}

/// Whether [`rules`] is asked for at all (here or by `MUD_AB`) on a
/// processor where it may do something (two kinds of cores, not AMD's:
/// since the rules are on by default, nothing more is done elsewhere than
/// before them).
fn rules_wanted() -> bool {
    (rules_of(std::env::var("MUD_CORE_RULES").ok().as_deref()) != Rules::Off || crate::ab::bit("MUD_CORE_RULES").is_some())
        && hybrid_here()
}

/// Whether the processor has two kinds of cores and may use its slow ones
/// (not AMD's): read once.
fn hybrid_here() -> bool {
    static HYBRID: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HYBRID.get_or_init(|| {
        let (cpu, _) = crate::maker::this_cpu();
        !fast_by_class(&cpu_sets()).is_empty() && cpu.may_use_e_cores()
    })
}

/// Where [`rules`] put a thread that asked (`None`: as [`placed`] says): one
/// the line waits for at its turn but that asked from a later stage
/// (`mudskipper-records`, `mudskipper-under`) on the fast `helpers` at the
/// helpers' priority, never above the line's.
fn ruled<'a>(a: &Asker, rules: Rules, plan: u32, helpers: &'a [u32], raised: bool) -> Option<(&'a [u32], Option<i32>)> {
    if !rules.turn() || plan != 0 || helpers.is_empty() || a.part == Part::Lane {
        return None;
    }
    (a.planned == Part::Helper && a.from > 2).then(|| {
        (helpers, Some(priority_of(Part::Helper, raised).min(priority_of(Part::Lane, raised))))
    })
}

/// Threads whose work is ahead of need ([`ahead_of_need`]), a handle of each.
static AHEAD: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// The calling thread's work is ahead of need (DirectStorage's reads, the
/// pipeline preload, a census): with [`rules`] `ahead` it runs on the slow
/// cores at its own priority, now and as `MUD_AB` changes it; else anywhere,
/// as before. Nothing where the processor has cores of one kind or is AMD's.
pub fn ahead_of_need(what: &str) {
    use windows_sys::Win32::System::Threading::{GetCurrentThreadId, OpenThread, THREAD_SET_LIMITED_INFORMATION};
    if !rules_wanted() {
        return;
    }
    // SAFETY: our own thread; the handle stays open.
    let thread = unsafe { OpenThread(THREAD_SET_LIMITED_INFORMATION, 0, GetCurrentThreadId()) };
    if thread.is_null() {
        return;
    }
    AHEAD.lock().unwrap_or_else(|e| e.into_inner()).push(thread as usize);
    ahead_settle_one(thread as usize, rules());
    tracing::debug!(what, "a thread whose work is ahead of need (MUD_CORE_RULES)");
}

/// The sets a thread ahead of need is told under `rules` (none: any).
fn ahead_sets(rules: Rules, sets: &[(u32, u8, u8)]) -> Vec<u32> {
    if !rules.ahead() {
        return Vec::new();
    }
    let fast = fast_by_class(sets);
    sets.iter().map(|s| s.0).filter(|id| !fast.is_empty() && !fast.contains(id)).collect()
}

fn ahead_settle_one(thread: usize, rules: Rules) {
    use windows_sys::Win32::System::Threading::SetThreadSelectedCpuSets;
    let own = ahead_sets(rules, &urgent_sets().1);
    // SAFETY: a handle kept open, and the system's own set ids (none: all).
    unsafe { SetThreadSelectedCpuSets(thread as _, if own.is_empty() { std::ptr::null() } else { own.as_ptr() }, own.len() as u32) };
}

/// What the threads ahead of need are told now.
fn ahead_settle() {
    let rules = rules();
    for &thread in AHEAD.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        ahead_settle_one(thread, rules);
    }
}

/// The processor sets a list translator takes for its next stretch under
/// [`rules`] (`None`: its own, as without them): the fast ones while the list
/// was submitted, the slow ones while not with `all`. Pure.
fn translator_ruled_sets(rules: Rules, submitted: bool, fast: &[u32], all: &[(u32, u8, u8)]) -> Option<Vec<u32>> {
    if fast.is_empty() {
        return None;
    }
    if submitted && rules.turn() {
        return Some(fast.to_vec());
    }
    (!submitted && rules.lists_ahead()).then(|| all.iter().map(|s| s.0).filter(|id| !fast.contains(id)).collect())
}

/// Where a thread that asked runs and at what priority (`None`: as it is),
/// with [`stage`] `stage` and plan `plan` ([`plan_here`]): `lane`, the
/// submitting thread's core of its own if it has one; `helpers`, the fast sets
/// the others share; `slow`, the slow sets. Plan 0 is as before: a thread
/// asked for from a later stage than this one runs anywhere at "normal".
fn placed<'a>(
    a: &Asker,
    stage: u32,
    plan: u32,
    lane: Option<&'a [u32]>,
    helpers: &'a [u32],
    slow: &'a [u32],
    raised: bool,
) -> (&'a [u32], Option<i32>) {
    if plan >= 2 {
        return match (a.part, lane) {
            (Part::Lane, Some(own)) => (own, Some(priority_of(Part::Lane, raised))),
            (Part::Lane, None) => (helpers, Some(priority_of(Part::Lane, raised))),
            _ => (slow, (a.planned != Part::Beside).then(|| priority_of(a.planned, raised))),
        };
    }
    // (Plan 2 may have raised one that plan 0 leaves alone: back to "normal".)
    let own_priority = |part: Part| match part {
        Part::Beside => (a.planned != Part::Beside).then_some(0),
        _ => Some(priority_of(part, raised)),
    };
    if a.from > stage {
        let sets: &[u32] = if plan == 1 { slow } else { &[] };
        return (sets, Some(0));
    }
    if plan == 1 && (a.part == Part::Beside || a.from >= 3) {
        return (slow, own_priority(a.part));
    }
    let sets = match lane {
        Some(own) if a.part == Part::Lane => own,
        _ => helpers,
    };
    (sets, own_priority(a.part))
}

/// What the threads of the process, and those that asked, are told now
/// ([`lane_core`], which may have changed).
pub(crate) fn settle() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, SetProcessDefaultCpuSets, SetThreadPriority, SetThreadSelectedCpuSets,
    };
    title_settle();
    lists_settle();
    let plan = plan_here();
    if stage() == 0 && plan == 0 {
        return;
    }
    let sets = cpu_sets();
    let fast = fast_of(&sets);
    let one = one_core(&sets, &fast).filter(|_| lane_core() || plan >= 2);
    let others: &[u32] = one.as_ref().map_or(&[], |o| &o.1);
    let null = std::ptr::null::<u32>();
    // SAFETY: our own process and the system's own set ids (none: all).
    unsafe {
        let at = if others.is_empty() { null } else { others.as_ptr() };
        SetProcessDefaultCpuSets(GetCurrentProcess(), at, others.len() as u32);
    }
    let helpers: Vec<u32> = match &one {
        Some((own, _)) => fast.iter().copied().filter(|id| !own.contains(id)).collect(),
        None => fast.clone(),
    };
    let slow: Vec<u32> = sets.iter().map(|s| s.0).filter(|id| !fast.contains(id)).collect();
    let raised = lane_priority();
    let (stage, lane) = (stage(), one.as_ref().map(|o| &o.0[..]));
    // (`MUD_CORE_RULES`: the turn's helpers that asked late on the fast cores.)
    let rules = rules();
    ahead_settle();
    for a in ASKED.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // (A thread beside the frame keeps the priority it has: `None`.)
        let (sets, priority) =
            ruled(a, rules, plan, &helpers, raised).unwrap_or_else(|| placed(a, stage, plan, lane, &helpers, &slow, raised));
        let at = if sets.is_empty() { std::ptr::null() } else { sets.as_ptr() };
        // SAFETY: a handle kept open, and the system's own set ids (none: all).
        unsafe { SetThreadSelectedCpuSets(a.thread as _, at, sets.len() as u32) };
        if let Some(priority) = priority {
            // SAFETY: as above.
            unsafe { SetThreadPriority(a.thread as _, priority) };
        }
    }
    tracing::info!(on = one.is_some(), core = ?one.as_ref().map(|o| &o.0), "the submitting thread has a core of its own (MUD_LANE_CORE)");
    if plan_wanted() {
        tracing::info!(plan, slow = slow.len(), "our threads' processors by plan (MUD_CORE_PLAN; 0: as before)");
    }
    tracing::info!(
        fast = fast.len(),
        of = sets.len(),
        by_cache = fast_by_class(&sets).is_empty() && !fast.is_empty(),
        threads = ASKED.lock().unwrap_or_else(|e| e.into_inner()).len(),
        "our threads' processors (MUD_CACHE_CORES)"
    );
}

/// `MUD_FAST_CORES`: 0: no thread asks; 1: the threads a frame waits for
/// one by one; 2 (the default): the threads they share their work with too;
/// 3: those that work beside the rest as well (lists translated, descriptors
/// made): more threads by then than the fast cores run at a time, while the
/// slow ones stood idle.
fn stage() -> u32 {
    static STAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *STAGE.get_or_init(|| std::env::var("MUD_FAST_CORES").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2))
}

/// Asks the system to run the calling thread, which a frame waits for, on
/// the fast cores only, where the processor has two kinds. That fork's submit
/// thread was found on a slow one in 1,529 looks of 24,021. (A selection of
/// processors is a preference the scheduler keeps unless nothing of it is
/// free.) The title's threads are not asked for.
pub(crate) fn keep_on_fast_cores(what: &str) {
    ask(what, 1);
}

/// [`keep_on_fast_cores`] for one of the threads a submission's preparing or
/// a landing shares its work with.
pub(crate) fn keep_helper_on_fast_cores(what: &str) {
    ask(what, 2);
}

/// [`keep_on_fast_cores`] for one of many threads whose work is ahead of what
/// a frame waits for.
pub(crate) fn keep_many_on_fast_cores(what: &str) {
    ask(what, 3);
}

fn ask(what: &str, from: u32) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_SET_LIMITED_INFORMATION,
    };
    // (Noted for `MUD_CORE_PLAN` even when this stage asks nothing of it:
    // `placed` leaves it as if it had not asked while the plan is 0.)
    let asks = stage() >= from;
    // (And for `MUD_CORE_RULES`, which places the turn's late askers.)
    if !asks && !plan_wanted() && !rules_wanted() {
        return;
    }
    static FAST: std::sync::OnceLock<(Vec<u32>, usize)> = std::sync::OnceLock::new();
    let (fast, of) = FAST.get_or_init(|| {
        let sets = cpu_sets();
        // (whether there can be fast sets at all: `MUD_CACHE_CORES` may
        // change while the title runs, and `settle` follows it)
        (fast_sets(&sets, false), sets.len())
    });
    // All alike (or nothing known): nothing to ask for.
    if fast.is_empty() {
        return;
    }
    // SAFETY: our own thread; the handle stays open.
    let thread = unsafe { OpenThread(THREAD_SET_LIMITED_INFORMATION, 0, GetCurrentThreadId()) };
    if thread.is_null() {
        tracing::warn!(what, error = %std::io::Error::last_os_error(), "the thread could not be kept on the fast cores");
        return;
    }
    let asker = Asker { thread: thread as usize, part: part_of(what), from, planned: planned_part(what) };
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).push(asker);
    settle();
    if asks {
        tracing::info!(what, fast = fast.len(), of, "the thread is kept on the fast cores (MUD_FAST_CORES=0: not)");
    }
}

/// Whether the title's threads run on any processor (`MUD_TITLE_FREE=1`;
/// off: on those the title names, as before).
///
/// The title gives each of its threads a set of the console's processors
/// (`SetThreadGroupAffinity`, two places in it; read from the running title):
/// its eight job workers, at "highest", 0-7; eleven threads 8-12; its main,
/// render and submission threads 0-13; the audio thread, at "time critical", 13
/// alone. Taken literally on a PC, those are seven cores of sixteen, two
/// threads to a core, whatever else runs there. On a processor with two core
/// complexes (9950X3D) they are all on the first one, the very sixteen
/// processors our submitting thread and its helpers are kept on
/// ([`keep_on_fast_cores`]): 34 threads of the title's, most of them above
/// ours in priority, on fourteen of them, while the other complex had room. In
/// the profile of play-20261128-170540 the job workers stood off the processor
/// in the middle of their own code for 55-61 % of the time they had work (the
/// threads that nothing pins, the list translators: 29 %), and the submitting
/// thread was off it for 43 % of its.
///
/// It made that worse, and is off. What the other complex had room for were the
/// twelve list translators. With the title free (profile of
/// play-20261128-185931, another drive) they are off the processor 49 % of the
/// time they have work, the job workers 67-70 %, the submitting thread 42 %;
/// the cores in use are as many (11.3 for 11.7). In one run, 10 s each way by
/// turns (play-20261128-190534): a translated call 3.40 us with neither switch,
/// 4.16 with this one, 3.28 with `MUD_LANE_PRIORITY` alone, 4.47 with both;
/// the wait for lists not yet translated 0.9, 5.1, 3.5 and 3.1 ms; the frame
/// 35.5, 38.1, 35.5 and 35.3 ms at 9,200, 9,500, 10,000 and 8,000 draws. The
/// title's fourteen processors keep its threads away from ours.
///
/// What the title relies on is that its threads run beside each other, which
/// the system's scheduler gives them; nothing of it asks which processor it is
/// on (no such import), and all but one of its sets hold several processors,
/// so its threads move between them on the console too. What it set is what it
/// is told when it asks.
fn title_free() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_TITLE_FREE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_TITLE_FREE"))
}

/// Whether the list translators run at "above normal" (`MUD_LIST_PRIORITY=1`;
/// off: at normal, as before). With the helpers of the submitting thread at
/// "above normal" (`MUD_LANE_PRIORITY`) the wait for lists not yet translated
/// went from 0.9 to 3.5 ms in the one run that swapped it, in other places of the
/// city and with an eighth more calls: not known to be its doing, and this is the
/// switch that says.
fn list_priority() -> bool {
    // (`MUD_AB` in every build: [`follow_plan`] tells the threads.)
    if let Some(on) = crate::ab::pick("MUD_LIST_PRIORITY") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_LIST_PRIORITY"))
}

/// Whether the list translators prefer the processors the threads a frame
/// waits for do not ([`fast_of`]: on a processor with two core complexes the
/// other one) (`MUD_LIST_OTHER=1`; off: any processor, as before). With the
/// title's threads on the console's processors, which are the first complex's,
/// that is where the translators have the least beside them, and they stay
/// beside each other.
fn list_other() -> bool {
    // (`MUD_AB` in every build: [`follow_plan`] tells the threads.)
    if let Some(on) = crate::ab::pick("MUD_LIST_OTHER") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_LIST_OTHER"))
}

/// The processor sets a list translator is told (none: any).
fn list_sets(sets: &[(u32, u8, u8)], fast: &[u32], other: bool, stage: u32) -> Vec<u32> {
    match other {
        true if !fast.is_empty() => sets.iter().map(|s| s.0).filter(|id| !fast.contains(id)).collect(),
        _ if stage >= 3 => fast.to_vec(),
        _ => Vec::new(),
    }
}

/// The calling thread translates lists: it is told its processors and its
/// priority now and as they change ([`list_priority`], [`list_other`]).
pub(crate) fn translates() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_SET_INFORMATION, THREAD_SET_LIMITED_INFORMATION,
    };
    // SAFETY: our own thread; the handle stays open.
    let thread = unsafe { OpenThread(THREAD_SET_INFORMATION | THREAD_SET_LIMITED_INFORMATION, 0, GetCurrentThreadId()) };
    if thread.is_null() {
        return;
    }
    LISTS.lock().unwrap_or_else(|e| e.into_inner()).push(thread as usize);
    lists_settle();
}

/// The list translators, a handle of each.
static LISTS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// What the list translators are told now.
fn lists_settle() {
    use windows_sys::Win32::System::Threading::{SetThreadPriority, SetThreadSelectedCpuSets};
    // (With both off nothing was asked of the system before, nor is now.)
    static ASKED_FOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // (`MUD_CORE_PLAN` 1 and 2: as `MUD_LIST_OTHER=1`.)
    let plan = plan_here();
    if !(list_priority() || list_other() || plan != 0 || stage() >= 3 || ASKED_FOR.load(std::sync::atomic::Ordering::Relaxed)) {
        return;
    }
    ASKED_FOR.store(true, std::sync::atomic::Ordering::Relaxed);
    let sets = cpu_sets();
    let own = list_sets(&sets, &fast_of(&sets), list_other() || plan != 0, stage());
    for &thread in LISTS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: a handle kept open, and the system's own set ids (none: all).
        unsafe {
            SetThreadSelectedCpuSets(thread as _, if own.is_empty() { std::ptr::null() } else { own.as_ptr() }, own.len() as u32);
            SetThreadPriority(thread as _, i32::from(list_priority()));
        }
    }
    // (Each translator raised by `translating` is at its own priority again.)
    LISTS_SETTLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// At a present, after `MUD_AB` may have begun its next phase: our threads
/// placed again if [`plan`], [`list_priority`] or [`list_other`] is not what
/// it was (in every build; nothing unless `MUD_AB` names one of them).
pub(crate) fn follow_plan() {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static WAS: AtomicU32 = AtomicU32::new(u32::MAX);
    // (`MUD_KEEP_BOOST`, `MUD_TITLE_ANY_MASK`.)
    follow_title();
    // (`MUD_TITLE_SLOW_LATE`: the title's threads go to the slow cores once the world began.)
    follow_world();
    if ["MUD_CORE_PLAN", "MUD_LIST_PRIORITY", "MUD_LIST_OTHER", "MUD_CORE_RULES"].iter().all(|s| crate::ab::bit(s).is_none()) {
        return;
    }
    // (`MUD_CORE_RULES`: the translators follow at their next stretch, by
    // `LISTS_SETTLED`, which `settle` moves.)
    let now = plan() | u32::from(list_priority()) << 8 | u32::from(list_other()) << 9 | (rules() as u32) << 10;
    if WAS.swap(now, Relaxed) != now {
        settle();
    }
}

/// How many times [`lists_settle`] told the list translators their priority.
static LISTS_SETTLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether a list translator goes one step above its own priority while it
/// translates a list the title has submitted already, which the submitting
/// thread waits for ([`translating`]), with any [`plan`], the threads where
/// they were (`MUD_URGENT_RAISE`, on by default since 2026-12-10; `0`: off;
/// A/B-able). Plan 2 does it along with moving our threads to the slow
/// cores, and lost by those moves.
///
/// A/B'd in the scripted drive of 2026-12-10 12:19 (run C, 60-second phases,
/// the scene growing heavier phase by phase): on 22.66 ms a frame (median
/// 21.21, p90 29.0) against 23.45 off (21.76, 30.41); the lists the line
/// waited for 40.5 and 49.7 ms late a frame in all against 44.6 and 56.1, the
/// latest 11.7 and 14.2 ms against 14.0 and 14.7.
///
/// In the user's drives of 2026-12-10 (Tests 16b and 17) 75 of 98 and 26 of
/// 36 hitches in the world were frames of 50-60 ms against 25-32 typical,
/// each with the heaviest list (about 8,000 calls, in one stretch on one
/// thread) translating 24-60 ms and reaching the line 11-26 ms late; 31-34
/// lists a frame reached it before they were translated, and a third of the
/// time translating ran on the slow cores.
fn urgent_raise() -> bool {
    if let Some(on) = crate::ab::pick("MUD_URGENT_RAISE") {
        return on;
    }
    crate::toggled!("MUD_URGENT_RAISE")
}

/// The priority a list translator takes for the next stretch of a list
/// ([`translating`]): one step above its own (`MUD_LIST_PRIORITY`: "above
/// normal", else "normal") while it is raised, at most "highest".
fn translator_priority(own_raised: bool, raise: bool) -> i32 {
    let own = i32::from(own_raised);
    if raise { (own + 1).min(2) } else { own }
}

/// Before a list translator translates a stretch of a list: with
/// [`plan`] 2 or [`urgent_raise`], one step above its own priority while the
/// title has submitted the list already (the submitting thread waits for it),
/// its own otherwise. A system call only where that changes; nothing at all
/// with neither and the thread not raised.
pub(crate) fn translating(submitted: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, SetThreadSelectedCpuSets};
    thread_local! {
        /// Whether this thread was raised, whether to the fast cores
        /// ([`urgent_fast`]), and [`LISTS_SETTLED`] then.
        static RAISED: std::cell::Cell<(bool, bool, u64)> = const { std::cell::Cell::new((false, false, 0)) };
    }
    thread_local! {
        /// [`rules`] as this thread last placed itself by them, and whether
        /// for a submitted list (`MUD_CORE_RULES`).
        static RULED: std::cell::Cell<(Rules, bool)> = const { std::cell::Cell::new((Rules::Off, false)) };
    }
    // (`MUD_CORE_RULES`: on the fast cores while the line waits for the list,
    // with `all` on the slow ones while not; never above the line.)
    let rules = rules();
    let (was_rules, was_submitted) = RULED.get();
    let rules_moved = rules != was_rules || (rules != Rules::Off && submitted != was_submitted);
    if rules_moved {
        RULED.set((rules, submitted));
    }
    let fast = submitted && urgent_fast() && !urgent_sets().0.is_empty();
    let raise = submitted && (plan_here() >= 2 || urgent_raise() || fast || rules.turn());
    let settled = LISTS_SETTLED.load(Relaxed);
    let (was, was_fast, at) = RAISED.get();
    if raise == was && fast == was_fast && (!raise || at == settled) && !rules_moved {
        return;
    }
    RAISED.set((raise, fast, settled));
    // ([`urgent_fast`]: to the fast cores and back to the translators' own;
    // `MUD_CORE_RULES` by `translator_ruled_sets`.)
    if rules_moved || rules != Rules::Off {
        let (fast_sets, all) = urgent_sets();
        let own = translator_ruled_sets(rules, submitted, fast_sets, all)
            .unwrap_or_else(|| list_sets(all, &fast_of(all), list_other() || plan_here() != 0, stage()));
        // SAFETY: the calling thread's own pseudo handle, and the system's own
        // set ids (none: all).
        unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), if own.is_empty() { std::ptr::null() } else { own.as_ptr() }, own.len() as u32) };
    } else if fast || was_fast {
        let own = if fast {
            urgent_sets().0.clone()
        } else {
            let sets = &urgent_sets().1;
            list_sets(sets, &fast_of(sets), list_other() || plan_here() != 0, stage())
        };
        // SAFETY: the calling thread's own pseudo handle, and the system's own
        // set ids (none: all).
        unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), if own.is_empty() { std::ptr::null() } else { own.as_ptr() }, own.len() as u32) };
    }
    let priority = if fast { URGENT_FAST_PRIORITY } else { translator_priority(list_priority(), raise) };
    // (`MUD_CORE_RULES`: nothing of ours above the submitting thread.)
    let priority = if rules.turn() { priority.min(priority_of(Part::Lane, lane_priority())) } else { priority };
    // SAFETY: the calling thread's own pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), priority) };
}

/// Whether a list translator also goes to the fast cores, at "highest" (the
/// title's job workers' priority there), while it translates a list the title
/// has submitted already, which the submitting thread waits for, and back
/// to its own processors and priority after (`MUD_URGENT_FAST=1`; off by
/// default; A/B-able; survey W2, docs/amd-upgrade/plan-waste.md). Two
/// system calls a stretch. Nothing where the processor has cores of one kind
/// or is AMD's.
///
/// Why: in the runs of 2026-12-10 the heaviest list was off the processor
/// 1.8-4.4 ms a frame on average for other reasons than locks, and ran
/// 32-38 % of its time on the slow cores; `MUD_URGENT_RAISE` lifts it only
/// to "above normal", below the title's workers on the fast cores. Core
/// plans 1 and 2 lost by moving our threads to the slow cores; this moves
/// only the translators the line waits for, the other way.
fn urgent_fast() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_URGENT_FAST") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_URGENT_FAST")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// [`urgent_fast`]'s priority: "highest".
const URGENT_FAST_PRIORITY: i32 = 2;

/// [`urgent_fast`]'s fast sets (empty where the processor has cores of one
/// kind or is AMD's), and all the system's sets, read once.
fn urgent_sets() -> &'static (Vec<u32>, Vec<(u32, u8, u8)>) {
    static SETS: std::sync::OnceLock<(Vec<u32>, Vec<(u32, u8, u8)>)> = std::sync::OnceLock::new();
    SETS.get_or_init(|| {
        let sets = cpu_sets();
        let (cpu, _) = crate::maker::this_cpu();
        let fast = if !fast_by_class(&sets).is_empty() && cpu.may_use_e_cores() { fast_of(&sets) } else { Vec::new() };
        (fast, sets)
    })
}

/// A thread of the title's that it gave a set of processors: its id, a handle
/// of ours, the set the title named, and whether it ran at "time critical"
/// when it named it ([`console_named`]), and its priority then (Windows'
/// numbers, for [`audio_console_set`]).
struct TitleThread {
    id: u32,
    handle: usize,
    named: windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY,
    critical: bool,
    priority: i32,
}

static TITLE: std::sync::Mutex<Vec<TitleThread>> = std::sync::Mutex::new(Vec::new());

/// What a thread of the title's is set to run on: every processor of the
/// process if they are free (and the set named is one of group 0, where all of
/// them are), else what it named, or, where it names processors this PC does
/// not have ([`on_these`]), the PC's standing for them.
fn title_set(named: usize, group: u16, all: usize, free: bool) -> usize {
    if free && group == 0 && all != 0 {
        all
    } else if group == 0 && all != 0 && named & !all != 0 {
        on_these(named, all)
    } else {
        named
    }
}

/// The console's processors of `named` as the processors of `all` stand for
/// them: its `k`-th as the `k`-th of `all` (round again past the last). The
/// title names 0 to 13, and the system refuses a whole set that names one it
/// does not have: on a processor of 12 threads (six cores) the threads that
/// named 12 or 13, or all fourteen, were refused and the title told so.
fn on_these(named: usize, all: usize) -> usize {
    let of: Vec<u32> = (0..usize::BITS).filter(|&p| all >> p & 1 != 0).collect();
    on_slow(named, &of)
}

/// The processor the `n`-th of the title's threads prefers when they are free:
/// one of each core in turn, then the other of each (`all`: the process's
/// processors). Set in a set of the console's, a thread prefers one of that
/// set, and goes on doing so.
fn title_ideal(n: usize, all: usize) -> Option<u32> {
    let of: Vec<u32> = (0..usize::BITS).filter(|&p| all >> p & 1 != 0).collect();
    let order: Vec<u32> = of.iter().copied().step_by(2).chain(of.iter().copied().skip(1).step_by(2)).collect();
    (!order.is_empty()).then(|| order[n % order.len()])
}

/// The processors of this process (group 0; 0: not known).
fn process_set() -> usize {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
    let (mut all, mut system) = (0usize, 0usize);
    // SAFETY: two words the call fills in.
    unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut all, &mut system) };
    all
}

/// The console's processors the title names: 0 to 13 (seven cores, two
/// threads each). A set of all of them is its main, render and submission
/// threads'.
const CONSOLE_PROCESSORS: u32 = 14;

/// Whether the title's threads run on the slow cores, where the processor has
/// two kinds (`MUD_TITLE_SLOW_CORES`; unset or `0`: off, as before).
///
/// Taken literally, the console's processors 0 to 13 the title names are the
/// first seven fast cores of an Intel processor with two kinds of cores
/// (i9-14900K: logical processors 0 to 15 are its eight fast cores, 16 to 31
/// its sixteen slow ones): its 34 threads, the eight job workers at
/// "highest", there beside our submitting thread and the helpers it waits
/// for ([`keep_on_fast_cores`]), while the slow cores stood idle. A slow core
/// of such a processor is about as fast as a core of the console's, for which
/// the title was made. `1`: every thread of the title's on the slow cores, the
/// console's processor `k` standing as the `k`-th of them (so threads that
/// named one processor still share one, and sets stay apart); `2`: those that
/// named fewer than all fourteen (job workers, the threads of 8 to 12, audio),
/// while its main, render and submission threads keep what they named. Nothing
/// changes where all cores are of one class (Ryzen) or the title names
/// another group.
///
/// Always off on an AMD processor, whatever is asked
/// (`crate::maker::CpuMaker::may_use_e_cores`), unless
/// `MUD_AMD_HYBRID_CORES=1` and it has two kinds of cores (Zen 4c/5c).
fn title_slow() -> u32 {
    static MODE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let asked = match std::env::var("MUD_TITLE_SLOW_CORES").ok().as_deref().map(str::trim) {
            Some("1") => 1,
            Some("2") => 2,
            _ => 0,
        };
        let (cpu, name) = crate::maker::this_cpu();
        if asked != 0 && !cpu.may_use_e_cores() {
            tracing::info!(asked, cpu = %name, "the title's threads stay off the E-cores on an AMD processor (MUD_TITLE_SLOW_CORES not used)");
            return 0;
        }
        asked
    })
}

/// `MUD_TITLE_SLOW_LATE` (on unless `0` or `off`; 2026-12-12): with [`title_slow`], the
/// title's threads stay on the processors they named until the world begins (the start
/// screen and the load on every core), and go to the slow cores then ([`follow_world`]).
/// In the world they run as without it. Five launches (release, the loading A/B of
/// 2026-12-12): process to world 39.0 and 39.5 s with the title's threads off the slow
/// cores against 43.7 and 44.3 on them (the load 8.1-8.5 s against 9.4, the start screen
/// ready about 4 s sooner).
fn title_slow_late() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| slow_late_of(std::env::var("MUD_TITLE_SLOW_LATE").ok().as_deref()))
}

/// [`title_slow_late`] of its variable's value. Pure.
fn slow_late_of(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off"))
}

/// [`title_slow`] as the title's threads are placed now: none before the world with
/// [`title_slow_late`].
fn title_slow_now() -> u32 {
    if title_slow_late() && !crate::launch::in_world() { 0 } else { title_slow() }
}

/// With [`title_slow_late`] and [`title_slow`]: once the world began, the title's threads are
/// placed again, on the slow cores as [`title_slow`] says. Asked at each present
/// ([`follow_plan`]); once.
fn follow_world() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static MOVED: AtomicBool = AtomicBool::new(false);
    if MOVED.load(Relaxed) || !crate::launch::in_world() || !title_slow_late() || title_slow() == 0 {
        return;
    }
    if MOVED.swap(true, Relaxed) {
        return;
    }
    let (all, free) = (process_set(), title_free());
    let title = TITLE.lock().unwrap_or_else(|e| e.into_inner());
    for (n, t) in title.iter().enumerate() {
        title_place_as(t, n, all, free, true);
    }
    tracing::info!(
        threads = title.len(),
        mode = title_slow(),
        "the world began: the title's threads go to the slow cores now, the load having run on every core (MUD_TITLE_SLOW_LATE)"
    );
}

/// The logical processors of group 0 and their efficiency class.
fn processor_classes() -> Vec<(u32, u8)> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the records.
    let ok = unsafe { GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), bytes, &mut bytes, GetCurrentProcess(), 0) };
    let mut out = Vec::new();
    let mut at = 0usize;
    while ok != 0 && at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes as usize {
        // SAFETY: a record inside the buffer; each says its own size.
        let info = unsafe { &*(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_CPU_SET_INFORMATION>()) };
        if info.Size == 0 {
            break;
        }
        // SAFETY: the record's type is CpuSet (the only one there is).
        let set = unsafe { &info.Anonymous.CpuSet };
        if set.Group == 0 {
            out.push((u32::from(set.LogicalProcessorIndex), set.EfficiencyClass));
        }
        at += info.Size as usize;
    }
    out
}

/// The efficiency class of each logical processor of group 0, for
/// `crate::maker` (`MUD_AMD_HYBRID_CORES`).
pub(crate) fn efficiency_classes() -> Vec<u8> {
    processor_classes().into_iter().map(|(_, class)| class).collect()
}

/// The logical processors below the best class, in order, if there is a
/// better one (else none).
fn slow_of(classes: &[(u32, u8)]) -> Vec<u32> {
    let best = classes.iter().map(|c| c.1).max().unwrap_or(0);
    let mut slow: Vec<u32> = classes.iter().filter(|c| c.1 < best && c.0 < usize::BITS).map(|c| c.0).collect();
    slow.sort_unstable();
    slow
}

/// [`slow_of`] this processor, read once.
fn slow_processors() -> &'static [u32] {
    static SLOW: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    SLOW.get_or_init(|| slow_of(&processor_classes()))
}

/// Whether logical processor `processor` is a slow one ([`slow_of`]; never
/// on a processor of one kind), for the list translators' notes of slow
/// calls (`crate::list::thin`).
pub(crate) fn on_slow_core_number(processor: u32) -> bool {
    static MASK: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let mask = *MASK.get_or_init(|| slow_processors().iter().filter(|&&p| p < 64).fold(0, |m, &p| m | 1 << p));
    processor < 64 && mask >> processor & 1 != 0
}

/// Whether the calling thread runs on a slow processor now ([`slow_of`];
/// never on a processor of one kind), for the list translators' line
/// (`crate::list::thin`).
pub(crate) fn on_slow_core() -> bool {
    static MASK: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let mask = *MASK.get_or_init(|| slow_processors().iter().filter(|&&p| p < 64).fold(0, |m, &p| m | 1 << p));
    // SAFETY: a plain query of the calling thread's processor.
    let now = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessorNumber() };
    now < 64 && mask >> now & 1 != 0
}

/// The console's processors of `named` as the slow processors stand for
/// them: its `k`-th as the `k`-th of `slow` (round again past the last).
fn on_slow(named: usize, slow: &[u32]) -> usize {
    if slow.is_empty() {
        return named;
    }
    (0..usize::BITS)
        .filter(|&k| named >> k & 1 != 0)
        .fold(0, |mask, k| mask | 1usize << slow[k as usize % slow.len()])
}

/// What a thread of the title's runs on: [`title_set`], or (`mode`, from
/// [`title_slow`]) the slow processors standing for what it named.
fn title_mask(named: usize, group: u16, all: usize, free: bool, mode: u32, slow: &[u32]) -> usize {
    let set = title_set(named, group, all, free);
    let whole = named.count_ones() >= CONSOLE_PROCESSORS;
    if group != 0 || slow.is_empty() || named == 0 || mode == 0 || (mode == 2 && whole) {
        return set;
    }
    on_slow(named, slow)
}

/// Whether the title's audio thread runs on any of the process's processors
/// (`MUD_AUDIO_THREAD_FREE=1`; off unless set: where [`title_mask`] puts it,
/// which with `MUD_TITLE_SLOW_CORES` is one slow core of its own).
///
/// Added 2026-12-11 for the crackling sound: in three walks the dips and
/// clicks fell where the title's mix ran behind real time (its convolution
/// blocks late, its Opus packets taking three to four times as long), with
/// the frame rate down to 28-37. The audio thread names console processor 13
/// alone, at "time critical", so with `MUD_TITLE_SLOW_CORES=2` it is held to
/// one slow core, whatever the others are doing; with this it may run where
/// the system finds room, ahead of every thread but the system's own.
fn audio_thread_free() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_AUDIO_THREAD_FREE");
        if on {
            tracing::info!("the title's audio thread runs on any processor (MUD_AUDIO_THREAD_FREE)");
        }
        on
    })
}

/// The processors of [`audio_thread_free`]: the process's (`all`) for the
/// title's one thread that names a single console processor of group 0 (its
/// audio thread: all its other sets hold several); `None` for any other.
fn audio_thread_mask(named: usize, group: u16, all: usize) -> Option<usize> {
    (group == 0 && named.count_ones() == 1 && named >> CONSOLE_PROCESSORS == 0 && all != 0).then_some(all)
}

/// Whether the title's audio threads keep the fast cores (`MUD_AUDIO_FAST=1`;
/// off unless set; `MUD_AB` can pick it; 2026-12-12, the crackling sound).
///
/// Why: with `MUD_TITLE_SLOW_CORES=2` (the default on an Intel processor with
/// two kinds of cores) every thread of the title's that names fewer than the
/// console's fourteen processors runs on the slow cores, its audio threads
/// among them: the job worker at "time critical" that runs the mix (it names
/// console processor 13 alone, title+0x2240da0; the mix job title+0x537f810
/// runs title+0x6d8da0, where our Opus, convolution and coprocessor calls come
/// from), the two "time critical" audio helpers (8-13, title+0x43adb20 and
/// title+0x43adbc0) and the audio frame ticker ("audioFrameTimer", above
/// normal, 8-13, title+0x5cb1740). There they share six slow cores with five
/// job workers at "highest" and the five command-recording threads. In
/// play-1797033689 every one of the mixer's calls into ours came from a slow
/// core, its Opus packets taking 58 to 127 us, against 35 to 45 us with the
/// worker mostly on fast cores (play-1797011524, `MUD_AUDIO_THREAD_FREE`), and
/// the mix ran behind. `MUD_TITLE_ANY_MASK` sends the "time critical" threads
/// that name no processor (the "Fake Audio Mixer", a watchdog) to the same
/// 8-13 and so, with the slow-core rule, to the slow cores too.
///
/// With it, on a processor with slow cores, those threads ([`audio_console_set`])
/// run on the fast processors standing for the console's they name (the k-th
/// fast one for console processor k: logical 8-13 of an i9-14900KF, as with the
/// slow-core rule off), the worker with `MUD_AUDIO_THREAD_FREE` on every fast
/// one; with or without `MUD_TITLE_ANY_MASK`. Nothing changes on a processor of
/// one kind.
fn audio_fast() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_AUDIO_FAST") {
        Some(bit) => Err(bit),
        None => {
            // (on by default since 2026-12-12 (the user's drive F: the crackle gone); `0` turns it off.)
            let on = std::env::var_os("MUD_AUDIO_FAST").is_none_or(|v| v != "0");
            if on {
                tracing::info!("the title's audio threads stay on the fast cores (MUD_AUDIO_FAST)");
            }
            Ok(on)
        }
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// The console processor the title's mixing job worker names alone.
const AUDIO_WORKER: usize = 1 << 13;

/// The console's set an audio thread of the title's stands for
/// ([`audio_fast`]), `None` for any other thread: one at "time critical" that
/// named console processor 13 alone (the job worker that mixes); one at "time
/// critical" or "above normal" that named 8-13 (the audio helpers, the audio
/// frame ticker); one at "time critical" that named none (8-13, as
/// `MUD_TITLE_ANY_MASK` has it). Group 0 only. (`named`: as the title named it;
/// `priority`: Windows' numbers.)
fn audio_console_set(named: usize, group: u16, priority: i32) -> Option<usize> {
    use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_TIME_CRITICAL};
    let critical = priority == THREAD_PRIORITY_TIME_CRITICAL;
    match (group, named) {
        (0, AUDIO_WORKER) if critical => Some(AUDIO_WORKER),
        (0, CONSOLE_SECOND) if critical || priority == THREAD_PRIORITY_ABOVE_NORMAL => Some(CONSOLE_SECOND),
        (0, 0) if critical => Some(CONSOLE_SECOND),
        _ => None,
    }
}

/// The processors of an audio thread with [`audio_fast`]: the process's
/// (`all`) fast ones, those not in `slow`, standing for the console's `set`
/// (the k-th fast one for console processor k), or all of them with `free`
/// (`MUD_AUDIO_THREAD_FREE`, the mixing worker). `None` where there are no
/// slow processors (nothing to keep it from) or no fast ones of the process.
fn audio_mask(set: usize, all: usize, slow: &[u32], free: bool) -> Option<usize> {
    let slow_bits = slow.iter().filter(|&&p| p < usize::BITS).fold(0usize, |m, &p| m | 1 << p);
    let fast = all & !slow_bits;
    if slow_bits == 0 || fast == 0 {
        return None;
    }
    if free {
        return Some(fast);
    }
    let of: Vec<u32> = (0..usize::BITS).filter(|&p| fast >> p & 1 != 0).collect();
    Some(on_slow(set, &of))
}

/// Keeps the calling thread, one of ours, off the slow cores: on the
/// process's fast processors, where the processor has two kinds (our audio
/// workers, `mudskipper_hle`'s Opus decoding threads and XMA decoder,
/// 2026-12-12). Whether it was moved.
pub fn keep_off_slow_cores() -> bool {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadAffinityMask};
    let slow = slow_mask();
    let fast = process_set() & !slow;
    if slow == 0 || fast == 0 {
        return false;
    }
    // SAFETY: the calling thread's own pseudo handle; processors of the process.
    unsafe { SetThreadAffinityMask(GetCurrentThread(), fast) != 0 }
}

/// Places the calling thread, one of our audio workers (`mudskipper_hle`'s
/// convolution workers, `MUD_DSP_ASYNC`), with the title's audio: with
/// [`audio_fast`] on the fast processors standing for the console's 8-13,
/// where its audio helpers run; without it, or where it does not apply, off
/// the slow cores ([`keep_off_slow_cores`]). Read when the thread starts.
/// Whether it was moved.
pub fn keep_with_title_audio() -> bool {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadAffinityMask};
    if audio_fast()
        && let Some(mask) = audio_mask(CONSOLE_SECOND, process_set(), slow_processors(), false)
    {
        // SAFETY: the calling thread's own pseudo handle; processors of the process.
        return unsafe { SetThreadAffinityMask(GetCurrentThread(), mask) != 0 };
    }
    keep_off_slow_cores()
}

/// Whether the calling thread runs on a slow processor now ([`on_slow_core`]),
/// for the audio timing line (`mudskipper_hle`'s `audio::timing`).
pub fn thread_on_slow_core() -> bool {
    on_slow_core()
}

/// Puts `t` on the processors it is to run on now. Whether the system did.
fn title_place(t: &TitleThread, n: usize, all: usize, free: bool) -> bool {
    title_place_as(t, n, all, free, false)
}

/// [`title_place`]; `again`: told again after it was placed ([`title_settle`]),
/// where a thread that named no processor, [`title_any_mask`] off, is given
/// every processor of the process by name (the system takes an empty set as
/// every processor of the group, as it did the first time).
fn title_place_as(t: &TitleThread, n: usize, all: usize, free: bool, again: bool) -> bool {
    use windows_sys::Win32::System::Threading::{SetThreadGroupAffinity, SetThreadIdealProcessor};
    let mode = title_slow_now();
    let slow = if mode == 0 { &[][..] } else { slow_processors() };
    let named = console_named(t.named.Mask, t.named.Group, t.critical, title_any_mask());
    let mut set = t.named;
    set.Mask = title_mask(named, t.named.Group, all, free, mode, slow);
    // `MUD_AUDIO_THREAD_FREE=1`: the audio thread on any processor.
    if audio_thread_free()
        && let Some(mask) = audio_thread_mask(named, t.named.Group, all)
    {
        set.Mask = mask;
    }
    // `MUD_AUDIO_FAST=1`: the title's audio threads on the fast cores, never
    // the slow ones (whatever `MUD_TITLE_SLOW_CORES`, `MUD_TITLE_ANY_MASK`
    // and `MUD_AUDIO_THREAD_FREE` say).
    if audio_fast()
        && let Some(console) = audio_console_set(t.named.Mask, t.named.Group, t.priority)
        && let Some(mask) = audio_mask(console, all, slow_processors(), audio_thread_free() && console == AUDIO_WORKER)
    {
        set.Mask = mask;
        if !again {
            tracing::info!(
                thread = t.id,
                priority = t.priority,
                named = format_args!("{:#x}", t.named.Mask),
                runs_on = format_args!("{mask:#x}"),
                "a thread of the title's audio kept on the fast cores (MUD_AUDIO_FAST)"
            );
        }
    }
    if again && set.Mask == 0 && t.named.Group == 0 && all != 0 {
        set.Mask = all;
    }
    let moved = set.Mask != title_set(named, t.named.Group, all, free);
    // SAFETY: a handle kept open; plain data.
    let done = unsafe { SetThreadGroupAffinity(t.handle as _, &set, std::ptr::null_mut()) } != 0;
    if done
        && free
        && !moved
        && t.named.Group == 0
        && let Some(p) = title_ideal(n, all)
    {
        // SAFETY: as above.
        unsafe { SetThreadIdealProcessor(t.handle as _, p) };
    }
    done
}

/// The title names the processors `thread` runs on. Gives what it named
/// before (or the system's set, the first time); `None`: the system refused
/// (its last error stands).
// (`thread` is a handle the system checks, not memory read here.)
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn title_names_processors(
    thread: *mut std::ffi::c_void,
    named: windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY,
) -> Option<windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        GetThreadGroupAffinity, GetThreadId, OpenThread, SetThreadGroupAffinity, THREAD_QUERY_INFORMATION,
        THREAD_SET_INFORMATION, THREAD_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: plain calls with the title's handle and data of ours.
    unsafe {
        let mut before = named;
        if GetThreadGroupAffinity(thread, &mut before) == 0 {
            return None;
        }
        let id = GetThreadId(thread);
        let handle = OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_INFORMATION | THREAD_SYNCHRONIZE, 0, id);
        if handle.is_null() {
            return (SetThreadGroupAffinity(thread, &named, std::ptr::null_mut()) != 0).then_some(before);
        }
        let mut title = TITLE.lock().unwrap_or_else(|e| e.into_inner());
        // (Ids are used again; a thread that ended is no longer ours to place.)
        title.retain(|t| {
            let over = WaitForSingleObject(t.handle as _, 0) == WAIT_OBJECT_0;
            if t.id == id && !over {
                before = t.named;
            }
            if over || t.id == id {
                CloseHandle(t.handle as _);
            }
            !over && t.id != id
        });
        // (The title sets a thread's priority before its processors:
        // title+0x1ad0fd0.)
        let priority = windows_sys::Win32::System::Threading::GetThreadPriority(handle);
        let critical = priority == windows_sys::Win32::System::Threading::THREAD_PRIORITY_TIME_CRITICAL;
        let t = TitleThread { id, handle: handle as usize, named, critical, priority };
        // (`MUD_KEEP_BOOST`: the title's own threads without the boost, as
        // it asked for the process.)
        boost_title_thread(t.handle);
        if named.Mask == 0 && named.Group == 0 && title_any_mask() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::info!(
                    critical,
                    "a thread of the title's names no processor (its \"any\", 0 where the PC has 32 logical processors): \
                     given the console's 0-13, or 8-13 at \"time critical\", as its other threads (MUD_TITLE_ANY_MASK)"
                );
            });
        }
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (all, free) = (process_set(), title_free());
        if n == 0 {
            tracing::info!(
                free,
                processors = all.count_ones(),
                "the title's threads run on any processor, not on the console's it names (MUD_TITLE_FREE=0: on those)"
            );
            let mode = title_slow();
            if mode != 0 {
                let slow = slow_processors();
                tracing::info!(
                    mode,
                    slow = slow.len(),
                    "the title's threads on the slow cores (MUD_TITLE_SLOW_CORES; 1: all, 2: all but those named every processor){}",
                    if slow.is_empty() { ": none here, all cores of one class" } else { "" }
                );
            }
        }
        let done = title_place(&t, n, all, free);
        title.push(t);
        done.then_some(before)
    }
}

/// The processors the title named for `thread`, if it did.
// (`thread` is a handle the system checks, not memory read here.)
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn title_named_processors(
    thread: *mut std::ffi::c_void,
) -> Option<windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY> {
    // SAFETY: a plain query with the title's handle.
    let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(thread) };
    let title = TITLE.lock().unwrap_or_else(|e| e.into_inner());
    title.iter().find(|t| id != 0 && t.id == id).map(|t| t.named)
}

/// The title's threads placed as [`title_free`] and [`title_any_mask`] say
/// now (they may have changed: `MUD_AB`).
fn title_settle() {
    static WAS: std::sync::Mutex<Option<(bool, bool, bool)>> = std::sync::Mutex::new(None);
    let (free, any, audio) = (title_free(), title_any_mask(), audio_fast());
    if WAS.lock().unwrap_or_else(|e| e.into_inner()).replace((free, any, audio)) == Some((free, any, audio)) {
        return;
    }
    let all = process_set();
    for (n, t) in TITLE.lock().unwrap_or_else(|e| e.into_inner()).iter().enumerate() {
        title_place_as(t, n, all, free, true);
    }
}

/// The console's processors 0 to 13: the set its main, render and submission
/// threads name, and what the title means by "any processor" there.
const CONSOLE_ALL: usize = (1 << CONSOLE_PROCESSORS) - 1;

/// The console's second core complex, processors 8 to 13: where the title's
/// own audio helpers ("time critical") run.
const CONSOLE_SECOND: usize = 0x3f00;

/// Whether a thread of the title's that names no processor runs on the
/// console's processors as its other threads do (`MUD_TITLE_ANY_MASK=1`;
/// off by default; `MUD_AB` can pick it; the decompile plan's R1.11, made for
/// a processor with two kinds of cores, 2026-12-12).
///
/// Why: the title makes its "any processor" mask once
/// (title+0x1ad0ef0) from the logical processors Windows reports:
/// `~(-1 << (n & 31))`, 32 bits. The console's 14 give 0x3fff; a PC with 32
/// logical processors (an i9-14900KF) gives 0. The system takes an empty set
/// as every processor of the group (`SetThreadGroupAffinity` succeeds and
/// the thread runs on all 32: checked on this PC, 2026-12-12), so those
/// threads (its submission thread title+0x2481e90, the "Fake Audio Mixer" and
/// a watchdog at "time critical", aiNav, network, telemetry and others) run
/// on any of the 32: on the fast core our submitting thread is given
/// (`MUD_LANE_CORE`) and among its helpers, the mixer above them all.
///
/// With it such a thread stands for the console's 0 to 13
/// ([`CONSOLE_ALL`]), so the rules for the title's other threads place it
/// (`MUD_TITLE_SLOW_CORES=2` keeps that set on the fast cores the title names,
/// 0 to 13), and one at "time critical" for the console's 8 to 13
/// ([`CONSOLE_SECOND`], its audio helpers' set: with `MUD_TITLE_SLOW_CORES`
/// the slow cores, else logical 8 to 13, never the last fast core; with
/// `MUD_AUDIO_FAST` the fast ones standing for 8 to 13 in either case).
fn title_any_mask() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_TITLE_ANY_MASK") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_TITLE_ANY_MASK")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// The console's processors a thread of the title's that named `named` (in
/// group `group`) stands for: what it named; with `any` ([`title_any_mask`])
/// and nothing named in group 0, [`CONSOLE_ALL`], or [`CONSOLE_SECOND`] for
/// one at "time critical" (`critical`).
fn console_named(named: usize, group: u16, critical: bool, any: bool) -> usize {
    match (any && named == 0 && group == 0, critical) {
        (false, _) => named,
        (true, false) => CONSOLE_ALL,
        (true, true) => CONSOLE_SECOND,
    }
}

/// Whether our threads keep the system's priority boost when the title turns
/// it off for the process (`MUD_KEEP_BOOST=1`; off by default; `MUD_AB` can
/// pick it; the decompile plan's R1.13, chapter 6 P7, 2026-12-12).
///
/// Why: at its start the title calls `SetProcessPriorityBoost(itself, TRUE)`
/// (title+0x21b5ce0), and that is every thread of the process: our
/// submitting thread, its helpers and the list translators lose the boost a
/// thread is given when what it waited for is done. Our line's thread works
/// in pieces it shares with helpers and waits for (the user's drive C,
/// play-1797030984: it ran on the processor 54-61 % of its 23-27 ms of work a
/// frame, the card idle 7-9 ms a frame behind it), and those helpers run at
/// "above normal" beside the title's main threads at the same priority on
/// the same cores: woken without the boost, one waits for the other's turn
/// to end. With it the process keeps the boost and the title's own threads
/// (those that named processors, and the one that asked) are each told to go
/// without it, as it asked: on the console nothing boosts them. Off: the
/// title's call goes to the system as before.
fn keep_boost() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_KEEP_BOOST") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_KEEP_BOOST")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// What the title asked of the process's boost: 0 nothing (yet), 1 off, 2 on.
static TITLE_BOOST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The thread of the title's that asked ([`title_sets_process_boost`], its
/// main thread), a handle of ours (0: none).
static BOOST_ASKER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The title's `SetProcessPriorityBoost` ([`keep_boost`]): for another
/// process, or with the switch off, the system's; else noted, and the boost
/// given as [`boost_settle`] says. Whether it was done.
// (`process` is a handle the system checks, not memory read here.)
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn title_sets_process_boost(process: *mut std::ffi::c_void, disable: i32) -> i32 {
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, GetCurrentThreadId, GetProcessId, OpenThread, SetProcessPriorityBoost,
        THREAD_QUERY_INFORMATION, THREAD_SET_INFORMATION,
    };
    // SAFETY: the title's handle, which the system checks; our own id.
    if unsafe { GetProcessId(process) != GetCurrentProcessId() } {
        // SAFETY: as above.
        return unsafe { SetProcessPriorityBoost(process, disable) };
    }
    TITLE_BOOST.store(if disable != 0 { 1 } else { 2 }, Relaxed);
    if BOOST_ASKER.load(Relaxed) == 0 {
        // SAFETY: the calling thread, the title's; the handle stays open.
        let thread = unsafe { OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_INFORMATION, 0, GetCurrentThreadId()) };
        if !thread.is_null() && BOOST_ASKER.compare_exchange(0, thread as usize, Relaxed, Relaxed).is_err() {
            // SAFETY: the handle just opened.
            unsafe { CloseHandle(thread) };
        }
    }
    i32::from(boost_settle())
}

/// A thread of the title's that just named its processors (before it runs:
/// title+0x1ad0fd0 resumes it after): without the boost, where
/// [`keep_boost`] left it to the process's (which keeps it) and the title
/// turned the boost off.
fn boost_title_thread(handle: usize) {
    use windows_sys::Win32::System::Threading::SetThreadPriorityBoost;
    if TITLE_BOOST.load(std::sync::atomic::Ordering::Relaxed) == 1 && keep_boost() {
        // SAFETY: a handle of ours with the right to set it.
        unsafe { SetThreadPriorityBoost(handle as _, 1) };
    }
}

/// What the threads' boost is to be, from what the title asked (`asked`:
/// [`TITLE_BOOST`]) and [`keep_boost`] (`keep`): whether the process's and
/// ours are without it, whether the title's are (`None`: nothing asked).
fn boost_plan(asked: u8, keep: bool) -> Option<(bool, bool)> {
    let off = match asked {
        1 => true,
        2 => false,
        _ => return None,
    };
    Some((off && !keep, off))
}

/// The boost given as [`boost_plan`] says now: the process's (which the
/// system gives every thread of it, and each one made later), then each of
/// ours that asked for processors and each list translator, then each of the
/// title's. Whether the system took the process's.
fn boost_settle() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessPriorityBoost, SetProcessPriorityBoost, SetThreadPriorityBoost,
    };
    let Some((ours_off, theirs_off)) = boost_plan(TITLE_BOOST.load(Relaxed), keep_boost()) else {
        return true;
    };
    // SAFETY: our own process.
    let done = unsafe { SetProcessPriorityBoost(GetCurrentProcess(), i32::from(ours_off)) } != 0;
    let mut ours = 0usize;
    let mut theirs = 0usize;
    for a in ASKED.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: a handle kept open, with the right to set it.
        ours += usize::from(unsafe { SetThreadPriorityBoost(a.thread as _, i32::from(ours_off)) } != 0);
    }
    for &thread in LISTS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: as above.
        ours += usize::from(unsafe { SetThreadPriorityBoost(thread as _, i32::from(ours_off)) } != 0);
    }
    for t in TITLE.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: as above.
        theirs += usize::from(unsafe { SetThreadPriorityBoost(t.handle as _, i32::from(theirs_off)) } != 0);
    }
    let asker = BOOST_ASKER.load(Relaxed);
    if asker != 0 {
        // SAFETY: as above.
        theirs += usize::from(unsafe { SetThreadPriorityBoost(asker as _, i32::from(theirs_off)) } != 0);
    }
    let mut process_off = 0;
    // SAFETY: our own process; a word to fill in.
    unsafe { GetProcessPriorityBoost(GetCurrentProcess(), &mut process_off) };
    tracing::info!(
        keep = !ours_off && theirs_off,
        process_off = process_off != 0,
        ours,
        theirs,
        theirs_off,
        "the system's priority boost: the process's and ours, then the title's threads, each told (MUD_KEEP_BOOST; off: as the \
         title asked for the process)"
    );
    done
}

/// Where `MUD_AB` changes [`keep_boost`], [`title_any_mask`] or
/// [`audio_fast`]: the threads told again when the phase has changed any of
/// them since the last call. Asked at each present ([`follow_plan`]).
fn follow_title() {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static WAS: AtomicU32 = AtomicU32::new(u32::MAX);
    if ["MUD_KEEP_BOOST", "MUD_TITLE_ANY_MASK", "MUD_AUDIO_FAST"].iter().all(|s| crate::ab::bit(s).is_none()) {
        return;
    }
    let now = u32::from(keep_boost()) | u32::from(title_any_mask()) << 1 | u32::from(audio_fast()) << 2;
    let was = WAS.swap(now, Relaxed);
    if was == now {
        return;
    }
    if was == u32::MAX || (was ^ now) & 1 != 0 {
        boost_settle();
    }
    title_settle();
}

/// The slow logical processors as a mask ([`slow_of`]; 0 on a processor of
/// one kind), for a thread of ours that is to stay off the fast ones
/// (`crate::queue::behind`'s sampler of the line's thread).
pub(crate) fn slow_mask() -> usize {
    slow_processors().iter().filter(|&&p| p < usize::BITS).fold(0, |m, &p| m | 1 << p)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_title_goes_to_the_slow_cores_late_unless_asked_not_to() {
        assert!(super::slow_late_of(None));
        assert!(super::slow_late_of(Some("1")));
        assert!(!super::slow_late_of(Some("0")));
        assert!(!super::slow_late_of(Some(" off ")));
    }

    use super::*;

    #[test]
    fn the_lane_core_follows_its_own_variable_where_mud_ab_does_not_name_it() {
        // (The tests run without `MUD_AB`: nothing to follow, nothing settled.)
        if std::env::var_os("MUD_AB").is_none() {
            assert_eq!(lane_core_ab(), None);
            follow_lane_core();
            assert_eq!(lane_core(), std::env::var_os("MUD_LANE_CORE").is_some_and(|v| v == "1"));
        }
    }

    #[test]
    fn the_fast_cores_are_those_of_the_best_class_if_there_is_a_worse_one() {
        assert_eq!(fast_by_class(&[(256, 1, 0), (257, 1, 0), (258, 0, 2)]), [256, 257]);
        assert!(fast_by_class(&[(256, 0, 0), (257, 0, 1)]).is_empty());
        let three = [(256, 1, 0), (257, 1, 0), (258, 0, 2)];
        assert!(one_core(&three, &fast_by_class(&three)).is_none());
        let eight: Vec<(u32, u8, u8)> = (0..16).map(|n| (n, 1, n as u8 / 2 * 2)).chain((16..24).map(|n| (n, 0, n as u8))).collect();
        let (own, others) = one_core(&eight, &fast_by_class(&eight)).unwrap();
        assert_eq!((own, others.len()), (vec![14, 15], 22));
        assert!(fast_by_class(&[]).is_empty());
        assert!(!cpu_sets().is_empty());
        let (cores, threads) = cores_and_threads().expect("this PC's processor");
        assert!(cores >= 1 && cores <= threads, "{cores} cores, {threads} threads");
        std::thread::spawn(|| keep_on_fast_cores("test")).join().unwrap();
    }

    #[test]
    fn the_titles_threads_run_anywhere_or_where_it_says() {
        // A 9950X3D: 32 processors; what the title names there.
        let all = u32::MAX as usize;
        for named in [0xff, 0x1f00, 0x3fff, 0x2000] {
            assert_eq!(title_set(named, 0, all, true), all);
            assert_eq!(title_set(named, 0, all, false), named);
        }
        // Another group, or the process's set not known: as it says.
        assert_eq!(title_set(0xff, 1, all, true), 0xff);
        assert_eq!(title_set(0xff, 0, 0, true), 0xff);
        // Each core once before any a second time.
        let ideal: Vec<u32> = (0..33).filter_map(|n| title_ideal(n, all)).collect();
        assert_eq!(ideal[..4], [0, 2, 4, 6]);
        assert_eq!(ideal[15..18], [30, 1, 3]);
        assert_eq!((ideal[31], ideal[32]), (31, 0));
        assert_eq!(title_ideal(3, 0), None);
        assert_eq!(title_ideal(1, 0b1010), Some(3));
    }

    /// `MUD_AUDIO_THREAD_FREE`: only the thread that names one console
    /// processor (the audio thread, 13 alone) is let free, onto every
    /// processor of the process.
    #[test]
    fn only_the_audio_thread_is_let_free() {
        let all = (1usize << 32) - 1;
        assert_eq!(audio_thread_mask(1 << 13, 0, all), Some(all));
        assert_eq!(audio_thread_mask(1 << 3, 0, all), Some(all));
        assert_eq!(audio_thread_mask(0x3f00, 0, all), None, "a set of several");
        assert_eq!(audio_thread_mask(0x3fff, 0, all), None, "the main threads' set");
        assert_eq!(audio_thread_mask(1 << 13, 1, all), None, "another group");
        assert_eq!(audio_thread_mask(1 << 20, 0, all), None, "not a console processor");
        assert_eq!(audio_thread_mask(1 << 13, 0, 0), None, "the process's set not known");
    }

    #[test]
    fn the_titles_threads_go_to_the_slow_cores_when_asked() {
        // An i9-14900K: logical processors 0 to 15 fast (eight cores, two
        // threads each), 16 to 31 slow; group 0.
        let classes: Vec<(u32, u8)> = (0..16).map(|p| (p, 1)).chain((16..32).map(|p| (p, 0))).collect();
        let slow = slow_of(&classes);
        assert_eq!(slow, (16..32).collect::<Vec<u32>>());
        // All of one class (a Ryzen): none.
        assert!(slow_of(&(0..32).map(|p| (p, 0)).collect::<Vec<_>>()).is_empty());
        assert!(slow_of(&[]).is_empty());
        // The console's processor k is the k-th slow one; sets stay apart.
        assert_eq!(on_slow(0xff, &slow), 0xff << 16);
        assert_eq!(on_slow(0x1f00, &slow), 0x1f00 << 16);
        assert_eq!(on_slow(0x3fff, &slow), 0x3fff << 16);
        assert_eq!(on_slow(0x2000, &slow), 1 << 29);
        // Fewer slow processors than the console's: round again.
        assert_eq!(on_slow(0b10_0001, &[20, 21, 22, 23]), 1 << 20 | 1 << 21);
        assert_eq!(on_slow(0xff, &[]), 0xff);

        let all = u32::MAX as usize;
        for free in [false, true] {
            for named in [0xff, 0x1f00, 0x3fff, 0x2000, 0x1] {
                // Off, or nothing slow: as before.
                assert_eq!(title_mask(named, 0, all, free, 0, &slow), title_set(named, 0, all, free));
                assert_eq!(title_mask(named, 0, all, free, 1, &[]), title_set(named, 0, all, free));
                // Another group: as it says.
                assert_eq!(title_mask(named, 1, all, free, 1, &slow), title_set(named, 1, all, free));
                // 1: all of them on the slow cores.
                assert_eq!(title_mask(named, 0, all, free, 1, &slow), on_slow(named, &slow));
                // 2: all but those that named every processor of the console's.
                let want = if named == 0x3fff { title_set(named, 0, all, free) } else { on_slow(named, &slow) };
                assert_eq!(title_mask(named, 0, all, free, 2, &slow), want);
            }
        }
        // An empty set is the system's to refuse, as before.
        assert_eq!(title_mask(0, 0, all, false, 1, &slow), 0);
        // Processors the PC does not have (twelve threads: 0 to 11) stand
        // for the console's as the PC's in turn; a set it has stays.
        let twelve = 0xfff;
        assert_eq!(title_set(0x3fff, 0, twelve, false), twelve);
        assert_eq!(title_set(0x2000, 0, twelve, false), 1 << 1);
        assert_eq!(title_set(0x1f00, 0, twelve, false), 0xf00 | 1);
        assert_eq!(title_set(0xff, 0, twelve, false), 0xff);
        // Every set fits a PC of 14 threads or more: as named.
        for named in [0xff, 0x1f00, 0x3fff, 0x2000, 0x1] {
            assert_eq!(title_set(named, 0, all, false), named);
            assert_eq!(title_set(named, 0, 0x3fff, false), named);
        }
        // Not known, or another group: as named.
        assert_eq!(title_set(0x3fff, 0, 0, false), 0x3fff);
        assert_eq!(title_set(0x3fff, 1, twelve, false), 0x3fff);
        // This processor answers.
        assert!(!processor_classes().is_empty());
    }

    #[test]
    fn translators_prefer_the_complex_the_frame_does_not_wait_on() {
        let sets: Vec<(u32, u8, u8)> = (0..32).map(|n| (256 + n, 0, n as u8 / 2)).collect();
        let fast: Vec<u32> = (256..272).collect();
        assert_eq!(list_sets(&sets, &fast, true, 2), (272..288).collect::<Vec<u32>>());
        assert_eq!(list_sets(&sets, &fast, true, 3), (272..288).collect::<Vec<u32>>());
        assert!(list_sets(&sets, &fast, false, 2).is_empty());
        assert_eq!(list_sets(&sets, &fast, false, 3), fast);
        // All alike: none to prefer.
        assert!(list_sets(&sets, &[], true, 2).is_empty());
        let run = std::thread::spawn(translates);
        run.join().unwrap();
        lists_settle();
    }

    #[test]
    fn what_the_title_named_is_what_it_is_told() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY;
        use windows_sys::Win32::System::Threading::GetThreadGroupAffinity;
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ = wait.recv();
        });
        let handle = thread.as_raw_handle();
        let all = process_set();
        assert!(all != 0);
        let set = |mask: usize| GROUP_AFFINITY { Mask: mask, Group: 0, Reserved: [0; 3] };
        let runs_on = || {
            let mut now = set(0);
            // SAFETY: a live thread and a record to fill in.
            assert_ne!(unsafe { GetThreadGroupAffinity(handle, &mut now) }, 0);
            now.Mask
        };
        assert!(title_named_processors(handle).is_none());
        let first = title_names_processors(handle, set(1)).expect("set");
        assert_eq!(first.Mask, all, "what the system had");
        assert_eq!(title_named_processors(handle).map(|n| n.Mask), Some(1));
        let wanted = |mask: usize| if title_free() { all } else { mask };
        assert_eq!(runs_on(), wanted(1));
        // Again: the title is told what it named, and each way of placing it
        // holds.
        assert_eq!(title_names_processors(handle, set(2)).map(|b| b.Mask), Some(1));
        let title = TITLE.lock().unwrap();
        let t = title.iter().find(|t| t.named.Mask == 2).expect("kept");
        assert!(title_place(t, 0, all, false) && runs_on() == 2);
        assert!(title_place(t, 0, all, true) && runs_on() == all);
        drop(title);
        go.send(()).unwrap();
        thread.join().unwrap();
        assert!(title_names_processors(handle, set(1)).is_none() || title_named_processors(handle).is_some());
    }

    /// `MUD_TITLE_ANY_MASK`: a thread that names no processor stands for
    /// the console's 0-13, at "time critical" for 8-13; then the title's other
    /// rules place it.
    #[test]
    fn a_thread_that_names_no_processor_stands_for_the_consoles() {
        assert_eq!(CONSOLE_ALL, 0x3fff);
        // Off: as named (an empty set, which the system takes as all).
        assert_eq!(console_named(0, 0, false, false), 0);
        assert_eq!(console_named(0, 0, true, false), 0);
        // On: the console's sets; one that named some, or another group, as named.
        assert_eq!(console_named(0, 0, false, true), 0x3fff);
        assert_eq!(console_named(0, 0, true, true), 0x3f00);
        assert_eq!(console_named(0xff, 0, true, true), 0xff);
        assert_eq!(console_named(0, 1, false, true), 0);
        // An i9-14900KF with `MUD_TITLE_SLOW_CORES=2`: "any" stays with the
        // main threads on fast logical 0-13, the time-critical one goes to the
        // slow cores with the title's audio helpers, never fast 14-15.
        let slow: Vec<u32> = (16..32).collect();
        let all = u32::MAX as usize;
        assert_eq!(title_mask(console_named(0, 0, false, true), 0, all, false, 2, &slow), 0x3fff);
        let critical = title_mask(console_named(0, 0, true, true), 0, all, false, 2, &slow);
        assert_eq!(critical, 0x3f00 << 16);
        // Without the slow-core rule: the console's 8-13 as logical 8-13.
        assert_eq!(title_mask(console_named(0, 0, true, true), 0, all, false, 0, &slow), 0x3f00);
        assert_eq!(critical & 0xc000, 0);
    }

    /// `MUD_AUDIO_FAST`: the title's audio threads, and only they, stand for
    /// the console's sets they name on the fast processors, never the slow
    /// ones, whatever the slow-core rule and "any" made of them.
    #[test]
    fn the_titles_audio_threads_stay_on_the_fast_cores() {
        use windows_sys::Win32::System::Threading::{
            THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL,
        };
        let (critical, above) = (THREAD_PRIORITY_TIME_CRITICAL, THREAD_PRIORITY_ABOVE_NORMAL);
        // The mixing worker, the helpers, the frame ticker, "any" at time critical.
        assert_eq!(audio_console_set(0x2000, 0, critical), Some(0x2000));
        assert_eq!(audio_console_set(0x3f00, 0, critical), Some(0x3f00));
        assert_eq!(audio_console_set(0x3f00, 0, above), Some(0x3f00));
        assert_eq!(audio_console_set(0, 0, critical), Some(0x3f00));
        // Not audio: job workers (8-12 or 8-13 at "highest"), the recording
        // threads, "any" below time critical, one processor below it, another group.
        assert_eq!(audio_console_set(0x1f00, 0, THREAD_PRIORITY_HIGHEST), None);
        assert_eq!(audio_console_set(0x3f00, 0, THREAD_PRIORITY_HIGHEST), None);
        assert_eq!(audio_console_set(0x1f00, 0, THREAD_PRIORITY_NORMAL), None);
        assert_eq!(audio_console_set(0, 0, THREAD_PRIORITY_NORMAL), None);
        assert_eq!(audio_console_set(0x2000, 0, THREAD_PRIORITY_NORMAL), None);
        assert_eq!(audio_console_set(0x2000, 1, critical), None);
        // An i9-14900KF: fast logical 0-15, slow 16-31.
        let slow: Vec<u32> = (16..32).collect();
        let all = u32::MAX as usize;
        assert_eq!(audio_mask(0x3f00, all, &slow, false), Some(0x3f00));
        assert_eq!(audio_mask(0x2000, all, &slow, false), Some(0x2000));
        assert_eq!(audio_mask(0x2000, all, &slow, true), Some(0xffff), "free: every fast one");
        // What the slow-core rule and "any" made of them before, for contrast.
        assert_eq!(title_mask(0x3f00, 0, all, false, 2, &slow), 0x3f00 << 16);
        assert_eq!(title_mask(console_named(0, 0, true, true), 0, all, false, 2, &slow), 0x3f00 << 16);
        // Six fast processors (0-5) and slow 6-15: the console's 8-13 as the
        // fast 2-5, 0 and 1; never a slow one.
        let slow: Vec<u32> = (6..16).collect();
        let mask = audio_mask(0x3f00, 0xffff, &slow, false).unwrap();
        assert_eq!(mask, 0b11_1111);
        assert_eq!(mask & 0xffc0, 0);
        // A processor of one kind, or a process with no fast processor: as before.
        assert_eq!(audio_mask(0x3f00, all, &[], false), None);
        assert_eq!(audio_mask(0x3f00, 0xffc0, &slow, false), None);
    }

    /// A thread of the title's that named no processor, the switch off: on
    /// every processor, as the system takes an empty set (checked on this
    /// PC), the first time and when told again (a `MUD_AB` phase that had
    /// placed it ends).
    #[test]
    fn a_thread_that_named_none_runs_on_all() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY;
        use windows_sys::Win32::System::Threading::GetThreadGroupAffinity;
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ = wait.recv();
        });
        let handle = thread.as_raw_handle();
        let all = process_set();
        let none = GROUP_AFFINITY { Mask: 0, Group: 0, Reserved: [0; 3] };
        let runs_on = || {
            let mut now = none;
            // SAFETY: a live thread and a record to fill in.
            assert_ne!(unsafe { GetThreadGroupAffinity(handle, &mut now) }, 0);
            now.Mask
        };
        let want = if title_any_mask() { 0x3fff & all } else { all };
        assert!(title_names_processors(handle, none).is_some(), "the system takes an empty set");
        assert_eq!(runs_on(), want);
        // SAFETY: a live thread of the test.
        let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(handle) };
        let title = TITLE.lock().unwrap();
        let t = title.iter().find(|t| t.named.Mask == 0 && t.id == id).expect("noted");
        assert!(title_place_as(t, 0, all, false, true));
        assert_eq!(runs_on(), want);
        drop(title);
        go.send(()).unwrap();
        thread.join().unwrap();
    }

    /// `MUD_KEEP_BOOST`: what each thread is told, and the system's calls as
    /// they are used.
    #[test]
    fn the_title_turns_the_boost_off_and_ours_keep_it_only_with_the_switch() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetProcessPriorityBoost, GetThreadPriorityBoost, SetThreadPriorityBoost,
        };
        // (ours off, the title's off)
        assert_eq!(boost_plan(0, true), None, "nothing asked: nothing told");
        assert_eq!(boost_plan(1, false), Some((true, true)), "off: as the title asked, every thread");
        assert_eq!(boost_plan(1, true), Some((false, true)), "on: ours keep it");
        assert_eq!(boost_plan(2, true), Some((false, false)));
        assert_eq!(boost_plan(2, false), Some((false, false)));
        // Another process's handle (none here) goes to the system, which
        // refuses it, and nothing is noted.
        assert_eq!(title_sets_process_boost(std::ptr::null_mut(), 1), 0);
        assert_eq!(TITLE_BOOST.load(std::sync::atomic::Ordering::Relaxed), 0);
        // A thread told without it reads so, and with it again.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ = wait.recv();
        });
        let handle = thread.as_raw_handle();
        let mut off = 0;
        // SAFETY: a live thread of the test; words to fill in.
        unsafe {
            assert_ne!(SetThreadPriorityBoost(handle, 1), 0);
            assert_ne!(GetThreadPriorityBoost(handle, &mut off), 0);
            assert_eq!(off, 1);
            assert_ne!(SetThreadPriorityBoost(handle, 0), 0);
            assert_ne!(GetThreadPriorityBoost(handle, &mut off), 0);
            assert_eq!(off, 0);
        }
        go.send(()).unwrap();
        thread.join().unwrap();
        // The process: told as the title asks while the switch is off (as
        // before), then given back.
        if !keep_boost() {
            // SAFETY: our own process's pseudo handle.
            let process = unsafe { GetCurrentProcess() };
            assert_eq!(title_sets_process_boost(process, 1), 1);
            // SAFETY: our own process; a word to fill in.
            unsafe { GetProcessPriorityBoost(process, &mut off) };
            assert_eq!(off, 1);
            assert_eq!(title_sets_process_boost(process, 0), 1);
            // SAFETY: as above.
            unsafe { GetProcessPriorityBoost(process, &mut off) };
            assert_eq!(off, 0);
        }
    }

    #[test]
    fn the_lane_stands_level_with_the_titles_workers() {
        let of = |what| priority_of(part_of(what), true);
        assert_eq!((of("mudskipper-submit"), of("mudskipper-wide"), of("mudskipper-land")), (2, 1, 1));
        assert_eq!((of("mudskipper-relay"), of("mudskipper-heap-sync"), of("mudskipper-textures")), (1, 1, 0));
        let before = |what| priority_of(part_of(what), false);
        assert_eq!((before("mudskipper-submit"), before("mudskipper-wide")), (1, 0));
    }

    /// Threads like the title's and ours in a dense place (their number,
    /// processors, priorities and shares of time as read from the running
    /// title and the profile of play-20261128-170540), and what a piece of the
    /// submitting thread's work takes among them: 0.5 ms of its own, then 7
    /// parts of 0.3 ms shared with six helpers. With the title's threads on the
    /// console's processors and free, and with the priorities raised or not.
    #[test]
    #[ignore = "loads the machine for half a minute; its numbers mean something with nothing else running"]
    fn a_piece_of_the_lanes_work_beside_the_titles_threads() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
        use std::sync::{Arc, Barrier};
        use std::time::{Duration, Instant};
        use windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY;
        use windows_sys::Win32::System::Threading::*;
        // An amount of work, not a time: so many rounds, as many as take a
        // microsecond on a processor that does nothing else.
        let rounds = |n: u64| {
            let mut x = 1u64;
            for i in 0..n {
                x = std::hint::black_box(x.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ i);
            }
            std::hint::black_box(x);
        };
        let of_a_us = (0..20)
            .map(|_| {
                let began = Instant::now();
                rounds(1_000_000);
                1_000_000 / (began.elapsed().as_micros() as u64).max(1)
            })
            .max()
            .unwrap_or(1);
        let spin = move |us: u64| rounds(us * of_a_us);
        let all = process_set();
        let sets = cpu_sets();
        let fast = fast_sets(&sets, false);
        let keep = |fast: &[u32]| {
            // SAFETY: this thread and the system's own set ids.
            unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), fast.as_ptr(), fast.len() as u32) };
        };
        for (free, raised) in [(false, false), (false, true), (true, false), (true, true), (false, false), (true, true)] {
            let stop = Arc::new(AtomicBool::new(false));
            let mut threads = Vec::new();
            let mut load = |count: usize, mask: Option<usize>, priority: i32, percent: u64, ours: bool| {
                for _ in 0..count {
                    let (stop, fast) = (stop.clone(), fast.clone());
                    let n = threads.len();
                    threads.push(std::thread::spawn(move || {
                        // SAFETY: this thread's own placing.
                        unsafe {
                            SetThreadPriority(GetCurrentThread(), priority);
                            if let Some(mask) = mask {
                                let on = title_set(mask, 0, all, free);
                                let set = GROUP_AFFINITY { Mask: on, Group: 0, Reserved: [0; 3] };
                                SetThreadGroupAffinity(GetCurrentThread(), &set, std::ptr::null_mut());
                                if let Some(p) = title_ideal(n, all).filter(|_| free) {
                                    SetThreadIdealProcessor(GetCurrentThread(), p);
                                }
                            }
                        }
                        if ours {
                            keep(&fast);
                        }
                        // Pieces of 0.3 to 3 ms, the rest of the time asleep;
                        // the share kept over the run.
                        let mut x = n as u64 * 0x9E37_79B9 + 1;
                        let began = Instant::now();
                        let mut did = 0u64;
                        while !stop.load(Relaxed) {
                            x ^= x << 13;
                            x ^= x >> 7;
                            x ^= x << 17;
                            let piece = 300 + x % 2700;
                            spin(piece);
                            did += piece;
                            let due = Duration::from_micros(did * 100 / percent);
                            std::thread::sleep(due.saturating_sub(began.elapsed()).max(Duration::from_micros(50)));
                        }
                    }));
                }
            };
            load(8, Some(0xff), 2, 42, false);
            load(11, Some(0x1f00), 1, 24, false);
            load(4, Some(0x3fff), 1, 35, false);
            load(1, Some(0x2000), 15, 60, false);
            load(12, None, 0, 48, false);
            load(5, None, 0, 25, true);
            load(6, None, 0, 12, false);
            let jobs = Arc::new((AtomicUsize::new(usize::MAX), AtomicUsize::new(0), Barrier::new(7), Barrier::new(7)));
            let mut helpers = Vec::new();
            for _ in 0..6 {
                let (jobs, stop, fast) = (jobs.clone(), stop.clone(), fast.clone());
                helpers.push(std::thread::spawn(move || {
                    keep(&fast);
                    // SAFETY: this thread's own priority.
                    unsafe { SetThreadPriority(GetCurrentThread(), priority_of(Part::Helper, raised)) };
                    loop {
                        jobs.2.wait();
                        if stop.load(Acquire) {
                            return;
                        }
                        while jobs.0.fetch_sub(1, AcqRel) - 1 < 1000 {
                            spin(300);
                            jobs.1.fetch_add(1, AcqRel);
                        }
                        jobs.3.wait();
                    }
                }));
            }
            let lane = std::thread::spawn({
                let (jobs, stop, fast) = (jobs.clone(), stop.clone(), fast.clone());
                move || {
                    keep(&fast);
                    // SAFETY: this thread's own priority.
                    unsafe { SetThreadPriority(GetCurrentThread(), priority_of(Part::Lane, raised)) };
                    std::thread::sleep(Duration::from_millis(500));
                    let mut took: Vec<f64> = Vec::new();
                    for _ in 0..1200 {
                        let began = Instant::now();
                        spin(500);
                        jobs.0.store(7, Release);
                        jobs.2.wait();
                        while jobs.0.fetch_sub(1, AcqRel) - 1 < 1000 {
                            spin(300);
                            jobs.1.fetch_add(1, AcqRel);
                        }
                        jobs.3.wait();
                        took.push(began.elapsed().as_secs_f64() * 1e3);
                        std::thread::sleep(Duration::from_micros(200));
                    }
                    stop.store(true, Release);
                    jobs.2.wait();
                    took.sort_by(f64::total_cmp);
                    took
                }
            });
            let took = lane.join().unwrap();
            helpers.into_iter().for_each(|h| h.join().unwrap());
            threads.into_iter().for_each(|t| t.join().unwrap());
            println!(
                "title free {free}, priorities raised {raised}: mean {:.2} ms, median {:.2}, nine tenths {:.2}, 99 % {:.2}, most {:.2}",
                took.iter().sum::<f64>() / took.len() as f64,
                took[took.len() / 2],
                took[took.len() * 9 / 10],
                took[took.len() * 99 / 100],
                took[took.len() - 1]
            );
        }
    }

    const MB: u32 = 1 << 20;

    /// `n` sets of one class, two to a core, from id 256.
    fn alike(n: u32) -> Vec<(u32, u8, u8)> {
        (0..n).map(|i| (256 + i, 0, (i / 2) as u8)).collect()
    }

    #[test]
    fn the_largest_cache_is_fast_only_where_the_caches_differ() {
        // Two complexes, one with the stacked cache (9950X3D: 16 sets each).
        let sets = alike(32);
        let l3: Vec<(u32, u32)> = (0..32).map(|i| (256 + i, if i < 16 { 96 * MB } else { 32 * MB })).collect();
        assert_eq!(fast_by_cache(&sets, &l3), (256..272).collect::<Vec<_>>());
        // The stacked cache on the second complex: that one.
        let flipped: Vec<(u32, u32)> = (0..32).map(|i| (256 + i, if i < 16 { 32 * MB } else { 96 * MB })).collect();
        assert_eq!(fast_by_cache(&sets, &flipped), (272..288).collect::<Vec<_>>());
        // Two complexes alike (9950X): nothing.
        let even: Vec<(u32, u32)> = (0..32).map(|i| (256 + i, 32 * MB)).collect();
        assert!(fast_by_cache(&sets, &even).is_empty());
        // One complex (7800X3D, 9800X3D): nothing.
        let one: Vec<(u32, u32)> = (0..16).map(|i| (256 + i, 96 * MB)).collect();
        assert!(fast_by_cache(&alike(16), &one).is_empty());
        // Caches not known: nothing.
        assert!(fast_by_cache(&sets, &[]).is_empty());
        assert!(fast_by_cache(&sets, &l3[..16]).is_empty());
        // A larger cache of under eight sets: nothing.
        let few: Vec<(u32, u32)> = (0..32).map(|i| (256 + i, if i < 4 { 64 * MB } else { 32 * MB })).collect();
        assert!(fast_by_cache(&sets, &few).is_empty());
    }

    #[test]
    fn the_submitting_core_is_on_the_helpers_complex() {
        // 9950X3D: one class, 32 sets on 16 cores; the stacked cache on the
        // first complex. The submitting thread's core is its last core, not
        // the processor's last (core 15, on the other complex).
        let sets = alike(32);
        let l3: Vec<(u32, u32)> = (0..32).map(|i| (256 + i, if i < 16 { 96 * MB } else { 32 * MB })).collect();
        let fast = fast_by_cache(&sets, &l3);
        let (own, others) = one_core(&sets, &fast).unwrap();
        assert!(own.iter().all(|id| fast.contains(id)));
        assert_eq!((own, others.len()), (vec![270, 271], 30));
        // The stacked cache on the second complex: its last core.
        let flipped: Vec<(u32, u32)> = (0..32).map(|i| (256 + i, if i < 16 { 32 * MB } else { 96 * MB })).collect();
        let (own, _) = one_core(&sets, &fast_by_cache(&sets, &flipped)).unwrap();
        assert_eq!(own, vec![286, 287]);
        // Nothing fast (all alike): by class, as before.
        let (own, _) = one_core(&sets, &[]).unwrap();
        assert_eq!(own, vec![286, 287]);
    }

    /// `n` sets' last-level caches: `size` each, `per` sets to a complex.
    fn complexes(n: u32, per: u32, size: impl Fn(u32) -> u32) -> Vec<(u32, u32, u64)> {
        (0..n).map(|i| (256 + i, size(i), ((1u64 << per) - 1) << (i / per * per))).collect()
    }

    #[test]
    fn one_ccd_keeps_to_the_first_of_two_alike_complexes() {
        // 9950X: two complexes of 32 MB, 16 sets each: the first.
        let sets = alike(32);
        let even = complexes(32, 16, |_| 32 * MB);
        assert_eq!(first_complex(&sets, &even), (256..272).collect::<Vec<_>>());
        assert_eq!(fast_by_l3(&sets, &even, true, true), (256..272).collect::<Vec<_>>());
        // 7900X: 12 sets to a complex.
        assert_eq!(first_complex(&alike(24), &complexes(24, 12, |_| 32 * MB)), (256..268).collect::<Vec<_>>());
        // Off (the default): nothing, as before.
        assert!(fast_by_l3(&sets, &even, true, false).is_empty());
        // One complex (7700X, 9700X; or an Intel processor's one cache): nothing.
        assert!(first_complex(&alike(16), &complexes(16, 16, |_| 32 * MB)).is_empty());
        // X3D: the stacked cache's complex decides, by cache, whatever this says.
        let x3d = complexes(32, 16, |i| if i < 16 { 32 * MB } else { 96 * MB });
        assert!(first_complex(&sets, &x3d).is_empty());
        assert_eq!(fast_by_l3(&sets, &x3d, true, true), (272..288).collect::<Vec<_>>());
        assert_eq!(fast_by_l3(&sets, &x3d, true, false), (272..288).collect::<Vec<_>>());
        // X3D with MUD_CACHE_CORES=0: nothing, with this or without.
        assert!(fast_by_l3(&sets, &x3d, false, true).is_empty());
        // Three complexes, a complex of fewer than four sets, caches not known: nothing.
        assert!(first_complex(&alike(24), &complexes(24, 8, |_| 32 * MB)).is_empty());
        assert!(first_complex(&alike(8), &complexes(8, 4, |_| 16 * MB)).len() == 4);
        assert!(first_complex(&alike(4), &complexes(4, 2, |_| 16 * MB)).is_empty());
        assert!(first_complex(&sets, &even[..16]).is_empty());
        assert!(first_complex(&sets, &[]).is_empty());
    }

    #[test]
    fn the_core_plan_keeps_our_threads_off_the_titles_cores() {
        // An i9-14900KF: 0 to 15 fast (eight cores, two sets each), 16 to 31
        // slow; the submitting thread's own core is the last fast one.
        let sets: Vec<(u32, u8, u8)> =
            (0..16).map(|n| (n, 1, n as u8 / 2 * 2)).chain((16..32).map(|n| (n, 0, n as u8))).collect();
        let fast = fast_by_class(&sets);
        let (own, _) = one_core(&sets, &fast).unwrap();
        assert_eq!(own, [14, 15], "the fast core the title does not name (it names 0 to 13)");
        let helpers: Vec<u32> = fast.iter().copied().filter(|id| !own.contains(id)).collect();
        let slow: Vec<u32> = (16..32).collect();
        let asker = |what: &str, from: u32| Asker { thread: 0, part: part_of(what), from, planned: planned_part(what) };
        let (lane, land, prep) = (asker("mudskipper-submit", 1), asker("mudskipper-land", 2), asker("mudskipper-prep", 2));
        let (textures, records, views) = (asker("mudskipper-textures", 1), asker("mudskipper-records", 3), asker("mudskipper-views", 3));
        let at = |a: &Asker, plan: u32, lane_core: bool| {
            let (sets, priority) = placed(a, 2, plan, lane_core.then_some(&own[..]), if lane_core { &helpers } else { &fast }, &slow, true);
            (sets.to_vec(), priority)
        };
        // Plan 0: as before (stage 2, the default): the fast cores for those
        // that asked from it, the "many" pools anywhere at "normal".
        assert_eq!(at(&lane, 0, false), (fast.clone(), Some(2)));
        assert_eq!(at(&land, 0, false), (fast.clone(), Some(1)));
        assert_eq!(at(&textures, 0, false), (fast.clone(), None));
        assert_eq!(at(&records, 0, false), (Vec::new(), Some(0)));
        assert_eq!(at(&views, 0, false), (Vec::new(), Some(0)));
        assert_eq!(at(&lane, 0, true), (own.clone(), Some(2)), "MUD_LANE_CORE=1");
        // Plan 1: what works beside the frame on the slow cores, nothing else.
        assert_eq!(at(&lane, 1, false), (fast.clone(), Some(2)));
        assert_eq!(at(&land, 1, false), (fast.clone(), Some(1)));
        assert_eq!(at(&textures, 1, false), (slow.clone(), None));
        assert_eq!(at(&records, 1, false), (slow.clone(), Some(0)));
        assert_eq!(at(&views, 1, false), (slow.clone(), Some(0)));
        // Plan 2: the submitting thread on its own fast core; every other on
        // the slow cores, those it waits for (the records' too) "above normal".
        assert_eq!(at(&lane, 2, true), (own.clone(), Some(2)));
        assert_eq!(at(&land, 2, true), (slow.clone(), Some(1)));
        assert_eq!(at(&prep, 2, true), (slow.clone(), Some(1)));
        assert_eq!(at(&records, 2, true), (slow.clone(), Some(1)));
        assert_eq!(at(&textures, 2, true), (slow.clone(), None));
        assert_eq!(at(&views, 2, true), (slow.clone(), None));
        // No core of its own to be had: the submitting thread where it was.
        assert_eq!(at(&lane, 2, false), (fast.clone(), Some(2)));
        // Back to plan 0 at stage 3: the records' threads raised by plan 2
        // are at "normal" again; the views' keep what they have.
        let (_, priority) = placed(&records, 3, 0, None, &fast, &slow, true);
        assert_eq!(priority, Some(0));
        let (_, priority) = placed(&views, 3, 0, None, &fast, &slow, true);
        assert_eq!(priority, None);
        // A translator a step above its own while the list is submitted.
        assert_eq!((translator_priority(false, false), translator_priority(false, true)), (0, 1));
        assert_eq!((translator_priority(true, false), translator_priority(true, true)), (1, 2));
        // Unset: plan 0, nothing noted for it, and a translator never raised.
        if std::env::var_os("MUD_CORE_PLAN").is_none() && std::env::var_os("MUD_AB").is_none() {
            assert_eq!((plan(), plan_here(), plan_wanted()), (0, 0, false));
            translating(true);
        }
    }

    /// `MUD_CORE_RULES` (2026-12-14): what the line waits for at its turn on
    /// the fast cores at or below its priority; only work ahead of need on the
    /// slow ones; never what lost before (the line's helpers to the slow cores).
    #[test]
    fn the_core_rules_keep_the_turns_work_on_the_fast_cores() {
        assert_eq!(rules_of(Some("0")), Rules::Off);
        assert_eq!(rules_of(Some("off")), Rules::Off);
        assert_eq!(rules_of(Some(" 1 ")), Rules::All);
        assert_eq!(rules_of(Some("ALL")), Rules::All);
        assert_eq!(rules_of(Some("turn")), Rules::Turn);
        assert_eq!(rules_of(Some("keep-lists")), Rules::KeepLists);
        assert!(Rules::Turn.turn() && !Rules::Turn.ahead() && !Rules::Turn.lists_ahead());
        assert!(Rules::KeepLists.turn() && Rules::KeepLists.ahead() && !Rules::KeepLists.lists_ahead());
        assert!(Rules::All.turn() && Rules::All.ahead() && Rules::All.lists_ahead());
        assert!(!Rules::Off.turn() && !Rules::Off.ahead());
        // An i9-14900KF: 0 to 15 fast, 16 to 31 slow.
        let sets: Vec<(u32, u8, u8)> =
            (0..16).map(|n| (n, 1, n as u8 / 2 * 2)).chain((16..32).map(|n| (n, 0, n as u8))).collect();
        let fast = fast_by_class(&sets);
        let slow: Vec<u32> = (16..32).collect();
        let asker = |what: &str, from: u32| Asker { thread: 0, part: part_of(what), from, planned: planned_part(what) };
        let at = |a: &Asker, rules: Rules, plan: u32, raised: bool| ruled(a, rules, plan, &fast, raised).map(|(s, p)| (s.to_vec(), p));
        let (records, under) = (asker("mudskipper-records", 3), asker("mudskipper-under", 3));
        let (views, land, lane) = (asker("mudskipper-views", 3), asker("mudskipper-land", 2), asker("mudskipper-submit", 1));
        for rules in [Rules::Turn, Rules::KeepLists, Rules::All] {
            // The turn's late askers on the fast cores at the helpers' priority,
            // below the line's ("highest" with `MUD_LANE_PRIORITY`, else "above normal").
            assert_eq!(at(&records, rules, 0, true), Some((fast.clone(), Some(1))));
            assert_eq!(at(&under, rules, 0, true), Some((fast.clone(), Some(1))));
            assert_eq!(at(&under, rules, 0, false), Some((fast.clone(), Some(0))));
            // Never on the slow cores, and nothing else changed.
            assert!(at(&records, rules, 0, true).is_some_and(|(s, _)| s.iter().all(|id| !slow.contains(id))));
            assert_eq!(at(&views, rules, 0, true), None, "the views for lists stay as they were");
            assert_eq!(at(&land, rules, 0, true), None, "the landing helpers are on the fast cores already");
            assert_eq!(at(&lane, rules, 0, true), None, "the line as it is");
            // A core plan decides alone.
            assert_eq!(at(&records, rules, 2, true), None);
        }
        assert_eq!(at(&records, Rules::Off, 0, true), None);
        // (2026-12-14) A phase of `MUD_AB` with the rules off: `settle` puts
        // the turn's late askers back where they were before the rules,
        // anywhere at "normal", as `placed` says for plan 0 at stage 2.
        for a in [&records, &under] {
            let (sets, priority) = ruled(a, Rules::Off, 0, &fast, true).unwrap_or_else(|| placed(a, 2, 0, None, &fast, &slow, true));
            assert!(sets.is_empty(), "anywhere");
            assert_eq!(priority, Some(0));
        }
        // No helper above the line, whatever it is.
        for raised in [false, true] {
            assert!(priority_of(Part::Helper, raised) <= priority_of(Part::Lane, raised));
        }
        // Translators: on the fast cores while the line waits for the list;
        // with `all` on the slow ones while not; else their own.
        let all = &sets;
        assert_eq!(translator_ruled_sets(Rules::Turn, true, &fast, all), Some(fast.clone()));
        assert_eq!(translator_ruled_sets(Rules::Turn, false, &fast, all), None);
        assert_eq!(translator_ruled_sets(Rules::KeepLists, false, &fast, all), None);
        assert_eq!(translator_ruled_sets(Rules::All, false, &fast, all), Some(slow.clone()));
        assert_eq!(translator_ruled_sets(Rules::All, true, &fast, all), Some(fast.clone()));
        assert_eq!(translator_ruled_sets(Rules::Off, true, &fast, all), None);
        assert_eq!(translator_ruled_sets(Rules::All, true, &[], all), None, "cores of one kind: nothing");
        // Work ahead of need: the slow cores with `ahead`; anywhere otherwise
        // or where all cores are alike.
        assert_eq!(ahead_sets(Rules::All, &sets), slow);
        assert_eq!(ahead_sets(Rules::KeepLists, &sets), slow);
        assert!(ahead_sets(Rules::Turn, &sets).is_empty());
        assert!(ahead_sets(Rules::Off, &sets).is_empty());
        let alike: Vec<(u32, u8, u8)> = (0..16).map(|n| (n, 0, n as u8)).collect();
        assert!(ahead_sets(Rules::All, &alike).is_empty());
        // Unset: `turn` where the processor has two kinds of cores (not
        // AMD's) and no core plan; off elsewhere.
        if std::env::var_os("MUD_CORE_RULES").is_none() && std::env::var_os("MUD_AB").is_none() {
            let here = hybrid_here() && plan_here() == 0;
            assert_eq!(rules(), if here { Rules::Turn } else { Rules::Off });
            assert_eq!(rules_wanted(), hybrid_here());
        }
    }

    /// `MUD_CORE_RULES` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good): `turn`
    /// unset; `0` or `off` off; the other values as before.
    #[test]
    fn the_core_rules_are_turn_by_default() {
        assert_eq!(rules_of(None), Rules::Turn, "unset: turn");
        assert_eq!(rules_of(Some("")), Rules::Turn);
        assert_eq!(rules_of(Some(" TURN ")), Rules::Turn);
        assert_eq!(rules_of(Some("0")), Rules::Off);
        assert_eq!(rules_of(Some(" off ")), Rules::Off);
        assert_eq!(rules_of(Some("1")), Rules::All);
        assert_eq!(rules_of(Some("keep_lists")), Rules::KeepLists);
    }

    #[test]
    fn two_kinds_of_cores_still_go_by_their_class() {
        // Eight fast cores (two sets each) and eight slow ones, the caches
        // told to differ too: the class decides, whatever the caches say.
        let sets: Vec<(u32, u8, u8)> =
            (0..16).map(|n| (n, 1, n as u8 / 2 * 2)).chain((16..24).map(|n| (n, 0, n as u8))).collect();
        assert_eq!(fast_sets(&sets, true), (0..16).collect::<Vec<_>>());
        assert_eq!(fast_sets(&sets, false), (0..16).collect::<Vec<_>>());
    }
}
