//! 2026-12-22. The views a list makes at single slots of its own, found again by what they
//! show on the host (`CMAC_VIEW_CACHE_HOST_KEY`, on unless `0`/`off`/`false`).
//!
//! Most views of a table are staged once for every list (`crate::descriptor::stage`). The rest
//! are made in a single dynamic slot of the list that binds them: a constant view of bytes the
//! heap view cannot show, a view of a texture object that has no staged slot. The title makes
//! such a record anew for nearly every draw, so a cache by the record misses; the view it
//! names is the same. Here a view is found by the host resource it shows and by every word its
//! making took from the title's description.
//!
//! What makes an entry invalid, and why nothing else can:
//!
//! - **The list ends.** The slots are the list's dynamic slots, given back when its submission
//!   has run (`State::tables_done`) or its state is cleared (`State::clear`): both empty this
//!   map in the same call, so no slot another list took is ever answered.
//! - **A slot is written again.** None is, while the list holds it: `State::single` gives each
//!   out once, and every maker of a view at one writes a fresh one.
//! - **The resource is another.** The key is the host resource's own address, not the title's:
//!   a streamed texture made anew, a buffer registered or fed again and a title object
//!   released and made at the same address all give another host resource, so another key.
//!   That address cannot come to mean another resource meanwhile: the slot keeps a constants'
//!   buffer (`HostHeap::raw_at`) and the list a view's texture (`State::held`) until the slots
//!   are given back.
//! - **The view was refused.** The slot then shows a null view, and it is not kept: the next
//!   bind asks the host again.
//!
//! What a view shows is not part of it: the bytes behind a kept view are made ready at every
//! use as before (`readable`, the shadow's refresh in `table_constants`), whether the view is
//! found here or made.
//!
//! From vodka 0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), its `HostViewKey` (b28b04a and 3edc3b2,
//! `LARP_VIEW_CACHE_HOST_KEY` in `larp-gpu`'s `draw.rs`).

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::{HeldResource, State, default_on};
use crate::descriptor::View;
use crate::descriptor::host::HostHeap;

/// What a single slot shows, with the view heap it is of.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    /// A raw view of a buffer's bytes: the buffer, the first byte, the bytes.
    Raw(usize, usize, u64, u64),
    /// A shader view of a texture object: the host texture, the title's description of the
    /// view whole.
    Texture(usize, usize, Option<[u32; 10]>),
}

/// The list's single slots by what they show.
#[derive(Default)]
pub(super) struct HostViews(crate::host::FastMap<Key, u32>);

impl HostViews {
    /// The list's single slots are given back: none is answered any more.
    pub(super) fn clear(&mut self) {
        crate::host::Reuse::reuse(&mut self.0);
    }
}

fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = default_on("CMAC_VIEW_CACHE_HOST_KEY");
        tracing::info!(on, "draw: a list's own views are found again by the host resource they show (CMAC_VIEW_CACHE_HOST_KEY)");
        on
    })
}

impl State {
    /// A single slot that shows the `len` bytes from byte `offset` of `buffer` as a raw view
    /// (`HostHeap::raw_at`), found or made; and whether it was made. `once`: the bytes are the
    /// list's own fresh scratch memory, at an offset no later ask has, so they are not kept.
    pub(super) fn raw_single(
        &mut self,
        heap_key: usize,
        host: &HostHeap,
        buffer: &ID3D12Resource,
        (offset, len): (u64, u64),
        once: bool,
    ) -> Option<(u32, bool)> {
        let key = (!once && enabled()).then(|| Key::Raw(heap_key, buffer.as_raw() as usize, offset, len));
        if let Some(key) = &key
            && let Some(&index) = self.host_views.0.get(key)
        {
            return Some((index, false));
        }
        let index = self.single(heap_key, host)?;
        if host.raw_at(index, buffer, offset, len)
            && let Some(key) = key
        {
            self.host_views.0.insert(key, index);
        }
        Some((index, true))
    }

    /// A single slot that shows `view` (`HostHeap::make_held`: a null view if the host cannot),
    /// found or made, with the resource it shows held by the list.
    ///
    /// Found only for a shader view of a texture object: its making is a function of the host
    /// texture and the view's words alone. A buffer's view is of whatever host copy answers for
    /// its bytes at its making, a placed view of what lies at its address and an unordered view
    /// of a texture or its twin: each is made at every ask, as before.
    pub(super) fn held_single(&mut self, heap_key: usize, host: &HostHeap, view: &View) -> Option<u32> {
        let key = match view {
            View::Shader(resource, desc) if *resource != 0 && enabled() => {
                crate::resource::host_copy(*resource as crate::object::This)
                    .map(|copy| Key::Texture(heap_key, copy.texture.as_raw() as usize, *desc))
            }
            _ => None,
        };
        if let Some(key) = &key
            && let Some(&index) = self.host_views.0.get(key)
        {
            return Some(index);
        }
        let index = self.single(heap_key, host)?;
        if let Some(resource) = host.make_held(index, view) {
            // (The texture may have been made anew between the look and the making: the slot is
            // kept only under the texture it shows.)
            if let Some(key @ Key::Texture(_, texture, _)) = key
                && resource.as_raw() as usize == texture
            {
                self.host_views.0.insert(key, index);
            }
            self.held.push(HeldResource(resource));
        }
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view is another when any word its making takes is: the heap, the host resource (a
    /// texture streamed in anew, a buffer made again), the bytes, the description.
    #[test]
    fn a_view_is_found_only_by_everything_its_making_took() {
        let mut views = HostViews::default();
        let desc = |format: u32| {
            let mut words = [0; 10];
            (words[0], words[1]) = (format, 4);
            Some(words)
        };
        views.0.insert(Key::Texture(1, 0x1000, desc(98)), 7);
        views.0.insert(Key::Raw(1, 0x1000, 256, 512), 8);
        let find = |key| views.0.get(&key).copied();
        assert_eq!(find(Key::Texture(1, 0x1000, desc(98))), Some(7));
        assert_eq!(find(Key::Texture(1, 0x2000, desc(98))), None, "the texture made anew");
        assert_eq!(find(Key::Texture(1, 0x1000, desc(99))), None, "another format");
        assert_eq!(find(Key::Texture(1, 0x1000, None)), None, "the whole texture");
        assert_eq!(find(Key::Texture(2, 0x1000, desc(98))), None, "another heap");
        assert_eq!(find(Key::Raw(1, 0x1000, 256, 512)), Some(8));
        assert_eq!(find(Key::Raw(1, 0x2000, 256, 512)), None, "the buffer made again");
        assert_eq!(find(Key::Raw(1, 0x1000, 0, 512)), None);
        assert_eq!(find(Key::Raw(1, 0x1000, 256, 256)), None);
        views.clear();
        assert!(views.0.is_empty(), "the slots were given back");
    }
}
