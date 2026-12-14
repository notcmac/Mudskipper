//! Our implementation of the Xbox system API surface.
//!
//! A title imports from three kinds of DLLs, and each gets its own policy:
//!
//! | kind | examples | handled by |
//! |------|----------|------------|
//! | Windows API sets the console shares with PC | `api-ms-win-core-synch-*`, `ws2_32.dll` | host pass-through, overridden here where console behaviour differs (paths, memory) |
//! | console-only system APIs | `xgameruntime.dll`, `xmem.dll`, `d3d12_xs.dll` | implemented here, in [`modules`] |
//! | anything else | | an unimplemented-import stub from the loader |
//!
//! Resolution order for every import: an implementation in [`modules`],
//! then the host if [`HostPolicy`] allows that DLL, then `Missing`.

mod host;
mod image_watch;
#[cfg(windows)]
mod title_pump;
#[cfg(windows)]
mod title_stream;
/// Which console the title's ray-tracing caps believe in (`MUD_RT_CAPS_LOG`).
#[cfg(windows)]
mod rt_caps;
/// What the title's texture level pump and its job list maker call first
/// (`mudskipper_loader::stream_pump`), by the switches.
#[cfg(windows)]
pub use title_pump::asked as title_pump_asked;
#[cfg(windows)]
mod title_settings;
#[cfg(all(windows, target_arch = "x86_64"))]
mod title_cheats;
/// What makes the F11 mod menu's entries work: larp's mod menu engine
/// ported (2026-12-11, the user's request to bring larp's menus "and all
/// that jazz" to Mudskipper's AMD build), called in from the title's
/// settings update condition.
#[cfg(all(windows, target_arch = "x86_64"))]
pub mod mod_cheats;
/// The vehicles' own names for the F11 mod menu, from the game's text
/// (2026-12-12, the to-do list: "their names should be there instead of car 1
/// helicopter 1 etc"; the CMAC Engine's module to the letter).
#[cfg(all(windows, target_arch = "x86_64"))]
mod vehicle_names;
/// What the title's settings update calls first when the overlay's menu may
/// change its quality levels (`mudskipper_loader::settings_hook`).
#[cfg(windows)]
pub use title_settings::update_hook as title_settings_update_hook;

/// What the title's task-queue function calls first
/// (`mudskipper_loader::queue_hook`): the Cheats tab's call-in on threads with
/// the game's queues. Must not unwind.
#[cfg(windows)]
pub extern "system" fn title_queue_hook(phase: i32, closure: usize) {
    #[cfg(target_arch = "x86_64")]
    title_cheats::queue_point(phase, closure);
    #[cfg(not(target_arch = "x86_64"))]
    let _ = (phase, closure);
}
#[cfg(all(windows, feature = "diagnostics"))]
pub use mudskipper_gpu::frame_phase;
pub use mudskipper_gpu::frames_begun;
#[cfg(windows)]
pub use mudskipper_gpu::{pc_card, pc_card_is_full, pc_card_is_small, pc_like_the_tuned_one};
/// What the maker of the run's card needs set (an NVIDIA card's settings;
/// nothing on an AMD card or any other), for `main` and the launcher.
#[cfg(windows)]
pub use mudskipper_gpu::maker;
/// Other programs holding the card's memory (the launcher's check before
/// play, 2026-12-06).
#[cfg(windows)]
pub use mudskipper_gpu::card_users;
/// Root views' sizes from the engine's setters (`MUD_ROOT_SIZES`), for
/// the front end's detours.
#[cfg(windows)]
pub use mudskipper_gpu::rootsize;
/// Freed view slots held back from the title's pool (`MUD_SLOT_HOLD`),
/// for the front end's detour.
#[cfg(windows)]
pub use mudskipper_gpu::slotfree;
/// Texture detail by distance on cards of 12 GB or less
/// (`MUD_TEXTURE_DISTANCE`), for the front end's replacement.
#[cfg(windows)]
pub use mudskipper_gpu::texdistance;
/// Host ray tracing asked and its parts' shadows, for the title's patch at
/// load while the shadows are not traced (`MUD_RT_UNTRACED_SHADOWS`,
/// 2026-12-14).
#[cfg(windows)]
pub use mudskipper_gpu::rt::{host_asked as rt_host_asked, shadows_traced_asked as rt_shadows_traced_asked};
/// The title's GPU fence wait as a sleep (`MUD_FENCE_WAIT`), for the front
/// end's call stubs (`mudskipper_loader::fence_wait`).
#[cfg(windows)]
pub use mudskipper_gpu::fence::wait as fence_wait;
/// What the title's texture level mover calls first
/// (`mudskipper_loader::level_move`, `MUD_LEVEL_MOVE_KEEP`): the move told
/// to the GPU side before the texture's slot is written. Does not unwind.
#[cfg(windows)]
pub use mudskipper_gpu::level_move_entered;
/// The constant ring's writes as the title's allocator names them
/// (`MUD_RING_FROM_TITLE`), for the front end's hooks
/// (`mudskipper_loader::ring_writes`).
#[cfg(windows)]
pub use mudskipper_gpu::ringwrites;
/// `MUD_AB`'s word and a switch's bit in it, for the front end's code placed
/// at load (`mudskipper_loader::at_load`).
#[cfg(windows)]
pub use mudskipper_gpu::ab_bit_word;

pub mod bink;
pub mod bvh_probe;
/// Host ray tracing's hold on the title's structure builder
/// (`MUD_RT_HOST=1`, AMD cards): the builder's four imports and its
/// memory's two functions, all or none.
pub mod rt_hooks;
/// The mouse on the world map (`MUD_MAP_MOUSE`), the 1:1 mouse camera
/// (`MUD_MOUSE_RAW`) and the vehicle camera held (`MUD_NO_AUTO_CENTER`):
/// hooks of the title's code, from larp, placed before it runs.
#[cfg(windows)]
pub mod mapmouse;
#[cfg(windows)]
pub mod mousehook;
#[cfg(windows)]
pub mod vehicle;
pub mod modules;
mod registry;
pub mod runtime;

pub use host::HostPolicy;
pub use registry::{HleExport, HleModule, registry};
pub use mudskipper_gpu::console;
#[cfg(all(windows, feature = "diagnostics"))]
pub use mudskipper_gpu::replay;

#[cfg(windows)]
pub use mudskipper_gpu::pipeline::known as known_pipelines;
/// The launch's times in one line, and the pipelines' records opened ahead
/// (the loading review, 2026-12-12), for the app's runner.
#[cfg(windows)]
pub use mudskipper_gpu::launch;
#[cfg(windows)]
pub use mudskipper_gpu::pipeline::preload as preload_pipelines;
/// The known pipelines compiled in play (`MUD_PLAY_COMPILE`, the master
/// plan's S2.3, 2026-12-06), for the app's `warm::in_play`.
#[cfg(windows)]
pub use mudskipper_gpu::pipeline::play_compile;
/// Renderer port #2's switch and marks, for the launcher.
#[cfg(windows)]
pub use mudskipper_gpu::port_descriptors;
/// The title's write-combined heap's events, for the detours that tell them
/// (`MUD_FINALS`).
#[cfg(windows)]
pub use mudskipper_gpu::{finals_on, heapfeed, readbacks_on, streamed, wcheap};
/// The PC FSR profile changed while the title runs (`MUD_LIVE_UPSCALER`).
pub use mudskipper_gpu::upscale_live;
/// NVIDIA Reflex for Mudskipper (`MUD_REFLEX`; U8, 2026-12-07): the app's
/// hooks of the title's tick, frame-heap flip and frame-token post call it.
#[cfg(windows)]
pub use mudskipper_gpu::reflex;
#[cfg(windows)]
pub use mudskipper_gpu::latency;
/// The write-combined heap committed as it is used (`MUD_WC_DEMAND`), for
/// the detours on its allocator.
#[cfg(windows)]
pub use modules::xmem::wcdemand;
/// The layer's allocator in place of the title's streaming pager
/// (`MUD_PAGER`), for the replacements of its entry points.
#[cfg(windows)]
pub use modules::xmem::pager;
/// The title's first-person view (`MUD_FIRST_PERSON`, F1 Display, F7).
pub use mudskipper_gpu::firstperson;

use mudskipper_loader::{ImportResolver, Provenance, Resolution};
use mudskipper_pe::ImportSymbol;

/// Resolves a title's imports against our runtime and the host.
#[derive(Debug, Default)]
pub struct HleResolver {
    pub host: HostPolicy,
}

impl HleResolver {
    pub fn new(host: HostPolicy) -> Self {
        HleResolver { host }
    }

    /// Where an import would come from, without binding anything.
    pub fn classify(&self, dll: &str, symbol: &ImportSymbol) -> Option<Provenance> {
        match self.resolve(dll, symbol) {
            Resolution::Found { provenance, .. } => Some(provenance),
            Resolution::Missing => None,
        }
    }
}

impl ImportResolver for HleResolver {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        // Ordinal imports look up `#n`.
        if let Some(address) = registry::lookup(dll, &symbol.to_string()) {
            return Resolution::Found {
                address,
                provenance: Provenance::Hle,
            };
        }
        match self.host.resolve(dll, symbol) {
            Some(address) => Resolution::Found {
                address,
                provenance: Provenance::Host,
            },
            None => Resolution::Missing,
        }
    }
}

// The registry is code-only, so the "Missing" outcome can be checked on any
// host; host pass-through itself needs Windows.
#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> ImportSymbol {
        ImportSymbol::Name {
            hint: 0,
            name: n.into(),
        }
    }

    #[test]
    fn console_api_resolves_to_hle() {
        let r = HleResolver::new(HostPolicy::none());
        assert_eq!(
            r.classify("XGameRuntime.dll", &name("XGameRuntimeInitialize")),
            Some(Provenance::Hle)
        );
    }

    #[test]
    fn strict_policy_reports_missing() {
        let r = HleResolver::new(HostPolicy::none());
        assert_eq!(
            // (Not `Sleep`: the title's waits are ours by default since
            // 2026-12-14, `modules::title_waits`.)
            r.classify("api-ms-win-core-synch-l1-1-0.dll", &name("InitializeCriticalSectionEx")),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn shared_api_sets_pass_through_to_host() {
        let r = HleResolver::default();
        assert_eq!(
            r.classify("api-ms-win-core-synch-l1-2-0.dll", &name("InitializeCriticalSectionEx")),
            Some(Provenance::Host)
        );
        // Console-only DLLs never pass through.
        assert_eq!(
            r.classify("xmem.dll", &name("XMemSetAllocationHooks")),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn overrides_win_over_host() {
        let r = HleResolver::default();
        assert_eq!(
            r.classify(
                "api-ms-win-core-libraryloader-l1-2-0.dll",
                &name("GetModuleHandleW")
            ),
            Some(Provenance::Hle)
        );
    }

    // #510: the RPC runtime's GUID calls are ours, so the DLL itself stays
    // outside the host policy (its own `ws2_32` imports would be a network
    // path `modules::net` never sees).
    #[test]
    fn the_rpc_runtime_is_implemented_here() {
        let r = HleResolver::new(HostPolicy::none());
        for call in [
            "UuidCreate",
            "UuidCreateSequential",
            "UuidFromStringA",
            "UuidFromStringW",
            "UuidToStringA",
            "UuidToStringW",
            "RpcStringFreeA",
            "RpcStringFreeW",
        ] {
            assert_eq!(
                r.classify("rpcrt4.dll", &name(call)),
                Some(Provenance::Hle),
                "{call}"
            );
        }
        // A call we do not implement is not passed to the host either.
        assert_eq!(r.classify("rpcrt4.dll", &name("RpcServerRegisterIf")), None);
    }
}
