//! `CMAC_SCOPED_BARRIERS`: the waits the layer puts around its own copies name
//! the buffers they are for, or the stages that can read the texture, instead
//! of every stage and every byte.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 74d9a04 (first in
//! v0.7.8), `crates/larp-gpu/src/barriers.rs` (`copy_scope`, `wait_for_copy`,
//! `wait_for_copy_dest`, `copy_stages`, `block_wait`, `upload_stages`,
//! `resting_scope`, `can_prepend_upload`), the switch there
//! `VODKA_SCOPED_BARRIERS`, adapted there from @frizzynero's Whiskey v0.1.2;
//! 2026-12-22. Off unless `1`, as in vodka. Not here: its waits for a depth
//! texture's twin, which are of an older commit, and its scopes of the ray
//! tracing builds (`crate::rt`).
//!
//! In a file of its own beside [`super`], whose lines several changes meet in.

use super::*;

const SYNC_RAYTRACING: u32 = 0x100;
const SYNC_RESOLVE: u32 = 0x400;
const SYNC_CLEAR_UAV: u32 = 0x8000;
const ACCESS_RENDER_TARGET: u32 = 0x8;
const ACCESS_DEPTH_STENCIL_READ: u32 = 0x40;
const ACCESS_RESOLVE_DEST: u32 = 0x1000;
const ACCESS_RESOLVE_SOURCE: u32 = 0x2000;

/// `CMAC_SCOPED_BARRIERS=1`, read once.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_SCOPED_BARRIERS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("the layer's waits around its copies name what they are for (CMAC_SCOPED_BARRIERS)");
        }
        on
    })
}

/// `D3D12_BUFFER_BARRIER`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Buffer {
    sync: [u32; 2],
    access: [u32; 2],
    resource: usize,
    offset: u64,
    size: u64,
}
const _: () = assert!(size_of::<Buffer>() == size_of::<windows::Win32::Graphics::Direct3D12::D3D12_BUFFER_BARRIER>());

fn copy_buffer_barrier(phase: Wait, resource: usize, access: u32) -> Buffer {
    let mut b = Buffer { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, access], resource, offset: 0, size: u64::MAX };
    if phase == Wait::CopyAfter {
        b.sync.reverse();
        b.access.reverse();
    }
    b
}

/// The barriers of a copy from `src` to `dst` (`None`: into a texture, whose
/// own barriers are the title's). Only the copy side is known: any access on
/// the other side keeps earlier uploads and clears and later indirect reads in
/// order on both queue types. `None`: a copy within one buffer, which keeps its
/// three global waits.
fn copy_scope(phase: Wait, src: usize, dst: Option<usize>) -> Option<([Buffer; 2], usize)> {
    if dst == Some(src) || !matches!(phase, Wait::CopyBefore | Wait::CopyAfter) {
        return None;
    }
    let read = copy_buffer_barrier(phase, src, ACCESS_COPY_SOURCE);
    Some(match dst {
        Some(dst) => ([read, copy_buffer_barrier(phase, dst, ACCESS_COPY_DEST)], 2),
        None => ([read, read], 1),
    })
}

/// [`super::wait`] around a copy from `src` to `dst` on the card, or into a
/// texture ([`copy_scope`]).
pub(crate) fn wait_for_copy(list: &HostList, phase: Wait, src: &ID3D12Resource, dst: Option<&ID3D12Resource>) {
    tally::site(if dst.is_some() { tally::Site::Buffers } else { tally::Site::IntoTexture });
    if on()
        && let Some((barriers, count)) = copy_scope(phase, src.as_raw() as usize, dst.map(|d| d.as_raw() as usize))
    {
        record_buffers(list, phase, &barriers[..count]);
    } else if dst.is_none() {
        // (Alone: the caller's copy has no wait after it, [`super::wait`]; 2026-12-22.)
        wait_alone(list, phase);
    } else {
        // (A copy of buffers: `CMAC_DEEP_BARRIERS`, `CMAC_COPY_BATCH_BARRIERS`, 2026-12-22.)
        let phase = match phase {
            Wait::CopyBefore => Wait::BufferCopyBefore,
            Wait::CopyAfter => Wait::BufferCopyAfter,
            _ => phase,
        };
        wait(list, phase);
    }
}

/// [`super::wait`] around a copy of a title texture into `dst`: the read goes
/// by the title's own barriers of the texture, only the buffer needs one.
pub(crate) fn wait_for_copy_dest(list: &HostList, phase: Wait, dst: &ID3D12Resource) {
    tally::site(tally::Site::TextureToBuffer);
    if on() && matches!(phase, Wait::CopyBefore | Wait::CopyAfter) {
        record_buffers(list, phase, &[copy_buffer_barrier(phase, dst.as_raw() as usize, ACCESS_COPY_DEST)]);
    } else {
        wait(list, phase);
    }
}

fn record_buffers(list: &HostList, _phase: Wait, buffers: &[Buffer]) {
    list.noted_barrier();
    tally::scoped();
    #[cfg(feature = "diagnostics")]
    {
        list.note_op(|| format!("wait (ours, {}): {} scoped buffer barriers", _phase.name(), buffers.len()));
        recorded(list, _phase.site());
        crate::passes::by(_phase.site());
    }
    let group = D3D12_BARRIER_GROUP {
        Type: windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: buffers.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: buffers.as_ptr().cast() },
    };
    // SAFETY: an open list; `Buffer` has `D3D12_BUFFER_BARRIER`'s layout, the
    // barriers outlive the call, and the list keeps the buffers they name.
    unsafe { list.list.list7().Barrier(&[group]) };
}

/// The stages that can use a texture in `layout`, which holds a copy's access
/// with no barrier of its own. One in the common or the general read layout can
/// be followed by a narrow barrier of the title's, also in another list: a
/// texture barrier of ours that ends in every stage would then break the order
/// of barriers, so the stages go into the global one. `None`: not known.
fn copy_stages(layout: u32, compute: bool) -> Option<u32> {
    match (layout, compute) {
        (LAYOUT_COPY_SOURCE | LAYOUT_COPY_DEST, _) | (22 | 23, false) | (28 | 29, true) => Some(SYNC_COPY),
        (LAYOUT_COMMON | LAYOUT_GENERIC_READ, _) | (18 | 19, false) | (24 | 25, true) => {
            let shaders = if compute { SYNC_COMPUTE_SHADING } else { SYNC_DRAW | SYNC_ALL_SHADING };
            let extra = match layout {
                18 | 24 => SYNC_CLEAR_UAV,
                LAYOUT_DIRECT_GENERIC_READ => SYNC_RESOLVE,
                _ => 0,
            };
            Some(SYNC_COPY | shaders | SYNC_RAYTRACING | extra)
        }
        _ => None,
    }
}

/// [`super::wait`] around a copy of a texture's subresource in `layout` (`None`:
/// not known) into a readback item's block, memory of the layer's own.
pub(crate) fn wait_for_block(list: &HostList, phase: Wait, layout: Option<u32>) {
    tally::site(tally::Site::ToBlock);
    if !on() {
        wait(list, phase);
        return;
    }
    // SAFETY: a plain query on a live list.
    let compute =
        unsafe { list.list.list7().GetType() } == windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE_COMPUTE;
    let global = block_wait(phase, layout, compute, true);
    list.noted_barrier();
    #[cfg(feature = "diagnostics")]
    {
        list.note_op(|| format!("wait (ours, {}): global {}", phase.name(), global.text()));
        recorded(list, phase.site());
        crate::passes::by(phase.site());
    }
    tally::recorded(&global);
    record(list.list.list7(), &[global], &[]);
}

fn block_wait(phase: Wait, layout: Option<u32>, compute: bool, scoped: bool) -> Global {
    let stages = layout.filter(|&l| scoped && holds(l, ACCESS_COPY_SOURCE)).and_then(|l| copy_stages(l, compute));
    let mut global = phase.global();
    if let Some(stages) = stages {
        match phase {
            Wait::CopyBefore => global.sync[0] = stages,
            Wait::CopyAfter => global.sync[1] = stages,
            _ => {}
        }
    }
    global
}

/// The stages behind an upload into a subresource in `layout` that needed no
/// barrier back ([`super::bracket`]).
fn upload_stages(layout: Option<u32>) -> u32 {
    layout.filter(|&l| holds(l, ACCESS_COPY_DEST)).and_then(|l| copy_stages(l, false)).unwrap_or(SYNC_ALL)
}

fn upload_barrier(stages: u32) -> Global {
    let sync = if stages & SYNC_ALL != 0 { SYNC_ALL } else { stages };
    Global { sync: [SYNC_COPY, sync], access: [ACCESS_COPY_DEST, ACCESS_COMMON] }
}

/// Behind the copies into title textures of a list of the layer's that is held
/// for a submission's call: the lists behind it in the call see them.
/// `written`: each subresource copied into, for `CMAC_SCOPED_BARRIERS`; every
/// stage without it.
pub(crate) fn upload_wait<'a>(
    list: &ID3D12GraphicsCommandList,
    written: impl Iterator<Item = (&'a crate::resource::HostTexture, u32)>,
) {
    let stages =
        if on() { written.fold(SYNC_NONE, |stages, (host, sub)| stages | upload_stages(host.layout_of(sub))) } else { SYNC_ALL };
    if stages == SYNC_NONE {
        return;
    }
    let list7 = list
        .cast::<ID3D12GraphicsCommandList7>()
        .unwrap_or_else(|e| crate::host::fail(format_args!("a host list is no ID3D12GraphicsCommandList7 ({e})")));
    record(&list7, &[upload_barrier(stages)], &[]);
}

/// Whether a list that ends with the barriers `back` may be held for a
/// submission's call. A barrier back that ends in a layout's own stages
/// ([`resting`]) needs the end of a call behind it: which stages the title's
/// next barrier of the texture begins with is not known.
pub(crate) fn can_hold(back: &[Texture]) -> bool {
    !on() || back.is_empty()
}

/// The sync and access a texture in `layout` is taken from and given back to
/// by the layer's own barriers ([`super::around`]).
pub(super) fn resting(layout: u32) -> (u32, u32) {
    resting_scope(layout, on())
}

fn resting_scope(layout: u32, scoped: bool) -> (u32, u32) {
    match layout {
        LAYOUT_UNDEFINED => (SYNC_NONE, ACCESS_NO_ACCESS),
        _ if !scoped => (SYNC_ALL, ACCESS_COMMON),
        LAYOUT_RENDER_TARGET => (SYNC_RENDER_TARGET, ACCESS_RENDER_TARGET),
        LAYOUT_UNORDERED_ACCESS | 20 | 26 => (SYNC_ALL_SHADING | SYNC_CLEAR_UAV, ACCESS_UNORDERED_ACCESS),
        LAYOUT_DEPTH_STENCIL_WRITE => (SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_WRITE | ACCESS_DEPTH_STENCIL_READ),
        LAYOUT_DEPTH_STENCIL_READ => (SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_READ),
        LAYOUT_SHADER_RESOURCE | 21 | 27 => (SYNC_ALL_SHADING, ACCESS_SHADER_RESOURCE),
        LAYOUT_COPY_SOURCE | 22 | 28 => (SYNC_COPY, ACCESS_COPY_SOURCE),
        LAYOUT_COPY_DEST | 23 | 29 => (SYNC_COPY, ACCESS_COPY_DEST),
        LAYOUT_RESOLVE_SOURCE => (SYNC_RESOLVE, ACCESS_RESOLVE_SOURCE),
        LAYOUT_RESOLVE_DEST => (SYNC_RESOLVE, ACCESS_RESOLVE_DEST),
        _ => (SYNC_ALL, ACCESS_COMMON),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_only_copy_scope_never_reads_the_owned_buffer() {
        let before = copy_buffer_barrier(Wait::CopyBefore, 42, ACCESS_COPY_DEST);
        let after = copy_buffer_barrier(Wait::CopyAfter, 42, ACCESS_COPY_DEST);
        assert_eq!((before.resource, after.resource), (42, 42));
        assert_eq!((before.offset, before.size), (0, u64::MAX));
        assert_eq!((before.sync, before.access), ([SYNC_ALL, SYNC_COPY], [ACCESS_COMMON, ACCESS_COPY_DEST]));
        assert_eq!((after.sync, after.access), ([SYNC_COPY, SYNC_ALL], [ACCESS_COPY_DEST, ACCESS_COMMON]));
    }

    #[test]
    fn scoped_copy_waits_cover_both_buffers_and_leave_self_copies_global() {
        let (before, n) = copy_scope(Wait::CopyBefore, 1, Some(2)).unwrap();
        let (after, m) = copy_scope(Wait::CopyAfter, 1, Some(2)).unwrap();
        assert_eq!((n, m), (2, 2));
        for (i, access) in [ACCESS_COPY_SOURCE, ACCESS_COPY_DEST].into_iter().enumerate() {
            assert_eq!(before[i].resource, i + 1);
            assert_eq!((before[i].sync, before[i].access), ([SYNC_ALL, SYNC_COPY], [ACCESS_COMMON, access]));
            assert_eq!((after[i].sync, after[i].access), ([SYNC_COPY, SYNC_ALL], [access, ACCESS_COMMON]));
        }
        let (read, n) = copy_scope(Wait::CopyBefore, 1, None).unwrap();
        assert_eq!((n, read[0].resource, read[0].access[1]), (1, 1, ACCESS_COPY_SOURCE));
        for wait in [Wait::CopyBefore, Wait::CopyBetween, Wait::CopyAfter] {
            assert!(copy_scope(wait, 1, Some(1)).is_none());
        }
        assert!(copy_scope(Wait::CopyBetween, 1, Some(2)).is_none());
    }

    #[test]
    fn texture_copy_stages_respect_queue_layout_and_unknown_fallback() {
        assert_eq!(copy_stages(LAYOUT_COPY_SOURCE, false), Some(SYNC_COPY));
        assert_eq!(copy_stages(22, true), None);
        assert_eq!(copy_stages(28, false), None);
        assert_eq!(copy_stages(24, true), Some(SYNC_COMPUTE_SHADING | SYNC_RAYTRACING | SYNC_CLEAR_UAV | SYNC_COPY));
        assert_eq!(copy_stages(LAYOUT_GENERIC_READ, true), Some(SYNC_COMPUTE_SHADING | SYNC_RAYTRACING | SYNC_COPY));
        assert_eq!(upload_stages(Some(LAYOUT_COMMON)), SYNC_DRAW | SYNC_ALL_SHADING | SYNC_RAYTRACING | SYNC_COPY);
        assert_eq!(upload_stages(Some(18)), SYNC_DRAW | SYNC_ALL_SHADING | SYNC_RAYTRACING | SYNC_COPY | SYNC_CLEAR_UAV);
        assert_eq!(upload_stages(Some(23)), SYNC_COPY);
        for layout in [None, Some(24), Some(29), Some(LAYOUT_GENERIC_READ), Some(LAYOUT_UNDEFINED)] {
            assert_eq!(upload_stages(layout), SYNC_ALL);
        }
    }

    #[test]
    fn block_and_upload_waits_scope_only_proven_layouts() {
        let stages = SYNC_COPY | SYNC_DRAW | SYNC_ALL_SHADING | SYNC_RAYTRACING | SYNC_RESOLVE;
        let layout = Some(LAYOUT_DIRECT_GENERIC_READ);
        assert_eq!(block_wait(Wait::CopyBefore, layout, false, true).sync, [stages, SYNC_COPY]);
        assert_eq!(block_wait(Wait::CopyAfter, layout, false, true).sync, [SYNC_COPY, stages]);
        for phase in [Wait::CopyBefore, Wait::CopyAfter] {
            for (l, compute, on) in
                [(layout, true, true), (None, false, true), (layout, false, false), (Some(LAYOUT_COPY_DEST), false, true)]
            {
                let fallback = block_wait(phase, l, compute, on);
                assert_eq!(fallback.sync, phase.global().sync);
                assert_eq!(fallback.access, phase.global().access);
            }
        }
        let skipped = upload_stages(Some(18));
        assert_eq!(upload_barrier(skipped).sync, [SYNC_COPY, skipped]);
        assert_eq!(upload_barrier(skipped | upload_stages(None)).sync, [SYNC_COPY, SYNC_ALL]);
    }

    /// Without the switch, and for a layout with no stages of its own, the
    /// texture is given back to every stage, as before 2026-12-22.
    #[test]
    fn a_texture_rests_in_its_layouts_own_stages_only_when_asked() {
        assert_eq!(resting_scope(LAYOUT_UNDEFINED, false), (SYNC_NONE, ACCESS_NO_ACCESS));
        assert_eq!(resting_scope(LAYOUT_UNDEFINED, true), (SYNC_NONE, ACCESS_NO_ACCESS));
        for layout in 0..32 {
            assert_eq!(resting_scope(layout, false), (SYNC_ALL, ACCESS_COMMON));
        }
        assert_eq!(resting_scope(LAYOUT_COMMON, true), (SYNC_ALL, ACCESS_COMMON));
        assert_eq!(resting_scope(LAYOUT_RENDER_TARGET, true), (SYNC_RENDER_TARGET, ACCESS_RENDER_TARGET));
        assert_eq!(resting_scope(LAYOUT_COPY_DEST, true), (SYNC_COPY, ACCESS_COPY_DEST));
    }
}
