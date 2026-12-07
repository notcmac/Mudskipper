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
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_LANE_CORE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_LANE_CORE").is_some_and(|v| v == "1"))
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

/// Threads that asked: a handle of each, and what it is to the frame.
static ASKED: std::sync::Mutex<Vec<(usize, Part)>> = std::sync::Mutex::new(Vec::new());

/// What the threads of the process, and those that asked, are told now
/// ([`lane_core`], which may have changed).
pub(crate) fn settle() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, SetProcessDefaultCpuSets, SetThreadPriority, SetThreadSelectedCpuSets,
    };
    title_settle();
    lists_settle();
    if stage() == 0 {
        return;
    }
    let sets = cpu_sets();
    let fast = fast_of(&sets);
    let one = one_core(&sets, &fast).filter(|_| lane_core());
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
    let raised = lane_priority();
    for &(thread, part) in ASKED.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let sets = match &one {
            Some((own, _)) if part == Part::Lane => own,
            _ => &helpers,
        };
        // SAFETY: a handle kept open, and the system's own set ids.
        unsafe { SetThreadSelectedCpuSets(thread as _, sets.as_ptr(), sets.len() as u32) };
        // (A thread beside the frame keeps what it has.)
        if part != Part::Beside {
            // SAFETY: as above.
            unsafe { SetThreadPriority(thread as _, priority_of(part, raised)) };
        }
    }
    tracing::info!(on = one.is_some(), core = ?one.as_ref().map(|o| &o.0), "the submitting thread has a core of its own (MUD_LANE_CORE)");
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
    if stage() < from {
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
    ASKED.lock().unwrap_or_else(|e| e.into_inner()).push((thread as usize, part_of(what)));
    settle();
    tracing::info!(what, fast = fast.len(), of, "the thread is kept on the fast cores (MUD_FAST_CORES=0: not)");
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
    #[cfg(feature = "diagnostics")]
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
    #[cfg(feature = "diagnostics")]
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
    if !(list_priority() || list_other() || stage() >= 3 || ASKED_FOR.load(std::sync::atomic::Ordering::Relaxed)) {
        return;
    }
    ASKED_FOR.store(true, std::sync::atomic::Ordering::Relaxed);
    let sets = cpu_sets();
    let own = list_sets(&sets, &fast_of(&sets), list_other(), stage());
    for &thread in LISTS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: a handle kept open, and the system's own set ids (none: all).
        unsafe {
            SetThreadSelectedCpuSets(thread as _, if own.is_empty() { std::ptr::null() } else { own.as_ptr() }, own.len() as u32);
            SetThreadPriority(thread as _, i32::from(list_priority()));
        }
    }
}

/// A thread of the title's that it gave a set of processors: its id, a handle
/// of ours and the set the title named.
struct TitleThread {
    id: u32,
    handle: usize,
    named: windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY,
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

/// Puts `t` on the processors it is to run on now. Whether the system did.
fn title_place(t: &TitleThread, n: usize, all: usize, free: bool) -> bool {
    use windows_sys::Win32::System::Threading::{SetThreadGroupAffinity, SetThreadIdealProcessor};
    let mode = title_slow();
    let slow = if mode == 0 { &[][..] } else { slow_processors() };
    let mut set = t.named;
    set.Mask = title_mask(t.named.Mask, t.named.Group, all, free, mode, slow);
    let moved = set.Mask != title_set(t.named.Mask, t.named.Group, all, free);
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
        let t = TitleThread { id, handle: handle as usize, named };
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

/// The title's threads placed as [`title_free`] says now (it may have
/// changed: `MUD_AB`).
fn title_settle() {
    static WAS: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
    let free = title_free();
    if WAS.lock().unwrap_or_else(|e| e.into_inner()).replace(free) == Some(free) {
        return;
    }
    let all = process_set();
    for (n, t) in TITLE.lock().unwrap_or_else(|e| e.into_inner()).iter().enumerate() {
        title_place(t, n, all, free);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn two_kinds_of_cores_still_go_by_their_class() {
        // Eight fast cores (two sets each) and eight slow ones, the caches
        // told to differ too: the class decides, whatever the caches say.
        let sets: Vec<(u32, u8, u8)> =
            (0..16).map(|n| (n, 1, n as u8 / 2 * 2)).chain((16..24).map(|n| (n, 0, n as u8))).collect();
        assert_eq!(fast_sets(&sets, true), (0..16).collect::<Vec<_>>());
        assert_eq!(fast_sets(&sets, false), (0..16).collect::<Vec<_>>());
    }
}
