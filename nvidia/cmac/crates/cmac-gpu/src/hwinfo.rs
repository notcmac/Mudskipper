//! What this PC is, read without a D3D12 device: the card the layer would
//! pick (name, vendor, its own memory), the system's memory and logical
//! processors, the system (Windows 10 or 11, Wine/Proton, a Steam Deck) and
//! the desktop's display (size, refresh rate, HDR on).
//!
//! For the settings recommendation (`cmac_hle::settings`, `cmac recommend`):
//! nothing here changes anything, and every read that fails leaves its
//! field at "not known" (zero, `None`, [`Vendor::Other`]).

use std::sync::OnceLock;

/// `CMAC_CARD_LIKE_MB` (for tests, unset): the engine takes the card for one
/// of so many MB, to try on a large card what it does on a small one. Every
/// rule that goes by the card's size sees that size ([`dedicated`]), and the
/// budget is what Windows would give a program there ([`like_budget`]). The
/// system itself still has the whole card, so nothing is moved to the PC's
/// memory for want of room: a use over the budget shows in the memory line,
/// and not as the slow frames it would mean on a real one. Ours, 2026-12-24.
fn like() -> Option<u64> {
    static LIKE: OnceLock<Option<u64>> = OnceLock::new();
    *LIKE.get_or_init(|| {
        let like = parse_like(&std::env::var("CMAC_CARD_LIKE_MB").unwrap_or_default());
        if let Some(bytes) = like {
            tracing::warn!(
                card_mb = bytes >> 20,
                budget_mb = like_budget(bytes) >> 20,
                "the card is taken for a smaller one (CMAC_CARD_LIKE_MB, for tests)"
            );
        }
        like
    })
}

/// At least 2 GB, as the smallest card the title was ever tried on.
fn parse_like(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok().filter(|mb| (2048..=1 << 20).contains(mb)).map(|mb| mb << 20)
}

/// What Windows gives a program of a card of `card` bytes: all but a tenth
/// (512 MiB at most) and a twentieth (256 MiB at most), as GetJinxedSis (Jinx
/// 4b1b305) read it in Windows' graphics kernel.
fn like_budget(card: u64) -> u64 {
    card - (card / 10).min(512 << 20) - (card / 20).min(256 << 20)
}

/// The card's own memory for every rule that goes by it: `own`, or what
/// `CMAC_CARD_LIKE_MB` says where that is less.
pub(crate) fn dedicated(own: u64) -> u64 {
    like().map_or(own, |like| own.min(like))
}

/// The system's `budget`, or the smaller card's of `CMAC_CARD_LIKE_MB`.
pub(crate) fn budget(budget: u64) -> u64 {
    like().map_or(budget, |like| budget.min(like_budget(like)))
}

/// `CMAC_CARD_NO_BAR=1` (for tests): the card is taken for one whose memory the
/// processor does not map, as an RTX 20, a PC with Resizable BAR off or a Windows
/// before 11 24H2 has it. Ours, 2026-12-25.
///
/// With names in place of `1`, separated by commas, only those parts do without
/// such memory ([`no_bar_for`]): `scratch` (the lists' scratch memory), `directory`
/// (title memory by address), `tables` (by view heap slot), `detile` (tiled textures
/// on their way), `rays` (the live tables of ray tracing) and `windows`.
pub(crate) fn no_bar() -> bool {
    no_bar_for("1")
}

/// Whether `part` does without card memory the processor maps ([`no_bar`]).
pub(crate) fn no_bar_for(part: &str) -> bool {
    static PARTS: OnceLock<Vec<String>> = OnceLock::new();
    let parts = PARTS.get_or_init(|| {
        let asked = std::env::var("CMAC_CARD_NO_BAR").unwrap_or_default();
        let parts: Vec<String> = asked.split(',').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty() && p != "0").collect();
        if !parts.is_empty() {
            tracing::warn!(?parts, "the card is taken for one whose memory the processor does not map (1: everywhere; else for these parts; CMAC_CARD_NO_BAR, for tests)");
        }
        parts
    });
    parts.iter().any(|p| p == part)
}

#[cfg(test)]
mod like_tests {
    use super::{like_budget, parse_like};

    #[test]
    fn a_smaller_card_has_its_own_size_and_budget() {
        assert_eq!(parse_like(" 8192 "), Some(8 << 30));
        for no in ["", "0", "1024", "8 GB", "-1"] {
            assert_eq!(parse_like(no), None, "{no:?}");
        }
        // (An RTX 4050 of 6 GB: 5,152 MB of 5,920 measured by Jinx's author.)
        assert_eq!(like_budget(5_920 << 20) >> 20, 5_152);
        assert_eq!(like_budget(8 << 30) >> 20, 7_424);
        assert_eq!(like_budget(4 << 30) >> 20, 3_481);
    }
}

/// Who made the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl Vendor {
    /// By the adapter's PCI vendor id.
    pub const fn of(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            _ => Self::Other,
        }
    }
}

/// The system cmac.exe runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows10,
    Windows11,
    /// Wine or Proton on Linux.
    Proton,
    /// Proton on a Steam Deck (`SteamDeck=1`).
    SteamDeck,
}

impl Os {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Windows10 => "Windows 10",
            Self::Windows11 => "Windows 11",
            Self::Proton => "Linux (Wine/Proton)",
            Self::SteamDeck => "Steam Deck",
        }
    }

    pub const fn on_wine(self) -> bool {
        matches!(self, Self::Proton | Self::SteamDeck)
    }
}

/// The desktop's display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Display {
    pub width: u32,
    pub height: u32,
    /// 0 when not known.
    pub refresh_hz: u32,
    /// Windows' HDR is on for it.
    pub hdr: bool,
}

/// This PC, as far as it could be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hardware {
    /// The card's name as the driver gives it; empty when none was found.
    pub gpu: String,
    pub vendor: Vendor,
    /// The card's own memory in MiB (0: not known, or none of its own).
    pub vram_mb: u64,
    /// The system's memory in GiB, rounded to the nearest (0: not known).
    pub ram_gb: u64,
    /// Logical processors (0: not known).
    pub threads: u32,
    pub os: Os,
    pub display: Option<Display>,
}

/// GiB of system memory from its bytes: firmware keeps some back, so 16 GiB
/// reads as 15.9 and rounds up again.
pub const fn ram_gb_of(bytes: u64) -> u64 {
    (bytes + (1 << 29)) >> 30
}

/// Windows 11 by its build number (22000 on).
pub const fn windows_of(build: u32) -> Os {
    if build >= 22000 { Os::Windows11 } else { Os::Windows10 }
}

#[cfg(windows)]
fn ram_bytes() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a zeroed MEMORYSTATUSEX with its length set, as the call asks.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `m` lives through the call.
    if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 { m.ullTotalPhys } else { 0 }
}

#[cfg(windows)]
fn os() -> Os {
    if crate::host::on_wine() {
        return if std::env::var("SteamDeck").is_ok_and(|v| v.trim() == "1") { Os::SteamDeck } else { Os::Proton };
    }
    #[repr(C)]
    struct VersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut VersionInfo) -> i32;
    }
    let mut v = VersionInfo { size: size_of::<VersionInfo>() as u32, major: 0, minor: 0, build: 0, platform: 0, csd: [0; 128] };
    // SAFETY: an OSVERSIONINFOW with its size set; the call only fills it.
    if unsafe { RtlGetVersion(&mut v) } != 0 {
        return Os::Windows10;
    }
    windows_of(v.build)
}

#[cfg(windows)]
fn card() -> Option<(String, Vendor, u64, Option<Display>)> {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_REMOTE, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory1, IDXGIFactory6, IDXGIOutput6,
    };
    use windows::core::Interface;

    let skip = (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32;
    // SAFETY: a DXGI factory made and asked for its adapters, each for its description.
    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok()?;
    let mut found: Vec<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> = Vec::new();
    // The order the host device takes them in (`host::create_host_device`):
    // the high-performance card first, so a laptop's own card and not its
    // processor's.
    if let Ok(six) = factory.cast::<IDXGIFactory6>() {
        for i in 0..32 {
            // SAFETY: indices in order on a live factory.
            let Ok(a) = (unsafe { six.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }) else { break };
            // SAFETY: a live adapter.
            if let Ok(d) = unsafe { a.GetDesc1() } {
                found.push((a, d));
            }
        }
    }
    if found.is_empty() {
        for i in 0..32 {
            // SAFETY: indices in order on a live factory.
            let Ok(a) = (unsafe { factory.EnumAdapters1(i) }) else { break };
            // SAFETY: a live adapter.
            if let Ok(d) = unsafe { a.GetDesc1() } {
                found.push((a, d));
            }
        }
    }
    let (_, desc) = found.iter().find(|(_, d)| d.Flags & skip == 0)?;
    let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..end]).trim().to_owned();
    // The display is the desktop's first output, whichever card drives it
    // (a laptop's panel hangs on the processor's).
    let display = found.iter().find_map(|(a, _)| {
        // SAFETY: a live adapter's first output and its description.
        let out = unsafe { a.EnumOutputs(0) }.ok()?;
        let d = unsafe { out.cast::<IDXGIOutput6>().ok()?.GetDesc1() }.ok()?;
        let r = d.DesktopCoordinates;
        // The display mode's own size where it can be read: DXGI's is scaled
        // by the desktop's text size for a process that is not DPI-aware.
        let (width, height, refresh_hz) = mode().unwrap_or(((r.right - r.left).unsigned_abs(), (r.bottom - r.top).unsigned_abs(), 0));
        Some(Display {
            width,
            height,
            refresh_hz,
            hdr: d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
        })
    });
    Some((name, Vendor::of(desc.VendorId), dedicated(desc.DedicatedVideoMemory as u64) >> 20, display))
}

/// The primary display's mode: width, height and refresh rate (0 when not
/// known; 1 is Windows' "the hardware's default").
#[cfg(windows)]
fn mode() -> Option<(u32, u32, u32)> {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    // SAFETY: a zeroed DEVMODEW with its size set, filled by the call.
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    // SAFETY: the primary display (null name), `mode` lives through the call.
    if unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) } == 0 {
        return None;
    }
    let hz = if mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 0 };
    (mode.dmPelsWidth > 0 && mode.dmPelsHeight > 0).then_some((mode.dmPelsWidth, mode.dmPelsHeight, hz))
}

/// This PC. Cheap enough for a start (one DXGI factory), and never fails:
/// what cannot be read is left at "not known".
#[cfg(windows)]
pub fn detect() -> Hardware {
    let (gpu, vendor, vram_mb, display) = card().unwrap_or((String::new(), Vendor::Other, 0, None));
    Hardware {
        gpu,
        vendor,
        vram_mb,
        ram_gb: ram_gb_of(ram_bytes()),
        threads: std::thread::available_parallelism().map_or(0, |n| n.get() as u32),
        os: os(),
        display,
    }
}

#[cfg(not(windows))]
pub fn detect() -> Hardware {
    Hardware {
        gpu: String::new(),
        vendor: Vendor::Other,
        vram_mb: 0,
        ram_gb: 0,
        threads: std::thread::available_parallelism().map_or(0, |n| n.get() as u32),
        os: Os::Proton,
        display: None,
    }
}

/// Whether this run's card is AMD's: the host device's adapter once it is made, else the card [`detect`] finds
/// first (the order the host device takes them in), read once. As the host's own check, an adapter that calls
/// itself NVIDIA is not AMD's whatever its vendor number.
///
/// Added 2026-12-11 for the vodka v0.5.3 to v0.5.5 ports (round 3): the speed and behaviour changes taken from
/// vodka start on for an NVIDIA card and off for an AMD one ([`on_unless_amd`]), as upstream's AMD release does
/// not have them.
pub fn amd_card() -> bool {
    // (Only a host already made: asking would make the device, too early for what is read before it.)
    if let Some(host) = crate::host::host_if_initialized() {
        return host.is_amd();
    }
    offline_card().unwrap_or_else(first_card_amd)
}

/// 2026-12-25 (the cut plan's X4a). `cmac translate --host amd-*` (no host device is made): [`amd_card`] is true
/// as on an AMD card whatever card this PC has, so the AMD-only replacement folders are chosen as in play. Never
/// set in a run: a made host device answers first.
///
/// 2026-12-27 (the next plan's scale-3): `cmac translate --host nvidia` sets the other form, so [`amd_card`] is
/// false as on an NVIDIA card even on a PC with an AMD card, and every `CMAC_AMD_*` switch stays off. 0: no
/// offline form, [`OFFLINE_FORM_AMD`] or [`OFFLINE_FORM_NVIDIA`].
static OFFLINE_CARD: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const OFFLINE_FORM_AMD: u8 = 1;
const OFFLINE_FORM_NVIDIA: u8 = 2;

/// Sets [`OFFLINE_CARD`] to AMD's (`crate::offline::translate_as_amd`).
pub(crate) fn set_offline_amd() {
    OFFLINE_CARD.store(OFFLINE_FORM_AMD, std::sync::atomic::Ordering::Relaxed);
}

/// Sets [`OFFLINE_CARD`] to NVIDIA's (`crate::offline::translate_as`, the next plan's scale-3).
pub(crate) fn set_offline_nvidia() {
    OFFLINE_CARD.store(OFFLINE_FORM_NVIDIA, std::sync::atomic::Ordering::Relaxed);
}

/// The offline form's card maker (`Some(true)` AMD's, `Some(false)` NVIDIA's), `None` with no offline form.
fn offline_card() -> Option<bool> {
    offline_card_of(OFFLINE_CARD.load(std::sync::atomic::Ordering::Relaxed))
}

/// [`offline_card`]'s reading of [`OFFLINE_CARD`]'s value. Pure.
const fn offline_card_of(form: u8) -> Option<bool> {
    match form {
        OFFLINE_FORM_AMD => Some(true),
        OFFLINE_FORM_NVIDIA => Some(false),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn an_offline_nvidia_form_is_not_an_amd_card() {
    assert_eq!(offline_card_of(0), None);
    assert_eq!(offline_card_of(OFFLINE_FORM_AMD), Some(true));
    assert_eq!(offline_card_of(OFFLINE_FORM_NVIDIA), Some(false));
}

/// 2026-12-26 (the AMD speed plan's frame heap start-up guard): [`amd_card`] only when it is known without
/// asking a card: the host device's once made, the offline choice, or the first card once [`first_card_amd`]
/// has read it; `None` before any of them. Never enumerates adapters (a crash report asks it).
pub fn amd_card_if_known() -> Option<bool> {
    if let Some(host) = crate::host::host_if_initialized() {
        return Some(host.is_amd());
    }
    if let Some(amd) = offline_card() {
        return Some(amd);
    }
    FIRST_CARD_AMD.get().copied()
}

/// [`first_card_amd`]'s answer, once read.
static FIRST_CARD_AMD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// [`amd_card`] before the host device is made: the first card [`card`] finds, read once (2026-12-11).
#[cfg(windows)]
fn first_card_amd() -> bool {
    *FIRST_CARD_AMD.get_or_init(|| card().is_some_and(|(name, vendor, ..)| vendor == Vendor::Amd && !name.to_ascii_uppercase().contains("NVIDIA")))
}

#[cfg(not(windows))]
fn first_card_amd() -> bool {
    false
}

/// Whether this run's card is an AMD one FSR 4 is slower than FSR 3.1 on: any before RDNA 4 (2026-12-26, OnlyMud:
/// "it costs me 4 fps" on RDNA 3). The launcher has the same rule (`choices.rs` `made_for_fsr4`).
pub fn amd_card_before_fsr4() -> bool {
    static BEFORE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    amd_card() && *BEFORE.get_or_init(|| !made_for_fsr4(&first_card_name()))
}

#[cfg(windows)]
fn first_card_name() -> String {
    card().map(|(name, ..)| name).unwrap_or_default()
}

#[cfg(not(windows))]
fn first_card_name() -> String {
    String::new()
}

/// Whether the AMD card `name` is made for FSR 4: Radeon RX 9000 and newer, Radeon AI PRO R9000. A name that was
/// not read or is no Radeon's leaves the choice as it was.
fn made_for_fsr4(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if !upper.contains("RADEON") || upper.contains("AI PRO R9") {
        return true;
    }
    let number = upper.find("RX ").map(|at| upper[at + 3..].trim_start().chars().take_while(char::is_ascii_digit).collect::<String>());
    number.and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 9000)
}

/// A switch that is on by default except on an AMD card ([`amd_card`]): `0`, `off`, `false` or `no` turn it
/// off, any other value turns it on, unset (or blank) leaves the card's default. Added 2026-12-11 for the
/// vodka round-3 ports (`CMAC_MOUSE_RAW_THREAD`, `CMAC_TURN_LIMIT`'s patch, `CMAC_ALIAS_OVERLAP_LIMIT`,
/// `CMAC_COMPILE_RAM_GUARD`); each says so once in the log.
pub fn on_unless_amd(var: &str) -> bool {
    let value = std::env::var(var).ok();
    let on = switch_on_unless_amd(value.as_deref(), amd_card);
    tracing::info!(on, set = value.is_some(), "{var}: on by default except on an AMD card");
    on
}

/// [`on_unless_amd`]'s reading of a value, with `amd` asked only when the value leaves the default.
/// (`pub(crate)` since 2026-12-11, round 5: `list::thin`'s `CMAC_DEFER_LISTS` reads its value by it too.)
pub(crate) fn switch_on_unless_amd(value: Option<&str>, amd: impl FnOnce() -> bool) -> bool {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => !(v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")),
        None => !amd(),
    }
}

/// 2026-12-25 (the cut plan's stall fix): a switch that is on by default on an AMD card only, the reverse of
/// [`switch_on_unless_amd`]. `1`, `on`, `true` or `yes` turn it on, any other value turns it off, unset (or
/// blank) leaves the card's default: on for AMD, off for every other card (so NVIDIA runs as before).
pub(crate) fn switch_on_for_amd(value: Option<&str>, amd: impl FnOnce() -> bool) -> bool {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes"),
        None => amd(),
    }
}

#[cfg(test)]
#[test]
fn a_switch_on_for_amd_follows_its_value_then_the_card() {
    // 2026-12-25: unset is on for AMD, off for NVIDIA; a value wins on either.
    assert!(switch_on_for_amd(None, || true));
    assert!(!switch_on_for_amd(None, || false));
    assert!(!switch_on_for_amd(Some("  "), || false));
    assert!(switch_on_for_amd(Some("1"), || panic!("not asked")));
    assert!(switch_on_for_amd(Some(" ON "), || false));
    assert!(!switch_on_for_amd(Some("0"), || panic!("not asked")));
    assert!(!switch_on_for_amd(Some("off"), || true));
}

#[cfg(test)]
#[test]
fn a_switch_on_unless_amd_follows_its_value_then_the_card() {
    // 2026-12-11, vodka round 3: unset is on for NVIDIA, off for AMD; a value wins on either.
    assert!(switch_on_unless_amd(None, || false));
    assert!(!switch_on_unless_amd(None, || true));
    assert!(!switch_on_unless_amd(Some("  "), || true));
    assert!(switch_on_unless_amd(Some("1"), || true));
    assert!(switch_on_unless_amd(Some("on"), || true));
    assert!(!switch_on_unless_amd(Some("0"), || panic!("not asked")));
    assert!(!switch_on_unless_amd(Some(" OFF "), || false));
    assert!(!switch_on_unless_amd(Some("false"), || false));
    assert!(!switch_on_unless_amd(Some("no"), || false));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-26: FSR 4 on RDNA 4 and newer; a name not read leaves the choice.
    #[test]
    fn fsr_4_is_for_the_cards_made_for_it() {
        for name in ["AMD Radeon RX 9070 XT", "AMD Radeon RX 10070", "AMD Radeon AI PRO R9700", ""] {
            assert!(super::made_for_fsr4(name), "{name}");
        }
        for name in ["AMD Radeon RX 7900 XTX", "AMD Radeon RX 6800", "AMD Radeon 780M", "AMD Radeon(TM) Graphics"] {
            assert!(!super::made_for_fsr4(name), "{name}");
        }
    }

    #[test]
    fn vendors_are_told_by_their_pci_id() {
        assert_eq!(Vendor::of(0x10DE), Vendor::Nvidia);
        assert_eq!(Vendor::of(0x1002), Vendor::Amd);
        assert_eq!(Vendor::of(0x8086), Vendor::Intel);
        assert_eq!(Vendor::of(0x1414), Vendor::Other);
    }

    /// Windows reports a little under the installed memory; the nearest GiB is
    /// what the player calls it.
    #[test]
    fn system_memory_rounds_to_the_installed_size() {
        assert_eq!(ram_gb_of(0), 0);
        assert_eq!(ram_gb_of(15_900 << 20), 16);
        assert_eq!(ram_gb_of(32_700 << 20), 32);
        assert_eq!(ram_gb_of(7_600 << 20), 7);
        assert_eq!(ram_gb_of(8_100 << 20), 8);
    }

    #[test]
    fn windows_11_starts_at_build_22000() {
        assert_eq!(windows_of(19045), Os::Windows10);
        assert_eq!(windows_of(22000), Os::Windows11);
        assert_eq!(windows_of(26100), Os::Windows11);
    }

    /// Reading this PC never fails and gives something a line can be made of.
    #[test]
    fn detection_does_not_fail() {
        let h = detect();
        assert!(h.threads >= 1);
        if !h.gpu.is_empty() {
            assert!(!h.gpu.contains('\0'));
        }
    }
}
