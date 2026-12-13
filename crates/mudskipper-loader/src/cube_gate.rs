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
//! - `MUD_LIGHT_INPUTS_PROBE=1` (the decompile plan's R0.8, 2026-12-12):
//!   once a second, the lighting inputs the title binds in place of its zero
//!   defaults when it has them ([`inputs`]): the gate of the ambient
//!   volumes' dictionary, the latch set once they are taken, the four
//!   textures, the dictionary's stream handle and state, and the environment
//!   cube array. No hook and no write: title memory read through the kernel.
//!
//! The decompile's finding (2026-12-12): [`FLAG`] set is the console's own
//! state too. The setter stores it on every apply whatever the level, and
//! +0x5338ef0 and +0xf32df0 have branches of their own for it set; so the
//! environment cube array (+0x855a300, made by +0x5707ba0 only with it
//! clear) is missing on the console as well, and its zero 12-face fallback
//! is what the console binds. KEEP and PHASE force a path the console does
//! not run (KEEP crashes the title).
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

/// The lighting inputs the title binds in place of its zero defaults when it
/// has them (`MUD_LIGHT_INPUTS_PROBE`). What the title does (1.0.2.1, image
/// offsets):
///
/// - +0x79ed20 binds four textures to the shader variables whose handles
///   are at [`VOLUME_VARIABLES`] (from the hashes 0x89725666, 0x97bcf2fb,
///   0x4e50e024, 0x17c3730a, +0x56fe250): [`VOLUMES`], each or else a zero
///   default (the first two the 1x1x1 zero volume at [`ZERO_VOLUME`], slot
///   41; the third the zero 2D).
/// - +0xaf53f0, run every frame from +0x3d95e60 until [`VOLUMES_TAKEN`] is
///   set, asks for their dictionary ([`VOLUME_DICTIONARY`], four names at
///   +0x6ade8d0) only once [`VOLUME_GATE`] is 1, then takes the four when
///   the dictionary's stream state is not 4 and it is resident.
/// - [`VOLUME_GATE`] is set by +0x1acd760 alone: the handler of data files
///   of type 0x1eb (+0x1acd720, in the table at +0x6186958), which reads a
///   texture database file (`.ttpf`) and sets the byte when it succeeds.
/// - The ask (+0x2eaeb0) stores 0x80000000 when it found no such dictionary
///   (asked again the next frame); otherwise its priority in bits 29..30
///   and the stream entry's index + 1 below.
pub mod inputs {
    /// Set to 1 once a texture database file was read: the volumes'
    /// dictionary is asked for only after it.
    pub const VOLUME_GATE: usize = 0x98cc2a5;
    /// Set once the four volumes were taken from their dictionary.
    pub const VOLUMES_TAKEN: usize = 0x8562624;
    /// The four textures (0: not taken; the title binds its zero defaults).
    pub const VOLUMES: [usize; 4] = [0x8406220, 0x8406228, 0x8406230, 0x8406238];
    /// The dictionary's stream handle (32 bits).
    pub const VOLUME_DICTIONARY: usize = 0x8406240;
    /// The four shader variables' handles (16 bits each; 0: no program has
    /// the variable, nothing is bound).
    pub const VOLUME_VARIABLES: [usize; 4] = [0x8406204, 0x8406206, 0x8406208, 0x840620a];
    /// The 1x1x1 zero volume (slot 41), the first two's fallback.
    pub const ZERO_VOLUME: usize = 0x8406210;
    /// The stream entries (16 bytes each; the state in bits 4..6 of +0xd).
    pub const STREAM_ENTRIES: usize = 0x98cc2c8;
    /// The environment cube array's texture (made by +0x5707ba0 only with
    /// the cube flag clear; else the zero 12-face array, as on the console).
    pub const ENV_CUBE_ARRAY: usize = 0x855a300;
    /// The view heap's GPU start, for a view's slot index.
    pub const HEAP_GPU_START: usize = 0xa943aa8;

    /// A texture object's view (+0x28), the view's slot address (+0x18) and
    /// the texture's header (+0x38: width, height, depth or array, type,
    /// format).
    const VIEW: usize = 0x28;
    const SLOT: usize = 0x18;
    const HEADER: usize = 0x38;

    /// What the dictionary's handle says.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Dictionary {
        /// 0: not asked yet (the gate shut, or the function not reached).
        NotAsked,
        /// 0x80000000: the last ask found no such dictionary.
        NoneFound,
        /// An entry: its index (from 1), the ask's priority and its stream
        /// state (`None`: the entries not readable; 4: none).
        Entry { index: u32, priority: u8, state: Option<u8> },
        /// Some other value.
        Other(u32),
    }

    /// The handle `handle`, with the state byte (+0xd) of its entry if read.
    pub fn dictionary(handle: u32, state_byte: Option<u8>) -> Dictionary {
        let index = handle & 0x1fff_ffff;
        match (handle, index) {
            (0, _) => Dictionary::NotAsked,
            (0x8000_0000, _) => Dictionary::NoneFound,
            (_, 0) => Dictionary::Other(handle),
            _ => Dictionary::Entry { index, priority: (handle >> 29 & 3) as u8, state: state_byte.map(|b| b >> 4 & 7) },
        }
    }

    /// Where the state byte of entry `index` (from 1) lies, for the entries
    /// at `entries`.
    pub fn state_at(entries: usize, index: u32) -> usize {
        entries + 0xd + (index as usize - 1) * 0x10
    }

    /// A view's slot index in the heap starting at `gpu_start`.
    pub fn slot_index(slot: u64, gpu_start: u64) -> Option<u64> {
        (gpu_start != 0 && slot >= gpu_start).then(|| (slot - gpu_start) >> 5)
    }

    /// A texture header's first 8 bytes, said.
    pub fn header(bytes: [u8; 8]) -> String {
        let word = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let kind = match bytes[6] {
            0 => "1D",
            1 => "2D",
            2 => "cube",
            3 => "3D",
            _ => "?",
        };
        format!("{}x{}x{} {kind} format {}", word(0), word(2), word(4), bytes[7])
    }

    /// One look: every value, read by `read` (an address, bytes to fill;
    /// false where nothing is there) from the image at `base`.
    pub fn look(base: usize, read: &dyn Fn(usize, &mut [u8]) -> bool) -> Look {
        let u8_at = |at: usize| {
            let mut b = [0u8; 1];
            read(at, &mut b).then_some(b[0])
        };
        let u16_at = |at: usize| {
            let mut b = [0u8; 2];
            read(at, &mut b).then(|| u16::from_le_bytes(b))
        };
        let u32_at = |at: usize| {
            let mut b = [0u8; 4];
            read(at, &mut b).then(|| u32::from_le_bytes(b))
        };
        let u64_at = |at: usize| {
            let mut b = [0u8; 8];
            read(at, &mut b).then(|| u64::from_le_bytes(b))
        };
        let gpu_start = u64_at(base + HEAP_GPU_START).unwrap_or(0);
        let texture = |object: Option<u64>| -> String {
            match object {
                None => "not readable".to_owned(),
                Some(0) => "none".to_owned(),
                Some(t) => {
                    let t = t as usize;
                    let mut h = [0u8; 8];
                    let header = if read(t + HEADER, &mut h) { header(h) } else { "header not readable".to_owned() };
                    let slot = u64_at(t + VIEW).filter(|&v| v != 0).and_then(|v| u64_at(v as usize + SLOT));
                    let slot = match slot.and_then(|s| slot_index(s, gpu_start)) {
                        Some(i) => format!("slot {i}"),
                        None => format!("slot address {slot:#x?}"),
                    };
                    format!("{t:#x} {header} {slot}")
                }
            }
        };
        let handle = u32_at(base + VOLUME_DICTIONARY).unwrap_or(0);
        let entries = u64_at(base + STREAM_ENTRIES).unwrap_or(0) as usize;
        let index = handle & 0x1fff_ffff;
        let state_byte = (entries != 0 && index != 0).then(|| u8_at(state_at(entries, index))).flatten();
        Look {
            gate: u8_at(base + VOLUME_GATE),
            taken: u8_at(base + VOLUMES_TAKEN),
            volumes: VOLUMES.map(|at| texture(u64_at(base + at))),
            variables: VOLUME_VARIABLES.map(|at| u16_at(base + at)),
            zero_volume: texture(u64_at(base + ZERO_VOLUME)),
            handle,
            dictionary: dictionary(handle, state_byte),
            env_cubes: texture(u64_at(base + ENV_CUBE_ARRAY)),
            cube_flag: u8_at(base + super::FLAG),
        }
    }

    /// What [`look`] read.
    #[derive(Debug)]
    pub struct Look {
        pub gate: Option<u8>,
        pub taken: Option<u8>,
        pub volumes: [String; 4],
        pub variables: [Option<u16>; 4],
        pub zero_volume: String,
        pub handle: u32,
        pub dictionary: Dictionary,
        pub env_cubes: String,
        pub cube_flag: Option<u8>,
    }

    /// Reads title memory through the kernel (nothing faults on an address
    /// not mapped).
    #[cfg(windows)]
    pub fn read_kernel(at: usize, out: &mut [u8]) -> bool {
        use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        if at == 0 {
            return false;
        }
        let mut got = 0usize;
        // SAFETY: the kernel checks the source; `out` is ours, `out.len()`
        // bytes.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), out.len(), &mut got) };
        ok != 0 && got == out.len()
    }

    /// Once a second, [`look`] logged (`MUD_LIGHT_INPUTS_PROBE`).
    #[cfg(windows)]
    pub fn watch(base: usize) {
        let spawned = std::thread::Builder::new().name("mudskipper-light-inputs".into()).spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let l = look(base, &read_kernel);
                tracing::info!(
                    gate = ?l.gate,
                    taken = ?l.taken,
                    dictionary_handle = format_args!("{:#x}", l.handle),
                    dictionary = ?l.dictionary,
                    volume_0 = %l.volumes[0],
                    volume_1 = %l.volumes[1],
                    volume_2 = %l.volumes[2],
                    volume_3 = %l.volumes[3],
                    variables = ?l.variables,
                    zero_volume = %l.zero_volume,
                    env_cube_array = %l.env_cubes,
                    cube_flag = ?l.cube_flag,
                    "light inputs: the ambient volumes' gate (title+0x98cc2a5, 1 once a texture database was read), the latch set when they are taken (title+0x8562624), the four (title+0x8406220.., none: the zero defaults bound), their dictionary's handle and stream state (0x80000000: none found; state 4: none), the environment cube array (none while the cube flag is set, as on the console) (MUD_LIGHT_INPUTS_PROBE)"
                );
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(%e, "light inputs: the once-a-second line has no thread (MUD_LIGHT_INPUTS_PROBE)");
        }
    }
}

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
    if asked("MUD_LIGHT_INPUTS_PROBE") {
        inputs::watch(base);
        tracing::info!("light inputs: logged once a second (MUD_LIGHT_INPUTS_PROBE)");
        println!("light inputs (MUD_LIGHT_INPUTS_PROBE): logged once a second");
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
    fn the_dictionary_handle_is_read_as_the_ask_writes_it() {
        use inputs::{Dictionary, dictionary, state_at};
        assert_eq!(dictionary(0, None), Dictionary::NotAsked);
        assert_eq!(dictionary(0x8000_0000, Some(0x40)), Dictionary::NoneFound);
        // Priority 2 (bits 29..30), entry 0x1234; state in bits 4..6.
        assert_eq!(
            dictionary(2 << 29 | 0x1234, Some(0x4d)),
            Dictionary::Entry { index: 0x1234, priority: 2, state: Some(4) }
        );
        assert_eq!(dictionary(0x1234, Some(0x8f)), Dictionary::Entry { index: 0x1234, priority: 0, state: Some(0) });
        assert_eq!(dictionary(5, None), Dictionary::Entry { index: 5, priority: 0, state: None });
        assert_eq!(dictionary(0x2000_0000, None), Dictionary::Other(0x2000_0000));
        // The title's +0xd of entry (index - 1) * 16.
        assert_eq!(state_at(0x1000, 1), 0x100d);
        assert_eq!(state_at(0x1000, 3), 0x102d);
    }

    #[test]
    fn a_look_reads_the_inputs_where_the_title_keeps_them() {
        use inputs::*;
        use std::collections::HashMap;
        // Fake memory: bytes at addresses.
        let mut mem: HashMap<usize, u8> = HashMap::new();
        let mut put = |at: usize, bytes: &[u8]| {
            for (i, &b) in bytes.iter().enumerate() {
                mem.insert(at + i, b);
            }
        };
        let base = 0x1_4000_0000usize;
        let (texture, view, entries) = (0x2000_0000usize, 0x3000_0000usize, 0x4000_0000usize);
        put(base + VOLUME_GATE, &[1]);
        put(base + VOLUMES_TAKEN, &[0]);
        for (i, &at) in VOLUMES.iter().enumerate() {
            put(at + base, &(if i == 1 { texture as u64 } else { 0 }).to_le_bytes());
        }
        for &at in &VOLUME_VARIABLES {
            put(at + base, &0x0124u16.to_le_bytes());
        }
        put(base + ZERO_VOLUME, &0u64.to_le_bytes());
        put(base + ENV_CUBE_ARRAY, &0u64.to_le_bytes());
        put(base + FLAG, &[1]);
        put(base + HEAP_GPU_START, &0x5000_0000u64.to_le_bytes());
        put(base + VOLUME_DICTIONARY, &(1u32 << 29 | 2).to_le_bytes());
        put(base + STREAM_ENTRIES, &(entries as u64).to_le_bytes());
        put(state_at(entries, 2), &[0x30]);
        // The texture: 32x16x8 3D, format 28; its view's slot 41.
        put(texture + 0x38, &[32, 0, 16, 0, 8, 0, 3, 28]);
        put(texture + 0x28, &(view as u64).to_le_bytes());
        put(view + 0x18, &(0x5000_0000u64 + 41 * 32).to_le_bytes());
        let read = |at: usize, out: &mut [u8]| {
            for (i, b) in out.iter_mut().enumerate() {
                match mem.get(&(at + i)) {
                    Some(&v) => *b = v,
                    None => return false,
                }
            }
            true
        };
        let l = look(base, &read);
        assert_eq!((l.gate, l.taken, l.cube_flag), (Some(1), Some(0), Some(1)));
        assert_eq!(l.volumes[0], "none");
        assert_eq!(l.volumes[1], format!("{texture:#x} 32x16x8 3D format 28 slot 41"));
        assert_eq!(l.variables, [Some(0x124); 4]);
        assert_eq!(l.zero_volume, "none");
        assert_eq!(l.env_cubes, "none");
        assert_eq!(l.dictionary, Dictionary::Entry { index: 2, priority: 1, state: Some(3) });
        assert_eq!(slot_index(0x10, 0), None);
        assert_eq!(slot_index(0x4fff_ffff, 0x5000_0000), None);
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
