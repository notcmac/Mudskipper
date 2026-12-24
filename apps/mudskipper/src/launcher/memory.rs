//! How much of the graphics card's memory the game should take on this PC,
//! and what to choose so it does (added 2026-12-06).
//!
//! The case: an RTX 4060 of 8 GB (i7-13700KF, 32 GB). Windows gave the game
//! 7.2 GB at the start and 6.3 GB once the run was going (what the desktop
//! and other programs hold is taken off); with ray tracing on, cmac held
//! 6.4 to 6.8 GB (107%), Windows moved the excess to the PC's memory, the
//! game ran at 16 to 20 fps for six minutes with textures loading late,
//! and then stopped. The user asked that 8 GB cards keep to 80 to 85% of
//! what they are given, that players be told what to set for their PC, on
//! AMD cards as on NVIDIA's, and for ray tracing levels.
//!
//! [`plan`] works it out before play: what Windows will give a game (the
//! card less a tenth, less what other programs hold), the aim of 85% of
//! that, what the game needs at the chosen output, ray tracing and frame
//! generation, and from those the texture budget and the highest ray
//! tracing level that fit. Advice on both engines since 2026-12-08: until
//! then on NVIDIA (cmac) the launcher set the texture budget itself on cards
//! under 10.5 GB (`cmac::stream_budget`) and cmac's guard held the use under
//! 85% while playing (`cmac_gpu::cardmem::guard`); both were taken out at
//! the user's word ("remove the card safety feature and the tier system,
//! looks like it might starve game and ruin textures").
//!
//! The figures are from play logs, rounded up: cmac at 1080p with DLSS
//! Quality and ray tracing held 6.4 to 6.8 GB with a texture budget of
//! 2.5 GB, so about 3.6 GB besides the textures and 0.8 GB of it ray
//! tracing's; an RX 9070 XT at 4K on Mudskipper held 11 to 12 GB.
//!
//! Measured again on 2026-12-24 with today's engine, an RTX 5070 Ti taken
//! for a card of 7,956 MB (`CMAC_CARD_LIKE_MB`; no real 8 GB card), a city
//! flight with DLSS Balanced and rays Low: besides the textures 4,134 MB at
//! 1080p and 4,477 MB at 1440p, on the Series S profile 3,480 MB at 1080p;
//! without rays there 230 MB less. The render targets share their memory on
//! such a card now, and rays no longer have to go for the textures. Ray
//! Reconstruction is not counted: it took about 0.6 GB more at 1080p.

use super::choices::{Choices, RT_LEVELS};

/// The share of the card Windows gives a game: about nine tenths (the RTX
/// 4060's 7,956 MB gave a budget of 7,188 MB at the start, 90.3%).
const WINDOWS_SHARE: u64 = 90;
/// The aim, in hundredths of what Windows gives (the user: 80 to 85%).
pub(super) const AIM_PERCENT: u64 = 85;
/// What the desktop takes besides the named programs (its compositor is
/// not named to other programs; 0.5 to 1 GB seen).
const DESKTOP_MB: u64 = 400;

/// The least texture budget worth playing with (MB): below it the game's
/// textures are too coarse, and ray tracing is the one to give up.
pub(super) const LEAST_TEXTURES_MB: u64 = 1_500;
/// The game's own texture budget (MB, cmac's log: "lowered from 6236 MB").
pub(super) const GAME_TEXTURES_MB: u64 = 6_236;

/// What was worked out for the choices on this PC (MB throughout).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub card_mb: u64,
    /// Held by other programs (named ones of 256 MB or more).
    pub others_mb: u64,
    /// About what Windows will give the game.
    pub usable_mb: u64,
    /// [`AIM_PERCENT`] of [`Plan::usable_mb`].
    pub aim_mb: u64,
    /// What the game needs besides its textures at the choices (cmac), or
    /// all it needs (Mudskipper).
    pub need_mb: u64,
    /// Cmac: the texture budget that keeps it at the aim (at least
    /// [`LEAST_TEXTURES_MB`], at most the game's own). Mudskipper: `None`.
    pub textures_mb: Option<u64>,
    /// The highest of [`RT_LEVELS`] that fits at the chosen output (0: Off).
    pub rt_fits: usize,
    /// Whether the choices fit the aim as they are.
    pub fits: bool,
}

/// Lines of the output (`OUTPUTS`), 4K for the game's own.
fn lines(output: usize) -> u32 {
    super::outputs::lines(output)
}

/// Cmac's need besides the streamed textures at `lines` of output, on the
/// Series S profile or not, with ray tracing at `rt` (an index of
/// [`RT_LEVELS`]) and frame generation. (The module's figures of 2026-12-24;
/// 4K is that of the play logs before them.)
fn cmac_need(lines: u32, series_s: bool, rt: usize, framegen: bool) -> u64 {
    let base = match lines {
        2160.. => 5_000,
        1440.. => 4_200,
        _ => 3_900,
    } - if series_s { 550 } else { 0 };
    // Ray tracing's structures and pools: the scene's, about the same at
    // every level (a level sets the rays, not what they are traced in).
    let rays = if rt > 0 { 300 } else { 0 };
    let generated = match (framegen, lines) {
        (false, _) => 0,
        (true, 2160..) => 800,
        (true, 1440..) => 450,
        (true, _) => 300,
    };
    base + rays + generated
}

/// What DLSS 5 takes at `lines` of output as chosen in `c` (MB), 0 where it
/// is off or cannot run: 260 MB and 160 MB for each 1920x1080 picture it
/// works on, for every pass, and one more picture between passes. vodka's
/// figures (skuza-oss/vodka, v0.9.0, GPL-3.0-or-later,
/// `launcher/src/vram-model.json` and `budget.ts`), not measured here.
fn neural_need(c: &Choices, lines: u32) -> u64 {
    const FULL_HD: u64 = 1920 * 1080;
    // (The part of each side the model works at, `choices::NEURAL`.)
    let part: u64 = match c.neural {
        1 => 100,
        2 => 75,
        3 => 50,
        4 => 25,
        _ => return 0,
    };
    if !c.uses_dlss() || c.fsr == 0 {
        return 0;
    }
    let lines = u64::from(lines);
    let work = lines * lines * 16 / 9 * part * part / 10_000;
    // (`choices::NEURAL_ROWS`' first row: 1x, 2x, 3x.)
    let passes = c.neural_more[0].min(2) as u64 + 1;
    let between = if passes > 1 { (work * 4).div_ceil(1 << 20) } else { 0 };
    passes * (260 + 160 * work / FULL_HD) + between
}


/// The plan for choices `c` on a card of `card_mb` with `others_mb` held by
/// other programs.
pub(super) fn plan(c: &Choices, card_mb: u64, others_mb: u64) -> Plan {
    let usable_mb = (card_mb * WINDOWS_SHARE / 100).saturating_sub(others_mb + DESKTOP_MB);
    let aim_mb = usable_mb * AIM_PERCENT / 100;
    let lines = lines(c.output_in_effect());
    let framegen = c.framegen && c.fsr != 0;
    let rt = if c.ray_tracing { c.rt_level.max(1) } else { 0 };
    // (DLSS 5 since 2026-12-22: the plan did not count it.)
    let neural = neural_need(c, lines);
    let need_mb = cmac_need(lines, c.series_s, rt, framegen) + neural;
    let room = aim_mb.saturating_sub(need_mb);
    let textures_mb = Some((room / 100 * 100).clamp(LEAST_TEXTURES_MB, GAME_TEXTURES_MB));
    let rays_fit = aim_mb.saturating_sub(cmac_need(lines, c.series_s, 1, framegen) + neural) >= LEAST_TEXTURES_MB;
    let rt_fits = if rays_fit { RT_LEVELS.len() - 1 } else { 0 };
    Plan { card_mb, others_mb, usable_mb, aim_mb, need_mb, textures_mb, rt_fits, fits: room >= LEAST_TEXTURES_MB }
}

/// The plan for `c` on this PC's card, with what other programs hold now
/// (`users`: `mudskipper_gpu::card_users`). `None` without a card.
pub(super) fn this_pc(c: &Choices, users: &[(String, u64)]) -> Option<Plan> {
    let card_mb = crate::launcher::pc::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20)?;
    Some(plan(c, card_mb, others(users)))
}

/// The programs holding the card's memory now (`mudskipper_hle::card_users`),
/// any reading larger than the card itself left out. Added 2026-12-08: a
/// friend's RTX 5080 (16 GB) listed "NVIDIA Overlay.exe 129373 MB", so the
/// doctor said the game had 0 GB, told him to turn ray tracing off and to
/// close a program holding 126 GB of a 16 GB card. A reading past the card
/// is the system's counter gone wrong, not memory anyone holds.
pub(super) fn card_users() -> Option<Vec<(String, u64)>> {
    let card = crate::launcher::pc::pc().card.as_ref().map(|&(_, _, bytes)| bytes);
    crate::launcher::pc::card_users().map(|users| believable(users, card))
}

/// Of `users`, those whose reading fits a card of `card` bytes (all where
/// the card's size is not known).
fn believable(users: Vec<(String, u64)>, card: Option<u64>) -> Vec<(String, u64)> {
    match card.filter(|&c| c > 0) {
        Some(card) => users.into_iter().filter(|(_, bytes)| *bytes <= card).collect(),
        None => users,
    }
}
/// What other programs hold of the card (MB): named ones of 256 MB or more,
/// not the game's own engines (as `doctor::sharing` counts them).
pub(super) fn others(users: &[(String, u64)]) -> u64 {
    let ours = |who: &str| ["cmac.exe", "mudskipper.exe"].iter().any(|o| who.eq_ignore_ascii_case(o));
    users
        .iter()
        .filter(|(who, bytes)| *bytes >= 256 << 20 && !who.starts_with("pid ") && !ours(who))
        .map(|(_, bytes)| bytes >> 20)
        .sum()
}

/// "Trim to fit" (2026-12-19, vodka 0.8.0's VRAM estimator,
/// launcher/src/vram-fit.ts, skuza-oss/vodka, GPL-3.0-or-later): `c` with
/// the fewest steps down that bring the plan on a card of `card_mb` under
/// the aim: first DLSS 5 off, an extra on top of the game's own picture
/// (2026-12-22, vodka v0.9.0's 03d4372, #5226: extras go before the main
/// settings), then ray tracing off, then the output a size down. `None` where
/// it fits already or nothing left to take off helps (the advice then says
/// what else to do). Frame generation stays as it is (2026-12-22, the owner:
/// it stays on; Trim turned it off before it lowered the output).
///
/// Of vodka's other extras none is here: Ray Reconstruction is left alone at
/// the owner's word, and Frame Warp is no choice of this launcher's.
pub(super) fn trim(c: &Choices, card_mb: u64) -> Option<Choices> {
    if plan(c, card_mb, 0).fits {
        return None;
    }
    let mut t = c.clone();
    let steps: [fn(&mut Choices) -> bool; 3] = [
        // (Only where the plan counts it: where it cannot run, its choice
        // takes nothing and stays.)
        |t| neural_need(t, lines(t.output_in_effect())) > 0 && std::mem::replace(&mut t.neural, 0) != 0,
        |t| std::mem::replace(&mut t.ray_tracing, false) && {
            t.rt_level = 0;
            true
        },
        |t| {
            let now = t.output_in_effect();
            let down = super::outputs::a_step_down(now);
            let moved = down != now;
            if moved {
                t.output = down;
            }
            moved
        },
    ];
    for step in steps {
        // (The output may step down more than once.)
        while step(&mut t) {
            if plan(&t, card_mb, 0).fits {
                return Some(t);
            }
        }
    }
    None
}

/// GB with one decimal.
pub(super) fn gb(mb: u64) -> String {
    format!("{:.1} GB", mb as f64 / 1024.0)
}

/// The plan in words: what this PC gives the game and what to set, for the
/// pre-play check, the doctor and the run's output.
pub(super) fn advice(c: &Choices, p: &Plan) -> String {
    let mut s = format!(
        "Your {} card gives a game about {} (Windows keeps some, other programs hold {}); the game should stay \
         under {AIM_PERCENT}% of that, {}. ",
        gb(p.card_mb),
        gb(p.usable_mb),
        gb(p.others_mb),
        gb(p.aim_mb)
    );
    let rt = RT_LEVELS[p.rt_fits.min(RT_LEVELS.len() - 1)].1;
    match p.textures_mb {
        // Advice only since 2026-12-08: the launcher no longer sets the
        // texture budget and cmac no longer steps textures down by itself
        // (the card safety feature, taken out at the user's word: it starved
        // an 8 GB card's textures). The game streams by its own budget.
        Some(textures) => s.push_str(&format!(
            "Recommended here: ray tracing {rt}{}; about {} is left for textures. If the game stutters or runs out \
             of card memory, lower Texture detail in the game's F10 menu or choose a lower output.",
            if p.rt_fits == 0 && c.ray_tracing { " (it does not fit with the output chosen)" } else { "" },
            gb(textures)
        )),
        None => s.push_str(&format!(
            "At this output the game wants about {}. Recommended here: ray tracing {rt}{}",
            gb(p.need_mb),
            if p.fits { "." } else { ", and a lower output or Game graphics Low; close other programs that use the card." }
        )),
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::choices::Maker;

    fn nvidia(output: usize, rt_level: usize) -> Choices {
        Choices { maker: Maker::NvidiaRtx, output, ray_tracing: rt_level > 0, rt_level, framegen: false, ..Choices::default() }
    }

    #[test]
    fn an_8_gb_card_at_1080p_fits_with_ray_tracing() {
        // The friend's RTX 4060: 7,956 MB, nothing else holding it.
        let off = plan(&nvidia(1, 0), 7_956, 0);
        assert_eq!(off.usable_mb, 7_160 - 400);
        assert_eq!(off.aim_mb, 6_760 * 85 / 100);
        assert!(off.fits, "{off:?}");
        assert_eq!(off.textures_mb, Some(1_800));
        // (Until 2026-12-24 rays did not fit there.)
        let on = plan(&nvidia(1, 3), 7_956, 0);
        assert!(on.fits && on.rt_fits == 3 && on.textures_mb == Some(LEAST_TEXTURES_MB), "{on:?}");
        // The Series S profile leaves the textures more, with frame generation too.
        let small = |framegen| Choices { series_s: true, framegen, fsr: 1, ..nvidia(1, 1) };
        assert_eq!([false, true].map(|f| plan(&small(f), 7_956, 0).textures_mb), [Some(2_000), Some(1_700)]);
        // At 1440p on Series X they do not, nor on a card of 6 GB.
        for (c, card) in [(nvidia(2, 1), 7_956), (small(false), 5_955)] {
            let p = plan(&c, card, 0);
            assert!(!p.fits && p.rt_fits == 0, "{p:?}");
            assert!(advice(&c, &p).contains("ray tracing Off (it does not fit"));
        }
    }

    #[test]
    fn a_16_gb_card_fits_ray_tracing_at_4k() {
        let p = plan(&nvidia(3, 3), 16_303, 0);
        assert!(p.fits && p.rt_fits == 3, "{p:?}");
        assert!(p.textures_mb.unwrap() >= 5_000);
    }

    #[test]
    fn other_programs_come_off_what_the_game_is_given() {
        let users = [("Discord.exe".to_owned(), 5u64 << 30), ("pid 1460".to_owned(), 1 << 30), ("cmac.exe".to_owned(), 6 << 30)];
        assert_eq!(others(&users), 5_120);
        // A reading past the card is dropped (2026-12-08, "NVIDIA Overlay.exe 129373 MB" on 16 GB).
        let odd = vec![("NVIDIA Overlay.exe".to_owned(), 129_373u64 << 20), ("Discord.exe".to_owned(), 850u64 << 20)];
        assert_eq!(believable(odd.clone(), Some(16_303u64 << 20)), vec![("Discord.exe".to_owned(), 850u64 << 20)]);
        assert_eq!(believable(odd.clone(), None), odd);
        let p = plan(&nvidia(1, 0), 16_303, others(&users));
        assert_eq!(p.usable_mb, 16_303 * 90 / 100 - 5_120 - 400);
    }

    #[test]
    fn trim_takes_off_the_least_that_fits() {
        // The RTX 4060 with ray tracing and frame generation at 1080p: ray tracing goes, nothing else.
        let c = Choices { framegen: true, fsr: 1, ..nvidia(1, 3) };
        let t = trim(&c, 7_956).expect("a trim fits");
        assert!(!t.ray_tracing && t.framegen && t.output == 1, "{t:?}");
        assert!(trim(&t, 7_956).is_none(), "fits already");
        // 4K with nothing else to take off: the output comes down.
        let t = trim(&nvidia(3, 0), 8_000).expect("a smaller output fits");
        assert!(t.output == 2 && plan(&t, 8_000, 0).fits, "{t:?}");
        // Frame generation stays on where the output has to come down.
        let t = trim(&Choices { framegen: true, fsr: 1, ..nvidia(3, 0) }, 8_000).expect("a smaller output fits");
        assert!(t.framegen && t.output < 3 && plan(&t, 8_000, 0).fits, "{t:?}");
        // An AMD card of 8 GB at 1080p: nothing left to take off.
        let amd = Choices { maker: Maker::Amd, output: 1, ray_tracing: false, ..Choices::default() };
        assert!(trim(&amd, 8_176).is_none(), "nothing helps: told, not changed");
    }

    /// 2026-12-22 (vodka v0.9.0, 03d4372): DLSS 5 goes before ray tracing,
    /// and alone where that is enough.
    #[test]
    fn trim_turns_dlss_5_off_before_the_games_own_settings() {
        let dlss5 = |c: Choices| Choices { dlss: true, fsr: 1, neural: 1, ..c };
        // 8 GB at 1080p fits without it (1,500 MB for textures), not with it
        // at three passes; ray tracing off already.
        let c = Choices { neural_more: [2, 0, 0, 0, 0, 0, 0, 0], framegen: true, ..dlss5(nvidia(1, 0)) };
        assert_eq!(neural_need(&c, 1080), 3 * 420 + 8);
        assert!(!plan(&c, 7_956, 0).fits);
        let t = trim(&c, 7_956).expect("a trim fits");
        assert!(t == Choices { neural: 0, ..c.clone() }, "nothing else: {t:?}");
        // With ray tracing on, both go, frame generation and the output stay.
        let t = trim(&dlss5(Choices { framegen: true, ..nvidia(1, 3) }), 7_956).expect("a trim fits");
        assert!(t.neural == 0 && !t.ray_tracing && t.framegen && t.output == 1, "{t:?}");
        // A smaller model takes less, and where it cannot run nothing.
        assert_eq!(neural_need(&Choices { neural: 3, ..dlss5(nvidia(3, 0)) }, 2160), 420, "half of each side of 4K is 1080p");
        assert_eq!(neural_need(&Choices { dlss: false, ..c.clone() }, 1080), 0);
        assert_eq!(neural_need(&Choices { maker: Maker::Amd, ..c }, 1080), 0);
    }

    /// 2026-12-22. An AMD card gets cmac's plan, as any card cmac plays
    /// (one engine for both makers); Mudskipper's, told and not set, went.
    #[test]
    fn an_amd_card_gets_cmacs_plan() {
        let c = Choices { maker: Maker::Amd, output: 1, ray_tracing: false, ..Choices::default() };
        let p = plan(&c, 8_176, 0);
        assert_eq!(p, plan(&Choices { maker: Maker::Other, ..c.clone() }, 8_176, 0));
        assert!(p.textures_mb.is_some() && p.fits, "{p:?}");
        let big = plan(&Choices { output: 3, ..c }, 24_560, 0);
        assert!(big.fits && big.rt_fits == 3, "{big:?}");
    }
}
