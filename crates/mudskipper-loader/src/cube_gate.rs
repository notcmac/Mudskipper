//! The title's environment cubes (`MUD_CUBE_GATE_PROBE`, `MUD_CUBE_GATE_KEEP`,
//! `MUD_CUBE_GATE_PHASE`; each off unless `1`, 2026-12-11): what decides
//! whether it makes them, said and changed for tests.
//!
//! The shadows in the open at dusk were black because the ray-miss passes
//! (`indirect_light_probes`, `indirect_diffuse_lighting`, `sr_tracing`,
//! every `CS_RaytracingResolve`) sample three environment cubes from their
//! frame-global tables (in-scatter, transmittance, sky fallback; the
//! irradiance cache's at +0x8e0, +0xa40, +0xb40) and those hold the title's
//! own 1x1 "zero" defaults: the passes that make the real ones never ran in
//! any run (`CS_GatherCube*`, `ps_sky_cube_reflection`,
//! `cs_paraboloid_to_cube`, `PrefilterEnvMap*`, `CS_AmbientCubeIBR_CubeMap`).
//!
//! What the title does (the title's executable 1.0.2.1, image offsets):
//!
//! - Render phase 0x12 is registered by a virtual method, +0x798ed0 (slot 61
//!   of the table at .rdata file offset 0x63dd170): its callback is the full
//!   environment phase (+0x107cbb0, a jump to +0x107cbc0) if +0x798f20 says
//!   so, `(byte [this+0x752] & 1) && (byte [[this+0x768]+0x8a0] & 1)`, and
//!   otherwise +0x32b10f0, which makes no cubes.
//! - The full phase (+0x107cda7 on) runs the scattering cube gather
//!   (+0x3278f50: the scattering effect's `GatherCube` techniques, six
//!   slices into the slot's cube target) only if the byte [`FLAG`] and the
//!   reflection gate (+0x32b1130: the phase object's +0xaf5 & 0x20 and not
//!   the byte [`GATE`]) are both clear; the reflection cubes (+0x32b1170
//!   twice: six faces through `deferred_cube`, then +0x32b1e90: paraboloid
//!   to cube and `prefilter_env_map`) only if [`FLAG`] is clear.
//! - [`FLAG`] has one writer in the whole image: `mov byte [FLAG], 1` at
//!   [`KEEP_SITE`], in the reflection quality setter ([`SETTER`]), which the
//!   settings apply (+0x22434a0) calls through +0x599c810 with
//!   `graphics.reflectionQuality` (+0x74 of the settings). The store does not
//!   depend on the level (the level only picks 128 or 256 texels and 7 or 8
//!   levels for the reflection maps); nothing clears the byte. So after the
//!   first apply no environment or reflection cube is made again.
//!
//! The switches:
//!
//! - `MUD_CUBE_GATE_PROBE=1`: says, from entry hooks, each new answer of the
//!   phase decision (its two bytes, the callback it picks) and each call of
//!   the setter (the level, where it was called from, [`FLAG`] before), and
//!   once a second [`FLAG`], [`GATE`] and the decisions since.
//! - `MUD_CUBE_GATE_KEEP=1`: the setter's store of [`FLAG`] is left out (a
//!   seven-byte `nop`), so the byte stays clear.
//! - `MUD_CUBE_GATE_PHASE=1`: +0x798f20 answers 1 (`mov al, 1 ; ret`), so
//!   phase 0x12 is always the full environment phase.
//!
//! Each site's bytes are compared before anything is written (the probe's
//! hooks compare their whole window); another build is left alone and said
//! so. None of the sites is one `frame_rate`, `lod_scale`, `title_quality`
//! or `resolution` changes (those are in the settings apply itself; the
//! setter is a function of its own).

use crate::frame_rate::Patched;
use crate::resolution::Site;

/// The byte that stops the environment and reflection cubes when set (title
/// data, `.bss`).
pub const FLAG: usize = 0x8554a74;
/// The byte the reflection gate (+0x32b1130) tests.
pub const GATE: usize = 0x855a222;
/// Set to 1 by +0x229d50 when [`FLAG`] is set (the reflection state is not
/// copied that frame).
pub const GATE_WORD: usize = 0x855a220;

/// Phase 0x12's callbacks: the full environment phase, and the other.
pub const FULL_PHASE: usize = 0x107cbb0;
pub const MINIMAL_PHASE: usize = 0x32b10f0;

/// +0x798ed0, the phase registration: `push rsi ; sub rsp, 30h ; mov rsi,
/// rcx ; mov cl, [rcx+752h] ; mov rdx, [rsi+768h] ; call +0x798f20 ; lea
/// rcx, [+0x107cbb0] ; lea r8, [+0x32b10f0] ; test al, al ; mov edx, 12h ;
/// mov byte [rsp+20h], 0 ; cmovne r8, rcx`.
pub const DECISION: Site = Site {
    at: 0x798ed0,
    what: "phase 0x12 registration",
    bytes: &[
        0x56, 0x48, 0x83, 0xec, 0x30, 0x48, 0x89, 0xce, 0x8a, 0x89, 0x52, 0x07, 0x00, 0x00, 0x48, 0x8b, 0x96, 0x68, 0x07, 0x00, 0x00, 0xe8,
        0x36, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x0d, 0xbf, 0x3c, 0x8e, 0x00, 0x4c, 0x8d, 0x05, 0xf8, 0x81, 0xb1, 0x02, 0x84, 0xc0, 0xba, 0x12,
        0x00, 0x00, 0x00, 0xc6, 0x44, 0x24, 0x20, 0x00, 0x4c, 0x0f, 0x45, 0xc1,
    ],
};
/// Its first whole instructions (`push rsi ; sub rsp, 30h`), where the
/// probe's hook goes.
pub const DECISION_PROLOGUE: usize = 5;

/// +0x798f20, the decision's test: `test cl, 1 ; je ; mov al, [rdx+8a0h] ;
/// and al, 1 ; ret ; xor eax, eax ; jmp`. Called from +0x798ee5 alone.
pub const PHASE_SITE: Site = Site {
    at: 0x798f20,
    what: "phase 0x12 test",
    bytes: &[0xf6, 0xc1, 0x01, 0x74, 0x09, 0x8a, 0x82, 0xa0, 0x08, 0x00, 0x00, 0x24, 0x01, 0xc3, 0x31, 0xc0, 0xeb, 0xf9],
};
/// `mov al, 1 ; ret`.
pub const PHASE_CODE: [u8; 3] = [0xb0, 0x01, 0xc3];

/// +0x1c9bea0, the reflection quality setter (a leaf): `xor eax, eax ; test
/// ecx, ecx ; mov ecx, 80h ; mov byte [FLAG], 1 ; setg al`.
pub const SETTER: Site = Site {
    at: 0x1c9bea0,
    what: "reflection quality setter",
    bytes: &[0x31, 0xc0, 0x85, 0xc9, 0xb9, 0x80, 0x00, 0x00, 0x00, 0xc6, 0x05, 0xc4, 0x8b, 0x8b, 0x06, 0x01, 0x0f, 0x9f, 0xc0],
};
/// Its first whole instructions before the store (9 bytes), where the
/// probe's hook goes.
pub const SETTER_PROLOGUE: usize = 9;
/// Where the setter returns to in its one caller (+0x599c810, after `push
/// rsi ; sub rsp, 20h`), and where that one returns to in the settings
/// apply.
pub const SETTER_RETURN: usize = 0x599c820;
pub const APPLY_RETURN: usize = 0x224360a;
/// From the setter's stack pointer at entry to its caller's return address
/// (the caller's `push rsi`, `sub rsp, 20h` and the call).
pub const CALLER_RETURN_AT: usize = 0x30;

/// The store of [`FLAG`] in the setter (and the `setg al` after it).
pub const KEEP_SITE: Site = Site {
    at: 0x1c9bea9,
    what: "reflection quality setter's store of the cube flag",
    bytes: &[0xc6, 0x05, 0xc4, 0x8b, 0x8b, 0x06, 0x01, 0x0f, 0x9f, 0xc0],
};
/// A seven-byte `nop` (`nop dword [rax+0]`).
pub const KEEP_CODE: [u8; 7] = [0x0f, 0x1f, 0x80, 0x00, 0x00, 0x00, 0x00];

/// Whether switch `name` is on (`1`, `on` or `true`).
pub fn asked(name: &str) -> bool {
    parse(std::env::var(name).ok().as_deref())
}

pub fn parse(set: Option<&str>) -> bool {
    matches!(set.map(str::trim), Some("1" | "on" | "true"))
}

/// What the decision's test reads at `this` (the phase registration's
/// object): its byte +0x752, the byte +0x8a0 of the object at +0x768 (read
/// only when the first byte's bit 0 is set, as the title reads it; `None`
/// otherwise or for no object), and the answer.
///
/// # Safety
/// `this` is a live object of the title's, or one laid out the same way.
pub unsafe fn decision_at(this: *const u8) -> (u8, Option<u8>, bool) {
    // SAFETY: the caller's object; the title reads the same bytes.
    let first = unsafe { this.add(0x752).read_volatile() };
    if first & 1 == 0 {
        return (first, None, false);
    }
    // SAFETY: as above.
    let object = unsafe { this.add(0x768).cast::<*const u8>().read_unaligned() };
    if object.is_null() {
        return (first, None, false);
    }
    // SAFETY: the title's own read, which it makes with this bit set.
    let second = unsafe { object.add(0x8a0).read_volatile() };
    (first, Some(second), second & 1 != 0)
}

/// The settings apply's return address for a call of the setter whose stack
/// pointer at entry is `entry_rsp`, if it was called from its one caller
/// (its return address `ret` is [`SETTER_RETURN`] in the image at `base`).
///
/// # Safety
/// `entry_rsp` is the setter's stack pointer at entry.
pub unsafe fn apply_return(entry_rsp: *const u64, ret: u64, base: usize) -> Option<u64> {
    if ret as usize != base + SETTER_RETURN {
        return None;
    }
    // SAFETY: the caller's frame, as its code lays it out (see the constant).
    Some(unsafe { entry_rsp.add(CALLER_RETURN_AT / 8).read() })
}

#[cfg(windows)]
mod probe {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

    use super::*;
    use crate::callhook::Regs;

    /// The image's base, once hooked.
    pub(super) static BASE: AtomicUsize = AtomicUsize::new(0);
    /// Decisions since the start, and the last one said: `this` and the
    /// answer packed (`first | second << 8 | answer << 16`, second 0x100 for
    /// not read).
    static DECISIONS: AtomicU64 = AtomicU64::new(0);
    static LAST_THIS: AtomicUsize = AtomicUsize::new(0);
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    static CHANGES_SAID: AtomicU64 = AtomicU64::new(0);
    static SETTER_CALLS: AtomicU64 = AtomicU64::new(0);

    fn offset(at: u64) -> String {
        let base = BASE.load(Relaxed) as u64;
        match at.checked_sub(base) {
            Some(o) if o < 0x1000_0000 => format!("title+{o:#x}"),
            _ => format!("{at:#x}"),
        }
    }

    fn byte_at(offset: usize) -> u8 {
        let base = BASE.load(Relaxed);
        if base == 0 {
            return 0;
        }
        // SAFETY: title data inside its mapped image (the offsets are the
        // image's `.bss`).
        unsafe { ((base + offset) as *const u8).read_volatile() }
    }

    /// The return addresses from a title frame at `rip` with its stack at
    /// `rsp` up, by the images' unwind data (`crate::crash`'s walk, with its
    /// checks), at most 16.
    pub(super) fn callers(rip: u64, rsp: u64) -> Vec<u64> {
        use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT;
        use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;
        let (mut low, mut high) = (0, 0);
        // SAFETY: writes the current thread's stack bounds.
        unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
        // SAFETY: a plain-data register set, zero being a valid value.
        let mut context: CONTEXT = unsafe { std::mem::zeroed() };
        context.Rip = rip;
        context.Rsp = rsp;
        let mut frames = Vec::with_capacity(crate::crash::MAX_FRAMES);
        crate::crash::unwind_into(context, low, high, &mut frames, true);
        frames.truncate(16);
        frames
    }

    /// The phase registration's entry: its object in `rcx`.
    pub(super) unsafe extern "C" fn decision_entered(regs: *mut Regs) {
        // SAFETY: the thunk's saved registers.
        let this = unsafe { (*regs).rcx } as *const u8;
        if this.is_null() {
            return;
        }
        DECISIONS.fetch_add(1, Relaxed);
        // SAFETY: the title's object, about to be read so by the title.
        let (first, second, full) = unsafe { decision_at(this) };
        let packed = u64::from(first) | u64::from(second.map_or(0x100, u16::from)) << 8 | u64::from(full) << 17;
        let was = LAST.swap(packed, Relaxed);
        let was_this = LAST_THIS.swap(this as usize, Relaxed);
        if (was != packed || was_this != this as usize) && CHANGES_SAID.fetch_add(1, Relaxed) < 64 {
            tracing::warn!(
                object = format_args!("{:#x}", this as usize),
                byte_752 = format_args!("{first:#04x}"),
                byte_8a0_of_768 = %second.map_or("not read".to_owned(), |b| format!("{b:#04x}")),
                callback = if full { "full environment phase (title+0x107cbb0)" } else { "no cubes (title+0x32b10f0)" },
                forced_full = super::asked("MUD_CUBE_GATE_PHASE"),
                "cube gate: phase 0x12's decision, as the title's test answers it (MUD_CUBE_GATE_PROBE)"
            );
        }
    }

    /// The reflection quality setter's entry: the level in `ecx`.
    pub(super) unsafe extern "C" fn setter_entered(regs: *mut Regs) {
        // SAFETY: the thunk's saved registers; `ret` is the return address
        // at the setter's stack pointer.
        let (level, ret, entry_rsp) = unsafe { ((*regs).rcx as u32, (*regs).ret, &raw const (*regs).ret) };
        // SAFETY: the setter's entry stack pointer.
        let apply = unsafe { apply_return(entry_rsp, ret, BASE.load(Relaxed)) };
        let n = SETTER_CALLS.fetch_add(1, Relaxed) + 1;
        if n <= 256 {
            let chain = callers(ret, entry_rsp as u64 + 8).iter().map(|&f| offset(f)).collect::<Vec<_>>().join(" < ");
            // SAFETY: a plain Win32 call.
            let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
            tracing::warn!(
                call = n,
                reflection_quality = level as i32,
                caller = %offset(ret),
                apply_caller = %apply.map_or("(another caller)".to_owned(), offset),
                // The apply's own callers: +0x1d70c40 (set and apply), then
                // +0x5b56420 (the load), +0x1eb9350 (the display's ratio),
                // +0x22429d0 or +0x2246720 (a change asked for).
                chain = %chain,
                flag_before = byte_at(FLAG),
                store_left_out = super::asked("MUD_CUBE_GATE_KEEP"),
                thread,
                "cube gate: the reflection quality setter runs; it sets the byte that stops the environment cubes (title+0x8554a74) whatever the level (MUD_CUBE_GATE_PROBE)"
            );
        }
    }

    /// Once a second: the bytes and the decisions since.
    pub(super) fn watch() {
        let spawned = std::thread::Builder::new().name("mudskipper-cube-gate".into()).spawn(|| {
            let mut decisions = 0;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let now = DECISIONS.load(Relaxed);
                let last = LAST.load(Relaxed);
                let answer = if last == u64::MAX {
                    "none yet".to_owned()
                } else if last >> 17 & 1 != 0 {
                    "full environment phase".to_owned()
                } else {
                    "no cubes".to_owned()
                };
                tracing::info!(
                    flag = byte_at(FLAG),
                    gate = byte_at(GATE),
                    gate_word = byte_at(GATE_WORD),
                    decisions_in_the_second = now - decisions,
                    last_answer = %answer,
                    setter_calls = SETTER_CALLS.load(Relaxed),
                    "cube gate: title+0x8554a74 (set: no environment or reflection cubes), title+0x855a222 (the reflection gate), phase 0x12's decisions (MUD_CUBE_GATE_PROBE)"
                );
                decisions = now;
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(%e, "cube gate: the once-a-second line has no thread (MUD_CUBE_GATE_PROBE)");
        }
    }
}

/// What the three switches asked for became, in the log and on standard
/// output: the probe's hooks (its two windows compared first), then the
/// store left out, then the test's answer.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    use crate::resolution::{matches, write};
    let say = |what: &str, site: &Site, done: Patched, switch: &str| {
        let at = format!("{:#x}", site.at);
        match done {
            Patched::Done => tracing::info!(site = %at, what = site.what, "cube gate: {what} ({switch})"),
            Patched::Differs => tracing::warn!(site = %at, what = site.what, "cube gate: not done, the title's bytes there are not the ones expected (another build?) ({switch})"),
            Patched::Failed(why) => tracing::warn!(site = %at, what = site.what, why, "cube gate: not done ({switch})"),
        }
        println!("cube gate ({switch}): {} at title+{at}: {done:?}", site.what);
    };
    if asked("MUD_CUBE_GATE_PROBE") {
        probe::BASE.store(base, std::sync::atomic::Ordering::Relaxed);
        for (site, prologue, routine) in [
            (&DECISION, DECISION_PROLOGUE, probe::decision_entered as crate::callhook::Before),
            (&SETTER, SETTER_PROLOGUE, probe::setter_entered as crate::callhook::Before),
        ] {
            // SAFETY: the caller's promise.
            let mut done = unsafe { matches(base, size, site) };
            if done == Patched::Done {
                // SAFETY: compared just now; nothing runs the image yet, and
                // no code jumps into these first instructions.
                if let Err(e) = unsafe { crate::callhook::hook_entry(base + site.at, &site.bytes[..prologue], routine) } {
                    tracing::warn!(%e, "cube gate: hook not made (MUD_CUBE_GATE_PROBE)");
                    done = Patched::Failed("hook not made");
                }
            }
            say("hooked", site, done, "MUD_CUBE_GATE_PROBE");
        }
        probe::watch();
    }
    if asked("MUD_CUBE_GATE_KEEP") {
        // SAFETY: the caller's promise.
        let done = unsafe { write(base, size, &KEEP_SITE, &KEEP_CODE) };
        say("the store of the cube flag left out", &KEEP_SITE, done, "MUD_CUBE_GATE_KEEP");
    }
    if asked("MUD_CUBE_GATE_PHASE") {
        // SAFETY: the caller's promise.
        let done = unsafe { write(base, size, &PHASE_SITE, &PHASE_CODE) };
        say("phase 0x12's test answers 1: the full environment phase", &PHASE_SITE, done, "MUD_CUBE_GATE_PHASE");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel32_target(site: &Site, at: usize, len: usize) -> usize {
        let d = i32::from_le_bytes(site.bytes[at + len - 4..at + len].try_into().unwrap());
        (site.at as i64 + (at + len) as i64 + i64::from(d)) as usize
    }

    #[test]
    fn switches_are_parsed() {
        for on in ["1", "on", " true "] {
            assert!(parse(Some(on)), "{on}");
        }
        for off in ["", "0", "off", "2"] {
            assert!(!parse(Some(off)), "{off}");
        }
        assert!(!parse(None));
    }

    #[test]
    fn the_sites_point_where_the_notes_say() {
        // The decision calls its test and picks between the two callbacks.
        assert_eq!(&DECISION.bytes[21..22], &[0xe8]);
        assert_eq!(rel32_target(&DECISION, 21, 5), PHASE_SITE.at);
        assert_eq!(rel32_target(&DECISION, 26, 7), FULL_PHASE);
        assert_eq!(rel32_target(&DECISION, 33, 7), MINIMAL_PHASE);
        // Its object's two offsets.
        assert_eq!(&DECISION.bytes[8..14], &[0x8a, 0x89, 0x52, 0x07, 0x00, 0x00]);
        assert_eq!(&DECISION.bytes[14..21], &[0x48, 0x8b, 0x96, 0x68, 0x07, 0x00, 0x00]);
        // The setter's store is the flag's, right after its prologue.
        assert_eq!(SETTER.at + SETTER_PROLOGUE, KEEP_SITE.at);
        assert_eq!(&SETTER.bytes[SETTER_PROLOGUE..], KEEP_SITE.bytes);
        // `mov byte [rip+d], 1`: the displacement counts from after the byte.
        let store_end = KEEP_SITE.at + 7;
        let d = i32::from_le_bytes(KEEP_SITE.bytes[2..6].try_into().unwrap());
        assert_eq!((store_end as i64 + i64::from(d)) as usize, FLAG);
        assert_eq!(KEEP_SITE.bytes[6], 1);
        // The test reads +0x8a0 of its second argument.
        assert_eq!(&PHASE_SITE.bytes[5..11], &[0x8a, 0x82, 0xa0, 0x08, 0x00, 0x00]);
    }

    #[test]
    fn the_decision_reads_its_two_bytes_as_the_title_does() {
        let mut object = vec![0u8; 0x900];
        let mut this = vec![0u8; 0x800];
        let put = |this: &mut Vec<u8>, p: *const u8| this[0x768..0x770].copy_from_slice(&(p as usize).to_le_bytes());
        // Bit 0 clear: the second byte is not read, even with no object.
        this[0x752] = 0xfe;
        // SAFETY: our buffers, laid out as the title's.
        assert_eq!(unsafe { decision_at(this.as_ptr()) }, (0xfe, None, false));
        this[0x752] = 1;
        // SAFETY: as above; no object.
        assert_eq!(unsafe { decision_at(this.as_ptr()) }, (1, None, false));
        put(&mut this, object.as_ptr());
        // SAFETY: as above.
        assert_eq!(unsafe { decision_at(this.as_ptr()) }, (1, Some(0), false));
        object[0x8a0] = 3;
        // SAFETY: as above.
        assert_eq!(unsafe { decision_at(this.as_ptr()) }, (1, Some(3), true));
        object[0x8a0] = 2;
        // SAFETY: as above.
        assert_eq!(unsafe { decision_at(this.as_ptr()) }, (1, Some(2), false));
    }

    #[test]
    fn the_setter_hook_finds_the_settings_apply_on_its_callers_frame() {
        let base = 0x1_4000_0000usize;
        let mut stack = [0u64; 8];
        stack[0] = (base + SETTER_RETURN) as u64;
        stack[CALLER_RETURN_AT / 8] = (base + APPLY_RETURN) as u64;
        // SAFETY: our stack-shaped buffer.
        assert_eq!(unsafe { apply_return(stack.as_ptr(), stack[0], base) }, Some((base + APPLY_RETURN) as u64));
        // SAFETY: as above; another caller: nothing read.
        assert_eq!(unsafe { apply_return(stack.as_ptr(), 0x1234, base) }, None);
    }

    #[cfg(windows)]
    #[test]
    fn the_caller_walk_stops_cleanly_off_the_stack() {
        // No stack there: the first frame alone, nothing read.
        assert_eq!(probe::callers(0x1234, 0), vec![0x1234]);
    }

    #[cfg(windows)]
    #[test]
    fn keep_leaves_out_the_store_alone_and_only_once() {
        use crate::resolution::write;
        let mut image = vec![0xccu8; KEEP_SITE.at + 64];
        image[KEEP_SITE.at..KEEP_SITE.at + KEEP_SITE.bytes.len()].copy_from_slice(KEEP_SITE.bytes);
        let (base, size) = (image.as_mut_ptr() as usize, image.len());
        // SAFETY: our buffer stands for the image; nothing runs it.
        assert_eq!(unsafe { write(base, size, &KEEP_SITE, &KEEP_CODE) }, Patched::Done);
        assert_eq!(&image[KEEP_SITE.at..KEEP_SITE.at + 7], &KEEP_CODE);
        // `setg al` after it, and the bytes before, as they were.
        assert_eq!(&image[KEEP_SITE.at + 7..KEEP_SITE.at + 10], &[0x0f, 0x9f, 0xc0]);
        assert_eq!(image[KEEP_SITE.at - 1], 0xcc);
        // SAFETY: as above: the bytes now differ, nothing is written.
        assert_eq!(unsafe { write(base, size, &KEEP_SITE, &KEEP_CODE) }, Patched::Differs);
        // SAFETY: as above: an image too small.
        assert_eq!(unsafe { write(base, KEEP_SITE.at + 3, &KEEP_SITE, &KEEP_CODE) }, Patched::Failed("outside the image"));
    }

    /// The test's own bytes on an executable page: run as the title runs
    /// them, then with the patch.
    #[cfg(windows)]
    #[test]
    fn phase_makes_the_test_answer_one_whatever_it_reads() {
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, VirtualProtect};
        let page = crate::tls::near(phase_makes_the_test_answer_one_whatever_it_reads as *const () as usize, 0).unwrap() as usize;
        // The page stands for an image whose site is at offset 0 of it.
        let site = Site { at: 0, what: PHASE_SITE.what, bytes: PHASE_SITE.bytes };
        // SAFETY: our fresh writable page.
        unsafe { std::ptr::copy_nonoverlapping(PHASE_SITE.bytes.as_ptr(), page as *mut u8, PHASE_SITE.bytes.len()) };
        let mut old = 0;
        // SAFETY: our page.
        unsafe { VirtualProtect(page as _, 4096, PAGE_EXECUTE_READ, &mut old) };
        // SAFETY: the title's test, a Win64 leaf of (byte in cl, pointer in rdx).
        let test: extern "C" fn(u64, *const u8) -> u8 = unsafe { std::mem::transmute(page) };
        let mut object = vec![0u8; 0x900];
        assert_eq!(test(0, std::ptr::null()), 0);
        assert_eq!(test(1, object.as_ptr()), 0);
        object[0x8a0] = 1;
        assert_eq!(test(1, object.as_ptr()), 1);
        assert_eq!(test(0, object.as_ptr()), 0);
        object[0x8a0] = 0;
        // SAFETY: our page stands for the image; nothing runs it now.
        assert_eq!(unsafe { crate::resolution::write(page, 4096, &site, &PHASE_CODE) }, Patched::Done);
        assert_eq!(test(0, std::ptr::null()) & 1, 1);
        assert_eq!(test(1, object.as_ptr()) & 1, 1);
    }
}
