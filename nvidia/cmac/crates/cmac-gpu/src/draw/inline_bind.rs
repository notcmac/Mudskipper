//! The draw side of the inline table views (`crate::pipeline::inline_v2`, `CMAC_INLINE_COMPUTE_V2` and
//! `CMAC_INLINE_GRAPHICS_BIND`): which of a program's two pipelines a dispatch or a draw runs, and the words the inline
//! one reads its views' slots from.
//!
//! After vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0, commit e71f45ab581e2a6e4562e3dd4413ee72a29add5b,
//! `crates/larp-gpu/src/draw/inline_bind.rs`, 2026-12-22. There the promoted views' own resolver makes a slot for each
//! view at the bind; here the stage's table list has made it, as it has for a view bound as a table
//! (`State::bind_promoted_tables`), and the word written is the slot that table would be pointed at.
use super::*;
use crate::pipeline::inline_v2::{self, InlinePlan, InlineView, Take};

/// The pipeline a dispatch of `p` runs: its inline sibling where one was made before the world, else `p`. One load of a
/// flag where there is none in the run. `beer`: Beer RR follows the program, whose pipelines are that chain's own.
#[inline]
pub(super) fn pick(p: &HostPipeline, beer: bool) -> &HostPipeline {
    if beer || !inline_v2::ready() {
        return p;
    }
    inline_v2::sibling_of(p).unwrap_or(p)
}

/// What a direct dispatch of stock pipeline `p` runs (2026-12-23, the self-tuning's B2): the pipeline bound, the one
/// the dispatch's hooks read (Ray Reconstruction, the light estimate, the groups: what runs today, also when a tuned
/// sibling is bound in its place), the duel's ticket and the shadow check asked for.
pub(super) struct Picked<'a> {
    pub(super) p: &'a HostPipeline,
    pub(super) hooks: &'a HostPipeline,
    pub(super) ticket: Option<crate::tune::Ticket>,
    pub(super) check: Option<crate::tune::siblings::Check>,
}

/// [`pick`] for a direct dispatch, with the self-tuning's siblings (`crate::tune::siblings`): with none made in the
/// run (every run with `CMAC_TUNE` off) one load more than [`pick`], and exactly [`pick`]'s choice. Beer RR's programs
/// are never tuned; indirect dispatches keep [`pick`] (they run the original).
#[inline]
pub(super) fn pick_dispatch(p: &HostPipeline, beer: bool) -> Picked<'_> {
    let today = pick(p, beer);
    if !beer
        && crate::tune::siblings::ready()
        && let Some(t) = crate::tune::siblings::pick(p)
    {
        return Picked { p: t.bind.unwrap_or(today), hooks: today, ticket: t.ticket, check: t.check };
    }
    Picked { p: today, hooks: today, ticket: None, check: None }
}

/// The pipeline a draw of `p` binds: its inline sibling where one was made before the world
/// (`CMAC_INLINE_GRAPHICS_BIND=1`), else `p`.
#[inline]
pub(super) fn pick_pair(p: &HostPipeline) -> &HostPipeline {
    if !inline_v2::pairs_ready() {
        return p;
    }
    inline_v2::sibling_of_pair(p).unwrap_or(p)
}

/// The slot a view's word names: the list's for its entry, or the null slot where the list has none of its own (its
/// table not placed, an entry past it, bytes named by their place).
#[inline]
fn token(word: Option<u32>, null: u32) -> u32 {
    match word {
        Some(word) if word & cmac_shader::emit::BYTES_IN_HEAP == 0 => word & PACKED_SLOT_MASK,
        _ => null,
    }
}

impl State {
    /// Writes the moved views' slots into the stage's user data `values`, from the lists `table_lists` just made for it.
    pub(super) fn inline_words(&mut self, compute: bool, plan: &InlinePlan, values: &mut [u32]) {
        let host = match self.heaps[0] {
            0 => None,
            heap => {
                let heap = crate::descriptor::heap(heap as This);
                heap.host().map(|host| (std::ptr::from_ref(heap) as usize, host))
            }
        };
        // (No view heap: `table_lists` dropped the dispatch before this.)
        let Some((heap_key, host)) = host else { return };
        let null = host.title_null();
        let mut raw = false;
        // The views of a table mostly follow one another: its list is looked up once.
        let mut at_hand: (u8, Option<&[u32]>) = (0, None);
        for (n, view) in plan.views.iter().enumerate() {
            if n == 0 || at_hand.0 != view.slot {
                at_hand = (view.slot, self.placed_words(compute, view.slot));
            }
            let word = at_hand.1.and_then(|list| list.get(view.entry as usize)).copied();
            raw |= view.take != Take::Slot;
            let by_place = word.is_some_and(|word| word & cmac_shader::emit::BYTES_IN_HEAP != 0);
            let value = match word {
                Some(word) if by_place && view.take == Take::Bytes => word,
                _ => {
                    if word.is_none() || by_place {
                        once!(slot = view.slot, entry = view.entry, "inline v2: a view's list has no slot for it, it reads the null view");
                    }
                    token(word, null)
                }
            };
            if let Some(at) = values.get_mut(usize::from(view.index)) {
                *at = value;
            }
        }
        if !raw {
            return;
        }
        // Version 1's raw views: each a raw view of its bytes, with its shift over the slot.
        for view in plan.views.iter().filter(|view| view.take != Take::Slot) {
            let Some(value) = values.get_mut(usize::from(view.index)) else { continue };
            if *value & cmac_shader::emit::BYTES_IN_HEAP != 0 {
                continue;
            }
            if host.typed_at(*value)
                && let Some(twin) = self.inline_twin(host, heap_key, compute, view, *value)
            {
                *value = twin;
            }
            *value = pack_table_word(*value, host);
        }
    }

    /// The slot of a raw view of the bytes the typed buffer view at slot `typed` shows, for a stage that takes it raw,
    /// as a promoted table view has it (`State::raw_twin` in `promoted.rs`, after vodka 17b0a51): of a staged view the
    /// one it has for all lists, of any other a single slot of this list's. None where there can be none: the typed
    /// view stays.
    fn inline_twin(
        &mut self,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        compute: bool,
        view: &InlineView,
        typed: u32,
    ) -> Option<u32> {
        use crate::descriptor::stage::{self, Twin};
        let staged = if stage::region_in(&host.heap) { stage::twin(typed) } else { None };
        match staged {
            Some(Twin::Shown(twin)) => return Some(twin),
            Some(Twin::Refused) => return None,
            Some(Twin::Unasked) | None => {}
        }
        let shown = self.view_recorded(compute, view.slot, view.entry)?;
        if staged.is_some() {
            return stage::make_twin(typed, &shown);
        }
        let twin = self.single(heap_key, host)?;
        if host.raw_twin(twin, &shown) {
            return Some(twin);
        }
        // (Not written: the list's next single view takes it.)
        self.singles.1.push(twin);
        None
    }

    /// The view recorded at `entry` of the table bound at root parameter `slot`; none for no table, an entry past its
    /// heap, no record, and a view of nothing.
    fn view_recorded(&self, compute: bool, slot: u8, entry: u32) -> Option<View> {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else { return None };
        if entry >= self.heap_of(table).map_or(0, |heap| entries_in(heap, table)) {
            return None;
        }
        // Not while the title rewrites a persistent table.
        let described = self.table_slots[usize::from(compute)]
            .get(usize::from(slot))
            .filter(|s| s.table == table)
            .map_or(Described::None, |s| s.described);
        let _table = match described {
            Described::Persistent(i) => crate::list::table_reading(i),
            _ => None,
        };
        crate::descriptor::view(table + u64::from(entry) * 32).filter(|v| !crate::descriptor::stage::of_nothing(v))
    }

    /// The words of the list the stage reads at this bind for the table at root parameter `slot`.
    fn placed_words(&self, compute: bool, slot: u8) -> Option<&[u32]> {
        let placed = self.scratch.starts.iter().rfind(|p| p.slot == slot)?;
        let words = match placed.source {
            Source::Own(first) => self.scratch.words.get(first..)?,
            Source::Kept(n) => self.own_tables.words(n),
            Source::Table(at) => &self.built_ref_opt(compute, at).filter(|built| built.made)?.words,
        };
        words.get(..placed.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_v2_writes_the_lists_slot_without_its_shift_or_the_null_slot() {
        assert_eq!(token(Some(0x34567), 9), 0x34567);
        assert_eq!(token(Some(0x3000_0021), 9), 0x21, "a shift packed into the word is not the slot's");
        assert_eq!(token(Some(cmac_shader::emit::BYTES_IN_HEAP | 0x21), 9), 9, "bytes named by their place");
        assert_eq!(token(None, 9), 9);
    }
}
