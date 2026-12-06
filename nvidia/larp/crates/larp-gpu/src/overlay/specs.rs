//! The system's specs in the output's top right corner, as Mudskipper's F5
//! (`mudskipper_gpu::overlay::specs`, written fresh for larp) and in its
//! look (`super::glass`): the processor, the graphics card and the PC's
//! memory with their load. While the F2 recording runs (`super::record`)
//! its mark shows there too, specs on or off: "REC" with the time recorded
//! and the marks made. Made anew with the performance numbers
//! (`super::perf`, four times a second); the names are read once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use super::Painter;
use super::glass::{self, Load};
use super::perf::{self, Numbers};

static ON: AtomicBool = AtomicBool::new(false);

/// Shows the specs if they are hidden, hides them if they show (F5).
pub fn toggle() {
    let on = !ON.fetch_xor(true, Ordering::AcqRel);
    perf::want(perf::FOR_SPECS, on);
    sync();
}

/// Whether the specs show.
pub fn shown() -> bool {
    ON.load(Ordering::Acquire)
}

/// The processor's and the graphics card's names, read once.
pub fn names() -> (String, String) {
    static NAMES: OnceLock<(String, String)> = OnceLock::new();
    NAMES.get_or_init(|| (cpu_name().unwrap_or_else(|| "processor".to_owned()), gpu_name().unwrap_or_else(|| "graphics card".to_owned()))).clone()
}

fn cpu_name() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), wide("ProcessorNameString"));
    let mut buffer = [0u16; 256];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: wide strings ending in zero, a buffer of `bytes` bytes.
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut bytes)
    };
    if r != 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]).trim().to_owned()).filter(|s| !s.is_empty())
}

fn gpu_name() -> Option<String> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: plain factory and adapter queries (the default adapter, the
    // one larp runs on unless told otherwise).
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let desc = factory.EnumAdapters1(0).ok()?.GetDesc1().ok()?;
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        Some(String::from_utf16_lossy(&desc.Description[..len]).trim().to_owned())
    }
}

/// The processor's load since the last call, in percent (none the first time).
fn cpu_load() -> Option<f32> {
    use windows_sys::Win32::Foundation::FILETIME;
    static LAST: Mutex<Option<[u64; 3]>> = Mutex::new(None);
    let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 3];
    let [idle, kernel, user] = &mut t;
    // SAFETY: three structures to fill.
    if unsafe { windows_sys::Win32::System::Threading::GetSystemTimes(idle, kernel, user) } == 0 {
        return None;
    }
    let now = t.map(|f| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime));
    let was = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace(now)?;
    let [di, dk, du] = [0, 1, 2].map(|i| now[i].saturating_sub(was[i]));
    // The kernel's time holds the idle time.
    let busy = (dk + du).checked_sub(di)?;
    (dk + du > 0).then(|| busy as f32 * 100.0 / (dk + du) as f32)
}

/// The PC's memory in use and in all, in GB.
fn ram() -> Option<(f64, f64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a structure to fill, its length set.
    let m = unsafe {
        let mut m = std::mem::zeroed::<MEMORYSTATUSEX>();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then_some(m)?
    };
    let gb = |b: u64| b as f64 / f64::from(1u32 << 30);
    Some((gb(m.ullTotalPhys - m.ullAvailPhys), gb(m.ullTotalPhys)))
}

/// The top right corner's picture in Mudskipper's look (`super::glass`):
/// the recording's mark, then the processor, the graphics card and the PC's
/// memory, each with its load as Mudskipper's F5 has them; none if neither
/// shows.
fn painter(n: Option<&Numbers>) -> Option<Painter> {
    let rec = super::record::seconds()
        .map(|secs| (format!("REC {}", super::record::clock_of(secs)), super::record::counts().map_or(0, |c| c.0)));
    let mut loads = Vec::new();
    if shown() {
        let (cpu, gpu) = names();
        loads.push(Load { name: glass::short_cpu(&cpu), pct: cpu_load(), warn: 85.0, bad: 97.0 });
        // The card's share in plain text, as Mudskipper's: busy is its work.
        loads.push(Load { name: glass::short_gpu(&gpu), pct: n.and_then(|n| n.gpu_busy), warn: 101.0, bad: 101.0 });
        if let Some((used, all)) = ram() {
            let pct = (used / all.max(0.001) * 100.0) as f32;
            loads.push(Load { name: format!("{}GB RAM", all.round().max(1.0) as u64), pct: Some(pct), warn: 85.0, bad: 95.0 });
        }
    }
    (rec.is_some() || !loads.is_empty()).then(|| glass::right(rec, loads))
}

/// The performance numbers were counted again: the picture anew if it shows.
pub(crate) fn refreshed(n: &Numbers) {
    match painter(Some(n)) {
        Some(p) => super::show_painted_at_right(p),
        None => super::hide_right(),
    }
}

/// The picture as the switches stand now: shown with the last numbers, or
/// hidden when neither the specs nor a recording want it.
pub(crate) fn sync() {
    match painter(perf::latest().as_ref()) {
        Some(p) => super::show_painted_at_right(p),
        None => super::hide_right(),
    }
}
