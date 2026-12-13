//! `d3d12_xs.dll`: virtual memory setup, device creation, root signature
//! serialization. The device and everything it creates live in
//! `mudskipper-gpu`.

use std::ffi::c_void;

use mudskipper_gpu::device;
use mudskipper_gpu::object::{HRESULT, Iid, Object};

use crate::{HleExport, HleModule};

/// Device creation; first hands the device the title's general allocator
/// (`XMemAlloc`, which honours the title's hooks) for resource memory.
extern "system" fn create_device(
    adapter: *const c_void,
    parameters: *const u32,
    iid: *const Iid,
    out: *mut *const Object,
) -> HRESULT {
    mudskipper_gpu::resource::use_allocator(super::xmem::XMemAlloc, super::xmem::XMemFree);
    mudskipper_gpu::resource::use_page_mapper(super::xmem::map_alias);
    // (In the call, or beside it with MUD_ASYNC_ALIAS=1.)
    mudskipper_gpu::resource::use_many_page_mapper(super::xmem::map_aliases_later);
    #[cfg(windows)]
    mudskipper_gpu::on_failure(host_gpu_failed);
    device::create(adapter, parameters, iid, out)
}

/// A host GPU failure ends the run like a crash: reported to the crash log,
/// then the process ends as the console ends a title.
#[cfg(windows)]
fn host_gpu_failed(what: &str) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    mudskipper_loader::log_crash(&format!("Mudskipper: host GPU failure: {what}"));
    mudskipper_gpu::pipeline::known::flush_on_gpu_failure();
    const DXGI_ERROR_DEVICE_REMOVED: u32 = 0x887A_0005;
    // SAFETY: ends our own process.
    unsafe { TerminateProcess(GetCurrentProcess(), DXGI_ERROR_DEVICE_REMOVED) };
    unreachable!("the process has ended")
}

/// Translates `container` into the cache ([`use_shader_cache`]) ahead of
/// any run: whether it was there already, or why it does not translate.
pub fn precompile(container: &[u8]) -> Result<bool, String> {
    #[cfg(windows)]
    {
        mudskipper_gpu::shader_cache::precompile(container)
    }
    #[cfg(not(windows))]
    {
        let _ = container;
        Err("no host".into())
    }
}

/// [`precompile`], with the cache's entry the translation is kept in
/// (`mudskipper_gpu::shader_cache::precompile_at`; the scan's record, B1).
pub fn precompile_at(container: &[u8]) -> Result<(bool, Option<std::path::PathBuf>), String> {
    #[cfg(windows)]
    {
        mudskipper_gpu::shader_cache::precompile_at(container)
    }
    #[cfg(not(windows))]
    {
        let _ = container;
        Err("no host".into())
    }
}

/// What `mudskipper shaders`' outcome depends on besides the containers it
/// finds (`mudskipper_gpu::shader_cache::scan_key`; B1, `MUD_SCAN_SKIP`);
/// empty where there is no host.
pub fn scan_key() -> String {
    #[cfg(windows)]
    {
        mudskipper_gpu::shader_cache::scan_key()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// Of the cached translations met since the start: those an earlier build
/// of the translator made, those translated again, and those that came out
/// different (`mudskipper_gpu::shader_cache`).
pub fn stale_shaders() -> (u64, u64, u64) {
    #[cfg(windows)]
    {
        mudskipper_gpu::shader_cache::stale_counts()
    }
    #[cfg(not(windows))]
    {
        (0, 0, 0)
    }
}

/// The fork's offline warm-up (`mudskipper translate --warm`), by
/// [`precompile`]: whether it was translated now.
pub fn warm_shader(container: &[u8]) -> Result<bool, String> {
    #[cfg(windows)]
    {
        mudskipper_gpu::shader_cache::precompile(container).map(|was_there| !was_there)
    }
    #[cfg(not(windows))]
    {
        let _ = container;
        Err("no shader cache on this host".into())
    }
}

/// Current shader translation cache build key (hex), including active
/// environment flags and host GPU capabilities.
pub fn translation_key() -> String {
    #[cfg(windows)]
    {
        mudskipper_gpu::shader_cache::translation_hex()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// The title's watchdog heartbeat is at `at`; the pipeline makers feed it
/// while they work, where asked (`mudskipper_gpu::pipeline::feed_watchdog_at`).
pub fn feed_watchdog_at(at: usize) {
    #[cfg(windows)]
    mudskipper_gpu::pipeline::feed_watchdog_at(at);
    #[cfg(not(windows))]
    let _ = at;
}

/// Keeps the host's translations of the title's shaders in `dir` (a
/// folder of the cache) across runs, and its compiled pipelines beside it
/// (`pipelines`).
pub fn use_shader_cache(dir: std::path::PathBuf) {
    #[cfg(windows)]
    {
        mudskipper_gpu::pipeline::use_pipeline_cache(dir.with_file_name("pipelines"));
        mudskipper_gpu::shader_cache::use_shader_cache(dir);
    }
    #[cfg(not(windows))]
    let _ = dir;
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
                address: mudskipper_gpu::root::serialize as *const () as usize,
            },
            HleExport {
                name: "D3D12SerializeVersionedRootSignature",
                address: mudskipper_gpu::root::serialize_versioned as *const () as usize,
            },
            // The AMD upscaler's (Series S).
            HleExport {
                name: "D3D12CreateRootSignatureDeserializer",
                address: mudskipper_gpu::root::create_deserializer as *const () as usize,
            },
            // A data import: the title reads the id at this address.
            HleExport {
                name: "IID_ID3D12Device",
                address: (&raw const device::IID) as usize,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HleResolver, HostPolicy};
    use mudskipper_loader::ImportResolver;
    use mudskipper_loader::Resolution;
    use mudskipper_pe::ImportSymbol;

    #[test]
    fn the_interface_id_import_is_bound_to_data() {
        let symbol = ImportSymbol::Name {
            hint: 0,
            name: "IID_ID3D12Device".into(),
        };
        let r = HleResolver::new(HostPolicy::none());
        let Resolution::Found { address, .. } = r.resolve("d3d12_xs.dll", &symbol) else {
            panic!("not bound");
        };
        // SAFETY: the address is our static id.
        assert_eq!(unsafe { *(address as *const [u8; 16]) }, device::IID);
    }
}
