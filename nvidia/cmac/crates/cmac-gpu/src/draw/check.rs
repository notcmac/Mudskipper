//! B3's side of a dispatch (the learning plan's §5 B3, design-b3 §4.2 and §4.4): every output a
//! dispatch of a pipeline can write, as bound now, in release builds (the diagnostics-only
//! `record_views` is the model), and the two halves of one shadow check around the game's own
//! dispatch, [`State::check_begin`] and [`State::check_finish`].
//!
//! Called from `State::dispatch` (between the held window's `dispatching()` and its drop, around
//! the shared group loop `run_groups`) when `tune::siblings::pick` gives a check, which only
//! `tune::check::wants` starts (wave 3, 2026-12-23). With tuning off nothing here runs on any card.
//!
//! The draw form (the learning plan's §5b, B3g and B4g; design-px §4-§5): [`State::tuned_draw`]
//! is the host call of `draw.rs`'s three draw call sites (direct, indexed, the non-tile indirect
//! draw). With nothing armed it is the call as before, after one `Option` (the duel's ticket,
//! `State::tune_ticket`, taken by the caller) and one relaxed load each for the listing and the
//! draws' gate (`tune::check::draws::wants`). A duel's ticket puts B4's two timestamps around
//! the call; a check runs the variant on the saved outputs first ([`State::draw_check_begin`]):
//! the outputs are [`State::check_outputs`]'s (the graphics roots: tables, root views) and every
//! bound render target's named subresources ([`State::target_outputs`]).
//!
//! Cache: NONE.

use super::*;
use crate::tune::check::draws::{self, DrawCall, DrawFacts, Refusal};
use crate::tune::check::record::{self, MOST_OUTS, Out, Range};
use crate::tune::check::{self as tc, Unchecked};
use smallvec::SmallVec;

/// The subresources a render target view writes, from its description's words (format,
/// dimension, then the dimension's fields: the same places as an unordered view's), on a texture
/// of `shape`. `Err(true)`: a multisampled view; `Err(false)`: a buffer, a range off the texture,
/// or a plain 2D view of an array texture (what `RtvRecord::desc` makes of a view with no
/// description, whose slices are then all of them: refused).
pub(crate) fn rtv_subresources(words: [u32; 6], shape: [u32; 3]) -> Result<SmallVec<[u32; 4]>, bool> {
    // D3D12_RTV_DIMENSION: 4 2D, 6 2D multisampled, 7 2D multisampled array.
    if matches!(words[1], 6 | 7) {
        return Err(true);
    }
    if words[1] == 4 && shape[1] > 1 {
        return Err(false);
    }
    let mut d = [0u32; 10];
    d[..6].copy_from_slice(&words);
    uav_subresources(Some(&d), shape).ok_or(false)
}

/// The pixel program of graphics pipeline `p` (its pixel stage's hash, as B2 names a program),
/// 0 with none: the listing's name for a graphics bind (§5b B4g).
pub(super) fn pixel_program(p: &HostPipeline) -> u64 {
    p.stages.iter().find(|s| s.shader.stage == "pixel").and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()).unwrap_or(0)
}

/// A render target's layout a check can copy it from and back to: the render-target layout, or
/// a common one (0, the direct queue's 18).
const fn target_layout_ok(layout: u32) -> bool {
    matches!(layout, 2 | 0 | 18)
}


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

/// Whether a check of packed variant `variant` is refused as a replacement's (v1 refuses every
/// one): not when `admitted` says it is the p05-s3 twin's hand build of 39f0, made beside the
/// plain translation with a subset of its views (`crate::amd_speed::shader_replace::p05s3_twin::admitted`).
/// `admitted` is asked only for a replacement.
fn replacement_refused(variant: u64, admitted: impl FnOnce() -> bool) -> bool {
    is_replacement(variant) && !admitted()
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
    /// A draw's check: `Some(indirect)`.
    draw: Option<bool>,
}

impl State {
    /// Every output a dispatch of `p` can write as bound now (after `bind`), or why not.
    pub(super) fn check_outputs(&self, list: &HostList, p: &HostPipeline) -> Result<SmallVec<[Out; MOST_OUTS]>, Unchecked> {
        let compute = p.compute;
        let roots = self.roots_ref(compute);
        let mut ranges: Vec<Range> = Vec::new();
        let mut buffers: Vec<(usize, ID3D12Resource)> = Vec::new();
        let mut outs: SmallVec<[Out; MOST_OUTS]> = SmallVec::new();
        // (risk-2, `CMAC_AMD_READBACK_WRITERS` (AMD): which outputs the title's CPU reads; off, none.)
        let readbacks = crate::amd_speed::readback::on();
        // A range of a buffer's host copy, by its host resource.
        let mut add = |shadow: &crate::shadow::Shadow, start: u64, len: u64, root: bool| {
            let readback = readbacks && shadow.is_readback();
            // SAFETY: a live buffer.
            let size = unsafe { shadow.buffer.GetDesc() }.Width;
            let key = shadow.buffer.as_raw() as usize;
            ranges.push(Range { key, start, end: start.saturating_add(len).min(size), size, root, readback });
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
                            let readback = readbacks && crate::copyback::buffers::kept_for(*r);
                            outs.push(Out::Texture { texture: tex.texture.clone(), subs, layout, readback });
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
            outs.push(Out::Buffer { buffer: buffer.clone(), offset: r.start, len: r.end - r.start, root: r.root, readback: r.readback });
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
            // (risk-2, `CMAC_AMD_READBACK_WRITERS` (AMD): the refusal by program; off, one load.)
            if crate::amd_speed::readback::on() {
                crate::amd_speed::readback::refused(ask.program, why.words());
            }
            None
        };
        if variant_root.as_raw() != p.root.as_raw() {
            return refuse(Unchecked::Root);
        }
        // (v1: a variant that is a replacement folder writes the replacement's code, not the
        // console code the outputs are listed from: refused, as a replaced original is. p05-s3,
        // 2026-12-26: but the twin's admitted hand build, whose views are a subset of the plain
        // translation's, so every place it can write is in the original's list.)
        if replacement_refused(ask.variant, || {
            crate::amd_speed::shader_replace::p05s3_twin::admitted(ask.program, ask.variant)
                || crate::amd_speed::shader_replace::hand_twin::admitted(ask.program, ask.variant)
        }) {
            return refuse(Unchecked::Other);
        }
        let outs = match self.check_outputs(list, p) {
            Ok(outs) => outs,
            Err(why) => return refuse(why),
        };
        match self.shadow_begin(list, p, variant, ask, outs, None, run) {
            Ok(begun) => Some(begun),
            Err(why) => refuse(why),
        }
    }

    /// The part of a check's first half shared by dispatches and draws (`draw`: `Some(indirect)`):
    /// the session, the plan, the variant's faults buffer, then save, the variant, capture B and
    /// restore. `Err`: refused, nothing recorded (the caller counts it).
    #[allow(clippy::too_many_arguments)]
    fn shadow_begin(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        variant: &ID3D12PipelineState,
        ask: CheckAsk,
        outs: SmallVec<[Out; MOST_OUTS]>,
        draw: Option<bool>,
        run: &mut dyn FnMut(&mut State),
    ) -> Result<Begun, Unchecked> {
        let refuse = Err;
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
        // (Cut plan X9c: what the check records through the quiet pointer is counted as a dispatch.)
        list.list.note_compute();
        let quiet = list.list.quiet().clone();
        let recorded = tc::with_session(|s, seq| {
            let shadow = record::Shadow { list: &quiet, outs: &outs, plan: &plan, arena: &s.arena, ring: &s.ring, check: seq, seq };
            // SAFETY: a live buffer of the session's.
            let scratch = unsafe { s.faults.GetGPUVirtualAddress() };
            let graphics = draw.is_some();
            let faults = faults_param.zip(real_faults).map(|(param, real)| record::Faults { param, scratch, real, graphics });
            // SAFETY: an open list with `p`'s root signature and arguments bound; the variant has the
            // same root signature object; the outputs are the bound ones, in their layouts.
            let moved = unsafe { shadow.before(&ListWaits(list), variant, &p.pso, faults, &mut || run(self)) };
            (seq, moved)
        });
        let Some((seq, moved)) = recorded else { return refuse(Unchecked::Arena) };
        // What is set on the list now: the bind cache must say so.
        self.host_pipeline = p.pso.as_raw() as usize;
        BEGUN_MOVED.with(|m| m.set(moved));
        Ok(Begun { ask, outs, plan, seq, draw })
    }

    /// Every bound render target a draw writes: the subresources its view names, in their
    /// layout now (design-px §4.1). A target with no host copy is a null view and writes nothing.
    pub(super) fn target_outputs(&self, list: &HostList) -> Result<SmallVec<[Out; MOST_OUTS]>, DrawRefusedWhy> {
        let mut outs = SmallVec::new();
        for record in &self.target_views {
            let Some(tex) = host_texture(record.resource as usize, false) else { continue };
            // (A target with a host copy but no description is still bound, with a default view, and written:
            // never left out of the compare.)
            let Some(desc) = record.desc() else { return Err(DrawRefusedWhy::Check(Unchecked::Other)) };
            // SAFETY: a render target view's description is 24 bytes, six words (`RtvRecord`).
            let words: [u32; 6] = unsafe { std::mem::transmute_copy(&desc) };
            let subs = rtv_subresources(words, tex.shape()).map_err(|msaa| {
                if msaa { DrawRefusedWhy::Draw(Refusal::Msaa) } else { DrawRefusedWhy::Check(Unchecked::Other) }
            })?;
            let mut layouts = subs.iter().map(|&s| list.layout_of_now(&tex, s));
            let Some(Some(layout)) = layouts.next() else { return Err(DrawRefusedWhy::Check(Unchecked::Layout)) };
            if !target_layout_ok(layout) || layouts.any(|l| l != Some(layout)) {
                return Err(DrawRefusedWhy::Check(Unchecked::Layout));
            }
            // (A render target the CPU reads back, risk-2: off, false.)
            let readback = crate::amd_speed::readback::on() && crate::copyback::buffers::kept_for(record.resource as usize);
            outs.push(Out::Texture { texture: tex.texture.clone(), subs, layout, readback });
        }
        Ok(outs)
    }

    /// The host call of a draw (`draw.rs`'s three call sites, after the HUD scissors and the
    /// front-end viewport are set): the call as before with nothing running; B4's pair around it
    /// for a duel's `ticket` (§5b B4g); a draw counted for the listing; or, when the draws' gate
    /// gives one, the shadow check (B3g) with the game's own call between its halves.
    ///
    /// The draws' gate is asked first, a duel's ticket after it (2026-12-24, as a dispatch's
    /// `tune::siblings::pick` does): a duel of a variant proved only in this run arms B3's
    /// tripwire (`check::EVERY_TRIPWIRE`) on the stock pipeline, whose draws carry tickets in the
    /// duel's original arm; asked after the ticket, the tripwire never ran on a draw. A draw the
    /// gate takes is checked and not timed: its frame is spoiled for the duel (`draws::wants`).
    pub(super) fn tuned_draw(&mut self, list: &HostList, ticket: Option<crate::tune::Ticket>, facts: DrawFacts, call: DrawCall<'_>) {
        let check = draws::wants(self.host_pipeline);
        if check.is_none()
            && let Some(t) = ticket
        {
            // (The held barriers first, so the first timestamp is after them: as for a dispatch.)
            let _: &ID3D12GraphicsCommandList = &list.list;
            crate::cardzones::duel::before(list, &t);
            // SAFETY: an open list with everything set.
            unsafe { call.issue(&list.list) };
            crate::cardzones::duel::after(list);
            return;
        }
        crate::cardzones::duel::list_drawn(list);
        if let Some(ask) = check {
            // (The original is the title's own pipeline, bound now: the armed stock pipeline. Peeked, never
            // made or waited for; a quad mask, tile or inline pipeline bound in its place is not checked.)
            let bound = self.host_pipeline;
            let original = crate::pipeline::peek_host_pipeline(self.pipeline as This).filter(|p| p.pso.as_raw() as usize == bound);
            let begun = match original {
                Some(original) => self.draw_check_begin(list, original, ask, facts, &call),
                None => {
                    draws::refused(Refusal::Other);
                    None
                }
            };
            // SAFETY: as below; the original's pipeline is bound again by the first half.
            unsafe { call.issue(&list.list) };
            if let Some(begun) = begun {
                self.check_finish(list, begun);
            }
            return;
        }
        // SAFETY: an open list with everything set.
        unsafe { call.issue(&list.list) };
    }

    /// A draw check's first half (design-px §4.2 steps 1-5): the refusals of v1, the outputs
    /// (the graphics roots' and the targets'), then the shared core with the variant's draw
    /// issued exactly as the game's. `None`: refused (counted), nothing recorded.
    pub(super) fn draw_check_begin(&mut self, list: &HostList, original: &HostPipeline, a: draws::Ask, facts: DrawFacts, call: &DrawCall<'_>) -> Option<Begun> {
        let variant = a.sibling.unwrap_or(original);
        match self.draw_outputs(list, original, variant, a, facts, call) {
            Ok(outs) => {
                // (Cut plan X9c: what the check records through the quiet pointer is counted as a dispatch.)
                list.list.note_compute();
                let quiet = list.list.quiet().clone();
                let mut run = |_: &mut State| {
                    // SAFETY: the draw's state is set; the variant's pipeline was just set.
                    unsafe { call.issue(&quiet) }
                };
                match self.shadow_begin(list, original, &variant.pso, a.ask, outs, Some(call.indirect()), &mut run) {
                    Ok(begun) => Some(begun),
                    Err(why) => {
                        DrawRefusedWhy::Check(why).count();
                        None
                    }
                }
            }
            Err(why) => {
                why.count();
                None
            }
        }
    }

    /// What a checked draw writes, or why it is not checked.
    fn draw_outputs(
        &self,
        list: &HostList,
        p: &HostPipeline,
        variant: &HostPipeline,
        a: draws::Ask,
        mut facts: DrawFacts,
        call: &DrawCall<'_>,
    ) -> Result<SmallVec<[Out; MOST_OUTS]>, DrawRefusedWhy> {
        facts.samples = facts.samples.max(p.samples);
        facts.depth_written |= self.depth != 0 && self.depth_state != DEPTH_READ;
        // (`query_open` and `twin_state` come from the call site: the engine opens no occlusion or
        // statistics query of its own, and the bind sets again what the depth twin's pass left,
        // `HostList::pass_state_left`, before the draw: both are false today.)
        facts.other_form |= p.mesh || p.raw.is_some();
        if let Some(r) = draws::refusal(&facts) {
            return Err(DrawRefusedWhy::Draw(r));
        }
        if variant.root.as_raw() != p.root.as_raw() {
            return Err(DrawRefusedWhy::Check(Unchecked::Root));
        }
        if is_replacement(a.ask.variant) {
            return Err(DrawRefusedWhy::Check(Unchecked::Other));
        }
        let mut outs = self.check_outputs(list, p).map_err(DrawRefusedWhy::Check)?;
        let args = call.argument_buffers();
        if outs.iter().any(|o| matches!(o, Out::Buffer { buffer, .. } if args.iter().flatten().any(|a| a.as_raw() == buffer.as_raw()))) {
            return Err(DrawRefusedWhy::Draw(Refusal::ArgsWritten));
        }
        let targets = self.target_outputs(list)?;
        if outs.len() + targets.len() > MOST_OUTS {
            return Err(DrawRefusedWhy::Check(Unchecked::TooBigTable));
        }
        outs.extend(targets);
        Ok(outs)
    }

    /// The second half, after the game's own dispatch: capture A, compare, read back; the check is
    /// then in flight (`tune::check::poll` reads it). The compare set its own root signature and
    /// pipeline: everything is bound again at the next bind.
    pub(super) fn check_finish(&mut self, list: &HostList, begun: Begun) {
        // (Cut plan X9c: what the check records through the quiet pointer is counted as a dispatch.)
        list.list.note_compute();
        let quiet = list.list.quiet().clone();
        let Begun { ask, outs, plan, seq, draw } = begun;
        // (The first half's seq and ring place: one each a check.)
        let moved = tc::finish_session(|s| {
            let shadow = record::Shadow { list: &quiet, outs: &outs, plan: &plan, arena: &s.arena, ring: &s.ring, check: seq, seq };
            // SAFETY: `check_begin` recorded the first half on this list, then the original ran.
            unsafe { shadow.after(&ListWaits(list), &s.compare) }
        });
        self.after_foreign(list);
        let Some(mut moved) = moved else {
            return if draw.is_some() { draws::refused_unchecked(Unchecked::Arena) } else { tc::refused(Unchecked::Arena) };
        };
        if draw.is_some() {
            draws::begun();
        }
        moved += BEGUN_MOVED.with(std::cell::Cell::take);
        let buffers = outs.iter().enumerate().filter(|(_, o)| o.is_buffer()).fold(0u8, |m, (i, _)| m | 1 << i);
        let readback = crate::amd_speed::readback::mask(outs.iter().map(Out::is_readback));
        // (risk-2: a texture the CPU reads among the outputs makes the program a read-back writer;
        // the one place a texture write is seen (`readback`'s limit). Off: `readback` is 0.)
        if readback & !buffers != 0 {
            crate::amd_speed::readback::wrote_texture(ask.program);
        }
        tc::begun(
            tc::Pending {
                seq,
                check: seq,
                frame: crate::queue::presented(),
                program: ask.program,
                variant: ask.variant,
                twin: ask.twin,
                lds_atomics: ask.lds_atomics,
                draw: draw.is_some(),
                indirect: draw == Some(true),
                plan,
                buffers,
                readback,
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

/// Why a draw's outputs could not be listed: a draw's refusal or B3's.
pub(super) enum DrawRefusedWhy {
    Draw(Refusal),
    Check(Unchecked),
}

impl DrawRefusedWhy {
    /// Counted as the draws' refusal (event 878).
    fn count(self) {
        match self {
            DrawRefusedWhy::Draw(r) => draws::refused(r),
            DrawRefusedWhy::Check(u) => draws::refused_unchecked(u),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Design-px §4.1: a target view's subresources (the unordered view's places); a
    /// multisampled view, a buffer and an undescribed array are refused.
    #[test]
    fn a_target_views_subresources_come_from_its_description() {
        let w = |dim: u32, a: u32, b: u32, c: u32, d: u32| [28, dim, a, b, c, d];
        // A 2D view of mip 1 of a 3-mip texture.
        assert_eq!(rtv_subresources(w(4, 1, 0, 0, 0), [3, 1, 1]).map(|s| s.to_vec()), Ok(vec![1]));
        // A 2D array view, mip 0, slices 2..4 of 4 (mips 2): 0 + 2*2, 0 + 3*2.
        assert_eq!(rtv_subresources(w(5, 0, 2, 2, 0), [2, 4, 1]).map(|s| s.to_vec()), Ok(vec![4, 6]));
        // No description on a plain texture: mip 0 (`RtvRecord::desc` makes a 2D one).
        assert_eq!(rtv_subresources(w(4, 0, 0, 0, 0), [5, 1, 1]).map(|s| s.to_vec()), Ok(vec![0]));
        assert_eq!(rtv_subresources(w(4, 0, 0, 0, 0), [1, 6, 1]), Err(false), "an array's slices are not known");
        assert_eq!(rtv_subresources(w(6, 0, 0, 0, 0), [1, 1, 1]), Err(true), "multisampled");
        assert_eq!(rtv_subresources(w(7, 0, 0, 1, 0), [1, 2, 1]), Err(true));
        assert_eq!(rtv_subresources(w(1, 0, 0, 0, 0), [1, 1, 1]), Err(false), "a buffer");
        assert!(target_layout_ok(2) && target_layout_ok(0) && !target_layout_ok(3) && !target_layout_ok(1));
    }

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

    /// p05-s3 (u-twin §2 fix 3): a replacement variant is refused unless the twin admitted it;
    /// a variant that is no replacement never asks.
    #[test]
    fn only_the_twins_admitted_replacement_is_let_through() {
        use crate::tune::VariantId;
        let replacement = VariantId { replacement: 1, ..VariantId::ORIGINAL }.pack();
        assert!(replacement_refused(replacement, || false));
        assert!(!replacement_refused(replacement, || true));
        assert!(!replacement_refused(VariantId::ORIGINAL.pack(), || panic!("asked for no replacement")));
        assert!(!replacement_refused(VariantId { knobs: 3, ..VariantId::ORIGINAL }.pack(), || panic!("asked")));
        // Off (the default, every card that is not AMD's) nothing is admitted.
        if !crate::amd_speed::shader_replace::p05s3_twin::on() {
            let program = crate::amd_speed::shader_replace::p05s3_twin::PROGRAM;
            assert!(replacement_refused(replacement, || crate::amd_speed::shader_replace::p05s3_twin::admitted(program, replacement)));
        }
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
