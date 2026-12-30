//! The game's reactive and transparency masks for Mud-Vision's stash (`CMAC_AMD_MUDVISION_STEADY`'s `masks`, asked
//! for by name; AMD only, under the master). GDFG's own path is not touched: these copies go to the Mud-Vision stash
//! alone (`crate::dlssfg`'s `Of::Gdfg(_) if mv`), which then holds the levels (`crate::gdfg::stash`, frames from
//! `MV_STASH_BASE`), and the slide never reveals what they mark (`steady.hlsl`'s MASKS).
//!
//! Copied inside the FSR dispatch (`crate::fsr`), where the runtime's reads stand: the masks are then in a read layout,
//! which a copy also reads (`crate::barriers`' module note: SHADER_RESOURCE is GENERIC_READ there, with COPY_SOURCE),
//! as frame generation's copies of depth and motion are. Our copies rest as those do (non-pixel shader resource).
//! The copies are handed to the next `crate::dlssfg::dispatched` on the same thread ([`take`]), which runs right after
//! the dispatch in the same list.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATES, ID3D12Resource};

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

static POOL: Mutex<Vec<Arc<MaskCopies>>> = Mutex::new(Vec::new());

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

fn copies_for(reactive: Option<&ID3D12Resource>, transparency: Option<&ID3D12Resource>) -> Option<Arc<MaskCopies>> {
    let made_for = [reactive.map(key), transparency.map(key)];
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let slot = pick(pool.len(), |i| pool[i].made_for == made_for, |i| Arc::strong_count(&pool[i]) == 1)?;
    let index = match slot {
        Ok(i) => return Some(pool[i].clone()),
        Err(i) => i,
    };
    let like = |t: &ID3D12Resource| {
        // SAFETY: a live resource.
        let mut d = unsafe { t.GetDesc() };
        d.Alignment = 0;
        d.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        crate::dlssfg::texture(&d, REST)
    };
    let made = Arc::new(MaskCopies {
        reactive: match reactive {
            Some(t) => Some(like(t)?),
            None => None,
        },
        transparency: match transparency {
            Some(t) => Some(like(t)?),
            None => None,
        },
        made_for,
    });
    tracing::debug!(?made_for, "Mud-Vision: copies of the game's reactive and transparency masks made");
    match index {
        Some(i) => pool[i] = made.clone(),
        None => pool.push(made.clone()),
    }
    Some(made)
}

/// Inside the FSR dispatch (`crate::fsr`): the masks the title gave (title handles and host resources, each in a
/// read layout the runtime reads it in) copied, and handed to this thread's next [`take`]. Nothing when not
/// [`wanted`] or no mask was given.
pub(crate) fn at_dispatch(list: &HostList, given: [(This, Option<&ID3D12Resource>); 2]) {
    HANDED.with(|h| h.borrow_mut().take());
    if !wanted() {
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
    fn nothing_is_handed_without_the_part() {
        assert!(take().is_none());
    }
}
