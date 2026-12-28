//! Rev 7, 2026-12-15. Share transitions for adjacent, independent detiles
//! in one host copy wave. Never share bytes, extend the scratch pool, or
//! reorder texture copies. Each command keeps its original fence owners.
use super::{Pass, Prepared, SCRATCH_BYTES};
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

// Bound both the stack and the pairwise checks on the submit thread.
const MAX: usize = 8;

#[derive(Clone, Copy)]
pub(crate) struct Piece<'a> {
    /// Original queue index. Even an unresolved or Shows op ends the run.
    pub(crate) index: usize,
    pub(crate) prepared: &'a Prepared,
    pub(crate) target: &'a ID3D12Resource,
    pub(crate) subresource: u32,
}

/// 2026-12-15: verify the exact shader write footprint, including row
/// padding but excluding the unused padding after the final row. D3D12's
/// copyable byte count may omit that padding. Only accept 2D BC blocks.
fn fits(
    interval: (u64, u64),
    at: u64,
    f: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    params: &[u32; 24],
) -> bool {
    let (begin, end) = interval;
    let desc = &f.Footprint;
    let (width, height, pitch, bytes) = (params[0], params[1], params[2], params[3]);
    if begin != at || f.Offset != at || !at.is_multiple_of(512)
        || end > SCRATCH_BYTES || begin >= end || desc.Depth != 1
        || width == 0 || height == 0 || width != desc.Width.div_ceil(4)
        || height != desc.Height.div_ceil(4) || desc.RowPitch != pitch
        || !pitch.is_multiple_of(256) || !matches!(bytes, 8 | 16)
        || crate::resource::element(desc.Format.0 as u32) != Some((u64::from(bytes), 4))
    {
        return false;
    }
    let row = u64::from(width) * u64::from(bytes);
    let pitch = u64::from(pitch);
    row <= pitch && u64::from(height - 1) * pitch + row <= end - begin
}

#[derive(Clone, Copy)]
struct Span {
    index: usize,
    arena: usize,
    output: usize,
    input: usize,
    target: usize,
    subresource: u32,
    begin: u64,
    end: u64,
}

impl Span {
    fn get(piece: Piece<'_>) -> Option<Self> {
        let p = piece.prepared;
        let (arena, lease) = &p._scratch;
        let (begin, end) = lease.as_ref()?.interval();
        if p.output.as_raw() != arena.buffer.as_raw()
            || !fits((begin, end), p.output_at, &p.footprint, &p.params)
        {
            return None;
        }
        let span = Self {
            index: piece.index,
            arena: Arc::as_ptr(arena) as usize,
            output: p.output.as_raw() as usize,
            input: p.raw.as_raw() as usize,
            target: piece.target.as_raw() as usize,
            subresource: piece.subresource,
            begin,
            end,
        };
        (span.input != span.output && span.target != span.output && span.input != span.target)
            .then_some(span)
    }

    /// The input buffers are immutable, so reads may share a buffer.
    /// Every output must be disjoint even for repeated/cloned preparations.
    fn independent(self, other: Self) -> bool {
        self.arena == other.arena && self.output == other.output
            && (self.end <= other.begin || other.end <= self.begin)
            && self.target != other.input && other.target != self.input
            && (self.target != other.target || self.subresource != other.subresource)
    }
}

/// 2026-12-15: stop at the very first gap, conflict or invalid span. The
/// host retries the unconsumed suffix in its original order.
fn accepts(used: &[Span], next: Span) -> bool {
    used.last().and_then(|s| s.index.checked_add(1)) == Some(next.index)
        && used.iter().all(|&s| next.independent(s))
}

/// p15-a3: the group as the overlap check sees it (`amd_speed::mips::detile_group::apart`).
fn apart(spans: &[Span]) -> bool {
    use crate::amd_speed::mips::detile_group::Extent;
    let mut extents = [Extent { begin: 0, end: 0, input: 0, target: 0, subresource: 0 }; MAX];
    for (e, s) in extents.iter_mut().zip(spans) {
        *e = Extent { begin: s.begin, end: s.end, input: s.input, target: s.target, subresource: s.subresource };
    }
    crate::amd_speed::mips::detile_group::apart(&extents[..spans.len().min(MAX)])
}

/// Record the longest safe prefix, returning zero without recording if
/// fewer than two pieces qualify.
///
/// # Safety
/// The caller supplies one wave of an open graphics list with destinations
/// already in COPY_DEST and keeps all inputs, leases and textures alive
/// through the submission. All pieces must be distinct live queue entries.
pub(crate) unsafe fn record<'a>(
    list: &ID3D12GraphicsCommandList,
    pieces: impl Iterator<Item = Piece<'a>>,
) -> usize {
    let Some(pass) = super::pass() else { return 0 };
    // SAFETY: the caller supplies the wave and holds each resource.
    let n = unsafe { record_with(pass, list, pieces) };
    if n > 1 && crate::rev5::trace() {
        super::pressure::recorded(n);
    }
    // p15-a3: counted only with CMAC_AMD_DETILE_GROUP on.
    if n > 1 {
        crate::amd_speed::mips::detile_group::grouped(n);
    }
    n
}

/// 2026-12-15: the device test exercises this same recorder with its own
/// pass. Validate the entire prefix before changing any resource state.
pub(super) unsafe fn record_with<'a>(
    pass: &Pass,
    list: &ID3D12GraphicsCommandList,
    mut pieces: impl Iterator<Item = Piece<'a>>,
) -> usize {
    let Some(first) = pieces.next() else { return 0 };
    let Some(span) = Span::get(first) else { return 0 };
    let mut group = [first; MAX];
    let mut spans = [span; MAX];
    let mut n = 1;
    for next in pieces.take(MAX - 1) {
        let Some(span) = Span::get(next) else { break };
        if !accepts(&spans[..n], span) {
            break;
        }
        group[n] = next;
        spans[n] = span;
        n += 1;
    }
    if n < 2 {
        return 0;
    }
    // p15-a3, 2026-12-26: with CMAC_AMD_DETILE_GROUP on, the whole group is checked once more
    // before any state changes (the overlap assert); one that fails goes piece by piece, counted.
    // Off (and for the trial bundle) nothing more is checked.
    if crate::amd_speed::mips::detile_group::on() && !apart(&spans[..n]) {
        crate::amd_speed::mips::detile_group::refused();
        return 0;
    }
    let group = &group[..n];
    let output = &first.prepared.output;
    // SAFETY: all dispatches touch disjoint leased ranges of the same
    // buffer and read only their independent immutable uploads. D3D12
    // permits those UAV writes in any order. The whole-buffer transition
    // before copying orders every write. Copy destinations keep their
    // original wave state, subresource and order. The borrowed COM handles
    // remain alive through the submission, exactly as for one dispatch.
    unsafe {
        super::begin(pass, list, output);
        for piece in group {
            super::dispatch(list, piece.prepared);
        }
        super::ready_to_copy(list, output);
        for piece in group {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(piece.target),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: piece.subresource },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(output),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: piece.prepared.footprint },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        list.ResourceBarrier(&[crate::host::transition(
            output,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        )]);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM};

    // 2026-12-15: check every earlier lease, even with holes out of order.
    #[test]
    fn adjacent_only_with_independent_sources_and_destinations() {
        let a = Span { index: 10, arena: 1, output: 2, input: 3, target: 4, subresource: 0, begin: 1024, end: 1536 };
        let b = Span { index: 11, subresource: 1, begin: 0, end: 512, ..a };
        let c = Span { index: 12, subresource: 2, begin: 512, end: 1024, ..a };
        assert!(accepts(&[a], b));
        assert!(accepts(&[a, b], c));
        for rejected in [
            Span { index: 13, ..c },
            Span { arena: 5, ..c },
            Span { output: 5, ..c },
            Span { begin: 511, ..c },
            Span { end: 1025, ..c },
            Span { target: a.input, ..c },
            Span { input: b.target, ..c },
            Span { subresource: 0, ..c },
        ] {
            assert!(!accepts(&[a, b], rejected));
        }
    }

    // p15-a3, 2026-12-26: every group `accepts` builds passes the overlap check, and a group
    // with two outputs over one another fails it; off, the check is not asked (no switch in tests).
    #[test]
    fn the_overlap_check_passes_every_accepted_group() {
        let a = Span { index: 10, arena: 1, output: 2, input: 3, target: 4, subresource: 0, begin: 1024, end: 1536 };
        let b = Span { index: 11, subresource: 1, begin: 0, end: 512, ..a };
        let c = Span { index: 12, subresource: 2, begin: 512, end: 1024, ..a };
        assert!(accepts(&[a], b) && accepts(&[a, b], c));
        assert!(apart(&[a, b, c]));
        assert!(!apart(&[a, Span { begin: 1000, end: 1100, subresource: 3, ..c }]));
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || assert!(!crate::amd_speed::mips::detile_group::on()));
        }
    }

    // 2026-12-15: padded BC1 mip, with only the final row's actual bytes
    // inside the declared extent. Reject wrong offsets, formats and sizes.
    #[test]
    fn footprint_cannot_escape_an_output_lease() {
        let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 512,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: DXGI_FORMAT_BC1_UNORM, Width: 68, Height: 8, Depth: 1, RowPitch: 256,
            },
        };
        let mut params = [0; 24];
        params[..4].copy_from_slice(&[17, 2, 256, 8]);
        assert!(fits((512, 904), 512, &f, &params));
        assert!(!fits((512, 903), 512, &f, &params));
        assert!(!fits((0, 1024), 512, &f, &params));
        assert!(!fits((512, 1024), 0, &f, &params));
        assert!(!fits((512, SCRATCH_BYTES + 1), 512, &f, &params));
        params[2] = 512;
        assert!(!fits((512, 2048), 512, &f, &params));
        params[2] = 256;
        f.Footprint.Depth = 2;
        assert!(!fits((512, 2048), 512, &f, &params));
        f.Footprint.Depth = 1;
        f.Footprint.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        assert!(!fits((512, 2048), 512, &f, &params));
    }
}
