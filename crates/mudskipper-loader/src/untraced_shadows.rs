//! The title's ray-traced shadows of moving things kept off while host ray
//! tracing does not trace the shadows (`MUD_RT_UNTRACED_SHADOWS`, on by
//! default since 2026-12-14: the user's drive 14:53, the shadow flicker
//! is gone; the user: yes. `0` or `off` turns it off).
//!
//! Why (F2 pictures of the 2026-12-14 13:19 drive, `MUD_RT_HOST=1` and
//! `MUD_RT_PARTS=reflect`): the soft edges of the local lights' pools and of
//! their shadows flickered at an exact 30 Hz odd/even beat (16x16 blocks
//! 11 to 14 levels apart, flipping every frame), the rest steady. The title's
//! local-light ray-traced shadow chain still runs then (the checkerboard
//! trace 559d9f0184e15fe3, the mixed trace 0873f80dd84a3c5c, the mask
//! 5cf00dc39042edaf, the denoiser 0ea6fac38d096770), each on its own
//! translation, whose walk reads a structure of zeros (`MUD_RT_PARTS`): every
//! ray misses, "lit". The checkerboard trace traces one pixel of each pair
//! per 8x8 tile, the other one each frame, so in a penumbra the traced half
//! says lit while the other takes the shadow map's and denoised value. With
//! `MUD_RT_PARTS=reflect,shadow` the light was steady (2026-12-13).
//!
//! What the title does (the title's executable 1.0.2.1, image offsets; read
//! from its code, 2026-12-14):
//!
//! - +0x5b28110, called when the local lights' shadow atlas is made
//!   (+0xcc1a70, from the settings: `title_quality`), copies three settings
//!   into the renderer's globals: `rtDynamicShadows` (settings +0x141, one
//!   byte) into +0x84ce860, and `rtLocalShadows != 0` (+0x13c) into
//!   +0x8d59c28 and +0x8d59c29. It is their only writer.
//! - The console build runs `rtLocalShadows` 0 and `rtDynamicShadows` on
//!   (the live levels' log line; the settings file has
//!   `rtDynamicShadows` true), so the chain above is the moving things'
//!   one: +0x1429220, which records it, returns at once when +0x84ce860 is
//!   0, and each local light's set-up takes its shadow-map path when all
//!   three globals are 0 (`if (!c28 && !c29) { if (!dynamic) goto ... }` at
//!   its five sites; +0x55bc740, a light's "traced" bit, is false then too).
//!   The title's own lowest ray-tracing level has it off (cmac's level 1,
//!   `apps/mudskipper/src/launcher/cmac.rs`).
//!
//! The patch: `mov cl, [rax+141h]` at +0x5b28119 becomes `xor ecx, ecx` and
//! a 4-byte nop, so +0x84ce860 is 0 for the run: the title records none of
//! the chain and shades its local lights from its shadow maps alone, the same
//! every frame. The settings object is not changed: the settings file keeps
//! its own value and nothing of this outlives the run (a hold of the setting
//! through `title_quality` would be saved by the title with its settings).
//! The bytes from the function's start are compared first; another build of
//! the title is left alone and said so.
//!
//! Asked only where it fixes something ([`wanted`]): the switch on (unset is
//! on), host ray tracing asked (`MUD_RT_HOST=1`) and its parts without the
//! shadows (`MUD_RT_PARTS`, `mudskipper_gpu`'s `rt::parts`). With the shadows
//! traced (`reflect,shadow`, `all`) or ray tracing off nothing changes (with
//! it fully off the same chain probably runs with every ray missing and may
//! flicker the same way: untested, and left as it is). It is made
//! once at load, so `MUD_AB` cannot switch it frame by frame: the global is
//! read where lights and moving things are set up for it, not every frame.

use crate::frame_rate::Patched;
use crate::resolution::Site;

/// +0x5b28110 from its start to the `rtLocalShadows` compare: `sub rsp,
/// 28h ; call +0x504c1b0 (the settings getter's thunk) ; mov cl, [rax+141h]
/// ; mov [+0x84ce860], cl ; xor ecx, ecx ; cmp dword [rax+13ch], 0`.
pub const SETTER: Site = Site {
    at: 0x5b2_8110,
    what: "the ray-traced shadow settings' copy into the renderer",
    bytes: &[
        0x48, 0x83, 0xec, 0x28, 0xe8, 0x97, 0x40, 0x52, 0xff, 0x8a, 0x88, 0x41, 0x01, 0x00, 0x00, 0x88, 0x0d, 0x3b, 0x67, 0x9a,
        0x02, 0x31, 0xc9, 0x83, 0xb8, 0x3c, 0x01, 0x00, 0x00, 0x00,
    ],
};

/// The `mov cl, [rax+141h]` of [`SETTER`]: what is written over.
pub const LOAD: Site = Site { at: 0x5b2_8119, what: "the moving things' ray-traced shadow setting read", bytes: &[0x8a, 0x88, 0x41, 0x01, 0x00, 0x00] };

/// `xor ecx, ecx ; nop dword [rax+0]`: 0 in its place (the flags it sets are
/// set again by the `cmp` before the only jump).
pub const ZERO: [u8; 6] = [0x31, 0xc9, 0x0f, 0x1f, 0x40, 0x00];

/// Whether the switch's text turns it on: unset or anything but `0`, `off`
/// or `false`. On by default since 2026-12-14 (the user's drive 14:53: the
/// shadow flicker is gone; the user: yes). It still acts only where
/// [`wanted`] says, and patches the title in memory alone: the saved game
/// settings are untouched.
pub fn switch_on(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off" | "false"))
}

/// Whether the patch is wanted: the switch ([`switch_on`]) on, host ray
/// tracing asked, and the shadows not among the parts it traces
/// (`shadows_traced`, `mudskipper_gpu::rt::shadows_traced_asked`).
pub fn wanted(switch: Option<&str>, host_asked: bool, shadows_traced: bool) -> bool {
    switch_on(switch) && host_asked && !shadows_traced
}

/// Makes the copy of `rtDynamicShadows` into the renderer write 0.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize) -> Patched {
    // SAFETY: the caller's promise.
    match unsafe { crate::resolution::matches(base, size, &SETTER) } {
        Patched::Done => {}
        other => return other,
    }
    // SAFETY: the caller's promise; the bytes were compared above.
    unsafe { crate::resolution::write(base, size, &LOAD, &ZERO) }
}

/// Reads the switch and applies the patch where [`wanted`]; a line in the
/// log and on standard output when asked.
///
/// # Safety
/// As [`apply`].
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize, host_asked: bool, shadows_traced: bool) {
    let switch = std::env::var("MUD_RT_UNTRACED_SHADOWS").ok();
    if !switch_on(switch.as_deref()) {
        return;
    }
    if !wanted(switch.as_deref(), host_asked, shadows_traced) {
        // (Said only when set by hand: unset, the default, it is a line in
        // every run without host ray tracing.)
        if switch.is_none() {
            return;
        }
        tracing::info!(
            host_asked,
            shadows_traced,
            "untraced shadows (MUD_RT_UNTRACED_SHADOWS): nothing changed, host ray tracing is not asked or traces the shadows"
        );
        return;
    }
    // SAFETY: the caller's promise.
    let done = unsafe { apply(base, size) };
    let at = format!("{:#x}", LOAD.at);
    match done {
        Patched::Done => tracing::warn!(
            site = %at,
            "untraced shadows (MUD_RT_UNTRACED_SHADOWS): the title's ray-traced shadows of moving things are off for the run \
             (its renderer's copy of rtDynamicShadows reads 0; the settings keep theirs): its local lights' checkerboard \
             shadow trace, mask and denoiser are not recorded and their shadows come from the shadow maps alone, as \
             host ray tracing does not trace the shadows (MUD_RT_PARTS)"
        ),
        Patched::Differs => tracing::warn!(
            site = %at,
            "untraced shadows: not patched, the title's bytes are not the ones expected (another build?)"
        ),
        Patched::Failed(why) => tracing::warn!(site = %at, why, "untraced shadows: not patched"),
    }
    println!("untraced shadows: title+{at}: {done:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_read() {
        // On by default (2026-12-14).
        for on in [None, Some(""), Some("1"), Some(" on "), Some("true"), Some("yes")] {
            assert!(switch_on(on), "{on:?}");
        }
        for off in ["0", " off ", "false"] {
            assert!(!switch_on(Some(off)), "{off}");
        }
    }

    #[test]
    fn wanted_only_where_the_shadows_are_not_traced() {
        // The user's setting: host ray tracing, reflections alone; on by
        // default, or set.
        assert!(wanted(None, true, false));
        assert!(wanted(Some("1"), true, false));
        // Turned off by hand.
        assert!(!wanted(Some("0"), true, false));
        assert!(!wanted(Some("off"), true, false));
        // Unset, nothing changes with the shadows traced or ray tracing off.
        assert!(!wanted(None, true, true));
        assert!(!wanted(None, false, false));
        // The shadows traced (reflect,shadow; all): nothing changes.
        assert!(!wanted(Some("1"), true, true));
        // Ray tracing off: nothing changes.
        assert!(!wanted(Some("1"), false, false));
        assert!(!wanted(Some("1"), false, true));
    }

    #[test]
    fn the_sites_agree() {
        // The load written over is inside the bytes compared, where they
        // have it; the call goes to the getter's thunk and the store to the
        // renderer's global.
        let off = LOAD.at - SETTER.at;
        assert_eq!(&SETTER.bytes[off..off + LOAD.bytes.len()], LOAD.bytes);
        assert_eq!(ZERO.len(), LOAD.bytes.len());
        let call = i32::from_le_bytes(SETTER.bytes[5..9].try_into().unwrap());
        assert_eq!((SETTER.at + 9) as i64 + i64::from(call), 0x504_c1b0);
        let store = i32::from_le_bytes(SETTER.bytes[17..21].try_into().unwrap());
        assert_eq!((SETTER.at + 21) as i64 + i64::from(store), 0x84c_e860);
    }

    #[cfg(windows)]
    #[test]
    fn only_the_load_changes() {
        // A buffer of 64 bytes standing for the image from the site on: the
        // image's base as far before it as the site is in the image.
        let mut there = [0xccu8; 64];
        there[..SETTER.bytes.len()].copy_from_slice(SETTER.bytes);
        let base = (there.as_mut_ptr() as usize).wrapping_sub(SETTER.at);
        let size = SETTER.at + there.len();
        // SAFETY: only the buffer is read and written (the sites are in it).
        assert_eq!(unsafe { apply(base, size) }, Patched::Done);
        let mut want = SETTER.bytes.to_vec();
        let off = LOAD.at - SETTER.at;
        want[off..off + ZERO.len()].copy_from_slice(&ZERO);
        assert_eq!(&there[..want.len()], &want[..]);
        assert!(there[want.len()..].iter().all(|&b| b == 0xcc));
        // Again: the bytes are no longer the build's, left alone.
        // SAFETY: as above.
        assert_eq!(unsafe { apply(base, size) }, Patched::Differs);
        assert_eq!(&there[..want.len()], &want[..]);
        // Too small an image: not written.
        // SAFETY: as above (nothing is read past the size).
        assert_eq!(unsafe { apply(base, SETTER.at + 4) }, Patched::Failed("outside the image"));
    }
}
