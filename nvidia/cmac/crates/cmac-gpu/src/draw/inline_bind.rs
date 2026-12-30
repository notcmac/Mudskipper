//! The draw side of the inline table views (`crate::pipeline::inline_v2`, `CMAC_INLINE_COMPUTE_V2` and
//! `CMAC_INLINE_GRAPHICS_BIND`): which of a program's two pipelines a dispatch or a draw runs, and the words the inline
//! one reads its views' slots from.
//!
//! There the promoted views' own resolver makes a slot for each view at the bind; here the stage's table list has made
//! it, as it has for a view bound as a table (`State::bind_promoted_tables`), and the word written is the slot that
//! table would be pointed at.
use super::*;
use crate::pipeline::inline_v2::{self, InlinePlan, InlineView, Take};
use crate::pipeline::nvidia_turns;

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
/// are never tuned; indirect dispatches keep [`pick`] (they run the original; a forced sibling only with
/// `CMAC_AMD_INDIRECT_SIBLINGS` on an AMD card, [`pick_indirect`]).
#[inline]
pub(super) fn pick_dispatch(p: &HostPipeline, beer: bool) -> Picked<'_> {
    let today = pick(p, beer);
    if !beer
        && crate::tune::siblings::ready()
        && let Some(t) = crate::tune::siblings::pick(p)
    {
        return Picked { p: t.bind.unwrap_or(today), hooks: today, ticket: t.ticket, check: t.check };
    }
    // (p05-s3, 2026-12-26, `CMAC_AMD_P05S3_TWIN` on an AMD card: the twin's shadow check of 39f0 around the stock
    // pipeline's own dispatch, which runs as today; only where the stock pipeline is what runs today, so the bind is
    // the plain translation's. One load more without it, on every card.)
    if !beer
        && crate::amd_speed::shader_replace::p05s3_twin::ready()
        && std::ptr::eq(today, p)
        && let Some(check) = crate::amd_speed::shader_replace::p05s3_twin::pick(p)
    {
        return Picked { p: today, hooks: today, ticket: None, check: Some(check) };
    }
    // (Translator plan phase 3, 2026-12-28, `CMAC_AMD_HAND_TWIN` on an AMD card: the hand twin's check, likewise.
    // One load more without it.)
    if !beer
        && crate::amd_speed::shader_replace::hand_twin::ready()
        && std::ptr::eq(today, p)
        && let Some(check) = crate::amd_speed::shader_replace::hand_twin::pick(p)
    {
        return Picked { p: today, hooks: today, ticket: None, check: Some(check) };
    }
    // (2026-12-30, `CMAC_NVIDIA_PROGRAM_TURNS`, a measurement: a named program's two forms by turns, and the comparison
    // of what they write, around the stock pipeline's own dispatch. One load more without it.)
    if !beer && nvidia_turns::ready() {
        if let Some(check) = nvidia_turns::compare(p) {
            return Picked { p, hooks: today, ticket: None, check: Some(check) };
        }
        return Picked { p: nvidia_turns::pick(p, today).unwrap_or(today), hooks: today, ticket: None, check: None };
    }
    Picked { p: today, hooks: today, ticket: None, check: None }
}

/// What an indirect dispatch of stock pipeline `stock` binds, `today` being [`pick`]'s choice for it
/// (2026-12-26, the AMD speed plan's p02-s1, `crate::amd_speed::draw_indirect::indirect_siblings`):
/// with `CMAC_AMD_INDIRECT_SIBLINGS` on an AMD card its forced sibling where the layout is today's,
/// else `today`. Everything but the bind keeps reading `today` (the hooks stay on stock). Off, and
/// on any other card: `today`, after three loads.
#[inline]
pub(super) fn pick_indirect<'a>(stock: &'a HostPipeline, today: &'a HostPipeline, beer: bool) -> &'a HostPipeline {
    use crate::amd_speed::draw_indirect::indirect_siblings as is;
    if !beer && nvidia_turns::ready() {
        return turned_indirect(stock, today);
    }
    let on = is::SWITCH.on();
    if !is::looks(beer, crate::tune::siblings::ready(), on, !on && crate::amd_speed::w0::on()) {
        return today;
    }
    forced_indirect(stock, today, on)
}

/// [`pick_indirect`] once it looks: `on` the switch (off: the W0 census alone, nothing bound).
#[inline(never)]
fn forced_indirect<'a>(stock: &'a HostPipeline, today: &'a HostPipeline, on: bool) -> &'a HostPipeline {
    use crate::amd_speed::draw_indirect::indirect_siblings as is;
    let Some(f) = crate::tune::siblings::forced_indirect(stock) else { return today };
    f.seen();
    if !on {
        is::seen_off();
        return today;
    }
    let Some(sibling) = f.sibling else {
        is::refused(is::Cause::NotMade);
        return today;
    };
    if let Some(cause) = is::refusal(&indirect_layout(today), &indirect_layout(sibling)) {
        is::refused(cause);
        return today;
    }
    f.taken();
    is::taken();
    sibling
}

/// [`pick_indirect`] with a program's two forms by turns (`CMAC_NVIDIA_PROGRAM_TURNS`): the other form where the parts
/// of the dispatch that read `today` after the bind do the same by it (the word of the first group is not written, or
/// both have it in one place).
#[inline(never)]
fn turned_indirect<'a>(stock: &'a HostPipeline, today: &'a HostPipeline) -> &'a HostPipeline {
    let Some(other) = nvidia_turns::pick(stock, today) else { return today };
    let (a, b) = (indirect_layout(today), indirect_layout(other));
    let counts = a.group_base.is_some() || b.group_base.is_some();
    let fits = a.writes_buffers == b.writes_buffers && (!counts || crate::amd_speed::draw_indirect::indirect_siblings::refusal(&a, &b).is_none());
    if fits {
        return other;
    }
    nvidia_turns::not_indirect(stock);
    today
}

/// What an indirect dispatch of `p` binds by ([`pick_indirect`]'s layout check).
fn indirect_layout(p: &HostPipeline) -> crate::amd_speed::draw_indirect::indirect_siblings::Layout {
    use windows::core::Interface;
    crate::amd_speed::draw_indirect::indirect_siblings::Layout {
        root: p.root.as_raw() as usize,
        user_data: p.stages.first().and_then(|s| s.user_data),
        group_base: group_base(p),
        writes_buffers: crate::indirect::PipelineFlags::of(p).writes_buffers,
    }
}

/// The pipeline a draw of `p` binds: its inline sibling where one was made before the world
/// (`CMAC_INLINE_GRAPHICS_BIND=1`), else `p`; with the self-tuning's pixel siblings
/// (`CMAC_TUNE_DRAWS`, the learning plan's §5b B2g, 2026-12-23) the one `crate::tune::siblings::pick_draw`
/// picks, whose ticket and check the draw call takes ([`State::tune_ticket`]). With no pixel sibling made in
/// the run (every run with it off, on every card until Gate B-px) one load more than before, and the same
/// choice. Indirect draws pick here too (`prepare_variant`).
#[inline]
pub(super) fn pick_pair(p: &HostPipeline) -> &HostPipeline {
    if crate::tune::siblings::draws_ready() {
        return pick_tuned_pair(p);
    }
    // (2026-12-30, `CMAC_NVIDIA_PROGRAM_TURNS`, a measurement, as at a dispatch: one load more without it.)
    if nvidia_turns::ready() {
        let today = inline_pair(p);
        return nvidia_turns::pick(p, today).unwrap_or(today);
    }
    inline_pair(p)
}

/// [`pick_pair`] before the self-tuning: the inline sibling or `p`.
#[inline]
fn inline_pair(p: &HostPipeline) -> &HostPipeline {
    if !inline_v2::pairs_ready() {
        return p;
    }
    inline_v2::sibling_of_pair(p).unwrap_or(p)
}

thread_local! {
    /// What [`pick_pair`] said of the draw being prepared on this thread: its ticket and check, until the draw call
    /// takes them ([`State::tune_ticket`]). Written at every pick once pixel siblings exist, so a draw dropped after
    /// its pick leaves nothing for the next one.
    static TUNE_PICK: std::cell::Cell<Option<crate::tune::siblings::Pick>> = const { std::cell::Cell::new(None) };
}

/// [`pick_pair`] once pixel siblings exist: what runs today unless the tuning picks a sibling of `p`; an inline pair
/// bound today keeps it (slot 0 is what runs today).
fn pick_tuned_pair(p: &HostPipeline) -> &HostPipeline {
    let today = inline_pair(p);
    let picked = crate::tune::siblings::pick_draw(p, !std::ptr::eq(today, p));
    let bind = picked.as_ref().and_then(|t| t.bind);
    TUNE_PICK.set(picked);
    // (sc-everything-08's counts, CMAC_AMD_W0_COUNTERS on an AMD card; nothing off.)
    crate::amd_speed::draw_indirect::tune_pick::picked(bind.is_some());
    bind.unwrap_or(today)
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
    /// The self-tuning's ticket and shadow check for the draw just prepared ([`pick_pair`], B2g), taken: at the draw
    /// call (direct, indexed, indirect: B3g and B4g's sites), so it never reaches the next draw. `None` with no pixel
    /// sibling picked (every run with `CMAC_TUNE_DRAWS` off).
    pub(super) fn tune_ticket(&mut self) -> Option<crate::tune::siblings::Pick> {
        TUNE_PICK.take()
    }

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
    /// as a promoted table view has it: of a staged view the one it has for all lists, of any other a single slot of
    /// this list's. None where there can be none: the typed view stays.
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

    /// B2g: with no pixel sibling made (`CMAC_TUNE_DRAWS` off, every card until Gate B-px) no pick is kept for the
    /// draw call.
    #[test]
    fn with_no_pixel_sibling_no_ticket_is_kept() {
        assert!(!crate::tune::siblings::draws_ready());
        assert!(TUNE_PICK.take().is_none());
    }

    #[test]
    fn inline_v2_writes_the_lists_slot_without_its_shift_or_the_null_slot() {
        assert_eq!(token(Some(0x34567), 9), 0x34567);
        assert_eq!(token(Some(0x3000_0021), 9), 0x21, "a shift packed into the word is not the slot's");
        assert_eq!(token(Some(cmac_shader::emit::BYTES_IN_HEAP | 0x21), 9), 9, "bytes named by their place");
        assert_eq!(token(None, 9), 9);
    }
}
