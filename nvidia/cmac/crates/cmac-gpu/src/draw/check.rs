//! B3's side of a dispatch (the learning plan's §5 B3, design-b3 §4.2 and §4.4): every output a
//! dispatch of a pipeline can write, as bound now, in release builds (the diagnostics-only
//! `record_views` is the model), and the two halves of one shadow check around the game's own
//! dispatch, [`State::check_begin`] and [`State::check_finish`].
//!
//! No call site yet: the integration lane puts them in `State::dispatch` (between the held window's
//! `dispatching()` and its drop, around the shared group loop), behind `tune::check::wants`. With
//! tuning off nothing here runs on any card.
//!
//! The draw form (design-px §4) adds the render targets to [`State::check_outputs`] later; the
//! enumeration takes `p.compute` from the pipeline for that.
//!
//! Cache: NONE.

// (The integration lane's call site uses these; until then they are built and tested only.)
#![allow(dead_code)]

use super::*;
use crate::tune::check::record::{self, MOST_OUTS, Out, Range};
use crate::tune::check::{self as tc, Unchecked};
use smallvec::SmallVec;

/// The subresources a texture unordered-access view writes, from its description's words
/// (`D3D12_UNORDERED_ACCESS_VIEW_DESC` in the host's layout: format, dimension, then the
/// dimension's fields), on a texture of `shape = [mips, slices, planes]`. No description: mip 0
/// of every slice. `None` for a buffer or multisampled dimension, or a range off the texture.
pub(crate) fn uav_subresources(desc: Option<&[u32; 10]>, shape: [u32; 3]) -> Option<SmallVec<[u32; 4]>> {
    let [mips, slices, planes] = shape.map(|n| n.max(1));
    let sub = |mip: u32, slice: u32, plane: u32| (mip < mips && slice < slices && plane < planes).then_some(mip + slice * mips + plane * mips * slices);
    let Some(d) = desc else {
        return (0..slices).map(|s| sub(0, s, 0)).collect();
    };
    // D3D12_UAV_DIMENSION: 2 1D, 3 1D array, 4 2D, 5 2D array, 8 3D (1, 6, 7: buffer, MSAA).
    let (mip, first, count, plane) = match d[1] {
        2 => (d[2], 0, 1, 0),
        3 => (d[2], d[3], d[4], 0),
        4 => (d[2], 0, 1, d[3]),
        5 => (d[2], d[3], d[4], d[5]),
        // (A volume's slices are its depth: one subresource for all of them.)
        8 => (d[2], 0, 1, 0),
        _ => return None,
    };
    let count = if count == u32::MAX { slices.saturating_sub(first) } else { count };
    if count == 0 {
        return None;
    }
    (first..first.checked_add(count)?).map(|s| sub(mip, s, plane)).collect()
}

/// Whether packed variant `variant` ([`crate::tune::VariantId::pack`]) is a replacement folder.
fn is_replacement(variant: u64) -> bool {
    crate::tune::VariantId::unpack(variant).replacement != 0
}

/// The table entries a stage names, of any kind (`TablePlan::named`): [`State::check_outputs`]
/// looks at the view bound at each.
fn named_entries(named: &[Option<ResourceType>]) -> impl Iterator<Item = u32> + '_ {
    named.iter().enumerate().filter(|(_, n)| n.is_some()).map(|(k, _)| k as u32)
}

/// The host texture a use of title texture `resource` reaches: the colour twin for unordered
/// access to a depth texture (`passrec::host_texture`, diagnostics-only there).
fn host_texture(resource: usize, uav: bool) -> Option<std::sync::Arc<crate::resource::HostTexture>> {
    const DEPTH_STENCIL: u32 = 0x2;
    let copy = crate::resource::host_copy_made(resource as This)?;
    if uav
        && copy.flags() & DEPTH_STENCIL != 0
        && let Some((_, Some(twin))) = crate::resource::host_side(resource as This)
    {
        return Some(twin.colour.clone());
    }
    Some(copy)
}

/// [`record::Waits`] on a `HostList`: waits that stand alone (nothing held for them), recorded
/// through `list7()`, so the title barriers held back are recorded first.
pub(crate) struct ListWaits<'a>(pub(crate) &'a HostList);

impl record::Waits for ListWaits<'_> {
    fn before_copy(&self, _buffers_only: bool) {
        crate::barriers::wait_alone(self.0, crate::barriers::Wait::CopyBefore);
    }
    fn after_copy(&self, _buffers_only: bool) {
        crate::barriers::wait_alone(self.0, crate::barriers::Wait::CopyAfter);
    }
}

/// What the caller says of the check it asks for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CheckAsk {
    /// The program (container hash) and the variant ([`crate::tune::VariantId::pack`]).
    pub(crate) program: u64,
    pub(crate) variant: u64,
    /// The twin check: the variant is the original itself.
    pub(crate) twin: bool,
    /// The classifier found group-memory atomics.
    pub(crate) lds_atomics: bool,
}

/// A check whose first half is recorded: what its second half needs.
pub(crate) struct Begun {
    ask: CheckAsk,
    outs: SmallVec<[Out; MOST_OUTS]>,
    plan: record::Plan,
    seq: u32,
}

impl State {
    /// Every output a dispatch of `p` can write as bound now (after `bind`), or why not.
    pub(super) fn check_outputs(&self, list: &HostList, p: &HostPipeline) -> Result<SmallVec<[Out; MOST_OUTS]>, Unchecked> {
        let compute = p.compute;
        let roots = self.roots_ref(compute);
        let mut ranges: Vec<Range> = Vec::new();
        let mut buffers: Vec<(usize, ID3D12Resource)> = Vec::new();
        let mut outs: SmallVec<[Out; MOST_OUTS]> = SmallVec::new();
        // A range of a buffer's host copy, by its host resource.
        let mut add = |shadow: &crate::shadow::Shadow, start: u64, len: u64, root: bool| {
            // SAFETY: a live buffer.
            let size = unsafe { shadow.buffer.GetDesc() }.Width;
            let key = shadow.buffer.as_raw() as usize;
            ranges.push(Range { key, start, end: start.saturating_add(len).min(size), size, root });
            if !buffers.iter().any(|(k, _)| *k == key) {
                buffers.push((key, shadow.buffer.clone()));
            }
        };
        for stage in &p.stages {
            let t = stage.translated();
            // (v1: a replacement's writes are not the console code's the classifier read.)
            if t.replaced {
                return Err(Unchecked::Other);
            }
            if stage.plan.memory && t.stores && t.stores_by_address {
                return Err(Unchecked::ByAddress);
            }
            if t.stores && t.host.root_srvs.contains(&cmac_shader::emit::SLOT_STRIDES) {
                return Err(Unchecked::HeapPicked);
            }
            // Table entries: every one the stage names, of any kind, and those a root constant
            // picks; the view bound there decides (an unordered one is an output). Not only those
            // named unordered: `named` keeps an entry's first used kind only, and the classifier
            // passes a store through any entry at a fixed place (`sites::leaf_refusal`), so an
            // entry first named as read could be stored through.
            for table_plan in &stage.plan.tables {
                let Some(&Root::Table(table)) = roots.get(usize::from(table_plan.slot)) else { continue };
                let mut entries: Vec<(u32, bool)> = named_entries(&table_plan.named).map(|k| (k, true)).collect();
                for index in &table_plan.indexed {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    entries.push((index.byte_offset.wrapping_add(constant << index.shift) / 32, false));
                }
                entries.sort_unstable();
                entries.dedup_by_key(|e| e.0);
                for (k, _) in entries.into_iter().filter(|&(k, _)| k < LIST_MOST) {
                    // (No view, or below no host texture: the bind leaves a null view there, which
                    // writes nothing, so there is nothing to compare.)
                    let Some(view) = crate::descriptor::view(table + u64::from(k) * 32) else { continue };
                    match &view {
                        View::Unordered(_, counter, _) if *counter != 0 => return Err(Unchecked::Counter),
                        View::Unordered(r, _, desc) if crate::resource::buffer_bytes(*r as This).is_none() => {
                            // A texture: its subresources, each in one layout that holds unordered
                            // access at this point of the list (per subresource, so a mip chain
                            // that reads mip n-1 and writes mip n is told apart).
                            let Some(tex) = host_texture(*r, true) else { continue };
                            let subs = uav_subresources(desc.as_ref(), tex.shape()).ok_or(Unchecked::Other)?;
                            let mut layouts = subs.iter().map(|&s| list.layout_of_now(&tex, s));
                            let Some(Some(layout)) = layouts.next() else { return Err(Unchecked::Layout) };
                            if !crate::barriers::holds(layout, crate::barriers::ACCESS_UNORDERED_ACCESS) || layouts.any(|l| l != Some(layout)) {
                                return Err(Unchecked::Layout);
                            }
                            outs.push(Out::Texture { texture: tex.texture.clone(), subs, layout });
                        }
                        View::Unordered(..) | View::Placed(true, ..) => {
                            if let View::Placed(true, resource, _) = &view
                                && resource[0] != 1
                            {
                                // (A placed texture's unordered-access view gets no host view.)
                                return Err(Unchecked::Other);
                            }
                            let Some((address, len)) = crate::descriptor::host::buffer_range(&view) else { return Err(Unchecked::Other) };
                            // (No host copy: the view is bound as a null one and writes nothing.)
                            let Some(shadow) = crate::descriptor::host::find_in_list(address, len.max(1)) else { continue };
                            // SAFETY: a live buffer.
                            let base = unsafe { shadow.buffer.GetGPUVirtualAddress() };
                            add(&shadow, shadow.gpu(address) - base, len, false);
                        }
                        // Read-only views: inputs.
                        _ => {}
                    }
                }
            }
            // Root UAVs: the whole bound range (to the end of the title's buffer, from 16 bytes
            // below, as `root_uav` binds it).
            for &(slot, _) in &stage.root_uavs {
                if slot == cmac_shader::emit::sites::SLOT_RT_COUNTS || crate::rt::is_positions_slot(slot) {
                    return Err(Unchecked::LayerSlots);
                }
                if slot == cmac_shader::emit::SLOT_FAULTS {
                    // Idempotent "page seen empty" marks: not compared (review B §4.1); the variant's
                    // go to a scratch buffer (`check_begin`).
                    continue;
                }
                let Some(&Root::View(address, _)) = roots.get(usize::from(slot)) else { continue };
                let Some(shadow) = crate::descriptor::host::find_in_list(address, 1) else { continue };
                // SAFETY: a live buffer.
                let base = unsafe { shadow.buffer.GetGPUVirtualAddress() };
                let offset = shadow.gpu(address) - base;
                let bias = offset & 15;
                add(&shadow, offset - bias, shadow.left(address) + bias, true);
            }
        }
        for r in record::joined(ranges) {
            let Some((_, buffer)) = buffers.iter().find(|(k, _)| *k == r.key) else { continue };
            outs.push(Out::Buffer { buffer: buffer.clone(), offset: r.start, len: r.end - r.start, root: r.root });
        }
        Ok(outs)
    }

    /// The first half of a shadow check, around the game's dispatch of `p` (bound): the outputs,
    /// the arena's plan, then save, the variant (`variant`, whose root signature must be `p`'s
    /// object), capture B and restore. `run` records the game's dispatch (the shared group loop,
    /// `run_groups`), once for the variant; the caller then records it again for the original
    /// and calls [`State::check_finish`]. `None`: refused (counted), nothing recorded.
    pub(super) fn check_begin(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        variant: &ID3D12PipelineState,
        variant_root: &ID3D12RootSignature,
        ask: CheckAsk,
        run: &mut dyn FnMut(&mut State),
    ) -> Option<Begun> {
        let refuse = |why: Unchecked| {
            tc::refused(why);
            None
        };
        if variant_root.as_raw() != p.root.as_raw() {
            return refuse(Unchecked::Root);
        }
        // (v1: a variant that is a replacement folder writes the replacement's code, not the
        // console code the outputs are listed from: refused, as a replaced original is.)
        if is_replacement(ask.variant) {
            return refuse(Unchecked::Other);
        }
        let outs = match self.check_outputs(list, p) {
            Ok(outs) => outs,
            Err(why) => return refuse(why),
        };
        let Some(host) = crate::host::host() else { return refuse(Unchecked::Arena) };
        // (B2's "the card's budget is tight" check comes with the integration lane: not tight here.)
        if let Err(why) = tc::open(&host.device, !host.is_amd(), false) {
            return refuse(why);
        }
        let plan = match record::plan(&host.device, &outs, tc::BUDGET) {
            Ok(plan) => plan,
            Err(why) => return refuse(why),
        };
        // The variant's "page seen empty" marks go to the session's scratch faults buffer, never
        // to the engine's (which acts on them in later frames).
        let faults_param = p.stages.iter().flat_map(|s| &s.root_uavs).find(|u| u.0 == cmac_shader::emit::SLOT_FAULTS).map(|u| u.1);
        let real_faults = crate::memory::faults_address();
        if faults_param.is_some() && real_faults.is_none() {
            return refuse(Unchecked::Other);
        }
        let quiet = list.list.quiet().clone();
        let recorded = tc::with_session(|s, seq| {
            let shadow = record::Shadow { list: &quiet, outs: &outs, plan: &plan, arena: &s.arena, ring: &s.ring, check: seq, seq };
            // SAFETY: a live buffer of the session's.
            let scratch = unsafe { s.faults.GetGPUVirtualAddress() };
            let faults = faults_param.zip(real_faults).map(|(param, real)| record::Faults { param, scratch, real });
            // SAFETY: an open list with `p`'s root signature and arguments bound; the variant has the
            // same root signature object; the outputs are the bound ones, in their layouts.
            let moved = unsafe { shadow.before(&ListWaits(list), variant, &p.pso, faults, &mut || run(self)) };
            (seq, moved)
        });
        let Some((seq, moved)) = recorded else { return refuse(Unchecked::Arena) };
        // What is set on the list now: the bind cache must say so.
        self.host_pipeline = p.pso.as_raw() as usize;
        BEGUN_MOVED.with(|m| m.set(moved));
        Some(Begun { ask, outs, plan, seq })
    }

    /// The second half, after the game's own dispatch: capture A, compare, read back; the check is
    /// then in flight (`tune::check::poll` reads it). The compare set its own root signature and
    /// pipeline: everything is bound again at the next bind.
    pub(super) fn check_finish(&mut self, list: &HostList, begun: Begun) {
        let quiet = list.list.quiet().clone();
        let Begun { ask, outs, plan, seq } = begun;
        // (The first half's seq and ring place: one each a check.)
        let moved = tc::finish_session(|s| {
            let shadow = record::Shadow { list: &quiet, outs: &outs, plan: &plan, arena: &s.arena, ring: &s.ring, check: seq, seq };
            // SAFETY: `check_begin` recorded the first half on this list, then the original ran.
            unsafe { shadow.after(&ListWaits(list), &s.compare) }
        });
        self.after_foreign(list);
        let Some(mut moved) = moved else { return tc::refused(Unchecked::Arena) };
        moved += BEGUN_MOVED.with(std::cell::Cell::take);
        let buffers = outs.iter().enumerate().filter(|(_, o)| o.is_buffer()).fold(0u8, |m, (i, _)| m | 1 << i);
        tc::begun(
            tc::Pending {
                seq,
                check: seq,
                frame: crate::queue::presented(),
                program: ask.program,
                variant: ask.variant,
                twin: ask.twin,
                lds_atomics: ask.lds_atomics,
                plan,
                buffers,
                fence: None,
            },
            moved,
        );
        // Its results are read once the card reached the signal behind the list.
        list.after_signal(move |fence| tc::signalled(seq, fence));
    }
}

thread_local! {
    /// What the first half of this thread's check moved, for the second's count.
    static BEGUN_MOVED: std::cell::Cell<record::Moved> = const { std::cell::Cell::new(record::Moved { copies: 0, bytes: 0 }) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subs(desc: Option<&[u32; 10]>, shape: [u32; 3]) -> Option<Vec<u32>> {
        uav_subresources(desc, shape).map(|s| s.to_vec())
    }

    /// Review [b3] check.rs:131: an entry the stage names first as read is still looked at (its
    /// bound view decides), so a store through it is compared and restored.
    #[test]
    fn every_named_entry_is_looked_at_whatever_its_first_kind() {
        let named = [Some(ResourceType::Uav), None, None, Some(ResourceType::Srv), Some(ResourceType::Cbv)];
        assert_eq!(named_entries(&named).collect::<Vec<_>>(), [0, 3, 4]);
    }

    /// Review [b3] check.rs:224: a variant that is a replacement folder is refused (v1).
    #[test]
    fn a_replacement_variant_is_refused() {
        use crate::tune::VariantId;
        assert!(is_replacement(VariantId { replacement: 1, ..VariantId::ORIGINAL }.pack()));
        assert!(!is_replacement(VariantId { knobs: 0xffff_ffff, constants: 7, ..VariantId::ORIGINAL }.pack()));
        assert!(!is_replacement(VariantId::ORIGINAL.pack()));
    }

    #[test]
    fn a_views_subresources_come_from_its_description() {
        // A 2D view of mip 1 of a 3-mip texture.
        assert_eq!(subs(Some(&[0, 4, 1, 0, 0, 0, 0, 0, 0, 0]), [3, 1, 1]), Some(vec![1]));
        // A 2D array view of mip 2, slices 1..3 of 4 (mips 3): 2 + 1*3, 2 + 2*3.
        assert_eq!(subs(Some(&[0, 5, 2, 1, 2, 0, 0, 0, 0, 0]), [3, 4, 1]), Some(vec![5, 8]));
        // All the slices from the first (-1 is "to the end").
        assert_eq!(subs(Some(&[0, 5, 0, 2, u32::MAX, 0, 0, 0, 0, 0]), [1, 4, 1]), Some(vec![2, 3]));
        // A volume: one subresource for its depth.
        assert_eq!(subs(Some(&[0, 8, 1, 0, 32, 0, 0, 0, 0, 0]), [2, 1, 1]), Some(vec![1]));
        // No description: mip 0 of every slice.
        assert_eq!(subs(None, [4, 2, 1]), Some(vec![0, 4]));
        // Off the texture, a buffer, multisampled: none.
        assert_eq!(subs(Some(&[0, 4, 3, 0, 0, 0, 0, 0, 0, 0]), [3, 1, 1]), None);
        assert_eq!(subs(Some(&[0, 1, 0, 0, 0, 0, 0, 0, 0, 0]), [1, 1, 1]), None);
        assert_eq!(subs(Some(&[0, 6, 0, 0, 0, 0, 0, 0, 0, 0]), [1, 1, 1]), None);
    }
}
