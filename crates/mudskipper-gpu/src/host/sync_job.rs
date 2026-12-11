//! The list that brings copies in the card's memory up to date
//! (`Host::card_before`) in its submission's own call (`MUD_SYNC_IN_JOB`,
//! the F1 switch "Memory copies in the game's call"; on by default, `0`
//! turns it off: docs/gpu-plan.md, A1). On, the card waited 0.3-0.45 ms a
//! frame less between lists (recording of 2026-12-02 10:51).
//!
//! Off, as before: the list goes to the queue in a call of its own, once
//! every submission handed to the send stage is on the queue. The card stood
//! 1.75-2.06 ms a frame before those calls, 8 a frame (recording of
//! 2026-12-02 10:11), and the preparing thread waited for the send stage.
//!
//! On: the list goes first among its submission's own lists, in their first
//! part, so it is behind every earlier submission's lists wherever those
//! are sent, and nothing waits for the send stage. What the end of a call of
//! its own gave, the list gives itself: it ends with every copy's buffer it
//! touched back in the common state, the state the title's lists take them
//! in, what it copied done and seen ([`back_to_common`]). The hashes it
//! writes stay as they are for the compare at the submission's end, which
//! waits for all shader writes first.
//!
//! With the relay, a fetch of pieces on the drawing queue says which sends
//! it ran behind: a send whose list waits with its submission is not one of
//! them until that is on the queue ([`SYNCS_HELD`]).

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::{Host, QUEUE_ORDER, join_send, transition, upcheck, upq};

/// Whether the list goes in its submission's call. Not with [`upq`] or
/// [`upcheck`]: their waits and looks stay as they were.
pub(super) fn on() -> bool {
    crate::live::SYNC_IN_JOB.get() && !upq::on() && !upcheck::on()
}

/// With the relay: the numbers ([`QUEUE_ORDER`]) of sends whose list goes
/// with its submission's lists and is not on the queue yet. Locked while
/// such a submission's lists go to the queue ([`Host::send_parts_held`],
/// [`sent_with`]) and while a fetch of pieces goes there ([`fetch_sent`],
/// after [`QUEUE_ORDER`]): a fetch sent then ran behind exactly the sends
/// [`sends_on_queue`] gives.
static SYNCS_HELD: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn held() -> std::sync::MutexGuard<'static, Vec<u64>> {
    SYNCS_HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// Send `n`'s list goes with its submission's: held until it is on the
/// queue. Called with [`QUEUE_ORDER`] held, as `n` was given.
pub(super) fn hold(n: u64) {
    held().push(n);
}

/// With the count of sends at `order` and the sends `held` not on the queue
/// yet: the last send N such that sends 1..N are all on the queue. Sends go
/// to the queue in their order, so every one from the least held on is not.
fn sends_on_queue(order: u64, held: &[u64]) -> u64 {
    held.iter().min().map_or(order, |&first| first.saturating_sub(1).min(order))
}

/// [`sends_on_queue`] now.
pub(super) fn sends_on_queue_now() -> u64 {
    let order = QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner());
    sends_on_queue(*order, &held())
}

/// A fetch of pieces goes to the drawing queue (`send`): the last send it
/// runs behind.
pub(super) fn fetch_sent(send: impl FnOnce()) -> u64 {
    let order = QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner());
    let held = held();
    // (Not between a stretch of compute lists and the wait for it.)
    let _cq = super::cq::excluded();
    send();
    sends_on_queue(*order, &held)
}

/// Lists with held send `n`'s list among them go to the queue (`send`); it
/// is not held from then on.
pub(super) fn sent_with(n: u64, send: impl FnOnce()) {
    let mut held = held();
    send();
    held.retain(|&m| m != n);
}

/// [`sent_with`] for the sends of two submissions sent in one call
/// (`MUD_JOIN_SUBMITS`), either or both.
pub(super) fn sent_with_both(a: Option<u64>, b: Option<u64>, send: impl FnOnce()) {
    let mut held = held();
    send();
    held.retain(|&m| Some(m) != a && Some(m) != b);
}

/// `buffer` is left in `state` by a list of ours, in `left` (the last state
/// given for a buffer stands).
pub(super) fn leave(left: &mut Vec<(ID3D12Resource, D3D12_RESOURCE_STATES)>, buffer: &ID3D12Resource, state: D3D12_RESOURCE_STATES) {
    match left.iter_mut().find(|(b, _)| b.as_raw() == buffer.as_raw()) {
        Some(l) => l.1 = state,
        None => left.push((buffer.clone(), state)),
    }
}

/// The end of the list: every buffer `left` names back in the common state
/// (what it did there done and seen), as the end of a call of its own left
/// them for the title's lists.
///
/// # Safety
/// An open list of ours; live buffers, in the states `left` gives.
pub(super) unsafe fn back_to_common(list: &ID3D12GraphicsCommandList, left: &[(ID3D12Resource, D3D12_RESOURCE_STATES)]) {
    let common = D3D12_RESOURCE_STATE_COMMON;
    let back: Vec<D3D12_RESOURCE_BARRIER> =
        left.iter().filter(|(_, state)| *state != common).map(|(buffer, state)| transition(buffer, *state, common)).collect();
    if !back.is_empty() {
        // SAFETY: the caller's.
        unsafe { list.ResourceBarrier(&back) };
    }
}

/// The lists where each part of a submission begins (`firsts`), once the
/// list stands first: every one moves one on but the first part's, which
/// takes it in.
pub(super) fn sync_first(firsts: &mut [usize]) {
    for first in firsts.iter_mut().filter(|f| **f > 0) {
        *first += 1;
    }
}

impl Host {
    /// Two submissions' lists sent in one call (`MUD_JOIN_SUBMITS`, the send
    /// stage): `lists` and `cuts` both of theirs, a cut between them, joined
    /// with a joint at every cut (`MUD_JOIN_SEND`), behind `value` (the
    /// later's); `held` both of their sends whose lists are among `lists`.
    ///
    /// # Safety
    /// As [`Host::send_parts`].
    pub(super) unsafe fn send_parts_joined(&self, lists: &[Option<ID3D12CommandList>], cuts: Vec<usize>, value: u64, held: [Option<u64>; 2]) {
        crate::texture::ahead::land();
        // SAFETY: the caller's.
        sent_with_both(held[0], held[1], || unsafe { self.send_parts_now(lists, cuts, value, true) });
    }

    /// [`Host::send_parts`]; with `held`, the number of a send whose list is
    /// among `lists`, that is not held once they are on the queue
    /// ([`sent_with`]: no fetch of pieces goes between).
    ///
    /// # Safety
    /// As [`Host::send_parts`].
    pub(super) unsafe fn send_parts_held(&self, lists: &[Option<ID3D12CommandList>], cuts: Vec<usize>, value: u64, held: Option<u64>) {
        let Some(n) = held else {
            // SAFETY: the caller's.
            return unsafe { self.send_parts(lists, cuts, value) };
        };
        // (The textures' landing first: the lock is kept only while the
        // lists go.)
        crate::texture::ahead::land();
        // SAFETY: the caller's.
        sent_with(n, || unsafe { self.send_parts_now(lists, cuts, value, join_send()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fetch of pieces runs behind every send whose list is on the queue,
    /// and ahead of the first held with its submission's lists and every
    /// later one (sends go to the queue in their order), whichever are held.
    #[test]
    fn a_fetch_runs_behind_only_the_sends_on_the_queue() {
        assert_eq!(sends_on_queue(9, &[]), 9);
        assert_eq!(sends_on_queue(9, &[7]), 6);
        assert_eq!(sends_on_queue(9, &[8, 7, 9]), 6);
        assert_eq!(sends_on_queue(9, &[1]), 0);
        // (Never past the count, whatever is held.)
        assert_eq!(sends_on_queue(3, &[12]), 3);
    }

    /// The list stands first, in the first part; every later part begins
    /// one list on, and no part is cut ahead of the lists it comes with.
    #[test]
    fn the_sync_list_joins_the_first_part() {
        // Runs at 0 (a prelude, then its list), 2, 3; parts begin at runs 0
        // and 2.
        let mut firsts = vec![0, 2, 3];
        sync_first(&mut firsts);
        assert_eq!(firsts, vec![0, 3, 4]);
        let cuts: Vec<usize> = [0, 2].iter().map(|&n| firsts[n]).collect();
        // `send_parts` drops a cut at 0: the list and the first run go in
        // one part, the third run in the next.
        assert_eq!(cuts.into_iter().filter(|&c| c > 0 && c < 5).collect::<Vec<_>>(), vec![4]);
    }

    /// A held send leaves the held ones once its lists are sent, and a
    /// fetch sent meanwhile runs ahead of it.
    #[test]
    fn a_held_send_is_on_the_queue_once_its_lists_are_sent() {
        let n = u64::MAX - 7;
        hold(n);
        assert!(held().contains(&n));
        let mut sent = false;
        sent_with(n, || sent = true);
        assert!(sent);
        assert!(!held().contains(&n));
    }
}
