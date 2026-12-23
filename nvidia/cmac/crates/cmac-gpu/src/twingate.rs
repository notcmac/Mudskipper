//! A depth texture's colour twin is copied in and out only once a shader can reach it.
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/host.rs` `twin_asked_gate`,
//! `twin_in_should_copy` and `twin_out_targets` (`LARP_TWIN_ASKED_GATE`, on there), with the
//! `asked` marks of `resource.rs`. `CMAC_TWIN_ASKED_GATE` here, on unless `0`; off, every
//! barrier of the title's into and out of unordered access copies, as before.
//!
//! The title makes depth textures that allow unordered access too. Shaders write a colour
//! texture of ours in their place ([`crate::resource::Twin`]), and each barrier into and out of
//! the unordered access layout copies the whole texture from one to the other. Where no view
//! that a shader could write or read the twin through was ever made, both copies move bytes
//! nobody looks at: the twin is written by nobody, so the copy out brings back what the copy in
//! took.
//!
//! **What is remembered:** that a twin was asked for (`Twin::asked`), from the twin's making to
//! its end; it never goes back to "not asked". It is set where
//!
//! - a host view of the twin is made (`crate::descriptor::host`, `View::Unordered`),
//! - a barrier of the older kind names the twin (`crate::list`),
//! - and, not in More Better, at the barrier itself where the title has registered an unordered
//!   access view of the plane the twin stands for ([`look`]): the title makes such a view when
//!   it makes the texture, long before the view's first use, so the copy in before that first
//!   use is not missed.
//!
//! What is left: a view registered only between the barrier into unordered access and the first
//! dispatch that uses it. The twin then holds zeros where that dispatch writes nothing, once in
//! the texture's life. More Better has the same.
//!
//! The depth plane's own twin (a texture with a stencil plane) is made at its first view, and
//! its pass runs whenever it is made, gate or not.

use std::sync::OnceLock;

use crate::resource::Twin;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_TWIN_ASKED_GATE", "a depth texture's colour twin is copied only once a shader can reach it")
}

/// Whether nothing can have written or read `twin`'s colour texture: no copy is needed.
pub(crate) fn idle(twin: &Twin) -> bool {
    idle_asked(on(), twin.colour_asked())
}

fn idle_asked(on: bool, asked: bool) -> bool {
    on && !asked
}

/// Before a barrier of the title's takes `resource`, whose twin is `twin`, into unordered access
/// or out of it: the twin counts as asked for if the title has a view of its plane.
pub(crate) fn look(twin: &Twin, resource: usize) {
    if idle(twin)
        && if twin.has_plane() {
            crate::descriptor::host::has_registered_stencil_plane_uav(resource)
        } else {
            crate::descriptor::host::has_registered_uav(resource)
        }
    {
        twin.ask_colour();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_twin_nobody_asked_for_is_idle() {
        assert!(super::idle_asked(true, false));
        assert!(!super::idle_asked(true, true));
        assert!(!super::idle_asked(false, false));
        assert!(!super::idle_asked(false, true));
    }
}
