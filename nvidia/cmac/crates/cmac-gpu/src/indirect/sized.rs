//! `CMAC_SPLIT_REFLECTIONS` (on unless `0`, `off` or `false`): the reflections' programs, and others whose tile
//! lists grow with the picture, run in parts where their record can pass the most groups one dispatch may have,
//! and whole where the size of the images they work on shows that it cannot.
//!
//! Why: with reflections traced at full size the writers of these lists add 4 groups for each 16x16 tile, 8 for the
//! rays and the resolves of traced hits. At 3840x2160 that is 129,600 and 259,200, at 2560x1440 the latter are
//! 115,200: past [`PART`], and the tiles, or the materials, past it stayed black.
//!
//! Ours: the six programs whose tile list's capacity is read already (`super::adaptive`) keep that, and two more
//! programs split before (`TemporalResolve1_Alpha`, `TemporalResolve2_Opaque_FrameStatistics`) and the heat haze run
//! whole where they fit, without a clamp.

use super::PART;

/// Whether these programs are split at all.
pub(super) fn split_reflections() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::draw::default_on("CMAC_SPLIT_REFLECTIONS");
        tracing::info!(on, "indirect dispatches: the reflections' programs run in parts where their record can be too large (CMAC_SPLIT_REFLECTIONS)");
        on
    })
}

/// Where the size that bounds the record of a program is read, and the most groups its record has for each tile of
/// the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct BySize {
    /// A tile's width and height in pixels.
    tile: u32,
    /// The most groups for each tile.
    groups: u32,
    /// The byte offset, in the program's second table, of the view of an image it reads or writes at the pixels of
    /// its tiles.
    pub(crate) image: u64,
    /// The image is read or written at the pixels of the traced picture, and each group works on its own part of
    /// it: its size alone bounds the record, at half-size tracing as at full size.
    traced: bool,
}

const fn by(tile: u32, groups: u32, image: u64, traced: bool) -> BySize {
    BySize { tile, groups, image, traced }
}

/// The byte offset of the full-size scene depth's view in the scene's table, a program's first. Where no texture is
/// there the size is not known and the dispatch is split.
pub(crate) const SCENE_DEPTH: u64 = 752 * 4;

/// The programs whose record is bounded by the size of the picture, by hash, in order. A bound that is wrong shows as
/// black tiles: a program belongs here only with its list's writer read.
const SIZED: &[(&str, BySize)] = &[
    ("03e3e26783a5799b", by(16, 4, 288, false)), // The ray budget cull (binned)
    ("049459e0c78e0d50", by(16, 4, 448, true)), // The water ray pre-pass without screen-space tracing
    ("068786c4b7e04851", by(16, 4, 320, false)), // The alpha temporal resolve (another form)
    ("09a73f5bcb3ee2e8", by(16, 4, 128, true)), // The ray budget fill
    ("0fa0a1fcb90a8d21", by(16, 8, 512, true)), // The visibility-buffer rays (shader binning)
    ("0ffd3b911e35e7d0", by(16, 4, 544, false)), // The first opaque temporal resolve with frame statistics
    ("1069ceb574bc92ca", by(16, 4, 320, false)), // The plain alpha resolve
    ("11276d0c8bbe180a", by(16, 4, 448, true)), // The water ray pre-pass
    ("2d16a9b30ad8b6bb", by(8, 1, 96, false)), // The reflection blur and history update
    ("3257f01e42c55983", by(16, 8, 320, true)), // The voxel resolve of traced hits
    ("34992f2b65a789a5", by(16, 4, 544, false)), // The alpha temporal resolve
    ("381b0f5373ee35d4", by(16, 8, 320, true)), // The resolve of traced hits from the visibility buffer
    ("381ef16494cc782d", by(16, 8, 512, true)), // The visibility-buffer rays (shader binning, far field)
    ("3b91b8b7fbd36f87", by(16, 8, 384, true)), // The water resolve of traced hits from the G-buffer
    ("3c9d23fa83d63d43", by(16, 4, 480, false)), // The opaque temporal resolve (second form)
    ("4031c6c05fa7ec48", by(16, 4, 480, false)), // The plain opaque resolve
    ("441c0b3940ddfa2d", by(16, 4, 320, false)), // The plain water resolve
    ("526c84818961beb6", by(16, 8, 512, true)), // The voxel rays
    ("5bd8c98d531f1ffb", by(16, 4, 320, false)), // The opaque upscale
    ("5dc3b25986622949", by(128, 256, 480, false)), // The transmission volumetrics
    ("6547aeeef562cc81", by(16, 4, 544, false)), // The first opaque temporal resolve
    ("6f225b641c5b0708", by(128, 256, 480, false)), // The transmission volumetrics (local lights)
    ("6fad2980c2774c90", by(8, 1, 96, false)), // The reflection history update
    ("70b205a9bd63b9f0", by(16, 4, 224, false)), // The alpha upscale
    ("7168dd781ca7efb9", by(16, 4, 448, false)), // The opaque ray pre-pass
    ("71883e40620a567a", by(16, 4, 544, false)), // The opaque temporal resolve with frame statistics
    ("731a39171b568298", by(16, 4, 384, false)), // The heat haze (its writer not found)
    ("780546beec578f2c", by(16, 4, 320, false)), // The water temporal resolve (another form)
    ("81c535cf85fd9fd5", by(16, 4, 480, false)), // The plain opaque resolve without frame statistics
    ("8673201660135e58", by(16, 4, 192, true)), // The water sky fallback
    ("88def822f75bd744", by(16, 4, 288, true)), // The ray budget cull
    ("89ed0b981f99573c", by(16, 4, 320, true)), // The volumetrics resolve
    ("9a33a94e28209a2f", by(16, 4, 512, false)), // The second water temporal resolve
    ("a1e398046e064c21", by(16, 4, 224, false)), // The water upscale with blur
    ("a6478bc7f3711c07", by(16, 8, 384, true)), // The opaque resolve of traced hits from the G-buffer
    ("b1ef93ea4cf24e66", by(16, 4, 320, false)), // The opaque upscale (another form)
    ("b7953a05b189dfc1", by(16, 4, 192, true)), // The alpha sky fallback
    ("bb85ae39b74872a7", by(16, 8, 384, true)), // The alpha resolve of traced hits from the G-buffer
    ("c2e79432ea3aa5fe", by(16, 4, 320, false)), // The opaque upscale (another form)
    ("c6e25bcbf786246b", by(16, 4, 320, false)), // The opaque upscale (another form)
    ("c7fd991b910dc7fe", by(16, 4, 352, true)), // The transmission volumetrics' temporal pass
    ("cdaa46da629ca631", by(16, 4, 544, false)), // The first water temporal resolve
    ("d2b169b82f67ec5b", by(16, 4, 448, false)), // The alpha ray pre-pass
    ("dce085c07b9414b6", by(8, 1, 96, false)), // The reflection blur
    ("dd411d22d78b3625", by(16, 4, 96, false)), // The ray bin builder
    ("edb8e66237fc38e6", by(16, 4, 448, true)), // The alpha ray pre-pass with screen-space tracing
    ("efa08e9c39dd660b", by(16, 4, 288, false)), // The water upscale
    ("f41afb810c1e29c6", by(16, 8, 96, true)), // The shader bin builder
    ("fd8393c7f4e0e3da", by(16, 4, 448, true)), // The plain opaque ray pre-pass
];

/// The programs that are split besides those of `super::OVER` and `super::OVER_V081`, by hash, in order. Those not
/// in [`SIZED`] are split at every size: rays in bins, up to 32 a group, and a group that is not full for each bin.
pub(super) const OVER_REFLECTIONS: &[&str] = &[
    "03e3e26783a5799b", // The ray budget cull (binned): with the screen at full-rate reflections
    "049459e0c78e0d50", // The water ray pre-pass without screen-space tracing: 129,600 at 2160p
    "068786c4b7e04851", // The alpha temporal resolve (another form): 129,600 at 2160p
    "0873f80dd84a3c5c", // The shadow rays (mixed): by content
    "08e50a381bf0a55d", // The visibility-buffer rays (binned, shared): by content
    "09a73f5bcb3ee2e8", // The ray budget fill, with Ray Reconstruction: 129,600 at 2160p
    "0fa0a1fcb90a8d21", // The visibility-buffer rays (shader binning): 115,200 at 1440p
    "0ffd3b911e35e7d0", // The first opaque temporal resolve with frame statistics: 129,600 at 2160p
    "1069ceb574bc92ca", // The plain alpha resolve, with Ray Reconstruction: 129,600 at 2160p
    "11276d0c8bbe180a", // The water ray pre-pass, with Ray Reconstruction: 129,600 at 2160p
    "2d16a9b30ad8b6bb", // The reflection blur and history update: 129,600 at 2160p
    "3257f01e42c55983", // The voxel resolve of traced hits: 115,200 at 1440p
    "381b0f5373ee35d4", // The resolve of traced hits from the visibility buffer: 115,200 at 1440p
    "381ef16494cc782d", // The visibility-buffer rays (shader binning, far field): 115,200 at 1440p
    "3b91b8b7fbd36f87", // The water resolve of traced hits from the G-buffer: 115,200 at 1440p
    "3c9d23fa83d63d43", // The opaque temporal resolve (second form): 129,600 at 2160p
    "4031c6c05fa7ec48", // The plain opaque resolve, with Ray Reconstruction: 129,600 at 2160p
    "41d9434155880e8a", // The visibility-buffer rays (binned, mixed): by content
    "441c0b3940ddfa2d", // The plain water resolve, with Ray Reconstruction: 129,600 at 2160p
    "51ada146938b49a2", // The shadow rays (shared): by content
    "526c84818961beb6", // The voxel rays: 115,200 at 1440p
    "5bd8c98d531f1ffb", // The opaque upscale: 129,600 at 2160p
    "5dc3b25986622949", // The transmission volumetrics: 129,600 at 2160p
    "6547aeeef562cc81", // The first opaque temporal resolve: 129,600 at 2160p
    "697f2629f7dc5be0", // The voxel rays (binned): by content
    "6d7fe7745ab9c6d8", // The visibility-buffer rays (binned, mixed, far field): with the screen
    "6f225b641c5b0708", // The transmission volumetrics (local lights): 129,600 at 2160p
    "6fad2980c2774c90", // The reflection history update: 129,600 at 2160p
    "70b205a9bd63b9f0", // The alpha upscale: 129,600 at 2160p
    "7168dd781ca7efb9", // The opaque ray pre-pass: with the screen
    "780546beec578f2c", // The water temporal resolve (another form): 129,600 at 2160p
    "81c535cf85fd9fd5", // The plain opaque resolve without frame statistics: 129,600 at 2160p
    "8673201660135e58", // The water sky fallback, with Ray Reconstruction: 129,600 at 2160p
    "88def822f75bd744", // The ray budget cull: 129,600 at 2160p
    "89ed0b981f99573c", // The volumetrics resolve: 129,600 at 2160p
    "8e5d070d8d4793ea", // The visibility-buffer rays (binned, shared, far field): by content
    "9a33a94e28209a2f", // The second water temporal resolve: 129,600 at 2160p
    "a1e398046e064c21", // The water upscale with blur: 129,600 at 2160p
    "a6478bc7f3711c07", // The opaque resolve of traced hits from the G-buffer: 115,200 at 1440p
    "b1ef93ea4cf24e66", // The opaque upscale (another form): 129,600 at 2160p
    "b7953a05b189dfc1", // The alpha sky fallback, with Ray Reconstruction: 129,600 at 2160p
    "bb85ae39b74872a7", // The alpha resolve of traced hits from the G-buffer: 115,200 at 1440p
    "c2e79432ea3aa5fe", // The opaque upscale (another form): 129,600 at 2160p
    "c6e25bcbf786246b", // The opaque upscale (another form): 129,600 at 2160p
    "c7fd991b910dc7fe", // The transmission volumetrics' temporal pass: 129,600 at 2160p
    "cdaa46da629ca631", // The first water temporal resolve: 129,600 at 2160p
    "d2b169b82f67ec5b", // The alpha ray pre-pass: with the screen
    "dce085c07b9414b6", // The reflection blur: 129,600 at 2160p
    "dd411d22d78b3625", // The ray bin builder: with the screen
    "edb8e66237fc38e6", // The alpha ray pre-pass with screen-space tracing: 129,600 at 2160p
    "efa08e9c39dd660b", // The water upscale: 129,600 at 2160p
    "f22a76fcb967ee59", // The screen-probe rays (binned, mixed, far field): with the screen
    "f41afb810c1e29c6", // The shader bin builder, with Ray Reconstruction: 115,200 at 1440p
    "fd8393c7f4e0e3da", // The plain opaque ray pre-pass, with Ray Reconstruction: 129,600 at 2160p
];

/// How the size of the picture bounds the record of program `hash`, if it does (and with the switch on).
pub(super) fn sized(hash: &str) -> Option<BySize> {
    if split_reflections() { listed(hash) } else { None }
}

fn listed(hash: &str) -> Option<BySize> {
    SIZED.binary_search_by(|(h, _)| (*h).cmp(hash)).ok().map(|i| SIZED[i].1)
}

impl BySize {
    /// The most groups of a record for a picture of this size. A pixel is added to both, for a size that was
    /// rounded down on its way; not to an image that itself holds every pixel the groups work on.
    fn most(self, (width, height): (u64, u32)) -> u64 {
        let more = u64::from(!self.traced);
        let tiles = |n: u64| n.saturating_add(more).div_ceil(u64::from(self.tile));
        tiles(width).saturating_mul(tiles(u64::from(height))).saturating_mul(u64::from(self.groups))
    }

    /// Whether no record can pass [`PART`] groups with a scene depth of size `scene` and the program's own image of
    /// size `image`: the larger decides, and an image of the traced picture decides alone. False, so the dispatch
    /// is split, where a size is not known.
    pub(crate) fn whole(self, scene: Option<(u64, u32)>, image: Option<(u64, u32)>) -> bool {
        [if self.traced { image } else { scene }, image]
            .into_iter()
            .all(|size| size.is_some_and(|(w, h)| w != 0 && h != 0 && self.most((w, h)) <= u64::from(PART)))
    }

    /// Waste hunt #10 (2026-12-29, `CMAC_AMD_WHOLE_WHY`'s log only; nothing decides by it): why
    /// [`Self::whole`] is false, the first size of the same order that refuses, or `Ok` with the
    /// most groups of the larger where it is true. `why(..).is_ok() == whole(..)` for every input
    /// (the test below).
    pub(crate) fn why(self, scene: Option<(u64, u32)>, image: Option<(u64, u32)>) -> Result<u64, Refused> {
        let mut most = 0;
        for (size, of_scene) in [(if self.traced { image } else { scene }, !self.traced), (image, false)] {
            let Some((w, h)) = size else { return Err(Refused::Unknown { scene: of_scene }) };
            if w == 0 || h == 0 {
                return Err(Refused::Empty { scene: of_scene });
            }
            let groups = self.most((w, h));
            if groups > u64::from(PART) {
                return Err(Refused::Over { scene: of_scene, most: groups });
            }
            most = most.max(groups);
        }
        Ok(most)
    }
}

/// Why [`BySize::whole`] keeps a dispatch in parts ([`BySize::why`]); `scene`: the scene depth's
/// size refused, else the program's own image's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Refused {
    /// That size is not known: no 2D texture view there, or its host copy not made.
    Unknown { scene: bool },
    /// A side of zero.
    Empty { scene: bool },
    /// A record for a picture of that size can have `most` groups, more than [`PART`].
    Over { scene: bool, most: u64 },
}

#[cfg(test)]
mod tests {
    use super::super::{BOUNDED, OVER, OVER_V081, SPLIT, adaptive};
    use super::*;

    fn whole(hash: &str, size: (u64, u32)) -> bool {
        listed(hash).unwrap().whole(Some(size), Some(size))
    }

    #[test]
    fn the_lists_are_in_order_and_name_a_program_once() {
        assert!(OVER_REFLECTIONS.windows(2).all(|w| w[0] < w[1]));
        assert!(SIZED.windows(2).all(|w| w[0].0 < w[1].0));
        for hash in OVER_REFLECTIONS {
            assert!(OVER.binary_search(hash).is_err() && OVER_V081.binary_search(hash).is_err(), "{hash}");
            assert!(BOUNDED.binary_search_by(|(h, _)| (*h).cmp(hash)).is_err(), "{hash}");
        }
        for (hash, _) in SIZED {
            assert!([OVER, OVER_V081, OVER_REFLECTIONS].iter().any(|l| l.binary_search(hash).is_ok()), "{hash}");
            assert!(adaptive::tile_list(hash, Some([8, 4, 1])).is_none(), "{hash}");
            assert!(adaptive::tile_list(hash, Some([64, 1, 1])).is_none(), "{hash}");
        }
    }

    #[test]
    fn rays_in_bins_are_split_at_every_size() {
        let always: Vec<_> = OVER_REFLECTIONS.iter().filter(|h| listed(h).is_none()).copied().collect();
        assert_eq!(
            always,
            [
                "0873f80dd84a3c5c",
                "08e50a381bf0a55d",
                "41d9434155880e8a",
                "51ada146938b49a2",
                "697f2629f7dc5be0",
                "6d7fe7745ab9c6d8",
                "8e5d070d8d4793ea",
                "f22a76fcb967ee59",
            ]
        );
    }

    #[test]
    fn split_only_where_the_size_can_pass_the_limit_and_the_parts_hold_4k() {
        for &(hash, s) in SIZED {
            assert!(whole(hash, (1280, 720)) && whole(hash, (1712, 960)) && whole(hash, (2000, 832)), "{hash}");
            // Eight groups for a tile pass the limit at 2560x1440, four do not.
            assert_eq!(whole(hash, (2560, 1440)), s.groups != 8, "{hash}");
            assert!(!whole(hash, (3440, 1440)) && !whole(hash, (3840, 2160)), "{hash}");
            assert!(!whole(hash, (u64::MAX, u32::MAX)), "{hash}");
            let tiles = u64::from(3840u32.div_ceil(s.tile)) * u64::from(2176u32.div_ceil(s.tile));
            assert!(tiles * u64::from(s.groups) <= u64::from(SPLIT * PART), "{hash} fits its parts");
        }
    }

    #[test]
    fn an_unknown_or_empty_size_is_split_and_the_larger_image_decides() {
        let s = listed("1069ceb574bc92ca").unwrap();
        let known = Some((1920, 1080));
        for [scene, image] in [[None, None], [known, None], [None, known], [known, Some((0, 1080))], [Some((1920, 0)), known]] {
            assert!(!s.whole(scene, image), "{scene:?} {image:?}");
        }
        assert!(!s.whole(Some((3840, 2160)), known) && !s.whole(known, Some((3840, 2160))));
        assert!(s.whole(Some((2560, 1440)), Some((1280, 720))));
        // An image of the traced picture decides alone: a quarter of the groups at half-size tracing.
        let bins = listed("f41afb810c1e29c6").unwrap();
        assert!(bins.whole(Some((3840, 2160)), known) && bins.whole(None, known));
        assert!(!bins.whole(known, Some((3840, 2160))) && !bins.whole(known, None));
    }

    /// Waste hunt #10: the log's reason never disagrees with the decision, for every program and
    /// every size pair of a grid (none, zero sides, render sizes, outputs, the largest).
    #[test]
    fn why_agrees_with_whole_everywhere() {
        let sides: [Option<(u64, u32)>; 12] = [
            None,
            Some((0, 1088)),
            Some((1920, 0)),
            Some((1280, 720)),
            Some((1920, 1080)),
            Some((1920, 1088)),
            Some((2224, 1248)),
            Some((2560, 1440)),
            Some((3440, 1440)),
            Some((3840, 2160)),
            Some((7680, 4320)),
            Some((u64::MAX, u32::MAX)),
        ];
        for &(hash, s) in SIZED {
            for scene in sides {
                for image in sides {
                    assert_eq!(s.why(scene, image).is_ok(), s.whole(scene, image), "{hash} {scene:?} {image:?}");
                }
            }
        }
        // The transmission volumetrics (5dc3, 6f22): whole at the play render size, and refused for
        // the size that decides at a 4K one.
        for hash in ["5dc3b25986622949", "6f225b641c5b0708"] {
            let s = listed(hash).unwrap();
            let render = Some((1920, 1088));
            assert_eq!(s.why(render, render), Ok(16 * 9 * 256), "{hash}");
            assert_eq!(s.why(Some((3840, 2160)), render), Err(Refused::Over { scene: true, most: 31 * 17 * 256 }), "{hash}");
            assert_eq!(s.why(render, Some((3840, 2160))), Err(Refused::Over { scene: false, most: 31 * 17 * 256 }), "{hash}");
            assert_eq!(s.why(None, render), Err(Refused::Unknown { scene: true }), "{hash}");
            assert_eq!(s.why(render, None), Err(Refused::Unknown { scene: false }), "{hash}");
            assert_eq!(s.why(render, Some((0, 1088))), Err(Refused::Empty { scene: false }), "{hash}");
        }
        // A traced image decides alone: the scene's size is never the reason.
        let bins = listed("f41afb810c1e29c6").unwrap();
        assert_eq!(bins.why(None, None), Err(Refused::Unknown { scene: false }));
    }
}
