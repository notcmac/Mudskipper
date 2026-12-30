//! `d3d12_xs.dll`: virtual memory setup, device creation, root signature
//! serialization. The device and everything it creates live in
//! `cmac-gpu`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use cmac_gpu::device;
use cmac_gpu::object::{HRESULT, Iid, Object};

use crate::{HleExport, HleModule};

/// Device creation; first hands the device the title's general allocator
/// (`XMemAlloc`, which honours the title's hooks) for resource memory.
extern "system" fn create_device(
    adapter: *const c_void,
    parameters: *const u32,
    iid: *const Iid,
    out: *mut *const Object,
) -> HRESULT {
    cmac_gpu::resource::use_allocator(super::xmem::XMemAlloc, super::xmem::XMemFree);
    cmac_gpu::on_failure(host_gpu_failed);
    // A lost or closed window ends the title as a close does, not by `std::process::exit`.
    cmac_gpu::on_window_gone(super::lifecycle::window_gone);
    device::create(adapter, parameters, iid, out)
}

/// The longest a thread that fails too waits for the report of the first. That takes a few
/// seconds, 3 of them at most for a save; after this it stands, perhaps on a lock that a
/// waiting thread has.
const REPORT_GRACE: Duration = Duration::from_secs(20);

/// Whether `thread` is the one that reports the failure and ends the process. A lost card
/// fails several threads at once, and one that came second ended the process while the first
/// was still writing. It waits here now, where that end takes it along; false once `grace` is
/// over, or at once for the reporting thread itself, whose report failed in turn.
fn reports(reporter: &AtomicU32, thread: u32, grace: Duration) -> bool {
    match reporter.compare_exchange(0, thread, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => return true,
        Err(first) if first != thread => std::thread::sleep(grace),
        Err(_) => {}
    }
    false
}

/// A host GPU failure ends the run like a crash: reported to the crash log,
/// then the process ends as the console ends a title, after a game save that
/// is still being written.
pub(super) fn host_gpu_failed(what: &str) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId, TerminateProcess};
    static REPORTER: AtomicU32 = AtomicU32::new(0);
    // SAFETY: a plain query.
    if reports(&REPORTER, unsafe { GetCurrentThreadId() }, REPORT_GRACE) {
        // (The process ends also where the report panics.)
        let _ = std::panic::catch_unwind(|| {
            super::gameinput::shutdown();
            cmac_loader::log_crash(&format!("cmac: host GPU failure: {what}"));
            // The loss into the black box, its session ended and reported (2026-12-22).
            cmac_gpu::blackbox::failed(what);
            // The self-tuning shaders' end marker says the card was lost, with what was live: those
            // variants are never used again (2026-12-23; nothing with the tuning off).
            cmac_gpu::tune::lost(what);
        });
    } else {
        tracing::error!("the report of a failure is not whole; the run ends without the rest of it ({what})");
    }
    // A game save still being written is finished first, and no other begins (2026-12-29;
    // `CMAC_SAVE_DRAIN`). At once with none; 3 s at most, whichever thread writes it, this one
    // too. After the reports, so that they are whole should the player end the run meanwhile.
    super::xgamesave::drain(true);
    const DXGI_ERROR_DEVICE_REMOVED: u32 = 0x887A_0005;
    // SAFETY: ends our own process.
    unsafe { TerminateProcess(GetCurrentProcess(), DXGI_ERROR_DEVICE_REMOVED) };
    unreachable!("the process has ended")
}

#[cfg(test)]
#[test]
fn one_thread_reports_a_failure_and_the_others_wait_for_it_but_not_for_good() {
    use std::time::Instant;
    let (reporter, grace) = (AtomicU32::new(0), Duration::from_millis(80));
    let began = Instant::now();
    assert!(reports(&reporter, 7, grace));
    // The report fails in turn, on its own thread: nobody else would end the process.
    assert!(!reports(&reporter, 7, grace));
    assert!(began.elapsed() < grace);
    // The others: only once the first had its time.
    std::thread::scope(|scope| {
        for thread in 8..11 {
            let reporter = &reporter;
            scope.spawn(move || {
                let came = Instant::now();
                assert!(!reports(reporter, thread, grace));
                assert!(came.elapsed() >= grace);
            });
        }
    });
    assert_eq!(reporter.load(Ordering::Relaxed), 7);
}

/// Keeps the host's translations of the title's shaders in `dir` (a
/// folder of the cache) across runs, and its compiled pipelines in
/// `pipelines` (beside it, `<cache>/pipelines`, unless the user names
/// another folder: `CMAC_PIPELINE_CACHE_DIR`).
pub fn use_shader_cache(dir: std::path::PathBuf, pipelines: std::path::PathBuf) {
    // (2026-12-22: the same two folders for a cache pack, `cmac_gpu::cachepack`, which says its
    // switches here and opens nothing with them unset.)
    cmac_gpu::cachepack::use_dirs(&dir, &pipelines);
    cmac_gpu::pipeline::use_pipeline_cache(pipelines);
    // (2026-12-22: the third translator's entries lie in the same folder, `CMAC_SHADER_TRANSLATOR=lmb081`.)
    cmac_gpu::lmb081::use_cache(&dir);
    cmac_gpu::shader_cache::use_shader_cache(dir);
}

pub use cmac_gpu::pipeline::{
    configure_graphics_pipeline_residency, configure_preload_threads, render_phases_hooked, save_pipeline_cache,
    stacks_at_stall, wait_until_all_made,
};
/// The launcher's preload pass before the title (2026-12-06).
pub use cmac_gpu::pipeline::{preload_before_title, preload_counts};
/// Its translations, for the launcher's time left (2026-12-12).
pub use cmac_gpu::pipeline::preload_shaders;
/// Our own compiled shaders in place of translations, for the run's start and the offline
/// translator.
pub use cmac_gpu::shader_replace;

/// Caps implicit swapchain sizing (used when no explicit resolution was requested)
/// so a high-res UI overlay plane does not inflate a default Series S swapchain to 4K.
pub fn set_default_present_cap(width: u32, height: u32) {
    cmac_gpu::set_default_present_cap(width, height);
}

/// The title's watchdog heartbeat is at `at`: it is fed while the title's
/// threads wait for pipelines.
pub fn feed_watchdog_at(at: usize) {
    cmac_gpu::pipeline::feed_watchdog_at(at);
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "d3d12x",
        dlls: &["d3d12_xs.dll"],
        exports: vec![
            HleExport {
                name: "D3D12ConfigureVirtualMemoryX",
                address: device::configure_virtual_memory as *const () as usize,
            },
            HleExport {
                name: "D3D12XboxCreateDevice",
                address: create_device as *const () as usize,
            },
            HleExport {
                name: "D3D12SerializeRootSignature",
                address: cmac_gpu::root::serialize as *const () as usize,
            },
            HleExport {
                name: "D3D12SerializeVersionedRootSignature",
                address: cmac_gpu::root::serialize_versioned as *const () as usize,
            },
            // The AMD upscaler's (Series S).
            HleExport {
                name: "D3D12CreateRootSignatureDeserializer",
                address: cmac_gpu::root::create_deserializer as *const () as usize,
            },
            // A data import: the title reads the id at this address.
            HleExport {
                name: "IID_ID3D12Device",
                address: (&raw const device::IID) as usize,
            },
        ],
    }
}

/// Computes the experimental title-side HUD dimensions selected in settings.
pub use cmac_gpu::hud_layout::{
    enable_live, selected_edges, selected_virtual_size, set_active_virtual_size, virtual_hud,
};
