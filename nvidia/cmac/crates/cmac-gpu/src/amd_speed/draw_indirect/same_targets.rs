//! p08-s4 (2026-12-26): a title target set that gives the host list exactly what it has is left
//! out, on an AMD card, behind `CMAC_AMD_SKIP_SAME_TARGETS` (off by default).
//!
//! What [read in code]: `crate::draw`'s `set_targets` (the title's `OMSetRenderTargets`) makes host
//! views of the targets and sets them on the host list at once (`targets_viewed`), with no check
//! that the list has them already. With the switch on, [`Same`] keeps, per title recording, every
//! word that decides what the host list is given: the host list's number, the epoch of target sets
//! of ours ([`super::own_targets_set`]), and for each target and the depth target every byte of the
//! title's view record (`RtvRecord`: its resource and full view description) with the host texture
//! it names. A set whose words are all those of the last set made on the list is left out; every
//! other set is made and remembered. Only the host call is left out: the state's own bookkeeping
//! (targets, depth state, twin dirtiness, card-zone keys, Ray Reconstruction's G-buffer note) runs
//! as before, so nothing else sees a difference.
//!
//! When the list is known to hold other targets, the next set is always made:
//! - `State::set_again` (a new host list after a cut, after NGX/FSR/sharpen or any foreign work,
//!   after the depth plane's twin pass) forgets first, so it always sets;
//! - `State::settle_inherited` and `set_again`'s set of no targets forget, and bump the epoch;
//! - the twin pass (`HostList::twin_out`, host.rs) bumps the epoch through p08-s2's hook request
//!   (`research/speed-plan/exec/hooks/draw-indirect.md`). Until that hook is applied the pass is
//!   still safe: it raises `pass_state`, and the next draw or dispatch calls `set_again`, which sets
//!   the title's targets for real before anything is drawn.
//! - a new recording (`State::clear`) knows nothing.
//!
//! Picture: D3D12 reads the views at the call, so a left-out set leaves the very same views bound;
//! no picture change is expected (judged by picdiff, must be identical). What it saves is the
//! driver's per-call target work: 0-0.10 ms a frame, only if p08-s2 counts ≥300 identical sets a
//! frame [estimate, PLAN.md p08-s4].
//!
//! Off (the default, and always on another card): `targets_viewed` reads [`SWITCH`] once (one
//! atomic load) and does what it did: every set made, no word kept, nothing counted, no line, no
//! event. `forget` only clears a flag no off path reads.
//!
//! Black box: `amd.same_targets` (815), once a window of [`super::WINDOW_FRAMES`] frames;
//! `aux` = the window's frames (at most 0x7FFF); `p` = `[sets ×10 a frame, left out ×10 a frame,
//! sets since the start, left out since the start]`; and the meta `amd.same_targets_skipped` (left
//! out since the start). Log line (tag `SAME_TARGETS`): `target re-sets (p08-s4,
//! CMAC_AMD_SKIP_SAME_TARGETS): N skipped of M a frame over F frames`.
//!
//! Not changed: the diagnostics pass counter (`crate::passes`, its `OMSetRenderTargets` hook) sees
//! fewer calls with the switch on; it counts calls, not passes drawn.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::super::Switch;

/// The switch.
pub static SWITCH: Switch = Switch::new("CMAC_AMD_SKIP_SAME_TARGETS");

/// `amd.same_targets`.
pub const CODE_SAME_TARGETS: u16 = 815;

/// Whether a set is left out (pure): the switch on, the list's last set known, and every word the same.
pub const fn leave_out(on: bool, known: bool, same: bool) -> bool {
    on && known && same
}

/// What a title recording last gave its host list, for [`SWITCH`] (in `crate::draw`'s `State`,
/// cleared with it). Untouched while the switch is off.
#[derive(Debug, Default)]
pub(crate) struct Same {
    /// The words of the last set made on the host list.
    last: Vec<u64>,
    /// Whether `last` is what the host list has.
    known: bool,
    /// The words of the set being made.
    now: Vec<u64>,
}

/// Every byte of a view record (`RtvRecord` is 40 bytes of plain words, checked in the parent).
fn record_words(r: &crate::descriptor::RtvRecord) -> [u64; 5] {
    // SAFETY: a live, initialized `repr(C)` value of 40 bytes with no padding, read as words.
    unsafe { std::ptr::from_ref(r).cast::<[u64; 5]>().read_unaligned() }
}

impl Same {
    /// The host list holds something other than the last set (a set of ours, a new host list).
    pub(crate) fn forget(&mut self) {
        self.known = false;
    }

    /// A new recording: nothing known (the vectors keep their room).
    pub(crate) fn clear(&mut self) {
        self.last.clear();
        self.now.clear();
        self.known = false;
    }

    /// A set begins on the host list numbered `list` (`HostList::id`), at the own-set epoch now.
    pub(crate) fn begin(&mut self, list: u64) {
        self.begin_at(list, super::OWN_TARGETS.load(Relaxed));
    }

    /// [`Self::begin`] at own-set epoch `epoch`.
    fn begin_at(&mut self, list: u64, epoch: u64) {
        self.now.clear();
        self.now.push(list);
        self.now.push(epoch);
    }

    /// A target (or the depth target) and the host texture it names (0: none).
    pub(crate) fn target(&mut self, record: &crate::descriptor::RtvRecord, host: usize) {
        self.now.extend_from_slice(&record_words(record));
        self.now.push(host as u64);
    }

    /// The colour targets end (`views`: the host views made) and the depth target follows (`None`: none).
    pub(crate) fn depth(&mut self, views: usize, depth: Option<(&crate::descriptor::RtvRecord, usize)>) {
        self.now.push(u64::MAX - views as u64);
        match depth {
            Some((record, host)) => {
                self.now.push(1);
                self.target(record, host);
            }
            None => self.now.push(0),
        }
    }

    /// Whether the set begun is left out: what the host list has already. Otherwise it is made,
    /// and remembered. Counted (the switch is on when this is called).
    pub(crate) fn decide(&mut self) -> bool {
        let out = leave_out(true, self.known, self.now == self.last);
        if !out {
            std::mem::swap(&mut self.last, &mut self.now);
            self.known = true;
        }
        SETS.fetch_add(1, Relaxed);
        if out {
            SKIPPED.fetch_add(1, Relaxed);
        }
        tick();
        out
    }
}

/// Title target sets with the switch on, and those left out, since the start.
static SETS: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
/// The window's first frame + 1 and the totals at its start.
static WINDOW_AT: AtomicU64 = AtomicU64::new(0);
static WINDOW_SETS: AtomicU64 = AtomicU64::new(0);
static WINDOW_SKIPPED: AtomicU64 = AtomicU64::new(0);

fn tick() {
    let now = crate::frame::current();
    let at = WINDOW_AT.load(Relaxed);
    if at == 0 {
        let _ = WINDOW_AT.compare_exchange(0, now + 1, Relaxed, Relaxed);
        return;
    }
    let frames = now.saturating_sub(at - 1);
    if frames >= super::WINDOW_FRAMES && WINDOW_AT.compare_exchange(at, now + 1, Relaxed, Relaxed).is_ok() {
        let (sets, skipped) = (SETS.load(Relaxed), SKIPPED.load(Relaxed));
        let window = (sets - WINDOW_SETS.swap(sets, Relaxed), skipped - WINDOW_SKIPPED.swap(skipped, Relaxed));
        report(frames, window, (sets, skipped));
    }
}

/// The window's line.
pub fn line(frames: u64, (sets, skipped): (u64, u64)) -> String {
    let f = frames.max(1) as f64;
    format!(
        "target re-sets (p08-s4, CMAC_AMD_SKIP_SAME_TARGETS): {:.1} skipped of {:.1} a frame over {frames} frames",
        skipped as f64 / f,
        sets as f64 / f,
    )
}

/// The window's event: `aux` and `p`.
pub fn event(frames: u64, (sets, skipped): (u64, u64), total: (u64, u64)) -> (u16, [u64; 4]) {
    let x10 = crate::cutdiag::x10;
    (frames.min(0x7FFF) as u16, [x10(sets, frames), x10(skipped, frames), total.0, total.1])
}

fn report(frames: u64, window: (u64, u64), total: (u64, u64)) {
    crate::overlay::record::logged("SAME_TARGETS", line(frames, window));
    if mudskipper_blackbox::running() {
        let (aux, p) = event(frames, window, total);
        super::super::event(CODE_SAME_TARGETS, aux, p);
        mudskipper_blackbox::set_meta("amd.same_targets_skipped", &total.1.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(words: [u64; 5]) -> crate::descriptor::RtvRecord {
        // SAFETY: `RtvRecord` is 40 bytes of plain words (any bits are a value).
        unsafe { std::mem::transmute::<[u64; 5], crate::descriptor::RtvRecord>(words) }
    }

    fn set(s: &mut Same, list: u64, targets: &[([u64; 5], usize)], depth: Option<([u64; 5], usize)>) -> bool {
        set_at(s, list, 0, targets, depth)
    }

    fn set_at(s: &mut Same, list: u64, epoch: u64, targets: &[([u64; 5], usize)], depth: Option<([u64; 5], usize)>) -> bool {
        s.begin_at(list, epoch);
        for &(w, h) in targets {
            s.target(&rec(w), h);
        }
        let d = depth.map(|(w, h)| (rec(w), h));
        s.depth(targets.len(), d.as_ref().map(|(r, h)| (r, *h)));
        s.decide()
    }

    #[test]
    fn only_a_set_the_list_has_is_left_out() {
        let a = [1, 2, 3, 4, 5];
        let mut s = Same::default();
        assert!(!set(&mut s, 7, &[(a, 10)], None), "the first set of a recording is made");
        assert!(set(&mut s, 7, &[(a, 10)], None), "the same set again is left out");
        let mut b = a;
        b[4] = 6;
        assert!(!set(&mut s, 7, &[(b, 10)], None), "another view description is made");
        assert!(!set(&mut s, 7, &[(a, 10)], None), "and back is made");
        assert!(!set(&mut s, 7, &[(a, 11)], None), "another host texture is made");
        assert!(!set(&mut s, 8, &[(a, 11)], None), "another host list is made");
        assert!(!set(&mut s, 8, &[(a, 11)], Some((a, 12))), "a depth target added is made");
        assert!(set(&mut s, 8, &[(a, 11)], Some((a, 12))));
        assert!(!set(&mut s, 8, &[(a, 11), (a, 11)], Some((a, 12))), "another target count is made");
        assert!(!set(&mut s, 8, &[(a, 11)], Some((a, 12))));
        s.forget();
        assert!(!set(&mut s, 8, &[(a, 11)], Some((a, 12))), "after a set of ours it is made");
        assert!(set(&mut s, 8, &[(a, 11)], Some((a, 12))));
        assert!(!set_at(&mut s, 8, 1, &[(a, 11)], Some((a, 12))), "after the own-set epoch moves it is made");
        assert!(set_at(&mut s, 8, 1, &[(a, 11)], Some((a, 12))));
        s.clear();
        assert!(!set(&mut s, 8, &[(a, 11)], Some((a, 12))), "a new recording knows nothing");
        // A colour target is not taken for a depth target (the count word sits between them).
        assert!(!set(&mut s, 9, &[], Some((a, 12))));
        assert!(!set(&mut s, 9, &[(a, 12)], None));
    }

    #[test]
    fn off_another_card_every_set_is_made() {
        // NVIDIA (any other card) and the unset switch: `targets_viewed` reads the switch, finds it
        // off and makes every set as before; the rule never leaves one out.
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                assert!(!SWITCH.on(), "CMAC_AMD_SKIP_SAME_TARGETS is never set in tests");
            });
        }
        for known in [false, true] {
            for same in [false, true] {
                assert!(!leave_out(false, known, same));
            }
        }
        assert!(leave_out(true, true, true));
        assert!(!leave_out(true, false, true));
    }

    #[test]
    fn the_window_says_what_was_left_out() {
        assert_eq!(
            line(300, (600, 450)),
            "target re-sets (p08-s4, CMAC_AMD_SKIP_SAME_TARGETS): 1.5 skipped of 2.0 a frame over 300 frames"
        );
        assert_eq!(event(300, (600, 450), (900, 700)), (300, [20, 15, 900, 700]));
        assert!(super::super::super::plan_code(CODE_SAME_TARGETS));
    }
}
