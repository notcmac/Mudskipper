//! Hooks in the title's own code, placed before it runs: the table for
//! the build is `cmac_game::hooks`, the detours are the loader's, and
//! what a hook learns goes to the graphics side.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

static FENCE_WAIT_ORIG: AtomicUsize = AtomicUsize::new(0);
// The fence wait's `WaitOnAddress` safety-net timeout in ms, set once when the hook is
// installed ([`fence_wait_timeout_ms`]).
static FENCE_WAIT_TIMEOUT_MS: AtomicU32 = AtomicU32::new(FENCE_WAIT_TIMEOUT_DEFAULT_MS);
static DEFAULT_COMPARE: AtomicUsize = AtomicUsize::new(0);
static FALLBACKS: AtomicU64 = AtomicU64::new(0);
static FAST_HITS: AtomicU64 = AtomicU64::new(0);
static SPIN_HITS: AtomicU64 = AtomicU64::new(0);
static WAKE_HITS: AtomicU64 = AtomicU64::new(0);
static TIMEOUT_HITS: AtomicU64 = AtomicU64::new(0);
static TIMEOUTS: AtomicU64 = AtomicU64::new(0);

/// Installs the native fence wait on the supported retail build unless disabled via CMAC_OPT_FENCE_WAIT=0.
pub fn fence_wait(blake3_hex: &str, base: usize) {
    if !cmac_hle::opt_fence_wait() {
        return;
    }
    let Some(hook) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.fence_wait) else {
        tracing::debug!("hook: fence wait is unavailable for this build");
        return;
    };
    DEFAULT_COMPARE.store(base + hook.default_compare, Ordering::Relaxed);
    // The safety-net timeout, read once here.
    let timeout_ms = fence_wait_timeout_ms(std::env::var("CMAC_FENCE_WAIT_MS").ok().as_deref());
    FENCE_WAIT_TIMEOUT_MS.store(timeout_ms, Ordering::Relaxed);
    if timeout_ms != FENCE_WAIT_TIMEOUT_DEFAULT_MS {
        tracing::info!(timeout_ms, "hook: title fence wait's safety-net timeout (CMAC_FENCE_WAIT_MS)");
    }
    let f = hook.wait;
    // SAFETY: this build's entry and signature are known, and the title
    // has not started yet.
    match unsafe {
        cmac_loader::detour(
            base + f.rva, f.entry, f.rip_relative, fence_wait_detour as *const () as usize, &FENCE_WAIT_ORIG,
        )
    } {
        Ok(()) => tracing::info!("hook: installed title fence wait"),
        Err(error) => tracing::warn!(%error, "hook: could not install title fence wait"),
    }
}

// The title's render-context clear done natively (CMAC Engine, 2026-12-12; [`clear_state`]).
static CLEAR_STATE_ORIG: AtomicUsize = AtomicUsize::new(0);
static CLEAR_NATIVE: AtomicU64 = AtomicU64::new(0);
static CLEAR_FALLBACKS: AtomicU64 = AtomicU64::new(0);

/// Where the title's context clear starts zeroing, and how many bytes (its five `clzero` loops,
/// +0x40 to +0x7440; `cmac_game::hooks::ClearState`).
const CLEAR_FROM: usize = 0x40;
const CLEAR_LEN: usize = 0x7400;
/// The two 32-byte fields it zeroes after the loops.
const CLEAR_PAIR: [usize; 2] = [0xDA40, 0xDAC0];
/// The qword it sets last, and to what.
const CLEAR_MARK_AT: usize = 0x20;
const CLEAR_MARK: u64 = 0xFF_FFFF_FFFF;

/// Whether this processor has `clzero` (CPUID 8000_0008h, EBX bit 0). Where it has, the title's
/// clear runs natively as it is and is left alone.
fn has_clzero() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        __cpuid(0x8000_0000).eax >= 0x8000_0008 && __cpuid(0x8000_0008).ebx & 1 != 0
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

/// `CMAC_CLEAR_NATIVE` (`CMAC_CLEAR_NATIVE`; off unless 1, and in the speed pack
/// `CMAC_SPEED_PACK=1`). CMAC Engine, 2026-12-12, from the decompile and its study. The
/// title clears a render context about 420 times a frame with five `clzero` loops; on a processor
/// without `clzero` (every Intel one) each loop is an illegal-instruction exception that
/// `cmac_loader`'s `console_insn` turns into the zeroing, five a call, about 2,100 a frame. This
/// puts a native clear of the same bytes in its place ([`clear_context`]), so none of them
/// traps. Where the processor has `clzero` nothing is changed. Off by default as every new
/// switch starts (the parity rule); not measured in the game here (the game is never run by us).
/// Call before the title runs.
pub fn clear_state(blake3_hex: &str, base: usize) {
    if !cmac_core::switch::on("CMAC_CLEAR_NATIVE") {
        return;
    }
    if has_clzero() {
        tracing::info!("hook: the title's render-context clear is left as it is: this processor has clzero (CMAC_CLEAR_NATIVE)");
        return;
    }
    let Some(c) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.clear_state) else {
        tracing::warn!("hook: none for this build (render-context clear): CMAC_CLEAR_NATIVE does nothing");
        return;
    };
    let f = c.function;
    let at = base + f.rva;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`; a read of its code.
    let now = unsafe { std::slice::from_raw_parts(at as *const u8, f.entry.len()) };
    if now != f.entry {
        tracing::warn!("hook: render-context clear not replaced: title+{:#x} is {now:02x?}, expected {:02x?}", f.rva, f.entry);
        return;
    }
    // SAFETY: as above, and no title code runs yet. `detour_found` decodes the whole function and
    // refuses an entry that anything in it branches into; the hook has the function's signature
    // (one pointer, nothing returned) and lives as long as the process.
    match unsafe { cmac_loader::detour_found(at, base + c.end, clear_state_detour as *const () as usize, &CLEAR_STATE_ORIG) } {
        Ok(()) => tracing::info!(
            "hook: the title's render-context clear runs natively, without clzero traps (title+{:#x}; CMAC_CLEAR_NATIVE)",
            f.rva
        ),
        Err(e) => tracing::warn!("hook: render-context clear not replaced: {e}"),
    }
}

/// The title's render-context clear ([`clear_state`]): a context on 64 bytes is cleared here,
/// any other goes to the title's own code (its `clzero` lines then reach outside the fields, as
/// they always did).
extern "system" fn clear_state_detour(context: *mut u8) {
    if context.is_null() || !(context as usize).is_multiple_of(64) {
        CLEAR_FALLBACKS.fetch_add(1, Ordering::Relaxed);
        type Original = extern "system" fn(*mut u8);
        // SAFETY: the installed detour saved the original with this ABI.
        let original: Original = unsafe { std::mem::transmute(CLEAR_STATE_ORIG.load(Ordering::Acquire)) };
        return original(context);
    }
    // SAFETY: the title passes its live render context, whose bytes the original writes; on 64
    // bytes, the original's `clzero` lines are exactly the fields cleared here.
    unsafe { clear_context(context) };
    let n = CLEAR_NATIVE.fetch_add(1, Ordering::Relaxed) + 1;
    if n >= 1 << 16 && n.is_power_of_two() {
        tracing::info!(
            native = n,
            fell_back = CLEAR_FALLBACKS.load(Ordering::Relaxed),
            "hook: render-context clears done natively (CMAC_CLEAR_NATIVE)"
        );
    }
}

/// What the title's clear leaves in the context at `context` (on 64 bytes): its 0x7400 bytes
/// from +0x40 zero, 32 bytes at +0xDA40 and at +0xDAC0 zero, and 0xFF_FFFF_FFFF at +0x20.
/// Plain stores, which x86 keeps in order; the title's `clzero` stores are weakly ordered, so
/// nothing it does can rely on less.
///
/// # Safety
/// `context` is valid for writes of its first 0xDAE0 bytes.
unsafe fn clear_context(context: *mut u8) {
    // SAFETY: by contract; every range lies in the first 0xDAE0 bytes.
    unsafe {
        std::ptr::write_bytes(context.add(CLEAR_FROM), 0, CLEAR_LEN);
        for at in CLEAR_PAIR {
            std::ptr::write_bytes(context.add(at), 0, 32);
        }
        context.add(CLEAR_MARK_AT).cast::<u64>().write_unaligned(CLEAR_MARK);
    }
}

#[cfg(test)]
mod clear_state_tests {
    use super::{CLEAR_FROM, CLEAR_LEN, CLEAR_MARK, CLEAR_MARK_AT, CLEAR_PAIR, RETAIL_BUILD, clear_context};

    /// The native clear writes exactly what the title's does (the decompile: five loops from
    /// +0x40 to +0x7440, 32 bytes at +0xDA40 and at +0xDAC0, 0xFF_FFFF_FFFF at +0x20) and
    /// nothing else (CMAC Engine, 2026-12-12).
    #[test]
    fn the_native_clear_writes_what_the_titles_clear_does() {
        const SIZE: usize = 0xDB00;
        let layout = std::alloc::Layout::from_size_align(SIZE, 64).expect("a layout");
        // SAFETY: the size is above zero.
        let p = unsafe { std::alloc::alloc(layout) };
        assert!(!p.is_null());
        // SAFETY: `p` holds SIZE bytes, more than the 0xDAE0 the clear writes, and is on 64.
        let got = unsafe {
            std::ptr::write_bytes(p, 0xAB, SIZE);
            clear_context(p);
            std::slice::from_raw_parts(p, SIZE).to_vec()
        };
        // SAFETY: allocated above with this layout.
        unsafe { std::alloc::dealloc(p, layout) };
        let mut want = vec![0xAB_u8; SIZE];
        want[0x40..0x7440].fill(0);
        want[0xDA40..0xDA60].fill(0);
        want[0xDAC0..0xDAE0].fill(0);
        want[0x20..0x28].copy_from_slice(&0xFF_FFFF_FFFF_u64.to_le_bytes());
        assert!(got == want, "the bytes the native clear left differ from the title's");
    }

    /// The five loops are back to back on whole lines, and the table names the function whose
    /// entry the decompile study gives.
    #[test]
    fn the_clear_is_the_studys_function() {
        const LOOPS: [usize; 6] = [0x40, 0x39C0, 0x5540, 0x6200, 0x70C0, 0x7440];
        assert_eq!((CLEAR_FROM, CLEAR_FROM + CLEAR_LEN), (LOOPS[0], LOOPS[5]));
        assert!(LOOPS.windows(2).all(|w| w[0] < w[1] && (w[1] - w[0]).is_multiple_of(64)), "whole lines");
        assert_eq!((CLEAR_PAIR, CLEAR_MARK_AT, CLEAR_MARK), ([0xDA40, 56_000], 0x20, 0xFF_FFFF_FFFF));
        let c = cmac_game::hooks::hooks(RETAIL_BUILD).and_then(|h| h.clear_state).expect("the retail build's clear");
        assert_eq!((c.function.rva, c.end), (0x4E8_AA10, 0x4E8_ABD0));
        assert_eq!(
            c.function.entry,
            [0x48, 0x8D, 0x41, 0x40, 0x4C, 0x8D, 0x91, 0xC0, 0x39, 0x00, 0x00],
            "lea rax, [rcx+40h]; lea r10, [rcx+39C0h]"
        );
        assert!(c.function.rip_relative.is_empty());
    }
}

#[repr(C)]
struct FenceDesc {
    context: usize,
    compare: usize,
}

/// The fence wait's `WaitOnAddress` safety-net timeout by default, in ms.
///
/// At 1 ms it woke the waiting thread every millisecond of a 16 to 35 ms GPU-bound frame,
/// tens of thousands of spurious timer wakes a session.
const FENCE_WAIT_TIMEOUT_DEFAULT_MS: u32 = 25;

/// `CMAC_FENCE_WAIT_MS`: the timeout in ms, 1 to 1000 (unset, empty or not
/// a number: [`FENCE_WAIT_TIMEOUT_DEFAULT_MS`]; `1` is the timeout before
/// the port). The switch is ours, for an A/B (2026-12-10).
fn fence_wait_timeout_ms(value: Option<&str>) -> u32 {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(FENCE_WAIT_TIMEOUT_DEFAULT_MS, |ms| ms.clamp(1, 1000))
}

fn fence_reached(observed: u64, expected: u64) -> bool {
    observed.wrapping_sub(expected) & 0x0080_0000_0000_0000 == 0
}

extern "system" fn fence_wait_detour(obj: *const c_void, expected: u64, desc: *const FenceDesc, mode: u8) {
    let fallback = || {
        FALLBACKS.fetch_add(1, Ordering::Relaxed);
        type Original = extern "system" fn(*const c_void, u64, *const FenceDesc, u8);
        // SAFETY: the installed detour saved the original with this ABI.
        let original: Original = unsafe { std::mem::transmute(FENCE_WAIT_ORIG.load(Ordering::Acquire)) };
        original(obj, expected, desc, mode);
    };
    if obj.is_null() || desc.is_null() {
        return fallback();
    }
    // SAFETY: the title passes a live descriptor for this call.
    let desc = unsafe { &*desc };
    if desc.context != 0 || desc.compare != DEFAULT_COMPARE.load(Ordering::Relaxed) {
        return fallback();
    }
    type Address = extern "system" fn(*const c_void) -> u64;
    // SAFETY: the title's live fence object has an address method at slot 12.
    let get_address: Address = unsafe {
        let vtable = *obj.cast::<*const usize>();
        std::mem::transmute(*vtable.add(0x60 / size_of::<usize>()))
    };
    let addr = get_address(obj);
    if addr == 0 || addr & 7 != 0 {
        return fallback();
    }
    // SAFETY: the fence owns this aligned qword throughout the call.
    let value = unsafe { &*(addr as *const AtomicU64) };
    let mut observed = value.load(Ordering::Acquire);
    if observed == u64::MAX {
        return fallback();
    }
    if fence_reached(observed, expected) {
        FAST_HITS.fetch_add(1, Ordering::Relaxed);
        return;
    }
    for _ in 0..64 {
        std::hint::spin_loop();
        observed = value.load(Ordering::Acquire);
        if observed == u64::MAX {
            return fallback();
        }
        if fence_reached(observed, expected) {
            SPIN_HITS.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
    // 25 ms by default, was 1 ms.
    let timeout_ms = FENCE_WAIT_TIMEOUT_MS.load(Ordering::Relaxed);
    loop {
        // SAFETY: `addr` is an aligned live fence qword and `observed` is a local u64.
        let woken =
            unsafe { cmac_hle::wait_on_address(addr as *const c_void, (&raw const observed).cast(), 8, timeout_ms) };
        observed = value.load(Ordering::Acquire);
        if observed == u64::MAX {
            return fallback();
        }
        if fence_reached(observed, expected) {
            let hit = if woken { &WAKE_HITS } else { &TIMEOUT_HITS };
            let hits = hit.fetch_add(1, Ordering::Relaxed) + 1;
            if hits == 1 || (hits >= 64 && hits.is_power_of_two()) || hits.is_multiple_of(4096) {
                tracing::info!(
                    fast_hits = FAST_HITS.load(Ordering::Relaxed),
                    spin_hits = SPIN_HITS.load(Ordering::Relaxed),
                    wake_hits = WAKE_HITS.load(Ordering::Relaxed),
                    timeout_hits = TIMEOUT_HITS.load(Ordering::Relaxed),
                    timeouts = TIMEOUTS.load(Ordering::Relaxed),
                    fallbacks = FALLBACKS.load(Ordering::Relaxed),
                    "hook: title fence wait counters"
                );
            }
            return;
        }
        if !woken {
            TIMEOUTS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Patches the title's constant buffer uploads in the image at `base` to
/// allocate on 256 bytes of the transient pool, if it is a build we have
/// them for (`cmac_game::hooks::Hooks::constant_alignments`): a table's
/// constant view in the fed graphics heap is then on 256 bytes of its card
/// buffer, and bound where it is with no copy where no heap view reads it
/// (`cmac_gpu`'s `draw::table_constants`). Without them such a view is
/// copied into the list's scratch memory there, as any view off 256 bytes
/// is. Call before the title runs.
pub fn constant_uploads(blake3_hex: &str, base: usize) {
    let Some(hooks) = cmac_game::hooks::hooks(blake3_hex).filter(|h| !h.constant_alignments.is_empty()) else {
        tracing::warn!("hook: none for this build (constant buffer uploads): tables' constant views are copied");
        return;
    };
    let placed = hooks
        .constant_alignments
        .iter()
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet; `mov r8d, 10h` becomes
        // `mov r8d, 100h`.
        .filter(|&&rva| match unsafe {
            cmac_loader::patch(base + rva, &[0x41, 0xB8, 0x10, 0, 0, 0], &[0x41, 0xB8, 0, 1, 0, 0])
        } {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("hook: constant alignment at title+{rva:#x} not patched: {e}");
                false
            }
        })
        .count();
    tracing::debug!(
        "hook: {placed} of {} constant buffer uploads allocate on 256 bytes of the transient pool (bound in place)",
        hooks.constant_alignments.len()
    );
}

/// Whether the title is in its mode without an audio output, as the last
/// [`audio_output_mode`] saw it.
static AUDIO_NO_OUTPUT: AtomicBool = AtomicBool::new(false);

fn should_report_audio_change(last: &AtomicBool, no_output: bool, ending: bool) -> bool {
    let was = last.swap(no_output, Ordering::Relaxed);
    was != no_output && !ending
}

/// Entered at `aud_engine_set_no_output_q(engine, on)`: says when the title
/// gives up on an audio output, and when it has one again after that.
unsafe extern "C" fn audio_output_mode(regs: *mut cmac_loader::callhook::Regs) {
    // SAFETY: the thunk passes its saved registers.
    let on = unsafe { (*regs).rdx } & 0xFF != 0;
    if !should_report_audio_change(&AUDIO_NO_OUTPUT, on, cmac_hle::modules::lifecycle::title_ending()) {
        return;
    }
    if on {
        tracing::warn!(
            "audio: the title found no audio output it could use and runs without sound (it may stay silent until the playback device changes or the game restarts)"
        );
    } else {
        tracing::info!("audio: the title has an output again");
    }
}

/// Points the early return of the title's audio mix, taken when it has no
/// output stream, at the function's own exit that gives the stream
/// manager's lock back, and says when the title runs without an output
/// (`cmac_game::hooks::AudioMixUnlock`), if it is a build we have them
/// for. Without the first, once the title's setup of the playback device
/// has failed the audio thread waits for the lock forever and the title
/// breaks when an effect command buffer is full. Call before the title
/// runs.
pub fn audio_mix_unlock(blake3_hex: &str, base: usize) {
    let Some(p) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.audio_mix_unlock.as_ref()) else {
        tracing::warn!(
            "hook: none for this build (audio mix lock): without a playback device the title's audio stalls and it breaks"
        );
        return;
    };
    let f = &p.no_output;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet; `hook_entry` checks the prologue,
    // which is whole instructions without a relative operand.
    if let Err(e) = unsafe { cmac_loader::callhook::hook_entry(base + f.rva, f.entry, audio_output_mode) } {
        tracing::warn!("hook: audio output mode not watched: {e}");
    }
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`; a read of its code.
    let tail = unsafe { std::slice::from_raw_parts((base + p.tail) as *const u8, p.tail_bytes.len()) };
    if tail != p.tail_bytes {
        tracing::warn!(
            "hook: audio mix lock not patched: the unlocking exit at title+{:#x} is {tail:02x?}, expected {:02x?}",
            p.tail,
            p.tail_bytes
        );
        return;
    }
    let Some(new) = p.patched() else {
        tracing::warn!("hook: audio mix lock not patched: the unlocking exit is out of a jump's reach");
        return;
    };
    // SAFETY: as above, and no title code runs yet; a `je rel32` becomes
    // one of the same length to another exit of the same function.
    match unsafe { cmac_loader::patch(base + p.rva, &p.bytes, &new) } {
        Ok(()) => tracing::debug!("hook: the audio mix gives the stream lock back when it has no output stream"),
        Err(e) => tracing::warn!("hook: audio mix lock at title+{:#x} not patched: {e}", p.rva),
    }
}

/// The title's rate for its timers' shortest step (title+0x2241fd0), from
/// its compare of the frame-rate setting to the `vcvtsi2ss` that makes the
/// rate a float: `cmp dword [rax+210h], 0 ; je ; call ; mov eax, [rax+210h]`.
const SIM_RATE: usize = 0x0224_1fdb;
const SIM_RATE_STOCK: [u8; 20] = [
    0x83, 0xb8, 0x10, 0x02, 0x00, 0x00, 0x00, 0x74, 0x12, 0xe8, 0xc7, 0xa1, 0xe0, 0x02, 0x8b, 0x80, 0x10, 0x02, 0x00, 0x00,
];
/// `mov eax, [rax+210h] ; test eax, eax ; jne +5 ; mov eax, 1000 ; nop5`:
/// the setting's own rate, and 1000 for its "no limit" (0), into the same
/// `vcvtsi2ss` (`rax` is the settings object the call before returned).
const SIM_RATE_FOLLOWS: [u8; 20] = [
    0x8b, 0x80, 0x10, 0x02, 0x00, 0x00, 0x85, 0xc0, 0x75, 0x05, 0xb8, 0xe8, 0x03, 0x00, 0x00, 0x0f, 0x1f, 0x44, 0x00, 0x00,
];

/// `CMAC_SIM_STEP=0` leaves the title's shortest game-time step as it was.
fn sim_step_switch(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off"))
}

/// Makes the title's shortest game-time step follow an uncapped frame rate
/// (2026-12-08: at a high frame rate the game ran too fast). The title steps each of its
/// timers by the real time since the last frame, but by at least
/// `1 / rate`, the rate made at title+0x2241fd0 from the frame-rate
/// setting. Cmac's "uncapped" writes the setting's 0 (the title's "no
/// limit"), for which that function returns its default of 30
/// (title+0x6159d50, read 2026-12-08): every frame then moved game time at
/// least 33.3 ms, so at 60 real frames a second the game ran at twice its
/// speed. Here 0 gives 1000 (a 1 ms shortest step: game time follows real
/// time), as Mudskipper's own engine does on AMD cards
/// (`mudskipper-loader`'s `frame_rate`, `Kind::SimRate`, part of
/// `MUD_FRAME_INTERVAL_MS`); a cap (30, 60, ...) gives its own rate, as
/// before. On by default; `CMAC_SIM_STEP=0` leaves it.
/// Call before the title runs.
pub fn sim_step_follows_rate(blake3_hex: &str, base: usize) {
    if !sim_step_switch(std::env::var("CMAC_SIM_STEP").ok().as_deref()) {
        tracing::info!("hook: the title's shortest game-time step left as it is (CMAC_SIM_STEP=0)");
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::warn!("hook: none for this build (game-time step): above 30 frames a second uncapped, the game runs fast");
        return;
    }
    // SAFETY: the retail build (its hash), mapped at `base`; the stock bytes
    // are compared first and no title code runs yet. Whole instructions are
    // replaced by as many bytes that end where the stock ones end.
    match unsafe { cmac_loader::patch(base + SIM_RATE, &SIM_RATE_STOCK, &SIM_RATE_FOLLOWS) } {
        Ok(()) => tracing::info!(
            "hook: the title's shortest game-time step follows the frame-rate cap, 1 ms uncapped (CMAC_SIM_STEP; was at least 33.3 ms uncapped)"
        ),
        Err(e) => tracing::warn!("hook: game-time step at title+{SIM_RATE:#x} not patched: {e}"),
    }
}

#[cfg(test)]
mod sim_step_tests {
    use super::{SIM_RATE_FOLLOWS, SIM_RATE_STOCK, sim_step_switch};

    /// The patch is as long as what it replaces and ends at the stock
    /// `vcvtsi2ss`; its `jne` lands past the `mov eax, 1000`; on unless 0.
    #[test]
    fn the_sim_step_patch_fits_and_is_on_unless_asked() {
        assert_eq!(SIM_RATE_FOLLOWS.len(), SIM_RATE_STOCK.len());
        // jne rel8 at 8..10 skips the 5-byte mov at 10..15.
        assert_eq!(&SIM_RATE_FOLLOWS[8..10], &[0x75, 0x05]);
        assert_eq!(&SIM_RATE_FOLLOWS[10..15], &[0xb8, 0xe8, 0x03, 0x00, 0x00]);
        assert_eq!(u32::from_le_bytes(SIM_RATE_FOLLOWS[11..15].try_into().unwrap()), 1000);
        // The stock load of the setting, kept as the first instruction.
        assert_eq!(&SIM_RATE_FOLLOWS[..6], &SIM_RATE_STOCK[14..20]);
        assert!(sim_step_switch(None));
        assert!(sim_step_switch(Some("1")));
        assert!(!sim_step_switch(Some("0")));
        assert!(!sim_step_switch(Some(" off ")));
    }
}

/// Detours the title's spatial audio endpoint initializer
/// (`cmac_game::hooks::SpatialAudioInit`) to diagnose COM failures on the
/// default endpoint and fall back to a working spatial render endpoint.
/// Call before the title runs.
pub fn spatial_audio_init(blake3_hex: &str, base: usize) {
    let Some(spec) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.spatial_audio_init.as_ref()) else {
        tracing::debug!("hook: none for this build (spatial audio fallback)");
        return;
    };
    // SAFETY: `spec` is looked up by this image's BLAKE3 hash and no title
    // thread runs yet.
    match unsafe { cmac_hle::spatial_fallback::install(base, spec) } {
        Ok(()) => tracing::debug!(
            "hook: spatial audio initializer at title+{:#x} hooked for COM diagnostics and endpoint fallback",
            spec.init.rva
        ),
        Err(e) => tracing::warn!(
            "hook: spatial audio initializer at title+{:#x} not hooked: {e}",
            spec.init.rva
        ),
    }
}

/// Computes the 2 MiB-aligned UI memory pool size for two 3840x2160 legacy UI
/// surfaces plus two `w x h` RGBA8 64 KiB-tiled (`SW_64KB_D_X`, 128x128 px/tile)
/// UI targets. The title asserts at `+0x247AF2D` that at most `0x1FFFFF` bytes
/// remain unused in this pool (Issues #7 & #14).
#[cfg(test)]
pub fn ui_pool_bytes_for(w: u32, h: u32) -> u32 {
    ui_pool_bytes_for_layout((3840, 2160), (w, h))
}

pub(crate) fn ui_pool_bytes_for_layout(legacy: (u32, u32), output: (u32, u32)) -> u32 {
    let surface_64k = |(width, height): (u32, u32)| -> u64 {
        u64::from(width.div_ceil(128)) * u64::from(height.div_ceil(128)) * 65_536
    };
    let total = surface_64k(legacy) * 2 + surface_64k(output) * 2;
    total.next_multiple_of(2 << 20) as u32
}

pub(crate) const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The settings collection's copy (`0x1D70750`), which every settings store
/// goes through (the init's apply, the runtime updates, the backups): its
/// last store of the video block and the `vzeroupper` after it (11 bytes).
/// The video settings start at collection `+0x450`, so the legacy UI flag is
/// at `+0x638` (settings `+0x1E8`, byte), the legacy UI size at
/// `+0x63C/+0x640` (`+0x1EC/+0x1F0`) and the output size at `+0x654/+0x658`
/// (`+0x204/+0x208`).
const SETTINGS_COPY: u32 = 0x01d7_0b98;
const STOCK_SETTINGS_COPY: &str = "9d8829e6720f7624fd7004b8905ccfd6e1d9c6610ec186100f8350e091344038";
const SETTINGS_COPY_LEN: usize = 11;
/// Padding (`int3`, 60 bytes from `0x55FF284`) between two functions, inside
/// the mapped code.
const SETTINGS_CAVE: u32 = 0x055f_f285;
const SETTINGS_CAVE_LEN: usize = 59;

/// Our code for the cave: the copy's store (as `vmovdqu`, the same store),
/// then the three settings as Series S has them, with `output` as the output,
/// and the jump back after the patched site.
fn settings_cave_bytes(base: usize, output: (u32, u32), legacy: (u32, u32), stage: Option<usize>) -> anyhow::Result<Vec<u8>> {
    let pair = |w: u32, h: u32| (u64::from(h) << 32 | u64::from(w)).to_le_bytes();
    let mut cave = Vec::with_capacity(SETTINGS_CAVE_LEN);
    cave.extend_from_slice(&[0xc5, 0xfe, 0x7f, 0x86, 0x38, 0x06, 0, 0]); // vmovdqu [rsi+0x638], ymm0
    cave.extend_from_slice(&[0xc6, 0x86, 0x38, 0x06, 0, 0, 0x01]); // mov byte [rsi+0x638], 1
    if let Some(stage) = stage {
        // The same aligned pair is read by the redirected UI-size references.
        // Keeping one source of truth permits a later frame-boundary update.
        cave.extend_from_slice(&[0x48, 0x8b, 0x05]); // mov rax, [rip + disp32]
        let next = base + SETTINGS_CAVE as usize + cave.len() + 4;
        let displacement = i32::try_from(stage as i64 - next as i64)?;
        cave.extend_from_slice(&displacement.to_le_bytes());
    } else {
        cave.extend_from_slice(&[0x48, 0xb8]); // mov rax, legacy size
        cave.extend_from_slice(&pair(legacy.0, legacy.1));
    }
    cave.extend_from_slice(&[0x48, 0x89, 0x86, 0x3c, 0x06, 0, 0]); // mov [rsi+0x63c], rax
    cave.extend_from_slice(&[0x48, 0xb8]); // mov rax, output size
    cave.extend_from_slice(&pair(output.0, output.1));
    cave.extend_from_slice(&[0x48, 0x89, 0x86, 0x54, 0x06, 0, 0]); // mov [rsi+0x654], rax
    cave.extend_from_slice(&[0xc5, 0xf8, 0x77]); // vzeroupper
    let back = i64::from(SETTINGS_COPY) + SETTINGS_COPY_LEN as i64 - (i64::from(SETTINGS_CAVE) + cave.len() as i64 + 5);
    cave.push(0xe9); // jmp back
    cave.extend_from_slice(&i32::try_from(back)?.to_le_bytes());
    anyhow::ensure!(cave.len() <= SETTINGS_CAVE_LEN, "settings cave code too long");
    Ok(cave)
}

/// `jmp cave` and NOPs over the copy's last store.
fn settings_copy_bytes() -> anyhow::Result<[u8; SETTINGS_COPY_LEN]> {
    let mut site = [0x90; SETTINGS_COPY_LEN];
    site[0] = 0xe9;
    let to = i64::from(SETTINGS_CAVE) - (i64::from(SETTINGS_COPY) + 5);
    site[1..5].copy_from_slice(&i32::try_from(to)?.to_le_bytes());
    Ok(site)
}

/// Replace the allocator's `mov ecx, immediate` with a read of a mutable
/// size. The call stub preserves flags and has the same net stack effect.
fn ui_pool_load_stub(address: usize) -> Vec<u8> {
    let mut code = vec![0x48, 0xb9]; // mov rcx, address
    code.extend_from_slice(&(address as u64).to_le_bytes());
    code.extend_from_slice(&[0x8b, 0x09, 0xc3]); // mov ecx, [rcx]; ret
    code
}

/// Native output profile. Verify the mode, scale and pool together before changing the
/// mapped image or starting title threads.
pub unsafe fn ultrawide_output(hash: &str, base: usize, series_s: bool, output: (u32, u32), legacy: (u32, u32)) -> anyhow::Result<()> {
    anyhow::ensure!(hash == RETAIL_BUILD, "unsupported build for native ultrawide output");
    let mode = base + 0x0615_c100;
    let scale = base + 0x028f_1e7e;
    let (pool, stock_pool) = if series_s {
        (base + 0x0247_ad45, [0xb8, 0, 0, 0x20, 5])
    } else {
        (base + 0x0247_ad4a, [0xb9, 0, 0, 0, 4])
    };
    // SAFETY: the caller holds the mapped retail image, identified above.
    unsafe {
        let stock_mode = (mode as *const [u8; 16]).read_unaligned();
        anyhow::ensure!(blake3::hash(&stock_mode).to_hex().as_str() ==
            "abfb5438d8153b6a0b8d08f33f4f0066e5383925b55aacc5f669131f3f51d4cf", "unexpected SDR mode");
        let stock_scale = (2.0f32 / 3.0).to_le_bytes();
        anyhow::ensure!((scale as *const [u8; 4]).read_unaligned() == stock_scale, "unexpected temporal scale");
        anyhow::ensure!((pool as *const [u8; 5]).read_unaligned() == stock_pool, "unexpected UI pool");
        let copy = base + SETTINGS_COPY as usize;
        let cave = base + SETTINGS_CAVE as usize;
        let stock_copy = (copy as *const [u8; SETTINGS_COPY_LEN]).read_unaligned();
        anyhow::ensure!(blake3::hash(&stock_copy).to_hex().as_str() == STOCK_SETTINGS_COPY, "unexpected settings copy");
        let code = settings_cave_bytes(base, output, legacy, crate::hud_virtual::stage_address())?;
        let jump = settings_copy_bytes()?;
        anyhow::ensure!((cave as *const [u8; SETTINGS_CAVE_LEN]).read_unaligned() == [0xcc; SETTINGS_CAVE_LEN], "unexpected settings padding");
        let mut new_mode = stock_mode;
        new_mode[..4].copy_from_slice(&output.0.to_le_bytes());
        new_mode[4..8].copy_from_slice(&output.1.to_le_bytes());
        let mut new_pool = stock_pool;
        new_pool[1..].copy_from_slice(&ui_pool_bytes_for_layout(legacy, output).to_le_bytes());
        cmac_loader::patch(cave, &[0xcc; SETTINGS_CAVE_LEN][..code.len()], &code)?;
        cmac_loader::patch(copy, &stock_copy, &jump)?;
        cmac_loader::patch(mode, &stock_mode, &new_mode)?;
        cmac_loader::patch(scale, &stock_scale, &1.0f32.to_le_bytes())?;
        if let Some(address) = crate::hud_virtual::pool_address() {
            // A live resize may temporarily need the previous layout's pool.
            // The title's assert assumes the pool is within 2 MiB of the
            // exact current allocation, which is not true if it has grown.
            let check = base + 0x0247_af2b;
            let stock_check = [0x76, 0x01];
            let oversized_ok = [0xeb, 0x01];
            anyhow::ensure!((check as *const [u8; 2]).read_unaligned() == stock_check, "unexpected UI pool size check");
            // SAFETY: the aligned writable word belongs to our HUD storage;
            // the stub is installed before title threads start.
            (address as *mut std::sync::atomic::AtomicU32)
                .write(std::sync::atomic::AtomicU32::new(ui_pool_bytes_for_layout(legacy, output)));
            cmac_loader::call_stub(pool, &stock_pool, &ui_pool_load_stub(address))?;
            cmac_loader::patch(check, &stock_check, &oversized_ok)?;
        } else {
            cmac_loader::patch(pool, &stock_pool, &new_pool)?;
        }
    }
    Ok(())
}

/// Patches the Series X (`+0x247AD4A`) and Series S (`+0x247AD45`) UI memory
/// pool sizes in the retail build when a custom output resolution is requested,
/// preventing the `+0x247AF2D` (`exit -2147483645`) assert at `System Init`.
pub fn ui_pool_for_resolution(blake3_hex: &str, base: usize, series_s: bool, size: (u32, u32)) -> bool {
    ui_pool_for_layout(blake3_hex, base, series_s, size, (3840, 2160))
}

/// [`ui_pool_for_resolution`] with the interface drawn at `ui` pixels (the
/// any-size edits' own size; 2026-12-22). True where the pool was changed.
pub fn ui_pool_for_layout(blake3_hex: &str, base: usize, series_s: bool, (w, h): (u32, u32), ui: (u32, u32)) -> bool {
    const UI_POOL_X: usize = 0x0247_AD4A; // mov ecx, 0x04000000 (64 MiB)
    const UI_POOL_S: usize = 0x0247_AD45; // mov eax, 0x05200000 (82 MiB)
    if blake3_hex != RETAIL_BUILD {
        return false;
    }
    // Stock Series X @ 3840x2160 (legacy flag 0) and Stock Series S @ 1920x1080 need no patch.
    if ui == (3840, 2160) && ((!series_s && (w, h) == (3840, 2160)) || (series_s && (w, h) == (1920, 1080))) {
        return false;
    }
    let pool = ui_pool_bytes_for_layout(ui, (w, h));
    let bytes = pool.to_le_bytes();
    let (rva, expected, replacement) = if series_s {
        (
            UI_POOL_S,
            [0xB8, 0x00, 0x00, 0x20, 0x05],
            [0xB8, bytes[0], bytes[1], bytes[2], bytes[3]],
        )
    } else {
        (
            UI_POOL_X,
            [0xB9, 0x00, 0x00, 0x00, 0x04],
            [0xB9, bytes[0], bytes[1], bytes[2], bytes[3]],
        )
    };
    // SAFETY: verified retail build hash and exact stock opcode bytes before patching.
    match unsafe { cmac_loader::patch(base + rva, &expected, &replacement) } {
        Ok(()) => {
            tracing::info!(
                width = w,
                height = h,
                pool_mb = pool >> 20,
                "hook: UI memory pool patched for custom resolution"
            );
            println!(
                "resolution     UI memory pool adjusted to {} MiB for {w}x{h}",
                pool >> 20
            );
            true
        }
        Err(e) => {
            tracing::warn!("hook: UI pool at title+{rva:#x} not patched: {e}");
            false
        }
    }
}

#[cfg(test)]
mod ui_pool_tests {
    use super::{SETTINGS_CAVE, settings_cave_bytes, ui_pool_bytes_for, ui_pool_bytes_for_layout};

    #[test]
    fn settings_copy_reads_the_shared_hud_size() {
        let base = 0x1_4000_0000usize;
        let stage = base + 0x0800_0000;
        let cave = settings_cave_bytes(base, (3440, 1440), (5160, 2160), Some(stage)).unwrap();
        let load = cave.windows(3).position(|bytes| bytes == [0x48, 0x8b, 0x05]).unwrap();
        let displacement = i32::from_le_bytes(cave[load + 3..load + 7].try_into().unwrap());
        let next = base + SETTINGS_CAVE as usize + load + 7;
        assert_eq!(next.checked_add_signed(displacement as isize), Some(stage));
    }

    #[test]
    fn ui_pool_matches_known_console_and_1440p_sizes() {
        assert_eq!(ui_pool_bytes_for(1920, 1080), 0x0520_0000); // 82 MiB (exact Series S stock)
        assert_eq!(ui_pool_bytes_for(2560, 1440), 0x05E0_0000); // 94 MiB
        assert_eq!(ui_pool_bytes_for(3840, 2160), 0x0800_0000); // 128 MiB
        assert_eq!(ui_pool_bytes_for(1664, 936), 0x04E0_0000); // 78 MiB
        assert_eq!(ui_pool_bytes_for(1280, 720), 0x0480_0000); // 72 MiB
        assert_eq!(ui_pool_bytes_for_layout((5160, 2160), (3440, 1440)), 128 << 20);
        assert_eq!(ui_pool_bytes_for_layout((3840, 2160), (3440, 1440)), 106 << 20);
        assert_eq!(ui_pool_bytes_for_layout((7680, 2160), (5120, 1440)), 188 << 20);
        assert_eq!(ui_pool_bytes_for_layout((3840, 2160), (5120, 1440)), 124 << 20);
    }

    #[test]
    fn ui_pool_for_3840x1200_keeps_the_authored_and_virtual_hud_layouts() {
        assert_eq!(ui_pool_bytes_for(3840, 1200), 102 << 20);
        assert_eq!(ui_pool_bytes_for_layout((6912, 2160), (3840, 1200)), 154 << 20);
    }
}

#[cfg(test)]
mod alias_pool_tests {
    use super::ALIAS_PAGES;

    #[test]
    fn alias_pool_count_survives_the_titles_32_bit_shift() {
        // The page allocation does `mov ecx, count; shl ecx, 16` and then
        // asks for `(bytes + 0xFFFF) >> 16` pages: the count must come back.
        let bytes = ALIAS_PAGES.checked_mul(1 << 16).expect("count fits the title's 32-bit bytes");
        assert_eq!((u64::from(bytes) + 0xFFFF) >> 16, u64::from(ALIAS_PAGES));
        // The most bytes of aliased resources at one step seen on Series X
        // at 3840x2160 with every quality option at ultra (#4585).
        assert!(u64::from(ALIAS_PAGES) << 16 >= 0x975D_0000);
    }
}

/// The write-combined heap's size given to the title in place of the
/// console's: the most its allocator's u32 offsets hold, on the heap's
/// 2 MiB pages.
const WC_HEAP: u64 = 0xF000_0000;
/// The alias pool's pages given to the title in place of the console's:
/// the most the title's count holds, since its page allocation turns the
/// count into bytes with a 32-bit `shl 16` (4 GiB less one page). The
/// pages are a reserved section never committed (`cmac_hle`
/// `alias_pool_pages`), so the count costs addresses, not memory. 2 GiB
/// was not enough for Series X at 3840x2160 with every quality option at
/// ultra: the placer (`+0x2473E20`) wanted 0x975D0000 bytes and broke at
/// `+0x2473E88` on every start (#4585).
const ALIAS_PAGES: u32 = 0xFFFF;

/// `xmem_extheap_alloc_vfn` and `xmem_extheap_free_vfn` as they were.
static WC_HEAP_ALLOC: AtomicUsize = AtomicUsize::new(0);
static WC_HEAP_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `xmem_extheap_alloc_vfn(allocator, size, align)`: the
/// function as it was, then the pages of what it handed out are committed
/// if the allocator is the write-combined heap's (`cmac_gpu::wcdemand`).
extern "system" fn wc_heap_alloc(allocator: u64, size: u64, align: u64) -> u64 {
    // SAFETY: the function as it was, with its arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(WC_HEAP_ALLOC.load(Ordering::Acquire)) };
    let at = original(allocator, size, align);
    cmac_hle::wcdemand::allocated(allocator as usize, at as usize, size as usize);
    at
}

/// In place of `xmem_extheap_free_vfn(allocator, address)`: the pages only
/// this allocation holds are given back, then the function as it was.
extern "system" fn wc_heap_free(allocator: u64, at: u64) -> u64 {
    cmac_hle::wcdemand::freeing(allocator as usize, at as usize);
    // SAFETY: the function as it was, with its arguments; its `rax` is passed back.
    let original: extern "system" fn(u64, u64) -> u64 =
        unsafe { std::mem::transmute(WC_HEAP_FREE.load(Ordering::Acquire)) };
    original(allocator, at)
}

/// Gives the title's write-combined heap and its alias pool room past the
/// console's (`cmac_game::hooks::Capacities`), in the image at `base`,
/// if it is a build we have them for. Both are sized for the console's
/// memory, by the model the title sees, and the title stops at a break
/// when its render targets do not fit: at the render sizes and quality
/// options this host is given they do not (the pool's placer wanted 811
/// and 1293 MiB of its 710; the heap had no range for a target of the
/// output's size). Here neither size is memory: the heap is a reservation
/// committed as the title allocates from it (`cmac_gpu::wcdemand`), and
/// the pool's pages are a section never committed, its targets and buffers
/// on the card only (`cmac_gpu::regions`).
///
/// The pool's page numbers lie in a table in the image with room for 1 GiB
/// of pages, so the table moves to memory of ours near the image and the
/// four instructions that address it are aimed there; without that the
/// pool keeps the console's size. Call before the title runs.
pub fn capacities(blake3_hex: &str, base: usize) {
    let Some(c) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.capacities.as_ref()) else {
        tracing::warn!("hook: none for this build (capacities): the write-combined heap and the alias pool are the console's");
        return;
    };
    cmac_hle::title_wc_heap(base + c.wc_heap_allocator);
    // The heap committed as it is used: both entries hooked, or the heap
    // stays the title's own commit (at the size patched below).
    let entries = [
        ("xmem_extheap_alloc_vfn", c.wc_heap_alloc, wc_heap_alloc as *const () as usize, &WC_HEAP_ALLOC),
        ("xmem_extheap_free_vfn", c.wc_heap_free, wc_heap_free as *const () as usize, &WC_HEAP_FREE),
    ];
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs = entries
        .iter()
        .find(|(_, f, ..)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    match differs {
        Some((name, f, ..)) => tracing::warn!("hook: {name} at title+{:#x} is not the code the table names", f.rva),
        None => {
            // SAFETY: the table is for this exact image (its hash), mapped at `base`, its
            // entries compared above, and no title code runs yet. The alloc's detour goes
            // first: alone it commits pages that are committed already.
            let placed = entries.iter().all(|&(name, f, hook, original)| {
                match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::warn!("hook: {name} at title+{:#x} not placed: {e}", f.rva);
                        false
                    }
                }
            });
            if placed {
                cmac_hle::wcdemand::arm(base + c.wc_heap_allocator);
                tracing::debug!("hook: write-combined heap reserved, committed as the title allocates from it");
            }
        }
    }
    // SAFETY (every patch below): the table is for this exact image (its
    // hash), mapped at `base`; each patch replaces bytes it compares
    // first with as many, and no title code runs yet.
    let heap = c
        .wc_heap
        .iter()
        .filter(|&&(rva, size)| match unsafe {
            cmac_loader::patch(base + rva, &size.to_le_bytes(), &WC_HEAP.to_le_bytes())
        } {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("hook: write-combined heap size at title+{rva:#x} not patched: {e}");
                false
            }
        })
        .count();
    tracing::debug!(
        "hook: write-combined heap of {WC_HEAP:#x} bytes in {heap} of {} rows of the title's sizes",
        c.wc_heap.len()
    );

    let table = match cmac_loader::near_data(base + c.alias_page_table, ALIAS_PAGES as usize * 8) {
        Ok(table) => table,
        Err(e) => {
            tracing::warn!("hook: alias pool not enlarged: {e}");
            return;
        }
    };
    // An instruction that addresses the table, aimed at `to`.
    let lea = |rva: usize, head: [u8; 3], to: usize| -> Option<[u8; 7]> {
        let disp = i32::try_from(to as i64 - (base + rva + 7) as i64).ok()?;
        let mut code = [0u8; 7];
        code[..3].copy_from_slice(&head);
        code[3..].copy_from_slice(&disp.to_le_bytes());
        Some(code)
    };
    let image = base + c.alias_page_table;
    let mut moved = 0;
    for &(rva, head) in &c.alias_page_table_uses {
        let done = match (lea(rva, head, image), lea(rva, head, table)) {
            (Some(old), Some(new)) => unsafe { cmac_loader::patch(base + rva, &old, &new) }.map_err(|e| e.to_string()),
            _ => Err("the table of ours is out of reach".to_owned()),
        };
        if let Err(e) = done {
            tracing::warn!("hook: alias pool not enlarged: its page table's use at title+{rva:#x}: {e}");
            break;
        }
        moved += 1;
    }
    if moved < c.alias_page_table_uses.len() {
        // All four or none: the page allocation fills the table the placer reads.
        for &(rva, head) in &c.alias_page_table_uses[..moved] {
            if let (Some(old), Some(new)) = (lea(rva, head, image), lea(rva, head, table)) {
                // SAFETY: as above; the bytes written a moment ago.
                let _ = unsafe { cmac_loader::patch(base + rva, &new, &old) };
            }
        }
        return;
    }
    let pages = c
        .alias_pages
        .iter()
        .filter(|&&(rva, opcode, count)| {
            let code = |n: u32| {
                let mut code = [opcode; 5];
                code[1..].copy_from_slice(&n.to_le_bytes());
                code
            };
            match unsafe { cmac_loader::patch(base + rva, &code(count), &code(ALIAS_PAGES)) } {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("hook: alias pool page count at title+{rva:#x} not patched: {e}");
                    false
                }
            }
        })
        .count();
    if pages > 0 {
        cmac_hle::alias_pool_pages(ALIAS_PAGES as usize);
    }
    tracing::debug!(
        "hook: alias pool of {ALIAS_PAGES:#x} pages ({} MiB) in {pages} of {} console models' counts, its page table moved to {table:#x}",
        ALIAS_PAGES as usize >> 4,
        c.alias_pages.len()
    );
}

/// `sub_140BC0380(this, size, slot)` as it was.
static SLOT_ENSURE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The allocator's recursive critical section, as the image has it: the
/// object, the lock and the unlock.
static ALLOCATOR_LOCK_OBJECT: AtomicUsize = AtomicUsize::new(0);
static ALLOCATOR_LOCK: AtomicUsize = AtomicUsize::new(0);
static ALLOCATOR_UNLOCK: AtomicUsize = AtomicUsize::new(0);
/// The allocator's capacity, watermark and two list heads, and whether the
/// one-shot log of them has run.
static RANGE_GLOBALS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static RANGE_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The slot ensure's arguments and result, and the lock's one argument.
type SlotEnsureFn = unsafe extern "system" fn(usize, u32, usize) -> usize;
type LockFn = unsafe extern "system" fn(usize);

/// Says once what the allocator's globals hold: the node array's capacity,
/// the free-range watermark and the two reserved list heads, and whether the
/// heads are the init's adjacent top pair (values `capacity-2`/`capacity-1`,
/// one apart, as the init at `+0x5BA9270` sets them — the globals themselves
/// sit two bytes apart, `0x908f030`/`0x908f032`). That is what makes the
/// free-node patch's `jbe` exactly the out-of-range half rather than a
/// guess (issue #395, S2 §2.2).
fn range_geometry_once() {
    if RANGE_LOGGED.swap(true, Ordering::Relaxed) {
        return;
    }
    // SAFETY: the title's four globals in its mapped image, read as the title
    // writes them (a u32 and three u16); this is a diagnostic of values the
    // allocator keeps for the run.
    let (capacity, watermark, head_a, head_b) = unsafe {
        (
            (RANGE_GLOBALS[0].load(Ordering::Relaxed) as *const u32).read_volatile(),
            (RANGE_GLOBALS[1].load(Ordering::Relaxed) as *const u16).read_volatile(),
            (RANGE_GLOBALS[2].load(Ordering::Relaxed) as *const u16).read_volatile(),
            (RANGE_GLOBALS[3].load(Ordering::Relaxed) as *const u16).read_volatile(),
        )
    };
    tracing::info!(
        capacity,
        watermark,
        head_a,
        head_b,
        "hook: range allocator's nodes, watermark, heads (heads adjacent, capacity-2/capacity-1: {})",
        head_a.wrapping_add(1) == head_b
    );
}

/// In place of `sub_140BC0380`: the slot's A and B sizes are read, the four
/// free/alloc helpers are called and the tail call runs as one step under the
/// allocator's own lock, so two workers cannot both pass the size test on one
/// slot and overwrite a live node (issue #395: a list cycle a walker spins on,
/// or a dangling -1 link whose merge writes 20 bytes times 0xFFFFFFFF past the
/// array). The helpers take the same object and it is recursive (the lock at
/// `+0x4B40` counts its owner's re-entries), so their own lock/unlock nest.
unsafe extern "system" fn slot_ensure_locked(this: usize, size: u32, slot: usize) -> usize {
    // SAFETY: all three are stored before the detour is placed and never change.
    let (lock, unlock, original) = unsafe {
        (
            std::mem::transmute::<usize, LockFn>(ALLOCATOR_LOCK.load(Ordering::Relaxed)),
            std::mem::transmute::<usize, LockFn>(ALLOCATOR_UNLOCK.load(Ordering::Relaxed)),
            std::mem::transmute::<usize, SlotEnsureFn>(SLOT_ENSURE_ORIGINAL.load(Ordering::Acquire)),
        )
    };
    let object = ALLOCATOR_LOCK_OBJECT.load(Ordering::Relaxed);
    range_geometry_once();
    // SAFETY: the allocator's own object and entry points, and the body as it
    // was with its own arguments.
    unsafe {
        lock(object);
        let out = original(this, size, slot);
        unlock(object);
        out
    }
}

/// Wraps the title's 16-bit range allocator's slot ensure in the allocator's
/// own lock and makes its free-node check reject the -1 link, in the image at
/// `base`, if it is a build we have them for
/// (`cmac_game::hooks::RangeAllocator`). Without the first, two workers can
/// both pass the slot size test and overwrite a live node: the free lists take
/// a cycle (a walker spins for good) or a link becomes -1 (the merge scales it
/// by the node's 20 bytes and writes far outside the array). Without the
/// second, `is_free_node(-1)` is true and the "mint a node" path hands -1 to
/// that merge. Call before the title runs.
///
/// Ported from Victory-xmem's `crates/victory-loader/src/range_allocator.rs`
/// (upstream PR #466, by vMohammad24, GPL-3.0-or-later; ported 2026-12-06):
/// the same two fixes at the same three RVAs, with `cmac_loader::detour`
/// building the relay, the copy of the displaced prologue and the jump back,
/// so no page is written executable and writable at once and no hand-written
/// trampoline is needed.
pub fn range_allocator(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "#395's hang and its -1 crash are not fixed";
    let Some(r) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.range_allocator.as_ref()) else {
        tracing::warn!("hook: none for this build (range allocator): {WITHOUT}");
        return;
    };
    for (slot, rva) in RANGE_GLOBALS.iter().zip([r.capacity, r.watermark, r.head_a, r.head_b]) {
        slot.store(base + rva, Ordering::Relaxed);
    }
    ALLOCATOR_LOCK_OBJECT.store(base + r.lock_object, Ordering::Relaxed);
    ALLOCATOR_LOCK.store(base + r.lock, Ordering::Relaxed);
    ALLOCATOR_UNLOCK.store(base + r.unlock, Ordering::Relaxed);
    let f = &r.slot_ensure;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`;
    // the entry bytes are whole instructions with no rip-relative operand and
    // no branch into them, and no title code runs yet.
    match unsafe {
        cmac_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            slot_ensure_locked as *const () as usize,
            &SLOT_ENSURE_ORIGINAL,
        )
    } {
        Ok(()) => tracing::info!(
            site = format_args!("{:#x}", f.rva),
            "hook: range allocator's slot ensure runs under the allocator's lock (the race between workers is gone)"
        ),
        Err(e) => tracing::warn!(
            "hook: range allocator's slot ensure at title+{:#x} not placed: {e}; {WITHOUT}",
            f.rva
        ),
    }
    let p = &r.is_free_node_head;
    // SAFETY: as above; the patch replaces bytes it compares first with as many.
    match unsafe { cmac_loader::patch(base + p.rva, p.old, p.new) } {
        Ok(()) => tracing::info!(
            site = format_args!("{:#x}", p.rva),
            "hook: range allocator's free-node check rejects the -1 link (the merge's wild write is unreachable from there)"
        ),
        Err(e) => tracing::warn!(
            "hook: range allocator's free-node check at title+{:#x} not patched: {e}; {WITHOUT}",
            p.rva
        ),
    }
}

#[cfg(test)]
mod range_allocator_tests {
    use super::{ALLOCATOR_LOCK, ALLOCATOR_LOCK_OBJECT, ALLOCATOR_UNLOCK, RANGE_LOGGED, RETAIL_BUILD, SLOT_ENSURE_ORIGINAL, slot_ensure_locked};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    static LOCKED: AtomicBool = AtomicBool::new(false);
    static LOCK_TIMEOUT: AtomicBool = AtomicBool::new(false);
    static ENTERED: AtomicBool = AtomicBool::new(false);
    static CONTENDED: AtomicBool = AtomicBool::new(false);
    static UNLOCKED_ENTRY: AtomicBool = AtomicBool::new(false);
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    static OVERLAPS: AtomicUsize = AtomicUsize::new(0);
    static SLOT_VALUE: AtomicUsize = AtomicUsize::new(0);
    static LOCK_CALLS: AtomicUsize = AtomicUsize::new(0);
    static LOCK_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    static UNLOCK_CALLS: AtomicUsize = AtomicUsize::new(0);

    struct RestoreCallbacks {
        original: usize,
        lock: usize,
        unlock: usize,
        object: usize,
        logged: bool,
    }

    impl Drop for RestoreCallbacks {
        fn drop(&mut self) {
            SLOT_ENSURE_ORIGINAL.store(self.original, Ordering::Release);
            ALLOCATOR_LOCK.store(self.lock, Ordering::Release);
            ALLOCATOR_UNLOCK.store(self.unlock, Ordering::Release);
            ALLOCATOR_LOCK_OBJECT.store(self.object, Ordering::Release);
            RANGE_LOGGED.store(self.logged, Ordering::Release);
        }
    }

    unsafe extern "system" fn test_lock(_: usize) {
        LOCK_ATTEMPTS.fetch_add(1, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while LOCKED.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            if std::time::Instant::now() >= deadline {
                LOCK_TIMEOUT.store(true, Ordering::Relaxed);
                return;
            }
            std::thread::yield_now();
        }
        LOCK_CALLS.fetch_add(1, Ordering::Relaxed);
    }

    unsafe extern "system" fn test_unlock(_: usize) {
        UNLOCK_CALLS.fetch_add(1, Ordering::Relaxed);
        LOCKED.store(false, Ordering::Release);
    }

    unsafe extern "system" fn test_slot_ensure(_: usize, size: u32, slot: usize) -> usize {
        if !LOCKED.load(Ordering::Acquire) {
            UNLOCKED_ENTRY.store(true, Ordering::Relaxed);
        }
        if ACTIVE.fetch_add(1, Ordering::SeqCst) != 0 {
            OVERLAPS.fetch_add(1, Ordering::SeqCst);
        }
        ENTERED.store(true, Ordering::Release);
        let old = SLOT_VALUE.load(Ordering::Relaxed);
        // Keep the first call inside the original until the second worker
        // has reached the lock callback, so this is actual lock contention.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while old == 0 && LOCK_ATTEMPTS.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        if old == 0 && LOCK_ATTEMPTS.load(Ordering::SeqCst) >= 2 {
            CONTENDED.store(true, Ordering::Relaxed);
        }
        SLOT_VALUE.store(old + size as usize, Ordering::Relaxed);
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
        slot
    }

    #[test]
    fn two_workers_updating_one_slot_enter_the_original_one_at_a_time() {
        LOCKED.store(false, Ordering::Relaxed);
        LOCK_TIMEOUT.store(false, Ordering::Relaxed);
        ENTERED.store(false, Ordering::Relaxed);
        CONTENDED.store(false, Ordering::Relaxed);
        UNLOCKED_ENTRY.store(false, Ordering::Relaxed);
        ACTIVE.store(0, Ordering::Relaxed);
        OVERLAPS.store(0, Ordering::Relaxed);
        SLOT_VALUE.store(0, Ordering::Relaxed);
        LOCK_CALLS.store(0, Ordering::Relaxed);
        LOCK_ATTEMPTS.store(0, Ordering::Relaxed);
        UNLOCK_CALLS.store(0, Ordering::Relaxed);
        let _restore = RestoreCallbacks {
            // Each function cast through a pointer first: this compiler refuses a function cast
            // straight to an integer (the same address; 2026-12-12).
            original: SLOT_ENSURE_ORIGINAL.swap(test_slot_ensure as *const () as usize, Ordering::AcqRel),
            lock: ALLOCATOR_LOCK.swap(test_lock as *const () as usize, Ordering::AcqRel),
            unlock: ALLOCATOR_UNLOCK.swap(test_unlock as *const () as usize, Ordering::AcqRel),
            object: ALLOCATOR_LOCK_OBJECT.swap(1, Ordering::AcqRel),
            logged: RANGE_LOGGED.swap(true, Ordering::AcqRel),
        };

        let (first, second, did_enter) = std::thread::scope(|scope| {
            let first = scope.spawn(|| unsafe { slot_ensure_locked(1, 1, 7) });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while !ENTERED.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            let did_enter = ENTERED.load(Ordering::Acquire);
            let second = did_enter.then(|| scope.spawn(|| unsafe { slot_ensure_locked(1, 1, 7) }));
            (first.join(), second.map(|worker| worker.join()), did_enter)
        });
        assert!(did_enter, "first worker did not reach the original");
        assert_eq!(first.unwrap(), 7);
        assert_eq!(second.unwrap().unwrap(), 7);
        assert_eq!(LOCK_CALLS.load(Ordering::Relaxed), 2);
        assert_eq!(LOCK_ATTEMPTS.load(Ordering::Relaxed), 2);
        assert_eq!(UNLOCK_CALLS.load(Ordering::Relaxed), 2);
        assert!(!LOCK_TIMEOUT.load(Ordering::Relaxed));
        assert!(CONTENDED.load(Ordering::Relaxed));
        assert!(!UNLOCKED_ENTRY.load(Ordering::Relaxed));
        assert_eq!(OVERLAPS.load(Ordering::Relaxed), 0);
        assert_eq!(SLOT_VALUE.load(Ordering::Relaxed), 2);
    }

    fn range_allocator() -> cmac_game::hooks::RangeAllocator {
        cmac_game::hooks::hooks(RETAIL_BUILD).and_then(|h| h.range_allocator).expect("the build's entry")
    }

    /// The free-node patch changes one byte of the check, `je` to `jbe`: same
    /// length, same target, so the free set only ever narrows (issue #395).
    #[test]
    fn the_free_node_check_rejects_the_negative_index() {
        let p = range_allocator().is_free_node_head;
        assert_eq!(p.old.len(), p.new.len());
        assert_eq!(p.old[7], 0x74, "je short");
        assert_eq!(p.new[7], 0x76, "jbe short");
        assert_eq!(&p.old[..7], &p.new[..7], "the compare is as it was");
        assert_eq!(p.old[8], p.new[8], "the same target");
        assert_eq!(p.old.iter().zip(p.new).filter(|(old, new)| old != new).count(), 1);
    }

    /// The slot ensure's prologue is whole instructions that fit a detour's
    /// displacement (5 to 19 bytes) and hold no RIP-relative operand, so the
    /// detour can move it to its copy (`cmac_loader::detour`).
    #[test]
    fn the_slot_ensure_prologue_fits_a_detour() {
        let f = range_allocator().slot_ensure;
        assert_eq!(f.entry.len(), 15);
        assert!((5..=19).contains(&f.entry.len()));
        assert!(f.rip_relative.is_empty());
    }

    /// The allocator's globals sit where the init reads and writes them: the
    /// capacity's dword, then the watermark and the two heads as u16s. The
    /// globals sit two bytes apart (`+0x14`/`+0x16` from the capacity's
    /// RVA); their VALUES are `capacity-2`/`capacity-1`, adjacent, which is
    /// what `jbe` relies on.
    #[test]
    fn the_allocator_geometry_is_the_one_the_init_sets() {
        let r = range_allocator();
        assert_eq!(r.watermark, r.capacity + 0x12);
        assert_eq!(r.head_a, r.capacity + 0x14);
        assert_eq!(r.head_b, r.capacity + 0x16);
        assert_eq!(r.head_b - r.head_a, 2);
    }
}

/// The title's functions as they were, for the detours below, and where
/// its globals for the pager's windows are.
static RELEASE: AtomicUsize = AtomicUsize::new(0);
static RELEASE_MAP: AtomicUsize = AtomicUsize::new(0);
static VERTEX_FILLS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static WINDOW_GLOBALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// The pager's windows as the title's globals hold them now.
fn pager_windows() -> cmac_hle::streamed::Windows {
    // SAFETY: the title's globals, eight bytes each, in its mapped image
    // (their addresses were stored before any detour could run).
    let read = |i: usize| unsafe { (WINDOW_GLOBALS[i].load(Ordering::Relaxed) as *const usize).read_volatile() };
    cmac_hle::streamed::Windows { cpu: read(0), size: read(1), gpu: read(2) }
}

/// The physical chunks of a resource map as the title lays it out: counts
/// of virtual and physical chunks at +0 and +1, chunks of 24 bytes
/// `{source, destination, size}` from +16, the physical ones after the
/// virtual ones; (destination, size) of each.
///
/// # Safety
/// `map` is a resource map the title passed to one of its functions, alive
/// for the call.
unsafe fn physical_chunks(map: *const u8) -> Vec<(usize, usize)> {
    // SAFETY: by the contract, the header and the chunks it counts.
    unsafe {
        let (virtuals, physicals) = (usize::from(map.read()), usize::from(map.add(1).read()));
        (virtuals..virtuals + physicals)
            .map(|i| {
                let chunk = map.add(16 + 24 * i).cast::<u64>();
                (chunk.add(1).read_unaligned() as usize, chunk.add(2).read_unaligned() as usize)
            })
            .collect()
    }
}

/// In place of `xmem_pager_writeback_ranges_if_unaliased_q(map)`, with the
/// layer's allocator in the pager's place (`cmac_gpu::pager`): the map's
/// physical chunks are final. The title's function does nothing else on a
/// console with a GPU, and with the pager's windows one it writes the
/// chunks' cache lines back, which is the console's concern and not the
/// host's. It has no result (what it leaves in the register is the window's
/// address or its loop's counter).
extern "system" fn chunks_placed(map: *const u8) {
    // SAFETY: the map the title passed, alive for this call.
    let chunks = unsafe { physical_chunks(map) };
    cmac_hle::streamed::placed(pager_windows(), &chunks);
}

/// In place of `xmem_stream_free_single_chunk_q(address, size,
/// is_physical)`: a physical chunk stops being final, then the function
/// gives it back (from then on it can be handed out again).
extern "system" fn chunk_released(address: u64, size: u64, is_physical: u64) -> u64 {
    // SAFETY: as above, three arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(RELEASE.load(Ordering::Acquire)) };
    // A byte, in the low byte of its register.
    if is_physical & 0xff != 0 {
        cmac_hle::streamed::released(
            pager_windows(),
            address as usize,
            size as usize,
            cmac_hle::streamed::Release::Chunk,
        );
    }
    original(address, size, is_physical)
}

/// In place of `xmem_resource_map_release_q(manager, map)`: the map's
/// physical chunks that go back other than through
/// `xmem_stream_free_single_chunk_q` (under 0x801 bytes, to the tiny slab;
/// all of a map with a page count at +2) stop being final, then the
/// function releases the map.
extern "system" fn map_released(manager: usize, map: *const u8) -> u64 {
    // SAFETY: as above, two arguments.
    let original: extern "system" fn(usize, *const u8) -> u64 =
        unsafe { std::mem::transmute(RELEASE_MAP.load(Ordering::Acquire)) };
    // SAFETY: the map the title passed, alive for this call.
    let (whole, chunks) = unsafe { (map.add(2).cast::<u16>().read_unaligned() != 0, physical_chunks(map)) };
    let windows = pager_windows();
    for (address, size) in chunks {
        if address != 0 && (whole || size < 0x801) {
            cmac_hle::streamed::released(windows, address, size, cmac_hle::streamed::Release::InMap);
        }
    }
    original(manager, map)
}

/// In place of one of the three functions that write the vertices of a
/// vertex-buffer editor copy (`fn(owner, ...)`): the function itself, then
/// the bytes of the vertex buffer of the copy the owner now shows are final
/// (`cmac_gpu::streamed::filled`). The buffer has no resource of the API
/// (bind 9: `gbuf_wants_d3d_resource` is false), so its range is read from
/// the title's buffer object.
fn vertex_copy_filled<const N: usize>(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was; it takes at most four integer
    // arguments and its `rax` is passed back as it comes.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(VERTEX_FILLS[N].load(Ordering::Acquire)) };
    let result = original(owner, b, c, d);
    // SAFETY: the owner the title passed, alive for this call: its current
    // copy at +32 (null if none was made), the copy's vertex buffer object
    // at +32 (null if its creation failed), which the copy keeps alive.
    let (memory, len) = unsafe {
        let copy = (owner as *const u8).add(32).cast::<usize>().read_unaligned();
        let buffer = if copy == 0 { 0 } else { (copy as *const u8).add(32).cast::<usize>().read_unaligned() };
        if buffer == 0 {
            (0, 0)
        } else {
            let buffer = resource_at(buffer as *const u8);
            (buffer.memory, buffer.len)
        }
    };
    cmac_hle::streamed::filled(pager_windows(), memory, len);
    result
}

extern "system" fn vertex_copy_filled_0(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<0>(owner, b, c, d)
}

extern "system" fn vertex_copy_filled_1(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<1>(owner, b, c, d)
}

extern "system" fn vertex_copy_filled_2(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<2>(owner, b, c, d)
}

/// Detours the streaming pager's placement and releases of chunks in the
/// image at `base`, if it is a build we have them for: what they say makes
/// physical chunks final for the host copies (`cmac_gpu::streamed`).
/// Call before the title runs.
pub fn streamed_final(blake3_hex: &str, base: usize) {
    let Some(chunks) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.streamed) else {
        tracing::warn!("hook: none for this build (streamed chunks): no streamed chunk is final");
        return;
    };
    for (slot, rva) in WINDOW_GLOBALS.iter().zip([chunks.window_a, chunks.window_size, chunks.window_b]) {
        slot.store(base + rva, Ordering::Relaxed);
    }
    // The vertex copies' fills: without them a vertex copy's piece keeps
    // the bytes it had when it was made (`cmac_gpu::pieces::filled`).
    let fills = [
        ("gbuf_vertex_copy_fill_q", vertex_copy_filled_0 as *const () as usize),
        ("gbuf_vertex_copy_fill_from_editor_q", vertex_copy_filled_1 as *const () as usize),
        ("gbuf_vertex_copy_fill_b_q", vertex_copy_filled_2 as *const () as usize),
    ];
    for (((name, hook), f), original) in fills.into_iter().zip(&chunks.vertex_copy_fills).zip(&VERTEX_FILLS) {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (streamed chunks)", f.rva),
            Err(e) => tracing::warn!(
                "hook: {name} at title+{:#x} not placed: {e}; vertex copies it fills keep the bytes \
                 they were made with (streamed chunks)",
                f.rva
            ),
        }
    }
    // The releases first: a placement detoured without them would leave
    // ranges final after their release.
    let detours = [
        ("xmem_stream_free_single_chunk_q", &chunks.release, chunk_released as *const () as usize, &RELEASE),
        ("xmem_resource_map_release_q", &chunks.release_map, map_released as *const () as usize, &RELEASE_MAP),
    ];
    for (name, f, hook, original) in detours {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (streamed chunks)", f.rva),
            Err(e) => {
                tracing::warn!(
                    "hook: {name} at title+{:#x} not placed: {e}; no streamed chunk is final \
                     (streamed chunks)",
                    f.rva
                );
                return;
            }
        }
    }
    let f = &chunks.place;
    // SAFETY: as above; the function is replaced for good (its entry is
    // compared first).
    match unsafe { cmac_loader::replace(base + f.rva, f.entry, chunks_placed as *const () as usize) } {
        Ok(()) => tracing::debug!(
            "hook: xmem_pager_writeback_ranges_if_unaliased_q at title+{:#x} replaced (streamed chunks)",
            f.rva
        ),
        Err(e) => {
            tracing::warn!(
                "hook: xmem_pager_writeback_ranges_if_unaliased_q at title+{:#x} not replaced: {e}; no \
                 streamed chunk is final (streamed chunks)",
                f.rva
            );
        }
    }
}

/// Where the title keeps what the replacements of its pager read: the
/// windows' bases and size, the prereserved window and its size (offsets
/// resolved to addresses), and the functions the readback's destination
/// calls.
static PAGER_GLOBALS: std::sync::OnceLock<PagerGlobals> = std::sync::OnceLock::new();

struct PagerGlobals {
    window_a: usize,
    window_size: usize,
    window_b: usize,
    prereserved: usize,
    prereserved_size: usize,
    readback: cmac_game::hooks::ReadbackCalls,
    base: usize,
}

fn pager_globals() -> &'static PagerGlobals {
    PAGER_GLOBALS.get().expect("set before the replacements are placed")
}

/// In place of `xmem_pager_init(window_size, pool_size)`: the arena of the
/// layer's allocator, of the window's size (the prereserved window's, which
/// overrides the argument as in the title's code), in the title's window's
/// address range (XMem flags 0x21: from 4 GiB to 2^40), published as both
/// windows; no pool, no pool view, no queue. Beside it, by the same call,
/// the range of the pieces' addresses (`cmac_gpu::pieces`), of the
/// same size: reserved, never backed. 0 if the windows are set already, or
/// the arena cannot be reserved (said).
extern "system" fn pager_init(window_size: u64, _pool_size: u64) -> u64 {
    let g = pager_globals();
    // SAFETY: the title's globals, eight bytes each, in its mapped image.
    let read = |at: usize| unsafe { (at as *const u64).read_volatile() };
    if read(g.window_a) != 0 {
        return 0;
    }
    let (pre, pre_size) = (read(g.prereserved), read(g.prereserved_size));
    let size = if pre != 0 && pre_size != 0 { pre_size } else { window_size } as usize;
    const MEM_RESERVE: u32 = 0x2000;
    const PAGE_READWRITE: u32 = 4;
    let arena =
        cmac_hle::modules::xmem::XMemVirtualAlloc(std::ptr::null_mut(), size, MEM_RESERVE, 0x21, PAGE_READWRITE);
    if arena.is_null() {
        cmac_hle::pager::not_reserved(size);
        return 0;
    }
    cmac_hle::pager::open(arena as usize, size);
    let pieces =
        cmac_hle::modules::xmem::XMemVirtualAlloc(std::ptr::null_mut(), size, MEM_RESERVE, 0x21, PAGE_READWRITE);
    if pieces.is_null() {
        cmac_hle::pieces::not_reserved(size);
    } else {
        cmac_hle::pieces::open(pieces as usize, size);
    }
    // SAFETY: the title's globals, as above; no title thread reads them
    // before the init returns.
    unsafe {
        (g.window_size as *mut u64).write_volatile(size as u64);
        (g.window_b as *mut u64).write_volatile(arena as u64);
        (g.window_a as *mut u64).write_volatile(arena as u64);
    }
    1
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`.
extern "system" fn pager_alloc_map(_cmds: usize, map: *mut u8) -> u64 {
    // SAFETY: the title's resource map, alive for the call.
    u64::from(unsafe { cmac_hle::pager::alloc_map(map) })
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`.
extern "system" fn pager_free_map(_cmds: usize, map: *mut u8) {
    // SAFETY: as above.
    unsafe { cmac_hle::pager::free_map(map) }
}

/// In place of `xmem_pager_span_encode(address, size)`: no span of pool
/// pages, so every read names its destination by address.
extern "system" fn pager_span_encode(_address: u64, _size: u64) -> u64 {
    0
}

/// In place of `xmem_readback_item_alloc_dest_q(item)` (0x1409799E0, read
/// in its disassembly): it sizes the item and says where the CPU reads the
/// texture, as the title's does with three differences. The copy into a
/// block of the general heap is made whenever `tex_readback_copy_wanted_q`
/// says so (the title's test that window A is not window B is gone: the
/// card's memory is apart from the processor's here, always); the
/// texture's address is taken as it is (the title moves one in window B
/// into window A; the allocator's arena is both windows); and an item over
/// a texture the card writes reads a block of the layer's (below).
///
/// The item (`rage_tex_readback_item`): +8 its descriptor (width +8, height
/// +0xA, depth +0xC, dimension +0xE, format +0xF), +0x18 the CPU's source,
/// +0x24 the size, +0x30 the texture, +0x38 the getter, +0x40 the mip
/// (eight bytes copied), +0x48 the kind, +0x50 the copy's destination,
/// +0x58 the row pitch. The texture (`rage_gpu_resource`): +8 the count,
/// +0xC the stride (low 12 bits), +0xE the bind flags, +0x10 the memory
/// flags, +0x18 the memory, +0x20 the resource, +0x30 the attribute list,
/// +0x38 its descriptor, whose byte +0xC (+0x44) holds the flags.
extern "system" fn readback_dest(item: *mut u8) -> u64 {
    let g = pager_globals();
    let calls = &g.readback;
    let at = |rva: usize| g.base + rva;
    // SAFETY: the title's functions at their offsets in this build, with
    // the signatures read in their disassembly.
    let (substitute, blocks, bits, getter, set_getter, copy_wanted, new16, plain_size) = unsafe {
        (
            std::mem::transmute::<usize, extern "system" fn(u32) -> u32>(at(calls.substitute)),
            std::mem::transmute::<usize, extern "system" fn(u32, u32, u32) -> u32>(at(calls.blocks)),
            std::mem::transmute::<usize, extern "system" fn(u32) -> u32>(at(calls.bits)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8) -> usize>(at(calls.getter)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8, usize)>(at(calls.set_getter)),
            std::mem::transmute::<usize, extern "system" fn(usize, u8) -> u64>(at(calls.copy_wanted)),
            std::mem::transmute::<usize, extern "system" fn(u64) -> u64>(at(calls.new16)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8) -> u32>(at(calls.plain_size)),
        )
    };
    // SAFETY: the item the title passed and its texture, alive for the call,
    // at the offsets above.
    unsafe {
        let mut format = u32::from(item.add(0xF).read());
        if (format <= 0x37 && (0x0080_0100_0010_0000u64 >> format) & 1 != 0) || format == 0x76 {
            format = substitute(format);
            item.add(0xF).write(format as u8);
        }
        let texture = item.add(0x30).cast::<*mut u8>().read_unaligned();
        // Block-compressed formats (BC1 to BC5, BC6H and BC7, and 121 to 124):
        // a row of blocks is four rows of pixels.
        let bc = (format.wrapping_sub(0x46) as u8) < 0xF
            || (format.wrapping_sub(0x5E) as u8) < 6
            || (format.wrapping_sub(0x79) as u8) < 4;
        let shift = u32::from(bc) * 2;
        let width = blocks(u32::from(item.add(8).cast::<u16>().read_unaligned()), format, 0);
        let height = blocks(u32::from(item.add(0xA).cast::<u16>().read_unaligned()), format, 0);
        // Bits times width, in bytes (per row of blocks for a compressed
        // format), on 256 bytes, at least 256.
        let row = (bits(format).wrapping_mul(width) >> ((shift ^ 3) & 31)).wrapping_add(0xFF) & 0xFFFF_FF00;
        let pitch = if row >= 0x101 { row } else { 0x100 };
        item.add(0x58).cast::<u32>().write_unaligned(pitch);
        let depth =
            if item.add(0xE).read() == 3 { u32::from(item.add(0xC).cast::<u16>().read_unaligned()) } else { 1 };
        item.add(0x24).cast::<u32>().write_unaligned(depth.wrapping_mul(height).wrapping_mul(pitch >> shift));
        item.add(0x50).cast::<u64>().write_unaligned(0);
        // A texture the card writes: the console's reader read its memory
        // in place, through a layout of the texture's. Here the item reads
        // a block of the layer's holding the item's level, rows in order at
        // the item's pitch (`crate::copyback::item_block`), through the
        // layout of the item's description (its level the first) in the
        // plain layout: swizzle mode (byte 8) 0 and flags byte 0xC without
        // 0x10, which would force a tiled mode (`tex_desc_to_d3d_desc`).
        let resource = texture.add(0x20).cast::<usize>().read_unaligned();
        if crate::copyback::card_written(resource) {
            let mut block = [0u64; 4];
            let b = block.as_mut_ptr().cast::<u8>();
            std::ptr::copy_nonoverlapping(item.add(8).cast_const(), b, 14);
            b.add(8).write(0);
            b.add(0xC).write(b.add(0xC).read() & !0x10);
            b.add(0xE).write(texture.add(0x10).read() & 3);
            b.add(0x18).cast::<u32>().write_unaligned(u32::from(texture.add(0xE).cast::<u16>().read_unaligned()));
            b.add(0x1C).write(item.add(0x48).read());
            let layout = getter(b);
            set_getter(item, layout);
            return crate::copyback::item_block(item as usize, resource, layout);
        }
        // The getter's block: the texture's descriptor (its first 14
        // bytes), the memory flags' low two bits, the item's mip (eight
        // bytes), the bind flags, the kind. The title leaves byte 15 and
        // the last three as its stack held them; here they are 0.
        let mut block = [0u64; 4];
        let b = block.as_mut_ptr().cast::<u8>();
        b.cast::<u64>().write_unaligned(texture.add(0x38).cast::<u64>().read_unaligned());
        b.add(6).cast::<u64>().write_unaligned(texture.add(0x3E).cast::<u64>().read_unaligned());
        b.add(0xE).write(texture.add(0x10).read() & 3);
        b.add(0x10).cast::<u64>().write_unaligned(item.add(0x40).cast::<u64>().read_unaligned());
        b.add(0x18).cast::<u32>().write_unaligned(u32::from(texture.add(0xE).cast::<u16>().read_unaligned()));
        b.add(0x1C).write(item.add(0x48).read());
        set_getter(item, getter(b));
        let mut memory = texture.add(0x18).cast::<u64>().read_unaligned();
        if memory == 0 {
            // The resource's GPU address (its vtable's +88).
            let resource = texture.add(0x20).cast::<*mut usize>().read_unaligned();
            let vtable = resource.read() as *const usize;
            let gpu_address: extern "system" fn(*mut usize) -> u64 = std::mem::transmute(vtable.add(11).read());
            memory = gpu_address(resource);
        }
        let bytes = u32::from(texture.add(0xC).cast::<u16>().read_unaligned() & 0xFFF)
            .wrapping_mul(texture.add(8).cast::<u32>().read_unaligned());
        if copy_wanted(texture.add(0x30).cast::<usize>().read_unaligned(), texture.add(0x44).read()) != 0 {
            memory = new16(u64::from(bytes));
            item.add(0x50).cast::<u64>().write_unaligned(memory);
        }
        item.add(0x18).cast::<u64>().write_unaligned(memory);
        let size = if bytes != 0 { bytes } else { plain_size(item.add(8)) };
        item.add(0x24).cast::<u32>().write_unaligned(size);
        u64::from(size)
    }
}

/// Replaces the streaming pager's entry points in the image at `base` with
/// the layer's allocator (`cmac_gpu::pager`). All or none: every entry
/// is compared before the first is written. The layer serves streamed
/// memory only through the allocator, so a build with no table, or an
/// image whose entries are not the code the table names, is an error that
/// stops the run. Call before the title runs, and before
/// [`streamed_final`], which follows it.
/// `budget`: the pool budget the launch asked for in the title's place, in
/// bytes (`cmac_gpu::pager`, `lower_budget`).
pub fn stream_pager(blake3_hex: &str, base: usize, budget: Option<u64>) -> Result<(), String> {
    let Some(p) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.stream_pager) else {
        return Err("no table of the streaming pager's entry points for this build (stream pager): the layer serves \
                    streamed memory only through its allocator in the pager's place"
            .into());
    };
    let replacements = [
        ("xmem_pager_init", p.init, pager_init as *const () as usize),
        ("xmem_pager_alloc_resource_map", p.alloc_map, pager_alloc_map as *const () as usize),
        ("xmem_pager_free_resource_map", p.free_map, pager_free_map as *const () as usize),
        ("xmem_pager_span_encode", p.span_encode, pager_span_encode as *const () as usize),
        ("xmem_readback_item_alloc_dest_q", p.readback_dest, readback_dest as *const () as usize),
    ];
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs = replacements
        .iter()
        .find(|(_, f, _)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    if let Some((name, f, _)) = differs {
        return Err(format!(
            "{name} at title+{:#x} is not the code the table names (stream pager): the layer serves streamed memory \
             only through its allocator in the pager's place",
            f.rva
        ));
    }
    let _ = PAGER_GLOBALS.set(PagerGlobals {
        window_a: base + p.window_a,
        window_size: base + p.window_size,
        window_b: base + p.window_b,
        prereserved: base + p.prereserved,
        prereserved_size: base + p.prereserved_size,
        readback: p.readback_calls,
        base,
    });
    cmac_hle::pager::install(
        cmac_hle::pager::Title {
            lock: base + p.lock,
            lock_fn: base + p.lock_fn,
            unlock_fn: base + p.unlock_fn,
            used: base + p.used,
            budget: base + p.budget,
            starved: base + p.starved,
            peak: base + p.peak,
            categories: base + p.categories,
        },
        cmac_hle::modules::dstorage::destination_in_flight,
        budget,
    );
    for (name, f, hook) in replacements {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, its entries compared above, and no title code runs yet.
        match unsafe { cmac_loader::replace(base + f.rva, f.entry, hook) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} replaced (stream pager)", f.rva),
            // With some replaced and not all, hand-outs and releases would
            // go to two allocators.
            Err(e) => panic!("{name} at title+{:#x} not replaced after its entry was compared: {e}; the pager would be \
                              half replaced", f.rva),
        }
    }
    mip_job_clamp(base, p.mip_job_alloc);
    Ok(())
}

static MIP_JOB_ALLOC: AtomicUsize = AtomicUsize::new(0);

/// In place of the maker of the title's mip jobs: the same call with free
/// bytes the job can store (`cmac_gpu::pager::raise`).
extern "system" fn mip_job_alloc(free: i64, b: u64, c: u64, d: u64) -> usize {
    // SAFETY: the address the detour stored, of the function's moved start.
    let original: extern "system" fn(i64, u64, u64, u64) -> usize =
        unsafe { std::mem::transmute(MIP_JOB_ALLOC.load(Ordering::Acquire)) };
    original(cmac_hle::pager::raise::clamp_free_bytes(free), b, c, d)
}

/// Detours the maker of the title's mip jobs, without which the title's streaming pool is
/// not raised (`CMAC_STREAM_POOL_RAISE`); where that is off or the entry is another,
/// nothing is changed.
fn mip_job_clamp(base: usize, f: cmac_game::hooks::Function) {
    if !cmac_hle::pager::raise::enabled() {
        return;
    }
    // SAFETY: the image is mapped at `base`; the entry's bytes are read.
    let is = unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } == f.entry;
    // SAFETY: the table is for this exact image (its hash), its entry compared, and no title code runs yet.
    let made = is.then(|| unsafe {
        cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, mip_job_alloc as *const () as usize, &MIP_JOB_ALLOC)
    });
    match made {
        Some(Ok(())) => {
            cmac_hle::pager::raise::clamp_installed();
            tracing::debug!("hook: the maker of mip jobs at title+{:#x} detoured (stream pool)", f.rva);
        }
        Some(Err(e)) => {
            tracing::warn!("hook: the maker of mip jobs at title+{:#x} not detoured: {e}; the title's streaming pool keeps its size", f.rva);
        }
        None => {
            tracing::warn!("hook: title+{:#x} is not the maker of mip jobs the table names; the title's streaming pool keeps its size", f.rva);
        }
    }
}

/// The title's function that calls a render phase, as it was; the offset
/// of the phase's number in its record; and for each number the names of
/// its zone on the card's rows and of its zone on the recording thread.
static PHASE_INVOKE: AtomicUsize = AtomicUsize::new(0);
static PHASE_ID: AtomicUsize = AtomicUsize::new(0);
static PHASE_NAMES: std::sync::OnceLock<Vec<(&'static str, &'static str)>> = std::sync::OnceLock::new();

/// In place of the title's call of a render phase: the same call, with the
/// phase named to the layer for as long as it records
/// (`cmac_hle::cardzones::title_records`), and a zone on this thread.
extern "system" fn phase_invoke(phase: usize) -> u64 {
    // SAFETY: the address the detour stored, of the function's moved start.
    let original: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(PHASE_INVOKE.load(Ordering::Acquire)) };
    // SAFETY: the title's record of the phase, which it is about to read.
    let id = unsafe { ((phase + PHASE_ID.load(Ordering::Relaxed)) as *const u32).read_unaligned() };
    let names = PHASE_NAMES.get().and_then(|names| names.get(id as usize)).copied();
    let _zone = cmac_tracy::Zone::named(names.map_or("title records a phase", |n| n.1));
    let before = cmac_hle::cardzones::title_records(names.map(|n| n.0));
    let result = original(phase);
    cmac_hle::cardzones::title_records(before);
    result
}

/// In a build that is a profiler's client or when `CMAC_CARD_TIMES=1` sums
/// GPU time by render phase: detours the title's call of a render phase in
/// the image at `base`, if it is a build we have it for, so the zones of
/// the card's time are grouped by the phase whose work they are. Call
/// before the title runs.
pub fn render_phases(blake3_hex: &str, base: usize) {
    // (`CMAC_RT_STATE_LOG` names them too, 2026-12-23.)
    if !cmac_hle::cardzones::phases_named() {
        return;
    }
    const WITHOUT: &str = "the zones of the card's time are not grouped by the title's phases";
    let Some(phases) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.render_phases) else {
        tracing::warn!("hook: none for this build (render phases): {WITHOUT}");
        return;
    };
    PHASE_ID.store(phases.id, Ordering::Relaxed);
    let _ = PHASE_NAMES.set(
        (0..256u32)
            .map(|id| -> (&'static str, &'static str) {
                let text = match phases.names.iter().find(|(n, _)| *n == id) {
                    Some((_, name)) => format!("phase {id}: {name}"),
                    None => format!("phase {id}"),
                };
                let recorded = format!("title records {text}");
                (Box::leak(text.into_boxed_str()), Box::leak(recorded.into_boxed_str()))
            })
            .collect(),
    );
    let f = phases.invoke;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, phase_invoke as *const () as usize, &PHASE_INVOKE) } {
        Ok(()) => tracing::debug!("hook: frame_render_phase_invoke at title+{:#x} (render phases)", f.rva),
        Err(e) => tracing::warn!("hook: frame_render_phase_invoke at title+{:#x} not placed: {e}; {WITHOUT} (render phases)", f.rva),
    }
}

/// `frame_render_phases_create` as it was.
static PHASES_CREATE: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_render_phases_create()`: the function, which ends
/// with the title's own wait for all its pipeline jobs, then the layer's
/// wait for the host pipelines of what it created
/// (`cmac_gpu::pipeline`, `make::wait_until_all_made`).
extern "system" fn phases_created() -> u64 {
    // SAFETY: the function as it was; it takes no argument.
    let original: extern "system" fn() -> u64 = unsafe { std::mem::transmute(PHASES_CREATE.load(Ordering::Acquire)) };
    // The world's load began: with the startup compile still under way, the world-load window opens here
    // (2026-12-12, `cmac_gpu::pipeline`).
    cmac_gpu::pipeline::render_phases_building();
    let result = original();
    cmac_hle::modules::d3d12x::wait_until_all_made();
    result
}

/// Detours the routine that builds the title's render phases in the image
/// at `base`, if it is a build we have it for: the title then waits there
/// for the host pipelines too, and its world does not start before they
/// are made. Call before the title runs.
pub fn render_phases_create(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "a first run's world starts while its pipelines are still being made";
    let Some(f) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.render_phases_create) else {
        tracing::warn!("hook: none for this build (frame_render_phases_create): {WITHOUT}");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, phases_created as *const () as usize, &PHASES_CREATE) } {
        Ok(()) => {
            cmac_hle::modules::d3d12x::render_phases_hooked();
            tracing::debug!("hook: frame_render_phases_create at title+{:#x} (held until every pipeline is made)", f.rva)
        }
        Err(e) => tracing::warn!("hook: frame_render_phases_create at title+{:#x} not placed: {e}; {WITHOUT}", f.rva),
    }
}

/// `frame_game_state_ingame_tick_q` as it was.
static INGAME_TICK: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_game_state_ingame_tick_q(state)`: the driver's Anti-Lag 2 update
/// just before the tick reads the pad, then the function, between the driver's sleep with
/// the start of a frame's simulation and that simulation's end (`cmac_gpu::reflex`).
///
/// Anti-Lag 2 goes first, as the SDK asks for its `Update` immediately
/// before the input is read. The two are never on together on one card (a
/// card has NVIDIA's driver or AMD's, not both); without the option a tick
/// costs Anti-Lag 2 one atomic load.
extern "system" fn ingame_ticking(state: usize) -> usize {
    use cmac_hle::modules::placement::raise;
    // SAFETY: the function as it was; its caller passes the state alone.
    let original: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(INGAME_TICK.load(Ordering::Acquire)) };
    raise::tick_asked(); // (`CMAC_JOB_RAISE`, 2026-12-30; ahead of the waits, which can hide its calls)
    cmac_gpu::stagetimes::tick_asked();
    #[cfg(windows)]
    cmac_hle::antilag::tick_start();
    cmac_hle::reflex::tick_begin();
    cmac_gpu::stagetimes::tick_began();
    raise::tick_began();
    crate::jobsleep::standby::ticking(true);
    let result = original(state);
    crate::jobsleep::standby::ticking(false);
    cmac_gpu::stagetimes::tick_ended();
    game_step_read();
    cmac_hle::reflex::tick_end();
    result
}

/// Mud-Vision's sim-step source (cmac-gpu `gdfg/mudvision/simstep.rs`; AMD only, behind
/// `CMAC_AMD_MUDVISION_SIMSTEP=hook`). Reached by symbol because that module is private to cmac-gpu.
mod mudvision_simstep {
    unsafe extern "C" {
        #[link_name = "cmac_mudvision_simstep_wanted"]
        pub(super) safe fn wanted() -> bool;
        #[link_name = "cmac_mudvision_simstep_seconds"]
        pub(super) safe fn seconds(step: f32);
    }
}

/// The address of the game timer's step (f32 seconds), set by [`reflex`] once the in-game tick is
/// detoured on a build whose table has the timer; 0 otherwise (Mud-Vision then uses the tick gap).
static GAME_STEP_AT: AtomicUsize = AtomicUsize::new(0);

/// Where the game timer's step is, for a table entry at `base`: none without the entry or the tick's
/// detour, or for an address that is not an aligned f32.
fn game_step_at(timer: Option<cmac_game::hooks::GameTimer>, base: usize, tick_hooked: bool) -> Option<usize> {
    let t = timer.filter(|_| tick_hooked && base != 0)?;
    let at = base.checked_add(t.record)?.checked_add(t.step_seconds_at)?;
    (at % std::mem::align_of::<f32>() == 0).then_some(at)
}

/// After the in-game tick: the step the game timer took, to Mud-Vision's sim step, while it asks for it.
/// One load and Mud-Vision's one atomic load while it is off.
#[inline]
fn game_step_read() {
    let at = GAME_STEP_AT.load(Ordering::Acquire);
    if at != 0 && mudvision_simstep::wanted() {
        // SAFETY: the table's timer record for this exact image (its hash), mapped at the base
        // `reflex` was given; an aligned f32 the title's timer update writes whole.
        let step = unsafe { (at as *const f32).read_volatile() };
        mudvision_simstep::seconds(step);
    }
}

/// `frame_post_frame_token` as it was.
static POST_FRAME_TOKEN: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_post_frame_token(token)`, which the render thread
/// calls as it begins a frame: the frame takes its number
/// (`cmac_gpu::reflex`), a change of upscaler not yet taken asks for the
/// title's frame reset (`cmac_gpu::dlss` `render_frame_begins`), then
/// the function, which posts the item the submit thread runs.
extern "system" fn frame_token_posting(token: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(POST_FRAME_TOKEN.load(Ordering::Acquire)) };
    cmac_hle::reflex::frame_posted(token);
    cmac_hle::dlss::render_frame_begins();
    cmac_hle::rrtitle::render_frame_begins();
    crate::hud_virtual::frame_begins();
    // The learning library's area map (A3, 2026-12-23): where the camera is, once a frame on
    // this thread (its flags pick the drawing record). One relaxed load while it is off.
    if cmac_gpu::whereabouts::wanted()
        && let Some(c) = camera()
    {
        cmac_gpu::whereabouts::publish([c.matrix[3][0], c.matrix[3][1], c.matrix[3][2]]);
    }
    // The pictures of a benchmark flight (2026-12-30): each new frame's camera, for its present.
    if token == 0 && cmac_gpu::capture::flight::on() {
        cmac_gpu::capture::flight::frame_begins(camera().map(|c| [c.matrix[3][0], c.matrix[3][1], c.matrix[3][2]]));
    }
    original(token)
}

/// Whether the render thread's frame begin is hooked (`frame_token_posting`, placed by
/// [`reflex`]).
pub fn frame_hooked() -> bool {
    POST_FRAME_TOKEN.load(Ordering::Acquire) != 0
}

/// Detours the title's in-game tick and its render thread's posting of a
/// frame's token item in the image at `base`, if it is a build we have them
/// for: the driver's low latency mode then decides when a frame's
/// simulation starts, the frame's number goes with it to its present, and
/// the render thread's frame begin is where the upscaler asks for a frame reset
/// (the third place, the frame heaps' flip, is a heap event's hook). Call
/// before the title runs.
pub fn reflex(blake3_hex: &str, base: usize) {
    let hooks = cmac_game::hooks::hooks(blake3_hex);
    const NO_TICK: &str = "Reflex's markers have no simulation and its sleep is not called";
    const NO_POST: &str = "no present carries its tick's frame number, and a change of upscaler waits for the next start";
    let places = [
        ("frame_game_state_ingame_tick_q", hooks.and_then(|h| h.ingame_tick), ingame_ticking as *const () as usize, &INGAME_TICK, NO_TICK),
        ("frame_post_frame_token", hooks.and_then(|h| h.post_frame_token), frame_token_posting as *const () as usize, &POST_FRAME_TOKEN, NO_POST),
    ];
    for (name, function, replacement, original, without) in places {
        let Some(f) = function else {
            tracing::warn!("hook: none for this build ({name}): {without}");
            continue;
        };
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, replacement, original) } {
            Ok(()) => {
                tracing::debug!("hook: {name} at title+{:#x} (Reflex)", f.rva);
                if std::ptr::eq(original, &POST_FRAME_TOKEN) {
                    cmac_hle::dlss::render_thread_hooked();
                }
            }
            Err(e) => tracing::warn!("hook: {name} at title+{:#x} not placed: {e}; {without}", f.rva),
        }
    }
    let tick_hooked = INGAME_TICK.load(Ordering::Acquire) != 0;
    if let Some(at) = game_step_at(hooks.and_then(|h| h.game_timer), base, tick_hooked) {
        GAME_STEP_AT.store(at, Ordering::Release);
    }
}

#[cfg(test)]
mod game_step_tests {
    use super::game_step_at;
    use cmac_game::hooks::GameTimer;

    const T: GameTimer = GameTimer { record: 0x1000, step_seconds_at: 0xC };

    /// The step's address only with the entry, the tick's detour and an aligned f32.
    #[test]
    fn found_only_with_the_entry_and_the_tick() {
        assert_eq!(game_step_at(Some(T), 0x1_4000_0000, true), Some(0x1_4000_100C));
        assert_eq!(game_step_at(None, 0x1_4000_0000, true), None, "no entry for this build");
        assert_eq!(game_step_at(Some(T), 0x1_4000_0000, false), None, "the tick not detoured");
        assert_eq!(game_step_at(Some(T), 0, true), None);
        assert_eq!(game_step_at(Some(GameTimer { step_seconds_at: 0xD, ..T }), 0x1_4000_0000, true), None, "unaligned");
        assert_eq!(game_step_at(Some(T), usize::MAX, true), None, "out of the address space");
    }

    /// The retail table's timer gives an address.
    #[test]
    fn the_retail_build_has_it() {
        let t = cmac_game::hooks::hooks(super::RETAIL_BUILD).and_then(|h| h.game_timer);
        assert!(game_step_at(t, 0x1_4000_0000, true).is_some());
    }

    /// Off (the tests' card is never Mud-Vision's): the tick reads nothing.
    #[test]
    fn not_wanted_while_off() {
        assert!(!super::mudvision_simstep::wanted());
        super::game_step_read();
    }
}

/// The two functions that bind a global block's shared table, as they
/// were; where the title's byte per block is and how many blocks there are;
/// first binds that took a block's write lock, and those of them that found
/// another rewrite running.
static GLOBAL_TABLE_BINDS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_TABLE_WRITTEN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_TABLE_COUNTS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// One reader/writer lock per global block (the title has 62), each on its
/// own cache line.
#[repr(align(64))]
struct BlockGate(std::sync::RwLock<()>);

/// A bind whose block's byte is set takes only its block's read lock, so
/// binds of different blocks on the recording threads never meet on one
/// lock. A rewrite holds the outer `writer` (one rewrite at a time, and the
/// only holder of the deferred lists' table locks, `cmac_hle::thin_drain`)
/// and its block's write lock: a bind of that block waits for the rewrite to
/// end instead of reading a half-written table. A nested bind (a setter
/// binding another block) takes that block's write lock without the writer.
pub(crate) struct GlobalTableGate {
    // A setter can bind other blocks and take several deferred-list table
    // locks in any order. Only one outer rewrite may do that at once.
    writer: std::sync::Mutex<()>,
    blocks: [BlockGate; 64],
}

static GLOBAL_TABLE_GATE: GlobalTableGate = GlobalTableGate::new();
thread_local! {
    /// The blocks this thread's binds hold for writing, its own and its
    /// setters' parents'.
    static GLOBAL_TABLE_INSIDE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The block [`global_table_sets`] watches here, and its writes so far.
    static GLOBAL_TABLE_SETS: std::cell::Cell<(usize, u32)> = const { std::cell::Cell::new((usize::MAX, 0)) };
}

/// Whether this thread is inside a global table rewrite ([`GLOBAL_TABLE_GATE`]: its writer and a
/// stripe held for writing). For `spinfix`'s frame heap wait (2026-12-26), whose log says a wait
/// there may hold up the thread that would set the heap up.
pub(crate) fn inside_global_table_gate() -> bool {
    GLOBAL_TABLE_INSIDE.get() != 0
}

impl GlobalTableGate {
    pub(crate) const fn new() -> Self {
        Self { writer: std::sync::Mutex::new(()), blocks: [const { BlockGate(std::sync::RwLock::new(())) }; 64] }
    }

    #[inline]
    pub(crate) fn bind<D, R>(
        &self,
        index: usize,
        written: impl Fn() -> bool,
        drain: impl FnOnce() -> D,
        bind: impl FnOnce() -> R,
    ) -> R {
        let stripe = index % self.blocks.len();
        let gate = &self.blocks[stripe].0;
        let bit = 1u64 << stripe;
        let inside = GLOBAL_TABLE_INSIDE.get();
        if inside & bit != 0 {
            return bind();
        }
        // A setter can set the byte before it returns; its write unlock
        // publishes the table to this read lock. Never keep a positive answer
        // across calls: the same byte is used again every frame. Once set it
        // stays set until the title drains recording, so the address-only
        // bind itself needs neither lock.
        let probe = gate.read().unwrap_or_else(|e| e.into_inner());
        let ready = written();
        drop(probe);
        if ready {
            return bind();
        }
        // Never wait for the writer while holding a block: the current setter
        // may need it. Check again under the writer before draining, and let
        // it go before a losing caller binds.
        let writer = (inside == 0).then(|| match self.writer.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                let waited = GLOBAL_TABLE_COUNTS[1].fetch_add(1, Ordering::Relaxed) + 1;
                if waited.is_power_of_two() {
                    tracing::debug!(
                        "global tables: a frame's first bind found another rewrite running {waited} times so far, of {} \
                         first binds",
                        GLOBAL_TABLE_COUNTS[0].load(Ordering::Relaxed) + 1
                    );
                }
                self.writer.lock().unwrap_or_else(|e| e.into_inner())
            }
        });
        if written() {
            drop(writer);
            return bind();
        }
        GLOBAL_TABLE_COUNTS[0].fetch_add(1, Ordering::Relaxed);
        let exclusive = gate.write().unwrap_or_else(|e| e.into_inner());
        let drained = writer.as_ref().map(|_| drain());
        let (watched, sets) = GLOBAL_TABLE_SETS.get();
        if watched == index {
            GLOBAL_TABLE_SETS.set((watched, sets + 1));
        }
        GLOBAL_TABLE_INSIDE.set(inside | bit);
        let result = bind();
        GLOBAL_TABLE_INSIDE.set(inside);
        drop(drained);
        drop(exclusive);
        drop(writer);
        result
    }
}

/// Runs `run` and counts how often this thread wrote global block `index`'s table in it
/// (with only one of the two bind functions hooked, every bind counts).
pub(crate) fn global_table_sets<R>(index: usize, run: impl FnOnce() -> R) -> (R, u32) {
    let outer = GLOBAL_TABLE_SETS.replace((index, 0));
    let result = run();
    (result, GLOBAL_TABLE_SETS.replace(outer).1)
}

/// Whether the title's byte for global block `index` says its table is
/// written this frame. False where the table's place is not known.
pub(crate) fn global_table_written(index: usize) -> bool {
    index < GLOBAL_TABLE_WRITTEN[1].load(Ordering::Acquire)
        // SAFETY: the title's array of a byte per block, in its image;
        // cleared by the title between frames, so read anew each time.
        && unsafe { ((GLOBAL_TABLE_WRITTEN[0].load(Ordering::Relaxed) + index) as *const u8).read_volatile() } & 1 != 0
}

/// In place of `desc_global_table_bind_gfx_q(context, block)` and
/// `desc_global_table_bind_compute_q(context, block)`: the function, with
/// the block's table rewritten by one thread at a time while its byte says
/// it is not written this frame ([`GlobalTableGate`]). The first thread
/// rewrites the table and sets the byte; the others find the byte set and
/// bind the address alone, so no thread rewrites a table that another
/// already records draws from (`cmac_game::hooks::GlobalTables`).
///
/// The title takes no lock here: two threads that find the byte clear both
/// rewrite the table, and a rewrite first writes the entry of the render
/// slot's state as the null view and then puts a view of a fresh copy
/// there. The console's card reads the entries when the lists run, after
/// every rewrite; the layer reads them as each draw is recorded
/// (`cmac_gpu` `table_lists`), where a draw on one thread met another
/// thread's rewrite and read that entry as null for one frame.
fn global_table_bound<const N: usize>(context: u64, block: u64) -> u64 {
    // SAFETY: the function as it was, two integer arguments.
    let original: extern "system" fn(u64, u64) -> u64 =
        unsafe { std::mem::transmute(GLOBAL_TABLE_BINDS[N].load(Ordering::Acquire)) };
    let index = block as u32 as usize;
    // 2026-12-22 (ours), unless `CMAC_LIGHT_BLOCK_ORDER` is `0` or `count`: a later part
    // of the split lighting phase that would be the first to set a block lets
    // the earlier parts set it, for a bounded time. Before the gate and never
    // from inside a setter, so this thread holds none of the gate's locks
    // while it waits and the earlier part is free to take them.
    if crate::subrender::light_block_order_waits() && GLOBAL_TABLE_INSIDE.get() == 0 && !global_table_written(index) {
        crate::subrender::light_block_in_order(index, || global_table_written(index));
    }
    GLOBAL_TABLE_GATE.bind(
        index,
        || global_table_written(index),
        cmac_hle::thin_drain,
        || {
            // Only a rewrite runs the block's setter. Which part of a split
            // lighting phase ran it is what `subrender::light_block_set`
            // counts (2026-12-22); a bind of the address alone is not one,
            // and is looked at for the parts' order alone.
            let sets = !global_table_written(index);
            let result = original(context, block);
            if sets {
                crate::subrender::light_block_set(index);
            } else {
                crate::subrender::light_block_bound(index);
            }
            result
        },
    )
}

#[cfg(test)]
mod global_table_tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn six_binders_publish_once_per_reset_even_when_the_byte_repeats() {
        let gate = GlobalTableGate::new();
        let barrier = Barrier::new(6);
        let written = AtomicBool::new(false);
        let payload = AtomicUsize::new(0);
        let drains = AtomicUsize::new(0);
        let failures = AtomicUsize::new(0);
        let run = |worker| {
            for frame in 1..=128 {
                barrier.wait();
                if worker == 0 {
                    written.store(false, Ordering::Relaxed);
                    payload.store(0, Ordering::Relaxed);
                }
                barrier.wait();
                let seen = gate.bind(
                    61,
                    || written.load(Ordering::Relaxed),
                    || drains.fetch_add(1, Ordering::Relaxed),
                    || {
                        if !written.load(Ordering::Relaxed) {
                            written.store(true, Ordering::Relaxed);
                            std::thread::yield_now();
                            payload.store(frame, Ordering::Relaxed);
                        }
                        payload.load(Ordering::Relaxed)
                    },
                );
                if seen != frame {
                    failures.fetch_add(1, Ordering::Relaxed);
                }
            }
        };
        std::thread::scope(|scope| {
            for worker in 0..6 {
                scope.spawn(move || run(worker));
            }
        });
        assert_eq!(failures.load(Ordering::Relaxed), 0);
        assert_eq!(drains.load(Ordering::Relaxed), 128);
    }

    #[test]
    fn nested_rewrite_covers_both_stripes_and_leaves_other_blocks_available() {
        let gate = GlobalTableGate::new();
        let never_drain = || panic!("unexpected second drain");
        gate.bind(1, || false, || (), || {
            gate.bind(2, || false, never_drain, || {
                assert!(gate.blocks[1].0.try_read().is_err());
                assert!(gate.blocks[2].0.try_read().is_err());
                gate.bind(1, || panic!("already held"), never_drain, || ());
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        gate.bind(3, || true, never_drain, || {
                            assert!(gate.writer.try_lock().is_err());
                            assert!(gate.blocks[3].0.try_write().is_ok());
                        })
                    });
                });
            });
        });
        assert_eq!(GLOBAL_TABLE_INSIDE.get(), 0);
        assert!(gate.writer.try_lock().is_ok());
    }

    #[test]
    fn losing_binder_rechecks_and_runs_address_only_bind_outside_writer() {
        let gate = GlobalTableGate::new();
        let probes = AtomicUsize::new(0);
        gate.bind(
            5,
            || probes.fetch_add(1, Ordering::Relaxed) != 0,
            || panic!("completed block drained twice"),
            || assert!(gate.writer.try_lock().is_ok()),
        );
        assert_eq!(probes.load(Ordering::Relaxed), 2);
    }
}

extern "system" fn global_table_bound_gfx(context: u64, block: u64) -> u64 {
    global_table_bound::<0>(context, block)
}

extern "system" fn global_table_bound_compute(context: u64, block: u64) -> u64 {
    global_table_bound::<1>(context, block)
}

/// Detours the two functions that bind a global block's shared table in
/// the image at `base`, if it is a build we have them for, so that one
/// thread rewrites a block's table in a frame and no other thread records
/// from it meanwhile. Call before the title runs.
pub fn global_tables(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "threads that record may rewrite a shared table of views while another reads it";
    let Some(tables) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.global_tables) else {
        tracing::warn!("hook: none for this build (global tables): {WITHOUT}");
        return;
    };
    GLOBAL_TABLE_WRITTEN[0].store(base + tables.written, Ordering::Relaxed);
    GLOBAL_TABLE_WRITTEN[1].store(tables.blocks, Ordering::Relaxed);
    let binds = [
        ("desc_global_table_bind_gfx_q", global_table_bound_gfx as *const () as usize),
        ("desc_global_table_bind_compute_q", global_table_bound_compute as *const () as usize),
    ];
    for (((name, hook), f), original) in binds.into_iter().zip(&tables.binds).zip(&GLOBAL_TABLE_BINDS) {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (global tables)", f.rva),
            Err(e) => tracing::warn!("hook: {name} at title+{:#x} not placed: {e}; {WITHOUT} (global tables)", f.rva),
        }
    }
}

/// The two fill functions as they were (graphics, async compute).
static TABLE_FILLS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// In place of a descriptor table fill `fn(binding block, layout, table)`:
/// the layer fills the table itself (`cmac_gpu::nativefill`), or the
/// function does and the layer is told the table and its layout, for the
/// bind that follows on this thread (`cmac_gpu::tablefill`).
fn table_filled<const N: usize>(block: u64, layout: u64, table: u64) -> u64 {
    if cmac_hle::nativefill::fill(N, block, layout, table) {
        return 0;
    }
    // SAFETY: the function as it was, three integer arguments; it returns
    // nothing, and `rax` is passed back as it comes.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(TABLE_FILLS[N].load(Ordering::Acquire)) };
    let result = original(block, layout, table);
    cmac_hle::nativefill::check(N, block, layout, table);
    cmac_hle::tablefill::filled(table, layout);
    result
}

extern "system" fn table_filled_gfx(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<0>(block, layout, table)
}

/// [`table_filled_gfx`], counted (`CMAC_NATIVE_COUNT`).
extern "system" fn table_filled_counted(block: u64, layout: u64, table: u64) -> u64 {
    crate::native_count::fill(|| table_filled::<0>(block, layout, table))
}

extern "system" fn table_filled_compute(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<1>(block, layout, table)
}

/// Detours the two functions that fill a transient descriptor table in the
/// image at `base`, and places the title's array of persistent tables, so
/// that the layer is told what each table a draw binds holds. Without them
/// (another build, or a detour not placed) no transient table is described
/// and every draw or dispatch that reads one is dropped: the layer has no
/// other way to a table's contents. Call before the title runs.
pub fn descriptor_tables(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "every draw or dispatch that reads a transient descriptor table is dropped";
    let Some(tables) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.descriptor_tables) else {
        tracing::error!("hook: none for this build (descriptor table fills): {WITHOUT}");
        return;
    };
    cmac_hle::tablefill::persistent_tables(
        base + tables.objects,
        tables.count,
        base + tables.made,
        tables.layout_at,
        tables.table_at,
    );
    // Where the title keeps its bindings, for the fills the layer does itself.
    cmac_hle::nativefill::place(
        tables.bound.map(|b| cmac_hle::nativefill::Bound {
            block: b.block,
            shader: b.shader,
            unordered: b.unordered,
            constant: b.constant,
            shader_loose: b.shader_loose,
            constant_loose: b.constant_loose,
            view_record: b.view_record,
            constant_record: b.constant_record,
            bring: b.bring.map(|at| base + at),
        }),
        tables.nulls.map(|at| base + at),
    );
    let gfx = if crate::native_count::wanted() { table_filled_counted } else { table_filled_gfx };
    let fills = [
        ("descriptor_table_fill", gfx as *const () as usize),
        ("cctx_descriptor_table_fill_impl", table_filled_compute as *const () as usize),
    ];
    for (((name, hook), f), original) in fills.into_iter().zip(&tables.fills).zip(&TABLE_FILLS) {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (descriptor tables)", f.rva),
            Err(e) => tracing::error!("hook: {name} at title+{:#x} not placed: {e}; {WITHOUT}", f.rva),
        }
    }
}

/// The title's functions as they were, for the write-combined heap's
/// detours below.
#[cfg(feature = "diagnostics")]
static RING_LOCK: AtomicUsize = AtomicUsize::new(0);
static TEX_UNLOCK: AtomicUsize = AtomicUsize::new(0);
static RELEASE_PARTS: AtomicUsize = AtomicUsize::new(0);
static RING_FILL: AtomicUsize = AtomicUsize::new(0);
static BUFFER_RELEASE: AtomicUsize = AtomicUsize::new(0);
/// The functions that make rings whose members are taken, as they were.
static TAKEN_RINGS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// The functions that make rings whose members are buffer objects, as they
/// were.
static OBJECT_RINGS: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
/// The open-lock diagnostic's rings: where their globals are, and their
/// offsets in the image (their names).
#[cfg(feature = "diagnostics")]
static WATCHED_RINGS: [(AtomicUsize, AtomicUsize); 2] = [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; 2];

/// A title buffer's fields the write-combined heap's events need, as
/// `cmac_game::hooks::WcHeapWrites` lays them out, and its bind flags
/// (+0xE, two bytes) for the diagnostics.
///
/// # Safety
/// `resource` is a resource object the title passed to one of its
/// functions, alive for the call.
pub(crate) unsafe fn resource_at(resource: *const u8) -> cmac_hle::wcheap::Resource {
    // SAFETY: by the contract, the object's header.
    unsafe {
        let count = resource.add(8).cast::<u32>().read_unaligned() as usize;
        let stride = (resource.add(0xC).cast::<u16>().read_unaligned() & 0xFFF) as usize;
        cmac_hle::wcheap::Resource {
            mem_flags: resource.add(0x10).cast::<u16>().read_unaligned(),
            bind: resource.add(0xE).cast::<u16>().read_unaligned(),
            memory: resource.add(0x18).cast::<u64>().read_unaligned() as usize,
            len: count * stride,
        }
    }
}

/// A title lock as it is now (`rage_tex_lock`).
///
/// # Safety
/// `lock` is a lock the title passed to one of its functions, alive for
/// the call; its resource, if not null, is alive too.
pub(crate) unsafe fn lock_at(lock: *const u8) -> cmac_hle::wcheap::Lock {
    // SAFETY: by the contract, the lock's 64 bytes and its resource.
    unsafe {
        let resource = lock.add(0x30).cast::<u64>().read_unaligned() as *const u8;
        cmac_hle::wcheap::Lock {
            ptr: lock.cast::<u64>().read_unaligned() as usize,
            size: lock.add(0x18).cast::<u32>().read_unaligned() as usize,
            mode: lock.add(0x3C).read(),
            resource: (!resource.is_null()).then(|| resource_at(resource)),
        }
    }
}

/// In place of `gbuf_ring_lock_write(ring, lock) -> bool` (diagnostics
/// builds): the function (which ends in `tex_lock`, told above), then a
/// lock of a watched ring is told to the open-lock diagnostic.
#[cfg(feature = "diagnostics")]
extern "system" fn ring_locked(ring: usize, lock: *mut u8) -> u64 {
    // SAFETY: as above, two arguments.
    let original: extern "system" fn(usize, *mut u8) -> u64 =
        unsafe { std::mem::transmute(RING_LOCK.load(Ordering::Acquire)) };
    let result = original(ring, lock);
    if result & 0xff != 0 {
        watched_ring_locked(ring, lock);
    }
    result
}

/// A ring lock that succeeded, if the ring is one the open-lock
/// diagnostic watches: its member locked, its members and its counter.
#[cfg(feature = "diagnostics")]
fn watched_ring_locked(ring: usize, lock: *const u8) {
    for (global, name) in &WATCHED_RINGS {
        let global = global.load(Ordering::Relaxed);
        // SAFETY: the title's global, eight bytes in its mapped image.
        if global == 0 || unsafe { (global as *const usize).read_volatile() } != ring {
            continue;
        }
        // SAFETY: the ring the title locked and the lock it passed, alive
        // for this call (`rage_gpu_buffer_ring`: members +0, flags +0x18,
        // counter +0x20; the lock's resource +0x30; a member's memory
        // +0x18).
        unsafe {
            let ring_at = ring as *const u8;
            let count: u8 = if ring_at.add(0x18).cast::<u32>().read_unaligned() & 2 != 0 { 3 } else { 2 };
            let resource = lock.add(0x30).cast::<usize>().read_unaligned();
            let mut members = [0usize; 3];
            let mut member = None;
            for i in 0..count as usize {
                let buffer = ring_at.add(8 * i).cast::<usize>().read_unaligned();
                if buffer != 0 {
                    members[i] = (buffer as *const u8).add(0x18).cast::<usize>().read_unaligned();
                }
                if buffer == resource {
                    member = Some(i as u8);
                }
            }
            let counter = ring_at.add(0x20).cast::<u64>().read_unaligned();
            cmac_hle::wcheap::watched_ring_locked(name.load(Ordering::Relaxed), ring, member, members, count, counter);
        }
        return;
    }
}

/// In place of `tex_unlock(lock)`: the end of the write window is told,
/// then the function runs with the lock's mode left for the Unmap it makes
/// (the texture events take it there: `tex_lock` never passes the mode to
/// the API), and the mode is taken back after it.
extern "system" fn tex_unlocking(lock: *mut u8) -> u64 {
    // SAFETY: as above, one argument; `rax` is passed back as it comes.
    let original: extern "system" fn(*mut u8) -> u64 =
        unsafe { std::mem::transmute(TEX_UNLOCK.load(Ordering::Acquire)) };
    // SAFETY: the lock the title passed, alive for this call.
    let l = unsafe { lock_at(lock) };
    cmac_hle::wcheap::unlocking(l);
    cmac_hle::texevents::unlocking(Some(l.mode));
    let result = original(lock);
    cmac_hle::texevents::unlocking(None);
    result
}

/// In place of `gbuf_release(buffer)`: a buffer on borrowed memory is told
/// released (one that owns its memory is told by `gbuf_release_parts`,
/// which this calls) and a buffer over streamed memory ended, its piece
/// with it (`cmac_gpu::pieces`: this is where the title ends a buffer
/// object's resource, from every class's destructor and for an object it
/// makes again); then the function runs.
extern "system" fn buffer_released(buffer: *const u8) -> u64 {
    // SAFETY: as above, one argument; `rax` passed back.
    let original: extern "system" fn(*const u8) -> u64 =
        unsafe { std::mem::transmute(BUFFER_RELEASE.load(Ordering::Acquire)) };
    // SAFETY: the buffer the title passed, alive for this call.
    let resource = unsafe { resource_at(buffer) };
    cmac_hle::pieces::ended(buffer as usize, resource.memory);
    cmac_hle::wcheap::buffer_releasing(resource);
    original(buffer)
}

/// In place of `gbuf_ring_fill(ring, flags, factory) -> bool`: the buffers
/// created while it runs on this thread are ring members.
extern "system" fn ring_filled(ring: *mut u8, flags: u32, factory: *const u8) -> u64 {
    // SAFETY: as above, three arguments; `rax` passed back.
    let original: extern "system" fn(*mut u8, u32, *const u8) -> u64 =
        unsafe { std::mem::transmute(RING_FILL.load(Ordering::Acquire)) };
    cmac_hle::wcheap::ring_filling(true);
    let result = original(ring, flags, factory);
    cmac_hle::wcheap::ring_filling(false);
    result
}

/// In place of function `N` of those that make rings whose members are
/// taken (at most three arguments; the four argument registers are passed
/// as found): the ring members made while it runs on this thread are the
/// GPU's.
extern "system" fn taken_rings_made<const N: usize>(a: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was; `rax` passed back.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(TAKEN_RINGS[N].load(Ordering::Acquire)) };
    cmac_hle::wcheap::taken_rings_making(true);
    let result = original(a, b, c, d);
    cmac_hle::wcheap::taken_rings_making(false);
    result
}

/// In place of function `N` of those that make rings whose members are
/// buffer objects despite their bind (at most three arguments; the four
/// argument registers are passed as found): the ring members made while it
/// runs on this thread are in the CPU-written class.
extern "system" fn object_rings_made<const N: usize>(a: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was; `rax` passed back.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(OBJECT_RINGS[N].load(Ordering::Acquire)) };
    cmac_hle::wcheap::object_rings_making(true);
    let result = original(a, b, c, d);
    cmac_hle::wcheap::object_rings_making(false);
    result
}

/// In place of `gbuf_release_parts(parts)`: the buffer's memory is told
/// released, then the function gives it back.
extern "system" fn buffer_parts_released(parts: *const u8) -> u64 {
    // SAFETY: as above, one argument; `rax` passed back.
    let original: extern "system" fn(*const u8) -> u64 =
        unsafe { std::mem::transmute(RELEASE_PARTS.load(Ordering::Acquire)) };
    // SAFETY: the parts record the title passed, alive for this call.
    let (memory, cpu_kind) =
        unsafe { (parts.add(0x18).cast::<u64>().read_unaligned() as usize, parts.add(0x10).read()) };
    cmac_hle::wcheap::released(memory, cpu_kind);
    original(parts)
}

/// Detours the write-combined heap's write windows (`gbuf_ring_lock_write`,
/// `tex_unlock`) and its buffers' release in the image at `base`, if it is
/// a build we have them for, and has the replacements of `tex_lock` and
/// `gbuf_create_resource` tell their events (`crate::pieces`): what they
/// say makes buffers there final for the host copies
/// (`cmac_gpu::wcheap`). Call before the title runs.
pub fn wcheap_final(blake3_hex: &str, base: usize) {
    let Some(writes) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.wcheap) else {
        tracing::warn!("hook: none for this build (write-combined heap): nothing in the write-combined heap is final");
        return;
    };
    // The ends first: the release (without it a range would stay final
    // over memory handed to another owner), the unlock, then the lock's
    // event and the ring fill, then the creation's event. A failure leaves
    // the rest unplaced, and what is placed makes nothing final without
    // what follows it. The ring fill goes before the creation's event:
    // without it a ring member could not be told apart from a buffer the GPU
    // is given, and no creation is seen.
    let detours = [
        ("gbuf_release_parts", &writes.release, buffer_parts_released as *const () as usize, &RELEASE_PARTS),
        ("tex_unlock", &writes.unlock, tex_unlocking as *const () as usize, &TEX_UNLOCK),
        ("gbuf_ring_fill", &writes.ring_fill, ring_filled as *const () as usize, &RING_FILL),
    ];
    for (i, (name, f, hook, original)) in detours.into_iter().enumerate() {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (write-combined heap)", f.rva),
            Err(e) => {
                tracing::warn!(
                    "hook: {name} at title+{:#x} not placed: {e}; the hooks after it are not placed \
                     (write-combined heap)",
                    f.rva
                );
                if i == 2 {
                    crate::pieces::wcheap_hooked(false);
                }
                return;
            }
        }
    }
    crate::pieces::wcheap_hooked(true);
    // The rings whose members are taken: without a hook its rings'
    // members are mirrored ring members, as every other ring's.
    let hooks = [
        taken_rings_made::<0> as *const () as usize,
        taken_rings_made::<1> as *const () as usize,
        taken_rings_made::<2> as *const () as usize,
        taken_rings_made::<3> as *const () as usize,
    ];
    for ((f, hook), original) in writes.taken_rings.iter().zip(hooks).zip(&TAKEN_RINGS) {
        // SAFETY: as above.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: a creation of taken rings at title+{:#x} (write-combined heap)", f.rva),
            Err(e) => tracing::warn!(
                "hook: a creation of taken rings at title+{:#x} not placed: {e}; its rings' members are \
                 mirrored (write-combined heap)",
                f.rva
            ),
        }
    }
    // The rings whose members are buffer objects: without a hook its rings'
    // members are mirrored ring members, as every other ring's with a
    // copy-destination bind.
    let hooks = [object_rings_made::<0> as *const () as usize];
    for ((f, hook), original) in writes.object_rings.iter().zip(hooks).zip(&OBJECT_RINGS) {
        // SAFETY: as above.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: a creation of object rings at title+{:#x} (write-combined heap)", f.rva),
            Err(e) => tracing::warn!(
                "hook: a creation of object rings at title+{:#x} not placed: {e}; its rings' members are \
                 mirrored (write-combined heap)",
                f.rva
            ),
        }
    }
    // The open-lock diagnostic's rings and its detour of the ring lock.
    #[cfg(feature = "diagnostics")]
    {
        let watched = &writes.watched_rings;
        for ((global, name), &rva) in WATCHED_RINGS.iter().zip(watched.rings) {
            global.store(base + rva, Ordering::Relaxed);
            name.store(rva, Ordering::Relaxed);
        }
        cmac_hle::wcheap::watch_rings(cmac_hle::wcheap::RingWatch {
            tls_index: cmac_loader::title_tls_index(),
            flags_at: watched.thread_flags,
            flags_mask: watched.thread_mask,
            live_counter: base + watched.live_counter,
            snapshot_counter: base + watched.snapshot_counter,
        });
        let f = &writes.ring_lock;
        let hook = ring_locked as *const () as usize;
        // SAFETY: as above.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &RING_LOCK) } {
            Ok(()) => tracing::debug!("hook: gbuf_ring_lock_write at title+{:#x} (write-combined heap, diagnostics)", f.rva),
            Err(e) => tracing::debug!(
                "hook: gbuf_ring_lock_write at title+{:#x} not placed: {e}; the watched rings' line is empty \
                 (write-combined heap, diagnostics)",
                f.rva
            ),
        }
    }
    // The release of a buffer on borrowed memory: without it no such
    // buffer is registered (`cmac_gpu::wcheap::created_borrowed`), and
    // a piece ends only when its object is made again or the allocator
    // takes its memory back (so too where a failure above left this
    // unplaced).
    let f = &writes.buffer_release;
    let hook = buffer_released as *const () as usize;
    // SAFETY: as above.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &BUFFER_RELEASE) } {
        Ok(()) => {
            cmac_hle::wcheap::borrowed_releases_seen();
            tracing::debug!("hook: gbuf_release at title+{:#x} (write-combined heap; a piece's end)", f.rva);
        }
        Err(e) => tracing::warn!(
            "hook: gbuf_release at title+{:#x} not placed: {e}; no buffer on borrowed memory is registered \
             (write-combined heap), and no piece ends with its buffer object",
            f.rva
        ),
    }
}

/// The title's upscaler pick as it was, and where its caps are.
static PICK_MODE: AtomicUsize = AtomicUsize::new(0);
static UPSCALER_CAPS: AtomicUsize = AtomicUsize::new(0);

/// Maps the title's native upscaler mode pick using its capability byte and whether
/// a PC upscaler (DLSS/FSR) is answering in this run.
fn map_upscaler_mode(picked: u32, caps: u8, pc_upscaler_answers: bool) -> u32 {
    if pc_upscaler_answers {
        if picked == 6 && caps & 0x40 != 0 { 7 } else { picked }
    } else if picked == 7 {
        6
    } else {
        picked
    }
}

/// In place of `frame_upscaler_pick_mode() -> u32`: the function itself,
/// then where it picked the title's own upscaler (6) on a device that is
/// not a Series S, FidelityFX (7) under the same condition on the caps as
/// its Series S branch (0x40), read after the call (it fills them on first
/// use), while the settings have DLSS or FSR as the title last took them
/// (`cmac_gpu::dlss` `answers`). FidelityFX is then answered by that.
/// When no PC upscaler answers (or the settings chose the title's own),
/// a native Series S FidelityFX pick (7) falls back to the title's own
/// TAA2 (6) so the console's un-translatable FSR4 shaders are not invoked.
extern "system" fn upscaler_mode_picked() -> u32 {
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was, which takes nothing and returns the mode in eax.
    let original: extern "system" fn() -> u32 = unsafe { std::mem::transmute(PICK_MODE.load(Ordering::Acquire)) };
    let picked = original();
    // SAFETY: the title's global, a byte in its mapped image.
    let caps = unsafe { (UPSCALER_CAPS.load(Ordering::Relaxed) as *const u8).read_volatile() };
    let answered = map_upscaler_mode(picked, caps, cmac_hle::dlss::answers());
    cmac_hle::dlss::mode_picked(picked, answered);
    // Without the FidelityFX path nothing would clean the raw reflections Beer RR's patches make:
    // the title gets its own back, and the log says so. True at once in every other run.
    if !cmac_hle::rrtitle::route_picked(answered) {
        cmac_hle::rrtitle::stand_down("the upscaler is not answered by this layer");
    }
    answered
}

/// Puts Beer RR's changes in the title's code (`cmac_hle::rrtitle`), where `CMAC_RR_RAW` (set by its row) asks for
/// them; on another build of the title it says so and leaves the title alone. `reset_hooked`: whether the ray
/// tracing guards hold the reflections' reset, which the forms `hooks` and `full` need. An error: a change could
/// not be taken back, and the title must not be started.
pub fn raw_reflections(blake3_hex: &str, base: usize, reset_hooked: bool) -> Result<(), String> {
    if !blake3_hex.eq_ignore_ascii_case(cmac_game::KNOWN_BUILDS[0].blake3) {
        cmac_hle::rrtitle::refuse_at_boot("not_retail_build");
        return Ok(());
    }
    cmac_hle::rrtitle::arm_at_boot(base, reset_hooked)?;
    if !cmac_hle::settings::live() {
        cmac_hle::rrtitle::probe_unavailable("no_frame_hook");
    }
    Ok(())
}

/// The title's viewport records, as addresses ([`camera_source`]).
static VIEWPORTS: std::sync::OnceLock<(cmac_game::hooks::Viewports, usize, u32)> = std::sync::OnceLock::new();

/// The calling thread's block of the title's static thread-local data.
/// The title's code reads it as slot 0 of the thread's TLS array (it was
/// built as the process's executable); the loader maps the title as a
/// library with a TLS index of its own and redirects those loads
/// (`cmac_loader::title_tls_index`), so code of ours that does what a
/// title function does takes the block from that index. Slot 0 is another
/// module's block: a write at a title offset there lands past its end, in
/// whatever the heap put behind it.
pub(crate) fn title_tls_block() -> usize {
    let array: usize;
    // SAFETY: reads the TEB's pointer to the calling thread's TLS array.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
    let index = cmac_loader::title_tls_index().unwrap_or(0) as usize;
    // SAFETY: the array has a slot for every TLS index of the process.
    unsafe { ((array + index * 8) as *const usize).read() }
}

/// The camera of the frame the calling thread draws, from the title's
/// viewport record: the one `pass_postfx_chain_q` takes its upscaler's
/// planes and field of view from, picked as it picks it (by the thread's
/// flags). For frame generation (`cmac_gpu::dlssfg`), which checks it
/// against the dispatch.
fn camera() -> Option<cmac_hle::dlssfg::Camera> {
    let (v, base, tls_index) = VIEWPORTS.get()?;
    let array: usize;
    // SAFETY: reads the TEB's pointer to the calling thread's TLS array.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
    if array == 0 {
        return None;
    }
    // SAFETY: the thread's TLS array and, if the thread has one, the
    // title's static block in it (the dispatch is recorded by a thread of
    // the title's); the title's globals in its mapped image, the index
    // bounded so that the record read is inside it.
    unsafe {
        let block = ((array + 8 * *tls_index as usize) as *const usize).read();
        if block == 0 {
            return None;
        }
        let flags = ((block + v.thread_flags) as *const u32).read_unaligned();
        let index = ((base + v.index[usize::from(flags & v.thread_mask != 0)]) as *const i32).read_volatile();
        if !(0..16).contains(&index) {
            return None;
        }
        let record = base + v.table + index as usize * v.record;
        let matrix = ((record + v.camera) as *const [[f32; 4]; 4]).read_volatile();
        let [near, far, fov_degrees, aspect] = ((record + v.perspective) as *const [f32; 4]).read_volatile();
        Some(cmac_hle::dlssfg::Camera { matrix, near, far, fov_degrees, aspect })
    }
}

/// Gives frame generation the title's camera, if this build's viewport
/// records are known; false if not. Call before the title runs.
pub fn camera_source(blake3_hex: &str, base: usize) -> bool {
    if !viewports(blake3_hex, base) {
        return false;
    }
    cmac_hle::dlssfg::set_camera_source(camera);
    true
}

/// Notes this build's viewport records ([`VIEWPORTS`], which [`camera`] reads); false if they
/// are not known. For frame generation ([`camera_source`]) and the learning library's area map
/// (2026-12-23). Call before the title runs.
pub fn viewports(blake3_hex: &str, base: usize) -> bool {
    let Some(viewports) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.viewports) else {
        return false;
    };
    let Some(tls_index) = cmac_loader::title_tls_index() else {
        return false;
    };
    let _ = VIEWPORTS.set((viewports, base, tls_index));
    true
}

/// The FidelityFX object's render size as it was.
static FSR_RENDER_SIZE: AtomicUsize = AtomicUsize::new(0);

/// The frame reset's callback that sets the sizes, as it was.
static RESET_SIZES: AtomicUsize = AtomicUsize::new(0);

/// The virtual HUD needs the frame boundary even when no external upscaler
/// is available. Reuse an upscaler-installed hook if one already exists.
pub fn frame_reset_for_hud(base: usize, mode: &cmac_game::hooks::UpscalerMode) -> bool {
    if POST_FRAME_TOKEN.load(Ordering::Acquire) == 0 {
        tracing::warn!("HUD frame reset unavailable: render frame hook was not installed");
        return false;
    }
    if RESET_SIZES.load(Ordering::Acquire) != 0 {
        return true;
    }
    let f = &mode.reset_sizes;
    // SAFETY: this verified build's function is patched before title threads start.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, reset_sizes as *const () as usize, &RESET_SIZES) } {
        Ok(()) => {
            cmac_hle::dlss::reset_hooked(base + mode.reset_request);
            true
        }
        Err(e) => {
            tracing::warn!("HUD frame reset hook at title+{:#x} not placed: {e}", f.rva);
            false
        }
    }
}

/// In place of `frame_reset_cb_output_render_size()`: what the settings ask
/// of the upscaler is taken (`cmac_gpu::dlss` `resetting`), then the function
/// itself, which asks the upscaler's pick and render size, as does every
/// callback of the reset after it.
extern "system" fn reset_sizes() {
    cmac_hle::dlss::resetting();
    crate::hud_virtual::resetting();
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was, which takes nothing and returns nothing.
    let original: extern "system" fn() = unsafe { std::mem::transmute(RESET_SIZES.load(Ordering::Acquire)) };
    original()
}

/// In place of `frame_upscaler_fsr_render_size`: the function itself, then
/// a render size of ours over its results. On a device that is not a
/// Series S the function gives the output size, which no state of the
/// title renders at (its own upscaler renders at 0.6667 of the output on
/// both consoles, its Series S branch here too) and whose render targets
/// the title's write-combined heap has no room for.
/// The render size on the path DLSS or FSR answers is the part of the output size
/// the settings ask for, on the title's grid (`cmac_gpu::dlss`
/// `render_size`); the title's own on its consoles is 0.6667, DLSS Quality.
extern "system" fn fsr_render_size(fsr: usize, width: *mut i32, height: *mut i32, out_width: i32, out_height: i32) -> i32 {
    type Original = extern "system" fn(usize, *mut i32, *mut i32, i32, i32) -> i32;
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was.
    let original: Original = unsafe { std::mem::transmute(FSR_RENDER_SIZE.load(Ordering::Acquire)) };
    original(fsr, width, height, out_width, out_height);
    let (w, h) = cmac_hle::dlss::render_size(out_width, out_height);
    // SAFETY: the two results the title's function has just written.
    unsafe {
        width.write(w);
        height.write(h);
    }
    h
}

/// Detours only `frame_upscaler_pick_mode` in the image at `base` so that
/// Series S falls back from FidelityFX (7) to the title's own TAA2 (6)
/// when no PC upscaler is active (`CMAC_UPSCALER=off` or none ready).
pub fn upscaler_mode_pick_only(base: usize, mode: &cmac_game::hooks::UpscalerMode) -> bool {
    if PICK_MODE.load(Ordering::Acquire) != 0 {
        return true;
    }
    UPSCALER_CAPS.store(base + mode.caps, Ordering::Relaxed);
    let f = &mode.pick;
    let entry = upscaler_mode_picked as *const () as usize;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, entry, &PICK_MODE) } {
        Ok(()) => {
            tracing::debug!(
                "hook: frame_upscaler_pick_mode at title+{:#x}: fallback to the title's own upscaler when PC upscalers are off",
                f.rva
            );
            true
        }
        Err(e) => {
            tracing::warn!("upscaler: frame_upscaler_pick_mode at title+{:#x} not placed: {e}", f.rva);
            false
        }
    }
}

/// Detours the title's upscaler pick in the image at `base` so that the
/// FidelityFX path is taken (`CMAC_UPSCALER`), and that path's render size;
/// false if not placed, which leaves the pick as it was. Call before the
/// title runs.
pub fn upscaler_mode(base: usize, mode: &cmac_game::hooks::UpscalerMode) -> bool {
    UPSCALER_CAPS.store(base + mode.caps, Ordering::Relaxed);
    // The render size first: the path is not taken without it.
    let f = &mode.render_size;
    let entry = fsr_render_size as *const () as usize;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, entry, &FSR_RENDER_SIZE) } {
        Ok(()) => tracing::debug!(
            "hook: frame_upscaler_fsr_render_size at title+{:#x} (CMAC_UPSCALER): the settings' part of the output size",
            f.rva
        ),
        Err(e) => {
            println!("dlss           not used: frame_upscaler_fsr_render_size at title+{:#x} not placed: {e}", f.rva);
            cmac_hle::dlss::not_used("a hook of the title's upscaler was not placed");
            return false;
        }
    }
    let f = &mode.pick;
    let entry = upscaler_mode_picked as *const () as usize;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, entry, &PICK_MODE) } {
        Ok(()) => {
            tracing::debug!(
                "hook: frame_upscaler_pick_mode at title+{:#x} (CMAC_UPSCALER): the FidelityFX path, answered by DLSS or FSR",
                f.rva
            );
            // The frame reset last: a change of the settings while the
            // title runs needs it, the start does not.
            let f = &mode.reset_sizes;
            let entry = reset_sizes as *const () as usize;
            // SAFETY: as above.
            match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, entry, &RESET_SIZES) } {
                Ok(()) => {
                    cmac_hle::dlss::reset_hooked(base + mode.reset_request);
                    tracing::debug!(
                        "hook: frame_reset_cb_output_render_size at title+{:#x} (CMAC_UPSCALER): the settings' \
                         upscaler and render size taken at the title's frame reset",
                        f.rva
                    );
                }
                Err(e) => tracing::warn!(
                    "upscaler: frame_reset_cb_output_render_size at title+{:#x} not placed: {e}; a change of upscaler \
                     or its render size waits for the next start",
                    f.rva
                ),
            }
            true
        }
        Err(e) => {
            println!("dlss           not used: frame_upscaler_pick_mode at title+{:#x} not placed: {e}", f.rva);
            cmac_hle::dlss::not_used("a hook of the title's upscaler was not placed");
            false
        }
    }
}

/// `xmem_alloc_wc_256_or_break` and `xmem_free_bvh` as they were.
static BVH_ALLOC: AtomicUsize = AtomicUsize::new(0);
static BVH_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `xmem_alloc_wc_256_or_break(size)`: a host buffer's card address
/// (`cmac_gpu::bvh::structure_block`), or what the function as it was makes, a block of the
/// write-combined heap.
extern "system" fn bvh_alloc(size: u64) -> u64 {
    cmac_hle::bvh::structure_block(size, |size| {
        // SAFETY: the function as it was, which takes the size and returns the address.
        let original: extern "system" fn(u64) -> u64 =
            unsafe { std::mem::transmute(BVH_ALLOC.load(Ordering::Acquire)) };
        original(size)
    })
}

/// In place of `xmem_free_bvh(memory)`: the layer ends what it holds at the address
/// (`cmac_gpu::bvh::structure_freed`), then the function as it was gives the memory back
/// unless it was a buffer of the layer's. The function returns nothing (it ends in jumps to
/// the two frees, or returns what a test left in `rax`; the callers read in the database call
/// it for nothing back), so 0 stands for it when it does not run.
extern "system" fn bvh_freed(memory: u64) -> u64 {
    if !cmac_hle::bvh::structure_freed(memory) {
        return 0;
    }
    // SAFETY: the function as it was, which takes the address; its `rax` is passed back.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(BVH_FREE.load(Ordering::Acquire)) };
    original(memory)
}

/// Detours `xmem_alloc_wc_256_or_break` and `xmem_free_bvh` in the image at `base`, both or
/// neither (both entries compared first), and gives `cmac_gpu::bvh` the structure arena's
/// global and the allocation-failure counts. True when both are in place: only then may the
/// builder's imports be hooked (`run.rs` `bvh_builder`), so that the title's structure memory
/// is the layer's buffers exactly when the layer builds the title's structures. Until the
/// imports are hooked the detours run the functions as they were. Call before the title runs.
pub fn bvh_memory(blake3_hex: &str, base: usize) -> bool {
    let hooks = cmac_game::hooks::hooks(blake3_hex);
    let (Some(alloc), Some(free), Some(arena)) =
        (hooks.and_then(|h| h.bvh_alloc), hooks.and_then(|h| h.bvh_free), hooks.and_then(|h| h.bvh_arena))
    else {
        tracing::warn!("hook: none for this build (xmem_alloc_wc_256_or_break, xmem_free_bvh, g_mem_bvh_arena_q)");
        return false;
    };
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs = [("xmem_alloc_wc_256_or_break", alloc), ("xmem_free_bvh", free)]
        .into_iter()
        .find(|(_, f)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    if let Some((name, f)) = differs {
        tracing::warn!("hook: {name} at title+{:#x} is not the code the table names", f.rva);
        return false;
    }
    cmac_hle::bvh::arena_at(base + arena, hooks.and_then(|h| h.bvh_alloc_fail).map(|rva| base + rva));
    let placed = [
        ("xmem_alloc_wc_256_or_break", alloc, bvh_alloc as *const () as usize, &BVH_ALLOC),
        ("xmem_free_bvh", free, bvh_freed as *const () as usize, &BVH_FREE),
    ];
    for (name, f, hook, original) in placed {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, its entry
        // compared above, and no title code runs yet. A detour placed before the other fails
        // runs the function as it was until the imports are hooked, which they then are not.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (host ray tracing)", f.rva),
            Err(e) => {
                tracing::warn!("hook: {name} at title+{:#x} not placed: {e}", f.rva);
                return false;
            }
        }
    }
    true
}

/// `desc_view_pool_free` as it was.
static VIEW_POOL_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `desc_view_pool_free(slot)`: the layer is told that the
/// slot is no texture's any more; the slot's record is made to read as no
/// view and the slot is held back from the title's pool until no list in
/// flight can name it, when the function as it was pushes it
/// (`cmac_gpu::slotfree`); then the layer is told that the slot holds no
/// view (`cmac_gpu::descriptor`). The function's `rax` was its
/// compare-and-exchange's leftover, which no caller reads:
/// `desc_view_free_slot` and `gbuf_release_parts` return nothing, and
/// `desc_view_free_slot_nocheck` leaves `rax` as it came when the view has
/// no slot.
extern "system" fn view_pool_freed(slot: u64) -> u64 {
    cmac_hle::view_slot_freeing(slot);
    cmac_hle::slotfree::defer(slot);
    cmac_hle::view_slot_freed(slot);
    0
}

/// Detours `desc_view_pool_free` in the image at `base`, if it is a build
/// we have it for: a view slot the title frees is told to the layer, which
/// no device call does. Call before the title runs.
pub fn view_pool_free(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "a freed view slot is found by the sweep of the buffer views picked by index";
    let Some(f) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.view_pool_free) else {
        tracing::warn!("hook: none for this build (desc_view_pool_free): {WITHOUT}");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, view_pool_freed as *const () as usize, &VIEW_POOL_FREE) } {
        Ok(()) => {
            cmac_hle::slotfree::placed(VIEW_POOL_FREE.load(Ordering::Acquire));
            tracing::debug!("hook: desc_view_pool_free at title+{:#x} (freed view slots, held back from the pool)", f.rva);
        }
        Err(e) => tracing::warn!("hook: desc_view_pool_free at title+{:#x} not placed: {e}; {WITHOUT}", f.rva),
    }
}

/// In place of `tex_stream_band_from_thresholds(d2, thresholds, n, scale)`:
/// the title's band (`cmac_game::hooks` `Hooks::stream_band` has its
/// rule), less the levels the texture detail or the streaming pressure asks
/// for (`cmac_hle::cardmem::band_drop`), at least 0.
///
/// The title asks for a texture's levels by band, one mip level a band, 3
/// the finest, from its distance against thresholds four times apart (two
/// times in distance). So every band less k is every streamed texture asked
/// for k levels coarser at every distance: the finest k levels of those
/// near the camera, and as far out as their bands reach. Scaling the
/// thresholds instead (the title's free-memory scale, the view's scale
/// terms) moves the bands outward but leaves the nearest textures whole, and
/// misses paths that build thresholds without that term or shrinks the
/// range of entities streamed at all. The title drops the
/// levels through its own jobs and sets its own views; a texture whose
/// class has fewer levels is capped by the title after this, as before.
extern "system" fn stream_band(d2: f32, thresholds: *const f32, n: u32, scale: f32) -> u32 {
    let x = d2 * scale;
    // With none the title reads nothing (the pointer need not be one).
    let i = if n == 0 {
        0
    } else {
        // SAFETY: the title's `n` thresholds, as the function it replaces
        // reads them.
        let thresholds = unsafe { std::slice::from_raw_parts(thresholds, n as usize) };
        thresholds.iter().position(|&t| t > x).unwrap_or(n as usize)
    };
    let band = 3u32.saturating_sub(i as u32);
    // The player's texture detail, or the streaming pressure's thinning by
    // distance where that asks for more (`cmac_hle::cardmem::band_drop`).
    band.saturating_sub(cmac_hle::cardmem::band_drop(band))
}

/// Replaces the title's band choice of streamed textures in the image at
/// `base` ([`stream_band`]), if it is a build we have it for: the texture
/// detail of the menu then takes effect. Call before the title runs.
pub fn stream_band_choice(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "the texture detail option does nothing";
    let Some(f) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.stream_band) else {
        tracing::warn!("hook: none for this build (tex_stream_band_from_thresholds): {WITHOUT}");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, its entry compared by
    // the call; the replacement has the function's signature and no title code runs yet.
    match unsafe { cmac_loader::replace(base + f.rva, f.entry, stream_band as *const () as usize) } {
        Ok(()) => {
            cmac_hle::cardmem::texture_drop_placed();
            tracing::debug!("hook: tex_stream_band_from_thresholds at title+{:#x} replaced (texture detail)", f.rva);
        }
        Err(e) => tracing::warn!("hook: tex_stream_band_from_thresholds at title+{:#x} not replaced: {e}; {WITHOUT}", f.rva),
    }
}

/// The title's rule for fast driving, its offsets taken to addresses.
static SPEED_RULE: std::sync::OnceLock<cmac_game::hooks::SpeedRule> = std::sync::OnceLock::new();

/// In place of `tex_stream_band_motion_demote_q(new, old, entity)`: the band a streamed
/// texture is asked for, given the one its distance chose and the one it has
/// (`cmac_game::hooks::SpeedRule` has the title's rule; `cmac_hle::finer` what is asked
/// for instead).
extern "system" fn band_at_speed(new: u8, old: u8, entity: *const u8) -> u32 {
    if new <= old {
        return u32::from(new);
    }
    let Some(rule) = SPEED_RULE.get() else { return u32::from(new) };
    // SAFETY: the title's globals, which it writes on its update thread and
    // reads here without a lock itself.
    let (driving, speed, least) =
        unsafe { ((rule.driving as *const u8).read_volatile(), (rule.speed as *const f32).read_volatile(), (rule.least as *const f32).read_volatile()) };
    // (A speed that is no number is under it, as in the title.)
    if driving != 1 || speed.is_nan() || least.is_nan() || speed < least {
        return u32::from(new);
    }
    // SAFETY: the title's entity, alive through its call, of which its own
    // function reads the same field; and its global.
    let title = unsafe {
        if entity.is_null() || entity.add(rule.radius_at).cast::<f32>().read_unaligned() < 7.0 {
            0
        } else if (rule.aside as *const u8).read_volatile() != 0 {
            1
        } else {
            new.min(2)
        }
    };
    u32::from(cmac_hle::finer::band_at_speed(new, speed, least, title))
}

/// Replaces the title's rule for streamed textures at speed in the image at
/// `base` ([`band_at_speed`]), if it is a build we have it for and
/// `CMAC_TEXTURES_AT_SPEED` is not `0`. Call before the title runs.
pub fn textures_at_speed(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "textures stay coarse while the player drives fast, as in the title";
    if !cmac_hle::finer::at_speed_wanted() {
        tracing::info!("hook: tex_stream_band_motion_demote_q left alone (CMAC_TEXTURES_AT_SPEED=0): {WITHOUT}");
        return;
    }
    let Some(rule) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.speed_rule) else {
        tracing::warn!("hook: none for this build (tex_stream_band_motion_demote_q): {WITHOUT}");
        return;
    };
    let f = rule.band;
    let _ = SPEED_RULE.set(cmac_game::hooks::SpeedRule {
        speed: base + rule.speed,
        least: base + rule.least,
        driving: base + rule.driving,
        aside: base + rule.aside,
        ..rule
    });
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, its entry compared by
    // the call; the replacement has the function's signature and no title code runs yet.
    match unsafe { cmac_loader::replace(base + f.rva, f.entry, band_at_speed as *const () as usize) } {
        Ok(()) => tracing::info!("hook: tex_stream_band_motion_demote_q at title+{:#x} replaced (textures at speed)", f.rva),
        Err(e) => tracing::warn!("hook: tex_stream_band_motion_demote_q at title+{:#x} not replaced: {e}; {WITHOUT}", f.rva),
    }
}

/// Has the title choose its streamed textures' levels for the screen's size and not the
/// drawn one's (`CMAC_TEXTURES_FOR_SCREEN=1`, `cmac_hle::finer`): its instruction reads a
/// number of ours in the place of its 1. Call before the title runs.
pub fn textures_for_screen(blake3_hex: &str, base: usize) {
    if !cmac_hle::finer::for_screen_wanted() {
        return;
    }
    let found = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.screen_scale.zip(h.mip_counts));
    let Some(((rva, code), mips)) = found else {
        tracing::warn!("hook: none for this build (the streaming's scale): CMAC_TEXTURES_FOR_SCREEN does nothing");
        return;
    };
    let at = base + rva;
    let done = cmac_loader::near_data(at, 4).and_then(|number| {
        // SAFETY: four bytes of ours, which nobody else has yet.
        unsafe { (number as *mut f32).write(1.0) };
        let mut new = code;
        new[4..].copy_from_slice(&(number.wrapping_sub(at + code.len()) as i32).to_le_bytes());
        // SAFETY: this exact image, its bytes compared by the call; the instruction reads four bytes
        // as before, near enough for it, and no title code runs yet.
        unsafe { cmac_loader::patch(at, &code, &new) }?;
        Ok(number)
    });
    match done {
        Ok(number) => {
            // (The width is the third number of the streaming's viewport.)
            cmac_hle::finer::screen_placed(number, base + mips.view + 8);
            tracing::info!("hook: the streaming's scale at title+{rva:#x} reads ours (textures for the screen's size)");
        }
        Err(e) => tracing::warn!("hook: the streaming's scale at title+{rva:#x} not placed: {e}; CMAC_TEXTURES_FOR_SCREEN does nothing"),
    }
}

/// `frame_settings_mgr_apply` and `frame_settings_mgr_update` as they were.
static SETTINGS_APPLY: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "diagnostics")]
static SETTINGS_UPDATE: AtomicUsize = AtomicUsize::new(0);
/// `frame_settings_mgr_needs_update` as it was.
static SETTINGS_ASK: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_settings_mgr_apply(manager, settings, flag)`: the
/// layer's settings go into the block (`cmac_hle::settings`), then the
/// function applies it. Every reader of the settings reads them from the
/// block this makes current.
extern "system" fn settings_applied(manager: usize, settings: usize, flag: u32) -> u64 {
    // SAFETY: the title's settings block, 0x6F8 bytes, which it is about to
    // read whole on this thread.
    unsafe { cmac_hle::settings::applying(settings as *mut u8) };
    // SAFETY: the function as it was, with its own arguments.
    let original: extern "system" fn(usize, usize, u32) -> u64 =
        unsafe { std::mem::transmute(SETTINGS_APPLY.load(Ordering::Acquire)) };
    original(manager, settings, flag)
}

/// In place of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted (`cmac_hle::settings`). The function takes its one
/// argument in rcx and returns in al.
#[cfg(feature = "diagnostics")]
extern "system" fn settings_updated(manager: usize) -> u64 {
    // SAFETY: the title's settings manager.
    unsafe { cmac_hle::settings::updating(manager) };
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(SETTINGS_UPDATE.load(Ordering::Acquire)) };
    original(manager)
}

/// In place of `frame_settings_mgr_needs_update(manager)`, the condition
/// of the update's node: a change of the layer's settings that takes
/// effect in this run goes to the manager's set first
/// (`cmac_hle::settings::asking`), then the condition answers with what
/// the set left pending. One argument in rcx; `al` returned.
extern "system" fn settings_asked(manager: usize) -> u64 {
    // SAFETY: the title's settings manager, at the entry of its update's
    // condition.
    unsafe { cmac_hle::settings::asking(manager) };
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(SETTINGS_ASK.load(Ordering::Acquire)) };
    original(manager)
}

/// `pass_rain_collision_render_prepare_q` as it was.
static RAIN_PREPARE: AtomicUsize = AtomicUsize::new(0);

/// In place of `pass_rain_collision_render_prepare_q(phase)`: the function
/// copies the phase's view for its depth draws, then the layer copies the
/// height range that goes with that view (`cmac_hle::rainrange`).
extern "system" fn rain_collision_prepared(phase: usize) -> u64 {
    // SAFETY: the function as it was, with its own argument.
    let original: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(RAIN_PREPARE.load(Ordering::Acquire)) };
    let result = original(phase);
    // SAFETY: the rain collision phase object, whose prepare this is.
    unsafe { cmac_hle::rainrange::prepared(phase) };
    result
}

/// In place of `pass_rain_collision_phase_get()` at the height map build's
/// two calls: the load after each reads the copy's top or bottom.
extern "system" fn rain_height_range_read() -> usize {
    cmac_hle::rainrange::read()
}

/// Detours the rain collision phase's prepare and retargets the height
/// map build's two reads of the phase's height range in the image at
/// `base`, if it is a build we have them for: the build then turns a
/// frame's depth into heights with the range that depth was drawn with,
/// not with what the next tick has made of it (`cmac_hle::rainrange`).
/// Call before the title runs.
pub fn rain_height_range(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "the height map's build reads the range as the tick leaves it (heights off for a frame when it changes)";
    let Some(r) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.rain_height_range.as_ref()) else {
        tracing::warn!("hook: none for this build (rain height range): {WITHOUT}");
        return;
    };
    for site in &r.reads {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`.
        if unsafe { std::slice::from_raw_parts((base + site.rva) as *const u8, 5) } != site.bytes {
            tracing::warn!("hook: the height map build's call at title+{:#x} is not the code the table names: {WITHOUT}", site.rva);
            return;
        }
    }
    cmac_hle::rainrange::hooked(r);
    let f = &r.prepare;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    match unsafe {
        cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, rain_collision_prepared as *const () as usize, &RAIN_PREPARE)
    } {
        Ok(()) => tracing::debug!("hook: pass_rain_collision_render_prepare_q at title+{:#x} (the height range copied with the view)", f.rva),
        Err(e) => {
            tracing::warn!("hook: pass_rain_collision_render_prepare_q at title+{:#x} not placed: {e}; {WITHOUT}", f.rva);
            return;
        }
    }
    for site in &r.reads {
        // SAFETY: a direct call of this exact image, compared above; the hook has the called
        // function's signature; no title code runs yet.
        match unsafe { cmac_loader::call_site(base + site.rva, &site.bytes, rain_height_range_read as *const () as usize) } {
            Ok(()) => tracing::debug!("hook: the height map build's call at title+{:#x} reads the copied height range", site.rva),
            Err(e) => panic!(
                "the height map build's call at title+{:#x} not changed after it was compared: {e}; its two reads would \
                 be of different ranges",
                site.rva
            ),
        }
    }
}

/// Detours the title's settings apply and its settings manager's update
/// in the image at `base`, if it is a build we have them for: the layer's
/// settings (the settings file and the menu, `cmac_hle::settings`,
/// among them the frame-rate cap of `CMAC_FRAME_RATE`) reach the title
/// at its own points. Call before the title runs, after the settings are
/// loaded.
pub fn settings(blake3_hex: &str, base: usize) {
    let Some(m) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.settings.as_ref()) else {
        tracing::warn!("hook: none for this build (frame_settings_mgr_apply): the title's settings are not changed");
        return;
    };
    let f = &m.apply;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    match unsafe {
        cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, settings_applied as *const () as usize, &SETTINGS_APPLY)
    } {
        Ok(()) => tracing::debug!("hook: frame_settings_mgr_apply at title+{:#x} (settings)", f.rva),
        Err(e) => {
            tracing::warn!("settings: frame_settings_mgr_apply at title+{:#x} not placed: {e}; the title's settings are not changed", f.rva);
            return;
        }
    }
    let f = &m.needs_update;
    // SAFETY: as above.
    let live = match unsafe {
        cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, settings_asked as *const () as usize, &SETTINGS_ASK)
    } {
        Ok(()) => {
            tracing::debug!("hook: frame_settings_mgr_needs_update at title+{:#x} (settings changed while the title runs)", f.rva);
            true
        }
        Err(e) => {
            tracing::warn!("settings: frame_settings_mgr_needs_update at title+{:#x} not placed: {e}; every change waits for the next start", f.rva);
            false
        }
    };
    #[cfg(feature = "diagnostics")]
    {
        let f = &m.update;
        // SAFETY: as above.
        match unsafe {
            cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, settings_updated as *const () as usize, &SETTINGS_UPDATE)
        } {
            Ok(()) => tracing::debug!("hook: frame_settings_mgr_update at title+{:#x} (counted)", f.rva),
            Err(e) => tracing::debug!("settings: frame_settings_mgr_update at title+{:#x} not placed: {e}; its calls are not counted", f.rva),
        }
    }
    cmac_hle::settings::hooked(m, live);
}

/// Holds the title's world LOD scale at the value the layer's `lod_scale`
/// option asked for, in the image at `base`, if it is a build we have them
/// for (`cmac_game::hooks::LodScale`). The title's LOD start-up stores 1.0
/// into it (+0x1df504d) and a subsystem init stores 0.0 (+0x5c7c855), and
/// its per-frame consumer divides by it, so either would leave the setting
/// ignored (or the distances infinite) for the rest of the session. The
/// check runs inside the settings manager update's condition, which the
/// title asks every frame in the world; when that is not hooked, a thread
/// every half second instead. The metres global beside it (+0x6b520b0) is
/// only written by the title's own settings apply and never clobbered, so
/// the hold never writes it. Call before the title runs, after
/// `settings`.
pub fn lod_scale(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "the title's LOD start-up wins after it runs";
    let Some(r) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.lod_scale.as_ref()) else {
        tracing::warn!("hook: none for this build (lod scale hold): {WITHOUT}");
        return;
    };
    cmac_hle::settings::lod_scale_at(base + r.scale);
    if cmac_hle::settings::live() {
        return;
    }
    tracing::info!(
        "settings: the update's condition is not watched: object detail distance held by a thread"
    );
    let started = std::thread::Builder::new().name("cmac-lod".to_owned()).spawn(|| loop {
        cmac_hle::settings::lod_scale_once();
        std::thread::sleep(std::time::Duration::from_millis(500));
    });
    if let Err(error) = started {
        tracing::warn!(
            "settings: object detail distance is not held, its thread did not start: {error}"
        );
    }
}

#[cfg(test)]
mod lod_scale_tests {
    use super::RETAIL_BUILD;

    /// The two globals are where T0's sweep found every write and read of
    /// them: the scale the LOD start-up resets and the metres the apply
    /// makes of it.
    #[test]
    fn the_globals_are_where_the_title_keeps_them() {
        let r = cmac_game::hooks::hooks(RETAIL_BUILD)
            .and_then(|h| h.lod_scale)
            .expect("the build's entry");
        assert_eq!(r.scale, 0x0a15_e200);
        assert_eq!(r.metres, 0x06b5_20b0);
    }
}

/// The title's camera selector as it was, the accessor of the object that
/// holds the view mode, and the mode's offset in it
/// (`cmac_game::hooks::FirstPerson`).
static FIRST_PERSON_SELECT: AtomicUsize = AtomicUsize::new(0);
static FIRST_PERSON_STATE: AtomicUsize = AtomicUsize::new(0);
static FIRST_PERSON_MODE_AT: AtomicUsize = AtomicUsize::new(0);

/// At the entry of the title's camera selector, on its camera thread: the
/// view mode is held at first person or given back
/// (`cmac_hle::firstperson`).
extern "C" fn first_person_selecting() {
    // SAFETY: the title's own accessor, which takes no arguments, called on the camera thread
    // as the title calls it.
    let state = unsafe { std::mem::transmute::<usize, extern "C" fn() -> usize>(FIRST_PERSON_STATE.load(Ordering::Acquire)) }();
    if state != 0 {
        // SAFETY: the live object whose view mode the title's own test reads.
        unsafe { cmac_hle::firstperson::selecting((state + FIRST_PERSON_MODE_AT.load(Ordering::Acquire)) as *mut u32) };
    }
}

/// In place of the camera selector, whose arguments are not known: the
/// flags and every register a caller may pass something in are kept over
/// [`first_person_selecting`] (called with its shadow space, the stack on
/// 16 bytes), then the selector as it was runs with them.
#[unsafe(naked)]
extern "C" fn first_person_select() {
    core::arch::naked_asm!(
        "pushfq",
        "push rax",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "sub rsp, 0x88",
        "movups [rsp + 0x20], xmm0",
        "movups [rsp + 0x30], xmm1",
        "movups [rsp + 0x40], xmm2",
        "movups [rsp + 0x50], xmm3",
        "movups [rsp + 0x60], xmm4",
        "movups [rsp + 0x70], xmm5",
        "call {selecting}",
        "movups xmm0, [rsp + 0x20]",
        "movups xmm1, [rsp + 0x30]",
        "movups xmm2, [rsp + 0x40]",
        "movups xmm3, [rsp + 0x50]",
        "movups xmm4, [rsp + 0x60]",
        "movups xmm5, [rsp + 0x70]",
        "add rsp, 0x88",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "popfq",
        "jmp qword ptr [rip + {original}]",
        selecting = sym first_person_selecting,
        original = sym FIRST_PERSON_SELECT,
    )
}

/// Detours the title's camera selector in the image at `base`, if it is a
/// build we have it for: the `first_person` option (the settings file, the
/// menu's row, F7) then switches the title's first-person view. Call
/// before the title runs.
pub fn first_person(blake3_hex: &str, base: usize) {
    let Some(p) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.first_person.as_ref()) else {
        tracing::warn!("hook: none for this build (camera selector): the first-person option does nothing");
        return;
    };
    FIRST_PERSON_STATE.store(base + p.view_state, Ordering::Release);
    FIRST_PERSON_MODE_AT.store(p.view_mode_at, Ordering::Release);
    let f = &p.select;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet; the hook keeps the selector's registers and stack.
    match unsafe {
        cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, first_person_select as *const () as usize, &FIRST_PERSON_SELECT)
    } {
        Ok(()) => tracing::debug!("hook: the camera selector at title+{:#x} (first-person view, F7 or the menu)", f.rva),
        Err(e) => tracing::warn!("hook: the camera selector at title+{:#x} not placed: {e}; the first-person option does nothing", f.rva),
    }
}

/// Removes the title's limit on the camera's turn between two frames (`cmac_game::hooks::Hooks::turn_limit`),
/// which made the motion vectors of fast turns far too short, so the upscaler and frame generation ghosted and
/// broke the character up in quick flicks. Call before the title runs.
pub fn turn_limit(blake3_hex: &str, base: usize) {
    let Some(l) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.turn_limit) else {
        tracing::warn!("hook: none for this build (turn limit): the motion vectors of fast turns stay short");
        return;
    };
    let asked = std::env::var("CMAC_TURN_LIMIT").ok().filter(|v| !v.trim().is_empty());
    let keep = match asked {
        Some(_) => cmac_core::switch::on("CMAC_TURN_LIMIT"),
        None => cmac_gpu::hwinfo::amd_card(),
    };
    if keep {
        tracing::info!("hook: the title's limit on the camera's turn between frames is left (CMAC_TURN_LIMIT, or an AMD card)");
        return;
    }
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title code runs yet; the
    // bytes are checked before they are changed.
    match unsafe { cmac_loader::patch(base + l.rva, l.old, l.new) } {
        Ok(()) => tracing::info!("hook: motion vectors follow the camera through fast turns (title+{:#x}; CMAC_TURN_LIMIT=1 keeps the limit)", l.rva),
        Err(e) => tracing::warn!("hook: the turn limit at title+{:#x} not patched: {e}; the motion vectors of fast turns stay short", l.rva),
    }
}

/// Leaves out the darker vignette when aiming or moving fast in the image at `base` when the
/// `aim_vignette` option asks (`cmac_game::hooks::AimVignette`, `CMAC_AIM_VIGNETTE=0`), if it
/// is a build we have it for: the `jne rel8` ahead of each of the exposure spot meter's two
/// blocks becomes a `jmp rel8`. Both guards are compared before either is written. Call
/// before the title runs.
///
/// Nothing is patched with the option at its default (on).
pub fn aim_vignette(blake3_hex: &str, base: usize) {
    use cmac_game::settings::ScreenEffect;
    if cmac_hle::settings::screen_effect_kept(ScreenEffect::AimVignette) {
        return;
    }
    let Some(p) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.aim_vignette.as_ref()) else {
        tracing::warn!("hook: none for this build (aim and speed vignette): the aim_vignette option does nothing");
        return;
    };
    for (rva, bytes) in p.guards {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`; a read of
        // its code.
        let found = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) };
        if found != bytes {
            tracing::warn!(
                "hook: aim and speed vignette not left out: title+{rva:#x} is {found:02x?}, expected {bytes:02x?}"
            );
            return;
        }
    }
    let [aim, fast] = p.jumps();
    let [(_, a), (_, f)] = p.guards;
    let jne = |g: &[u8]| [g[g.len() - 2], g[g.len() - 1]];
    let jmp = |g: &[u8]| [0xEB, g[g.len() - 1]];
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, both guards
    // compared above, and no title code runs yet; each write is a whole `jne rel8` made a
    // `jmp rel8` with the same displacement, and the second's failure puts the first back.
    let done = unsafe {
        cmac_loader::patch(base + aim, &jne(a), &jmp(a)).and_then(|()| {
            cmac_loader::patch(base + fast, &jne(f), &jmp(f)).inspect_err(|_| {
                let _ = cmac_loader::patch(base + aim, &jmp(a), &jne(a));
            })
        })
    };
    match done {
        Ok(()) => tracing::info!(
            "hook: aim and speed vignette left out (aim_vignette): jne -> jmp at title+{aim:#x} and title+{fast:#x}"
        ),
        Err(e) => tracing::warn!("hook: aim and speed vignette not left out: {e}"),
    }
}

// Unset, nothing here reads or writes the title: the picture is as it was.
const LETTERBOX_SITE: usize = 0x191_4942;
/// The bytes before, at and after the letterbox height instruction on game build 1.0.2.1.
const LETTERBOX_GUARDS: [(usize, &[u8]); 3] = [
    (0x191_4932, &[0xC5, 0xFB, 0x10, 0x15, 0x92, 0xCD, 0xFA, 0x07]),
    (LETTERBOX_SITE, &[0xC5, 0xE8, 0x59, 0xC0]),
    (0x191_4946, &[0xC5, 0xF8, 0x13, 0x05, 0x8A, 0xCD, 0xFA, 0x07]),
];

/// The first guard whose bytes differ: its rva, the bytes found and the bytes expected.
fn letterbox_mismatch<'a>(read: impl Fn(usize, usize) -> &'a [u8]) -> Option<(usize, &'a [u8], &'static [u8])> {
    LETTERBOX_GUARDS.iter().find_map(|&(rva, bytes)| {
        let found = read(rva, bytes.len());
        (found != bytes).then_some((rva, found, bytes))
    })
}

fn letterbox_supported(hash: &str, image_size: usize) -> bool {
    cmac_game::identify(hash).is_some()
        && LETTERBOX_GUARDS.iter().all(|(rva, bytes)| rva + bytes.len() <= image_size)
}

/// Whether a `CMAC_NO_LETTERBOX` value asks for the bars to go: `1`, and the words the F1
/// menu's row shows as on where the variable fixes it (`cmac-hle` `settings/extra.rs`
/// `match_first_value`: `on`, `true`, `yes`), so the row never says on while the bars stay.
fn letterbox_asked_off(value: Option<&str>) -> bool {
    value.is_some_and(|v| ["1", "on", "true", "yes"].iter().any(|word| v.trim().eq_ignore_ascii_case(word)))
}

/// Removes cinematic bars at startup only. The instruction that makes the letterbox height,
/// `vmulps xmm0, xmm2, xmm0` (`c5 e8 59 c0`) at title+0x1914942, becomes
/// `vxorps xmm0, xmm2, xmm2` (`c5 e8 57 c2`), so the height is 0. The bytes before and after it
/// are compared first, so another build (or another mod's patch there) is left alone. Call before
/// the title runs.
///
/// Found by DriveLab (codefloe.com/eswrg1243124srg/DriveLab, MIT,
/// `src/helpers/test_letterbox_code.py`), for game build 1.0.2.1.
pub fn letterbox(hash: &str, base: usize, image_size: usize) {
    if !letterbox_asked_off(std::env::var("CMAC_NO_LETTERBOX").ok().as_deref()) {
        return;
    }
    if !letterbox_supported(hash, image_size) {
        tracing::warn!("hook: letterbox height left unchanged for an unrecognized or truncated image");
        return;
    }
    // SAFETY: reads of the image's code, mapped at `base`, before the title runs.
    let read = |rva: usize, len: usize| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, len) };
    if let Some((rva, found, bytes)) = letterbox_mismatch(read) {
        tracing::warn!("hook: letterbox height not patched: title+{rva:#x} is {found:02x?}, expected {bytes:02x?} (another build?)");
        return;
    }
    // SAFETY: the bytes around and at the site compared above, no title code runs yet; the
    // write keeps the instruction's length (4 bytes, the last two changed).
    match unsafe { cmac_loader::patch(base + LETTERBOX_SITE + 2, &[0x59, 0xC0], &[0x57, 0xC2]) } {
        Ok(()) => tracing::info!("hook: letterbox height made 0 at title+{LETTERBOX_SITE:#x} (vmulps -> vxorps; found by DriveLab; CMAC_NO_LETTERBOX)"),
        Err(e) => tracing::warn!("hook: letterbox height not patched: {e}"),
    }
}

// Each getter returns its multiplier in `xmm0`; its detour calls it as it was and
// multiplies that by the row's scale. The scales start at 1.0 (the title's own) and are
// set by `cmac_hle::population`.
static ORIG_PED_DESIRED_SCALE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PED_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_PED_SCENARIO_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_VEHICLE_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_VEHICLE_PARKED_DENSITY: AtomicUsize = AtomicUsize::new(0);

static HOOK_CROWD_CAP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1.0_f32.to_bits());
static HOOK_CROWD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1.0_f32.to_bits());
static HOOK_TRAFFIC: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1.0_f32.to_bits());

/// A density getter's detour: the flags kept, the getter as it was called with the caller's
/// registers and its shadow space (the stack on 16 bytes), its `xmm0` multiplied by the scale.
macro_rules! pop_density_hook {
    ($name:ident, $orig:ident, $scale:ident) => {
        #[unsafe(naked)]
        extern "C" fn $name() {
            core::arch::naked_asm!(
                "pushfq",
                "sub rsp, 0x20",
                "call qword ptr [rip + {orig}]",
                "vmulss xmm0, xmm0, dword ptr [rip + {scale}]",
                "add rsp, 0x20",
                "popfq",
                "ret",
                orig = sym $orig,
                scale = sym $scale,
            )
        }
    };
}

pop_density_hook!(ped_desired_scale_hook, ORIG_PED_DESIRED_SCALE, HOOK_CROWD_CAP);
pop_density_hook!(ped_density_hook, ORIG_PED_DENSITY, HOOK_CROWD);
pop_density_hook!(ped_scenario_density_hook, ORIG_PED_SCENARIO_DENSITY, HOOK_CROWD);
pop_density_hook!(vehicle_density_hook, ORIG_VEHICLE_DENSITY, HOOK_TRAFFIC);
pop_density_hook!(vehicle_parked_density_hook, ORIG_VEHICLE_PARKED_DENSITY, HOOK_TRAFFIC);

/// Places a group's detours in order and stops at the first that is not placed: how many were.
fn install_population_group(
    specs: &[(&str, &cmac_game::hooks::Function, usize, &AtomicUsize)],
    mut place: impl FnMut(&str, &cmac_game::hooks::Function, usize, &AtomicUsize) -> bool,
) -> usize {
    specs.iter().take_while(|&&(name, f, hook, slot)| place(name, f, hook, slot)).count()
}

/// Detours the title's population density getters in the image at `base` so the
/// `crowd_density` and `traffic_density` rows scale ambient spawns live. A group not
/// placed whole stays at the title's own (1.0). Call before the title runs.
pub fn population(blake3_hex: &str, base: usize) {
    let Some(p) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.population.as_ref()) else {
        tracing::warn!("hook: none for this build (population): the crowd and traffic density options do nothing");
        cmac_hle::population::mark_hooked(false, false);
        return;
    };
    let mut place = |name: &str, f: &cmac_game::hooks::Function, hook: usize, slot: &AtomicUsize| -> bool {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, its prologue
        // compared by the detour before it writes, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, slot) } {
            Ok(()) => {
                tracing::debug!("hook: {name} at title+{:#x}", f.rva);
                true
            }
            Err(e) => {
                tracing::warn!("hook: {name} at title+{:#x} not placed: {e}", f.rva);
                false
            }
        }
    };
    let crowd_specs = [
        ("pedestrian desired scale", &p.ped_desired_scale, ped_desired_scale_hook as *const () as usize, &ORIG_PED_DESIRED_SCALE),
        ("pedestrian density", &p.ped_density, ped_density_hook as *const () as usize, &ORIG_PED_DENSITY),
        ("pedestrian scenario density", &p.ped_scenario_density, ped_scenario_density_hook as *const () as usize, &ORIG_PED_SCENARIO_DENSITY),
    ];
    let traffic_specs = [
        ("vehicle density", &p.vehicle_density, vehicle_density_hook as *const () as usize, &ORIG_VEHICLE_DENSITY),
        ("parked vehicle density", &p.vehicle_parked_density, vehicle_parked_density_hook as *const () as usize, &ORIG_VEHICLE_PARKED_DENSITY),
    ];
    let crowd_placed = install_population_group(&crowd_specs, &mut place);
    let traffic_placed = install_population_group(&traffic_specs, &mut place);
    let (crowd_ok, traffic_ok) = (crowd_placed == crowd_specs.len(), traffic_placed == traffic_specs.len());
    if !crowd_ok {
        tracing::warn!(
            "hook: crowd population hooks incomplete ({crowd_placed} of {} placed); crowd_density stays at 100%",
            crowd_specs.len()
        );
    }
    if !traffic_ok {
        tracing::warn!(
            "hook: traffic population hooks incomplete ({traffic_placed} of {} placed); traffic_density stays at 100%",
            traffic_specs.len()
        );
    }
    cmac_hle::population::mark_hooked(crowd_ok, traffic_ok);
    cmac_hle::population::set_hook_targets(&HOOK_CROWD_CAP, &HOOK_CROWD, &HOOK_TRAFFIC);
}

/// Mip streaming's decisions as they were, for the diagnostics counts
/// (`cmac_gpu::texevents::mips`): add entry, eligible, lower caps,
/// records' expiry, handle release, record init, owner band (the swap-in's
/// count is taken by its replacement, `crate::mips`).
#[cfg(feature = "diagnostics")]
static MIP_COUNTS: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];

/// # Safety
/// Slot `i` of [`MIP_COUNTS`] holds the function as it was, of type `F`.
#[cfg(feature = "diagnostics")]
unsafe fn mip_original<F: Copy>(i: usize) -> F {
    let at = MIP_COUNTS[i].load(Ordering::Acquire);
    // SAFETY: by the contract, a function pointer of type `F`.
    unsafe { std::mem::transmute_copy(&at) }
}

/// In place of `tex_mip_job_add_entry_q(job, texinfo, target, prio)`:
/// four register arguments, nothing read above its return address; `rax`
/// (0 added, 1 the job's pages, 2 its ring) passed back.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_add_entry(job: u64, texinfo: u64, target: u64, prio: u64) -> u64 {
    use cmac_hle::texevents::mips;
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { mip_original(0) };
    let queued = mips::queued(texinfo as usize);
    let outcome = original(job, texinfo, target, prio);
    mips::asked(texinfo as usize, target as u8, queued, outcome as u32);
    outcome
}

/// In place of `tex_mip_request_eligible_q(class, slot, job, target,
/// force)`: the fifth argument is on the stack and is passed on there;
/// the result is al.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_eligible(class: u64, slot: u64, job: u64, target: u64, force: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64, u64) -> u64 = unsafe { mip_original(1) };
    let result = original(class, slot, job, target, force);
    cmac_hle::texevents::mips::eligible(
        class as u32,
        slot as u16,
        job as usize,
        target as u8,
        force as u8 != 0,
        result as u8 != 0,
    );
    result
}

/// In place of `tex_stream_budget_lower_caps(&saved, shortfall, lo, hi)`.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_lower_caps(saved: u64, shortfall: u64, lo: u64, hi: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { mip_original(2) };
    let read = || {
        if saved == 0 {
            return 0;
        }
        // SAFETY: the title's i64 the function adds to, alive through its call.
        unsafe { (saved as *const i64).read_unaligned() }
    };
    let before = read();
    let result = original(saved, shortfall, lo, hi);
    cmac_hle::texevents::mips::lowered(shortfall as i64, read().wrapping_sub(before));
    result
}

/// In place of `tex_stream_records_expire_q(map)`: the thread marked while
/// it runs.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_expire(map: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64) -> u64 = unsafe { mip_original(3) };
    cmac_hle::texevents::mips::expiring(true);
    let result = original(map);
    cmac_hle::texevents::mips::expiring(false);
    result
}

/// In place of `tex_stream_handle_release(&handle)`: a live handle counted
/// before the call (which clears it).
#[cfg(feature = "diagnostics")]
extern "system" fn mip_release(handle: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64) -> u64 = unsafe { mip_original(4) };
    // SAFETY: the title's handle dword, alive through its own call.
    if handle != 0 && unsafe { (handle as *const u32).read_unaligned() } & 0x1FFF_FFFF != 0 {
        cmac_hle::texevents::mips::released();
    }
    original(handle)
}

/// In place of `tex_stream_record_init_q`: seven arguments, the last three
/// on the stack (the sixth a float, passed on by its bits).
#[cfg(feature = "diagnostics")]
extern "system" fn mip_record_init(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64, u64, u64, u64) -> u64 = unsafe { mip_original(5) };
    cmac_hle::texevents::mips::record_made();
    original(a, b, c, d, e, f, g)
}

/// In place of `tex_stream_owner_set_band(owner, band)`: the owner's band
/// (+13 bits 4-6) read before the call.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_set_band(owner: u64, band: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64) -> u64 = unsafe { mip_original(6) };
    // SAFETY: the title's owner, alive through its own call.
    let old = if owner != 0 { (unsafe { (owner as *const u8).add(13).read() } >> 4) & 7 } else { 4 };
    cmac_hle::texevents::mips::band_set(old, band as u8);
    original(owner, band)
}

/// Diagnostics builds: detours mip streaming's decisions and the stream
/// records' life in the image at `base`, if it is a build we have them
/// for, for the counts that follow each mip slot and the stream memory's
/// state (`cmac_gpu::texevents::mips`). Call before the title runs.
#[cfg(feature = "diagnostics")]
pub fn mip_counts(blake3_hex: &str, base: usize) {
    let Some(m) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.mip_counts) else {
        tracing::debug!("hook: none for this build (mip counts): mip slots are not followed");
        return;
    };
    cmac_hle::texevents::mips::hooked(cmac_hle::texevents::mips::Globals {
        slots: base + m.slots,
        classes: base + m.classes,
        limits: base + m.limits,
        starved: base + m.starved,
        pressure: base + m.pressure,
        reserve: base + m.reserve,
        used: base + m.used,
        budget: base + m.budget,
        step: base + m.step,
        view: base + m.view,
        scales: base + m.scales,
        mip_bias: base + m.mip_bias,
        motion: base + m.motion,
    });
    let detours: [(&str, &cmac_game::hooks::Function, usize); 7] = [
        ("tex_mip_job_add_entry_q", &m.add_entry, mip_add_entry as *const () as usize),
        ("tex_mip_request_eligible_q", &m.eligible, mip_eligible as *const () as usize),
        ("tex_stream_budget_lower_caps", &m.lower_caps, mip_lower_caps as *const () as usize),
        ("tex_stream_records_expire_q", &m.expire, mip_expire as *const () as usize),
        ("tex_stream_handle_release", &m.release, mip_release as *const () as usize),
        ("tex_stream_record_init_q", &m.record_init, mip_record_init as *const () as usize),
        ("tex_stream_owner_set_band", &m.set_band, mip_set_band as *const () as usize),
    ];
    for (i, (name, f, hook)) in detours.into_iter().enumerate() {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &MIP_COUNTS[i]) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (mip counts)", f.rva),
            Err(e) => tracing::debug!("hook: {name} at title+{:#x} not placed: {e} (mip counts)", f.rva),
        }
    }
}

/// `tex_bink_writeback_frame_planes` as it was, and where its player's
/// fields are (`cmac_game::hooks::VideoPlanes`).
static WRITEBACK: AtomicUsize = AtomicUsize::new(0);
static VIDEO_FIELDS: [AtomicUsize; 9] = [const { AtomicUsize::new(0) }; 9];

/// In place of `tex_bink_writeback_frame_planes(player)`: the function
/// itself (it only writes cache lines back), then, as it decides, the
/// present planes of the set just decoded are told to the texture events
/// (`cmac_gpu::texevents::video_written`) with their window-A pointers,
/// or why it did nothing. Wrapped: one argument in rcx, nothing read above
/// its return address; the other argument registers are passed on as they
/// come and `rax` is passed back.
extern "system" fn planes_written_back(player: u64, b: u64, c: u64, d: u64) -> u64 {
    use cmac_hle::texevents::VideoSkip;
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(WRITEBACK.load(Ordering::Acquire)) };
    let result = original(player, b, c, d);
    let field = |i: usize| VIDEO_FIELDS[i].load(Ordering::Relaxed);
    let [no_textures_at, state_at, playing, set_at, sets_at, set_stride, plane_stride, sets, planes] =
        std::array::from_fn(field);
    let p = player as *const u8;
    if p.is_null() {
        return result;
    }
    // SAFETY: the player the title passed, alive through its own call; the
    // offsets are the build's (`VideoPlanes`).
    let (no_textures, state) = unsafe { (p.add(no_textures_at).read(), p.add(state_at).read()) };
    if no_textures != 0 {
        cmac_hle::texevents::video_skipped(VideoSkip::NoTextures);
        return result;
    }
    if usize::from(state) != playing {
        cmac_hle::texevents::video_skipped(VideoSkip::NotPlaying);
        return result;
    }
    // SAFETY: as above.
    let set = unsafe { p.add(set_at).cast::<u32>().read_unaligned() };
    if set as usize >= sets {
        cmac_hle::texevents::video_skipped(VideoSkip::SetIndex);
        return result;
    }
    let mut present = Vec::with_capacity(planes);
    for plane in 0..planes {
        // SAFETY: as above: the set's planes, 16 bytes each.
        let (buffer, allocate) = unsafe {
            let at = p.add(sets_at + set_stride * set as usize + plane_stride * plane);
            (at.cast::<u64>().read_unaligned(), at.add(8).cast::<u32>().read_unaligned())
        };
        if allocate != 0 && buffer != 0 {
            present.push((plane as u32, buffer as usize));
        }
    }
    cmac_hle::texevents::video_written(pager_windows(), player as usize, set, &present);
    result
}

/// Detours the video player's write-back of a decoded frame's planes in
/// the image at `base`, if it is a build we have it for and the pager's
/// windows are known (`streamed_final` placed its detours: the plane
/// pointers are window-A addresses): each plane of the set just decoded
/// goes up whole into the host textures at its window-B address
/// (`cmac_gpu::texevents`). Call after `streamed_final`, before the
/// title runs.
pub fn video_planes(blake3_hex: &str, base: usize) {
    let Some(v) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.video_planes) else {
        tracing::warn!("hook: none for this build (video planes): video planes get no statement of their write-back (texture events)");
        return;
    };
    if WINDOW_GLOBALS[0].load(Ordering::Relaxed) == 0 {
        tracing::warn!(
            "hook: tex_bink_writeback_frame_planes not placed: the pager's windows are not known; video \
             planes get no statement of their write-back (texture events)"
        );
        return;
    }
    let fields = [
        v.no_textures_at,
        v.state_at,
        usize::from(v.playing),
        v.set_at,
        v.sets_at,
        v.set_stride,
        v.plane_stride,
        v.sets as usize,
        v.planes as usize,
    ];
    for (slot, value) in VIDEO_FIELDS.iter().zip(fields) {
        slot.store(value, Ordering::Relaxed);
    }
    let f = &v.writeback;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe {
        cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, planes_written_back as *const () as usize, &WRITEBACK)
    } {
        Ok(()) => tracing::debug!("hook: tex_bink_writeback_frame_planes at title+{:#x} (texture events)", f.rva),
        Err(e) => tracing::warn!(
            "hook: tex_bink_writeback_frame_planes at title+{:#x} not placed: {e}; video planes get no \
             statement of their write-back (texture events)",
            f.rva
        ),
    }
}

/// TEMPORARY (phone audio): `aud_speech_line_play_q` and the two speech
/// prepares as they were.
#[cfg(feature = "diagnostics")]
static LINE_PLAY: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "diagnostics")]
static PREPARE_SOUND: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "diagnostics")]
static PREPARE_WITH_DSP: AtomicUsize = AtomicUsize::new(0);

/// A title string of at most 96 bytes, or `-` for a null pointer.
#[cfg(feature = "diagnostics")]
fn title_str(at: usize) -> String {
    if at == 0 {
        return "-".into();
    }
    // SAFETY: a string the title reads in the same function.
    let bytes = (0..96).map(|i| unsafe { ((at + i) as *const u8).read() }).take_while(|&b| b != 0);
    String::from_utf8_lossy(&bytes.collect::<Vec<_>>()).into_owned()
}

/// In place of `aud_speech_line_play_q(line, params)`: the function, and a
/// line naming the line, its volume type and route, the player index the
/// route set, the result and the speech sound and owner it made, which the
/// prepare lines name.
#[cfg(feature = "diagnostics")]
extern "system" fn speech_line_play(line: usize, params: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(LINE_PLAY.load(Ordering::Acquire)) };
    // SAFETY: the title's line and its sound parameters, which the function reads.
    let ((context, other, kind), route, player) = unsafe {
        let desc = ((line + 48) as *const usize).read();
        let names = if desc == 0 {
            ("-".to_string(), "-".to_string(), u32::MAX)
        } else {
            (
                title_str((desc as *const usize).read()),
                title_str(((desc + 8) as *const usize).read()),
                ((desc + 16) as *const u32).read(),
            )
        };
        (names, ((params + 96) as *const u32).read(), ((params + 404) as *const u8).read())
    };
    let result = original(line, params);
    // SAFETY: as above; the sound the function stored, live unless its state is 6.
    let (sound, owner) = unsafe {
        let sound = ((line + 24) as *const usize).read();
        let live = sound != 0 && ((sound + 532) as *const u32).read() != 6;
        (sound, if live { ((sound + 456) as *const usize).read() } else { 0 })
    };
    tracing::debug!(
        %context,
        %other,
        volume_type = kind,
        route = format_args!("{route:#010x}"),
        player,
        played = result as u8,
        sound = format_args!("{sound:#x}"),
        owner = format_args!("{owner:#x}"),
        "speech line"
    );
    result
}

/// The last result each speech owner's prepare gave, by function.
#[cfg(feature = "diagnostics")]
fn speech_prepared(which: &'static str, owner: usize, slot: usize, result: u32) {
    static LAST: std::sync::Mutex<Option<std::collections::HashMap<(&'static str, usize), u32>>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let before = last.get_or_insert_with(Default::default).insert((which, owner), result);
    if before != Some(result) {
        tracing::debug!(
            owner = format_args!("{owner:#x}"),
            slot = format_args!("{slot:#x}"),
            before = ?before,
            result,
            "speech {which}: result changed (0 ready, 1 pending, 2 failed)"
        );
    }
}

#[cfg(feature = "diagnostics")]
extern "system" fn speech_prepare_sound(owner: usize, slot: usize, a3: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { std::mem::transmute(PREPARE_SOUND.load(Ordering::Acquire)) };
    let result = original(owner, slot, a3);
    speech_prepared("prepare", owner, slot, result as u32);
    result
}

#[cfg(feature = "diagnostics")]
extern "system" fn speech_prepare_with_dsp(owner: usize, slot: usize, a3: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 = unsafe { std::mem::transmute(PREPARE_WITH_DSP.load(Ordering::Acquire)) };
    let result = original(owner, slot, a3);
    speech_prepared("prepare with DSP presets", owner, slot, result as u32);
    result
}

/// TEMPORARY (phone audio): detours the title's speech line play and its
/// speech prepares, in a diagnostics build, to log what each line does.
/// Call before the title runs.
#[cfg(feature = "diagnostics")]
pub fn speech(blake3_hex: &str, base: usize) {
    let Some(s) = cmac_game::hooks::hooks(blake3_hex).and_then(|h| h.speech) else {
        tracing::warn!("hook: none for this build (speech): no speech lines are logged");
        return;
    };
    let hooks: [(&str, cmac_game::hooks::Function, usize, &AtomicUsize); 3] = [
        ("aud_speech_line_play_q", s.line_play, speech_line_play as *const () as usize, &LINE_PLAY),
        ("aud_speech_prepare_sound_q", s.prepare_sound, speech_prepare_sound as *const () as usize, &PREPARE_SOUND),
        ("aud_speech_prepare_with_dsp_q", s.prepare_with_dsp, speech_prepare_with_dsp as *const () as usize, &PREPARE_WITH_DSP),
    ];
    for (name, f, hook, original) in hooks {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { cmac_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (speech lines)", f.rva),
            Err(e) => tracing::warn!("hook: {name} at title+{:#x} not placed: {e} (speech lines)", f.rva),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fence_reached, fence_wait_timeout_ms, map_upscaler_mode, should_report_audio_change};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn fence_wait_uses_the_titles_wrapping_comparison() {
        assert!(fence_reached(42, 42));
        assert!(!fence_reached(41, 42));
        assert!(fence_reached(1, u64::MAX - 1));
        assert!(!fence_reached(0x0080_0000_0000_0000, 0));
    }

    /// `CMAC_FENCE_WAIT_MS`: 25 ms unless set.
    #[test]
    fn fence_wait_timeout_is_25_ms_unless_set() {
        assert_eq!(fence_wait_timeout_ms(None), 25);
        assert_eq!(fence_wait_timeout_ms(Some("")), 25);
        assert_eq!(fence_wait_timeout_ms(Some("soon")), 25);
        assert_eq!(fence_wait_timeout_ms(Some(" 1 ")), 1);
        assert_eq!(fence_wait_timeout_ms(Some("0")), 1);
        assert_eq!(fence_wait_timeout_ms(Some("5000")), 1000);
    }

    #[test]
    fn fence_wait_timeout_avoids_1ms_timer_polling_and_stays_bounded() {
        const {
            assert!(super::FENCE_WAIT_TIMEOUT_DEFAULT_MS >= 16);
            assert!(super::FENCE_WAIT_TIMEOUT_DEFAULT_MS <= 100);
        }
    }

    #[test]
    fn audio_output_changes_during_play_are_reported_once_and_shutdown_is_quiet() {
        let no_output = AtomicBool::new(false);
        assert!(!should_report_audio_change(&no_output, false, false));
        assert!(should_report_audio_change(&no_output, true, false));
        assert!(!should_report_audio_change(&no_output, true, false));
        assert!(should_report_audio_change(&no_output, false, false));
        assert!(!should_report_audio_change(&no_output, true, true));

        let already_silent = AtomicBool::new(true);
        assert!(!should_report_audio_change(&already_silent, false, true));
    }

    #[test]
    fn map_upscaler_mode_handles_series_s_fallback_and_pc_upscaler() {
        // Without a PC upscaler answering, Series S native mode 7 falls back to TAA2 (6).
        assert_eq!(map_upscaler_mode(7, 0x40, false), 6);
        assert_eq!(map_upscaler_mode(7, 0x00, false), 6);
        assert_eq!(map_upscaler_mode(6, 0x40, false), 6);

        // With a ready PC upscaler answering, mode 6 with cap bit 0x40 maps to 7,
        // mode 6 without cap bit stays 6, and native mode 7 stays 7.
        assert_eq!(map_upscaler_mode(6, 0x40, true), 7);
        assert_eq!(map_upscaler_mode(6, 0x00, true), 6);
        assert_eq!(map_upscaler_mode(7, 0x40, true), 7);

        // Unrelated modes remain unchanged in both directions.
        for mode in [0, 1, 5, 8] {
            assert_eq!(map_upscaler_mode(mode, 0x40, false), mode);
            assert_eq!(map_upscaler_mode(mode, 0x40, true), mode);
        }
    }
}

#[cfg(test)]
mod letterbox_tests {
    use super::{LETTERBOX_GUARDS, LETTERBOX_SITE, letterbox_mismatch};

    /// A stand-in image covering the guarded range, filled with the expected bytes.
    fn image() -> (usize, Vec<u8>) {
        let start = LETTERBOX_GUARDS.iter().map(|g| g.0).min().unwrap();
        let end = LETTERBOX_GUARDS.iter().map(|(rva, b)| rva + b.len()).max().unwrap();
        let mut code = vec![0xCC; end - start];
        for (rva, bytes) in LETTERBOX_GUARDS {
            code[rva - start..rva - start + bytes.len()].copy_from_slice(bytes);
        }
        (start, code)
    }

    #[test]
    fn the_bars_stay_unless_the_switch_asks() {
        // Unset is today's picture: nothing of the title is read or written.
        for kept in [None, Some(""), Some(" "), Some("0"), Some("off"), Some("false"), Some("no"), Some("2"), Some("11")] {
            assert!(!super::letterbox_asked_off(kept), "{kept:?}");
        }
        for off in ["1", " 1 ", "on", "ON", "true", "yes"] {
            assert!(super::letterbox_asked_off(Some(off)), "{off:?}");
        }
    }

    #[test]
    fn unknown_and_truncated_images_are_rejected_before_reading_code() {
        let hash = cmac_game::KNOWN_BUILDS[0].blake3;
        let (start, code) = image();
        let end = start + code.len();
        assert!(super::letterbox_supported(hash, end));
        assert!(!super::letterbox_supported(hash, end - 1));
        assert!(!super::letterbox_supported(&hash[..63], end));
    }

    #[test]
    fn the_shipping_bytes_match() {
        let (start, code) = image();
        assert!(letterbox_mismatch(|rva, len| &code[rva - start..rva - start + len]).is_none());
    }

    #[test]
    fn any_changed_guard_byte_leaves_the_title_alone() {
        let (start, clean) = image();
        for (rva, bytes) in LETTERBOX_GUARDS {
            for i in 0..bytes.len() {
                let mut code = clean.clone();
                code[rva - start + i] ^= 0xFF;
                let found = letterbox_mismatch(|r, len| &code[r - start..r - start + len]);
                assert_eq!(found.map(|f| f.0), Some(rva), "title+{:#x} changed", rva + i);
            }
        }
    }

    #[test]
    fn an_already_patched_site_is_not_patched_twice() {
        let (start, mut code) = image();
        let at = LETTERBOX_SITE - start;
        code[at + 2..at + 4].copy_from_slice(&[0x57, 0xC2]);
        let found = letterbox_mismatch(|r, len| &code[r - start..r - start + len]);
        assert_eq!(found.map(|f| f.0), Some(LETTERBOX_SITE));
    }
}
