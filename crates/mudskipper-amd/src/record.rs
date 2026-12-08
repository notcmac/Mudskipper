//! Recording a tape's piece into a host list (run by the translation
//! workers). Draw state is kept here as the title set it and applied to the
//! host list at each draw or dispatch, so a piece after a cut starts from the
//! state the title left.

use std::ops::Range;

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use crate::list::{Cmd, Tape};
use crate::watch::faults::{self, Fault};

/// The draw state the title set, as of the end of the pieces made so far.
#[derive(Default, Clone, Debug)]
pub(crate) struct State {
    pub(crate) pipeline: usize,
    pub(crate) topology: u32,
    pub(crate) viewports: Vec<[f32; 6]>,
    pub(crate) scissors: Vec<[i32; 4]>,
    pub(crate) blend_factor: [f32; 4],
    pub(crate) stencil_ref: u32,
    pub(crate) depth_bounds: (f32, f32),
    pub(crate) heaps: [usize; 2],
    pub(crate) index_buffer: (u64, u32, u32),
    pub(crate) vertex_buffers: [(u64, u32, u32); 32],
    /// Per bind point (graphics, compute): tables, constants, root views by root index.
    pub(crate) roots: [Roots; 2],
    /// Targets: colour count, the records' words (16 each, depth last), depth.
    pub(crate) targets: Option<(u32, Vec<u32>, bool)>,
}

#[derive(Default, Clone, Debug)]
pub(crate) struct Roots {
    pub(crate) tables: [u64; 32],
    /// Per root parameter: its constants as set so far.
    pub(crate) constants: Vec<Vec<u32>>,
    pub(crate) views: [u64; 32],
}

/// A transition barrier of a whole resource.
pub(crate) fn transition(resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, from: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES, to: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES) -> windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_BARRIER {
    use windows::Win32::Graphics::Direct3D12::*;
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer the barrier never releases.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    }
}

/// The part of `state` a list of `kind` may name (0 direct, 2 compute, 3
/// copy): compute lists know no pixel, target, depth or input states, copy
/// lists only the copy states. A resource resting in a state the list
/// cannot name is moved from and back to what it can (as the old engine's
/// `legal_for` did on this card).
pub(crate) fn legal(kind: u32, state: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES) -> windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES {
    use windows::Win32::Graphics::Direct3D12::*;
    match kind {
        2 => {
            state
                & !(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE
                    | D3D12_RESOURCE_STATE_RENDER_TARGET
                    | D3D12_RESOURCE_STATE_DEPTH_WRITE
                    | D3D12_RESOURCE_STATE_DEPTH_READ
                    | D3D12_RESOURCE_STATE_INDEX_BUFFER
                    | D3D12_RESOURCE_STATE_STREAM_OUT
                    | D3D12_RESOURCE_STATE_RESOLVE_DEST
                    | D3D12_RESOURCE_STATE_RESOLVE_SOURCE)
        }
        3 => state & (D3D12_RESOURCE_STATE_COPY_DEST | D3D12_RESOURCE_STATE_COPY_SOURCE),
        _ => state,
    }
}

/// A transition a list of `kind` may record, if it changes anything.
pub(crate) fn transition_on(
    kind: u32,
    resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    from: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
    to: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
) -> Option<windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_BARRIER> {
    let (from, to) = (legal(kind, from), legal(kind, to));
    (from != to).then(|| transition(resource, from, to))
}

/// What recording a piece leaves besides the host list: the CPU steps
/// around its submission and what the list must hold until it ran.
#[derive(Default)]
pub(crate) struct Out {
    pub(crate) before: Vec<crate::timeline::Before>,
    pub(crate) after: Vec<crate::timeline::After>,
    pub(crate) keep: Vec<Box<dyn std::any::Any + Send>>,
    /// Lists sent right after (read-backs of card sides).
    pub(crate) post: Vec<windows::Win32::Graphics::Direct3D12::ID3D12CommandList>,
}

/// Whether a piece has anything for the card (state alone does not).
pub(crate) fn needs_card(cmds: &[Cmd]) -> bool {
    cmds.iter().any(|c| !is_state(c))
}

fn is_state(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Begin { .. }
            | Cmd::Topology(_)
            | Cmd::Viewports(_)
            | Cmd::Scissors(_)
            | Cmd::BlendFactor(_)
            | Cmd::StencilRef(_)
            | Cmd::DepthBounds(..)
            | Cmd::Pipeline(_)
            | Cmd::Heaps(_)
            | Cmd::Table { .. }
            | Cmd::Constants { .. }
            | Cmd::RootView { .. }
            | Cmd::IndexBuffer { .. }
            | Cmd::VertexBuffers { .. }
    )
}

/// Takes the state changes of a piece with nothing for the card.
pub(crate) fn follow(tape: &Tape, range: Range<usize>, state: &mut State) {
    for cmd in &tape.cmds[range] {
        keep(tape, cmd, state);
    }
}

fn keep(tape: &Tape, cmd: &Cmd, s: &mut State) {
    match cmd {
        Cmd::Begin { pipeline } => {
            *s = State { pipeline: *pipeline, ..State::default() };
        }
        Cmd::Topology(t) => s.topology = *t,
        Cmd::Viewports(r) => s.viewports = tape.words(r).chunks_exact(6).map(|w| w.map_f32()).collect(),
        Cmd::Scissors(r) => s.scissors = tape.words(r).chunks_exact(4).map(|w| [w[0] as i32, w[1] as i32, w[2] as i32, w[3] as i32]).collect(),
        Cmd::BlendFactor(f) => s.blend_factor = *f,
        Cmd::StencilRef(v) => s.stencil_ref = *v,
        Cmd::DepthBounds(a, b) => s.depth_bounds = (*a, *b),
        Cmd::Pipeline(p) => s.pipeline = *p,
        Cmd::Heaps(r) => {
            for (i, pair) in tape.words(r).chunks_exact(2).take(2).enumerate() {
                s.heaps[i] = (u64::from(pair[0]) | u64::from(pair[1]) << 32) as usize;
            }
        }
        Cmd::Table { compute, index, handle } => {
            if let Some(t) = s.roots[usize::from(*compute)].tables.get_mut(*index as usize) {
                *t = *handle;
            }
        }
        Cmd::Constants { compute, index, offset, values } => {
            let constants = &mut s.roots[usize::from(*compute)].constants;
            let (index, offset) = (*index as usize, *offset as usize);
            if index < 64 {
                if constants.len() <= index {
                    constants.resize(index + 1, Vec::new());
                }
                let values = tape.words(values);
                let c = &mut constants[index];
                if c.len() < offset + values.len() {
                    c.resize(offset + values.len(), 0);
                }
                c[offset..offset + values.len()].copy_from_slice(values);
            }
        }
        Cmd::RootView { compute, index, address } => {
            if let Some(v) = s.roots[usize::from(*compute)].views.get_mut(*index as usize) {
                *v = *address;
            }
        }
        Cmd::IndexBuffer { address, size, format } => s.index_buffer = (*address, *size, *format),
        Cmd::VertexBuffers { start, count, views } => {
            let views = tape.words(views);
            for i in 0..*count as usize {
                let slot = *start as usize + i;
                if slot >= 32 {
                    break;
                }
                s.vertex_buffers[slot] = match views.get(i * 4..i * 4 + 4) {
                    Some(w) => (u64::from(w[0]) | u64::from(w[1]) << 32, w[2], w[3]),
                    None => (0, 0, 0),
                };
            }
        }
        Cmd::Targets { colors, records, depth } => s.targets = Some((*colors, tape.words(records).to_vec(), *depth)),
        _ => {}
    }
}

trait MapF32 {
    fn map_f32(&self) -> [f32; 6];
}

impl MapF32 for [u32] {
    fn map_f32(&self) -> [f32; 6] {
        std::array::from_fn(|i| f32::from_bits(self[i]))
    }
}

/// Records a piece into `list`.
pub(crate) fn record(tape: &Tape, range: Range<usize>, list: &ID3D12GraphicsCommandList, kind: u32, state: &mut State, out: &mut Out) {
    let mut rec = crate::draw::Rec::new(list, kind, out);
    for cmd in &tape.cmds[range] {
        if is_state(cmd) {
            keep(tape, cmd, state);
            if matches!(cmd, Cmd::Viewports(_) | Cmd::Scissors(_) | Cmd::BlendFactor(_) | Cmd::StencilRef(_) | Cmd::DepthBounds(..) | Cmd::Begin { .. }) {
                rec.fixed_changed();
            }
            continue;
        }
        match cmd {
            Cmd::Targets { .. } => keep(tape, cmd, state),
            Cmd::Draw { .. } | Cmd::DrawIndexed { .. } => rec.draw(tape, state, cmd),
            Cmd::Dispatch { x, y, z, threads } => rec.dispatch(tape, state, *x, *y, *z, *threads),
            Cmd::DispatchMesh { x, .. } => rec.dispatch_mesh(tape, state, *x),
            Cmd::Indirect { signature, max, args, args_offset, count, count_offset } => rec.indirect(tape, state, *signature, *max, *args, *args_offset, *count, *count_offset),
            Cmd::ClearTarget { record, color, rects } => rec.clear_target(tape.words(record), color, tape.words(rects)),
            Cmd::ClearDepth { record, flags, depth, stencil, rects } => rec.clear_depth(tape.words(record), *flags, *depth, *stencil, tape.words(rects)),
            Cmd::CopyBuffer { dst, dst_offset, src, src_offset, bytes } => rec.copy_buffer(*dst, *dst_offset, *src, *src_offset, *bytes),
            Cmd::CopyMemory { dst, src, bytes } => rec.copy_memory(*dst, *src, *bytes),
            Cmd::CopyResource { dst, src } => rec.copy_resource(*dst, *src),
            Cmd::CopyTexture { at, boxed } => rec.copy_texture(tape.words(at), *boxed),
            Cmd::Resolve { dst, dst_sub, src, src_sub, format } => rec.resolve(*dst, *dst_sub, *src, *src_sub, *format),
            Cmd::Barriers(_) | Cmd::BarrierGroups(_) | Cmd::Sync { .. } => rec.barrier(),
            _ => not_yet(cmd),
        }
    }
    rec.finish();
}

/// A command the engine does not carry out yet: logged once per kind; work
/// that would draw is counted as dropped.
fn not_yet(cmd: &Cmd) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SEEN: [AtomicBool; 40] = [const { AtomicBool::new(false) }; 40];
    let (n, name, work) = match cmd {
        Cmd::Draw { .. } => (0, "draw", true),
        Cmd::DrawIndexed { .. } => (1, "indexed draw", true),
        Cmd::Dispatch { .. } => (2, "dispatch", true),
        Cmd::DispatchMesh { .. } => (3, "mesh dispatch", true),
        Cmd::Indirect { .. } => (4, "indirect", true),
        Cmd::CopyBuffer { .. } => (5, "buffer copy", false),
        Cmd::CopyTexture { .. } => (6, "texture copy", false),
        Cmd::CopyResource { .. } => (7, "resource copy", false),
        Cmd::Resolve { .. } => (8, "resolve", false),
        Cmd::CopyMemory { .. } => (9, "memory copy", false),
        Cmd::Barriers(_) => (10, "barriers", false),
        Cmd::BarrierGroups(_) => (11, "barrier groups", false),
        Cmd::Sync { .. } => (12, "sync", false),
        Cmd::ResolveQueries { .. } => (13, "query resolve", false),
        Cmd::Targets { .. } => (14, "targets", false),
        Cmd::ClearDepth { .. } => (15, "depth clear", false),
        Cmd::ClearTarget { .. } => (16, "target clear", false),
        _ => (39, "other", false),
    };
    if work {
        faults::note(Fault::DrawDropped);
    }
    if !SEEN[n].swap(true, Ordering::Relaxed) {
        tracing::warn!(command = name, "not carried out yet by the new AMD engine");
    }
}
