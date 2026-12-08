//! Resources and heaps (spec: `docs/amd-engine/abi-device.md` sections 1.2,
//! 2 and 3). A resource's GPU address is its memory's CPU address: committed
//! resources take memory from the title's allocator (as on the console),
//! heaps from ours, and resources at a title address use the title's own.
//!
//! Every resource is listed by address range ([`at`]), since the title names
//! memory by address in root views, placed views and copies. Its host side
//! (the copy on the card) is made by `host.rs` when work first needs it.
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

pub(crate) mod blocks;
#[cfg(windows)]
pub(crate) mod staging;
pub(crate) mod host;
pub(crate) mod layout;

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::collections::BTreeMap;
use std::ptr::NonNull;
use std::sync::{Mutex, PoisonError, RwLock};

pub(crate) use layout::*;

use crate::object::{self, E_INVALIDARG, E_OUTOFMEMORY, HEAP, HRESULT, Iid, Object, RESOURCE, S_OK, Table, This, guid};

const HEAP_IID: Iid = guid(0x6b3b2502, 0x6e51, 0x45b3, [0x90, 0xee, 0x98, 0x84, 0x26, 0x5e, 0x8d, 0xf3]);
const RESOURCE_IID: Iid = guid(0x696442be, 0xa72e, 0x4059, [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad]);

fn heap_iids() -> [Iid; 4] {
    let p = crate::ids::PAGEABLE_IIDS;
    [HEAP_IID, p[0], p[1], p[2]]
}

fn resource_iids() -> [Iid; 4] {
    let p = crate::ids::PAGEABLE_IIDS;
    [RESOURCE_IID, p[0], p[1], p[2]]
}

/// Memory standing in for the console's: the title's allocator's (given back
/// to it with the same attributes) or ours, zeroed either way.
pub(crate) struct Memory {
    ptr: NonNull<u8>,
    layout: Layout,
    attributes: Option<u64>,
}
// SAFETY: plain memory.
unsafe impl Send for Memory {}
// SAFETY: as above.
unsafe impl Sync for Memory {}

impl Memory {
    fn own(info: AllocationInfo) -> Result<Memory, HRESULT> {
        let layout = usize::try_from(info.size)
            .ok()
            .zip(usize::try_from(info.alignment).ok())
            .filter(|&(size, _)| size > 0)
            .and_then(|(size, align)| Layout::from_size_align(size, align).ok())
            .ok_or(E_INVALIDARG)?;
        // SAFETY: the size is non-zero.
        let ptr = NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or(E_OUTOFMEMORY)?;
        Ok(Memory { ptr, layout, attributes: None })
    }

    /// A committed resource's: the title's allocator if it gave one.
    fn committed(info: AllocationInfo, heap_kind: u32) -> Result<Memory, HRESULT> {
        let Some((alloc, _)) = crate::memory::allocator() else {
            return Memory::own(info);
        };
        let layout = Layout::from_size_align(info.size as usize, info.alignment as usize).map_err(|_| E_INVALIDARG)?;
        let attributes = resource_attributes(info, heap_kind);
        let ptr = NonNull::new(alloc(layout.size(), attributes).cast::<u8>()).ok_or(E_OUTOFMEMORY)?;
        // SAFETY: the allocator handed out `size` bytes.
        unsafe { ptr.as_ptr().write_bytes(0, layout.size()) };
        Ok(Memory { ptr, layout, attributes: Some(attributes) })
    }

    pub(crate) fn address(&self) -> u64 {
        self.ptr.as_ptr() as u64
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        match (self.attributes, crate::memory::allocator()) {
            (Some(attributes), Some((_, free))) => free(self.ptr.as_ptr().cast(), attributes),
            // SAFETY: allocated in `own` with this layout.
            _ => unsafe { dealloc(self.ptr.as_ptr(), self.layout) },
        }
    }
}

// ---------------------------------------------------------------- heaps

#[repr(C)]
pub(crate) struct Heap {
    object: Object,
    desc: HeapDesc,
    memory: Memory,
}

/// Device 0xe0.
pub(crate) extern "system" fn create_heap(_: This, desc: *const HeapDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.alignment != 0 && !desc.alignment.is_power_of_two() {
        return E_INVALIDARG;
    }
    let memory = match Memory::own(AllocationInfo { size: desc.size, alignment: desc.alignment.max(KIB_64) }) {
        Ok(m) => m,
        Err(hr) => return hr,
    };
    let heap = Box::new(Heap { object: Object::new(&HEAP_FUNCTIONS), desc, memory });
    object::hand_out(HEAP, heap, iid, &heap_iids(), out)
}

extern "system" fn heap_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(HEAP, iid, object::is(iid, &heap_iids()).then_some(this), out)
}

extern "system" fn heap_release(this: This) -> u32 {
    object::release_boxed::<Heap>(this)
}

extern "system" fn heap_desc(this: This, out: *mut HeapDesc) -> *mut HeapDesc {
    if !out.is_null() {
        // SAFETY: `this` is a heap; the title passes room for a description.
        unsafe { out.write((*this.cast::<Heap>()).desc) };
    }
    out
}

static HEAP_FUNCTIONS: Table<24> = Table({
    let mut f = object::d3d12_object(object::missing_table::<HEAP, 24>());
    f[0] = heap_query as *const ();
    f[2] = heap_release as *const ();
    f[7] = object::parent_device as *const ();
    f[8] = heap_desc as *const ();
    f
});

// ---------------------------------------------------------------- resources

/// Where a resource's memory comes from.
enum Backing {
    Committed(#[allow(dead_code)] Memory),
    /// A range of a heap it holds a reference to.
    Placed(This),
    /// Memory the title mapped itself.
    Address,
}

impl Drop for Backing {
    fn drop(&mut self) {
        if let Backing::Placed(heap) = *self {
            heap_release(heap);
        }
    }
}

#[repr(C)]
pub(crate) struct Resource {
    object: Object,
    pub(crate) desc: ResourceDesc,
    pub(crate) heap: HeapProperties,
    pub(crate) heap_flags: u32,
    /// The memory's address, which is the GPU address.
    pub(crate) address: u64,
    pub(crate) size: u64,
    backing: Backing,
    /// The copy on the card, once work needed it.
    pub(crate) host: Mutex<Option<std::sync::Arc<host::HostSide>>>,
}
// SAFETY: the title's object; its host side is behind a lock.
unsafe impl Sync for Resource {}

impl Resource {
    pub(crate) fn of<'a>(this: This) -> &'a Resource {
        // SAFETY: the title passes one of our resources.
        unsafe { &*this.cast::<Resource>() }
    }

    pub(crate) fn is_buffer(&self) -> bool {
        self.desc.dimension == BUFFER
    }
}

/// Every resource by its address: start → (end, resource). The title names
/// memory by address; this finds what it lies in.
static BY_ADDRESS: RwLock<BTreeMap<u64, (u64, usize)>> = RwLock::new(BTreeMap::new());

/// Every listed resource, for `f` (the budget's walk over textures).
pub(crate) fn each(mut f: impl FnMut(&Resource)) {
    let map = BY_ADDRESS.read().unwrap_or_else(PoisonError::into_inner);
    for &(_, r) in map.values() {
        // SAFETY: listed resources are live until they leave the list,
        // which takes the write lock.
        f(unsafe { &*(r as *const Resource) });
    }
}

fn listed(r: &Resource) {
    BY_ADDRESS.write().unwrap_or_else(PoisonError::into_inner).insert(r.address, (r.address + r.size, std::ptr::from_ref(r) as usize));
    crate::descriptor::host::changed();
}

fn unlisted(r: &Resource) {
    let mut map = BY_ADDRESS.write().unwrap_or_else(PoisonError::into_inner);
    if map.get(&r.address).is_some_and(|&(_, p)| p == std::ptr::from_ref(r) as usize) {
        map.remove(&r.address);
    }
    drop(map);
    crate::descriptor::host::changed();
}

/// The resource `address` lies in, and the offset into it (the latest made
/// at the highest start at or below the address).
pub(crate) fn at(address: u64) -> Option<(This, u64)> {
    let map = BY_ADDRESS.read().unwrap_or_else(PoisonError::into_inner);
    let (&start, &(end, r)) = map.range(..=address).next_back()?;
    (address < end).then_some((r as This, address - start))
}

fn make(desc: ResourceDesc, heap: HeapProperties, heap_flags: u32, address: u64, size: u64, backing: Backing, iid: *const Iid, out: *mut This) -> HRESULT {
    let resource = Box::new(Resource {
        object: Object::new(&RESOURCE_FUNCTIONS),
        desc,
        heap,
        heap_flags,
        address,
        size,
        backing,
        host: Mutex::new(None),
    });
    let p: *const Resource = &*resource;
    let hr = object::hand_out(RESOURCE, resource, iid, &resource_iids(), out);
    if hr == S_OK {
        // SAFETY: handed out and alive.
        listed(unsafe { &*p });
    }
    hr
}

/// Device 0xd8 and 0x260 (whose description is PC's plus DCC options).
pub(crate) extern "system" fn create_committed(
    _: This,
    heap: *const HeapProperties,
    heap_flags: u32,
    desc: *const ResourceDesc,
    _state: u32,
    _clear: *const u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes its descriptions (null is tolerated).
    let (Some(&heap), Some(&desc)) = (unsafe { heap.as_ref() }, unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let Some(info) = footprint(&desc) else {
        return E_INVALIDARG;
    };
    let memory = match Memory::committed(info, heap.kind) {
        Ok(m) => m,
        Err(hr) => return hr,
    };
    let address = memory.address();
    make(desc, heap, heap_flags, address, info.size, Backing::Committed(memory), iid, out)
}

/// Device 0x3f8 (enhanced barriers): as 0xd8; the layout, protected session
/// and castable formats are not used. The title's back buffers.
pub(crate) extern "system" fn create_committed3(
    this: This,
    heap: *const HeapProperties,
    heap_flags: u32,
    desc: *const ResourceDesc,
    _layout: u32,
    clear: *const u32,
    _protected: This,
    _castable_count: u32,
    _castable: *const u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    create_committed(this, heap, heap_flags, desc, 0, clear, iid, out)
}

/// Device 0xe8.
pub(crate) extern "system" fn create_placed(
    _: This,
    heap: This,
    offset: u64,
    desc: *const ResourceDesc,
    _state: u32,
    _clear: *const u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes its description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if heap.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes one of our heaps.
    let h = unsafe { &*heap.cast::<Heap>() };
    let Some(info) = footprint(&desc) else {
        return E_INVALIDARG;
    };
    if !offset.is_multiple_of(info.alignment) || offset.checked_add(info.size).is_none_or(|end| end > h.desc.size) {
        tracing::warn!(offset, size = info.size, heap = h.desc.size, "placed resource does not fit");
        return E_INVALIDARG;
    }
    object::add_ref(heap);
    make(desc, h.desc.properties, h.desc.flags, h.memory.address() + offset, info.size, Backing::Placed(heap), iid, out)
}

/// Device 0x428: a resource over memory the title mapped at `address` (GPU
/// addresses are CPU addresses, so the resource is a view of that memory).
pub(crate) extern "system" fn create_at_address(
    _: This,
    address: u64,
    desc: *const ResourceDesc,
    _layout: u32,
    _clear: *const u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes its description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if address == 0 {
        return E_INVALIDARG;
    }
    let size = footprint(&desc).map_or(desc.width, |i| i.size);
    let heap = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 1, visible_nodes: 1 };
    make(desc, heap, 0, address, size, Backing::Address, iid, out)
}

extern "system" fn resource_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(RESOURCE, iid, object::is(iid, &resource_iids()).then_some(this), out)
}

/// The last release: the resource leaves the address list, its memory goes
/// back, and its host side lingers until the card ran every list sent
/// before (`host::linger`): the title may release a resource whose
/// commands it recorded but has not submitted yet.
extern "system" fn resource_release(this: This) -> u32 {
    let r = Resource::of(this);
    if object::refs(this) == 1 {
        unlisted(r);
        crate::descriptor::forget(this as usize);
        crate::copies::released(this as usize);
        if let Some(side) = r.host.lock().unwrap_or_else(PoisonError::into_inner).take() {
            host::linger(side);
        }
    }
    object::release_boxed::<Resource>(this)
}

/// Memory is always mapped; a null out only asks for residency.
extern "system" fn map(this: This, _sub: u32, _read: *const u64, out: *mut *mut u8) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(Resource::of(this).address as *mut u8) };
    }
    S_OK
}

extern "system" fn unmap(_: This, _sub: u32, _written: *const u64) {}

extern "system" fn resource_desc(this: This, out: *mut ResourceDesc) -> *mut ResourceDesc {
    if !out.is_null() {
        // SAFETY: the title passes room for a description.
        unsafe { out.write(Resource::of(this).desc) };
    }
    out
}

extern "system" fn gpu_address(this: This) -> u64 {
    Resource::of(this).address
}

extern "system" fn heap_properties(this: This, props: *mut HeapProperties, flags: *mut u32) -> HRESULT {
    let r = Resource::of(this);
    // SAFETY: either may be null; else room for the value.
    unsafe {
        if !props.is_null() {
            props.write(r.heap);
        }
        if !flags.is_null() {
            flags.write(r.heap_flags);
        }
    }
    S_OK
}

/// IUnknown 3, object 4, device child 1, resource 10 (7 as on PC, then 3
/// console ones).
static RESOURCE_FUNCTIONS: Table<32> = Table({
    let mut f = object::d3d12_object(object::missing_table::<RESOURCE, 32>());
    f[0] = resource_query as *const ();
    f[2] = resource_release as *const ();
    f[7] = object::parent_device as *const ();
    f[8] = map as *const ();
    f[9] = unmap as *const ();
    f[10] = resource_desc as *const ();
    f[11] = gpu_address as *const ();
    f[14] = heap_properties as *const ();
    f
});

// ---------------------------------------------------------------- page pools

/// Registered page pools: (address, pages), the handle is index + 1.
static POOLS: Mutex<Vec<Option<(u64, u32)>>> = Mutex::new(Vec::new());

/// Device 0x250: 64 KiB pages the title maps into tiled resources by index.
pub(crate) extern "system" fn register_page_pool(_: This, address: u64, pages: u32, out: *mut usize) -> HRESULT {
    if out.is_null() || pages == 0 || !address.is_multiple_of(KIB_64) {
        return E_INVALIDARG;
    }
    let mut pools = POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    pools.push(Some((address, pages)));
    // SAFETY: checked non-null.
    unsafe { out.write(pools.len()) };
    S_OK
}

/// Device 0x258.
pub(crate) extern "system" fn unregister_page_pool(_: This, handle: usize) -> HRESULT {
    let mut pools = POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    match handle.checked_sub(1).and_then(|i| pools.get_mut(i)) {
        Some(slot @ Some(_)) => {
            *slot = None;
            S_OK
        }
        _ => E_INVALIDARG,
    }
}

/// The card copy of a title texture for the present, its size and state.
pub(crate) fn host_texture(resource: usize) -> Option<(windows::Win32::Graphics::Direct3D12::ID3D12Resource, u32, u32, u32)> {
    host::for_present(resource as This)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(width: u64, height: u32, format: u32, mips: u16, flags: u32) -> ResourceDesc {
        ResourceDesc {
            dimension: 3,
            alignment: 0,
            width,
            height,
            depth_or_array_size: 1,
            mip_levels: mips,
            format,
            sample_count: 1,
            sample_quality: 0,
            layout: 0,
            flags,
        }
    }

    #[test]
    fn sizes_are_the_console_s() {
        let info = footprint(&texture(512, 512, 98, 10, 0)).unwrap();
        assert_eq!((info.size, info.alignment), (0x56000, 0x1000));
    }

    #[test]
    fn a_committed_resource_is_found_by_its_address_until_released() {
        let heap = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 1, visible_nodes: 1 };
        let desc = texture(256, 256, 28, 1, 1);
        let mut out: This = std::ptr::null();
        let hr = create_committed(crate::device::device(), &heap, 0, &desc, 0, std::ptr::null(), &RESOURCE_IID, &mut out);
        assert_eq!(hr, S_OK);
        let address = gpu_address(out);
        assert_eq!(at(address + 100), Some((out, 100)));
        resource_release(out);
        assert_eq!(at(address + 100).map(|(r, _)| r), None);
    }

    #[test]
    fn a_placed_resource_must_fit_its_heap() {
        let props = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 1, visible_nodes: 1 };
        let desc = HeapDesc { size: 1 << 20, properties: props, alignment: 0, flags: 0 };
        let mut heap: This = std::ptr::null();
        assert_eq!(create_heap(crate::device::device(), &desc, &HEAP_IID, &mut heap), S_OK);
        let mut buffer = texture(64 << 10, 1, 0, 1, 0);
        buffer.dimension = BUFFER;
        let mut out: This = std::ptr::null();
        let place = |offset, out: &mut This| create_placed(crate::device::device(), heap, offset, &buffer, 0, std::ptr::null(), &RESOURCE_IID, out);
        assert_eq!(place(1 << 20, &mut out), E_INVALIDARG);
        assert_eq!(place(15 << 16, &mut out), S_OK);
        // SAFETY: our heap.
        assert_eq!(gpu_address(out), unsafe { &*heap.cast::<Heap>() }.memory.address() + (15 << 16));
        resource_release(out);
        heap_release(heap);
    }

    #[test]
    fn page_pools_hand_out_non_zero_handles() {
        let mut handle = 0usize;
        assert_eq!(register_page_pool(std::ptr::null(), 0x1_0001, 4, &mut handle), E_INVALIDARG);
        assert_eq!(register_page_pool(std::ptr::null(), 0x10_0000, 4, &mut handle), S_OK);
        assert_ne!(handle, 0);
        assert_eq!(unregister_page_pool(std::ptr::null(), handle), S_OK);
        assert_eq!(unregister_page_pool(std::ptr::null(), handle), E_INVALIDARG);
    }
}
