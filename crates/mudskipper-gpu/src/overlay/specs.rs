//! F5's system specs in the upper right corner: the CPU, the GPU and the
//! RAM by name, each with how busy or full it is now.
//!
//! - CPU: its name from CPUID and the load of every core together (the
//!   panel's own meter, `host/panel.rs`).
//! - GPU: its name from DXGI and how busy it is as Task Manager counts it:
//!   the busiest of the card's engines, every program's use of it summed
//!   (the system's "GPU Engine" counters). A thread of its own reads them
//!   once a second, only while the specs are shown; until its first
//!   reading, or where the counters cannot be read, the share of each frame
//!   the card spent on our work stands in.
//! - RAM: its size, maker and kind from the firmware's SMBIOS memory
//!   devices (read once), and the share of it in use.
//! - Since 2026-12-11, larp's rows too, beneath (the user's request to bring
//!   larp's F1 to F11 keys and panels to the Mudskipper AMD build): the
//!   card's driver ([`adapter`]), Windows ([`windows`]), the output and the
//!   upscaler, frame generation with the rate it shows (FSR's, as larp shows
//!   its own), and the engine, [`ENGINE`]. Ported from larp's
//!   `crates/larp-gpu/src/overlay/specs.rs` (GPL-3.0-or-later), which took its
//!   names and RAM line from this file.
//!
//! Hidden, nothing is read: the thread waits to be woken.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

/// The GPU's busy share from the counters, as f32 bits; NaN: none yet.
static GPU_PCT: AtomicU32 = AtomicU32::new(f32::NAN.to_bits());
/// The sampler's wake-up when the specs are shown.
static WAKE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// How often the GPU's counters are read while shown.
const EVERY: Duration = Duration::from_secs(1);

/// The specs were shown or hidden: the sampler starts (once) or wakes.
pub(crate) fn shown_changed(shown: bool) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if !shown {
        return;
    }
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("mudskipper-specs".into()).spawn(sampler);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no thread to read the GPU's load for the specs (F5)");
        }
    });
    // (Under the lock: the sampler cannot be between its look and its wait.)
    drop(WAKE.0.lock().unwrap_or_else(|e| e.into_inner()));
    WAKE.1.notify_one();
}

/// The GPU's busy share from the system's counters, if read yet.
pub(crate) fn gpu_pct() -> Option<f32> {
    let v = f32::from_bits(GPU_PCT.load(Relaxed));
    (!v.is_nan()).then_some(v)
}

fn sampler() {
    // (The firmware's description of the RAM, read here and not when drawn.)
    ram();
    // (So are the card's driver and Windows' name, 2026-12-11: the panel
    // draws what is read already and never waits for them.)
    adapter();
    windows();
    let Some(query) = Query::open() else {
        tracing::warn!("the system's GPU engine counters cannot be read; the specs (F5) show the card's share of each frame");
        return;
    };
    loop {
        // (Hidden: wait to be shown, and begin again from a first reading,
        // as a rate counter's first one after a pause spans the pause.)
        if !super::specs_shown() {
            GPU_PCT.store(f32::NAN.to_bits(), Relaxed);
            let guard = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
            drop(WAKE.1.wait_while(guard, |_| !super::specs_shown()).unwrap_or_else(|e| e.into_inner()));
            query.collect();
            std::thread::sleep(EVERY);
            continue;
        }
        if query.collect()
            && let Some(engines) = query.engines()
        {
            let luid = crate::others::adapter_luid().map(|(high, low)| luid_instance(high, low));
            if let Some(pct) = busiest_engine(&engines, luid.as_deref()) {
                GPU_PCT.store(pct.to_bits(), Relaxed);
            }
        }
        std::thread::sleep(EVERY);
    }
}

/// The counters' name for an adapter, as in `luid_0x00000000_0x0001462e_phys_0`.
fn luid_instance(high: i32, low: u32) -> String {
    format!("luid_0x{:08x}_0x{low:08x}_phys_0", high as u32)
}

/// Of a "GPU Engine" instance (`pid_1234_luid_0x00000000_0x0001462E_phys_0_eng_0_engtype_3D`),
/// its adapter (lower case, as [`luid_instance`]) and engine number.
fn engine_of(name: &str) -> Option<(String, u32)> {
    let name = name.to_ascii_lowercase();
    let at = name.find("luid_")?;
    let rest = &name[at..];
    let (adapter, after) = rest.split_once("_eng_")?;
    let number = after.split('_').next()?.parse().ok()?;
    Some((adapter.to_owned(), number))
}

/// Task Manager's GPU load: each engine's use by every program summed, the
/// busiest engine's; only `adapter`'s engines if named. `None`: no engine.
fn busiest_engine(engines: &[(String, f64)], adapter: Option<&str>) -> Option<f32> {
    let mut sums: std::collections::HashMap<(String, u32), f64> = std::collections::HashMap::new();
    for (name, pct) in engines {
        let Some(key) = engine_of(name) else { continue };
        if adapter.is_some_and(|a| a != key.0) {
            continue;
        }
        *sums.entry(key).or_default() += pct;
    }
    sums.into_values().reduce(f64::max).map(|v| v.clamp(0.0, 100.0) as f32)
}

/// An open query of every GPU engine's use, owned by the sampler's thread.
struct Query {
    query: windows_sys::Win32::System::Performance::PDH_HQUERY,
    engines: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
}

// (Only the sampler's thread uses it; it is made there.)
impl Query {
    fn open() -> Option<Self> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCloseQuery, PdhOpenQueryW};
        let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage".encode_utf16().chain([0]).collect();
        // SAFETY: a query of our own and a counter added to it, with a path
        // that lives across the calls; closed again if the counter fails.
        unsafe {
            let mut query = std::ptr::null_mut();
            if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                return None;
            }
            let mut engines = std::ptr::null_mut();
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut engines) != 0 {
                PdhCloseQuery(query);
                return None;
            }
            Some(Self { query, engines })
        }
    }

    /// Takes a reading; whether it was taken.
    fn collect(&self) -> bool {
        // SAFETY: our own open query.
        unsafe { windows_sys::Win32::System::Performance::PdhCollectQueryData(self.query) == 0 }
    }

    /// Every engine's use between the last two readings: (instance, percent).
    fn engines(&self) -> Option<Vec<(String, f64)>> {
        use windows_sys::Win32::System::Performance::{
            PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA, PdhGetFormattedCounterArrayW,
        };
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: asking the size first, with no buffer.
        let first = unsafe {
            PdhGetFormattedCounterArrayW(self.engines, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut())
        };
        if first != PDH_MORE_DATA || size == 0 {
            return (first == 0).then(Vec::new);
        }
        // (In u64s: the items begin the buffer and hold 8-byte values.)
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: a buffer of at least `size` bytes, aligned for the items;
        // the names PDH writes lie within it.
        if unsafe { PdhGetFormattedCounterArrayW(self.engines, PDH_FMT_DOUBLE, &mut size, &mut count, items) } != 0 {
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
            // SAFETY: asked for as a double.
            let value = unsafe { item.FmtValue.Anonymous.doubleValue };
            if value.is_finite() {
                out.push((name, value.max(0.0)));
            }
        }
        Some(out)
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

/// The CPU's name as people say it: `Intel(R) Core(TM) i9-14900KF` is
/// `i9-14900KF`, `AMD Ryzen 9 7950X3D` is `Ryzen 9 7950X3D`.
pub(crate) fn short_cpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    let name = name.split(" @ ").next().unwrap_or(&name);
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| !matches!(*w, "Intel" | "Core" | "AMD" | "CPU" | "Processor"))
        .collect();
    // (AMD's names may end in "w/ Radeon 780M Graphics" or "with Radeon Graphics".)
    let end = words.iter().position(|w| matches!(*w, "w/" | "with")).unwrap_or(words.len());
    let short = words[..end].join(" ");
    if short.is_empty() { name.trim().to_owned() } else { short }
}

/// The GPU's name as people say it: `AMD Radeon RX 7900 XTX` is
/// `RX 7900 XTX`, `NVIDIA GeForce RTX 4090` is `RTX 4090`.
pub(crate) fn short_gpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| !matches!(*w, "AMD" | "Radeon" | "NVIDIA" | "GeForce" | "Intel" | "Graphics"))
        .collect();
    let short = words.join(" ");
    if short.is_empty() { name.trim().to_owned() } else { short }
}

/// The RAM as the firmware describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ram {
    /// Every module's size together, bytes (0: not described).
    pub(crate) bytes: u64,
    /// `DDR5` and the like, if every module says the same.
    pub(crate) kind: Option<&'static str>,
    /// The speed the modules run at, MT/s.
    pub(crate) speed: Option<u32>,
    /// The modules' maker, if every module names the same one.
    pub(crate) maker: Option<String>,
}

/// The RAM, read from the firmware once.
pub(crate) fn ram() -> &'static Ram {
    static RAM: OnceLock<Ram> = OnceLock::new();
    RAM.get_or_init(|| {
        use windows_sys::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};
        // SAFETY: asking the size first, with no buffer.
        let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
        if size == 0 {
            return Ram::default();
        }
        let mut buffer = vec![0u8; size as usize];
        // SAFETY: a buffer of the size asked for.
        let got = unsafe { GetSystemFirmwareTable(RSMB, 0, buffer.as_mut_ptr(), size) };
        if got == 0 || got > size {
            return Ram::default();
        }
        buffer.truncate(got as usize);
        // (`RawSMBIOSData`: 4 bytes of version, the table's length, the table.)
        let Some(len) = buffer.get(4..8).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize) else {
            return Ram::default();
        };
        let table = buffer.get(8..8 + len).unwrap_or(&buffer[8.min(buffer.len())..]);
        let ram = ram_of(table);
        tracing::info!(?ram, "the specs (F5): the RAM as the firmware describes it");
        ram
    })
}

/// [`Ram`] from an SMBIOS table: its memory devices (type 17).
fn ram_of(table: &[u8]) -> Ram {
    let mut ram = Ram::default();
    let (mut kinds, mut makers, mut speeds) = (Vec::new(), Vec::new(), Vec::new());
    let mut at = 0;
    while at + 4 <= table.len() {
        let (kind, len) = (table[at], usize::from(table[at + 1]));
        if len < 4 || at + len > table.len() {
            break;
        }
        let formatted = &table[at..at + len];
        // The strings follow, ended by two zeros.
        let mut end = at + len;
        while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
            end += 1;
        }
        let strings: Vec<&[u8]> = table[at + len..end.min(table.len())].split(|&b| b == 0).collect();
        let string = |index: u8| -> Option<String> {
            let s = strings.get(usize::from(index).checked_sub(1)?)?;
            let s = String::from_utf8_lossy(s).trim().to_owned();
            (!s.is_empty()).then_some(s)
        };
        let word = |o: usize| formatted.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        if kind == 127 {
            break;
        }
        if kind == 17
            && let Some(size) = word(0x0C)
            && size != 0
            && size != 0xFFFF
        {
            ram.bytes += match size {
                0x7FFF => formatted
                    .get(0x1C..0x20)
                    .map_or(0, |b| u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) & 0x7FFF_FFFF) << 20),
                s if s & 0x8000 != 0 => u64::from(s & 0x7FFF) << 10,
                s => u64::from(s) << 20,
            };
            kinds.push(formatted.get(0x12).copied().and_then(memory_kind));
            // (The speed set, else the most the module is rated for.)
            let speed = word(0x20).filter(|&s| s != 0 && s != 0xFFFF).or(word(0x15).filter(|&s| s != 0 && s != 0xFFFF));
            speeds.push(speed.map(u32::from));
            makers.push(formatted.get(0x17).and_then(|&i| string(i)).filter(|m| maker_named(m)));
        }
        at = end + 2;
    }
    ram.kind = same(&kinds);
    ram.maker = same(&makers);
    ram.speed = speeds.iter().flatten().copied().min();
    ram
}

/// What every module says, if they all say the same.
fn same<T: Clone + PartialEq>(each: &[Option<T>]) -> Option<T> {
    let first = each.first()?.as_ref()?;
    each.iter().all(|x| x.as_ref() == Some(first)).then(|| first.clone())
}

/// The SMBIOS memory type's name (the kinds a PC of the last years has).
fn memory_kind(code: u8) -> Option<&'static str> {
    Some(match code {
        0x12 => "DDR",
        0x13 => "DDR2",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        _ => return None,
    })
}

/// Whether a module's maker field names one (firmware leaves "Unknown",
/// "Undefined" or a bare JEDEC code like `0x9E` or `80CE000080CE` there).
fn maker_named(maker: &str) -> bool {
    let lower = maker.to_ascii_lowercase();
    !matches!(lower.as_str(), "unknown" | "undefined" | "not specified" | "manufacturer" | "none")
        && !lower.starts_with("0x")
        && maker.chars().any(|c| c.is_ascii_alphabetic())
        && !maker.chars().all(|c| c.is_ascii_hexdigit())
}

/// The RAM's line: `64GB G.Skill DDR5-6000` (what the firmware leaves out,
/// left out; with no description, the size the system counts, in whole GB).
pub(crate) fn ram_line(ram: &Ram, total: u64) -> String {
    let gb = if ram.bytes > 0 { ram.bytes as f64 } else { total as f64 } / f64::from(1u32 << 30);
    let mut line = format!("{}GB", gb.round().max(1.0) as u64);
    if let Some(maker) = &ram.maker {
        line.push(' ');
        line.push_str(maker);
    }
    match (ram.kind, ram.speed) {
        (Some(kind), Some(speed)) => line.push_str(&format!(" {kind}-{speed}")),
        (Some(kind), None) => line.push_str(&format!(" {kind}")),
        (None, Some(speed)) => line.push_str(&format!(" {speed} MT/s")),
        (None, None) => {}
    }
    line
}

/// The engine as the specs and the recordings name it (2026-12-11, the
/// user's request: "AMD (Mudskipper)" beside larp's "NVIDIA (larp)").
pub(crate) const ENGINE: &str = "AMD (Mudskipper)";

/// What does not change in a run, of the card the host device is on: its
/// name, its own memory and its driver's version. (2026-12-11, from larp's
/// specs `Info`, for larp's Driver row and the recording's System line.)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Adapter {
    pub(crate) name: String,
    pub(crate) vram: u64,
    pub(crate) driver: String,
}

static ADAPTER: OnceLock<Adapter> = OnceLock::new();

/// [`Adapter`], read once there is a host device (the specs' thread and a
/// recording's start read it; drawing only takes what is read,
/// [`adapter_read`]).
pub(crate) fn adapter() -> Option<&'static Adapter> {
    if let Some(a) = ADAPTER.get() {
        return Some(a);
    }
    let host = crate::host::host()?;
    let read = read_adapter(&host.device)?;
    tracing::info!(gpu = %read.name, driver = %read.driver, "the specs (F5): the card and its driver");
    Some(ADAPTER.get_or_init(|| read))
}

/// [`adapter`] if read already: nothing is asked of the system.
pub(crate) fn adapter_read() -> Option<&'static Adapter> {
    ADAPTER.get()
}

/// The adapter of `device`, by its LUID (as `crate::amdgen::adapter_ids`).
fn read_adapter(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Option<Adapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIDevice, IDXGIFactory4};
    use windows::core::Interface as _;
    // SAFETY: plain queries of the device's adapter.
    unsafe {
        let adapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
            .ok()?;
        let desc = adapter.GetDesc1().ok()?;
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        // (The user-mode driver's version, as larp reads it.)
        let umd = adapter.CheckInterfaceSupport(&IDXGIDevice::IID).ok();
        Some(Adapter {
            name: String::from_utf16_lossy(&desc.Description[..len]).trim().to_owned(),
            vram: desc.DedicatedVideoMemory as u64,
            driver: umd.map_or_else(|| "unknown".to_owned(), |v| driver_text(v as u64, desc.VendorId)),
        })
    }
}

/// The driver's version: the four parts, and NVIDIA's own number after
/// them (`32.0.15.6614 (566.14)`). Larp's, 2026-12-11.
fn driver_text(v: u64, vendor: u32) -> String {
    let parts = [v >> 48, (v >> 32) & 0xFFFF, (v >> 16) & 0xFFFF, v & 0xFFFF];
    let mut text = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);
    if vendor == 0x10DE {
        let n = (parts[2] % 10) * 10_000 + parts[3];
        text.push_str(&format!(" ({}.{:02})", n / 100, n % 100));
    }
    text
}

static WINDOWS: OnceLock<String> = OnceLock::new();

/// Windows as its settings name it: `Windows 11 Pro 24H2 (26100.2605)`,
/// read once (larp's `os_text`, 2026-12-11).
pub(crate) fn windows() -> &'static str {
    WINDOWS.get_or_init(|| {
        let product = registry_text("ProductName").unwrap_or_else(|| "Windows".to_owned());
        let build: u32 = registry_text("CurrentBuildNumber").and_then(|b| b.trim().parse().ok()).unwrap_or(0);
        let ubr = registry_dword("UBR");
        windows_text(&product, registry_text("DisplayVersion").as_deref(), build, ubr)
    })
}

/// [`windows`] if read already.
pub(crate) fn windows_read() -> Option<&'static str> {
    WINDOWS.get().map(String::as_str)
}

/// [`windows`]'s text from the registry's values. Pure.
fn windows_text(product: &str, version: Option<&str>, build: u32, ubr: Option<u32>) -> String {
    // (Windows 11 still calls itself Windows 10 there.)
    let mut text = if build >= 22_000 { product.replacen("Windows 10", "Windows 11", 1) } else { product.to_owned() };
    if let Some(version) = version {
        text.push(' ');
        text.push_str(version);
    }
    if build > 0 {
        match ubr {
            Some(ubr) => text.push_str(&format!(" ({build}.{ubr})")),
            None => text.push_str(&format!(" ({build})")),
        }
    }
    text
}

const VERSION_KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn registry_text(name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let (key, value) = (wide(VERSION_KEY), wide(name));
    let mut buffer = [0u16; 256];
    let mut size = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: names that live across the call and a buffer of `size` bytes.
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    if r != 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..len]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn registry_dword(name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    let (key, value) = (wide(VERSION_KEY), wide(name));
    let mut v = 0u32;
    let mut size = 4u32;
    // SAFETY: as above, a u32's room.
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut v).cast(), &mut size)
    };
    (r == 0).then_some(v)
}

/// The CPU's name from CPUID, as people say it (larp's `cpu_name`,
/// 2026-12-11, for the recording's System line).
fn cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        #[allow(unused_unsafe)]
        // SAFETY: CPUID is on every x86-64 CPU; the brand leaves exist when
        // the highest extended leaf says so.
        let name = unsafe {
            if __cpuid(0x8000_0000).eax < 0x8000_0004 {
                return "unknown".to_owned();
            }
            let mut bytes = Vec::with_capacity(48);
            for leaf in 0x8000_0002u32..=0x8000_0004 {
                let r = __cpuid(leaf);
                for word in [r.eax, r.ebx, r.ecx, r.edx] {
                    bytes.extend_from_slice(&word.to_le_bytes());
                }
            }
            bytes
        };
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        short_cpu(String::from_utf8_lossy(&name[..end]).trim())
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        "unknown".to_owned()
    }
}

/// The recording's System line (larp's, 2026-12-11): the card with its
/// memory and driver, the CPU, the RAM and Windows.
pub(crate) fn system_line() -> String {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data, all zeros valid; the call fills it.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: as above.
    let ram_total = if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { 0 } else { m.ullTotalPhys };
    let gpu = match adapter() {
        Some(a) => format!("GPU {} ({:.1} GB, driver {})", a.name, a.vram as f64 / f64::from(1u32 << 30), a.driver),
        None => "GPU not known yet (no device)".to_owned(),
    };
    format!("System: {gpu} · CPU {} · RAM {} · {}", cpu_name(), ram_line(ram(), ram_total), windows())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-11, larp's rows on the Mudskipper AMD build (the user's
    /// request): the driver and Windows read as larp reads them.
    #[test]
    fn the_driver_and_windows_read_as_larps() {
        let v = (32u64 << 48) | (15 << 16) | 6614;
        assert_eq!(driver_text(v, 0x10DE), "32.0.15.6614 (566.14)");
        assert_eq!(driver_text(v, 0x1002), "32.0.15.6614");
        assert_eq!(windows_text("Windows 10 Pro", Some("24H2"), 26100, Some(2605)), "Windows 11 Pro 24H2 (26100.2605)");
        assert_eq!(windows_text("Windows 10 Home", None, 19045, None), "Windows 10 Home (19045)");
        assert_eq!(ENGINE, "AMD (Mudskipper)");
    }

    #[test]
    fn names_are_shortened_as_people_say_them() {
        assert_eq!(short_cpu("Intel(R) Core(TM) i9-14900KF"), "i9-14900KF");
        assert_eq!(short_cpu("Intel(R) Core(TM) Ultra 9 285K"), "Ultra 9 285K");
        assert_eq!(short_cpu("AMD Ryzen 9 7950X3D"), "Ryzen 9 7950X3D");
        assert_eq!(short_cpu("AMD Ryzen 7 8845HS w/ Radeon 780M Graphics"), "Ryzen 7 8845HS");
        assert_eq!(short_cpu("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz"), "i7-8700K");
        assert_eq!(short_gpu("AMD Radeon RX 7900 XTX"), "RX 7900 XTX");
        assert_eq!(short_gpu("NVIDIA GeForce RTX 4090"), "RTX 4090");
        assert_eq!(short_gpu("Intel(R) Arc(TM) A770 Graphics"), "Arc A770");
        assert_eq!(short_gpu("GPU"), "GPU");
    }

    #[test]
    fn the_busiest_engine_of_our_adapter_is_the_load() {
        let ours = luid_instance(0, 0x1462e);
        let e = |n: &str, v: f64| (n.to_owned(), v);
        let engines = [
            e("pid_10_luid_0x00000000_0x0001462E_phys_0_eng_0_engtype_3D", 60.0),
            e("pid_11_luid_0x00000000_0x0001462E_phys_0_eng_0_engtype_3D", 25.5),
            e("pid_10_luid_0x00000000_0x0001462E_phys_0_eng_1_engtype_Compute", 40.0),
            e("pid_10_luid_0x00000000_0x00099999_phys_0_eng_0_engtype_3D", 99.0),
            e("something else", 50.0),
        ];
        assert_eq!(busiest_engine(&engines, Some(&ours)), Some(85.5));
        // (No adapter known: every adapter's engines.)
        assert_eq!(busiest_engine(&engines, None), Some(99.0));
        assert_eq!(busiest_engine(&[], Some(&ours)), None);
        let full = [e("pid_1_luid_0x00000000_0x0001462e_phys_0_eng_0_engtype_3D", 70.0), e("pid_2_luid_0x00000000_0x0001462e_phys_0_eng_0_engtype_3D", 70.0)];
        assert_eq!(busiest_engine(&full, Some(&ours)), Some(100.0));
    }

    /// A type 17 structure of `mb` MB (32 GB and up in the extended
    /// size), `kind`, `speed` MT/s set, by `maker`.
    fn device(mb: u32, kind: u8, speed: u16, maker: &str) -> Vec<u8> {
        let mut s = vec![0u8; 0x28];
        s[0] = 17;
        s[1] = 0x28;
        let size = if mb >= 0x7FFF { 0x7FFF } else { mb as u16 };
        s[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        s[0x1C..0x20].copy_from_slice(&mb.to_le_bytes());
        s[0x12] = kind;
        s[0x15..0x17].copy_from_slice(&6400u16.to_le_bytes());
        s[0x17] = 1;
        s[0x20..0x22].copy_from_slice(&speed.to_le_bytes());
        s.extend_from_slice(maker.as_bytes());
        s.extend_from_slice(&[0, 0]);
        s
    }

    #[test]
    fn the_firmware_describes_the_ram() {
        let mut table = vec![0u8, 4, 0, 0, 0, 0]; // (type 0, no strings)
        table.extend(device(32768, 0x22, 6000, "G.Skill"));
        table.extend(device(32768, 0x22, 6000, "G.Skill"));
        table.extend(device(0, 0x02, 0, "")); // an empty slot
        table.extend([127, 4, 0, 0, 0, 0]);
        let ram = ram_of(&table);
        assert_eq!(ram, Ram { bytes: 64 << 30, kind: Some("DDR5"), speed: Some(6000), maker: Some("G.Skill".into()) });
        assert_eq!(ram_line(&ram, 0), "64GB G.Skill DDR5-6000");

        let mut table = device(16384, 0x1A, 0, "0x9E");
        table.extend(device(16384, 0x1A, 0, "0x9E"));
        let ram = ram_of(&table);
        assert_eq!((ram.bytes, ram.kind, ram.speed, ram.maker.as_deref()), (32 << 30, Some("DDR4"), Some(6400), None));
        assert_eq!(ram_line(&Ram::default(), 68_416_000_000), "64GB");
    }

    /// What this PC says (by hand: `cargo test -p mudskipper-gpu --lib -- --ignored this_pc`).
    #[test]
    #[ignore = "reads this PC's firmware and counters"]
    fn this_pc() {
        println!("RAM: {:?} -> {}", ram(), ram_line(ram(), 0));
        let query = Query::open().expect("the GPU engine counters");
        query.collect();
        std::thread::sleep(EVERY);
        query.collect();
        let engines = query.engines().expect("a reading");
        println!("{} engine instances; busiest engine of any adapter: {:?}", engines.len(), busiest_engine(&engines, None));
    }

    #[test]
    fn makers_are_named_only_when_they_are_names() {
        assert!(maker_named("Corsair"));
        assert!(maker_named("G Skill Intl"));
        for bare in ["Unknown", "0x9E", "80CE000080CE", "", "Not Specified"] {
            assert!(!maker_named(bare), "{bare}");
        }
    }
}
