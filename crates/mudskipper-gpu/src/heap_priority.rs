//! Residency priorities by tier on our heaps (`MUD_HEAP_PRIORITY`, added
//! 2026-12-13; on by default since 2026-12-13 (the user's stutter drive:
//! 'yea i tested and its really good'; the user: make them default); `0` or
//! `off` turns it off). Ported from the CMAC Engine's
//! nvidia/cmac/crates/cmac-gpu/src/residency.rs (`CMAC_RESIDENCY_PRIORITY`,
//! `CMAC_RESIDENCY_ALIAS_POOL`, `CMAC_RESIDENCY_PLACED_HEAPS`; there from
//! LarpCity, upstream issues #3789 and #4650 and PR #3288).
//!
//! Why: `crate::vram::keep_first` (`MUD_VRAM_PRIORITY`) raises only the
//! committed render targets, depth and textures shaders write, and the ray
//! tracing heaps. Every other heap of ours stood at the system's normal
//! priority, as cold texture blocks do: the alias pool's heaps (about 1 GB,
//! the hottest memory of a frame: every pass's targets), the title pages'
//! heaps, the blocks of buffers' card sides and windows, and the PC's
//! memory we stage through. When the system cuts our budget (it flipped
//! 23.7 <-> 21.2 GB many times a second in the drive of 2026-12-13 while
//! other programs used the card) it demotes by priority and then by use:
//! with all of equal priority, hot memory could go first. On an 8 GB card
//! cmac's source saw the alias pool's heap moved off the card for two new
//! heaps of high priority, the frame waiting 90-128 ms for the card from
//! then on; with the pool raised, 3-15 ms.
//!
//! The tiers, always within D3D12's guaranteed range (`MAXIMUM` is not
//! used; `ID3D12Device1::SetResidencyPriority`, on heaps or committed
//! resources only, never on placed resources):
//! - [`Tier::High`] (`D3D12_RESIDENCY_PRIORITY_HIGH`): the alias pool's
//!   heaps, the title pages' heaps, the blocks of buffers' card sides;
//! - [`Tier::Elevated`] (`0x9000_0000`, between normal and high): card
//!   memory shaders write or the CPU maps (the windows' blocks, mapped card
//!   buffers, the graphics heap's twin, the card buffers shaders write);
//! - normal (untouched): texture blocks and tiles of streamed textures;
//! - [`Tier::Low`] (`D3D12_RESIDENCY_PRIORITY_LOW`): the PC's memory we
//!   stage through (upload and read-back buffers, the staging blocks made
//!   of them, shared buffers and their heaps).
//!
//! The log says once, 30 s after the first heap tagged, how many of each
//! kind got which priority and their MB ([`tick`]); refusals are counted.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESIDENCY_PRIORITY, D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_LOW, ID3D12Device,
    ID3D12Device1, ID3D12Pageable,
};
use windows::core::Interface;

/// Between `D3D12_RESIDENCY_PRIORITY_NORMAL` (`0x7800_0000`) and `_HIGH`
/// (`0xA001_0000`), as cmac's `PRIORITY_ELEVATED`.
const ELEVATED: D3D12_RESIDENCY_PRIORITY = D3D12_RESIDENCY_PRIORITY(0x9000_0000_u32 as i32);

/// A residency tier above or below the system's normal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tier {
    High,
    Elevated,
    Low,
}

impl Tier {
    pub(crate) const fn raw(self) -> D3D12_RESIDENCY_PRIORITY {
        match self {
            Tier::High => D3D12_RESIDENCY_PRIORITY_HIGH,
            Tier::Elevated => ELEVATED,
            Tier::Low => D3D12_RESIDENCY_PRIORITY_LOW,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Tier::High => "high",
            Tier::Elevated => "elevated",
            Tier::Low => "low",
        }
    }
}

/// What a tagged heap or committed buffer is, for its tier and the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The alias pool's heaps of render targets and depth (`crate::poolheap`).
    AliasPool,
    /// The alias pool's tiles as the title maps them (`crate::poolheap::title_pages`).
    TitlePages,
    /// Blocks of buffers' card sides (`crate::pool`).
    CardSides,
    /// Blocks of windows: card memory the CPU maps (`crate::pool`).
    Windows,
    /// Committed card memory the CPU maps (mapped card buffers, GPU upload
    /// buffers) and the graphics heap's twin (`crate::port::twin`).
    CardMapped,
    /// Committed card buffers shaders write (`Host::uav_buffer`).
    CardWritten,
    /// The PC's memory we stage through: upload and read-back buffers,
    /// shared buffers and the heaps they are placed in.
    Staging,
}

const KINDS: [Kind; 7] =
    [Kind::AliasPool, Kind::TitlePages, Kind::CardSides, Kind::Windows, Kind::CardMapped, Kind::CardWritten, Kind::Staging];

impl Kind {
    /// The tier of a kind. Pure.
    pub(crate) const fn tier(self) -> Tier {
        match self {
            Kind::AliasPool | Kind::TitlePages | Kind::CardSides => Tier::High,
            Kind::Windows | Kind::CardMapped | Kind::CardWritten => Tier::Elevated,
            Kind::Staging => Tier::Low,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Kind::AliasPool => "the alias pool's heaps",
            Kind::TitlePages => "the title pages' heaps",
            Kind::CardSides => "blocks of card sides",
            Kind::Windows => "blocks of windows",
            Kind::CardMapped => "card memory the CPU maps",
            Kind::CardWritten => "card buffers shaders write",
            Kind::Staging => "the PC's memory we stage through",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// Whether the tiers are given (`MUD_HEAP_PRIORITY`; `MUD_AB` can name it).
/// On by default since 2026-12-13 (the user's stutter drive: 'yea i tested
/// and its really good'; the user: make them default); `0` or `off` turns it
/// off (on only for `1` before).
pub(crate) fn on() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit(NAME) {
        Some(bit) => Err(bit),
        None => Ok(on_of(std::env::var(NAME).ok().as_deref())),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// [`on`]'s switch.
const NAME: &str = "MUD_HEAP_PRIORITY";

/// [`on`] for the variable's text: on unless `0` or `off`. Pure.
fn on_of(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// By kind: objects tagged, their bytes; and refusals ([`set`]).
static TAGGED: [[AtomicU64; 2]; 7] = [const { [const { AtomicU64::new(0) }; 2] }; 7];
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// When the first was tagged (milliseconds since [`epoch`] + 1; 0: none).
static FIRST_MS: AtomicU64 = AtomicU64::new(0);

fn epoch() -> std::time::Instant {
    static AT: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *AT.get_or_init(std::time::Instant::now)
}

/// Gives `object` (an `ID3D12Heap`, or a committed resource; never a
/// placed one) of `bytes` the tier of `kind`, with the switch on.
pub(crate) fn set(device: &ID3D12Device, object: &impl Interface, kind: Kind, bytes: u64) {
    if !on() {
        return;
    }
    let (Ok(device), Ok(pageable)) = (device.cast::<ID3D12Device1>(), object.cast::<ID3D12Pageable>()) else {
        REFUSED.fetch_add(1, Relaxed);
        return;
    };
    let objects = [Some(pageable)];
    let priorities = [kind.tier().raw()];
    // SAFETY: one live object and one priority.
    if unsafe { device.SetResidencyPriority(1, objects.as_ptr(), priorities.as_ptr()) }.is_err() {
        REFUSED.fetch_add(1, Relaxed);
        return;
    }
    let [n, b] = &TAGGED[kind.index()];
    n.fetch_add(1, Relaxed);
    b.fetch_add(bytes, Relaxed);
    let _ = FIRST_MS.compare_exchange(0, epoch().elapsed().as_millis() as u64 + 1, Relaxed, Relaxed);
}

/// The log's line of what got which priority, from the counts by kind
/// (objects, bytes) and the refusals. Pure.
fn line_of(counts: &[[u64; 2]; 7], refused: u64) -> String {
    let parts: Vec<String> = KINDS
        .iter()
        .map(|k| {
            let [n, b] = counts[k.index()];
            format!("{} {}: {n} ({} MB)", k.tier().name(), k.name(), b >> 20)
        })
        .collect();
    format!(
        "heap residency priorities (MUD_HEAP_PRIORITY) so far: {}; texture blocks and tiles stay normal; {refused} refused",
        parts.join(", ")
    )
}

/// Once a second or so (`crate::pool::room`): the line, once, 30 s after
/// the first object was tagged.
pub(crate) fn tick() {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let first = FIRST_MS.load(Relaxed);
    if first == 0 || SAID.load(Relaxed) || epoch().elapsed().as_millis() as u64 + 1 < first + 30_000 {
        return;
    }
    if SAID.swap(true, Relaxed) {
        return;
    }
    let counts: [[u64; 2]; 7] = std::array::from_fn(|k| [TAGGED[k][0].load(Relaxed), TAGGED[k][1].load(Relaxed)]);
    tracing::info!("{}", line_of(&counts, REFUSED.load(Relaxed)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESIDENCY_PRIORITY_MAXIMUM, D3D12_RESIDENCY_PRIORITY_MINIMUM, D3D12_RESIDENCY_PRIORITY_NORMAL,
    };

    /// The tiers stay within D3D12's guaranteed range, in order (cmac's
    /// `priority_ordering_stays_within_d3d12_guaranteed_range`, 2026-12-13).
    #[test]
    fn the_tiers_are_ordered_within_the_guaranteed_range() {
        let v = |p: D3D12_RESIDENCY_PRIORITY| p.0 as u32;
        let (min, normal, max) =
            (v(D3D12_RESIDENCY_PRIORITY_MINIMUM), v(D3D12_RESIDENCY_PRIORITY_NORMAL), v(D3D12_RESIDENCY_PRIORITY_MAXIMUM));
        let (low, elevated, high) = (v(Tier::Low.raw()), v(Tier::Elevated.raw()), v(Tier::High.raw()));
        assert!(min < low && low < normal && normal < elevated && elevated < high && high < max);
    }

    #[test]
    fn the_hot_heaps_are_high_and_staging_low() {
        assert_eq!(Kind::AliasPool.tier(), Tier::High);
        assert_eq!(Kind::TitlePages.tier(), Tier::High);
        assert_eq!(Kind::CardSides.tier(), Tier::High);
        assert_eq!(Kind::Windows.tier(), Tier::Elevated);
        assert_eq!(Kind::CardMapped.tier(), Tier::Elevated);
        assert_eq!(Kind::CardWritten.tier(), Tier::Elevated);
        assert_eq!(Kind::Staging.tier(), Tier::Low);
        for (i, k) in KINDS.iter().enumerate() {
            assert_eq!(k.index(), i);
        }
    }

    /// On by default since 2026-12-13; `0` or `off` turns it off.
    #[test]
    fn on_by_default_unless_zero_or_off() {
        assert!(on_of(None), "unset: on");
        assert!(on_of(Some("1")) && on_of(Some("")));
        assert!(!on_of(Some("0")) && !on_of(Some("off")) && !on_of(Some(" 0 ")));
    }

    #[test]
    fn the_line_names_each_kind_with_its_tier() {
        let mut counts = [[0u64; 2]; 7];
        counts[Kind::AliasPool.index()] = [2, 1 << 30];
        counts[Kind::Staging.index()] = [40, 640 << 20];
        let line = line_of(&counts, 1);
        assert!(line.contains("high the alias pool's heaps: 2 (1024 MB)"), "{line}");
        assert!(line.contains("low the PC's memory we stage through: 40 (640 MB)"), "{line}");
        assert!(line.contains("elevated blocks of windows: 0 (0 MB)"), "{line}");
        assert!(line.ends_with("1 refused"), "{line}");
    }
}
