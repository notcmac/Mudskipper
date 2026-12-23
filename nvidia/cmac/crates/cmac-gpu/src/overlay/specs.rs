//! F5's system specs in the output's top right corner, and the recording's
//! mark there while F2 records (`super::record`): the graphics card, its
//! memory and driver, the CPU, the RAM, Windows, the output's size, the
//! upscaler and frame generation. From Mudskipper's specs panel
//! (`mudskipper-gpu` `overlay/specs.rs`, GPL-3.0-or-later): the same names
//! and RAM description, read the same way.
//!
//! What does not change in a run (the names, the driver, the RAM's
//! description, Windows) is read once, the first time the specs or a
//! recording ask; hidden and not recording, nothing here runs.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Band, Panel, Row, Span, Tone};

static SHOWN: AtomicBool = AtomicBool::new(false);

/// The panel's width in characters.
const COLUMNS: u16 = 40;

/// F5: shows the specs if hidden, hides them if shown.
pub fn toggle() {
    let shown = !SHOWN.fetch_xor(true, Ordering::AcqRel);
    tracing::info!(shown, "specs (F5)");
    refresh();
}

/// Whether the specs show.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// What does not change in a run.
pub(crate) struct Info {
    pub(crate) gpu: String,
    pub(crate) vram: u64,
    pub(crate) driver: String,
    pub(crate) cpu: String,
    pub(crate) ram: Ram,
    pub(crate) os: String,
}

/// [`Info`], read once there is a device (its adapter names the card).
pub(crate) fn info() -> Option<&'static Info> {
    static INFO: OnceLock<Info> = OnceLock::new();
    if let Some(info) = INFO.get() {
        return Some(info);
    }
    let adapter = crate::host::host()?.adapter()?.clone();
    Some(INFO.get_or_init(|| {
        use windows::Win32::Graphics::Dxgi::IDXGIDevice;
        use windows::core::Interface as _;
        // SAFETY: plain queries of the device's adapter.
        let desc = unsafe { adapter.GetDesc1() }.ok();
        let gpu = desc.as_ref().map_or_else(|| "unknown".to_owned(), |d| {
            let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
            String::from_utf16_lossy(&d.Description[..len])
        });
        let vram = desc.as_ref().map_or(0, |d| d.DedicatedVideoMemory as u64);
        let vendor = desc.as_ref().map_or(0, |d| d.VendorId);
        // SAFETY: as above; the user-mode driver's version.
        let umd = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.ok();
        let info = Info {
            gpu,
            vram,
            driver: umd.map_or_else(|| "unknown".to_owned(), |v| driver_text(v as u64, vendor)),
            cpu: cpu_name(),
            ram: ram(),
            os: os_text(),
        };
        tracing::info!(gpu = %info.gpu, driver = %info.driver, cpu = %info.cpu, ram = ?info.ram, os = %info.os, "specs: this PC");
        info
    }))
}

/// The driver's version: the four parts, and NVIDIA's own number after
/// them (`32.0.15.6614 (566.14)`).
pub(crate) fn driver_text(v: u64, vendor: u32) -> String {
    let parts = [v >> 48, (v >> 32) & 0xFFFF, (v >> 16) & 0xFFFF, v & 0xFFFF];
    let mut text = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);
    if vendor == 0x10DE {
        let n = (parts[2] % 10) * 10_000 + parts[3];
        text.push_str(&format!(" ({}.{:02})", n / 100, n % 100));
    }
    text
}

/// The CPU's name from CPUID, as people say it.
pub(crate) fn cpu_name() -> String {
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

/// Windows as its settings name it: `Windows 11 Pro 24H2 (26100.2605)`.
pub(crate) fn os_text() -> String {
    let product = registry_text("ProductName").unwrap_or_else(|| "Windows".to_owned());
    let build: u32 = registry_text("CurrentBuildNumber").and_then(|b| b.trim().parse().ok()).unwrap_or(0);
    // (Windows 11 still calls itself Windows 10 there.)
    let product = if build >= 22_000 { product.replacen("Windows 10", "Windows 11", 1) } else { product };
    let mut text = product;
    if let Some(version) = registry_text("DisplayVersion") {
        text.push(' ');
        text.push_str(&version);
    }
    if build > 0 {
        match registry_dword("UBR") {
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

/// The PC's memory: in all and in use, bytes.
pub(crate) fn ram_now() -> (u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data, all zeros valid; the call fills it.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: as above.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return (0, 0);
    }
    (m.ullTotalPhys, m.ullTotalPhys.saturating_sub(m.ullAvailPhys))
}

/// The upscaler as the menu names it.
pub(crate) fn upscaler_text() -> &'static str {
    match crate::dlss::upscaler() {
        crate::dlss::DLSS => "DLSS",
        crate::dlss::FSR => "FSR",
        _ => "the game's own",
    }
}

/// Frame generation as it runs now: `DLSS 2x`, or `off`. By `super::perf::generation`, so
/// DLSS-G through Streamline and XeSS's frame generation are named too (MiniXS c057e8c,
/// v2.1.3-rc.1, its Streamline HUD readout, 2026-12-11; ours only before, the same text for it).
pub(crate) fn generation_text() -> String {
    let (each, name, _, _) = super::perf::generation();
    if each > 1 { format!("{name} {each}x") } else { "off".to_owned() }
}

/// The output's size, if there is a window.
pub(crate) fn output_size() -> Option<[u32; 2]> {
    crate::host::shown_client_size()
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span { column, text: text.into(), tone }
}

/// A label at the left and its value at the right (ASCII: the overlay's
/// font has nothing else).
fn line(label: &str, value: &str, tone: Tone) -> Row {
    let value: String = value.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect();
    let width = value.chars().count() as u16;
    Row { band: Band::Plain, spans: vec![span(0, label, Tone::Dim), span(COLUMNS.saturating_sub(width), value, tone)] }
}

/// The specs' rows.
fn rows() -> Vec<Row> {
    // Mudskipper's title band, as the performance panel's (2026-12-08, the user: the F5 menu
    // "too similar to cmac"; was a plain heading row).
    let heading = "SYSTEM SPECS";
    let mut rows = vec![Row {
        band: Band::Title,
        spans: vec![span(0, "MUDSKIPPER", Tone::Value), span(COLUMNS - heading.len() as u16, heading, Tone::Dim)],
    }];
    match info() {
        Some(i) => {
            rows.push(line("GPU", &short_gpu(&i.gpu), Tone::Text));
            let used = crate::host::host().and_then(|h| h.video_memory_groups()).map(|g| g[0][1]);
            let vram = match used {
                Some(used) => format!("{:.1} / {:.1} GB", gb(used), gb(i.vram)),
                None => format!("{:.1} GB", gb(i.vram)),
            };
            rows.push(line("VRAM", &vram, Tone::Value));
            rows.push(line("Driver", &i.driver, Tone::Text));
            rows.push(line("CPU", &i.cpu, Tone::Text));
            let (total, in_use) = ram_now();
            rows.push(line("RAM", &ram_line(&i.ram, total), Tone::Text));
            rows.push(line("RAM in use", &format!("{:.1} / {:.1} GB", gb(in_use), gb(total)), Tone::Value));
            rows.push(line("Windows", &i.os, Tone::Text));
        }
        None => rows.push(line("GPU", "not known yet", Tone::Dim)),
    }
    let size = output_size().map_or_else(|| "-".to_owned(), |[w, h]| format!("{w}x{h}"));
    rows.push(line("Output", &size, Tone::Text));
    rows.push(line("Upscaler", upscaler_text(), Tone::Text));
    rows.push(line("Frame generation", &generation_text(), Tone::Text));
    // ("NVIDIA (CMAC)" since 2026-12-12, the CMAC Engine; was "NVIDIA (cmac)".)
    rows.push(line("Engine", "NVIDIA (CMAC)", Tone::Dim));
    rows
}

/// Makes the top right corner's panel anew: the recording's mark while F2
/// records, and the specs while F5 shows them; nothing, hidden.
///
/// (Restored 2026-12-07, the user's word: the specs "as it was before"; plan
/// UI-8b had moved them to a bottom right panel of their own that day.)
pub(crate) fn refresh() {
    let rec = super::record::corner();
    let specs = shown();
    if rec.is_empty() && !specs {
        super::hide_right();
        return;
    }
    // As wide as the longest of the recording's lines, within the specs'.
    let widest = rec.iter().map(|l| cmac_core::i18n::display_width(l) as u16).max().unwrap_or(0);
    let mut rows = Vec::new();
    for line in rec {
        rows.push(Row { band: Band::Plain, spans: vec![span(0, line, Tone::Value)] });
    }
    if specs {
        rows.extend(self::rows());
    }
    super::show_at_right(Panel { columns: if specs { COLUMNS.max(widest.min(72)) } else { widest.clamp(24, 72) }, rows });
}

/// The CPU's name as people say it: `Intel(R) Core(TM) i9-14900KF` is
/// `i9-14900KF`, `AMD Ryzen 9 7950X3D` is `Ryzen 9 7950X3D`.
pub(crate) fn short_cpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    let name = name.split(" @ ").next().unwrap_or(&name);
    let words: Vec<&str> =
        name.split_whitespace().filter(|w| !matches!(*w, "Intel" | "Core" | "AMD" | "CPU" | "Processor")).collect();
    let end = words.iter().position(|w| matches!(*w, "w/" | "with")).unwrap_or(words.len());
    let short = words[..end].join(" ");
    if short.is_empty() { name.trim().to_owned() } else { short }
}

/// The GPU's name as people say it: `NVIDIA GeForce RTX 4090` is
/// `RTX 4090`, `AMD Radeon RX 7900 XTX` is `RX 7900 XTX`.
pub(crate) fn short_gpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| !matches!(*w, "AMD" | "Radeon" | "NVIDIA" | "GeForce" | "Intel" | "Graphics"))
        .collect();
    let short = words.join(" ");
    if short.is_empty() { name.trim().to_owned() } else { short }
}

/// The graphics card, its driver, the processor and the memory as people name them, for F3's
/// large panel (2026-12-22); `installed` is the memory as the system counts it, in bytes. None
/// before there is a device.
pub(crate) fn names(installed: u64) -> Option<[String; 4]> {
    let i = info()?;
    Some([short_gpu(&i.gpu), i.driver.clone(), short_cpu(&i.cpu), ram_line(&i.ram, installed)])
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

/// The RAM, from the firmware's SMBIOS memory devices.
fn ram() -> Ram {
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
    ram_of(table)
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
/// "Undefined" or a bare JEDEC code there).
fn maker_named(maker: &str) -> bool {
    let lower = maker.to_ascii_lowercase();
    !matches!(lower.as_str(), "unknown" | "undefined" | "not specified" | "manufacturer" | "none")
        && !lower.starts_with("0x")
        && maker.chars().any(|c| c.is_ascii_alphabetic())
        && !maker.chars().all(|c| c.is_ascii_hexdigit())
}

/// The RAM's line: `64GB G.Skill DDR5-6000` (with no description, the size
/// the system counts, in whole GB).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_shortened_as_people_say_them() {
        assert_eq!(short_cpu("Intel(R) Core(TM) i9-14900KF"), "i9-14900KF");
        assert_eq!(short_cpu("AMD Ryzen 9 7950X3D"), "Ryzen 9 7950X3D");
        assert_eq!(short_cpu("AMD Ryzen 7 8845HS w/ Radeon 780M Graphics"), "Ryzen 7 8845HS");
        assert_eq!(short_gpu("NVIDIA GeForce RTX 4090"), "RTX 4090");
        assert_eq!(short_gpu("AMD Radeon RX 7900 XTX"), "RX 7900 XTX");
        assert_eq!(short_gpu("GPU"), "GPU");
    }

    #[test]
    fn the_driver_reads_as_its_parts_and_nvidias_number() {
        let v = (32u64 << 48) | (15 << 16) | 6614;
        assert_eq!(driver_text(v, 0x10DE), "32.0.15.6614 (566.14)");
        assert_eq!(driver_text(v, 0x1002), "32.0.15.6614");
    }

    #[test]
    fn the_ram_line_says_what_the_firmware_does() {
        let ram = Ram { bytes: 64 << 30, kind: Some("DDR5"), speed: Some(6000), maker: Some("G.Skill".into()) };
        assert_eq!(ram_line(&ram, 0), "64GB G.Skill DDR5-6000");
        assert_eq!(ram_line(&Ram::default(), 32 << 30), "32GB");
    }
}
