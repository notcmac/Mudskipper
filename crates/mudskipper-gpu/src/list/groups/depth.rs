//! Depth writes before a barrier group made precise (`MUD_DEPTH_PRECISE`;
//! on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good); `0` or `off` turns it off; A/B-able in every build with
//! `MUD_AB=<s>,MUD_DEPTH_PRECISE`; 2026-12-14).
//!
//! A texture barrier with depth or stencil writes before cannot go into the
//! group's global barrier (the runtime refuses depth writes before in one,
//! measured), so until now the whole call was a full drain: a null
//! unordered access barrier, 24-55 a frame in heavy traffic, all of them of
//! this kind. That drain does not even order depth writes by the
//! specification (it orders shader writes).
//!
//! With the switch, such a barrier becomes a transition of the depth
//! texture's host copy to the legacy state its accesses after need
//! ([`after_state`]): `DEPTH_WRITE` to shader resource and depth read, to a
//! copy or resolve source, to a copy destination. A legacy transition
//! waits for the depth writes and makes them visible (and readable, where
//! the depth is compressed) to every later use of the texture in the
//! state, by any stage, through any heap: correct by the specification, in
//! the same place in the list. The host's own state tracking then knows the
//! state (`crate::list::ensure_state`), so later uses move it on as before.
//! Write after write (depth targets again) needs nothing: the rasterizer
//! orders depth writes to one target. A discard after needs nothing.
//! The other barriers of the call are made precise as before
//! ([`super::plan_with`]); only when nothing is left to drain is the drain
//! avoided (counted on the barrier line).
//!
//! Anything not understood stays as before (the drain): other accesses
//! before beside the depth ones, accesses after a depth texture cannot be
//! in through a legacy state (unordered access: the colour twin's), a
//! texture placed in another's memory or without a host copy, two states
//! asked of one texture in one call.

use super::{Item, Scopes, Texture, access, sync};
use crate::object::This;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Legacy states (`D3D12_RESOURCE_STATES`).
pub(crate) mod state {
    pub(crate) const DEPTH_WRITE: u32 = 0x10;
    pub(crate) const DEPTH_READ: u32 = 0x20;
    pub(crate) const NON_PIXEL_SHADER_RESOURCE: u32 = 0x40;
    pub(crate) const PIXEL_SHADER_RESOURCE: u32 = 0x80;
    pub(crate) const COPY_DEST: u32 = 0x400;
    pub(crate) const COPY_SOURCE: u32 = 0x800;
    pub(crate) const RESOLVE_SOURCE: u32 = 0x2000;
}

/// Whether it is on now (`MUD_DEPTH_PRECISE`, on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good);
/// `0` or `off` turns it off; or its phase of `MUD_AB`).
pub(crate) fn on() -> bool {
    #[cfg(windows)]
    if let Some(on) = crate::ab::pick("MUD_DEPTH_PRECISE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| wanted(std::env::var("MUD_DEPTH_PRECISE").ok().as_deref()))
}

/// `MUD_DEPTH_PRECISE`'s text: on unset, off for `0` or `off`
/// ([`crate::switch::on_unless_off`]; on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good)). Pure.
fn wanted(value: Option<&str>) -> bool {
    crate::switch::on_unless_off(value)
}

/// For a barrier with depth (or stencil) writes before: `Some(Some(state))`
/// the legacy state the texture moves to, `Some(None)` nothing to order (a
/// discard after, or depth writes again); `None` when it is not such a
/// barrier or not understood (it stays as before). Pure.
pub(crate) fn after_state(s: &Scopes) -> Option<Option<u32>> {
    const DEPTH: u32 = access::DEPTH_STENCIL_WRITE | access::DEPTH_STENCIL_READ;
    let before = s.access_before;
    if s.sync_before == sync::NONE
        || before & access::NO_ACCESS != 0
        || before & access::DEPTH_STENCIL_WRITE == 0
        || before & !DEPTH != 0
        || (s.sync_before | s.sync_after) & sync::SPLIT != 0
    {
        return None;
    }
    if s.sync_after == sync::NONE || s.access_after & access::NO_ACCESS != 0 {
        // Nothing after (a discard): nothing to order.
        return Some(None);
    }
    let after = s.access_after;
    const READS: u32 = access::DEPTH_STENCIL_READ | access::SHADER_RESOURCE | access::COPY_SOURCE | access::RESOLVE_SOURCE;
    if after == access::COMMON {
        return None;
    }
    if after & access::DEPTH_STENCIL_WRITE != 0 {
        // Depth writes again (with depth reads): the rasterizer orders them.
        return (after & !DEPTH == 0).then_some(Some(state::DEPTH_WRITE));
    }
    if after == access::COPY_DEST {
        return Some(Some(state::COPY_DEST));
    }
    if after & !READS != 0 {
        return None;
    }
    let mut out = 0;
    if after & access::DEPTH_STENCIL_READ != 0 {
        out |= state::DEPTH_READ;
    }
    if after & access::SHADER_RESOURCE != 0 {
        out |= state::NON_PIXEL_SHADER_RESOURCE | state::PIXEL_SHADER_RESOURCE;
    }
    if after & access::COPY_SOURCE != 0 {
        out |= state::COPY_SOURCE;
    }
    if after & access::RESOLVE_SOURCE != 0 {
        out |= state::RESOLVE_SOURCE;
    }
    Some(Some(out))
}

/// A call's barriers split: the depth textures' moves (resource, legacy
/// state; one per texture), and the barriers left for the plan. With no
/// barrier taken the moves are empty and the rest is all of them. Pure but
/// for `kind`.
pub(crate) fn split(items: &[Item], kind: impl Fn(This) -> Texture) -> (Vec<(This, u32)>, Vec<Item>) {
    let mut moves: Vec<(This, u32)> = Vec::new();
    let mut rest = Vec::with_capacity(items.len());
    for item in items {
        let Item::Texture(t) = item else {
            rest.push(*item);
            continue;
        };
        let Some(wanted) = after_state(&t.scopes) else {
            rest.push(*item);
            continue;
        };
        if !matches!(kind(t.resource), Texture::Plain | Texture::Twin) {
            rest.push(*item);
            continue;
        }
        let Some(state) = wanted else { continue };
        match moves.iter().find(|m| m.0 == t.resource) {
            Some(&(_, s)) if s == state => {}
            // Two states asked of one texture: left to the drain.
            Some(_) => rest.push(*item),
            None => moves.push((t.resource, state)),
        }
    }
    (moves, rest)
}

/// Since the last barrier line: depth textures moved, calls whose depth
/// barriers were taken, of them those that would have drained and did not.
static STATS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A call's `moves` were recorded; `avoided`: the call drained without the
/// switch and does not now.
pub(crate) fn note(moves: usize, avoided: bool) {
    STATS[0].fetch_add(moves as u64, Relaxed);
    STATS[1].fetch_add(1, Relaxed);
    if avoided {
        STATS[2].fetch_add(1, Relaxed);
    }
}

/// For the barrier line: per frame, if anything was taken.
pub(crate) fn line(frames: f64) -> Option<String> {
    let [moved, calls, avoided] = STATS.each_ref().map(|a| a.swap(0, Relaxed) as f64 / frames);
    (calls > 0.0).then(|| {
        format!(
            "; depth writes before (MUD_DEPTH_PRECISE): {calls:.0} calls, {moved:.0} depth textures moved, {avoided:.0} full drains avoided"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Plan, TextureBarrier, plan_with};
    use super::*;

    /// `MUD_DEPTH_PRECISE` on by default since 2026-12-14 (the user's drive 01:13 with the fps plan's switches: heavy traffic 36 → 43 fps, 1% low 10 → 21; the user: it felt really good).
    #[test]
    fn depth_writes_before_are_precise_by_default() {
        assert!(wanted(None), "unset: on");
        assert!(wanted(Some("")) && wanted(Some("1")) && wanted(Some(" on ")));
        assert!(!wanted(Some("0")) && !wanted(Some(" off ")));
    }

    fn scopes(sync_before: u32, access_before: u32, sync_after: u32, access_after: u32) -> Scopes {
        Scopes { sync_before, sync_after, access_before, access_after }
    }

    fn texture(s: Scopes, resource: usize) -> Item {
        Item::Texture(TextureBarrier {
            scopes: s,
            layout_before: 0xf,
            layout_after: 6,
            resource: resource as This,
            subresources: [0, 1, 0, 1, 0, 2],
            flags: 0,
        })
    }

    const DSW: u32 = access::DEPTH_STENCIL_WRITE;
    const DSR: u32 = access::DEPTH_STENCIL_READ;
    const SRV: u32 = access::SHADER_RESOURCE;

    #[test]
    fn depth_writes_then_reads_become_the_read_state() {
        let s = scopes(sync::DEPTH_STENCIL, DSW, sync::PIXEL_SHADING, SRV);
        assert_eq!(after_state(&s), Some(Some(0xc0)));
        let s = scopes(sync::DEPTH_STENCIL, DSW, sync::DEPTH_STENCIL | sync::PIXEL_SHADING, SRV | DSR);
        assert_eq!(after_state(&s), Some(Some(0xe0)));
        let s = scopes(sync::DEPTH_STENCIL, DSW | DSR, sync::DEPTH_STENCIL, DSR);
        assert_eq!(after_state(&s), Some(Some(state::DEPTH_READ)));
        let s = scopes(sync::DEPTH_STENCIL, DSW, sync::COPY, access::COPY_SOURCE);
        assert_eq!(after_state(&s), Some(Some(state::COPY_SOURCE)));
        let s = scopes(sync::DEPTH_STENCIL, DSW, sync::COPY, access::COPY_DEST);
        assert_eq!(after_state(&s), Some(Some(state::COPY_DEST)));
        let s = scopes(sync::DEPTH_STENCIL, DSW, sync::RESOLVE, access::RESOLVE_SOURCE);
        assert_eq!(after_state(&s), Some(Some(state::RESOLVE_SOURCE)));
    }

    #[test]
    fn writes_again_and_discards_need_nothing_new() {
        let s = scopes(sync::DEPTH_STENCIL, DSW, sync::DEPTH_STENCIL, DSW | DSR);
        assert_eq!(after_state(&s), Some(Some(state::DEPTH_WRITE)));
        let s = scopes(sync::DEPTH_STENCIL, DSW, sync::NONE, access::NO_ACCESS);
        assert_eq!(after_state(&s), Some(None));
    }

    #[test]
    fn what_is_not_understood_stays_as_before() {
        // Not depth writes before.
        assert_eq!(after_state(&scopes(sync::PIXEL_SHADING, SRV, sync::DEPTH_STENCIL, DSW)), None);
        assert_eq!(after_state(&scopes(sync::DEPTH_STENCIL, DSR, sync::PIXEL_SHADING, SRV)), None);
        // Other accesses before beside the depth's.
        assert_eq!(after_state(&scopes(sync::DEPTH_STENCIL | sync::PIXEL_SHADING, DSW | access::UNORDERED_ACCESS, sync::PIXEL_SHADING, SRV)), None);
        // Unordered access after (the colour twin's), common, a split.
        assert_eq!(after_state(&scopes(sync::DEPTH_STENCIL, DSW, sync::COMPUTE_SHADING, access::UNORDERED_ACCESS)), None);
        assert_eq!(after_state(&scopes(sync::DEPTH_STENCIL, DSW, sync::ALL, access::COMMON)), None);
        assert_eq!(after_state(&scopes(sync::DEPTH_STENCIL, DSW, sync::SPLIT, SRV)), None);
        // A copy destination with reads.
        assert_eq!(after_state(&scopes(sync::DEPTH_STENCIL, DSW, sync::COPY, access::COPY_DEST | access::COPY_SOURCE)), None);
        // Writes again with shader reads: not one legacy state.
        assert_eq!(after_state(&scopes(sync::DEPTH_STENCIL, DSW, sync::DEPTH_STENCIL | sync::PIXEL_SHADING, DSW | SRV)), None);
    }

    #[test]
    fn the_depth_barriers_are_taken_and_the_rest_planned() {
        let depth = texture(scopes(sync::DEPTH_STENCIL, DSW, sync::PIXEL_SHADING, SRV), 1);
        let buffer = Item::Buffer(super::super::BufferBarrier {
            scopes: scopes(sync::COMPUTE_SHADING, access::UNORDERED_ACCESS, sync::PIXEL_SHADING, SRV),
            resource: 2 as This,
            offset: 0,
            size: u64::MAX,
        });
        let items = [depth, buffer];
        // Without the switch: the drain, for the target.
        assert_eq!(plan_with(&items, true, true, |_| Texture::Plain), Plan::Drain(super::super::Why::Target));
        let (moves, rest) = split(&items, |_| Texture::Plain);
        assert_eq!(moves, vec![(1 as This, 0xc0)]);
        assert_eq!(rest.len(), 1);
        assert!(matches!(plan_with(&rest, true, true, |_| Texture::Plain), Plan::Global(_)));
        // Only depth barriers: nothing left to drain.
        let (moves, rest) = split(&[depth], |_| Texture::Twin);
        assert_eq!(moves.len(), 1);
        assert_eq!(plan_with(&rest, true, true, |_| Texture::Plain), Plan::Nothing);
        // A texture placed in another's memory, or without a host copy: as
        // before.
        for kind in [Texture::Alias, Texture::Missing] {
            let (moves, rest) = split(&[depth], |_| kind);
            assert!(moves.is_empty());
            assert_eq!(rest.len(), 1);
        }
    }

    #[test]
    fn one_texture_moves_once() {
        let a = texture(scopes(sync::DEPTH_STENCIL, DSW, sync::PIXEL_SHADING, SRV), 1);
        let b = texture(scopes(sync::DEPTH_STENCIL, DSW, sync::PIXEL_SHADING, SRV), 1);
        let c = texture(scopes(sync::DEPTH_STENCIL, DSW, sync::COPY, access::COPY_SOURCE), 1);
        let discard = texture(scopes(sync::DEPTH_STENCIL, DSW, sync::NONE, access::NO_ACCESS), 3);
        let (moves, rest) = split(&[a, b, discard], |_| Texture::Plain);
        assert_eq!(moves, vec![(1 as This, 0xc0)]);
        assert!(rest.is_empty());
        // Another state of the same texture: left to the drain.
        let (moves, rest) = split(&[a, c], |_| Texture::Plain);
        assert_eq!(moves.len(), 1);
        assert_eq!(rest.len(), 1);
        assert_eq!(plan_with(&rest, true, true, |_| Texture::Plain), Plan::Drain(super::super::Why::Target));
    }

    #[test]
    fn the_line_counts_per_frame() {
        note(2, true);
        note(1, false);
        let said = line(1.0).unwrap();
        assert!(said.contains("2 calls") && said.contains("3 depth textures") && said.contains("1 full drains avoided"), "{said}");
        assert!(line(1.0).is_none());
    }
}
