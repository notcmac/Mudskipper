//! What a title list has set, apart from what its host list was given
//! (fps survey B1, `crate::list::split`): the part of [`State`] a host list
//! that continues the title's list from the middle needs, as
//! [`State::replay`] puts it back after a cut.
//!
//! Stage 0 (`MUD_THIN_SPLIT=verify`): a light pass keeps a [`TitleState`]
//! from the title's state calls alone, beside the translation, and at the
//! places a list would be split it is compared with the translator's own
//! ([`State::title`]). The setters here do what [`State`]'s do to these
//! fields, and nothing on a host list.

use super::{IndexView, Root, State, VertexView};
use crate::object::This;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

/// The title-visible part of [`State`].
#[derive(Debug, Clone, Default)]
pub(crate) struct TitleState {
    pipeline: usize,
    heaps: [usize; 2],
    graphics: Vec<Root>,
    compute: Vec<Root>,
    vertex: [VertexView; 32],
    index: IndexView,
    topology: u32,
    topology_set: bool,
    target_handles: Vec<u64>,
    depth_handle: u64,
    targets_set: bool,
    viewports: Vec<D3D12_VIEWPORT>,
    scissors: Vec<RECT>,
    blend: Option<[f32; 4]>,
    stencil: Option<u32>,
    depth_bounds: Option<[f32; 2]>,
    /// Root constants' memory let go of when their slot took another kind
    /// of argument, for the next constants (the light pass runs on the
    /// title's threads at every state call: no allocation where a slot only
    /// changes kind). Not part of what the title has set.
    spare: Spare,
}

/// [`TitleState::spare`]: a copy holds none.
#[derive(Debug, Default)]
struct Spare(Vec<Vec<u32>>);

impl Clone for Spare {
    fn clone(&self) -> Self {
        Spare::default()
    }
}

/// The most root constants' buffers kept spare.
const SPARE_MOST: usize = 64;

/// The fields of [`TitleState`], by name, for [`TitleState::differs`] (in
/// its order).
pub(crate) const FIELDS: [&str; 13] = [
    "pipeline",
    "heaps",
    "graphics roots",
    "compute roots",
    "vertex buffers",
    "index buffer",
    "topology",
    "targets",
    "viewports",
    "scissors",
    "blend factor",
    "stencil reference",
    "depth bounds",
];

fn floats_same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn viewport_floats(v: &D3D12_VIEWPORT) -> [f32; 6] {
    [v.TopLeftX, v.TopLeftY, v.Width, v.Height, v.MinDepth, v.MaxDepth]
}

impl TitleState {
    /// The pipeline the title has bound.
    pub(crate) fn pipeline(&self) -> This {
        self.pipeline as This
    }

    /// After the title's reset of its list ([`State::reset`]): all as at
    /// first but the pipeline (the memory kept).
    pub(crate) fn reset(&mut self, pipeline: This) {
        self.pipeline = pipeline as usize;
        self.heaps = [0; 2];
        for compute in [false, true] {
            let roots = std::mem::take(self.roots(compute));
            for root in roots {
                self.let_go(root);
            }
        }
        self.vertex = Default::default();
        self.index = IndexView::default();
        self.topology = 0;
        self.topology_set = false;
        self.target_handles.clear();
        self.depth_handle = 0;
        self.targets_set = false;
        self.viewports.clear();
        self.scissors.clear();
        self.blend = None;
        self.stencil = None;
        self.depth_bounds = None;
    }

    /// A root argument replaced: its constants' buffer kept spare.
    fn let_go(&mut self, root: Root) {
        if let Root::Constants(mut values) = root
            && self.spare.0.len() < SPARE_MOST
        {
            values.clear();
            self.spare.0.push(values);
        }
    }

    /// Root argument `slot` set to `root` (as `super::set`), what it held
    /// let go ([`Self::let_go`]).
    fn put(&mut self, compute: bool, slot: u32, root: Root) {
        let roots = self.roots(compute);
        let at = slot as usize;
        if roots.len() <= at {
            roots.resize(at + 1, Root::None);
        }
        let was = std::mem::replace(&mut roots[at], root);
        self.let_go(was);
    }

    pub(crate) fn set_pipeline(&mut self, pipeline: This) {
        self.pipeline = pipeline as usize;
    }

    /// The heaps, each in its place by whether it holds samplers
    /// (`samplers`, as `crate::descriptor::heap(h).samplers()` says).
    pub(crate) fn set_heaps(&mut self, heaps: &[This], samplers: impl Fn(This) -> bool) {
        self.heaps = [0; 2];
        for &h in heaps {
            if !h.is_null() {
                self.heaps[usize::from(samplers(h))] = h as usize;
            }
        }
    }

    fn roots(&mut self, compute: bool) -> &mut Vec<Root> {
        if compute { &mut self.compute } else { &mut self.graphics }
    }

    pub(crate) fn set_table(&mut self, compute: bool, slot: u32, handle: u64) {
        self.put(compute, slot, Root::Table(handle));
    }

    pub(crate) fn set_constants(&mut self, compute: bool, slot: u32, values: &[u32], offset: u32) {
        let s = slot as usize;
        if !matches!(self.roots(compute).get(s), Some(Root::Constants(_))) {
            let fresh = self.spare.0.pop().unwrap_or_default();
            self.put(compute, slot, Root::Constants(fresh));
        }
        let roots = self.roots(compute);
        if let Root::Constants(c) = &mut roots[s] {
            let end = offset as usize + values.len();
            if c.len() < end {
                c.resize(end, 0);
            }
            c[offset as usize..end].copy_from_slice(values);
        }
    }

    /// A root view (its engine size is found again where it is bound,
    /// `crate::rootsize`).
    pub(crate) fn set_view(&mut self, compute: bool, slot: u32, address: u64) {
        self.put(compute, slot, Root::View(address));
    }

    pub(crate) fn set_index_buffer(&mut self, view: Option<&IndexView>) {
        self.index = view.copied().unwrap_or_default();
    }

    pub(crate) fn set_vertex_buffers(&mut self, start: u32, views: &[VertexView]) {
        for (i, v) in views.iter().enumerate() {
            if let Some(slot) = self.vertex.get_mut(start as usize + i) {
                *slot = *v;
            }
        }
    }

    pub(crate) fn clear_vertex_buffers(&mut self, start: u32, count: u32) {
        for slot in self.vertex.iter_mut().skip(start as usize).take(count as usize) {
            *slot = VertexView::default();
        }
    }

    pub(crate) fn set_topology(&mut self, topology: u32) {
        self.topology = topology;
        self.topology_set = true;
    }

    /// The render target and depth handles (as [`State::set_targets`]
    /// keeps them, whatever views they name).
    pub(crate) fn set_targets(&mut self, handles: &[u64], depth: u64) {
        self.target_handles.clear();
        self.target_handles.extend_from_slice(handles);
        self.depth_handle = depth;
        self.targets_set = true;
    }

    pub(crate) fn set_viewports(&mut self, viewports: &[D3D12_VIEWPORT]) {
        self.viewports.clear();
        self.viewports.extend_from_slice(viewports);
    }

    pub(crate) fn set_scissors(&mut self, rects: &[RECT]) {
        self.scissors.clear();
        self.scissors.extend_from_slice(rects);
    }

    pub(crate) fn set_blend_factor(&mut self, factor: Option<&[f32; 4]>) {
        self.blend = factor.copied();
    }

    pub(crate) fn set_stencil_ref(&mut self, reference: u32) {
        self.stencil = Some(reference);
    }

    pub(crate) fn set_depth_bounds(&mut self, min: f32, max: f32) {
        self.depth_bounds = Some([min, max]);
    }

    /// The fields where `self` and `other` differ, by their places in
    /// [`FIELDS`] (floats compared by their bits).
    pub(crate) fn differs(&self, other: &TitleState) -> Vec<usize> {
        let viewports_same = self.viewports.len() == other.viewports.len()
            && self.viewports.iter().zip(&other.viewports).all(|(a, b)| floats_same(&viewport_floats(a), &viewport_floats(b)));
        let opt = |a: &Option<[f32; 4]>, b: &Option<[f32; 4]>| match (a, b) {
            (Some(a), Some(b)) => floats_same(a, b),
            (None, None) => true,
            _ => false,
        };
        let bounds_same = match (&self.depth_bounds, &other.depth_bounds) {
            (Some(a), Some(b)) => floats_same(a, b),
            (None, None) => true,
            _ => false,
        };
        let same = [
            self.pipeline == other.pipeline,
            self.heaps == other.heaps,
            self.graphics == other.graphics,
            self.compute == other.compute,
            self.vertex == other.vertex,
            self.index == other.index,
            self.topology == other.topology && self.topology_set == other.topology_set,
            self.target_handles == other.target_handles
                && self.depth_handle == other.depth_handle
                && self.targets_set == other.targets_set,
            viewports_same,
            self.scissors == other.scissors,
            opt(&self.blend, &other.blend),
            self.stencil == other.stencil,
            bounds_same,
        ];
        same.iter().enumerate().filter(|(_, s)| !**s).map(|(i, _)| i).collect()
    }

    /// The field at `at` ([`FIELDS`]) as text, for a mismatch's log line.
    pub(crate) fn field_text(&self, at: usize) -> String {
        match at {
            0 => format!("{:#x}", self.pipeline),
            1 => format!("{:x?}", self.heaps),
            2 => format!("{:x?}", self.graphics),
            3 => format!("{:x?}", self.compute),
            4 => format!("{:x?}", self.vertex.iter().filter(|v| **v != VertexView::default()).collect::<Vec<_>>()),
            5 => format!("{:x?}", self.index),
            6 => format!("{} (set {})", self.topology, self.topology_set),
            7 => format!("{:x?} depth {:#x} (set {})", self.target_handles, self.depth_handle, self.targets_set),
            8 => format!("{:?}", self.viewports.iter().map(viewport_floats).collect::<Vec<_>>()),
            9 => format!("{:?}", self.scissors.iter().map(|r| (r.left, r.top, r.right, r.bottom)).collect::<Vec<_>>()),
            10 => format!("{:?}", self.blend),
            11 => format!("{:?}", self.stencil),
            12 => format!("{:?}", self.depth_bounds),
            _ => String::new(),
        }
    }
}

impl State {
    /// Stage 1: a fresh state (after [`State::reset`]) takes on what the
    /// title had set where its list was split, all but the render targets,
    /// which the segment's stream sets again from their records
    /// (`crate::list::thin`); then [`State::replay`] puts what goes straight
    /// onto a host list on the segment's. Root views' engine sizes are found
    /// again here, as [`State::set_view`] finds them.
    pub(crate) fn adopt(&mut self, title: &TitleState) {
        self.pipeline = title.pipeline;
        self.heaps = title.heaps;
        self.graphics = title.graphics.clone();
        self.compute = title.compute.clone();
        self.root_sizes = Default::default();
        for (compute, roots) in [(false, &title.graphics), (true, &title.compute)] {
            for (at, root) in roots.iter().enumerate() {
                if let Root::View(address) = root {
                    let size = crate::rootsize::bound(compute, *address);
                    let sizes = &mut self.root_sizes[usize::from(compute)];
                    if size != 0 || at < sizes.len() {
                        if sizes.len() <= at {
                            sizes.resize(at + 1, 0);
                        }
                        sizes[at] = size;
                    }
                }
            }
        }
        self.vertex = title.vertex;
        self.index = title.index;
        self.topology = title.topology;
        self.topology_set = title.topology_set;
        self.viewports = title.viewports.clone();
        self.scissors = title.scissors.clone();
        self.blend = title.blend;
        self.stencil = title.stencil;
        self.depth_bounds = title.depth_bounds;
    }

    /// What the title has set in this list ([`TitleState`]).
    pub(crate) fn title(&self) -> TitleState {
        TitleState {
            pipeline: self.pipeline,
            heaps: self.heaps,
            graphics: self.graphics.clone(),
            compute: self.compute.clone(),
            vertex: self.vertex,
            index: self.index,
            topology: self.topology,
            topology_set: self.topology_set,
            target_handles: self.target_handles.clone(),
            depth_handle: self.depth_handle,
            targets_set: self.targets_set,
            viewports: self.viewports.clone(),
            scissors: self.scissors.clone(),
            blend: self.blend,
            stencil: self.stencil,
            depth_bounds: self.depth_bounds,
            spare: Spare::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_setters_keep_what_the_states_lazy_setters_keep() {
        // (The setters that need no host list: the same calls on both.)
        let mut state = State::default();
        let mut light = TitleState::default();
        let p = 0x1234 as This;
        state.reset(p);
        light.reset(p);
        state.set_table(false, 2, 0xabc0);
        light.set_table(false, 2, 0xabc0);
        state.set_constants(true, 1, &[1, 2, 3], 2);
        light.set_constants(true, 1, &[1, 2, 3], 2);
        state.set_constants(true, 1, &[9], 0);
        light.set_constants(true, 1, &[9], 0);
        state.set_view(true, 4, 0x5000);
        light.set_view(true, 4, 0x5000);
        let vb = [VertexView { address: 0x100, size: 64, stride: 16 }, VertexView { address: 0x200, size: 32, stride: 8 }];
        state.set_vertex_buffers(3, &vb);
        light.set_vertex_buffers(3, &vb);
        state.clear_vertex_buffers(4, 1);
        light.clear_vertex_buffers(4, 1);
        let ib = IndexView { address: 0x900, size: 12, format: 42 };
        state.set_index_buffer(Some(&ib));
        light.set_index_buffer(Some(&ib));
        let q = 0x5678 as This;
        state.set_pipeline(q);
        light.set_pipeline(q);
        assert_eq!(state.title().differs(&light), Vec::<usize>::new());
        // A root signature's slot set again with another kind.
        state.set_table(true, 1, 0xdead0);
        assert_eq!(state.title().differs(&light), vec![3]);
        light.set_table(true, 1, 0xdead0);
        assert!(state.title().differs(&light).is_empty());
        // A reset forgets everything but the pipeline it is given.
        state.reset(p);
        light.reset(p);
        assert!(state.title().differs(&light).is_empty());
    }

    #[test]
    fn a_fresh_state_adopts_all_but_the_targets() {
        let mut light = TitleState::default();
        light.reset(0x1234 as This);
        light.set_table(false, 1, 0x40);
        light.set_constants(true, 0, &[1, 2], 0);
        light.set_view(true, 3, 0x9000);
        light.set_vertex_buffers(0, &[VertexView { address: 0x100, size: 64, stride: 16 }]);
        light.set_topology(4);
        light.set_viewports(&[D3D12_VIEWPORT { Width: 1.0, Height: 2.0, ..Default::default() }]);
        light.set_scissors(&[RECT { left: 1, top: 2, right: 3, bottom: 4 }]);
        light.set_blend_factor(Some(&[0.25; 4]));
        light.set_stencil_ref(9);
        light.set_depth_bounds(0.0, 0.5);
        let mut state = State::default();
        state.reset(0x1234 as This);
        state.adopt(&light);
        assert!(state.title().differs(&light).is_empty(), "{:?}", state.title().differs(&light));
        // The targets come from the segment's own stream.
        light.set_targets(&[0x10], 0);
        assert_eq!(state.title().differs(&light), vec![7]);
    }

    #[test]
    fn a_slot_that_changes_kind_keeps_its_constants_right_and_its_memory() {
        let mut light = TitleState::default();
        let mut state = State::default();
        for round in 0..3u32 {
            light.set_constants(false, 0, &[round, 2, 3], 0);
            state.set_constants(false, 0, &[round, 2, 3], 0);
            light.set_table(false, 0, 0x100);
            state.set_table(false, 0, 0x100);
            light.set_constants(false, 0, &[7], 1);
            state.set_constants(false, 0, &[7], 1);
            assert!(state.title().differs(&light).is_empty(), "round {round}");
        }
        // (The constants' buffer went spare and came back: one at most spare now.)
        assert!(light.spare.0.len() <= 1);
        light.reset(std::ptr::null());
        state.reset(std::ptr::null());
        assert!(state.title().differs(&light).is_empty());
        assert!(light.spare.0.len() <= SPARE_MOST);
    }

    #[test]
    fn differences_are_told_by_field_and_floats_by_their_bits() {
        let mut a = TitleState::default();
        let mut b = TitleState::default();
        a.set_depth_bounds(f32::NAN, 1.0);
        b.set_depth_bounds(f32::NAN, 1.0);
        assert!(a.differs(&b).is_empty(), "the same NaN is the same");
        b.set_topology(4);
        b.set_targets(&[0x10, 0], 0x20);
        b.set_stencil_ref(7);
        assert_eq!(a.differs(&b), vec![6, 7, 11]);
        assert_eq!(FIELDS[6], "topology");
        assert!(b.field_text(7).contains("0x20"));
        a.set_viewports(&[D3D12_VIEWPORT { Width: 2560.0, Height: 1440.0, MaxDepth: 1.0, ..Default::default() }]);
        assert_eq!(a.differs(&b), vec![6, 7, 8, 11]);
    }
}
