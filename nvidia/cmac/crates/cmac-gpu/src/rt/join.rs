//! `CMAC_AMD_RT_JOIN_CALLS` (lane idle2-rtbar, 2026-12-23; section 2 of the idle-2 plan's
//! `rt-builds.md`, with the range check its verify asked for): ray-tracing build calls that follow
//! one another on a list with nothing recorded between share their barriers. AMD cards alone, off
//! unless `1`; on any other card it is off whatever its value, and the marks it reads are not kept
//! (`crate::barriers::held::track`).
//!
//! **What changes.** A call that may join ([`own_why`] gives nothing: bottom levels alone, no decode
//! or quantised positions, no structure asking for its compacted size, not a rehydrate and no layer
//! scratch, and its barriers the one global unordered access barrier) does not record the barrier
//! after its builds: the list's holder keeps it ([`super::Holder::rt_end`]) and records it ahead of
//! the next command of any kind, a dispatch, a barrier or the list's close included. The next call,
//! if it may join too and nothing came between, takes that barrier back unrecorded and records no
//! barrier before its builds; the one global barrier after the last call of the run stands for all.
//! No command moves: the order is "all the run's position copies and builds, one global barrier,
//! the next command", which is what every reader of the builds was ordered by before.
//!
//! **Why it is the same picture.** D3D12 needs an unordered access barrier between a write of a
//! structure (or its scratch, or a range of the positions pool) and any later read or write of the
//! same bytes. A call joins only where none of its structures, scratch ranges and pool ranges meets
//! one that the calls before it in the run wrote ([`fits`]), checked before anything of the call is
//! recorded. That covers a structure built again in place, an update, scratch the title used twice
//! and a pool range written again in place: each makes the call record its barrier before, as
//! today. Its inputs (vertices, indices, transforms) were written by the title before the run's
//! first call and are ordered by that call's barrier before; nothing is recorded between. The
//! vertex and index ranges each call reads are kept too (review of 2026-12-23): a call does not join
//! where what it writes meets what a call before it read, or what it reads meets what one wrote
//! (memory the title used again between two calls with no barrier of its own). Inside a
//! call the builds are ordered as before (`super::batch_order`). A top level never joins, so every
//! bottom level it reads is finished before it.
//!
//! The count of what could join is kept whether the switch is on or not (`barriers::tally`,
//! `ray tracing calls over` and the black box's `rt_join`, 950).
//!
//! Becomes default or removed: the AMD default only if a standing pair at 18:30 with
//! `CMAC_CARD_TIMES=1` shows at least 15 joinable calls a frame and the "layer: ray-tracing
//! structure builds" plus "layer: ray-tracing build barriers" time falling by 0.1 ms or more, with
//! the same pictures and no lost card; removed otherwise.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT};

use super::{D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, D3D12_RESOURCE_BARRIER, Job, Range};
use crate::barriers::held::RtCarry;
use crate::barriers::tally::RtWhy;

/// What the calls of a run wrote ([`RtCarry`]).
pub(super) type Carry = RtCarry;

/// `CMAC_AMD_RT_JOIN_CALLS`, read once (at the first build call, after the host device is made).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse(cmac_core::switch::on("CMAC_AMD_RT_JOIN_CALLS"), crate::barriers::held::track());
        if on {
            tracing::info!(
                "host ray tracing: build calls that follow one another with nothing between share one barrier \
                 (CMAC_AMD_RT_JOIN_CALLS)"
            );
        }
        on
    })
}

/// The switch's value (`asked`) on a card (`amd`): off on any other card's.
fn parse(asked: bool, amd: bool) -> bool {
    asked && amd
}

/// Why the jobs of a call cannot join, read before anything is recorded: a top level, a decode, a
/// compacted size asked for, a rehydrate. `None`: they may (the rest is [`own_why`]'s).
pub(super) fn why_not(jobs: &[Job], rehydrate: bool) -> Option<RtWhy> {
    if jobs.iter().any(|j| j.top) {
        return Some(RtWhy::Top);
    }
    if jobs.iter().any(|j| !j.decodes.is_empty() || !j.positions.is_empty()) {
        return Some(RtWhy::Decode);
    }
    if jobs.iter().any(|j| j.flags & super::ALLOW_COMPACTION != 0) {
        return Some(RtWhy::Post);
    }
    rehydrate.then_some(RtWhy::Scratch)
}

/// `CMAC_CUT_DIAG` (G-K8 of the cut plan): whether the jobs of a call are kept apart by their
/// decode alone: bottom levels, a decode or quantised positions, no compacted size, not a rehydrate.
pub(super) fn decode_alone(jobs: &[Job], rehydrate: bool) -> bool {
    why_not(jobs, rehydrate) == Some(RtWhy::Decode) && !jobs.iter().any(|j| j.flags & super::ALLOW_COMPACTION != 0)
}

/// Why a call whose jobs may join cannot after all: it builds with the layer's scratch
/// (`layer_scratch`), has a post-build buffer (`post`), or its barrier before is not the one global
/// barrier (`one_global`).
pub(super) fn own_why(layer_scratch: bool, post: bool, one_global: bool) -> Option<RtWhy> {
    if layer_scratch {
        Some(RtWhy::Scratch)
    } else if post {
        Some(RtWhy::Post)
    } else if !one_global {
        Some(RtWhy::Shape)
    } else {
        None
    }
}

/// Whether a barrier call is the one global unordered access barrier alone.
pub(super) fn one_global(barriers: &[D3D12_RESOURCE_BARRIER]) -> bool {
    barriers.len() == 1 && super::holds_global(barriers)
}

/// What a call writes: its structures' ranges, its scratch ranges (the title's, or the layer's at
/// `base`), and the pool ranges of its position copies; and what its bottom levels read (`jobs`:
/// their vertex and index ranges, [`reads`]).
pub(super) fn carry(
    descs: &[(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, usize, Option<u32>)],
    scratch_at: &[(Result<u64, u64>, u64, u64)],
    base: u64,
    writes: &[(usize, std::sync::Arc<Range>)],
    jobs: &[Job],
) -> Carry {
    let mut carry = Carry::default();
    for ((desc, k, _), &(at, need, size)) in descs.iter().zip(scratch_at) {
        let s = match at {
            Ok(title) => title,
            Err(offset) => base + offset,
        };
        carry.scratch.push((s, s.saturating_add(need)));
        let d = desc.DestAccelerationStructureData;
        carry.dest.push((d, d.saturating_add(size)));
        if let Some(job) = jobs.get(*k).filter(|j| !j.top) {
            carry.read.extend(job.geometries.iter().flat_map(reads));
        }
    }
    carry.pool.extend(writes.iter().map(|(_, r)| (r.at, r.at.saturating_add(r.len))));
    carry
}

/// The vertex and index ranges a triangle geometry's build reads (more than it reads, never less:
/// every vertex a whole stride and 16 bytes more). None for another kind.
fn reads(g: &D3D12_RAYTRACING_GEOMETRY_DESC) -> Vec<(u64, u64)> {
    if g.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
        return Vec::new();
    }
    // SAFETY: a triangle description (its type, above).
    let t = unsafe { g.Anonymous.Triangles };
    let mut out = Vec::with_capacity(2);
    let v = t.VertexBuffer.StartAddress;
    if v != 0 {
        let len = u64::from(t.VertexCount).saturating_mul(t.VertexBuffer.StrideInBytes.max(16)).saturating_add(16);
        out.push((v, v.saturating_add(len)));
    }
    let index = match t.IndexFormat {
        DXGI_FORMAT_R16_UINT => 2,
        DXGI_FORMAT_R32_UINT => 4,
        _ => 0,
    };
    if index > 0 && t.IndexBuffer != 0 {
        let len = u64::from(t.IndexCount).saturating_mul(index).max(1);
        out.push((t.IndexBuffer, t.IndexBuffer.saturating_add(len)));
    }
    out
}

/// Whether a call writing `next` may follow the calls that wrote `carried` with no barrier between
/// (and the holder keeps no more than it can look at).
pub(super) fn fits(carried: &Carry, next: &Carry) -> bool {
    carried.disjoint(next) && crate::barriers::held::Holder::rt_room(Some(carried), next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carry(dest: &[(u64, u64)], scratch: &[(u64, u64)], pool: &[(u64, u64)]) -> Carry {
        Carry { dest: dest.to_vec(), scratch: scratch.to_vec(), pool: pool.to_vec(), ..Carry::default() }
    }

    #[test]
    fn the_switch_is_off_unless_asked_and_on_amd() {
        assert!(!parse(false, true));
        assert!(!parse(true, false));
        assert!(parse(true, true));
    }

    #[test]
    fn a_call_joins_only_where_no_range_meets_one_written_before() {
        let before = carry(&[(0x1000, 0x2000)], &[(0x9000, 0x9100)], &[(0, 256)]);
        // Disjoint everything: joins.
        assert!(fits(&before, &carry(&[(0x2000, 0x3000)], &[(0x9100, 0x9200)], &[(256, 512)])));
        // The same structure again (an update or a rebuild in place): its barrier stays.
        assert!(!fits(&before, &carry(&[(0x1800, 0x1900)], &[(0xA000, 0xA100)], &[(512, 768)])));
        // Scratch the title used for the call before.
        assert!(!fits(&before, &carry(&[(0x4000, 0x5000)], &[(0x9080, 0x9180)], &[(512, 768)])));
        // A structure built over the scratch before, and scratch over a structure before.
        assert!(!fits(&before, &carry(&[(0x9000, 0x9080)], &[(0xA000, 0xA100)], &[])));
        assert!(!fits(&before, &carry(&[(0x4000, 0x5000)], &[(0x1F00, 0x2100)], &[])));
        // A pool range written again in place (the position copies come before the builds, so
        // `batch_order` could not order them): its barrier stays.
        assert!(!fits(&before, &carry(&[(0x4000, 0x5000)], &[(0xA000, 0xA100)], &[(128, 384)])));
        // Pool offsets and addresses are different spaces: an offset equal to an address is no meeting.
        assert!(fits(&carry(&[], &[], &[(0x1000, 0x2000)]), &carry(&[(0x1000, 0x2000)], &[], &[])));
    }

    /// Review of 2026-12-23: what a call reads is kept beside what it writes.
    #[test]
    fn a_call_does_not_join_where_its_writes_meet_reads_before_or_its_reads_meet_writes() {
        let read = |r: &[(u64, u64)]| Carry { read: r.to_vec(), ..Carry::default() };
        let mut before = carry(&[(0x1000, 0x2000)], &[(0x9000, 0x9100)], &[]);
        before.read.push((0x5000, 0x6000));
        // Scratch over the vertices the call before read: its barrier stays.
        assert!(!fits(&before, &carry(&[(0x7000, 0x8000)], &[(0x5800, 0x5900)], &[])));
        // A structure built over them too.
        assert!(!fits(&before, &carry(&[(0x5F00, 0x6100)], &[(0xA000, 0xA100)], &[])));
        // Reading what the call before wrote (its scratch).
        assert!(!fits(&before, &read(&[(0x9080, 0x9090)])));
        // Two reads of the same vertices need nothing.
        assert!(fits(&before, &read(&[(0x5000, 0x6000)])));
        // The reads count against the most the holder keeps.
        assert_eq!(before.len(), 3);
    }

    #[test]
    fn a_triangle_geometry_reads_its_vertices_and_indices() {
        let mut g = D3D12_RAYTRACING_GEOMETRY_DESC { Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES, ..Default::default() };
        g.Anonymous.Triangles.VertexBuffer.StartAddress = 0x10000;
        g.Anonymous.Triangles.VertexBuffer.StrideInBytes = 12;
        g.Anonymous.Triangles.VertexCount = 10;
        g.Anonymous.Triangles.IndexFormat = DXGI_FORMAT_R16_UINT;
        g.Anonymous.Triangles.IndexBuffer = 0x20000;
        g.Anonymous.Triangles.IndexCount = 30;
        // (a stride under 16 counts as 16, and 16 bytes more)
        assert_eq!(reads(&g), vec![(0x10000, 0x10000 + 176), (0x20000, 0x20000 + 60)]);
        g.Anonymous.Triangles.IndexFormat = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
        assert_eq!(reads(&g).len(), 1);
    }

    #[test]
    fn a_run_carries_what_every_call_of_it_wrote() {
        let mut run = carry(&[(0, 100)], &[], &[]);
        run.extend(carry(&[(100, 200)], &[], &[]));
        assert!(!fits(&run, &carry(&[(50, 60)], &[], &[])));
        assert!(!fits(&run, &carry(&[(150, 160)], &[], &[])));
        assert!(fits(&run, &carry(&[(200, 300)], &[], &[])));
        // Past the most the holder keeps: not joined.
        let many = Carry { dest: (0..600u64).map(|i| (i * 10, i * 10 + 5)).collect(), ..Carry::default() };
        assert!(!fits(&many, &carry(&[(1 << 40, (1 << 40) + 5)], &[], &[])));
    }

    #[test]
    fn only_bottom_levels_with_nothing_to_decode_or_compact_may_join() {
        assert_eq!(own_why(false, false, true), None);
        assert_eq!(own_why(true, false, true), Some(RtWhy::Scratch));
        assert_eq!(own_why(false, true, true), Some(RtWhy::Post));
        assert_eq!(own_why(false, false, false), Some(RtWhy::Shape));
        assert_eq!(why_not(&[], true), Some(RtWhy::Scratch));
        assert_eq!(why_not(&[], false), None);
    }
}
