//! The D3D12 device and queues on the card, with device-removed data on.

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result};

/// The host device and its three queues.
pub(crate) struct Host {
    pub(crate) device: ID3D12Device,
    #[allow(dead_code)]
    pub(crate) direct: ID3D12CommandQueue,
    #[allow(dead_code)]
    pub(crate) compute: ID3D12CommandQueue,
    #[allow(dead_code)]
    pub(crate) copy: ID3D12CommandQueue,
    /// The card's name, as DXGI gives it.
    pub(crate) adapter: String,
    /// Its PCI vendor (0x1002 AMD, 0x10de NVIDIA) and device ids.
    pub(crate) vendor: u32,
    #[allow(dead_code)]
    pub(crate) device_id: u32,
    /// The adapter, for its memory budget and use.
    memory: Option<IDXGIAdapter3>,
}

// SAFETY: D3D12 devices and queues are free-threaded.
unsafe impl Send for Host {}
// SAFETY: as above.
unsafe impl Sync for Host {}

impl Host {
    pub(crate) fn new() -> Result<Self> {
        dred_on();
        let device = mudskipper_shader::emit::host::create_preferred_device()?;
        let queue = |kind: D3D12_COMMAND_LIST_TYPE, name: &str| -> Result<ID3D12CommandQueue> {
            // SAFETY: plain creation on a live device.
            let queue: ID3D12CommandQueue = unsafe {
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() })?
            };
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: a null-terminated name; only for debugging tools.
            let _ = unsafe { queue.SetName(windows::core::PCWSTR(wide.as_ptr())) };
            Ok(queue)
        };
        let direct = queue(D3D12_COMMAND_LIST_TYPE_DIRECT, "mudskipper-amd graphics")?;
        let compute = queue(D3D12_COMMAND_LIST_TYPE_COMPUTE, "mudskipper-amd compute")?;
        let copy = queue(D3D12_COMMAND_LIST_TYPE_COPY, "mudskipper-amd copy")?;
        let (adapter, vendor, device_id) = adapter_name(&device).unwrap_or_else(|| ("unknown".into(), 0, 0));
        let memory = adapter_of(&device);
        Ok(Self { device, direct, compute, copy, adapter, vendor, device_id, memory })
    }

    /// The card's memory as Windows gives it to this process: budget and
    /// use of its own memory, then of the PC's memory it reaches (bytes).
    /// The budget is not the card: it moves with what other programs use.
    pub(crate) fn video_memory(&self) -> Option<[u64; 4]> {
        let adapter = self.memory.as_ref()?;
        let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: plain queries into our structures.
        unsafe {
            adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local).ok()?;
            adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared).ok()?;
        }
        Some([local.Budget, local.CurrentUsage, shared.Budget, shared.CurrentUsage])
    }

    /// Why the device was removed, with the page fault and breadcrumbs, or
    /// `None` while it is alive.
    #[allow(dead_code)]
    pub(crate) fn removal(&self) -> Option<String> {
        // SAFETY: a plain query on a live device object.
        let reason = unsafe { self.device.GetDeviceRemovedReason() };
        if reason.is_ok() {
            return None;
        }
        let mut text = format!("device removed: {reason:?}");
        text.push_str(&removal_data(&self.device));
        Some(text)
    }
}

/// Turns device-removed data on for every device made after it: breadcrumbs
/// and page faults, forced on (the runtime's default leaves them to tools).
fn dred_on() {
    let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings1> = None;
    // SAFETY: a runtime query; the settings apply to devices made after.
    unsafe {
        if D3D12GetDebugInterface(&mut settings).is_ok()
            && let Some(s) = settings
        {
            s.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            s.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            s.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            tracing::info!("device-removed data on: breadcrumbs, their contexts and page faults");
        } else {
            tracing::warn!("no device-removed data settings in this runtime: a card failure will be reported without breadcrumbs");
        }
    }
}

/// The page fault (its address, the allocations it lies in or that were
/// freed there) and each list's breadcrumbs: how many of its operations
/// were done, and the last one.
fn removal_data(device: &ID3D12Device) -> String {
    let Ok(dred) = device.cast::<ID3D12DeviceRemovedExtendedData1>() else {
        return "; no device-removed data".into();
    };
    let mut text = String::new();
    // SAFETY: the runtime's outputs, valid while the device lives; nodes are
    // walked as linked, histories by their counts.
    unsafe {
        if let Ok(fault) = dred.GetPageFaultAllocationOutput1()
            && fault.PageFaultVA != 0
        {
            text.push_str(&format!("; page fault at {:#x}", fault.PageFaultVA));
            for (what, head) in [("inside", fault.pHeadExistingAllocationNode), ("inside freed", fault.pHeadRecentFreedAllocationNode)] {
                let mut names = Vec::new();
                let mut node = head;
                while let Some(n) = node.as_ref()
                    && names.len() < 8
                {
                    let name = if n.ObjectNameW.is_null() { "unnamed".to_owned() } else { n.ObjectNameW.to_string().unwrap_or_default() };
                    names.push(format!("{name} (type {})", n.AllocationType.0));
                    node = n.pNext;
                }
                if !names.is_empty() {
                    text.push_str(&format!("; {what} {names:?}"));
                }
            }
        }
        match dred.GetAutoBreadcrumbsOutput1() {
            Ok(crumbs) => {
                let mut lists = Vec::new();
                let mut node = crumbs.pHeadAutoBreadcrumbNode;
                while let Some(n) = node.as_ref()
                    && lists.len() < 64
                {
                    let done = n.pLastBreadcrumbValue.as_ref().copied().unwrap_or(0);
                    let count = n.BreadcrumbCount;
                    if done < count {
                        let last = if done > 0 && !n.pCommandHistory.is_null() {
                            format!("{:?}", *n.pCommandHistory.add(done as usize - 1))
                        } else {
                            "none".into()
                        };
                        let name = if n.pCommandListDebugNameW.is_null() { String::new() } else { n.pCommandListDebugNameW.to_string().unwrap_or_default() };
                        lists.push(format!("{name} {done}/{count} after {last}"));
                    }
                    node = n.pNext;
                }
                text.push_str(&format!("; lists not finished: {lists:?}"));
            }
            Err(e) => text.push_str(&format!("; no breadcrumbs ({e})")),
        }
    }
    text
}

/// The adapter the device was made on: its name, vendor and device ids.
fn adapter_name(device: &ID3D12Device) -> Option<(String, u32, u32)> {
    // SAFETY: plain queries.
    unsafe {
        let luid = device.GetAdapterLuid();
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid).ok()?;
        let desc = adapter.GetDesc1().ok()?;
        Some((String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned(), desc.VendorId, desc.DeviceId))
    }
}

fn adapter_of(device: &ID3D12Device) -> Option<IDXGIAdapter3> {
    // SAFETY: plain queries.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        factory.EnumAdapterByLuid(device.GetAdapterLuid()).ok()
    }
}

/// A blob's text (the runtime's error messages).
pub(crate) fn blob_text(blob: &ID3DBlob) -> String {
    // SAFETY: the blob's own buffer, read before the blob is released.
    let text = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) };
    String::from_utf8_lossy(text).trim_end_matches(['\0', '\n']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On this PC's card: the device, its queues and the removal check (a
    /// healthy device reports none). Needs a D3D12 card; skipped without.
    #[test]
    fn a_host_is_made_on_the_card() {
        let Ok(host) = Host::new() else {
            eprintln!("no D3D12 device here: skipped");
            return;
        };
        assert!(!host.adapter.is_empty());
        assert_eq!(host.removal(), None);
    }
}
