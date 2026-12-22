//! This PC as the launcher sees it, asked without a device: the card the
//! engine draws on (its PCI vendor, name and own memory), the processor (its
//! maker, name and cores), the RAM, the card-size rules the launcher's
//! defaults follow, and the other programs holding the card's memory.
//!
//! Ported from Mudskipper's AMD engine (2026-12-22, one engine for both
//! makers: `mudskipper-gpu`'s `maker.rs`, `fit.rs`, `cores.rs` and
//! `others.rs`, which went with that engine). The card is found as cmac
//! finds it (`nvidia/cmac/crates/cmac-gpu/src/adapter.rs`): the adapter
//! `CMAC_D3D12_ADAPTER` names (an index, or part of its name; the AMD
//! engine's `MUD_D3D12_ADAPTER` still read after it), else the first
//! hardware adapter in the system's high-performance order.

use std::sync::OnceLock;

/// NVIDIA's PCI vendor id.
pub(crate) const NVIDIA_VENDOR: u32 = 0x10de;

const GIB: u64 = 1 << 30;
/// A card of this much memory or more is a full one: a 20 GB card (cards
/// report a little under their size; no card is sold between 16 and 20 GB).
const FULL_CARD: u64 = 19 * GIB;
/// RAM of this much or more is full: 48 GB (Windows reports a little less).
const FULL_RAM: u64 = 46 * GIB;
/// A card under this much memory is a small one (10 GB or less).
const SMALL_CARD: u64 = 10_752 << 20;

/// This PC, read once.
pub(crate) struct Pc {
    /// The card's PCI vendor, name and own memory in bytes.
    pub card: Option<(u32, String, u64)>,
    pub cpu: CpuMaker,
    /// CPUID's brand string.
    pub cpu_name: String,
    /// Cores and logical processors (of group 0; `None`: not known).
    pub cores: Option<(usize, usize)>,
    /// Bytes of RAM (`None`: not known).
    pub ram: Option<u64>,
}

/// This PC, read once.
pub(crate) fn pc() -> &'static Pc {
    static PC: OnceLock<Pc> = OnceLock::new();
    PC.get_or_init(|| {
        let (cpu, cpu_name) = this_cpu();
        Pc { card: found_card(), cpu: *cpu, cpu_name: cpu_name.clone(), cores: cores_and_threads(), ram: ram() }
    })
}

/// The card the engine's device is made on, with its own memory in bytes
/// (`DXGI_ADAPTER_DESC1::DedicatedVideoMemory`); `None` where no hardware
/// adapter is found.
fn found_card() -> Option<(u32, String, u64)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        IDXGIAdapter1, IDXGIFactory4, IDXGIFactory6,
    };
    let software = |desc: &DXGI_ADAPTER_DESC1| {
        desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || (desc.VendorId == 0x1414 && desc.DeviceId == 0x8c)
    };
    let name = |desc: &DXGI_ADAPTER_DESC1| String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned();
    let found = |desc: &DXGI_ADAPTER_DESC1| (desc.VendorId, name(desc), desc.DedicatedVideoMemory as u64);
    let requested = ["CMAC_D3D12_ADAPTER", "MUD_D3D12_ADAPTER"]
        .iter()
        .find_map(|var| std::env::var(var).ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_default();
    let requested = requested.trim();
    // SAFETY: plain DXGI calls on factories of our own.
    unsafe {
        if !requested.is_empty() {
            let factory = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            let named = (0..)
                .map_while(|index| factory.EnumAdapters1(index).ok().map(|adapter| (index, adapter)))
                .filter_map(|(index, adapter)| adapter.GetDesc1().ok().map(|desc| (index, desc)))
                .find(|(index, desc)| !software(desc) && names(requested, *index, &name(desc)))
                .map(|(_, desc)| found(&desc));
            if named.is_some() {
                return named;
            }
        }
        let factory = CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        (0..)
            .map_while(|index| factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .find(|desc| !software(desc))
            .map(|desc| found(&desc))
    }
}

/// `bytes` in whole gigabytes, to the nearest (a 16 GB card reports 15,995 MB).
pub(crate) fn gigabytes(bytes: u64) -> u64 {
    (bytes + (1 << 29)) >> 30
}

/// Whether an adapter switch's value names the adapter at `index` called
/// `name`: its index, or part of its name in any case.
fn names(requested: &str, index: u32, name: &str) -> bool {
    match requested.parse::<u32>() {
        Ok(wanted) => wanted == index,
        Err(_) => !requested.is_empty() && name.to_lowercase().contains(&requested.to_lowercase()),
    }
}

/// The maker of a card of PCI vendor `vendor`, in a word.
pub(crate) fn card_maker(vendor: u32) -> &'static str {
    match vendor {
        NVIDIA_VENDOR => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        _ => "other",
    }
}

/// The maker of the PC's processor, as the processor names itself (CPUID).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CpuMaker {
    Amd,
    Intel,
    Other,
}

impl CpuMaker {
    /// Of CPUID's vendor string.
    pub(crate) fn of(vendor: &str) -> CpuMaker {
        match vendor {
            "AuthenticAMD" => CpuMaker::Amd,
            "GenuineIntel" => CpuMaker::Intel,
            _ => CpuMaker::Other,
        }
    }

    /// In a word.
    pub(crate) fn word(self) -> &'static str {
        match self {
            CpuMaker::Amd => "AMD",
            CpuMaker::Intel => "Intel",
            CpuMaker::Other => "other",
        }
    }

    /// Whether the title's threads may be put on the E-cores: not on an AMD
    /// processor (the AMD engine's `MUD_AMD_HYBRID_CORES` exception went with it).
    pub(crate) fn may_use_e_cores(self) -> bool {
        self != CpuMaker::Amd
    }
}

/// This PC's processor: its maker and its name (CPUID's brand string, else
/// its vendor string), read once.
pub(crate) fn this_cpu() -> &'static (CpuMaker, String) {
    static CPU: OnceLock<(CpuMaker, String)> = OnceLock::new();
    CPU.get_or_init(read_cpu)
}

#[cfg(target_arch = "x86_64")]
fn read_cpu() -> (CpuMaker, String) {
    use std::arch::x86_64::__cpuid;
    let bytes = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let first = __cpuid(0);
    let vendor = bytes(&[first.ebx, first.edx, first.ecx]);
    let mut brand = Vec::new();
    if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        for leaf in 0x8000_0002..=0x8000_0004u32 {
            let r = __cpuid(leaf);
            brand.extend(bytes(&[r.eax, r.ebx, r.ecx, r.edx]));
        }
    }
    let vendor = String::from_utf8_lossy(&vendor).into_owned();
    let brand = String::from_utf8_lossy(&brand).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_owned();
    (CpuMaker::of(&vendor), if brand.is_empty() { vendor } else { brand })
}

#[cfg(not(target_arch = "x86_64"))]
fn read_cpu() -> (CpuMaker, String) {
    (CpuMaker::Other, String::new())
}

/// The processor's cores and logical processors of group 0 (`None`: not known).
fn cores_and_threads() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the records.
    let ok = unsafe { GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), bytes, &mut bytes, GetCurrentProcess(), 0) };
    let (mut threads, mut cores) = (0usize, Vec::new());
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
            threads += 1;
            cores.push(set.CoreIndex);
        }
        at += info.Size as usize;
    }
    cores.sort_unstable();
    cores.dedup();
    (threads > 0).then_some((cores.len(), threads))
}

/// The PC's RAM in bytes, read once.
fn ram() -> Option<u64> {
    static RAM: OnceLock<Option<u64>> = OnceLock::new();
    *RAM.get_or_init(|| {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: a sized structure the call fills.
        (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullTotalPhys)
    })
}

/// What was found of the PC, in a line: the card with its maker and memory,
/// the processor with its maker and cores, and the RAM.
pub(crate) fn found() -> String {
    let p = pc();
    let card = match &p.card {
        Some((vendor, name, memory)) => format!("{name} ({}, {} GB)", card_maker(*vendor), gigabytes(*memory)),
        None => "no hardware card found".to_owned(),
    };
    let cores = p.cores.map_or_else(String::new, |(cores, threads)| format!(", {cores} cores / {threads} threads"));
    let ram = p.ram.map_or_else(String::new, |ram| format!(" \u{b7} {} GB RAM", gigabytes(ram)));
    format!("{card} \u{b7} {} ({}{cores}){ram}", p.cpu_name, p.cpu.word())
}

fn card_bytes() -> Option<u64> {
    pc().card.as_ref().map(|&(_, _, memory)| memory)
}

/// Whether this PC's card is a full one (20 GB or more), whatever the RAM.
pub(crate) fn pc_card_is_full() -> bool {
    card_bytes().is_some_and(|c| c >= FULL_CARD)
}

/// Whether this PC is one every amount is set for (a 20 GB card or more and
/// 48 GB of RAM or more): the launcher's defaults follow it.
pub(crate) fn pc_like_the_tuned_one() -> bool {
    card_bytes().is_some_and(|c| c >= FULL_CARD) && ram().is_some_and(|r| r >= FULL_RAM)
}

/// Whether this PC's card is a small one (10 GB or less).
pub(crate) fn pc_card_is_small() -> bool {
    card_bytes().is_some_and(|c| c < SMALL_CARD)
}

/// Windows' own programs, left out of [`card_users`].
const SYSTEM: [&str; 5] = ["dwm.exe", "csrss.exe", "explorer.exe", "system", "idle"];

/// The programs other than this one that hold the card's own memory now, by
/// file name (the largest count of a name's processes), largest first;
/// Windows' own left out; `None` where the system's counters cannot be read.
/// One sample, for the launcher's check before play (added 2026-12-06: an
/// RX 9070 XT's play log had Discord holding 5,097 MB of the card and the
/// game no room for its textures). Every adapter is counted.
pub(crate) fn card_users() -> Option<Vec<(String, u64)>> {
    let mut query = Query::open()?;
    // Two collections: a formatted counter needs one before it to be valid.
    let _ = query.sample();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let processes = query.sample()?;
    // SAFETY: no arguments.
    let own = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() };
    let mut by_pid: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
    for (name, bytes) in &processes {
        let lower = name.to_ascii_lowercase();
        let pid = lower.strip_prefix("pid_").and_then(|r| r.split_once('_')).and_then(|(p, _)| p.parse::<u32>().ok());
        if let Some(pid) = pid.filter(|&p| p != own && p != 0) {
            *by_pid.entry(pid).or_default() += bytes;
        }
    }
    let mut by_name: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for (pid, bytes) in largest_others(by_pid.into_iter().collect(), own, 64) {
        let name = process_name(pid);
        if SYSTEM.iter().any(|s| name.eq_ignore_ascii_case(s)) {
            continue;
        }
        let at = by_name.entry(name).or_default();
        *at = (*at).max(bytes);
    }
    let mut out: Vec<(String, u64)> = by_name.into_iter().collect();
    out.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Some(out)
}

/// Of `(pid, bytes)`, the `n` largest other than `own`, largest first.
fn largest_others(mut all: Vec<(u32, u64)>, own: u32, n: usize) -> Vec<(u32, u64)> {
    all.retain(|&(pid, bytes)| pid != own && bytes > 0);
    all.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    all.truncate(n);
    all
}

/// The file name of process `pid`'s program, or `pid <n>` if it cannot be
/// asked (gone, or not ours to ask).
fn process_name(pid: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    // SAFETY: a plain query of another process's image name, into our own
    // buffer of the length given; the handle is closed before returning.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return format!("pid {pid}");
        }
        let mut buffer = [0u16; 520];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) != 0;
        CloseHandle(handle);
        if !ok {
            return format!("pid {pid}");
        }
        let path = String::from_utf16_lossy(&buffer[..len as usize]);
        path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned()
    }
}

/// An open query of the processes' card memory counter.
struct Query {
    query: windows_sys::Win32::System::Performance::PDH_HQUERY,
    processes: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
}

impl Query {
    fn open() -> Option<Self> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCloseQuery, PdhOpenQueryW};
        let path: Vec<u16> = "\\GPU Process Memory(*)\\Dedicated Usage".encode_utf16().chain([0]).collect();
        // SAFETY: a query of our own and a counter added to it, with a path
        // that lives across the calls; closed again if the counter fails.
        unsafe {
            let mut query = std::ptr::null_mut();
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut processes = std::ptr::null_mut();
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut processes) != 0 {
                PdhCloseQuery(query);
                return None;
            }
            Some(Self { query, processes })
        }
    }

    /// Every instance of the counter now: (name, bytes).
    fn sample(&mut self) -> Option<Vec<(String, u64)>> {
        use windows_sys::Win32::System::Performance::PdhCollectQueryData;
        // SAFETY: our own open query.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        read_array(self.processes)
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: our own open query, closed once.
        unsafe {
            windows_sys::Win32::System::Performance::PdhCloseQuery(self.query);
        }
    }
}

/// Every instance of a wildcard counter after a collection, as bytes.
fn read_array(counter: windows_sys::Win32::System::Performance::PDH_HCOUNTER) -> Option<Vec<(String, u64)>> {
    use windows_sys::Win32::System::Performance::{PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_MORE_DATA, PdhGetFormattedCounterArrayW};
    let (mut size, mut count) = (0u32, 0u32);
    // SAFETY: asking the size first, with no buffer.
    let first = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut size, &mut count, std::ptr::null_mut()) };
    if first != PDH_MORE_DATA || size == 0 {
        return (first == 0).then(Vec::new);
    }
    // (In u64s: the items begin the buffer and hold 8-byte values.)
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    // SAFETY: a buffer of at least `size` bytes, aligned for the items;
    // the names PDH writes lie within it.
    if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut size, &mut count, items) } != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        // SAFETY: `count` items were written at the buffer's start.
        let item = unsafe { &*items.add(i) };
        // (0: valid data; 1: new data.)
        if item.FmtValue.CStatus > 1 || item.szName.is_null() {
            continue;
        }
        // SAFETY: a NUL-terminated name inside the buffer.
        let name = unsafe {
            let mut len = 0;
            while *item.szName.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len))
        };
        // SAFETY: asked for as a 64-bit value.
        let value = unsafe { item.FmtValue.Anonymous.largeValue };
        out.push((name, value.max(0) as u64));
    }
    Some(out)
}

/// NVIDIA Streamline and DLSS files beside the program (ported from the AMD
/// engine's `modules::dlss`, 2026-12-22).
pub(crate) mod dlss {
    use std::path::{Path, PathBuf};

    /// The files of NVIDIA's Streamline and DLSS the engine loads.
    pub(crate) const FILES: [&str; 4] = ["sl.interposer.dll", "sl.common.dll", "sl.dlss.dll", "nvngx_dlss.dll"];

    /// The folder of Streamline's DLLs: `MUD_DLSS_DIR`, else `dlss` beside this program.
    pub(crate) fn folder() -> Option<PathBuf> {
        if let Some(named) = std::env::var_os("MUD_DLSS_DIR").filter(|v| !v.is_empty()) {
            return Some(named.into());
        }
        Some(std::env::current_exe().ok()?.parent()?.join("dlss"))
    }

    /// The files of [`FILES`] missing from `dir`.
    pub(crate) fn missing(dir: &Path) -> Vec<&'static str> {
        FILES.into_iter().filter(|f| !dir.join(f).is_file()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_is_named_by_index_or_part_of_its_name() {
        let card = "NVIDIA GeForce RTX 5070 Ti";
        assert!(names("0", 0, card));
        assert!(!names("1", 0, card));
        assert!(names("nvidia", 3, card));
        assert!(names("RTX 5070", 3, card));
        assert!(!names("radeon", 3, card));
        assert!(!names("", 0, card));
    }

    #[test]
    fn makers_are_named() {
        assert_eq!(CpuMaker::of("AuthenticAMD"), CpuMaker::Amd);
        assert_eq!(CpuMaker::of("GenuineIntel"), CpuMaker::Intel);
        assert_eq!(CpuMaker::of("HygonGenuine"), CpuMaker::Other);
        assert_eq!((card_maker(0x10de), card_maker(0x1002), card_maker(0x8086), card_maker(0x1414)), ("NVIDIA", "AMD", "Intel", "other"));
        let (_, name) = this_cpu();
        assert!(!name.is_empty());
        assert_eq!((gigabytes(15_995 << 20), gigabytes(32 << 30), gigabytes(0)), (16, 32, 0));
    }

    #[test]
    fn the_largest_others_leave_us_out() {
        let all = vec![(1, 100), (2, 4_400), (3, 0), (9, 16_000), (4, 950), (5, 830)];
        assert_eq!(largest_others(all, 9, 3), vec![(2, 4_400), (4, 950), (5, 830)]);
    }

    #[test]
    fn the_pc_is_read_once() {
        assert!(std::ptr::eq(pc(), pc()));
    }
}
