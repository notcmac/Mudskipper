//! What the maker of the run's card needs set that another maker's does
//! not: chosen once when the program starts, before anything reads a
//! setting.
//!
//! The cards Mudskipper is tuned on are AMD's. For them, as for Intel's and
//! any other maker's, nothing is chosen here: every setting stays as it was,
//! and the run is the run it was before this module existed. An NVIDIA card
//! gets [`NVIDIA`].
//!
//! A setting given by hand (in the environment, with `play.ps1 -More`, in the
//! launcher's box) is never changed. `MUD_CARD_SETTINGS=0` chooses nothing on
//! any card. So does `MUD_HOST_RDNA=1`, with which `mudskipper translate`
//! translates as for an AMD card whatever card the PC has.

use std::sync::OnceLock;

/// NVIDIA's PCI vendor id.
pub const NVIDIA_VENDOR: u32 = 0x10de;

/// What a run on an NVIDIA card is given, where it is not given by hand.
///
/// - `MUD_FAULT_NOTES_LATE=0`: a page of title memory a program finds
///   without a copy is noted at once, behind a branch after each read, as
///   before that switch. Noted late (the default, measured on an RX 7900
///   XTX), the 59 programs of the title that walk its ray-tracing structures
///   come out as modules `dxil.dll` calls invalid ("Module bitcode is
///   invalid"). AMD's compiler takes them; NVIDIA's (`nvgpucomp64.dll`)
///   takes an access violation in itself and the pipeline is refused with
///   `E_OUTOFMEMORY` (0x8007000E), so every draw and dispatch of those
///   programs was dropped. Measured on an RTX 5070 Ti (driver 616.92,
///   2026-12-05) over every program of the title: 60 compute pipelines
///   refused so with the notes late, 1 with them at once (59 modules invalid
///   against none). docs/nvidia-port-runlog.md has the lists.
/// - `MUD_INDIRECT_WIDE_NVIDIA=1`: an indirect dispatch of more than 65,535
///   groups runs as the title asks, as on an AMD card (`crate::indirect`'s
///   `wide_on_nvidia`). Cut to 65,535, the title's first tile list (67,440
///   groups at 2560x1440) loses the lowest tiles of the picture. The card
///   runs every group once: `indirect`'s test
///   `card_runs_wide_indirect_dispatches` on the same card and driver, for
///   67,440, 115,200 and 2^20 groups. D3D12 names 65,535 as a dispatch's
///   most, so a driver may one day refuse: `0` by hand cuts again.
/// - `MUD_DWORD_VIEWS=1`: a buffer view of the title's that begins between
///   two multiples of 16 bytes is made in place, as a structured view of
///   4-byte elements, instead of on a copy of its own bytes brought up to
///   date from the title's memory (`crate::descriptor::host::dword_views`).
///   An AMD card's heap has raw twins for these, whose descriptors the layer
///   moves; a host without twins made about 2,900 such copies' views a frame
///   of the city, and what a shader wrote through another view of the same
///   bytes was not in them: the scene's triangles went between the wrong
///   vertices (2026-12-05). The RTX 5070 Ti reads and writes such views in
///   place byte for byte (`crate::indirect`'s test
///   `raw_views_at_dword_offsets_on_the_card`).
/// - `MUD_MESH_QUAD_OPS=0`: a mesh program's quad swizzles are four lane
///   reads and their selects (`Lower::quad_pick`), not the host's quad reads
///   across (`mudskipper_shader::emit::mesh_quad_ops_on`). Both take a quad
///   to be threads 4n..4n+3; outside pixel programs D3D12 leaves which
///   threads are a quad to the driver, and NVIDIA's are not those in a mesh
///   program. With the quad reads, characters, vehicles and the docks were
///   torn into shards across the screen on an RTX 5070 Ti (driver 616.92,
///   2026-12-05, runs placement-card-1 against quad-off-strides-card,
///   docs/nvidia-port-runlog.md); with lane reads they draw whole. Part of
///   the translation (the shader cache keys on it), so an AMD card's
///   translations are not touched.
/// - `MUD_PORT_CONSTANTS=1`: the title's 32-bit graphics memory read and
///   written by the card in place (renderer port 1, `crate::port`), whatever
///   the launcher's Fast and Safe choices are. On copies of that memory
///   (`0`, the run without Fast) skinned characters and vehicles were torn
///   on an RTX 5070 Ti (2026-12-05, runs quad-off-constants-copied,
///   constants-copied-no-chunks, docs/nvidia-port-runlog.md): the title
///   keeps its constants and what its skinning passes write in the same
///   ring, and a copy brought up to date puts the CPU's old bytes over the
///   card's. In place there is one memory. On an AMD card it stays the Fast
///   choice's, as before.
/// - `MUD_PORT_TWIN=1` and `MUD_TITLE_CBV_ALIGN=256`: that memory on a twin
///   in the card's own memory (`crate::port::twin`), not read across the bus
///   where the title keeps it. The heap is private memory the kernel watches
///   for writes; each 4 KiB page the CPU wrote goes up whole as the title
///   submits, and the per-draw constant buffers, which the title is made to
///   put on 256 bytes (`mudskipper-loader`'s `constant_ring`), are read in
///   the twin where it wrote them. In place the RTX 5070 Ti drew whole at
///   4-5 fps; on the twin, whole at 13-14 fps (driver 616.92, 2026-12-05,
///   runs twin-safe and twin-nofast, docs/nvidia-port-runlog.md). Only
///   without the launcher's Fast choice, which an NVIDIA card leaves out
///   (the launcher's `Choices::settings`, `play.ps1`): with it, the same
///   scenes were in shards (runs twin-fast-a, twin-fast-a1). One switch at a
///   time on top of the twin (13:15-13:35, runs bis-*): `MUD_MESH_REAL_COUNTS=1`
///   alone shatters houses, trees, the player and the road; the other four
///   (`MUD_PICKED_WRITES=2`, `MUD_TITLE_RING_PAGES=64`, `MUD_SEND_STAGE=1`,
///   `MUD_TITLE_SUBMIT_MERGE=1`) leave the geometry whole. Square tiles of
///   stale shadow along shadow edges, while the view moves, come and go
///   without any of them as well (runs bis-ring64, nv-release-4m), so the
///   tiles of runs bis-picked and nv-fastrest are not theirs alone. The rest of
///   Fast buys about 2 fps on the twin (run nv-fastrest). The RTX 5070 tree drew
///   whole on its own twin of the same design at 33-36 fps (run darner-twin).
///   An AMD card has the twin with the launcher's Fast choice (2026-12-07,
///   plan P0.2: whole, and 3.5 ms less card time a frame on an RX 7900 XTX).
///
/// - `MUD_NV_WC_NO_BACK=1` and `MUD_CARD_BUFFERS_MIN_KB=64` (round 2,
///   2026-12-05, from the Darner tree's `WC_NO_BACK` and
///   `CARD_BUFFERS_MIN_KB`): write-combined memory not read back
///   (`crate::nv::wc_no_back`), and title buffers from 64 KiB up copied into
///   the card's memory (`crate::shadow`'s `card_min_bytes`, 4 MiB on a 16 GB
///   card without it). Together they took the S0 save from 11 to 21-22 fps
///   rendered (runs r2-e0, r2-e1, r2-e2, r2-e3: no waits for the card left
///   in a frame), and every round-2 run after them (r2-f0 to r2-g5, about
///   15 runs of 5.5 minutes) drew with both. In round 1, without write-combined
///   memory left alone, 64 KiB alone tore boats, a wall and the player apart in
///   two runs of four (runs rel-repeat, rel-words), and with
///   `MUD_PICKED_WRITES=2` as well the game never left its loading screen (run
///   rel-64k-picked). `MUD_CARD_BUFFERS_MIN_KB=4096` puts the 4 MiB back.
/// - `MUD_NV_LIGHTING=darner`: the Darner tree's lighting
///   (`crate::nv::darner_light`). Round 2's r2-g5-darnerlight drew it at 29 fps
///   against 26 without (r2-g0, the same settings otherwise). `MUD_NV_LIGHTING`
///   set to anything else leaves it out.
pub const NVIDIA: &[(&str, &str)] = &[
    ("MUD_FAULT_NOTES_LATE", "0"),
    ("MUD_INDIRECT_WIDE_NVIDIA", "1"),
    ("MUD_DWORD_VIEWS", "1"),
    ("MUD_MESH_QUAD_OPS", "0"),
    ("MUD_PORT_CONSTANTS", "1"),
    ("MUD_PORT_TWIN", "1"),
    ("MUD_TITLE_CBV_ALIGN", "256"),
    // Round 2's measured winners (above).
    ("MUD_NV_WC_NO_BACK", "1"),
    ("MUD_CARD_BUFFERS_MIN_KB", "64"),
    ("MUD_NV_LIGHTING", "darner"),
];

/// The settings chosen for a card of `vendor` (a PCI vendor id): NVIDIA's
/// have some, no other maker's has any.
pub fn settings(vendor: u32) -> &'static [(&'static str, &'static str)] {
    if vendor == NVIDIA_VENDOR { NVIDIA } else { &[] }
}

/// What [`choose`] did: the card it found and the settings it set for it.
struct Chosen {
    vendor: u32,
    set: Vec<&'static str>,
}

static CHOSEN: OnceLock<Option<Chosen>> = OnceLock::new();

/// Whether nothing is chosen for any card: `MUD_CARD_SETTINGS` is `0` or
/// `off`, or the translation is asked for as for an AMD card
/// (`MUD_HOST_RDNA=1`).
fn off(var: impl Fn(&str) -> Option<String>) -> bool {
    var("MUD_CARD_SETTINGS").is_some_and(|v| matches!(v.trim(), "0" | "off"))
        || var("MUD_HOST_RDNA").is_some_and(|v| v.trim() == "1")
}

/// The settings of a card of `vendor` that are not `given` yet.
fn wanted(vendor: u32, given: impl Fn(&str) -> bool) -> Vec<(&'static str, &'static str)> {
    settings(vendor).iter().copied().filter(|&(name, _)| !given(name)).collect()
}

/// Sets, for the card the run's device will be made on ([`run_card`]), each
/// of its maker's settings that is not given. Nothing on an AMD card, an
/// Intel one or any other but NVIDIA's.
///
/// Call it at the start of `main`, before the program starts a thread (as
/// `mudskipper_core::names::adopt_old_settings`): everything that reads a
/// setting later, in this process and in those it starts, then reads the
/// card's.
#[cfg(windows)]
pub fn choose() {
    CHOSEN.get_or_init(|| {
        let (cpu, _) = this_cpu();
        tracing::info!(
            found = %found(),
            e_cores = if cpu.may_use_e_cores() { "as asked (MUD_TITLE_SLOW_CORES)" } else { "off (AMD processor)" },
            "the PC as found: graphics card and processor, each with its maker"
        );
        if off(|name| std::env::var(name).ok()) {
            return None;
        }
        let (vendor, card) = run_card()?;
        let set = wanted(vendor, |name| std::env::var_os(name).is_some());
        for &(name, value) in &set {
            // SAFETY: called at the start of `main`, before the program has
            // started any thread of its own, so nothing reads the
            // environment meanwhile.
            unsafe { std::env::set_var(name, value) };
        }
        if !set.is_empty() {
            let text: Vec<String> = set.iter().map(|(name, value)| format!("{name}={value}")).collect();
            tracing::info!(
                card = %card,
                set = %text.join(" "),
                "settings chosen for the card's maker (MUD_CARD_SETTINGS=0: none; one given by hand stays)"
            );
        }
        Some(Chosen { vendor, set: set.iter().map(|&(name, _)| name).collect() })
    });
}

/// Says once, when the host device is made on a card of `vendor`, which of
/// its maker's settings the run has and where each came from. Nothing for a
/// maker that has none (AMD, Intel).
#[cfg(windows)]
pub(crate) fn said(vendor: u32) {
    let all = settings(vendor);
    if all.is_empty() {
        return;
    }
    static SAID: OnceLock<()> = OnceLock::new();
    SAID.get_or_init(|| {
        let chosen = CHOSEN.get().and_then(Option::as_ref);
        let text: Vec<String> = all
            .iter()
            .map(|&(name, value)| match std::env::var(name) {
                Ok(now) if chosen.is_some_and(|c| c.set.contains(&name)) => format!("{name}={now} (chosen for the card)"),
                Ok(now) if now == value => format!("{name}={now} (given)"),
                Ok(now) => format!("{name}={now} (given; the card's is {value})"),
                Err(_) => format!("{name} not set (the card's is {value})"),
            })
            .collect();
        tracing::info!(settings = %text.join(", "), "an NVIDIA card's settings (crate::maker; MUD_CARD_SETTINGS=0: none chosen)");
        // The device is on another card than the one found at the start
        // (the two pick alike, but only device creation knows what a driver
        // refuses): its maker's settings were not chosen.
        if let Some(c) = chosen.filter(|c| c.vendor != vendor) {
            tracing::warn!(
                found = format_args!("{:#06x}", c.vendor),
                device = format_args!("{vendor:#06x}"),
                "the host device is on another maker's card than the one settings were chosen for at the start; name the card with MUD_D3D12_ADAPTER"
            );
        }
    });
}

/// The card a run's device is made on, asked without a device, as
/// `mudskipper_shader::emit::host::create_preferred_device` picks it: the
/// one `MUD_D3D12_ADAPTER` names (an index, or part of its name), else the
/// first hardware adapter in the system's high-performance order. Its PCI
/// vendor id and name.
///
/// `None` where the software adapter is asked for (`MUD_WARP=1`, a
/// diagnostics build's `MUD_D3D12_WARP`) or no hardware adapter is found:
/// nothing is chosen then.
#[cfg(windows)]
pub fn run_card() -> Option<(u32, String)> {
    found_card().map(|(vendor, name, _)| (vendor, name))
}

/// [`run_card`] with the card's own memory in bytes
/// (`DXGI_ADAPTER_DESC1::DedicatedVideoMemory`).
#[cfg(windows)]
fn found_card() -> Option<(u32, String, u64)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        IDXGIAdapter1, IDXGIFactory4, IDXGIFactory6,
    };
    if std::env::var("MUD_WARP").is_ok_and(|v| v == "1") || (cfg!(feature = "diagnostics") && crate::switch::on("MUD_D3D12_WARP")) {
        return None;
    }
    let software = |desc: &DXGI_ADAPTER_DESC1| {
        desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || (desc.VendorId == 0x1414 && desc.DeviceId == 0x8c)
    };
    let name = |desc: &DXGI_ADAPTER_DESC1| String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned();
    let found = |desc: &DXGI_ADAPTER_DESC1| (desc.VendorId, name(desc), desc.DedicatedVideoMemory as u64);
    let requested = std::env::var("MUD_D3D12_ADAPTER").unwrap_or_default();
    let requested = requested.trim();
    // SAFETY: plain DXGI calls on factories of our own.
    unsafe {
        if !requested.is_empty() {
            let factory = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            return (0..)
                .map_while(|index| factory.EnumAdapters1(index).ok().map(|adapter| (index, adapter)))
                .filter_map(|(index, adapter)| adapter.GetDesc1().ok().map(|desc| (index, desc)))
                .find(|(index, desc)| !software(desc) && names(requested, *index, &name(desc)))
                .map(|(_, desc)| found(&desc));
        }
        let factory = CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        (0..)
            .map_while(|index| factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .find(|desc| !software(desc))
            .map(|desc| found(&desc))
    }
}

/// This PC, read once without a device, for the launcher's Home screen and
/// the log: the card a run draws on ([`run_card`]) with its own memory, the
/// processor with its cores, and the PC's memory.
pub struct Pc {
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

#[cfg(windows)]
pub fn pc() -> &'static Pc {
    static PC: OnceLock<Pc> = OnceLock::new();
    PC.get_or_init(|| {
        let (cpu, cpu_name) = this_cpu();
        Pc { card: found_card(), cpu: *cpu, cpu_name: cpu_name.clone(), cores: crate::cores::cores_and_threads(), ram: crate::fit::ram() }
    })
}

/// `bytes` in whole gigabytes, to the nearest (a 16 GB card reports 15,995 MB).
pub fn gigabytes(bytes: u64) -> u64 {
    (bytes + (1 << 29)) >> 30
}

/// Whether `MUD_D3D12_ADAPTER`'s value names the adapter at `index` called
/// `name`: its index, or part of its name in any case.
fn names(requested: &str, index: u32, name: &str) -> bool {
    match requested.parse::<u32>() {
        Ok(wanted) => wanted == index,
        Err(_) => !requested.is_empty() && name.to_lowercase().contains(&requested.to_lowercase()),
    }
}

/// The maker of a card of PCI vendor `vendor`, in a word.
pub fn card_maker(vendor: u32) -> &'static str {
    match vendor {
        NVIDIA_VENDOR => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        _ => "other",
    }
}

/// The maker of the PC's processor, as the processor names itself (CPUID).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuMaker {
    Amd,
    Intel,
    Other,
}

impl CpuMaker {
    /// Of CPUID's vendor string.
    pub fn of(vendor: &str) -> CpuMaker {
        match vendor {
            "AuthenticAMD" => CpuMaker::Amd,
            "GenuineIntel" => CpuMaker::Intel,
            _ => CpuMaker::Other,
        }
    }

    /// In a word.
    pub fn word(self) -> &'static str {
        match self {
            CpuMaker::Amd => "AMD",
            CpuMaker::Intel => "Intel",
            CpuMaker::Other => "other",
        }
    }

    /// Whether the title's threads may be put on the E-cores
    /// (`MUD_TITLE_SLOW_CORES`, `crate::cores`): not on an AMD processor
    /// (the user, 2026-12-05) unless `MUD_AMD_HYBRID_CORES=1` and this PC's
    /// processor is AMD's and reports two or more efficiency classes (the
    /// Zen 4c/5c "c" cores of Ryzen 7040/8040 and Ryzen AI 300 laptop parts):
    /// then as on an Intel hybrid ([`e_cores_allowed`]). A Ryzen of one kind
    /// of core has none, so nothing changes there, switch or not.
    pub fn may_use_e_cores(self) -> bool {
        self != CpuMaker::Amd || (this_cpu().0 == CpuMaker::Amd && amd_hybrid_cores())
    }
}

/// Whether a processor of `maker` whose logical processors report the
/// efficiency classes `classes` may have the title's threads on its slow
/// cores, `switch` being `MUD_AMD_HYBRID_CORES` (`None`: not set): always on
/// an Intel or other processor; on an AMD one only with the switch at `1`
/// and two or more classes among `classes`.
pub fn e_cores_allowed(maker: CpuMaker, classes: &[u8], switch: Option<&str>) -> bool {
    if maker != CpuMaker::Amd {
        return true;
    }
    let on = switch.is_some_and(|v| v.trim() == "1");
    on && classes.first().is_some_and(|&first| classes.iter().any(|&c| c != first))
}

/// [`e_cores_allowed`] for this PC's AMD processor, read once (the classes
/// only where the switch is set).
fn amd_hybrid_cores() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let switch = std::env::var("MUD_AMD_HYBRID_CORES").ok();
        let Some(asked) = switch.as_deref() else { return false };
        let classes = crate::cores::efficiency_classes();
        let on = e_cores_allowed(CpuMaker::Amd, &classes, Some(asked));
        let mut kinds = classes.clone();
        kinds.sort_unstable();
        kinds.dedup();
        tracing::info!(
            asked,
            on,
            classes = kinds.len(),
            "an AMD processor's slow cores as an Intel hybrid's (MUD_AMD_HYBRID_CORES=1; only with two or more efficiency classes)"
        );
        on
    })
}

/// This PC's processor: its maker and its name (CPUID's brand string, else
/// its vendor string), read once.
pub fn this_cpu() -> &'static (CpuMaker, String) {
    static CPU: OnceLock<(CpuMaker, String)> = OnceLock::new();
    CPU.get_or_init(read_cpu)
}

#[cfg(target_arch = "x86_64")]
#[allow(unused_unsafe)]
fn read_cpu() -> (CpuMaker, String) {
    use std::arch::x86_64::__cpuid;
    let bytes = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    // SAFETY: CPUID is on every x86-64 processor; the brand leaves are asked
    // only where the processor says it has them.
    let (vendor, brand) = unsafe {
        let first = __cpuid(0);
        let vendor = bytes(&[first.ebx, first.edx, first.ecx]);
        let mut brand = Vec::new();
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            for leaf in 0x8000_0002..=0x8000_0004u32 {
                let r = __cpuid(leaf);
                brand.extend(bytes(&[r.eax, r.ebx, r.ecx, r.edx]));
            }
        }
        (vendor, brand)
    };
    let vendor = String::from_utf8_lossy(&vendor).into_owned();
    let brand = String::from_utf8_lossy(&brand).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_owned();
    (CpuMaker::of(&vendor), if brand.is_empty() { vendor } else { brand })
}

#[cfg(not(target_arch = "x86_64"))]
fn read_cpu() -> (CpuMaker, String) {
    (CpuMaker::Other, String::new())
}

/// What was found of the PC, in a line: the card the run draws on with its
/// maker and memory, the processor with its maker and cores, and the RAM
/// ("NVIDIA GeForce RTX 5070 Ti (NVIDIA, 16 GB) · AMD Ryzen 7 9800X3D 8-Core
/// Processor (AMD, 8 cores / 16 threads) · 32 GB RAM").
#[cfg(windows)]
pub fn found() -> String {
    let p = pc();
    let card = match &p.card {
        Some((vendor, name, memory)) => format!("{name} ({}, {} GB)", card_maker(*vendor), gigabytes(*memory)),
        None => "no hardware card found".to_owned(),
    };
    let cores = p.cores.map_or_else(String::new, |(cores, threads)| format!(", {cores} cores / {threads} threads"));
    let ram = p.ram.map_or_else(String::new, |ram| format!(" \u{b7} {} GB RAM", gigabytes(ram)));
    format!("{card} \u{b7} {} ({}{cores}){ram}", p.cpu_name, p.cpu.word())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule of this module: an AMD card, an Intel card and an unknown
    /// one are given nothing.
    #[test]
    fn only_an_nvidia_card_is_given_settings() {
        for vendor in [0x1002, 0x8086, 0x1414, 0, 0x5143] {
            assert!(settings(vendor).is_empty(), "{vendor:#06x}");
            assert!(wanted(vendor, |_| false).is_empty(), "{vendor:#06x}");
        }
        assert_eq!(settings(NVIDIA_VENDOR), NVIDIA);
        assert!(NVIDIA.contains(&("MUD_FAULT_NOTES_LATE", "0")));
        assert!(NVIDIA.contains(&("MUD_INDIRECT_WIDE_NVIDIA", "1")));
        assert!(NVIDIA.contains(&("MUD_DWORD_VIEWS", "1")));
        assert!(NVIDIA.contains(&("MUD_MESH_QUAD_OPS", "0")));
        // The title's graphics memory in place on NVIDIA whatever the Fast
        // choice: on copies the skinned characters tear.
        assert!(NVIDIA.contains(&("MUD_PORT_CONSTANTS", "1")));
        // That memory on its twin in the card's memory, with the constant
        // buffers on 256 bytes that the twin reads where the title wrote them
        // (whole without the Fast choice: runs twin-safe, twin-nofast).
        assert!(NVIDIA.contains(&("MUD_PORT_TWIN", "1")));
        assert!(NVIDIA.contains(&("MUD_TITLE_CBV_ALIGN", "256")));
        // 64 KiB as the least size of a buffer copy in the card's memory only
        // together with write-combined memory not read back: alone it tore
        // the picture (runs rel-repeat, rel-words); with it, round 2's runs
        // from r2-e2 on drew whole at twice the rate.
        assert!(NVIDIA.contains(&("MUD_NV_WC_NO_BACK", "1")));
        assert!(NVIDIA.contains(&("MUD_CARD_BUFFERS_MIN_KB", "64")));
        // Darner's lighting (round 2, run r2-g5-darnerlight).
        assert!(NVIDIA.contains(&("MUD_NV_LIGHTING", "darner")));
        // Not the mesh programs' own counts, which shatter the picture on
        // this card (run bis-meshcounts).
        assert!(NVIDIA.iter().all(|&(name, value)| !(name == "MUD_MESH_REAL_COUNTS" && value == "1")));
        // Nothing of the twin's diagnostics.
        assert!(NVIDIA.iter().all(|(name, _)| !name.starts_with("MUD_PORT_TWIN_")));
        // Our settings only, each once.
        for (at, (name, _)) in NVIDIA.iter().enumerate() {
            assert!(name.starts_with("MUD_"), "{name}");
            assert!(NVIDIA[..at].iter().all(|(other, _)| other != name), "{name} twice");
        }
    }

    #[test]
    fn a_setting_given_by_hand_stays() {
        assert_eq!(wanted(NVIDIA_VENDOR, |_| false), NVIDIA);
        assert!(wanted(NVIDIA_VENDOR, |_| true).is_empty());
        let late = wanted(NVIDIA_VENDOR, |name| name == "MUD_FAULT_NOTES_LATE");
        assert!(late.iter().all(|(name, _)| *name != "MUD_FAULT_NOTES_LATE"));
        assert_eq!(late.len(), NVIDIA.len() - 1);
    }

    #[test]
    fn nothing_is_chosen_when_turned_off_or_translating_as_for_amd() {
        let with = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())
        };
        assert!(!off(with(&[])));
        assert!(off(with(&[("MUD_CARD_SETTINGS", "0")])));
        assert!(off(with(&[("MUD_CARD_SETTINGS", " off ")])));
        assert!(!off(with(&[("MUD_CARD_SETTINGS", "1")])));
        assert!(off(with(&[("MUD_HOST_RDNA", "1")])));
        assert!(!off(with(&[("MUD_HOST_RDNA", "0")])));
        // A host wave given by hand is what a run's log says of the card
        // (`mudskipper translate --warm`): the card's settings stay.
        assert!(!off(with(&[("MUD_HOST_WAVE", "32")])));
    }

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
    fn makers_are_named_and_only_an_amd_processor_keeps_off_the_e_cores() {
        assert_eq!(CpuMaker::of("AuthenticAMD"), CpuMaker::Amd);
        assert_eq!(CpuMaker::of("GenuineIntel"), CpuMaker::Intel);
        assert_eq!(CpuMaker::of("HygonGenuine"), CpuMaker::Other);
        assert!(!CpuMaker::Amd.may_use_e_cores());
        assert!(CpuMaker::Intel.may_use_e_cores() && CpuMaker::Other.may_use_e_cores());
        // An AMD processor reads the switch only where this PC's is AMD's.
        assert!(!CpuMaker::Amd.may_use_e_cores() || this_cpu().0 == CpuMaker::Amd);
        assert_eq!((card_maker(0x10de), card_maker(0x1002), card_maker(0x8086), card_maker(0x1414)), ("NVIDIA", "AMD", "Intel", "other"));
        // This PC's processor answers, with a name.
        let (_, name) = this_cpu();
        assert!(!name.is_empty());
        assert_eq!((gigabytes(15_995 << 20), gigabytes(32 << 30), gigabytes(0)), (16, 32, 0));
    }

    #[test]
    fn an_amd_hybrid_uses_its_slow_cores_only_when_asked() {
        // Ryzen AI 9 HX 370: four Zen 5 cores (class 1) and eight Zen 5c (class 0), two threads each.
        let strix: Vec<u8> = [1u8; 8].into_iter().chain([0u8; 16]).collect();
        // Ryzen 5 7545U (Phoenix 2): two Zen 4, four Zen 4c.
        let phoenix2: Vec<u8> = [1u8; 4].into_iter().chain([0u8; 8]).collect();
        // A desktop Ryzen (9950X3D): one class.
        let desktop = [0u8; 32];
        // An i9-14900KF: two classes.
        let intel: Vec<u8> = [1u8; 16].into_iter().chain([0u8; 16]).collect();
        for hybrid in [&strix[..], &phoenix2[..]] {
            assert!(e_cores_allowed(CpuMaker::Amd, hybrid, Some("1")));
            assert!(e_cores_allowed(CpuMaker::Amd, hybrid, Some(" 1 ")));
            // Off by default, or set to anything else.
            for off in [None, Some("0"), Some(""), Some("yes"), Some("2")] {
                assert!(!e_cores_allowed(CpuMaker::Amd, hybrid, off), "{off:?}");
            }
        }
        // One class, or none known: nothing changes, switch or not.
        for switch in [None, Some("1")] {
            assert!(!e_cores_allowed(CpuMaker::Amd, &desktop, switch));
            assert!(!e_cores_allowed(CpuMaker::Amd, &[], switch));
            // Intel and others as before, whatever the switch and the classes.
            for maker in [CpuMaker::Intel, CpuMaker::Other] {
                assert!(e_cores_allowed(maker, &intel, switch));
                assert!(e_cores_allowed(maker, &desktop, switch));
            }
        }
    }

    /// The PC's readout holds together: the card is the run's, the cores
    /// are at most the threads, and the line names all of it.
    #[cfg(windows)]
    #[test]
    fn the_pc_is_read_once() {
        let p = pc();
        assert_eq!(p.card.as_ref().map(|(v, n, _)| (*v, n.clone())), run_card());
        if let Some((cores, threads)) = p.cores {
            assert!(cores >= 1 && cores <= threads, "{cores} / {threads}");
        }
        assert_eq!(p.cpu, this_cpu().0);
        let line = found();
        assert!(line.contains(&p.cpu_name) && line.contains(p.cpu.word()), "{line}");
    }

    /// On the PC the tests run on: the card found is a hardware one, and it
    /// is the one of the most memory unless an adapter is named.
    #[cfg(windows)]
    #[test]
    fn the_runs_card_is_found_without_a_device() {
        if std::env::var_os("MUD_D3D12_ADAPTER").is_some() || std::env::var_os("MUD_WARP").is_some() {
            return;
        }
        let Some((vendor, name)) = run_card() else {
            return; // no graphics card here
        };
        assert_ne!(vendor, 0x1414, "{name}");
        assert!(!name.is_empty());
    }
}
