//! SPDX-License-Identifier: GPL-3.0-or-later
//! The title's weather names on build 1.0.2.1, for the log only
//! (2026-12-22). A weather type's record starts with the hash of its name,
//! and its kind is a name's hash too: a line that says `am_shower_sp` is
//! read faster than one that says `0xfb24bc2d`.
//!
//! Nothing here reads or writes the title. A hash that is none of these
//! names is written as it is, in hex.
//!
//! Credits. The type names are the list `GAME_TYPE_NAMES` of LARP More
//! Better v0.8.1 (commit 82a3657, `crates/larp-weather/src/brain.rs`,
//! GPL-3.0-or-later), which that project ported from Beer 0.13.0 by
//! Foxhound (GPL-3.0-or-later as that port states it); they were found
//! there by hashing candidate names against the title's type table. The
//! kinds' names are the ones the rain fix (`rain.rs`) already goes by.

/// The hash the title keys its names by (Jenkins one-at-a-time over the
/// lower-case name).
pub(super) fn joaat(name: &str) -> u32 {
    let mut h = 0u32;
    for b in name.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// The weather types: the sixteen base types, then the cycles' types (the
/// plain ones, and the ones of spring, summer and autumn).
const TYPES: &[&str] = &[
    "highpressure",
    "sunny",
    "misty",
    "fog",
    "clouds",
    "overcast",
    "dark_overcast",
    "drizzle",
    "rain",
    "thunder",
    "thunderstorm",
    "hurricane",
    "shower",
    "hail",
    "sandstorm",
    "clear",
    "am_overcast_light",
    "am_highpressure",
    "am_clear",
    "am_sunny",
    "am_misty",
    "am_fog",
    "am_scattered_clouds",
    "am_clouds",
    "am_mixed",
    "am_mixed_heavy",
    "am_overcast",
    "am_haze",
    "am_heavyrain",
    "am_rain",
    "am_shower",
    "am_drizzle",
    "am_thunder",
    "am_thunder_lightning",
    "am_thunder_storm",
    "am_tropical_storm",
    "am_hurricane",
    "am_highpressure_sp",
    "am_clear_sp",
    "am_sunny_sp",
    "am_scattered_clouds_sp",
    "am_mixed_sp",
    "am_clouds_sp",
    "am_drizzle_sp",
    "am_rain_sp",
    "am_heavyrain_sp",
    "am_shower_sp",
    "am_shower_clear_sp",
    "am_shower_mixed_sp",
    "am_misty_sp",
    "am_fog_sp",
    "am_highpressure_su",
    "am_clear_su",
    "am_sunny_su",
    "am_scattered_clouds_su",
    "am_clouds_su",
    "am_haze_su",
    "am_mixed_su",
    "am_overcast_su",
    "am_rain_su",
    "am_heavyrain_su",
    "am_shower_su",
    "am_shower_clear_su",
    "am_shower_mixed_su",
    "am_drizzle_su",
    "am_thunder_su",
    "am_thunder_lightning_su",
    "am_thunder_storm_su",
    "am_tropical_storm_su",
    "am_highpressure_au",
    "am_clear_au",
    "am_sunny_au",
    "am_scattered_clouds_au",
    "am_clouds_au",
    "am_mixed_au",
    "am_haze_au",
    "am_overcast_au",
    "am_rain_au",
    "am_heavyrain_au",
    "am_shower_au",
    "am_shower_clear_au",
    "am_shower_mixed_au",
    "am_drizzle_au",
    "am_thunder_au",
    "am_thunder_lightning_au",
    "am_thunder_storm_au",
    "am_tropical_storm_au",
    "am_hurricane_au",
    "am_misty_au",
    "am_fog_au",
];

/// The kinds that are not also a base type's name: the rain fix's wet
/// kinds (`rain::rainy_base`).
const KINDS: &[&str] =
    &["heavyrain", "showers", "heavyshower", "tropicalstorm", "thunderlightning"];

/// The name with this hash, if it is one known here.
pub(super) fn name(hash: u32) -> Option<&'static str> {
    TYPES.iter().chain(KINDS).copied().find(|n| joaat(n) == hash)
}

/// The name with this hash, or the hash in hex.
pub(super) fn text(hash: u32) -> String {
    name(hash).map_or_else(|| format!("{hash:#010x}"), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_the_titles() {
        // Worked out apart from this code (2026-12-22).
        assert_eq!(joaat("sunny"), 0x614A_1F91);
        assert_eq!(joaat("drizzle"), 0x995C_7F44);
        assert_eq!(joaat("am_shower_sp"), 0xFB24_BC2D);
        assert_eq!(joaat("am_drizzle_sp"), 0x7FD1_ED76);
        assert_eq!(joaat("AM_Drizzle_SP"), 0x7FD1_ED76);
        // The season sets' hashes are their names'.
        assert_eq!(["winter", "spring", "summer", "autumn"].map(joaat), super::super::SEASON_HASHES);
    }

    #[test]
    fn every_name_is_found_by_its_hash_and_no_two_share_one() {
        let mut hashes: Vec<u32> = TYPES.iter().chain(KINDS).map(|n| joaat(n)).collect();
        for n in TYPES.iter().chain(KINDS) {
            assert_eq!(name(joaat(n)), Some(*n));
        }
        let all = hashes.len();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), all);
        assert_eq!(name(0), None);
        assert_eq!(text(0x1234_5678), "0x12345678");
        assert_eq!(text(0xE726_79D5), "shower");
    }
}
