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
    /// left out (this would keep it).
    pub(super) fn rest_states(&self) {
        if !fold_on() || skip_on() && !self.list.recorded() {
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
    fn cuts_are_each_once_and_inside() {
        assert_eq!(cuts(vec![0, 2, 2, 3, 5, 5], 5), vec![2, 3]);
        assert_eq!(cuts(vec![], 3), Vec::<usize>::new());
        assert_eq!(cuts(vec![1, 1], 1), Vec::<usize>::new());
    }
}
