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

/// Asserts a struct's size and field offsets against the Xbox console ABI.
#[cfg(test)]
macro_rules! assert_layout {
    ($t:ty, $size:expr, { $($field:ident: $offset:expr),* $(,)? }) => {{
        assert_eq!(::core::mem::size_of::<$t>(), $size, "size of {}", stringify!($t));
        $(
            assert_eq!(
                ::core::mem::offset_of!($t, $field),
                $offset,
                "{}.{}",
                stringify!($t),
                stringify!($field)
            );
        )*
    }};
}

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #2755 (Thiago Diogo, e59310e27): a console
// line that cannot be written (a closed pipe, a full disk) no longer panics and ends the game
// (2026-12-12).
/// `println!` and `eprintln!` for this crate, over `cmac_core::out`: the
/// standard ones panic when the write fails (a closed pipe, a full disk),
/// which from a hook the title calls ends the game. Defined before the
/// modules, so every one of them says its lines through these. (Tests
/// keep the standard ones, whose lines the test harness captures.)
#[cfg(not(test))]
macro_rules! println {
    ($($line:tt)*) => {
        ::cmac_core::out::stdout(format_args!($($line)*))
    };
}
// (In some builds only the tests say a line to the standard error.)
#[cfg(not(test))]
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($line:tt)*) => {
        ::cmac_core::out::stderr(format_args!($($line)*))
    };
}

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #3313 (2566fff2, zorde23, with vanya890): achievement progress the title reports offline, kept on this PC (2026-12-11, round 6 upstream sync; `CMAC_ACHIEVEMENTS`).
pub mod achievements;
pub mod firstperson;
pub mod fov;
mod host;
pub mod mousehook;
// The crowd and traffic density rows (from vodka, skuza-oss/vodka, GPL-3.0-or-later, 225e47f;
// 2026-12-10).
pub mod population;
pub mod screenfx;
pub mod modules;
pub mod inputnames;
mod registry;
pub mod playtime;
pub mod rainrange;
pub mod namehash;
pub mod runtime;
pub mod mapmouse;
pub mod memcheck;
pub mod settings;
pub mod title_cheats;
// The clock held at `CMAC_TIME_OF_DAY` (2026-12-22, from Mudskipper's AMD engine).
mod time_lock;
/// The vehicles' own names for the mod menu, from the game's text
/// (2026-12-12, the to-do list: "their names should be there instead of car 1
/// helicopter 1 etc").
mod vehicle_names;
pub mod weather;
// Three guards of the title's ray tracing (`CMAC_RT_GUARDS`) and, only when asked, what
// tunes it (`CMAC_RT_GI_ULTRA`, `CMAC_RT_EXPERIMENTAL`, `CMAC_RR_DENOISER`,
// `CMAC_RT_QUALITY`), build 1.0.2.1 only. From LARP More Better v0.8.1 (82a3657,
// GPL-3.0-or-later), `crates/larp-hle/src/rtultra.rs`; 2026-12-22.
pub mod rtguards;
// The water disturbers' order against their rotation (`CMAC_WATER_DISTURBER_ORDER`) and hair in the
// sun's tiled shadows at `rt_local_shadows` Low (`CMAC_HAIR_TILE_SHADOWS`), both on unless `0`. From
// LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later), `crates/larp-hle/src/water_order.rs` and
// `apps/larp/src/hair.rs`; 2026-12-22.
pub mod hairshadow;
pub mod water_order;
// Two guards against crashes of the title's own on build 1.0.2.1, on unless `0`: a child object that
// is gone (`CMAC_CHILD_GUARD`) and a list whose 16-bit size wraps in a long session
// (`CMAC_RECSET_GUARD`). From LARP More Better v0.8.1, `crates/larp-hle/src`; 2026-12-22.
pub mod crashguard;
pub mod recguard;
// Job workers woken for queued work when the title's main thread starts to wait
// (`CMAC_JOIN_WAKE`). From LARP More Better v0.8.1, `crates/larp-hle/src`; 2026-12-22.
pub mod joinwake;
// Beer RR's part in the title's code (`CMAC_RR_RAW`, set by its row), from the same source;
// it calls the guards' module by the source's name for it.
pub mod rrtitle;
pub use rtguards as rtultra;
pub mod spatial_fallback;
pub mod vehicle;
pub mod actionnames;

pub use host::HostPolicy;
pub use registry::{HleExport, HleModule, registry};
pub use cmac_gpu::bvh;
/// Frames begun so far, for the hang dumps (`cmac_loader::watch_for_hangs`).
pub use cmac_gpu::frame::current as frames_begun;
pub use cmac_gpu::cardmem;
pub use cmac_gpu::finer;
// For the app's recording threads (`CMAC_SMALL_CPU`, 2026-12-06, the master
// plan's S3.4): the app reaches cmac-gpu only through this crate.
pub use cmac_gpu::smallcpu;
pub use cmac_gpu::cardzones;
pub use cmac_gpu::dlss;
pub use cmac_gpu::dlssfg;
pub use cmac_gpu::ffx;
// (For the global table hook under `CMAC_DEFER_LISTS`: larpcity/larp #3863,
// as in vodka a6ec222; 2026-12-10.)
pub use cmac_gpu::list::thin_drain;
pub use cmac_gpu::fsr;
pub use cmac_gpu::xess;
pub use cmac_gpu::sharpen;
pub use cmac_gpu::smallcard;
pub use cmac_gpu::console;
pub use cmac_gpu::copyback;
pub use cmac_gpu::descriptor::translate_as_host;
pub use cmac_gpu::reflex;
// AMD Anti-Lag 2 (2026-12-10): its game-tick call in `apps/cmac` hooks.
#[cfg(windows)]
pub use cmac_gpu::antilag;
pub use cmac_gpu::{fence::wait_on_address, opt_fence_wait};
pub use modules::xmem::alias_pool_pages;
pub use cmac_gpu::title_wc_heap;
pub use cmac_gpu::wcdemand;
pub use cmac_gpu::descriptor::view_slot_freed;
pub use cmac_gpu::descriptor::view_slot_freeing;
pub use cmac_gpu::heapfeed;
pub use cmac_gpu::mips;
pub use cmac_gpu::slotfree;
#[cfg(feature = "diagnostics")]
pub use cmac_gpu::tableslots;
pub use cmac_gpu::rootsize;
pub use cmac_gpu::pager;
pub use cmac_gpu::pieces;
pub use cmac_gpu::streamed;
pub use cmac_gpu::{nativefill, tablefill};
pub use cmac_gpu::texevents;
pub use cmac_gpu::wcheap;

use cmac_loader::{ImportResolver, Provenance, Resolution};
use cmac_pe::ImportSymbol;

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

/// A hook's after stub (`mapmouse`, `vehicle`, `mousehook`) ran on a thread
/// with no call of the hooked function pending: the return address it would
/// put back is lost, so the title cannot go on. Said in the log and the
/// crash log before the process ends (`abort` runs no handler that would
/// write either, and a report of a silent exit has nothing to go on).
pub(crate) fn hook_return_lost(hook: &str) -> ! {
    let text = hook_return_lost_text(hook, std::thread::current().name());
    tracing::error!("{text}");
    cmac_loader::log_crash(&text);
    std::process::abort();
}

fn hook_return_lost_text(hook: &str, thread: Option<&str>) -> String {
    format!(
        "cmac: {hook} returned on thread {} with no call of it pending (its return address is lost); ending",
        thread.unwrap_or("?")
    )
}

#[cfg(test)]
mod hook_return_lost_tests {
    #[test]
    fn the_crash_log_names_the_hook_and_the_thread() {
        let text = super::hook_return_lost_text("the map camera hook", Some("title 7"));
        assert!(
            text.starts_with("cmac: the map camera hook returned on thread title 7 "),
            "{text}"
        );
        assert!(super::hook_return_lost_text("x", None).contains("thread ?"));
    }
}
