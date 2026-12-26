//! Host lists that take several of the title's recordings (`CMAC_CARRIERS`):
//! the host list's side of it. Who shares a list with whom is decided in
//! `crate::list`'s `thin::carriers`.
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/host.rs: `carriers_on`, `carried`,
//! `close_tail`, `can_carry`, `claim_tail`, `begin_segment`, `end_segment`,
//! `carries_on`, `close_left_open` (7e212c8, 73c7d8b, 7ab2025, 7ffd323,
//! c52887f, c859a81, 08a579b, 0fb3445). SPDX-License-Identifier:
//! GPL-3.0-or-later.
//!
//! The title resets a list for every task of a phase, well over a hundred a
//! frame, and each is a host list of its own: a native `Reset` and `Close`,
//! then every heap, root signature, pipeline and root argument set again and
//! every per-list cache of views filled again. A *carrier* is one open host
//! list that takes several title recordings one after the other, each a
//! *segment* of it. Between two segments nothing is recorded but what the
//! title's close records at the end of the first: the title's state is as after
//! its reset, and nothing the host list has bound is taken as set
//! (`crate::draw`'s `segment`; vodka keeps what stayed the same). What is saved
//! is the native `Reset` and `Close`, the allocator and the views filled again.
//!
//! What keeps that the same on the card:
//! - Only recordings of one `ExecuteCommandLists` call of the title's share a
//!   list, next to each other and in the call's order.
//! - A recording with a wait for a memory value, a bottom-of-pipe write a queue
//!   may wait for, a wait for earlier work, an evaluate of Ray Reconstruction or
//!   any call made outside the written-down stream stays in a list of its own,
//!   as does one the call names twice.
//! - Between two recordings in one list no `ExecuteCommandLists` call can end.
//!   Where the layer would have ended one, before a barrier that waits for
//!   nothing on a texture the recordings before used (`scopes`), the barrier
//!   waits for all work ahead of it instead (`Read::wait_for_carried` in
//!   `crate::barriers`; vodka has no such calls to end).
//! - Everything a segment needs until the card has run it (views, scratch
//!   memory, uploads, resources, the allocator) is held by the one host list
//!   and its one draw state, and is let go of where those of any host list are:
//!   when the flight the whole list went out with has landed. Nothing is freed
//!   or used again at the end of a segment.
//! - A list takes a bounded number of recordings and words, so the command
//!   memory one allocator grows to stays what a large title list asks for.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

use super::HostList;

/// Whether the title recordings of one submission may share host lists
/// (`CMAC_CARRIERS`, on unless `0`, `off`, `false` or `no`; vodka's
/// `LARP_CARRIERS`, off there unless `1`).
///
/// Off where each title list is looked at by itself: a build with diagnostics
/// (captures, pass records, times of each list), `CMAC_GPU_TIMING` (each list
/// runs alone) and `CMAC_D3D12_DRED` (its markers name a list's commands).
pub(crate) fn on() -> bool {
    state().on
}

/// What this run decided about carriers ([`on`]), once.
#[derive(Clone, Copy, Debug)]
struct State {
    asked: bool,
    on: bool,
    refused: Option<Refusal>,
}

fn state() -> &'static State {
    static STATE: OnceLock<State> = OnceLock::new();
    STATE.get_or_init(|| {
        let asked = asked_for(std::env::var("CMAC_CARRIERS").ok().as_deref());
        let refused = refused(super::late(), super::dred_on(), cfg!(feature = "diagnostics"));
        let on = asked && refused.is_none();
        let why = refused.map_or("no", Refusal::why);
        if asked && refused == Some(Refusal::Dred) {
            // Idle-2 lane LISTS (2026-12-23): a refusal of what was asked for is said as a warning
            // (and to the black box, `carriers_state`): it was silent, and hid for a day that
            // carriers had never run on an AMD card (the launcher's CMAC_D3D12_DRED=1 there).
            // (The refusals of a diagnostics build and of CMAC_GPU_TIMING are what those modes
            // are for: said at info below, as before.)
            tracing::warn!(
                why,
                "carriers asked for but refused: each title recording keeps a host list of its own \
                 (CMAC_CARRIERS; CMAC_D3D12_DRED=hw keeps the runtime's device-removed data and allows them)"
            );
        } else {
            tracing::info!(
                on,
                asked,
                refused = why,
                "carriers: the title recordings of a submission share host lists (CMAC_CARRIERS; 0 is one host list each)"
            );
        }
        State { asked, on, refused }
    })
}

fn asked_for(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Why title recordings do not share host lists; its code is the black box's
/// (`carriers_state`, 945).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Diagnostics = 1,
    GpuTiming = 2,
    Dred = 3,
}

impl Refusal {
    fn why(self) -> &'static str {
        match self {
            Refusal::Diagnostics => "a diagnostics build looks at each title list by itself",
            Refusal::GpuTiming => "CMAC_GPU_TIMING runs each title list alone",
            Refusal::Dred => "CMAC_D3D12_DRED names the commands of each title list",
        }
    }
}

/// Why title recordings do not share host lists in this run, asked for or not.
fn refused(late: bool, dred: bool, diagnostics: bool) -> Option<Refusal> {
    if diagnostics {
        Some(Refusal::Diagnostics)
    } else if !late {
        Some(Refusal::GpuTiming)
    } else if dred {
        Some(Refusal::Dred)
    } else {
        None
    }
}

/// The black box's `aux` for `carriers_state` (945): bit 0 asked for, bit 1
/// on, bit 2 an AMD card.
fn state_aux(asked: bool, on: bool, amd: bool) -> u16 {
    u16::from(asked) | u16::from(on) << 1 | u16::from(amd) << 2
}

/// `CMAC_D3D12_DRED`'s mode for the black box: 0 off, 1 the layer's per-draw
/// notes (which refuse carriers), 2 `hw` (the runtime's data alone).
fn dred_mode(notes: bool, runtime: bool) -> u64 {
    if notes {
        1
    } else if runtime {
        2
    } else {
        0
    }
}

/// Once a run, from the first carriers line: what was decided, to the black box.
fn tell_state() {
    static TOLD: std::sync::Once = std::sync::Once::new();
    TOLD.call_once(|| {
        let s = state();
        let aux = state_aux(s.asked, s.on, crate::hwinfo::amd_card());
        let refusal = s.refused.map_or(0, |r| r as u64);
        let why = s.refused.map_or("", Refusal::why);
        crate::blackbox::note_carriers_state(aux, why, refusal, dred_mode(super::dred_on(), super::dred_hw_on()));
    });
}

/// An open native list holds its allocator alone: so many are left open at
/// most for the recordings after them.
const MOST_LEFT_OPEN: usize = 64;
static LEFT_OPEN: AtomicUsize = AtomicUsize::new(0);

/// Since the last line: host lists of the title's a submission took, the title
/// recordings in them, and the most in one.
static SENT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// What a host list keeps for carriers ([`HostList::carrying`]).
#[derive(Default)]
pub(crate) struct Carrying {
    /// The title recordings begun behind the first since the list was opened.
    segments: AtomicU32,
    /// Its title recording is at its end, with all that a close records
    /// recorded, and the native list was left open for the recordings that
    /// follow it in its submission ([`HostList::close_tail`]).
    left_open: AtomicBool,
}

impl Drop for Carrying {
    fn drop(&mut self) {
        if *self.left_open.get_mut() {
            LEFT_OPEN.fetch_sub(1, Relaxed);
        }
    }
}

impl HostList {
    /// The close of a title recording that was translated before its submission
    /// came: what a close records is recorded, and with `whole` (nothing of the
    /// recording went into another host list, and it holds no wait) the native
    /// list is left open, for the recordings that follow it in its submission to
    /// go on in ([`HostList::claim_tail`]). Whoever places the submission closes
    /// it if none does ([`HostList::close_left_open`]).
    pub(crate) fn close_tail(&self, whole: bool) {
        self.end_recording();
        let left = whole
            && self.can_carry()
            && LEFT_OPEN.fetch_update(Relaxed, Relaxed, |n| (n < MOST_LEFT_OPEN).then_some(n + 1)).is_ok();
        if left {
            self.carrying.left_open.store(true, Release);
        } else {
            self.close_native();
        }
    }

    /// The title recording in the list is at its end and another follows in the
    /// same list: what the title's close records is recorded here, in its place
    /// (the title's queries, the budget's notes, the fills held for the close,
    /// the layer's textures back at rest), and the list stays open: no native
    /// `Close`.
    pub(crate) fn end_segment(&self) {
        self.end_recording();
    }

    /// What both have in common: all a close records, and what it leaves for a
    /// recording that goes on in the list.
    fn end_recording(&self) {
        let moved = self.has_away.load(Relaxed);
        // The barriers and waits held back (`CMAC_DEEP_BARRIERS`,
        // `CMAC_COPY_BATCH_BARRIERS`) are recorded ahead of all a close records, as
        // vodka's `prepare_close` does it, and what that holds itself (the wait after
        // the budget's copy) behind it: nothing is held where the list is left open,
        // or where the next recording begins.
        self.list.parted();
        self.prepare_close();
        self.end_pix_events();
        self.list.parted();
        if moved {
            // The layer's textures went back to their resting state behind the
            // draws that had them readable: what those draws did for that does
            // not hold for the next recording's (`crate::draw`'s `Seen` and the
            // noted targets go by these counts).
            self.uses_changed.fetch_add(1, Relaxed);
            self.texture_writes.fetch_add(1, Relaxed);
        }
        // The next recording's first clamp zeroes the budget again, as in a list
        // of its own: each title list has the whole of it. Not where it has no
        // copy on the card: no recording goes on behind this one then.
        if !self.shares_budget() {
            self.deferred().budget_zeroed = false;
        }
    }

    /// Whether the title recording in the list charged an indirect budget that
    /// the recordings after it would share. With a copy of the budget on the
    /// card each recording zeroes it in the list, before its first clamp, and
    /// has the whole of it. Without one it is zeroed once, in mapped memory when
    /// the list is submitted.
    fn shares_budget(&self) -> bool {
        self.deferred().budget_zeroed && !matches!(self.card_budget.get(), Some(Some(_)))
    }

    /// Whether another title recording may follow in this list: it has work of
    /// its own (one with none is left out of its submission) and nothing speaks
    /// against it ([`HostList::may_go_on`]).
    fn can_carry(&self) -> bool {
        on() && self.list.worked() && !self.untouched() && self.may_go_on()
    }

    /// The list ends no fence group ([`HostList::end_at_write`]), no submission
    /// has taken it, and nothing in it is looked for by its list: the copy of
    /// the colour without the interface, a budget in mapped memory.
    fn may_go_on(&self) -> bool {
        self.repeat.load(Relaxed) == 0
            && self.hudless.load(Relaxed) == 0
            && !self.released()
            && !self.ends_at_write()
            && !self.shares_budget()
            // (Speed plan sc-gpu-08, CMAC_AMD_TERMINAL_KEEP on AMD: a list holding a kept terminal
            // entry takes no further title recording, Debug Layer ID 1417. Off: one load.)
            && !crate::amd_speed::barrier_tally::terminal_keep::holds_kept(self.id())
    }

    /// Whether a title recording may go on behind the one that just ended
    /// ([`HostList::end_segment`]).
    pub(crate) fn carries_on(&self) -> bool {
        !self.carrying.left_open.load(Acquire) && self.may_go_on()
    }

    /// Whether the list was left open for the recordings after it
    /// ([`HostList::close_tail`]) and can still take one.
    pub(crate) fn tail_open(&self) -> bool {
        self.carrying.left_open.load(Acquire) && self.may_go_on()
    }

    /// Takes the list left open for the title recording that follows it in its
    /// submission: it is open as it was, with no native call. False, and nothing
    /// done, if it is not open any more or may not be followed.
    pub(crate) fn claim_tail(&self) -> bool {
        let claimed = self.may_go_on() && self.carrying.left_open.swap(false, AcqRel);
        if claimed {
            LEFT_OPEN.fetch_sub(1, Relaxed);
        }
        claimed
    }

    /// A title recording begins in the open list behind another one: no native
    /// `Reset`, and nothing the list holds for its commands goes. Its number
    /// ([`HostList::id`]), its steps, its scratch memory and its barriers are the
    /// carrier's, as the native state is.
    pub(crate) fn begin_segment(&self) {
        self.carrying.segments.fetch_add(1, Relaxed);
    }

    /// Whether the title recording in the list follows another one there.
    pub(crate) fn follows_another(&self) -> bool {
        self.carrying.segments.load(Relaxed) != 0
    }

    /// Whether the list names the host copy `copy` of a title texture already.
    pub(crate) fn names_already(&self, copy: &std::sync::Arc<crate::resource::HostTexture>) -> bool {
        self.record.named().contains_key(&(std::sync::Arc::as_ptr(copy) as usize))
    }

    /// Closes the native list if it was left open ([`HostList::close_tail`]).
    /// Whether it was.
    pub(crate) fn close_left_open(&self) -> bool {
        if !self.carrying.left_open.swap(false, AcqRel) {
            return false;
        }
        LEFT_OPEN.fetch_sub(1, Relaxed);
        self.close_native();
        true
    }

    /// What the list held is let go of ([`HostList::clear`]): no recording
    /// stands in it.
    pub(super) fn carries_nothing(&self) {
        self.carrying.segments.store(0, Relaxed);
    }

    /// A submission takes the list (`crate::list`'s `taking`). None goes out
    /// open: whoever placed the recordings closed it, and if not it is closed
    /// here (said once).
    pub(crate) fn taken_by_submission(&self) {
        if self.close_left_open() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!("carriers: a submission found a host list left open and closed it (said once)")
            });
        }
        if on() && !self.released() {
            let segments = u64::from(self.carrying.segments.load(Relaxed)) + 1;
            SENT[0].fetch_add(1, Relaxed);
            SENT[1].fetch_add(segments, Relaxed);
            SENT[2].fetch_max(segments, Relaxed);
        }
    }
}

/// The frame report's line: what went to the card in how many host lists.
/// Its window, and once a run what was decided, go to the black box
/// (`carriers_window` 946, `carriers_state` 945; idle-2 lane LISTS, 2026-12-23).
pub(super) fn line(frames: f64) {
    tell_state();
    let [lists, recordings, most] = SENT.each_ref().map(|v| v.swap(0, Relaxed));
    let placed = crate::list::carrier_counts();
    // p11-s3 counter: which limit stopped the folds (event 801 and its line; AMD with
    // CMAC_AMD_W0_COUNTERS only, else nothing).
    crate::amd_speed::submission::carrier_limit::window(frames, lists != 0 && on());
    // sc-barriers-06 counter: the title thread's pins scratch and stack barrier packets (event
    // 856 and its line; AMD with CMAC_AMD_W0_COUNTERS only, else nothing).
    crate::amd_speed::submission::thin_reuse::window(frames);
    // p11-s4: barrier-only lists folded and still sent (event 857 and its line; AMD with
    // CMAC_AMD_FOLD_BARRIER_LISTS only, else nothing).
    crate::amd_speed::submission::fold_lists::window(frames);
    if lists == 0 || !on() {
        return;
    }
    let frames = frames.max(1.0);
    let [held, joined, tails, parted, unused] = placed.map(|n| n as f64 / frames);
    crate::blackbox::note_carriers_window(
        window_fields(recordings as f64 / frames, lists as f64 / frames, [held, joined, parted, unused]),
        frames as u64,
    );
    let text = format!(
        "carriers a frame: {:.1} title recordings taken in {:.1} host lists ({:.2} a list, the most {most}); \
         {held:.1} small ones held for their submission, {joined:.1} joined a list begun before them ({tails:.1} lists \
         left open by an earlier recording went on), {parted:.1} parted from it at a wait or a write, {unused:.1} lists \
         left open closed with nothing after them (CMAC_CARRIERS)",
        recordings as f64 / frames,
        lists as f64 / frames,
        recordings as f64 / lists.max(1) as f64,
    );
    // Every one where the other lines of a measured run are (`crate::rec::line`), and in any run
    // the first with a shared list: a play log then says that lists are shared.
    static SAID: AtomicBool = AtomicBool::new(false);
    if crate::frametrace::landings_on() || recordings > lists && !SAID.swap(true, Relaxed) {
        tracing::info!("{text}");
    } else {
        tracing::debug!("{text}");
    }
}

/// `carriers_window`'s fields (946) from a frame's recordings, host lists, and
/// held, joined, parted and unused: each ×10, two to a word in the last two.
fn window_fields(recordings: f64, lists: f64, [held, joined, parted, unused]: [f64; 4]) -> [u64; 4] {
    let x10 = |v: f64| (v.max(0.0) * 10.0).round() as u64 & 0xFFFF_FFFF;
    [x10(recordings), x10(lists), x10(held) | x10(joined) << 32, x10(parted) | x10(unused) << 32]
}

#[cfg(test)]
mod tests {
    use super::*;

    // Idle-2 lane LISTS: what the black box is told.
    #[test]
    fn the_black_box_gets_the_state_and_the_window() {
        assert_eq!(state_aux(true, false, true), 0b101);
        assert_eq!(state_aux(false, false, false), 0);
        assert_eq!(state_aux(true, true, false), 0b011);
        assert_eq!(dred_mode(true, true), 1);
        assert_eq!(dred_mode(false, true), 2);
        assert_eq!(dred_mode(false, false), 0);
        assert_eq!(refused(true, true, false), Some(Refusal::Dred));
        assert_eq!(Refusal::Dred as u64, 3);
        assert_eq!(window_fields(120.0, 40.5, [30.0, 70.2, 1.0, 0.5]), [1200, 405, 300 | 702 << 32, 10 | 5 << 32]);
    }

    #[test]
    fn on_unless_turned_off() {
        assert!(asked_for(None));
        assert!(asked_for(Some("1")));
        assert!(asked_for(Some("")));
        for off in ["0", " 0 ", "off", "OFF", "false", "no"] {
            assert!(!asked_for(Some(off)), "{off}");
        }
    }

    #[test]
    fn refused_where_each_list_is_looked_at_by_itself() {
        assert!(refused(true, false, false).is_none());
        assert!(refused(false, false, false).is_some());
        assert!(refused(true, true, false).is_some());
        assert!(refused(true, false, true).is_some());
    }

    /// A list that was never left open is not closed a second time, and one that
    /// a submission takes is counted with the recordings in it.
    #[test]
    fn only_a_list_left_open_is_closed_again() {
        let (list, log) = crate::host::pix_test_support::mock_host_list();
        assert!(!list.close_left_open());
        assert!(!list.tail_open());
        assert!(!list.claim_tail());
        list.begin_segment();
        list.begin_segment();
        assert_eq!(list.carrying.segments.load(Relaxed), 2);
        list.carries_nothing();
        assert_eq!(list.carrying.segments.load(Relaxed), 0);
        log.assert_no_failures();
    }
}
