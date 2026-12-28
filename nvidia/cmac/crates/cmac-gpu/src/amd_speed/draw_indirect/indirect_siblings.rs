//! p02-s1 (= p03-s2 = p12-s2, 2026-12-26): indirect dispatches take their program's forced
//! sibling, on an AMD card, behind `CMAC_AMD_INDIRECT_SIBLINGS` (an AMD default since 2026-12-27).
//!
//! The defect [read in code, gate-indirect]: a direct dispatch picks through
//! `draw::inline_bind::pick_dispatch`, which asks `tune::siblings::pick`, so a forced sibling
//! (`CMAC_TUNE_FORCE`, or the AMD default list) is bound there. An indirect dispatch (`draw.rs`'s
//! indirect prepare) called `inline_bind::pick` alone, so it always ran the stock pipeline. The
//! water and lighting programs that reach the card only through indirect dispatches (a53a, 71883e,
//! 982f, 915e, 8bbc) had their forced siblings made at the load and never bound: every forced word
//! judged on them so far compared the stock pipeline with itself.
//!
//! With the switch on, `inline_bind::pick_indirect` asks `tune::siblings::forced_indirect`:
//! - **forced entries only.** A tuned (not forced) entry's ticket, shadow check and duel belong to
//!   the direct path; an indirect dispatch never takes them, and asks nothing of the tuning.
//! - **the layout check** ([`refusal`]): the sibling is bound only where its root signature object,
//!   its stage's user data place, its first-group word (the parts path writes it by the pipeline in
//!   use) and whether it may write buffers (the clamp hoist reads it) are those of the pipeline the
//!   dispatch would bind today. The sibling's maker checks the same and more against the stock
//!   pipeline (`pipeline::abi`); this is the second line, at the dispatch, which also refuses where
//!   today's pipeline is an inline (`CMAC_INLINE_COMPUTE_V2`) sibling with another layout.
//! - **the hooks stay on stock.** Only the bind takes the sibling. The flags, the clamp, the parts,
//!   Ray Reconstruction's reads, the water keep and every measurement read the pipeline of today.
//!
//! Picture: the forced word changes the program's code (exact knobs only, per `tune::forced`); a
//! word that never ran in game runs now, so the "on" flight needs its picture compare (picdiff),
//! and 8bbc's word (the AMD default, 0x08400000) is judged off/on with it.
//!
//! Off (the default, and always on another card): `pick_indirect` returns today's pipeline after
//! three loads (Beer RR, the siblings' `ready`, this switch and the W0 switch); no command, no value
//! changes. With `CMAC_AMD_W0_COUNTERS` on and this switch off, it counts the forced programs seen
//! on indirect dispatches (not bound) for the census line below, and still binds today's pipeline.
//!
//! Black box: `amd.indirect_sibling` (816), once a window of [`super::WINDOW_FRAMES`] frames, and
//! once a forced program at the first window (the census). `aux` = part (bits 0-1: 0 window,
//! 1 census) | frames << 2 (at most 0x1FFF). Window `p` = `[taken in the window, refused in the
//! window, refused by cause (pack16: not made, root, user data, writes buffers), seen with the
//! switch off in the window]`. Census `p` = `[program, direct dispatches that bound it, indirect
//! dispatches seen, indirect dispatches that bound it]`. Meta `amd.indirect_sibling` =
//! `taken T, refused R` since the start.
//!
//! Log lines (tag `INDIRECT_SIBLINGS`): `indirect siblings: taken T, refused R by cause: not made
//! a, root b, user data c, writes buffers d (p02-s1, CMAC_AMD_INDIRECT_SIBLINGS on, F frames)`;
//! census: `forced sibling for <hash>: program seen only on indirect dispatches, not bound (N
//! indirect)` with the switch off, or `forced sibling for <hash>: bound on T of N indirect
//! dispatches, D direct` with it on.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::super::Switch;

/// The switch.
pub static SWITCH: Switch = Switch::new("CMAC_AMD_INDIRECT_SIBLINGS");

/// `amd.indirect_sibling`.
pub const CODE_INDIRECT_SIBLING: u16 = 816;

/// Why an indirect dispatch did not take its forced sibling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cause {
    /// The forced sibling was not made (or the program's slot is the original).
    NotMade = 0,
    /// Another root signature object.
    Root = 1,
    /// Another user data place or first-group word.
    UserData = 2,
    /// One may write buffers and the other not.
    WritesBuffers = 3,
}

/// The causes' names, by [`Cause`] number.
pub const CAUSES: [&str; 4] = ["not made", "root", "user data", "writes buffers"];

/// What an indirect dispatch binds by: the part of a pipeline the sibling must share with today's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The root signature object's address.
    pub root: usize,
    /// The compute stage's user data (root parameter, words).
    pub user_data: Option<(u32, u32)>,
    /// The first-group word (root parameter, dword), `crate::draw`'s `group_base`.
    pub group_base: Option<(u32, u32)>,
    /// It may write buffers (`crate::indirect::PipelineFlags::writes_buffers`).
    pub writes_buffers: bool,
}

/// The first reason `sibling` may not be bound in `today`'s place (pure); `None`: it may.
pub fn refusal(today: &Layout, sibling: &Layout) -> Option<Cause> {
    if today.root != sibling.root {
        Some(Cause::Root)
    } else if today.user_data != sibling.user_data || today.group_base != sibling.group_base {
        Some(Cause::UserData)
    } else if today.writes_buffers != sibling.writes_buffers {
        Some(Cause::WritesBuffers)
    } else {
        None
    }
}

/// Whether the indirect path looks for a forced sibling at all (pure): not Beer RR's, siblings
/// made in the run, and this switch or the W0 counters on. False on the off path.
pub const fn looks(beer: bool, ready: bool, on: bool, counting: bool) -> bool {
    !beer && ready && (on || counting)
}

/// Whether the sibling is bound (pure): the switch on, a sibling made, the layout the same.
pub const fn binds(on: bool, made: bool, same_layout: bool) -> bool {
    on && made && same_layout
}

static TAKEN: AtomicU64 = AtomicU64::new(0);
static REFUSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static SEEN_OFF: AtomicU64 = AtomicU64::new(0);
/// The window's first frame + 1, and the totals at its start ([taken, refused x4, seen off]).
static WINDOW_AT: AtomicU64 = AtomicU64::new(0);
static WINDOW_START: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static CENSUS_DONE: AtomicBool = AtomicBool::new(false);

/// A forced sibling bound on an indirect dispatch.
pub(crate) fn taken() {
    TAKEN.fetch_add(1, Relaxed);
    tick();
}

/// A forced sibling not bound on an indirect dispatch, the switch on.
pub(crate) fn refused(cause: Cause) {
    REFUSED[cause as usize].fetch_add(1, Relaxed);
    tick();
}

/// A forced program seen on an indirect dispatch with the switch off (W0 counters on).
pub(crate) fn seen_off() {
    SEEN_OFF.fetch_add(1, Relaxed);
    tick();
}

fn totals() -> [u64; 6] {
    [
        TAKEN.load(Relaxed),
        REFUSED[0].load(Relaxed),
        REFUSED[1].load(Relaxed),
        REFUSED[2].load(Relaxed),
        REFUSED[3].load(Relaxed),
        SEEN_OFF.load(Relaxed),
    ]
}

fn tick() {
    let now = crate::frame::current();
    let at = WINDOW_AT.load(Relaxed);
    if at == 0 {
        let _ = WINDOW_AT.compare_exchange(0, now + 1, Relaxed, Relaxed);
        return;
    }
    let frames = now.saturating_sub(at - 1);
    if frames >= super::WINDOW_FRAMES && WINDOW_AT.compare_exchange(at, now + 1, Relaxed, Relaxed).is_ok() {
        let all = totals();
        let window: [u64; 6] = std::array::from_fn(|i| all[i] - WINDOW_START[i].swap(all[i], Relaxed));
        report(frames, window, all);
    }
}

/// The window's line (`w`: [taken, refused by cause x4, seen off]).
pub fn line(frames: u64, w: [u64; 6], on: bool) -> String {
    let refused: u64 = w[1..5].iter().sum();
    let causes = CAUSES.iter().zip(&w[1..5]).map(|(c, n)| format!("{c} {n}")).collect::<Vec<_>>().join(", ");
    let off = if on { String::new() } else { format!(", seen with the switch off {}", w[5]) };
    format!(
        "indirect siblings: taken {}, refused {refused} by cause: {causes}{off} (p02-s1, CMAC_AMD_INDIRECT_SIBLINGS {}, {frames} frames)",
        w[0],
        if on { "on" } else { "off" },
    )
}

/// The window's event: `aux` and `p`.
pub fn event(frames: u64, w: [u64; 6]) -> (u16, [u64; 4]) {
    let refused: u64 = w[1..5].iter().sum();
    (aux(0, frames), [w[0], refused, crate::cutdiag::pack16([w[1], w[2], w[3], w[4]]), w[5]])
}

/// `aux`: part in bits 0-1, frames above.
pub fn aux(part: u16, frames: u64) -> u16 {
    (part & 3) | ((frames.min(0x1FFF) as u16) << 2)
}

/// One census line (`row`: program, direct, indirect seen, indirect taken).
pub fn census_line((program, direct, seen, taken): (u64, u64, u64, u64), on: bool) -> Option<String> {
    if on {
        (seen > 0).then(|| format!("forced sibling for {program:016x}: bound on {taken} of {seen} indirect dispatches, {direct} direct"))
    } else {
        (seen > 0 && direct == 0)
            .then(|| format!("forced sibling for {program:016x}: program seen only on indirect dispatches, not bound ({seen} indirect)"))
    }
}

fn report(frames: u64, window: [u64; 6], total: [u64; 6]) {
    let on = SWITCH.on();
    crate::overlay::record::logged("INDIRECT_SIBLINGS", line(frames, window, on));
    let bb = mudskipper_blackbox::running();
    if bb {
        let (aux, p) = event(frames, window);
        super::super::event(CODE_INDIRECT_SIBLING, aux, p);
        let refused: u64 = total[1..5].iter().sum();
        mudskipper_blackbox::set_meta("amd.indirect_sibling", &format!("taken {}, refused {refused}", total[0]));
    }
    if !CENSUS_DONE.swap(true, Relaxed) {
        for row in crate::tune::siblings::forced_census() {
            if let Some(l) = census_line(row, on) {
                crate::overlay::record::logged("INDIRECT_SIBLINGS", l);
            }
            if bb {
                super::super::event(CODE_INDIRECT_SIBLING, aux(1, frames), [row.0, row.1, row.2, row.3]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lay() -> Layout {
        Layout { root: 0x1000, user_data: Some((2, 12)), group_base: Some((2, 5)), writes_buffers: true }
    }

    #[test]
    fn only_the_same_layout_binds() {
        let a = lay();
        assert_eq!(refusal(&a, &a), None);
        assert_eq!(refusal(&a, &Layout { root: 0x2000, ..a }), Some(Cause::Root));
        assert_eq!(refusal(&a, &Layout { user_data: Some((3, 12)), ..a }), Some(Cause::UserData));
        assert_eq!(refusal(&a, &Layout { group_base: None, ..a }), Some(Cause::UserData));
        assert_eq!(refusal(&a, &Layout { writes_buffers: false, ..a }), Some(Cause::WritesBuffers));
        // The root comes first.
        assert_eq!(refusal(&a, &Layout { root: 1, writes_buffers: false, ..a }), Some(Cause::Root));
        assert!(binds(true, true, true));
        assert!(!binds(true, false, true));
        assert!(!binds(true, true, false));
    }

    #[test]
    fn off_another_card_the_indirect_path_is_unchanged() {
        // NVIDIA (any other card): the switch reads off, so `pick_indirect` returns today's
        // pipeline (nothing bound in its place, nothing asked of the tuning). Unset on an AMD card it
        // is on: the AMD defaults table (2026-12-27).
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                assert_eq!(SWITCH.on(), amd, "CMAC_AMD_INDIRECT_SIBLINGS is never set in tests");
                assert!(!super::super::super::w0::on(), "CMAC_AMD_W0_COUNTERS is never set in tests");
            });
        }
        for beer in [false, true] {
            for ready in [false, true] {
                for made in [false, true] {
                    for same in [false, true] {
                        assert!(!looks(beer, ready, false, false), "off: no look");
                        assert!(!binds(false, made, same), "off: nothing bound");
                    }
                }
            }
        }
        assert!(!looks(true, true, true, true), "Beer RR's programs are never tuned");
        assert!(!looks(false, false, true, true), "no sibling made: no look");
        assert!(looks(false, true, true, false));
        assert!(looks(false, true, false, true), "the W0 census looks, binds nothing");
    }

    #[test]
    fn the_lines_say_what_was_taken() {
        assert_eq!(
            line(300, [300, 0, 0, 2, 0, 0], true),
            "indirect siblings: taken 300, refused 2 by cause: not made 0, root 0, user data 2, writes buffers 0 (p02-s1, CMAC_AMD_INDIRECT_SIBLINGS on, 300 frames)"
        );
        assert!(line(300, [0, 0, 0, 0, 0, 600], false).contains("seen with the switch off 600"));
        assert_eq!(event(300, [300, 1, 0, 2, 0, 0]), (1200, [300, 3, (1 << 48) | 2 << 16, 0]));
        assert_eq!(aux(1, 300), 1201);
        assert_eq!(
            census_line((0x8bbcbda6008eaa37, 0, 300, 0), false).as_deref(),
            Some("forced sibling for 8bbcbda6008eaa37: program seen only on indirect dispatches, not bound (300 indirect)")
        );
        assert_eq!(census_line((1, 5, 300, 0), false), None, "a program with direct dispatches is not 'only indirect'");
        assert_eq!(
            census_line((1, 5, 300, 300), true).as_deref(),
            Some("forced sibling for 0000000000000001: bound on 300 of 300 indirect dispatches, 5 direct")
        );
        assert!(super::super::super::plan_code(CODE_INDIRECT_SIBLING));
    }
}
