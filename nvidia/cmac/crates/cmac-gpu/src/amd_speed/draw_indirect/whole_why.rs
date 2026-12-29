//! Waste hunt #10 (2026-12-29): why `crate::draw::split`'s `whole_by_size` keeps a program whose
//! record the picture's size bounds (`crate::indirect::sized`'s list, the transmission
//! volumetrics 5dc3 and 6f22 first) in parts, behind `CMAC_AMD_WHOLE_WHY` (AMD cards only, off by
//! default).
//!
//! What [read in code]: `whole_by_size` runs such a dispatch whole only where the scene depth's
//! size (the first table's view at [`crate::indirect::SCENE_DEPTH`]) and the program's own image's
//! (its second table at `BySize::image`) are both known and small enough that no record can pass
//! `crate::indirect::PART` (65,535) groups. At the play render size (1920x1088) 5dc3's and 6f22's
//! bound is 16 x 9 tiles of 128 px x 256 groups = 36,864, under it, yet the WH1 capture had them in
//! parts: either size is not known there (no 2D view, its host copy not made yet) or one of them
//! is the output's size (3840x2160: 134,912). This says which, nothing more.
//!
//! Log only: the decision is `BySize::whole`, untouched; `BySize::why` gives the same answer for
//! every input (`sized.rs`'s `why_agrees_with_whole_everywhere`). Off (the default, and always on
//! another card) `split_parts` reads the switch once per refused sized dispatch (one atomic load)
//! and nothing else runs: no lock, no line, no event.
//!
//! Each program's first refusal and each change of its reason or sizes: the log line
//! `indirect dispatches: <program> kept in parts by its size: <why> (CMAC_AMD_WHOLE_WHY)` and the
//! black box's `amd.whole_why` (711), `aux` the reason ([`code`]); words: the program's hash (0
//! when not hex), `pack_u32x2(width, height)` of the scene depth and of its own image (0 unknown,
//! widths past 32 bits saturated), the most groups of the size that refused (0 unless over).

use std::sync::Mutex;

use mudskipper_blackbox::payload::pack_u32x2;

use super::super::Switch;
use crate::indirect::Refused;

/// The switch.
pub static SWITCH: Switch = Switch::new("CMAC_AMD_WHOLE_WHY");

/// `amd.whole_why` (the waste hunt's reserved code).
pub const CODE_WHOLE_WHY: u16 = 711;

/// Whether the reasons are said (asked and an AMD card).
#[inline]
pub fn on() -> bool {
    SWITCH.on()
}

/// The reason's number (`aux`): 0 the first two roots are not tables, 1/2 the scene depth's / its
/// own image's size not known, 3/4 a side of zero, 5/6 over the most groups. Pure.
pub(crate) const fn code(refused: Option<Refused>) -> u16 {
    match refused {
        None => 0,
        Some(Refused::Unknown { scene }) => 2 - scene as u16,
        Some(Refused::Empty { scene }) => 4 - scene as u16,
        Some(Refused::Over { scene, .. }) => 6 - scene as u16,
    }
}

/// The reason in words. Pure.
pub(crate) fn what(refused: Option<Refused>, image: u64) -> String {
    let of = |scene: bool| {
        if scene {
            format!("the scene depth's (first table +{})", crate::indirect::SCENE_DEPTH)
        } else {
            format!("its own image's (second table +{image})")
        }
    };
    match refused {
        None => "its first two roots are not descriptor tables".to_owned(),
        Some(Refused::Unknown { scene }) => {
            format!("{} size is not known (no 2D texture view there, or its host copy not made yet)", of(scene))
        }
        Some(Refused::Empty { scene }) => format!("{} size has a side of zero", of(scene)),
        Some(Refused::Over { scene, most }) => {
            format!("{} size lets a record have {most} groups, over {}", of(scene), crate::indirect::PART)
        }
    }
}

fn wh(size: Option<(u64, u32)>) -> u64 {
    size.map_or(0, |(w, h)| pack_u32x2(w, u64::from(h)))
}

/// One refusal of `whole_by_size` for program `hash` with the sizes it read (`None` where the
/// roots are not tables: then neither was read). Call only with [`on`]: this does not check.
pub(crate) fn note(
    hash: &str,
    image_offset: u64,
    scene: Option<(u64, u32)>,
    image: Option<(u64, u32)>,
    refused: Option<Refused>,
) {
    type Said = (String, u16, Option<(u64, u32)>, Option<(u64, u32)>);
    static SAID: Mutex<Vec<Said>> = Mutex::new(Vec::new());
    let aux = code(refused);
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.iter().any(|(h, a, s, i)| h == hash && *a == aux && *s == scene && *i == image) {
            return;
        }
        said.retain(|(h, ..)| h != hash);
        said.push((hash.to_owned(), aux, scene, image));
    }
    let most = match refused {
        Some(Refused::Over { most, .. }) => most,
        _ => 0,
    };
    let why = what(refused, image_offset);
    tracing::info!(program = hash, scene = ?scene, image = ?image, aux, "indirect dispatches: {hash} kept in parts by its size: {why} (CMAC_AMD_WHOLE_WHY)");
    let program = u64::from_str_radix(hash, 16).unwrap_or(0);
    super::super::event(CODE_WHOLE_WHY, aux, [program, wh(scene), wh(image), most]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reasons_have_their_own_numbers_and_words() {
        let all = [
            None,
            Some(Refused::Unknown { scene: true }),
            Some(Refused::Unknown { scene: false }),
            Some(Refused::Empty { scene: true }),
            Some(Refused::Empty { scene: false }),
            Some(Refused::Over { scene: true, most: 134_912 }),
            Some(Refused::Over { scene: false, most: 134_912 }),
        ];
        let codes: Vec<u16> = all.iter().map(|&r| code(r)).collect();
        assert_eq!(codes, [0, 1, 2, 3, 4, 5, 6]);
        assert!(what(all[1], 480).contains("scene depth's (first table +3008)"));
        assert!(what(all[2], 480).contains("own image's (second table +480)"));
        assert!(what(all[5], 480).contains("134912 groups, over 65535"));
        assert_eq!(wh(None), 0);
        assert_eq!(wh(Some((1920, 1088))), pack_u32x2(1920, 1088));
        assert_eq!(wh(Some((u64::MAX, 1))), pack_u32x2(u64::from(u32::MAX), 1));
    }

    /// Off by default, and never on another card whatever is set.
    #[test]
    fn off_by_default_and_on_no_other_card() {
        assert!(!super::super::super::default_for(SWITCH.name(), true));
        assert!(!super::super::super::default_for(SWITCH.name(), false));
        assert!(!super::super::super::on_for(true, false));
    }
}
