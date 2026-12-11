//! Texture detail by distance on cards of 12 GB or less
//! (`MUD_TEXTURE_DISTANCE=1`, off by default). Ported from larp
//! (`apps/larp` `hooks.rs` `stream_band`, `larp-gpu` `cardmem.rs`
//! `texture_drop`).
//!
//! The title asks for each streamed texture's levels by band, one level a
//! band, 3 the finest, from its distance against thresholds four times
//! apart in squared distance: `tex_stream_band_from_thresholds`. The front
//! end replaces that function (`apps/mudskipper` `texdistance.rs`) with
//! [`band`]: the title's own rule, less [`levels`]. Every band less one is
//! every streamed texture asked for one level coarser at every distance,
//! so the finest level of those near the camera and as far out as their
//! bands reach is not streamed: about three quarters less of the nearest
//! textures' memory on the card. The title drops the level through its own
//! jobs and sets its own views.
//!
//! Only on the run's card of 12 GB or less ([`crate::fit`]'s card size);
//! on any other card, and until the card is known, [`band`] is the title's
//! rule exactly. Unset (or anything but `1`): the function is not replaced.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// The most card memory that counts as 12 GB or less: cards report a little
/// under their size, and no card is sold between 12 and 16 GB.
const MOST_CARD: u64 = 13 << 30;

/// The levels taken off on such a card.
const LEVELS: u32 = 1;

/// Whether it is asked for (`MUD_TEXTURE_DISTANCE=1`), and detail cuts are
/// not forbidden (`MUD_NO_DETAIL_CUTS`, on unless `0`,
/// `crate::resource::no_detail_cuts`).
pub fn wanted() -> bool {
    asked(std::env::var_os("MUD_TEXTURE_DISTANCE").as_deref()) && !crate::resource::no_detail_cuts()
}

fn asked(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| v == "1")
}

/// Whether this PC's card of the most memory is of 12 GB or less, asked
/// without a device: the front end replaces the function only then.
pub fn pc_card_fits() -> bool {
    crate::fit::largest_card().is_some_and(|c| c < MOST_CARD)
}

/// The levels below the title's choice for a run asked for it or not
/// (`asked`) on a card of `card` bytes (`None`: not known yet).
fn levels_for(asked: bool, card: Option<u64>) -> u32 {
    match card {
        Some(c) if asked && c < MOST_CARD => LEVELS,
        _ => 0,
    }
}

/// 0: not decided (the card not known yet); else the levels plus one.
static DECIDED: AtomicU8 = AtomicU8::new(0);

/// The levels below the title's choice every streamed texture is asked
/// for: [`LEVELS`] with `MUD_TEXTURE_DISTANCE=1` on a card of 12 GB or
/// less, else 0. Decided once the run's card is known (0 until then);
/// asked at every band the title chooses, so it never makes the device.
pub fn levels() -> u32 {
    match DECIDED.load(Relaxed) {
        0 => {
            let Some(card) = crate::fit::card_if_known() else { return 0 };
            let levels = levels_for(wanted(), Some(card));
            if DECIDED.swap(levels as u8 + 1, Relaxed) == 0 {
                tracing::info!(
                    card_mb = card >> 20,
                    levels,
                    "texture detail by distance (MUD_TEXTURE_DISTANCE): streamed textures {levels} levels below the \
                     title's choice (cards of 12 GB or less only)"
                );
            }
            levels
        }
        d => u32::from(d - 1),
    }
}

/// The title's band of a streamed texture at squared distance `d2` with
/// its `thresholds` and `scale`, less `levels`, at least 0: the first `i`
/// with `thresholds[i] > d2 * scale` (an unordered compare is not above),
/// else their count, through the title's table {3, 2, 1, 0, ...}.
pub fn band(d2: f32, thresholds: &[f32], scale: f32, levels: u32) -> u32 {
    let x = d2 * scale;
    let i = thresholds.iter().position(|&t| t > x).unwrap_or(thresholds.len());
    3u32.saturating_sub(i as u32).saturating_sub(levels)
}

#[cfg(test)]
mod tests {
    use super::{LEVELS, MOST_CARD, asked, band, levels_for};
    use std::ffi::OsStr;

    /// Only `1` asks for it.
    #[test]
    fn asked_with_one_only() {
        assert!(!asked(None));
        assert!(!asked(Some(OsStr::new("0"))));
        assert!(!asked(Some(OsStr::new("2"))));
        assert!(asked(Some(OsStr::new("1"))));
    }

    /// Cards of 12 GB or less only, and only when asked; nothing while the
    /// card is not known.
    #[test]
    fn only_small_cards() {
        const GIB: u64 = 1 << 30;
        // An 8 GB and a 12 GB card report a little under their size.
        assert_eq!(levels_for(true, Some(8 * GIB - (300 << 20))), LEVELS);
        assert_eq!(levels_for(true, Some(12 * GIB - (200 << 20))), LEVELS);
        assert_eq!(levels_for(true, Some(12 * GIB)), LEVELS);
        // A 16 GB and a 24 GB card (an RX 7900 XTX's report).
        assert_eq!(levels_for(true, Some(16 * GIB - (300 << 20))), 0);
        assert_eq!(levels_for(true, Some(25_753_026_560)), 0);
        assert_eq!(levels_for(true, Some(MOST_CARD)), 0);
        assert_eq!(levels_for(true, None), 0);
        assert_eq!(levels_for(false, Some(8 * GIB)), 0);
    }

    /// With no levels taken off, the title's rule exactly; with one, one
    /// band coarser at every distance, never below 0.
    #[test]
    fn band_is_the_titles_less_levels() {
        let t = [1.0, 4.0, 16.0];
        assert_eq!(band(0.5, &t, 1.0, 0), 3);
        assert_eq!(band(1.0, &t, 1.0, 0), 2, "not above the threshold: the next");
        assert_eq!(band(2.0, &t, 1.0, 0), 2);
        assert_eq!(band(2.0, &t, 4.0, 0), 1, "the scale multiplies the distance");
        assert_eq!(band(10.0, &t, 1.0, 0), 1);
        assert_eq!(band(100.0, &t, 1.0, 0), 0);
        assert_eq!(band(5.0, &[], 1.0, 0), 3, "no thresholds: the finest");
        assert_eq!(band(f32::NAN, &t, 1.0, 0), 0, "unordered: never above");
        assert_eq!(band(0.5, &t, 1.0, 1), 2);
        assert_eq!(band(2.0, &t, 1.0, 1), 1);
        assert_eq!(band(10.0, &t, 1.0, 1), 0);
        assert_eq!(band(100.0, &t, 1.0, 1), 0);
    }
}
