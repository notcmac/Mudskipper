//! Carrying out a tape's work on a host list (spec: `spec-binding.md`):
//! binding (heaps, root signature, pipeline, user data, tables, root views,
//! vertex and index buffers, targets), draws, dispatches, indirect work,
//! clears, copies and barriers.
//!
//! Host textures rest in a shader-readable state between lists. A list
//! moves a texture out of it where work needs another state (target,
//! depth, unordered access, copy), and back at the title's next barrier
//! and at its end, so the next list finds every texture resting.
//! Buffer copies need no transitions (buffers are promoted from and decay
//! to the common state); a title barrier is a UAV barrier on the host.
//!
//! What the card reads is brought up to date at submission, on the submit
//! thread, in one step per list: buffer ranges refreshed from title memory,
//! textures the title fills uploaded, constants not on 256 bytes copied to
//! upload memory, and ranges shaders may write snapshotted, so that after
//! the list ran only the words the card changed go back to title memory.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use mudskipper_shader::RootType;
use mudskipper_shader::emit::{SLOT_FAULTS, SLOT_MEMORY, SLOT_STRIDES, USER_DISPATCH_THREADS_X, USER_ROOT_ADDRESS, USER_VIEW_ADDRESS, USER_VIEW_BIAS};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::copies::Copy;
use crate::descriptor::blocks::Block;
use crate::descriptor::host::{HostHeap, Needs};
use crate::list::{Cmd, Tape};
use crate::object::This;
use crate::pipeline::host::HostPipeline;
use crate::record::{Out, State, transition, transition_on};
use crate::resource::host::HostSide;
use crate::watch::faults::{self, Fault};

/// The most bytes of a root unordered view snapshotted for its write-back
/// (a root view has no size: it is taken to its buffer's end).
const ROOT_WRITE_MOST: u64 = 16 << 20;

/// A list being recorded.
pub(crate) struct Rec<'a> {
    list: &'a ID3D12GraphicsCommandList,
    /// The list's type (0 direct, 2 compute).
    kind: u32,
    list1: Option<ID3D12GraphicsCommandList1>,
    list6: Option<ID3D12GraphicsCommandList6>,
    /// Host heaps bound (views, samplers).
    heaps: Option<[Arc<HostHeap>; 2]>,
    /// Root signatures bound (graphics, compute) and the pipeline state.
    roots: [usize; 2],
    pso: usize,
    topology: u32,
    /// Fixed-function state to set again before the next draw.
    fixed_dirty: bool,
    /// Targets bound: the title records they were made from.
    targets: Option<Vec<u32>>,
    /// Textures out of their resting state: state now.
    states: HashMap<usize, (Arc<HostSide>, D3D12_RESOURCE_STATES)>,
    /// Everything the list needs at submission.
    refresh: Vec<(Arc<Copy>, u64, u64)>,
    writes: Vec<(Arc<Copy>, u64, u64)>,
    fills: Vec<(Arc<Copy>, u64, usize, usize)>,
    /// Slots' aligned blocks, filled at submission (one fill per block).
    blocks: Vec<(Arc<Copy>, u64, u64, Arc<Block>)>,
    filled: HashSet<usize>,
    /// Textures the list holds (every one its slots show).
    held: HashSet<usize>,
    /// View textures given their targets' texels since the last barrier.
    aliased: HashSet<usize>,
    seen: HashSet<(usize, u64, u64, bool)>,
    uploads: HashSet<(usize, u32)>,
    /// Heaps whose every buffer view was made ready (computed indices).
    heap_wide: HashSet<usize>,
    arena: Arena,
    out: &'a mut Out,
}

impl<'a> Rec<'a> {
    pub(crate) fn new(list: &'a ID3D12GraphicsCommandList, kind: u32, out: &'a mut Out) -> Rec<'a> {
        Rec {
            list,
            kind,
            list1: list.cast().ok(),
            list6: list.cast().ok(),
            heaps: None,
            roots: [0; 2],
            pso: 0,
            topology: u32::MAX,
            fixed_dirty: true,
            targets: None,
            states: HashMap::new(),
            refresh: Vec::new(),
            writes: Vec::new(),
            fills: Vec::new(),
            blocks: Vec::new(),
            filled: HashSet::new(),
            held: HashSet::new(),
            aliased: HashSet::new(),
            seen: HashSet::new(),
            uploads: HashSet::new(),
            heap_wide: HashSet::new(),
            arena: Arena::default(),
            out,
        }
    }

    /// Fixed-function state changed: set again at the next draw.
    pub(crate) fn fixed_changed(&mut self) {
        self.fixed_dirty = true;
    }

    // -------------------------------------------------------- needs

    fn refresh(&mut self, copy: &Arc<Copy>, at: u64, len: u64) {
        if len > 0 && self.seen.insert((Arc::as_ptr(copy) as usize, at, len, false)) {
            self.refresh.push((copy.clone(), at, len));
        }
    }

    fn written(&mut self, copy: &Arc<Copy>, at: u64, len: u64) {
        self.refresh(copy, at, len);
        if len > 0 && self.seen.insert((Arc::as_ptr(copy) as usize, at, len, true)) {
            self.writes.push((copy.clone(), at, len));
        }
    }

    fn take(&mut self, needs: Needs, textures: &mut Vec<(Arc<HostSide>, bool)>) {
        for (c, a, l) in needs.refresh {
            self.refresh(&c, a, l);
        }
        for (c, a, l) in needs.writes {
            self.written(&c, a, l);
        }
        for (address, desc, side, first) in needs.uploads {
            if self.uploads.insert((Arc::as_ptr(&side) as usize, first))
                && let Some(step) = crate::resource::host::upload_step(address, &desc, &side, first, false)
            {
                self.out.before.push(step);
            }
        }
        textures.extend(needs.textures);
        for (copy, at, len, block) in needs.fills {
            if self.filled.insert(Arc::as_ptr(&block) as usize) {
                self.blocks.push((copy, at, len, block));
            }
        }
        for (target, view) in needs.aliases {
            // Once between the title's barriers: targets change only across
            // them.
            if self.aliased.insert(Arc::as_ptr(&view) as usize) {
                self.alias_copy(&target, &view);
            }
        }
    }

    /// The texels of `target` copied into `view`, a texture of another
    /// format with the same element size, through a buffer: the card copies
    /// textures only within a format family.
    fn alias_copy(&mut self, target: &Arc<HostSide>, view: &Arc<HostSide>) {
        let Some(host) = crate::host::host() else { return };
        // SAFETY: plain queries of live resources.
        let (td, vd) = unsafe { (target.resource.GetDesc(), view.resource.GetDesc()) };
        let subs = target.mips.min(view.mips) * target.slices.min(view.slices);
        if subs == 0 || td.Width != vd.Width || td.Height != vd.Height {
            return;
        }
        let mut feet = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); (target.mips * target.slices) as usize];
        let mut total = 0u64;
        // SAFETY: the output holds every subresource of the target.
        unsafe { host.device.GetCopyableFootprints(&td, 0, target.mips * target.slices, 0, Some(feet.as_mut_ptr()), None, None, Some(&mut total)) };
        let Some(scratch) = Scratch::take(total) else { return dropped() };
        self.states(&[(target.clone(), D3D12_RESOURCE_STATE_COPY_SOURCE), (view.clone(), D3D12_RESOURCE_STATE_COPY_DEST)]);
        let pairs: Vec<(u32, u32)> = (0..target.slices.min(view.slices))
            .flat_map(|s| (0..target.mips.min(view.mips)).map(move |m| (m + s * target.mips, m + s * view.mips)))
            .collect();
        // SAFETY: an open list; the target, the view texture and the
        // scratch buffer are held by the list.
        unsafe {
            for &(t, _) in &pairs {
                let f = feet[t as usize];
                let to = D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(&scratch.0), Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f } };
                self.list.CopyTextureRegion(&to, 0, 0, 0, &location(&target.resource, t), None);
            }
            self.list.ResourceBarrier(&[transition(&scratch.0, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            for &(t, v) in &pairs {
                let mut f = feet[t as usize];
                f.Footprint.Format = vd.Format;
                let from = D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(&scratch.0), Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f } };
                self.list.CopyTextureRegion(&location(&view.resource, v), 0, 0, 0, &from, None);
            }
        }
        ALIAS_COPIES.fetch_add(1, Relaxed);
        self.out.keep.push(Box::new((target.clone(), view.clone(), scratch)));
    }

    // -------------------------------------------------------- states

    /// Moves textures to the states work needs (several asks of one
    /// texture: the last wins).
    fn states(&mut self, wanted: &[(Arc<HostSide>, D3D12_RESOURCE_STATES)]) {
        let mut barriers = Vec::new();
        let mut done = HashSet::new();
        for (side, want) in wanted.iter().rev() {
            let key = Arc::as_ptr(side) as usize;
            if !done.insert(key) {
                continue;
            }
            let now = self.states.get(&key).map_or(side.rest, |(_, s)| *s);
            if now != *want {
                barriers.extend(transition_on(self.kind, &side.resource, now, *want));
                if *want == side.rest {
                    self.states.remove(&key);
                } else {
                    self.states.insert(key, (side.clone(), *want));
                }
            } else if now == D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
                barriers.push(uav_barrier(Some(&side.resource)));
            }
        }
        if !barriers.is_empty() {
            // SAFETY: an open list; the textures are held by the list.
            unsafe { self.list.ResourceBarrier(&barriers) };
            self.hold_all(wanted.iter().map(|(s, _)| s.clone()));
        }
    }

    fn hold_all(&mut self, sides: impl Iterator<Item = Arc<HostSide>>) {
        for s in sides {
            self.out.keep.push(Box::new(s));
        }
    }

    /// Every texture back to rest, and a UAV barrier: the title's barrier.
    pub(crate) fn barrier(&mut self) {
        let mut barriers = vec![uav_barrier(None)];
        for (_, (side, now)) in self.states.drain() {
            barriers.extend(transition_on(self.kind, &side.resource, now, side.rest));
            self.out.keep.push(Box::new(side));
        }
        // SAFETY: an open list.
        unsafe { self.list.ResourceBarrier(&barriers) };
        // Targets bound were moved: bound again (and moved) at the next draw.
        self.targets = None;
        self.aliased.clear();
    }

    // -------------------------------------------------------- binding

    /// Binds what the next draw or dispatch reads; `None`: it cannot run.
    fn bind(&mut self, tape: &Tape, s: &State, compute: bool) -> Option<Arc<HostPipeline>> {
        let _ = tape;
        let title = crate::pipeline::pipeline(s.pipeline as This)?;
        let p = title.pending.host_at_draw()?.clone();
        if p.compute != compute {
            once(&WRONG_KIND, &format!("work met a pipeline of the other kind ({}); such work is dropped", p.name));
            return None;
        }
        // Heaps first: a root signature with directly indexed heaps is set
        // after them, with both a view heap and a sampler heap bound.
        let mut views = None;
        let mut samplers = None;
        for &h in &s.heaps {
            if h == 0 {
                continue;
            }
            let heap = crate::descriptor::Heap::of(h as This);
            if !heap.visible() {
                continue;
            }
            let host = crate::descriptor::host::host_heap(h as This);
            if heap.desc.kind == crate::descriptor::SAMPLERS {
                samplers = host;
            } else {
                views = host;
            }
        }
        let views = views.or_else(|| crate::descriptor::host::last_heap(false))?;
        let samplers = samplers.or_else(|| crate::descriptor::host::last_heap(true))?;
        let same = self.heaps.as_ref().is_some_and(|[v, sm]| Arc::ptr_eq(v, &views) && Arc::ptr_eq(sm, &samplers));
        if !same {
            // SAFETY: an open list; the heaps are held by the list.
            unsafe { self.list.SetDescriptorHeaps(&[Some(views.heap.clone()), Some(samplers.heap.clone())]) };
            self.roots = [0; 2];
            self.out.keep.push(Box::new((views.clone(), samplers.clone())));
            self.heaps = Some([views.clone(), samplers.clone()]);
        }
        let mut needs = Needs::default();
        views.take_pending(&mut needs);
        samplers.take_pending(&mut needs);
        let bp = usize::from(compute);
        let root = p.root.as_raw() as usize;
        if self.roots[bp] != root {
            // SAFETY: an open list; the pipeline holds its root signature.
            unsafe {
                if compute {
                    self.list.SetComputeRootSignature(&p.root);
                } else {
                    self.list.SetGraphicsRootSignature(&p.root);
                }
            }
            self.roots[bp] = root;
        }
        let pso = p.pso.as_raw() as usize;
        if self.pso != pso {
            // SAFETY: as above.
            unsafe { self.list.SetPipelineState(&p.pso) };
            self.pso = pso;
        }
        self.out.keep.push(Box::new(p.clone()));

        let roots = &s.roots[bp];
        let mut textures = Vec::new();
        for stage in &p.stages {
            let host = &stage.translated.host;
            // Tables: the slots the program reads, mirrored.
            for used in &stage.translated.used {
                if used.root != RootType::Table {
                    continue;
                }
                let table = roots.tables.get(usize::from(used.slot)).copied().unwrap_or(0);
                if table == 0 {
                    continue;
                }
                let sampler = used.kind == mudskipper_shader::ResourceType::Sampler;
                let heap = if sampler { &samplers } else { &views };
                if let Some(i) = heap.slot_of(table + u64::from(used.table_offset_dwords) * 4) {
                    heap.mirror(i, &mut needs);
                }
            }
            for v in &host.root_indexed_views {
                let table = roots.tables.get(usize::from(v.table_slot)).copied().unwrap_or(0);
                let c = constant(roots, u32::from(v.constant_slot), v.constant_dword);
                let at = table + u64::from(v.byte_offset) + (u64::from(c) << v.shift);
                if table != 0
                    && let Some(i) = views.slot_of(at & !31)
                {
                    views.mirror(i, &mut needs);
                }
            }
            // User data.
            if let Some((param, dwords)) = stage.user_data {
                let mut values = vec![0u32; dwords as usize];
                for u in &host.user_data {
                    let Some(v) = values.get_mut(u.index as usize) else { continue };
                    *v = match u.root {
                        RootType::Constants => constant(roots, u32::from(u.slot), u.dword),
                        RootType::Table => {
                            let table = roots.tables.get(usize::from(u.slot)).copied().unwrap_or(0);
                            if views.holds(table) {
                                views.offset_of(table)
                            } else if samplers.holds(table) {
                                samplers.offset_of(table)
                            } else {
                                0
                            }
                        }
                        RootType::Other(k) if k == USER_VIEW_ADDRESS || k == USER_VIEW_ADDRESS + 1 => {
                            let table = roots.tables.get(usize::from(u.slot)).copied().unwrap_or(0);
                            let address = views.slot_of(table + u64::from(u.dword) * 4).and_then(|i| views.range_of(i)).map_or(0, |(a, _)| a);
                            if k == USER_VIEW_ADDRESS { address as u32 } else { (address >> 32) as u32 }
                        }
                        RootType::Other(k) if k == USER_ROOT_ADDRESS || k == USER_ROOT_ADDRESS + 1 => {
                            let address = roots.views.get(usize::from(u.slot)).copied().unwrap_or(0);
                            if k == USER_ROOT_ADDRESS { address as u32 } else { (address >> 32) as u32 }
                        }
                        RootType::Other(USER_VIEW_BIAS) => {
                            let address = roots.views.get(usize::from(u.slot)).copied().unwrap_or(0);
                            crate::copies::find(address).map_or(0, |c| ((address - c.start) & 15) as u32)
                        }
                        _ => 0,
                    };
                }
                // SAFETY: an open list; `dwords` values.
                unsafe {
                    if compute {
                        self.list.SetComputeRoot32BitConstants(param, dwords, values.as_ptr().cast(), 0);
                    } else {
                        self.list.SetGraphicsRoot32BitConstants(param, dwords, values.as_ptr().cast(), 0);
                    }
                }
            }
            // Root constant buffers.
            for &(slot, param) in &stage.root_cbvs {
                let address = roots.views.get(usize::from(slot)).copied().unwrap_or(0);
                let gpu = self.root_constants(address);
                // SAFETY: an open list; the memory is held by the list.
                unsafe {
                    if compute {
                        self.list.SetComputeRootConstantBufferView(param, gpu);
                    } else {
                        self.list.SetGraphicsRootConstantBufferView(param, gpu);
                    }
                }
            }
            // Root shader resource and unordered views.
            for (unordered, list) in [(false, &stage.root_srvs), (true, &stage.root_uavs)] {
                for &(slot, param) in list {
                    let ours = match (unordered, slot) {
                        (false, SLOT_STRIDES) => Some(views.strides.as_ref().map_or_else(|| zeros().0, |st| {
                            // SAFETY: a plain query.
                            unsafe { st.resource.GetGPUVirtualAddress() }
                        })),
                        (false, SLOT_MEMORY) => Some(zeros().0),
                        (true, SLOT_FAULTS) => Some(faults_buffer()),
                        _ => None,
                    };
                    if slot == SLOT_STRIDES && !unordered && self.heap_wide.insert(Arc::as_ptr(&views) as usize) {
                        views.all_buffers(&mut needs);
                    }
                    if let Some(gpu) = ours {
                        // SAFETY: an open list; our buffers live for the process.
                        unsafe {
                            match (compute, unordered) {
                                (true, false) => self.list.SetComputeRootShaderResourceView(param, gpu),
                                (true, true) => self.list.SetComputeRootUnorderedAccessView(param, gpu),
                                (false, false) => self.list.SetGraphicsRootShaderResourceView(param, gpu),
                                (false, true) => self.list.SetGraphicsRootUnorderedAccessView(param, gpu),
                            }
                        }
                        continue;
                    }
                    let address = roots.views.get(usize::from(slot)).copied().unwrap_or(0);
                    let biased = host.user_data.iter().any(|u| u.root == RootType::Other(USER_VIEW_BIAS) && u.slot == slot);
                    let view = crate::copies::find(address).and_then(|copy| {
                        let bias = (address - copy.start) & 15;
                        if bias != 0 && !biased {
                            // A root view not on 16 bytes reads zeros.
                            return None;
                        }
                        let left = copy.left(address);
                        Some((copy, address - bias, (left + bias) & !3, left))
                    });
                    if let Some((copy, _, _, left)) = &view {
                        if unordered {
                            self.written(copy, address, (*left).min(ROOT_WRITE_MOST));
                        } else {
                            self.refresh(copy, address, *left);
                        }
                        self.out.keep.push(Box::new(copy.clone()));
                    }
                    let slot_made = views.dynamic_raw(view.as_ref().map(|(c, a, b, _)| (c, *a, *b)), unordered);
                    let i = slot_made?;
                    let handle = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: views.gpu_slot(i) };
                    // SAFETY: an open list; a slot of the bound heap.
                    unsafe {
                        if compute {
                            self.list.SetComputeRootDescriptorTable(param, handle);
                        } else {
                            self.list.SetGraphicsRootDescriptorTable(param, handle);
                        }
                    }
                }
            }
        }
        self.take(needs, &mut textures);
        if crate::descriptor::host::linger() {
            for (side, _) in &textures {
                if self.held.insert(Arc::as_ptr(side) as usize) {
                    self.out.keep.push(Box::new(side.clone()));
                }
            }
        }
        // Textures read rest; textures written through unordered views are
        // moved for the work (and back at the title's next barrier). A depth
        // texture's unordered writes go to its colour twin.
        let wanted: Vec<_> = textures
            .into_iter()
            .map(|(side, unordered)| {
                let side = self.twin_use(&side, unordered);
                let want = if unordered { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { side.rest };
                (side, want)
            })
            .collect();
        if !compute {
            let mut all = wanted;
            all.extend(self.target_states(s));
            self.states(&all);
        } else {
            self.states(&wanted);
        }
        Some(p)
    }

    /// The side work uses of `side` (its twin for unordered writes to a
    /// depth texture), the newer side's picture copied into it first.
    fn twin_use(&mut self, side: &Arc<HostSide>, unordered: bool) -> Arc<HostSide> {
        use crate::resource::host::{DEPTH_NEWER, SAME, TWIN_NEWER};
        let Some(twin) = side.twin.clone() else { return side.clone() };
        let newer = side.newer.load(Relaxed);
        let (from, to, need) = if unordered { (side, &twin, newer == DEPTH_NEWER) } else { (&twin, side, newer == TWIN_NEWER) };
        if need {
            if self.kind == D3D12_COMMAND_LIST_TYPE_DIRECT.0 as u32 {
                let (from, to) = (from.clone(), to.clone());
                self.states(&[(to.clone(), D3D12_RESOURCE_STATE_COPY_DEST), (from.clone(), D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                // SAFETY: an open list; both held.
                unsafe { self.list.CopyResource(&to.resource, &from.resource) };
                self.out.keep.push(Box::new((to, from)));
                TWIN_COPIES.fetch_add(1, Relaxed);
            } else {
                // Depth states are the direct queue's: the other side's
                // picture is not brought over here (counted).
                TWIN_MISSED.fetch_add(1, Relaxed);
            }
        }
        if unordered {
            side.newer.store(TWIN_NEWER, Relaxed);
            twin
        } else {
            if need {
                side.newer.store(SAME, Relaxed);
            }
            side.clone()
        }
    }

    /// A root constant buffer at title `address`: the copy's own memory
    /// where it is on 256 bytes, else the bytes copied at submission.
    fn root_constants(&mut self, address: u64) -> u64 {
        let Some(copy) = crate::copies::find(address) else {
            return zeros().0;
        };
        let len = copy.left(address).min(65536);
        self.refresh(&copy, address, len);
        self.out.keep.push(Box::new(copy.clone()));
        let gpu = copy.gpu_at(address);
        if gpu % 256 == 0 {
            return gpu;
        }
        let Some((gpu, offset, chunk)) = self.arena.take(len.next_multiple_of(256)) else {
            return zeros().0;
        };
        self.fills.push((copy, address, chunk, offset));
        let _ = len;
        gpu
    }

    // -------------------------------------------------------- graphics

    /// The states the bound targets need (binding them if they changed).
    fn target_states(&mut self, s: &State) -> Vec<(Arc<HostSide>, D3D12_RESOURCE_STATES)> {
        let Some((colors, records, depth)) = &s.targets else {
            return Vec::new();
        };
        let mut wanted = Vec::new();
        let rtv_step = 16;
        let mut rtvs = Vec::new();
        for k in 0..*colors as usize {
            let words = &records[k * rtv_step..(k + 1) * rtv_step];
            let made = target_view(words, false, k as u32);
            if let Some((side, _)) = &made.1 {
                side.card_written.store(true, Relaxed);
                wanted.push((side.clone(), D3D12_RESOURCE_STATE_RENDER_TARGET));
            }
            rtvs.push(made.0);
        }
        let dsv = depth.then(|| {
            let k = *colors as usize;
            let words = &records[k * rtv_step..(k + 1) * rtv_step];
            let made = target_view(words, true, 0);
            if let Some((side, read_only)) = &made.1 {
                let side = self.twin_use(side, false);
                let state = if *read_only { side.rest } else { D3D12_RESOURCE_STATE_DEPTH_WRITE };
                if !*read_only && side.twin.is_some() {
                    side.newer.store(crate::resource::host::DEPTH_NEWER, Relaxed);
                }
                wanted.push((side, state));
            }
            made.0
        });
        if self.targets.as_ref() != Some(records) {
            // SAFETY: an open list; the views were just made (they are read
            // at the call).
            unsafe {
                self.list.OMSetRenderTargets(rtvs.len() as u32, (!rtvs.is_empty()).then_some(rtvs.as_ptr()), false, dsv.as_ref().map(std::ptr::from_ref));
            }
            self.targets = Some(records.clone());
        }
        wanted
    }

    fn fixed(&mut self, s: &State) {
        if !self.fixed_dirty {
            return;
        }
        self.fixed_dirty = false;
        let viewports: Vec<D3D12_VIEWPORT> =
            s.viewports.iter().map(|v| D3D12_VIEWPORT { TopLeftX: v[0], TopLeftY: v[1], Width: v[2], Height: v[3], MinDepth: v[4], MaxDepth: v[5] }).collect();
        let scissors: Vec<RECT> = s.scissors.iter().map(|r| RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] }).collect();
        // SAFETY: an open list.
        unsafe {
            if !viewports.is_empty() {
                self.list.RSSetViewports(&viewports);
            }
            if !scissors.is_empty() {
                self.list.RSSetScissorRects(&scissors);
            }
            self.list.OMSetBlendFactor(Some(&s.blend_factor));
            self.list.OMSetStencilRef(s.stencil_ref);
            if let Some(l1) = &self.list1
                && s.depth_bounds != (0.0, 0.0)
            {
                l1.OMSetDepthBounds(s.depth_bounds.0, s.depth_bounds.1);
            }
        }
    }

    /// Topology, vertex and index buffers; `false`: the draw cannot run.
    fn input(&mut self, s: &State, p: &HostPipeline, indexed: bool) -> bool {
        let topology = match s.topology {
            17 => 4,
            6 | 18 | 19 | 20 => {
                once(&LOSSY, "a fan, loop or quad topology drawn as a triangle list");
                4
            }
            t => t,
        };
        if self.topology != topology {
            // SAFETY: an open list.
            unsafe { self.list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(topology as i32)) };
            self.topology = topology;
        }
        if p.slots != 0 {
            let last = 31 - p.slots.leading_zeros() as usize;
            let mut views = vec![D3D12_VERTEX_BUFFER_VIEW::default(); last + 1];
            for (i, view) in views.iter_mut().enumerate() {
                if p.slots & (1 << i) == 0 {
                    continue;
                }
                let (address, size, stride) = s.vertex_buffers[i];
                if address == 0 || size == 0 {
                    continue;
                }
                let Some(copy) = crate::copies::find(address) else { continue };
                let size = u64::from(size).min(copy.left(address));
                self.refresh(&copy, address, size);
                *view = D3D12_VERTEX_BUFFER_VIEW { BufferLocation: copy.gpu_at(address), SizeInBytes: size as u32, StrideInBytes: stride };
                self.out.keep.push(Box::new(copy));
            }
            // SAFETY: an open list; the copies are held by the list.
            unsafe { self.list.IASetVertexBuffers(0, Some(&views)) };
        }
        if indexed {
            let (address, size, format) = s.index_buffer;
            let Some(copy) = crate::copies::find(address) else { return false };
            let size = u64::from(size).min(copy.left(address));
            self.refresh(&copy, address, size);
            let view = D3D12_INDEX_BUFFER_VIEW { BufferLocation: copy.gpu_at(address), SizeInBytes: size as u32, Format: DXGI_FORMAT(format as i32) };
            // SAFETY: as above.
            unsafe { self.list.IASetIndexBuffer(Some(&view)) };
            self.out.keep.push(Box::new(copy));
        }
        true
    }

    // -------------------------------------------------------- work

    pub(crate) fn draw(&mut self, tape: &Tape, s: &State, cmd: &Cmd) {
        let indexed = matches!(cmd, Cmd::DrawIndexed { .. });
        let Some(p) = self.bind(tape, s, false) else {
            return dropped();
        };
        if p.mesh || (p.rectangles && !p.rect_stage) {
            // Rectangles with no geometry stage to expand them are not
            // drawn yet (counted).
            return dropped();
        }
        if !self.input(s, &p, indexed) {
            return dropped();
        }
        self.fixed(s);
        // SAFETY: an open list with everything bound.
        unsafe {
            match *cmd {
                Cmd::Draw { vertices, instances, first_vertex, first_instance } => self.list.DrawInstanced(vertices, instances, first_vertex, first_instance),
                Cmd::DrawIndexed { indices, instances, first_index, base_vertex, first_instance } => {
                    self.list.DrawIndexedInstanced(indices, instances, first_index, base_vertex, first_instance)
                }
                _ => {}
            }
        }
    }

    pub(crate) fn dispatch(&mut self, tape: &Tape, s: &State, x: u32, y: u32, z: u32, threads: bool) {
        let Some(p) = self.bind(tape, s, true) else {
            return dropped();
        };
        let (mut gx, mut gy, mut gz) = (x, y, z);
        if threads && let Some([tx, ty, tz]) = p.threads {
            gx = x.div_ceil(tx.max(1));
            gy = y.div_ceil(ty.max(1));
            gz = z.div_ceil(tz.max(1));
            for stage in &p.stages {
                if let (Some((param, _)), Some(u)) = (stage.user_data, stage.translated.host.user_data.iter().find(|u| u.root == RootType::Other(USER_DISPATCH_THREADS_X))) {
                    // SAFETY: an open list; the program's own constant.
                    unsafe { self.list.SetComputeRoot32BitConstant(param, x, u.index) };
                }
            }
        }
        if gx == 0 || gy == 0 || gz == 0 {
            return;
        }
        // SAFETY: an open list with everything bound.
        unsafe { self.list.Dispatch(gx, gy, gz) };
    }

    pub(crate) fn dispatch_mesh(&mut self, tape: &Tape, s: &State, x: u32) {
        let Some(p) = self.bind(tape, s, false) else {
            return dropped();
        };
        let Some(l6) = self.list6.clone() else { return dropped() };
        if !p.mesh {
            return dropped();
        }
        self.fixed(s);
        let groups = x.saturating_mul(p.mesh_split).min(65_535);
        if groups > 0 {
            // SAFETY: an open list with everything bound.
            unsafe { l6.DispatchMesh(groups, 1, 1) };
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn indirect(&mut self, tape: &Tape, s: &State, signature: usize, max: u32, args: usize, args_offset: u64, count: usize, count_offset: u64) {
        if signature == 0 || args == 0 {
            return;
        }
        // SAFETY: the title passes one of our signatures.
        let sig = unsafe { &*(signature as *const crate::misc::Signature) };
        let [argument] = sig.arguments[..] else {
            once(&SIG_MANY, "an indirect signature with root arguments is not run");
            return dropped();
        };
        let kind = match argument[0] {
            105 => 2,
            k @ (0 | 1 | 2 | 10) => k,
            _ => return dropped(),
        };
        let compute = kind == 2;
        let Some(p) = self.bind(tape, s, compute) else { return dropped() };
        if (kind == 10) != p.mesh || (kind == 10 && p.mesh_split != 1) || (!compute && p.rectangles && !p.rect_stage) {
            return dropped();
        }
        if !compute && kind != 10 && !self.input(s, &p, kind == 1) {
            return dropped();
        }
        if !compute {
            self.fixed(s);
        }
        let address = crate::resource::Resource::of(args as This).address + args_offset;
        let Some(arg_copy) = crate::copies::find(address) else { return dropped() };
        let bytes = u64::from(sig.stride) * u64::from(max.max(1));
        if arg_copy.left(address) < bytes {
            return dropped();
        }
        self.refresh(&arg_copy, address, bytes);
        let counter = (count != 0)
            .then(|| {
                let at = crate::resource::Resource::of(count as This).address + count_offset;
                crate::copies::find(at).map(|c| (c, at))
            })
            .flatten();
        if count != 0 && counter.is_none() {
            return dropped();
        }
        if let Some((c, at)) = &counter {
            self.refresh(c, *at, 4);
        }
        let Some(host_sig) = host_signature(kind, sig.stride) else { return dropped() };
        // SAFETY: an open list with everything bound; the copies are held by
        // the list and the signature is cached for the process.
        unsafe {
            self.list.ExecuteIndirect(
                host_sig,
                max,
                arg_copy.target(),
                address - arg_copy.start,
                counter.as_ref().map(|(c, _)| c.target()),
                counter.as_ref().map_or(0, |(c, at)| at - c.start),
            )
        };
        self.out.keep.push(Box::new(arg_copy));
        if let Some((c, _)) = counter {
            self.out.keep.push(Box::new(c));
        }
    }

    // -------------------------------------------------------- clears

    pub(crate) fn clear_target(&mut self, words: &[u32], color: &[f32; 4], rects: &[u32]) {
        let (handle, side) = target_view(words, false, 8);
        let Some((side, _)) = side else { return };
        side.card_written.store(true, Relaxed);
        self.states(&[(side.clone(), D3D12_RESOURCE_STATE_RENDER_TARGET)]);
        let rects = rects_of(rects);
        // SAFETY: an open list; a view just made.
        unsafe { self.list.ClearRenderTargetView(handle, color, (!rects.is_empty()).then_some(&rects[..])) };
        self.out.keep.push(Box::new(side));
    }

    pub(crate) fn clear_depth(&mut self, words: &[u32], flags: u32, depth: f32, stencil: u8, rects: &[u32]) {
        let (handle, side) = target_view(words, true, 1);
        let Some((side, _)) = side else { return };
        if side.twin.is_some() {
            side.newer.store(crate::resource::host::DEPTH_NEWER, Relaxed);
        }
        self.states(&[(side.clone(), D3D12_RESOURCE_STATE_DEPTH_WRITE)]);
        let rects = rects_of(rects);
        // SAFETY: as above.
        unsafe { self.list.ClearDepthStencilView(handle, D3D12_CLEAR_FLAGS(flags as i32), depth, stencil, (!rects.is_empty()).then_some(&rects[..])) };
        self.out.keep.push(Box::new(side));
    }

    // -------------------------------------------------------- copies

    /// Title texture `resource` brought up to date before the list runs:
    /// a copy's source, or (`before_card`) a destination the card writes
    /// for the first time, so the parts it does not write keep the title's
    /// picture (`MUD_COPY_UPLOADS`, on).
    fn upload_whole(&mut self, resource: usize, side: &Arc<HostSide>, before_card: bool) {
        if !copy_uploads() || (before_card && side.card_written.load(Relaxed)) {
            return;
        }
        let r = crate::resource::Resource::of(resource as This);
        if self.uploads.insert((Arc::as_ptr(side) as usize, 0))
            && let Some(step) = crate::resource::host::upload_step(r.address, &r.desc, side, 0, before_card)
        {
            self.out.before.push(step);
        }
    }

    /// A copy of title memory to title memory, on the card.
    pub(crate) fn copy_memory(&mut self, dst: u64, src: u64, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let (Some(d), Some(sc)) = (crate::copies::find(dst), crate::copies::find(src)) else { return dropped() };
        if d.left(dst) < bytes || sc.left(src) < bytes {
            return dropped();
        }
        self.refresh(&sc, src, bytes);
        self.written(&d, dst, bytes);
        if Arc::ptr_eq(&d, &sc) && src < dst + bytes && dst < src + bytes {
            // Overlapping in one copy: the card does not copy a buffer onto
            // itself where the ranges meet.
            return dropped();
        }
        // SAFETY: an open list; both ranges inside their copies, held.
        unsafe { self.list.CopyBufferRegion(d.target(), dst - d.start, sc.target(), src - sc.start, bytes) };
        self.out.keep.push(Box::new((d, sc)));
    }

    pub(crate) fn copy_buffer(&mut self, dst: usize, dst_offset: u64, src: usize, src_offset: u64, bytes: u64) {
        if dst == 0 || src == 0 {
            return;
        }
        let d = crate::resource::Resource::of(dst as This).address + dst_offset;
        let sc = crate::resource::Resource::of(src as This).address + src_offset;
        self.copy_memory(d, sc, bytes);
    }

    pub(crate) fn copy_resource(&mut self, dst: usize, src: usize) {
        if dst == 0 || src == 0 {
            return;
        }
        let (d, sc) = (crate::resource::Resource::of(dst as This), crate::resource::Resource::of(src as This));
        if d.is_buffer() && sc.is_buffer() {
            return self.copy_memory(d.address, sc.address, d.desc.width.min(sc.desc.width));
        }
        let (Some(ds), Some(ss)) = (crate::resource::host::side(dst as This), crate::resource::host::side(src as This)) else { return dropped() };
        if ds.format != ss.format && crate::resource::family(ds.format) != crate::resource::family(ss.format) {
            return dropped();
        }
        self.upload_whole(src, &ss, false);
        ds.card_written.store(true, Relaxed);
        self.states(&[(ds.clone(), D3D12_RESOURCE_STATE_COPY_DEST), (ss.clone(), D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        // SAFETY: an open list; both held.
        unsafe { self.list.CopyResource(&ds.resource, &ss.resource) };
        self.out.keep.push(Box::new((ds, ss)));
    }

    pub(crate) fn copy_texture(&mut self, words: &[u32], boxed: bool) {
        let (dst, rest) = words.split_at(12);
        let (at, rest) = rest.split_at(3);
        let (src, rest) = rest.split_at(12);
        let r = |w: &[u32]| (u64::from(w[0]) | u64::from(w[1]) << 32) as usize;
        let (dr, sr) = (r(dst), r(src));
        if dr == 0 || sr == 0 {
            return;
        }
        let b = (boxed && rest.len() >= 6).then(|| D3D12_BOX { left: rest[0], top: rest[1], front: rest[2], right: rest[3], bottom: rest[4], back: rest[5] });
        match (dst[2], src[2]) {
            (0, 0) => {}
            (1, 0) => return self.texture_to_buffer(dr, dst, sr, src[4], at, b),
            (0, 1) => return self.buffer_to_texture(dr, dst[4], at, sr, src, b),
            _ => return dropped(),
        }
        let (Some(ds), Some(ss)) = (crate::resource::host::side(dr as This), crate::resource::host::side(sr as This)) else { return dropped() };
        self.upload_whole(sr, &ss, false);
        self.upload_whole(dr, &ds, true);
        ds.card_written.store(true, Relaxed);
        self.states(&[(ds.clone(), D3D12_RESOURCE_STATE_COPY_DEST), (ss.clone(), D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        let to = location(&ds.resource, dst[4]);
        let from = location(&ss.resource, src[4]);
        // SAFETY: an open list; both held.
        unsafe { self.list.CopyTextureRegion(&to, at[0], at[1], at[2], &from, b.as_ref().map(std::ptr::from_ref)) };
        self.out.keep.push(Box::new((ds, ss)));
    }

    /// A buffer footprint of title buffer `buffer` (location words), on its
    /// host copy, for a texture in `format`: the copy, the location, and
    /// the title range it spans. `None` where the host cannot take it.
    fn footprint(&self, buffer: usize, w: &[u32], format: u32) -> Option<(Arc<Copy>, D3D12_TEXTURE_COPY_LOCATION, u64, u64)> {
        let r = crate::resource::Resource::of(buffer as This);
        if !r.is_buffer() {
            return None;
        }
        let offset = u64::from(w[4]) | u64::from(w[5]) << 32;
        let (title_format, width, height, depth, pitch) = (crate::resource::pc_format(w[6]), w[7], w[8], w[9].max(1), w[10]);
        // The host copy's format must lay its texels out as the title's.
        if crate::resource::family(title_format) != crate::resource::family(format) || crate::resource::element(title_format) != crate::resource::element(format) {
            return None;
        }
        let address = r.address + offset;
        let copy = crate::copies::find(address)?;
        let at = address - copy.start;
        let (_, block) = crate::resource::element(format)?;
        let rows = u64::from(height).div_ceil(block.max(1));
        let bytes = u64::from(pitch) * rows * u64::from(depth);
        if !at.is_multiple_of(512) || !pitch.is_multiple_of(256) || copy.left(address) < bytes {
            return None;
        }
        let location = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(copy.target()) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: at,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT(format as i32), Width: width, Height: height, Depth: depth, RowPitch: pitch },
                },
            },
        };
        Some((copy, location, address, bytes))
    }

    /// A texture read back into a title buffer: on the card into its host
    /// copy, then into title memory once the list ran.
    fn texture_to_buffer(&mut self, buffer: usize, dst: &[u32], texture: usize, sub: u32, at: &[u32], b: Option<D3D12_BOX>) {
        let Some(side) = crate::resource::host::side(texture as This) else { return dropped() };
        let Some((copy, to, address, bytes)) = self.footprint(buffer, dst, side.format) else { return dropped() };
        self.upload_whole(texture, &side, false);
        self.states(&[(side.clone(), D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        self.written(&copy, address, bytes);
        let from = location(&side.resource, sub);
        // SAFETY: an open list; both held.
        unsafe { self.list.CopyTextureRegion(&to, at[0], at[1], at[2], &from, b.as_ref().map(std::ptr::from_ref)) };
        self.out.keep.push(Box::new((side, copy)));
    }

    /// A title buffer copied into a texture.
    fn buffer_to_texture(&mut self, texture: usize, sub: u32, at: &[u32], buffer: usize, src: &[u32], b: Option<D3D12_BOX>) {
        let Some(side) = crate::resource::host::side(texture as This) else { return dropped() };
        let Some((copy, from, address, bytes)) = self.footprint(buffer, src, side.format) else { return dropped() };
        self.upload_whole(texture, &side, true);
        side.card_written.store(true, Relaxed);
        self.refresh(&copy, address, bytes);
        self.states(&[(side.clone(), D3D12_RESOURCE_STATE_COPY_DEST)]);
        let to = location(&side.resource, sub);
        // SAFETY: an open list; both held.
        unsafe { self.list.CopyTextureRegion(&to, at[0], at[1], at[2], &from, b.as_ref().map(std::ptr::from_ref)) };
        self.out.keep.push(Box::new((side, copy)));
    }

    pub(crate) fn resolve(&mut self, dst: usize, dst_sub: u32, src: usize, src_sub: u32, format: u32) {
        if dst == 0 || src == 0 {
            return;
        }
        let (Some(ds), Some(ss)) = (crate::resource::host::side(dst as This), crate::resource::host::side(src as This)) else { return dropped() };
        let format = crate::descriptor::host::srv_format(format, ds.format, false);
        self.upload_whole(src, &ss, false);
        ds.card_written.store(true, Relaxed);
        self.states(&[(ds.clone(), D3D12_RESOURCE_STATE_RESOLVE_DEST), (ss.clone(), D3D12_RESOURCE_STATE_RESOLVE_SOURCE)]);
        // SAFETY: an open list; both held.
        unsafe { self.list.ResolveSubresource(&ds.resource, dst_sub, &ss.resource, src_sub, DXGI_FORMAT(format as i32)) };
        self.out.keep.push(Box::new((ds, ss)));
    }

    // -------------------------------------------------------- the end

    /// Every texture back to rest; the submission steps made.
    pub(crate) fn finish(mut self) {
        if !self.states.is_empty() {
            let mut barriers = Vec::new();
            for (_, (side, now)) in self.states.drain() {
                barriers.extend(transition_on(self.kind, &side.resource, now, side.rest));
                self.out.keep.push(Box::new(side));
            }
            if !barriers.is_empty() {
                // SAFETY: an open list.
                unsafe { self.list.ResourceBarrier(&barriers) };
            }
        }
        let refresh = std::mem::take(&mut self.refresh);
        let writes = std::mem::take(&mut self.writes);
        let fills = std::mem::take(&mut self.fills);
        let blocks = std::mem::take(&mut self.blocks);
        let chunks = std::mem::take(&mut self.arena.chunks);
        let mapped: Vec<usize> = chunks.iter().map(|c| c.mapped).collect();
        if !blocks.is_empty() {
            self.out.keep.push(Box::new(blocks.iter().map(|b| b.3.clone()).collect::<Vec<_>>()));
        }
        if refresh.is_empty() && writes.is_empty() && fills.is_empty() && blocks.is_empty() {
            self.out.keep.push(Box::new(chunks));
            return;
        }
        // What shaders write on card sides is read back after the lists ran,
        // in lists of their own sent next (the card side has decayed to
        // the common state by then, so no state of ours is guessed).
        let mut readback: Vec<(usize, u64)> = Vec::new();
        let mut back_bytes = 0u64;
        for (copy, at, len) in &writes {
            if copy.card().is_some() {
                let len = (*len).min(copy.left(*at));
                readback.push((back_bytes as usize, len));
                back_bytes += len.next_multiple_of(256);
            } else {
                readback.push((usize::MAX, 0));
            }
            let _ = at;
        }
        let back = (back_bytes > 0).then(|| self.read_back(&writes, &readback, back_bytes)).flatten();
        let back_mapped = back.as_ref().map_or(0, |b| b.mapped);
        if back_bytes > 0 && back.is_none() {
            // No read-back memory: what shaders wrote on card sides stays
            // on the card (counted).
            dropped();
        }
        let snapshots: Arc<Mutex<Vec<(Arc<Copy>, u64, Vec<u8>, usize)>>> = Arc::default();
        let taken = snapshots.clone();
        let kind = self.kind;
        // Runs ahead of earlier-made steps' uploads: order among them does
        // not matter (they touch different memory).
        self.out.before.insert(
            0,
            Box::new(move |prelude: &mut crate::timeline::Prelude| {
                let mut up: Vec<(Arc<Copy>, u64, u64)> = Vec::new();
                for (copy, at, len) in &refresh {
                    let mut took = Vec::new();
                    copy.refresh(*at, *len, &mut took);
                    if copy.card().is_some() {
                        up.extend(took.into_iter().map(|(a, b)| (copy.clone(), a, b)));
                    }
                }
                if !up.is_empty() {
                    card_up(&up, kind, prelude);
                }
                for (copy, at, chunk, offset) in &fills {
                    let len = copy.left(*at).min(65536) as usize;
                    // SAFETY: our upload chunk's mapping, `len` bytes from
                    // `offset` (taken for at least that).
                    let dst = unsafe { std::slice::from_raw_parts_mut((mapped[*chunk] as *mut u8).add(*offset), len) };
                    copy.read_into(*at, dst);
                }
                for (copy, at, len, block) in &blocks {
                    block.fill(copy, *at, *len);
                }
                let mut s = taken.lock().unwrap_or_else(PoisonError::into_inner);
                for ((copy, at, len), &(offset, _)) in writes.into_iter().zip(&readback) {
                    let before = copy.snapshot(at, len);
                    s.push((copy, at, before, offset));
                }
            }),
        );
        self.out.after.push(Box::new(move || {
            for (copy, at, before, offset) in snapshots.lock().unwrap_or_else(PoisonError::into_inner).drain(..) {
                if offset == usize::MAX {
                    copy.write_back(at, &before, None);
                } else if back_mapped != 0 {
                    // SAFETY: our read-back buffer's mapping, filled by the
                    // lists that ran; `before.len()` bytes from `offset`.
                    let card = unsafe { std::slice::from_raw_parts((back_mapped as *const u8).add(offset), before.len()) };
                    copy.write_back(at, &before, Some(card));
                }
            }
        }));
        self.out.keep.push(Box::new(chunks));
        if let Some(b) = back {
            self.out.keep.push(Box::new(b));
        }
    }

    /// A list sent after this one that copies the card sides' written
    /// ranges into read-back memory.
    fn read_back(&mut self, writes: &[(Arc<Copy>, u64, u64)], at: &[(usize, u64)], bytes: u64) -> Option<Pooled> {
        let buffer = Pooled::take(bytes)?;
        let recorder = crate::translate::Recorder::take(self.kind).ok()?;
        for ((copy, address, _), &(offset, len)) in writes.iter().zip(at) {
            if offset == usize::MAX || len == 0 {
                continue;
            }
            let Some(card) = copy.card() else { continue };
            // SAFETY: an open list of ours; both buffers held until it ran.
            unsafe { recorder.list.CopyBufferRegion(&buffer.resource, offset as u64, card, address - copy.start, len) };
            crate::copies::card_moved(0, len);
        }
        // SAFETY: our own open list.
        unsafe { recorder.list.Close() }.ok()?;
        self.out.post.push(recorder.list.cast().ok()?);
        self.out.keep.push(Box::new(crate::translate::Kept(Some(recorder))));
        Some(buffer)
    }
}

/// A list sent first that copies what was taken from title memory up to
/// the card sides.
fn card_up(up: &[(Arc<Copy>, u64, u64)], kind: u32, prelude: &mut crate::timeline::Prelude) {
    let Ok(recorder) = crate::translate::Recorder::take(kind) else {
        dropped();
        return;
    };
    let mut bytes = 0;
    for (copy, a, b) in up {
        let Some(card) = copy.card() else { continue };
        let (a, b) = (*a, (*b).min(copy.start + copy.len));
        if b <= a {
            continue;
        }
        // SAFETY: an open list of ours; both sides of the copy held.
        unsafe { recorder.list.CopyBufferRegion(card, a - copy.start, &copy.resource, a - copy.start, b - a) };
        bytes += b - a;
    }
    // Back to the common state the lists after it start from.
    let mut seen = HashSet::new();
    let barriers: Vec<_> = up
        .iter()
        .filter(|(c, _, _)| seen.insert(Arc::as_ptr(c) as usize))
        .filter_map(|(c, _, _)| c.card())
        .map(|card| crate::record::transition(card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON))
        .collect();
    // SAFETY: our own open list.
    unsafe {
        if !barriers.is_empty() {
            recorder.list.ResourceBarrier(&barriers);
        }
        if recorder.list.Close().is_err() {
            dropped();
            return;
        }
    }
    let Ok(list) = recorder.list.cast() else { return };
    prelude.lists.push(list);
    prelude.keep.push(Box::new((crate::translate::Kept(Some(recorder)), up.iter().map(|(c, _, _)| c.clone()).collect::<Vec<_>>())));
    crate::copies::card_moved(bytes, 0);
}

/// Read-back memory, pooled by size (powers of two from 64 KiB): making
/// one takes milliseconds.
struct Pooled {
    resource: ID3D12Resource,
    mapped: usize,
    size: u64,
}
// SAFETY: the mapping is persistent; one submission uses a buffer at a time.
unsafe impl Send for Pooled {}

static READBACKS: Mutex<Vec<(u64, ID3D12Resource, usize)>> = Mutex::new(Vec::new());

impl Pooled {
    fn take(bytes: u64) -> Option<Pooled> {
        let size = bytes.next_power_of_two().max(64 << 10);
        let mut pool = READBACKS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(i) = pool.iter().position(|(s, _, _)| *s == size) {
            let (size, resource, mapped) = pool.swap_remove(i);
            return Some(Pooled { resource, mapped, size });
        }
        drop(pool);
        let resource = buffer(size, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: mapped once for its life; read only after the card ran.
        unsafe { resource.Map(0, None, Some(&mut mapped)) }.ok()?;
        Some(Pooled { resource, mapped: mapped as usize, size })
    }
}

impl Drop for Pooled {
    fn drop(&mut self) {
        let mut pool = READBACKS.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.len() < 32 {
            pool.push((self.size, self.resource.clone(), self.mapped));
        }
    }
}

/// Title root constant `dword` of root parameter `slot`.
fn constant(roots: &crate::record::Roots, slot: u32, dword: u32) -> u32 {
    roots.constants.get(slot as usize).and_then(|c| c.get(dword as usize)).copied().unwrap_or(0)
}

fn dropped() {
    faults::note(Fault::DrawDropped);
}

static LOSSY: AtomicBool = AtomicBool::new(false);
static SIG_MANY: AtomicBool = AtomicBool::new(false);
static WRONG_KIND: AtomicBool = AtomicBool::new(false);

fn once(flag: &AtomicBool, what: &str) {
    if !flag.swap(true, Relaxed) {
        tracing::warn!("{what}");
    }
}

fn uav_barrier(resource: Option<&ID3D12Resource>) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                // SAFETY: a borrowed pointer (or null) the barrier never releases.
                pResource: unsafe { std::mem::transmute_copy(&resource.map_or(std::ptr::null_mut(), |r| r.as_raw())) },
            }),
        },
    }
}

fn location(resource: &ID3D12Resource, sub: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
    }
}

fn rects_of(words: &[u32]) -> Vec<RECT> {
    words.chunks_exact(4).map(|w| RECT { left: w[0] as i32, top: w[1] as i32, right: w[2] as i32, bottom: w[3] as i32 }).collect()
}

// ------------------------------------------------------------ targets

/// This thread's CPU-only target and depth views: 9 target slots (8 bound,
/// one for clears) and 2 depth slots (bound, clear).
struct TargetViews {
    #[allow(dead_code)]
    rtv: ID3D12DescriptorHeap,
    #[allow(dead_code)]
    dsv: ID3D12DescriptorHeap,
    rtv_start: usize,
    dsv_start: usize,
    rtv_step: usize,
    dsv_step: usize,
}

thread_local! {
    static TARGET_VIEWS: Option<TargetViews> = (|| {
        let device = &crate::host::host()?.device;
        // SAFETY: plain creation of CPU-only heaps of this thread.
        unsafe {
            let rtv: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 9, ..Default::default() }).ok()?;
            let dsv: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 2, ..Default::default() }).ok()?;
            Some(TargetViews {
                rtv_start: rtv.GetCPUDescriptorHandleForHeapStart().ptr,
                dsv_start: dsv.GetCPUDescriptorHandleForHeapStart().ptr,
                rtv_step: device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize,
                dsv_step: device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_DSV) as usize,
                rtv,
                dsv,
            })
        }
    })();
}

/// Makes the target (or depth) view a title record names in this thread's
/// slot `k`: the handle, and the texture with whether the depth view is
/// read only. A record with no host texture makes a typed null view: left
/// out, the next target would move into its slot.
fn target_view(words: &[u32], depth: bool, k: u32) -> (D3D12_CPU_DESCRIPTOR_HANDLE, Option<(Arc<HostSide>, bool)>) {
    let at = TARGET_VIEWS.with(|t| {
        t.as_ref().map_or(0, |t| if depth { t.dsv_start + k as usize * t.dsv_step } else { t.rtv_start + k as usize * t.rtv_step })
    });
    let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at };
    let Some(device) = crate::host::host().map(|h| &h.device) else { return (handle, None) };
    if at == 0 || words.len() < 10 {
        return (handle, None);
    }
    let tag = words[0];
    let described = words[1] != 0;
    let resource = (u64::from(words[2]) | u64::from(words[3]) << 32) as usize;
    let desc: [u32; 6] = std::array::from_fn(|i| words[4 + i]);
    let ok_tag = tag == if depth { crate::descriptor::DSV_TAG } else { crate::descriptor::RTV_TAG };
    let side = (ok_tag && resource != 0).then(|| crate::resource::host::side(resource as This)).flatten();
    // SAFETY: views into this thread's CPU slots, of live textures (or null).
    unsafe {
        if depth {
            let read_only = described && desc[2] & 1 != 0;
            let mut d = D3D12_DEPTH_STENCIL_VIEW_DESC::default();
            if described {
                d = std::mem::transmute_copy(&desc);
            } else {
                d.ViewDimension = D3D12_DSV_DIMENSION_TEXTURE2D;
            }
            let format = side.as_ref().map_or(crate::resource::pc_format(desc[0]), |s| depth_format(s.format, desc[0], described));
            d.Format = DXGI_FORMAT(format as i32);
            match &side {
                Some(s) => device.CreateDepthStencilView(&s.resource, Some(&d), handle),
                None => {
                    if d.Format.0 == 0 {
                        d.Format = DXGI_FORMAT_D32_FLOAT;
                    }
                    device.CreateDepthStencilView(None, Some(&d), handle);
                }
            }
            (handle, side.map(|s| (s, read_only)))
        } else {
            let mut d = D3D12_RENDER_TARGET_VIEW_DESC::default();
            if described {
                d = std::mem::transmute_copy(&desc);
            } else {
                d.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
            }
            let format = match &side {
                Some(s) => target_view_format(s.format, desc[0], described, s.default_view_format()),
                None => crate::resource::target_format(crate::resource::pc_format(desc[0])),
            };
            d.Format = DXGI_FORMAT(format as i32);
            match &side {
                Some(s) => device.CreateRenderTargetView(&s.resource, Some(&d), handle),
                None => {
                    if d.Format.0 == 0 {
                        d.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
                    }
                    device.CreateRenderTargetView(None, Some(&d), handle);
                }
            }
            (handle, side.map(|s| (s, false)))
        }
    }
}

/// The depth format a depth view of a host copy in `copy` reads it with.
fn depth_format(copy: u32, view: u32, described: bool) -> u32 {
    let view = crate::resource::pc_format(view);
    if let Some(&(d, _)) = crate::resource::DEPTH_FORMATS.iter().find(|(_, t)| *t == copy) {
        // A typeless copy: its depth format (the view's where it is one).
        if described && crate::resource::DEPTH_FORMATS.iter().any(|(dd, t)| *dd == view && *t == copy) {
            return view;
        }
        return d;
    }
    copy
}

/// The format a target view of a host copy in `copy` writes it with.
fn target_view_format(copy: u32, view: u32, described: bool, title: u32) -> u32 {
    let view = crate::resource::target_format(crate::resource::pc_format(view));
    let copy_typeless = crate::resource::family(copy) == copy;
    if described && view != 0 && copy_typeless && crate::resource::family(view) == copy {
        return view;
    }
    if copy_typeless && title != 0 {
        // No format of its own: the title's texture format.
        return title;
    }
    if copy_typeless {
        // A typeless copy with no typed view: its sRGB-free reading.
        return crate::resource::SRGB.iter().find(|(_, l)| crate::resource::family(*l) == copy).map_or(copy, |&(_, l)| l);
    }
    copy
}

// ------------------------------------------------------------ our buffers

/// 64 KiB of zeros on the card: what unset root views read.
fn zeros() -> (u64, &'static ID3D12Resource) {
    static ZEROS: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    let r = ZEROS.get_or_init(|| buffer(65536, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ));
    match r {
        // SAFETY: a plain query.
        Some(r) => (unsafe { r.GetGPUVirtualAddress() }, r),
        None => crate::host::fail("no zero buffer"),
    }
}

/// Where translated programs note faults (nothing reads it yet).
fn faults_buffer() -> u64 {
    static FAULTS: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    FAULTS
        .get_or_init(|| buffer(65536, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON))
        .as_ref()
        // SAFETY: a plain query.
        .map_or(0, |r| unsafe { r.GetGPUVirtualAddress() })
}

fn buffer(bytes: u64, kind: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    let device = &crate::host::host()?.device;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made = None;
    // SAFETY: plain creation; committed memory starts zeroed.
    unsafe { device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.ok()?;
    made
}

/// Upload memory for constants copied at submission, in 1 MiB chunks that
/// go back to a pool once the card ran the list.
#[derive(Default)]
struct Arena {
    chunks: Vec<Chunk>,
    used: usize,
}

const CHUNK: usize = 1 << 20;

struct Chunk {
    resource: ID3D12Resource,
    gpu: u64,
    mapped: usize,
}
// SAFETY: the mapping is persistent; one list writes a chunk at a time.
unsafe impl Send for Chunk {}

static CHUNKS: Mutex<Vec<Chunk>> = Mutex::new(Vec::new());

impl Drop for Chunk {
    fn drop(&mut self) {
        // Back to the pool (a clone of the resource: the card is done).
        let mut pool = CHUNKS.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.len() < 64 {
            pool.push(Chunk { resource: self.resource.clone(), gpu: self.gpu, mapped: self.mapped });
            // The pushed chunk's own drop must not run now: it lives on.
        }
    }
}

impl Arena {
    /// `bytes` (256-aligned) of upload memory: card address, offset and
    /// chunk index.
    fn take(&mut self, bytes: u64) -> Option<(u64, usize, usize)> {
        let bytes = bytes as usize;
        if bytes > CHUNK {
            return None;
        }
        if self.chunks.is_empty() || self.used + bytes > CHUNK {
            let pooled = CHUNKS.lock().unwrap_or_else(PoisonError::into_inner).pop();
            let chunk = match pooled {
                Some(c) => c,
                None => {
                    let resource = buffer(CHUNK as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                    let mut mapped = std::ptr::null_mut();
                    // SAFETY: mapped once for its life.
                    unsafe { resource.Map(0, None, Some(&mut mapped)) }.ok()?;
                    // SAFETY: a plain query.
                    let gpu = unsafe { resource.GetGPUVirtualAddress() };
                    Chunk { resource, gpu, mapped: mapped as usize }
                }
            };
            self.chunks.push(chunk);
            self.used = 0;
        }
        let k = self.chunks.len() - 1;
        let offset = self.used;
        self.used += bytes.next_multiple_of(256);
        Some((self.chunks[k].gpu + offset as u64, offset, k))
    }
}

// ------------------------------------------------------------ signatures

/// Host command signatures by (argument kind, stride), made once.
fn host_signature(kind: u32, stride: u32) -> Option<&'static ID3D12CommandSignature> {
    struct Sig(&'static ID3D12CommandSignature);
    // SAFETY: command signatures are free-threaded.
    unsafe impl Send for Sig {}
    static MADE: Mutex<Vec<((u32, u32), Sig)>> = Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, s)) = made.iter().find(|(k, _)| *k == (kind, stride)) {
        return Some(s.0);
    }
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind as i32), ..Default::default() };
    let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: stride, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: a description of one argument; no root arguments.
    if let Err(e) = unsafe { crate::host::host()?.device.CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut signature) } {
        tracing::warn!(error = %e, kind, stride, "host command signature refused");
        return None;
    }
    let sig: &'static ID3D12CommandSignature = Box::leak(Box::new(signature?));
    made.push(((kind, stride), Sig(sig)));
    Some(sig)
}

static TWIN_COPIES: AtomicU64 = AtomicU64::new(0);
static ALIAS_COPIES: AtomicU64 = AtomicU64::new(0);

/// Copies of targets into views of another format, for the log.
pub(crate) fn alias_copies() -> u64 {
    ALIAS_COPIES.load(Relaxed)
}

/// A card buffer for copies through memory, back to its pool once the
/// list that used it ran.
struct Scratch(ID3D12Resource, u64);
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Scratch {}

static SCRATCH: Mutex<Vec<(u64, ID3D12Resource)>> = Mutex::new(Vec::new());

impl Scratch {
    fn take(bytes: u64) -> Option<Scratch> {
        let bytes = bytes.max(65536).next_power_of_two();
        let pooled = {
            let mut pool = SCRATCH.lock().unwrap_or_else(PoisonError::into_inner);
            pool.iter().position(|(b, _)| *b == bytes).map(|i| pool.swap_remove(i).1)
        };
        let r = match pooled {
            Some(r) => r,
            None => buffer(bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON)?,
        };
        Some(Scratch(r, bytes))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let mut pool = SCRATCH.lock().unwrap_or_else(PoisonError::into_inner);
        if pool.len() < 16 {
            pool.push((self.1, self.0.clone()));
        }
    }
}
static TWIN_MISSED: AtomicU64 = AtomicU64::new(0);

/// Copies between depth textures and their twins, and those a compute or
/// copy list could not make, for the log.
pub(crate) fn twin_counts() -> (u64, u64) {
    (TWIN_COPIES.load(Relaxed), TWIN_MISSED.load(Relaxed))
}

/// Copies and resolves bring title textures up to date first
/// (`MUD_COPY_UPLOADS`, on; `=0` off): a source the title filled but no
/// draw showed yet, and a destination's first card write, read the
/// title's picture, not the card's empty memory.
fn copy_uploads() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_COPY_UPLOADS").is_none_or(|v| v != "0"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_views_read_typeless_copies_as_depth() {
        // D24S8 typeless copy, no description: D24S8.
        assert_eq!(depth_format(44, 0, false), 45);
        // A described D32 view of a D32 typeless copy.
        assert_eq!(depth_format(39, 40, true), 40);
        // A console 16-bit depth view of the 24-bit stand-in.
        assert_eq!(depth_format(44, 118, true), 45);
        // A typed copy keeps its own.
        assert_eq!(depth_format(40, 0, false), 40);
    }

    #[test]
    fn target_views_of_typeless_copies_are_typed() {
        // An sRGB view of a typeless (unordered) copy keeps sRGB.
        assert_eq!(target_view_format(27, 29, true, 0), 29);
        // A linear view of a typeless copy of an sRGB target: linear.
        assert_eq!(target_view_format(27, 28, true, 29), 28);
        // No description: the title's own format.
        assert_eq!(target_view_format(27, 0, false, 29), 29);
        // No description: linear.
        assert_eq!(target_view_format(27, 0, false, 0), 28);
        // A typed copy keeps its format.
        assert_eq!(target_view_format(28, 29, true, 0), 28);
    }
}

