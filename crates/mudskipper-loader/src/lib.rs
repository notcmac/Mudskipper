//! Runs a title's original x86-64 code natively, inside our process.
//!
//! Xbox Series X|S executables are x86-64 PE32+ images built for a Zen 2
//! CPU, so the machine code needs no translation. What differs is the
//! platform underneath, so the loader's job is to:
//!
//! 1. [`prepare()`] a lightly patched copy of the image (pure, portable): mark
//!    it as a DLL, remove its entry point and import directory, and detach
//!    its TLS callbacks, so the Windows loader maps it, relocates it,
//!    allocates its static TLS and registers its unwind tables, but runs
//!    none of its code and resolves none of its imports;
//! 2. load that copy as a real module (debuggers, profilers, crash dumps
//!    and stack walks all see it); this step is Windows-only;
//! 3. map the DLLs the title ships beside it the same way
//!    (`load_title_dlls`);
//! 4. bind every import ourselves through an [`ImportResolver`], our
//!    runtime (`mudskipper-hle`), the host or the title's DLLs, and route
//!    anything unresolved to a generated stub that reports exactly what
//!    was called;
//! 5. initialise the title's DLLs, then run TLS callbacks and the entry
//!    point on a thread with the stack size the image asks for; from then
//!    on, pass every thread start and end on to the attached images.

#[cfg(windows)]
mod console_insn;
#[cfg(windows)]
mod after;
/// Small register-keeping hooks in the title's code (a call site, a
/// function's entry, a function's return), for the input hooks
/// (`mudskipper_hle::vehicle`, `mousehook`, `mapmouse`).
#[cfg(windows)]
pub mod callhook;
#[cfg(windows)]
mod detour;
mod relocate;
#[cfg(windows)]
mod replay;
/// More recording threads than the title's build has (`MUD_RECORD_THREADS`,
/// `apps/mudskipper` `subrender`): a call's follow-up, static data moved
/// with room behind it, setters run again for added slots.
#[cfg(windows)]
pub use after::call_after;
#[cfg(windows)]
pub use relocate::{move_data, move_data_if};
pub use relocate::{MoveError, Moved, function_ends};
#[cfg(windows)]
pub use replay::{MAX_ADDED, detour_found, detourable, replay_bytes, replay_dirty, replay_for, replay_install, replayed};
/// Detours, replacements and patches of title code (`mudskipper_game::hooks`
/// says where, for the builds it knows).
#[cfg(windows)]
pub use detour::{DetourError, call_site, call_stub, detour, near_data, patch, replace};
pub mod constant_ring;
mod crash;
/// The title's environment cubes: what stops them, said and changed for
/// tests (`MUD_CUBE_GATE_PROBE`, `MUD_CUBE_GATE_KEEP`, `MUD_CUBE_GATE_PHASE`),
/// and the lighting inputs the title has or not (`MUD_LIGHT_INPUTS_PROBE`).
pub mod cube_gate;
/// The title's texture level mover, told of before it moves
/// (`MUD_LEVEL_MOVE_KEEP`).
pub mod level_move;
#[cfg(windows)]
pub mod descriptor_sites;
/// The title's GPU fence wait made to sleep (`MUD_FENCE_WAIT`): its two
/// sleeps call a hook of ours.
pub mod fence_wait;
/// Console-only instructions dealt with at load (`MUD_PATCH_AT_LOAD`,
/// `MUD_CLZERO_FAST`, `MUD_CLWB_SKIP`).
pub mod at_load;
/// The constant ring's list closes and page takes told to the GPU side
/// (`MUD_RING_FROM_TITLE`).
pub mod ring_writes;
pub mod frame_rate;
pub mod glass_ssr;
pub mod lod_scale;
#[cfg(windows)]
mod minidump;
pub mod prepare;
pub(crate) mod publish;
pub mod resolution;
pub mod resolve;
/// The title's own view gate of one ray-traced light pass (`MUD_RT_GI_GATE`).
pub mod rt_gi_gate;
/// The title's RT instance order told and made stable (`MUD_RT_ORDER_PROBE`,
/// `MUD_RT_STABLE_ORDER`).
pub mod rt_order;
pub mod stream_limits;
pub mod queue_hook;
pub mod settings_hook;
pub mod stream_pump;
pub mod submit_merge;
pub mod title_quality;
/// The title's ray-traced shadows of moving things kept off while host ray
/// tracing does not trace the shadows (`MUD_RT_UNTRACED_SHADOWS`, 2026-12-14).
pub mod untraced_shadows;
/// A ceiling on the process's working set (`MUD_WORKING_SET_MB`, off unless
/// set; the master plan's S3.4, from SmokinDoinkV1, 2026-12-06).
pub mod working_set;
#[cfg(all(windows, feature = "diagnostics"))]
mod profile;
// (In every build since 2026-12-12, for `stack_of`: the audio stall watch,
// `mudskipper_hle`'s `audio::timing`, `MUD_AUDIO_STALLS` in release builds;
// the rest serves diagnostics builds alone.)
#[cfg(windows)]
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
mod stacks;
#[cfg(windows)]
mod threads;
#[cfg(windows)]
mod thunks;
#[cfg(windows)]
mod tls;
/// The title's TLS index and its rewritten TLS-array loads, for code of
/// ours that reads the title's thread-local data or compares its code.
#[cfg(windows)]
pub use tls::{image_tls_index, is_redirected_load, is_tls_load, redirect_code, same_code};
#[cfg(windows)]
pub mod write_sites;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use crash::{
    locate, log_crash, log_crashes_to, note_title_output, report_crashes, report_unhandled,
};
#[cfg(windows)]
pub use minidump::{watch_for_hangs, write_dumps_to};
#[cfg(all(windows, feature = "diagnostics"))]
pub use crash::save_on_crash;
pub use prepare::{PrepareError, PreparedImage, prepare};
pub use resolve::{ImportResolver, Provenance, Resolution};
#[cfg(all(windows, feature = "diagnostics"))]
pub use stacks::{dump_stacks, dump_stacks_on_schedule};
#[cfg(windows)]
pub use stacks::stack_of;
#[cfg(all(windows, feature = "diagnostics"))]
pub use profile::profile_on_schedule;
#[cfg(windows)]
pub use threads::{disable_thread_calls, set_before_thread_shutdown};
#[cfg(windows)]
pub use thunks::{UnimplementedPolicy, unimplemented_call_count};
#[cfg(windows)]
pub use windows::{
    BindReport, LoadedImage, MissingImport, WithTitleDlls, load, load_title_dll, load_title_dlls,
};

/// `DLL_PROCESS_ATTACH`, for TLS callbacks.
pub const DLL_PROCESS_ATTACH: u32 = 1;
/// `DLL_PROCESS_DETACH`.
pub const DLL_PROCESS_DETACH: u32 = 0;
