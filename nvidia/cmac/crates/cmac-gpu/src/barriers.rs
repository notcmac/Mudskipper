//! The title's barrier groups and the layer's own waits on host lists.
//!
//! The title records its orderings as barrier groups only (`BarrierX`,
//! `crate::list` `barrier_groups`): PC `D3D12_BARRIER_GROUP`s of buffer and
//! texture barriers, the values PC sync, access and layout constants.
//! Each call goes to the host as one `Barrier` call: its buffer
//! entries as global barriers, one per entry with its four values
//! unchanged (those that order nothing on the host, SyncBefore or
//! SyncAfter NONE, are dropped), and its texture entries as texture
//! barriers on the host textures ([`Read::texture`]). A buffer barrier's
//! resource has no host counterpart: a title buffer's bytes are served by
//! whichever host buffer holds their address (its host copy,
//! `crate::shadow`; the graphics heap's one buffer, `crate::heapfeed`; a
//! piece's buffer, `crate::pieces`), so no one host
//! resource stands for it. The layer's own waits become global barriers
//! that name what follows them ([`Wait`]).
//!
//! # Textures
//!
//! A title texture's host texture is in the layout the title's records
//! state, subresource by subresource, at every point of the order in which
//! the lists are submitted. The title makes that true by itself: it creates
//! the texture with its initial layout (the host texture is made in it,
//! `crate::resource` `hosted`, at its first use or at the first barrier
//! that names it, so that none is recorded without it), records a barrier
//! wherever a use needs another layout, and states a list's first use of a
//! texture in a list of its own that it submits ahead.
//! The layer changes no title texture's
//! layout for a use that mirrors a title command (a draw's targets, a
//! table's views, a copy, a clear, a resolve): the title recorded the
//! layout each needs. A host texture named by enhanced barriers is named by
//! no legacy `ResourceBarrier` (the specification allows the two on one
//! texture only through the common state): a legacy transition of the
//! title's is recorded as the texture barrier it stands for
//! ([`title_transition`]), its other legacy barriers of a texture name no
//! resource (`crate::list` `host_barrier`). The layer's own textures (a
//! depth texture's twins, an object at a loaded handle,
//! `crate::resource::HostTexture::rest`) keep legacy states, and an entry
//! of the title's that names one is not passed.
//!
//! An entry is translated by itself, so the layout before one entry is the
//! layout after the entry before it without the layer keeping any
//! ([`side`]):
//! - SHADER_RESOURCE becomes GENERIC_READ, and an access SHADER_RESOURCE
//!   in a read layout also has COPY_SOURCE, its sync COPY: a texture the
//!   title's shaders read is one the layer's copies read too (frame
//!   generation's copies of the upscaler's inputs, a cast view's copy),
//!   with no barrier of the layer's. A list cannot bracket such a read: it
//!   does not know the layout a texture has at its start.
//! - Layout 31, the back buffer handed to the display (state 22), becomes
//!   the common layout with any access: the layer reads the frame from it
//!   there (`crate::host` `present`).
//! - UNORDERED_ACCESS on a depth texture becomes the common layout with
//!   any access. The host gives a depth texture no unordered access: the
//!   shaders write its colour twin (`crate::resource::Twin`), and the
//!   common layout holds the reads and writes of the copies between the
//!   two, which stand at these entries: behind one that enters the layout
//!   the depth texture is copied to the twin, ahead of one that leaves it
//!   the twin to the depth texture ([`Read::twins`]). The entry's sync
//!   and access are also passed as a global barrier, which orders the
//!   twin's writes and reads: the texture barrier does not name the twin.
//! - A texture in the alias pool's heap (`crate::poolheap`) that an entry
//!   takes out of the undefined layout with the discard flag, for shaders,
//!   is given zeros at that entry ([`taken`]): the host's discard leaves in
//!   it what the last member to use that memory wrote.
//! - Everything else, the subresource range and the flags, is the title's.
//!
//! What the layer records of its own on a title texture outside these: at
//! a submission, ahead of or behind its lists (uploads, the copy back of
//! written textures, the capture, the present), bracketed from and to the
//! layout each subresource has there ([`bracket`]), which each list's
//! entries are applied to when the list is submitted
//! (`crate::host::HostList::layouts_submitted`).
//!
//! An indirect record is ordered before its fetch by the title's barriers
//! alone, passed through, wherever they stand on the one host queue, and by
//! its waits for memory values, which need no barrier: the write a queue
//! waits for ends its `ExecuteCommandLists` call
//! (`crate::host::Host::send_groups`), the waiter's list is sent after it,
//! and D3D12 finishes and flushes a call's work at its completion
//! (DirectX-Specs `D3D12EnhancedBarriers.md`). The layer orders only what it
//! writes itself, the clamp's scratch ([`Wait::ClampAfter`]), and one title
//! pass whose own barriers do not suffice, the distant windows'
//! ([`Wait::WindowMask`]).
//!
//! With diagnostics each call and each wait of the layer's own is a line of
//! the frame dump's ops file, and the diagnostics report counts them.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_TYPE_BUFFER, D3D12_BARRIER_TYPE_GLOBAL,
    D3D12_BARRIER_TYPE_TEXTURE, D3D12_BUFFER_BARRIER, D3D12_GLOBAL_BARRIER, D3D12_RESOURCE_DIMENSION, D3D12_TEXTURE_BARRIER, ID3D12DescriptorHeap,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource,
};
use windows::core::Interface;

use crate::host::HostList;
// p10-s3 (AMD speed plan): the sampled barrier class of the card's times, diagnostics build only.
use crate::amd_speed::barrier_tally::class as barrier_class;

// D3D12_BARRIER_SYNC bits.
pub(crate) const SYNC_NONE: u32 = 0;
pub(crate) const SYNC_ALL: u32 = 0x1;
const SYNC_DEPTH_STENCIL: u32 = 0x20;
const SYNC_COMPUTE_SHADING: u32 = 0x80;
/// (For the copies on the card alone, [card_copy_before].)
const SYNC_RAYTRACING: u32 = 0x100;
pub(crate) const SYNC_COPY: u32 = 0x200;
pub(crate) const SYNC_EXECUTE_INDIRECT: u32 = 0x800;
pub(crate) const SYNC_ALL_SHADING: u32 = 0x1000;
const SYNC_CLEAR_UAV: u32 = 0x8000;
// The aggregate scopes' constituents and the split flag, for the same-sync
// merge ([`merge_globals`]; from vodka (skuza-oss/vodka, GPL-3.0-or-later)
// 505b2e6, v0.6.0 wave 2, after OceanDrive 58d4718b8b; 2026-12-11).
const SYNC_DRAW: u32 = 0x2;
const SYNC_INDEX_INPUT: u32 = 0x4;
const SYNC_VERTEX_SHADING: u32 = 0x8;
const SYNC_PIXEL_SHADING: u32 = 0x10;
const SYNC_RENDER_TARGET: u32 = 0x40;
const SYNC_SPLIT: u32 = 0x8000_0000;
// D3D12_BARRIER_ACCESS bits.
pub(crate) const ACCESS_COMMON: u32 = 0;
const ACCESS_CONSTANT_BUFFER: u32 = 0x2;
pub(crate) const ACCESS_UNORDERED_ACCESS: u32 = 0x10;
const ACCESS_DEPTH_STENCIL_WRITE: u32 = 0x20;
pub(crate) const ACCESS_SHADER_RESOURCE: u32 = 0x80;
pub(crate) const ACCESS_INDIRECT_ARGUMENT: u32 = 0x200;
pub(crate) const ACCESS_COPY_DEST: u32 = 0x400;
pub(crate) const ACCESS_COPY_SOURCE: u32 = 0x800;
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;
// D3D12_BARRIER_LAYOUT values; 31 is the console's for a back buffer handed
// to the display.
pub(crate) const LAYOUT_UNDEFINED: u32 = u32::MAX;
/// Not D3D12's: what a list notes of a barrier that names no layout on either
/// side ([`stated_layout`]). From larp-more-better v0.8.1, commit 82a3657
/// (GPL-3.0-or-later), `crates/larp-gpu/src/barriers.rs`, for the guides of
/// Beer RR (`crate::rrraw`); 2026-12-22.
pub(crate) const LAYOUT_KEEP: u32 = u32::MAX - 1;

/// The layout a title barrier leaves its texture in: the one it names, or
/// [`LAYOUT_KEEP`] where it goes from UNDEFINED to UNDEFINED, which changes
/// nothing. `HostList::stated` asks this with Beer RR armed only.
pub(crate) fn stated_layout(layout: [u32; 2]) -> u32 {
    if layout == [LAYOUT_UNDEFINED, LAYOUT_UNDEFINED] { LAYOUT_KEEP } else { layout[1] }
}
pub(crate) const LAYOUT_COMMON: u32 = 0;
const LAYOUT_GENERIC_READ: u32 = 1;
const LAYOUT_RENDER_TARGET: u32 = 2;
pub(crate) const LAYOUT_UNORDERED_ACCESS: u32 = 3;
const LAYOUT_DEPTH_STENCIL_WRITE: u32 = 4;
const LAYOUT_DEPTH_STENCIL_READ: u32 = 5;
pub(crate) const LAYOUT_SHADER_RESOURCE: u32 = 6;
pub(crate) const LAYOUT_COPY_SOURCE: u32 = 7;
pub(crate) const LAYOUT_COPY_DEST: u32 = 8;
const LAYOUT_RESOLVE_SOURCE: u32 = 9;
const LAYOUT_RESOLVE_DEST: u32 = 10;
const LAYOUT_SHADING_RATE_SOURCE: u32 = 11;
const LAYOUT_DIRECT_GENERIC_READ: u32 = 19;
const LAYOUT_DIRECT_UNORDERED_ACCESS: u32 = 20;
const LAYOUT_DISPLAYED: u32 = 31;

/// The sync bits the title's sync mapping gives (`gctx_state_code_to_barrier_sync`
/// 0x144E3A780; the title's global barrier ORs pending ones): ALL,
/// INDEX_INPUT, VERTEX_SHADING, PIXEL_SHADING, DEPTH_STENCIL, RENDER_TARGET,
/// COMPUTE_SHADING, COPY, RESOLVE, EXECUTE_INDIRECT, ALL_SHADING.
const SYNC_IMAGE: u32 = 0x1 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000;
/// The access bits its access mapping gives (`gctx_state_code_to_barrier_access`
/// 0x144E3A820); NO_ACCESS only alone.
const ACCESS_IMAGE: u32 =
    0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x200 | 0x400 | 0x800 | 0x1000 | 0x2000 | 0x10000;

/// The accesses each texture layout allows, for the layouts no other
/// contains (the specification's "Layout Access Compatibility", a direct
/// queue's): COMMON (SHADER_RESOURCE, COPY_DEST, COPY_SOURCE,
/// UNORDERED_ACCESS), GENERIC_READ (SHADER_RESOURCE, COPY_SOURCE,
/// DEPTH_STENCIL_READ, RESOLVE_SOURCE, SHADING_RATE_SOURCE), RENDER_TARGET,
/// DEPTH_STENCIL_WRITE (with DEPTH_STENCIL_READ), RESOLVE_DEST. The other
/// access bits are a buffer's, which has no layout.
const LAYOUTS: [u32; 5] = [0x80 | 0x400 | 0x800 | 0x10, 0x80 | 0x800 | 0x40 | 0x2000 | 0x10000, 0x8, 0x20 | 0x40, 0x1000];

/// The most groups a title call has (its batch holds 256), and records of
/// one kind (1,024).
const MOST_GROUPS: u32 = 256;
const MOST_RECORDS: u32 = 1024;

const GROUP_TEXTURE: u32 = 1;
const GROUP_BUFFER: u32 = 2;

/// `D3D12_BARRIER_GROUP` as the title builds it.
#[repr(C)]
struct Group {
    kind: u32,
    count: u32,
    records: *const u8,
}

/// `D3D12_BUFFER_BARRIER`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BufferRecord {
    sync: [u32; 2],
    access: [u32; 2],
    resource: usize,
    offset: u64,
    size: u64,
}

/// `D3D12_TEXTURE_BARRIER`, with its `D3D12_BARRIER_SUBRESOURCE_RANGE`
/// (first mip, mips, first slice, slices, first plane, planes).
#[repr(C)]
struct TextureRecord {
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
    resource: usize,
    sub: [u32; 6],
    flags: u32,
    _pad: u32,
}
/// A texture barrier's first mip level when it names every subresource.
const ALL_SUBRESOURCES: u32 = u32::MAX;
const _: () = assert!(size_of::<Group>() == 16);
const _: () = assert!(size_of::<BufferRecord>() == 40);
const _: () = assert!(size_of::<BufferRecord>() == size_of::<D3D12_BUFFER_BARRIER>());
const _: () = assert!(size_of::<TextureRecord>() == 64);
const _: () = assert!(size_of::<Global>() == size_of::<D3D12_GLOBAL_BARRIER>());
const _: () = assert!(size_of::<Texture>() == size_of::<D3D12_TEXTURE_BARRIER>());
const _: () = assert!(size_of::<Texture>() == size_of::<TextureRecord>());

/// A texture barrier on a host texture (`D3D12_TEXTURE_BARRIER`'s layout):
/// sync, access and layout before and after, the texture (borrowed: whoever
/// records the barrier holds it), the subresource range (an index with no
/// mip count, all of them for `u32::MAX`; or first mip, mips, first slice,
/// slices, first plane, planes) and the flags (1: discard).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Texture {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) layout: [u32; 2],
    resource: *mut core::ffi::c_void,
    pub(crate) sub: [u32; 6],
    flags: u32,
}

#[cfg(test)]
impl Texture {
    pub(crate) fn resource(&self) -> *mut core::ffi::c_void {
        self.resource
    }
}

/// For tests: a texture barrier on no live texture.
#[cfg(test)]
pub(crate) fn test_texture(sync: [u32; 2], access: [u32; 2], layout: [u32; 2], sub: [u32; 6]) -> Texture {
    Texture { sync, access, layout, resource: std::ptr::dangling_mut::<u8>().cast(), sub, flags: 0 }
}

/// Every subresource of a texture, as a barrier's range.
pub(crate) const WHOLE: [u32; 6] = [ALL_SUBRESOURCES, 0, 0, 0, 0, 0];

/// The title layouts in which the title writes a texture (target,
/// unordered access, depth write, copy and resolve destination, the direct
/// queue's of these): a list whose entry takes a texture to one names it
/// as written for the order between the host queues
/// (`crate::host::HostList::stated`).
fn written_layout(layout: u32) -> bool {
    matches!(layout, 2 | 3 | 4 | 8 | 10 | 20 | 23)
}

/// One side of a title texture entry on the host: the layout, access and
/// sync of the title's `(layout, access, sync)` (the module's notes say why
/// each). `depth_unordered`: the texture is a depth texture the title also
/// asks unordered access for.
fn side(layout: u32, access: u32, sync: u32, depth_unordered: bool) -> (u32, u32, u32) {
    // (ALL names every stage: no other bit goes with it. NONE goes with no
    // access.)
    let with_copy = |sync: u32| if sync & SYNC_ALL != 0 || sync == SYNC_NONE { sync } else { sync | SYNC_COPY };
    let (layout, access, sync) = match layout {
        LAYOUT_DISPLAYED => (LAYOUT_COMMON, ACCESS_COMMON, SYNC_ALL),
        LAYOUT_UNORDERED_ACCESS if depth_unordered => {
            if access == ACCESS_NO_ACCESS {
                (LAYOUT_COMMON, access, sync)
            } else {
                (LAYOUT_COMMON, ACCESS_COMMON, with_copy(sync))
            }
        }
        LAYOUT_SHADER_RESOURCE | LAYOUT_GENERIC_READ | LAYOUT_DIRECT_GENERIC_READ => {
            let layout = if layout == LAYOUT_SHADER_RESOURCE { LAYOUT_GENERIC_READ } else { layout };
            if access != ACCESS_NO_ACCESS && access & ACCESS_SHADER_RESOURCE != 0 {
                (layout, access | ACCESS_COPY_SOURCE, with_copy(sync))
            } else {
                (layout, access, sync)
            }
        }
        _ => (layout, access, sync),
    };
    // The enhanced-barrier spec requires NONE to pair with NO_ACCESS and
    // ALL to stand alone. Widen malformed title scopes conservatively.
    // (One condition for both widenings, as clippy's if_same_then_else
    // asks; the same result, 2026-12-08.)
    let sync = if sync & SYNC_ALL != 0 || (sync == SYNC_NONE && access != ACCESS_NO_ACCESS) {
        SYNC_ALL
    } else {
        sync
    };
    (layout, access, sync)
}

/// Whether [`side`] gave a title sync `title` COPY on the host (`host`, its sync there), and if so
/// whether `title` named graphics stages alone (index input, vertex and pixel shading, depth,
/// render target, draw): those are the entries where the COPY bit is the one thing that can make
/// the barrier wait for more than the title asked (a copy on the card may run as a compute
/// program). Counted only (`tally`); the bit stays, as the module's notes say why.
fn copy_widened(title: u32, host: u32) -> Option<bool> {
    const GRAPHICS: u32 =
        SYNC_DRAW | SYNC_INDEX_INPUT | SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING | SYNC_DEPTH_STENCIL | SYNC_RENDER_TARGET;
    (host & SYNC_COPY != 0 && title & SYNC_COPY == 0 && host & SYNC_ALL == 0).then_some(title & !GRAPHICS == 0)
}

/// The after-side of a title texture entry on the host.
///
/// `SyncAfter = NONE` forbids even a copy of the subresource later in the
/// same `ExecuteCommandLists` call (Debug Layer ID 1417). Submission cuts can
/// separate lists, not commands already recorded in one list: for example,
/// [`title_groups`] records a depth-to-UAV twin copy *after* the title's
/// barrier, reading the original depth texture. Keep a defined destination
/// accessible to such work. Do not turn an UNDEFINED discard into an access.
/// Return the terminal bit separately: allowing an in-list copy must not
/// allow a later list to reuse this texture in the same execution scope.
fn after_side(layout: u32, access: u32, sync: u32, depth_unordered: bool) -> ((u32, u32, u32), bool) {
    let (layout, access, sync) = side(layout, access, sync, depth_unordered);
    let terminal = sync == SYNC_NONE;
    let native = if layout != LAYOUT_UNDEFINED && terminal {
        (layout, ACCESS_COMMON, SYNC_ALL)
    } else {
        (layout, access, sync)
    };
    (native, terminal)
}

/// Whether the next list must start a new `ExecuteCommandLists` call (Debug
/// Layer ID 1417). Each entry names a host copy and its before/after NONE
/// sides; an ordinary access has neither. Compare the whole list against
/// the *previous* lists before adding any of its own accesses. Texture uses
/// need not specify a subresource, so the cut is conservative per host copy.
/// The new scope remembers every access, including a read with no barrier.
pub(crate) fn scope_cut(
    scope: &mut std::collections::HashMap<usize, bool, impl std::hash::BuildHasher>,
    named: impl IntoIterator<Item = (usize, bool, bool), IntoIter: Clone>,
) -> bool {
    let named = named.into_iter();
    let cut = named.clone().any(|(t, before_none, _)| scope.get(&t).is_some_and(|after_none| *after_none || before_none));
    if cut {
        scope.clear();
    }
    for (t, _, after_none) in named {
        *scope.entry(t).or_insert(false) |= after_none;
    }
    cut
}

/// The layout a title texture's host texture is made in for the layout the
/// title creates it with ([`side`]'s; a texture the title creates in no
/// layout, a member of its alias pool, in the common one: the first
/// barrier that names it leaves UNDEFINED, which any layout may be left
/// as).
pub(crate) fn made_in(layout: u32, depth_unordered: bool) -> u32 {
    match side(layout, ACCESS_COMMON, SYNC_ALL, depth_unordered).0 {
        LAYOUT_UNDEFINED => LAYOUT_COMMON,
        layout => layout,
    }
}

/// A legacy resource state the title creates a texture in, as the layout
/// the enhanced barriers specification gives a texture created in it.
pub(crate) fn state_layout(state: u32) -> u32 {
    match crate::host::texture_state(state) {
        0 => LAYOUT_COMMON,
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        0x20 => LAYOUT_DEPTH_STENCIL_READ,
        0x40 | 0x80 | 0xc0 => LAYOUT_SHADER_RESOURCE,
        0x400 => LAYOUT_COPY_DEST,
        0x800 => LAYOUT_COPY_SOURCE,
        0x1000 => LAYOUT_RESOLVE_DEST,
        0x2000 => LAYOUT_RESOLVE_SOURCE,
        0x100_0000 => LAYOUT_SHADING_RATE_SOURCE,
        // Several read states together: with the depth read, the direct
        // queue's (every host queue is one), which holds it.
        state if state & 0x20 != 0 => LAYOUT_DIRECT_GENERIC_READ,
        _ => LAYOUT_GENERIC_READ,
    }
}

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #2259 (2447376c, Juliano Laranjeira): a COPY_SOURCE barrier around copy_into_block (black phone photos) (2026-12-11, round 5 upstream sync).
/// Whether a texture in host layout `layout` may be used with `access`
/// (one of COPY_SOURCE, COPY_DEST, SHADER_RESOURCE) with no change of
/// layout, by the specification's table of the accesses each layout is
/// compatible with.
pub(crate) fn holds(layout: u32, access: u32) -> bool {
    match access {
        ACCESS_SHADER_RESOURCE => matches!(layout, 0 | 1 | 6 | 18 | 19 | 21),
        ACCESS_COPY_SOURCE => matches!(layout, 0 | 1 | 7 | 18 | 19 | 22),
        ACCESS_COPY_DEST => matches!(layout, 0 | 8 | 18 | 23),
        // 2026-12-22, for Beer RR (`crate::rrraw`; larp-more-better v0.8.1): the
        // plain, the direct queue's and the compute queue's layout. Nothing else asks.
        ACCESS_UNORDERED_ACCESS => matches!(layout, LAYOUT_UNORDERED_ACCESS | 20 | 26),
        _ => false,
    }
}

/// Whether `D3D12_BARRIER_SUBRESOURCE_RANGE` `sub` covers flattened
/// `subresource` on a texture of `shape = [mips, slices, planes]`.
pub(crate) fn subresource_in_range(shape: [u32; 3], sub: [u32; 6], subresource: u32) -> bool {
    let [mips, slices, planes] = shape;
    let Some(total) = mips.checked_mul(slices).and_then(|n| n.checked_mul(planes)) else {
        return false;
    };
    if subresource >= total {
        return false;
    }
    if sub[1] == 0 {
        return sub[0] == u32::MAX || sub[0] == subresource;
    }
    let mip = subresource % mips;
    let slice = (subresource / mips) % slices;
    let plane = subresource / (mips * slices);
    mip >= sub[0]
        && mip < sub[0].saturating_add(sub[1])
        && slice >= sub[2]
        && slice < sub[2].saturating_add(sub[3])
        && plane >= sub[4]
        && plane < sub[4].saturating_add(sub[5])
}

/// Resolves the current host layout of flattened `subresource` starting from
/// `initial` and applying barrier `(sub, layout)` entries in recording order.
pub(crate) fn resolve_subresource_layout(
    shape: [u32; 3],
    initial: u32,
    entries: impl IntoIterator<Item = ([u32; 6], u32)>,
    subresource: u32,
) -> Option<u32> {
    let [mips, slices, planes] = shape;
    let total = mips.checked_mul(slices)?.checked_mul(planes)?;
    if subresource >= total {
        return None;
    }
    let mut layout = initial;
    for (sub, stated) in entries {
        if stated != LAYOUT_KEEP && subresource_in_range(shape, sub, subresource) {
            layout = stated;
        }
    }
    Some(layout)
}

/// The texture barriers that take host texture `texture` of a title
/// texture, at a submission (ahead of or behind its lists: the layouts it
/// has are those of the lists submitted, `HostTexture::layouts`), to a
/// layout in which a list of the layer's may use it with `access`
/// ([`ACCESS_COPY_SOURCE`], [`ACCESS_COPY_DEST`] or, for a shader of the
/// layer's that reads it, [`ACCESS_SHADER_RESOURCE`]), and those that take
/// it back: none for a subresource whose layout holds the access. One in
/// no layout (the title's last barrier left it UNDEFINED) is taken from
/// and back to UNDEFINED with no access, as the specification asks.
pub(crate) fn bracket(texture: &crate::resource::HostTexture, access: u32) -> (Vec<Texture>, Vec<Texture>) {
    if crate::rtstate::on() {
        use windows::core::Interface;
        crate::rtstate::layer_use(texture.texture.as_raw() as usize, access);
    }
    let mut there = Vec::new();
    let mut back = Vec::new();
    for (sub, layout) in texture.layouts() {
        if holds(layout, access) {
            continue;
        }
        let [to, from] = around(&texture.texture, sub, layout, access);
        there.push(to);
        back.push(from);
    }
    #[cfg(feature = "diagnostics")]
    stats::add(stats::BRACKETS, there.len() as u64);
    (there, back)
}

/// The two barriers that take the subresources `sub` of `texture` from
/// `layout` to the layout of `access` ([`ACCESS_COPY_SOURCE`],
/// [`ACCESS_COPY_DEST`] or [`ACCESS_SHADER_RESOURCE`]) and back.
pub(crate) fn around(texture: &ID3D12Resource, sub: [u32; 6], layout: u32, access: u32) -> [Texture; 2] {
    use windows::core::Interface;
    let (to, used) = match access {
        ACCESS_COPY_DEST => (LAYOUT_COPY_DEST, SYNC_COPY),
        ACCESS_SHADER_RESOURCE => (LAYOUT_SHADER_RESOURCE, SYNC_ALL_SHADING),
        _ => (LAYOUT_COPY_SOURCE, SYNC_COPY),
    };
    let resource = texture.as_raw();
    if crate::rtstate::on() {
        crate::rtstate::layer_use(resource as usize, access);
    }
    // (UNDEFINED holds no access, and is left and entered with no sync. A
    // layout does not say which stages its last barrier ended in, so the way
    // out of it waits for all of them, `CMAC_SCOPED_BARRIERS` or not.)
    let (sync, held) = scoped::resting(layout);
    let before = if layout == LAYOUT_UNDEFINED { SYNC_NONE } else { SYNC_ALL };
    [
        Texture { sync: [before, used], access: [held, access], layout: [layout, to], resource, sub, flags: 0 },
        Texture { sync: [used, sync], access: [access, held], layout: [to, layout], resource, sub, flags: 0 },
    ]
}

/// Diagnostics (the pass recorder's and the capture's copies inside a
/// title list): the two barriers around a copy out of the first
/// subresource of title texture `texture` where a command of the title's
/// in the list just used it with legacy state `last`
/// (`crate::host::HostList::last_use`), by the layout that use needs: a
/// target's, an unordered access view's, a written depth plane's. None
/// where the layout holds the copy's read: any use that reads the texture
/// through a shader's view ([`side`]), and unordered access to a depth
/// texture, which is its twin's. (Not told apart: a depth view that
/// writes the stencil plane alone, which has the depth plane in a read
/// layout; a depth view that writes no plane and is not sampled, whose
/// layout, DEPTH_STENCIL_READ, does not hold the copy's read.)
#[cfg(feature = "diagnostics")]
pub(crate) fn read_first(texture: &ID3D12Resource, last: u32, depth: bool) -> Option<[Texture; 2]> {
    let layout = match last {
        0x4 => LAYOUT_RENDER_TARGET,
        0x8 if !depth => LAYOUT_UNORDERED_ACCESS,
        0x10 => LAYOUT_DEPTH_STENCIL_WRITE,
        _ => return None,
    };
    Some(around(texture, [0, 0, 0, 0, 0, 0], layout, ACCESS_COPY_SOURCE))
}

/// Transitions all subresources of a `LAYOUT_SHADER_RESOURCE` texture into
/// `LAYOUT_UNORDERED_ACCESS` for compute writes and back to `LAYOUT_SHADER_RESOURCE`
/// (vodka 0.8.1 `barriers.rs`, skuza-oss/vodka, GPL-3.0-or-later; Ray
/// Reconstruction's guide conversion, `crate::rr`, 2026-12-19).
pub(crate) fn srv_to_uav_around(texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) -> [Texture; 2] {
    use windows::core::Interface;
    let resource = texture.as_raw();
    let sub = [u32::MAX, 0, 0, 0, 0, 0];
    [
        Texture {
            sync: [SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS],
            layout: [LAYOUT_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS],
            resource,
            sub,
            flags: 0,
        },
        Texture {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
            layout: [LAYOUT_UNORDERED_ACCESS, LAYOUT_SHADER_RESOURCE],
            resource,
            sub,
            flags: 0,
        },
    ]
}

/// One `Barrier` call of the texture barriers `barriers` into `list`, a
/// list of the layer's own (nothing for none).
pub(crate) fn record_textures(list: &ID3D12GraphicsCommandList, barriers: &[Texture]) {
    if barriers.is_empty() {
        return;
    }
    match list.cast::<ID3D12GraphicsCommandList7>() {
        Ok(list7) => record(&list7, &[], barriers),
        Err(e) => crate::host::fail(format_args!("a host list is no ID3D12GraphicsCommandList7 ({e})")),
    }
}

/// As [`record_textures`] with the newer interface already in hand (a
/// `HostList`'s `list.list7()`). From larp-more-better v0.8.1 (82a3657,
/// GPL-3.0-or-later), for Beer RR (`crate::rrraw`); 2026-12-22.
pub(crate) fn record_textures7(list7: &ID3D12GraphicsCommandList7, barriers: &[Texture]) {
    if !barriers.is_empty() {
        record(list7, &[], barriers);
    }
}

/// The barriers that take the whole of a depth texture from the common
/// layout to DEPTH_STENCIL_WRITE and back: around the pass that draws a
/// depth plane's twin into the plane (`crate::host::HostList::twin_out`),
/// where an entry takes the whole texture out of UNORDERED_ACCESS.
pub(crate) fn depth_written(texture: &crate::resource::HostTexture) -> [Texture; 2] {
    use windows::core::Interface;
    let resource = texture.texture.as_raw();
    let (common, write) = (LAYOUT_COMMON, LAYOUT_DEPTH_STENCIL_WRITE);
    crate::amd_speed::barrier_tally::depth_written_pair();
    [
        Texture {
            sync: [SYNC_ALL, SYNC_DEPTH_STENCIL],
            access: [ACCESS_COMMON, ACCESS_DEPTH_STENCIL_WRITE],
            layout: [common, write],
            resource,
            sub: WHOLE,
            flags: 0,
        },
        Texture {
            sync: [SYNC_DEPTH_STENCIL, SYNC_ALL],
            access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON],
            layout: [write, common],
            resource,
            sub: WHOLE,
            flags: 0,
        },
    ]
}

/// p04-s3 (`CMAC_AMD_TWIN_OUT_SKIP`, AMD only): the barriers that take the whole of a depth
/// texture from host side `before` (layout, access, sync: where the title's barriers left it) to
/// the common layout for a copy into it and back, around a copy out of its twin recorded late
/// (`crate::host::HostList::twin_out_late`). As [`depth_written`], with a copy in place of the
/// pass; a side that waits for nothing (sync NONE) waits for all here.
pub(crate) fn depth_copy_pair(texture: &crate::resource::HostTexture, before: (u32, u32, u32)) -> [Texture; 2] {
    use windows::core::Interface;
    copy_pair_of(texture.texture.as_raw(), before)
}

fn copy_pair_of(resource: *mut core::ffi::c_void, (layout, access, sync): (u32, u32, u32)) -> [Texture; 2] {
    let sync = if sync == SYNC_NONE { SYNC_ALL } else { sync };
    [
        Texture {
            sync: [sync, SYNC_COPY],
            access: [access, ACCESS_COPY_DEST],
            layout: [layout, LAYOUT_COMMON],
            resource,
            sub: WHOLE,
            flags: 0,
        },
        Texture {
            sync: [SYNC_COPY, sync],
            access: [ACCESS_COPY_DEST, access],
            layout: [LAYOUT_COMMON, layout],
            resource,
            sub: WHOLE,
            flags: 0,
        },
    ]
}

/// A global barrier: sync before and after, access before and after
/// (`D3D12_GLOBAL_BARRIER`'s layout).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Global {
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
}

/// What a group of an unknown type or an entry with a value outside the
/// title's mappings becomes: everything before, everything after.
pub(crate) const FULL: Global = Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_COMMON, ACCESS_COMMON] };

/// Whether an entry is one half of a split barrier (`SYNC_SPLIT` in either
/// sync slot). Split halves keep identical access pairs and stay paired
/// (Microsoft's D3D12 Enhanced Barriers, "Split Barriers"), so they are
/// never merged, never cover another entry and are never dropped. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) 505b2e6, v0.6.0 wave 2 (2026-12-11).
fn has_split(g: Global) -> bool {
    g.sync.iter().any(|&s| s & SYNC_SPLIT != 0)
}

/// The aggregate sync scopes with the scopes they supersede added
/// (Microsoft's D3D12 Enhanced Barriers, "Aggregate Synchronization
/// Scopes"): `DRAW` supersedes `INDEX_INPUT`, `VERTEX_SHADING`,
/// `PIXEL_SHADING`, `DEPTH_STENCIL` and `RENDER_TARGET`; `ALL_SHADING`
/// supersedes `VERTEX_SHADING`, `PIXEL_SHADING` and `COMPUTE_SHADING`. Every
/// other bit is kept as it is, so an aggregate's constituents never claim the
/// aggregate bit: coverage stays conservative. From vodka 505b2e6, adapted
/// from OceanDrive 58d4718b8b (2026-12-11).
fn expand_sync(s: u32) -> u32 {
    let mut bits = s;
    if s & SYNC_DRAW != 0 {
        bits |= SYNC_INDEX_INPUT | SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING | SYNC_DEPTH_STENCIL | SYNC_RENDER_TARGET;
    }
    if s & SYNC_ALL_SHADING != 0 {
        bits |= SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING | SYNC_COMPUTE_SHADING;
    }
    bits
}

/// Whether sync scope `a` covers every stage of `b`, aggregates expanded on
/// both sides ([`expand_sync`]); `ALL` covers everything (vodka 505b2e6,
/// 2026-12-11).
fn sync_covers(a: u32, b: u32) -> bool {
    a & SYNC_ALL != 0 || expand_sync(a) & expand_sync(b) == expand_sync(b)
}

/// Whether access mask `a` covers `b` on one side of a barrier. `COMMON`
/// covers any access but `NO_ACCESS` (which only itself covers); a specific
/// access never covers `COMMON` (as [`Global::subsumes`] has it: COMMON
/// before a barrier stands for every write). Otherwise bit by bit. From vodka
/// 505b2e6 (2026-12-11), with this tree's rule that a specific access never
/// covers COMMON kept: vodka's bitwise test lets one do, which would drop a
/// barrier that flushes every write for one that flushes some.
fn access_covers(a: u32, b: u32) -> bool {
    a == b
        || (a == ACCESS_COMMON && b != ACCESS_NO_ACCESS)
        || (a != ACCESS_NO_ACCESS && b != ACCESS_NO_ACCESS && b != ACCESS_COMMON && b & !a == 0)
}

/// The union of two access masks for a merged barrier, or `None` where
/// either is `NO_ACCESS` (which flushes and invalidates nothing: a union
/// with it would add work the entry never asked for); `COMMON` absorbs any
/// specific access (vodka 505b2e6, 2026-12-11).
fn merge_access(a: u32, b: u32) -> Option<u32> {
    if a == ACCESS_NO_ACCESS || b == ACCESS_NO_ACCESS {
        return None;
    }
    Some(if a == ACCESS_COMMON || b == ACCESS_COMMON { ACCESS_COMMON } else { a | b })
}

/// The `CMAC_BARRIER_MERGE` switch for a raw value: only `0` (trimmed) or
/// `off` turns the merge off; unset or anything else leaves it on (vodka
/// 505b2e6's default; `off` added to read as this tree's switches do;
/// 2026-12-11).
fn barrier_merge_setting(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some(v) if v == "0" || v.eq_ignore_ascii_case("off"))
}

/// Whether [`merge_globals`] runs for a `Barrier` call's global barriers
/// (`CMAC_BARRIER_MERGE`, default on; `0` keeps this tree's subsumption
/// alone, as before). Read once. From vodka 505b2e6 (2026-12-11).
pub(crate) fn barrier_merge_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = barrier_merge_setting(std::env::var("CMAC_BARRIER_MERGE").ok().as_deref());
        tracing::info!(on, "perf: same-sync merge of a call's global barriers (CMAC_BARRIER_MERGE)");
        on
    })
}

/// With [`FULL`] among `kept` (true): it alone and the split halves, whose
/// pairing with their other half it cannot stand for. The way of
/// `CMAC_BARRIER_MERGE=0`, which let the halves go too ([`merge_globals`]
/// always kept them). From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0,
/// 09726bb (#4719 by @manustik), 2026-12-22.
fn full_beside_splits(kept: &mut Vec<Global>) -> bool {
    unmarked(kept, full_beside_splits_marked)
}

/// `f` over `kept` with every entry unmarked (no twin global narrowed: `crate::barriers::held`'s
/// joins, and tests), on this thread's scratch marks, so the call allocates nothing.
fn unmarked<R>(kept: &mut Vec<Global>, f: fn(&mut Vec<Global>, &mut Vec<bool>) -> R) -> R {
    thread_local! {
        static MARKS: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    MARKS.with_borrow_mut(|marks| {
        marks.clear();
        marks.resize(kept.len(), false);
        f(kept, marks)
    })
}

/// [`full_beside_splits`] with each entry's twin mark (`twin`, as long as `kept`) kept beside it;
/// [`FULL`]'s is false.
fn full_beside_splits_marked(kept: &mut Vec<Global>, twin: &mut Vec<bool>) -> bool {
    debug_assert_eq!(kept.len(), twin.len());
    if !kept.contains(&FULL) {
        return false;
    }
    let mut w = 0;
    for r in 0..kept.len() {
        if has_split(kept[r]) {
            kept[w] = kept[r];
            twin[w] = twin[r];
            w += 1;
        }
    }
    kept.truncate(w);
    twin.truncate(w);
    kept.insert(0, FULL);
    twin.insert(0, false);
    true
}

/// A `Barrier` call's global barriers, fewest that order the same: `FULL`
/// takes the place of every entry but split halves; entries with the same
/// sync masks merge, their access unions taken where neither is `NO_ACCESS`
/// and D3D12 takes the pair in a global barrier ([`Global::global_takes`]);
/// then an entry covered on both syncs and both accesses by another of the
/// call ([`sync_covers`], [`access_covers`]) goes (of exact duplicates the
/// first stays). Split halves take part in neither step. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) 505b2e6, v0.6.0 wave 2, adapted from
/// OceanDrive 58d4718b8b (2026-12-11).
fn merge_globals(kept: &mut Vec<Global>) {
    unmarked(kept, merge_globals_marked)
}

/// [`merge_globals`] with each entry's twin mark (`twin`, as long as `kept`: a global narrowed to a
/// depth texture's colour twin's accesses, `crate::amd_speed::barrier_tally::twin_narrow`) kept
/// beside it. Two entries merge only when their marks agree, so a narrowed twin global never takes
/// an access union with a global of another origin (np-narrow candidate C, 2026-12-27); with no
/// entry marked (the switch off, any card but AMD's) it is the merge of before.
fn merge_globals_marked(kept: &mut Vec<Global>, twin: &mut Vec<bool>) {
    debug_assert_eq!(kept.len(), twin.len());
    if kept.len() <= 1 {
        return;
    }
    if full_beside_splits_marked(kept, twin) {
        return;
    }
    // 1. Same sync masks: one entry with both accesses.
    let mut merged: Vec<(Global, bool)> = Vec::with_capacity(kept.len());
    for (&g, &t) in kept.iter().zip(twin.iter()) {
        if has_split(g) {
            merged.push((g, t));
            continue;
        }
        let mut combined = false;
        for (prev, prev_twin) in &mut merged {
            if has_split(*prev) || prev.sync != g.sync || *prev_twin != t {
                continue;
            }
            if let (Some(before), Some(after)) =
                (merge_access(prev.access[0], g.access[0]), merge_access(prev.access[1], g.access[1]))
            {
                let candidate = Global { sync: prev.sync, access: [before, after] };
                if candidate.global_takes() {
                    *prev = candidate;
                    combined = true;
                    break;
                }
            }
        }
        if !combined {
            merged.push((g, t));
        }
    }
    // 2. Entries another covers on both sides go. Only entries still kept
    // cover (ours, 2026-12-11: vodka tests every pair at once, and two entries
    // that cover each other, as two with `ALL` before and the same accesses
    // do, would then both go).
    let covers = |a: Global, b: Global| {
        !has_split(a)
            && !has_split(b)
            && sync_covers(a.sync[0], b.sync[0])
            && sync_covers(a.sync[1], b.sync[1])
            && access_covers(a.access[0], b.access[0])
            && access_covers(a.access[1], b.access[1])
    };
    kept.clear();
    twin.clear();
    for (g, t) in merged {
        if kept.iter().any(|&k| covers(k, g)) {
            continue;
        }
        let mut w = 0;
        for r in 0..kept.len() {
            if !covers(g, kept[r]) {
                kept[w] = kept[r];
                twin[w] = twin[r];
                w += 1;
            }
        }
        kept.truncate(w);
        twin.truncate(w);
        kept.push(g);
        twin.push(t);
    }
}

/// The shader stages a SyncAfter may name for [`uav_after`]: vertex, pixel, compute, all shading
/// and non-pixel shading (0x2000).
const UAV_AFTER_SYNCS: u32 =
    SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING | SYNC_COMPUTE_SHADING | SYNC_ALL_SHADING | 0x2000;

/// Cut plan X9a (PO-K11), `CMAC_AMD_GLOBAL_UAV_AFTER` (`crate::barriercut`): a global barrier from
/// UNORDERED_ACCESS exactly to SHADER_RESOURCE alone, whose SyncAfter names shader stages alone,
/// with UNORDERED_ACCESS added after; `None` for any other.
///
/// Exact: an access added after only widens what the barrier makes visible (the writes it waits
/// for are those of its scope before, unchanged), and a barrier writes no byte. The pair stays one
/// a global barrier takes (both are accesses of the unordered-access layout, [`LAYOUTS`] 0). Split
/// halves are not touched: their two halves must keep the same accesses.
pub(crate) fn uav_after(g: Global) -> Option<Global> {
    let shading_only = g.sync[1] != 0 && g.sync[1] & !UAV_AFTER_SYNCS == 0;
    (!has_split(g) && g.access[0] == ACCESS_UNORDERED_ACCESS && g.access[1] == ACCESS_SHADER_RESOURCE && shading_only)
        .then_some(Global { sync: g.sync, access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE] })
}

/// [`uav_after`] over a call's global barriers, in place: how many it widened.
fn widen_uav_after(kept: &mut [Global]) -> u32 {
    let mut n = 0;
    for g in kept {
        if let Some(wide) = uav_after(*g) {
            *g = wide;
            n += 1;
        }
    }
    n
}

impl Global {
    /// Whether what follows it reads indirect arguments behind it: SyncAfter
    /// covers execute-indirect and AccessAfter names indirect arguments or
    /// any access (the test vkd3d-proton makes,
    /// `d3d12_barrier_invalidates_indirect_arguments`).
    pub(crate) fn orders_indirect(&self) -> bool {
        self.sync[1] & (SYNC_ALL | SYNC_EXECUTE_INDIRECT) != 0
            && (self.access[1] == ACCESS_COMMON || self.access[1] & ACCESS_INDIRECT_ARGUMENT != 0)
    }

    /// Whether D3D12 takes its access pair in a global barrier. A global
    /// barrier changes no texture's layout, so it "may not be used in
    /// transitions that otherwise would require a layout change"
    /// (Microsoft's D3D12EnhancedBarriers.md, "Global Barriers"; the debug
    /// layer's id 1331, and the list does not close): the accesses a
    /// texture can be given, before and after together, must be ones a
    /// single layout allows ([`LAYOUTS`]; that this is the runtime's test
    /// is read from its two refusals, DEPTH_STENCIL_WRITE to
    /// SHADER_RESOURCE and the rule for COMMON, not from the
    /// specification). Any access before (COMMON) goes with any after
    /// alone, and NO_ACCESS is no global barrier's.
    fn global_takes(&self) -> bool {
        let [before, after] = self.access;
        if before == ACCESS_NO_ACCESS || after == ACCESS_NO_ACCESS {
            return false;
        }
        if before == ACCESS_COMMON {
            return after == ACCESS_COMMON;
        }
        let all_textures = LAYOUTS.iter().fold(0, |all, l| all | l);
        if after == ACCESS_COMMON {
            return (before & all_textures) & !LAYOUTS[0] == 0;
        }
        let textures = (before | after) & all_textures;
        LAYOUTS.iter().any(|layout| textures & !layout == 0)
    }

    /// Whether its values are in the image of the title's mappings.
    fn known(&self) -> bool {
        let access = |a: u32| a == ACCESS_NO_ACCESS || a & !ACCESS_IMAGE == 0;
        self.sync.iter().all(|&s| s & !SYNC_IMAGE == 0) && self.access.iter().all(|&a| access(a))
    }

    /// Whether `self` enforces every synchronization and cache-visibility edge
    /// that `other` enforces when both appear in the same `Barrier` call (after
    /// [`Read::host_access`] has normalized access pairs).
    fn subsumes(self, other: Global) -> bool {
        let sync_covers = |a: u32, b: u32| (a & SYNC_ALL != 0) || (b & !a) == 0;
        let access_covers = |a: u32, b: u32| a == ACCESS_COMMON || (b != ACCESS_COMMON && (b & !a) == 0);
        sync_covers(self.sync[0], other.sync[0])
            && sync_covers(self.sync[1], other.sync[1])
            && access_covers(self.access[0], other.access[0])
            && access_covers(self.access[1], other.access[1])
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn text(&self) -> String {
        format!(
            "sync {}>{} access {}>{}",
            sync_name(self.sync[0]),
            sync_name(self.sync[1]),
            access_name(self.access[0]),
            access_name(self.access[1])
        )
    }
}

#[cfg(feature = "diagnostics")]
const SYNC_NAMES: [(u32, &str); 19] = [
    (0x1, "ALL"),
    (0x2, "DRAW"),
    (0x4, "INDEX_INPUT"),
    (0x8, "VERTEX_SHADING"),
    (0x10, "PIXEL_SHADING"),
    (0x20, "DEPTH_STENCIL"),
    (0x40, "RENDER_TARGET"),
    (0x80, "COMPUTE_SHADING"),
    (0x100, "RAYTRACING"),
    (0x200, "COPY"),
    (0x400, "RESOLVE"),
    (0x800, "EXECUTE_INDIRECT"),
    (0x1000, "ALL_SHADING"),
    (0x2000, "NON_PIXEL_SHADING"),
    (0x4000, "EMIT_RTAS_POSTBUILD_INFO"),
    (0x8000, "CLEAR_UAV"),
    (0x80_0000, "BUILD_RTAS"),
    (0x100_0000, "COPY_RTAS"),
    (0x8000_0000, "SPLIT"),
];

#[cfg(feature = "diagnostics")]
const ACCESS_NAMES: [(u32, &str); 18] = [
    (0x1, "VERTEX_BUFFER"),
    (0x2, "CONSTANT_BUFFER"),
    (0x4, "INDEX_BUFFER"),
    (0x8, "RENDER_TARGET"),
    (0x10, "UNORDERED_ACCESS"),
    (0x20, "DEPTH_STENCIL_WRITE"),
    (0x40, "DEPTH_STENCIL_READ"),
    (0x80, "SHADER_RESOURCE"),
    (0x100, "STREAM_OUTPUT"),
    (0x200, "INDIRECT_ARGUMENT"),
    (0x400, "COPY_DEST"),
    (0x800, "COPY_SOURCE"),
    (0x1000, "RESOLVE_DEST"),
    (0x2000, "RESOLVE_SOURCE"),
    (0x4000, "RTAS_READ"),
    (0x8000, "RTAS_WRITE"),
    (0x1_0000, "SHADING_RATE_SOURCE"),
    (0x8000_0000, "NO_ACCESS"),
];

/// The names of the bits of `value`, joined by `|`; bits without a name in
/// hex; `zero` for none.
#[cfg(feature = "diagnostics")]
fn bit_names(value: u32, names: &[(u32, &str)], zero: &str) -> String {
    if value == 0 {
        return zero.to_owned();
    }
    let mut text = String::new();
    let mut left = value;
    for &(bit, name) in names {
        if value & bit != 0 {
            if !text.is_empty() {
                text.push('|');
            }
            text.push_str(name);
            left &= !bit;
        }
    }
    if left != 0 {
        if !text.is_empty() {
            text.push('|');
        }
        text.push_str(&format!("{left:#x}"));
    }
    text
}

#[cfg(feature = "diagnostics")]
fn sync_name(sync: u32) -> String {
    bit_names(sync, &SYNC_NAMES, "NONE")
}

#[cfg(feature = "diagnostics")]
fn access_name(access: u32) -> String {
    bit_names(access, &ACCESS_NAMES, "COMMON")
}

#[cfg(feature = "diagnostics")]
fn layout_name(layout: u32) -> String {
    if layout == u32::MAX { "UNDEFINED".to_owned() } else { layout.to_string() }
}

/// What a title call states, read.
#[derive(Default)]
pub(crate) struct Read {
    /// Entries kept, as global barriers, in the title's order.
    pub(crate) kept: Vec<Global>,
    /// Entries dropped: SyncBefore NONE; SyncAfter NONE (SyncBefore not).
    pub(crate) dropped: [u32; 2],
    /// Whether a kept entry orders execute-indirect after it
    /// ([`Global::orders_indirect`]).
    pub(crate) orders_indirect: bool,
    /// Kept entries given the clamp's read ([`Read::widen`]).
    widened: u32,
    /// Kept entries given any access ([`Read::host_access`]).
    any_access: u32,
    /// The call's texture entries as barriers on the host textures, in the
    /// title's order ([`Read::texture`]), and the host textures they
    /// borrow.
    textures: Vec<Texture>,
    copies: Vec<std::sync::Arc<crate::resource::HostTexture>>,
    /// Per texture barrier: its copy, whether the title may write it in
    /// the new layout (or the layer gives it zeros there), and whether a
    /// later list must start a new scope before naming it again
    /// ([`crate::host::HostList::stated`]).
    says: Vec<(usize, bool, bool)>,
    /// The entries that take a depth texture with a colour twin into
    /// UNORDERED_ACCESS (true) or out of it: the texture's place in
    /// `copies`, its twin and the entry's subresource range. The twin is
    /// given what the depth texture holds behind the first kind, the depth
    /// texture what the twin holds ahead of the second (not where the
    /// other layout is UNDEFINED: nothing is held).
    twins: Vec<(bool, usize, std::sync::Arc<crate::resource::Twin>, [u32; 6])>,
    /// L-K6 (a), `CMAC_AMD_TWIN_CLEAN` (AMD): host depth textures with a stencil twin that an
    /// entry (not one into unordered access the twin is given the texture at) leaves where they
    /// can be written, or discards; and host textures of the alias pool an entry takes out of
    /// the undefined layout. Applied to the list's marks behind the copies out
    /// (`crate::twinfast`).
    twin_layouts: Vec<usize>,
    pool_taken: Vec<usize>,
    /// p04-s3, `CMAC_AMD_TWIN_OUT_SKIP` (AMD): while a slot is active
    /// (`crate::amd_speed::twin_frame::out_skip::live`), the entries of textures with a twin:
    /// their place in `textures` and their title layouts ([`Read::out_skip_entries`]). Empty
    /// otherwise.
    out_skip: Vec<(usize, [u32; 2])>,
    /// Texture entries whose texture has no host texture (the host refused
    /// it): not passed.
    refused: u32,
    /// Texture entries given COPY on the host on a side ([`copy_widened`]), and of them those
    /// whose sync named graphics stages alone (`tally`, lane idle-barriers, 2026-12-23).
    copy_widened: [u32; 2],
    /// sc-barriers-15 (AMD speed plan, `crate::amd_speed::barrier_tally`): whether this call is
    /// counted (`CMAC_AMD_W0_COUNTERS` on an AMD card).
    count: bool,
    /// A twin mark for each of `kept` (as long as it; np-narrow, 2026-12-27, in place of a list of
    /// places, which a merge or a drop could leave pointing at another entry). Up to
    /// [`Read::host_access`]: taken from a texture entry with a twin (set only while counted or
    /// narrowed); from it on: narrowed to the twin's accesses, which [`merge_globals_marked`] never
    /// merges with an entry of another mark. All false with both switches off.
    kept_twin: Vec<bool>,
    /// sc-gpu-18, `CMAC_AMD_TWIN_GLOBAL_NARROW` (AMD only, off by default): the globals marked in
    /// `kept_twin` that [`Read::host_access`] would give any access are narrowed to the twin's
    /// own accesses instead (`crate::amd_speed::barrier_tally::twin_narrow`).
    narrow: bool,
    /// sc-gpu-08 step 1, `CMAC_AMD_TERMINAL_KEEP` (AMD only, off by default): whether the switch is
    /// on for this call, and the terminal entries that may keep the title's after side (places in
    /// `textures`, the after access `side` gave), given it back in [`title_groups`]
    /// (`crate::amd_speed::barrier_tally::terminal_keep`).
    keep_terminal: bool,
    terminal_keeps: Vec<(usize, u32)>,
    // From LarpCity (larpcity/larp, GPL-3.0) #6271 3f516a155: the entries given zeros (CMAC_DISCARD_ZEROS)
    // (2026-12-12, round 8).
    /// The places in `textures` of the entries whose texture is
    /// [`Taken::Cleared`]: each is recorded first as a barrier to
    /// RENDER_TARGET, its subresources cleared to zero, then taken on to the
    /// layout the title named ([`title_groups`]).
    zeroed: Vec<usize>,
    /// As `zeroed`, of those that are [`Taken::Copied`]: recorded as the
    /// title states them, the zeros copied in behind ([`copied_batch`]).
    copied: Vec<usize>,
    /// The call is on a direct list, the only kind a target can be cleared
    /// on.
    direct: bool,
    /// Diagnostics: what the call's texture entries that name a whole
    /// texture state of its layout, one entry a texture in the title's
    /// order: the resource and the layout its last entry goes to; and the
    /// textures of the entries that name a range ([`stated`]).
    #[cfg(feature = "diagnostics")]
    told: Vec<(usize, u32)>,
    #[cfg(feature = "diagnostics")]
    ranged_named: Vec<usize>,
}

/// The groups of a title call `(count, groups)`, read into `read` (emptied
/// first). A group of an unknown type or with a record count outside
/// 1..=1024, a call of more than 256 groups, and an entry with a value
/// outside the title's mappings, become [`FULL`] (counted).
pub(crate) fn read(count: u32, groups: *const u8, read: &mut Read) {
    read.kept.clear();
    read.dropped = [0; 2];
    read.orders_indirect = false;
    read.widened = 0;
    read.any_access = 0;
    read.textures.clear();
    read.copies.clear();
    read.says.clear();
    read.twins.clear();
    read.twin_layouts.clear();
    read.pool_taken.clear();
    read.out_skip.clear();
    read.refused = 0;
    read.copy_widened = [0; 2];
    read.count = crate::amd_speed::barrier_tally::on();
    read.narrow = crate::amd_speed::barrier_tally::twin_narrow::on();
    read.keep_terminal = crate::amd_speed::barrier_tally::terminal_keep::on();
    read.terminal_keeps.clear();
    read.kept_twin.clear();
    read.zeroed.clear();
    read.copied.clear();
    #[cfg(feature = "diagnostics")]
    {
        read.told.clear();
        read.ranged_named.clear();
    }
    if groups.is_null() || count > MOST_GROUPS {
        #[cfg(feature = "diagnostics")]
        stats::add(stats::UNKNOWN_GROUPS, 1);
        crate::amd_speed::barrier_tally::full(read.count);
        read.keep(FULL);
    } else {
        // SAFETY: the title passes `count` groups.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        #[cfg(feature = "diagnostics")]
        let mut pairs = stats::PAIRS.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        let pairs = pairs.get_or_insert_with(Default::default);
        #[cfg(feature = "diagnostics")]
        let mut objects = stats::OBJECTS.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        let objects = objects.get_or_insert_with(Default::default);
        for group in groups {
            if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS {
                #[cfg(feature = "diagnostics")]
                stats::add(stats::UNKNOWN_GROUPS, 1);
                crate::amd_speed::barrier_tally::full(read.count);
                read.keep(FULL);
                continue;
            }
            match group.kind {
                GROUP_BUFFER => {
                    // SAFETY: the group holds `count` buffer barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<BufferRecord>(), group.count as usize)
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::BUFFER_ENTRIES, u64::from(group.count));
                    for r in records {
                        let g = Global { sync: r.sync, access: r.access };
                        #[cfg(feature = "diagnostics")]
                        {
                            *pairs.entry(g).or_insert(0) += 1;
                            *objects.entry(r.resource).or_insert(0) += 1;
                        }
                        read.take(g);
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: the group holds `count` texture barriers.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<TextureRecord>(), group.count as usize)
                    };
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::TEXTURE_ENTRIES, u64::from(group.count));
                    for r in records {
                        #[cfg(feature = "diagnostics")]
                        {
                            *pairs.entry(Global { sync: r.sync, access: r.access }).or_insert(0) += 1;
                            if r.sub[1] != 0 || r.sub[0] != ALL_SUBRESOURCES {
                                read.ranged_named.push(r.resource);
                            } else if let Some(t) = read.told.iter_mut().find(|t| t.0 == r.resource) {
                                t.1 = r.layout[1];
                            } else {
                                read.told.push((r.resource, r.layout[1]));
                            }
                        }
                        read.texture(r);
                    }
                }
                _ => {
                    #[cfg(feature = "diagnostics")]
                    stats::add(stats::UNKNOWN_GROUPS, 1);
                    crate::amd_speed::barrier_tally::full(read.count);
                    read.keep(FULL);
                }
            }
        }
    }
    tally::texture_entries(read.textures.len() as u64, u64::from(read.copy_widened[0]), u64::from(read.copy_widened[1]));
    #[cfg(feature = "diagnostics")]
    {
        stats::add(stats::PASSED, read.kept.len() as u64);
        stats::add(stats::DROPPED_BEFORE, u64::from(read.dropped[0]));
        stats::add(stats::DROPPED_AFTER, u64::from(read.dropped[1]));
        stats::add(stats::CALLS, 1);
        stats::add(stats::TEXTURES_PASSED, read.textures.len() as u64);
        stats::add(stats::TEXTURES_REFUSED, u64::from(read.refused));
        if read.kept.is_empty() && read.textures.is_empty() {
            stats::add(stats::EMPTY_CALLS, 1);
        }
        if read.orders_indirect {
            stats::add(stats::CALLS_ORDERING_INDIRECT, 1);
        }
    }
}

impl Read {
    /// The kept entries that order execute-indirect after them also order
    /// the clamp's read of the record, a compute shader's (`crate::indirect`)
    /// that stands between them and the fetch: SyncAfter EXECUTE_INDIRECT gets
    /// COMPUTE_SHADING, AccessAfter INDIRECT_ARGUMENT gets SHADER_RESOURCE.
    /// (vkd3d-proton's mapping of the two has both already; D3D12 does not
    /// promise it.)
    fn widen(&mut self) {
        for g in &mut self.kept {
            let before = *g;
            if g.sync[1] & SYNC_EXECUTE_INDIRECT != 0 {
                g.sync[1] |= SYNC_COMPUTE_SHADING;
            }
            if g.access[1] & ACCESS_INDIRECT_ARGUMENT != 0 {
                g.access[1] |= ACCESS_SHADER_RESOURCE;
            }
            self.widened += u32::from(*g != before);
        }
    }

    /// The kept entries whose access pair D3D12 refuses in a global barrier
    /// ([`Global::global_takes`]: the title states them of one buffer)
    /// keep their syncs, which order, and name any access before and
    /// after.
    fn host_access(&mut self) {
        // (sc-barriers-15: of the rewritten globals, those taken from texture entries with a twin,
        // counted only.)
        // (sc-gpu-18, `CMAC_AMD_TWIN_GLOBAL_NARROW`, AMD only: such a global taken from a texture
        // entry with a twin is narrowed to the twin's accesses in place of any access.)
        let mut twin = 0u32;
        let mut twin_common = 0u32;
        let mut narrowed = 0u32;
        // (np-narrow: of the twin globals left COMMON, those left so for a sync outside the pairs.)
        let mut skipped = 0u32;
        // (One mark an entry: `keep` pushes both; a test may give `kept` alone.)
        self.kept_twin.resize(self.kept.len(), false);
        for (g, mark) in self.kept.iter_mut().zip(self.kept_twin.iter_mut()) {
            // From here the mark says "narrowed" (`kept_twin`).
            let is_twin = std::mem::take(mark) && (self.count || self.narrow);
            if !g.global_takes() {
                if self.narrow
                    && is_twin
                    && let Some((sync, access)) = crate::amd_speed::barrier_tally::twin_narrow::narrow(g.sync)
                {
                    g.sync = sync;
                    g.access = access;
                    *mark = true;
                    narrowed += 1;
                    continue;
                }
                if self.narrow && is_twin && crate::amd_speed::barrier_tally::twin_narrow::outside(g.sync) {
                    skipped += 1;
                    // (np-n1risk: the pattern that blocked it, before the access becomes COMMON.)
                    crate::amd_speed::barrier_tally::twin_blocked::global(g.sync, g.access);
                }
                g.access = [ACCESS_COMMON, ACCESS_COMMON];
                self.any_access += 1;
                twin += u32::from(self.count && is_twin);
                twin_common += u32::from(is_twin);
            }
        }
        crate::amd_speed::barrier_tally::twin_narrow::note(self.narrow, twin_common, narrowed, skipped);
        crate::amd_speed::barrier_tally::any_access(self.count, u64::from(twin), u64::from(self.any_access - twin));
        crate::amd_speed::barrier_tally::terminal_keep::rewrites(self.keep_terminal, self.any_access);
        #[cfg(feature = "diagnostics")]
        stats::add(stats::ANY_ACCESS, u64::from(self.any_access));
    }

    /// Removes duplicate and strictly subsumed global barriers within a single
    /// `Barrier` call in place.
    ///
    /// Title `GROUP_BUFFER` batches commonly carry many per-buffer barriers with
    /// identical `(sync, access)` masks, all of which map to global barriers on
    /// the host. Coalescing them after [`Self::widen`] and [`Self::host_access`]
    /// sends only the minimal incomparable set to `ID3D12GraphicsCommandList7::Barrier`.
    fn coalesce_globals(&mut self) {
        self.kept_twin.resize(self.kept.len(), false);
        if self.kept.len() <= 1 {
            return;
        }
        // `CMAC_BARRIER_MERGE` (default on): same-sync entries merged and
        // aggregate scopes counted too ([`merge_globals`]; from vodka
        // (skuza-oss/vodka, GPL-3.0-or-later) 505b2e6, v0.6.0 wave 2, after
        // OceanDrive 58d4718b8b; 2026-12-11). `0`: this subsumption alone, as
        // before.
        if barrier_merge_enabled() {
            merge_globals_marked(&mut self.kept, &mut self.kept_twin);
            return;
        }
        if full_beside_splits_marked(&mut self.kept, &mut self.kept_twin) {
            return;
        }
        // (The twin marks move with their entries: `kept_twin`.)
        let mut write = 0usize;
        for read in 0..self.kept.len() {
            let (g, t) = (self.kept[read], self.kept_twin[read]);
            if self.kept[..write].iter().any(|prev| prev.subsumes(g)) {
                continue;
            }
            let mut keep = 0usize;
            for i in 0..write {
                if !g.subsumes(self.kept[i]) {
                    self.kept[keep] = self.kept[i];
                    self.kept_twin[keep] = self.kept_twin[i];
                    keep += 1;
                }
            }
            self.kept[keep] = g;
            self.kept_twin[keep] = t;
            write = keep + 1;
        }
        self.kept.truncate(write);
        self.kept_twin.truncate(write);
    }

    /// One texture entry of a group, as a barrier on the texture's host
    /// texture (made now if it is not: the module's notes), with what it
    /// says to the list and to the texture's twin.
    fn texture(&mut self, r: &TextureRecord) {
        use windows::core::Interface;
        let resource = r.resource as crate::object::This;
        let Some((copy, twin)) = (!resource.is_null()).then(|| crate::resource::host_side(resource)).flatten() else {
            self.refused += 1;
            return;
        };
        copy.note_drawn();
        // A texture of the layer's own (an object at a loaded handle,
        // `crate::resource::HostTexture::rest`): its uses move it.
        if copy.rest().is_some() {
            return;
        }
        let depth_unordered = crate::resource::depth_and_unordered(resource);
        let before = side(r.layout[0], r.access[0], r.sync[0], depth_unordered);
        let (after, terminal) = after_side(r.layout[1], r.access[1], r.sync[1], depth_unordered);
        // (sc-barriers-15, AMD speed plan, counted only: a terminal entry `after_side` widened, a
        // depth entry `side` took to the common layout.)
        crate::amd_speed::barrier_tally::texture_entry(
            self.count,
            terminal && after.0 != LAYOUT_UNDEFINED,
            depth_unordered && r.layout.contains(&LAYOUT_UNORDERED_ACCESS),
        );
        // (sc-gpu-08 step 1, `CMAC_AMD_TERMINAL_KEEP`, AMD only: a terminal entry of a texture with
        // no twin that the layer does not copy may keep the title's after side; given it back in
        // `title_groups` where the call allows.)
        if self.keep_terminal && terminal && after.0 != LAYOUT_UNDEFINED {
            use crate::amd_speed::barrier_tally::terminal_keep;
            if terminal_keep::entry(twin.is_some(), &copy) == terminal_keep::Entry::Keep {
                let title = side(r.layout[1], r.access[1], r.sync[1], depth_unordered);
                self.terminal_keeps.push((self.textures.len(), title.1));
            }
        }
        // (Lane idle-barriers: what the COPY bit added, counted in every build.)
        let widened = [(r.sync[0], before.2), (r.sync[1], after.2)].map(|(title, host)| copy_widened(title, host));
        if let Some(graphics) = widened.iter().flatten().copied().reduce(|a, b| a && b) {
            self.copy_widened[0] += 1;
            self.copy_widened[1] += u32::from(graphics);
        }
        // (`CMAC_RT_STATE_LOG`, a measurement: what the title asked against what the host is given.)
        if crate::rtstate::on() {
            crate::rtstate::entry(&copy, (r.layout[1], r.access[1]), (after.0, after.1));
        }
        // (Its place in `copies`, which only holds the textures for this call: the last one's for a
        // run of entries of one texture, else a new one, taken below. A look through all the call's
        // textures at every entry costs their number squared: vodka v0.9.0 a093b0d, 2026-12-22.)
        let again = self.copies.last().is_some_and(|last| std::sync::Arc::ptr_eq(last, &copy));
        let at = self.copies.len() - usize::from(again);
        if let Some(twin) = twin {
            // (p04-s3, `CMAC_AMD_TWIN_OUT_SKIP` (AMD): kept for `out_skip_entries` while a slot is
            // active; one load with none.)
            if crate::amd_speed::twin_frame::out_skip::live() {
                self.out_skip.push((self.textures.len(), r.layout));
            }
            // The twin has its own transitions around the generated copy. A
            // global barrier cannot express a depth-to-colour layout change.
            let at_global = self.kept.len();
            // (np-n1risk, `CMAC_AMD_TWIN_GLOBAL_NARROW` (AMD) only: an entry whose sync is outside the
            // allow list, counted by pattern with its layouts.)
            if self.narrow && crate::amd_speed::barrier_tally::twin_narrow::outside(r.sync) {
                crate::amd_speed::barrier_tally::twin_blocked::entry(r.sync, r.access, r.layout);
            }
            self.take(Global { sync: r.sync, access: r.access });
            if (self.count || self.narrow) && self.kept.len() > at_global {
                self.kept_twin[at_global] = true;
            }
            let [from, to] = r.layout;
            // A depth plane twin made at its first view (`crate::resource::Twin::plane_or_make`):
            // made here if a view of the plane is registered, whatever list makes its slot,
            // so the pass out of unordered access draws it into the plane (vodka 0.8.1, 82200c5).
            if (to == LAYOUT_UNORDERED_ACCESS || from == LAYOUT_UNORDERED_ACCESS)
                && twin.has_plane()
                && twin.plane_if_made().is_none()
                && crate::descriptor::host::has_registered_depth_plane_uav(r.resource)
            {
                let _ = twin.plane_or_make();
            }
            if to == LAYOUT_UNORDERED_ACCESS || from == LAYOUT_UNORDERED_ACCESS {
                crate::twingate::look(&twin, r.resource);
            }
            // L-K6 (a), `CMAC_AMD_TWIN_CLEAN`: an entry that leaves a stencil twin's texture
            // where it can be written (the copy out's own included), or discards it, makes the
            // list's mark of it dirty; not the entry into unordered access whose copy in asks it.
            let into = to == LAYOUT_UNORDERED_ACCESS && !matches!(from, LAYOUT_UNORDERED_ACCESS | LAYOUT_UNDEFINED);
            if !into
                && twin.through.is_some()
                && crate::twinfast::entry_dirties(from, to, r.flags)
                && crate::twinfast::clean_on()
            {
                self.twin_layouts.push(copy.texture.as_raw() as usize);
            }
            if into {
                self.twins.push((true, at, twin, r.sub));
            } else if from == LAYOUT_UNORDERED_ACCESS && !matches!(to, LAYOUT_UNORDERED_ACCESS | LAYOUT_UNDEFINED) {
                self.twins.push((false, at, twin, r.sub));
            }
        }
        // (L-K6 (a): a member of the alias pool taken into use may take the pages of a pooled
        // depth texture with a stencil twin.)
        if r.layout[0] == LAYOUT_UNDEFINED && copy.pooled() && crate::twinfast::clean_on() {
            self.pool_taken.push(copy.texture.as_raw() as usize);
        }
        let mut zeros = false;
        // (Only an entry out of the undefined layout takes a texture into
        // use: the others cost no query of the resource.)
        // `CMAC_DISCARD_ZEROS` (LarpCity #6271, off here: it changes what the picture shows where the bug was).
        if self.direct
            && r.layout[0] == LAYOUT_UNDEFINED
            && r.layout[1] != LAYOUT_UNDEFINED
            && copy.pooled()
            && discard_zeros_on()
        {
            // SAFETY: a plain query on a live resource.
            let desc = unsafe { copy.texture.GetDesc() };
            if let Some(taken) = taken(r.layout, r.flags, desc.Flags, desc.Format.0 as u32, desc.SampleDesc.Count) {
                note_taken(taken);
                let list = match taken {
                    Taken::Cleared => Some(&mut self.zeroed),
                    Taken::Copied => Some(&mut self.copied),
                    _ => None,
                };
                zeros = list.is_some();
                list.into_iter().for_each(|list| list.push(self.textures.len()));
            }
        }
        self.textures.push(Texture {
            sync: [before.2, after.2],
            access: [before.1, after.1],
            layout: [before.0, after.0],
            resource: copy.texture.as_raw(),
            sub: r.sub,
            flags: r.flags,
        });
        self.says.push((at, zeros || written_layout(r.layout[1]), terminal));
        if !again {
            self.copies.push(copy);
        }
    }

    /// What the call's texture entries say of each texture, for the list (`state`: the texture's
    /// place in `copies`, the entry, whether it may be written, whether it ends the scope). With
    /// `join`, entries next to each other of one texture that leave it in one layout are said once
    /// for the range they cover together: a chain of mips taken one by one costs one lock of the
    /// list's names, not one each. The barriers themselves stay as the title made them. From vodka
    /// (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0, a093b0d (`Read::publish_layouts`), 2026-12-22.
    fn state_layouts(&self, join: bool, mut state: impl FnMut(usize, &Texture, bool, bool)) {
        let mut held: Option<(usize, Texture, bool, bool)> = None;
        for (texture, &(at, written, terminal)) in self.textures.iter().zip(&self.says) {
            if join
                && let Some((held_at, last, may_write, ends)) = &mut held
                && *held_at == at
                && last.layout[1] == texture.layout[1]
                && let Some(sub) = if last.sub == texture.sub { Some(last.sub) } else { adjacent_range(last.sub, texture.sub) }
            {
                last.sub = sub;
                // (`HostList::stated` asks whether any of them waits for nothing.)
                if texture.sync[0] == SYNC_NONE {
                    last.sync[0] = SYNC_NONE;
                }
                *may_write |= written;
                *ends |= terminal;
                continue;
            }
            if let Some((at, texture, written, terminal)) = held.replace((at, *texture, written, terminal)) {
                state(at, &texture, written, terminal);
            }
        }
        if let Some((at, texture, written, terminal)) = held {
            state(at, &texture, written, terminal);
        }
    }

    /// p04-s3, `CMAC_AMD_TWIN_OUT_SKIP` (AMD): each kept entry ([`Read::out_skip`]) told to its
    /// depth texture's slot, with its host sides (`crate::amd_speed::twin_frame::out_skip::entry`):
    /// the copies out owed, to record now, ahead of the call's copies out and barriers. An entry
    /// whose own copy out is recorded late and that waits for nothing (sync NONE) is made to wait
    /// for all work ahead of it ([`wait_for_the_memory`]), so its layout change follows that copy
    /// on the same list (counted, `out_skip::widened`).
    pub(crate) fn out_skip_entries(&mut self, list: &HostList) -> Vec<crate::amd_speed::twin_frame::out_skip::Late> {
        let at = list as *const HostList as usize;
        let mut late = Vec::new();
        let kept: Vec<(usize, [u32; 2])> = std::mem::take(&mut self.out_skip);
        for (i, layout) in kept {
            let t = &self.textures[i];
            let copy = &self.copies[self.says[i].0];
            let (before, after) = ((t.layout[0], t.access[0], t.sync[0]), (t.layout[1], t.access[1], t.sync[1]));
            let whole = t.sub == WHOLE;
            if let Some(owed) = crate::amd_speed::twin_frame::out_skip::entry(at, copy, layout, before, after, whole) {
                if self.textures[i].sync[0] == SYNC_NONE {
                    wait_for_the_memory(&mut self.textures[i]);
                    crate::amd_speed::twin_frame::out_skip::widened();
                }
                late.push(owed);
            }
        }
        late
    }

    /// In a host list that holds another title recording before this one (2026-12-22): an
    /// entry that waits for nothing, of a texture the list names already, waits for all work
    /// ahead of it. In a list of its own the recording would have begun another
    /// `ExecuteCommandLists` call there ([`scope_cut`]), which waits for that work. Whether there
    /// was one.
    fn wait_for_carried(&mut self, list: &HostList) -> bool {
        let mut any = false;
        for (texture, &(at, ..)) in self.textures.iter_mut().zip(&self.says) {
            if texture.sync[0] == SYNC_NONE && list.names_already(&self.copies[at]) {
                wait_for_the_memory(texture);
                any = true;
            }
        }
        any
    }

    fn keep(&mut self, g: Global) {
        self.orders_indirect |= g.orders_indirect();
        self.kept.push(g);
        self.kept_twin.push(false);
    }

    /// One entry of a group: kept, dropped, or made [`FULL`].
    fn take(&mut self, g: Global) {
        if !g.known() {
            #[cfg(feature = "diagnostics")]
            stats::add(stats::UNKNOWN_VALUES, 1);
            crate::amd_speed::barrier_tally::full(self.count);
            self.keep(FULL);
        } else if g.sync[0] == SYNC_NONE {
            self.dropped[0] += 1;
        } else if g.sync[1] == SYNC_NONE {
            self.dropped[1] += 1;
        } else {
            self.keep(g);
        }
    }
}

/// The ops line of a title call `(count, groups)` that [`read`] read into
/// `read`: each entry in the title's order, then what was kept, and what the
/// host was given (`recorded`).
#[cfg(feature = "diagnostics")]
pub(crate) fn describe(count: u32, groups: *const u8, read: &Read, recorded: &str) -> String {
    let mut text = String::from("title barriers:");
    if groups.is_null() || count > MOST_GROUPS {
        text.push_str(&format!(" {count} groups at {groups:?}: not read"));
    } else {
        // SAFETY: as in `read`.
        let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
        let mut first = true;
        for group in groups {
            let mut entry = |s: String| {
                text.push_str(if first { " " } else { "; " });
                text.push_str(&s);
                first = false;
            };
            match group.kind {
                _ if group.records.is_null() || group.count == 0 || group.count > MOST_RECORDS => {
                    entry(format!("group of type {} with {} records: not read", group.kind, group.count))
                }
                GROUP_BUFFER => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<BufferRecord>(), group.count as usize)
                    };
                    for r in records {
                        let range = if (r.offset, r.size) == (0, u64::MAX) {
                            String::new()
                        } else {
                            format!(" range {:#x}+{:#x}", r.offset, r.size)
                        };
                        entry(format!(
                            "buffer {:#x}{range} {}",
                            r.resource,
                            Global { sync: r.sync, access: r.access }.text()
                        ));
                    }
                }
                GROUP_TEXTURE => {
                    // SAFETY: as in `read`.
                    let records = unsafe {
                        std::slice::from_raw_parts(group.records.cast::<TextureRecord>(), group.count as usize)
                    };
                    for r in records {
                        let s = r.sub;
                        entry(format!(
                            "texture {:#x} sub {}+{} {}+{} plane {}+{} {} layout {}>{} flags {:#x}",
                            r.resource,
                            s[0],
                            s[1],
                            s[2],
                            s[3],
                            s[4],
                            s[5],
                            Global { sync: r.sync, access: r.access }.text(),
                            layout_name(r.layout[0]),
                            layout_name(r.layout[1]),
                            r.flags
                        ));
                    }
                }
                kind => entry(format!("group of unknown type {kind} with {} records", group.count)),
            }
        }
    }
    let widened = if read.widened > 0 {
        format!(" ({} given COMPUTE_SHADING / SHADER_RESOURCE for the clamp's read)", read.widened)
    } else {
        String::new()
    };
    let widened = if read.any_access > 0 {
        format!("{widened} ({} given any access: pairs no global barrier takes)", read.any_access)
    } else {
        widened
    };
    text.push_str(&format!(
        " -> {} global{widened}, {} dropped (SyncBefore NONE {}, SyncAfter NONE {}){}; {recorded}",
        read.kept.len(),
        read.dropped[0] + read.dropped[1],
        read.dropped[0],
        read.dropped[1],
        if read.orders_indirect { ", orders execute-indirect" } else { "" },
    ));
    text
}

/// A wait of the layer's own: what follows it, and why.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    /// After the clamp's dispatch, before the executions read its scratch
    /// (`crate::indirect`).
    ClampAfter,
    /// Before a copy on the card (`crate::list` `copy_owned`, the texture
    /// and buffer copies of memory the GPU owns).
    CopyBefore,
    /// Between the two copies through a list buffer of `copy_owned`.
    CopyBetween,
    /// After a copy on the card.
    CopyAfter,
    /// 2026-12-22. [`Wait::CopyBefore`] and [`Wait::CopyAfter`] for a copy of
    /// buffers alone: with `CMAC_DEEP_BARRIERS` for what can use a buffer
    /// ([`wait`]), so that the targets' writes need not be done.
    BufferCopyBefore,
    BufferCopyAfter,
    /// 2026-12-22. Before an indirect draw of the distant windows' emissive
    /// mask (`PS_DistantWindowEmissivesDeferred`): its culling dispatch wrote
    /// both the arguments and what the shaders read, and the windows stayed
    /// white or flashed at night. From vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) ae22008, there from #4360 by @BUZZARDGTA, the
    /// barrier's design by @Obuk0; without its off switch.
    WindowMask,
    /// Before the byte dump's copies (`CMAC_DUMP_DRAW_BYTES`).
    #[cfg(feature = "diagnostics")]
    Dump,
    /// 2026-12-25. Before a read-back copy of `CMAC_CUT_DIAG` (`crate::cutdiag::readback`): as
    /// the dump's, anything before; the copy after.
    CutDiag,
}

impl Wait {
    /// Whether it stands around a copy on the card (`tally` counts only those: the clamp's, the
    /// distant windows' and the dump's waits are not what `CMAC_SCOPED_BARRIERS` narrows).
    fn around_copy(self) -> bool {
        matches!(
            self,
            Wait::CopyBefore | Wait::CopyBetween | Wait::CopyAfter | Wait::BufferCopyBefore | Wait::BufferCopyAfter
        )
    }

    /// The global barrier it is: from the accesses that may have written
    /// what follows reads, to the access that follows.
    /// - After the clamp: its compute writes before; the fetch after.
    /// - Before a copy: earlier accesses, including copies and uploads
    ///   recorded outside this helper; the copy after, named by its sync.
    /// - Between the two copies through a list buffer: the first copy's
    ///   read of a range the second writes.
    /// - After a copy: its reads and writes before; anything after.
    /// - Before a distant window draw: the culling's compute writes before;
    ///   the argument fetch and the shaders' reads after.
    /// - Before the dump's copies: anything before; the copies after.
    /// - Before a cut diag read-back: the same.
    ///
    /// A global barrier whose access before is any (COMMON) has any after:
    /// D3D12 refuses another (the list does not close; vkd3d-proton takes
    /// it), so such a wait names what follows by its sync.
    fn global(self) -> Global {
        match self {
            Wait::ClampAfter => Global {
                sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
            },
            Wait::CopyBefore => Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] },
            Wait::CopyBetween => Global { sync: [SYNC_COPY, SYNC_COPY], access: [ACCESS_COPY_SOURCE, ACCESS_COPY_DEST] },
            Wait::CopyAfter => Global { sync: [SYNC_COPY, SYNC_ALL], access: [ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_COMMON] },
            Wait::BufferCopyBefore => held::BUFFERS_BEFORE,
            Wait::BufferCopyAfter => held::BUFFERS_AFTER,
            Wait::WindowMask => Global {
                sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT | SYNC_ALL_SHADING],
                access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT | ACCESS_SHADER_RESOURCE],
            },
            #[cfg(feature = "diagnostics")]
            Wait::Dump => Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] },
            Wait::CutDiag => Global { sync: [SYNC_ALL, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] },
        }
    }

    #[cfg(feature = "diagnostics")]
    fn name(self) -> &'static str {
        match self {
            Wait::ClampAfter => "after a clamp",
            Wait::CopyBefore => "before a copy on the card",
            Wait::CopyBetween => "between the copies through a list buffer",
            Wait::CopyAfter => "after a copy on the card",
            Wait::BufferCopyBefore => "before a copy of buffers on the card",
            Wait::BufferCopyAfter => "after a copy of buffers on the card",
            Wait::WindowMask => "before a distant window draw",
            Wait::Dump => "before the dump's copies of the draw above",
            Wait::CutDiag => "before a cut diag read-back",
        }
    }

    #[cfg(feature = "diagnostics")]
    fn site(self) -> usize {
        match self {
            Wait::ClampAfter => stats::SITE_CLAMP_AFTER,
            Wait::CopyBefore | Wait::BufferCopyBefore => stats::SITE_COPY_BEFORE,
            Wait::CopyBetween => stats::SITE_COPY_BETWEEN,
            Wait::CopyAfter | Wait::BufferCopyAfter => stats::SITE_COPY_AFTER,
            Wait::WindowMask => stats::SITE_WINDOW_MASK,
            Wait::Dump | Wait::CutDiag => stats::SITE_DUMP,
        }
    }
}

/// Records the wait `wait` of the layer's own into `list`: its global
/// barrier ([`Wait::global`]).
///
/// 2026-12-22 (`held`). With `CMAC_COPY_BATCH_BARRIERS` the wait after a copy
/// is held until the list's next command, and with the wait before the next
/// copy becomes one of copies on copies. So a wait before a copy must be
/// followed by that copy and the wait after it, whatever happens between; one
/// that is not is asked for with [`wait_alone`].
pub(crate) fn wait(list: &HostList, wait: Wait) {
    let wait = match wait {
        // (A list of the compute kind knows no index fetch.)
        Wait::BufferCopyBefore | Wait::BufferCopyAfter if held::deep() && !is_compute(list) => wait,
        Wait::BufferCopyBefore => Wait::CopyBefore,
        Wait::BufferCopyAfter => Wait::CopyAfter,
        _ => wait,
    };
    said(list, wait);
    // (Lane idle2-rtbar: `CMAC_AMD_COPY_RUNS` holds the wait after a copy too, `held::runs`.)
    if held::copies() || held::runs() {
        let (holder, list7) = list.list.holding();
        match wait {
            Wait::CopyBefore | Wait::BufferCopyBefore => return holder.copy_before(list7, wait),
            Wait::CopyAfter | Wait::BufferCopyAfter => return holder.copy_after(list7, wait),
            _ => {}
        }
    }
    if wait.around_copy() {
        tally::recorded(&wait.global());
    }
    let sampled = barrier_class::before(list, barrier_class::Kind::Wait);
    record(counted(list), &[wait.global()], &[]);
    barrier_class::after(list, sampled);
}

/// [`wait`] for a wait with no other that belongs to it: nothing is held for
/// it, and no copy that follows leans on it (2026-12-22, `held`).
pub(crate) fn wait_alone(list: &HostList, wait: Wait) {
    said(list, wait);
    if wait.around_copy() {
        tally::recorded(&wait.global());
    }
    let sampled = barrier_class::before(list, barrier_class::Kind::Wait);
    record(counted(list), &[wait.global()], &[]);
    barrier_class::after(list, sampled);
}

/// The list is told that `wait` is recorded, and a diagnostics build notes it.
fn said(list: &HostList, wait: Wait) {
    #[cfg(not(feature = "diagnostics"))]
    let _ = wait;
    list.noted_barrier();
    #[cfg(feature = "diagnostics")]
    {
        let line = || format!("wait (ours, {}): global {}", wait.name(), wait.global().text());
        if wait == Wait::Dump {
            // (Not the dump's draw's number for what follows.)
            crate::capture::keep_last_op(|| list.note_op(line));
        } else {
            list.note_op(line);
        }
        recorded(list, wait.site());
    }
    #[cfg(feature = "diagnostics")]
    crate::passes::by(wait.site());
}

/// 2026-12-22. The waits around a copy on the card of bytes shaders may have written, into a
/// buffer the list's shaders read: [`card_copy_before`] and [`card_copy_after`].
///
/// The copy stood behind a legacy unordered-access barrier alone. That one orders shaders behind
/// shaders and says nothing of a copy that reads what they wrote, so the copy could take the
/// bytes from before the write. The weather's live particle count is four bytes a dispatch writes
/// and the next reads through such a copy (its view ends before the code's reads,
/// `HostList::card_padded`): read as zero, no particle of the falling rain is moved or drawn.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 17b0a51 and 7e11294 (skuzadev, v0.7.4: "drop
/// falling rain streaks"), as they stand in LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later),
/// `larp-gpu`'s `barriers.rs`. Different here: what the copy's source is waited for goes by what
/// that buffer was made as ([`CopyWriters`]).
///
/// One implementation for every copy on the card of ours: the list's padded copies of a host
/// copy (`HostList::card_copy_padded`, some 1,800 a second in the world, which is why the
/// answer for the source is handed in and not asked of the host here) and the copies of Beer
/// RR's passes (`crate::rrraw`, which ask the host with [`CopyWriters::of`]).
///
/// `compute`: the list is a compute list, which has no graphics stages to name. (No list of ours
/// is one today: the second host queue is a direct queue, `crate::queues::COMPUTE_TYPE`.)
fn card_copy_scopes(compute: bool, writers: CopyWriters) -> CardCopy {
    let shaders = if compute { SYNC_COMPUTE_SHADING | SYNC_RAYTRACING } else { SYNC_ALL_SHADING };
    CardCopy {
        // (A root view's bytes may be read as the draw is set up, before its shaders.)
        reads: (
            if compute { shaders } else { SYNC_DRAW | shaders },
            ACCESS_CONSTANT_BUFFER | ACCESS_SHADER_RESOURCE,
        ),
        writes: match writers {
            CopyWriters::Shaders => Some((shaders | SYNC_CLEAR_UAV | SYNC_COPY, ACCESS_UNORDERED_ACCESS | ACCESS_COPY_DEST)),
            CopyWriters::Copies => Some((SYNC_COPY, ACCESS_COPY_DEST)),
            CopyWriters::Nothing => None,
        },
    }
}

/// What on the card may have written the buffer a copy on the card reads, by what the buffer was
/// made as: what the barrier before the copy waits for, and what waits for the copy behind it.
///
/// D3D12 refuses a whole list as it closes (0x80070057, and a list that does not close ends the
/// program) when a barrier names an access its buffer was not made for. So unordered access is
/// named for a buffer made with it alone; one made without it has copies as its only writers;
/// and one in upload memory, which nothing on the card can write, is named by no barrier. The
/// rule is agent beer-core's (its `card_copy_writer`, 2026-12-22, found with LARP More Better's
/// own test on the card: More Better names unordered access whatever the buffer was made as).
///
/// Every host copy's buffer is made for unordered access, and none lies in upload or read-back
/// memory (`crate::shadow`: the card's memory, card memory the CPU maps, system memory the CPU
/// maps, a reserved buffer), so a host copy's answer is [`CopyWriters::Shaders`] today. It is
/// asked of the buffer all the same, once a copy (`crate::shadow::Shadow::copy_writers`): a
/// kind of buffer added later is then named as what it is.
///
/// On the card (RTX 5070 Ti, 2026-12-22; `barriers/scope_hardware_test.rs`, the three tests at
/// its end): a copy from each kind of buffer a host copy can be closes, runs and carries its
/// bytes; D3D12 refuses the list at its close when unordered access is named of a buffer made
/// without it; and it makes no buffer for unordered access in upload or read-back memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyWriters {
    /// Made for unordered access: shaders, a clear of an unordered access view, and copies.
    Shaders,
    /// On the card, made without unordered access: copies alone.
    Copies,
    /// Upload or read-back memory: nothing on the card that a copy from it could wait for. No
    /// barrier names the buffer.
    Nothing,
}

impl CopyWriters {
    /// The rule. `cpu_side`: the buffer lies in upload or read-back memory
    /// (`D3D12_HEAP_TYPE_UPLOAD`, `D3D12_HEAP_TYPE_READBACK`; not card memory the CPU maps,
    /// `D3D12_HEAP_TYPE_GPU_UPLOAD`, nor system memory made as a custom heap, which shaders
    /// write as any of the card's); `unordered`: it was made with
    /// `D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS`.
    pub(crate) const fn made_as(cpu_side: bool, unordered: bool) -> Self {
        if cpu_side {
            Self::Nothing
        } else if unordered {
            Self::Shaders
        } else {
            Self::Copies
        }
    }

    /// [`Self::made_as`] of `buffer`, asked of the host: one call into it for a buffer made for
    /// unordered access, two for another. For a caller that kept nothing of the buffer's
    /// making; a host copy keeps the answer.
    pub(crate) fn of(buffer: &ID3D12Resource) -> Self {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        };
        // SAFETY: a plain query of a live buffer.
        let flags = unsafe { buffer.GetDesc() }.Flags;
        // D3D12 makes no buffer for unordered access in upload or read-back memory (it refuses
        // the creation; tested on the card), so such a buffer's heap is not asked for. That
        // also keeps the question from every reserved buffer of ours (all are made for
        // unordered access): a reserved buffer has no heap, and D3D12's debug layer counts the
        // question as an error of the asker (its message 901).
        if flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {
            return Self::made_as(false, true);
        }
        let mut heap = D3D12_HEAP_PROPERTIES::default();
        // SAFETY: a plain query of a live buffer, into a value of ours.
        let known = unsafe { buffer.GetHeapProperties(Some(&mut heap), None) };
        // (No answer: a reserved buffer, which is the card's memory.)
        Self::made_as(known.is_ok() && (heap.Type == D3D12_HEAP_TYPE_UPLOAD || heap.Type == D3D12_HEAP_TYPE_READBACK), false)
    }
}

/// What the list does with the two buffers of a copy on the card, each as sync and access
/// ([`card_copy_scopes`]).
#[derive(Clone, Copy)]
struct CardCopy {
    /// Its shaders' reads of the copy's destination.
    reads: (u32, u32),
    /// The writes to the copy's source; none for a source no barrier names.
    writes: Option<(u32, u32)>,
}

/// The whole of `buffer`, from `before` to `after` (each sync and access).
fn whole_buffer(buffer: usize, before: (u32, u32), after: (u32, u32)) -> BufferRecord {
    BufferRecord {
        sync: [before.0, after.0],
        access: [before.1, after.1],
        resource: buffer,
        offset: 0,
        size: u64::MAX,
    }
}

/// A copy on the card as a copy itself reads and writes its two buffers.
const COPY_READS: (u32, u32) = (SYNC_COPY, ACCESS_COPY_SOURCE);
const COPY_WRITES: (u32, u32) = (SYNC_COPY, ACCESS_COPY_DEST);

/// The barriers there are of `barriers`, in front, and how many: no memory is taken for them
/// (a padded copy records two such sets, some 1,800 times a second).
fn there_are(barriers: [Option<BufferRecord>; 2]) -> ([BufferRecord; 2], usize) {
    let mut out = [whole_buffer(0, (SYNC_NONE, ACCESS_NO_ACCESS), (SYNC_NONE, ACCESS_NO_ACCESS)); 2];
    let mut count = 0;
    for barrier in barriers.into_iter().flatten() {
        out[count] = barrier;
        count += 1;
    }
    (out, count)
}

/// The barriers before the copy from `source` to `into`: the source's writes made seen by it
/// (none for a source nothing on the card writes), and (`read`: the list's shaders read the
/// destination before) those reads done.
fn before_card_copy(scopes: CardCopy, source: usize, into: usize, read: bool) -> ([BufferRecord; 2], usize) {
    there_are([
        scopes.writes.map(|writes| whole_buffer(source, writes, COPY_READS)),
        read.then(|| whole_buffer(into, scopes.reads, COPY_WRITES)),
    ])
}

/// The barriers after it: the destination's bytes seen by the list's shaders, and what writes the
/// source next behind the copy's read of it.
fn after_card_copy(scopes: CardCopy, source: usize, into: usize) -> ([BufferRecord; 2], usize) {
    there_are([
        Some(whole_buffer(into, COPY_WRITES, scopes.reads)),
        scopes.writes.map(|writes| whole_buffer(source, COPY_READS, writes)),
    ])
}

/// Whether `list` is a compute list.
fn is_compute(list: &HostList) -> bool {
    // SAFETY: a plain query on a live list.
    unsafe { list.list.raw().GetType() == windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE_COMPUTE }
}

/// Before a copy on the card in `list` from `source` to `into` ([`card_copy_scopes`]).
/// `writers`: what may have written `source` ([`CopyWriters`]: a host copy's
/// `Shadow::copy_writers`, any other buffer's [`CopyWriters::of`]); `read`: the list's shaders
/// read `into` before.
pub(crate) fn card_copy_before(list: &HostList, source: &ID3D12Resource, writers: CopyWriters, into: &ID3D12Resource, read: bool) {
    let scopes = card_copy_scopes(is_compute(list), writers);
    let (barriers, count) = before_card_copy(scopes, source.as_raw() as usize, into.as_raw() as usize, read);
    if count > 0 {
        counted(list);
    }
    let sampled = count > 0 && barrier_class::before(list, barrier_class::Kind::CardCopy);
    record_copy_barriers(list.list.list7(), &barriers[..count]);
    barrier_class::after(list, sampled);
}

/// After it.
pub(crate) fn card_copy_after(list: &HostList, source: &ID3D12Resource, writers: CopyWriters, into: &ID3D12Resource) {
    let scopes = card_copy_scopes(is_compute(list), writers);
    let (barriers, count) = after_card_copy(scopes, source.as_raw() as usize, into.as_raw() as usize);
    if count > 0 {
        counted(list);
    }
    let sampled = count > 0 && barrier_class::before(list, barrier_class::Kind::CardCopy);
    record_copy_barriers(list.list.list7(), &barriers[..count]);
    barrier_class::after(list, sampled);
}

/// One `Barrier` call of the buffer barriers `buffers`; no call for none.
fn record_copy_barriers(list7: &ID3D12GraphicsCommandList7, buffers: &[BufferRecord]) {
    if buffers.is_empty() {
        return;
    }
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: buffers.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: buffers.as_ptr().cast() },
    };
    // SAFETY: an open list; `BufferRecord` has `D3D12_BUFFER_BARRIER`'s layout, the barriers
    // outlive the call, and the caller holds the buffers they name.
    unsafe { list7.Barrier(&[group]) };
}

#[cfg(test)]
mod card_copy_tests {
    use super::*;

    const SOURCE: usize = 0x1000;
    const INTO: usize = 0x2000;
    const EVERY: [CopyWriters; 3] = [CopyWriters::Shaders, CopyWriters::Copies, CopyWriters::Nothing];

    /// The rule, row by row: what a buffer was made as, what may have written it on the card,
    /// and what a barrier of the copy says of it for that.
    #[test]
    fn what_wrote_a_copys_source_goes_by_what_the_buffer_was_made_as() {
        // (in upload or read-back memory, made for unordered access)
        assert_eq!(CopyWriters::made_as(false, true), CopyWriters::Shaders);
        assert_eq!(CopyWriters::made_as(false, false), CopyWriters::Copies);
        assert_eq!(CopyWriters::made_as(true, false), CopyWriters::Nothing);
        // (D3D12 makes no such buffer, which the card test checks; the memory decides.)
        assert_eq!(CopyWriters::made_as(true, true), CopyWriters::Nothing);
        for compute in [false, true] {
            let shaders = if compute { SYNC_COMPUTE_SHADING | SYNC_RAYTRACING } else { SYNC_ALL_SHADING };
            let writes = |writers| card_copy_scopes(compute, writers).writes;
            assert_eq!(
                writes(CopyWriters::Shaders),
                Some((shaders | SYNC_CLEAR_UAV | SYNC_COPY, ACCESS_UNORDERED_ACCESS | ACCESS_COPY_DEST))
            );
            assert_eq!(writes(CopyWriters::Copies), Some((SYNC_COPY, ACCESS_COPY_DEST)));
            assert_eq!(writes(CopyWriters::Nothing), None);
            // The copy's destination is the list's own buffer, whatever the source is.
            let reads = card_copy_scopes(compute, CopyWriters::Shaders).reads;
            for writers in EVERY {
                assert_eq!(card_copy_scopes(compute, writers).reads, reads);
            }
        }
    }

    /// A source nothing on the card writes is in no barrier: before a first copy there is
    /// none at all, and the destination's are as for any source.
    #[test]
    fn upload_memory_is_named_by_no_barrier() {
        for compute in [false, true] {
            let scopes = card_copy_scopes(compute, CopyWriters::Nothing);
            let (_, count) = before_card_copy(scopes, SOURCE, INTO, false);
            assert_eq!(count, 0);
            let (before, count) = before_card_copy(scopes, SOURCE, INTO, true);
            assert_eq!((count, before[0].resource), (1, INTO));
            let (after, count) = after_card_copy(scopes, SOURCE, INTO);
            assert_eq!((count, after[0].resource), (1, INTO));
            let (with_source, _) = after_card_copy(card_copy_scopes(compute, CopyWriters::Shaders), SOURCE, INTO);
            assert_eq!(after[0], with_source[0]);
        }
    }

    #[test]
    fn a_copy_on_the_card_waits_for_the_shaders_that_wrote_its_source() {
        for compute in [false, true] {
            let scopes = card_copy_scopes(compute, CopyWriters::Shaders);
            for read in [false, true] {
                let (barriers, count) = before_card_copy(scopes, SOURCE, INTO, read);
                assert_eq!(count, if read { 2 } else { 1 });
                let source = barriers[0];
                assert_eq!(source.resource, SOURCE);
                // The dispatch's writes, a clear's and an earlier copy's; then the copy's read.
                let shaders = if compute { SYNC_COMPUTE_SHADING } else { SYNC_ALL_SHADING };
                assert_eq!(source.sync[0] & (shaders | SYNC_CLEAR_UAV | SYNC_COPY), shaders | SYNC_CLEAR_UAV | SYNC_COPY);
                assert_eq!(source.access[0], ACCESS_UNORDERED_ACCESS | ACCESS_COPY_DEST);
                assert_eq!((source.sync[1], source.access[1]), (SYNC_COPY, ACCESS_COPY_SOURCE));
            }
        }
    }

    #[test]
    fn the_shaders_that_read_the_copy_wait_for_it_and_the_next_writer_for_its_read() {
        for compute in [false, true] {
            for writers in [CopyWriters::Shaders, CopyWriters::Copies] {
                let scopes = card_copy_scopes(compute, writers);
                let ([into, source], count) = after_card_copy(scopes, SOURCE, INTO);
                assert_eq!(count, 2);
                assert_eq!((into.resource, source.resource), (INTO, SOURCE));
                assert_eq!((into.sync[0], into.access[0]), (SYNC_COPY, ACCESS_COPY_DEST));
                assert_eq!(into.access[1], ACCESS_CONSTANT_BUFFER | ACCESS_SHADER_RESOURCE);
                assert_eq!((source.sync[0], source.access[0]), (SYNC_COPY, ACCESS_COPY_SOURCE));
                assert_eq!(Some((source.sync[1], source.access[1])), scopes.writes);
                // The next copy into the same buffer waits for those very reads.
                let (before, count) = before_card_copy(scopes, SOURCE, INTO, true);
                assert_eq!((count, before[1].resource), (2, INTO));
                assert_eq!([before[1].sync[0], before[1].access[0]], [into.sync[1], into.access[1]]);
                assert_eq!((before[1].sync[1], before[1].access[1]), (SYNC_COPY, ACCESS_COPY_DEST));
            }
        }
    }

    /// D3D12 refuses a list whose barrier names stages its kind has not, "any access" next to a
    /// named one, or an access the buffer was not made for.
    #[test]
    fn the_barriers_name_only_what_the_list_and_the_buffer_have() {
        const GRAPHICS: u32 = SYNC_DRAW | SYNC_ALL_SHADING | SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING;
        for compute in [false, true] {
            for writers in EVERY {
                let scopes = card_copy_scopes(compute, writers);
                let (before, before_count) = before_card_copy(scopes, SOURCE, INTO, true);
                let (after, after_count) = after_card_copy(scopes, SOURCE, INTO);
                for b in before[..before_count].iter().chain(&after[..after_count]) {
                    assert_eq!((b.offset, b.size), (0, u64::MAX));
                    for i in 0..2 {
                        assert_eq!(b.sync[i] & (SYNC_ALL | SYNC_SPLIT), 0);
                        assert_ne!((b.sync[i], b.access[i]), (SYNC_NONE, ACCESS_COMMON));
                        assert_ne!(b.access[i], ACCESS_COMMON);
                        assert_ne!(b.access[i], ACCESS_NO_ACCESS);
                        assert!(!compute || b.sync[i] & GRAPHICS == 0, "{b:?}");
                        if b.resource == SOURCE && writers != CopyWriters::Shaders {
                            assert_eq!(b.access[i] & ACCESS_UNORDERED_ACCESS, 0, "{b:?}");
                        }
                        assert!(b.resource != SOURCE || writers != CopyWriters::Nothing, "{b:?}");
                    }
                }
            }
        }
    }
}
// 2026-12-15: Velox #6316 (0c53ff7, GPL-3.0-or-later) inspired this
// conservative alternative. Join adjacent explicit mip or slice ranges only
// after every original state and lifetime entry has been registered. Never
// change a sync/access mask, move a barrier across a draw or join split halves.
fn extend_range(left: &mut Texture, right: &Texture) -> bool {
    if left.resource != right.resource || left.resource.is_null()
        || left.sync != right.sync || left.sync.iter().any(|s| s & SYNC_SPLIT != 0)
        || left.layout != right.layout || left.access != right.access
        || left.flags != 0 || right.flags != 0
    {
        return false;
    }
    let Some(sub) = adjacent_range(left.sub, right.sub) else { return false };
    left.sub = sub;
    true
}

/// The range that `a` and, right behind it in mips or in slices, `b` cover together (`None`: not one
/// range).
fn adjacent_range(a: [u32; 6], b: [u32; 6]) -> Option<[u32; 6]> {
    if a[4..] != b[4..] || a[5] == 0 {
        return None;
    }
    // A zero mip count encodes a flat subresource index or WHOLE.
    if [a[1], a[3], b[1], b[3]].contains(&0) {
        return None;
    }
    for i in [0, 2] {
        let j = 2 - i;
        if a[j..j+2] != b[j..j+2] || a[i].checked_add(a[i+1]) != Some(b[i]) {
            continue;
        }
        let n = a[i+1].checked_add(b[i+1])?;
        a[i].checked_add(n)?;
        let mut joined = a;
        joined[i+1] = n;
        return Some(joined);
    }
    None
}

/// `CMAC_LAYOUT_JOIN` (on unless `0`): [`Read::state_layouts`].
fn layout_join() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("CMAC_LAYOUT_JOIN").is_ok_and(|v| v.trim() == "0");
        tracing::info!(on, "barriers: the layouts of mips and slices next to each other noted at once (CMAC_LAYOUT_JOIN)");
        on
    })
}

#[test]
fn joined_statements_leave_every_subresource_write_and_scope_as_the_entries_do() {
    // vodka a093b0d's test of `publish_layouts`, on ours; 2026-12-22.
    let entry = |mip, slice, to| Texture {
        sync: [1, 2], access: [1, 4], layout: [1, to], flags: 0,
        resource: std::ptr::dangling_mut::<u8>().cast(), sub: [mip, 1, slice, 1, 0, 1],
    };
    let mut read = Read::default();
    for (at, mip, slice, to, written, terminal) in [
        (0, 0, 0, 2, false, false), (0, 1, 0, 2, true, false), (0, 2, 0, 2, false, true),
        (1, 3, 0, 2, false, false), (1, 3, 0, 2, true, false), (1, 3, 1, 2, false, false),
        (0, 2, 0, 2, false, false), (0, 3, 0, 4, false, false),
    ] {
        read.textures.push(entry(mip, slice, to));
        read.says.push((at, written, terminal));
    }
    read.textures[1].sync[0] = SYNC_NONE;
    let said = |join| {
        let mut out = Vec::new();
        read.state_layouts(join, |at, t, written, terminal| out.push((at, t.sub, t.layout[1], t.sync[0] == SYNC_NONE, written, terminal)));
        out
    };
    let (each, joined) = (said(false), said(true));
    assert_eq!(each.len(), 8);
    assert_eq!(joined.len(), 4);
    assert_eq!(joined[0], (0, [0, 3, 0, 1, 0, 1], 2, true, true, true));
    assert_eq!(joined[1], (1, [3, 1, 0, 2, 0, 1], 2, false, true, false));
    for at in [0, 1] {
        let any = |v: &[(usize, [u32; 6], u32, bool, bool, bool)]| {
            v.iter().filter(|e| e.0 == at).fold([false; 3], |[a, b, c], e| [a | e.3, b | e.4, c | e.5])
        };
        assert_eq!(any(&each), any(&joined));
        for sub in 0..8 {
            let layout = |v: &[(usize, [u32; 6], u32, bool, bool, bool)]| {
                resolve_subresource_layout([4, 2, 1], 0, v.iter().filter(|e| e.0 == at).map(|e| (e.1, e.2)), sub)
            };
            assert_eq!(layout(&each), layout(&joined), "texture {at}, subresource {sub}");
        }
    }
}

fn compact_ranges(textures: &mut Vec<Texture>) {
    // dedup_by passes the later element first and retains the earlier one.
    textures.dedup_by(|later, earlier| extend_range(earlier, later));
}

#[test]
fn adjacent_ranges_preserve_exact_coverage_and_never_erase_a_hazard() {
    let a = Texture {
        sync: [1, 2], access: [1, 4], layout: [1, 2], flags: 0,
        resource: std::ptr::dangling_mut::<u8>().cast(), sub: [0, 1, 0, 1, 0, 1],
    };
    let b = Texture { sub: [1, 2, 0, 1, 0, 1], ..a };
    let c = Texture { sub: [0, 3, 1, 1, 0, 1], ..a };
    let mut v = vec![a, b, c];
    compact_ranges(&mut v);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].sub, [0, 3, 0, 2, 0, 1]);
    for other in [
        a, c, Texture { flags: 1, ..b }, Texture { sub: WHOLE, ..b },
        Texture { sub: [2, 1, 0, 1, 0, 1], ..b }, Texture { sub: [1, 1, 0, 1, 1, 1], ..b },
        Texture { sub: [1, u32::MAX, 0, 1, 0, 1], ..b },
        Texture { access: [0, 4], ..b }, Texture { layout: [1, 3], ..b },
        Texture { resource: std::ptr::null_mut(), ..b },
    ] {
        let mut v = vec![a, other];
        compact_ranges(&mut v);
        assert_eq!(v.len(), 2);
    }
    let split = |t| Texture { sync: [SYNC_SPLIT, 0], ..t };
    let mut v = vec![split(a), split(b)];
    compact_ranges(&mut v);
    assert_eq!(v.len(), 2);
}

/// `list`'s list for one `Barrier` call of the title's or ours, counted on an AMD card (lane
/// idle2-rtbar 2026-12-23: back to back or not, `held::Holder::barrier_call`).
fn counted(list: &HostList) -> &ID3D12GraphicsCommandList7 {
    let list7 = list.list.list7();
    if held::track() {
        holder(list).barrier_call();
    }
    list7
}

/// `list`'s holder, for the marks of what it recorded last (lane idle2-rtbar 2026-12-23: `crate::rt`
/// and `crate::list` on an AMD card). Through `Rec::holding`: the list counts as worked and as
/// holding a barrier, as it does at the barriers each caller records.
pub(crate) fn holder(list: &HostList) -> &held::Holder {
    list.list.holding().0
}

/// One `Barrier` call of the global barriers `globals` and the texture
/// barriers `textures` (not both empty), a group of each kind there is.
fn record(list7: &ID3D12GraphicsCommandList7, globals: &[Global], textures: &[Texture]) {
    let mut groups = [D3D12_BARRIER_GROUP::default(), D3D12_BARRIER_GROUP::default()];
    let mut count = 0;
    if !globals.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_GLOBAL,
            NumBarriers: globals.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: globals.as_ptr().cast() },
        };
        count += 1;
    }
    if !textures.is_empty() {
        groups[count] = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_TEXTURE,
            NumBarriers: textures.len() as u32,
            Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: textures.as_ptr().cast() },
        };
        count += 1;
    }
    // SAFETY: an open list; `Global` has `D3D12_GLOBAL_BARRIER`'s layout
    // and `Texture` `D3D12_TEXTURE_BARRIER`'s, the barriers outlive the
    // call, and the textures they borrow are held by the caller.
    unsafe { list7.Barrier(&groups[..count]) };
}

/// A title call `(count, groups)` on `list`: read, and recorded as one
/// `Barrier` call of its buffer entries as global barriers (those
/// ordering execute-indirect widened for the clamp's read,
/// [`Read::widen`]) and its texture entries as texture barriers (nothing
/// when no entry is left), with the copies of depth textures' twins ahead
/// of and behind it ([`Read::twins`]). The list is told what the entries
/// say of each texture (`HostList::stated`). Whether an entry orders
/// execute-indirect after it.
///
/// 2026-12-22. With `CMAC_DEEP_BARRIERS` and `hold`, the call is held until
/// the list's next command, joined to those before it (`held`). `hold` is for
/// a call of the title's own alone: a pass of ours may have the list's pointer
/// in hand, which records nothing of what is held.
pub(crate) fn title_groups(list: &HostList, count: u32, groups: *const u8, hold: held::Hold) -> bool {
    thread_local! {
        static READ: std::cell::RefCell<Read> = Default::default();
    }
    READ.with_borrow_mut(|read| {
        // SAFETY: a plain query on a live list.
        read.direct = unsafe { list.list.raw().GetType() } == windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE_DIRECT;
        self::read(count, groups, read);
        read.widen();
        read.host_access();
        read.coalesce_globals();
        // Cut plan X9a, `CMAC_AMD_GLOBAL_UAV_AFTER` (AMD): unordered access after too, where the
        // entry goes from unordered access to shader reads alone ([`uav_after`]).
        if crate::barriercut::uav_after_on() {
            let widened = widen_uav_after(&mut read.kept);
            crate::barriercut::note_uav_after(widened, read.kept.len());
        }
        // (np-narrow, `CMAC_AMD_TWIN_GLOBAL_NARROW` on AMD: the globals and texture barriers as the
        // host is given them, kept for a Close that fails; off, one load and nothing kept.)
        list.close_globals().note(crate::amd_speed::barrier_tally::close_fail::on(), &read.kept, &read.kept_twin, &read.textures);
        // 2026-12-22, `CMAC_CARRIERS` (`crate::host::carrying`). Such a call is recorded at once,
        // as it would be with its entry that waits for nothing (`held`'s `alone`).
        let hold = if list.follows_another() && read.wait_for_carried(list) { held::Hold::No } else { hold };
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            let recorded = if read.kept.is_empty() && read.textures.is_empty() {
                "nothing recorded".to_owned()
            } else {
                format!(
                    "one Barrier call of {} global and {} texture barriers ({} twins given their depth textures, {} depth textures their twins)",
                    read.kept.len(),
                    read.textures.len(),
                    read.twins.iter().filter(|t| t.0).count(),
                    read.twins.iter().filter(|t| !t.0).count(),
                )
            };
            describe(count, groups, read, &recorded)
        });
        #[cfg(feature = "diagnostics")]
        stated(list, read);
        // `CMAC_ASYNC_COMPUTE=report`: on a title list of the compute kind,
        // the barriers as the host is given them are counted by what a true
        // compute queue could not take (`crate::computecheck`, 2026-12-10).
        // Nothing is counted, and nothing here is changed, otherwise.
        if crate::computecheck::on() {
            crate::computecheck::call(read.twins.len());
            for texture in &read.textures {
                crate::computecheck::texture(texture.sync, texture.access, texture.layout);
            }
            for global in &read.kept {
                crate::computecheck::global(global.sync, global.access);
            }
        }
        // From LarpCity (larpcity/larp, GPL-3.0-or-later) #3330 (3bd694ac): each entry also says
        // whether its texture ends the submit scope (SyncAfter NONE), for the host's scope cuts
        // (2026-12-11, round 5 upstream sync).
        read.state_layouts(layout_join(), |at, texture, written, terminal| {
            list.stated(&read.copies[at], texture, written, terminal);
        });
        // (Speed plan p04-s3, CMAC_AMD_TWIN_OUT_SKIP on AMD: a slot's depth texture told what the
        // call's entries do to it, ahead of the copies out; a copy out owed recorded ahead of the
        // call's barriers. Nothing is kept while no slot is active.)
        if !read.out_skip.is_empty() {
            for late in read.out_skip_entries(list) {
                list.twin_out_late(late);
            }
        }
        for (_, at, twin, sub) in read.twins.iter().filter(|t| !t.0) {
            list.twin_out(&read.copies[*at], twin, *sub);
        }
        // L-K6 (a), `CMAC_AMD_TWIN_CLEAN`: behind the copies out (which set the list's marks)
        // and ahead of the copies in (which ask them), what the call's entries do to them.
        if list.twin_marked() {
            for &depth in &read.twin_layouts {
                list.twin_layout(depth);
            }
            for &member in &read.pool_taken {
                list.twin_aliased(Some(member));
            }
        }
        // (Speed plan p04-a1, CMAC_AMD_TWIN_IN_SKIP on AMD: behind the copies out, the list's held
        // copies into depth twins recorded ahead of this call's barriers.)
        for due in crate::amd_speed::twin_frame::twin_skip::at_barrier(list as *const HostList as usize) {
            list.twin_in_late(due);
        }
        if !(read.kept.is_empty() && read.textures.is_empty()) {
            // (Lane idle2-rtbar: what parts a ray-tracing call's builds from the next call.)
            if held::track() {
                holder(list).title_barrier_coming();
            }
            if !read.kept.is_empty() {
                list.noted_barrier();
            }
            #[cfg(feature = "diagnostics")]
            crate::passes::by(stats::SITE_TITLE);
            // From LarpCity (larpcity/larp, GPL-3.0) #6271 3f516a155: zeros for pooled textures the title
            // discards for its shaders to read or write (`CMAC_DISCARD_ZEROS`, 2026-12-12, round 8).
            if read.zeroed.is_empty() && read.copied.is_empty() {
                // (sc-gpu-08 step 1, `CMAC_AMD_TERMINAL_KEEP`, AMD only: the kept terminal entries,
                // where the call copies no twin and is recorded at once; ahead of the range join.)
                if read.keep_terminal {
                    use crate::amd_speed::barrier_tally::terminal_keep;
                    let held_back = hold == held::Hold::Yes && read.twins.is_empty() && held::deep();
                    let call = terminal_keep::call_for(
                        !read.twins.is_empty(),
                        !held_back,
                        crate::cutdiag::on(),
                        terminal_keep::HOOKS_APPLIED,
                    );
                    terminal_keep::apply(list.id(), &mut read.textures, &read.terminal_keeps, call);
                }
                // 2026-12-15: keep index-sensitive clear, copy and twin paths intact.
                if read.textures.len() > 1 && read.twins.is_empty() && crate::rev5::ranges() {
                    let before = read.textures.len();
                    compact_ranges(&mut read.textures);
                    crate::rev5::barriers(before, read.textures.len());
                }
                if hold == held::Hold::Yes && read.twins.is_empty() && held::deep() {
                    let (holder, list7) = list.list.holding();
                    holder.title(list7, read.direct, &read.kept, &mut read.textures);
                } else {
                    let sampled = barrier_class::before(list, barrier_class::Kind::Title);
                    record(counted(list), &read.kept, &read.textures);
                    barrier_class::after(list, sampled);
                }
            } else {
                crate::amd_speed::barrier_tally::terminal_keep::not_recorded_at_once(read.keep_terminal, read.terminal_keeps.len());
                zero_textures(list, read);
            }
            #[cfg(feature = "diagnostics")]
            recorded(list, stats::SITE_TITLE);
        }
        for (_, at, twin, sub) in read.twins.iter().filter(|t| t.0) {
            list.twin_in(&read.copies[*at], twin, *sub);
        }
        // (The list holds the textures from here: `HostList::stated`.)
        read.textures.clear();
        read.copies.clear();
        read.twins.clear();
        read.twin_layouts.clear();
        read.pool_taken.clear();
        read.terminal_keeps.clear();
        read.orders_indirect
    })
}

// (`SYNC_RENDER_TARGET` is this file's own, above; LarpCity #6271's copy of it is left out, 2026-12-12.)

/// `CMAC_DISCARD_ZEROS=1` (off unless set): pooled textures the title takes
/// out of the undefined layout with the discard flag, for its shaders to read
/// or write, are given zeros first (a clear of a render target, or copies of
/// zeros), so they do not show what another member of the alias pool left
/// there (green and red fringes on the water, on cards under a 10 GB budget
/// where the pool is shared). From LarpCity (larpcity/larp, GPL-3.0) #6271
/// 3f516a155 (aptenstudio and others, issue #5320), on there; off here since
/// it changes what the picture shows (the user's picture rule, 2026-12-12,
/// round 8). Players who see such fringes can turn it on.
fn discard_zeros_on() -> bool {
    // (On in tests: LarpCity's hardware test of the zeros runs as it was written.)
    if cfg!(test) {
        return true;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on("CMAC_DISCARD_ZEROS");
        if on {
            tracing::info!("pooled textures the title discards for its shaders are given zeros (CMAC_DISCARD_ZEROS)");
        }
        on
    })
}
const ACCESS_RENDER_TARGET: u32 = 0x8;

// From LarpCity (larpcity/larp, GPL-3.0) #6271 3f516a155 (aptenstudio and others, issues #5320 and #6070):
// which pooled textures are given zeros and how, recorded around the title's batch; only while
// CMAC_DISCARD_ZEROS is on (2026-12-12, round 8).
/// What becomes of a texture in the alias pool's heap
/// (`crate::poolheap::pooled`) at a title entry that takes it into use out
/// of the undefined layout ([`taken`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Taken {
    /// Given zeros, by a clear of it as a render target.
    Cleared,
    /// Given zeros, by a copy: one that shaders write and that is no render
    /// target.
    Copied,
    // Left as it is, holding what shares its memory, and counted
    // ([`note_taken`]).
    /// Discarded into a layout only draws, clears, copies or resolves
    /// write it in.
    Written,
    /// With no discard flag.
    Kept,
    /// Of several samples.
    Samples,
    /// A depth texture, a render target of a typeless format (no view of it
    /// clears it, and D3D12 takes only a copy of a whole subresource as a
    /// target's initialisation, not [`copy_zeros`]' parts), or one that
    /// neither draws nor shaders write.
    Other,
}

/// What becomes of a pooled texture of resource flags `made`, `format` and
/// `samples` at a title entry of `layout` (before and after) and `flags`;
/// `None` where the entry does not take it into use.
///
/// The title discards textures straight into a layout its shaders read,
/// or read and write, and then reads texels it has not written (the Series
/// S profile's focus view samples two 1920x1080 targets so every frame; its
/// water reads a target a compute shader wrote part of): the console's
/// discard of a compressed target leaves its metadata saying cleared, and
/// the reads give zero. The host's discard leaves the memory as it is, here
/// other members' last writes: the focus view drew them as green and yellow
/// blocks, the water as fringes. A texture of memory of its own came out
/// right only because nothing else wrote that memory. So such a texture is
/// given zeros on the host instead.
fn taken(
    layout: [u32; 2],
    flags: u32,
    made: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAGS,
    format: u32,
    samples: u32,
) -> Option<Taken> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
    if layout[0] != LAYOUT_UNDEFINED || layout[1] == LAYOUT_UNDEFINED {
        return None;
    }
    let unordered = matches!(layout[1], LAYOUT_UNORDERED_ACCESS | LAYOUT_DIRECT_UNORDERED_ACCESS);
    let target = made.contains(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
    Some(if flags & 1 == 0 {
        Taken::Kept
    } else if written_layout(layout[1]) && !unordered {
        Taken::Written
    } else if samples > 1 {
        Taken::Samples
    } else if target && !typeless(format) {
        Taken::Cleared
    } else if !target && made.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {
        Taken::Copied
    } else {
        Taken::Other
    })
}

/// Counts what became of pooled textures taken into use, and says the
/// counts once, some way into play: what is left as it is then names what a
/// picture still wrong with the pool shared may come from. Once the line is
/// said nothing is counted: a load, and no write to the shared counters.
fn note_taken(taken: Taken) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    /// A few hundred a frame: about half a minute.
    const SAID_AT: u64 = 1 << 17;
    static SEEN: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
    static ALL: AtomicU64 = AtomicU64::new(0);
    if ALL.load(Relaxed) >= SAID_AT {
        return;
    }
    SEEN[taken as usize].fetch_add(1, Relaxed);
    if ALL.fetch_add(1, Relaxed) + 1 == SAID_AT {
        let n = |taken: Taken| SEEN[taken as usize].load(Relaxed);
        tracing::info!(
            "alias pool: of the first {SAID_AT} times the title took a texture that shares memory into use, {} were given \
             zeros by a clear and {} by a copy; left holding what shares their memory: {} discarded to be drawn, cleared or \
             copied into, {} with no discard, {} of several samples, {} depth textures, typeless targets and others (said once)",
            n(Taken::Cleared),
            n(Taken::Copied),
            n(Taken::Written),
            n(Taken::Kept),
            n(Taken::Samples),
            n(Taken::Other),
        );
    }
}

/// A typeless format (`DXGI_FORMAT_*_TYPELESS`), which a render target view
/// cannot be made in.
pub(crate) fn typeless(format: u32) -> bool {
    matches!(format, 1 | 5 | 9 | 15 | 19 | 23 | 27 | 33 | 39 | 44 | 48 | 53 | 60 | 70 | 73 | 76 | 79 | 82 | 90 | 92 | 94 | 97)
}

/// The batches [`zero_textures`] records: the call's entries with each
/// picked entry (one per resource and subresource range) sent to
/// RENDER_TARGET in place, the clears' entries, and the transitions back.
///
/// A picked entry's own later entries in the same call naming the same
/// resource and range are dropped from the first batch: the resource is
/// in RENDER_TARGET then, not in the layout the picked entry named, so
/// recording them there would transition it out of RENDER_TARGET before
/// the clear (and from a layout it is not in). They collapse into the
/// picked entry: cleared once in RENDER_TARGET, then restored straight
/// to the last such entry's layout — the layout the title's chain ends
/// in.
///
/// An entry of the same resource, earlier or later, whose range overlaps
/// the picked entry's without being equal to it leaves the batch as the
/// title stated, with no clear ([`ranges_overlap`]): recording it against
/// the resource the clear has put in RENDER_TARGET would name a state it
/// is no longer in, and its own after layout could move the overlapping
/// part out of RENDER_TARGET before the clear. The check is symmetric, so
/// when both overlapping entries are picked neither is injected and the
/// whole conflicting set stands as the title stated it.
fn zeroed_batch(textures: &[Texture], zeroed: &[usize], scratch: &mut BatchScratch) {
    scratch.split(textures.len(), zeroed.len());
    for &i in zeroed {
        let t = textures[i];
        if scratch.cleared.iter().any(|&c| textures[c].resource == t.resource && textures[c].sub == t.sub) {
            continue;
        }
        // Where the chain ends is where the restore lands.
        let Some(last) = chain_end(textures, i) else { continue };
        scratch.cleared.push(i);
        let fin = textures[last];
        scratch.then.push(Texture {
            sync: [SYNC_RENDER_TARGET, fin.sync[1]],
            access: [ACCESS_RENDER_TARGET, fin.access[1]],
            layout: [LAYOUT_RENDER_TARGET, fin.layout[1]],
            resource: t.resource,
            sub: t.sub,
            flags: 0,
        });
        for j in i + 1..=last {
            if textures[j].resource == t.resource && textures[j].sub == t.sub {
                scratch.dropped[j] = true;
            }
        }
    }
    for (idx, t) in textures.iter().enumerate() {
        if scratch.dropped[idx] {
            continue;
        }
        let mut e = *t;
        if scratch.cleared.contains(&idx) {
            e.layout[1] = LAYOUT_RENDER_TARGET;
            e.access[1] = ACCESS_RENDER_TARGET;
            e.sync[1] = SYNC_RENDER_TARGET;
        }
        scratch.first.push(e);
    }
}

/// [`zeroed_batch`]'s working storage, kept per thread across calls
/// ([`BatchScratch`]): each call clears what the last left and reuses the
/// capacity, so no call allocates.
struct BatchScratch {
    cleared: Vec<usize>,
    dropped: Vec<bool>,
    then: Vec<Texture>,
    first: Vec<Texture>,
}

impl BatchScratch {
    fn new() -> Self {
        BatchScratch { cleared: Vec::new(), dropped: Vec::new(), then: Vec::new(), first: Vec::new() }
    }

    /// Clears the buffers and sizes them for this call: `dropped` one flag
    /// per entry, `then` room for the `zeroed` picks, `cleared` and `first`
    /// empty. [`zeroed_batch`] fills them through `scratch`.
    fn split(&mut self, textures: usize, zeroed: usize) {
        self.cleared.clear();
        self.dropped.clear();
        self.dropped.resize(textures, false);
        self.then.clear();
        self.then.reserve(zeroed);
        self.first.clear();
        self.first.reserve(textures);
    }
}

/// The last of the call's entries of picked entry `i`'s resource and range:
/// its layout is the one the title's chain ends in, so the one zeros given
/// at `i` must leave the texture in. `None` where the texture is given none
/// and the entries stand as the title stated them: another entry's range
/// overlaps the picked one without being equal to it ([`zeroed_batch`]), or
/// the chain ends in the undefined layout. There the call has let the
/// texture go, and may have taken another that shares its memory into use:
/// zeros written behind the call would land in that one.
fn chain_end(textures: &[Texture], i: usize) -> Option<usize> {
    let t = textures[i];
    let of = |e: &Texture| e.resource == t.resource;
    if textures.iter().any(|e| of(e) && e.sub != t.sub && ranges_overlap(t.sub, e.sub)) {
        return None;
    }
    let last = textures.iter().rposition(|e| of(e) && e.sub == t.sub)?;
    (textures[last].layout[1] != LAYOUT_UNDEFINED).then_some(last)
}

/// The barriers around the copies of zeros into the entries `copied`,
/// recorded behind the title's own batch: out of the layout that batch
/// leaves each texture in ([`chain_end`]) to where a copy writes it, and
/// back, one pair per resource and range. The title's entry stands as it
/// is, so its discard has made the texture's metadata valid before copies
/// that each write a part of it ([`zero_boxes`]). The first waits for
/// everything: what used the memory last may be any member of the pool.
fn copied_batch(textures: &[Texture], copied: &[usize]) -> (Vec<Texture>, Vec<Texture>) {
    let (mut there, mut back) = (Vec::<Texture>::new(), Vec::new());
    for &i in copied {
        let Some(last) = chain_end(textures, i) else { continue };
        let t = textures[last];
        if there.iter().any(|e| e.resource == t.resource && e.sub == t.sub) {
            continue;
        }
        there.push(Texture {
            sync: [SYNC_ALL, SYNC_COPY],
            access: [t.access[1], ACCESS_COPY_DEST],
            layout: [t.layout[1], LAYOUT_COPY_DEST],
            flags: 0,
            ..t
        });
        back.push(Texture {
            sync: [SYNC_COPY, t.sync[1]],
            access: [ACCESS_COPY_DEST, t.access[1]],
            layout: [LAYOUT_COPY_DEST, t.layout[1]],
            flags: 0,
            ..t
        });
    }
    (there, back)
}

/// A picked entry that waits for nothing (the title waits for the memory's
/// last use elsewhere, or not at all) waits for everything ahead of it:
/// the zeros are a write the title does not know of, and must not run
/// before the member that had the memory is done with it.
fn wait_for_the_memory(entry: &mut Texture) {
    if entry.sync[0] == SYNC_NONE {
        entry.sync[0] = SYNC_ALL;
    }
}

/// Whether two entries' subresource ranges of one resource can name a
/// subresource in common: the whole range meets every range; the single
/// form names one index and ignores the rest of its array
/// ([`subresource_in_range`]), so two singles meet when their indices are
/// equal; a single index cannot be placed against a range of mips and
/// slices without the texture's mip count, so it is always taken to meet
/// it; two ranges meet where their mip spans and slice spans cross.
/// Planes are not told apart (a clear takes plane 0 of each mip and slice
/// it names), so ranges differing only in planes are taken to meet.
fn ranges_overlap(a: [u32; 6], b: [u32; 6]) -> bool {
    if a == b {
        return true;
    }
    if a[0] == ALL_SUBRESOURCES || b[0] == ALL_SUBRESOURCES {
        return true;
    }
    let a_single = a[1] == 0;
    let b_single = b[1] == 0;
    if a_single && b_single {
        return a[0] == b[0];
    }
    if a_single || b_single {
        return true;
    }
    a[0] < b[0].saturating_add(b[1])
        && b[0] < a[0].saturating_add(a[1])
        && a[2] < b[2].saturating_add(b[3].max(1))
        && b[2] < a[2].saturating_add(a[3].max(1))
}

/// Records the call's barriers with the entries to clear ([`taken`]) sent to
/// RENDER_TARGET, clears what those name to zero, and takes them on to the
/// layout the title named (see [`zeroed_batch`] for a resource the call
/// names again after a picked entry); and behind them copies zeros into the
/// textures that cannot be cleared so ([`copied_batch`]). The clears' view slots are reserved
/// before any barrier is recorded: when they cannot be, the title's own
/// batch is recorded with nothing cleared and nothing restored, never a
/// transition through RENDER_TARGET as though the clear had happened
/// ([`zero_plan`]).
fn zero_textures(list: &HostList, read: &mut Read) {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    // One-time notices. Each flag is read before it is taken, so once set the
    // steady path only reads the flag — no shared cache-line write per call —
    // and the first event takes it, so each line is said exactly once.
    static SAID: AtomicBool = AtomicBool::new(false);
    static SKIPPED: AtomicBool = AtomicBool::new(false);
    for &i in read.zeroed.iter().chain(&read.copied) {
        wait_for_the_memory(&mut read.textures[i]);
    }
    // The most one clear of the picked entries takes, from each one's
    // texture: one reservation of this thread's view heap covers every
    // clear of the call ([`reserve_views`], [`clear_range`]).
    let needed = cleared_slots(&read.textures, &read.zeroed);
    // The batches live in this thread's scratch across calls: no call
    // allocates for its clears, the largest a call has needed is kept
    // ([`BatchScratch`]). A call that copies zeros makes those two batches
    // anew ([`copied_batch`]).
    SCRATCH.with(|scratch| {
        let mut scratch = scratch.borrow_mut();
        let scratch = scratch.get_or_insert_with(BatchScratch::new);
        let planned = zero_plan(&read.textures, &read.zeroed, needed, reserve_views, scratch);
        // Said once, and the flag is only read on the steady path: once it
        // is set, no write touches the shared cache line per call.
        if planned.is_none() && !SKIPPED.load(Relaxed) {
            SKIPPED.store(true, Relaxed);
            tracing::warn!("alias pool: render target clears skipped, the view heap could not be grown (said once)");
        }
        // A failed plan leaves the title's own batch standing (nothing
        // cleared, nothing restored): `read.textures` is recorded as it is,
        // no clone. A planned one records the scratch's rewritten entries.
        let first: &[Texture] = if planned.is_some() { &scratch.first } else { &read.textures };
        record(counted(list), &read.kept, first);
        for &i in &scratch.cleared {
            let t = &read.textures[i];
            // SAFETY: the texture is borrowed from `read.copies`, live for the call.
            let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&t.resource) }) else { continue };
            clear_range(list.list.list7(), texture, t.sub);
        }
        // (Behind the title's batch and the clears, whose textures are others.)
        if !read.copied.is_empty()
            && let Some(zeros) = zero_texels()
        {
            let (there, back) = copied_batch(&read.textures, &read.copied);
            if !there.is_empty() {
                record(counted(list), &[], &there);
                for t in &there {
                    // SAFETY: as above.
                    let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&t.resource) }) else { continue };
                    copy_zeros(list.list.list7(), texture, t.sub, zeros);
                }
                scratch.then.extend(back);
            }
        }
        if !scratch.then.is_empty() {
            record(counted(list), &[], &scratch.then);
        }
        // Said once, and only when a clear was really recorded: a plan
        // with nothing picked (every candidate rejected) clears nothing.
        // The flag is only read on the steady path: once set, no write
        // touches the shared cache line per call.
        if !scratch.cleared.is_empty() && !SAID.load(Relaxed) {
            SAID.store(true, Relaxed);
            tracing::info!(
                "alias pool: a render target the title takes into use for its shaders with discard is cleared to zero, as the \
                 console's discard leaves it (said once)"
            );
        }
    });
}

// This thread's scratch for [`zeroed_batch`], kept across calls and grown
// to the largest a call has needed: the batches are cleared and reused, so
// a call on the recording thread's barrier path allocates nothing.
thread_local! {
    static SCRATCH: std::cell::RefCell<Option<BatchScratch>> = const { std::cell::RefCell::new(None) };
}

/// The bytes of [`zero_texels`].
const ZERO_TEXELS: u64 = 8 << 20;

/// [`ZERO_TEXELS`] bytes of zeros in the card's memory, the source of
/// [`copy_zeros`]: a committed buffer as the system made it, which nothing
/// writes. Made at the first call, for the run.
fn zero_texels() -> Option<&'static ID3D12Resource> {
    static ZEROS: std::sync::OnceLock<Option<ID3D12Resource>> = std::sync::OnceLock::new();
    ZEROS
        .get_or_init(|| {
            let zeros = crate::host::host()?.uav_buffer(crate::hostmem::Pool::Copies, ZERO_TEXELS)?;
            crate::host::name(&zeros, || "zeros for the alias pool's textures".to_owned());
            Some(zeros)
        })
        .as_ref()
}

/// The boxes `[y, z, height, depth]` in which a subresource of `height`
/// rows of `pitch` bytes and `depth` slices is filled from a buffer of
/// [`ZERO_TEXELS`] bytes: whole slices, as many as it holds, or rows of one
/// slice. (A 3840x2160 texture of 8 bytes a texel is 63 MB: a buffer as
/// large would take memory from the card the pool is shared to save.)
fn zero_boxes(height: u32, depth: u32, pitch: u32) -> impl Iterator<Item = [u32; 4]> {
    let slice = u64::from(height) * u64::from(pitch);
    let (rows, slices) = if slice <= ZERO_TEXELS {
        (height, ZERO_TEXELS / slice.max(1))
    } else {
        ((ZERO_TEXELS / u64::from(pitch)) as u32, 1)
    };
    (0..depth)
        .step_by(slices as usize)
        .flat_map(move |z| (0..height).step_by(rows as usize).map(move |y| [y, z, rows.min(height - y), depth.min(z + slices as u32) - z]))
}

/// Copies zeros from `zeros` ([`zero_texels`]) into subresource range `sub`
/// (a [`Texture::sub`]) of colour texture `texture`, in COPY_DEST.
fn copy_zeros(list: &ID3D12GraphicsCommandList7, texture: &ID3D12Resource, sub: [u32; 6], zeros: &ID3D12Resource) {
    use windows::Win32::Graphics::Direct3D12::*;
    let Some(host) = crate::host::host() else { return };
    // SAFETY: a plain query on a live resource.
    let desc = unsafe { texture.GetDesc() };
    let mips = u32::from(desc.MipLevels).max(1);
    let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize).max(1) };
    let (mip_range, slice_range) = clear_ranges(mips, slices, sub);
    for index in slice_range.flat_map(|slice| mip_range.clone().map(move |mip| mip + slice * mips)) {
        let mut whole = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        // SAFETY: a plain query of the device for one subresource.
        unsafe { host.device.GetCopyableFootprints(&desc, index, 1, 0, Some(&mut whole), None, None, None) };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: index },
        };
        for [y, z, height, depth] in zero_boxes(whole.Footprint.Height, whole.Footprint.Depth, whole.Footprint.RowPitch) {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(zeros) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Height: height, Depth: depth, ..whole.Footprint },
                    },
                },
            };
            // SAFETY: an open list, a live texture the list holds
            // (`HostList::stated`) and a buffer that is never let go.
            unsafe { list.CopyTextureRegion(&to, 0, y, z, &from, None) };
        }
    }
}

/// The batches [`zero_textures`] records: [`zeroed_batch`] of the call's
/// entries when the clears' `needed` view slots can be reserved, or `None`
/// when they cannot — then the title's own batch is recorded with nothing
/// cleared and nothing restored, never a transition through RENDER_TARGET
/// as though the clear had happened. Nothing to reserve (`needed` zero):
/// the injection stands without a reservation. The batches live in
/// `scratch`, reused across calls.
fn zero_plan(
    textures: &[Texture],
    zeroed: &[usize],
    needed: usize,
    reserve: impl FnOnce(usize) -> Result<(), ()>,
    scratch: &mut BatchScratch,
) -> Option<()> {
    if needed > 0 && reserve(needed).is_err() {
        // The caller records the title's own batch; the scratch's buffers
        // must not carry the last call's clears or restores into it.
        scratch.cleared.clear();
        scratch.then.clear();
        scratch.first.clear();
        return None;
    }
    zeroed_batch(textures, zeroed, scratch);
    Some(())
}

/// The render target view slots the most one of the clears of `zeroed`
/// takes: each picked entry's range cut to its texture's mips and slices,
/// as [`clear_range`] clears it. Entries the batch leaves (deduped, or
/// left as the title stated) are counted as well: the reservation is the
/// most a clear of the call could take.
fn cleared_slots(textures: &[Texture], zeroed: &[usize]) -> usize {
    use windows::Win32::Graphics::Direct3D12::*;
    let mut needed = 0usize;
    for &i in zeroed {
        // SAFETY: the texture is borrowed from `read.copies`, live for the call.
        let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&textures[i].resource) }) else { continue };
        // SAFETY: a plain query on a live resource.
        let desc = unsafe { texture.GetDesc() };
        let mips = u32::from(desc.MipLevels).max(1);
        let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
            1
        } else {
            u32::from(desc.DepthOrArraySize).max(1)
        };
        let (mip_range, slice_range) = clear_ranges(mips, slices, textures[i].sub);
        needed = needed.max(mip_range.len() * slice_range.len());
    }
    needed
}

/// Grows this thread's render target view heap to `capacity` slots, as the
/// clears of a call take them ([`RTV_VIEWS`], [`clear_range`]). Fails when
/// the host has no device or the heap cannot be made.
fn reserve_views(capacity: usize) -> Result<(), ()> {
    use windows::Win32::Graphics::Direct3D12::*;
    let Some(host) = crate::host::host() else { return Err(()) };
    RTV_VIEWS.with(|views| {
        let mut views = views.borrow_mut();
        if views.as_ref().is_none_or(|(_, held)| *held < capacity as u32) {
            // SAFETY: a plain creation on our device.
            let made = unsafe {
                host.device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: capacity.max(16) as u32,
                    ..Default::default()
                })
            };
            let Ok(made) = made else { return Err(()) };
            *views = Some((made, capacity.max(16) as u32));
        }
        Ok(())
    })
}

// This thread's render target view heap for the clears of a call
// ([`clear_range`]), grown to the most a call has needed
// ([`reserve_views`]). (A clear's view is read when the clear is
// recorded, as for every non-shader-visible view, so the slots are free
// again once the call returns.)
thread_local! {
    static RTV_VIEWS: std::cell::RefCell<Option<(ID3D12DescriptorHeap, u32)>> = const { std::cell::RefCell::new(None) };
}

/// The kind of render target view a clear's view of a texture takes:
/// every texture dimension the allocator places a render target in (its
/// `d3d12ma` resource classes) has one, so no pooled target's clear is
/// silently skipped. `array`: more than one array slice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RtvKind {
    Texture1D,
    Texture1DArray,
    Texture2D,
    Texture2DArray,
    Texture3D,
}

/// The [`RtvKind`] of a texture of `dimension`, which has more than one
/// array slice: none for a buffer, which is no render target.
fn rtv_kind(dimension: D3D12_RESOURCE_DIMENSION, array: bool) -> Option<RtvKind> {
    use windows::Win32::Graphics::Direct3D12::*;
    match dimension {
        D3D12_RESOURCE_DIMENSION_TEXTURE1D => Some(if array { RtvKind::Texture1DArray } else { RtvKind::Texture1D }),
        D3D12_RESOURCE_DIMENSION_TEXTURE2D => Some(if array { RtvKind::Texture2DArray } else { RtvKind::Texture2D }),
        D3D12_RESOURCE_DIMENSION_TEXTURE3D => Some(RtvKind::Texture3D),
        _ => None,
    }
}

/// Clears subresource range `sub` (a [`Texture::sub`]) of render target
/// `texture`, in RENDER_TARGET, to zero.
fn clear_range(list: &ID3D12GraphicsCommandList7, texture: &ID3D12Resource, sub: [u32; 6]) {
    use windows::Win32::Graphics::Direct3D12::*;
    // SAFETY: a plain query on a live resource.
    let desc = unsafe { texture.GetDesc() };
    let mips = u32::from(desc.MipLevels).max(1);
    let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize).max(1) };
    let (mip_range, slice_range) = clear_ranges(mips, slices, sub);
    let count = mip_range.len() as u32 * slice_range.len() as u32;
    if count == 0 {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    RTV_VIEWS.with(|views| {
        let held = views.borrow();
        let Some((heap, _)) = held.as_ref() else { return };
        // SAFETY: plain queries of a live heap and device.
        let (start, step) = unsafe {
            (heap.GetCPUDescriptorHandleForHeapStart(), host.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV))
        };
        let mut slot = 0usize;
        for mip in mip_range {
            for slice in slice_range.clone() {
                let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + slot * step as usize };
                slot += 1;
                let mut view = D3D12_RENDER_TARGET_VIEW_DESC { Format: desc.Format, ..Default::default() };
                match rtv_kind(desc.Dimension, desc.DepthOrArraySize > 1) {
                    Some(RtvKind::Texture3D) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE3D;
                        view.Anonymous.Texture3D = D3D12_TEX3D_RTV { MipSlice: mip, FirstWSlice: 0, WSize: u32::MAX };
                    }
                    Some(RtvKind::Texture2DArray) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2DARRAY;
                        view.Anonymous.Texture2DArray =
                            D3D12_TEX2D_ARRAY_RTV { MipSlice: mip, FirstArraySlice: slice, ArraySize: 1, PlaneSlice: 0 };
                    }
                    Some(RtvKind::Texture2D) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
                        view.Anonymous.Texture2D = D3D12_TEX2D_RTV { MipSlice: mip, PlaneSlice: 0 };
                    }
                    Some(RtvKind::Texture1DArray) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE1DARRAY;
                        view.Anonymous.Texture1DArray = D3D12_TEX1D_ARRAY_RTV { MipSlice: mip, FirstArraySlice: slice, ArraySize: 1 };
                    }
                    Some(RtvKind::Texture1D) => {
                        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE1D;
                        view.Anonymous.Texture1D = D3D12_TEX1D_RTV { MipSlice: mip };
                    }
                    None => return,
                }
                // SAFETY: a slot of our heap no other clear of this call
                // uses, a live resource and a view of a subresource it has.
                unsafe {
                    host.device.CreateRenderTargetView(texture, Some(&view), handle);
                    list.ClearRenderTargetView(handle, &[0.0; 4], None);
                }
            }
        }
    });
}

/// The mips and slices [`clear_range`] clears for a barrier's subresource
/// range `sub` of a texture of `mips` levels and `slices` slices: all, one
/// subresource by index (`sub[1] == 0`), or a range of each, cut to the
/// texture's.
fn clear_ranges(mips: u32, slices: u32, sub: [u32; 6]) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    if sub[0] == ALL_SUBRESOURCES {
        (0..mips, 0..slices)
    } else if sub[1] == 0 {
        let (mip, slice) = (sub[0] % mips, (sub[0] / mips) % slices);
        (mip..mip + 1, slice..slice + 1)
    } else {
        // (A count may be `u32::MAX`, all that remain: as `twin_copy_indices`.)
        (sub[0]..sub[0].saturating_add(sub[1]).min(mips), sub[2]..sub[2].saturating_add(sub[3].max(1)).min(slices))
    }
}

/// A legacy transition of the title's (`ResourceBarrier`) of title texture
/// `resource` from state `before` to `after`, of one subresource or all
/// (`u32::MAX`): the texture barrier between the layouts the specification
/// gives the two states, with every access either holds, recorded as a
/// title entry is ([`title_groups`]). A title texture is driven by
/// enhanced barriers alone.
pub(crate) fn title_transition(list: &HostList, resource: usize, subresource: u32, before: u32, after: u32) {
    title_transition_of(list, resource, subresource, before, after, held::Hold::No);
}

/// [`title_transition`] for a legacy barrier of the title's own, which may be
/// held as its other barrier calls are ([`title_groups`]; 2026-12-22).
pub(crate) fn title_transition_of(list: &HostList, resource: usize, subresource: u32, before: u32, after: u32, hold: held::Hold) {
    let record = TextureRecord {
        sync: [SYNC_ALL, SYNC_ALL],
        access: [ACCESS_COMMON, ACCESS_COMMON],
        layout: [state_layout(before), state_layout(after)],
        resource,
        sub: [subresource, 0, 0, 0, 0, 0],
        flags: 0,
        _pad: 0,
    };
    let group = Group { kind: GROUP_TEXTURE, count: 1, records: std::ptr::from_ref(&record).cast() };
    title_groups(list, 1, std::ptr::from_ref(&group).cast(), hold);
}

/// The title's wait for earlier work (pipeline sync 0x420) on `list`: a
/// global barrier ALL / COMMON to ALL / COMMON.
pub(crate) fn sync_wait(list: &HostList) {
    list.noted_barrier();
    #[cfg(feature = "diagnostics")]
    crate::passes::by(stats::SITE_SYNC);
    let sampled = barrier_class::before(list, barrier_class::Kind::Title);
    record(counted(list), &[FULL], &[]);
    barrier_class::after(list, sampled);
    #[cfg(feature = "diagnostics")]
    recorded(list, stats::SITE_SYNC);
}

/// The title's wait for earlier work as [`sync_wait`] records it, into
/// `list`, a list of ours; the error of its cast to
/// `ID3D12GraphicsCommandList7` if that fails (the host device's lists
/// have the interface, `crate::host` `enhanced_barriers`).
pub(crate) fn sync_on(list: &ID3D12GraphicsCommandList) -> windows::core::Result<()> {
    record(&list.cast()?, &[FULL], &[]);
    Ok(())
}

/// What `crate::barriers` keeps of a host list's draws and barrier calls
/// (`crate::host::HostList::barrier_marks`), for the list numbered `id`
/// ([`HostList::id`]): taken anew when the number is not the list's now.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
pub(crate) struct Marks {
    id: u64,
    /// A key of the target set of the list's last draw, and the barrier
    /// calls recorded since ([`drawn`]).
    targets: u64,
    since_draw: u32,
    /// Barrier calls of any kind recorded into the list ([`recorded`],
    /// [`other_barrier`]).
    calls: u64,
    /// The title's barrier calls ordering execute-indirect after them, and
    /// its syncs 0x420 ([`title_ordered_indirect`]).
    ordering: u64,
    /// The layout the title's barriers in this list last stated of each
    /// texture they named ([`stated`]): of the whole texture, or none where
    /// its last entry named a range of subresources.
    stated: std::collections::HashMap<usize, Option<u32>>,
    /// The uses in this list of textures no barrier of the list had named,
    /// each its texture, the host state the use needs and the use's place
    /// in the code: counted when the list is submitted ([`submitted`]).
    pending: Vec<(usize, u32, (&'static str, u32))>,
}

#[cfg(feature = "diagnostics")]
fn marks(list: &HostList) -> std::sync::MutexGuard<'_, Marks> {
    let mut marks = list.barrier_marks();
    let id = list.id();
    if marks.id != id {
        *marks = Marks { id, ..Default::default() };
    }
    marks
}

/// Diagnostics: the layouts a title call states of its textures are kept
/// for the list ([`Marks::stated`]), for [`used`] and
/// [`submitted`]. (A texture a call names both whole and by a range counts
/// as named by the range: the call's order between the two is not kept.)
#[cfg(feature = "diagnostics")]
fn stated(list: &HostList, read: &Read) {
    if read.told.is_empty() && read.ranged_named.is_empty() {
        return;
    }
    let mut marks = marks(list);
    for &(resource, after) in &read.told {
        marks.stated.insert(resource, Some(after));
    }
    for &resource in &read.ranged_named {
        marks.stated.insert(resource, None);
    }
}

/// The host states a texture in layout `layout` (a `D3D12_BARRIER_LAYOUT`)
/// may be used in, by the enhanced barriers specification's table of the
/// accesses each layout is compatible with: shader reads 0x40 | 0x80, depth
/// read 0x20 and write 0x10, render target 0x4, unordered access 0x8, copy
/// destination 0x400 and source 0x800, resolve destination 0x1000 and
/// source 0x2000; as the host has the title's layout ([`side`]). A layout
/// not in the table holds none.
#[cfg(feature = "diagnostics")]
fn layout_holds(layout: u32) -> u32 {
    const SHADER: u32 = 0x40 | 0x80;
    match layout {
        // COMMON; GENERIC_READ.
        0 => SHADER | 0x400 | 0x800,
        1 => SHADER | 0x800,
        // RENDER_TARGET, UNORDERED_ACCESS, DEPTH_STENCIL_WRITE and _READ,
        // SHADER_RESOURCE, COPY_SOURCE, COPY_DEST, RESOLVE_SOURCE and _DEST.
        2 => 0x4,
        3 => 0x8,
        4 => 0x10 | 0x20,
        5 => 0x20,
        // (GENERIC_READ on the host, [`side`].)
        6 => SHADER | 0x800,
        7 => 0x800,
        8 => 0x400,
        9 => 0x2000,
        10 => 0x1000,
        // The back buffer handed to the display: the common layout on the
        // host ([`side`]).
        31 => SHADER | 0x400 | 0x800,
        // The direct queue's COMMON, GENERIC_READ, UNORDERED_ACCESS,
        // SHADER_RESOURCE, COPY_SOURCE, COPY_DEST.
        18 => SHADER | 0x400 | 0x800 | 0x8,
        19 => SHADER | 0x800 | 0x20 | 0x2000,
        20 => 0x8,
        21 => SHADER,
        22 => 0x800,
        23 => 0x400,
        _ => 0,
    }
}

/// Diagnostics: a command of the title's in `list` uses title texture
/// `resource` in a way that needs host state `wanted` (the legacy state of
/// the use: a target, a depth target read or written, a shader's read or
/// unordered access, a copy's or resolve's side), at `at` in the code.
/// Counted by what the title's own barriers said of the texture
/// ([`stats::Moved`]): the layer records no layout change for the use, so
/// the layout the title states must hold it. With a barrier of the texture
/// in the list already, by that; else when the list is submitted
/// ([`submitted`]), by the barriers of the lists submitted before it: the
/// title states a list's first use of a texture in a list of its own,
/// recorded when the lists are submitted and submitted ahead of them
/// (`gctx_barrier_record_transition`'s first uses).
#[cfg(feature = "diagnostics")]
pub(crate) fn used(list: &HostList, resource: usize, wanted: u32, at: &'static std::panic::Location<'static>) {
    use stats::Moved;
    let site = (at.file(), at.line());
    let said = {
        let mut marks = marks(list);
        let Some(&said) = marks.stated.get(&resource) else {
            marks.pending.push((resource, wanted, site));
            return;
        };
        said
    };
    count_move(said, wanted, site, [Moved::Stated, Moved::Other, Moved::Ranged]);
}

/// Diagnostics: `list` is submitted, in the title's order. Its uses of
/// textures no barrier of its own had named ([`used`]) are counted
/// by what the lists submitted before it said, and what its own barriers
/// say is kept for the lists after it ([`stats::NAMED`]).
#[cfg(feature = "diagnostics")]
pub(crate) fn submitted(list: &HostList) {
    use stats::Moved;
    let (pending, stated) = {
        let mut marks = marks(list);
        let stated: Vec<(usize, Option<u32>)> = marks.stated.iter().map(|(&r, &s)| (r, s)).collect();
        (std::mem::take(&mut marks.pending), stated)
    };
    if pending.is_empty() && stated.is_empty() {
        return;
    }
    let said: Vec<Option<Option<u32>>> = {
        let mut named = stats::NAMED.lock().unwrap_or_else(|e| e.into_inner());
        let named = named.get_or_insert_with(Default::default);
        let said = pending.iter().map(|p| named.get(&p.0).copied()).collect();
        named.extend(stated);
        said
    };
    for (&(_, wanted, site), said) in pending.iter().zip(said) {
        match said {
            Some(said) => count_move(said, wanted, site, [Moved::EarlierStated, Moved::EarlierOther, Moved::EarlierRanged]),
            None => count_move(None, wanted, site, [Moved::Never; 3]),
        }
    }
}

/// One use counted ([`stats::MOVED`]): `said`, the layout
/// the title's last barrier left the whole texture in (none: it named a
/// range), holds host state `wanted`, does not, or is none, as `classes`.
#[cfg(feature = "diagnostics")]
fn count_move(said: Option<u32>, wanted: u32, site: (&'static str, u32), classes: [stats::Moved; 3]) {
    // (The common state, no bit: held by the common layouts alone.)
    let holds = |layout: u32| {
        if wanted == 0 { matches!(layout, 0 | 18) } else { layout_holds(layout) & wanted == wanted }
    };
    let class = match said {
        Some(layout) if holds(layout) => classes[0],
        Some(layout) => {
            let mut other = stats::MOVED_OTHER.lock().unwrap_or_else(|e| e.into_inner());
            *other.get_or_insert_with(Default::default).entry((layout, wanted)).or_insert(0) += 1;
            classes[1]
        }
        None => classes[2],
    };
    let mut moved = stats::MOVED.lock().unwrap_or_else(|e| e.into_inner());
    moved.get_or_insert_with(Default::default).entry(site).or_insert([0; 7])[class as usize] += 1;
}

/// A host barrier call of site `site` was recorded into `list`.
#[cfg(feature = "diagnostics")]
pub(crate) fn recorded(list: &HostList, site: usize) {
    stats::add(site, 1);
    let mut marks = marks(list);
    marks.since_draw += 1;
    marks.calls += 1;
}

/// A barrier call of no site above was recorded into `list` (the title's
/// legacy barriers): for [`epochs`] only.
#[cfg(feature = "diagnostics")]
pub(crate) fn other_barrier(list: &HostList) {
    marks(list).calls += 1;
}

/// A title barrier call with an entry ordering execute-indirect after it,
/// or a sync 0x420, was recorded into `list`: for [`epochs`].
#[cfg(feature = "diagnostics")]
pub(crate) fn title_ordered_indirect(list: &HostList) {
    marks(list).ordering += 1;
}

/// The barrier calls of any kind recorded into `list` so far, and the
/// title's calls ordering execute-indirect ([`Marks`]): what
/// `crate::draw::State`'s count of unordered views compares.
#[cfg(feature = "diagnostics")]
pub(crate) fn epochs(list: &HostList) -> (u64, u64) {
    let marks = marks(list);
    (marks.calls, marks.ordering)
}

/// A draw into the target set `targets` (a key of its handles) is
/// recorded into `list`: the barrier calls recorded since the list's last
/// draw into the same set are counted (each may end a render pass that
/// the draws could have shared).
#[cfg(feature = "diagnostics")]
pub(crate) fn drawn(list: &HostList, targets: u64) {
    let mut marks = marks(list);
    if marks.targets == targets {
        stats::add(stats::BETWEEN_DRAWS, u64::from(marks.since_draw));
    }
    marks.targets = targets;
    marks.since_draw = 0;
}

/// What orders the record of an indirect execution of the title's own
/// record on the host (counted).
#[cfg(feature = "diagnostics")]
pub(crate) enum Execution {
    /// Unclamped, the record in an unordered access range bound earlier in
    /// its host list; whether a title barrier ordering execute-indirect
    /// stands after the last such bind.
    Bound(bool),
    /// Unclamped, the record bound as a UAV nowhere earlier in its host
    /// list (written in another list, or not by a shader).
    Elsewhere,
    /// Clamped (the clamp reads the record in a shader).
    Clamped,
}

/// An indirect execution of the title's record, `first` of its host list.
#[cfg(feature = "diagnostics")]
pub(crate) fn execution(e: Execution, first: bool) {
    stats::add(
        match e {
            Execution::Bound(true) => stats::INDIRECT_BOUND_ORDERED,
            Execution::Bound(false) => stats::INDIRECT_BOUND_OPEN,
            Execution::Elsewhere => stats::INDIRECT_ELSEWHERE,
            Execution::Clamped => stats::INDIRECT_CLAMPED,
        },
        1,
    );
    if first {
        stats::add(stats::INDIRECT_FIRST, 1);
    }
}

/// A command binding an unordered access view that a command which may
/// store bound earlier in its host list, with no barrier call between
/// (`indirect`: an indirect execution), counted.
#[cfg(feature = "diagnostics")]
pub(crate) fn unordered(indirect: bool) {
    stats::add(if indirect { stats::UNORDERED_INDIRECT } else { stats::UNORDERED_OTHER }, 1);
}

/// A pipeline sync of the title's: vt+0x418 (`cache`, a cache write-back
/// or invalidate) or vt+0x420 (a wait for earlier work), counted and noted.
#[cfg(feature = "diagnostics")]
pub(crate) fn sync_seen(list: &HostList, cache: bool, flags: u32, control: u32, recorded: &str) {
    stats::add(if cache { stats::SYNC_418 } else { stats::SYNC_420 }, 1);
    list.note_op(|| {
        format!(
            "pipeline sync {} flags {flags:#x} control {control:#x}: {recorded}",
            if cache { "0x418 (caches)" } else { "0x420 (wait for earlier work)" }
        )
    });
}

#[cfg(test)]
mod coalesce_tests {
    use super::{
        ACCESS_COMMON, ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_INDIRECT_ARGUMENT,
        ACCESS_SHADER_RESOURCE, ACCESS_UNORDERED_ACCESS, FULL, Global, Read, SYNC_ALL,
        SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING, SYNC_COPY, SYNC_EXECUTE_INDIRECT,
    };
    // The same-sync merge's names (vodka 505b2e6, 2026-12-11).
    use super::{
        ACCESS_DEPTH_STENCIL_WRITE, ACCESS_NO_ACCESS, SYNC_DEPTH_STENCIL, SYNC_DRAW, SYNC_INDEX_INPUT,
        SYNC_PIXEL_SHADING, SYNC_RENDER_TARGET, SYNC_SPLIT, SYNC_VERTEX_SHADING, access_covers,
        barrier_merge_setting, expand_sync, merge_access, merge_globals, sync_covers,
    };

    #[test]
    fn duplicate_global_barriers_collapse_to_one() {
        let g = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let mut read = Read { kept: vec![g; 32], ..Default::default() };
        read.coalesce_globals();
        assert_eq!(read.kept, vec![g]);
    }

    #[test]
    fn full_barrier_subsumes_all_others() {
        let narrow = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COPY],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE],
        };
        let mut read = Read { kept: vec![narrow, FULL, narrow], ..Default::default() };
        read.coalesce_globals();
        assert_eq!(read.kept, vec![FULL]);
    }

    /// vodka 09726bb (#4719): also with the merge off (2026-12-22).
    #[test]
    fn a_full_barrier_leaves_split_halves_beside_it_with_the_merge_off() {
        let narrow = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COPY],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE],
        };
        let split = Global {
            sync: [SYNC_COMPUTE_SHADING, super::SYNC_SPLIT],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let mut kept = vec![narrow, split, FULL, narrow, FULL];
        assert!(super::full_beside_splits(&mut kept));
        assert_eq!(kept, vec![FULL, split]);
        let mut without = vec![narrow, split];
        assert!(!super::full_beside_splits(&mut without));
        assert_eq!(without, vec![narrow, split]);
    }

    #[test]
    fn broader_barrier_subsumes_narrower_in_either_order() {
        let narrow = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE],
        };
        let broad = Global {
            sync: [SYNC_COMPUTE_SHADING | SYNC_COPY, SYNC_ALL],
            access: [ACCESS_COMMON, ACCESS_COMMON],
        };

        let mut forward = Read { kept: vec![broad, narrow], ..Default::default() };
        forward.coalesce_globals();
        assert_eq!(forward.kept, vec![broad]);

        let mut reverse = Read { kept: vec![narrow, broad], ..Default::default() };
        reverse.coalesce_globals();
        assert_eq!(reverse.kept, vec![broad]);
    }

    #[test]
    fn incomparable_barriers_are_both_preserved() {
        let a = Global {
            sync: [SYNC_COPY, SYNC_COMPUTE_SHADING],
            access: [ACCESS_COPY_DEST, ACCESS_SHADER_RESOURCE],
        };
        let b = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COPY],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE],
        };
        let mut read = Read { kept: vec![a, b, a, b], ..Default::default() };
        read.coalesce_globals();
        assert_eq!(read.kept, vec![a, b]);
    }

    #[test]
    fn specific_access_never_subsumes_access_common_and_widen_coalesces() {
        let specific = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING | SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
        };
        let common = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING | SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_COMMON, ACCESS_COMMON],
        };
        assert!(!specific.subsumes(common));
        assert!(common.subsumes(specific));

        // After widen(), an execute-indirect barrier and an already-widened one match and merge.
        let raw_indirect = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT],
        };
        let pre_widened = Global {
            sync: [SYNC_COMPUTE_SHADING, SYNC_EXECUTE_INDIRECT | SYNC_COMPUTE_SHADING],
            access: [ACCESS_UNORDERED_ACCESS, ACCESS_INDIRECT_ARGUMENT | ACCESS_SHADER_RESOURCE],
        };
        let mut read = Read { kept: vec![raw_indirect, pre_widened], ..Default::default() };
        read.widen();
        read.host_access();
        read.coalesce_globals();
        assert_eq!(read.kept, vec![pre_widened]);
    }

    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 505b2e6, v0.6.0 wave 2 (after OceanDrive
    // 58d4718b8b): the same-sync merge's tests, on this tree's `merge_globals` (2026-12-11).

    #[test]
    fn expand_sync_covers_draw_and_all_shading_aggregates() {
        let draw = expand_sync(SYNC_DRAW);
        for bit in [SYNC_INDEX_INPUT, SYNC_VERTEX_SHADING, SYNC_PIXEL_SHADING, SYNC_DEPTH_STENCIL, SYNC_RENDER_TARGET] {
            assert_ne!(draw & bit, 0, "DRAW must supersede {bit:#x}");
        }
        assert_eq!(draw & SYNC_COMPUTE_SHADING, 0, "DRAW must not claim compute shading");
        let shading = expand_sync(SYNC_ALL_SHADING);
        for bit in [SYNC_VERTEX_SHADING, SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING] {
            assert_ne!(shading & bit, 0, "ALL_SHADING must supersede {bit:#x}");
        }
        assert_eq!(shading & SYNC_DEPTH_STENCIL, 0, "ALL_SHADING must not claim depth-stencil");
        assert_eq!(expand_sync(SYNC_COPY), SYNC_COPY);
        assert_ne!(expand_sync(SYNC_SPLIT | SYNC_COMPUTE_SHADING) & SYNC_SPLIT, 0);
    }

    #[test]
    fn sync_and_access_covers_are_conservative() {
        assert!(sync_covers(SYNC_ALL, SYNC_COPY));
        assert!(sync_covers(SYNC_DRAW, SYNC_VERTEX_SHADING));
        assert!(sync_covers(SYNC_ALL_SHADING, SYNC_COMPUTE_SHADING));
        assert!(sync_covers(SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING));
        assert!(!sync_covers(SYNC_COMPUTE_SHADING, SYNC_ALL_SHADING));
        assert!(!sync_covers(SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING, SYNC_ALL_SHADING));
        assert!(access_covers(ACCESS_COMMON, ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE));
        assert!(access_covers(ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE));
        assert!(!access_covers(ACCESS_COMMON, ACCESS_NO_ACCESS));
        assert!(!access_covers(ACCESS_UNORDERED_ACCESS, ACCESS_NO_ACCESS));
        assert!(access_covers(ACCESS_NO_ACCESS, ACCESS_NO_ACCESS));
        assert!(!access_covers(ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS));
        // Ours: a specific access never covers COMMON (every write before).
        assert!(!access_covers(ACCESS_UNORDERED_ACCESS, ACCESS_COMMON));
        assert_eq!(merge_access(ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE), None);
        assert_eq!(merge_access(ACCESS_SHADER_RESOURCE, ACCESS_NO_ACCESS), None);
        assert_eq!(merge_access(ACCESS_COMMON, ACCESS_SHADER_RESOURCE), Some(ACCESS_COMMON));
        assert_eq!(
            merge_access(ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE),
            Some(ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE)
        );
    }

    #[test]
    fn merge_globals_merges_same_sync_and_prunes_subsumed_safely() {
        let compute = [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING];
        let g1 = Global { sync: compute, access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let g2 = Global { sync: compute, access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
        let g3 = Global { sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let no_acc = Global { sync: compute, access: [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE] };
        let incompatible = Global { sync: compute, access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_DEPTH_STENCIL_WRITE] };

        // Same-sync accesses one global barrier takes merge into one.
        let mut mergeable = vec![g1, g2];
        merge_globals(&mut mergeable);
        let union = Global { sync: compute, access: [ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
        assert!(union.global_takes());
        assert_eq!(mergeable, vec![union]);

        // NO_ACCESS and pairs no global barrier takes stay apart; nothing covers either.
        let mut preserve = vec![g1, no_acc, incompatible];
        merge_globals(&mut preserve);
        assert_eq!(preserve, vec![g1, no_acc, incompatible]);

        // A broader aggregate sync with the same access covers the narrower entry.
        let mut subsumed = vec![g1, g3];
        merge_globals(&mut subsumed);
        assert_eq!(subsumed, vec![g3]);
    }

    #[test]
    fn merge_globals_subsumes_via_aggregates_and_common() {
        let narrow = Global { sync: [SYNC_VERTEX_SHADING, SYNC_PIXEL_SHADING], access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
        let draw = Global { sync: [SYNC_DRAW, SYNC_DRAW], access: [ACCESS_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE] };
        let mut via_draw = vec![narrow, draw];
        merge_globals(&mut via_draw);
        assert_eq!(via_draw, vec![draw]);

        let specific = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let common = Global { sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING], access: [ACCESS_COMMON, ACCESS_COMMON] };
        let mut via_common = vec![specific, common];
        merge_globals(&mut via_common);
        assert_eq!(via_common, vec![common]);
        // ... and never the other way round (ours, 2026-12-11).
        let narrow_common = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_COMMON, ACCESS_COMMON] };
        let broad_specific = Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let mut kept_common = vec![narrow_common, broad_specific];
        merge_globals(&mut kept_common);
        assert_eq!(kept_common, vec![narrow_common, broad_specific]);

        // Coverage must hold on both syncs and both accesses.
        let half = Global { sync: [SYNC_ALL_SHADING, SYNC_COPY], access: [ACCESS_COMMON, ACCESS_COMMON] };
        let mut not_covered = vec![specific, half];
        merge_globals(&mut not_covered);
        assert_eq!(not_covered, vec![specific, half]);
    }

    /// Two entries that cover each other (both `ALL` before, the same
    /// accesses): one stays, never neither (ours, 2026-12-11).
    #[test]
    fn merge_globals_keeps_one_of_two_that_cover_each_other() {
        let a = Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let b = Global { sync: [SYNC_ALL | SYNC_COMPUTE_SHADING, SYNC_ALL], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let mut both = vec![a, b];
        merge_globals(&mut both);
        assert_eq!(both, vec![a]);
        let mut twice = vec![a; 8];
        merge_globals(&mut twice);
        assert_eq!(twice, vec![a]);
    }

    #[test]
    fn merge_globals_preserves_no_access_and_split_entries() {
        let no_acc = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE] };
        let common = Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_COMMON, ACCESS_SHADER_RESOURCE] };
        let mut keep_no_access = vec![no_acc, common];
        merge_globals(&mut keep_no_access);
        assert_eq!(keep_no_access, vec![no_acc, common]);

        let split_a = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let split_b = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], access: [ACCESS_SHADER_RESOURCE, ACCESS_COPY_SOURCE] };
        let broad = Global { sync: [SYNC_ALL_SHADING, SYNC_ALL_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let narrow = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let mut splits = vec![split_a, split_b];
        merge_globals(&mut splits);
        assert_eq!(splits, vec![split_a, split_b]);
        let mut split_beside_broad = vec![split_a, broad];
        merge_globals(&mut split_beside_broad);
        assert_eq!(split_beside_broad, vec![split_a, broad]);
        let mut split_not_coverer = vec![narrow, split_a];
        merge_globals(&mut split_not_coverer);
        assert_eq!(split_not_coverer, vec![narrow, split_a]);
        let mut full_with_split = vec![narrow, FULL, split_a];
        merge_globals(&mut full_with_split);
        assert_eq!(full_with_split, vec![FULL, split_a]);
    }

    #[test]
    fn barrier_merge_switch_reads_off_only_for_zero_or_off() {
        assert!(barrier_merge_setting(None));
        assert!(barrier_merge_setting(Some("1")));
        assert!(barrier_merge_setting(Some("")));
        assert!(!barrier_merge_setting(Some("0")));
        assert!(!barrier_merge_setting(Some(" 0 ")));
        assert!(!barrier_merge_setting(Some("OFF")));
    }
}

#[cfg(feature = "diagnostics")]
pub(crate) mod stats {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use super::Global;

    pub(crate) const CALLS: usize = 0;
    pub(crate) const BUFFER_ENTRIES: usize = 1;
    pub(crate) const TEXTURE_ENTRIES: usize = 2;
    pub(crate) const PASSED: usize = 3;
    pub(crate) const DROPPED_BEFORE: usize = 4;
    pub(crate) const DROPPED_AFTER: usize = 5;
    pub(crate) const EMPTY_CALLS: usize = 6;
    pub(crate) const UNKNOWN_GROUPS: usize = 7;
    pub(crate) const UNKNOWN_VALUES: usize = 8;
    pub(crate) const CALLS_ORDERING_INDIRECT: usize = 9;
    pub(crate) const INDIRECT_FIRST: usize = 10;
    pub(crate) const INDIRECT_BOUND_ORDERED: usize = 11;
    pub(crate) const INDIRECT_BOUND_OPEN: usize = 12;
    pub(crate) const INDIRECT_ELSEWHERE: usize = 13;
    pub(crate) const INDIRECT_CLAMPED: usize = 14;
    pub(crate) const SITE_TITLE: usize = 15;
    pub(crate) const SITE_COPY_BEFORE: usize = 16;
    pub(crate) const SITE_COPY_BETWEEN: usize = 17;
    pub(crate) const SITE_COPY_AFTER: usize = 18;
    pub(crate) const SITE_DUMP: usize = 19;
    pub(crate) const SITE_SYNC: usize = 20;
    pub(crate) const BETWEEN_DRAWS: usize = 21;
    pub(crate) const SYNC_418: usize = 22;
    pub(crate) const SYNC_420: usize = 23;
    pub(crate) const SITE_CLAMP_AFTER: usize = 24;
    pub(crate) const UNORDERED_INDIRECT: usize = 25;
    pub(crate) const UNORDERED_OTHER: usize = 26;
    pub(crate) const ANY_ACCESS: usize = 27;
    pub(crate) const TEXTURES_PASSED: usize = 28;
    pub(crate) const TEXTURES_REFUSED: usize = 29;
    pub(crate) const BRACKETS: usize = 30;
    pub(crate) const TWINS_IN: usize = 31;
    pub(crate) const TWINS_OUT: usize = 32;
    pub(crate) const TWINS_NOT: usize = 33;
    pub(crate) const SITE_WINDOW_MASK: usize = 34;
    const COUNTERS: usize = 35;

    static COUNT: [AtomicU64; COUNTERS] = [const { AtomicU64::new(0) }; COUNTERS];
    /// Entries by their four values (all read, kept or not).
    pub(crate) static PAIRS: Mutex<Option<HashMap<Global, u64>>> = Mutex::new(None);
    /// Buffer entries by the object they name.
    pub(crate) static OBJECTS: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);

    pub(crate) fn add(c: usize, n: u64) {
        COUNT[c].fetch_add(n, Relaxed);
    }

    /// What the title's barriers said of a texture a command of the
    /// title's uses (`super::used`). The last one in the same list: left the
    /// whole texture in a layout that holds the use; in one that does not;
    /// named a range of its subresources. With none in the list yet, the
    /// last one of the lists submitted before it (`super::submitted`), the
    /// same three. Or no barrier of the title's in a list submitted before
    /// named the texture.
    #[derive(Clone, Copy)]
    pub(crate) enum Moved {
        Stated = 0,
        Other = 1,
        Ranged = 2,
        EarlierStated = 3,
        EarlierOther = 4,
        EarlierRanged = 5,
        Never = 6,
    }
    /// The uses by their place in the code and [`Moved`].
    pub(crate) static MOVED: Mutex<Option<HashMap<(&'static str, u32), [u64; 7]>>> = Mutex::new(None);
    /// Those of [`Moved::Other`] and [`Moved::EarlierOther`] by the
    /// title's layout and the host state the use needs.
    pub(crate) static MOVED_OTHER: Mutex<Option<HashMap<(u32, u32), u64>>> = Mutex::new(None);
    /// The textures a title barrier named in a list submitted so far, each
    /// with the layout the last one left the whole of it in (none: it named
    /// a range), in the order of submission. By the resource object's
    /// address: one made again at an address has what was said of the one
    /// before.
    pub(crate) static NAMED: Mutex<Option<HashMap<usize, Option<u32>>>> = Mutex::new(None);

    /// The barrier lines of the diagnostics report, per frame.
    pub(crate) fn report(frames: f64) {
        let c: Vec<f64> = COUNT.iter().map(|a| a.swap(0, Relaxed) as f64 / frames).collect();
        let pairs = PAIRS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let objects = OBJECTS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let mut objects: Vec<(usize, u64)> = objects.into_iter().collect();
        objects.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let most = objects.first().map_or_else(
            || "none".to_owned(),
            |&(object, n)| {
                let size = crate::resource::buffer_bytes(object as crate::object::This)
                    .map_or_else(|| "not a title buffer now".to_owned(), |(_, size)| format!("{size:#x} bytes"));
                format!("{:.1} name the most-named object {object:#x} ({size})", n as f64 / frames)
            },
        );
        let others: u64 = objects.iter().skip(1).map(|&(_, n)| n).sum();
        tracing::debug!(
            "  title barriers per frame: {:.1} calls ({:.1} with nothing passed to the host, {:.1} with an entry \
             ordering execute-indirect after it); entries {:.1} buffer, {:.1} texture; of the buffer entries {:.1} \
             kept as global barriers ({:.1} of them given any access, their pair being none a global barrier takes), \
             dropped {:.1} with SyncBefore NONE and {:.1} with SyncAfter NONE; of the texture entries {:.1} passed as \
             texture barriers on their host textures and {:.1} not (the host refused the texture; must be 0); {:.1} \
             groups of an unknown type or count and {:.1} entries with a value outside the title's mappings, each \
             made a full barrier; of the buffer entries {most}, {:.1} name {} other objects",
            c[CALLS],
            c[EMPTY_CALLS],
            c[CALLS_ORDERING_INDIRECT],
            c[BUFFER_ENTRIES],
            c[TEXTURE_ENTRIES],
            c[PASSED],
            c[ANY_ACCESS],
            c[DROPPED_BEFORE],
            c[DROPPED_AFTER],
            c[TEXTURES_PASSED],
            c[TEXTURES_REFUSED],
            c[UNKNOWN_GROUPS],
            c[UNKNOWN_VALUES],
            others as f64 / frames,
            objects.len().saturating_sub(1),
        );
        tracing::debug!(
            "  the layer's own on title textures per frame: {:.1} subresource ranges taken to a copy layout and back at \
             a submission (uploads, the copy back, the capture, the present); at the title's barriers of depth \
             textures with a colour twin, {:.1} twins given what the depth texture holds (entering UNORDERED_ACCESS) \
             and {:.1} depth textures what the twin holds (leaving it), {:.1} not given (a range of a depth texture \
             with a stencil plane; must be 0)",
            c[BRACKETS],
            c[TWINS_IN],
            c[TWINS_OUT],
            c[TWINS_NOT],
        );
        {
            let moved = MOVED.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
            let other = MOVED_OTHER.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
            let mut sites: Vec<((&'static str, u32), [u64; 7])> = moved.into_iter().collect();
            sites.sort_by_key(|(_, n)| std::cmp::Reverse(n.iter().sum::<u64>()));
            let mut all = [0u64; 7];
            for (_, n) in &sites {
                for (a, n) in all.iter_mut().zip(n) {
                    *a += n;
                }
            }
            let per = |n: u64| n as f64 / frames;
            let row = |n: &[u64; 7]| {
                let n: Vec<String> = n.iter().map(|&n| format!("{:.1}", per(n))).collect();
                n.join(" / ")
            };
            let by_site: Vec<String> = sites
                .iter()
                .take(16)
                .map(|((file, line), n)| format!("{}:{line} {}", file.rsplit(['/', '\\']).next().unwrap_or(file), row(n)))
                .collect();
            let mut other: Vec<((u32, u32), u64)> = other.into_iter().collect();
            other.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
            let other: Vec<String> = other
                .iter()
                .take(8)
                .map(|((layout, wanted), n)| {
                    format!("layout {} for state {wanted:#x} {:.1}", super::layout_name(*layout), per(*n))
                })
                .collect();
            tracing::debug!(
                "  uses of title textures by the title's commands per frame (once a list and texture and kind of use), by \
                 what the title's barriers said of the texture (its last one in the same list left the whole texture \
                 in a layout that holds the use / in one that does not / named a range of it / none in the list yet, \
                 and the last one of the lists submitted before it left it in a layout that holds the use / in one \
                 that does not / named a range of it / no title barrier submitted before named it: a texture the \
                 title does not track, in the common layout): {} in all; by the use's place in the code: {}; those \
                 in a layout that does not hold the use (must be none): {}",
                row(&all),
                by_site.join("; "),
                if other.is_empty() { "none".to_owned() } else { other.join(", ") },
            );
        }
        let mut pairs: Vec<(Global, u64)> = pairs.into_iter().collect();
        pairs.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let all = pairs.len();
        let top: Vec<String> =
            pairs.iter().take(10).map(|(g, n)| format!("{} {:.1}", g.text(), *n as f64 / frames)).collect();
        tracing::debug!(
            "  title barrier entries per frame by their values, the ten most frequent of {all}: {}",
            top.join(", ")
        );
        tracing::debug!(
            "  indirect executions of the title's own record per frame, by what orders the record: {:.1} unclamped \
             with the record in a UAV range bound earlier in its host list, {:.1} of them with a title barrier \
             ordering execute-indirect after the last such bind and {:.1} with none; {:.1} unclamped with the record \
             bound as a UAV nowhere earlier in its host list (written in another list or not by a shader: the dump's \
             scan places them); {:.1} clamped; {:.1} the first of their host list",
            c[INDIRECT_BOUND_ORDERED] + c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_BOUND_ORDERED],
            c[INDIRECT_BOUND_OPEN],
            c[INDIRECT_ELSEWHERE],
            c[INDIRECT_CLAMPED],
            c[INDIRECT_FIRST],
        );
        tracing::debug!(
            "  commands per frame binding an unordered access view that a command which may store bound earlier in \
             the same host list, with no barrier call between: {:.1} indirect executions, {:.1} draws and dispatches \
             (views: textures by resource, buffers by title range, root views by address and set size, a table \
             entry's first view; views a program picks from the heap by index are not seen)",
            c[UNORDERED_INDIRECT],
            c[UNORDERED_OTHER],
        );
        tracing::debug!(
            "  host barrier calls per frame by site: {:.1} for the title's groups, {:.1} before, {:.1} between and \
             {:.1} after copies on the card, {:.1} before the dump's copies, {:.1} for pipeline syncs, {:.1} after a \
             clamp, {:.1} before distant window draws; {:.1} of these between \
             two draws of one target set in a host list (an upper bound on the render passes they end); pipeline \
             syncs seen: {:.1} 0x420, {:.1} 0x418",
            c[SITE_TITLE],
            c[SITE_COPY_BEFORE],
            c[SITE_COPY_BETWEEN],
            c[SITE_COPY_AFTER],
            c[SITE_DUMP],
            c[SITE_SYNC],
            c[SITE_CLAMP_AFTER],
            c[SITE_WINDOW_MASK],
            c[BETWEEN_DRAWS],
            c[SYNC_420],
            c[SYNC_418],
        );
    }
}

/// The waits around the layer's own copies, narrower (`CMAC_SCOPED_BARRIERS`;
/// from vodka v0.9.0, 2026-12-22).
pub(crate) mod scoped;

#[cfg(test)]
mod scope_hardware_test;

// Buffer barriers for the passes of Beer RR (`crate::rrraw`): `Buffer` and `record_buffers` of larp-more-better
// v0.8.1 (commit 82a3657, GPL-3.0-or-later, `crates/larp-gpu/src/barriers.rs`), 2026-12-22.
// (Its `card_copy_before` and `card_copy_after` are not here twice: Beer RR's copies take the one implementation
// above, [`card_copy_before`] and [`card_copy_after`], whose rule for the copied buffer, [`CopyWriters`], is the one
// agent beer-core found for them on the card. Merged 2026-12-22.)
/// A buffer barrier over a whole host buffer (`D3D12_BUFFER_BARRIER`'s
/// layout): sync and access before and after, the buffer (borrowed: whoever
/// records the barrier holds it).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Buffer {
    sync: [u32; 2],
    access: [u32; 2],
    resource: *mut core::ffi::c_void,
    offset: u64,
    size: u64,
}

const _: () = assert!(size_of::<Buffer>() == size_of::<D3D12_BUFFER_BARRIER>());

impl Buffer {
    pub(crate) fn whole(sync: [u32; 2], access: [u32; 2], resource: &ID3D12Resource) -> Self {
        Self { sync, access, resource: resource.as_raw(), offset: 0, size: u64::MAX }
    }
}

/// One `Barrier` call of the buffer barriers `barriers` into `list` (nothing
/// for none).
pub(crate) fn record_buffers(list: &HostList, barriers: &[Buffer]) {
    if barriers.is_empty() {
        return;
    }
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: barriers.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: barriers.as_ptr().cast() },
    };
    let sampled = barrier_class::before(list, barrier_class::Kind::Buffers);
    // SAFETY: an open list; `Buffer` has `D3D12_BUFFER_BARRIER`'s layout,
    // `barriers` outlives the call, and the caller holds the resources.
    unsafe { list.list.list7().Barrier(&[group]) };
    barrier_class::after(list, sampled);
}

pub(crate) mod groups;
pub(crate) mod held;
/// The layer's own barriers counted in every build (lane idle-barriers, 2026-12-23).
pub(crate) mod tally;

#[cfg(test)]
mod tests {
    use super::*;

    /// The clears of a barrier's range: each named subresource once (each
    /// takes its own view slot in [`clear_range`], in this order), for all, one
    /// by index, and a range of mips and slices of an array.
    #[test]
    fn each_subresource_of_a_range_is_cleared_once() {
        let pairs = |(m, s): (std::ops::Range<u32>, std::ops::Range<u32>)| {
            m.flat_map(move |mip| s.clone().map(move |slice| (mip, slice))).collect::<Vec<_>>()
        };
        let all = pairs(clear_ranges(4, 3, [ALL_SUBRESOURCES, 0, 0, 0, 0, 0]));
        assert_eq!(all.len(), 12);
        let mut unique = all.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 12, "a subresource cleared twice: {all:?}");
        // Subresource 5 of 4 mips: mip 1 of slice 1.
        assert_eq!(pairs(clear_ranges(4, 3, [5, 0, 0, 0, 0, 0])), [(1, 1)]);
        // Mips 1-2 of slices 0-2, and a range cut to the texture's.
        assert_eq!(pairs(clear_ranges(4, 3, [1, 2, 0, 3, 0, 0])), [(1, 0), (1, 1), (1, 2), (2, 0), (2, 1), (2, 2)]);
        assert_eq!(pairs(clear_ranges(4, 3, [3, 5, 2, 9, 0, 0])), [(3, 2)]);
    }

    /// A range's counts may name all that remain: neither runs past its
    /// type nor names nothing.
    #[test]
    fn a_range_of_all_that_remains_is_cut_to_the_texture() {
        assert_eq!(clear_ranges(4, 3, [1, u32::MAX, 2, u32::MAX, 0, 1]), (1..4, 2..3));
    }

    /// Which entries give a pooled texture zeros, and how: those that
    /// discard it into a layout its shaders read it in, or read and write
    /// it in. The others are told apart for the count.
    #[test]
    fn a_pooled_texture_discarded_for_shaders_is_given_zeros() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL as DEPTH, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET as TARGET,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS as UNORDERED, D3D12_RESOURCE_FLAG_NONE as NONE,
        };
        const R11G11B10: u32 = 26;
        const RGBA8_TYPELESS: u32 = 27;
        let u = LAYOUT_UNDEFINED;
        for to in [
            LAYOUT_UNORDERED_ACCESS,
            LAYOUT_DIRECT_UNORDERED_ACCESS,
            LAYOUT_SHADER_RESOURCE,
            LAYOUT_COPY_SOURCE,
            LAYOUT_DIRECT_GENERIC_READ,
        ] {
            let taken = |flags, made, format, samples| taken([u, to], flags, made, format, samples);
            assert_eq!(taken(1, TARGET | UNORDERED, R11G11B10, 1), Some(Taken::Cleared), "layout {to}");
            assert_eq!(taken(1, UNORDERED, R11G11B10, 1), Some(Taken::Copied), "layout {to}");
            assert_eq!(taken(1, UNORDERED, RGBA8_TYPELESS, 1), Some(Taken::Copied), "layout {to}");
            assert_eq!(taken(1, TARGET | UNORDERED, RGBA8_TYPELESS, 1), Some(Taken::Other), "layout {to}");
            assert_eq!(taken(0, TARGET | UNORDERED, R11G11B10, 1), Some(Taken::Kept), "layout {to}");
            assert_eq!(taken(1, TARGET, R11G11B10, 4), Some(Taken::Samples), "layout {to}");
            assert_eq!(taken(1, DEPTH, 40, 1), Some(Taken::Other), "layout {to}");
            assert_eq!(taken(1, NONE, R11G11B10, 1), Some(Taken::Other), "layout {to}");
        }
        for to in [LAYOUT_RENDER_TARGET, LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_COPY_DEST, LAYOUT_RESOLVE_DEST] {
            assert_eq!(taken([u, to], 1, TARGET | UNORDERED, R11G11B10, 1), Some(Taken::Written), "layout {to}");
        }
        // Not taken into use: it was before, or is let go.
        assert_eq!(taken([LAYOUT_RENDER_TARGET, LAYOUT_UNORDERED_ACCESS], 1, TARGET, R11G11B10, 1), None);
        assert_eq!(taken([LAYOUT_SHADER_RESOURCE, u], 1, TARGET, R11G11B10, 1), None);
        // The host's own constants for the clear's barriers (D3D12's).
        assert_eq!((SYNC_RENDER_TARGET, ACCESS_RENDER_TARGET), (0x40, 0x8));
    }

    #[test]
    fn sync_none_is_kept_only_with_no_access() {
        let cases = [
            (LAYOUT_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE, false),
            (LAYOUT_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS, true),
            (LAYOUT_COPY_DEST, ACCESS_COPY_DEST, false),
            (LAYOUT_RENDER_TARGET, ACCESS_COMMON, false),
        ];
        for (layout, access, depth_unordered) in cases {
            let (_, actual_access, sync) = side(layout, access, SYNC_NONE, depth_unordered);
            assert_ne!(actual_access, ACCESS_NO_ACCESS);
            assert_eq!(sync, SYNC_ALL);
        }

        assert_eq!(
            side(LAYOUT_SHADER_RESOURCE, ACCESS_NO_ACCESS, SYNC_NONE, false),
            (LAYOUT_GENERIC_READ, ACCESS_NO_ACCESS, SYNC_NONE),
        );
        assert_eq!(
            side(LAYOUT_UNDEFINED, ACCESS_NO_ACCESS, SYNC_NONE, false),
            (LAYOUT_UNDEFINED, ACCESS_NO_ACCESS, SYNC_NONE),
        );
    }

    #[test]
    fn sync_all_is_never_combined_with_other_scopes() {
        let (_, _, sync) = side(
            LAYOUT_SHADER_RESOURCE,
            ACCESS_SHADER_RESOURCE,
            SYNC_ALL | SYNC_COPY,
            false,
        );
        assert_eq!(sync, SYNC_ALL);
    }

    #[test]
    fn global_takes_rejects_non_common_layout_transitions_to_common() {
        const ACCESS_RENDER_TARGET: u32 = 0x8;
        const ACCESS_DEPTH_STENCIL_READ: u32 = 0x40;
        const ACCESS_RESOLVE_DEST: u32 = 0x1000;
        let g = |access| Global { sync: [SYNC_ALL, SYNC_ALL], access };

        assert!(!g([ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON]).global_takes());
        assert!(!g([ACCESS_DEPTH_STENCIL_READ, ACCESS_COMMON]).global_takes());
        assert!(!g([ACCESS_RENDER_TARGET, ACCESS_COMMON]).global_takes());
        assert!(!g([ACCESS_RESOLVE_DEST, ACCESS_COMMON]).global_takes());
        assert!(!g([ACCESS_COMMON, ACCESS_COPY_SOURCE]).global_takes());

        assert!(g([ACCESS_COMMON, ACCESS_COMMON]).global_takes());
        assert!(g([ACCESS_UNORDERED_ACCESS, ACCESS_COMMON]).global_takes());
        assert!(g([ACCESS_COPY_SOURCE | ACCESS_COPY_DEST, ACCESS_COMMON]).global_takes());
        assert!(g([0x2, ACCESS_COMMON]).global_takes());
    }

    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) ae22008.
    #[test]
    fn window_mask_wait_covers_the_argument_fetch_and_shader_reads() {
        use windows::Win32::Graphics::Direct3D12::*;
        let g = Wait::WindowMask.global();
        assert!(g.orders_indirect());
        assert!(g.global_takes());
        let indirect_and_shaders = D3D12_BARRIER_SYNC_EXECUTE_INDIRECT.0 | D3D12_BARRIER_SYNC_ALL_SHADING.0;
        assert_eq!(g.sync, [D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32, indirect_and_shaders as u32]);
        let reads = D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT.0 | D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0;
        assert_eq!(g.access, [D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32, reads as u32]);
    }

    /// X9a: only UNORDERED_ACCESS -> SHADER_RESOURCE alone with a shader-stage SyncAfter is
    /// widened, only on its access after, and the widened pair is one D3D12 takes and one that
    /// covers the old (so it orders all the old one did).
    #[test]
    fn uav_after_widens_only_unordered_to_shader_reads() {
        let uav = ACCESS_UNORDERED_ACCESS;
        let srv = ACCESS_SHADER_RESOURCE;
        for sync_after in [SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING, SYNC_ALL_SHADING, SYNC_VERTEX_SHADING | SYNC_PIXEL_SHADING, 0x2000] {
            let g = Global { sync: [SYNC_COMPUTE_SHADING, sync_after], access: [uav, srv] };
            let wide = uav_after(g).expect("widened");
            assert_eq!(wide.sync, g.sync, "syncs unchanged");
            assert_eq!(wide.access, [uav, uav | srv]);
            assert!(wide.global_takes());
            assert!(access_covers(wide.access[1], g.access[1]) && wide.access[0] == g.access[0]);
        }
        for g in [
            // Another access before or after.
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [uav, uav] },
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [uav | srv, srv] },
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [uav, srv | ACCESS_INDIRECT_ARGUMENT] },
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [ACCESS_COMMON, srv] },
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [uav, ACCESS_COMMON] },
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [ACCESS_COPY_DEST, srv] },
            // A SyncAfter of more than shader stages, of none, or ALL.
            Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING | SYNC_EXECUTE_INDIRECT], access: [uav, srv] },
            Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COPY], access: [uav, srv] },
            Global { sync: [SYNC_COMPUTE_SHADING, SYNC_ALL], access: [uav, srv] },
            Global { sync: [SYNC_COMPUTE_SHADING, SYNC_RAYTRACING], access: [uav, srv] },
            Global { sync: [SYNC_COMPUTE_SHADING, SYNC_NONE], access: [uav, srv] },
            // A split half.
            Global { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], access: [uav, srv] },
            Global { sync: [SYNC_SPLIT, SYNC_COMPUTE_SHADING], access: [uav, srv] },
            FULL,
        ] {
            assert_eq!(uav_after(g), None, "{g:?}");
        }
        let mut kept = vec![
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [uav, srv] },
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [uav, uav] },
            FULL,
        ];
        assert_eq!(widen_uav_after(&mut kept), 1);
        assert_eq!(kept[0].access, [uav, uav | srv]);
        assert_eq!(kept[1].access, [uav, uav]);
        assert_eq!(kept[2], FULL);
    }

    /// sc-gpu-08 step 1, `CMAC_AMD_TERMINAL_KEEP`: off an AMD card (and unset) a call keeps no
    /// terminal entry, so its after side is `after_side`'s widened one, as before; the scope-cut
    /// bit is the title's either way; and the kept side is exactly the title's (`side`'s).
    #[test]
    fn terminal_keep_off_amd_leaves_the_widened_after_side() {
        use crate::amd_speed::barrier_tally::terminal_keep;
        crate::amd_speed::test_card(false, || {
            assert!(!terminal_keep::on());
            let mut r = Read::default();
            self::read(0, std::ptr::null(), &mut r);
            assert!(!r.keep_terminal);
            assert!(r.terminal_keeps.is_empty());
        });
        // A terminal entry (SyncAfter NONE, NO_ACCESS, a defined layout): widened today, and the
        // scope-cut bit is set whatever becomes of the side.
        let (widened, terminal) = after_side(LAYOUT_COMMON, ACCESS_NO_ACCESS, SYNC_NONE, false);
        assert!(terminal);
        assert_eq!(widened, (LAYOUT_COMMON, ACCESS_COMMON, SYNC_ALL));
        let title = side(LAYOUT_COMMON, ACCESS_NO_ACCESS, SYNC_NONE, false);
        assert_eq!(title, (LAYOUT_COMMON, ACCESS_NO_ACCESS, SYNC_NONE));
        // A call that may not keep: the barrier is the widened one, bit for bit.
        let entry = test_texture([SYNC_ALL, widened.2], [ACCESS_COMMON, widened.1], [LAYOUT_GENERIC_READ, widened.0], WHOLE);
        let mut textures = [entry];
        let call = terminal_keep::call_for(false, true, false, false);
        assert_eq!(terminal_keep::apply(u64::MAX - 11, &mut textures, &[(0, title.1)], call), 0);
        assert_eq!((textures[0].sync, textures[0].access, textures[0].layout), (entry.sync, entry.access, entry.layout));
        assert!(!terminal_keep::holds_kept(u64::MAX - 11));
        // A call that may: the after side is the title's own, nothing else moves.
        let call = terminal_keep::call_for(false, true, false, true);
        assert_eq!(terminal_keep::apply(u64::MAX - 12, &mut textures, &[(0, title.1)], call), 1);
        assert_eq!(textures[0].sync, [SYNC_ALL, SYNC_NONE]);
        assert_eq!(textures[0].access, [ACCESS_COMMON, ACCESS_NO_ACCESS]);
        assert_eq!(textures[0].layout, entry.layout);
        assert!(terminal_keep::holds_kept(u64::MAX - 12));
    }

    /// sc-barriers-15: counting (the AMD speed plan's W0 counters) changes no global barrier, and
    /// off an AMD card a call is not counted at all, so its globals are the ones of before.
    #[test]
    fn barrier_tally_counting_leaves_the_globals_as_they_were() {
        // (It counts into the lane's process-wide counters: it takes turns with their off test.)
        let _turn = crate::amd_speed::barrier_tally::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let globals = [
            Global { sync: [SYNC_DEPTH_STENCIL, SYNC_ALL], access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON] },
            Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_UNORDERED_ACCESS, ACCESS_COMMON] },
            Global { sync: [SYNC_ALL, SYNC_ALL], access: [u32::MAX, ACCESS_COMMON] },
        ];
        let run = |count: bool, twin: bool| {
            let mut r = Read { count, ..Default::default() };
            for g in globals {
                let at = r.kept.len();
                r.take(g);
                if twin && r.count && r.kept.len() > at {
                    r.kept_twin[at] = true;
                }
            }
            r.host_access();
            (r.kept, r.any_access)
        };
        let plain = run(false, false);
        assert_eq!(plain.1, 1);
        assert_eq!(plain.0[2], FULL);
        assert_eq!(run(true, true), plain);
        assert_eq!(run(true, false), plain);
        crate::amd_speed::test_card(false, || {
            assert!(!crate::amd_speed::barrier_tally::on());
            let mut r = Read::default();
            self::read(0, std::ptr::null(), &mut r);
            assert!(!r.count);
            assert_eq!(r.kept, vec![FULL]);
        });
    }

    /// sc-gpu-18: off (unset, or any card but AMD's) the twin globals are given any access as
    /// before; on, only twin globals D3D12 takes no global of are narrowed, buffer globals stay.
    /// np-narrow (2026-12-27): a twin global whose sync names a bit the narrowed accesses do not
    /// pair with (DEPTH_STENCIL here) stays COMMON too; only the marked ones narrowed keep a mark.
    #[test]
    fn twin_global_narrow_off_leaves_the_globals_and_on_narrows_twins_only() {
        let globals = [
            Global { sync: [SYNC_DEPTH_STENCIL, SYNC_COMPUTE_SHADING], access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_UNORDERED_ACCESS] },
            Global { sync: [SYNC_DEPTH_STENCIL, SYNC_ALL], access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON] },
            Global { sync: [SYNC_COMPUTE_SHADING, SYNC_ALL], access: [ACCESS_UNORDERED_ACCESS, ACCESS_COMMON] },
            Global { sync: [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_UNORDERED_ACCESS] },
        ];
        let run = |narrow: bool| {
            let mut r = Read { narrow, ..Default::default() };
            for (n, g) in globals.into_iter().enumerate() {
                let at = r.kept.len();
                r.take(g);
                // The first, third and fourth come from texture entries with a twin; the second a buffer's.
                if n != 1 && (r.count || r.narrow) && r.kept.len() > at {
                    r.kept_twin[at] = true;
                }
            }
            r.host_access();
            (r.kept, r.any_access, r.kept_twin)
        };
        let off = run(false);
        assert_eq!(off.1, 3);
        assert_eq!(off.0[0], Global { sync: globals[0].sync, access: [ACCESS_COMMON, ACCESS_COMMON] });
        assert_eq!(off.0[1], Global { sync: globals[1].sync, access: [ACCESS_COMMON, ACCESS_COMMON] });
        assert_eq!(off.0[2], globals[2]);
        assert_eq!(off.0[3], Global { sync: globals[3].sync, access: [ACCESS_COMMON, ACCESS_COMMON] });
        assert_eq!(off.2, vec![false; 4]);
        let on = run(true);
        assert_eq!(on.1, 2);
        let copies = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;
        let shaders = ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;
        // Depth stencil before: not narrowed (no ordering bit dropped, no copy-only access beside it).
        assert_eq!(on.0[0], off.0[0]);
        assert_eq!(on.0[1], off.0[1]);
        assert_eq!(on.0[2], off.0[2]);
        assert_eq!(
            on.0[3],
            Global {
                sync: [SYNC_PIXEL_SHADING | SYNC_COPY, SYNC_COMPUTE_SHADING | SYNC_COPY],
                access: [shaders | copies, shaders | copies],
            }
        );
        assert!(on.0[3].global_takes());
        assert_eq!(on.2, vec![false, false, false, true]);
        // The skipped one is the one outside the pairs, the buffer's is not a twin's.
        assert!(crate::amd_speed::barrier_tally::twin_narrow::outside(globals[0].sync));
        assert!(!crate::amd_speed::barrier_tally::twin_narrow::outside(globals[3].sync));
        // Off an AMD card a read call never narrows, whatever is set.
        crate::amd_speed::test_card(false, || {
            let mut r = Read::default();
            self::read(0, std::ptr::null(), &mut r);
            assert!(!r.narrow);
        });
    }

    /// np-narrow candidate C (2026-12-27): a narrowed twin global meeting a global of the same
    /// syncs from elsewhere is not merged with it (the union would name an access beside the twin's
    /// syncs that narrowing never chose); unmarked, the two merge as before. Marks move with their
    /// entries through the merge, the FULL case and the merge-off subsumption.
    #[test]
    fn a_narrowed_twin_global_is_not_merged_with_another() {
        let copies = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;
        let shaders = ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;
        let sync = [SYNC_PIXEL_SHADING | SYNC_COPY, SYNC_COMPUTE_SHADING | SYNC_COPY];
        let twin = Global { sync, access: [shaders | copies, shaders | copies] };
        let other = Global { sync, access: [ACCESS_CONSTANT_BUFFER, ACCESS_CONSTANT_BUFFER] };
        // Unmarked: one entry with the union (D3D12 takes it: the constant buffer has no layout).
        let mut plain = vec![other, twin];
        merge_globals(&mut plain);
        let union = Global { sync, access: [shaders | copies | ACCESS_CONSTANT_BUFFER, shaders | copies | ACCESS_CONSTANT_BUFFER] };
        assert_eq!(plain, vec![union]);
        // Marked: both stay as they were, each with its own mark, in either order.
        for (kept, marks) in [(vec![other, twin], vec![false, true]), (vec![twin, other], vec![true, false])] {
            let (mut k, mut m) = (kept.clone(), marks.clone());
            merge_globals_marked(&mut k, &mut m);
            assert_eq!((k, m), (kept, marks));
        }
        // Two narrowed twins of the same syncs are one entry, still marked.
        let (mut k, mut m) = (vec![twin, twin], vec![true, true]);
        merge_globals_marked(&mut k, &mut m);
        assert_eq!((k, m), (vec![twin], vec![true]));
        // A covered entry goes with its mark; a covering FULL takes no mark.
        let (mut k, mut m) = (vec![twin, other, Global { sync: [SYNC_ALL, SYNC_ALL], access: [ACCESS_COMMON, ACCESS_COMMON] }], vec![true, false, false]);
        merge_globals_marked(&mut k, &mut m);
        assert_eq!((k, m), (vec![FULL], vec![false]));
        // FULL beside a split half (the merge-off way too): the half keeps its mark.
        let split = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_SPLIT], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        let (mut k, mut m) = (vec![twin, split, FULL], vec![true, true, false]);
        assert!(full_beside_splits_marked(&mut k, &mut m));
        assert_eq!((k, m), (vec![FULL, split], vec![false, true]));
    }

    /// np-narrow review finding 5: end to end through [`Read::host_access`] then
    /// [`Read::coalesce_globals`] (the merge on, its default, or off: both keep the marks with their
    /// entries), the narrowed twin global keeps its mark and stays apart from a global of the same
    /// syncs from elsewhere; a second twin global of the same entry fields joins it.
    #[test]
    fn marks_stay_with_their_entries_from_host_access_through_coalesce() {
        let copies = ACCESS_COPY_SOURCE | ACCESS_COPY_DEST;
        let shaders = ACCESS_UNORDERED_ACCESS | ACCESS_SHADER_RESOURCE;
        let twin_entry = Global { sync: [SYNC_PIXEL_SHADING, SYNC_COMPUTE_SHADING], access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_UNORDERED_ACCESS] };
        let narrowed_sync = [SYNC_PIXEL_SHADING | SYNC_COPY, SYNC_COMPUTE_SHADING | SYNC_COPY];
        let other = Global { sync: narrowed_sync, access: [ACCESS_CONSTANT_BUFFER, ACCESS_CONSTANT_BUFFER] };
        let mut r = Read { narrow: true, ..Default::default() };
        for (g, twin) in [(twin_entry, true), (other, false), (twin_entry, true)] {
            let at = r.kept.len();
            r.take(g);
            if twin && r.kept.len() > at {
                r.kept_twin[at] = true;
            }
        }
        r.host_access();
        assert_eq!(r.kept_twin, vec![true, false, true]);
        r.coalesce_globals();
        assert_eq!(r.kept.len(), r.kept_twin.len());
        let narrowed = Global { sync: narrowed_sync, access: [shaders | copies, shaders | copies] };
        let mut got: Vec<(Global, bool)> = r.kept.iter().copied().zip(r.kept_twin.iter().copied()).collect();
        got.sort_by_key(|(_, t)| *t);
        assert_eq!(got, vec![(other, false), (narrowed, true)]);
    }

    #[test]
    fn host_access_rewrites_depth_stencil_write_to_common_global_barrier() {
        let mut r = Read::default();
        r.take(Global {
            sync: [SYNC_DEPTH_STENCIL, SYNC_ALL],
            access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_COMMON],
        });
        r.host_access();
        assert_eq!(r.kept.len(), 1);
        assert_eq!(r.kept[0].sync, [SYNC_DEPTH_STENCIL, SYNC_ALL]);
        assert_eq!(r.kept[0].access, [ACCESS_COMMON, ACCESS_COMMON]);
        assert_eq!(r.any_access, 1);
    }

    #[test]
    fn copy_source_holds_only_compatible_layouts() {
        for layout in [LAYOUT_COMMON, LAYOUT_GENERIC_READ, LAYOUT_COPY_SOURCE, LAYOUT_DIRECT_GENERIC_READ] {
            assert!(holds(layout, ACCESS_COPY_SOURCE), "layout {layout} should allow COPY_SOURCE");
        }
        for layout in [
            LAYOUT_RENDER_TARGET,
            LAYOUT_UNORDERED_ACCESS,
            LAYOUT_COPY_DEST,
            LAYOUT_SHADER_RESOURCE,
            LAYOUT_UNDEFINED,
        ] {
            assert!(!holds(layout, ACCESS_COPY_SOURCE), "layout {layout} must be bracketed before COPY_SOURCE");
        }
    }

    #[test]
    fn multi_subresource_nonzero_mip_and_slice_layouts_require_copy_source_bracket() {
        // 4 mips x 3 array slices x 1 plane (12 subresources total)
        let shape = [4, 3, 1];
        let mip2_slice0 = 2; // mip 2, slice 0
        let mip1_slice2 = 1 + 2 * 4; // mip 1, slice 2 => flattened index 9

        let entries = [
            // Whole texture starts in shader resource
            (WHOLE, LAYOUT_SHADER_RESOURCE),
            // Transition mip 2, slice 0 (single-subresource index) to render target
            ([mip2_slice0, 0, 0, 0, 0, 0], LAYOUT_RENDER_TARGET),
            // Transition mips 1..3 of slices 1..3 (range) to UAV
            ([1, 2, 1, 2, 0, 1], LAYOUT_UNORDERED_ACCESS),
            // Unrelated transition on slice 0 mip 0 must not overwrite mip 2 or slice 2
            ([0, 0, 0, 0, 0, 0], LAYOUT_COPY_SOURCE),
        ];

        let rt_layout = resolve_subresource_layout(shape, LAYOUT_COMMON, entries, mip2_slice0).unwrap();
        assert_eq!(rt_layout, LAYOUT_RENDER_TARGET);
        assert!(!holds(rt_layout, ACCESS_COPY_SOURCE));

        let uav_layout = resolve_subresource_layout(shape, LAYOUT_COMMON, entries, mip1_slice2).unwrap();
        assert_eq!(uav_layout, LAYOUT_UNORDERED_ACCESS);
        assert!(!holds(uav_layout, ACCESS_COPY_SOURCE));

        // Mip 0, slice 0 was moved to COPY_SOURCE and needs no layout bracket
        let copy_layout = resolve_subresource_layout(shape, LAYOUT_COMMON, entries, 0).unwrap();
        assert_eq!(copy_layout, LAYOUT_COPY_SOURCE);
        assert!(holds(copy_layout, ACCESS_COPY_SOURCE));

        // Out-of-bounds subresource returns None
        assert_eq!(resolve_subresource_layout(shape, LAYOUT_COMMON, entries, 12), None);
    }

    #[test]
    fn defined_terminal_after_side_still_cuts_the_next_list() {
        let cases = [
            (LAYOUT_DEPTH_STENCIL_WRITE, false, LAYOUT_DEPTH_STENCIL_WRITE),
            (LAYOUT_DEPTH_STENCIL_READ, false, LAYOUT_DEPTH_STENCIL_READ),
            (LAYOUT_COMMON, false, LAYOUT_COMMON),
            (LAYOUT_SHADER_RESOURCE, false, LAYOUT_GENERIC_READ),
            (LAYOUT_UNORDERED_ACCESS, true, LAYOUT_COMMON),
            (LAYOUT_RENDER_TARGET, false, LAYOUT_RENDER_TARGET),
        ];
        for (layout, depth_unordered, expected_layout) in cases {
            let (native, terminal) = after_side(layout, ACCESS_NO_ACCESS, SYNC_NONE, depth_unordered);
            assert_eq!(native, (expected_layout, ACCESS_COMMON, SYNC_ALL));
            let mut scope = std::collections::HashMap::new();
            assert!(!scope_cut(&mut scope, [(1, false, terminal)]));
            assert!(!scope_cut(&mut scope, [(2, false, false)]));
            assert!(scope_cut(&mut scope, [(1, false, false)]), "in-list work must not erase the title's scope end");
        }
    }

    #[test]
    fn undefined_discard_and_nonterminal_after_sides_stay_intact() {
        assert_eq!(
            after_side(LAYOUT_UNDEFINED, ACCESS_NO_ACCESS, SYNC_NONE, false),
            ((LAYOUT_UNDEFINED, ACCESS_NO_ACCESS, SYNC_NONE), true),
        );
        assert_eq!(
            after_side(LAYOUT_DEPTH_STENCIL_WRITE, ACCESS_DEPTH_STENCIL_WRITE, SYNC_DEPTH_STENCIL, false),
            ((LAYOUT_DEPTH_STENCIL_WRITE, ACCESS_DEPTH_STENCIL_WRITE, SYNC_DEPTH_STENCIL), false),
        );
        // A malformed NONE with a real access was already normalized by `side`.
        assert_eq!(
            after_side(LAYOUT_COMMON, ACCESS_UNORDERED_ACCESS, SYNC_NONE, false),
            ((LAYOUT_COMMON, ACCESS_UNORDERED_ACCESS, SYNC_ALL), false),
        );
    }

    #[test]
    fn scope_ends_between_a_discard_and_the_next_use_of_the_texture() {
        use std::collections::HashMap;
        let mut scope = HashMap::new();
        // A list that takes texture 1 out of UNDEFINED and leaves it
        // UNDEFINED again (before and after SyncNONE) opens the scope.
        assert!(!scope_cut(&mut scope, [(1, true, true)]));
        // Another texture shares the scope.
        assert!(!scope_cut(&mut scope, [(2, false, false)]));
        // Texture 1 again: left with SyncAfter NONE, so a new scope.
        assert!(scope_cut(&mut scope, [(1, true, true)]));
        // The new scope holds only that list's textures.
        assert_eq!(scope.len(), 1);
        assert!(!scope_cut(&mut scope, [(3, true, false)]));
    }

    #[test]
    fn scope_ends_before_sync_before_none_on_a_named_texture() {
        use std::collections::HashMap;
        let mut scope = HashMap::new();
        assert!(!scope_cut(&mut scope, [(1, false, false)]));
        // A barrier from UNDEFINED (SyncBefore NONE) on a texture the scope
        // already named.
        assert!(scope_cut(&mut scope, [(1, true, false)]));
        // Plain uses of a named texture never end the scope.
        assert!(!scope_cut(&mut scope, [(1, false, false)]));
        assert!(!scope_cut(&mut scope, [(1, false, false), (2, false, false)]));
        // But a use after a SyncAfter NONE does.
        assert!(!scope_cut(&mut scope, [(2, false, true)]));
        assert!(scope_cut(&mut scope, [(2, false, false)]));
    }

    fn tex(resource: usize, sub: u32, from: u32, to: u32, flags: u32) -> Texture {
        Texture {
            sync: [from, to],
            access: [from, to],
            layout: [from, to],
            resource: resource as *mut core::ffi::c_void,
            sub: [sub, 0, 0, 0, 0, 0],
            flags,
        }
    }

    /// [`tex`] with a whole subresource range of its own.
    fn ranged(resource: usize, sub: [u32; 6], from: u32, to: u32, flags: u32) -> Texture {
        Texture {
            sync: [from, to],
            access: [from, to],
            layout: [from, to],
            resource: resource as *mut core::ffi::c_void,
            sub,
            flags,
        }
    }

    /// Runs [`zeroed_batch`] on a fresh scratch and hands out copies of its
    /// three outputs, so the assertions read typed values.
    fn batch(textures: &[Texture], zeroed: &[usize]) -> (Vec<Texture>, Vec<Texture>, Vec<usize>) {
        let mut scratch = BatchScratch::new();
        zeroed_batch(textures, zeroed, &mut scratch);
        (scratch.first.clone(), scratch.then.clone(), scratch.cleared.clone())
    }

    /// A resource named again after its discard-into-read entry: cleared
    /// once in RENDER_TARGET, the intermediate entries dropped (they would
    /// transition it out of RENDER_TARGET, from a layout it is not in),
    /// and restored straight to the layout its last entry names.
    /// Unrelated entries pass through untouched; a different subresource
    /// range of the same resource never collapses.
    #[test]
    fn a_resource_named_twice_is_cleared_once_and_restored_to_its_final_layout() {
        let textures = [
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            tex(0x1000, 0, LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
            tex(0x2000, 0, LAYOUT_UNDEFINED, 4, 0),
            tex(0x1000, 0, LAYOUT_COPY_SOURCE, LAYOUT_GENERIC_READ, 0),
            tex(0x1000, 1, LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert_eq!(cleared, [0], "one clear, at the picked entry");
        assert_eq!(first.len(), 3, "both later same-range entries dropped, the rest kept");
        assert_eq!(first[0].layout, [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET]);
        assert_eq!(first[0].access[1], ACCESS_RENDER_TARGET);
        assert_eq!(first[0].sync[1], SYNC_RENDER_TARGET);
        assert_eq!(first[1].resource as usize, 0x2000, "the unrelated entry passes through");
        assert_eq!(first[1].layout, textures[2].layout);
        assert_eq!(first[2].sub, textures[4].sub, "another subresource range is not collapsed");
        assert_eq!(first[2].layout, textures[4].layout);
        assert_eq!(then.len(), 1);
        assert_eq!(then[0].layout, [LAYOUT_RENDER_TARGET, LAYOUT_GENERIC_READ], "restored to the final layout");
        assert_eq!(then[0].sync[1], textures[3].sync[1]);
        assert_eq!(then[0].access[1], textures[3].access[1]);
    }

    /// The common case is unchanged: a picked entry named nowhere else is
    /// retargeted, cleared, and restored to its own layout.
    #[test]
    fn a_resource_named_once_keeps_its_whole_batch() {
        let textures = [
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            tex(0x2000, 0, LAYOUT_UNDEFINED, LAYOUT_COPY_SOURCE, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert_eq!(cleared, [0]);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].layout, [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET]);
        assert_eq!(first[1].layout, textures[1].layout);
        assert_eq!(then.len(), 1);
        assert_eq!(then[0].layout, [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE]);
    }

    /// The overlap predicate: the whole meets every range; two singles meet
    /// only at the same index; a single meets a range without the mip count;
    /// two ranges meet where their mip and slice spans cross.
    #[test]
    fn ranges_overlap_is_whole_and_index_and_span() {
        let whole = WHOLE;
        let s0 = [0, 0, 0, 0, 0, 0];
        let s1 = [1, 0, 0, 0, 0, 0];
        let r12 = [1, 2, 0, 2, 0, 1];
        assert!(ranges_overlap(whole, s1));
        assert!(ranges_overlap(s1, whole));
        assert!(!ranges_overlap(s0, s1), "two different singles are different subresources");
        assert!(ranges_overlap([0, 0, 0, 1, 0, 1], s0), "singles of one index meet whatever the rest of their arrays carry");
        assert!(!ranges_overlap(s0, [1, 0, 0, 1, 0, 1]), "singles of distinct indices do not meet");
        assert!(ranges_overlap(s1, s1));
        assert!(ranges_overlap(s1, r12), "a single cannot be placed against a range without the mip count");
        assert!(ranges_overlap(r12, [2, 2, 1, 2, 0, 1]), "mips 1-2 slices 0-1 meet mips 2-3 slices 1-2");
        assert!(!ranges_overlap(r12, [3, 1, 2, 1, 0, 1]), "mips 1-2 slices 0-1 meet neither mip 3 slice 2");
        assert!(ranges_overlap(r12, r12));
    }

    /// A whole range picked, named again later by a single subresource: the
    /// ranges overlap without being equal, so the batch stays as the title
    /// stated it — no clear, no rewrite, no restore ([`zeroed_batch`]).
    #[test]
    fn an_overlapping_later_range_leaves_the_batch_as_the_title_stated() {
        let textures = [
            ranged(0x1000, WHOLE, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            tex(0x1000, 0, LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
            tex(0x2000, 0, LAYOUT_UNDEFINED, LAYOUT_COPY_SOURCE, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert!(cleared.is_empty(), "the overlap leaves no clear");
        assert!(then.is_empty(), "the overlap leaves no restore");
        assert_eq!(first.len(), 3);
        for (kept, stated) in first.iter().zip(&textures) {
            assert_eq!(kept.layout, stated.layout, "the batch is as the title stated it");
            assert_eq!(kept.access, stated.access);
            assert_eq!(kept.sync, stated.sync);
            assert_eq!(kept.resource, stated.resource);
            assert_eq!(kept.sub, stated.sub);
        }
    }

    /// Two ranges of one resource that cross — mips 1-2 of slices 0-1 and
    /// mips 2-3 of slices 1-2 meet at mip 2, slice 1 — leave the batch as
    /// the title stated it; ranges that do not cross still collapse into
    /// the picked entry.
    #[test]
    fn crossing_ranges_leave_the_batch_and_disjoint_ones_collapse() {
        let crossing = [2, 2, 1, 2, 0, 1];
        let apart = [3, 1, 2, 1, 0, 1];
        let picked = [1, 2, 0, 2, 0, 1];
        let textures = [
            ranged(0x1000, picked, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            ranged(0x1000, crossing, LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert!(cleared.is_empty(), "the crossing leaves no clear");
        assert!(then.is_empty(), "the crossing leaves no restore");
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].layout, textures[0].layout);
        assert_eq!(first[1].layout, textures[1].layout);
        let textures = [
            ranged(0x1000, picked, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            ranged(0x1000, apart, LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
            ranged(0x1000, picked, LAYOUT_COPY_SOURCE, LAYOUT_GENERIC_READ, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert_eq!(cleared, vec![0], "the disjoint range does not leave the batch");
        assert_eq!(first.len(), 2, "the equal later entry dropped, the disjoint one kept");
        assert_eq!(first[0].layout, [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET]);
        assert_eq!(first[1].sub, apart, "the disjoint range passes through");
        assert_eq!(then.len(), 1);
        assert_eq!(then[0].layout, [LAYOUT_RENDER_TARGET, LAYOUT_GENERIC_READ]);
    }

    /// A single subresource against a later range of mips and slices: the
    /// index cannot be placed against the range without the texture's mip
    /// count, so it is taken to meet it and the batch stays as stated.
    #[test]
    fn a_single_subresource_against_a_later_range_is_taken_to_meet_it() {
        let textures = [
            tex(0x1000, 5, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            ranged(0x1000, [1, 2, 0, 2, 0, 1], LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert!(cleared.is_empty());
        assert!(then.is_empty());
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].layout, textures[0].layout);
        assert_eq!(first[1].layout, textures[1].layout);
    }

    /// The single form names one index and ignores the rest of its array
    /// ([`subresource_in_range`]), so two singles of one resource with
    /// different arrays but the same index meet: the pick is not injected,
    /// the batch stands as the title stated it — no clear, no restore, and
    /// the later entry's shader-read-to-copy-source stands against the
    /// layout the resource is actually in ([`zeroed_batch`]).
    #[test]
    fn two_singles_of_one_index_leave_the_batch_as_the_title_stated() {
        let textures = [
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            ranged(0x1000, [0, 0, 0, 1, 0, 1], LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert!(cleared.is_empty(), "the same-index single leaves no clear");
        assert!(then.is_empty(), "the same-index single leaves no restore");
        assert_eq!(first.len(), 2);
        for (kept, stated) in first.iter().zip(&textures) {
            assert_eq!(kept.layout, stated.layout, "the batch is as the title stated it");
            assert_eq!(kept.access, stated.access);
            assert_eq!(kept.sync, stated.sync);
            assert_eq!(kept.resource, stated.resource);
            assert_eq!(kept.sub, stated.sub);
        }
    }

    /// The boundary: singles of distinct indices are different
    /// subresources, so the pick still collapses — index 0 cleared in
    /// RENDER_TARGET and restored to its own layout, index 1's entry
    /// passing through as stated ([`zeroed_batch`]).
    #[test]
    fn singles_of_distinct_indices_still_collapse() {
        let textures = [
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            ranged(0x1000, [1, 0, 0, 1, 0, 1], LAYOUT_SHADER_RESOURCE, LAYOUT_COPY_SOURCE, 0),
        ];
        let (first, then, cleared) = batch(&textures, &[0]);
        assert_eq!(cleared, [0], "distinct indices do not meet: the pick stands");
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].layout, [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET]);
        assert_eq!(first[1].layout, textures[1].layout);
        assert_eq!(then.len(), 1);
        assert_eq!(then[0].layout, [LAYOUT_RENDER_TARGET, LAYOUT_SHADER_RESOURCE]);
    }

    /// Both overlapping entries picked: a whole range and a single
    /// subresource of one resource, both discarded into a read layout.
    /// The first sees the later overlap and the second sees the earlier
    /// one, so neither is injected — no clear, no restore, and every
    /// barrier stands as the title stated it ([`zeroed_batch`]).
    #[test]
    fn both_overlapping_entries_in_the_set_leave_the_batch_as_the_title_stated() {
        let textures = [
            ranged(0x1000, WHOLE, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
        ];
        let (first, then, cleared) = batch(&textures, &[0, 1]);
        assert!(cleared.is_empty(), "the overlap leaves no clear");
        assert!(then.is_empty(), "the overlap leaves no restore");
        assert_eq!(first.len(), 2);
        for (kept, stated) in first.iter().zip(&textures) {
            assert_eq!(kept.layout, stated.layout, "the batch is as the title stated it");
            assert_eq!(kept.access, stated.access);
            assert_eq!(kept.sync, stated.sync);
            assert_eq!(kept.resource, stated.resource);
            assert_eq!(kept.sub, stated.sub);
        }
    }

    /// A picked entry whose overlapping range comes first and is no
    /// candidate itself: the symmetric check still sees it, so the batch
    /// stays as the title stated it.
    #[test]
    fn an_overlapping_earlier_range_leaves_the_batch_as_the_title_stated() {
        let textures = [
            ranged(0x1000, WHOLE, LAYOUT_UNDEFINED, LAYOUT_COPY_SOURCE, 0),
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
        ];
        let (first, then, cleared) = batch(&textures, &[1]);
        assert!(cleared.is_empty(), "the earlier overlap leaves no clear");
        assert!(then.is_empty(), "the earlier overlap leaves no restore");
        assert_eq!(first.len(), 2);
        for (kept, stated) in first.iter().zip(&textures) {
            assert_eq!(kept.layout, stated.layout, "the batch is as the title stated it");
            assert_eq!(kept.access, stated.access);
            assert_eq!(kept.sync, stated.sync);
            assert_eq!(kept.resource, stated.resource);
            assert_eq!(kept.sub, stated.sub);
        }
    }

    /// When the clears' view slots cannot be reserved, the injection drops:
    /// the title's own batch stands with nothing cleared and nothing
    /// restored, never a transition through RENDER_TARGET as though the
    /// clear had happened ([`zero_plan`]). Nothing to reserve: the
    /// injection stands without a reservation.
    #[test]
    fn a_failed_view_reserve_leaves_the_batch_as_the_title_stated() {
        let textures = [
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            tex(0x2000, 0, LAYOUT_UNDEFINED, LAYOUT_COPY_SOURCE, 0),
        ];
        let mut scratch = BatchScratch::new();
        assert!(
            zero_plan(&textures, &[0], 16, |_| Err(()), &mut scratch).is_none(),
            "the reserve failure drops the injection"
        );
        assert!(zero_plan(&textures, &[0], 16, |_| Ok(()), &mut scratch).is_some());
        assert_eq!(scratch.cleared, vec![0]);
        assert_eq!(scratch.then.len(), 1);
        assert_eq!(scratch.first[0].layout, [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET]);
        let calls = std::cell::Cell::new(0);
        zero_plan(&textures, &[0], 0, |_| {
            calls.set(calls.get() + 1);
            Ok(())
        }, &mut scratch)
        .unwrap();
        assert_eq!(calls.get(), 0, "nothing to reserve: no reservation is made");
    }

    /// A failed plan after a planned one carries no stale state: the failure
    /// empties the scratch's clears and restores, so the caller's "nothing
    /// cleared, nothing restored" does not pick up the last call's
    /// ([`zero_plan`]). Without that emptying the next call would clear the
    /// last call's picks a second time and record its restores.
    #[test]
    fn a_failed_plan_after_a_planned_one_carries_no_stale_state() {
        let planned = [tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1)];
        let failed = [tex(0x2000, 0, LAYOUT_UNDEFINED, LAYOUT_COPY_SOURCE, 0)];
        let mut scratch = BatchScratch::new();
        assert!(zero_plan(&planned, &[0], 0, |_| Ok(()), &mut scratch).is_some());
        assert_eq!(scratch.cleared, vec![0], "the planned call clears its pick");
        assert!(zero_plan(&failed, &[0], 16, |_| Err(()), &mut scratch).is_none());
        assert!(scratch.cleared.is_empty(), "the failure leaves no clear behind");
        assert!(scratch.then.is_empty(), "the failure leaves no restore behind");
        assert!(scratch.first.is_empty(), "the failure leaves no rewritten entries behind");
    }

    /// A call that takes a texture into use and lets it go again may take
    /// another of the same memory into use behind it: the first is given no
    /// zeros, which would land in the second.
    #[test]
    fn a_texture_the_call_lets_go_again_is_given_no_zeros() {
        let textures = [
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE, 1),
            tex(0x1000, 0, LAYOUT_SHADER_RESOURCE, LAYOUT_UNDEFINED, 0),
            tex(0x2000, 0, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, 1),
        ];
        let (first, then, cleared) = batch(&textures, &[0, 2]);
        assert_eq!(cleared, [2]);
        assert_eq!(first.iter().map(|t| t.layout).collect::<Vec<_>>(), [
            [LAYOUT_UNDEFINED, LAYOUT_SHADER_RESOURCE],
            [LAYOUT_SHADER_RESOURCE, LAYOUT_UNDEFINED],
            [LAYOUT_UNDEFINED, LAYOUT_RENDER_TARGET],
        ]);
        assert_eq!(then.iter().map(|t| t.resource as usize).collect::<Vec<_>>(), [0x2000]);
        let (there, back) = copied_batch(&textures, &[0, 2]);
        assert_eq!(there.iter().map(|t| t.resource as usize).collect::<Vec<_>>(), [0x2000]);
        assert_eq!(back.len(), 1);
    }

    /// The copies' barriers leave from and return to where the title's
    /// chain of the texture ends, once for a texture named twice, and wait
    /// for all work ahead; a range that overlaps another gets none.
    #[test]
    fn zeros_are_copied_in_behind_the_titles_batch() {
        let textures = [
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, 1),
            tex(0x1000, 0, LAYOUT_UNORDERED_ACCESS, LAYOUT_GENERIC_READ, 0),
            tex(0x2000, 0, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, 1),
            ranged(0x2000, WHOLE, LAYOUT_UNORDERED_ACCESS, LAYOUT_GENERIC_READ, 0),
            tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_GENERIC_READ, 1),
        ];
        let (there, back) = copied_batch(&textures, &[0, 2, 4]);
        assert_eq!((there.len(), back.len()), (1, 1));
        let (there, back) = (there[0], back[0]);
        assert_eq!((there.resource as usize, back.resource as usize), (0x1000, 0x1000));
        assert_eq!((there.layout, back.layout), ([LAYOUT_GENERIC_READ, LAYOUT_COPY_DEST], [LAYOUT_COPY_DEST, LAYOUT_GENERIC_READ]));
        assert_eq!((there.sync, back.sync), ([SYNC_ALL, SYNC_COPY], [SYNC_COPY, textures[4].sync[1]]));
        assert_eq!((there.access[1], back.access), (ACCESS_COPY_DEST, [ACCESS_COPY_DEST, textures[4].access[1]]));
        assert_eq!((there.flags, back.flags), (0, 0), "the zeros are not discarded");
    }

    /// Zeros wait for the memory's last use where the title's entry waits
    /// for nothing; a wait the title states stays as it is.
    #[test]
    fn zeros_wait_for_what_used_the_memory_before() {
        let mut entry = tex(0x1000, 0, LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS, 1);
        for (stated, waits) in [(SYNC_NONE, SYNC_ALL), (SYNC_COMPUTE_SHADING, SYNC_COMPUTE_SHADING)] {
            entry.sync = [stated, SYNC_COMPUTE_SHADING];
            entry.access[0] = ACCESS_NO_ACCESS;
            wait_for_the_memory(&mut entry);
            assert_eq!((entry.sync, entry.access[0]), ([waits, SYNC_COMPUTE_SHADING], ACCESS_NO_ACCESS));
        }
    }

    /// The boxes of a subresource cover each row of each slice once, none
    /// taking more than the buffer of zeros holds.
    #[test]
    fn boxes_of_zeros_cover_a_subresource_once() {
        // 3840x2160 and 160x90x128 of 8 bytes a texel, one row past a
        // buffer, slices larger than it, and a single texel.
        for (height, depth, pitch) in [(2160, 1, 30720), (90, 128, 1280), (1025, 1, 8192), (1100, 3, 8192), (1, 1, 256)] {
            let mut seen = vec![0u8; (height * depth) as usize];
            for [y, z, rows, slices] in zero_boxes(height, depth, pitch) {
                assert!(u64::from(rows) * u64::from(slices) * u64::from(pitch) <= ZERO_TEXELS);
                for z in z..z + slices {
                    for y in y..y + rows {
                        seen[(z * height + y) as usize] += 1;
                    }
                }
            }
            assert!(seen.iter().all(|&n| n == 1), "{height} rows, {depth} slices of {pitch} bytes a row");
        }
        assert_eq!(zero_boxes(2160, 1, 30720).count(), 8);
        assert_eq!(zero_boxes(90, 128, 1280).count(), 2);
    }

    /// Every texture dimension the allocator places a render target in has
    /// a view kind, so no pooled target's clear is silently skipped; a
    /// buffer is no render target.
    #[test]
    fn every_texture_dimension_has_a_render_target_view_kind() {
        use windows::Win32::Graphics::Direct3D12::*;
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_TEXTURE1D, false), Some(RtvKind::Texture1D));
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_TEXTURE1D, true), Some(RtvKind::Texture1DArray));
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_TEXTURE2D, false), Some(RtvKind::Texture2D));
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_TEXTURE2D, true), Some(RtvKind::Texture2DArray));
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_TEXTURE3D, true), Some(RtvKind::Texture3D));
        assert_eq!(rtv_kind(D3D12_RESOURCE_DIMENSION_BUFFER, false), None);
    }

    /// p04-s3: the pair around a late copy out goes from where the title left the depth texture
    /// to the copy's side and back, the whole texture, as `depth_written`'s pair does for the pass.
    #[test]
    fn a_late_copy_out_takes_the_depth_texture_to_the_copy_and_back() {
        let resource = std::ptr::dangling_mut::<u8>().cast();
        let before = (LAYOUT_SHADER_RESOURCE, ACCESS_SHADER_RESOURCE, SYNC_ALL_SHADING);
        let [to, back] = copy_pair_of(resource, before);
        assert_eq!((to.layout, to.access, to.sync), ([LAYOUT_SHADER_RESOURCE, LAYOUT_COMMON], [ACCESS_SHADER_RESOURCE, ACCESS_COPY_DEST], [SYNC_ALL_SHADING, SYNC_COPY]));
        for t in [to, back] {
            assert_eq!((t.sub, t.flags, t.resource()), (WHOLE, 0, resource));
        }
        // The way back is the way there, reversed.
        let rev = |a: [u32; 2]| [a[1], a[0]];
        assert_eq!((back.layout, back.access, back.sync), (rev(to.layout), rev(to.access), rev(to.sync)));
        // A side that waits for nothing waits for all.
        let [to, back] = copy_pair_of(resource, (LAYOUT_COMMON, ACCESS_NO_ACCESS, SYNC_NONE));
        assert_eq!((to.sync, back.sync), ([SYNC_ALL, SYNC_COPY], [SYNC_COPY, SYNC_ALL]));
        assert_eq!((to.access[0], back.access[1]), (ACCESS_NO_ACCESS, ACCESS_NO_ACCESS));
    }
}
