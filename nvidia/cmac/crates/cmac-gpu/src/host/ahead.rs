//! What the layer's own sends ahead of a graphics submission wait for, and
//! what they leave behind for the lists that follow them in the same call.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 74d9a04 (first in
//! v0.7.8), `crates/larp-gpu/src/host.rs` (`async_texture_uploads`,
//! `private_texture_batch`, `card_return_states`, `publish_card_send`),
//! 2026-12-22.
//!
//! - `CMAC_CARD_PRELUDE`: the lists that bring copies in the card's memory up
//!   to date go in the submission's own call. Vodka ships it off. Here they go
//!   there already (`crate::foldsends`, measured before it was taken), but
//!   without the two things vodka found it to need, so the switch is on and
//!   those are in: `0` sends them in calls of their own, as vodka does.
//!   1. A call is one stretch for buffer states: what a list promoted to the
//!      copy state or moved to a shader's read stays there to the end of the
//!      call. The title's lists of the same call read those buffers, so each
//!      held list ends by moving its buffers back to the common state
//!      ([`card_return_states`]).
//!   2. The number of a send of changed ranges says that the card has them
//!      once a fetch reads it ([`super::QUEUE_ORDER`]). A held list's number
//!      is only reserved when it is recorded, and published when the list goes
//!      to the queue ([`publish`]): a fetch of another thread between the two
//!      would take the card's older bytes for a shader's writes and put them
//!      over the title's newer ones.
//! - `CMAC_TEXTURE_ASYNC_UPLOAD`: an upload into textures that no view and
//!   no list can name yet does not wait for the compute flights in the air.
//!   Off in vodka; on here unless `0`, by the owner's word of 2026-12-22.

use super::*;

/// `CMAC_CARD_PRELUDE`, read once: on unless `0`.
pub(super) fn card_prelude() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(
        &ON,
        "CMAC_CARD_PRELUDE",
        "card copies brought up to date in the submission's own call",
    )
}

/// `CMAC_TEXTURE_ASYNC_UPLOAD`, read once: on unless `0`.
pub(super) fn async_textures() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(
        &ON,
        "CMAC_TEXTURE_ASYNC_UPLOAD",
        "uploads into textures nothing can read yet do not wait for compute work",
    )
}

/// Whether a texture in `current` has to be moved for a use in `wanted`. With
/// `enabled` ([`async_textures`]) one that rests in a state that holds a copy's
/// read as well is read where it is: moved, it would lose the rest of its
/// state and need a second move back.
pub(super) fn mip_transition_needed(current: D3D12_RESOURCE_STATES, wanted: D3D12_RESOURCE_STATES, enabled: bool) -> bool {
    current != wanted && !(enabled && wanted == D3D12_RESOURCE_STATE_COPY_SOURCE && copy_source(current))
}

fn copy_source(state: D3D12_RESOURCE_STATES) -> bool {
    state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0 != 0
}

/// Whether no compute list in the air can name one of a batch's `textures`:
/// all had their texture (`complete`), none was drained or asked for by a slot
/// before. `sources`: the states of the textures its copies read, which had a
/// drain before and so keep the wait whatever their state.
pub(super) fn private_batch<'a>(
    enabled: bool,
    complete: bool,
    mut textures: impl Iterator<Item = &'a crate::texevents::Hosted>,
    mut sources: impl Iterator<Item = D3D12_RESOURCE_STATES>,
) -> bool {
    enabled && complete && sources.all(copy_source) && textures.all(|h| h.private_upload())
}

/// The states a send-up list leaves a card copy and its hashes in, to be moved
/// back to the common state: `left`, the copy's after its copies, pairs and
/// the move for the hash pass; `hashed`, whether a hash pass read it. The hash
/// pass reads even a copy declared for the first time with no bytes sent up.
pub(super) fn card_return_states(
    left: Option<D3D12_RESOURCE_STATES>,
    hashed: bool,
) -> (Option<D3D12_RESOURCE_STATES>, Option<D3D12_RESOURCE_STATES>) {
    if hashed {
        (Some(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE), Some(D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
    } else {
        (left, None)
    }
}

/// Send `number` is on the graphics queue, or goes there before `order`, the
/// guard of [`super::QUEUE_ORDER`], is let go. (No other submission reserves a
/// number in between: the submission lock.)
pub(super) fn publish(order: &mut u64, number: u64) {
    debug_assert!(*order < number, "send {number} published after {}", *order);
    *order = (*order).max(number);
}

impl Host {
    /// Before a send of texture uploads to the graphics queue, as
    /// [`Host::graphics_send`]; `private` ones ([`private_batch`]) without the
    /// wait for the compute flights in the air. Compute submissions from here
    /// on go behind them either way.
    pub(super) fn texture_upload_order(&self, kind: usize, private: bool) {
        if private {
            self.sends_made.store(true, Ordering::Relaxed);
        } else {
            self.graphics_send(kind, |_| false);
        }
    }

    /// A closed list of [`Host::card_before`]: held for the submission's call
    /// (`held`), its number published there, or sent now.
    pub(super) fn send_card(&self, list: ID3D12CommandList, held: Option<u64>) {
        let list = match held {
            Some(number) => {
                let list = crate::foldsends::hold(list);
                if list.is_none() {
                    crate::foldsends::card_held(number);
                }
                list
            }
            None => Some(list),
        };
        if let Some(list) = list {
            // SAFETY: a closed list and our queue.
            self.with_queue(crate::queues::GRAPHICS, |q| unsafe { q.ExecuteCommandLists(&[Some(list)]) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn card_prelude_returns_promoted_and_explicit_states() {
        let copied = Some(D3D12_RESOURCE_STATE_COPY_DEST);
        assert_eq!(card_return_states(None, false), (None, None));
        assert_eq!(card_return_states(copied, false), (copied, None));
        for left in [None, copied, Some(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)] {
            assert_eq!(
                card_return_states(left, true),
                (Some(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE), Some(D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
            );
        }
    }

    #[test]
    fn a_deferred_card_send_is_published_when_it_runs() {
        let mut published = 12;
        let reserved = published + 1;
        // A fetch before the call skips the ranges stamped with `reserved`.
        assert!(reserved > published);
        publish(&mut published, reserved);
        assert_eq!(published, 13);
    }

    fn hosted() -> Arc<crate::texevents::Hosted> {
        // (An RGBA8 texture of 64 by 64 with seven levels, never made.)
        let key = [3, 0, 0, 0, 64, 0, 64, 0x70001, 28, 1, 0, 0x109, 0, 0];
        let shape = crate::texevents::handle_shape(&key, 0).expect("the texture's layout");
        crate::texevents::Hosted::for_handle_test(&shape)
    }

    #[test]
    fn async_upload_only_skips_wait_for_complete_private_batches() {
        let (a, b) = (hosted(), hosted());
        let batch = |enabled, complete, source: Option<D3D12_RESOURCE_STATES>| {
            private_batch(enabled, complete, [&*a, &*b].into_iter(), source.into_iter())
        };
        assert!(!batch(false, true, None));
        assert!(!batch(true, false, None));
        assert!(batch(true, true, None));
        assert!(!batch(true, true, Some(D3D12_RESOURCE_STATE_COPY_DEST)));
        assert!(!batch(true, true, Some(a.rest())));
        b.set_sent(7);
        assert!(!batch(true, true, None));
        assert!(!batch(true, true, Some(a.rest() | D3D12_RESOURCE_STATE_COPY_SOURCE)));
    }

    #[test]
    fn combined_copy_source_needs_neither_move_nor_restore() {
        let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
        let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        let rest = read | src;
        assert!(mip_transition_needed(rest, src, false));
        assert!(!mip_transition_needed(rest, src, true));
        assert!(!mip_transition_needed(rest, rest, true));
        assert!(mip_transition_needed(read, src, true));
        assert!(mip_transition_needed(src, rest, true));
        assert!(mip_transition_needed(rest, D3D12_RESOURCE_STATE_COPY_DEST, true));
    }
}
