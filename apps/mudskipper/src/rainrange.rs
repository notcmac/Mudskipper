//! The rain collision volume's height range, taken with the view it
//! belongs to (`MUD_RAIN_FOG_FIX=1`, off by default). Ported from larp
//! (larp-github deb2a0d, `larp-hle/src/rainrange.rs` and `apps/larp`
//! `hooks.rs` `rain_height_range`, GPL-3.0-or-later).
//!
//! In rain the title draws a top-down depth map of the scene around the
//! camera (the rain collision phase), and `pass_weathering_heightmap_build`
//! turns it into the map of world heights that the fog march and the
//! weathering read: height = top + depth * (bottom - top). The phase's
//! update, in the game tick, writes the view and the top and bottom
//! together. At the update/render sync the phase's prepare copies the view
//! for the depth draws, but not the top and bottom: the build reads those
//! from the phase when the render thread records it, and by then the next
//! frame's tick may have written the next frame's. A frame's depth is then
//! read with the next frame's range: the ground fog jumps for a frame
//! whenever the range changes.
//!
//! So the pair is copied where the view is, right after the prepare
//! ([`prepared`]), and the build's two reads are pointed at the copy
//! ([`read`]). The table: `mudskipper_game::hooks::RainHeightRange`.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Whether the fix is asked for (`MUD_RAIN_FOG_FIX=1`).
pub(crate) fn wanted() -> bool {
    std::env::var_os("MUD_RAIN_FOG_FIX").is_some_and(|v| v == "1")
}

/// `pass_rain_collision_render_prepare_q` as it was.
static PREPARE: AtomicUsize = AtomicUsize::new(0);
/// The range's offset in the phase object.
static RANGE_AT: AtomicUsize = AtomicUsize::new(0);
/// The top and the bottom as the phase had them at its last prepare (the
/// floats' bits), laid out as the phase has them: the title's two loads
/// read them here.
static RANGE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// The phase's prepare has copied its view for the draws: the range that
/// goes with that view is copied too.
///
/// # Safety
/// `phase` is the rain collision phase object, whose prepare just ran.
unsafe fn prepared(phase: usize) {
    let at = RANGE_AT.load(Ordering::Relaxed);
    // SAFETY: two floats of the phase object (the caller); read as bits.
    let pair = unsafe { ((phase + at) as *const [u32; 2]).read_unaligned() };
    RANGE[0].store(pair[0], Ordering::Relaxed);
    RANGE[1].store(pair[1], Ordering::Relaxed);
}

/// What the build's two calls of the phase's getter get: an address whose
/// `range_at` is the copy, so the load after each call reads the top or
/// the bottom of the last prepare.
fn read() -> usize {
    (RANGE.as_ptr() as usize).wrapping_sub(RANGE_AT.load(Ordering::Relaxed))
}

/// In place of `pass_rain_collision_render_prepare_q(phase)`: the function
/// copies the phase's view for its depth draws, then the range that goes
/// with that view is copied.
extern "system" fn rain_collision_prepared(phase: usize) -> u64 {
    // SAFETY: the function as it was, with its own argument.
    let original: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(PREPARE.load(Ordering::Acquire)) };
    let result = original(phase);
    // SAFETY: the rain collision phase object, whose prepare this is.
    unsafe { prepared(phase) };
    result
}

/// In place of `pass_rain_collision_phase_get()` at the height map build's
/// two calls: the load after each reads the copy's top or bottom.
extern "system" fn rain_height_range_read() -> usize {
    read()
}

/// Detours the rain collision phase's prepare and retargets the height
/// map build's two reads of the phase's range in the image at `base`
/// (`size` bytes) of the build `hash`: all of it or nothing, with a line.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    let Some(r) = mudskipper_game::hooks::hooks(hash).and_then(|h| h.rain_height_range.as_ref()) else {
        println!("rain fog fix: off, no hooks for this build of the title (MUD_RAIN_FOG_FIX)");
        tracing::warn!("rain fog fix (MUD_RAIN_FOG_FIX): off, no hooks for this build of the title");
        return;
    };
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &[("pass_rain_collision_render_prepare_q", &r.prepare)]) } {
        println!("rain fog fix: off, {why} (MUD_RAIN_FOG_FIX)");
        tracing::warn!("rain fog fix (MUD_RAIN_FOG_FIX): off, nothing placed: {why}");
        return;
    }
    for site in &r.reads {
        // SAFETY: inside the mapped image (checked against its size).
        if site.rva + 5 > size || unsafe { std::slice::from_raw_parts((base + site.rva) as *const u8, 5) } != site.bytes {
            println!("rain fog fix: off, the height map's call at title+{:#x} is not the code the table names (MUD_RAIN_FOG_FIX)", site.rva);
            tracing::warn!("rain fog fix (MUD_RAIN_FOG_FIX): off, the height map's call at title+{:#x} is not the code the table names", site.rva);
            return;
        }
    }
    RANGE_AT.store(r.range_at, Ordering::Relaxed);
    let f = &r.prepare;
    // SAFETY: the table is for this exact image (its hash, the entry
    // compared above), mapped at `base`, and no title code runs yet.
    if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, rain_collision_prepared as *const () as usize, &PREPARE) } {
        println!("rain fog fix: off, the rain phase's prepare at title+{:#x} not placed: {e} (MUD_RAIN_FOG_FIX)", f.rva);
        tracing::warn!("rain fog fix (MUD_RAIN_FOG_FIX): off, the rain phase's prepare at title+{:#x} not placed: {e}", f.rva);
        return;
    }
    for site in &r.reads {
        // SAFETY: a direct call of this exact image, compared above; the
        // hook has the called function's signature; no title code runs yet.
        if let Err(e) = unsafe { mudskipper_loader::call_site(base + site.rva, &site.bytes, rain_height_range_read as *const () as usize) } {
            // Compared above, so this cannot fail; were it to, the two
            // reads would be of different ranges.
            panic!("rain fog fix: the height map's call at title+{:#x} not changed after it was compared: {e}", site.rva);
        }
    }
    println!("rain fog fix: on, the rain height range is read with the view it belongs to (MUD_RAIN_FOG_FIX)");
    tracing::info!("rain fog fix (MUD_RAIN_FOG_FIX): the rain phase's prepare detoured, the height map's two reads retargeted");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reads_land_on_the_copy() {
        RANGE_AT.store(0xF50, Ordering::Relaxed);
        let mut phase = vec![0u8; 0x1000];
        phase[0xF50..0xF54].copy_from_slice(&1.5f32.to_bits().to_le_bytes());
        phase[0xF54..0xF58].copy_from_slice(&(-3.0f32).to_bits().to_le_bytes());
        // SAFETY: a buffer of the test's own, large enough.
        unsafe { prepared(phase.as_ptr() as usize) };
        let at = read() + 0xF50;
        // SAFETY: the copy, as the title's two loads read it.
        let (top, bottom) = unsafe { ((at as *const f32).read(), ((at + 4) as *const f32).read()) };
        assert_eq!((top, bottom), (1.5, -3.0));
    }
}
