//! SPDX-License-Identifier: GPL-3.0-or-later
//! 2026-12-18: port of vodka v0.7.7 (6a4f304) apps/larp/src/rain.rs
//! and the matching larp-game/src/hooks.rs data, adapted to CMAC's existing
//! weather update site. Restores missing free-roam rain unless switched
//! off ([`DEFAULT_ON`]).
//! Upstream rain work (#2326, originally #1652, GPL-3.0-or-later) based
//! on Larp Universal Rain Fix (MIT, <https://github.com/KetcappDev/Larp-Universal-Rain-Fix>).
//! (2026-12-22, compared file by file: the code below also has vodka's two
//! later rain changes, 3f8b7d7 and 3bfdc0f, the rainy sky and the tags'
//! strength. It is vodka's `rain.rs` as of 2c10381 but for three lines of
//! vodka's log. Later on 2026-12-22 the default too: on, as vodka has it
//! since 6cbc42c, "Enable free-roam Rain Fix by default and preserve
//! launcher and F10 overrides"; a saved `rain_fix = off` still turns it
//! off. Its line for the fix switched off in dry wet weather is the watch's
//! `Dry::Off` here.)
//!
//! Only the two records being blended can affect this update. Re-read both
//! after every dynamic update, including the first one after a save load.
//! This avoids keeping a table of stale pointers or hooking save loading.
//! F1 publishes a choice. Only the weather thread touches title memory.
//!
//! 2026-12-22, the log's watch (`Watch`). About every three seconds, while
//! this fix or the stuck-weather fix is on, it writes: the weather the
//! title is in when that changes, by name, with whether it is a rain type;
//! once an in-game day how long a rain type was in the weather; and, a
//! reason at most once an in-game day, why no rain is driven while a rain
//! type is in the weather (`Dry`). It reads the records the fix reads,
//! through the same checks, and writes nothing to the title. With this fix
//! off it is the only thing here that reads the type table.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

// Only the four globals used by this fix. Reuse the verified update site,
// forced weather index and image hash from CMAC's existing weather code.
use super::{RETAIL_BUILD as IMAGE, WEATHER_UPDATE, WEATHER_UPDATE_PROLOGUE};
use std::sync::atomic::AtomicBool;

struct WeatherGlobals {
    on_mission_flag: usize,
    atmos_preset_mgr_ptr: usize,
    force_type_idx: usize,
    override_type_idx: usize,
}

/// Whether the fix is on where the settings file says nothing. On since
/// 2026-12-22, as vodka (6cbc42c) and LARP More Better have it: only a saved
/// `rain_fix = off` (F1's row, or the launcher's) turns it off.
pub(crate) const DEFAULT_ON: bool = true;

static ENABLED: AtomicBool = AtomicBool::new(DEFAULT_ON);

/// What the option's value asks for: on or off as chosen, and [`DEFAULT_ON`]
/// where nothing is chosen (`None`).
pub(crate) fn asks(value: Option<f64>) -> bool {
    value.map_or(DEFAULT_ON, |v| v >= 0.5)
}

/// Settings publish intent only. The weather callback owns all edits.
pub(crate) fn set(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether the option is on (the stuck-weather fix's install asks, for a
/// line in the log on a build this is not for).
pub(super) fn wanted() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub(crate) fn available() -> bool {
    SITE.get().is_some()
}

pub(crate) fn status() -> String {
    if ENABLED.load(Ordering::Relaxed) && !available() {
        cmac_core::i18n::text("setting.rain_fix.unavailable").to_owned()
    } else {
        String::new()
    }
}

const WEATHER_TYPE_COUNT: usize = 0x0AB4_5E80;
const WEATHER_TYPES_PTR: usize = 0x0AB4_5EB8;
const PREV_TYPE_IDX: usize = 0x0AB4_6190;
const NEXT_TYPE_IDX: usize = 0x0AB4_6194;
const INTERP: usize = 0x0AB4_6198;
/// Negative values let the game sample the weather at the camera.
const RAIN_FX_OVERRIDE: usize = 0x09E6_FFD0;

/// A weather type's record.
const TYPE_STRIDE: usize = 0x38;
/// The type's `ModAtmosphere` timecycle modifier hash (0 when it has none).
const TYPE_ATMOSPHERE: usize = 0x04;
const TYPE_PRESET: usize = 0x28;
const TYPE_KIND: usize = 0x30;
const PRESET_RAIN: usize = 0x18;
/// The cycle's types start here; below are the base types (by their own name).
const FIRST_CYCLE_TYPE: usize = 17;
const MAX_TYPES: u32 = 512;

const RAINY_BASE_TYPES: [usize; 5] = [7, 8, 10, 11, 12];

/// The base type that rains for a wet kind (its name hash), if it is one.
fn rainy_base(kind: u32) -> Option<usize> {
    Some(match kind {
        0x54A6_9840 => 8,  // rain -> rain
        0x7D71_0BF6 => 10, // heavyrain -> thunderstorm
        0xE726_79D5 => 12, // shower -> shower
        0x031E_5073 => 12, // showers -> shower
        0xE7CB_5783 => 10, // heavyshower -> thunderstorm
        0x995C_7F44 => 7,  // drizzle -> drizzle
        0x7C1C_4A13 => 10, // thunderstorm -> thunderstorm
        0x6515_D1FA => 11, // tropicalstorm -> hurricane
        0x320D_0951 => 11, // hurricane -> hurricane
        0xB677_829F => 8,  // thunder -> rain (the game's own thunder is dry)
        0x606D_FA69 => 10, // thunderlightning -> thunderstorm
        _ => return None,
    })
}

/// A `ModPrecipitation` modifier's family (`w_mod_precip_<strength>_<family>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Precip {
    None,
    Drizzle,
    Rain,
    HeavyRain,
}

/// `ModPrecipitation` tags by name hash (`joaat("w_mod_precip_<n>_<family>")`):
/// family and the rain strength the tag names.
const PRECIPITATION_TAGS: [(u32, Precip, f32); 16] = [
    (0x03AB_85B6, Precip::None, 0.0), // w_mod_precip_0
    (0xCCF4_59BC, Precip::Drizzle, 0.2),
    (0x342D_C4B6, Precip::Drizzle, 0.4),
    (0x2C20_7B4E, Precip::Drizzle, 0.6),
    (0xCE5F_F86F, Precip::Drizzle, 0.8),
    (0x2ADD_2736, Precip::Drizzle, 1.0),
    (0x2F81_3006, Precip::Rain, 0.2),
    (0xDAB7_C79C, Precip::Rain, 0.4),
    (0x7534_96AE, Precip::Rain, 0.6),
    (0x341E_67D4, Precip::Rain, 0.8),
    (0x2045_4440, Precip::Rain, 1.0),
    (0xF959_E7D1, Precip::HeavyRain, 0.2),
    (0xE45B_8E26, Precip::HeavyRain, 0.4),
    (0xF10E_1333, Precip::HeavyRain, 0.6),
    (0x2574_1297, Precip::HeavyRain, 0.8),
    (0x60CE_51BB, Precip::HeavyRain, 1.0),
];

/// The family and rain strength a `ModPrecipitation` tag names, if it is one.
fn precipitation(tag: u32) -> Option<(Precip, f32)> {
    PRECIPITATION_TAGS
        .iter()
        .find(|&&(hash, ..)| hash == tag)
        .map(|&(_, family, strength)| (family, strength))
}

/// The rainy base type for a wet kind, using the type's `ModPrecipitation` tag
/// for showers so the visible rain matches the rain-audio modifier: rain at
/// 60% or more -> RAIN, 40% rain -> DRIZZLE, heavy rain below 60% -> RAIN and
/// from 60% -> THUNDERSTORM (lightning only where the tag asks for real force).
fn rainy_base_for(kind: u32, tag: Option<u32>) -> Option<usize> {
    let base = rainy_base(kind)?;
    if base != 12 {
        return Some(base);
    }
    Some(match tag.and_then(precipitation) {
        Some((Precip::HeavyRain, s)) if s >= 0.6 => 10,
        Some((Precip::HeavyRain, _)) => 8,
        Some((Precip::Rain, s)) if s >= 0.6 => 8,
        Some((Precip::Rain, s)) if s >= 0.4 => 7,
        _ => base,
    })
}

fn sanitize_interp(interp: f32) -> f32 {
    if interp.is_finite() {
        interp.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn blend_rain(prev: f32, next_idx: i32, next: f32, interp: f32) -> f32 {
    if next_idx < 0 {
        prev
    } else {
        prev * (1.0 - interp) + next * interp
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MappedRegion {
    base: usize,
    end: usize,
    writable: bool,
}

impl MappedRegion {
    const EMPTY: Self = Self {
        base: 0,
        end: 0,
        writable: false,
    };
}

/// Small cache of committed Win32 virtual-memory regions verified via
/// `VirtualQuery`. Avoids calling `VirtualQuery` on every weather tick (which
/// contends on the process-wide Windows VAD lock with GPU page-watch/pager
/// `VirtualProtect`/`VirtualAlloc` calls and stalls the update thread).
/// Invalidated whenever the title's weather table or atmosphere manager root
/// pointer changes or becomes null.
struct MappedCache {
    entries: [MappedRegion; 16],
    len: usize,
    next: usize,
}

impl MappedCache {
    const fn new() -> Self {
        Self {
            entries: [MappedRegion::EMPTY; 16],
            len: 0,
            next: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
        self.next = 0;
    }

    fn record(&mut self, region: MappedRegion) {
        for slot in &mut self.entries[..self.len] {
            if slot.base == region.base && slot.end == region.end {
                slot.writable |= region.writable;
                return;
            }
        }
        if self.len < self.entries.len() {
            self.entries[self.len] = region;
            self.len += 1;
        } else {
            self.entries[self.next] = region;
            self.next = (self.next + 1) % self.entries.len();
        }
    }

    fn check(&mut self, addr: usize, len: usize, write: bool) -> bool {
        let Some(end) = addr.checked_add(len) else {
            return false;
        };
        if addr < 0x10000 || len == 0 {
            return false;
        }
        for entry in &self.entries[..self.len] {
            if entry.base <= addr && end <= entry.end && (!write || entry.writable) {
                return true;
            }
        }
        let Some(region) = query_mapped_region(addr, len, write) else {
            return false;
        };
        self.record(region);
        true
    }
}

impl Default for MappedCache {
    fn default() -> Self {
        Self::new()
    }
}

// Count even probes that bypass the cache, without counting parallel tests.
#[cfg(test)]
thread_local! {
    static REGION_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Check dynamic title pointers before forming references. The weather thread
// owns the lifetime of the active table and its records throughout this hook.
fn query_mapped_region(addr: usize, len: usize, write: bool) -> Option<MappedRegion> {
    #[repr(C)]
    struct MemoryBasicInformation {
        base_address: usize,
        allocation_base: usize,
        allocation_protect: u32,
        partition_id: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        kind: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualQuery(
            address: *const core::ffi::c_void,
            buffer: *mut MemoryBasicInformation,
            length: usize,
        ) -> usize;
    }
    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_GUARD: u32 = 0x100;
    const READ: u32 = 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80;
    const WRITE: u32 = 0x04 | 0x08 | 0x40 | 0x80;
    let end = addr.checked_add(len)?;
    if addr < 0x10000 || len == 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<MemoryBasicInformation>::uninit();
    let size = size_of::<MemoryBasicInformation>();
    #[cfg(test)]
    REGION_PROBES.set(REGION_PROBES.get() + 1);
    // SAFETY: VirtualQuery only probes the address. The output has the Win64 layout.
    if unsafe { VirtualQuery(addr as *const _, info.as_mut_ptr(), size) } != size {
        return None;
    }
    // SAFETY: the complete structure was returned.
    let info = unsafe { info.assume_init() };
    let limit = info.base_address.checked_add(info.region_size)?;
    let writable = info.protect & WRITE != 0;
    let readable = info.protect & READ != 0;
    (info.state == MEM_COMMIT
        && info.protect & PAGE_GUARD == 0
        && if write { writable } else { readable }
        && info.base_address <= addr
        && end <= limit)
        .then_some(MappedRegion {
            base: info.base_address,
            end: limit,
            writable,
        })
}

fn mapped(addr: usize, len: usize, write: bool) -> bool {
    query_mapped_region(addr, len, write).is_some()
}

/// Read an aligned word from a live, checked title range.
///
/// # Safety
/// `addr` must be 4-byte aligned and readable for the duration of the call.
unsafe fn word(addr: usize) -> u32 {
    unsafe { (addr as *const u32).read_volatile() }
}

/// # Safety
/// `addr` must be pointer-aligned and readable for the duration of the call.
unsafe fn pointer(addr: usize) -> usize {
    unsafe { (addr as *const usize).read_volatile() }
}

/// # Safety
/// `addr` must be readable for the duration of the call.
unsafe fn byte(addr: usize) -> u8 {
    unsafe { (addr as *const u8).read_volatile() }
}

fn preset_rain_with(preset: usize, cache: &mut MappedCache) -> Option<f32> {
    if preset == 0 {
        return Some(0.0);
    }
    if !preset.is_multiple_of(4) || !cache.check(preset, PRESET_RAIN + 4, false) {
        return None;
    }
    // SAFETY: the weather update holds this preset live, checked through the rain field.
    let value = f32::from_bits(unsafe { word(preset + PRESET_RAIN) });
    value.is_finite().then(|| value.max(0.0))
}

#[cfg(test)]
fn preset_rain(preset: usize) -> Option<f32> {
    let mut cache = MappedCache::new();
    preset_rain_with(preset, &mut cache)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Types {
    table: usize,
    count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Patch {
    index: usize,
    kind: u32,
    original: usize,
    replacement: usize,
    /// The type's own `ModAtmosphere` modifier hash before we patched it.
    original_atmosphere: u32,
    /// The rainy base type's `ModAtmosphere` hash (0: no override).
    replacement_atmosphere: u32,
    /// The type's `ModPrecipitation` modifier hash, if it names one.
    precipitation: u32,
}

impl Types {
    fn checked_with(table: usize, count: u32, cache: &mut MappedCache) -> Option<Self> {
        let count = count as usize;
        if count <= FIRST_CYCLE_TYPE || count > MAX_TYPES as usize {
            return None;
        }
        (table.is_multiple_of(align_of::<AtomicUsize>())
            && cache.check(table, count * TYPE_STRIDE, true))
        .then_some(Self { table, count })
    }

    #[cfg(test)]
    fn checked(table: usize, count: u32) -> Option<Self> {
        let mut cache = MappedCache::new();
        Self::checked_with(table, count, &mut cache)
    }

    fn record(&self, index: usize) -> Option<usize> {
        (index < self.count).then(|| self.table + index * TYPE_STRIDE)
    }

    fn kind(&self, index: usize, cache: &mut MappedCache) -> Option<u32> {
        let record = self.record(index)?;
        // SAFETY: checked, aligned record within the current table.
        let named = unsafe { pointer(record + TYPE_KIND) };
        if named == 0 {
            return Some(if index < FIRST_CYCLE_TYPE {
                unsafe { word(record) }
            } else {
                0
            });
        }
        if !named.is_multiple_of(4) || !cache.check(named, 4, false) {
            return None;
        }
        // SAFETY: the kind's name hash is live and readable.
        Some(unsafe { word(named) })
    }

    fn slot(&self, index: usize) -> Option<&AtomicUsize> {
        let record = self.record(index)?;
        // SAFETY: checked for read/write, aligned, and never retained beyond this tick.
        Some(unsafe { AtomicUsize::from_ptr((record + TYPE_PRESET) as *mut usize) })
    }

    fn preset(&self, index: usize) -> Option<usize> {
        Some(self.slot(index)?.load(Ordering::Relaxed))
    }

    fn atmosphere_slot(&self, index: usize) -> Option<&AtomicU32> {
        let record = self.record(index)?;
        // SAFETY: checked, aligned record field within the current table.
        Some(unsafe { AtomicU32::from_ptr((record + TYPE_ATMOSPHERE) as *mut u32) })
    }

    fn atmosphere(&self, index: usize) -> Option<u32> {
        Some(self.atmosphere_slot(index)?.load(Ordering::Relaxed))
    }

    fn precipitation_tag(&self, index: usize) -> Option<u32> {
        let record = self.record(index)?;
        // The eight Mod* axes sit in the type record after its name hash; the
        // first is `ModAtmosphere`, which this hook may rewrite, so skip it.
        (1..8)
            // SAFETY: checked, aligned record fields within the current table.
            .map(|i| unsafe { word(record + TYPE_ATMOSPHERE + i * 4) })
            .find(|&v| precipitation(v).is_some())
    }

    // Compute both changes before writing either. If the weather table is
    // partially constructed, retry on the next tick without a partial patch.
    fn sample(
        &self,
        index: usize,
        old: &[Option<Patch>; 2],
        cache: &mut MappedCache,
    ) -> Option<(f32, Option<Patch>)> {
        let current = self.preset(index)?;
        let kind = self.kind(index, cache)?;
        let rain = preset_rain_with(current, cache)?;
        let tag = self.precipitation_tag(index);
        let Some(base) = rainy_base_for(kind, tag) else {
            return Some((rain, None));
        };
        // The game can restore just the preset mid-blend. Keep the original
        // atmosphere while our rainy one is still in the record.
        let ours = old.iter().flatten().find(|p| {
            p.index == index
                && p.kind == kind
                && (p.replacement == current
                    || (p.original == current
                        && self.atmosphere(index) == Some(p.replacement_atmosphere)))
        });
        let original = ours.map_or(current, |p| p.original);
        let original_rain = if original == current {
            rain
        } else {
            preset_rain_with(original, cache)?
        };
        // When the type's own data rains, keep it (the patch then only syncs
        // the atmosphere); otherwise borrow the rainy base type's data.
        let (replacement, amount) = if original_rain > 0.0 {
            (original, original_rain)
        } else {
            let replacement = self.preset(base)?;
            let amount = if replacement == current {
                rain
            } else {
                preset_rain_with(replacement, cache)?
            };
            (replacement, amount)
        };
        // The tag's strength is a floor: it never weakens the data's own rain.
        let amount = tag
            .and_then(precipitation)
            .map_or(amount, |(_, strength)| amount.max(strength));
        if amount <= 0.0 {
            return None;
        }
        // A wet type's own `ModAtmosphere` (clear, high pressure) would keep a
        // sunny sky over the rain, whether or not its data is swapped.
        let original_atmosphere = match ours {
            Some(p) => p.original_atmosphere,
            None => self.atmosphere(index)?,
        };
        let replacement_atmosphere = self.atmosphere(base)?;
        if replacement == original && replacement_atmosphere == original_atmosphere {
            return Some((amount, None));
        }
        Some((
            amount,
            Some(Patch {
                index,
                kind,
                original,
                replacement,
                original_atmosphere,
                replacement_atmosphere,
                precipitation: tag.unwrap_or(0),
            }),
        ))
    }

    /// Type `index` for the log: its name's hash, its kind, whether that is
    /// a rain kind, and whether the data it has now rains. `None` where
    /// `index` is no type of the table.
    fn seen(&self, index: i32, cache: &mut MappedCache) -> Option<Seen> {
        let index = usize::try_from(index).ok()?;
        let record = self.record(index)?;
        // SAFETY: checked, aligned record within the current table.
        let name = unsafe { word(record) };
        let kind = self.kind(index, cache);
        let wet = kind.is_some_and(|k| rainy_base_for(k, self.precipitation_tag(index)).is_some());
        let rains = self
            .preset(index)
            .and_then(|preset| preset_rain_with(preset, cache))
            .map(|rain| rain > 0.0);
        Some(Seen {
            index,
            name,
            kind,
            wet,
            rains,
        })
    }

    /// Why no rain is driven for `blend`, for the log: `None` where no rain
    /// type is in it with any weight, so there is nothing to drive. Reads
    /// what [`Types::plan`] reads and writes nothing; `fx_now` is the
    /// title's rain override as it stands.
    fn why_dry(
        &self,
        blend: Blend,
        old: &[Option<Patch>; 2],
        fx_now: u32,
        cache: &mut MappedCache,
    ) -> Option<Dry> {
        let interp = sanitize_interp(blend.interp);
        let two = blend.next != -1 && blend.next != blend.prev;
        let ends = [
            (blend.prev, if two { 1.0 - interp } else { 1.0 }),
            (if two { blend.next } else { -1 }, interp),
        ];
        let mut wet = false;
        for (index, weight) in ends {
            let Some(seen) = self.seen(index, cache) else {
                continue;
            };
            if seen.kind.is_none() {
                return Some(Dry::Record);
            }
            wet |= seen.wet && weight > 0.0;
        }
        if !wet {
            return None;
        }
        if self.plan(blend, old, cache).is_some() {
            // There is rain to drive: the override was not ours to take, or
            // a write of this update was lost to the title.
            let now = f32::from_bits(fx_now);
            return Some(if now.is_finite() && now < 0.0 {
                Dry::Lost
            } else {
                Dry::OverrideTaken
            });
        }
        for base in RAINY_BASE_TYPES {
            match self
                .preset(base)
                .and_then(|preset| preset_rain_with(preset, cache))
            {
                Some(rain) if rain <= 0.0 => return Some(Dry::BaseDry),
                Some(_) => {}
                None => return Some(Dry::Record),
            }
        }
        Some(Dry::Record)
    }

    fn plan(
        &self,
        blend: Blend,
        old: &[Option<Patch>; 2],
        cache: &mut MappedCache,
    ) -> Option<Plan> {
        let (prev, a) = self.sample(usize::try_from(blend.prev).ok()?, old, cache)?;
        let (next, b) = if blend.next == -1 || blend.next == blend.prev {
            (prev, None)
        } else {
            self.sample(usize::try_from(blend.next).ok()?, old, cache)?
        };
        let amount = blend_rain(prev, blend.next, next, sanitize_interp(blend.interp));
        if amount <= 0.0 {
            return None;
        }
        let patches = [a, b];
        if patches != *old && patches.iter().any(Option::is_some) {
            for base in RAINY_BASE_TYPES {
                if preset_rain_with(self.preset(base)?, cache)? <= 0.0 {
                    return None;
                }
            }
        }
        Some(Plan {
            patches,
            intensity: amount.min(1.0),
        })
    }

    fn restore(&self, patch: Patch, cache: &mut MappedCache) {
        // A load can rebuild a table in place. Never replace a different kind,
        // a new game-owned preset or a pointer whose old allocation is gone.
        if self.kind(patch.index, cache) != Some(patch.kind) {
            return;
        }
        let Some(slot) = self.slot(patch.index) else {
            return;
        };
        let preset = slot.load(Ordering::Relaxed);
        if patch.original != patch.replacement
            && preset == patch.replacement
            && preset_rain_with(patch.original, cache).is_some()
        {
            let _ = slot.compare_exchange(
                patch.replacement,
                patch.original,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
        // The atmosphere goes back on its own, also when the game already put
        // the preset back, but not into a record that now holds another preset.
        if patch.original_atmosphere != patch.replacement_atmosphere
            && (preset == patch.replacement || preset == patch.original)
            && let Some(atmosphere) = self.atmosphere_slot(patch.index)
        {
            let _ = atmosphere.compare_exchange(
                patch.replacement_atmosphere,
                patch.original_atmosphere,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Blend {
    prev: i32,
    next: i32,
    interp: f32,
}

/// A weather type as the log's watch sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    index: usize,
    /// The hash of the type's name.
    name: u32,
    /// The hash of its kind's name, 0 with none; `None` where unreadable.
    kind: Option<u32>,
    /// A rain kind: one the fix would drive rain for.
    wet: bool,
    /// Whether the data the type has now rains; `None` where unreadable.
    rains: Option<bool>,
}

impl Seen {
    fn text(&self) -> String {
        let kind = match self.kind {
            Some(0) => "none".to_owned(),
            Some(kind) => super::names::text(kind),
            None => "unreadable".to_owned(),
        };
        let rains = match self.rains {
            Some(true) => "its data rains",
            Some(false) => "its data has no rain",
            None => "its data is unreadable",
        };
        format!(
            "#{} {} (kind {kind}, {}, {rains})",
            self.index,
            super::names::text(self.name),
            if self.wet { "a rain type" } else { "not a rain type" }
        )
    }
}

/// Who else owns the weather, so that the fix stands back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    /// The title's mission flag is set.
    Mission,
    /// The atmosphere preset manager has presets on (a cutscene).
    Presets,
    /// The manager's pointer could not be read: taken for a cutscene.
    PresetsUnreadable,
}

/// Why no rain is driven though a rain type is in the weather, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dry {
    Mission,
    Presets,
    PresetsUnreadable,
    Table,
    Record,
    BaseDry,
    OverrideTaken,
    Lost,
    Off,
}

const DRYS: usize = 9;

impl Dry {
    fn text(self) -> &'static str {
        match self {
            Dry::Mission => {
                "the title's mission flag is set (a mission or an activity owns the weather), so the fix stands back"
            }
            Dry::Presets => {
                "an atmosphere preset is on (a cutscene or a scripted scene owns the sky), so the fix stands back"
            }
            Dry::PresetsUnreadable => {
                "the atmosphere preset manager could not be read; that is taken for a cutscene and the fix stands back"
            }
            Dry::Table => "the weather type table is not loaded or could not be read, so nothing is looked at",
            Dry::Record => {
                "a type's record, its data or a base rain type's data could not be read, or has no rain amount at all"
            }
            Dry::BaseDry => {
                "a base rain type (drizzle, rain, thunderstorm, hurricane, shower) has no rain in its own data just now, so there is nothing to borrow"
            }
            Dry::OverrideTaken => {
                "the title's rain override is already set, by the title or a mod, and is left alone"
            }
            Dry::Lost => {
                "the title rewrote a record or the override as the fix wrote it, or the table changed size; tried again at the next update"
            }
            Dry::Off => {
                "the rain fix is off (rain_fix) and this rain type's own data has no rain, so the title shows none"
            }
        }
    }
}

/// What the log's watch remembers. Nothing here is read to decide what the
/// fix does.
struct Watch {
    /// The next look (one every [`super::POLL`]).
    next: Option<Instant>,
    /// The blend's two types last seen, and the changes not yet in a line.
    seen: Option<(i32, i32)>,
    unsaid: u32,
    /// The weather last written to the log, and when.
    said: Option<(i32, i32)>,
    said_text: String,
    said_at: Option<Instant>,
    /// The tally: the in-game day it is for, when it began, and the looks
    /// in it: all, with a rain type in the weather, with rain driven by the
    /// fix, and with a mission or cutscene owning the weather.
    day: Option<super::Day>,
    since: Option<Instant>,
    looks: u32,
    wet: u32,
    driven: u32,
    owned: u32,
    limits: [super::Limit; DRYS],
}

impl Watch {
    const fn new() -> Self {
        Self {
            next: None,
            seen: None,
            unsaid: 0,
            said: None,
            said_text: String::new(),
            said_at: None,
            day: None,
            since: None,
            looks: 0,
            wet: 0,
            driven: 0,
            owned: 0,
            limits: [super::Limit::new(); DRYS],
        }
    }

    /// Whether a look is due at `now`; if so the next one is set.
    fn due(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|next| now < next) {
            return false;
        }
        self.next = Some(now + super::POLL);
        true
    }

    /// The tally's line when the in-game `day` is another than the tally's
    /// (with no date: after the real stretch that stands for a day), then
    /// this look counted into the tally.
    fn tally(&mut self, now: Instant, day: Option<super::Day>, date: &str, wet: bool, driven: bool, owned: bool) {
        let over = match (day, self.day) {
            (Some(day), Some(last)) => day != last,
            (Some(_), None) => false,
            (None, _) => self
                .since
                .is_some_and(|since| now.saturating_duration_since(since) >= super::NOTE_REAL_DAY),
        };
        if over && self.looks > 0 {
            let minutes = self
                .since
                .map_or(0, |since| now.saturating_duration_since(since).as_secs() / 60);
            tracing::info!(
                date,
                looks = self.looks,
                rain_type_looks = self.wet,
                rain_driven_looks = self.driven,
                mission_or_cutscene_looks = self.owned,
                real_minutes = minutes,
                "weather watch: an in-game day ended (one look every 3 seconds; rain_type_looks is how many had a rain type in the weather)"
            );
            (self.looks, self.wet, self.driven, self.owned) = (0, 0, 0, 0);
            self.since = None;
        }
        if self.since.is_none() {
            self.since = Some(now);
        }
        if day.is_some() {
            self.day = day;
        }
        self.looks += 1;
        self.wet += u32::from(wet);
        self.driven += u32::from(driven);
        self.owned += u32::from(owned);
    }
}

impl Default for Watch {
    fn default() -> Self {
        Self::new()
    }
}

struct Plan {
    patches: [Option<Patch>; 2],
    intensity: f32,
}

#[derive(Default)]
struct State {
    table: Option<Types>,
    patches: [Option<Patch>; 2],
    // Original and last written bits, so even a nonstandard override round-trips exactly.
    fx: Option<(u32, u32)>,
    // Last logged engagement state: Some((prev, next, patched_count)) when active, None when idle.
    logged_active: Option<(i32, i32, u8)>,
    // Root pointers (`WEATHER_TYPES_PTR`, `atmos_preset_mgr_ptr`) for `mapped_cache` invalidation.
    last_roots: (usize, usize),
    mapped_cache: MappedCache,
    // 2026-12-22: the log's watch.
    watch: Watch,
}

impl State {
    fn release_fx(&mut self, fx: &AtomicU32) {
        if let Some((original, mine)) = self.fx.take() {
            let _ = fx.compare_exchange(mine, original, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    fn update(&mut self, types: Option<Types>, blend: Option<Blend>, fx: &AtomicU32) {
        let Some(types) = types else {
            // A transient invalid table or count drops our FX override but keeps
            // remembered preset patches so disabling later can still restore them
            // if the same table returns.
            self.release_fx(fx);
            return;
        };
        if self.table.is_some_and(|old| old.table != types.table) {
            self.release_fx(fx);
            self.patches = [None; 2];
        }
        self.table = Some(types);
        let plan = blend.and_then(|b| types.plan(b, &self.patches, &mut self.mapped_cache));
        let wanted = plan.as_ref().map_or([None; 2], |p| p.patches);
        let mut kept_unresolved = [None; 2];
        let mut unresolved_n = 0usize;
        for &patch in self.patches.iter().flatten() {
            if !wanted.contains(&Some(patch)) {
                if patch.index < types.count {
                    types.restore(patch, &mut self.mapped_cache);
                } else if unresolved_n < kept_unresolved.len() {
                    kept_unresolved[unresolved_n] = Some(patch);
                    unresolved_n += 1;
                }
            }
        }
        if unresolved_n != 0 {
            // A transiently shrunk count hid an owned patch at the same table
            // address. Restore any remaining owned patches that are still in
            // bounds, release FX, and keep only the unresolved patches until
            // the table count recovers so disabling/missions can still restore
            // every slot we touched.
            for &patch in self.patches.iter().flatten() {
                if wanted.contains(&Some(patch)) && patch.index < types.count {
                    types.restore(patch, &mut self.mapped_cache);
                }
            }
            self.patches = kept_unresolved;
            self.release_fx(fx);
            return;
        }
        for (i, change) in wanted.iter().enumerate() {
            let Some(patch) = *change else { continue };
            let Some(slot) = types.slot(patch.index) else {
                continue;
            };
            let owned_before = self.patches.contains(&Some(patch));
            let preset_mine = slot.load(Ordering::Relaxed) == patch.replacement;
            let atmosphere_slot = (patch.original_atmosphere != patch.replacement_atmosphere)
                .then(|| types.atmosphere_slot(patch.index))
                .flatten();
            let atmosphere_mine = atmosphere_slot
                .is_none_or(|a| a.load(Ordering::Relaxed) == patch.replacement_atmosphere);
            if owned_before && preset_mine && atmosphere_mine {
                continue;
            }
            let mut wrote_preset = false;
            if !preset_mine {
                if slot
                    .compare_exchange(
                        patch.original,
                        patch.replacement,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    )
                    .is_err()
                {
                    // Roll back only slots we acquired or already owned. A game
                    // write that won this comparison must be left alone.
                    for &p in wanted[..i].iter().chain(&self.patches).flatten() {
                        types.restore(p, &mut self.mapped_cache);
                    }
                    self.patches = [None; 2];
                    self.release_fx(fx);
                    return;
                }
                wrote_preset = true;
            }
            if let Some(atmosphere) = atmosphere_slot
                && atmosphere.load(Ordering::Relaxed) != patch.replacement_atmosphere
                && atmosphere
                    .compare_exchange(
                        patch.original_atmosphere,
                        patch.replacement_atmosphere,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    )
                    .is_err()
            {
                if wrote_preset {
                    let _ = slot.compare_exchange(
                        patch.replacement,
                        patch.original,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    );
                }
                for &p in wanted[..i].iter().chain(&self.patches).flatten() {
                    types.restore(p, &mut self.mapped_cache);
                }
                self.patches = [None; 2];
                self.release_fx(fx);
                return;
            }
        }
        self.patches = wanted;
        let Some(plan) = plan else {
            self.release_fx(fx);
            return;
        };
        let now = fx.load(Ordering::Relaxed);
        let owned = self.fx.filter(|&(_, mine)| mine == now);
        if owned.is_none() {
            self.fx = None;
            let current = f32::from_bits(now);
            // Acquire only from the game's finite negative inactive sentinel (e.g. -1.0).
            if !(current.is_finite() && current < 0.0) {
                return;
            }
        }
        let original = owned.map_or(now, |(saved, _)| saved);
        let mine = plan.intensity.to_bits();
        if self.fx == Some((original, mine)) && now == mine {
            return;
        }
        if fx
            .compare_exchange(now, mine, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            self.fx = Some((original, mine));
        }
    }
}

struct Site {
    base: usize,
    globals: WeatherGlobals,
}

static SITE: OnceLock<Site> = OnceLock::new();
static STATE: Mutex<State> = Mutex::new(State {
    table: None,
    patches: [None; 2],
    fx: None,
    logged_active: None,
    last_roots: (0, 0),
    mapped_cache: MappedCache::new(),
    watch: Watch::new(),
});
static ORIG_UPDATE_DYNAMIC: AtomicUsize = AtomicUsize::new(0);

fn supported(hash: &str) -> Option<WeatherGlobals> {
    hash.eq_ignore_ascii_case(IMAGE).then_some(WeatherGlobals {
        on_mission_flag: 0x9E4_0E38,
        atmos_preset_mgr_ptr: 0x856_E340,
        force_type_idx: super::FORCED_TYPE,
        override_type_idx: 0xAB4_6418,
    })
}

fn valid_image(base: usize, size: usize, g: &WeatherGlobals) -> bool {
    let fields = [
        (WEATHER_TYPES_PTR, 8),
        (WEATHER_TYPE_COUNT, 4),
        (PREV_TYPE_IDX, 4),
        (NEXT_TYPE_IDX, 4),
        (INTERP, 4),
        (RAIN_FX_OVERRIDE, 4),
        (g.on_mission_flag, 1),
        (g.atmos_preset_mgr_ptr, 8),
        (g.force_type_idx, 4),
        (g.override_type_idx, 4),
    ];
    base >= 0x10000
        && base.checked_add(size).is_some()
        && WEATHER_UPDATE.checked_add(WEATHER_UPDATE_PROLOGUE.len()).is_some_and(|end| end <= size)
        && mapped(base + WEATHER_UPDATE, WEATHER_UPDATE_PROLOGUE.len(), false)
        && fields.into_iter().all(|(rva, len)| {
            rva.checked_add(len).is_some_and(|end| end <= size)
                && (base + rva).is_multiple_of(len)
                && mapped(base + rva, len, rva == RAIN_FX_OVERRIDE)
        })
}

impl Site {
    /// True only when a story mission or cutscene atmosphere manager owns weather.
    /// Free-roam weather locks (`force_type_idx`, `override_type_idx`, `over_type_idx`,
    /// `freeze_weather`) are intentionally allowed so player/trainer weather selection
    /// still receives working rain presets and falling drops.
    ///
    /// 2026-12-22: which of the two it is comes back, for the log (it was
    /// `mission_or_cutscene_with`, a `bool`; the reads and their order are
    /// the same, and `Some` is what `true` was).
    fn owner_with(&self, cache: &mut MappedCache) -> Option<Owner> {
        let g = &self.globals;
        // SAFETY: valid_image checked each fixed global before installation.
        unsafe {
            if byte(self.base + g.on_mission_flag) != 0 {
                return Some(Owner::Mission);
            }
            let mgr = pointer(self.base + g.atmos_preset_mgr_ptr);
            if mgr == 0 {
                return None;
            }
            if !mgr.is_multiple_of(4) || !cache.check(mgr, 8, false) {
                return Some(Owner::PresetsUnreadable);
            }
            (word(mgr + 4) != 0).then_some(Owner::Presets)
        }
    }

    #[cfg(test)]
    fn mission_or_cutscene(&self) -> bool {
        let mut cache = MappedCache::new();
        self.owner_with(&mut cache).is_some()
    }

    /// Resolve the active weather blend, honoring forced/overridden weather indices
    /// before falling back to the dynamic cycle's prev/next/interp fields.
    fn active_blend(&self) -> Blend {
        self.active_blend_from().0
    }

    /// [`Site::active_blend`], and for the log where the blend comes from.
    fn active_blend_from(&self) -> (Blend, &'static str) {
        let g = &self.globals;
        // SAFETY: valid_image checked each fixed global before installation.
        unsafe {
            let override_idx = word(self.base + g.override_type_idx) as i32;
            if override_idx >= 0 {
                return (
                    Blend {
                        prev: override_idx,
                        next: -1,
                        interp: 0.0,
                    },
                    "an override",
                );
            }
            let force_idx = word(self.base + g.force_type_idx) as i32;
            if force_idx >= 0 {
                return (
                    Blend {
                        prev: force_idx,
                        next: -1,
                        interp: 0.0,
                    },
                    "a forced type",
                );
            }
            (
                Blend {
                    prev: word(self.base + PREV_TYPE_IDX) as i32,
                    next: word(self.base + NEXT_TYPE_IDX) as i32,
                    interp: f32::from_bits(word(self.base + INTERP)),
                },
                "the title's schedule",
            )
        }
    }
}

/// One look of the log's watch (`Watch`): the weather the title is in, the
/// tally of the in-game day, and why no rain is driven where a rain type is
/// in the weather. Reads only; the reason found is returned for the tests.
///
/// # Safety
/// As [`tick`], after this update's own work, with `types` and `owner` as
/// this update read them.
unsafe fn watch(
    site: &Site,
    state: &mut State,
    types: Option<Types>,
    owner: Option<Owner>,
    enabled: bool,
    now: Instant,
) -> Option<Dry> {
    let today = super::today();
    let (day, date) = today
        .as_ref()
        .map_or((None, ""), |(day, date)| (Some(*day), date.as_str()));
    let (blend, from) = site.active_blend_from();
    let driven = state.fx.is_some();
    let Some(types) = types else {
        state.watch.tally(now, day, date, false, driven, owner.is_some());
        if !enabled {
            return None;
        }
        if let Some(quiet) = state.watch.limits[Dry::Table as usize].pass(now, day) {
            // SAFETY: a checked global of the image.
            let count = unsafe { word(site.base + WEATHER_TYPE_COUNT) };
            tracing::info!(
                date,
                looks_since_last_line = quiet,
                types = count,
                "rain fix: no rain driven: {}",
                Dry::Table.text()
            );
        }
        return Some(Dry::Table);
    };
    let cache = &mut state.mapped_cache;
    let interp = sanitize_interp(blend.interp);
    let two = blend.next != -1 && blend.next != blend.prev;
    let prev = types.seen(blend.prev, cache);
    let next = if two { types.seen(blend.next, cache) } else { None };
    let wet = prev.is_some_and(|s| s.wet && (!two || interp < 1.0)) || next.is_some_and(|s| s.wet && interp > 0.0);
    let text = |seen: Option<Seen>, index: i32| seen.map_or_else(|| format!("#{index} (no type of the table)"), |s| s.text());
    let weather = if two {
        format!(
            "{} going to {} ({:.0}% there)",
            text(prev, blend.prev),
            text(next, blend.next),
            interp * 100.0
        )
    } else {
        text(prev, blend.prev)
    };

    // The weather the title is in, when its two types change.
    let pair = (blend.prev, if two { blend.next } else { -1 });
    if state.watch.seen != Some(pair) {
        state.watch.unsaid += u32::from(state.watch.seen.is_some());
        state.watch.seen = Some(pair);
    }
    if state.watch.said != Some(pair)
        && state
            .watch
            .said_at
            .is_none_or(|at| now.saturating_duration_since(at) >= super::TYPE_LINE_APART)
    {
        tracing::info!(
            date,
            weather = %weather,
            rain_type = wet,
            from,
            was = %state.watch.said_text,
            changes_since_last_line = state.watch.unsaid,
            mission_or_cutscene = owner.is_some(),
            "weather watch: the title's weather changed"
        );
        state.watch.said = Some(pair);
        state.watch.said_text = weather.clone();
        state.watch.said_at = Some(now);
        state.watch.unsaid = 0;
    }
    state.watch.tally(now, day, date, wet, driven, owner.is_some());

    // Why no rain is driven, where a rain type is in the weather.
    if driven {
        return None;
    }
    let why = if !enabled {
        // The fix is off: only said where the title's own data has no rain.
        let dry = |seen: Option<Seen>| seen.is_some_and(|s| s.wet && s.rains == Some(false));
        (wet && (dry(prev) || dry(next))).then_some(Dry::Off)
    } else if let Some(owner) = owner {
        wet.then_some(match owner {
            Owner::Mission => Dry::Mission,
            Owner::Presets => Dry::Presets,
            Owner::PresetsUnreadable => Dry::PresetsUnreadable,
        })
    } else {
        // SAFETY: a checked, writable global of the image.
        let fx_now = unsafe { word(site.base + RAIN_FX_OVERRIDE) };
        types.why_dry(blend, &state.patches, fx_now, &mut state.mapped_cache)
    };
    let why = why?;
    if let Some(quiet) = state.watch.limits[why as usize].pass(now, day) {
        // SAFETY: as above.
        let rain_override = f32::from_bits(unsafe { word(site.base + RAIN_FX_OVERRIDE) });
        tracing::info!(
            date,
            looks_since_last_line = quiet,
            weather = %weather,
            rain_override,
            "rain fix: no rain driven: {}",
            why.text()
        );
    }
    Some(why)
}

/// # Safety
/// Call only synchronously on the title's weather thread immediately after the
/// dynamic weather update, while the title owns and keeps the active records live.
/// `STATE` serializes only Rust-side bookkeeping, not foreign game writers.
unsafe fn tick() {
    let Some(site) = SITE.get() else { return };
    let enabled = ENABLED.load(Ordering::Relaxed);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: SITE was validated at install and the caller keeps the records live.
    unsafe { tick_watched(site, &mut state, enabled, enabled || super::watching()) };
}

// Same safety requirements as tick, with a validated site and exclusive state.
#[cfg(test)]
unsafe fn tick_at(site: &Site, state: &mut State, enabled: bool) {
    // SAFETY: the caller's promise.
    unsafe { tick_watched(site, state, enabled, enabled) };
}

// As tick_at; `watching` is whether the log's watch runs (2026-12-22: this
// fix on, or the stuck-weather fix). The reason the watch found, for tests.
unsafe fn tick_watched(site: &Site, state: &mut State, enabled: bool, watching: bool) -> Option<Dry> {
    // Nothing of ours in the title and the fix off: nothing to do here but
    // the watch's look, now and then.
    let idle = !enabled && state.fx.is_none() && state.patches == [None; 2];
    let now = watching.then(Instant::now);
    let due = now.filter(|&now| state.watch.due(now));
    if idle && due.is_none() {
        return None;
    }
    // SAFETY: on the weather thread after its update. All globals were checked
    // at install. Only this tick holds references into the live weather table.
    unsafe {
        let base = site.base;
        let raw_table = pointer(base + WEATHER_TYPES_PTR);
        let raw_mgr = pointer(base + site.globals.atmos_preset_mgr_ptr);
        // While idle the roots are only seen every few seconds, so what was
        // probed before is not trusted: every address is probed again.
        if idle || raw_table == 0 || (raw_table, raw_mgr) != state.last_roots {
            state.mapped_cache.clear();
            state.last_roots = (raw_table, raw_mgr);
        }
        let types = Types::checked_with(
            raw_table,
            word(base + WEATHER_TYPE_COUNT),
            &mut state.mapped_cache,
        );
        let owner = site.owner_with(&mut state.mapped_cache);
        if !idle {
            tick_fix(site, state, enabled, types, owner.is_some());
        }
        let now = due?;
        watch(site, state, types, owner, enabled, now)
    }
}

// The fix's own work of one update, as it was before the watch was added.
// Same safety requirements as tick_at; `types` and `mission` as just read.
unsafe fn tick_fix(site: &Site, state: &mut State, enabled: bool, types: Option<Types>, mission: bool) {
    // SAFETY: as tick_at.
    unsafe {
        let base = site.base;
        let blend = (enabled && !mission).then(|| site.active_blend());
        let fx = AtomicU32::from_ptr((base + RAIN_FX_OVERRIDE) as *mut u32);
        state.update(types, blend, fx);
        let active_key = state.fx.map(|(_, mine)| {
            let b = blend.unwrap_or(Blend {
                prev: -1,
                next: -1,
                interp: 0.0,
            });
            let patched = state.patches.iter().flatten().count() as u8;
            (b.prev, b.next, patched, f32::from_bits(mine))
        });
        let compact = active_key.map(|(p, n, c, _)| (p, n, c));
        if compact != state.logged_active {
            state.logged_active = compact;
            if let Some((prev, next, patched, intensity)) = active_key {
                let atmosphere = state
                    .patches
                    .iter()
                    .flatten()
                    .find(|p| p.original_atmosphere != p.replacement_atmosphere)
                    .map(|p| {
                        format!(
                            "{:#010x}->{:#010x}",
                            p.original_atmosphere, p.replacement_atmosphere
                        )
                    })
                    .unwrap_or_default();
                let precipitation = state
                    .patches
                    .iter()
                    .flatten()
                    .map(|p| p.precipitation)
                    .find(|&p| p != 0)
                    .map(|p| format!("{p:#010x}"))
                    .unwrap_or_default();
                tracing::info!(
                    prev,
                    next,
                    patched,
                    intensity,
                    atmosphere = %atmosphere,
                    precipitation = %precipitation,
                    "rain fix: driving falling rain"
                );
            } else {
                let reason = if !enabled {
                    "disabled"
                } else if mission {
                    "mission_or_cutscene"
                } else {
                    "dry_or_external"
                };
                tracing::info!(reason, "rain fix: released");
            }
        }
    }
}

extern "system" fn hook_update_dynamic() {
    // SAFETY: CMAC's stuck-weather fix has its own validated site. Keep
    // its original timing before the update and the rain fix after it.
    if super::PLACED.load(Ordering::Acquire) == super::PLACED_YES {
        unsafe { super::before_update() };
    }
    // SAFETY: the trampoline was published before the title started.
    let orig: extern "system" fn() =
        unsafe { std::mem::transmute(ORIG_UPDATE_DYNAMIC.load(Ordering::Acquire)) };
    orig();
    // SAFETY: on the weather thread immediately after the original update.
    unsafe { tick() };
}

/// Install one callback for both weather features. No weather records are
/// accessed while rain is off, except to restore previously owned values.
///
/// # Safety
/// The caller owns the mapped title image before the first title thread.
pub(super) unsafe fn install(hash: &str, base: usize, size: usize) -> bool {
    let Some(globals) = supported(hash) else { return false };
    if !valid_image(base, size, &globals) {
        // 2026-12-22: this said nothing (vodka's says "invalid weather image ranges").
        tracing::warn!(
            "rain fix: left out, nothing placed: the weather's globals are not inside the game's image as expected"
        );
        return false;
    }
    // SAFETY: verified image, function bounds and exact displaced bytes,
    // with no live title threads. The prologue is position-independent.
    if let Err(e) = unsafe {
        cmac_loader::detour(
            base + WEATHER_UPDATE,
            &WEATHER_UPDATE_PROLOGUE,
            &[],
            hook_update_dynamic as *const () as usize,
            &ORIG_UPDATE_DYNAMIC,
        )
    } {
        tracing::warn!("rain fix: weather update hook unavailable: {e}");
        return false;
    }
    let _ = SITE.set(Site { base, globals });
    // 2026-12-22: one line that the hook is there and how the option stands
    // (vodka's says "live toggle available").
    tracing::info!(
        "rain fix: ready for build 1.0.2.1 (the weather update is hooked); rain_fix is {} as the run starts, and F1 changes it while playing",
        if wanted() { "on" } else { "off" }
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-22, vodka 6cbc42c's `rain_fix_defaults_on_unless_explicitly_disabled`
    /// for this option, which has no variable: on where nothing is chosen, off
    /// only where off is chosen, and the settings name the same default.
    #[test]
    fn the_rain_fix_is_on_unless_switched_off() {
        assert!(DEFAULT_ON);
        assert!(asks(None), "nothing chosen");
        assert!(asks(Some(1.0)), "on chosen");
        assert!(!asks(Some(0.0)), "off chosen");
        let option = cmac_game::settings::SETTINGS.iter().find(|s| s.key == "rain_fix").expect("the option");
        assert_eq!(option.target.layer_default(), Some(if DEFAULT_ON { "on" } else { "off" }));
        assert_eq!(option.choices.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(), [("off", 0.0), ("on", 1.0)]);
        assert_eq!(option.env, None, "F1's row and the launcher's alone choose it");
    }

    #[test]
    fn interp_and_missing_next_type_preserve_rain() {
        assert_eq!(sanitize_interp(f32::NAN), 0.0);
        assert_eq!(sanitize_interp(1.5), 1.0);
        assert_eq!(sanitize_interp(-0.2), 0.0);
        assert_eq!(blend_rain(0.75, -1, 0.0, 1.0), 0.75);
        assert_eq!(blend_rain(0.75, 8, 0.25, 0.5), 0.5);
    }

    #[test]
    fn every_wet_kind_has_a_rainy_base_type() {
        for kind in [
            0x54A6_9840,
            0x7D71_0BF6,
            0xE726_79D5,
            0x995C_7F44,
            0x7C1C_4A13,
            0x6515_D1FA,
            0xB677_829F,
            0x606D_FA69,
        ] {
            assert!(
                rainy_base(kind).is_some_and(|b| (7..=12).contains(&b) && b != 9),
                "{kind:#x}"
            );
        }
        assert_eq!(rainy_base(0x614A_1F91), None); // Sunny
    }

    const WET: Blend = Blend {
        prev: 17,
        next: -1,
        interp: 1.0,
    };
    const DRY: Blend = Blend {
        prev: 0,
        next: -1,
        interp: 0.0,
    };

    // Synthetic title layout, including real pointers and the field offsets used by the hook.
    struct World {
        records: [AtomicUsize; 19 * TYPE_STRIDE / 8],
        wet: [AtomicU32; 7],
        dry: [AtomicU32; 7],
        kind: AtomicU32,
        fx: AtomicU32,
    }

    impl World {
        fn new() -> Self {
            Self {
                records: std::array::from_fn(|_| AtomicUsize::new(0)),
                wet: std::array::from_fn(|_| AtomicU32::new(0.75f32.to_bits())),
                dry: std::array::from_fn(|_| AtomicU32::new(0)),
                kind: AtomicU32::new(0x54A6_9840),
                fx: AtomicU32::new((-1.0f32).to_bits()),
            }
        }

        fn init(&self) -> Types {
            let table = self.records.as_ptr() as usize;
            let types = Types::checked(table, 19).unwrap();
            for i in RAINY_BASE_TYPES {
                types
                    .slot(i)
                    .unwrap()
                    .store(self.wet.as_ptr() as usize, Ordering::Relaxed);
            }
            for i in [17, 18] {
                self.records[(i * TYPE_STRIDE + TYPE_KIND) / 8]
                    .store(self.kind.as_ptr() as usize, Ordering::Relaxed);
                types
                    .slot(i)
                    .unwrap()
                    .store(self.dry.as_ptr() as usize, Ordering::Relaxed);
            }
            types
        }

        fn intensity(&self) -> f32 {
            f32::from_bits(self.fx.load(Ordering::Relaxed))
        }
    }

    #[test]
    fn exact_build_and_checked_addresses_only() {
        let w = supported(IMAGE).unwrap();
        assert!(supported(&IMAGE[1..]).is_none());
        assert!(!valid_image(usize::MAX - 1, usize::MAX, &w));
        assert!(!valid_image(0x10000, 32, &w));
        for addr in [0, 1, 0x10000 - 8, usize::MAX - 7, usize::MAX] {
            assert!(Types::checked(addr, 19).is_none());
        }
        let world = World::new();
        let types = world.init();
        assert!(Types::checked(types.table, MAX_TYPES + 1).is_none());
        assert!(Types::checked(types.table, 17).is_none());
        assert!(Types::checked(types.table + 1, 19).is_none());
        assert!(types.record(usize::MAX).is_none());
        assert!(types.record(19).is_none());
        assert!(preset_rain(usize::MAX - 3).is_none());
    }

    #[test]
    fn shower_precipitation_tags_pick_a_matching_base_and_amount() {
        // 100_rain: base RAIN (Rain 0.6) and intensity 1.0.
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0x2045_4440)), Some(8));
        // 60/80_rain -> RAIN; heavy rain from 60% -> THUNDERSTORM, below -> RAIN.
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0x7534_96AE)), Some(8));
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0x341E_67D4)), Some(8));
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0x60CE_51BB)), Some(10));
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0xF10E_1333)), Some(10));
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0xE45B_8E26)), Some(8));
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0xF959_E7D1)), Some(8));
        // 40_rain -> DRIZZLE (0.4); 20_rain and drizzle tags stay SHOWER.
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0xDAB7_C79C)), Some(7));
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0x2F81_3006)), Some(12));
        assert_eq!(rainy_base_for(0xE726_79D5, Some(0x2ADD_2736)), Some(12));
        assert_eq!(rainy_base_for(0xE726_79D5, None), Some(12));
        // Non-shower kinds keep their base whatever the tag says.
        assert_eq!(rainy_base_for(0x995C_7F44, Some(0x60CE_51BB)), Some(7));
        assert_eq!(precipitation(0x2045_4440), Some((Precip::Rain, 1.0)));
        assert_eq!(precipitation(0x03AB_85B6), Some((Precip::None, 0.0)));
        assert_eq!(precipitation(0), None);
    }

    #[test]
    fn precipitation_tags_are_the_names_joaat_hashes() {
        fn joaat(s: &str) -> u32 {
            let mut h = 0u32;
            for b in s.bytes() {
                h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
                h = h.wrapping_add(h << 10);
                h ^= h >> 6;
            }
            h = h.wrapping_add(h << 3);
            h ^= h >> 11;
            h.wrapping_add(h << 15)
        }
        assert_eq!(joaat("w_mod_precip_0"), PRECIPITATION_TAGS[0].0);
        for &(hash, family, strength) in &PRECIPITATION_TAGS[1..] {
            let family = match family {
                Precip::Drizzle => "drizzle",
                Precip::Rain => "rain",
                Precip::HeavyRain => "heavyrain",
                Precip::None => unreachable!(),
            };
            let percent = (strength * 100.0).round() as u32;
            let name = format!("w_mod_precip_{percent}_{family}");
            assert_eq!(joaat(&name), hash, "{name}");
        }
        assert_eq!(joaat("w_mod_atmos_hipr"), 0x11B4_94D3);
    }

    const SHOWER: u32 = 0xE726_79D5;
    const OWN_ATMOS: u32 = 0x11B4_94D3; // joaat("w_mod_atmos_hipr")

    /// Writes a record word (`Mod*` axes, atmosphere) of type `index`.
    fn set_word(types: Types, index: usize, offset: usize, value: u32) {
        let at = types.record(index).unwrap() + offset;
        // SAFETY: an aligned word inside the test's own record table.
        unsafe { AtomicU32::from_ptr(at as *mut u32) }.store(value, Ordering::Relaxed);
    }

    fn atmosphere_of(types: Types, index: usize) -> u32 {
        types.atmosphere(index).unwrap()
    }

    #[test]
    fn precipitation_tag_raises_but_never_lowers_the_rain() {
        let world = World::new();
        world.kind.store(SHOWER, Ordering::Relaxed);
        let types = world.init();
        // 100_rain in the second Mod* word: base RAIN data (0.75) floored to 1.0.
        set_word(types, 17, TYPE_ATMOSPHERE + 4, 0x2045_4440);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), types.preset(8));
        assert_eq!(world.intensity(), 1.0);
        // 20_rain asks for 0.2: the data's own 0.75 stays.
        set_word(types, 17, TYPE_ATMOSPHERE + 4, 0x2F81_3006);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), 0.75);
        // A tag in the atmosphere word is not a precipitation tag.
        set_word(types, 17, TYPE_ATMOSPHERE + 4, 0);
        set_word(types, 18, TYPE_ATMOSPHERE, 0x2045_4440);
        assert_eq!(types.precipitation_tag(18), None);
        state.update(Some(types), None, &world.fx);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn game_rewritten_atmosphere_is_claimed_again_while_the_patch_holds() {
        let world = World::new();
        let types = world.init();
        set_word(types, 17, TYPE_ATMOSPHERE, OWN_ATMOS);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(atmosphere_of(types, 17), 0);
        // The game puts the type's own atmosphere back; the next tick re-claims it.
        set_word(types, 17, TYPE_ATMOSPHERE, OWN_ATMOS);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(atmosphere_of(types, 17), 0);
        assert_eq!(types.preset(17), types.preset(8));
        // A third value written by the game is left alone and the patch released.
        set_word(types, 17, TYPE_ATMOSPHERE, 0x1234_5678);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(atmosphere_of(types, 17), 0x1234_5678);
        assert_eq!(types.preset(17), Some(world.dry.as_ptr() as usize));
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn raining_type_with_a_sunny_atmosphere_only_gets_the_atmosphere_synced() {
        let world = World::new();
        let types = world.init();
        let wet = world.wet.as_ptr() as usize;
        types.slot(17).unwrap().store(wet, Ordering::Relaxed);
        set_word(types, 17, TYPE_ATMOSPHERE, OWN_ATMOS);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        // The game's own rain data stays; only the sunny atmosphere goes.
        assert_eq!(types.preset(17), Some(wet));
        assert_eq!(atmosphere_of(types, 17), 0);
        assert_eq!(world.intensity(), 0.75);
        state.update(Some(types), Some(DRY), &world.fx);
        assert_eq!(atmosphere_of(types, 17), OWN_ATMOS);
        assert_eq!(types.preset(17), Some(wet));
        assert_eq!(world.intensity(), -1.0);
        // Nothing to sync: no patch at all, the rain is still driven.
        set_word(types, 17, TYPE_ATMOSPHERE, 0);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(state.patches, [None; 2]);
        assert_eq!(world.intensity(), 0.75);
    }

    #[test]
    fn swapped_type_moves_to_an_atmosphere_only_patch_when_its_own_data_rains() {
        let world = World::new();
        let types = world.init();
        set_word(types, 17, TYPE_ATMOSPHERE, OWN_ATMOS);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), types.preset(8));
        // The type's own data starts raining: give it back, keep the sky in step.
        world.dry[PRESET_RAIN / 4].store(0.5f32.to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), Some(world.dry.as_ptr() as usize));
        assert_eq!(atmosphere_of(types, 17), 0);
        assert_eq!(world.intensity(), 0.5);
        state.update(Some(types), None, &world.fx);
        assert_eq!(atmosphere_of(types, 17), OWN_ATMOS);
    }

    #[test]
    fn wet_blend_keeps_the_rainy_atmosphere_when_the_game_restores_only_the_preset() {
        let world = World::new();
        let types = world.init();
        let dry = world.dry.as_ptr() as usize;
        set_word(types, 17, TYPE_ATMOSPHERE, OWN_ATMOS);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), types.preset(8));
        assert_eq!(atmosphere_of(types, 17), 0);

        types.slot(17).unwrap().store(dry, Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), types.preset(8));
        assert_eq!(atmosphere_of(types, 17), 0);
        assert_eq!(world.intensity(), 0.75);

        state.update(Some(types), Some(DRY), &world.fx);
        assert_eq!(types.preset(17), Some(dry));
        assert_eq!(atmosphere_of(types, 17), OWN_ATMOS);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn atmosphere_restores_even_after_the_game_put_the_preset_back() {
        let world = World::new();
        let types = world.init();
        let dry = world.dry.as_ptr() as usize;
        set_word(types, 17, TYPE_ATMOSPHERE, OWN_ATMOS);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(atmosphere_of(types, 17), 0);
        // The game restores the preset itself; the atmosphere must not stay rainy.
        types.slot(17).unwrap().store(dry, Ordering::Relaxed);
        state.update(Some(types), None, &world.fx);
        assert_eq!(atmosphere_of(types, 17), OWN_ATMOS);
        // A record that now holds some other preset keeps whatever it has.
        set_word(types, 17, TYPE_ATMOSPHERE, OWN_ATMOS);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(atmosphere_of(types, 17), 0);
        let other = world.wet.as_ptr() as usize + 4;
        types.slot(17).unwrap().store(other, Ordering::Relaxed);
        state.update(Some(types), None, &world.fx);
        assert_eq!(atmosphere_of(types, 17), 0);
        assert_eq!(types.preset(17), Some(other));
    }

    #[test]
    fn wet_patch_syncs_base_atmosphere_and_restores_the_types_own() {
        let world = World::new();
        let types = world.init();
        let own = 0x11b4_94d3u32; // joaat("w_mod_atmos_hipr")
        let base = 0x0000_0042u32;
        types.atmosphere_slot(17).unwrap().store(own, Ordering::Relaxed);
        types.atmosphere_slot(8).unwrap().store(base, Ordering::Relaxed);
        let mut state = State::default();
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), types.preset(8));
        assert_eq!(types.atmosphere_slot(17).unwrap().load(Ordering::Relaxed), base);
        state.update(Some(types), None, &world.fx);
        assert_eq!(types.atmosphere_slot(17).unwrap().load(Ordering::Relaxed), own);
        // A wet type that already has no atmosphere override needs no atmosphere swap.
        types.atmosphere_slot(18).unwrap().store(base, Ordering::Relaxed);
        state.update(
            Some(types),
            Some(Blend { prev: 18, next: -1, interp: 0.0 }),
            &world.fx,
        );
        assert_eq!(types.atmosphere_slot(18).unwrap().load(Ordering::Relaxed), base);
        state.update(Some(types), None, &world.fx);
        assert_eq!(types.atmosphere_slot(18).unwrap().load(Ordering::Relaxed), base);
    }

    #[test]
    fn wet_blend_releases_both_presets_and_fx_on_dry_or_disable() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        for stop in [Some(DRY), None] {
            state.update(
                Some(types),
                Some(Blend {
                    next: 0,
                    interp: 0.5,
                    ..WET
                }),
                &world.fx,
            );
            assert_eq!(world.intensity(), 0.375);
            assert_eq!(types.preset(17), types.preset(8));
            assert_eq!(types.preset(18), Some(world.dry.as_ptr() as usize));
            state.update(Some(types), Some(Blend { next: 18, ..WET }), &world.fx);
            assert_eq!(types.preset(18), types.preset(8));
            assert_eq!(world.intensity(), 0.75);
            state.update(Some(types), stop, &world.fx);
            for index in [17, 18] {
                assert_eq!(types.preset(index), Some(world.dry.as_ptr() as usize));
            }
            assert_eq!(world.intensity(), -1.0);
        }
    }

    #[test]
    fn load_rechecks_rebuilt_records_and_never_restores_into_another_table() {
        let a = World::new();
        let b = World::new();
        let mut state = State::default();
        let first = a.init();
        state.update(Some(first), Some(WET), &a.fx);
        a.init();
        state.update(Some(first), Some(WET), &a.fx);
        assert_eq!(first.preset(17), first.preset(8));
        let second = b.init();
        state.update(Some(second), Some(WET), &a.fx);
        assert_eq!(second.preset(17), second.preset(8));
        state.update(Some(second), None, &a.fx);
        assert_eq!(second.preset(17), Some(b.dry.as_ptr() as usize));
        assert_eq!(first.preset(17), first.preset(8));
        assert_eq!(a.intensity(), -1.0);
        state.update(Some(second), Some(WET), &a.fx);
        state.update(None, None, &a.fx);
        assert_eq!(a.intensity(), -1.0);
    }

    #[test]
    fn shrunk_count_at_same_table_preserves_patch_until_recovery() {
        let world = World::new();
        let full = world.init();
        let mut state = State::default();
        // Patch index 18 at count = 19.
        state.update(Some(full), Some(Blend { prev: 18, next: -1, interp: 0.0 }), &world.fx);
        assert_eq!(full.preset(18), full.preset(8));
        assert_eq!(world.intensity(), 0.75);
        // Transiently shrunk count = 18 at the same table address hides index 18.
        let shrunk = Types::checked(full.table, 18).unwrap();
        state.update(Some(shrunk), None, &world.fx);
        assert_eq!(world.intensity(), -1.0);
        // Count recovers to 19 while disabled/in-mission: index 18 restores cleanly.
        state.update(Some(full), None, &world.fx);
        assert_eq!(full.preset(18), Some(world.dry.as_ptr() as usize));
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn transient_unavailable_table_preserves_patches_until_restore() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        // valid -> unavailable (None) -> same table -> off
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), types.preset(8));
        assert_eq!(world.intensity(), 0.75);
        state.update(None, Some(WET), &world.fx);
        assert_eq!(world.intensity(), -1.0);
        // Same table returns while Rain Fix is now disabled: original preset restores.
        state.update(Some(types), None, &world.fx);
        assert_eq!(types.preset(17), Some(world.dry.as_ptr() as usize));
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn new_game_owned_values_survive_release_and_wet_updates() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        // Pre-existing external or non-finite FX overrides are never stomped during wet weather.
        for special in [0.25f32, f32::INFINITY, f32::NAN] {
            let bits = special.to_bits();
            world.fx.store(bits, Ordering::Relaxed);
            state.update(Some(types), Some(WET), &world.fx);
            assert_eq!(world.fx.load(Ordering::Relaxed), bits);
            state.update(Some(types), None, &world.fx);
            assert_eq!(world.fx.load(Ordering::Relaxed), bits);
        }

        // Once the game clears its override back to -1.0, Rain Fix drives it,
        // then yields immediately if the game writes a new non-negative value mid-rain.
        world.fx.store((-1.0f32).to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), 0.75);
        types.slot(17).unwrap().store(0, Ordering::Relaxed);
        world.fx.store(0.1f32.to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(types.preset(17), types.preset(8));
        assert_eq!(world.intensity(), 0.1);
        state.update(Some(types), None, &world.fx);
        assert_eq!(types.preset(17), Some(0));
        assert_eq!(world.intensity(), 0.1);
        // Once the game resets FX back to -1.0, Rain Fix resumes cleanly.
        world.fx.store((-1.0f32).to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), 0.75);
        state.update(Some(types), None, &world.fx);
        assert_eq!(world.intensity(), -1.0);
        assert_eq!(types.preset(17), Some(0));
    }

    #[test]
    fn invalid_or_partial_weather_never_leaves_a_partial_patch() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        let bad = usize::MAX - 3;
        for index in [12, 18] {
            types.slot(index).unwrap().store(bad, Ordering::Relaxed);
            state.update(Some(types), Some(Blend { next: 18, ..WET }), &world.fx);
            assert_eq!(types.preset(17), Some(world.dry.as_ptr() as usize));
            assert_eq!(world.intensity(), -1.0);
            world.init();
        }
        state.update(Some(types), Some(WET), &world.fx);
        state.update(Some(types), Some(Blend { next: 19, ..WET }), &world.fx);
        assert_eq!(world.intensity(), -1.0);
        assert_eq!(types.preset(17), Some(world.dry.as_ptr() as usize));
        world.wet[6].store(f32::NAN.to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn working_rain_is_left_in_place_and_particle_intensity_is_capped() {
        let world = World::new();
        let types = world.init();
        world.wet[6].store(1.5f32.to_bits(), Ordering::Relaxed);
        let mut state = State::default();
        state.update(Some(types), Some(Blend { prev: 8, ..WET }), &world.fx);
        assert_eq!(state.patches, [None; 2]);
        assert_eq!(world.intensity(), 1.0);
        state.update(Some(types), Some(DRY), &world.fx);
        assert_eq!(world.intensity(), -1.0);
    }

    #[test]
    fn mission_and_cutscene_own_weather_while_forced_freeroam_stays_active() {
        use std::sync::atomic::AtomicU8;
        let mission = AtomicU8::new(0);
        let manager = [AtomicU32::new(0), AtomicU32::new(0)];
        let mgr = AtomicUsize::new(manager.as_ptr() as usize);
        let force = AtomicU32::new(17);
        let override_type = AtomicU32::new(u32::MAX);
        let globals = WeatherGlobals {
            on_mission_flag: mission.as_ptr() as usize,
            atmos_preset_mgr_ptr: mgr.as_ptr() as usize,
            force_type_idx: force.as_ptr() as usize,
            override_type_idx: override_type.as_ptr() as usize,
        };
        let site = Site {
            base: 0,
            globals,
        };
        // Player forced weather in free roam must NOT disable Rain Fix.
        assert!(!site.mission_or_cutscene());
        assert_eq!(
            site.active_blend(),
            Blend {
                prev: 17,
                next: -1,
                interp: 0.0,
            }
        );
        // Override takes precedence over force.
        override_type.store(18, Ordering::Relaxed);
        assert_eq!(
            site.active_blend(),
            Blend {
                prev: 18,
                next: -1,
                interp: 0.0,
            }
        );
        // End-to-end: forced regional wet type gets patched and drives FX override.
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        state.update(Some(types), Some(site.active_blend()), &world.fx);
        assert_eq!(types.preset(18), types.preset(8));
        assert_eq!(world.intensity(), 0.75);

        // Mission flag and cutscene atmosphere manager DO yield ownership.
        // (2026-12-22: and the log is told which of them it is.)
        let owner = || site.owner_with(&mut MappedCache::new());
        assert_eq!(owner(), None);
        mission.store(1, Ordering::Relaxed);
        assert!(site.mission_or_cutscene());
        assert_eq!(owner(), Some(Owner::Mission));
        mission.store(0, Ordering::Relaxed);
        assert!(!site.mission_or_cutscene());

        manager[1].store(1, Ordering::Relaxed);
        assert!(site.mission_or_cutscene());
        assert_eq!(owner(), Some(Owner::Presets));
        manager[1].store(0, Ordering::Relaxed);
        assert!(!site.mission_or_cutscene());

        mgr.store(usize::MAX - 3, Ordering::Relaxed);
        assert!(site.mission_or_cutscene());
        assert_eq!(owner(), Some(Owner::PresetsUnreadable));
    }

    #[test]
    fn shrink_and_blend_change_with_two_owned_patches_restores_in_bounds_slot() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        let orig_17 = types.preset(17);
        let orig_18 = types.preset(18);
        assert_ne!(orig_17, types.preset(8));
        assert_ne!(orig_18, types.preset(8));

        // Acquire two owned patches simultaneously: index 17 and index 18.
        state.update(
            Some(types),
            Some(Blend { prev: 17, next: 18, interp: 0.5 }),
            &world.fx,
        );
        assert_eq!(types.preset(17), types.preset(8));
        assert_eq!(types.preset(18), types.preset(8));

        // Same tick: table shrinks to hide index 18 while blend changes to keep
        // only index 17 wanted. Index 17 must be restored before bailing out,
        // and index 18 must remain tracked until the count recovers.
        let shrunk = Types { count: 18, ..types };
        state.update(
            Some(shrunk),
            Some(Blend { prev: 17, next: -1, interp: 0.0 }),
            &world.fx,
        );
        assert_eq!(types.preset(17), orig_17);
        assert_eq!(types.preset(18), types.preset(8));
        assert_eq!(world.intensity(), -1.0);

        // Once count recovers and weather clears, index 18 is restored too.
        state.update(
            Some(types),
            Some(Blend { prev: 0, next: -1, interp: 0.0 }),
            &world.fx,
        );
        assert_eq!(types.preset(17), orig_17);
        assert_eq!(types.preset(18), orig_18);
    }

    // 2026-12-22: the log's watch.

    /// The hashes in `rainy_base` are the hashes of the names its comments
    /// give (checked when the port was compared with its sources).
    #[test]
    fn the_rain_kinds_are_the_names_their_comments_give() {
        use super::super::names::{joaat, name};
        for (kind, base) in [
            ("rain", 8),
            ("heavyrain", 10),
            ("shower", 12),
            ("showers", 12),
            ("heavyshower", 10),
            ("drizzle", 7),
            ("thunderstorm", 10),
            ("tropicalstorm", 11),
            ("hurricane", 11),
            ("thunder", 8),
            ("thunderlightning", 10),
        ] {
            assert_eq!(rainy_base(joaat(kind)), Some(base), "{kind}");
            assert_eq!(name(joaat(kind)), Some(kind));
        }
        assert_eq!(rainy_base(joaat("sunny")), None);
        assert_eq!(DRYS, Dry::Off as usize + 1);
    }

    #[test]
    fn a_type_is_written_by_its_names() {
        let world = World::new();
        world.kind.store(SHOWER, Ordering::Relaxed);
        let types = world.init();
        let name = super::super::names::joaat("am_shower_sp");
        set_word(types, 17, 0, name);
        let mut cache = MappedCache::new();
        let seen = types.seen(17, &mut cache).unwrap();
        assert_eq!(
            seen,
            Seen {
                index: 17,
                name,
                kind: Some(SHOWER),
                wet: true,
                rains: Some(false),
            }
        );
        assert_eq!(seen.text(), "#17 am_shower_sp (kind shower, a rain type, its data has no rain)");
        // A base type goes by its own name; one with no name is no rain type.
        set_word(types, 8, 0, 0x54A6_9840);
        assert_eq!(
            types.seen(8, &mut cache).unwrap().text(),
            "#8 rain (kind rain, a rain type, its data rains)"
        );
        assert_eq!(
            types.seen(0, &mut cache).unwrap().text(),
            "#0 0x00000000 (kind none, not a rain type, its data has no rain)"
        );
        assert_eq!(types.seen(-1, &mut cache), None);
        assert_eq!(types.seen(19, &mut cache), None);
    }

    #[test]
    fn the_watch_says_why_no_rain_is_driven() {
        let world = World::new();
        let types = world.init();
        let mut state = State::default();
        let fx_now = || world.fx.load(Ordering::Relaxed);
        // Dry weather: nothing to say.
        assert_eq!(types.why_dry(DRY, &state.patches, fx_now(), &mut state.mapped_cache), None);
        // A rain type not blended in yet: nothing to drive, nothing to say.
        let coming = Blend {
            prev: 0,
            next: 17,
            interp: 0.0,
        };
        assert_eq!(types.why_dry(coming, &state.patches, fx_now(), &mut state.mapped_cache), None);
        // The override already set by someone else: left alone, and said.
        world.fx.store(0.5f32.to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert!(state.fx.is_none());
        assert_eq!(world.intensity(), 0.5);
        assert_eq!(
            types.why_dry(WET, &state.patches, fx_now(), &mut state.mapped_cache),
            Some(Dry::OverrideTaken)
        );
        // Free again: driven. Had the write been lost to the title, that is said.
        world.fx.store((-1.0f32).to_bits(), Ordering::Relaxed);
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), 0.75);
        assert_eq!(
            types.why_dry(WET, &state.patches, (-1.0f32).to_bits(), &mut state.mapped_cache),
            Some(Dry::Lost)
        );
        state.update(Some(types), None, &world.fx);
        // The base rain types' data has no rain: nothing to borrow.
        for word in &world.wet {
            word.store(0, Ordering::Relaxed);
        }
        state.update(Some(types), Some(WET), &world.fx);
        assert_eq!(world.intensity(), -1.0);
        assert_eq!(
            types.why_dry(WET, &state.patches, fx_now(), &mut state.mapped_cache),
            Some(Dry::BaseDry)
        );
        // A kind that cannot be read.
        world.records[(17 * TYPE_STRIDE + TYPE_KIND) / 8].store(usize::MAX - 3, Ordering::Relaxed);
        assert_eq!(
            types.why_dry(WET, &state.patches, fx_now(), &mut state.mapped_cache),
            Some(Dry::Record)
        );
    }

    #[test]
    fn the_watch_reads_counts_and_writes_nothing_of_its_own() {
        let world = World::new();
        let table = world.init().table;
        let manager = [AtomicU32::new(0), AtomicU32::new(0)];
        let mut state = State::default();
        let mut image = vec![0u64; (INTERP - RAIN_FX_OVERRIDE) / 8 + 1];
        let site = Site {
            base: image.as_mut_ptr() as usize - RAIN_FX_OVERRIDE,
            globals: WeatherGlobals {
                on_mission_flag: RAIN_FX_OVERRIDE + 4,
                atmos_preset_mgr_ptr: RAIN_FX_OVERRIDE + 8,
                force_type_idx: RAIN_FX_OVERRIDE + 16,
                override_type_idx: RAIN_FX_OVERRIDE + 20,
            },
        };
        // SAFETY: aligned, disjoint fields of `image`, live to the last look.
        let field = |rva| unsafe { AtomicU32::from_ptr((site.base + rva) as *mut u32) };
        field(WEATHER_TYPE_COUNT).store(19, Ordering::Relaxed);
        field(site.globals.force_type_idx).store(u32::MAX, Ordering::Relaxed);
        field(site.globals.override_type_idx).store(u32::MAX, Ordering::Relaxed);
        field(RAIN_FX_OVERRIDE).store((-1.0f32).to_bits(), Ordering::Relaxed);
        field(PREV_TYPE_IDX).store(17, Ordering::Relaxed);
        field(NEXT_TYPE_IDX).store(u32::MAX, Ordering::Relaxed);
        // SAFETY: pointer-aligned fields of `image`.
        unsafe {
            ((site.base + WEATHER_TYPES_PTR) as *mut usize).write(table);
            ((site.base + site.globals.atmos_preset_mgr_ptr) as *mut usize).write(manager.as_ptr() as usize);
        }
        let look = |state: &mut State, enabled: bool| {
            state.watch.next = None;
            // SAFETY: the live image, table and manager above.
            unsafe { tick_watched(&site, state, enabled, true) }
        };
        let rain_override = || f32::from_bits(field(RAIN_FX_OVERRIDE).load(Ordering::Relaxed));
        let tally = |state: &State| (state.watch.looks, state.watch.wet, state.watch.driven, state.watch.owned);

        // The fix off, the stuck-weather fix watching: a rain type with no
        // rain is said, and nothing is written.
        assert_eq!(look(&mut state, false), Some(Dry::Off));
        assert_eq!(Types::checked(table, 19).unwrap().preset(17), Some(world.dry.as_ptr() as usize));
        assert_eq!(rain_override(), -1.0);
        assert_eq!(state.patches, [None; 2]);
        assert_eq!(tally(&state), (1, 1, 0, 0));
        // Not due again at once; and with neither fix on nothing is looked at.
        // SAFETY: as `look`.
        assert_eq!(unsafe { tick_watched(&site, &mut state, false, true) }, None);
        state.watch.next = None;
        assert_eq!(unsafe { tick_watched(&site, &mut state, false, false) }, None);
        assert_eq!(tally(&state), (1, 1, 0, 0));

        // The fix on in a mission, then in a cutscene: it stands back and says which.
        field(site.globals.on_mission_flag).store(1, Ordering::Relaxed);
        assert_eq!(look(&mut state, true), Some(Dry::Mission));
        field(site.globals.on_mission_flag).store(0, Ordering::Relaxed);
        manager[1].store(1, Ordering::Relaxed);
        assert_eq!(look(&mut state, true), Some(Dry::Presets));
        assert_eq!(rain_override(), -1.0);
        manager[1].store(0, Ordering::Relaxed);
        // Free roam: driven, so nothing to say; the tally has all of it.
        assert_eq!(look(&mut state, true), None);
        assert_eq!(rain_override(), 0.75);
        assert_eq!(tally(&state), (4, 4, 1, 2));
        // The type table gone (a load): said.
        // SAFETY: as above.
        unsafe { ((site.base + WEATHER_TYPES_PTR) as *mut usize).write(0) };
        assert_eq!(look(&mut state, true), Some(Dry::Table));
        assert_eq!(rain_override(), -1.0);
    }

    #[test]
    fn all_region_probes_use_the_counted_call_site() {
        let calls = include_str!("rain.rs")
            .lines()
            .filter(|line| !line.trim_start().starts_with("fn VirtualQuery"))
            .map(|line| line.matches(concat!("VirtualQuery", "(")).count())
            .sum::<usize>();
        assert_eq!(calls, 1);
    }

    #[test]
    fn weather_ticks_probe_only_on_warmup_and_root_changes() {
        let world = World::new();
        let replacement = World::new();
        let table = world.init().table;
        let other_table = replacement.init().table;
        let managers = [const { [const { AtomicU32::new(0) }; 2] }; 2];
        let mgr = managers[0].as_ptr() as usize;
        let other_mgr = managers[1].as_ptr() as usize;
        let mut state = State::default();

        // Back just the span between the first and last fixed RVAs. Keep the
        // installed SITE and process-wide settings untouched during tests.
        let mut image = vec![0u64; (INTERP - RAIN_FX_OVERRIDE) / 8 + 1];
        let site = Site {
            base: image.as_mut_ptr() as usize - RAIN_FX_OVERRIDE,
            globals: WeatherGlobals {
                on_mission_flag: RAIN_FX_OVERRIDE + 4,
                atmos_preset_mgr_ptr: RAIN_FX_OVERRIDE + 8,
                force_type_idx: RAIN_FX_OVERRIDE + 16,
                override_type_idx: RAIN_FX_OVERRIDE + 20,
            },
        };
        // SAFETY: aligned, disjoint fields in image. Both tables and managers
        // remain live on this thread through the last tick.
        let field = |rva| unsafe { AtomicU32::from_ptr((site.base + rva) as *mut u32) };
        field(WEATHER_TYPE_COUNT).store(19, Ordering::Relaxed);
        field(site.globals.force_type_idx).store(u32::MAX, Ordering::Relaxed);
        field(site.globals.override_type_idx).store(u32::MAX, Ordering::Relaxed);
        field(RAIN_FX_OVERRIDE).store((-1.0f32).to_bits(), Ordering::Relaxed);
        let mut run = |table: usize, manager: usize, prev: u32, next: u32, interp: f32, expected: f32| {
            field(PREV_TYPE_IDX).store(prev, Ordering::Relaxed);
            field(NEXT_TYPE_IDX).store(next, Ordering::Relaxed);
            field(INTERP).store(interp.to_bits(), Ordering::Relaxed);
            REGION_PROBES.set(0);
            unsafe {
                ((site.base + WEATHER_TYPES_PTR) as *mut usize).write(table);
                ((site.base + site.globals.atmos_preset_mgr_ptr) as *mut usize).write(manager);
                tick_at(&site, &mut state, true);
            }
            assert_eq!(field(RAIN_FX_OVERRIDE).load(Ordering::Relaxed), expected.to_bits());
            REGION_PROBES.get()
        };
        assert!(run(table, mgr, 17, 18, 0.5, 0.75) > 0);
        for _ in 0..32 {
            assert_eq!(run(table, mgr, 17, 18, 0.25, 0.75), 0);
            assert_eq!(run(table, mgr, 18, 0, 0.5, 0.375), 0);
            assert_eq!(run(table, mgr, 0, u32::MAX, 0.0, -1.0), 0);
            assert_eq!(run(table, mgr, 0, 17, 0.75, 0.5625), 0);
        }
        // Changing either root independently must invalidate even when the
        // new address lies inside an already cached region.
        for (table, manager) in [(other_table, mgr), (other_table, other_mgr), (other_table, 0), (other_table, mgr)] {
            assert!(run(table, manager, 17, 18, 0.5, 0.75) > 0);
            assert_eq!(run(table, manager, 17, 18, 0.5, 0.75), 0);
        }
        assert!(run(0, mgr, 17, 18, 0.5, -1.0) > 0);
        assert_eq!(run(0, 0, 17, 18, 0.5, -1.0), 0);
        assert!(run(other_table, mgr, 17, 18, 0.5, 0.75) > 0);
        assert_eq!(run(other_table, mgr, 17, 18, 0.5, 0.75), 0);

        // Keep both roots warm while ownership changes and patches are restored.
        let tick = |state: &mut State, enabled| {
            REGION_PROBES.set(0);
            // SAFETY: same live image, table and manager as above.
            unsafe { tick_at(&site, state, enabled) };
            assert_eq!(REGION_PROBES.get(), 0);
        };
        for owner in [field(site.globals.on_mission_flag), &managers[0][1]] {
            assert!(state.patches.iter().any(Option::is_some));
            owner.store(1, Ordering::Relaxed);
            for _ in 0..8 {
                tick(&mut state, true);
                assert_eq!(state.patches, [None; 2]);
                assert!(state.fx.is_none());
            }
            owner.store(0, Ordering::Relaxed);
            tick(&mut state, true);
        }

        // A temporarily hidden slot prevents the disabled fast path from
        // skipping the tick. Keep retrying, then restore it on count recovery.
        field(WEATHER_TYPE_COUNT).store(18, Ordering::Relaxed);
        for _ in 0..8 {
            tick(&mut state, false);
            assert!(state.patches.iter().flatten().any(|p| p.index == 18));
            assert!(state.fx.is_none());
        }
        field(WEATHER_TYPE_COUNT).store(19, Ordering::Relaxed);
        tick(&mut state, false);
        assert_eq!(state.patches, [None; 2]);
    }

    #[test]
    fn mapped_cache_rechecks_permissions_and_cleared_regions() {
        let world = World::new();
        let types = world.init();
        REGION_PROBES.set(0);
        // Read-only cached region must not satisfy a write=true request without probing.
        let mut cache = MappedCache::new();
        cache.record(MappedRegion {
            base: types.table,
            end: types.table + 0x1000,
            writable: false,
        });
        assert!(cache.check(types.table, 8, false));
        assert_eq!(REGION_PROBES.get(), 0);
        assert!(cache.check(types.table, 8, true));
        assert_eq!(REGION_PROBES.get(), 1);

        // Invalid/unmapped addresses are never cached.
        assert!(!cache.check(0, 4, false));
        assert!(!cache.check(usize::MAX - 3, 4, false));

        // Clearing forces a fresh probe.
        let before_clear = REGION_PROBES.get();
        cache.clear();
        assert!(cache.check(types.table, 8, true));
        assert_eq!(REGION_PROBES.get(), before_clear + 1);
    }
}
