//! Per-frame phase timestamps, M0 (interfaces §1.5, L03). Skeleton: nothing written, nothing known.

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Start = 0,
    GbufEnd = 1,
    CascadesEnd = 2,
    LightingEnd = 3,
    SceneEnd = 4,
    FsrEnd = 5,
    HudEnd = 6,
    End = 7,
}

/// A timestamp query of `mark` for the frame now being recorded, written into `list` (a ring of
/// 8 marks × 64 frames, our own query heap, resolved at the frame's present).
pub(crate) fn write(list: &ID3D12GraphicsCommandList, mark: Mark) {}

/// Called by phase::edge: which mark, if any, the edge is.
pub(crate) fn mark_of(from: Option<u8>, to: Option<u8>) -> Option<Mark> {
    None
}

/// At each title present (dlssfg hook): resolve the oldest complete frame, add its 8 offsets (µs from Start)
/// to the window; every 5 s emit 1003 per mark (aux = mark, p = p5/p50/p95/p99 µs).
pub(crate) fn at_present(host: &crate::host::Host) {}

/// The latest complete frame's GbufEnd − Start in µs (clock.rs and camera.rs read it).
pub(crate) fn last_gbuf_end_us() -> Option<u32> {
    None
}
