//! The draw state where a title recording begins in a host list that holds
//! another one before it (a carrier, `crate::host`'s `carrying`): what
//! [`State::reset`] is to a host list of its own, with no native call.
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later,
//! efb4938), crates/larp-gpu/src/draw.rs: `begin_segment`, `inherited_from`,
//! `stale_defaults`, `restore_defaults`. vodka keeps the fixed-function state
//! back until a draw; here the title's calls set it on the host list at once
//! (`State::set_viewports` and the others), so only what a recording did not
//! set is put right, before its first draw. SPDX-License-Identifier:
//! GPL-3.0-or-later.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use super::{IndexView, SlotTable, State, VertexView, emit_topology, park_constants};
use crate::host::HostList;
use crate::object::This;

/// What an earlier recording of the carrier may have left on the host list
/// ([`State::inherited`]).
const VIEWPORTS: u8 = 1;
const SCISSORS: u8 = 1 << 1;
const BLEND: u8 = 1 << 2;
const STENCIL: u8 = 1 << 3;
const DEPTH_BOUNDS: u8 = 1 << 4;
const TOPOLOGY: u8 = 1 << 5;
const TARGETS: u8 = 1 << 6;

/// The last word of a root UAV's key once its recording is over, plus the part
/// ([`State::set_root_uavs_aside`]): no bind asks for one (those ask for 0 or for a
/// register's number).
const ASIDE: u64 = 1 << 32;

/// Which of it is set, by the title in one recording.
#[derive(Clone, Copy, Default)]
struct Fixed {
    viewports: bool,
    scissors: bool,
    blend: bool,
    stencil: bool,
    depth_bounds: bool,
    topology: bool,
    targets: bool,
}

impl Fixed {
    fn bits(self) -> u8 {
        u8::from(self.viewports) * VIEWPORTS
            | u8::from(self.scissors) * SCISSORS
            | u8::from(self.blend) * BLEND
            | u8::from(self.stencil) * STENCIL
            | u8::from(self.depth_bounds) * DEPTH_BOUNDS
            | u8::from(self.topology) * TOPOLOGY
            | u8::from(self.targets) * TARGETS
    }
}

/// What a recording that set `title` leaves for the next. A pass of the layer's
/// sets a viewport, a scissor rectangle, a topology and targets of its own on
/// the way, so those four are taken as left whatever the title set.
fn left_behind(title: Fixed) -> u8 {
    title.bits() | VIEWPORTS | SCISSORS | TOPOLOGY | TARGETS
}

/// Of `inherited`, what the recording that draws now has not set itself.
fn stale(inherited: u8, title: Fixed) -> u8 {
    inherited & !title.bits()
}

impl State {
    /// A title recording begins, with `pipeline` bound, in the open host list
    /// `list` behind another one.
    ///
    /// What the title set goes, as at its reset: a title list begins with no
    /// heaps, root arguments, input buffers, targets, viewports or scissors, and
    /// with the blend factor, stencil reference and depth bounds at their
    /// defaults. Of what the host list was given nothing is taken as set either:
    /// the first bind sets the heaps, the root signature, the pipeline and every
    /// root argument again, as in a list of its own. (vodka keeps those that
    /// stayed the same. Here more than one part of the engine now remembers what a
    /// list has bound, and the heap behind a title's heap may be another by then:
    /// a set too many costs little, one too few draws with the wrong views.)
    ///
    /// What is kept for the list's commands until it has run stays held: its
    /// dynamic slots, the views made at them, the objects held for it, its upload
    /// blocks and its place in the order of lists. They are given back where any
    /// list's are, once the whole list has run ([`State::tables_done`],
    /// [`State::clear`]). Of what finds them again only that stays which goes by a
    /// view's own host object and never by an address or a table of the title's
    /// (`host_views`, `list_views`, `promoted_bundles`, the staged views' memo).
    /// The lists of the title's tables are made anew ([`State::part`], as where a
    /// list is cut): their constants were copied from title memory at the end of the
    /// recording before, and the title's frame memory may hold another object's by
    /// now (`crate::fillclose`: black and white flashes).
    /// (`heap_pass_owed` is 0 here: the close of the recording before waited for it,
    /// `crate::list::settle`.)
    ///
    /// Not kept, beside the bound state: what the host list's input buffers were
    /// recorded from (a recording that sets none must not find those of the one
    /// before as its own; the next draw that reads them records them anew, null
    /// ones too); where the promoted constant views read, and with it the replays
    /// that stand on that, and the constants filled once a list (a new recording
    /// may name the same memory for other bytes, and the fills held for the last
    /// recording's end have been done); and the clamp the next dispatch may share.
    pub(crate) fn begin_segment(&mut self, list: &HostList, pipeline: This) {
        use crate::host::Reuse;
        self.mark_used();
        self.inherited |= left_behind(self.fixed());
        // (Taken back: whatever a pass of the layer's left set in the list, all of
        // it is set anew.)
        let _ = list.pass_state_left();
        self.host_pipeline = 0;
        // (With no root signature known no root argument is, `Sent::begin`.)
        self.host_roots = [0; 2];
        self.host_heaps = [0; 2];
        self.input_vertex = None;
        self.input_index = None;
        self.host_vertex.list = None;
        self.promoted_kept.clear();
        self.memo.once.clear();
        self.clamp_run = None;
        self.heap_tables = Default::default();
        // Every list of a table, a bundle's words and a view found by its bytes'
        // place is kept under the part it was made in: those of the recording
        // before are found no more.
        self.part += 1;
        self.set_root_uavs_aside();

        self.hud_radar_group = 0;
        self.gi_bind = None;
        self.pipeline = pipeline as usize;
        self.heaps = [0; 2];
        if crate::rev5::bindings() {
            for root in self.graphics.drain(..).chain(self.compute.drain(..)) {
                park_constants(&mut self.spare, root);
            }
        }
        self.graphics.reuse();
        self.compute.reuse();
        self.vertex[..std::mem::take(&mut self.vertex_end)].fill(VertexView::default());
        self.index = IndexView::default();
        self.targets.reuse();
        self.depth = 0;
        self.targets_key = 0;
        self.depth_state = 0;
        self.targets_noted = None;
        self.topology = 0;
        self.topology_set = false;
        self.target_handles.reuse();
        self.depth_handle = 0;
        self.targets_set = false;
        self.target_views.reuse();
        self.depth_view = None;
        self.viewports.reuse();
        self.scissors.reuse();
        self.hud_scissors.reuse();
        self.blend = None;
        self.stencil = None;
        self.depth_bounds = None;
        self.quad_mask = None;
        self.quad_classed = None;
        // (The host list's empty rectangles, if it has them, count as left by
        // the recording before.)
        self.quad_hidden = false;
        self.quad_bits = 0;
        #[cfg(feature = "diagnostics")]
        {
            self.quad_unused = false;
            self.views.reuse();
        }
        // The tables the title bound: a new list has none bound.
        self.table_slots.iter_mut().flatten().for_each(SlotTable::forget);
    }

    /// The root UAVs' slots of the recordings before are found by no address any
    /// more: the next bind of one looks for its copy anew. Slot and copy stay
    /// held, for the commands that name them. (`State::native_slot`'s entry has no
    /// address: a view of nothing, the same for every recording.)
    fn set_root_uavs_aside(&mut self) {
        let of_before: Vec<_> = self.root_uav_slots.keys().filter(|key| key.2 == 0).copied().collect();
        for key in of_before {
            if let Some(slot) = self.root_uav_slots.remove(&key) {
                self.root_uav_slots.insert((key.0, key.1, ASIDE + self.part), slot);
            }
        }
    }

    /// Which of the fixed-function state the title set in this recording.
    fn fixed(&self) -> Fixed {
        Fixed {
            viewports: !self.viewports.is_empty(),
            scissors: !self.scissors.is_empty(),
            blend: self.blend.is_some(),
            stencil: self.stencil.is_some(),
            depth_bounds: self.depth_bounds.is_some(),
            topology: self.topology_set,
            targets: self.targets_set,
        }
    }

    /// Before the first draw of a recording that follows another in `list`:
    /// what that one left there and this one did not set is put back to what a
    /// host list has after its reset. No viewport and no scissor rectangle (one
    /// of no area: nothing is drawn through it), no target, the blend factor all
    /// ones, the stencil reference zero, the depth bounds the whole range, the
    /// topology undefined.
    #[cold]
    pub(super) fn settle_inherited(&mut self, list: &HostList) {
        let stale = stale(std::mem::take(&mut self.inherited), self.fixed());
        if stale & TARGETS != 0 {
            // SAFETY: an open list.
            unsafe { list.list.quiet().OMSetRenderTargets(0, None, false, None) };
            // (p08-s2's count: a target set of ours; nothing while `CMAC_AMD_W0_COUNTERS` is off.)
            crate::amd_speed::draw_indirect::own_targets_set();
            // (p08-s4: the next title set is made.)
            self.same_targets.forget();
        }
        if stale & TOPOLOGY != 0 {
            emit_topology(list, 0);
        }
        if stale & VIEWPORTS != 0 {
            super::viewports(list, &[D3D12_VIEWPORT::default()]);
        }
        if stale & SCISSORS != 0 {
            super::scissors(list, &[RECT::default()]);
        }
        if stale & BLEND != 0 {
            super::blend_factor(list, Some(&[1.0; 4]));
        }
        if stale & STENCIL != 0 {
            super::stencil_ref(list, 0);
        }
        if stale & DEPTH_BOUNDS != 0 {
            super::depth_bounds(list, 0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_recording_sets_itself_is_not_put_back() {
        let before = Fixed { blend: true, viewports: true, ..Default::default() };
        let left = left_behind(before);
        assert_eq!(left & (STENCIL | DEPTH_BOUNDS), 0, "never set: at the list's defaults");
        let all = Fixed {
            viewports: true,
            scissors: true,
            blend: true,
            stencil: true,
            depth_bounds: true,
            topology: true,
            targets: true,
        };
        assert_eq!(stale(left, all), 0);
        assert_eq!(stale(left, Fixed { viewports: true, ..Default::default() }), BLEND | SCISSORS | TOPOLOGY | TARGETS);
    }

    #[test]
    fn a_recording_begins_with_nothing_of_the_one_before() {
        let (list, _log) = crate::host::pix_test_support::mock_host_list();
        let mut state = State::default();
        (state.pipeline, state.heaps) = (5, [7, 8]);
        (state.host_pipeline, state.host_roots, state.host_heaps) = (9, [5, 6], [7, 8]);
        (state.topology, state.topology_set) = (4, true);
        state.stencil = Some(3);
        state.viewports.push(D3D12_VIEWPORT::default());
        (state.vertex_end, state.part) = (3, 4);
        state.heap_tables[0] = (list.id(), [7, 8], 9);
        state.root_uav_slots.insert((7, 0x1000, 0), (11, None));
        state.root_uav_slots.insert((7, 0, 5), (12, None));
        state.begin_segment(&list, std::ptr::null());
        // Lists of tables are of another part, no address finds a slot of before, and the slots stay held.
        assert_eq!((state.vertex_end, state.part, state.heap_tables[0].0), (0, 5, 0));
        assert!(!state.root_uav_slots.contains_key(&(7, 0x1000, 0)));
        assert_eq!(state.root_uav_slots.get(&(7, 0x1000, ASIDE + 5)).map(|s| s.0), Some(11));
        assert_eq!(state.root_uav_slots.get(&(7, 0, 5)).map(|s| s.0), Some(12));
        assert_eq!((state.pipeline, state.heaps), (0, [0; 2]));
        assert!(!state.topology_set && state.stencil.is_none() && state.viewports.is_empty());
        // Nothing the host list has is taken as set for the new recording.
        assert_eq!((state.host_pipeline, state.host_roots, state.host_heaps), (0, [0; 2], [0; 2]));
        assert_ne!(state.inherited & STENCIL, 0);
        assert_eq!(state.inherited & BLEND, 0);
    }
}
