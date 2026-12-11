//! Fewer list changes on the card (docs/gpu-plan.md, "Draw-less lists" and
//! A3): host lists of the game's that recorded nothing but state are left
//! out of their submission, and a list's textures may end in the state the
//! list after them asked for last, so that list needs no state list of ours
//! ahead of it.
//!
//! **Lists left out** (`MUD_SKIP_EMPTY_LISTS`, on; `0`: sent as
//! before; live). A frame had ~225 host lists of the game's, ~138 of them
//! without a draw or dispatch, and the card took ~6.7 µs to change into
//! each (recording of 2026-12-02 11:45). A list into which nothing but state
//! was recorded (root signature, pipeline, view heaps, root arguments,
//! targets, viewports...: [`super::rec::Rec::quiet`]) does nothing on the
//! card: D3D12 carries no state from one list to the next. Its state list
//! ahead of it still goes, so the textures' states are as they would be;
//! and a list that changes a texture's state is never left out
//! ([`HostList::may_leave`]).
//!
//! **State lists folded** (`MUD_PRELUDE_FOLD=1`; off; live). A list's
//! state list ahead of it (its prelude, `HostList::prelude`) moves each
//! texture the list uses from the state the lists before left it in to the
//! one it starts with: ~71 a frame, ~4 µs each on the card. Each texture
//! keeps its last such move ([`saw`]); a list that leaves the texture in
//! that move's first state makes the move itself at its end
//! ([`HostList::rest_states`]), so the next list's prelude has nothing to do
//! for it and, with nothing else to do, is not made. Where the guess is
//! wrong, that prelude moves the texture on as it would have: the states
//! are right either way, only a move is spent.
//!
//! Verdict (2026-12-11, kept off): it drops no state list. In a native
//! standing A/B with the card's costs (SC3, recording 083828) the state
//! lists were made for moves alone (95-97 a frame; uploads 2.2-2.5, depth
//! twins' copies 1.0), about 5.7 moves each. With the fold on, 402 textures
//! a frame were moved at a list's end as guessed and the moves in state
//! lists fell from 714 to 552, but a state list goes only if every move in
//! it was guessed: 238 a frame had been moved on as guessed while the list
//! wanted another state (textures go through more than two states), 149
//! had no guess, 117 were not moved on (lists close when translated, before
//! the guess is learned at the submission), 48 were guessed from another
//! state. The card: 21.65 ms on, 21.37 off. The same as the 2026-12-10
//! A/B's "+0.30 ms, no gain".

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use super::HostList;

/// Whether lists that recorded nothing but state are left out.
pub(crate) fn skip_on() -> bool {
    crate::live::SKIP_EMPTY_LISTS.get()
}

/// Whether lists end with their textures in the state guessed for the next.
pub(crate) fn fold_on() -> bool {
    crate::live::PRELUDE_FOLD.get()
}

/// Whether a list of the game's in which nothing was recorded but barriers
/// (the title's own and the state changes the host asked for, held while
/// `MUD_JOIN_BARRIERS` joins them: `super::rec`; the launcher sets it; and,
/// with this switch, the global barriers the title's barriers become with
/// precise barriers, `MUD_PRECISE_BARRIERS`, held in order among them while
/// the list has nothing else: `Rec::global`. Without those the switch folded
/// a few lists a second of the 84 a frame that held nothing but barriers,
/// A/B of 2026-12-10, as nearly all of them held global barriers) is not
/// sent, its barriers recorded where it would have run them: at the end of
/// its own state list ahead of it if that is made anyway, else at the start
/// of a later list's state list in the same part of the submission, with
/// nothing between that runs on the card ([`Fold`]); a state list is made
/// for them only ahead of a list that is sent or at the part's end
/// (`MUD_FOLD_BARRIER_LISTS=1`; off by default; with
/// `MUD_AB` naming it in diagnostics builds, on and off phase by phase;
/// never with the compute queue, `MUD_COMPUTE_QUEUE`, whose plan places
/// lists by what they hold). Never across a cut of the submission (the
/// game's wait for a value, a signal): the barriers stay ahead of it.
///
/// A frame of a release run (2026-12-09 23:20) sent 186 lists of the game's,
/// 95 of them with nothing but its barriers, and 105 state lists of ours
/// ahead of them; changing into a list took the card ~8.5 µs (1.58 ms
/// between lists before the game's 186). Each list folded is one change
/// fewer where its barriers join a list made anyway.
///
/// Measured, and left off: in one release launch, `MUD_AB=10` with this
/// switch, standing still, 180 s (2026-12-10 02:35, global barriers held
/// too), 29-37 lists a frame were folded but 18-24 state lists made for
/// them, about 13 saved, and the frame was 1.4 ms slower (mean 22.35 ms
/// against 20.95 over 11 phases each; the card 22.65 ms against 22.30): the
/// game's barriers in our state lists, away from the work that follows
/// them, seem to drain the card more than the list changes cost.
///
/// Tried the other way and removed (2026-12-10, MUD_FOLD_BACK): the game's
/// host lists with work left open at the title's close, so that a folded
/// list's barriers could go at the end of the list sent before it. It folded
/// back 16 lists against 3,121 folded as here, and lists left open met
/// resets ("a host command list did not reset", 9 times): the frames went
/// nearly empty and the game ended. A D3D12 list open past the title's close
/// meets too many paths (pooled allocators given back at the title's reset,
/// lists reused as they are) to be kept safe cheaply.
pub(crate) fn fold_barriers_on() -> bool {
    if super::cq::stage() != 0 {
        return false;
    }
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_FOLD_BARRIER_LISTS") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_FOLD_BARRIER_LISTS"))
}

/// The barriers of lists folded ([`fold_barriers_on`]) for a list's state
/// list (`HostList::prelude`): `before`, those of lists folded before this
/// one (in their order), recorded first; `after`, this list's own if it was
/// folded, recorded last. A state list made anyway takes them all. One with
/// nothing else to do is made for them only where they may go no further:
/// ahead of a list that is sent (`before`), or at the end of the part
/// (`last_of_part`: a cut, the game's wait for a value, follows). Else they
/// go on, in order, to the next list's ([`Fold::carried`]): a run of folded
/// lists becomes at most one list.
#[derive(Default)]
pub(crate) struct Fold {
    pub(crate) before: Vec<super::rec::Barriers>,
    pub(crate) after: Vec<super::rec::Barriers>,
    pub(crate) last_of_part: bool,
}

impl Fold {
    /// Whether the state list is to be made for these barriers even if it has
    /// nothing else to do.
    pub(crate) fn needs_list(&self) -> bool {
        let folded = !self.after.is_empty();
        if folded { self.last_of_part } else { !self.before.is_empty() }
    }

    /// What goes on to the next list's state list: all of it if this one was
    /// not made, nothing if it was (it took them).
    pub(crate) fn carried(self) -> Vec<super::rec::Barriers> {
        let mut carried = self.before;
        carried.extend(self.after);
        carried
    }
}

/// Since the start ([`fold_barriers_on`]): lists of the game's folded, and
/// state lists of ours made only to hold folded barriers.
static FOLDED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`FOLDED`] so far, for the recording.
pub(crate) fn folded_so_far() -> [u64; 2] {
    std::array::from_fn(|i| FOLDED[i].load(Relaxed))
}

/// A list of the game's was folded: its barriers went elsewhere, and the
/// list itself is not sent (counted as sent among the game's lists).
pub(super) fn list_folded() {
    COUNTS[0].fetch_add(1, Relaxed);
    FOLDED[0].fetch_add(1, Relaxed);
}

/// A state list was made only to hold folded barriers.
pub(super) fn made_for_fold() {
    FOLDED[1].fetch_add(1, Relaxed);
}

/// So far: the game's host lists submitted, those of them left out, our
/// state lists ahead of them, and textures moved at a list's end for the
/// list after it.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// [`COUNTS`] so far, for the recording.
pub(crate) fn so_far() -> [u64; 4] {
    std::array::from_fn(|i| COUNTS[i].load(Relaxed))
}

/// A prelude made for one of the game's lists, counted.
pub(super) fn counted(prelude: Option<ID3D12CommandList>) -> Option<ID3D12CommandList> {
    if prelude.is_some() {
        COUNTS[2].fetch_add(1, Relaxed);
    }
    prelude
}

/// A move from state `from` to `to`, as a texture keeps it (0: none).
fn pack(from: u32, to: u32) -> u64 {
    1 << 63 | u64::from(from & 0x7fff_ffff) << 32 | u64::from(to)
}

fn unpack(rest: u64) -> Option<(u32, u32)> {
    (rest >> 63 != 0).then_some(((rest >> 32) as u32 & 0x7fff_ffff, rest as u32))
}

/// What a texture keeps ([`saw`]) after a prelude found it in `real` for a
/// list that starts with it in `first`: that move; else, if the move it kept
/// would have taken it out of `first` (a list found it as the move begins
/// and wanted it so), none.
fn after_prelude(rest: u64, real: u32, first: u32) -> u64 {
    if real != first {
        return pack(real, first);
    }
    match unpack(rest) {
        Some((from, _)) if from == real => 0,
        _ => rest,
    }
}

/// The state a list leaving a texture in `last` moves it to at its end,
/// by the move the texture keeps.
fn at_close(rest: u64, last: u32) -> Option<u32> {
    unpack(rest).and_then(|(from, to)| (from == last && to != last).then_some(to))
}

/// A prelude found `copy` in `real` for a list that starts with it in
/// `first` ([`after_prelude`]).
/// Why our state lists were made, and the textures they moved by what was
/// guessed for them (2026-12-11, `MUD_PRELUDE_FOLD`'s state lists not
/// dropping): state lists with uploads, with copies of depth twins, with
/// moves alone; moves of textures no guess was kept for, of textures a list
/// moved on at its end as guessed while this list wanted another state, of
/// textures whose guess was from another state (the list before did not end
/// in it, or did not use the texture), and of those whose guess was from
/// this state (not moved on at the end of the list before: it did not use
/// the texture, or the fold was off).
static WHY: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
pub(super) const WHY_UPLOADS: usize = 0;
pub(super) const WHY_SYNCS: usize = 1;
pub(super) const WHY_MOVES: usize = 2;

/// [`WHY`] so far.
pub(crate) fn why_so_far() -> [u64; 7] {
    std::array::from_fn(|i| WHY[i].load(Relaxed))
}

/// A state list was made, for `why` ([`WHY_UPLOADS`], [`WHY_SYNCS`],
/// [`WHY_MOVES`]).
pub(super) fn made_for(why: usize) {
    WHY[why].fetch_add(1, Relaxed);
}

/// A texture is moved by a state list from `real` to `first`, its guess
/// being `rest` (before [`saw`] takes the move).
pub(super) fn moved(rest: u64, real: u32, first: u32) {
    if let Some(at) = moved_class(rest, real, first) {
        WHY[at].fetch_add(1, Relaxed);
    }
}

/// [`moved`]'s place in [`WHY`]; none for no move.
fn moved_class(rest: u64, real: u32, first: u32) -> Option<usize> {
    if real == first {
        return None;
    }
    Some(match unpack(rest) {
        None => 3,
        Some((_, to)) if to == real => 4,
        Some((from, _)) if from != real => 5,
        Some(_) => 6,
    })
}

pub(super) fn saw(copy: &crate::resource::HostTexture, real: u32, first: u32) {
    let rest = copy.rest.load(Relaxed);
    let now = after_prelude(rest, real, first);
    if now != rest {
        copy.rest.store(now, Relaxed);
    }
}

/// The places of `len` lists at which another call begins: each once (a
/// part whose lists were all left out joins the next), none at the ends.
pub(super) fn cuts(cuts: Vec<usize>, len: usize) -> Vec<usize> {
    let mut cuts: Vec<usize> = cuts.into_iter().filter(|&c| c > 0 && c < len).collect();
    cuts.dedup();
    cuts
}

/// At least one list goes to the queue: the last of `runs`, if all of them
/// were left out and nothing else is in `lists` yet.
pub(super) fn one_at_least(lists: &mut Vec<Option<ID3D12CommandList>>, runs: &[&HostList]) {
    if !lists.is_empty() {
        return;
    }
    let Some(last) = runs.last() else { return };
    if last.list.left() {
        let _ = COUNTS[1].fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1));
    }
    lists.push(windows::core::Interface::cast(&*last.list).ok());
}

impl HostList {
    /// [`HostList::own_begin`] of our closing work at the list's end
    /// (`costs::LIST_END`); none in a list nothing was recorded in while
    /// such lists are left out: its timestamps alone would keep it.
    pub(super) fn close_begin(&self) -> Option<u32> {
        if skip_on() && !self.list.recorded() {
            return None;
        }
        self.own_begin(super::costs::LIST_END)
    }

    /// Whether the list may be left out of its submission if nothing but
    /// state was recorded in it (decided at its close): such lists are left
    /// out, and it leaves every texture in the state it starts with.
    pub(super) fn may_leave(&self) -> bool {
        skip_on() && self.states.lock().unwrap_or_else(|e| e.into_inner()).values().all(|(first, last, _)| first == last)
    }

    /// The list goes to its submission's call (`lists`), unless it was
    /// closed with nothing but state in it ([`HostList::may_leave`]) and such
    /// lists are left out now.
    pub(super) fn goes(&self, lists: &mut Vec<Option<ID3D12CommandList>>) {
        COUNTS[0].fetch_add(1, Relaxed);
        if self.list.left() && skip_on() {
            COUNTS[1].fetch_add(1, Relaxed);
            return;
        }
        lists.push(windows::core::Interface::cast(&*self.list).ok());
    }

    /// At the list's close ([`fold_on`]): each texture the list leaves in
    /// the state its last prelude move began in is moved on here, at the
    /// list's end, as that move would ([`at_close`]); the list then leaves
    /// it there. Not in a list nothing was recorded in while such lists are
    /// left out (this would keep it), nor in a list of the compute queue's
    /// (`MUD_COMPUTE_QUEUE`): the state guessed may be one only a drawing
    /// list may take (a render target's, a depth target's).
    pub(super) fn rest_states(&self) {
        if !fold_on() || skip_on() && !self.list.recorded() || self.compute() {
            return;
        }
        let mut barriers = Vec::new();
        {
            let mut states = self.states.lock().unwrap_or_else(|e| e.into_inner());
            for (_, last, copy) in states.values_mut() {
                if let Some(to) = at_close(copy.rest.load(Relaxed), *last) {
                    barriers.push(super::transition(
                        &copy.texture,
                        D3D12_RESOURCE_STATES(*last as i32),
                        D3D12_RESOURCE_STATES(to as i32),
                    ));
                    *last = to;
                }
            }
        }
        if barriers.is_empty() {
            return;
        }
        COUNTS[3].fetch_add(barriers.len() as u64, Relaxed);
        self.changed_something();
        // SAFETY: an open list; the list's states hold the textures, and
        // each is in the state the barrier moves it from.
        unsafe { self.list.barriers(&barriers) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RT: u32 = 4;
    const SRV: u32 = 0xC0;
    const DEPTH: u32 = 0x10;

    use super::super::rec::Barriers;

    /// A wait for all unordered writes (names no resource), told apart by
    /// its flags for the order checks; a global barrier told apart by its
    /// sync before, as minus that.
    fn wait(n: i32) -> Barriers {
        if n < 0 {
            return Barriers::Global(D3D12_GLOBAL_BARRIER { SyncBefore: D3D12_BARRIER_SYNC(-n), ..Default::default() });
        }
        Barriers::Legacy(vec![D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAGS(n),
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        }])
    }

    /// Folded barriers: a run of folded lists is carried on, in order, to
    /// the state list ahead of the next list sent (global barriers among
    /// them in their place); a state list is made for them ahead of a list
    /// sent or at the part's end, never for a folded list's own in the middle
    /// of a part.
    #[test]
    fn folded_barriers_go_on_in_order_to_a_list_that_is_made() {
        let flags = |v: &[Barriers]| {
            v.iter()
                .flat_map(|b| match b {
                    Barriers::Legacy(b) => b.iter().map(|b| b.Flags.0).collect::<Vec<_>>(),
                    Barriers::Global(g) => vec![-g.SyncBefore.0],
                })
                .collect::<Vec<_>>()
        };
        // A folded list in mid-part with nothing before it: no list made, carried.
        let fold = Fold { before: Vec::new(), after: vec![wait(1)], last_of_part: false };
        assert!(!fold.needs_list());
        let carried = fold.carried();
        // The next folded one too (a global barrier between its own): both
        // carried, the first first, each in its order.
        let fold = Fold { before: carried, after: vec![wait(2), wait(-4), wait(3)], last_of_part: false };
        assert!(!fold.needs_list());
        let carried = fold.carried();
        assert_eq!(flags(&carried), [1, 2, -4, 3]);
        // Ahead of a list that is sent: made for them.
        let fold = Fold { before: carried, after: Vec::new(), last_of_part: false };
        assert!(fold.needs_list());
        // A folded list at the part's end: made, nothing goes past the cut.
        let fold = Fold { before: vec![wait(1)], after: vec![wait(2)], last_of_part: true };
        assert!(fold.needs_list());
        // Nothing folded: nothing asked.
        assert!(!Fold::default().needs_list());
        // A state list that was made took both: nothing goes on.
        let mut fold = Fold { before: vec![wait(1)], after: vec![wait(2)], last_of_part: false };
        let (before, after) = (std::mem::take(&mut fold.before), std::mem::take(&mut fold.after));
        assert_eq!((flags(&before), flags(&after)), (vec![1], vec![2]));
        assert!(fold.carried().is_empty());
    }

    #[test]
    fn a_move_is_kept_and_made_at_the_end_of_a_list_leaving_its_first_state() {
        // A prelude moved the texture from render target to shader reads.
        let rest = after_prelude(0, RT, SRV);
        assert_eq!(unpack(rest), Some((RT, SRV)));
        // A list leaving it as a render target moves it on; one leaving it
        // in another state does not.
        assert_eq!(at_close(rest, RT), Some(SRV));
        assert_eq!(at_close(rest, DEPTH), None);
        assert_eq!(at_close(rest, SRV), None);
        assert_eq!(at_close(0, RT), None);
        // The next prelude finds it as wanted: the move is kept.
        assert_eq!(after_prelude(rest, SRV, SRV), rest);
    }

    #[test]
    fn a_wrong_guess_is_let_go_or_replaced() {
        let rest = after_prelude(0, RT, SRV);
        // A list found it a render target and wanted it so: the move would
        // have been wrong; it is let go.
        assert_eq!(after_prelude(rest, RT, RT), 0);
        // Moved to shader reads, the next list wanted a render target: that
        // move is kept instead.
        assert_eq!(unpack(after_prelude(rest, SRV, RT)), Some((SRV, RT)));
        // The common state (0) is a state like any other.
        assert_eq!(unpack(pack(0, SRV)), Some((0, SRV)));
        assert_eq!(at_close(pack(0, SRV), 0), Some(SRV));
    }

    #[test]
    fn a_state_lists_moves_are_told_by_their_guess() {
        // No move: nothing told.
        assert_eq!(moved_class(0, SRV, SRV), None);
        // No guess kept.
        assert_eq!(moved_class(0, RT, SRV), Some(3));
        let rest = pack(RT, SRV);
        // Moved on as guessed (now SRV), this list wanted depth.
        assert_eq!(moved_class(rest, SRV, DEPTH), Some(4));
        // The guess was from another state than the one found.
        assert_eq!(moved_class(rest, DEPTH, SRV), Some(5));
        // Found in the guess's first state: not moved on at the end before.
        assert_eq!(moved_class(rest, RT, SRV), Some(6));
    }

    #[test]
    fn cuts_are_each_once_and_inside() {
        assert_eq!(cuts(vec![0, 2, 2, 3, 5, 5], 5), vec![2, 3]);
        assert_eq!(cuts(vec![], 3), Vec::<usize>::new());
        assert_eq!(cuts(vec![1, 1], 1), Vec::<usize>::new());
    }
}
