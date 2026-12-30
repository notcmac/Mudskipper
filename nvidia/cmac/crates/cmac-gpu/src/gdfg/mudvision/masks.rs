//! The game's reactive and transparency masks for Mud-Vision's stash (`CMAC_AMD_MUDVISION_STEADY`'s `masks`, asked
//! for by name; AMD only, under the master). GDFG's own path is not touched: these copies go to the Mud-Vision stash
//! alone (`crate::dlssfg`'s `Of::Gdfg(_) if mv`), which then holds the levels (`crate::gdfg::stash`, frames from
//! `MV_STASH_BASE`), and the slide never reveals what they mark (`steady.hlsl`'s MASKS).
//!
//! Copied inside the FSR dispatch (`crate::fsr`), where the runtime's reads stand: the masks are then in a read layout,
//! which a copy also reads (`crate::barriers`' module note: SHADER_RESOURCE is GENERIC_READ there, with COPY_SOURCE),
//! as frame generation's copies of depth and motion are. Our copies rest as those do (non-pixel shader resource).
//! The copies are handed to the next `crate::dlssfg::dispatched` on the same thread ([`take`]), which runs right after
//! the dispatch in the same list; the present list that stashes them retires them with the frame's other copies.
//!
//! A typeless mask is copied into its typed UNORM form (the same format group, which a copy allows), so the stash's
//! view of it is valid (`crate::gdfg`'s `readable` has no arm for the 8-bit typeless forms); a typeless form with no
//! mask reading here is not copied (said once). A set unused for [`IDLE`] dispatches, or any free one once the part
//! or Mud-Vision is off, is let go, and every set is counted in Mud-Vision's memory (`memory::made` / `freed`).

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATES, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::{HostList, transition};
use crate::object::This;

/// Where our copies rest between lists (as frame generation's input copies).
pub(crate) const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// Our copies of one frame's masks (each where the game gave one).
pub(crate) struct MaskCopies {
    pub reactive: Option<ID3D12Resource>,
    pub transparency: Option<ID3D12Resource>,
    made_for: [Option<(u64, u32, i32)>; 2],
}

/// At most this many sets live (one per frame in flight; a set still named by a list or a frame's inputs is never
/// reused).
const POOL_MOST: usize = 6;
/// A free set unused for this many of our dispatches is let go (about 2 s at 120 fps).
const IDLE: u64 = 240;

/// A pool set: the copies, their bytes (as counted in `memory::made`), the dispatch it was last handed at.
struct Entry {
    set: Arc<MaskCopies>,
    bytes: u64,
    last: u64,
}

static POOL: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
/// The pool's length, read without the lock (nothing to let go: the lock is never taken while off).
static LIVE: AtomicUsize = AtomicUsize::new(0);
/// Our dispatches with the part on.
static TICK: AtomicU64 = AtomicU64::new(0);
static SAID_TYPELESS: AtomicBool = AtomicBool::new(false);

thread_local! {
    static HANDED: RefCell<Option<Arc<MaskCopies>>> = const { RefCell::new(None) };
}

/// Whether the masks are copied: Mud-Vision on with the `masks` part.
pub(crate) fn wanted() -> bool {
    super::steady::flags() & super::steady::flag::MASKS != 0 && super::on()
}

fn key(t: &ID3D12Resource) -> (u64, u32, i32) {
    // SAFETY: a live resource.
    let d = unsafe { t.GetDesc() };
    (d.Width, d.Height, d.Format.0)
}

/// The format our copy of a mask in `format` is made in (pure): a typeless form as its UNORM one (a mask is a
/// 0-1 level; the same format group, so a copy is allowed), `R32` as float, any other form as it is; None: a
/// typeless form no mask is read as here (not copied).
pub(crate) fn copy_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R8_TYPELESS => DXGI_FORMAT_R8_UNORM,
        DXGI_FORMAT_R8G8_TYPELESS => DXGI_FORMAT_R8G8_UNORM,
        DXGI_FORMAT_R16_TYPELESS => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_UNORM,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_UNORM,
        DXGI_FORMAT_R32_TYPELESS => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R32G32B32A32_TYPELESS
        | DXGI_FORMAT_R32G32B32_TYPELESS
        | DXGI_FORMAT_R32G32_TYPELESS
        | DXGI_FORMAT_R32G8X24_TYPELESS
        | DXGI_FORMAT_R24G8_TYPELESS
        | DXGI_FORMAT_B8G8R8X8_TYPELESS => return None,
        f => f,
    })
}

/// Which pool entry to use for `made_for` (pure, for the tests): a free one made for it, else a free one to
/// remake, else a new one while under [`POOL_MOST`]; `free(i)`: nobody else holds entry i.
fn pick(len: usize, fits: impl Fn(usize) -> bool, free: impl Fn(usize) -> bool) -> Option<Result<usize, Option<usize>>> {
    if let Some(i) = (0..len).find(|&i| free(i) && fits(i)) {
        return Some(Ok(i));
    }
    if len < POOL_MOST {
        return Some(Err(None));
    }
    (0..len).find(|&i| free(i)).map(|i| Err(Some(i)))
}

/// Whether a pool set is kept (pure): one held by a list or a frame always; a free one only while the part is
/// `wanted` and it was handed within [`IDLE`] dispatches of `now`.
fn kept(free: bool, last: u64, now: u64, wanted: bool) -> bool {
    !free || (wanted && now.saturating_sub(last) <= IDLE)
}

/// The free sets [`kept`] lets go, out of the pool and out of Mud-Vision's memory count.
fn trim(pool: &mut Vec<Entry>, now: u64, wanted: bool) {
    let before = pool.len();
    pool.retain(|e| {
        let keep = kept(Arc::strong_count(&e.set) == 1, e.last, now, wanted);
        if !keep {
            super::memory::freed(e.bytes);
        }
        keep
    });
    if pool.len() != before {
        tracing::debug!(let_go = before - pool.len(), left = pool.len(), wanted, "Mud-Vision: mask copies let go");
    }
    LIVE.store(pool.len(), Relaxed);
}

fn copies_for(reactive: Option<&ID3D12Resource>, transparency: Option<&ID3D12Resource>) -> Option<Arc<MaskCopies>> {
    let made_for = [reactive.map(key), transparency.map(key)];
    let now = TICK.fetch_add(1, Relaxed) + 1;
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    trim(&mut pool, now, true);
    let slot = pick(pool.len(), |i| pool[i].set.made_for == made_for, |i| Arc::strong_count(&pool[i].set) == 1)?;
    let index = match slot {
        Ok(i) => {
            pool[i].last = now;
            return Some(pool[i].set.clone());
        }
        Err(i) => i,
    };
    let mut bytes = 0u64;
    let mut like = |t: &ID3D12Resource| -> Option<Option<ID3D12Resource>> {
        // SAFETY: a live resource.
        let mut d = unsafe { t.GetDesc() };
        let Some(format) = copy_format(d.Format) else {
            if !SAID_TYPELESS.swap(true, Relaxed) {
                tracing::info!(format = d.Format.0, "Mud-Vision: a mask in a typeless form with no reading here; not copied");
            }
            return Some(None);
        };
        d.Alignment = 0;
        // (A typed copy is no depth target; a depth form keeps its flag, as before.)
        d.Flags = if format == d.Format { d.Flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL } else { D3D12_RESOURCE_FLAG_NONE };
        d.Format = format;
        bytes += super::inputs::placed_bytes(&d);
        Some(Some(crate::dlssfg::texture(&d, REST)?))
    };
    let reactive = match reactive {
        Some(t) => like(t)?,
        None => None,
    };
    let transparency = match transparency {
        Some(t) => like(t)?,
        None => None,
    };
    if reactive.is_none() && transparency.is_none() {
        return None;
    }
    let made = Arc::new(MaskCopies { reactive, transparency, made_for });
    super::memory::made(bytes);
    tracing::debug!(?made_for, bytes, "Mud-Vision: copies of the game's reactive and transparency masks made");
    let entry = Entry { set: made.clone(), bytes, last: now };
    match index {
        Some(i) => {
            super::memory::freed(pool[i].bytes);
            pool[i] = entry;
        }
        None => pool.push(entry),
    }
    LIVE.store(pool.len(), Relaxed);
    Some(made)
}

/// Inside the FSR dispatch (`crate::fsr`): the masks the title gave (title handles and host resources, each in a
/// read layout the runtime reads it in) copied, and handed to this thread's next [`take`]. Nothing when not
/// [`wanted`] or no mask was given (and then the free sets left from a time it was are let go).
pub(crate) fn at_dispatch(list: &HostList, given: [(This, Option<&ID3D12Resource>); 2]) {
    HANDED.with(|h| h.borrow_mut().take());
    if !wanted() {
        if LIVE.load(Relaxed) != 0 {
            trim(&mut POOL.lock().unwrap_or_else(|e| e.into_inner()), TICK.load(Relaxed), false);
        }
        return;
    }
    let [(rh, r), (th, t)] = given;
    if r.is_none() && t.is_none() {
        return;
    }
    let Some(copies) = copies_for(r, t) else { return };
    const COPY_SOURCE: u32 = 0x800;
    let pairs = [(rh, r, copies.reactive.as_ref()), (th, t, copies.transparency.as_ref())];
    for (handle, source, copy) in pairs {
        let (Some(source), Some(copy)) = (source, copy) else { continue };
        crate::list::uses(list, handle, COPY_SOURCE);
        // SAFETY: an open host list; the title's mask in a read layout a copy reads too (module note); ours at rest.
        unsafe {
            list.list.ResourceBarrier(&[transition(copy, REST, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.list.CopyResource(copy, source);
            list.list.ResourceBarrier(&[transition(copy, D3D12_RESOURCE_STATE_COPY_DEST, REST)]);
        }
    }
    list.hold(Box::new(copies.clone()));
    HANDED.with(|h| *h.borrow_mut() = Some(copies));
}

/// The masks [`at_dispatch`] copied on this thread for the dispatch now being answered, once.
pub(crate) fn take() -> Option<Arc<MaskCopies>> {
    HANDED.with(|h| h.borrow_mut().take())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_set_is_never_reused_and_the_pool_is_bounded() {
        // (A free set made for these masks: reused.)
        assert_eq!(pick(3, |i| i == 1, |_| true), Some(Ok(1)));
        // (The fitting one held: a new one.)
        assert_eq!(pick(3, |i| i == 1, |i| i != 1), Some(Err(None)));
        // (Full: a free one remade; all held: none, the frame goes without masks.)
        assert_eq!(pick(POOL_MOST, |_| false, |i| i == 4), Some(Err(Some(4))));
        assert_eq!(pick(POOL_MOST, |_| true, |_| false), None);
    }

    #[test]
    fn unused_sets_are_let_go_and_held_ones_never() {
        // (In use lately: kept; idle past IDLE: let go; held by a list: kept whatever the time or the part.)
        assert!(kept(true, 100, 100 + IDLE, true));
        assert!(!kept(true, 100, 101 + IDLE, true));
        assert!(kept(false, 0, 10_000, true));
        // (The part or Mud-Vision off: every free set let go, held ones once their lists have run.)
        assert!(!kept(true, 100, 100, false));
        assert!(kept(false, 100, 100, false));
    }

    #[test]
    fn typeless_masks_are_copied_as_a_form_the_stash_reads() {
        assert_eq!(copy_format(DXGI_FORMAT_R8_TYPELESS), Some(DXGI_FORMAT_R8_UNORM));
        assert_eq!(copy_format(DXGI_FORMAT_R8G8_TYPELESS), Some(DXGI_FORMAT_R8G8_UNORM));
        assert_eq!(copy_format(DXGI_FORMAT_R16_TYPELESS), Some(DXGI_FORMAT_R16_UNORM));
        // (Typed forms as they were.)
        assert_eq!(copy_format(DXGI_FORMAT_R8_UNORM), Some(DXGI_FORMAT_R8_UNORM));
        assert_eq!(copy_format(DXGI_FORMAT_R16_FLOAT), Some(DXGI_FORMAT_R16_FLOAT));
        // (No mask reading for these: not copied.)
        assert_eq!(copy_format(DXGI_FORMAT_R24G8_TYPELESS), None);
        assert_eq!(copy_format(DXGI_FORMAT_R32G32_TYPELESS), None);
    }

    #[test]
    fn nothing_is_handed_without_the_part() {
        assert!(take().is_none());
    }
}
