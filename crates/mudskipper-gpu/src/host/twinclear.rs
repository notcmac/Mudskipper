//! Depth clears and the twins of depth textures shaders also write (R4 of
//! the speed list's render sweep, 2026-12-12).
//!
//! A depth clear of a texture with a colour twin ([`crate::resource::Twin`])
//! marks the twin behind (`HostList::twin_use`), and the next use of the twin
//! as unordered access copies the depth texture into it first (in the list,
//! or by the list's prelude). For a texture with a stencil plane that copy is
//! the stencil plane's alone (`record_twin_copy`): nothing gives the depth
//! plane's twin ([`crate::resource::Twin::plane`]) what the clear wrote, so
//! shaders that use it next see the bytes from before the clear, and the pass
//! that draws the twin into the plane (`HostList::pass_plane`) puts them back
//! over the cleared plane wherever the shaders did not write.
//!
//! Counted always (atomics, one line every [`LINE_SECS`] seconds once
//! anything was counted, [`line`]). With `MUD_PLANE_TWIN_CLEAR` (off by
//! default; `MUD_AB` can pick it) the depth plane's twin is cleared with the
//! depth plane, to the same value, in the same view and rectangles
//! ([`HostList::depth_cleared`]).

use super::*;
use std::sync::atomic::{AtomicU8, AtomicU64};

/// Whether the depth plane's twin is cleared with the depth plane
/// (`MUD_PLANE_TWIN_CLEAR`, off; `MUD_AB` can pick it).
pub(crate) fn fix_on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_PLANE_TWIN_CLEAR") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_PLANE_TWIN_CLEAR"))
}

/// A twin's state since the last depth clear of its texture ([`step`]).
pub(crate) mod state {
    /// The twins hold what the clear wrote, or will before their next use.
    pub(crate) const CLEAN: u8 = 0;
    /// The depth texture was cleared; its twins were not given the clear
    /// (yet: a colour twin alone gets it at its next use).
    pub(crate) const CLEARED: u8 = 1;
    /// A depth plane's twin lacking a clear was used since.
    pub(crate) const STALE_USED: u8 = 2;

    /// What happens to a twin.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Event {
        /// A depth clear of its texture; `fixed`: the depth plane's twin
        /// was cleared with it.
        Clear { fixed: bool },
        /// A use of the twin as unordered access (seen by `twin_use`).
        Use,
        /// The depth plane's twin drawn into the depth plane.
        PlaneDrawn,
    }

    /// What a step counts.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Outcome {
        None,
        /// A use after a clear, the twin given the clear first (the copy
        /// into the twin, in the list or its prelude).
        Fresh,
        /// A use after a clear, the depth plane's twin not given it.
        Stale,
        /// A depth plane's twin lacking a clear drawn over the plane.
        StaleDrawn,
    }

    /// The next state of a twin in `state` at `event`, and what it counts.
    /// `plane`: the texture has a depth plane's twin (a stencil plane).
    pub(crate) fn step(state: u8, event: Event, plane: bool) -> (u8, Outcome) {
        match event {
            Event::Clear { fixed } => (if plane && fixed { CLEAN } else { CLEARED }, Outcome::None),
            Event::Use => match state {
                CLEARED if plane => (STALE_USED, Outcome::Stale),
                CLEARED => (CLEAN, Outcome::Fresh),
                _ => (state, Outcome::None),
            },
            Event::PlaneDrawn => match state {
                CLEARED | STALE_USED if plane => (CLEAN, Outcome::StaleDrawn),
                _ => (state, Outcome::None),
            },
        }
    }
}

/// Since the start: depth clears of textures with a twin, of them with a
/// depth plane's twin; uses after a clear given it first ([`Outcome::Fresh`],
/// of them copied in the list), uses with the depth plane's twin lacking it,
/// stale depth plane twins drawn over their planes, and depth plane twins
/// cleared with their planes (`MUD_PLANE_TWIN_CLEAR`).
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
const CLEARS: usize = 0;
const PLANE_CLEARS: usize = 1;
const FRESH: usize = 2;
const FRESH_COPIED: usize = 3;
const STALE: usize = 4;
const STALE_DRAWN: usize = 5;
const FIXED: usize = 6;

use state::{Event, Outcome};

/// Steps the state of `twin` at `event` and counts the outcome.
fn note(cell: &AtomicU8, event: Event, plane: bool) -> Outcome {
    let mut outcome = Outcome::None;
    let _ = cell.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |s| {
        let (next, o) = state::step(s, event, plane);
        outcome = o;
        Some(next)
    });
    outcome
}

/// `twin` used as unordered access (`HostList::twin_use`); `copied`: the
/// depth texture was copied into it in the list just now.
pub(crate) fn twin_used(twin: &crate::resource::Twin, copied: bool) {
    match note(&twin.cleared, Event::Use, twin.plane.is_some()) {
        Outcome::Fresh => {
            COUNTS[FRESH].fetch_add(1, Ordering::Relaxed);
            if copied {
                COUNTS[FRESH_COPIED].fetch_add(1, Ordering::Relaxed);
            }
        }
        Outcome::Stale => {
            COUNTS[STALE].fetch_add(1, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// The depth plane's twin of `twin` drawn into the plane
/// (`HostList::pass_plane`).
pub(crate) fn plane_drawn(twin: &crate::resource::Twin) {
    if note(&twin.cleared, Event::PlaneDrawn, twin.plane.is_some()) == Outcome::StaleDrawn {
        COUNTS[STALE_DRAWN].fetch_add(1, Ordering::Relaxed);
    }
}

/// Seconds between two of [`line`]'s lines.
const LINE_SECS: u64 = 10;

/// The counts as one line, at most every [`LINE_SECS`] seconds and only once
/// a clear of a twinned texture was counted (called with the frame-rate line).
pub(crate) fn line() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let clears = COUNTS[CLEARS].load(Ordering::Relaxed);
    if clears == 0 {
        return;
    }
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if last.is_some_and(|l| now.duration_since(l).as_secs() < LINE_SECS) {
            return;
        }
        *last = Some(now);
    }
    let c = |i: usize| COUNTS[i].load(Ordering::Relaxed);
    tracing::info!(
        "depth clears and twins (R4, MUD_PLANE_TWIN_CLEAR {}): since the start {clears} depth clears of textures with a twin, \
         {} of them with a depth plane twin; twin uses after a clear: {} given it first ({} copied in the list, the rest at submission), \
         {} with the depth plane twin lacking it; {} depth plane twins lacking a clear drawn over their planes; \
         {} depth plane twins cleared with their planes (fix)",
        if fix_on() { "on" } else { "off" },
        c(PLANE_CLEARS),
        c(FRESH),
        c(FRESH_COPIED),
        c(STALE),
        c(STALE_DRAWN),
        c(FIXED)
    );
}

/// Views of depth plane twins being cleared, in a ring ([`ClearViews`]).
/// shortcut: a view must last until its list has run; with a clear or two
/// of such a texture a frame the ring is far from coming round.
const CLEAR_VIEWS: u32 = 256;

/// The heaps a clear of unordered access names its view in: one the shader
/// sees (bound for the clear) and one only the CPU sees, slot for slot.
struct ClearViews {
    shown: ID3D12DescriptorHeap,
    hidden: ID3D12DescriptorHeap,
    step: u32,
    next: AtomicU32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for ClearViews {}
// SAFETY: as above.
unsafe impl Sync for ClearViews {}

fn clear_views() -> Option<&'static ClearViews> {
    static VIEWS: OnceLock<Option<ClearViews>> = OnceLock::new();
    VIEWS
        .get_or_init(|| {
            let host = host()?;
            let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
            let heap = |flags| D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: CLEAR_VIEWS,
                Flags: flags,
                NodeMask: 0,
            };
            // SAFETY: plain heap creation and a query.
            unsafe {
                Some(ClearViews {
                    shown: host
                        .device
                        .CreateDescriptorHeap(&heap(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE))
                        .ok()?,
                    hidden: host.device.CreateDescriptorHeap(&heap(D3D12_DESCRIPTOR_HEAP_FLAG_NONE)).ok()?,
                    step: host.device.GetDescriptorHandleIncrementSize(kind),
                    next: AtomicU32::new(0),
                })
            }
        })
        .as_ref()
}

/// The unordered access view of a depth plane twin described by `of` that
/// covers what depth view `view` covers (the whole first mip without one);
/// `None` for views of other dimensions.
fn plane_view(
    of: &D3D12_RESOURCE_DESC,
    view: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>,
) -> Option<D3D12_UNORDERED_ACCESS_VIEW_DESC> {
    // An R16 typeless twin (53) holds steps, written as R16_UINT (57); an
    // R32 typeless one floats (R32_FLOAT, 41), as the plane pass reads them.
    let format = DXGI_FORMAT(if of.Format.0 == 53 { 57 } else { 41 });
    let slices = u32::from(of.DepthOrArraySize);
    let (mip, first, count) = match view {
        None => (0, 0, slices),
        Some(v) if v.ViewDimension == D3D12_DSV_DIMENSION_TEXTURE2D => {
            // SAFETY: the union's member the dimension names.
            (unsafe { v.Anonymous.Texture2D.MipSlice }, 0, 1)
        }
        Some(v) if v.ViewDimension == D3D12_DSV_DIMENSION_TEXTURE2DARRAY => {
            // SAFETY: as above.
            let a = unsafe { v.Anonymous.Texture2DArray };
            (a.MipSlice, a.FirstArraySlice, a.ArraySize)
        }
        Some(_) => return None,
    };
    if mip >= u32::from(of.MipLevels) || first >= slices {
        return None;
    }
    let count = count.min(slices - first);
    Some(D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_UAV {
                MipSlice: mip,
                FirstArraySlice: first,
                ArraySize: count,
                PlaneSlice: 0,
            },
        },
    })
}

/// The 16-bit steps a depth plane twin of steps holds for depth `depth`
/// (the plane pass reads them back as `steps / 65535`).
fn depth_steps(depth: f32) -> u32 {
    (depth.clamp(0.0, 1.0) * 65535.0).round() as u32
}

impl HostList {
    /// The title cleared depth texture `resource` (`ClearDepthStencilView`,
    /// already recorded; `flags` bit 0: the depth plane) through depth view
    /// `view` in `rects` (all of the view if empty): counted if it has a
    /// twin, and with `MUD_PLANE_TWIN_CLEAR` its depth plane's twin, if it
    /// has one, cleared to `depth` in the same view and rectangles.
    pub(crate) fn depth_cleared(
        &self,
        resource: crate::object::This,
        flags: u32,
        depth: f32,
        view: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>,
        rects: &[RECT],
    ) {
        const DEPTH: u32 = 1;
        if flags & DEPTH == 0 {
            return;
        }
        let Some(twin) = crate::resource::twin(resource) else {
            return;
        };
        COUNTS[CLEARS].fetch_add(1, Ordering::Relaxed);
        let fixed = match &twin.plane {
            Some(plane) => {
                COUNTS[PLANE_CLEARS].fetch_add(1, Ordering::Relaxed);
                fix_on() && self.clear_plane(plane, depth, view, rects)
            }
            None => false,
        };
        if fixed {
            COUNTS[FIXED].fetch_add(1, Ordering::Relaxed);
        }
        note(&twin.cleared, Event::Clear { fixed }, twin.plane.is_some());
    }

    /// Clears depth plane twin `plane` to `depth` in what depth view `view`
    /// covers, in `rects`: with a heap of ours bound for the clear, so the
    /// title's are bound again before its next draw
    /// ([`HostList::take_title_state_lost`]). Whether it was recorded.
    fn clear_plane(
        &self,
        plane: &std::sync::Arc<crate::resource::HostTexture>,
        depth: f32,
        view: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>,
        rects: &[RECT],
    ) -> bool {
        const UNORDERED_ACCESS: u32 = 0x8;
        let (Some(host), Some(views)) = (host(), clear_views()) else {
            return false;
        };
        // SAFETY: a live texture.
        let of = unsafe { plane.texture.GetDesc() };
        let Some(desc) = plane_view(&of, view) else {
            return false;
        };
        self.settle(plane, UNORDERED_ACCESS);
        let slot = views.next.fetch_add(1, Ordering::Relaxed) % CLEAR_VIEWS;
        let offset = (slot * views.step) as usize;
        // SAFETY: queries of live heaps.
        let (shown_cpu, shown_gpu, hidden_cpu) = unsafe {
            (
                views.shown.GetCPUDescriptorHandleForHeapStart().ptr + offset,
                views.shown.GetGPUDescriptorHandleForHeapStart().ptr + offset as u64,
                views.hidden.GetCPUDescriptorHandleForHeapStart().ptr + offset,
            )
        };
        let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: shown_gpu };
        let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: hidden_cpu };
        // Whatever shaders wrote the twin before, first; the clear before
        // whatever reads it after.
        let wait = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };
        // SAFETY: slots of our heaps; an open list and a live texture in the
        // unordered access state; the heaps live as long as the process.
        unsafe {
            for at in [shown_cpu, hidden_cpu] {
                host.device.CreateUnorderedAccessView(
                    &plane.texture,
                    None::<&ID3D12Resource>,
                    Some(&desc),
                    D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at },
                );
            }
            self.list.ResourceBarrier(std::slice::from_ref(&wait));
            self.list.SetDescriptorHeaps(&[Some(views.shown.clone())]);
            if of.Format.0 == 53 {
                let steps = depth_steps(depth);
                self.list
                    .ClearUnorderedAccessViewUint(gpu, cpu, &plane.texture, &[steps; 4], rects);
            } else {
                self.list
                    .ClearUnorderedAccessViewFloat(gpu, cpu, &plane.texture, &[depth; 4], rects);
            }
            self.list.ResourceBarrier(std::slice::from_ref(&wait));
        }
        self.title_state_lost.store(true, Ordering::Release);
        self.changed_something();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::state::{CLEAN, CLEARED, Event, Outcome, STALE_USED, step};
    use super::{depth_steps, plane_view};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    #[test]
    fn a_plane_twin_used_after_a_clear_is_stale_once() {
        let (s, o) = step(CLEAN, Event::Clear { fixed: false }, true);
        assert_eq!((s, o), (CLEARED, Outcome::None));
        let (s, o) = step(s, Event::Use, true);
        assert_eq!((s, o), (STALE_USED, Outcome::Stale));
        // Counted once a clear.
        assert_eq!(step(s, Event::Use, true), (STALE_USED, Outcome::None));
        // Drawn over the plane: the plane holds the twin's bytes again.
        assert_eq!(step(s, Event::PlaneDrawn, true), (CLEAN, Outcome::StaleDrawn));
    }

    #[test]
    fn a_plane_twin_drawn_before_any_use_after_a_clear_is_counted() {
        // (`MUD_PLANE_NOW=0`: the pass of a use before the clear runs when
        // the list closes, after it.)
        let (s, _) = step(CLEAN, Event::Clear { fixed: false }, true);
        assert_eq!(step(s, Event::PlaneDrawn, true), (CLEAN, Outcome::StaleDrawn));
    }

    #[test]
    fn a_fixed_clear_leaves_the_plane_twin_clean() {
        let (s, _) = step(CLEAN, Event::Clear { fixed: true }, true);
        assert_eq!(s, CLEAN);
        assert_eq!(step(s, Event::Use, true), (CLEAN, Outcome::None));
        assert_eq!(step(s, Event::PlaneDrawn, true), (CLEAN, Outcome::None));
        // A later clear without the fix is stale again.
        let (s, _) = step(STALE_USED, Event::Clear { fixed: false }, true);
        assert_eq!(s, CLEARED);
    }

    #[test]
    fn a_twin_without_a_plane_gets_the_clear_by_its_copy() {
        let (s, _) = step(CLEAN, Event::Clear { fixed: false }, false);
        assert_eq!(s, CLEARED);
        assert_eq!(step(s, Event::Use, false), (CLEAN, Outcome::Fresh));
        assert_eq!(step(CLEARED, Event::PlaneDrawn, false), (CLEARED, Outcome::None));
        assert_eq!(step(CLEAN, Event::Use, false), (CLEAN, Outcome::None));
    }

    #[test]
    fn depth_steps_match_the_plane_pass() {
        assert_eq!(depth_steps(0.0), 0);
        assert_eq!(depth_steps(1.0), 65535);
        assert_eq!(depth_steps(2.0), 65535);
        assert_eq!(depth_steps(-1.0), 0);
        // The pass reads steps * asfloat(0x37800080) (1/65535).
        let back = depth_steps(0.5) as f32 * f32::from_bits(0x3780_0080);
        assert!((back - 0.5).abs() < 1.0 / 65535.0);
    }

    fn texture(format: i32, slices: u16, mips: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 64,
            Height: 64,
            DepthOrArraySize: slices,
            MipLevels: mips,
            Format: DXGI_FORMAT(format),
            ..Default::default()
        }
    }

    fn array_of(v: &D3D12_UNORDERED_ACCESS_VIEW_DESC) -> (i32, u32, u32, u32) {
        // SAFETY: every view made is of an array.
        let a = unsafe { v.Anonymous.Texture2DArray };
        (v.Format.0, a.MipSlice, a.FirstArraySlice, a.ArraySize)
    }

    #[test]
    fn plane_views_cover_what_the_depth_view_covers() {
        // No depth view: the first mip, every slice; steps as R16_UINT.
        let whole = plane_view(&texture(53, 6, 3), None).unwrap();
        assert_eq!(array_of(&whole), (57, 0, 0, 6));
        // Floats as R32_FLOAT.
        let mut one = D3D12_DEPTH_STENCIL_VIEW_DESC {
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        one.Anonymous.Texture2D.MipSlice = 2;
        assert_eq!(array_of(&plane_view(&texture(39, 1, 3), Some(&one)).unwrap()), (41, 2, 0, 1));
        // A slice range, cut at the last slice.
        let mut some = D3D12_DEPTH_STENCIL_VIEW_DESC {
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
            ..Default::default()
        };
        some.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_DSV {
            MipSlice: 1,
            FirstArraySlice: 4,
            ArraySize: 10,
        };
        assert_eq!(array_of(&plane_view(&texture(53, 6, 3), Some(&some)).unwrap()), (57, 1, 4, 2));
        // Out of range or of another dimension: none.
        some.Anonymous.Texture2DArray.FirstArraySlice = 6;
        assert!(plane_view(&texture(53, 6, 3), Some(&some)).is_none());
        one.Anonymous.Texture2D.MipSlice = 3;
        assert!(plane_view(&texture(39, 1, 3), Some(&one)).is_none());
        let ms = D3D12_DEPTH_STENCIL_VIEW_DESC {
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DMS,
            ..Default::default()
        };
        assert!(plane_view(&texture(39, 1, 1), Some(&ms)).is_none());
    }
}
