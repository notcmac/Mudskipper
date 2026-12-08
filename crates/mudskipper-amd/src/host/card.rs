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
    pub(crate) device_id: u32,
    /// The driver's user-mode version: kept pipeline files name it, so
    /// another driver is never handed bytes it did not make.
    pub(crate) driver: u64,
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
        let debug = DEBUG.get().copied().unwrap_or(false);
        let device = mudskipper_shader::emit::host::create_preferred_device()?;
        if debug {
            debug_messages(&device);
        }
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
        let (adapter, vendor, device_id, driver) = adapter_name(&device).unwrap_or_else(|| ("unknown".into(), 0, 0, 0));
        let memory = adapter_of(&device);
        Ok(Self { device, direct, compute, copy, adapter, vendor, device_id, driver, memory })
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
        text.push_str(&stored_messages(&self.device));
        text.push_str(&removal_data(&self.device));
        Some(text)
    }
}

static DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// The D3D12 debug layer (`MUD_D3D12_DEBUG=1`, the old engine's switch;
/// diagnostics only, slow): every call is checked and what is wrong is
/// written to the play log, so a removal by an invalid call names the call.
/// Needs Windows' Graphics Tools; without them, said and left off. Turned
/// on at the process's start, before any D3D12 device: turned on later, it
/// resets the devices already made (the first try, 2026-12-08: our device
/// was refused with DXGI_ERROR_DEVICE_RESET).
pub fn debug_layer() -> bool {
    *DEBUG.get_or_init(debug_layer_now)
}

fn debug_layer_now() -> bool {
    if std::env::var_os("MUD_D3D12_DEBUG").is_none_or(|v| v != "1") {
        return false;
    }
    let mut layer: Option<ID3D12Debug> = None;
    // SAFETY: a runtime query; the layer applies to devices made after.
    match unsafe { D3D12GetDebugInterface(&mut layer) } {
        Ok(()) if layer.is_some() => {
            // SAFETY: as above.
            unsafe { layer.iter().for_each(|l| l.EnableDebugLayer()) };
            tracing::warn!("the D3D12 debug layer is on (MUD_D3D12_DEBUG=1): slow, for finding a failure only");
            true
        }
        r => {
            tracing::warn!(result = ?r, "MUD_D3D12_DEBUG=1 but no D3D12 debug layer here (Windows' optional feature Graphics Tools)");
            false
        }
    }
}

/// Sends the debug layer's messages (warnings and worse) to the play log.
fn debug_messages(device: &ID3D12Device) {
    unsafe extern "system" fn told(
        _category: D3D12_MESSAGE_CATEGORY,
        severity: D3D12_MESSAGE_SEVERITY,
        id: D3D12_MESSAGE_ID,
        description: windows::core::PCSTR,
        _context: *mut core::ffi::c_void,
    ) {
        if severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
            return;
        }
        // SAFETY: the layer passes a null-terminated text for the call.
        let text = unsafe { description.to_string() }.unwrap_or_default();
        // Each kind of message: its first 20 in full, then a count at every
        // power of two, so a common harmless one does not hide the rest.
        static SEEN: std::sync::Mutex<Option<std::collections::HashMap<i32, u64>>> = std::sync::Mutex::new(None);
        let n = {
            let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let n = seen.get_or_insert_with(Default::default).entry(id.0).or_insert(0);
            *n += 1;
            *n
        };
        if n <= 20 {
            tracing::error!(severity = severity.0, id = id.0, "D3D12: {text}");
        } else if n.is_power_of_two() {
            tracing::error!(severity = severity.0, id = id.0, times = n, "D3D12: the message above again");
        }
    }
    let Ok(queue) = device.cast::<ID3D12InfoQueue1>() else {
        tracing::warn!("the debug layer gives no message callback here: messages are read at a removal only");
        return;
    };
    let mut cookie = 0u32;
    // SAFETY: a plain function the layer calls while the device lives.
    if let Err(e) = unsafe { queue.RegisterMessageCallback(Some(told), D3D12_MESSAGE_CALLBACK_FLAG_NONE, std::ptr::null_mut(), &mut cookie) } {
        tracing::warn!(error = %e, "no debug message callback");
    }
}

/// The debug layer's stored messages, last 20 (empty without the layer).
fn stored_messages(device: &ID3D12Device) -> String {
    let Ok(queue) = device.cast::<ID3D12InfoQueue>() else {
        return String::new();
    };
    let mut out = String::new();
    // SAFETY: each message is read into a buffer of the size it gives.
    unsafe {
        let n = queue.GetNumStoredMessages();
        for k in n.saturating_sub(20)..n {
            let mut len = 0usize;
            if queue.GetMessage(k, None, &mut len).is_err() || len == 0 {
                continue;
            }
            let mut buf = vec![0u64; len.div_ceil(8)];
            let msg = buf.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if queue.GetMessage(k, Some(msg), &mut len).is_ok() {
                let text = std::ffi::CStr::from_ptr((*msg).pDescription.cast()).to_string_lossy();
                out.push_str(&format!("; D3D12 message: {text}"));
            }
        }
    }
    out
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

/// The adapter the device was made on: its name, vendor and device ids, and
/// the driver's user-mode version (0 if not known).
fn adapter_name(device: &ID3D12Device) -> Option<(String, u32, u32, u64)> {
    // SAFETY: plain queries.
    unsafe {
        let luid = device.GetAdapterLuid();
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid).ok()?;
        let desc = adapter.GetDesc1().ok()?;
        let driver = adapter.CheckInterfaceSupport(&IDXGIDevice::IID).map_or(0, |v| v as u64);
        Some((String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned(), desc.VendorId, desc.DeviceId, driver))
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
